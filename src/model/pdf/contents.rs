//! Cambiar lo que dibuja una página, y agregarle texto invisible para poder buscarlo y
//! copiarlo.

use super::Document;
use super::rewrite::deflate;
use super::update::{Update, dict_entries, remove_entry, replace_entry};
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_syntax::object::{Array, Dict, Object, ObjectIdentifier};
use hayro::kurbo::{Point, Vec2};
use std::fmt::Write;
use std::sync::Arc;

/// Tipografía sin dibujos: todas las letras miden medio em y no se ven.
const FONT: &[u8] = include_bytes!("invisible.ttf");
const FONT_NAME: &str = "AdamTexto";

/// Una palabra con su lugar. Las posiciones están en espacio de página, o en píxeles
/// mientras se la está reconociendo en una imagen.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    /// Dónde empieza, a la altura en la que se apoyan las letras.
    pub start: [f32; 2],
    /// Hacia dónde avanza el texto; mide 1.
    pub along: [f32; 2],
    pub width: f32,
    pub height: f32,
    /// Es la última de su renglón.
    pub ends_line: bool,
}

/// Lo que dibuja una página, tal como lo dice el archivo. Alcanza para volver atrás.
#[derive(Clone, Debug, PartialEq)]
pub struct Body {
    pub id: ObjectIdentifier,
    pub contents: Vec<u8>,
    /// Tipografías, imágenes, etc., aunque los tome del grupo al que pertenece.
    pub resources: Vec<u8>,
    pub annots: Option<Vec<u8>>,
}

impl Word {
    /// Centro de la palabra.
    pub fn middle(&self) -> [f32; 2] {
        let ([x, y], [ux, uy]) = (self.start, self.along);
        let (a, b) = (self.width / 2.0, self.height * 0.3);
        [x + ux * a + uy * b, y + uy * a - ux * b]
    }

    /// Comienzo y dirección. Las hojas escaneadas suelen estar apenas torcidas, y hay lectores
    /// que con eso cortan las palabras: conviene escribirlas derechas, cada una a su altura.
    fn leveled(&self) -> ([f64; 2], [f64; 2]) {
        const LIMIT: f64 = 0.12;
        let ([x, y], [ux, uy]) = (self.start.map(f64::from), self.along.map(f64::from));
        let half = f64::from(self.width) / 2.0;
        let straight = [ux, uy].map(|v| if v.abs() < LIMIT { 0.0 } else { v.signum() });
        if straight.iter().all(|&v| v != 0.0) {
            return ([x, y], [ux, uy]);
        }
        let middle = [x + ux * half, y + uy * half];
        let start = [
            middle[0] - straight[0] * half,
            middle[1] - straight[1] * half,
        ];
        (start, straight)
    }
}

pub(super) fn failed() -> String {
    "El PDF tiene una estructura que no permite cambiar esta página.".into()
}

/// Objeto con contenido comprimido.
pub(super) fn stream(update: &mut Update<'_>, extra: &str, data: &[u8]) -> Result<u32, String> {
    let data = deflate(data)?;
    let head = format!("<<{extra}/Filter/FlateDecode/Length {}>>", data.len());
    Ok(update.add([head.as_bytes(), b"\nstream\n", &data, b"\nendstream"].concat()))
}

impl Body {
    /// Suma algo a los recursos: `kind` es la clase, como `Font`.
    pub(super) fn add_resource(
        &mut self,
        update: &Update<'_>,
        kind: &str,
        name: &str,
        id: u32,
    ) -> Result<(), String> {
        let entries = dict_entries(&self.resources).ok_or_else(failed)?;
        let own = entries.into_iter().find(|(k, _)| k == kind);
        let own = own.map(|(_, range)| self.resources[range].to_vec());
        let own = match own {
            Some(raw) if raw.starts_with(b"<<") => raw,
            Some(raw) => {
                let id = reference(&raw).ok_or_else(failed)?;
                let dict = update.doc.pdf.xref().get::<Dict<'_>>(id);
                dict.map_or_else(|| b"<<>>".to_vec(), |d| d.data().to_vec())
            }
            None => b"<<>>".to_vec(),
        };
        let new = replace_entry(&own, name, format!("{id} 0 R").as_bytes()).ok_or_else(failed)?;
        self.resources = replace_entry(&self.resources, kind, &new).ok_or_else(failed)?;
        Ok(())
    }

    pub(super) fn write(&self, update: &mut Update<'_>) -> Result<(), String> {
        let page = update.doc.pdf.xref().get::<Dict<'_>>(self.id);
        let page = page.ok_or_else(failed)?;
        let mut body = update.dict(&page)?;
        for (key, value) in [("Contents", &self.contents), ("Resources", &self.resources)] {
            body = replace_entry(&body, key, value).ok_or_else(failed)?;
        }
        body = match &self.annots {
            Some(annots) => replace_entry(&body, "Annots", annots),
            None => remove_entry(&body, "Annots"),
        }
        .ok_or_else(failed)?;
        update.replace(self.id, body);
        Ok(())
    }
}

/// Lee una referencia como `12 0 R`.
pub(super) fn reference(raw: &[u8]) -> Option<ObjectIdentifier> {
    let text = std::str::from_utf8(raw).ok()?;
    let mut words = text.split_ascii_whitespace();
    let (number, generation) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
    (words.next() == Some("R")).then(|| ObjectIdentifier::new(number, generation))
}

impl Document {
    pub fn body(&self, page: usize) -> Result<Body, String> {
        let page = self.pdf.pages().get(page).ok_or_else(failed)?.raw();
        let data = page.data();
        let entries = dict_entries(data).ok_or_else(failed)?;
        let value = |key: &str| {
            let found = entries.iter().find(|(k, _)| k == key);
            found.map(|(_, range)| data[range.clone()].to_vec())
        };
        // Los recursos pueden venir del grupo de páginas.
        let mut node = page.clone();
        let mut resources = None;
        for _ in 0..64 {
            resources = node.get::<Dict<'_>>("Resources");
            if resources.is_some() {
                break;
            }
            let Some(parent) = node.get::<Dict<'_>>("Parent") else {
                break;
            };
            node = parent;
        }
        Ok(Body {
            id: page.obj_id().ok_or_else(failed)?,
            contents: value("Contents").unwrap_or_else(|| b"[]".to_vec()),
            resources: resources.map_or_else(|| b"<<>>".to_vec(), |r| r.data().to_vec()),
            annots: value("Annots"),
        })
    }

    /// Bytes del documento con otro contenido en algunas páginas.
    pub fn with_bodies(&self, bodies: &[Body]) -> Result<Arc<Vec<u8>>, String> {
        self.require_open()?;
        let mut update = Update::new(self)?;
        for body in bodies {
            body.write(&mut update)?;
        }
        Ok(Arc::new(update.write()))
    }

    /// Bytes del documento con texto invisible en algunas páginas, encima de lo que ya tienen.
    pub fn with_words(&self, pages: &[(usize, Vec<Word>)]) -> Result<Arc<Vec<u8>>, String> {
        self.require_open()?;
        let mut update = Update::new(self)?;
        let font = invisible_font(&mut update)?;
        // Lo que haga el contenido de la página no tiene que afectar al agregado.
        let open = update.add(b"<</Length 2>>\nstream\nq\n\nendstream".to_vec());
        for (page, words) in pages {
            let mut body = self.body(*page)?;
            let text = format!("\nQ\n{}", self.invisible_text(*page, words));
            let text = stream(&mut update, "", text.as_bytes())?;
            let old = self.content_list(*page)?;
            body.contents = format!("[{open} 0 R {old}{text} 0 R]").into_bytes();
            body.add_resource(&update, "Font", FONT_NAME, font)?;
            body.write(&mut update)?;
        }
        Ok(Arc::new(update.write()))
    }

    /// Referencias a los contenidos de la página, separadas por espacios.
    fn content_list(&self, page: usize) -> Result<String, String> {
        let page = self.pdf.pages()[page].raw();
        let reference = page.get_ref("Contents").map(ObjectIdentifier::from);
        let list: Vec<ObjectIdentifier> = match page.get::<Object<'_>>("Contents") {
            Some(Object::Stream(_)) => reference.into_iter().collect(),
            Some(Object::Array(_)) => page
                .get::<Array<'_>>("Contents")
                .into_iter()
                .flat_map(|a| a.raw_iter().collect::<Vec<_>>())
                .filter_map(|i| i.as_obj_ref().map(ObjectIdentifier::from))
                .collect(),
            _ => Vec::new(),
        };
        let mut out = String::new();
        for id in list {
            let _ = write!(out, "{} {} R ", id.obj_number, id.gen_number);
        }
        Ok(out)
    }

    /// Instrucciones que escriben esas palabras sin que se vean.
    pub(super) fn invisible_text(&self, page: usize, words: &[Word]) -> String {
        let to_pdf = self.pdf.pages()[page].initial_transform(true);
        let to_pdf = to_pdf.to_kurbo().inverse();
        let mut out = "BT 3 Tr\n".to_owned();
        for word in words {
            let mut text = word.text.clone();
            let count = text.encode_utf16().count().max(1) as f32;
            if !word.ends_line {
                text.push(' ');
            }
            let ([x, y], [ux, uy]) = word.leveled();
            let start = to_pdf * Point::new(x, y);
            let direction =
                |x: f64, y: f64| -> Vec2 { to_pdf * Point::new(x, y) - to_pdf * Point::ORIGIN };
            let (along, up) = (direction(ux, uy), direction(uy, -ux));
            let size = word.height.max(1.0);
            let stretch = word.width / (count * size * 0.5) * 100.0;
            let _ = write!(
                out,
                "/{FONT_NAME} {size:.2} Tf {stretch:.2} Tz {:.5} {:.5} {:.5} {:.5} {:.2} {:.2} \
                 Tm <",
                along.x, along.y, up.x, up.y, start.x, start.y
            );
            for unit in text.encode_utf16() {
                let _ = write!(out, "{unit:04X}");
            }
            out.push_str("> Tj\n");
        }
        out.push_str("ET\n");
        out
    }
}

/// Agrega la tipografía sin dibujos. El código de cada letra es el de Unicode.
pub(super) fn invisible_font(update: &mut Update<'_>) -> Result<u32, String> {
    let file = stream(update, &format!("/Length1 {}", FONT.len()), FONT)?;
    let map = "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo \
               <</Registry (Adobe)/Ordering (UCS)/Supplement 0>> def\n/CMapName \
               /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> \
               <FFFF>\nendcodespacerange\n1 beginbfrange\n<0000> <FFFF> \
               <0000>\nendbfrange\nendcmap\nCMapName currentdict /CMap defineresource \
               pop\nend\nend";
    let map = stream(update, "", map.as_bytes())?;
    // Todas las letras usan el mismo dibujo vacío.
    let glyphs = stream(update, "", &[0, 1].repeat(1 << 16))?;
    let descriptor = update.add(
        format!(
            "<</Type/FontDescriptor/FontName/{FONT_NAME}/Flags 5/FontBBox[0 -220 500 800]\
             /ItalicAngle 0/Ascent 800/Descent -220/CapHeight 700/StemV 80/FontFile2 {file} 0 R>>"
        )
        .into_bytes(),
    );
    let descendant = update.add(
        format!(
            "<</Type/Font/Subtype/CIDFontType2/BaseFont/{FONT_NAME}/CIDSystemInfo<</Registry\
             (Adobe)/Ordering(Identity)/Supplement 0>>/FontDescriptor {descriptor} 0 R/DW 500\
             /CIDToGIDMap {glyphs} 0 R>>"
        )
        .into_bytes(),
    );
    Ok(update.add(
        format!(
            "<</Type/Font/Subtype/Type0/BaseFont/{FONT_NAME}/Encoding/Identity-H\
             /DescendantFonts[{descendant} 0 R]/ToUnicode {map} 0 R>>"
        )
        .into_bytes(),
    ))
}
