//! Abrir y guardar archivos.

use super::App;
use crate::model::document::OpenDocument;
use crate::model::file::{Source, stamp, write_file};
use crate::model::pdf::{Document, OpenError};
use crate::model::{Leave, PasswordPrompt, SidebarTab};
use crate::platform::{self, IS_MOBILE, TextPurpose};
use eframe::egui;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

/// Un archivo que se terminó de leer y analizar, bien o mal.
pub struct Opened {
    id: u64,
    source: Source,
    result: Result<Document, OpenError>,
}

/// Abre los archivos en otro hilo, para no congelar la ventana.
pub struct Opener {
    sender: Sender<Opened>,
    receiver: Receiver<Opened>,
    /// Número de la última apertura pedida; las anteriores se ignoran al terminar.
    last_id: u64,
}

impl Default for Opener {
    fn default() -> Self {
        let (sender, receiver) = channel();
        Self {
            sender,
            receiver,
            last_id: 0,
        }
    }
}

impl Opener {
    fn start(&mut self, ctx: &egui::Context, mut source: Source, password: String) {
        self.last_id += 1;
        let (id, sender, ctx) = (self.last_id, self.sender.clone(), ctx.clone());
        std::thread::spawn(move || {
            if source.data.is_none() {
                source.stamp = stamp(&source.path);
            }
            let data = match source.data.clone() {
                Some(data) => Ok(data),
                None => std::fs::read(&source.path).map(Arc::new),
            };
            if IS_MOBILE {
                // Es una copia temporal en la caché de la aplicación.
                let _ = std::fs::remove_file(&source.path);
            }
            let result = match data {
                Ok(data) => {
                    source.data = Some(data.clone());
                    Document::open(data, &password, source.name.clone())
                }
                Err(e) => Err(OpenError::Other(format!("No se pudo leer el archivo: {e}"))),
            };
            let _ = sender.send(Opened { id, source, result });
            ctx.request_repaint();
        });
    }

    /// La última apertura pedida, si ya terminó.
    pub fn finished(&self) -> Option<Opened> {
        self.receiver
            .try_iter()
            .filter(|opened| opened.id == self.last_id)
            .last()
    }
}

impl App {
    pub(super) fn open_path(&mut self, ctx: &egui::Context, path: &Path) {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into(),
        );
        self.request_open(ctx, Source::new(path.to_owned(), name));
    }

    /// Abre un documento nuevo, preguntando antes si hay cambios sin guardar.
    pub(super) fn request_open(&mut self, ctx: &egui::Context, source: Source) {
        self.stop_presenting(ctx);
        if self.model.is_modified() {
            self.model.leaving = Some(Leave::Open(source));
        } else {
            self.open(ctx, source, String::new());
        }
    }

    /// Lee y analiza el archivo en otro hilo, para no congelar la ventana.
    fn open(&mut self, ctx: &egui::Context, source: Source, password: String) {
        self.model.loading = true;
        self.model.error = None;
        self.opener.start(ctx, source, password);
    }

    pub(super) fn pick_file(&mut self, ctx: &egui::Context) {
        if let Some(path) = platform::pick_file() {
            self.open_path(ctx, &path);
        }
    }

    pub(super) fn finish_open(&mut self, ctx: &egui::Context, opened: Opened) {
        self.model.loading = false;
        match opened.result {
            Ok(doc) => {
                self.model.password = None;
                self.model.search_open = false;
                self.model.sidebar_tab = SidebarTab::Pages;
                let Source { path, stamp, .. } = opened.source;
                self.model.document = Some(OpenDocument::new(Arc::new(doc), path, stamp, ctx));
                self.view.document_changed();
                self.update_title(ctx);
            }
            Err(OpenError::Password) => {
                let wrong = self.model.password.is_some();
                self.model.password = Some(PasswordPrompt {
                    source: opened.source,
                    input: String::new(),
                    wrong,
                });
                if IS_MOBILE {
                    self.ask_text(TextPurpose::Password);
                }
            }
            Err(OpenError::Other(message)) => {
                self.model.password = None;
                let message = format!("{}: {message}", opened.source.name);
                self.model.error = Some(("No se pudo abrir", message));
            }
        }
    }

    pub(super) fn try_password(&mut self, ctx: &egui::Context, password: String) {
        if let Some(prompt) = &self.model.password {
            self.open(ctx, prompt.source.clone(), password);
        }
    }

    // --- Guardar -------------------------------------------------------------------------

    fn update_title(&self, ctx: &egui::Context) {
        if let Some(document) = &self.model.document {
            let title = format!("{} — {}", document.name, crate::APP_NAME);
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
    }

    /// Guarda los cambios: en el mismo archivo o, con `copy`, en otro.
    /// Devuelve `true` si quedó todo guardado.
    pub(super) fn save(&mut self, ctx: &egui::Context, copy: bool) -> bool {
        const TITLE: &str = "No se pudo guardar";
        let Some(document) = &mut self.model.document else {
            return false;
        };
        if !copy && !document.is_modified() {
            return true;
        }
        if let Err(e) = document.commit() {
            self.model.error = Some((TITLE, e));
            return false;
        }
        let stem = Path::new(&document.name)
            .file_stem()
            .map_or_else(|| "documento".into(), |s| s.to_string_lossy());
        let copy_name = format!("{stem} (modificado).pdf");
        let data: &[u8] = document.doc.pdf.data().as_ref();

        if IS_MOBILE {
            if let Err(e) = platform::export_file(data, &copy_name) {
                self.model.error = Some((TITLE, e));
            }
            return false; // la confirmación llega después, como `PlatformEvent::Saved`
        }

        let target = if copy {
            match platform::save_dialog(&document.path, &copy_name) {
                Some(path) => path,
                None => return false,
            }
        } else {
            if document.stamp.is_some() && stamp(&document.path) != document.stamp {
                let e = "Otro programa cambió o movió el archivo después de abrirlo. Para no \
                         perder esos cambios, usá “Guardar como…” con otro nombre.";
                self.model.error = Some((TITLE, e.into()));
                return false;
            }
            document.path.clone()
        };
        if let Err(e) = write_file(&target, data) {
            let e = format!(
                "{e}\n\nPuede que esté abierto en otro programa o que la carpeta no permita \
                 escribir. Probá con “Guardar como…”."
            );
            self.model.error = Some((TITLE, e));
            return false;
        }
        document.mark_saved();
        if let Some(name) = target.file_name() {
            document.name = name.to_string_lossy().into();
        }
        document.path = target;
        document.stamp = stamp(&document.path);
        let text = format!("Guardado: {}", document.name);
        self.notify(ctx, text);
        self.update_title(ctx);
        true
    }

    /// Sigue con lo que había quedado en suspenso (cerrar o abrir otro archivo).
    pub(super) fn leave(&mut self, ctx: &egui::Context) {
        match self.model.leaving.take() {
            Some(Leave::Close) => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(Leave::Open(source)) => self.open(ctx, source, String::new()),
            None => {}
        }
    }
}
