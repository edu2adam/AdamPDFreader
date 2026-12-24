//! Anotaciones: resaltado, subrayado, tachado y notas. Leerlas, agregarlas y quitarlas.
//!
//! Se guardan como anotaciones estándar, que muestra y edita cualquier otro lector.

use super::update::{Update, remove_entry, replace_entry, text_string};
use super::{Document, decode_text};
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_syntax::object::{Array, Dict, Name, Object, ObjectIdentifier};
use hayro::kurbo::{Affine, Point, Rect};
use std::fmt::Write;
use std::sync::Arc;

/// Lado del icono de una nota, en puntos.
const NOTE_SIZE: f32 = 20.0;

/// Colores que ofrece el programa: nombre, RGB para resaltar y RGB para las líneas, que
/// con el tono del resaltador casi no se verían.
pub const COLORS: [(&str, [u8; 3], [u8; 3]); 4] = [
    ("Amarillo", [255, 226, 77], [230, 150, 0]),
    ("Verde", [142, 230, 130], [30, 150, 60]),
    ("Celeste", [130, 208, 255], [20, 110, 220]),
    ("Rosa", [255, 160, 200], [220, 40, 90]),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Highlight,
    Underline,
    StrikeOut,
    Note,
}

impl Kind {
    pub const ALL: [Self; 4] = [
        Self::Highlight,
        Self::Underline,
        Self::StrikeOut,
        Self::Note,
    ];

    /// Nombre del tipo de anotación en el PDF.
    pub fn subtype(self) -> &'static str {
        match self {
            Self::Highlight => "Highlight",
            Self::Underline => "Underline",
            Self::StrikeOut => "StrikeOut",
            Self::Note => "Text",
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
            Self::Underline | Self::StrikeOut => line,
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
}

impl Annotation {
    /// Una nota con el icono en ese punto, sin salirse de la página.
    pub fn note(doc: &Document, page: usize, (x, y): (f32, f32), color: usize) -> Self {
        let (w, h) = doc.sizes[page];
        let x = x.clamp(0.0, (w - NOTE_SIZE).max(0.0));
        let y = y.clamp(0.0, (h - NOTE_SIZE).max(0.0));
        Self {
            page,
            kind: Kind::Note,
            rects: vec![[x, y, x + NOTE_SIZE, y + NOTE_SIZE]],
            color: Kind::Note.color(color),
            text: String::new(),
        }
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
        this.kind == other.kind
            && this.color == other.color
            && this.text == other.text
            && this.rects.len() == other.rects.len()
            && this
                .rects
                .iter()
                .flatten()
                .zip(other.rects.iter().flatten())
                .all(|(a, b)| (a - b).abs() < 0.05)
    }
}

/// Parte del dibujo de una anotación.
pub struct Shape {
    pub rect: [f32; 4],
    pub color: [u8; 3],
    /// Se mezcla con lo que hay debajo, como un marcador, en vez de taparlo.
    pub multiply: bool,
}

/// Cómo se dibuja una anotación. Lo usan los hilos de dibujo, la interfaz y el PDF que se
/// guarda, para que se vea igual en todos lados.
pub fn shapes(annotation: &Annotation) -> Vec<Shape> {
    let color = annotation.color;
    let solid = |rect, color| Shape {
        rect,
        color,
        multiply: false,
    };
    let line = |[x0, y0, x1, y1]: [f32; 4], at: f32| {
        let (width, height) = (x1 - x0, y1 - y0);
        // Un renglón mucho más alto que ancho es texto vertical: la línea va a lo largo.
        if height > 30.0 && height > 2.5 * width {
            let x = x1 - width * at;
            return solid([x - (width * 0.08).max(1.0), y0, x, y1], color);
        }
        let y = y0 + height * at;
        solid([x0, y, x1, y + (height * 0.08).max(1.0)], color)
    };
    match annotation.kind {
        Kind::Highlight => (annotation.rects.iter())
            .map(|&rect| Shape {
                rect,
                color,
                multiply: true,
            })
            .collect(),
        Kind::Underline => annotation.rects.iter().map(|&r| line(r, 0.9)).collect(),
        Kind::StrikeOut => annotation.rects.iter().map(|&r| line(r, 0.54)).collect(),
        Kind::Note => {
            let mut out = Vec::new();
            for &[x0, y0, x1, y1] in &annotation.rects {
                let u = (x1 - x0).min(y1 - y0) / 20.0;
                let ink = color.map(|c| (f32::from(c) * 0.38) as u8);
                out.push(solid([x0, y0, x1, y1], ink));
                out.push(solid([x0 + u, y0 + u, x1 - u, y1 - u], color));
                for (i, end) in [(0, 4.0), (1, 4.0), (2, 9.0)] {
                    let y = y0 + (5.0 + 4.5 * i as f32) * u;
                    out.push(solid([x0 + 4.0 * u, y, x1 - end * u, y + 1.4 * u], ink));
                }
            }
            out
        }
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
    /// Texto nuevo para algunas.
    pub texts: &'a [(Mark, String)],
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
    let kind = Kind::from_subtype(a.get::<Name<'_>>("Subtype")?.as_str())?;
    // Las respuestas a una nota también son de tipo /Text, pero no se ven en la página.
    let hidden = a.get::<i32>("F").unwrap_or(0) & 0b10_0010 != 0;
    if kind == Kind::Note && (hidden || a.contains_key("IRT")) {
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
        _ => kind.color(0),
    };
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
    for (mark, text) in changes.texts {
        let annots = doc.pdf.pages()[mark.annotation.page]
            .raw()
            .get::<Array<'_>>("Annots");
        let dict = annots
            .iter()
            .flat_map(|a| a.iter::<Object<'_>>())
            .filter_map(Object::into_dict)
            .find(|d| d.obj_id() == Some(mark.id))
            .ok_or("No se encontró la nota dentro del PDF.")?;
        update.allow_texts()?;
        let body = update.dict(&dict)?;
        // /RC es el mismo texto con formato: si quedara, otros lectores mostrarían el viejo.
        let body = remove_entry(&body, "RC")
            .and_then(|body| replace_entry(&body, "Contents", text_string(text).as_bytes()))
            .ok_or("No se pudo modificar la nota.")?;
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

fn add_annotation(
    update: &mut Update<'_>,
    annotation: &Annotation,
    page: ObjectIdentifier,
) -> Result<u32, String> {
    let pdf_page = &update.doc.pdf.pages()[annotation.page];
    let to_pdf = pdf_page.initial_transform(true).to_kurbo().inverse();
    let corners = |[x0, y0, x1, y1]: [f32; 4]| {
        // Orden que esperan los lectores: arriba izq., arriba der., abajo izq., abajo der.
        [(x0, y0), (x1, y0), (x0, y1), (x1, y1)]
            .map(|(x, y)| to_pdf * Point::new(x.into(), y.into()))
    };
    let rgb = |color: [u8; 3]| {
        let [r, g, b] = color.map(|c| f32::from(c) / 255.0);
        format!("{r:.3} {g:.3} {b:.3}")
    };

    let mut quads = String::new();
    let mut area: Option<Rect> = None;
    for &rect in &annotation.rects {
        let corners = corners(rect);
        for p in corners {
            let _ = write!(quads, "{:.3} {:.3} ", p.x, p.y);
        }
        let rect = Rect::from_points(corners[0], corners[3]);
        area = Some(area.map_or(rect, |a| a.union(rect)));
    }
    let area = area.unwrap_or_default();
    let bbox = format!(
        "[{:.3} {:.3} {:.3} {:.3}]",
        area.x0, area.y0, area.x1, area.y1
    );

    // En un PDF cifrado el dibujo tendría que ir cifrado; se omite, y cada lector lo
    // genera a partir de los demás datos.
    let appearance = if update.encrypted {
        String::new()
    } else {
        let mut drawing = String::new();
        for shape in shapes(annotation) {
            let corners = corners(shape.rect);
            let r = Rect::from_points(corners[0], corners[3]);
            let state = if shape.multiply { "/G" } else { "/N" };
            let _ = writeln!(
                drawing,
                "{state} gs {} rg {:.3} {:.3} {:.3} {:.3} re f",
                rgb(shape.color),
                r.x0,
                r.y0,
                r.width(),
                r.height()
            );
        }
        let id = update.add(
            format!(
                "<< /Type /XObject /Subtype /Form /BBox {bbox} /Resources << /ExtGState << /G << \
                 /Type /ExtGState /BM /Multiply >> /N << /Type /ExtGState /BM /Normal >> >> >> \
                 /Length {} >>\nstream\n{drawing}\nendstream",
                drawing.len()
            )
            .into_bytes(),
        );
        format!(" /AP << /N {id} 0 R >>")
    };

    let mut extra = String::new();
    if annotation.kind == Kind::Note {
        extra.push_str(" /Name /Comment");
    } else {
        let _ = write!(extra, " /QuadPoints [{quads}]");
    }
    if !annotation.text.is_empty() {
        update.allow_texts()?;
        let _ = write!(extra, " /Contents {}", text_string(&annotation.text));
    }
    Ok(update.add(
        format!(
            "<< /Type /Annot /Subtype /{} /F 4 /Rect {bbox}{extra} /C [{}] /P {} {} R{appearance} >>",
            annotation.kind.subtype(),
            rgb(annotation.color),
            page.obj_number,
            page.gen_number
        )
        .into_bytes(),
    ))
}
