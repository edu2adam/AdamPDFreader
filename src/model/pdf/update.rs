//! Modificar un PDF sin reescribirlo.
//!
//! Se usa una "actualización incremental" (PDF 32000-1, 7.5.6): los bytes originales quedan
//! intactos y al final se agregan los objetos nuevos. Así no se puede perder nada del
//! documento.

use super::Document;
use hayro::hayro_syntax::object::{Array, Dict, MaybeRef, Object, ObjectIdentifier};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::ops::Range;

/// Cambios que se van juntando para agregar al final del archivo.
pub struct Update<'a> {
    pub doc: &'a Document,
    original: &'a [u8],
    /// Posición de la tabla de objetos vigente.
    previous: usize,
    /// Si esa tabla es del tipo comprimido (PDF 1.5+), la nueva también debe serlo.
    xref_stream: bool,
    /// Entradas del "trailer" que hay que conservar.
    trailer: String,
    pub encrypted: bool,
    next_id: u32,
    /// Objetos nuevos o reemplazados.
    objects: BTreeMap<u32, (i32, Vec<u8>)>,
}

impl<'a> Update<'a> {
    pub fn new(doc: &'a Document) -> Result<Self, String> {
        let original: &[u8] = doc.pdf.data().as_ref();
        let damaged = || {
            "El PDF tiene la estructura interna dañada: se puede leer, pero no modificar."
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

    /// Los textos de un PDF cifrado también tienen que ir cifrados, y eso no se admite.
    pub fn allow_texts(&self) -> Result<(), String> {
        if self.encrypted {
            Err(
                "Este PDF está protegido: se puede marcar y dibujar, pero no escribir \
                 textos ni poner firmas."
                    .into(),
            )
        } else {
            Ok(())
        }
    }

    /// Valor de una entrada del "trailer".
    fn trailer_entry(&self, key: &str) -> Option<Vec<u8>> {
        let dict = format!("<<{} >>", self.trailer).into_bytes();
        let (_, range) = dict_entries(&dict)?.into_iter().find(|(k, _)| k == key)?;
        Some(dict[range].to_vec())
    }

    /// Objeto al que apunta una entrada del "trailer".
    pub fn reference(&self, key: &str) -> Option<ObjectIdentifier> {
        let value = self.trailer_entry(key)?;
        let mut scanner = Scanner::new(&value, 0);
        let (number, generation) = (scanner.integer()?, scanner.integer()?);
        let number = u32::try_from(number).ok()?;
        Some(ObjectIdentifier::new(
            number,
            i32::try_from(generation).ok()?,
        ))
    }

    /// Identificador del documento, listo para escribirlo en otro "trailer".
    pub fn id(&self) -> Option<String> {
        String::from_utf8(self.trailer_entry("ID")?).ok()
    }

    /// Diccionario con los datos del cifrado, sin interpretar.
    pub fn encryption(&self) -> Option<Vec<u8>> {
        if let Some(id) = self.reference("Encrypt") {
            let dict = self.doc.pdf.xref().get::<Dict<'_>>(id)?;
            return Some(dict.data().to_vec());
        }
        self.trailer_entry("Encrypt")
    }

    /// Primer valor de /ID, en hexadecimal.
    pub fn first_id(&self) -> String {
        let Some((_, id)) = self.trailer.split_once("/ID") else {
            return String::new();
        };
        let id = id.split_once('<').and_then(|(_, id)| id.split_once('>'));
        id.map_or("", |(id, _)| id.trim()).to_ascii_uppercase()
    }

    pub fn new_id(&mut self) -> u32 {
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

    /// Agrega un objeto nuevo y devuelve su número.
    pub fn add(&mut self, body: Vec<u8>) -> u32 {
        let id = self.new_id();
        self.objects.insert(id, (0, body));
        id
    }

    /// Reemplaza un objeto existente.
    pub fn replace(&mut self, id: ObjectIdentifier, body: Vec<u8>) {
        self.objects.insert(id.obj_number, (id.gen_number, body));
    }

    /// Contenido de un diccionario con los cambios que ya se le hicieron.
    pub fn dict(&self, dict: &Dict<'_>) -> Result<Vec<u8>, String> {
        match dict
            .obj_id()
            .and_then(|id| self.objects.get(&id.obj_number))
        {
            Some((_, body)) => Ok(body.clone()),
            None => self.copy(dict.data()),
        }
    }

    /// Copia bytes de un objeto existente. En un PDF cifrado, los textos de los objetos
    /// comprimidos no se pueden mover tal cual, porque quedarían sin cifrar.
    pub fn copy(&self, raw: &[u8]) -> Result<Vec<u8>, String> {
        let from_file = self.original.as_ptr_range().contains(&raw.as_ptr());
        if self.encrypted && !from_file && has_strings(raw) {
            return Err("El cifrado de este PDF no permite guardar cambios.".into());
        }
        Ok(raw.to_vec())
    }

    /// Lista `/Annots` nueva: lo que había, menos lo quitado, más lo agregado.
    pub fn annotations(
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

    pub fn write(mut self) -> Vec<u8> {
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
pub fn dict_entries(data: &[u8]) -> Option<Vec<(String, Range<usize>)>> {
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
pub fn array_items(data: &[u8]) -> Option<Vec<Range<usize>>> {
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

/// Una instrucción del contenido de una página: los datos y, al final, qué hacer con ellos.
pub struct Instruction {
    pub operands: Vec<Range<usize>>,
    pub operator: Range<usize>,
}

impl Instruction {
    pub fn range(&self) -> Range<usize> {
        let first = self.operands.first().unwrap_or(&self.operator);
        first.start..self.operator.end
    }
}

/// Separa el contenido de una página en instrucciones. `None` si tiene algo que no se entiende.
pub fn instructions(data: &[u8]) -> Option<Vec<Instruction>> {
    let mut scanner = Scanner::new(data, 0);
    let mut out = Vec::new();
    let mut operands = Vec::new();
    loop {
        scanner.skip_space();
        let Some(first) = scanner.peek() else {
            return Some(out);
        };
        let range = scanner.object(0)?;
        let is_operator = (first.is_ascii_alphabetic() || matches!(first, b'\'' | b'"'))
            && !matches!(&data[range.clone()], b"true" | b"false" | b"null");
        if !is_operator {
            operands.push(range);
            continue;
        }
        let mut operator = range;
        if &data[operator.clone()] == b"BI" {
            operator.end = inline_image_end(data, operator.end)?;
            scanner.at = operator.end;
        }
        out.push(Instruction {
            operands: std::mem::take(&mut operands),
            operator,
        });
    }
}

/// Dónde termina una imagen escrita dentro del contenido, que empieza en `BI`.
fn inline_image_end(data: &[u8], start: usize) -> Option<usize> {
    let mut scanner = Scanner::new(data, start);
    loop {
        let item = scanner.object(0)?;
        if &data[item] == b"ID" {
            break;
        }
    }
    let mut at = scanner.at + 1;
    loop {
        at += find(data.get(at..)?, b"EI")?;
        let after = data.get(at + 2..).unwrap_or_default();
        let ends = after.first().is_none_or(u8::is_ascii_whitespace)
            && data[at - 1].is_ascii_whitespace()
            && after.iter().take(16).all(|b| b.is_ascii());
        at += 2;
        if ends {
            return Some(at);
        }
    }
}

/// Cambia (o agrega) una clave, dejando el resto igual byte por byte.
pub fn replace_entry(dict: &[u8], key: &str, value: &[u8]) -> Option<Vec<u8>> {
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

/// Quita una clave, si está.
pub fn remove_entry(dict: &[u8], key: &str) -> Option<Vec<u8>> {
    let mut out = dict.to_vec();
    if let Some((_, range)) = dict_entries(dict)?.into_iter().find(|(k, _)| k == key) {
        let start = rfind(&dict[..range.start], b"/")?;
        out.drain(start..range.end);
    }
    Some(out)
}

/// Escribe un texto como "text string" de PDF.
pub fn text_string(text: &str) -> String {
    let mut out = "<FEFF".to_owned();
    for unit in text.encode_utf16() {
        let _ = write!(out, "{unit:04X}");
    }
    out.push('>');
    out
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

/// Contenido de un texto, esté escrito como `(…)` o como `<hex>`.
pub fn string_bytes(raw: &[u8]) -> Vec<u8> {
    let raw = raw.trim_ascii();
    if let Some(text) = raw.strip_prefix(b"(") {
        return unescape(text.strip_suffix(b")").unwrap_or(text));
    }
    let digits = raw.iter().filter_map(|&b| char::from(b).to_digit(16));
    let digits: Vec<u8> = digits.map(|d| d as u8).collect();
    let bytes = digits.chunks(2);
    bytes
        .map(|d| d[0] << 4 | d.get(1).copied().unwrap_or(0))
        .collect()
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
    fn quita_una_clave() {
        let dict = b"<</A/B/RC(x /A y)/C[1 2]>>";
        let new = remove_entry(dict, "RC").unwrap();
        assert_eq!(new, b"<</A/B/C[1 2]>>");
        assert_eq!(remove_entry(dict, "Z").unwrap(), dict);
        assert_eq!(remove_entry(dict, "A").unwrap(), b"<</RC(x /A y)/C[1 2]>>");
    }

    #[test]
    fn el_id_binario_pasa_a_hexadecimal() {
        assert_eq!(to_ascii(b"[(\\101\xFF\\)\\n) <0A>]"), "[<41FF290A> <0A>]");
    }

    #[test]
    fn separa_las_instrucciones() {
        let data = b"q 1 0 0 1 5 5 cm BT /F1 9 Tf [(a\\)) -20 <41>] TJ (x) ' T* ET\n\
                     BI /W 1 /H 1 /BPC 8 /CS /G ID \xFFEI\xFE EI Q";
        let list = instructions(data).unwrap();
        let names: Vec<&[u8]> = list.iter().map(|i| &data[i.operator.clone()]).collect();
        assert_eq!(
            names[..8],
            [&b"q"[..], b"cm", b"BT", b"Tf", b"TJ", b"'", b"T*", b"ET"]
        );
        assert!(names[8].starts_with(b"BI") && names[8].ends_with(b"\xFE EI"));
        assert_eq!((names[9], names.len()), (&b"Q"[..], 10));
        assert_eq!(&data[list[4].operands[0].clone()], b"[(a\\)) -20 <41>]");
        assert!(instructions(b"1 0 ) Tj").is_none());
    }

    #[test]
    fn detecta_textos() {
        assert!(!has_strings(b"<< /A << /B 1 >> >>"));
        assert!(has_strings(b"<< /A <41> >>") && has_strings(b"<< /A (x) >>"));
    }
}
