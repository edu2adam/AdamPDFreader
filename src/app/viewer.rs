//! Vista de un documento: desplazamiento, zoom, selección, búsqueda y miniaturas.

use crate::layout::{Anchor, GAP, Layout, UNITS, clamp_offset, rotated};
use crate::pdf::highlight::{Highlight, Mark};
use crate::pdf::render::{Job, JobKind, Overlays, RenderPool, rotation_transform};
use crate::pdf::text::{PageText, TextWorker, contains};
use crate::pdf::{Destination, Document, LinkTarget};
use crate::platform::{self, IS_MOBILE};
use crate::search::Search;
use eframe::egui::{self, Color32, CursorIcon, Key, Pos2, Rect, Sense, Stroke, Vec2, pos2, vec2};
use hayro::kurbo;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError};

pub const MIN_ZOOM: f32 = 0.1;
pub const MAX_ZOOM: f32 = 10.0;

/// Tope de píxeles de una página completa. Con más zoom se dibuja solo la zona visible.
const MAX_PAGE_PIXELS: f32 = if IS_MOBILE { 5.0e6 } else { 9.0e6 };
/// Memoria de vídeo para páginas; al pasarse se descartan las menos usadas.
const TEXTURE_BUDGET: usize = if IS_MOBILE { 120 << 20 } else { 320 << 20 };
/// Las zonas se piden en múltiplos de este tamaño, para no redibujar por cada píxel.
const REGION_STEP: f32 = 256.0;
/// Tiempo sin cambios de zoom antes de volver a dibujar en la resolución final.
const ZOOM_SETTLE: f64 = 0.12;

#[derive(Clone, Copy, PartialEq)]
pub enum Fit {
    None,
    Width,
    Page,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tool {
    Select,
    Highlight,
    Hand,
}

/// Opciones de la barra que afectan a la vista.
#[derive(Clone, Copy)]
pub struct Options {
    pub tool: Tool,
    pub color: [u8; 3],
    pub invert: bool,
}

/// Cambio que se puede deshacer y rehacer.
#[derive(Clone)]
enum Action {
    Added(Vec<Highlight>),
    /// Se quitó un resaltado que todavía no se había guardado.
    Removed(Highlight),
    /// Se quitó uno que ya estaba dentro del PDF.
    RemovedMark(usize, Mark),
}

/// Posición en el texto: página e índice entre caracteres.
type Caret = (usize, usize);

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Selection {
    pub anchor: Caret,
    pub head: Caret,
}

impl Selection {
    /// Parte seleccionada de una página que tiene `len` caracteres.
    fn range_in(&self, page: usize, len: usize) -> Option<Range<usize>> {
        let (start, end) = if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        };
        if page < start.0 || page > end.0 {
            return None;
        }
        let from = if page == start.0 { start.1.min(len) } else { 0 };
        let to = if page == end.0 { end.1.min(len) } else { len };
        (from < to).then_some(from..to)
    }
}

/// Clase de textura: cada página guarda como mucho una de cada una.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    Page,
    Region,
    Thumbnail,
    Presentation,
}

struct Texture {
    job: Job,
    /// `None` si la página no se pudo dibujar.
    handle: Option<egui::TextureHandle>,
    last_used: u64,
}

pub struct Viewer {
    pub doc: Arc<Document>,
    pub name: String,
    pub path: PathBuf,
    ctx: egui::Context,
    id: egui::Id,
    pool: RenderPool,
    overlays: Overlays,
    /// Versión de los resaltados de cada página (0 si nunca cambiaron).
    revisions: HashMap<usize, u32>,
    text_worker: TextWorker,
    texts: HashMap<usize, PageText>,
    textures: HashMap<(usize, Slot), Texture>,
    /// Lo que hace falta dibujar, en orden de prioridad. Se rearma en cada cuadro.
    wanted: Vec<Job>,
    frame: u64,

    pub zoom: f32,
    pub fit: Fit,
    rotation: u8,
    layout: Layout,
    /// Parámetros con los que se calculó `layout`.
    layout_key: Option<(f32, u8, Vec2)>,
    offset: Vec2,
    pub viewport: Vec2,
    pending_offset: Option<Vec2>,
    pending_dest: Option<Destination>,
    /// Punto de la vista que queda fijo en el próximo cambio de zoom (por defecto, el centro).
    zoom_focus: Option<Vec2>,
    last_zoom_change: f64,

    pub current_page: usize,
    pub search: Search,
    pub selection: Option<Selection>,

    /// Resaltados hechos en esta sesión que todavía no están dentro de `doc`.
    pub pending: Vec<Highlight>,
    undo: Vec<Action>,
    redo: Vec<Action>,
    /// `doc` tiene cambios que no están en el disco.
    unsaved: bool,
    /// Zona que se está marcando en una página sin texto: página y dos esquinas.
    area: Option<(usize, Pos2, Pos2)>,
    /// Dónde se abrió el menú contextual: página y punto.
    menu_at: Option<(usize, f32, f32)>,
    /// Problema para mostrarle al usuario.
    pub error: Option<String>,
    /// Última actividad del puntero durante una presentación.
    pointer_active: f64,
    last_wheel: f64,

    thumbs_visible: Range<usize>,
    thumbs_current: usize,
}

impl Viewer {
    pub fn new(doc: Arc<Document>, path: PathBuf, ctx: &egui::Context) -> Self {
        let overlays = Overlays::default();
        Self {
            name: doc.name.clone(),
            path,
            ctx: ctx.clone(),
            id: egui::Id::unique(Arc::as_ptr(&doc)),
            pool: RenderPool::new(&doc, &overlays, ctx),
            overlays,
            revisions: HashMap::new(),
            text_worker: TextWorker::new(&doc, ctx),
            doc,
            texts: HashMap::new(),
            textures: HashMap::new(),
            wanted: Vec::new(),
            frame: 0,
            zoom: 1.0,
            fit: Fit::Width,
            rotation: 0,
            layout: Layout::default(),
            layout_key: None,
            offset: Vec2::ZERO,
            viewport: Vec2::ZERO,
            pending_offset: None,
            pending_dest: None,
            zoom_focus: None,
            last_zoom_change: f64::NEG_INFINITY,
            current_page: 0,
            search: Search::default(),
            selection: None,
            pending: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            unsaved: false,
            area: None,
            menu_at: None,
            error: None,
            pointer_active: 0.0,
            last_wheel: 0.0,
            thumbs_visible: 0..0,
            thumbs_current: usize::MAX,
        }
    }

    // --- Navegación ------------------------------------------------------------------------

    pub fn go_to_page(&mut self, page: usize) {
        self.go_to(Destination { page, y: None });
    }

    pub fn go_to(&mut self, dest: Destination) {
        let page = dest.page.min(self.doc.page_count() - 1);
        self.pending_dest = Some(Destination { page, y: dest.y });
    }

    pub fn scroll_by(&mut self, delta: Vec2) {
        let from = self.pending_offset.unwrap_or(self.offset);
        self.pending_offset = Some(clamp_offset(from + delta, &self.layout, self.viewport));
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        self.fit = Fit::None;
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    }

    pub fn zoom_step(&mut self, closer: bool) {
        const STEPS: [f32; 15] = [
            0.1, 0.25, 0.5, 0.67, 0.75, 0.9, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 10.0,
        ];
        let next = if closer {
            STEPS.iter().find(|&&s| s > self.zoom * 1.01)
        } else {
            STEPS.iter().rev().find(|&&s| s < self.zoom * 0.99)
        };
        if let Some(&zoom) = next {
            self.set_zoom(zoom);
        }
    }

    pub fn rotate(&mut self, quarter_turns: u8) {
        self.rotation = (self.rotation + quarter_turns) % 4;
        self.pending_dest = Some(Destination {
            page: self.current_page,
            y: None,
        });
    }

    // --- Búsqueda y selección ----------------------------------------------------------------

    pub fn texts_loaded(&self) -> usize {
        self.texts.len()
    }

    /// Aplica el texto escrito. Devuelve `false` si la consulta no cambió.
    pub fn start_search(&mut self) -> bool {
        let input = self.search.input.clone();
        if !self.search.set_query(&input, self.current_page) {
            return false;
        }
        for (&page, text) in &self.texts {
            self.search.add_page(page, &text.chars);
        }
        let (count, from) = (self.doc.page_count(), self.current_page);
        self.text_worker
            .request((from..count).chain(0..from), false);
        self.jump_to_first_match();
        true
    }

    pub fn clear_search(&mut self) {
        self.search = Search::default();
    }

    pub fn search_step(&mut self, forward: bool) {
        self.search.step(forward, self.current_page);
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
            .map(|y| (y - self.viewport.y / (self.zoom * UNITS) * 0.3).max(0.0));
        self.go_to(Destination { page, y });
    }

    pub fn copy_selection(&self, ctx: &egui::Context) {
        let Some(selection) = self.selection else {
            return;
        };
        let (a, b) = (selection.anchor.0, selection.head.0);
        let parts: Vec<String> = (a.min(b)..=a.max(b))
            .filter_map(|page| {
                let text = self.texts.get(&page)?;
                Some(text.text(selection.range_in(page, text.chars.len())?))
            })
            .collect();
        let text = parts.join("\n");
        if !text.is_empty() {
            platform::copy_text(ctx, text);
        }
    }

    // --- Resaltados --------------------------------------------------------------------------

    pub fn is_modified(&self) -> bool {
        self.unsaved || !self.pending.is_empty()
    }

    pub fn mark_saved(&mut self) {
        self.unsaved = false;
    }

    /// Resalta el texto seleccionado.
    pub fn highlight_selection(&mut self, color: [u8; 3]) {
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
                new.push(Highlight { page, rects, color });
            }
        }
        self.add_highlights(new);
    }

    /// Actualiza lo que los hilos de dibujo pintan en una página.
    fn marks_changed(&mut self, page: usize) {
        let new = self.pending.iter().filter(|h| h.page == page).cloned();
        // Los que ya están en el PDF pero no traen su propio dibujo.
        let saved = self
            .texts
            .get(&page)
            .into_iter()
            .flat_map(|t| t.marks.iter().filter(|m| !m.has_appearance))
            .map(|m| Highlight {
                page,
                rects: m.rects.clone(),
                color: m.color,
            });
        let marks: Vec<Highlight> = new.chain(saved).collect();
        self.overlays
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(page, marks);
        *self.revisions.entry(page).or_default() += 1;
    }

    /// Anota un cambio nuevo. Lo que se había deshecho ya no se puede rehacer.
    fn did(&mut self, action: Action) {
        self.undo.push(action);
        self.redo.clear();
    }

    fn insert(&mut self, new: &[Highlight]) {
        for highlight in new {
            self.pending.push(highlight.clone());
            self.marks_changed(highlight.page);
        }
    }

    fn add_highlights(&mut self, new: Vec<Highlight>) {
        if !new.is_empty() {
            self.insert(&new);
            self.did(Action::Added(new));
        }
    }

    /// Quita un resaltado por su contenido, esté o no guardado. `false` si hubo un error.
    fn take_out(&mut self, highlight: &Highlight) -> bool {
        let page = highlight.page;
        if let Some(i) = self.pending.iter().rposition(|h| h == highlight) {
            self.pending.remove(i);
            self.marks_changed(page);
            return true;
        }
        let marks = self.doc.marks(page);
        match marks.into_iter().rev().find(|m| m.matches(highlight)) {
            Some(mark) => self.remove_mark(page, mark),
            None => true, // ya no está
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Deshace el último cambio en los resaltados, aunque ya se haya guardado.
    pub fn undo(&mut self) {
        let Some(action) = self.undo.pop() else {
            return;
        };
        let (page, ok) = match &action {
            Action::Added(list) => {
                let ok = list.iter().rev().all(|h| self.take_out(h));
                (list[0].page, ok)
            }
            Action::Removed(highlight) => {
                self.insert(std::slice::from_ref(highlight));
                (highlight.page, true)
            }
            Action::RemovedMark(page, mark) => {
                let restored = [(*page, mark.clone())];
                let bytes = self.doc.with_changes(&[], &[], &restored);
                (*page, self.apply(bytes, *page))
            }
        };
        if ok {
            self.redo.push(action);
            self.reveal(page);
        }
    }

    pub fn redo(&mut self) {
        let Some(action) = self.redo.pop() else {
            return;
        };
        let (page, ok) = match &action {
            Action::Added(list) => {
                self.insert(list);
                (list[0].page, true)
            }
            Action::Removed(highlight) => (highlight.page, self.take_out(highlight)),
            Action::RemovedMark(page, mark) => (*page, self.remove_mark(*page, mark.clone())),
        };
        if ok {
            self.undo.push(action);
            self.reveal(page);
        }
    }

    /// Si el cambio fue en una página que no se ve, va hasta ella.
    fn reveal(&mut self, page: usize) {
        let top = self.offset.y;
        let shown = self.layout.visible(top, top + self.viewport.y);
        if !shown.contains(&page) {
            self.go_to_page(page);
        }
    }

    fn has_highlight_at(&self, page: usize, x: f32, y: f32) -> bool {
        let hit = |rects: &[[f32; 4]]| rects.iter().any(|&r| contains(r, x, y));
        self.pending.iter().any(|h| h.page == page && hit(&h.rects))
            || self
                .texts
                .get(&page)
                .is_some_and(|t| t.marks.iter().any(|m| hit(&m.rects)))
    }

    /// Quita el resaltado que está en ese punto, sea nuevo o ya guardado en el PDF.
    fn remove_highlight_at(&mut self, page: usize, x: f32, y: f32) {
        let hit = |rects: &[[f32; 4]]| rects.iter().any(|&r| contains(r, x, y));
        if let Some(i) = self
            .pending
            .iter()
            .rposition(|h| h.page == page && hit(&h.rects))
        {
            let highlight = self.pending.remove(i);
            self.marks_changed(page);
            self.did(Action::Removed(highlight));
            return;
        }
        let mark = self
            .texts
            .get(&page)
            .and_then(|t| t.marks.iter().rev().find(|m| hit(&m.rects)))
            .cloned();
        if let Some(mark) = mark
            && self.remove_mark(page, mark.clone())
        {
            self.did(Action::RemovedMark(page, mark));
        }
    }

    fn remove_mark(&mut self, page: usize, mark: Mark) -> bool {
        let bytes = self.doc.with_changes(&[], &[(page, mark)], &[]);
        self.apply(bytes, page)
    }

    fn apply(&mut self, bytes: Result<Arc<Vec<u8>>, String>, page: usize) -> bool {
        match bytes {
            Ok(bytes) => self.replace_doc(bytes, &[page]),
            Err(e) => self.error = Some(e),
        }
        self.error.is_none()
    }

    /// Incorpora los resaltados nuevos al documento en memoria, listo para guardar.
    pub fn commit(&mut self) -> Result<(), String> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let bytes = self.doc.with_changes(&self.pending, &[], &[])?;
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
    fn replace_doc(&mut self, bytes: Arc<Vec<u8>>, changed: &[usize]) {
        let doc = match self.doc.reopen(bytes) {
            Ok(doc) => Arc::new(doc),
            Err(_) => {
                self.error = Some("No se pudo aplicar el cambio al PDF.".into());
                return;
            }
        };
        self.pool = RenderPool::new(&doc, &self.overlays, &self.ctx);
        self.text_worker = TextWorker::new(&doc, &self.ctx);
        // El texto no cambia al resaltar: solo se actualiza la lista de resaltados.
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

    /// Pinta los resaltados de forma provisoria, hasta que esté listo el dibujo que los
    /// incluye.
    fn draw_marks(&self, ui: &egui::Ui, page: usize, slot: Slot, rect: Rect) {
        let revision = self.revisions.get(&page).copied().unwrap_or(0);
        if self
            .textures
            .get(&(page, slot))
            .is_none_or(|t| t.job.revision == revision)
        {
            return;
        }
        let paint = |rects: &[[f32; 4]], [r, g, b]: [u8; 3]| {
            let color = Color32::from_rgba_unmultiplied(r, g, b, 120);
            for &r in rects {
                ui.painter()
                    .rect_filled(self.to_screen(page, rect, r), 0.0, color);
            }
        };
        for h in self.pending.iter().filter(|h| h.page == page) {
            paint(&h.rects, h.color);
        }
        if let Some(text) = self.texts.get(&page) {
            for mark in text.marks.iter().filter(|m| !m.has_appearance) {
                paint(&mark.rects, mark.color);
            }
        }
    }

    fn context_menu(&mut self, ui: &mut egui::Ui, options: Options) {
        let on_highlight = self
            .menu_at
            .filter(|&(page, x, y)| self.has_highlight_at(page, x, y));
        if self.selection.is_some() {
            if ui.button("Copiar").clicked() {
                self.copy_selection(ui.ctx());
                ui.close();
            }
            if ui.button("Resaltar").clicked() {
                self.highlight_selection(options.color);
                ui.close();
            }
        }
        if let Some((page, x, y)) = on_highlight
            && ui.button("Quitar resaltado").clicked()
        {
            self.remove_highlight_at(page, x, y);
            ui.close();
        }
        if self.selection.is_none() && on_highlight.is_none() {
            ui.weak("Seleccioná texto para copiarlo o resaltarlo.");
        }
    }

    // --- Coordenadas -------------------------------------------------------------------------

    /// De la pantalla al espacio de página.
    fn to_page(&self, page: usize, page_rect: Rect, pos: Pos2) -> (f32, f32) {
        let p = (pos - page_rect.min) / (self.zoom * UNITS);
        let p = rotation_transform(self.rotation, self.doc.sizes[page]).inverse()
            * kurbo::Point::new(p.x.into(), p.y.into());
        (p.x as f32, p.y as f32)
    }

    /// Del espacio de página a la pantalla.
    fn to_screen(&self, page: usize, page_rect: Rect, [x0, y0, x1, y1]: [f32; 4]) -> Rect {
        let r = rotation_transform(self.rotation, self.doc.sizes[page])
            .transform_rect_bbox(kurbo::Rect::new(x0.into(), y0.into(), x1.into(), y1.into()));
        let scale = self.zoom * UNITS;
        Rect::from_min_max(
            page_rect.min + vec2(r.x0 as f32, r.y0 as f32) * scale,
            page_rect.min + vec2(r.x1 as f32, r.y1 as f32) * scale,
        )
    }

    // --- Lienzo ------------------------------------------------------------------------------

    fn receive(&mut self, ctx: &egui::Context) {
        for done in self.pool.poll() {
            let slot = match done.job.kind {
                JobKind::Page => Slot::Page,
                JobKind::Region { .. } => Slot::Region,
                JobKind::Thumbnail => Slot::Thumbnail,
                JobKind::Presentation => Slot::Presentation,
            };
            let handle = done.image.map(|image| {
                ctx.load_texture(
                    format!("pagina-{}", done.job.page),
                    image,
                    egui::TextureOptions::LINEAR,
                )
            });
            self.textures.insert(
                (done.job.page, slot),
                Texture {
                    job: done.job,
                    handle,
                    last_used: self.frame,
                },
            );
        }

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

    /// Recalcula zoom y disposición; si cambian, conserva el punto que se está mirando.
    fn update_layout(&mut self, ctx: &egui::Context, viewport: Vec2) {
        let mut widest = 1.0_f32;
        let mut tallest = 1.0_f32;
        for &size in &self.doc.sizes {
            let s = rotated(size, self.rotation) * UNITS;
            widest = widest.max(s.x);
            tallest = tallest.max(s.y);
        }
        let by_width = (viewport.x - 2.0 * GAP) / widest;
        let by_height = (viewport.y - 2.0 * GAP) / tallest;
        match self.fit {
            Fit::None => {}
            Fit::Width => self.zoom = by_width.clamp(MIN_ZOOM, MAX_ZOOM),
            Fit::Page => self.zoom = by_width.min(by_height).clamp(MIN_ZOOM, MAX_ZOOM),
        }

        let key = (self.zoom, self.rotation, viewport);
        if self.layout_key == Some(key) {
            return;
        }
        let layout = Layout::new(&self.doc.sizes, self.rotation, self.zoom, viewport);
        if let Some((old_zoom, _, _)) = self.layout_key {
            let zoomed = old_zoom != self.zoom;
            let default_focus = if zoomed && self.fit == Fit::None {
                viewport / 2.0
            } else {
                Vec2::ZERO
            };
            let focus = self.zoom_focus.unwrap_or(default_focus);
            let anchor = Anchor::new(
                &self.layout,
                self.pending_offset.unwrap_or(self.offset),
                focus,
            );
            self.pending_offset = Some(anchor.offset(&layout, viewport));
            if zoomed {
                self.last_zoom_change = ctx.input(|i| i.time);
            }
        }
        self.zoom_focus = None;
        self.layout = layout;
        self.layout_key = Some(key);
    }

    pub fn canvas(&mut self, ui: &mut egui::Ui, options: Options) {
        let ctx = ui.ctx().clone();
        self.frame += 1;
        self.receive(&ctx);

        let view = ui.available_rect_before_wrap();
        self.viewport = view.size();

        // Ctrl+rueda o pellizco: zoom centrado en el puntero.
        let (zoom_delta, pointer, touch) =
            ctx.input(|i| (i.zoom_delta(), i.pointer.latest_pos(), i.multi_touch()));
        let focus = touch.map(|t| t.center_pos).or(pointer);
        if let Some(focus) = focus.filter(|&p| zoom_delta != 1.0 && view.contains(p)) {
            self.set_zoom(self.zoom * zoom_delta);
            self.zoom_focus = Some(focus - view.min);
        }

        self.update_layout(&ctx, view.size());
        if let Some(dest) = self.pending_dest.take() {
            let rect = self.layout.pages[dest.page];
            // Con la página girada la altura del destino ya no es vertical: se va al inicio.
            let y = dest.y.filter(|_| self.rotation == 0).unwrap_or(0.0);
            let target = vec2(
                self.pending_offset.unwrap_or(self.offset).x,
                rect.min.y - GAP / 2.0 + y * self.zoom * UNITS,
            );
            self.pending_offset = Some(clamp_offset(target, &self.layout, view.size()));
        }

        let mut area = egui::ScrollArea::both()
            .id_salt(self.id)
            .auto_shrink(false)
            .content_margin(0.0)
            .scroll_source(egui::scroll_area::ScrollSource {
                drag: match options.tool {
                    Tool::Hand => egui::scroll_area::DragScroll::Always,
                    _ => egui::scroll_area::DragScroll::Never,
                },
                ..Default::default()
            });
        if let Some(offset) = self.pending_offset.take() {
            area = area.scroll_offset(offset);
        }
        // Sin el difuminado de los bordes, que taparía parte del documento.
        ui.spacing_mut().scroll.fade.strength = 0.0;
        let output = area.show_viewport(ui, |ui, visible| {
            let content = ui.max_rect().min;
            ui.allocate_rect(
                Rect::from_min_size(content, self.layout.size),
                Sense::empty(),
            );
            self.pages(ui, content.to_vec2(), visible, view, options);
        });
        self.offset = output.state.clamped_offset();
    }

    fn pages(
        &mut self,
        ui: &mut egui::Ui,
        content: Vec2,
        visible: Rect,
        view: Rect,
        options: Options,
    ) {
        let Options { tool, invert, .. } = options;
        let shown = self.layout.visible(visible.min.y, visible.max.y);
        self.current_page = self.layout.page_at(visible.min.y + visible.height() * 0.35);
        self.text_worker.request(shown.clone(), true);

        let sense = match tool {
            Tool::Hand => Sense::click(),
            _ => Sense::click_and_drag(),
        };
        let response = ui.interact(view, ui.scope_id().with("paginas"), sense);
        self.interact(ui, &response, content, options);
        response.context_menu(|ui| self.context_menu(ui, options));

        // Primero las páginas visibles; después, las vecinas, para que el avance sea fluido.
        for page in shown.clone() {
            let rect = self.layout.pages[page].translate(content);
            self.draw_page(ui, page, rect, view, invert);
        }
        let neighbors = [shown.end, shown.start.wrapping_sub(1)];
        for page in neighbors {
            if page < self.doc.page_count() {
                self.page_texture(ui.ctx(), page, invert);
            }
        }
    }

    fn settled(&self, ctx: &egui::Context) -> bool {
        let wait = ZOOM_SETTLE - (ctx.input(|i| i.time) - self.last_zoom_change);
        if wait > 0.0 {
            ctx.request_repaint_after_secs(wait as f32 + 0.01);
        }
        wait <= 0.0
    }

    /// Escala en píxeles por punto PDF: la ideal y la que entra en el tope de memoria.
    fn scales(&self, ctx: &egui::Context, page: usize) -> (f32, f32) {
        let ideal = self.zoom * UNITS * ctx.pixels_per_point();
        let (w, h) = self.doc.sizes[page];
        let max_side = ctx.input(|i| i.max_texture_side).min(8192) as f32;
        let limit = (MAX_PAGE_PIXELS / (w * h)).sqrt().min(max_side / w.max(h));
        (ideal, ideal.min(limit))
    }

    /// Textura de la página completa. Si no está al día la pide, y mientras tanto
    /// devuelve la que haya, aunque sea de otra resolución.
    fn page_texture(
        &mut self,
        ctx: &egui::Context,
        page: usize,
        invert: bool,
    ) -> Option<egui::TextureHandle> {
        let (_, scale) = self.scales(ctx, page);
        let size = rotated(self.doc.sizes[page], self.rotation) * scale;
        let job = Job::new(
            JobKind::Page,
            page,
            (size.x.round() as u16, size.y.round() as u16),
            scale,
            self.rotation,
            invert,
        );
        self.texture(ctx, Slot::Page, job)
    }

    fn texture(
        &mut self,
        ctx: &egui::Context,
        slot: Slot,
        job: Job,
    ) -> Option<egui::TextureHandle> {
        let mut job = job;
        job.revision = self.revisions.get(&job.page).copied().unwrap_or(0);
        let settled = matches!(slot, Slot::Thumbnail | Slot::Presentation) || self.settled(ctx);
        let entry = self.textures.get_mut(&(job.page, slot));
        let up_to_date = entry.as_ref().is_some_and(|t| t.job == job);
        if !up_to_date && (settled || entry.is_none()) {
            self.wanted.push(job);
        }
        let entry = entry?;
        entry.last_used = self.frame;
        let usable = entry.job.rotation == job.rotation && entry.job.invert == job.invert;
        entry.handle.clone().filter(|_| usable)
    }

    fn draw_page(&mut self, ui: &egui::Ui, page: usize, rect: Rect, view: Rect, invert: bool) {
        let ctx = ui.ctx();
        let painter = ui.painter();
        let ppp = ctx.pixels_per_point();
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let paper = if invert {
            Color32::from_gray(24)
        } else {
            Color32::WHITE
        };
        // Alineada a píxeles enteros, para que el texto no salga borroso.
        let snap = |p: Pos2| pos2((p.x * ppp).round() / ppp, (p.y * ppp).round() / ppp);
        let rect = Rect::from_min_size(snap(rect.min), rect.size());

        let shadow = egui::epaint::Shadow {
            offset: [0, 1],
            blur: 6,
            spread: 0,
            color: Color32::from_black_alpha(70),
        };
        painter.add(shadow.as_shape(rect, 0.0));
        painter.rect_filled(rect, 0.0, paper);

        let (ideal, capped) = self.scales(ctx, page);
        if let Some(texture) = self.page_texture(ctx, page, invert) {
            let exact = texture.resolution_vec2() / ppp;
            let same_size = (exact - rect.size()).abs().max_elem() < 1.5 / ppp;
            let target = if same_size {
                Rect::from_min_size(rect.min, exact)
            } else {
                rect
            };
            painter.image(texture.id(), target, uv, Color32::WHITE);
        } else if let Some(Texture { handle: None, .. }) = self.textures.get(&(page, Slot::Page)) {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "No se pudo mostrar esta página",
                egui::FontId::proportional(16.0),
                Color32::GRAY,
            );
        }

        if ideal > capped * 1.02 {
            self.draw_region(ui, page, rect, view, ideal, invert);
        }
        self.draw_marks(ui, page, Slot::Page, rect);
        self.draw_highlights(ui, page, rect);
    }

    /// Con mucho zoom, encima de la página se dibuja la zona visible en alta resolución.
    fn draw_region(
        &mut self,
        ui: &egui::Ui,
        page: usize,
        rect: Rect,
        view: Rect,
        scale: f32,
        invert: bool,
    ) {
        let ctx = ui.ctx();
        let ppp = ctx.pixels_per_point();
        let full = rotated(self.doc.sizes[page], self.rotation) * scale;
        let seen = rect.intersect(view);
        if !seen.is_positive() {
            return;
        }
        let min = (((seen.min - rect.min) * ppp) / REGION_STEP).floor() * REGION_STEP;
        let max = ((((seen.max - rect.min) * ppp) / REGION_STEP).ceil() * REGION_STEP).min(full);
        let max_side = ctx.input(|i| i.max_texture_side).min(8192) as f32;
        let size = (max - min).min(Vec2::splat(max_side));
        let job = Job::new(
            JobKind::Region {
                x: min.x as u32,
                y: min.y as u32,
            },
            page,
            (size.x.ceil() as u16, size.y.ceil() as u16),
            scale,
            self.rotation,
            invert,
        );
        if let Some(texture) = self.texture(ctx, Slot::Region, job) {
            // Puede ser la zona de hace un instante: se ubica según sus propios datos.
            let Some(entry) = self.textures.get(&(page, Slot::Region)) else {
                return;
            };
            let JobKind::Region { x, y } = entry.job.kind else {
                return;
            };
            let to_screen = self.zoom * UNITS / entry.job.scale();
            let target = Rect::from_min_size(
                rect.min + vec2(x as f32, y as f32) * to_screen,
                texture.resolution_vec2() * to_screen,
            );
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(texture.id(), target, uv, Color32::WHITE);
        }
    }

    fn draw_highlights(&self, ui: &egui::Ui, page: usize, rect: Rect) {
        let Some(text) = self.texts.get(&page) else {
            return;
        };
        let paint = |range: Range<usize>, color: Color32| {
            for r in text.highlight_rects(range) {
                let r = self.to_screen(page, rect, r);
                ui.painter().rect_filled(r, 2.0, color);
            }
        };
        let current = self.search.current_range();
        for range in self.search.matches.get(&page).into_iter().flatten() {
            let is_current = current
                .as_ref()
                .is_some_and(|(p, r)| *p == page && r == range);
            let color = if is_current {
                Color32::from_rgba_unmultiplied(255, 120, 0, 120)
            } else {
                Color32::from_rgba_unmultiplied(255, 210, 0, 90)
            };
            paint(range.clone(), color);
        }
        let selected = self
            .selection
            .and_then(|s| s.range_in(page, text.chars.len()));
        if let Some(range) = selected {
            paint(range, Color32::from_rgba_unmultiplied(40, 120, 255, 85));
        }
        if let Some((p, a, b)) = self.area
            && p == page
        {
            let r = Rect::from_two_pos(a, b);
            let r = self.to_screen(page, rect, [r.min.x, r.min.y, r.max.x, r.max.y]);
            ui.painter()
                .rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(255, 210, 0, 90));
        }
    }

    // --- Puntero -----------------------------------------------------------------------------

    fn interact(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        content: Vec2,
        options: Options,
    ) {
        let tool = options.tool;
        let Some(pos) = response.interact_pointer_pos().or(response.hover_pos()) else {
            return;
        };
        let page = self.layout.page_at(pos.y - content.y);
        let page_rect = self.layout.pages[page].translate(content);
        let (x, y) = self.to_page(page, page_rect, pos);
        let text = self.texts.get(&page);
        let link = text
            .filter(|_| page_rect.contains(pos))
            .and_then(|t| t.link_at(x, y))
            .map(|l| l.target.clone());

        if response.secondary_clicked() {
            self.menu_at = Some((page, x, y));
        }

        if response.drag_stopped() && tool == Tool::Highlight {
            if let Some((page, a, b)) = self.area.take() {
                let r = Rect::from_two_pos(a, b);
                if r.width() > 3.0 && r.height() > 3.0 {
                    self.add_highlights(vec![Highlight {
                        page,
                        rects: vec![[r.min.x, r.min.y, r.max.x, r.max.y]],
                        color: options.color,
                    }]);
                }
            }
            self.highlight_selection(options.color);
            return;
        }

        if response.dragged_by(egui::PointerButton::Primary) && tool != Tool::Hand {
            // El arrastre empieza donde se apretó el botón, no donde egui lo detectó.
            if response.drag_started()
                && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            {
                let page = self.layout.page_at(origin.y - content.y);
                let page_rect = self.layout.pages[page].translate(content);
                let (x, y) = self.to_page(page, page_rect, origin);
                // En una página escaneada no hay letras: se marca un rectángulo.
                let no_text = self.texts.get(&page).is_some_and(|t| t.chars.is_empty());
                self.area =
                    (no_text && tool == Tool::Highlight).then_some((page, pos2(x, y), pos2(x, y)));
                self.selection = self
                    .texts
                    .get(&page)
                    .and_then(|t| t.caret_at(x, y))
                    .map(|i| Selection {
                        anchor: (page, i),
                        head: (page, i),
                    });
            }
            if let Some((start_page, _, end)) = &mut self.area {
                if *start_page == page {
                    let (w, h) = self.doc.sizes[page];
                    *end = pos2(x.clamp(0.0, w), y.clamp(0.0, h));
                }
            } else if let Some(caret) = self.texts.get(&page).and_then(|t| t.caret_at(x, y))
                && let Some(selection) = &mut self.selection
            {
                selection.head = (page, caret);
            }
            self.autoscroll(ui, response.rect, pos);
            ui.ctx().set_cursor_icon(CursorIcon::Text);
            return;
        }

        if response.double_clicked() {
            self.selection = text.and_then(|t| t.word_at(x, y)).map(|word| Selection {
                anchor: (page, word.start),
                head: (page, word.end),
            });
            if tool == Tool::Highlight {
                self.highlight_selection(options.color);
            }
        } else if response.clicked() {
            self.selection = None;
            match &link {
                Some(LinkTarget::Internal(dest)) => self.go_to(*dest),
                Some(LinkTarget::Url(url)) => {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
                None => {}
            }
        }

        if response.hovered() {
            let icon = if link.is_some() {
                CursorIcon::PointingHand
            } else if tool == Tool::Hand {
                if ui.input(|i| i.pointer.primary_down()) {
                    CursorIcon::Grabbing
                } else {
                    CursorIcon::Grab
                }
            } else if self.texts.get(&page).is_some_and(|t| t.is_over_text(x, y)) {
                CursorIcon::Text
            } else {
                CursorIcon::Default
            };
            ui.ctx().set_cursor_icon(icon);
            // Mostrar a dónde lleva un enlace antes de abrirlo.
            if let Some(LinkTarget::Url(url)) = link
                && !IS_MOBILE
            {
                response.clone().on_hover_text_at_pointer(url);
            }
        }
    }

    /// Al seleccionar cerca del borde, la vista avanza sola.
    fn autoscroll(&mut self, ui: &egui::Ui, view: Rect, pos: Pos2) {
        let speed = if pos.y < view.min.y + 20.0 {
            pos.y - (view.min.y + 20.0)
        } else if pos.y > view.max.y - 20.0 {
            pos.y - (view.max.y - 20.0)
        } else {
            return;
        };
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        self.scroll_by(vec2(0.0, speed * 12.0 * dt));
        ui.ctx().request_repaint();
    }

    // --- Miniaturas --------------------------------------------------------------------------

    /// Dibuja las miniaturas. Devuelve `true` si se eligió una página.
    pub fn thumbnails(&mut self, ui: &mut egui::Ui) -> bool {
        // Las miniaturas crecen con el panel, en escalones para no redibujarlas a cada píxel.
        let width = ((ui.available_width() - 24.0) / 20.0).floor() * 20.0;
        let width = width.clamp(80.0, 300.0);
        let thumb = vec2(width, width * 1.3);
        let row = thumb.y + 26.0;
        let step = row + ui.spacing().item_spacing.y;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("miniaturas")
            .auto_shrink(false);
        if self.thumbs_current != self.current_page {
            self.thumbs_current = self.current_page;
            if !self.thumbs_visible.contains(&self.current_page) {
                let center = self.current_page as f32 * step - ui.available_height() / 2.0;
                area = area.vertical_scroll_offset((center + step / 2.0).max(0.0));
            }
        }

        let mut clicked = None;
        let output = area.show_rows(ui, row, self.doc.page_count(), |ui, range| {
            for page in range.clone() {
                let (cell, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), row), Sense::click());
                if response.clicked() {
                    clicked = Some(page);
                }
                let size = rotated(self.doc.sizes[page], self.rotation);
                let size = size * (thumb.x / size.x).min(thumb.y / size.y);
                let center = pos2(cell.center().x, cell.min.y + thumb.y / 2.0 + 3.0);
                let rect = Rect::from_center_size(center, size);

                let ppp = ui.ctx().pixels_per_point();
                let pixels = size * ppp;
                let scale = pixels.x / rotated(self.doc.sizes[page], self.rotation).x;
                let job = Job::new(
                    JobKind::Thumbnail,
                    page,
                    (pixels.x.round() as u16, pixels.y.round() as u16),
                    scale,
                    self.rotation,
                    false,
                );
                ui.painter().rect_filled(rect, 0.0, Color32::WHITE);
                if let Some(texture) = self.texture(ui.ctx(), Slot::Thumbnail, job) {
                    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
                }
                let zoom = std::mem::replace(&mut self.zoom, scale / ppp / UNITS);
                self.draw_marks(ui, page, Slot::Thumbnail, rect);
                self.zoom = zoom;
                let selected = page == self.current_page;
                let visuals = ui.visuals();
                let stroke = if selected {
                    Stroke::new(2.5, visuals.selection.bg_fill)
                } else if response.hovered() {
                    Stroke::new(1.5, visuals.widgets.hovered.fg_stroke.color)
                } else {
                    visuals.widgets.noninteractive.bg_stroke
                };
                ui.painter()
                    .rect_stroke(rect, 0.0, stroke, egui::StrokeKind::Outside);
                let color = if selected {
                    visuals.strong_text_color()
                } else {
                    visuals.weak_text_color()
                };
                ui.painter().text(
                    pos2(cell.center().x, cell.max.y - 10.0),
                    egui::Align2::CENTER_CENTER,
                    page + 1,
                    egui::FontId::proportional(13.0),
                    color,
                );
            }
            range
        });
        self.thumbs_visible = output.inner;
        if let Some(page) = clicked {
            self.go_to_page(page);
        }
        clicked.is_some()
    }

    // --- Presentación ------------------------------------------------------------------------

    /// Una página por vez, a pantalla completa. Devuelve `true` cuando hay que salir.
    pub fn present(&mut self, ui: &mut egui::Ui, invert: bool) -> bool {
        let ctx = ui.ctx().clone();
        self.frame += 1;
        self.receive(&ctx);
        let view = ui.max_rect();
        ui.painter().rect_filled(view, 0.0, Color32::BLACK);

        let last = self.doc.page_count() - 1;
        let now = ctx.input(|i| i.time);
        let keys = |keys: &[Key]| {
            ctx.input_mut(|i| {
                keys.iter()
                    .map(|&k| i.count_and_consume_key(egui::Modifiers::NONE, k))
                    .sum::<usize>()
            })
        };
        let exit = keys(&[Key::Escape, Key::F5]) > 0;
        // Los controles inalámbricos para presentar envían Av Pág y Re Pág.
        let mut forward = keys(&[
            Key::ArrowRight,
            Key::ArrowDown,
            Key::PageDown,
            Key::Space,
            Key::Enter,
        ]);
        let mut back = keys(&[Key::ArrowLeft, Key::ArrowUp, Key::PageUp, Key::Backspace]);
        let wheel: f32 = ctx.input(|i| {
            i.events
                .iter()
                .map(|e| match e {
                    egui::Event::MouseWheel { delta, .. } => delta.y,
                    _ => 0.0,
                })
                .sum()
        });
        if wheel != 0.0 {
            // Un gesto de panel táctil manda muchos eventos: cuenta como un solo paso.
            if now - self.last_wheel > 0.2 {
                forward += usize::from(wheel < 0.0);
                back += usize::from(wheel > 0.0);
            }
            self.last_wheel = now;
        }

        // Geometría de la página actual.
        let place = |viewer: &Self, page: usize| {
            let size = rotated(viewer.doc.sizes[page], viewer.rotation);
            let scale = (view.width() / size.x).min(view.height() / size.y);
            (Rect::from_center_size(view.center(), size * scale), scale)
        };
        let page = self.current_page.min(last);
        let (rect, scale) = place(self, page);
        let normal_zoom = std::mem::replace(&mut self.zoom, scale / UNITS);

        let response = ui.interact(view, ui.scope_id().with("presentar"), Sense::click());
        let link = response
            .interact_pointer_pos()
            .or(response.hover_pos())
            .and_then(|pos| {
                let (x, y) = self.to_page(page, rect, pos);
                Some(self.texts.get(&page)?.link_at(x, y)?.target.clone())
            });
        let mut target = None;
        if response.clicked() {
            match &link {
                Some(LinkTarget::Internal(dest)) => target = Some(dest.page),
                Some(LinkTarget::Url(url)) => ctx.open_url(egui::OpenUrl::new_tab(url)),
                None => {
                    // En pantallas táctiles, el borde izquierdo vuelve atrás.
                    let left = response
                        .interact_pointer_pos()
                        .is_some_and(|p| p.x < view.min.x + view.width() * 0.3);
                    if IS_MOBILE && left {
                        back += 1;
                    } else {
                        forward += 1;
                    }
                }
            }
        }
        back += usize::from(response.secondary_clicked());
        if keys(&[Key::Home]) > 0 {
            target = Some(0);
        }
        if keys(&[Key::End]) > 0 {
            target = Some(last);
        }

        // La página actual y las vecinas, para que el cambio sea instantáneo.
        let mut current = None;
        for p in [Some(page), Some(page + 1), page.checked_sub(1)] {
            let Some(p) = p.filter(|&p| p <= last) else {
                continue;
            };
            let (r, scale) = place(self, p);
            let size = r.size() * ctx.pixels_per_point();
            let max_side = ctx.input(|i| i.max_texture_side).min(8192) as f32;
            let limit = (max_side / size.max_elem()).min(1.0);
            let job = Job::new(
                JobKind::Presentation,
                p,
                (
                    (size.x * limit).round() as u16,
                    (size.y * limit).round() as u16,
                ),
                scale * ctx.pixels_per_point() * limit,
                self.rotation,
                invert,
            );
            let texture = self.texture(&ctx, Slot::Presentation, job);
            if p == page {
                current = texture;
            }
        }
        self.text_worker.request([page], true);

        let paper = if invert {
            Color32::from_gray(24)
        } else {
            Color32::WHITE
        };
        ui.painter().rect_filled(rect, 0.0, paper);
        // Hasta que esté lista, se muestra ampliada la que se usaba en la vista normal.
        let texture = current.or_else(|| {
            let t = self.textures.get(&(page, Slot::Page))?;
            let same = t.job.rotation == self.rotation && t.job.invert == invert;
            t.handle.clone().filter(|_| same)
        });
        if let Some(texture) = texture {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
        }
        self.draw_marks(ui, page, Slot::Presentation, rect);
        self.zoom = normal_zoom;

        let mut exit = exit;
        if ctx.input(|i| i.pointer.velocity().length() > 5.0 || i.pointer.any_down()) {
            self.pointer_active = now;
        }
        let idle = now - self.pointer_active;
        if idle < 2.0 {
            ctx.request_repaint_after_secs((2.05 - idle) as f32);
            egui::Area::new(self.id.with("controles"))
                .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -20.0))
                .show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if ui.add_enabled(page > 0, egui::Button::new("⏴")).clicked() {
                                back += 1;
                            }
                            ui.label(format!("{} / {}", page + 1, last + 1));
                            if ui
                                .add_enabled(page < last, egui::Button::new("⏵"))
                                .clicked()
                            {
                                forward += 1;
                            }
                            ui.separator();
                            exit |= ui.button("Salir").on_hover_text("Esc").clicked();
                        });
                    });
                });
            if response.hovered() && link.is_some() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
        } else {
            ctx.set_cursor_icon(CursorIcon::None);
        }

        self.current_page = target.unwrap_or((page + forward).min(last).saturating_sub(back));
        if self.current_page != page {
            ctx.request_repaint();
        }
        if exit {
            self.go_to_page(self.current_page);
        }
        exit
    }

    pub fn start_presenting(&mut self) {
        self.selection = None;
        self.pointer_active = self.ctx.input(|i| i.time);
    }

    // --- Fin de cuadro -----------------------------------------------------------------------

    /// Publica los trabajos pendientes y libera texturas viejas.
    pub fn end_frame(&mut self, ctx: &egui::Context) {
        // Orden: páginas, zonas y al final miniaturas; dentro de cada grupo, como se pidieron.
        let mut wanted = std::mem::take(&mut self.wanted);
        wanted.sort_by_key(|job| match job.kind {
            JobKind::Page | JobKind::Presentation => 0,
            JobKind::Region { .. } => 1,
            JobKind::Thumbnail => 2,
        });
        self.pool.set_wanted(wanted);

        let bytes = |t: &Texture| t.handle.as_ref().map_or(0, |h| h.byte_size());
        let mut total: usize = self.textures.values().map(bytes).sum();
        if total > TEXTURE_BUDGET {
            let mut old: Vec<_> = self
                .textures
                .iter()
                .filter(|(_, t)| t.last_used + 1 < self.frame)
                .map(|(&key, t)| (t.last_used, key, bytes(t)))
                .collect();
            old.sort_unstable_by_key(|&(used, _, _)| used);
            for (_, key, size) in old {
                if total <= TEXTURE_BUDGET {
                    break;
                }
                self.textures.remove(&key);
                total -= size;
            }
        }
        // Mientras se busca, la barra muestra el avance.
        if self.search.pending_from.is_some() {
            ctx.request_repaint_after_secs(0.1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seleccion_entre_paginas() {
        let s = Selection {
            anchor: (3, 4),
            head: (1, 7),
        };
        assert_eq!(s.range_in(0, 10), None);
        assert_eq!(s.range_in(1, 10), Some(7..10));
        assert_eq!(s.range_in(2, 10), Some(0..10));
        assert_eq!(s.range_in(3, 10), Some(0..4));
        assert_eq!(s.range_in(3, 2), Some(0..2));
    }
}
