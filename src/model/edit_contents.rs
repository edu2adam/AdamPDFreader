//! Cambiar lo que dibujan las páginas del documento abierto: texto reconocido y censura.

use super::Model;
use super::document::OpenDocument;
use super::history::Action;
use super::pdf::OutlineItem;
use super::pdf::contents::Body;
use super::pdf::redact::{Redacted, Zones};
use super::pdf::text::contains;
use super::summary::Summary;
use std::ops::Range;
use std::sync::Arc;

/// Contenido de algunas páginas, antes y después de un cambio.
#[derive(Clone)]
pub(super) struct BodyChange {
    before: Vec<Body>,
    after: Vec<Body>,
}

impl OpenDocument {
    /// Cambia el documento por otro con contenido distinto en esas páginas.
    pub fn change_contents(&mut self, bytes: Arc<Vec<u8>>, pages: &[usize]) -> bool {
        let bodies = |document: &Self| -> Result<Vec<Body>, String> {
            pages.iter().map(|&p| document.doc.body(p)).collect()
        };
        let before = match bodies(self) {
            Ok(before) => before,
            Err(e) => {
                self.error = Some(e);
                return false;
            }
        };
        if !self.replace_contents(bytes, pages) {
            return false;
        }
        if let Ok(after) = bodies(self) {
            self.did(Action::Bodies(BodyChange { before, after }));
        }
        true
    }

    fn replace_contents(&mut self, bytes: Arc<Vec<u8>>, pages: &[usize]) -> bool {
        let Ok(doc) = self.doc.reopen(bytes) else {
            self.error = Some("No se pudo aplicar el cambio al PDF.".into());
            return false;
        };
        for page in pages {
            // Hay que volver a leerlo.
            self.texts.remove(page);
        }
        self.selection = None;
        self.picked = None;
        self.summary = Summary::default();
        self.comparison = None;
        self.install(Arc::new(doc));
        for &page in pages {
            self.marks_changed(page);
        }
        self.search_again();
        true
    }

    /// Deshace o rehace un cambio de contenido. Devuelve dónde se ve y si salió bien.
    pub(super) fn swap_bodies(&mut self, change: &BodyChange, undo: bool) -> (usize, bool) {
        let to = if undo { &change.before } else { &change.after };
        let bytes = self.commit().and_then(|()| self.doc.with_bodies(to));
        let list = self.doc.page_list().unwrap_or_default();
        let pages: Vec<usize> = (to.iter())
            .filter_map(|body| list.iter().position(|e| e.id == body.id))
            .collect();
        let first = pages.first().copied().unwrap_or(0);
        match bytes {
            Ok(bytes) => (first, self.replace_contents(bytes, &pages)),
            Err(e) => {
                self.error = Some(e);
                (first, false)
            }
        }
    }

    // --- Censurar ------------------------------------------------------------------------

    /// Marca una zona para censurar.
    pub fn add_zones(&mut self, page: usize, rects: Vec<[f32; 4]>) {
        if !rects.is_empty() {
            self.zones.entry(page).or_default().extend(rects);
        }
    }

    /// Marca el texto seleccionado.
    pub fn add_selected_zones(&mut self) {
        let Some(selection) = self.selection.take() else {
            return;
        };
        let (a, b) = (selection.anchor.0, selection.head.0);
        for page in a.min(b)..=a.max(b) {
            let count = self.texts.get(&page).map_or(0, |t| t.chars.len());
            if let Some(range) = selection.range_in(page, count) {
                self.add_zones(page, self.text_zones(page, range));
            }
        }
    }

    /// Marca todo lo que encontró la búsqueda. Devuelve cuántos lugares.
    pub fn add_matches_zones(&mut self) -> usize {
        let matches: Vec<(usize, Range<usize>)> = (self.search.matches.iter())
            .flat_map(|(&page, list)| list.iter().map(move |r| (page, r.clone())))
            .collect();
        for (page, range) in &matches {
            let rects = self.text_zones(*page, range.clone());
            let known = self.zones.get(page);
            if known.is_none_or(|z| !rects.iter().all(|r| z.contains(r))) {
                self.add_zones(*page, rects);
            }
        }
        matches.len()
    }

    /// Lugar que ocupa un texto, con un margen: en una hoja escaneada, el que se conoce es
    /// aproximado.
    fn text_zones(&self, page: usize, range: Range<usize>) -> Vec<[f32; 4]> {
        let Some(text) = self.texts.get(&page) else {
            return Vec::new();
        };
        let margin = if text.is_hidden { 0.18 } else { 0.05 };
        let rects = text.highlight_rects(range).into_iter();
        rects
            .map(|[x0, y0, x1, y1]| {
                let m = (y1 - y0).min(x1 - x0) * margin;
                [x0 - m, y0 - m, x1 + m, y1 + m]
            })
            .collect()
    }

    /// Quita la marca que está en ese punto. `false` si no hay ninguna.
    pub fn remove_zone(&mut self, page: usize, x: f32, y: f32) -> bool {
        let Some(list) = self.zones.get_mut(&page) else {
            return false;
        };
        let Some(i) = list.iter().rposition(|&z| contains(z, x, y)) else {
            return false;
        };
        list.remove(i);
        if list.is_empty() {
            self.zones.remove(&page);
        }
        true
    }

    pub fn zone_count(&self) -> usize {
        self.zones.values().map(Vec::len).sum()
    }

    /// Incorpora la censura ya hecha. Devuelve los lugares donde todavía se lee algo de lo que
    /// se quitó, que no son parte de las páginas.
    pub fn finish_redaction(&mut self, zones: &Zones, done: &Redacted) -> Vec<&'static str> {
        let gone: Vec<String> = zones
            .iter()
            .filter_map(|(page, rects)| Some((self.texts.get(page)?, rects)))
            .flat_map(|(text, rects)| rects.iter().map(|&r| text.text_in(&[r]).to_lowercase()))
            .filter(|text| text.chars().count() >= 4)
            .collect();
        let says = |text: &str| {
            let text = text.to_lowercase();
            gone.iter().any(|g| text.contains(g))
        };
        fn outline_says(items: &[OutlineItem], says: &dyn Fn(&str) -> bool) -> bool {
            let mut items = items.iter();
            items.any(|i| says(&i.title) || outline_says(&i.children, says))
        }
        let mut left = Vec::new();
        if outline_says(&self.doc.outline, &says) {
            left.push("el índice del documento");
        }
        if self.doc.title.as_deref().is_some_and(says) {
            left.push("el título");
        }
        if self.doc.author.as_deref().is_some_and(says) {
            left.push("el autor");
        }
        let pages: Vec<usize> = zones.keys().copied().collect();
        if self.change_contents(done.bytes.clone(), &pages) {
            self.zones.clear();
            // Al guardar hay que escribir el archivo de nuevo: si no, lo quitado seguiría
            // adentro.
            self.redacted = true;
        }
        left
    }
}

impl Model {
    /// Hay zonas marcadas que todavía no se censuraron.
    pub fn has_zones(&self) -> bool {
        (self.tabs.current()).is_some_and(|d| !d.zones.is_empty())
    }
}
