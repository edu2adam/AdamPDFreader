//! Abrir y guardar archivos.

use super::App;
use crate::model::PasswordPrompt;
use crate::model::document::OpenDocument;
use crate::model::file::{self, Source, stamp, write_file};
use crate::model::pdf::{Document, OpenError};
use crate::platform::{self, IS_MOBILE, TextPurpose};
use eframe::egui;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

/// Un archivo que se terminó de leer y analizar, bien o mal.
pub struct Opened {
    source: Source,
    result: Result<Document, OpenError>,
}

/// Abre los archivos en otros hilos, para no congelar la ventana.
pub struct Opener {
    sender: Sender<Opened>,
    receiver: Receiver<Opened>,
    /// Cuántos se están abriendo.
    pending: usize,
}

impl Default for Opener {
    fn default() -> Self {
        let (sender, receiver) = channel();
        Self {
            sender,
            receiver,
            pending: 0,
        }
    }
}

impl Opener {
    fn start(&mut self, ctx: &egui::Context, mut source: Source, password: String) {
        self.pending += 1;
        let (sender, ctx) = (self.sender.clone(), ctx.clone());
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
            let _ = sender.send(Opened { source, result });
            ctx.request_repaint();
        });
    }

    /// Uno que se terminó de abrir, si hay.
    pub fn finished(&mut self) -> Option<Opened> {
        let opened = self.receiver.try_recv().ok()?;
        self.pending -= 1;
        Some(opened)
    }

    pub fn is_busy(&self) -> bool {
        self.pending > 0
    }
}

impl App {
    pub(super) fn open_path(&mut self, ctx: &egui::Context, path: &Path) {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into(),
        );
        let location = file::location(path);
        self.open(
            ctx,
            Source::new(path.to_owned(), name, location),
            String::new(),
        );
    }

    /// Lee y analiza el archivo en otro hilo, para no congelar la ventana.
    pub(super) fn open(&mut self, ctx: &egui::Context, source: Source, password: String) {
        self.model.loading = true;
        self.model.error = None;
        self.opener.start(ctx, source, password);
    }

    pub(super) fn pick_files(&mut self, ctx: &egui::Context) {
        for path in platform::pick_files() {
            self.open_path(ctx, &path);
        }
    }

    /// Vuelve a abrir uno de los recientes.
    pub(super) fn open_recent(&mut self, ctx: &egui::Context, location: &str) {
        if let Some(path) = platform::reopen(location) {
            self.open_path(ctx, &path);
        } else {
            self.reopening = Some(location.to_owned());
        }
    }

    pub(super) fn finish_open(&mut self, ctx: &egui::Context, opened: Opened) {
        self.model.loading = self.opener.is_busy();
        let Opened { source, result } = opened;
        let prompted = self
            .model
            .password
            .as_ref()
            .is_some_and(|p| p.source.path == source.path);
        match result {
            Ok(doc) => {
                if prompted {
                    self.close_password();
                }
                self.reopening = None;
                self.add_document(ctx, OpenDocument::new(Arc::new(doc), source, ctx));
                self.compare_opened(ctx);
            }
            // Se pregunta de a uno por vez.
            Err(OpenError::Password) if self.model.password.is_some() && !prompted => {
                self.locked.push_back(source);
            }
            Err(OpenError::Password) => self.ask_password(source, prompted),
            Err(OpenError::Other(message)) => {
                if prompted {
                    self.close_password();
                }
                self.comparing = None;
                // Si ya no se puede abrir, no tiene sentido seguir ofreciéndolo.
                self.model.library.hide(&source.location);
                let message = format!("{}: {message}", source.name);
                self.model.error = Some(("No se pudo abrir", message));
            }
        }
    }

    fn ask_password(&mut self, source: Source, wrong: bool) {
        self.model.password = Some(PasswordPrompt {
            source,
            input: String::new(),
            wrong,
        });
        if IS_MOBILE {
            self.ask_text(TextPurpose::Password);
        }
    }

    /// Termina con el pedido de contraseña y pasa al documento protegido siguiente.
    pub(super) fn close_password(&mut self) {
        self.model.password = None;
        if let Some(source) = self.locked.pop_front() {
            self.ask_password(source, false);
        }
    }

    pub(super) fn try_password(&mut self, ctx: &egui::Context, password: String) {
        if let Some(prompt) = &self.model.password {
            self.open(ctx, prompt.source.clone(), password);
        }
    }

    // --- Guardar -------------------------------------------------------------------------

    pub(super) fn update_title(&self, ctx: &egui::Context) {
        let title = match self.model.tabs.current() {
            Some(document) => format!("{} — {}", document.name, crate::APP_NAME),
            None => crate::APP_NAME.to_owned(),
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
    }

    /// Guarda los cambios: en el mismo archivo o, con `copy`, en otro.
    /// Devuelve `true` si quedó todo guardado.
    pub(super) fn save(&mut self, ctx: &egui::Context, copy: bool) -> bool {
        const TITLE: &str = "No se pudo guardar";
        let Some(document) = self.model.tabs.current_mut() else {
            return false;
        };
        if !document.zones.is_empty() {
            // Sería fácil creer que lo marcado ya no está.
            let e = "Hay zonas marcadas que todavía no se censuraron. Tocá «Censurar» para quitar \
                     lo que tapan, o «Cancelar» para dejarlo como está.";
            self.model.error = Some((TITLE, e.into()));
            return false;
        }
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
        let output = match document.output() {
            Ok(output) => output,
            Err(e) => {
                self.model.error = Some((TITLE, e));
                return false;
            }
        };
        let data: &[u8] = &output;

        if IS_MOBILE {
            if let Err(e) = platform::export_file(data, &copy_name) {
                self.model.error = Some((TITLE, e));
            }
            self.saving = Some(document.id());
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
        document.location = file::location(&target);
        document.path = target;
        document.stamp = stamp(&document.path);
        let text = format!("Guardado: {}", document.name);
        self.notify(ctx, text);
        self.update_title(ctx);
        true
    }
}
