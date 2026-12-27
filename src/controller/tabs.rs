//! Pestañas, y lo que se recuerda de cada documento.

use super::App;
use crate::model::document::OpenDocument;
use crate::model::library::Entry;
use crate::model::tabs::Tabs;
use crate::model::{Leave, Tool};
use crate::platform::IS_MOBILE;
use eframe::egui;

/// En el teléfono cada documento abierto ocupa memoria que hace falta.
const MAX_TABS_MOBILE: usize = 5;
/// Segundos sin moverse antes de anotar por dónde va la lectura.
const SETTLE: f64 = 2.0;

/// Para anotar la posición solo cuando el usuario deja de moverse.
#[derive(Default)]
pub struct Memory {
    /// Lo último que se guardó en el disco.
    saved: Option<Entry>,
    /// Lo que se vio en el último cuadro, y desde cuándo está igual.
    seen: Option<Entry>,
    since: f64,
}

impl App {
    /// Hace un cambio en las pestañas y deja todo listo para el documento que queda a la
    /// vista.
    pub(super) fn change_tabs(&mut self, ctx: &egui::Context, change: impl FnOnce(&mut Tabs)) {
        self.finish_field(ctx);
        self.stop_presenting(ctx);
        self.remember();
        let before = self.model.tabs.current_id();
        change(&mut self.model.tabs);
        let after = self.model.tabs.current_id();
        if before == after {
            return;
        }
        // Lo que se recuerda para dibujar es de cada documento.
        let mut view = after
            .and_then(|id| self.parked.remove(&id))
            .unwrap_or_default();
        std::mem::swap(&mut view, &mut self.view);
        if let Some(id) = before
            && self.model.tabs.position(id).is_some()
        {
            view.park();
            self.parked.insert(id, view);
        }
        self.memory = Memory::default();
        self.stop_reading();
        // Todo esto se refería al documento anterior.
        self.model.note = None;
        self.model.signing = None;
        self.model.file_tool = None;
        self.model.bookmark = None;
        self.model.print = None;
        if self.model.tool == Tool::Redact && !self.model.has_zones() {
            self.model.tool = if IS_MOBILE { Tool::Hand } else { Tool::Select };
        } else if self.model.has_zones() {
            // Lo que quedó marcado en ese documento sigue pendiente.
            self.model.tool = Tool::Redact;
        }
        self.asked_field = None;
        let current = self.model.tabs.current();
        self.model.search_open = current.is_some_and(|d| !d.search.input.is_empty());
        self.update_title(ctx);
    }

    /// Muestra un documento recién abierto.
    pub(super) fn add_document(&mut self, ctx: &egui::Context, mut document: OpenDocument) {
        let location = document.location.clone();
        let same = |d: &OpenDocument| {
            d.path == document.path || (!location.is_empty() && d.location == location)
        };
        let open = self.model.tabs.iter().position(same);
        if let Some(i) = open
            && self
                .model
                .tabs
                .iter()
                .nth(i)
                .is_some_and(|d| d.is_modified())
        {
            // No se puede volver a leer del disco sin perder los cambios.
            self.change_tabs(ctx, |tabs| tabs.activate(i));
            self.notify(ctx, "Ya estaba abierto, con cambios sin guardar");
            return;
        }
        if open.is_some() {
            // Que quede anotado por dónde iba, para volver a ese lugar.
            self.change_tabs(ctx, |tabs| tabs.activate(open.unwrap_or(0)));
            self.remember();
        }
        let library = &self.model.library;
        if let Some(entry) = library.find(&document.location, document.stable_id()) {
            document.restore(entry);
        }
        self.change_tabs(ctx, |tabs| match open {
            Some(i) => tabs.replace(i, document),
            None => tabs.push(document),
        });
        if IS_MOBILE && self.model.tabs.len() > MAX_TABS_MOBILE {
            let active = self.model.tabs.active();
            let oldest = self
                .model
                .tabs
                .iter()
                .enumerate()
                .position(|(i, d)| i != active && !d.is_modified());
            if let Some(i) = oldest {
                self.close_now(ctx, i);
            }
        }
    }

    /// Cierra una pestaña, preguntando antes si tiene cambios sin guardar.
    pub(super) fn close_tab(&mut self, ctx: &egui::Context, index: usize) {
        self.finish_field(ctx);
        let Some(document) = self.model.tabs.iter().nth(index) else {
            return;
        };
        if document.is_modified() && !document.abandoned {
            let id = document.id();
            self.change_tabs(ctx, |tabs| tabs.activate(index));
            self.model.leaving = Some(Leave::Tab(id));
        } else {
            self.close_now(ctx, index);
        }
    }

    fn close_now(&mut self, ctx: &egui::Context, index: usize) {
        let id = self.model.tabs.iter().nth(index).map(OpenDocument::id);
        self.change_tabs(ctx, |tabs| tabs.close(index));
        if let Some(id) = id {
            self.parked.remove(&id);
        }
    }

    /// Cierra el programa, preguntando por cada documento con cambios sin guardar.
    pub(super) fn close_app(&mut self, ctx: &egui::Context) {
        let mut tabs = self.model.tabs.iter();
        if let Some(i) = tabs.position(|d| d.is_modified() && !d.abandoned) {
            drop(tabs);
            self.change_tabs(ctx, |tabs| tabs.activate(i));
            self.model.leaving = Some(Leave::App);
        } else {
            drop(tabs);
            self.remember();
            self.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Sigue con lo que había quedado en suspenso, ya decidido qué hacer con los cambios.
    pub(super) fn leave(&mut self, ctx: &egui::Context) {
        match self.model.leaving.take() {
            Some(Leave::App) => self.close_app(ctx),
            Some(Leave::Tab(id)) => {
                if let Some(i) = self.model.tabs.position(id) {
                    self.close_now(ctx, i);
                }
            }
            None => {}
        }
    }

    pub(super) fn cancel_leaving(&mut self) {
        self.model.leaving = None;
        // Los que se había elegido no guardar vuelven a contar.
        for document in self.model.tabs.iter_mut() {
            document.abandoned = false;
        }
    }

    // --- Biblioteca ----------------------------------------------------------------------

    /// Guarda ya mismo por dónde va el documento que se está viendo.
    pub(super) fn remember(&mut self) {
        let entry = self.model.tabs.current().and_then(OpenDocument::entry);
        if let Some(entry) = entry
            && self.memory.saved.as_ref() != Some(&entry)
        {
            self.model.library.record(entry.clone());
            self.memory.saved = Some(entry);
        }
    }

    /// Se llama en cada cuadro: guarda la posición cuando el usuario deja de moverse.
    pub(super) fn remember_when_settled(&mut self, ctx: &egui::Context) {
        let entry = self.model.tabs.current().and_then(OpenDocument::entry);
        if entry.is_none() || entry == self.memory.saved {
            return;
        }
        let now = ctx.input(|i| i.time);
        if entry != self.memory.seen {
            self.memory.seen = entry;
            self.memory.since = now;
        }
        let left = SETTLE - (now - self.memory.since);
        if left <= 0.0 {
            self.remember();
        } else {
            ctx.request_repaint_after_secs(left as f32 + 0.01);
        }
    }
}
