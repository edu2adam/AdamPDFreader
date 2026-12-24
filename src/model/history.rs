//! Cambios en el documento: anotar, quitar, completar campos, deshacer y rehacer.

use super::document::OpenDocument;
use super::pdf::annotations::{Annotation, Changes, Mark};
use super::pdf::text::contains;
use hayro::hayro_syntax::object::ObjectIdentifier;
use std::sync::Arc;

/// Cambio que se puede deshacer y rehacer.
#[derive(Clone)]
pub(super) enum Action {
    Added(Vec<Annotation>),
    /// Se quitó una anotación que todavía no se había guardado.
    Removed(Annotation),
    /// Se quitó una que ya estaba dentro del PDF.
    RemovedMark(Mark),
    /// Se cambió el texto de una nota: cómo era y cómo quedó.
    Rewritten(Annotation, Annotation),
    /// Se completó un campo: valor anterior y nuevo.
    Filled(ObjectIdentifier, String, String),
}

impl OpenDocument {
    /// Anota un cambio nuevo. Lo que se había deshecho ya no se puede rehacer.
    fn did(&mut self, action: Action) {
        self.undo.push(action);
        self.redo.clear();
    }

    fn insert(&mut self, new: &[Annotation]) {
        for annotation in new {
            self.pending.push(annotation.clone());
            self.marks_changed(annotation.page);
        }
    }

    pub fn annotate(&mut self, new: Vec<Annotation>) {
        if !new.is_empty() {
            self.insert(&new);
            self.did(Action::Added(new));
        }
    }

    /// Quita una anotación por su contenido, esté o no guardada. `false` si hubo un error.
    fn take_out(&mut self, annotation: &Annotation) -> bool {
        let page = annotation.page;
        if let Some(i) = self.pending.iter().rposition(|a| a == annotation) {
            self.pending.remove(i);
            self.marks_changed(page);
            return true;
        }
        match self.saved(annotation) {
            Some(mark) => self.remove_mark(mark),
            None => true, // ya no está
        }
    }

    /// La anotación guardada en el PDF que es igual a esta.
    fn saved(&self, annotation: &Annotation) -> Option<Mark> {
        let marks = self.doc.marks(annotation.page);
        marks.into_iter().rev().find(|m| m.matches(annotation))
    }

    /// Cambia el texto de una anotación, esté o no guardada.
    pub fn rewrite(&mut self, annotation: &Annotation, text: String) {
        let new = Annotation {
            text,
            ..annotation.clone()
        };
        if new.text != annotation.text && self.swap_text(annotation, &new) {
            self.did(Action::Rewritten(annotation.clone(), new));
        }
    }

    fn swap_text(&mut self, old: &Annotation, new: &Annotation) -> bool {
        if let Some(found) = self.pending.iter_mut().rfind(|a| *a == old) {
            found.text.clone_from(&new.text);
            self.marks_changed(old.page);
            return true;
        }
        let Some(mark) = self.saved(old) else {
            return true; // ya no está
        };
        let bytes = self.doc.with_changes(&Changes {
            texts: &[(mark, new.text.clone())],
            ..Changes::default()
        });
        self.apply(bytes, &[old.page])
    }

    /// Completa un campo del formulario.
    pub fn fill(&mut self, group: ObjectIdentifier, value: String) {
        let Some(old) = self.field_value(group) else {
            return;
        };
        if old != value && self.set_field(group, &value).1 {
            self.did(Action::Filled(group, old, value));
        }
    }

    /// Valor de un campo; en un grupo de opciones, el de la que está marcada.
    fn field_value(&self, group: ObjectIdentifier) -> Option<String> {
        let mut members = self.doc.fields.iter().filter(|f| f.group == group);
        let first = members.clone().next()?;
        let checked = members.find(|f| f.is_checked());
        Some(checked.unwrap_or(first).value.clone())
    }

    /// Devuelve la página del campo y si salió bien.
    fn set_field(&mut self, group: ObjectIdentifier, value: &str) -> (usize, bool) {
        let members = self.doc.fields.iter().filter(|f| f.group == group);
        let mut pages: Vec<usize> = members.map(|f| f.page).collect();
        pages.dedup();
        let bytes = self.doc.with_field(group, value);
        let first = pages.first().copied().unwrap_or(0);
        (first, self.apply(bytes, &pages))
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Deshace el último cambio, aunque ya se haya guardado.
    pub fn undo(&mut self) {
        let Some(action) = self.undo.pop() else {
            return;
        };
        let (page, ok) = match &action {
            Action::Added(list) => {
                let ok = list.iter().rev().all(|a| self.take_out(a));
                (list[0].page, ok)
            }
            Action::Removed(annotation) => {
                self.insert(std::slice::from_ref(annotation));
                (annotation.page, true)
            }
            Action::RemovedMark(mark) => {
                let page = mark.annotation.page;
                let bytes = self.doc.with_changes(&Changes {
                    restored: &[(page, mark.clone())],
                    ..Changes::default()
                });
                (page, self.apply(bytes, &[page]))
            }
            Action::Rewritten(old, new) => (old.page, self.swap_text(new, old)),
            Action::Filled(group, old, _) => self.set_field(*group, old),
        };
        self.moved(action, page, ok, true);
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
            Action::Removed(annotation) => (annotation.page, self.take_out(annotation)),
            Action::RemovedMark(mark) => (mark.annotation.page, self.remove_mark(mark.clone())),
            Action::Rewritten(old, new) => (old.page, self.swap_text(old, new)),
            Action::Filled(group, _, new) => self.set_field(*group, new),
        };
        self.moved(action, page, ok, false);
    }

    /// Tras deshacer o rehacer: pasa el cambio a la otra lista y muestra dónde fue.
    fn moved(&mut self, action: Action, page: usize, ok: bool, undone: bool) {
        if !ok {
            return;
        }
        let list = if undone {
            &mut self.redo
        } else {
            &mut self.undo
        };
        list.push(action);
        if !self.navigation.is_shown(page) {
            self.go_to_page(page);
        }
    }

    /// La anotación que está en ese punto; si hay varias, la última que se hizo.
    pub fn annotation_at(&self, page: usize, x: f32, y: f32) -> Option<&Annotation> {
        let hit = |a: &&Annotation| a.rects.iter().any(|&r| contains(r, x, y));
        let new = self.pending.iter().rev().filter(|a| a.page == page);
        let saved = self
            .texts
            .get(&page)
            .into_iter()
            .flat_map(|t| t.marks.iter().rev().map(|m| &m.annotation));
        new.chain(saved).find(hit)
    }

    /// Quita la anotación que está en ese punto, sea nueva o ya guardada en el PDF.
    pub fn remove_annotation_at(&mut self, page: usize, x: f32, y: f32) {
        let Some(annotation) = self.annotation_at(page, x, y).cloned() else {
            return;
        };
        if self.pending.contains(&annotation) {
            self.take_out(&annotation);
            self.did(Action::Removed(annotation));
        } else if let Some(mark) = self.saved(&annotation)
            && self.remove_mark(mark.clone())
        {
            self.did(Action::RemovedMark(mark));
        }
    }

    fn remove_mark(&mut self, mark: Mark) -> bool {
        let page = mark.annotation.page;
        let bytes = self.doc.with_changes(&Changes {
            removed: &[(page, mark)],
            ..Changes::default()
        });
        self.apply(bytes, &[page])
    }

    fn apply(&mut self, bytes: Result<Arc<Vec<u8>>, String>, pages: &[usize]) -> bool {
        match bytes {
            Ok(bytes) => self.replace_doc(bytes, pages),
            Err(e) => self.error = Some(e),
        }
        self.error.is_none()
    }
}
