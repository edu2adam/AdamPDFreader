//! Documentos abiertos, uno por pestaña.

use super::document::OpenDocument;
use eframe::egui::Id;

#[derive(Default)]
pub struct Tabs {
    list: Vec<OpenDocument>,
    /// Posición del que se está viendo. Sin documentos vale 0.
    active: usize,
}

impl Tabs {
    pub fn current(&self) -> Option<&OpenDocument> {
        self.list.get(self.active)
    }

    pub fn current_mut(&mut self) -> Option<&mut OpenDocument> {
        self.list.get_mut(self.active)
    }

    pub fn current_id(&self) -> Option<Id> {
        self.current().map(OpenDocument::id)
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn iter(&self) -> impl Iterator<Item = &OpenDocument> {
        self.list.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut OpenDocument> {
        self.list.iter_mut()
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn position(&self, id: Id) -> Option<usize> {
        self.list.iter().position(|d| d.id() == id)
    }

    /// Agrega un documento al final y lo muestra.
    pub fn push(&mut self, document: OpenDocument) {
        self.list.push(document);
        self.active = self.list.len() - 1;
    }

    /// Cambia un documento por otro en el mismo lugar, y lo muestra.
    pub fn replace(&mut self, index: usize, document: OpenDocument) {
        if let Some(old) = self.list.get_mut(index) {
            *old = document;
            self.active = index;
        }
    }

    pub fn activate(&mut self, index: usize) {
        if index < self.list.len() {
            self.active = index;
        }
    }

    /// Pasa a la siguiente o a la anterior, dando la vuelta.
    pub fn step(&mut self, forward: bool) {
        let count = self.list.len();
        if count > 0 {
            let step = if forward { 1 } else { count - 1 };
            self.active = (self.active + step) % count;
        }
    }

    /// Cierra una. Si era la que se veía, queda la que ocupa su lugar.
    pub fn close(&mut self, index: usize) {
        if index >= self.list.len() {
            return;
        }
        self.list.remove(index);
        if index < self.active || self.active >= self.list.len() {
            self.active = self.active.saturating_sub(1);
        }
    }
}
