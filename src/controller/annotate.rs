//! Dibujos, textos y firmas sobre las páginas, y la lista de anotaciones.

use super::{App, Command};
use crate::model::Tool;
use crate::model::file::write_file;
use crate::model::pdf::annotations::{Annotation, Kind, SIZES};
use crate::model::signature::{Picture, SignatureEditor};
use crate::platform::{self, IS_MOBILE};
use eframe::egui;
use std::path::Path;
use std::sync::Arc;

/// La herramienta de siempre, a la que se vuelve después de firmar.
const RESTING: Tool = if IS_MOBILE { Tool::Hand } else { Tool::Select };

impl App {
    pub(super) fn execute_annotating(&mut self, ctx: &egui::Context, command: Command) {
        match command {
            Command::AddText(page, x, y) => {
                if self.can_write() {
                    let preferences = &self.model.preferences;
                    let color = Kind::FreeText.color(preferences.color);
                    let size = SIZES[preferences.size].2;
                    // Que la primera letra quede donde se hizo clic.
                    let place = (x, y - size * 0.6);
                    self.edit_note(Annotation::free_text(page, place, color, size), true);
                }
            }
            Command::UseSignature => {
                if self.model.signature.is_none() {
                    self.model.signing = Some(SignatureEditor::default());
                } else if self.can_write() {
                    self.model.tool = Tool::Sign;
                    self.notify(ctx, "Hacé clic donde quieras la firma");
                }
            }
            Command::ChangeSignature => self.model.signing = Some(SignatureEditor::default()),
            Command::EditSignature(editor) => self.model.signing = Some(editor),
            Command::PickImage => platform::pick_image(ctx),
            Command::CancelSignature => self.model.signing = None,
            Command::SubmitSignature => {
                let editor = self.model.signing.take();
                if let Some(signature) = editor.and_then(|e| e.finish()) {
                    let saved = platform::data_folder().map(|folder| signature.save(&folder));
                    if let Some(Err(e)) = saved {
                        // Igual se la puede usar mientras el programa esté abierto.
                        log::warn!("No se pudo guardar la firma: {e}");
                    }
                    self.model.signature = Some(signature);
                    self.execute_annotating(ctx, Command::UseSignature);
                }
            }
            Command::PlaceSignature(page, x, y) => {
                self.model.tool = RESTING;
                let model = &mut self.model;
                if let (Some(signature), Some(document)) =
                    (&model.signature, model.tabs.current_mut())
                {
                    let new = signature.annotation(page, (x, y), document.doc.sizes[page]);
                    document.annotate(vec![new.clone()]);
                    if let Some(e) = document.error.take() {
                        model.error = Some(("No se pudo modificar", e));
                    } else {
                        // Queda elegida, para acomodarla.
                        document.picked = Some(new);
                    }
                }
            }
            Command::ExportSummary => self.export_summary(ctx),
            Command::CopySummary => {
                if let Some(document) = self.model.tabs.current() {
                    platform::copy_text(ctx, document.summary_text());
                    self.notify(ctx, "Anotaciones copiadas");
                }
            }
            _ => {}
        }
    }

    /// Los textos y las firmas no se pueden agregar en un PDF protegido: mejor avisar antes
    /// de que el usuario los prepare.
    pub(super) fn can_write(&mut self) -> bool {
        let document = self.model.tabs.current();
        if document.is_some_and(|d| d.doc.is_encrypted()) {
            let message = "Este PDF está protegido: se puede marcar y dibujar, pero no escribir \
                           textos ni poner firmas.";
            self.model.error = Some(("No se pudo modificar", message.into()));
            return false;
        }
        document.is_some()
    }

    /// Llegó la imagen que se había pedido para la firma.
    pub(super) fn receive_image(&mut self, path: &Path) {
        let Some(editor) = &mut self.model.signing else {
            return;
        };
        let picture = std::fs::read(path)
            .map_err(|e| format!("No se pudo leer el archivo: {e}"))
            .and_then(|data| Picture::read(&data));
        match picture {
            Ok(picture) => editor.set_picture(Arc::new(picture)),
            Err(e) => self.model.error = Some(("No se pudo usar la imagen", e)),
        }
    }

    fn export_summary(&mut self, ctx: &egui::Context) {
        const TITLE: &str = "No se pudo exportar";
        let Some(document) = self.model.tabs.current() else {
            return;
        };
        let stem = Path::new(&document.name)
            .file_stem()
            .map_or_else(|| "documento".into(), |s| s.to_string_lossy());
        let name = format!("{stem} (anotaciones).txt");
        let text = document.summary_text();
        if IS_MOBILE {
            // La confirmación llega después. No es el documento lo que se guarda.
            self.saving = None;
            if let Err(e) = platform::export_file(text.as_bytes(), &name) {
                self.model.error = Some((TITLE, e));
            }
        } else if let Some(path) = platform::save_dialog(&document.path, &name) {
            match write_file(&path, text.as_bytes()) {
                Ok(()) => self.notify(ctx, "Anotaciones exportadas"),
                Err(e) => self.model.error = Some((TITLE, e.to_string())),
            }
        }
    }
}
