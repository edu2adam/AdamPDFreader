//! El documento abierto: contenido, texto, búsqueda, selección y anotaciones.

use super::file::{Source, Stamp};
use super::history::Action;
use super::library::{Bookmark, Entry, now};
use super::navigation::Navigation;
use super::pdf::annotations::{Annotation, Changes, Kind};
use super::pdf::form::Field;
use super::pdf::render::{Job, Overlays, RenderPool, Rendered};
use super::pdf::text::{PageText, TextWorker};
use super::pdf::{Destination, Document};
use super::search::Search;
use super::selection::Selection;
use eframe::egui;
use hayro::hayro_syntax::object::ObjectIdentifier;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError};

pub struct OpenDocument {
    pub doc: Arc<Document>,
    pub name: String,
    pub path: PathBuf,
    /// Tamaño y fecha del archivo al leerlo o guardarlo.
    pub stamp: Option<Stamp>,
    /// Distinto para cada documento abierto.
    id: egui::Id,
    /// Con qué se lo puede volver a abrir otro día.
    pub location: String,
    /// Identificador propio del PDF.
    stable_id: String,
    opened: u64,
    /// Páginas que marcó el usuario, en orden.
    pub bookmarks: Vec<Bookmark>,
    /// El usuario eligió no guardar los cambios al cerrar.
    pub abandoned: bool,
    /// Los hilos de fondo lo usan para avisar que terminaron algo.
    ctx: egui::Context,
    pool: RenderPool,
    overlays: Overlays,
    /// Versión de las anotaciones y los campos de cada página (0 si nunca cambiaron).
    revisions: HashMap<usize, u32>,
    text_worker: TextWorker,
    pub texts: HashMap<usize, PageText>,

    pub navigation: Navigation,
    pub search: Search,
    pub selection: Option<Selection>,

    /// Anotaciones hechas en esta sesión que todavía no están dentro de `doc`.
    pub pending: Vec<Annotation>,
    pub(super) undo: Vec<Action>,
    pub(super) redo: Vec<Action>,
    /// `doc` tiene cambios que no están en el disco.
    unsaved: bool,
    /// Problema para mostrarle al usuario.
    pub error: Option<String>,
}

impl OpenDocument {
    pub fn new(doc: Arc<Document>, source: Source, ctx: &egui::Context) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let overlays = Overlays::default();
        Self {
            name: doc.name.clone(),
            path: source.path,
            stamp: source.stamp,
            id: egui::Id::unique(("documento", NEXT.fetch_add(1, Ordering::Relaxed))),
            location: source.location,
            stable_id: doc.stable_id(),
            opened: now(),
            bookmarks: Vec::new(),
            abandoned: false,
            ctx: ctx.clone(),
            pool: RenderPool::new(&doc, &overlays, ctx),
            overlays,
            revisions: HashMap::new(),
            text_worker: TextWorker::new(&doc, ctx),
            doc,
            texts: HashMap::new(),
            navigation: Navigation::default(),
            search: Search::default(),
            selection: None,
            pending: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            unsaved: false,
            error: None,
        }
    }

    pub fn id(&self) -> egui::Id {
        self.id
    }

    pub fn field(&self, widget: ObjectIdentifier) -> Option<&Field> {
        self.doc.fields.iter().find(|f| f.widget == widget)
    }

    // --- Biblioteca --------------------------------------------------------------------------

    pub fn stable_id(&self) -> &str {
        &self.stable_id
    }

    /// Lo que hay que recordar de este documento.
    pub fn entry(&self) -> Option<Entry> {
        Some(Entry {
            location: self.location.clone(),
            name: self.name.clone(),
            id: self.stable_id.clone(),
            opened: self.opened,
            recent: true,
            place: self.navigation.place()?,
            bookmarks: self.bookmarks.clone(),
        })
    }

    /// Vuelve a como estaba la última vez.
    pub fn restore(&mut self, entry: &Entry) {
        let count = self.doc.page_count();
        self.navigation.restore(entry.place, count);
        self.bookmarks.clone_from(&entry.bookmarks);
        self.bookmarks.retain(|b| b.page < count);
    }

    pub fn is_bookmarked(&self, page: usize) -> bool {
        self.bookmarks.iter().any(|b| b.page == page)
    }

    /// Marca una página o le quita la marca.
    pub fn toggle_bookmark(&mut self, page: usize) {
        if self.is_bookmarked(page) {
            self.bookmarks.retain(|b| b.page != page);
            return;
        }
        let section = self.doc.section(page).map(str::to_owned);
        let title = section.unwrap_or_else(|| format!("Página {}", page + 1));
        self.bookmarks.push(Bookmark { page, title });
        self.bookmarks.sort_by_key(|b| b.page);
    }

    // --- Navegación --------------------------------------------------------------------------

    pub fn go_to_page(&mut self, page: usize) {
        self.go_to(Destination { page, y: None });
    }

    pub fn go_to(&mut self, dest: Destination) {
        let page = dest.page.min(self.doc.page_count() - 1);
        self.navigation.go_to(Destination { page, y: dest.y });
    }

    /// Acomoda las páginas en un lugar de este tamaño. Se llama antes de dibujarlas.
    pub fn arrange(&mut self, viewport: egui::Vec2, now: f64) {
        self.navigation.arrange(&self.doc.sizes, viewport, now);
    }

    // --- Hilos de fondo ----------------------------------------------------------------------

    /// Incorpora el texto que se terminó de extraer.
    pub fn receive_texts(&mut self) {
        let mut new_text = false;
        for (page, text) in self.text_worker.poll() {
            if self.search.is_active() {
                self.search.add_page(page, &text.chars);
            }
            let undrawn = text.marks.iter().any(|m| !m.has_appearance);
            self.texts.insert(page, text);
            if undrawn {
                self.marks_changed(page);
            }
            new_text = true;
        }
        if new_text {
            self.jump_to_first_match();
        }
    }

    /// Pide el texto de las páginas que se están viendo, antes que el de las demás.
    pub fn request_texts(&mut self, shown: impl IntoIterator<Item = usize>) {
        self.text_worker.request(shown, true);
    }

    /// Páginas que se terminaron de dibujar desde la última vez.
    pub fn take_images(&self) -> Vec<Rendered> {
        self.pool.poll()
    }

    /// Reemplaza la lista de dibujos pedidos, en orden de prioridad.
    pub fn request_images(&self, wanted: Vec<Job>) {
        self.pool.set_wanted(wanted);
    }

    /// Versión de las anotaciones y los campos de una página: aumenta con cada cambio.
    pub fn revision(&self, page: usize) -> u32 {
        self.revisions.get(&page).copied().unwrap_or(0)
    }

    // --- Búsqueda y selección ----------------------------------------------------------------

    /// Parte seleccionada de una página, como rango de caracteres.
    pub fn selected_range(&self, page: usize) -> Option<Range<usize>> {
        let text = self.texts.get(&page)?;
        self.selection?.range_in(page, text.chars.len())
    }

    pub fn texts_loaded(&self) -> usize {
        self.texts.len()
    }

    /// Aplica el texto escrito. Devuelve `false` si la consulta no cambió.
    pub fn start_search(&mut self) -> bool {
        let input = self.search.input.clone();
        if !self.search.set_query(&input, self.navigation.current_page) {
            return false;
        }
        for (&page, text) in &self.texts {
            self.search.add_page(page, &text.chars);
        }
        let (count, from) = (self.doc.page_count(), self.navigation.current_page);
        self.text_worker
            .request((from..count).chain(0..from), false);
        self.jump_to_first_match();
        true
    }

    pub fn clear_search(&mut self) {
        self.search = Search::default();
    }

    pub fn search_step(&mut self, forward: bool) {
        self.search.step(forward, self.navigation.current_page);
        self.show_current_match();
    }

    fn jump_to_first_match(&mut self) {
        let (count, texts) = (self.doc.page_count(), &self.texts);
        if self
            .search
            .try_first_jump(count, |page| texts.contains_key(&page))
        {
            self.show_current_match();
        }
    }

    fn show_current_match(&mut self) {
        let Some((page, range)) = self.search.current_range() else {
            return;
        };
        let y = self
            .texts
            .get(&page)
            .and_then(|t| t.highlight_rects(range).first().map(|r| r[1]))
            // Un poco de contexto por encima de la coincidencia.
            .map(|y| self.navigation.with_context(y));
        self.go_to(Destination { page, y });
    }

    /// El texto seleccionado, si hay alguno.
    pub fn selected_text(&self) -> Option<String> {
        let selection = self.selection?;
        let (a, b) = (selection.anchor.0, selection.head.0);
        let parts: Vec<String> = (a.min(b)..=a.max(b))
            .filter_map(|page| {
                let text = self.texts.get(&page)?;
                Some(text.text(selection.range_in(page, text.chars.len())?))
            })
            .collect();
        let text = parts.join("\n");
        (!text.is_empty()).then_some(text)
    }

    // --- Anotaciones --------------------------------------------------------------------------

    pub fn is_modified(&self) -> bool {
        self.unsaved || !self.pending.is_empty()
    }

    pub fn mark_saved(&mut self) {
        self.unsaved = false;
    }

    /// Resalta, subraya o tacha el texto seleccionado.
    pub fn mark_selection(&mut self, kind: Kind, color: usize) {
        let Some(selection) = self.selection.take() else {
            return;
        };
        let (a, b) = (selection.anchor.0, selection.head.0);
        let mut new = Vec::new();
        for page in a.min(b)..=a.max(b) {
            let Some(text) = self.texts.get(&page) else {
                continue;
            };
            let Some(range) = selection.range_in(page, text.chars.len()) else {
                continue;
            };
            let rects = text.highlight_rects(range);
            if !rects.is_empty() {
                new.push(Annotation {
                    page,
                    kind,
                    rects,
                    color: kind.color(color),
                    text: String::new(),
                });
            }
        }
        self.annotate(new);
    }

    /// Actualiza lo que los hilos de dibujo pintan en una página.
    pub(super) fn marks_changed(&mut self, page: usize) {
        let new = self.pending.iter().filter(|h| h.page == page).cloned();
        // Los que ya están en el PDF pero no traen su propio dibujo.
        let saved = self
            .texts
            .get(&page)
            .into_iter()
            .flat_map(|t| t.marks.iter().filter(|m| !m.has_appearance))
            .map(|m| m.annotation.clone());
        let marks: Vec<Annotation> = new.chain(saved).collect();
        self.overlays
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(page, marks);
        *self.revisions.entry(page).or_default() += 1;
    }

    /// Incorpora las anotaciones nuevas al documento en memoria, listo para guardar.
    pub fn commit(&mut self) -> Result<(), String> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let bytes = self.doc.with_changes(&Changes {
            added: &self.pending,
            ..Changes::default()
        })?;
        let mut pages: Vec<usize> = self.pending.iter().map(|h| h.page).collect();
        pages.dedup();
        self.replace_doc(bytes, &pages);
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        self.pending.clear();
        for page in pages {
            self.marks_changed(page);
        }
        Ok(())
    }

    /// Cambia el documento por su versión modificada sin mover la vista.
    pub(super) fn replace_doc(&mut self, bytes: Arc<Vec<u8>>, changed: &[usize]) {
        let doc = match self.doc.reopen(bytes) {
            Ok(doc) => Arc::new(doc),
            Err(_) => {
                self.error = Some("No se pudo aplicar el cambio al PDF.".into());
                return;
            }
        };
        self.pool = RenderPool::new(&doc, &self.overlays, &self.ctx);
        self.text_worker = TextWorker::new(&doc, &self.ctx);
        // El texto no cambia al anotar: solo se actualiza la lista de anotaciones.
        for &page in changed {
            if let Some(text) = self.texts.get_mut(&page) {
                text.marks = doc.marks(page);
            }
        }
        self.text_worker.mark_done(self.texts.keys().copied());
        if self.search.is_active() {
            self.text_worker.request(0..doc.page_count(), false);
        }
        self.doc = doc;
        for &page in changed {
            self.marks_changed(page);
        }
        self.unsaved = true;
    }
}
