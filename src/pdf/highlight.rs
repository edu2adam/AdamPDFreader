//! Resaltados: leerlos, agregarlos y quitarlos.
//!
//! Se guardan como anotaciones `/Highlight` estándar mediante una "actualización
//! incremental" (PDF 32000-1, 7.5.6): los bytes originales quedan intactos y al final se
//! agregan los objetos nuevos. Así no se puede perder nada del documento.

use super::Document;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_syntax::object::{Array, Dict, MaybeRef, Name, Object, ObjectIdentifier};
use hayro::kurbo::{Affine, Point, Rect};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::ops::Range;
use std::sync::Arc;

/// Colores que ofrece el programa: nombre y RGB.
pub const COLORS: [(&str, [u8; 3]); 4] = [
    ("Amarillo", [255, 226, 77]),
    ("Verde", [142, 230, 130]),
    ("Celeste", [130, 208, 255]),
    ("Rosa", [255, 160, 200]),
];

/// Resaltado nuevo, todavía sin guardar.
#[derive(Clone, Debug, PartialEq)]
pub struct Highlight {
    pub page: usize,
    /// Un rectángulo por renglón, en espacio de página.
    pub rects: Vec<[f32; 4]>,
    pub color: [u8; 3],
}

/// Resaltado que ya está en el PDF.
#[derive(Clone, Debug)]
pub struct Mark {
    pub id: ObjectIdentifier,
    popup: Option<ObjectIdentifier>,
    pub rects: Vec<[f32; 4]>,
    pub color: [u8; 3],
    /// Trae su propio dibujo; si no, lo tiene que pintar la interfaz.
    pub has_appearance: bool,
}

impl Mark {
    /// ¿Es el resultado de haber guardado `highlight`? (Al guardar se redondea.)
    pub fn matches(&self, highlight: &Highlight) -> bool {
        self.color == highlight.color
            && self.rects.len() == highlight.rects.len()
            && self
                .rects
                .iter()
                .flatten()
                .zip(highlight.rects.iter().flatten())
                .all(|(a, b)| (a - b).abs() < 0.05)
    }
}

impl Document {
    /// Resaltados guardados en una página.
    pub fn marks(&self, page: usize) -> Vec<Mark> {
        let Some(page) = self.pdf.pages().get(page) else {
            return Vec::new();
        };
        let Some(annots) = page.raw().get::<Array<'_>>("Annots") else {
            return Vec::new();
        };
        let to_page = page.initial_transform(true).to_kurbo();
        annots
            .iter::<Object<'_>>()
            .filter_map(Object::into_dict)
            .filter(|a| {
                a.get::<Name<'_>>("Subtype")
                    .is_some_and(|n| n.as_str() == "Highlight")
            })
            .filter_map(|a| {
                let numbers = |key: &str| -> Vec<f64> {
                    a.get::<Array<'_>>(key)
                        .map(|v| {
                            v.iter::<Object<'_>>()
                                .filter_map(Object::into_f32)
                                .map(f64::from)
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let mut rects: Vec<[f32; 4]> = numbers("QuadPoints")
                    .chunks_exact(8)
                    .map(|q| bounds(q, to_page))
                    .collect();
                if rects.is_empty() {
                    let rect = numbers("Rect");
                    if rect.len() != 4 {
                        return None;
                    }
                    rects.push(bounds(&rect, to_page));
                }
                let color = match numbers("C")[..] {
                    [r, g, b] => [r, g, b].map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8),
                    _ => COLORS[0].1,
                };
                Some(Mark {
                    id: a.obj_id()?,
                    popup: a.get_ref("Popup").map(ObjectIdentifier::from),
                    rects,
                    color,
                    has_appearance: a.contains_key("AP"),
                })
            })
            .collect()
    }

    /// Bytes del documento con los cambios aplicados, ya comprobados.
    ///
    /// `restored` son resaltados quitados antes: como los objetos siguen en el archivo,
    /// alcanza con volver a nombrarlos, y recuperan todo (autor, comentario, etc.).
    pub fn with_changes(
        &self,
        added: &[Highlight],
        removed: &[(usize, Mark)],
        restored: &[(usize, Mark)],
    ) -> Result<Arc<Vec<u8>>, String> {
        let bytes = Arc::new(Update::new(self)?.build(added, removed, restored)?);

        // Antes de entregar nada se vuelve a abrir el resultado y se cuentan los resaltados.
        let failed = || "El PDF tiene una estructura que no permite guardar resaltados.".to_owned();
        let check = Document::open(bytes.clone(), &self.password, self.name.clone())
            .map_err(|_| failed())?;
        if check.sizes != self.sizes {
            return Err(failed());
        }
        for page in 0..self.page_count() {
            let plus = added.iter().filter(|h| h.page == page).count()
                + restored.iter().filter(|(p, _)| *p == page).count();
            let minus = removed.iter().filter(|(p, _)| *p == page).count();
            if plus + minus > 0 && check.marks(page).len() + minus != self.marks(page).len() + plus
            {
                return Err(failed());
            }
        }
        Ok(bytes)
    }
}

fn bounds(coordinates: &[f64], to_page: Affine) -> [f32; 4] {
    let mut points = coordinates
        .chunks_exact(2)
        .map(|p| to_page * Point::new(p[0], p[1]));
    let first = points.next().unwrap_or_default();
    let r = points.fold(Rect::from_points(first, first), |r, p| r.union_pt(p));
    [r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32]
}

struct Update<'a> {
    doc: &'a Document,
    original: &'a [u8],
    /// Posición de la tabla de objetos vigente.
    previous: usize,
    /// Si esa tabla es del tipo comprimido (PDF 1.5+), la nueva también debe serlo.
    xref_stream: bool,
    /// Entradas del "trailer" que hay que conservar.
    trailer: String,
    encrypted: bool,
    next_id: u32,
    /// Objetos nuevos o reemplazados.
    objects: BTreeMap<u32, (i32, Vec<u8>)>,
}

impl<'a> Update<'a> {
    fn new(doc: &'a Document) -> Result<Self, String> {
        let original: &[u8] = doc.pdf.data().as_ref();
        let damaged = || {
            "El PDF tiene la estructura interna dañada: se puede leer, pero no agregarle resaltados."
                .to_owned()
        };
        let tail = original.len().saturating_sub(4096);
        let at = rfind(&original[tail..], b"startxref").ok_or_else(damaged)? + tail;
        let mut scanner = Scanner::new(original, at + b"startxref".len());
        let previous = scanner.integer().ok_or_else(damaged)? as usize;

        let mut scanner = Scanner::new(original, previous);
        scanner.skip_space();
        let xref_stream = !original
            .get(scanner.at..)
            .ok_or_else(damaged)?
            .starts_with(b"xref");
        let dict_at = if xref_stream {
            // "12 0 obj << … >>"
            scanner.integer().ok_or_else(damaged)?;
            scanner.integer().ok_or_else(damaged)?;
            scanner.skip_space();
            if !original[scanner.at..].starts_with(b"obj") {
                return Err(damaged());
            }
            scanner.at + 3
        } else {
            find(&original[scanner.at..], b"trailer").ok_or_else(damaged)? + scanner.at + 7
        };
        let dict = original
            .get(dict_at..)
            .and_then(dict_entries)
            .ok_or_else(damaged)?;
        let dict_bytes = &original[dict_at..];

        let mut trailer = String::new();
        let mut size = 0;
        let mut encrypted = false;
        for (key, value) in dict {
            let raw = &dict_bytes[value];
            match key.as_str() {
                "Size" => {
                    size = Scanner::new(raw, 0).integer().ok_or_else(damaged)?;
                }
                "Root" | "Info" | "ID" | "Encrypt" => {
                    encrypted |= key == "Encrypt";
                    // Los identificadores de /ID son binarios: se copian como hexadecimal.
                    let _ = write!(trailer, " /{key} {}", to_ascii(raw));
                }
                _ => {}
            }
        }
        if !trailer.contains("/Root") {
            return Err(damaged());
        }

        Ok(Self {
            doc,
            original,
            previous,
            xref_stream,
            trailer,
            encrypted,
            next_id: u32::try_from(size).map_err(|_| damaged())?.max(1),
            objects: BTreeMap::new(),
        })
    }

    fn new_id(&mut self) -> u32 {
        // Hay archivos que declaran mal /Size: nunca pisar un objeto existente.
        let xref = self.doc.pdf.xref();
        while xref
            .get::<Object<'_>>(ObjectIdentifier::new(self.next_id, 0))
            .is_some()
        {
            self.next_id += 1;
        }
        self.next_id += 1;
        self.next_id - 1
    }

    /// Copia bytes de un objeto existente. En un PDF cifrado, los textos de los objetos
    /// comprimidos no se pueden mover tal cual, porque quedarían sin cifrar.
    fn copy(&self, raw: &[u8]) -> Result<Vec<u8>, String> {
        let from_file = self.original.as_ptr_range().contains(&raw.as_ptr());
        if self.encrypted && !from_file && has_strings(raw) {
            return Err("El cifrado de este PDF no permite guardar resaltados.".into());
        }
        Ok(raw.to_vec())
    }

    fn build(
        mut self,
        added: &[Highlight],
        removed: &[(usize, Mark)],
        restored: &[(usize, Mark)],
    ) -> Result<Vec<u8>, String> {
        let mut pages: Vec<usize> = added.iter().map(|h| h.page).collect();
        pages.extend(removed.iter().chain(restored).map(|(page, _)| *page));
        pages.sort_unstable();
        pages.dedup();

        for page in pages {
            let raw_page = self.doc.pdf.pages()[page].raw();
            let page_id = raw_page
                .obj_id()
                .ok_or("No se pudo ubicar la página dentro del PDF.")?;

            let mut new_refs = Vec::new();
            for highlight in added.iter().filter(|h| h.page == page) {
                new_refs.push(self.add_annotation(highlight, page_id));
            }
            let back: Vec<ObjectIdentifier> = restored
                .iter()
                .filter(|(p, _)| *p == page)
                .flat_map(|(_, m)| [Some(m.id), m.popup])
                .flatten()
                .collect();
            let gone: Vec<ObjectIdentifier> = removed
                .iter()
                .filter(|(p, _)| *p == page)
                .flat_map(|(_, m)| [Some(m.id), m.popup])
                .flatten()
                .collect();

            let annots = self.annotations(raw_page, &gone, &back, &new_refs)?;
            let body = self.copy(raw_page.data())?;
            let body =
                replace_entry(&body, "Annots", &annots).ok_or("No se pudo modificar la página.")?;
            self.objects
                .insert(page_id.obj_number, (page_id.gen_number, body));
        }
        Ok(self.write())
    }

    /// Lista `/Annots` nueva: lo que había, menos lo quitado, más lo agregado.
    fn annotations(
        &self,
        page: &Dict<'_>,
        gone: &[ObjectIdentifier],
        back: &[ObjectIdentifier],
        new_refs: &[u32],
    ) -> Result<Vec<u8>, String> {
        let mut out = b"[".to_vec();
        if let Some(array) = page.get::<Array<'_>>("Annots") {
            let raw = self.copy(array.data())?;
            let items = array_items(&raw).ok_or("No se pudieron leer las anotaciones.")?;
            for (range, item) in items.into_iter().zip(array.raw_iter()) {
                let id = match item {
                    MaybeRef::Ref(r) => Some(ObjectIdentifier::from(r)),
                    MaybeRef::NotRef(_) => None,
                };
                if id.is_none_or(|id| !gone.contains(&id)) {
                    out.extend_from_slice(&raw[range]);
                    out.push(b' ');
                }
            }
        }
        for id in back {
            out.extend_from_slice(format!("{} {} R ", id.obj_number, id.gen_number).as_bytes());
        }
        for id in new_refs {
            out.extend_from_slice(format!("{id} 0 R ").as_bytes());
        }
        out.push(b']');
        Ok(out)
    }

    fn add_annotation(&mut self, highlight: &Highlight, page: ObjectIdentifier) -> u32 {
        let pdf_page = &self.doc.pdf.pages()[highlight.page];
        let to_pdf = pdf_page.initial_transform(true).to_kurbo().inverse();
        let [r, g, b] = highlight.color.map(|c| f32::from(c) / 255.0);

        let mut quads = String::new();
        let mut drawing = format!("/G gs {r:.3} {g:.3} {b:.3} rg\n");
        let mut area: Option<Rect> = None;
        for &[x0, y0, x1, y1] in &highlight.rects {
            // Orden que esperan los lectores: arriba izq., arriba der., abajo izq., abajo der.
            let corners = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)]
                .map(|(x, y)| to_pdf * Point::new(x.into(), y.into()));
            for p in corners {
                let _ = write!(quads, "{:.3} {:.3} ", p.x, p.y);
            }
            let rect = Rect::from_points(corners[0], corners[3]);
            let _ = writeln!(
                drawing,
                "{:.3} {:.3} {:.3} {:.3} re f",
                rect.x0,
                rect.y0,
                rect.width(),
                rect.height()
            );
            area = Some(area.map_or(rect, |a| a.union(rect)));
        }
        let area = area.unwrap_or_default();
        let bbox = format!(
            "[{:.3} {:.3} {:.3} {:.3}]",
            area.x0, area.y0, area.x1, area.y1
        );

        // En un PDF cifrado el dibujo tendría que ir cifrado; se omite, y cada lector lo
        // genera a partir de /QuadPoints y /C.
        let appearance = if self.encrypted {
            String::new()
        } else {
            let id = self.new_id();
            let body = format!(
                "<< /Type /XObject /Subtype /Form /BBox {bbox} /Resources << /ExtGState \
                 << /G << /Type /ExtGState /BM /Multiply >> >> >> /Length {} >>\n\
                 stream\n{drawing}\nendstream",
                drawing.len()
            );
            self.objects.insert(id, (0, body.into_bytes()));
            format!(" /AP << /N {id} 0 R >>")
        };

        let id = self.new_id();
        let body = format!(
            "<< /Type /Annot /Subtype /Highlight /F 4 /Rect {bbox} /QuadPoints [{quads}] \
             /C [{r:.3} {g:.3} {b:.3}] /P {} {} R{appearance} >>",
            page.obj_number, page.gen_number
        );
        self.objects.insert(id, (0, body.into_bytes()));
        id
    }

    fn write(mut self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.original.len() + 64 * 1024);
        out.extend_from_slice(self.original);
        if !out.ends_with(b"\n") {
            out.push(b'\n');
        }

        // Número → (generación, posición).
        let mut table: BTreeMap<u32, (i32, usize)> = BTreeMap::new();
        for (&id, (generation, body)) in &self.objects {
            table.insert(id, (*generation, out.len()));
            out.extend_from_slice(format!("{id} {generation} obj\n").as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }

        let start = if self.xref_stream {
            let id = self.new_id();
            let start = out.len();
            table.insert(id, (0, start));
            let mut index = String::new();
            let mut data = Vec::new();
            for (id, (generation, offset)) in &table {
                let _ = write!(index, "{id} 1 ");
                data.push(1);
                data.extend_from_slice(&(*offset as u64).to_be_bytes());
                data.extend_from_slice(&(*generation as u16).to_be_bytes());
            }
            let size = self.next_id;
            out.extend_from_slice(
                format!(
                    "{id} 0 obj\n<< /Type /XRef /Size {size} /W [1 8 2] /Index [{index}] \
                     /Prev {}{} /Length {} >>\nstream\n",
                    self.previous,
                    self.trailer,
                    data.len()
                )
                .as_bytes(),
            );
            out.extend_from_slice(&data);
            out.extend_from_slice(b"\nendstream\nendobj\n");
            start
        } else {
            let start = out.len();
            let mut text = "xref\n".to_owned();
            for (id, (generation, offset)) in &table {
                // Cada entrada mide exactamente 20 bytes.
                let _ = write!(text, "{id} 1\n{offset:010} {generation:05} n \n");
            }
            let _ = write!(
                text,
                "trailer\n<< /Size {} /Prev {}{} >>\n",
                self.next_id, self.previous, self.trailer
            );
            out.extend_from_slice(text.as_bytes());
            start
        };
        out.extend_from_slice(format!("startxref\n{start}\n%%EOF\n").as_bytes());
        out
    }
}

// --- Lectura mínima de la sintaxis PDF ---------------------------------------------------

fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
    data.windows(needle.len()).position(|w| w == needle)
}

fn rfind(data: &[u8], needle: &[u8]) -> Option<usize> {
    data.windows(needle.len()).rposition(|w| w == needle)
}

/// Recorre objetos sin interpretarlos: solo averigua dónde empieza y termina cada uno.
struct Scanner<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Scanner<'a> {
    fn new(data: &'a [u8], at: usize) -> Self {
        Self { data, at }
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while let Some(b) = self.peek() {
            if b == b'%' {
                while self.peek().is_some_and(|b| b != b'\n' && b != b'\r') {
                    self.at += 1;
                }
            } else if b.is_ascii_whitespace() || b == 0 {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    /// Avanza hasta el próximo separador y devuelve lo recorrido.
    fn word(&mut self) -> &'a [u8] {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|b| !b.is_ascii_whitespace() && b != 0 && !b"()<>[]{}/%".contains(&b))
        {
            self.at += 1;
        }
        &self.data[start..self.at]
    }

    fn integer(&mut self) -> Option<u64> {
        self.skip_space();
        std::str::from_utf8(self.word()).ok()?.parse().ok()
    }

    /// Salta un objeto completo y devuelve el tramo que ocupa.
    fn object(&mut self, depth: usize) -> Option<Range<usize>> {
        if depth > 64 {
            return None;
        }
        self.skip_space();
        let start = self.at;
        match self.peek()? {
            b'/' => {
                self.at += 1;
                self.word();
            }
            b'(' => {
                let mut level = 0;
                loop {
                    match self.peek()? {
                        b'\\' => self.at += 1,
                        b'(' => level += 1,
                        b')' => level -= 1,
                        _ => {}
                    }
                    self.at += 1;
                    if level == 0 {
                        break;
                    }
                }
            }
            b'<' if self.data.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                loop {
                    self.skip_space();
                    if self.data[self.at..].starts_with(b">>") {
                        self.at += 2;
                        break;
                    }
                    self.object(depth + 1)?;
                }
            }
            b'<' => {
                while self.peek()? != b'>' {
                    self.at += 1;
                }
                self.at += 1;
            }
            b'[' => {
                self.at += 1;
                loop {
                    self.skip_space();
                    if self.peek()? == b']' {
                        self.at += 1;
                        break;
                    }
                    self.object(depth + 1)?;
                }
            }
            _ => {
                let word = self.word();
                if word.is_empty() {
                    return None;
                }
                // ¿Es una referencia "12 0 R"?
                if word.iter().all(u8::is_ascii_digit) {
                    let end = self.at;
                    let is_ref = self.integer().is_some() && {
                        self.skip_space();
                        self.word() == b"R"
                    };
                    if !is_ref {
                        self.at = end;
                    }
                }
            }
        }
        Some(start..self.at)
    }
}

/// Claves de un diccionario y tramo que ocupa cada valor.
fn dict_entries(data: &[u8]) -> Option<Vec<(String, Range<usize>)>> {
    let mut scanner = Scanner::new(data, 0);
    scanner.skip_space();
    if !data[scanner.at..].starts_with(b"<<") {
        return None;
    }
    scanner.at += 2;
    let mut out = Vec::new();
    loop {
        scanner.skip_space();
        if data[scanner.at..].starts_with(b">>") {
            return Some(out);
        }
        if scanner.peek()? != b'/' {
            return None;
        }
        scanner.at += 1;
        let key = String::from_utf8_lossy(scanner.word()).into_owned();
        out.push((key, scanner.object(0)?));
    }
}

/// Tramos de cada elemento de una lista. hayro la entrega sin los corchetes.
fn array_items(data: &[u8]) -> Option<Vec<Range<usize>>> {
    let mut scanner = Scanner::new(data, 0);
    let mut out = Vec::new();
    loop {
        scanner.skip_space();
        if scanner.peek().is_none() {
            return Some(out);
        }
        out.push(scanner.object(0)?);
    }
}

/// Cambia (o agrega) una clave, dejando el resto igual byte por byte.
fn replace_entry(dict: &[u8], key: &str, value: &[u8]) -> Option<Vec<u8>> {
    let existing = dict_entries(dict)?.into_iter().find(|(k, _)| k == key);
    let mut out = Vec::with_capacity(dict.len() + value.len() + 16);
    if let Some((_, range)) = existing {
        out.extend_from_slice(&dict[..range.start]);
        out.push(b' ');
        out.extend_from_slice(value);
        out.push(b' ');
        out.extend_from_slice(&dict[range.end..]);
    } else {
        let start = find(dict, b"<<")? + 2;
        out.extend_from_slice(&dict[..start]);
        out.extend_from_slice(format!(" /{key} ").as_bytes());
        out.extend_from_slice(value);
        out.push(b' ');
        out.extend_from_slice(&dict[start..]);
    }
    Some(out)
}

fn has_strings(data: &[u8]) -> bool {
    data.contains(&b'(')
        || data.iter().enumerate().any(|(i, &b)| {
            b == b'<' && data.get(i + 1) != Some(&b'<') && (i == 0 || data[i - 1] != b'<')
        })
}

/// Pasa un valor del "trailer" a ASCII: los textos binarios `(…)` se escriben `<hex>`.
fn to_ascii(raw: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] != b'(' {
            out.push(char::from(raw[i]));
            i += 1;
            continue;
        }
        let end = Scanner::new(raw, i).object(0).map_or(raw.len(), |r| r.end);
        out.push('<');
        for b in unescape(&raw[i + 1..end.saturating_sub(1).max(i + 1)]) {
            let _ = write!(out, "{b:02X}");
        }
        out.push('>');
        i = end;
    }
    out
}

/// Contenido de un texto literal, sin las barras de escape.
fn unescape(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let b = raw[i];
        i += 1;
        if b == b'\r' {
            // Un fin de línea dentro del texto vale siempre "\n".
            if raw.get(i) == Some(&b'\n') {
                i += 1;
            }
            out.push(b'\n');
            continue;
        }
        if b != b'\\' {
            out.push(b);
            continue;
        }
        let Some(&e) = raw.get(i) else { break };
        i += 1;
        match e {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'\r' => i += usize::from(raw.get(i) == Some(&b'\n')),
            b'\n' => {}
            b'0'..=b'7' => {
                let mut value = u32::from(e - b'0');
                for _ in 0..2 {
                    match raw.get(i) {
                        Some(&d @ b'0'..=b'7') => {
                            value = value * 8 + u32::from(d - b'0');
                            i += 1;
                        }
                        _ => break,
                    }
                }
                out.push(value as u8);
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separa_las_claves_de_un_diccionario() {
        let dict =
            b"<</Type/Page /Annots[1 0 R 2 0 R]/T (a\\)>>(b)) % fin >>\n/R 9 0 R/N 90/H<41>>>";
        let entries = dict_entries(dict).unwrap();
        let get = |k: &str| {
            let (_, r) = entries.iter().find(|(key, _)| key == k).unwrap();
            std::str::from_utf8(&dict[r.clone()]).unwrap()
        };
        assert_eq!(get("Type"), "/Page");
        assert_eq!(get("Annots"), "[1 0 R 2 0 R]");
        assert_eq!(get("T"), "(a\\)>>(b))");
        assert_eq!((get("R"), get("N"), get("H")), ("9 0 R", "90", "<41>"));

        let new = replace_entry(dict, "Annots", b"[3 0 R]").unwrap();
        assert_eq!(dict_entries(&new).unwrap().len(), entries.len());
        assert!(find(&new, b"[3 0 R]").is_some() && find(&new, b"1 0 R").is_none());
        let new = replace_entry(b"<< /A 1 >>", "Annots", b"[]").unwrap();
        assert_eq!(dict_entries(&new).unwrap().len(), 2);
    }

    #[test]
    fn el_id_binario_pasa_a_hexadecimal() {
        assert_eq!(to_ascii(b"[(\\101\xFF\\)\\n) <0A>]"), "[<41FF290A> <0A>]");
    }

    #[test]
    fn detecta_textos() {
        assert!(!has_strings(b"<< /A << /B 1 >> >>"));
        assert!(has_strings(b"<< /A <41> >>") && has_strings(b"<< /A (x) >>"));
    }
}
