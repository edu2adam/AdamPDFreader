//! Herramientas sobre el archivo: unir, dividir, exportar imágenes, comprimir y contraseña.
//! Lo que puede tardar se hace en otro hilo.

use super::{App, Command};
use crate::model::compare::Change;
use crate::model::pdf::redact::{Redacted, Zones};
use crate::model::pdf::rewrite::CANCELLED;
use crate::model::pdf::{Document, OpenError};
use crate::model::tools::{
    Compress, ExportImages, PasswordTool, Progress, Split, Target, Tool, Working, new_folder,
    size_text,
};
use crate::platform::{self, IS_MOBILE, TextPurpose};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

/// Lo que dejó un trabajo.
pub(super) enum Outcome {
    /// Documentos para agregar a otro, en una posición.
    Documents(egui::Id, usize, Vec<Document>),
    /// Archivos escritos: cuántos y dónde.
    Files(usize, Target),
    Compressed(Arc<Vec<u8>>),
    /// Documento con el texto reconocido, y en qué páginas.
    Recognized(egui::Id, Option<(Arc<Vec<u8>>, Vec<usize>)>),
    Redacted(egui::Id, Zones, Redacted),
    Compared {
        old: egui::Id,
        new: egui::Id,
        changes: Arc<Vec<Change>>,
        without_text: bool,
    },
}

pub(super) type Finished = Result<Outcome, String>;

pub struct Jobs {
    sender: Sender<Finished>,
    receiver: Receiver<Finished>,
}

impl Default for Jobs {
    fn default() -> Self {
        let (sender, receiver) = channel();
        Self { sender, receiver }
    }
}

impl App {
    pub(super) fn start_job(
        &mut self,
        ctx: &egui::Context,
        title: &'static str,
        work: impl FnOnce(&Progress) -> Finished + Send + 'static,
    ) {
        let progress = Arc::new(Progress::default());
        self.model.working = Some(Working {
            title,
            progress: progress.clone(),
        });
        let (sender, ctx) = (self.jobs.sender.clone(), ctx.clone());
        crate::model::pdf::render::spawn("herramienta", move || {
            // Un archivo dañado no debería poder dejar el programa esperando.
            let work = std::panic::AssertUnwindSafe(|| work(&progress));
            let result = std::panic::catch_unwind(work)
                .unwrap_or_else(|_| Err("El PDF tiene partes dañadas.".into()));
            let _ = sender.send(result);
            ctx.request_repaint();
        });
    }

    pub(super) fn finish_jobs(&mut self, ctx: &egui::Context) {
        while let Ok(result) = self.jobs.receiver.try_recv() {
            self.model.working = None;
            match result {
                Ok(Outcome::Documents(id, at, documents)) => {
                    self.stop_reading();
                    let done = self.model.tabs.iter_mut().find(|d| d.id() == id).map(|d| {
                        let before = d.doc.page_count();
                        d.insert_documents(at, &documents);
                        match d.error.take() {
                            Some(e) => Err(e),
                            None => Ok(d.doc.page_count() - before),
                        }
                    });
                    match done {
                        Some(Ok(count)) => {
                            self.notify(ctx, format!("Páginas agregadas: {count}"));
                        }
                        Some(Err(e)) => {
                            self.model.error = Some(("No se pudieron agregar las páginas", e));
                        }
                        None => {} // se cerró mientras tanto
                    }
                }
                Ok(Outcome::Files(count, target)) => self.deliver(ctx, count, &target),
                Ok(Outcome::Compressed(data)) => {
                    if let Some(Tool::Compress(tool)) = &mut self.model.file_tool {
                        tool.result = Some(data);
                    }
                }
                Ok(Outcome::Recognized(id, found)) => self.finish_recognizing(ctx, id, found),
                Ok(Outcome::Redacted(id, zones, done)) => {
                    self.finish_redacting(ctx, id, &zones, &done);
                }
                Ok(Outcome::Compared {
                    old,
                    new,
                    changes,
                    without_text,
                }) => self.finish_comparing(ctx, [old, new], &changes, without_text),
                Err(e) if e == CANCELLED => self.notify(ctx, "Cancelado"),
                Err(e) => self.model.error = Some(("No se pudo terminar", e)),
            }
        }
        if self.model.working.is_some() {
            ctx.request_repaint_after_secs(0.1); // la barra de avance
        }
    }

    /// En el teléfono falta preguntar dónde guardarlos.
    fn deliver(&mut self, ctx: &egui::Context, count: usize, target: &Target) {
        let failed = "No se pudo guardar";
        match target {
            Target::Folder(folder) if IS_MOBILE => {
                self.saving = None;
                if let Err(e) = platform::export_folder(folder) {
                    self.model.error = Some((failed, e));
                }
            }
            Target::Folder(folder) => {
                let name = folder.file_name().unwrap_or_default().to_string_lossy();
                self.notify(ctx, format!("{count} archivos en la carpeta «{name}»"));
            }
            Target::File(path) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.notify(ctx, format!("Guardado: {name}"));
            }
        }
    }

    pub(super) fn execute_tool(&mut self, ctx: &egui::Context, command: Command) {
        match command {
            Command::OpenTool(tool) => {
                let locked =
                    !matches!(tool, Tool::Password(_) | Tool::Images(_) | Tool::Compare(_));
                if !locked || self.can_restructure() {
                    self.model.file_tool = Some(tool);
                }
            }
            Command::ChangeTool(tool) => self.model.file_tool = Some(tool),
            Command::CancelTool => self.model.file_tool = None,
            Command::CancelWork => {
                if let Some(work) = &self.model.working {
                    work.progress.cancel();
                }
            }
            Command::InsertPdf(at) => {
                if self.can_restructure() {
                    self.inserting = self.model.tabs.current_id().map(|id| (id, at));
                    platform::pick_insert(ctx);
                }
            }
            Command::SubmitTool => match self.model.file_tool.clone() {
                Some(Tool::Images(tool)) => self.export_images(ctx, tool),
                Some(Tool::Split(tool)) => self.split(ctx, tool),
                Some(Tool::Compress(tool)) => self.compress(ctx, tool),
                Some(Tool::Password(tool)) => self.protect(ctx, &tool),
                Some(Tool::Recognize(tool)) => self.recognize(ctx, tool),
                Some(Tool::Certify(tool)) => self.certify(ctx, &tool),
                Some(Tool::Signatures(_) | Tool::Compare(_)) | None => {}
            },
            Command::Unprotect => self.unprotect(ctx),
            Command::TypeTool(purpose, text) => self.type_tool(purpose, text),
            _ => {}
        }
    }

    /// Lo que cambia el archivo entero no se puede hacer con uno protegido.
    pub(super) fn can_restructure(&mut self) -> bool {
        let Some(document) = self.model.tabs.current() else {
            return false;
        };
        if let Err(e) = document.doc.require_open() {
            self.model.error = Some(("El documento está protegido", e));
            return false;
        }
        true
    }

    /// Llegaron los archivos que se habían pedido para agregar.
    pub(super) fn insert_files(&mut self, ctx: &egui::Context, files: Vec<(PathBuf, String)>) {
        let Some((id, at)) = self.inserting.take().filter(|_| !files.is_empty()) else {
            return;
        };
        self.start_job(ctx, "Agregando páginas…", move |progress| {
            let mut documents = Vec::new();
            for (i, (path, name)) in files.iter().enumerate() {
                if !progress.set(i, files.len()) {
                    return Err(CANCELLED.into());
                }
                let data = std::fs::read(path);
                if IS_MOBILE {
                    // Es una copia temporal en la caché de la aplicación.
                    let _ = std::fs::remove_file(path);
                }
                let data = data.map_err(|e| format!("No se pudo leer {name}: {e}"))?;
                let opened = Document::open(Arc::new(data), "", name.clone());
                documents.push(opened.map_err(|e| match e {
                    OpenError::Password => format!(
                        "{name} tiene contraseña. Abrilo, quitásela en ⚙ → Herramientas → \
                         Contraseña, y guardalo para poder usarlo."
                    ),
                    OpenError::Other(e) => format!("{name}: {e}"),
                })?);
            }
            Ok(Outcome::Documents(id, at, documents))
        });
    }

    /// El documento con todos sus cambios, listo para usarlo desde otro hilo.
    pub(super) fn finished_document(&mut self) -> Option<(Arc<Document>, PathBuf, String)> {
        let document = self.model.tabs.current_mut()?;
        if let Err(e) = document.commit() {
            self.model.error = Some(("No se pudo preparar el documento", e));
            return None;
        }
        let stem = Path::new(&document.name)
            .file_stem()
            .map_or_else(|| "documento".into(), |s| s.to_string_lossy().into_owned());
        Some((document.doc.clone(), document.path.clone(), stem))
    }

    /// Pregunta dónde van los archivos. `single` es el nombre, si es uno solo.
    fn choose_target(
        &mut self,
        path: &Path,
        single: Option<&str>,
        folder_name: &str,
    ) -> Option<Target> {
        if IS_MOBILE {
            // Primero se preparan en la carpeta de la aplicación.
            let folder = platform::data_folder()?.join("para-exportar");
            let _ = std::fs::remove_dir_all(&folder);
            return Some(Target::Folder(folder));
        }
        match single {
            Some(name) => platform::save_dialog(path, name).map(Target::File),
            None => {
                let folder = platform::pick_folder(path)?;
                Some(Target::Folder(new_folder(&folder, folder_name)))
            }
        }
    }

    fn export_images(&mut self, ctx: &egui::Context, tool: ExportImages) {
        let Some((doc, path, stem)) = self.finished_document() else {
            return;
        };
        let Some(pages) = tool.chosen(doc.page_count()) else {
            return;
        };
        let single = match pages[..] {
            [page] => Some(format!("{stem} - página {}.{}", page + 1, tool.extension())),
            _ => None,
        };
        let folder = format!("{stem} (imágenes)");
        let Some(target) = self.choose_target(&path, single.as_deref(), &folder) else {
            return;
        };
        self.model.file_tool = None;
        self.start_job(ctx, "Exportando imágenes…", move |progress| {
            let count = tool.run(&doc, &stem, &target, progress)?;
            Ok(Outcome::Files(count, target))
        });
    }

    fn split(&mut self, ctx: &egui::Context, tool: Split) {
        let Some((doc, path, stem)) = self.finished_document() else {
            return;
        };
        if tool.groups(doc.page_count()).is_none() {
            return;
        }
        let single = (!tool.parts).then(|| format!("{stem} (páginas).pdf"));
        let folder = format!("{stem} (partes)");
        let Some(target) = self.choose_target(&path, single.as_deref(), &folder) else {
            return;
        };
        self.model.file_tool = None;
        self.start_job(ctx, "Dividiendo…", move |progress| {
            let count = tool.run(&doc, &stem, &target, progress)?;
            Ok(Outcome::Files(count, target))
        });
    }

    /// La primera vez comprime; después, guarda el resultado.
    fn compress(&mut self, ctx: &egui::Context, tool: Compress) {
        let Some((doc, path, stem)) = self.finished_document() else {
            return;
        };
        let Some(data) = &tool.result else {
            self.start_job(ctx, "Comprimiendo…", move |progress| {
                Ok(Outcome::Compressed(tool.run(&doc, progress)?))
            });
            return;
        };
        let name = format!("{stem} (comprimido).pdf");
        let result = if IS_MOBILE {
            self.saving = None;
            platform::export_file(data, &name)
        } else {
            let Some(path) = platform::save_dialog(&path, &name) else {
                return;
            };
            let open = self.model.tabs.iter().any(|d| d.path == path);
            if open {
                Err("Ese archivo está abierto en el programa. Elegí otro nombre.".into())
            } else {
                let size = size_text(data.len());
                crate::model::file::write_file(&path, data)
                    .map(|()| self.notify(ctx, format!("Copia guardada: {size}")))
                    .map_err(|e| e.to_string())
            }
        };
        match result {
            Ok(()) => self.model.file_tool = None,
            Err(e) => self.model.error = Some(("No se pudo guardar", e)),
        }
    }

    // --- Contraseña ----------------------------------------------------------------------

    fn protect(&mut self, ctx: &egui::Context, tool: &PasswordTool) {
        let Some(document) = self.model.tabs.current_mut() else {
            return;
        };
        if tool.first.is_empty() || tool.first != tool.second || document.doc.is_encrypted() {
            return;
        }
        document.new_password = Some(tool.first.clone());
        document.changed();
        self.model.file_tool = None;
        self.notify(ctx, "Guardá el documento para que quede protegido");
    }

    fn unprotect(&mut self, ctx: &egui::Context) {
        let (Some(Tool::Password(tool)), Some(document)) =
            (&mut self.model.file_tool, self.model.tabs.current_mut())
        else {
            return;
        };
        if !document.doc.has_all_rights() && !document.doc.gives_all_rights(&tool.owner) {
            tool.wrong = true;
            return;
        }
        match document.unprotect() {
            Ok(()) => {
                self.model.file_tool = None;
                self.notify(ctx, "Guardá el documento para que quede sin contraseña");
            }
            Err(e) => self.model.error = Some(("No se pudo quitar la contraseña", e)),
        }
    }

    /// Texto escrito con el teclado del sistema para uno de los diálogos (Android y iPhone).
    fn type_tool(&mut self, purpose: TextPurpose, text: String) {
        match (&mut self.model.file_tool, purpose) {
            (Some(Tool::Images(tool)), TextPurpose::Pages) => {
                tool.all = false;
                tool.pages = text;
            }
            (Some(Tool::Split(tool)), TextPurpose::Pages) => {
                tool.parts = false;
                tool.pages = text;
            }
            (Some(Tool::Recognize(tool)), TextPurpose::Pages) => {
                tool.some = true;
                tool.pages = text;
            }
            (Some(Tool::Certify(tool)), TextPurpose::CertificatePassword) => {
                tool.password = text;
                tool.wrong = false;
            }
            (Some(Tool::Certify(tool)), TextPurpose::Reason) => tool.reason = text,
            (Some(Tool::Certify(tool)), TextPurpose::Place) => tool.place = text,
            (Some(Tool::Password(tool)), TextPurpose::NewPassword) => tool.first = text,
            (Some(Tool::Password(tool)), TextPurpose::RepeatPassword) => tool.second = text,
            (Some(Tool::Password(tool)), TextPurpose::OwnerPassword) => {
                tool.owner = text;
                tool.wrong = false;
            }
            _ => {}
        }
    }
}
