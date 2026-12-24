//! Qué se imprime y cómo se prepara. Hablar con la impresora es tarea de `platform`.

use super::pdf::Document;
use super::pdf::render::{Job, JobKind, render};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use hayro::RenderCache;
use std::io::Write;

/// Puntos por pulgada al convertir páginas en imágenes.
const IMAGE_DPI: f32 = 250.0;

/// Opciones elegidas en el diálogo propio (donde el sistema no ofrece uno).
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub printer: String,
    pub copies: u32,
    /// Páginas elegidas, desde 0; vacío significa todas.
    pub pages: Vec<usize>,
}

/// Diálogo de impresión propio.
pub struct PrintDialog {
    /// `None` mientras se consultan.
    pub printers: Option<Vec<String>>,
    pub printer: String,
    pub copies: u32,
    pub range: Range,
    /// Páginas escritas por el usuario, como `1-3, 5`.
    pub pages: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Range {
    All,
    Current,
    Written,
}

impl Default for PrintDialog {
    fn default() -> Self {
        Self {
            printers: None,
            printer: String::new(),
            copies: 1,
            range: Range::All,
            pages: String::new(),
        }
    }
}

impl PrintDialog {
    /// Lo elegido, o `None` si todavía falta algo.
    pub fn settings(&self, current: usize, count: usize) -> Option<Settings> {
        if self.printer.is_empty() {
            return None;
        }
        Some(Settings {
            printer: self.printer.clone(),
            copies: self.copies.max(1),
            pages: match self.range {
                Range::All => Vec::new(),
                Range::Current => vec![current],
                Range::Written => parse_pages(&self.pages, count)?,
            },
        })
    }
}

/// Lee una lista como `1-3, 5`. Las páginas se escriben desde 1 y se devuelven desde 0.
pub fn parse_pages(text: &str, count: usize) -> Option<Vec<usize>> {
    let mut out = Vec::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (from, to) = part.split_once('-').unwrap_or((part, part));
        let from: usize = from.trim().parse().ok()?;
        let to: usize = to.trim().parse().ok()?;
        if from == 0 || from > to || to > count {
            return None;
        }
        out.extend(from - 1..to);
    }
    out.sort_unstable();
    out.dedup();
    (!out.is_empty()).then_some(out)
}

/// PDF listo para entregarle al sistema de impresión.
///
/// Los protegidos se convierten en imágenes: el sistema no tiene la contraseña para
/// abrirlos.
pub fn printable(doc: &Document) -> Vec<u8> {
    if doc.is_encrypted() {
        as_images(doc)
    } else {
        doc.pdf.data().as_ref().to_vec()
    }
}

/// Imagen de una página, con las anotaciones y los campos incluidos.
pub fn page_image<'a>(
    doc: &'a Document,
    cache: &RenderCache<'a>,
    page: usize,
    dpi: f32,
) -> eframe::egui::ColorImage {
    let (w, h) = doc.sizes[page];
    // Tope para páginas enormes (planos): 65535 es el máximo del motor.
    let scale = (dpi / 72.0).min(12_000.0 / w.max(h));
    let size = ((w * scale).ceil() as u16, (h * scale).ceil() as u16);
    // Las que no traen dibujo propio no las pinta el motor.
    let marks: Vec<_> = doc
        .marks(page)
        .into_iter()
        .filter(|m| !m.has_appearance)
        .map(|m| m.annotation)
        .collect();
    let job = Job::new(JobKind::Page, page, size, scale, 0, false);
    render(doc, cache, &job, &marks)
}

/// PDF mínimo con una imagen por página.
fn as_images(doc: &Document) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    let mut object = |out: &mut Vec<u8>, id: usize, head: &str, stream: Option<&[u8]>| {
        offsets.push((id, out.len()));
        out.extend_from_slice(format!("{id} 0 obj\n{head}\n").as_bytes());
        if let Some(data) = stream {
            out.extend_from_slice(b"stream\n");
            out.extend_from_slice(data);
            out.extend_from_slice(b"\nendstream\n");
        }
        out.extend_from_slice(b"endobj\n");
    };
    let count = doc.page_count();
    let kids: Vec<String> = (0..count).map(|i| format!("{} 0 R", 3 + i * 3)).collect();
    object(&mut out, 1, "<< /Type /Catalog /Pages 2 0 R >>", None);
    let pages = format!(
        "<< /Type /Pages /Count {count} /Kids [{}] >>",
        kids.join(" ")
    );
    object(&mut out, 2, &pages, None);
    for page in 0..count {
        let id = 3 + page * 3;
        let (w, h) = doc.sizes[page];
        let image = page_image(doc, &RenderCache::new(), page, IMAGE_DPI);
        let rgb: Vec<u8> = image
            .pixels()
            .iter()
            .flat_map(|p| [p.r(), p.g(), p.b()])
            .collect();
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        // Escribir en memoria no puede fallar.
        let _ = encoder.write_all(&rgb);
        let data = encoder.finish().unwrap_or_default();
        let content = format!("q {w} 0 0 {h} 0 0 cm /I Do Q");
        object(
            &mut out,
            id,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents {} 0 R \
                 /Resources << /XObject << /I {} 0 R >> >> >>",
                id + 1,
                id + 2
            ),
            None,
        );
        object(
            &mut out,
            id + 1,
            &format!("<< /Length {} >>", content.len()),
            Some(content.as_bytes()),
        );
        object(
            &mut out,
            id + 2,
            &format!(
                "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>",
                image.resolution()[0],
                image.resolution()[1],
                data.len()
            ),
            Some(&data),
        );
    }
    let start = out.len();
    let mut xref = format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
    for (_, offset) in &offsets {
        xref.push_str(&format!("{offset:010} 00000 n \n"));
    }
    xref.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n",
        offsets.len() + 1
    ));
    out.extend_from_slice(xref.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_las_paginas_escritas() {
        assert_eq!(parse_pages("1-3, 5", 9), Some(vec![0, 1, 2, 4]));
        assert_eq!(parse_pages(" 4 , 2-4,", 9), Some(vec![1, 2, 3]));
        for bad in ["", "0", "3-1", "1-10", "a", "1-", "-"] {
            assert_eq!(parse_pages(bad, 9), None, "{bad}");
        }
    }
}
