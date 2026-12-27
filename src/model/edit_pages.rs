//! Cambiar las páginas del documento abierto, y lo que se guarda en el disco.

use super::document::OpenDocument;
use super::history::Action;
use super::library::Bookmark;
use super::pdf::Document;
use super::pdf::pages::PageEntry;
use super::pdf::rewrite::Rewrite;
use super::pdf::text::PageText;
use super::summary::Summary;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, PoisonError};

/// Cambio en las páginas: cómo estaban y cómo quedaron.
#[derive(Clone)]
pub(super) struct PageChange {
    before: (Vec<PageEntry>, Vec<Bookmark>),
    after: (Vec<PageEntry>, Vec<Bookmark>),
}

impl OpenDocument {
    /// Páginas sobre las que actúan los botones: las elegidas o, si no hay, la actual.
    pub fn target_pages(&self) -> BTreeSet<usize> {
        if self.chosen.is_empty() {
            BTreeSet::from([self.navigation.current_page])
        } else {
            self.chosen.clone()
        }
    }

    /// Gira las páginas elegidas, en cuartos de vuelta en sentido horario.
    pub fn turn_pages(&mut self, quarters: i32) {
        let chosen = self.target_pages();
        self.change_pages(|list| {
            for &page in &chosen {
                list[page] = list[page].turned(quarters);
            }
        });
    }

    /// Quita las páginas elegidas.
    pub fn delete_pages(&mut self) {
        let chosen = self.target_pages();
        if chosen.len() >= self.doc.page_count() {
            self.error = Some("Tiene que quedar al menos una página.".into());
            return;
        }
        self.change_pages(|list| {
            let mut page = 0;
            list.retain(|_| {
                page += 1;
                !chosen.contains(&(page - 1))
            });
        });
        self.chosen.clear();
    }

    /// Lleva las páginas elegidas a otro lugar: antes de la que ahora es `to`.
    pub fn move_pages(&mut self, to: usize) {
        let chosen = self.target_pages();
        let to = to.min(self.doc.page_count());
        let first = to - chosen.range(..to).count();
        self.change_pages(|list| {
            let (moved, mut rest): (Vec<_>, Vec<_>) =
                (list.iter().copied().enumerate()).partition(|(i, _)| chosen.contains(i));
            rest.splice(first..first, moved);
            *list = rest.into_iter().map(|(_, entry)| entry).collect();
        });
        if self.error.is_none() {
            // Siguen elegidas, para poder seguir moviéndolas.
            self.chosen = (first..first + chosen.len()).collect();
            if !self.navigation.is_shown(first) {
                self.go_to_page(first);
            }
        }
    }

    /// Agrega todas las páginas de otros documentos antes de la que ahora es `at`.
    pub fn insert_documents(&mut self, at: usize, others: &[Document]) {
        let done = self.commit().and_then(|()| {
            let before = self.doc.page_list()?;
            Ok((before, self.doc.with_documents(at, others)?))
        });
        let (before, bytes) = match done {
            Ok(done) => done,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        let marks = self.bookmarks.clone();
        if self.replace_pages(bytes, &before)
            && let Ok(after) = self.doc.page_list()
        {
            self.did(Action::Pages(PageChange {
                before: (before, marks),
                after: (after, self.bookmarks.clone()),
            }));
            self.chosen = BTreeSet::new();
            self.go_to_page(at);
        }
    }

    fn change_pages(&mut self, change: impl FnOnce(&mut Vec<PageEntry>)) {
        let list = self.commit().and_then(|()| self.doc.page_list());
        let before = match list {
            Ok(list) => list,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        let mut after = before.clone();
        change(&mut after);
        if after == before {
            return;
        }
        let marks = self.bookmarks.clone();
        if self.set_pages(&after) {
            self.did(Action::Pages(PageChange {
                before: (before, marks),
                after: (after, self.bookmarks.clone()),
            }));
        }
    }

    /// Deshace o rehace un cambio de páginas. Devuelve dónde se ve y si salió bien.
    pub(super) fn swap_pages(&mut self, change: &PageChange, undo: bool) -> (usize, bool) {
        let (from, to) = if undo {
            (&change.after, &change.before)
        } else {
            (&change.before, &change.after)
        };
        // Lo que está sin incorporar dice en qué página va según el orden de ahora.
        if let Err(e) = self.commit() {
            self.error = Some(e);
            return (0, false);
        }
        let ok = self.set_pages(&to.0);
        if ok {
            self.bookmarks.clone_from(&to.1);
            self.chosen.clear();
        }
        let first = from.0.iter().zip(&to.0).position(|(a, b)| a != b);
        let last = to.0.len().saturating_sub(1);
        (first.unwrap_or(last).min(last), ok)
    }

    fn set_pages(&mut self, list: &[PageEntry]) -> bool {
        let old = self.doc.page_list();
        match old.and_then(|old| Ok((old, self.doc.with_pages(list)?))) {
            Ok((old, bytes)) => self.replace_pages(bytes, &old),
            Err(e) => {
                self.error = Some(e);
                false
            }
        }
    }

    /// Cambia el documento por otro con las páginas en otro orden. `old` son las que había.
    fn replace_pages(&mut self, bytes: Arc<Vec<u8>>, old: &[PageEntry]) -> bool {
        let opened = self.doc.reopen(bytes).ok();
        let opened = opened.and_then(|doc| Some((doc.page_list().ok()?, doc)));
        let Some((list, doc)) = opened else {
            self.error = Some("No se pudo aplicar el cambio al PDF.".into());
            return false;
        };
        let places: HashMap<_, usize> = old.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
        // Dónde estaba cada página, si ya era del documento.
        let from: Vec<Option<usize>> = list.iter().map(|e| places.get(&e.id).copied()).collect();
        let to = |page: usize| from.iter().position(|&f| f == Some(page));

        // El texto de las que no se giraron sigue sirviendo.
        let mut texts = std::mem::take(&mut self.texts);
        let kept: HashMap<usize, PageText> = (0..list.len())
            .filter_map(|new| {
                let was = from[new].filter(|&was| old[was].rotation == list[new].rotation)?;
                let mut text = texts.remove(&was)?;
                text.links = doc.links(new);
                text.marks = doc.marks(new);
                Some((new, text))
            })
            .collect();
        let current = self.navigation.current_page;
        let current = (0..=current).rev().find_map(&to).unwrap_or(0);
        self.bookmarks = (self.bookmarks.iter())
            .filter_map(|b| Some((to(b.page)?, b.title.clone())))
            .map(|(page, title)| Bookmark { page, title })
            .collect();
        self.bookmarks.sort_by_key(|b| b.page);

        self.seen.extend(list.iter().map(|e| e.id));
        self.texts = kept;
        self.selection = None;
        self.picked = None;
        self.zones.clear();
        self.comparison = None;
        self.summary = Summary::default();
        self.overlays
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        // Todas las imágenes que había son de otra página.
        self.pages_version += 1;
        let revision = self.revisions.values().max().copied().unwrap_or(0) + 1;
        self.revisions = (0..list.len()).map(|page| (page, revision)).collect();
        self.navigation.pages_changed();
        self.navigation.current_page = current;
        self.go_to_page(current);
        self.install(Arc::new(doc));
        let undrawn = |t: &PageText| t.marks.iter().any(|m| !m.has_appearance);
        let undrawn: Vec<usize> = (self.texts.iter())
            .filter(|(_, t)| undrawn(t))
            .map(|(&page, _)| page)
            .collect();
        for page in undrawn {
            self.marks_changed(page);
        }
        self.search_again();
        true
    }

    // --- Lo que va al disco --------------------------------------------------------------

    /// Quita la protección. No se puede deshacer, pero se la puede volver a poner.
    pub fn unprotect(&mut self) -> Result<(), String> {
        self.new_password = None;
        self.changed();
        if !self.doc.is_encrypted() {
            return Ok(());
        }
        self.commit()?;
        let bytes = self.doc.rewritten(&Rewrite::default())?;
        let doc = Document::open(bytes, "", self.doc.name.clone())
            .map_err(|_| "No se pudo quitar la protección.")?;
        self.forget_changes();
        self.install(Arc::new(doc));
        for page in 0..self.doc.page_count() {
            if let Some(text) = self.texts.get_mut(&page) {
                text.marks = self.doc.marks(page);
            }
            self.marks_changed(page);
        }
        Ok(())
    }

    /// Contenido del archivo que hay que guardar. No es siempre igual al que se está viendo:
    /// lo que se quitó no tiene que quedar adentro, y puede llevar contraseña.
    pub fn output(&self) -> Result<Arc<Vec<u8>>, String> {
        let present: Vec<_> = self.doc.page_list().unwrap_or_default();
        let present: std::collections::HashSet<_> = present.iter().map(|e| e.id).collect();
        let clean = self.redacted || self.seen.iter().any(|id| !present.contains(id));
        if !clean && self.new_password.is_none() {
            return Ok(Arc::new(self.doc.pdf.data().as_ref().to_vec()));
        }
        self.doc.rewritten(&Rewrite {
            clean,
            password: self.new_password.as_deref(),
            ..Rewrite::default()
        })
    }
}
