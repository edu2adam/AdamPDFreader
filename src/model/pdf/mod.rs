//! Documento PDF: apertura, índice, enlaces y destinos.
//! Las anotaciones, los formularios, el dibujo y el texto están en sus propios módulos.
//!
//! Sistema de coordenadas: salvo aviso, las posiciones están en "espacio de página":
//! puntos PDF (1/72"), origen arriba a la izquierda, `y` hacia abajo.

pub mod annotations;
pub mod contents;
pub mod drawing;
pub mod form;
pub mod pages;
pub mod protection;
pub mod redact;
pub mod render;
pub mod rewrite;
pub mod shrink;
pub mod sign;
pub mod text;
mod update;

use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_syntax::object::{Array, Dict, MaybeRef, Name, Object, ObjectIdentifier};
use hayro::hayro_syntax::page::Page;
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro::kurbo::{Point, Rect};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Tope de elementos del índice, por si el archivo está dañado o tiene ciclos.
const MAX_OUTLINE_ITEMS: usize = 20_000;
const MAX_OUTLINE_DEPTH: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub enum OpenError {
    /// Hace falta una contraseña, o la que se dio no es correcta.
    Password,
    Other(String),
}

/// Lugar del documento al que apunta un enlace o una entrada del índice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Destination {
    pub page: usize,
    /// Altura dentro de la página; `None` es el principio.
    pub y: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LinkTarget {
    Internal(Destination),
    Url(String),
}

#[derive(Debug, Clone)]
pub struct Link {
    /// `[x0, y0, x1, y1]` en espacio de página.
    pub rect: [f32; 4],
    pub target: LinkTarget,
}

#[derive(Debug, Clone)]
pub struct OutlineItem {
    pub title: String,
    pub dest: Option<Destination>,
    pub children: Vec<OutlineItem>,
}

pub struct Document {
    pub pdf: Pdf,
    pub name: String,
    pub title: Option<String>,
    pub author: Option<String>,
    /// Ancho y alto de cada página, con la rotación propia del PDF ya aplicada.
    pub sizes: Vec<(f32, f32)>,
    pub outline: Vec<OutlineItem>,
    /// Campos de formulario, en el orden en que se recorren.
    pub fields: Vec<form::Field>,
    page_index: HashMap<ObjectIdentifier, usize>,
    /// Para volver a abrirlo después de modificarlo.
    password: String,
}

impl Document {
    pub fn open(data: Arc<Vec<u8>>, password: &str, name: String) -> Result<Self, OpenError> {
        // Un archivo dañado no debería poder tirar abajo el programa.
        std::panic::catch_unwind(|| Self::open_inner(data, password, name)).unwrap_or_else(|_| {
            Err(OpenError::Other(
                "El archivo está dañado y no se pudo leer.".into(),
            ))
        })
    }

    fn open_inner(data: Arc<Vec<u8>>, password: &str, name: String) -> Result<Self, OpenError> {
        let pdf = Pdf::new_with_password(data, password).map_err(|e| match e {
            LoadPdfError::Decryption(DecryptionError::PasswordProtected) => OpenError::Password,
            LoadPdfError::Decryption(_) => {
                OpenError::Other("El PDF usa un tipo de cifrado que no se admite.".into())
            }
            LoadPdfError::Invalid => {
                OpenError::Other("El archivo no es un PDF válido o está dañado.".into())
            }
        })?;

        let mut sizes = Vec::new();
        let mut page_index = HashMap::new();
        for (i, page) in pdf.pages().iter().enumerate() {
            let (w, h) = page.render_dimensions();
            sizes.push((w.max(1.0), h.max(1.0)));
            if let Some(id) = page.raw().obj_id() {
                page_index.insert(id, i);
            }
        }
        if sizes.is_empty() {
            return Err(OpenError::Other("El PDF no tiene páginas.".into()));
        }

        let meta = |value: &Option<Box<[u8]>>| {
            value
                .as_deref()
                .map(|v| decode_text(v).trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        let title = meta(&pdf.metadata().title);
        let author = meta(&pdf.metadata().author);

        let mut doc = Self {
            pdf,
            name,
            title,
            author,
            sizes,
            outline: Vec::new(),
            fields: Vec::new(),
            page_index,
            password: password.to_owned(),
        };
        doc.outline = doc.read_outline();
        doc.fields = doc.read_fields();
        Ok(doc)
    }

    /// El mismo documento con otro contenido (tras modificarlo).
    pub fn reopen(&self, data: Arc<Vec<u8>>) -> Result<Self, OpenError> {
        Self::open(data, &self.password, self.name.clone())
    }

    /// Está protegido, aunque se haya podido abrir sin contraseña.
    pub fn is_encrypted(&self) -> bool {
        update::Update::new(self).is_ok_and(|u| u.encrypted)
    }

    /// Identificador que el PDF conserva aunque se lo guarde con cambios. Vacío si no trae.
    ///
    /// Hay programas que ponen siempre el mismo: con la cantidad de páginas es más difícil
    /// confundir dos documentos.
    pub fn stable_id(&self) -> String {
        let id = update::Update::new(self).map_or_else(|_| String::new(), |u| u.first_id());
        if id.is_empty() {
            id
        } else {
            format!("{id}-{}", self.page_count())
        }
    }

    /// Título del índice que corresponde a una página: el último que empieza en ella o antes.
    pub fn section(&self, page: usize) -> Option<&str> {
        fn last<'a>(items: &'a [OutlineItem], page: usize, best: &mut Option<(usize, &'a str)>) {
            for item in items {
                if let Some(dest) = item.dest
                    && dest.page <= page
                    && best.is_none_or(|(p, _)| dest.page >= p)
                    && !item.title.is_empty()
                {
                    *best = Some((dest.page, &item.title));
                }
                last(&item.children, page, best);
            }
        }
        let mut best = None;
        last(&self.outline, page, &mut best);
        best.map(|(_, title)| title)
    }

    pub fn page_count(&self) -> usize {
        self.sizes.len()
    }

    fn catalog(&self) -> Option<Dict<'_>> {
        let xref = self.pdf.xref();
        xref.get::<Dict<'_>>(xref.root_id())
    }

    // --- Índice ----------------------------------------------------------------------

    fn read_outline(&self) -> Vec<OutlineItem> {
        let Some(first) = self
            .catalog()
            .and_then(|c| c.get::<Dict<'_>>("Outlines"))
            .and_then(|o| o.get::<Dict<'_>>("First"))
        else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        self.read_outline_level(first, 0, &mut seen)
    }

    fn read_outline_level(
        &self,
        first: Dict<'_>,
        depth: usize,
        seen: &mut HashSet<ObjectIdentifier>,
    ) -> Vec<OutlineItem> {
        let mut items = Vec::new();
        let mut next = Some(first);
        while let Some(node) = next {
            // Las entradas son siempre objetos indirectos; repetir uno significa un ciclo.
            let is_new = node.obj_id().is_some_and(|id| seen.insert(id));
            if !is_new || seen.len() > MAX_OUTLINE_ITEMS {
                break;
            }
            let title = node
                .get::<Object<'_>>("Title")
                .and_then(Object::into_string)
                .map(|s| decode_text(s.as_bytes()))
                .unwrap_or_default();
            let dest = match self.link_target(&node) {
                Some(LinkTarget::Internal(dest)) => Some(dest),
                _ => None,
            };
            let children = match node.get::<Dict<'_>>("First") {
                Some(child) if depth < MAX_OUTLINE_DEPTH => {
                    self.read_outline_level(child, depth + 1, seen)
                }
                _ => Vec::new(),
            };
            items.push(OutlineItem {
                title: title.split_whitespace().collect::<Vec<_>>().join(" "),
                dest,
                children,
            });
            next = node.get::<Dict<'_>>("Next");
        }
        items
    }

    // --- Enlaces ---------------------------------------------------------------------

    /// Enlaces de una página (a otras páginas o a la web).
    pub fn links(&self, page: usize) -> Vec<Link> {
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
                    .is_some_and(|n| n.as_str() == "Link")
            })
            .filter_map(|annot| {
                let r: Vec<f64> = annot
                    .get::<Array<'_>>("Rect")?
                    .iter::<Object<'_>>()
                    .filter_map(Object::into_f32)
                    .map(f64::from)
                    .collect();
                let [x0, y0, x1, y1] = r[..] else {
                    return None;
                };
                let rect = to_page.transform_rect_bbox(Rect::new(x0, y0, x1, y1).abs());
                Some(Link {
                    rect: [
                        rect.x0 as f32,
                        rect.y0 as f32,
                        rect.x1 as f32,
                        rect.y1 as f32,
                    ],
                    target: self.link_target(&annot)?,
                })
            })
            .collect()
    }

    /// Destino de una anotación o entrada de índice (`/Dest` o `/A`).
    fn link_target(&self, dict: &Dict<'_>) -> Option<LinkTarget> {
        if let Some(dest) = dict.get::<Object<'_>>("Dest") {
            return self.resolve_dest(dest, 0).map(LinkTarget::Internal);
        }
        let action = dict.get::<Dict<'_>>("A")?;
        match action.get::<Name<'_>>("S")?.as_str() {
            "GoTo" => self
                .resolve_dest(action.get::<Object<'_>>("D")?, 0)
                .map(LinkTarget::Internal),
            "URI" => {
                let uri = action.get::<Object<'_>>("URI")?.into_string()?;
                let uri = decode_text(uri.as_bytes()).trim().to_owned();
                is_safe_url(&uri).then_some(LinkTarget::Url(uri))
            }
            _ => None,
        }
    }

    fn resolve_dest(&self, dest: Object<'_>, depth: usize) -> Option<Destination> {
        if depth > 4 {
            return None;
        }
        match dest {
            Object::Array(array) => self.explicit_dest(&array),
            Object::Dict(dict) => self.resolve_dest(dict.get::<Object<'_>>("D")?, depth + 1),
            Object::Name(name) => {
                let dests = self.catalog()?.get::<Dict<'_>>("Dests")?;
                self.resolve_dest(dests.get::<Object<'_>>(name.as_str())?, depth + 1)
            }
            Object::String(key) => {
                let tree = self
                    .catalog()?
                    .get::<Dict<'_>>("Names")?
                    .get::<Dict<'_>>("Dests")?;
                self.resolve_dest(find_in_name_tree(&tree, key.as_bytes(), 0)?, depth + 1)
            }
            _ => None,
        }
    }

    /// `[página /XYZ izquierda arriba zoom]` y variantes.
    fn explicit_dest(&self, array: &Array<'_>) -> Option<Destination> {
        let page = match array.raw_iter().next()? {
            MaybeRef::Ref(r) => *self.page_index.get(&ObjectIdentifier::from(r))?,
            MaybeRef::NotRef(o) => usize::try_from(o.into_i32()?).ok()?,
        };
        let pdf_page: &Page<'_> = self.pdf.pages().get(page)?;

        let rest: Vec<Object<'_>> = array.iter::<Object<'_>>().skip(1).collect();
        let kind = rest.first().cloned().and_then(Object::into_name);
        let top = match kind.as_ref().map(|k| k.as_str()) {
            Some("XYZ") => rest.get(2).cloned().and_then(Object::into_f32),
            Some("FitH" | "FitBH") => rest.get(1).cloned().and_then(Object::into_f32),
            Some("FitR") => rest.get(4).cloned().and_then(Object::into_f32),
            _ => None,
        };
        let y = top.map(|top| {
            let p = pdf_page.initial_transform(true).to_kurbo() * Point::new(0.0, top.into());
            (p.y as f32).clamp(0.0, self.sizes[page].1)
        });
        Some(Destination { page, y })
    }
}

/// Busca una clave en un "name tree" (PDF 32000-1, 7.9.6).
fn find_in_name_tree<'a>(node: &Dict<'a>, key: &[u8], depth: usize) -> Option<Object<'a>> {
    if depth > 32 {
        return None;
    }
    if let Some(names) = node.get::<Array<'_>>("Names") {
        let mut entries = names.iter::<Object<'_>>();
        while let (Some(k), Some(v)) = (entries.next(), entries.next()) {
            if k.into_string().is_some_and(|k| k.as_bytes() == key) {
                return Some(v);
            }
        }
    }
    node.get::<Array<'_>>("Kids")?
        .iter::<Object<'_>>()
        .filter_map(Object::into_dict)
        .filter(|kid| {
            // Si el nodo declara sus límites, se evita recorrer ramas que no pueden tenerla.
            let limits: Vec<_> = kid
                .get::<Array<'_>>("Limits")
                .map(|l| {
                    l.iter::<Object<'_>>()
                        .filter_map(Object::into_string)
                        .collect()
                })
                .unwrap_or_default();
            match &limits[..] {
                [lo, hi] => lo.as_bytes() <= key && key <= hi.as_bytes(),
                _ => true,
            }
        })
        .find_map(|kid| find_in_name_tree(&kid, key, depth + 1))
}

/// Solo se abren direcciones web y de correo; nunca `file:`, `javascript:` ni programas.
fn is_safe_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
}

/// Decodifica una "text string" de PDF: UTF-16 o UTF-8 con BOM, o PDFDocEncoding.
pub fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| unit([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => bytes.iter().map(|&b| pdf_doc_char(b)).collect(),
    }
}

/// PDFDocEncoding coincide con Latin-1 salvo en 0x18–0x1F y 0x80–0xA0.
fn pdf_doc_char(b: u8) -> char {
    const LOW: [char; 8] = ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'];
    const HIGH: [char; 33] = [
        '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚',
        '™', 'ﬁ', 'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž', '\u{FFFD}', '€',
    ];
    match b {
        0x18..=0x1F => LOW[usize::from(b - 0x18)],
        0x80..=0xA0 => HIGH[usize::from(b - 0x80)],
        _ => char::from(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodifica_textos_pdf() {
        assert_eq!(decode_text(b"Cap\xEDtulo \x8D1\x8E"), "Capítulo “1”");
        assert_eq!(decode_text(&[0xFE, 0xFF, 0x00, 0xF1, 0x20, 0xAC]), "ñ€");
        assert_eq!(decode_text(b"\xEF\xBB\xBF\xC3\xB1"), "ñ");
    }

    #[test]
    fn solo_urls_seguras() {
        assert!(is_safe_url("HTTPS://ejemplo.com"));
        assert!(is_safe_url("mailto:a@b.c"));
        assert!(!is_safe_url("file:///etc/passwd"));
        assert!(!is_safe_url("javascript:alert(1)"));
    }

    #[test]
    fn basura_da_error_y_no_panico() {
        let r = Document::open(Arc::new(b"esto no es un pdf".to_vec()), "", "x".into());
        assert!(matches!(r, Err(OpenError::Other(_))));
    }
}
