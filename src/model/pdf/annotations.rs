//! Anotaciones: marcas sobre el texto, notas, dibujos, textos y firmas. Leerlas, agregarlas,
//! cambiarlas y quitarlas.
//!
//! Se guardan como anotaciones estándar, que muestra y edita cualquier otro lector.

use super::drawing::{Shape, Stroke, shapes};
use super::form::{LINE_HEIGHT, default_appearance, literal, text_width, wrap};
use super::update::{Update, remove_entry, replace_entry, text_string};
use super::{Document, decode_text};
use crate::model::signature::Picture;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_syntax::object::{Array, Dict, Name, Object, ObjectIdentifier};
use hayro::kurbo::{Affine, Point, Rect};
use std::fmt::Write;
use std::io::Write as _;
use std::sync::Arc;

/// Lado del icono de una nota, en puntos.
const NOTE_SIZE: f32 = 20.0;

/// Colores que ofrece el programa: nombre, RGB para resaltar y RGB para las líneas, que
/// con el tono del resaltador casi no se verían.
pub const COLORS: [(&str, [u8; 3], [u8; 3]); 6] = [
    ("Amarillo", [255, 226, 77], [230, 150, 0]),
    ("Verde", [142, 230, 130], [30, 150, 60]),
    ("Celeste", [130, 208, 255], [20, 110, 220]),
    ("Rosa", [255, 160, 200], [220, 40, 90]),
    ("Rojo", [255, 150, 140], [205, 20, 20]),
    ("Negro", [200, 200, 200], [0, 0, 0]),
];

/// Grosores que ofrece el programa: nombre, ancho de las líneas y tamaño de los textos.
pub const SIZES: [(&str, f32, f32); 3] = [
    ("Fino", 1.0, 10.0),
    ("Mediano", 2.5, 14.0),
    ("Grueso", 5.0, 22.0),
];

/// Espacio alrededor de los textos.
const PADDING: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Highlight,
    Underline,
    StrikeOut,
    Note,
    /// Dibujo a mano alzada.
    Ink,
    Line,
    Arrow,
    Rectangle,
    Ellipse,
    /// Texto escrito directamente sobre la página.
    FreeText,
    /// La firma del usuario. También son de esta clase los sellos de otros programas.
    Signature,
}

impl Kind {
    pub const ALL: [Self; 11] = [
        Self::Highlight,
        Self::Underline,
        Self::StrikeOut,
        Self::Note,
        Self::Ink,
        Self::Line,
        Self::Arrow,
        Self::Rectangle,
        Self::Ellipse,
        Self::FreeText,
        Self::Signature,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Highlight => "Resaltado",
            Self::Underline => "Subrayado",
            Self::StrikeOut => "Tachado",
            Self::Note => "Nota",
            Self::Ink => "Dibujo",
            Self::Line => "Línea",
            Self::Arrow => "Flecha",
            Self::Rectangle => "Rectángulo",
            Self::Ellipse => "Elipse",
            Self::FreeText => "Texto",
            Self::Signature => "Firma",
        }
    }

    /// Marca texto del documento.
    pub fn marks_text(self) -> bool {
        matches!(self, Self::Highlight | Self::Underline | Self::StrikeOut)
    }

    /// Se hace arrastrando el puntero sobre la página.
    pub fn is_drawing(self) -> bool {
        matches!(
            self,
            Self::Ink | Self::Line | Self::Arrow | Self::Rectangle | Self::Ellipse
        )
    }

    /// Se guarda en el documento apenas se agrega, para que la dibuje el motor.
    pub fn is_immediate(self) -> bool {
        matches!(self, Self::FreeText | Self::Signature)
    }

    /// Se puede mover a otro lugar de la página.
    pub fn is_movable(self) -> bool {
        self.is_drawing() || self.is_immediate()
    }

    /// Nombre del tipo de anotación en el PDF.
    pub fn subtype(self) -> &'static str {
        match self {
            Self::Highlight => "Highlight",
            Self::Underline => "Underline",
            Self::StrikeOut => "StrikeOut",
            Self::Note => "Text",
            Self::Ink => "Ink",
            Self::Line | Self::Arrow => "Line",
            Self::Rectangle => "Square",
            Self::Ellipse => "Circle",
            Self::FreeText => "FreeText",
            Self::Signature => "Stamp",
        }
    }

    fn from_subtype(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.subtype() == name)
    }

    /// Color para esta clase de anotación; `index` es la posición en [`COLORS`].
    pub fn color(self, index: usize) -> [u8; 3] {
        let (_, marker, line) = COLORS[index];
        match self {
            Self::Highlight | Self::Note => marker,
            _ => line,
        }
    }
}

/// Anotación nueva, todavía sin guardar.
#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub page: usize,
    pub kind: Kind,
    /// Un rectángulo por renglón, en espacio de página. En las notas, el del icono.
    pub rects: Vec<[f32; 4]>,
    pub color: [u8; 3],
    /// Texto de la nota, o comentario de las demás.
    pub text: String,
    /// Trazos de los dibujos, las líneas y las firmas dibujadas.
    pub strokes: Vec<Stroke>,
    /// Grosor de las líneas; en los textos, el tamaño de la letra.
    pub width: f32,
    /// Imagen de la firma. No se la vuelve a leer del PDF.
    pub picture: Option<Arc<Picture>>,
}

impl Annotation {
    pub fn new(page: usize, kind: Kind, rects: Vec<[f32; 4]>, color: [u8; 3]) -> Self {
        Self {
            page,
            kind,
            rects,
            color,
            text: String::new(),
            strokes: Vec::new(),
            width: 1.0,
            picture: None,
        }
    }

    /// Un texto con la esquina de arriba en ese punto, todavía vacío.
    pub fn free_text(page: usize, (x, y): (f32, f32), color: [u8; 3], size: f32) -> Self {
        let mut new = Self::new(page, Kind::FreeText, vec![[x, y, x, y]], color);
        new.width = size;
        new
    }

    /// La misma anotación con otro texto. En los textos sobre la página, el rectángulo se
    /// ajusta a lo escrito.
    pub fn with_text(&self, text: String, page_size: (f32, f32)) -> Self {
        let mut new = self.clone();
        new.text = text;
        if let (Kind::FreeText, Some(&[x, y, ..])) = (self.kind, self.rects.first()) {
            // Cerca del borde derecho se corre un poco, para que entre algo por renglón.
            let x = x.min(page_size.0 - 90.0).max(0.0);
            let room = page_size.0 - x - 10.0 - 2.0 * PADDING;
            let lines = wrap(&new.text, self.width, room);
            let widths = lines.iter().map(|l| text_width(l, self.width));
            let w = widths.fold(10.0, f32::max) + 2.0 * PADDING + 0.5;
            let h = lines.len() as f32 * self.width * LINE_HEIGHT + 2.0 * PADDING;
            let y = y.min(page_size.1 - h).max(0.0);
            new.rects = vec![[x, y, x + w, y + h]];
        }
        new
    }

    /// Una nota con el icono en ese punto, sin salirse de la página.
    pub fn note(doc: &Document, page: usize, (x, y): (f32, f32), color: usize) -> Self {
        let (w, h) = doc.sizes[page];
        let x = x.clamp(0.0, (w - NOTE_SIZE).max(0.0));
        let y = y.clamp(0.0, (h - NOTE_SIZE).max(0.0));
        let rect = [x, y, x + NOTE_SIZE, y + NOTE_SIZE];
        Self::new(page, Kind::Note, vec![rect], Kind::Note.color(color))
    }
}

/// Anotación que ya está en el PDF.
#[derive(Clone, Debug)]
pub struct Mark {
    pub id: ObjectIdentifier,
    popup: Option<ObjectIdentifier>,
    /// Lo mismo que si se acabara de hacer con este programa.
    pub annotation: Annotation,
    /// Trae su propio dibujo; si no, lo tiene que pintar la interfaz.
    pub has_appearance: bool,
}

impl Mark {
    /// ¿Es el resultado de haber guardado `other`? (Al guardar se redondea.)
    pub fn matches(&self, other: &Annotation) -> bool {
        let this = &self.annotation;
        let near = |a: f32, b: f32| (a - b).abs() < 0.05;
        let points = |a: &Annotation| a.strokes.iter().map(Vec::len).sum::<usize>();
        this.kind == other.kind
            && (this.color == other.color || this.kind == Kind::Signature)
            && this.text == other.text
            && this.rects.len() == other.rects.len()
            && this
                .rects
                .iter()
                .flatten()
                .zip(other.rects.iter().flatten())
                .all(|(a, b)| near(*a, *b))
            // De las firmas solo se lee dónde están.
            && (this.kind == Kind::Signature
                || !this.kind.is_movable()
                || near(this.width, other.width) && points(this) == points(other))
    }
}

/// Cambios en las anotaciones que se aplican juntos. El número es la página.
#[derive(Default)]
pub struct Changes<'a> {
    pub added: &'a [Annotation],
    pub removed: &'a [(usize, Mark)],
    /// Quitadas antes: como los objetos siguen en el archivo, alcanza con volver a
    /// nombrarlos, y recuperan todo (autor, respuestas, etc.).
    pub restored: &'a [(usize, Mark)],
    /// Las que cambian de texto o de lugar, y cómo quedan.
    pub edited: &'a [(Mark, Annotation)],
}

impl Document {
    /// Anotaciones guardadas en una página, de las clases que maneja el programa.
    pub fn marks(&self, page: usize) -> Vec<Mark> {
        let Some(pdf_page) = self.pdf.pages().get(page) else {
            return Vec::new();
        };
        let Some(annots) = pdf_page.raw().get::<Array<'_>>("Annots") else {
            return Vec::new();
        };
        let to_page = pdf_page.initial_transform(true).to_kurbo();
        annots
            .iter::<Object<'_>>()
            .filter_map(Object::into_dict)
            .filter_map(|a| read_mark(&a, page, to_page))
            .collect()
    }

    /// Bytes del documento con los cambios aplicados, ya comprobados.
    pub fn with_changes(&self, changes: &Changes<'_>) -> Result<Arc<Vec<u8>>, String> {
        let bytes = Arc::new(build(Update::new(self)?, changes)?);

        // Antes de entregar nada se vuelve a abrir el resultado y se cuentan las marcas.
        let failed = || "El PDF tiene una estructura que no permite guardar cambios.".to_owned();
        let check = self.reopen(bytes.clone()).map_err(|_| failed())?;
        if check.sizes != self.sizes {
            return Err(failed());
        }
        let Changes {
            added,
            removed,
            restored,
            ..
        } = changes;
        for page in 0..self.page_count() {
            let plus = added.iter().filter(|a| a.page == page).count()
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

fn read_mark(a: &Dict<'_>, page: usize, to_page: Affine) -> Option<Mark> {
    let mut kind = Kind::from_subtype(a.get::<Name<'_>>("Subtype")?.as_str())?;
    // Las respuestas a una nota también son de tipo /Text, pero no se ven en la página.
    let hidden = a.get::<i32>("F").unwrap_or(0) & 0b10_0010 != 0;
    if !kind.marks_text() && (hidden || a.contains_key("IRT")) {
        return None;
    }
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
    let mut rects: Vec<[f32; 4]> = Vec::new();
    if !kind.is_movable() {
        let quads = numbers("QuadPoints");
        rects.extend(quads.chunks_exact(8).map(|q| bounds(q, to_page)));
    }
    if rects.is_empty() {
        let rect = numbers("Rect");
        if rect.len() != 4 {
            return None;
        }
        rects.push(bounds(&rect, to_page));
    }
    let byte = |c: f64| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    let mut color = match numbers("C")[..] {
        [r, g, b] => [r, g, b].map(byte),
        [gray] => [byte(gray); 3],
        _ if kind.is_movable() => [0; 3],
        _ => kind.color(0),
    };

    let border = a.get::<Dict<'_>>("BS").and_then(|b| b.get::<f32>("W"));
    let mut width = border.or_else(|| numbers("Border").get(2).map(|w| *w as f32));
    let stroke = |points: &[f64]| -> Stroke {
        let points = points.chunks_exact(2);
        points
            .map(|p| to_page * Point::new(p[0], p[1]))
            .map(|p| [p.x as f32, p.y as f32])
            .collect()
    };
    let mut strokes = Vec::new();
    match kind {
        Kind::Ink => {
            let list = a.get::<Array<'_>>("InkList")?;
            for line in list.iter::<Array<'_>>() {
                let points: Vec<f64> = line.iter::<f32>().map(f64::from).collect();
                strokes.push(stroke(&points));
            }
        }
        Kind::Line => {
            strokes.push(stroke(&numbers("L")));
            if let Some(ends) = a.get::<Array<'_>>("LE") {
                let ends: Vec<bool> = ends
                    .iter::<Name<'_>>()
                    .map(|n| n.as_str().contains("Arrow"))
                    .collect();
                if ends.contains(&true) {
                    kind = Kind::Arrow;
                }
                if ends == [true, false] {
                    strokes[0].reverse();
                }
            }
        }
        Kind::FreeText => {
            // Acá /C es el color del fondo; el de las letras está en la apariencia.
            let da = a.get::<Object<'_>>("DA").and_then(Object::into_string);
            let da = da.map(|s| decode_text(s.as_bytes())).unwrap_or_default();
            let (size, ink) = default_appearance(&da);
            width = Some(if size > 0.0 { size } else { 12.0 });
            let ink: Vec<f64> = ink.split(' ').filter_map(|n| n.parse().ok()).collect();
            color = match ink[..] {
                [r, g, b] => [r, g, b].map(byte),
                [gray] => [byte(gray); 3],
                _ => [0; 3],
            };
        }
        _ => {}
    }
    let text = a
        .get::<Object<'_>>("Contents")
        .and_then(Object::into_string)
        .map(|s| {
            decode_text(s.as_bytes())
                .replace("\r\n", "\n")
                .replace('\r', "\n")
        })
        .unwrap_or_default();
    Some(Mark {
        id: a.obj_id()?,
        popup: a.get_ref("Popup").map(ObjectIdentifier::from),
        annotation: Annotation {
            page,
            kind,
            rects,
            color,
            text,
            strokes,
            width: width.unwrap_or(1.0),
            picture: None,
        },
        has_appearance: a.contains_key("AP"),
    })
}

fn bounds(coordinates: &[f64], to_page: Affine) -> [f32; 4] {
    let mut points = coordinates
        .chunks_exact(2)
        .map(|p| to_page * Point::new(p[0], p[1]));
    let first = points.next().unwrap_or_default();
    let r = points.fold(Rect::from_points(first, first), |r, p| r.union_pt(p));
    [r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32]
}

fn build(mut update: Update<'_>, changes: &Changes<'_>) -> Result<Vec<u8>, String> {
    let doc = update.doc;
    for (mark, new) in changes.edited {
        let annots = doc.pdf.pages()[mark.annotation.page]
            .raw()
            .get::<Array<'_>>("Annots");
        let dict = annots
            .iter()
            .flat_map(|a| a.iter::<Object<'_>>())
            .filter_map(Object::into_dict)
            .find(|d| d.obj_id() == Some(mark.id))
            .ok_or("No se encontró la nota dentro del PDF.")?;
        let mut body = update.dict(&dict)?;
        let mut set = |key: &str, value: &str| {
            body = replace_entry(&body, key, value.as_bytes())
                .ok_or("No se pudo modificar la anotación.")?;
            Ok::<(), String>(())
        };
        let old = &mark.annotation;
        let new_text = new.text != old.text;
        if new_text {
            update.allow_texts()?;
            set("Contents", &text_string(&new.text))?;
            if new.kind == Kind::FreeText {
                let drawing = text_drawing(&mut update, new);
                set("AP", &format!("<< /N {drawing} 0 R >>"))?;
            }
        }
        if new.rects != old.rects {
            // Si trae su propio dibujo, los lectores lo acomodan solos al rectángulo nuevo.
            let to_pdf = to_pdf(doc, new.page);
            set("Rect", &rect_text(area(new, to_pdf)))?;
            for (key, value) in geometry(new, to_pdf) {
                set(key, &value)?;
            }
        }
        if new_text {
            // Es el mismo texto con formato: si quedara, otros lectores mostrarían el viejo.
            body = remove_entry(&body, "RC").ok_or("No se pudo modificar la anotación.")?;
        }
        update.replace(mark.id, body);
    }

    let mut pages: Vec<usize> = changes.added.iter().map(|a| a.page).collect();
    let moved = changes.removed.iter().chain(changes.restored);
    pages.extend(moved.map(|(page, _)| *page));
    pages.sort_unstable();
    pages.dedup();
    for page in pages {
        let raw_page = doc.pdf.pages()[page].raw();
        let page_id = raw_page
            .obj_id()
            .ok_or("No se pudo ubicar la página dentro del PDF.")?;

        let mut new_refs = Vec::new();
        for annotation in changes.added.iter().filter(|a| a.page == page) {
            new_refs.push(add_annotation(&mut update, annotation, page_id)?);
        }
        let ids = |list: &[(usize, Mark)]| -> Vec<ObjectIdentifier> {
            list.iter()
                .filter(|(p, _)| *p == page)
                .flat_map(|(_, m)| [Some(m.id), m.popup])
                .flatten()
                .collect()
        };
        let annots = update.annotations(
            raw_page,
            &ids(changes.removed),
            &ids(changes.restored),
            &new_refs,
        )?;
        let body = update.dict(raw_page)?;
        let body =
            replace_entry(&body, "Annots", &annots).ok_or("No se pudo modificar la página.")?;
        update.replace(page_id, body);
    }
    Ok(update.write())
}

/// Del espacio de página al del PDF.
pub(super) fn to_pdf(doc: &Document, page: usize) -> Affine {
    let page = &doc.pdf.pages()[page];
    page.initial_transform(true).to_kurbo().inverse()
}

fn rgb(color: [u8; 3]) -> String {
    let [r, g, b] = color.map(|c| f32::from(c) / 255.0);
    format!("{r:.3} {g:.3} {b:.3}")
}

fn rect_text(r: Rect) -> String {
    format!("[{:.3} {:.3} {:.3} {:.3}]", r.x0, r.y0, r.x1, r.y1)
}

/// Esquinas en el orden que esperan los lectores: arriba izq., arriba der., abajo izq.,
/// abajo der.
fn corners([x0, y0, x1, y1]: [f32; 4], to_pdf: Affine) -> [Point; 4] {
    [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| to_pdf * Point::new(x.into(), y.into()))
}

pub(super) fn rect_from(rect: [f32; 4], to_pdf: Affine) -> Rect {
    let corners = corners(rect, to_pdf);
    Rect::from_points(corners[0], corners[3])
}

/// Lo que ocupa la anotación entera.
fn area(annotation: &Annotation, to_pdf: Affine) -> Rect {
    let rects = annotation.rects.iter().map(|&r| rect_from(r, to_pdf));
    rects.reduce(|a, b| a.union(b)).unwrap_or_default()
}

fn points_text(points: &[[f32; 2]], to_pdf: Affine) -> String {
    let mut out = String::new();
    for &[x, y] in points {
        let p = to_pdf * Point::new(x.into(), y.into());
        let _ = write!(out, "{:.3} {:.3} ", p.x, p.y);
    }
    out
}

/// Entradas del diccionario que dicen por dónde pasa cada cosa.
fn geometry(annotation: &Annotation, to_pdf: Affine) -> Vec<(&'static str, String)> {
    match annotation.kind {
        kind if kind.marks_text() => {
            let mut quads = String::new();
            for p in annotation.rects.iter().flat_map(|&r| corners(r, to_pdf)) {
                let _ = write!(quads, "{:.3} {:.3} ", p.x, p.y);
            }
            vec![("QuadPoints", format!("[{quads}]"))]
        }
        Kind::Ink => {
            let lines = annotation.strokes.iter();
            let lines: Vec<String> = lines
                .map(|s| format!("[{}]", points_text(s, to_pdf)))
                .collect();
            vec![("InkList", format!("[{}]", lines.concat()))]
        }
        Kind::Line | Kind::Arrow => {
            let points = annotation.strokes.first().map_or(&[][..], Vec::as_slice);
            vec![("L", format!("[{}]", points_text(points, to_pdf)))]
        }
        _ => Vec::new(),
    }
}

/// Objeto con un dibujo, que no se interpreta fuera de `bbox`.
fn form(update: &mut Update<'_>, bbox: &str, resources: &str, drawing: &str) -> u32 {
    let body = format!(
        "<< /Type /XObject /Subtype /Form /BBox {bbox} /Resources << {resources} >> /Length {} \
         >>\nstream\n{drawing}\nendstream",
        drawing.len()
    );
    update.add(body.into_bytes())
}

/// Lo mismo, para dibujos que se escriben derechos y con el origen abajo a la izquierda,
/// aunque la página esté girada.
pub(super) fn upright_form(
    update: &mut Update<'_>,
    annotation: &Annotation,
    resources: &str,
    drawing: &str,
) -> u32 {
    let [x0, y0, x1, y1] = annotation.rects.first().copied().unwrap_or_default();
    let [a, b, c, d, ..] = to_pdf(update.doc, annotation.page).as_coeffs();
    let bbox = format!(
        "[0 0 {:.3} {:.3}] /Matrix [{a:.5} {b:.5} {:.5} {:.5} 0 0]",
        x1 - x0,
        y1 - y0,
        -c,
        -d
    );
    form(update, &bbox, resources, drawing)
}

/// Dibujo de un texto escrito sobre la página.
fn text_drawing(update: &mut Update<'_>, annotation: &Annotation) -> u32 {
    let [x0, y0, x1, y1] = annotation.rects.first().copied().unwrap_or_default();
    let size = annotation.width;
    let mut drawing = format!("BT /Helv {size:.3} Tf {} rg\n", rgb(annotation.color));
    // Un poco más ancho que el lugar, para que el redondeo no corte un renglón justo.
    let lines = wrap(&annotation.text, size, x1 - x0 - 2.0 * PADDING + 0.1);
    let step = size * LINE_HEIGHT;
    let first = y1 - y0 - PADDING - size * 0.88;
    for (i, line) in lines.iter().enumerate() {
        let (x, y) = if i == 0 {
            (PADDING, first)
        } else {
            (0.0, -step)
        };
        let _ = writeln!(drawing, "{x:.3} {y:.3} Td {} Tj", literal(line));
    }
    drawing.push_str("ET");
    let font = "/Font << /Helv << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding \
                /WinAnsiEncoding >> >>";
    upright_form(update, annotation, font, &drawing)
}

fn deflate(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    let done = encoder.write_all(data).and_then(|()| encoder.finish());
    done.map_err(|e| e.to_string())
}

/// Dibujo de una firma hecha con una imagen.
fn picture_drawing(
    update: &mut Update<'_>,
    annotation: &Annotation,
    picture: &Picture,
) -> Result<u32, String> {
    let mut image = |space: &str, extra: String, samples: Vec<u8>| -> Result<u32, String> {
        let data = deflate(&samples)?;
        let mut body = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /{space} \
             /BitsPerComponent 8 /Filter /FlateDecode{extra} /Length {} >>\nstream\n",
            picture.width,
            picture.height,
            data.len()
        )
        .into_bytes();
        body.extend(data);
        body.extend_from_slice(b"\nendstream");
        Ok(update.add(body))
    };
    let pixels = || picture.rgba.chunks_exact(4);
    let mask = image(
        "DeviceGray",
        String::new(),
        pixels().map(|p| p[3]).collect(),
    )?;
    let colors = pixels().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let id = image("DeviceRGB", format!(" /SMask {mask} 0 R"), colors)?;
    let [x0, y0, x1, y1] = annotation.rects.first().copied().unwrap_or_default();
    let drawing = format!("q {:.3} 0 0 {:.3} 0 0 cm /Firma Do Q", x1 - x0, y1 - y0);
    let resources = format!("/XObject << /Firma {id} 0 R >>");
    Ok(upright_form(update, annotation, &resources, &drawing))
}

/// Dibujo de todas las demás.
fn shapes_drawing(update: &mut Update<'_>, annotation: &Annotation, to_pdf: Affine) -> u32 {
    let mut drawing = String::new();
    for shape in shapes(annotation) {
        match shape {
            Shape::Block {
                rect,
                color,
                multiply,
            } => {
                let r = rect_from(rect, to_pdf);
                let state = if multiply { "/G" } else { "/N" };
                let _ = writeln!(
                    drawing,
                    "{state} gs {} rg {:.3} {:.3} {:.3} {:.3} re f",
                    rgb(color),
                    r.x0,
                    r.y0,
                    r.width(),
                    r.height()
                );
            }
            Shape::Line {
                points,
                color,
                width,
            } => {
                let _ = write!(drawing, "{} RG {width:.3} w 1 J 1 j ", rgb(color));
                // Un punto solo se dibuja como una línea que no va a ningún lado.
                let points = if let [only] = points[..] {
                    vec![only, only]
                } else {
                    points
                };
                for (i, point) in points.iter().enumerate() {
                    let point = points_text(&[*point], to_pdf);
                    drawing.push_str(&point);
                    drawing.push_str(if i == 0 { "m " } else { "l " });
                }
                drawing.push_str("S\n");
            }
        }
    }
    let bbox = rect_text(area(annotation, to_pdf));
    let states = "/ExtGState << /G << /Type /ExtGState /BM /Multiply >> /N << /Type /ExtGState \
                  /BM /Normal >> >>";
    form(update, &bbox, states, &drawing)
}

fn add_annotation(
    update: &mut Update<'_>,
    annotation: &Annotation,
    page: ObjectIdentifier,
) -> Result<u32, String> {
    let to_pdf = to_pdf(update.doc, annotation.page);
    if annotation.kind.is_immediate() {
        update.allow_texts()?;
    }
    // En un PDF cifrado el dibujo tendría que ir cifrado; se omite, y cada lector lo
    // genera a partir de los demás datos.
    let appearance = if update.encrypted {
        String::new()
    } else {
        let id = match (annotation.kind, &annotation.picture) {
            (Kind::FreeText, _) => text_drawing(update, annotation),
            (_, Some(picture)) => picture_drawing(update, annotation, picture)?,
            _ => shapes_drawing(update, annotation, to_pdf),
        };
        format!(" /AP << /N {id} 0 R >>")
    };

    let color = rgb(annotation.color);
    let mut extra = String::new();
    for (key, value) in geometry(annotation, to_pdf) {
        let _ = write!(extra, " /{key} {value}");
    }
    match annotation.kind {
        Kind::Note => extra.push_str(" /Name /Comment"),
        Kind::FreeText => {
            let size = annotation.width;
            let _ = write!(extra, " /DA (/Helv {size:.3} Tf {color} rg) /BS << /W 0 >>");
        }
        Kind::Signature => extra.push_str(" /Name /Firma"),
        kind if kind.is_drawing() => {
            let _ = write!(extra, " /BS << /W {:.3} >>", annotation.width);
        }
        _ => {}
    }
    if annotation.kind == Kind::Arrow {
        extra.push_str(" /LE [/None /OpenArrow]");
    }
    // En los textos este sería el color del fondo.
    if annotation.kind != Kind::FreeText {
        let _ = write!(extra, " /C [{color}]");
    }
    if !annotation.text.is_empty() {
        update.allow_texts()?;
        let _ = write!(extra, " /Contents {}", text_string(&annotation.text));
    }
    Ok(update.add(
        format!(
            "<< /Type /Annot /Subtype /{} /F 4 /Rect {}{extra} /P {} {} R{appearance} >>",
            annotation.kind.subtype(),
            rect_text(area(annotation, to_pdf)),
            page.obj_number,
            page.gen_number
        )
        .into_bytes(),
    ))
}
