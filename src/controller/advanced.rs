//! Reconocer texto, firmar con certificado, censurar y comparar documentos.

use super::tools::Outcome;
use super::{App, Command};
use crate::model::compare::{Change, ChangeKind, Comparison, compare};
use crate::model::file::write_file;
use crate::model::ocr::Reader;
use crate::model::pdf::Destination;
use crate::model::pdf::Document;
use crate::model::pdf::redact::{Redacted, Zones};
use crate::model::pdf::sign::{Identity, IdentityError};
use crate::model::tools::{Certify, Recognize, Tool};
use crate::model::{SidebarTab, Tool as Pointer};
use crate::platform::{self, IS_MOBILE};
use eframe::egui;
use std::path::PathBuf;
use std::sync::Arc;

const LETTERS: &str = include_str!("../../modelos/letras.txt");

const RESTING: Pointer = if IS_MOBILE {
    Pointer::Hand
} else {
    Pointer::Select
};

impl App {
    pub(super) fn execute_advanced(&mut self, ctx: &egui::Context, command: Command) {
        match command {
            Command::ShowSignatures => {
                let tab = self.model.tabs.current();
                let signatures = tab.map(|d| d.doc.signatures()).unwrap_or_default();
                self.model.file_tool = Some(Tool::Signatures(signatures));
            }
            Command::PickCertificate => platform::pick_certificate(ctx),
            Command::OpenCertificate => self.open_certificate(),
            Command::StartRedacting => {
                if self.can_restructure() {
                    self.stop_reading();
                    self.model.tool = Pointer::Redact;
                }
            }
            Command::AddZone(page, rect) => {
                if let Some(document) = self.model.tabs.current_mut() {
                    document.add_zones(page, vec![rect]);
                }
            }
            Command::AddSelectedZones => {
                if let Some(document) = self.model.tabs.current_mut() {
                    document.add_selected_zones();
                }
            }
            Command::AddMatchesZones => {
                let document = self.model.tabs.current_mut();
                let count = document.map_or(0, |d| d.add_matches_zones());
                self.notify(ctx, format!("Resultados marcados: {count}"));
            }
            Command::RemoveZone(page, x, y) => {
                if let Some(document) = self.model.tabs.current_mut() {
                    document.remove_zone(page, x, y);
                }
            }
            Command::CancelRedaction => {
                self.model.tool = RESTING;
                if let Some(document) = self.model.tabs.current_mut() {
                    document.zones.clear();
                }
            }
            Command::ApplyRedaction => self.redact(ctx),
            Command::CompareWith(other) => {
                let is_old = self.current_is_old();
                self.model.file_tool = None;
                if let Some(id) = self.model.tabs.current_id() {
                    self.start_comparing(ctx, id, other, is_old);
                }
            }
            Command::CompareWithFile => {
                let is_old = self.current_is_old();
                self.model.file_tool = None;
                // Se compara cuando termine de abrirse, en su propia pestaña.
                self.comparing = self.model.tabs.current_id().map(|id| (id, is_old));
                let files = platform::pick_files();
                match files.first() {
                    Some(path) => self.open_path(ctx, path),
                    None if !IS_MOBILE => self.comparing = None,
                    None => {}
                }
            }
            Command::GoToChange(index) => {
                if let Some(document) = self.model.tabs.current_mut()
                    && let Some(comparison) = &mut document.comparison
                    && let Some(change) = comparison.changes.get(index)
                {
                    comparison.current = Some(index);
                    let spot = comparison.spot(change);
                    let y = Some(document.navigation.with_context(spot.y));
                    let page = spot.page;
                    document.go_to(Destination { page, y });
                }
            }
            Command::SeeInOther => {
                let current = self.model.tabs.current();
                let target = current.and_then(|d| {
                    let comparison = d.comparison.as_ref()?;
                    let tab = self.model.tabs.position(comparison.other)?;
                    Some((tab, comparison.current))
                });
                if let Some((tab, change)) = target {
                    self.change_tabs(ctx, |tabs| tabs.activate(tab));
                    self.execute_advanced(ctx, Command::GoToChange(change.unwrap_or(0)));
                }
            }
            Command::CloseComparison => {
                let current = self.model.tabs.current_mut();
                let other = current.and_then(|d| d.comparison.take()).map(|c| c.other);
                for document in self.model.tabs.iter_mut() {
                    if Some(document.id()) == other {
                        document.comparison = None;
                    }
                }
                self.model.sidebar_tab = SidebarTab::Pages;
            }
            _ => {}
        }
    }

    // --- Reconocer texto -----------------------------------------------------------------

    pub(super) fn recognize(&mut self, ctx: &egui::Context, tool: Recognize) {
        let Some((doc, ..)) = self.finished_document() else {
            return;
        };
        let Some(id) = self.model.tabs.current_id() else {
            return;
        };
        if tool.chosen(doc.page_count()).is_none() {
            return;
        }
        self.model.file_tool = None;
        self.start_job(ctx, "Reconociendo texto…", move |progress| {
            let [detect, read] = platform::ocr_models()?;
            let reader = Reader::new(detect, read, LETTERS)?;
            let found = tool.run(&doc, &reader, progress)?;
            if found.is_empty() {
                return Ok(Outcome::Recognized(id, None));
            }
            let pages = found.iter().map(|(page, _)| *page).collect();
            Ok(Outcome::Recognized(
                id,
                Some((doc.with_words(&found)?, pages)),
            ))
        });
    }

    pub(super) fn finish_recognizing(
        &mut self,
        ctx: &egui::Context,
        id: egui::Id,
        found: Option<(Arc<Vec<u8>>, Vec<usize>)>,
    ) {
        let Some((bytes, pages)) = found else {
            self.notify(ctx, "No se encontró texto para reconocer");
            return;
        };
        self.stop_reading();
        let mut tabs = self.model.tabs.iter_mut();
        let Some(document) = tabs.find(|d| d.id() == id) else {
            return; // se cerró mientras tanto
        };
        let done = document.change_contents(bytes, &pages);
        let error = document.error.take();
        drop(tabs);
        if done {
            let text = match pages.len() {
                1 => "Texto reconocido en 1 página".to_owned(),
                n => format!("Texto reconocido en {n} páginas"),
            };
            self.notify(ctx, text);
        } else if let Some(e) = error {
            self.model.error = Some(("No se pudo agregar el texto", e));
        }
    }

    // --- Firma digital -------------------------------------------------------------------

    /// Llegó el archivo del certificado.
    pub(super) fn receive_certificate(&mut self, path: &PathBuf, name: String) {
        let data = std::fs::read(path);
        if IS_MOBILE {
            // Es una copia, y tiene la clave privada: no puede quedar en ningún lado.
            let _ = std::fs::remove_file(path);
        }
        let Some(Tool::Certify(tool)) = &mut self.model.file_tool else {
            return;
        };
        match data {
            Ok(data) => {
                *tool = Certify {
                    file: Some((name, Arc::new(data))),
                    reason: std::mem::take(&mut tool.reason),
                    place: std::mem::take(&mut tool.place),
                    corner: tool.corner,
                    ..Certify::default()
                };
            }
            Err(e) => self.model.error = Some(("No se pudo leer el certificado", e.to_string())),
        }
    }

    fn open_certificate(&mut self) {
        let Some(Tool::Certify(tool)) = &mut self.model.file_tool else {
            return;
        };
        let Some((_, data)) = &tool.file else { return };
        match Identity::open(data, &tool.password) {
            Ok(identity) => {
                tool.identity = Some(Arc::new(identity));
                tool.password.clear();
                tool.wrong = false;
            }
            Err(IdentityError::WrongPassword) => tool.wrong = true,
            Err(IdentityError::Other(e)) => {
                self.model.error = Some(("No se pudo usar el certificado", e));
            }
        }
    }

    /// Firma y guarda en un archivo nuevo.
    pub(super) fn certify(&mut self, ctx: &egui::Context, tool: &Certify) {
        const TITLE: &str = "No se pudo firmar";
        let Some(identity) = &tool.identity else {
            return;
        };
        let Some((_, path, stem)) = self.finished_document() else {
            return;
        };
        let Some(document) = self.model.tabs.current() else {
            return;
        };
        if document.new_password.is_some() {
            let e = "Un PDF con contraseña no se puede firmar. Quitásela primero, en ⚙ → \
                     Herramientas → Contraseña.";
            self.model.error = Some((TITLE, e.into()));
            return;
        }
        let page = document.navigation.current_page;
        let signed = document.output().and_then(|bytes| {
            let ready = Document::open(bytes, "", document.name.clone());
            let ready = ready.map_err(|_| "No se pudo preparar el documento.")?;
            ready.signed(identity, &tool.details(page, ready.sizes[page]))
        });
        let signed = match signed {
            Ok(signed) => signed,
            Err(e) => {
                self.model.error = Some((TITLE, e));
                return;
            }
        };
        let name = format!("{stem} (firmado).pdf");
        if IS_MOBILE {
            self.saving = None;
            match platform::export_file(&signed, &name) {
                Ok(()) => self.model.file_tool = None,
                Err(e) => self.model.error = Some((TITLE, e)),
            }
            return;
        }
        let Some(target) = platform::save_dialog(&path, &name) else {
            return;
        };
        if self.model.tabs.iter().any(|d| d.path == target) {
            let e = "Ese archivo está abierto en el programa. Elegí otro nombre.";
            self.model.error = Some((TITLE, e.into()));
            return;
        }
        match write_file(&target, &signed) {
            Ok(()) => {
                self.model.file_tool = None;
                self.notify(ctx, "Documento firmado");
                self.open_path(ctx, &target);
            }
            Err(e) => self.model.error = Some((TITLE, e.to_string())),
        }
    }

    // --- Censurar ------------------------------------------------------------------------

    fn redact(&mut self, ctx: &egui::Context) {
        let Some((doc, ..)) = self.finished_document() else {
            return;
        };
        let Some(document) = self.model.tabs.current() else {
            return;
        };
        let (id, zones) = (document.id(), document.zones.clone());
        if zones.is_empty() {
            return;
        }
        self.start_job(ctx, "Censurando…", move |progress| {
            let done = doc.redacted(&zones, &|done, total| progress.set(done, total))?;
            Ok(Outcome::Redacted(id, zones, done))
        });
    }

    pub(super) fn finish_redacting(
        &mut self,
        ctx: &egui::Context,
        id: egui::Id,
        zones: &Zones,
        done: &Redacted,
    ) {
        let mut tabs = self.model.tabs.iter_mut();
        let Some(document) = tabs.find(|d| d.id() == id) else {
            return;
        };
        let left = document.finish_redaction(zones, done);
        let error = document.error.take();
        drop(tabs);
        if let Some(e) = error {
            self.model.error = Some(("No se pudo censurar", e));
            return;
        }
        self.model.tool = RESTING;
        if !left.is_empty() {
            let e = format!(
                "Se quitó de las páginas, pero parte de ese texto también está en {}. Eso no se \
                 cambia desde acá.",
                left.join(" y en ")
            );
            self.model.error = Some(("Queda algo por revisar", e));
        }
        let images = match done.flattened.len() {
            0 => String::new(),
            1 => " Una página quedó como imagen.".into(),
            n => format!(" {n} páginas quedaron como imagen."),
        };
        self.notify(ctx, format!("Listo. Falta guardar el documento.{images}"));
    }

    // --- Comparar ------------------------------------------------------------------------

    fn current_is_old(&self) -> bool {
        matches!(&self.model.file_tool, Some(Tool::Compare(tool)) if tool.is_old)
    }

    /// Se terminó de abrir un documento: puede ser el que se eligió para comparar.
    pub(super) fn compare_opened(&mut self, ctx: &egui::Context) {
        if let (Some((id, is_old)), Some(other)) =
            (self.comparing.take(), self.model.tabs.current_id())
        {
            self.start_comparing(ctx, id, other, is_old);
        }
    }

    /// Compara dos documentos abiertos. `is_old` dice si el primero es la versión anterior.
    fn start_comparing(&mut self, ctx: &egui::Context, a: egui::Id, b: egui::Id, is_old: bool) {
        const TITLE: &str = "No se pudo comparar";
        if a == b {
            self.model.error = Some((TITLE, "Es el mismo documento.".into()));
            return;
        }
        let mut docs = Vec::new();
        for id in [a, b] {
            let Some(document) = self.model.tabs.iter_mut().find(|d| d.id() == id) else {
                return;
            };
            if let Err(e) = document.commit() {
                self.model.error = Some((TITLE, e));
                return;
            }
            docs.push((id, document.doc.clone()));
        }
        if !is_old {
            docs.reverse();
        }
        let [(old_id, old), (new_id, new)] = [docs[0].clone(), docs[1].clone()];
        self.start_job(ctx, "Comparando…", move |progress| {
            let (changes, without_text) =
                compare(&old, &new, &|done, total| progress.set(done, total))?;
            Ok(Outcome::Compared {
                old: old_id,
                new: new_id,
                changes: Arc::new(changes),
                without_text,
            })
        });
    }

    pub(super) fn finish_comparing(
        &mut self,
        ctx: &egui::Context,
        [old, new]: [egui::Id; 2],
        changes: &Arc<Vec<Change>>,
        without_text: bool,
    ) {
        if changes.is_empty() {
            let text = if without_text {
                "Se ven iguales. Hay páginas sin texto: se compararon como imágenes."
            } else {
                "No hay diferencias"
            };
            self.notify(ctx, text);
            return;
        }
        let name = |id| {
            let mut tabs = self.model.tabs.iter();
            tabs.find(|d| d.id() == id).map(|d| d.name.clone())
        };
        let (Some(old_name), Some(new_name)) = (name(old), name(new)) else {
            return;
        };
        for document in self.model.tabs.iter_mut() {
            let id = document.id();
            if id != old && id != new {
                continue;
            }
            let is_new = id == new;
            document.comparison = Some(Comparison {
                other: if is_new { old } else { new },
                other_name: if is_new { &old_name } else { &new_name }.clone(),
                is_new,
                changes: changes.clone(),
                current: None,
                without_text,
            });
        }
        if let Some(tab) = self.model.tabs.position(new) {
            self.change_tabs(ctx, |tabs| tabs.activate(tab));
        }
        self.model.preferences.sidebar = true;
        self.model.sidebar_tab = SidebarTab::Changes;
        // El primero que se pueda ver acá.
        let first = changes.iter().position(|c| c.kind != ChangeKind::Removed);
        self.execute_advanced(ctx, Command::GoToChange(first.unwrap_or(0)));
    }
}
