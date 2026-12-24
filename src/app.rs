//! Interfaz de usuario.

mod viewer;

use crate::pdf::highlight::COLORS;
use crate::pdf::{Document, OpenError, OutlineItem};
use crate::platform::{self, IS_MOBILE, PlatformEvent, TextPurpose};
use eframe::egui::{self, Align, Button, Key, KeyboardShortcut, Layout, Modifiers, RichText, vec2};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::SystemTime;
use viewer::{Fit, Options, Tool, Viewer};

/// Por debajo de este ancho la barra se reparte entre arriba y abajo (teléfonos).
const NARROW: f32 = 620.0;

/// Un archivo que se está abriendo. Los datos se conservan para reintentar con contraseña.
#[derive(Clone)]
struct Source {
    path: PathBuf,
    name: String,
    data: Option<Arc<Vec<u8>>>,
    /// Tamaño y fecha al leerlo, para no pisar cambios hechos por otro programa.
    stamp: Option<Stamp>,
}

type Stamp = (u64, SystemTime);

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// Lo que se quería hacer cuando hubo que preguntar por los cambios sin guardar.
enum Leave {
    Close,
    Open(Source),
}

struct Opened {
    id: u64,
    source: Source,
    result: Result<Document, OpenError>,
}

struct PasswordPrompt {
    source: Source,
    input: String,
    wrong: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum SidebarTab {
    Pages,
    Outline,
}

pub struct App {
    viewer: Option<Viewer>,
    sender: Sender<Opened>,
    receiver: Receiver<Opened>,
    /// Número de la última apertura pedida; las anteriores se ignoran al terminar.
    open_id: u64,
    loading: bool,
    password: Option<PasswordPrompt>,
    /// Título y detalle.
    error: Option<(&'static str, String)>,
    /// Aviso breve y hasta cuándo se muestra.
    notice: Option<(String, f64)>,
    leaving: Option<Leave>,
    /// El usuario ya decidió qué hacer con los cambios: se puede cerrar.
    allow_close: bool,
    stamp: Option<Stamp>,
    presenting: bool,
    /// Si la ventana ya estaba en pantalla completa antes de presentar.
    was_fullscreen: bool,
    color: usize,
    theme: &'static str,
    sidebar: bool,
    sidebar_tab: SidebarTab,
    search_open: bool,
    focus_search: bool,
    invert: bool,
    tool: Tool,
    page_input: Option<String>,
    show_about: bool,
}

const fn ctrl(key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(Modifiers::COMMAND, key)
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> Self {
        let ctx = &cc.egui_ctx;
        platform::register_context(ctx);
        // Ctrl +/- se usa para el zoom del documento, no de la interfaz.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        ctx.all_styles_mut(|style| {
            style.spacing.button_padding = vec2(8.0, 5.0);
            style.spacing.interact_size.y = if IS_MOBILE { 38.0 } else { 26.0 };
            for font in style.text_styles.values_mut() {
                font.size *= if IS_MOBILE { 1.2 } else { 1.08 };
            }
        });

        let stored = |key: &str| cc.storage.and_then(|s| s.get_string(key));
        match stored("tema").as_deref() {
            Some("claro") => ctx.set_theme(egui::ThemePreference::Light),
            Some("oscuro") => ctx.set_theme(egui::ThemePreference::Dark),
            _ => {}
        }
        let color = stored("color").and_then(|c| c.parse().ok()).unwrap_or(0);

        let (sender, receiver) = channel();
        let mut app = Self {
            viewer: None,
            sender,
            receiver,
            open_id: 0,
            loading: false,
            password: None,
            error: None,
            notice: None,
            leaving: None,
            allow_close: false,
            stamp: None,
            presenting: false,
            was_fullscreen: false,
            theme: match stored("tema").as_deref() {
                Some("claro") => "claro",
                Some("oscuro") => "oscuro",
                _ => "sistema",
            },
            color: if color < COLORS.len() { color } else { 0 },
            sidebar: stored("miniaturas").map_or(!IS_MOBILE, |v| v == "si"),
            sidebar_tab: SidebarTab::Pages,
            search_open: false,
            focus_search: false,
            invert: false,
            tool: if IS_MOBILE { Tool::Hand } else { Tool::Select },
            page_input: None,
            show_about: false,
        };
        if let Some(path) = initial {
            app.open_path(ctx, &path);
        }
        app
    }

    // --- Apertura ------------------------------------------------------------------------

    fn open_path(&mut self, ctx: &egui::Context, path: &Path) {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into(),
        );
        let source = Source {
            path: path.to_owned(),
            name,
            data: None,
            stamp: None,
        };
        self.request_open(ctx, source);
    }

    /// Abre un documento nuevo, preguntando antes si hay cambios sin guardar.
    fn request_open(&mut self, ctx: &egui::Context, source: Source) {
        self.stop_presenting(ctx);
        if self.is_modified() {
            self.leaving = Some(Leave::Open(source));
        } else {
            self.open(ctx, source, String::new());
        }
    }

    fn is_modified(&self) -> bool {
        self.viewer.as_ref().is_some_and(Viewer::is_modified)
    }

    /// Lee y analiza el archivo en otro hilo, para no congelar la ventana.
    fn open(&mut self, ctx: &egui::Context, mut source: Source, password: String) {
        self.open_id += 1;
        self.loading = true;
        self.error = None;
        let (id, sender, ctx) = (self.open_id, self.sender.clone(), ctx.clone());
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

    fn pick_file(&mut self, ctx: &egui::Context) {
        if let Some(path) = platform::pick_file() {
            self.open_path(ctx, &path);
        }
    }

    fn finish_open(&mut self, ctx: &egui::Context, opened: Opened) {
        if opened.id != self.open_id {
            return;
        }
        self.loading = false;
        match opened.result {
            Ok(doc) => {
                self.password = None;
                self.search_open = false;
                self.page_input = None;
                self.sidebar_tab = SidebarTab::Pages;
                self.stamp = opened.source.stamp;
                self.viewer = Some(Viewer::new(Arc::new(doc), opened.source.path, ctx));
                self.update_title(ctx);
            }
            Err(OpenError::Password) => {
                let wrong = self.password.is_some();
                self.password = Some(PasswordPrompt {
                    source: opened.source,
                    input: String::new(),
                    wrong,
                });
                if IS_MOBILE {
                    platform::ask_text(TextPurpose::Password, "Contraseña del PDF", "");
                }
            }
            Err(OpenError::Other(message)) => {
                self.password = None;
                let message = format!("{}: {message}", opened.source.name);
                self.error = Some(("No se pudo abrir", message));
            }
        }
    }

    fn handle_events(&mut self, ctx: &egui::Context) {
        while let Ok(opened) = self.receiver.try_recv() {
            self.finish_open(ctx, opened);
        }
        for event in platform::drain_events() {
            match event {
                PlatformEvent::OpenFile { path, name } => {
                    self.password = None;
                    let source = Source {
                        path,
                        name,
                        data: None,
                        stamp: None,
                    };
                    self.request_open(ctx, source);
                }
                PlatformEvent::Text { purpose, value } => match purpose {
                    TextPurpose::Search => {
                        if let Some(viewer) = &mut self.viewer {
                            viewer.search.input = value;
                            viewer.start_search();
                        }
                    }
                    TextPurpose::Password => self.try_password(ctx, value),
                    TextPurpose::Page => self.go_to_page_text(&value),
                },
                PlatformEvent::Saved => {
                    if let Some(viewer) = &mut self.viewer {
                        viewer.mark_saved();
                    }
                    self.notify(ctx, "Copia guardada");
                    self.leave(ctx);
                }
                PlatformEvent::Error(message) => self.error = Some(("Hubo un problema", message)),
            }
        }
        let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned()));
        if let Some(path) = dropped {
            self.open_path(ctx, &path);
        }
    }

    fn try_password(&mut self, ctx: &egui::Context, password: String) {
        if let Some(prompt) = &self.password {
            self.open(ctx, prompt.source.clone(), password);
        }
    }

    fn go_to_page_text(&mut self, text: &str) {
        if let (Some(viewer), Ok(n)) = (&mut self.viewer, text.trim().parse::<usize>()) {
            viewer.go_to_page(n.saturating_sub(1));
        }
    }

    // --- Guardar -------------------------------------------------------------------------

    fn update_title(&self, ctx: &egui::Context) {
        if let Some(viewer) = &self.viewer {
            let title = format!("{} — {}", viewer.name, crate::APP_NAME);
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
    }

    fn notify(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        self.notice = Some((text.into(), ctx.input(|i| i.time) + 3.5));
    }

    /// Guarda los resaltados: en el mismo archivo o, con `copy`, en otro.
    /// Devuelve `true` si quedó todo guardado.
    fn save(&mut self, ctx: &egui::Context, copy: bool) -> bool {
        const TITLE: &str = "No se pudo guardar";
        let Some(viewer) = &mut self.viewer else {
            return false;
        };
        if !copy && !viewer.is_modified() {
            return true;
        }
        if let Err(e) = viewer.commit() {
            self.error = Some((TITLE, e));
            return false;
        }
        let stem = Path::new(&viewer.name)
            .file_stem()
            .map_or_else(|| "documento".into(), |s| s.to_string_lossy());
        let copy_name = format!("{stem} (resaltado).pdf");
        let data: &[u8] = viewer.doc.pdf.data().as_ref();

        if IS_MOBILE {
            if let Err(e) = platform::export_file(data, &copy_name) {
                self.error = Some((TITLE, e));
            }
            return false; // la confirmación llega después, como `PlatformEvent::Saved`
        }

        let target = if copy {
            match platform::save_dialog(&viewer.path, &copy_name) {
                Some(path) => path,
                None => return false,
            }
        } else {
            if self.stamp.is_some() && stamp(&viewer.path) != self.stamp {
                let e = "Otro programa cambió o movió el archivo después de abrirlo. Para no \
                         perder esos cambios, usá “Guardar como…” con otro nombre.";
                self.error = Some((TITLE, e.into()));
                return false;
            }
            viewer.path.clone()
        };
        if let Err(e) = write_file(&target, data) {
            let e = format!(
                "{e}\n\nPuede que esté abierto en otro programa o que la carpeta no permita \
                 escribir. Probá con “Guardar como…”."
            );
            self.error = Some((TITLE, e));
            return false;
        }
        viewer.mark_saved();
        if let Some(name) = target.file_name() {
            viewer.name = name.to_string_lossy().into();
        }
        viewer.path = target;
        self.stamp = stamp(&viewer.path);
        let text = format!("Guardado: {}", viewer.name);
        self.notify(ctx, text);
        self.update_title(ctx);
        true
    }

    /// Sigue con lo que había quedado en suspenso (cerrar o abrir otro archivo).
    fn leave(&mut self, ctx: &egui::Context) {
        match self.leaving.take() {
            Some(Leave::Close) => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(Leave::Open(source)) => self.open(ctx, source, String::new()),
            None => {}
        }
    }

    // --- Presentación --------------------------------------------------------------------

    fn start_presenting(&mut self, ctx: &egui::Context) {
        if let Some(viewer) = &mut self.viewer {
            viewer.start_presenting();
            self.presenting = true;
            self.was_fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            platform::set_immersive(true);
        }
    }

    fn stop_presenting(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.presenting) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.was_fullscreen));
            platform::set_immersive(false);
        }
    }

    // --- Teclado -------------------------------------------------------------------------

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = |s: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&s));
        let plain = |k: Key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));

        if pressed(ctrl(Key::O)) {
            self.pick_file(ctx);
        }
        if plain(Key::F11) {
            let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
        }
        if plain(Key::F5) {
            self.start_presenting(ctx);
            return;
        }
        if plain(Key::F4) {
            self.sidebar = !self.sidebar;
        }
        // Primero la combinación con más teclas: la otra también la aceptaría.
        let save_as = Modifiers::COMMAND | Modifiers::SHIFT;
        if pressed(KeyboardShortcut::new(save_as, Key::S)) {
            self.save(ctx, true);
        } else if pressed(ctrl(Key::S)) {
            self.save(ctx, false);
        }
        let color = COLORS[self.color].1;
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        if pressed(ctrl(Key::H)) {
            viewer.highlight_selection(color);
        }
        if pressed(ctrl(Key::F)) {
            self.search_open = true;
            self.focus_search = true;
        }
        if pressed(ctrl(Key::Plus)) || pressed(ctrl(Key::Equals)) {
            viewer.zoom_step(true);
        }
        if pressed(ctrl(Key::Minus)) {
            viewer.zoom_step(false);
        }
        if pressed(ctrl(Key::Num0)) {
            viewer.set_zoom(1.0);
        }
        if pressed(ctrl(Key::Num1)) {
            viewer.fit = Fit::Width;
        }
        if pressed(ctrl(Key::Num2)) {
            viewer.fit = Fit::Page;
        }
        if pressed(KeyboardShortcut::new(Modifiers::SHIFT, Key::F3)) {
            viewer.search_step(false);
        } else if plain(Key::F3) {
            viewer.search_step(true);
        }
        // Con un menú abierto, Esc cierra el menú (de eso se ocupa egui).
        if !egui::Popup::is_any_open(ctx) && plain(Key::Escape) {
            if self.search_open {
                self.search_open = false;
                viewer.clear_search();
            } else {
                viewer.selection = None;
            }
        }

        // Las teclas sueltas no deben actuar mientras se escribe en un campo.
        if ctx.egui_wants_keyboard_input() || self.password.is_some() {
            return;
        }
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            viewer.copy_selection(ctx);
        }
        if pressed(KeyboardShortcut::new(save_as, Key::Z)) || pressed(ctrl(Key::Y)) {
            viewer.redo();
        } else if pressed(ctrl(Key::Z)) {
            viewer.undo();
        }
        let page = viewer.viewport.y * 0.9;
        for (key, delta) in [
            (Key::ArrowDown, vec2(0.0, 60.0)),
            (Key::ArrowUp, vec2(0.0, -60.0)),
            (Key::ArrowLeft, vec2(-60.0, 0.0)),
            (Key::ArrowRight, vec2(60.0, 0.0)),
            (Key::PageDown, vec2(0.0, page)),
            (Key::PageUp, vec2(0.0, -page)),
        ] {
            if plain(key) {
                viewer.scroll_by(delta);
            }
        }
        if pressed(KeyboardShortcut::new(Modifiers::SHIFT, Key::Space)) {
            viewer.scroll_by(vec2(0.0, -page));
        } else if plain(Key::Space) {
            viewer.scroll_by(vec2(0.0, page));
        }
        if plain(Key::Home) {
            viewer.go_to_page(0);
        }
        if plain(Key::End) {
            viewer.go_to_page(usize::MAX);
        }
    }

    // --- Barras --------------------------------------------------------------------------

    fn toolbar(&mut self, ui: &mut egui::Ui, narrow: bool) {
        // Con poco lugar, los botones muestran solo el icono.
        let wide = ui.available_width() > 960.0;
        let label = |icon: &str, text: &str| {
            if wide {
                format!("{icon} {text}")
            } else {
                icon.to_owned()
            }
        };
        ui.horizontal(|ui| {
            let has_doc = self.viewer.is_some();
            if has_doc
                && ui
                    .selectable_label(self.sidebar, label("☰", "Páginas"))
                    .on_hover_text("Mostrar u ocultar las miniaturas y el índice (F4)")
                    .clicked()
            {
                self.sidebar = !self.sidebar;
            }
            if ui
                .button(label("🗁", "Abrir"))
                .on_hover_text("Abrir un PDF (Ctrl+O)")
                .clicked()
            {
                self.pick_file(ui.ctx());
            }
            if self.is_modified()
                && ui
                    .button(label("💾", "Guardar"))
                    .on_hover_text("Guardar los resaltados (Ctrl+S)")
                    .clicked()
            {
                self.save(ui.ctx(), false);
            }
            if has_doc && !narrow {
                ui.separator();
                self.page_controls(ui);
                ui.separator();
                self.zoom_controls(ui);
                ui.separator();
            }
            if has_doc {
                self.highlight_controls(ui, &label("🖊", "Resaltar"), narrow);
                if ui
                    .button(label("🖵", "Presentar"))
                    .on_hover_text("Presentar a pantalla completa (F5)")
                    .clicked()
                {
                    self.start_presenting(ui.ctx());
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.main_menu(ui);
                if has_doc
                    && ui
                        .selectable_label(self.search_open, "🔍")
                        .on_hover_text("Buscar (Ctrl+F)")
                        .clicked()
                {
                    self.search_open = !self.search_open;
                    self.focus_search = self.search_open;
                    if let (false, Some(viewer)) = (self.search_open, &mut self.viewer) {
                        viewer.clear_search();
                    }
                }
                if self.loading {
                    ui.spinner();
                }
                if let Some(viewer) = &self.viewer {
                    let name = if viewer.is_modified() {
                        format!("{} (sin guardar)", viewer.name)
                    } else {
                        viewer.name.clone()
                    };
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(name).weak()).truncate());
                    });
                }
            });
        });
    }

    /// Botón del resaltador y, al lado, el color.
    fn highlight_controls(&mut self, ui: &mut egui::Ui, label: &str, narrow: bool) {
        let on = self.tool == Tool::Highlight;
        if ui
            .selectable_label(on, label)
            .on_hover_text("Resaltar: marcá el texto con el puntero (Ctrl+H resalta la selección)")
            .clicked()
        {
            // Si ya había texto seleccionado, se resalta eso y la herramienta no cambia.
            match &mut self.viewer {
                Some(viewer) if !on && viewer.selection.is_some() => {
                    viewer.highlight_selection(COLORS[self.color].1);
                }
                _ if !on => self.tool = Tool::Highlight,
                _ if IS_MOBILE => self.tool = Tool::Hand,
                _ => self.tool = Tool::Select,
            }
        }
        let swatch = |i: usize| {
            let [r, g, b] = COLORS[i].1;
            RichText::new("⏺").color(egui::Color32::from_rgb(r, g, b))
        };
        ui.menu_button(swatch(self.color), |ui| {
            for (i, (name, _)) in COLORS.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(swatch(i));
                    if ui.radio(self.color == i, *name).clicked() {
                        self.color = i;
                        ui.close();
                    }
                });
            }
        })
        .response
        .on_hover_text("Color del resaltador");
        // En el teléfono no hay lugar: están en el menú.
        if !narrow && let Some(viewer) = &mut self.viewer {
            if ui
                .add_enabled(viewer.can_undo(), Button::new("↶"))
                .on_hover_text("Deshacer resaltado (Ctrl+Z)")
                .clicked()
            {
                viewer.undo();
            }
            if ui
                .add_enabled(viewer.can_redo(), Button::new("↷"))
                .on_hover_text("Rehacer (Ctrl+Y)")
                .clicked()
            {
                viewer.redo();
            }
        }
    }

    fn page_controls(&mut self, ui: &mut egui::Ui) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let (current, count) = (viewer.current_page, viewer.doc.page_count());
        if ui
            .add_enabled(current > 0, Button::new("⏴"))
            .on_hover_text("Página anterior")
            .clicked()
        {
            viewer.go_to_page(current - 1);
        }
        let label = (current + 1).to_string();
        if IS_MOBILE {
            if ui.button(format!("{label} / {count}")).clicked() {
                platform::ask_text(TextPurpose::Page, "Ir a la página", "");
            }
        } else {
            let mut text = self.page_input.clone().unwrap_or(label);
            let response = ui.add(
                egui::TextEdit::singleline(&mut text)
                    .desired_width(40.0)
                    .align(egui::Align2::CENTER_CENTER),
            );
            if response.has_focus() || response.changed() {
                self.page_input = Some(text.clone());
            }
            if response.lost_focus() {
                self.page_input = None;
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    self.go_to_page_text(&text);
                }
            }
            ui.label(format!("/ {count}"));
        }
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        if ui
            .add_enabled(current + 1 < count, Button::new("⏵"))
            .on_hover_text("Página siguiente")
            .clicked()
        {
            viewer.go_to_page(current + 1);
        }
    }

    fn zoom_controls(&mut self, ui: &mut egui::Ui) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        if ui.button("➖").on_hover_text("Alejar (Ctrl −)").clicked() {
            viewer.zoom_step(false);
        }
        ui.menu_button(format!("{:.0} %", viewer.zoom * 100.0), |ui| {
            if ui
                .radio(viewer.fit == Fit::Width, "Ajustar al ancho")
                .clicked()
            {
                viewer.fit = Fit::Width;
                ui.close();
            }
            if ui
                .radio(viewer.fit == Fit::Page, "Página completa")
                .clicked()
            {
                viewer.fit = Fit::Page;
                ui.close();
            }
            ui.separator();
            for percent in [50, 75, 100, 125, 150, 200, 300, 400] {
                if ui.button(format!("{percent} %")).clicked() {
                    viewer.set_zoom(percent as f32 / 100.0);
                    ui.close();
                }
            }
        });
        if ui.button("➕").on_hover_text("Acercar (Ctrl +)").clicked() {
            viewer.zoom_step(true);
        }
    }

    fn main_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("⚙", |ui| {
            if self.viewer.is_some() {
                let modified = self.is_modified();
                if !IS_MOBILE && ui.add_enabled(modified, Button::new("Guardar")).clicked() {
                    self.save(ui.ctx(), false);
                    ui.close();
                }
                if ui.button("Guardar como…").clicked() {
                    self.save(ui.ctx(), true);
                    ui.close();
                }
                ui.separator();
            }
            if let Some(viewer) = &mut self.viewer {
                if ui
                    .add_enabled(viewer.can_undo(), Button::new("↶ Deshacer resaltado"))
                    .clicked()
                {
                    viewer.undo();
                }
                if ui
                    .add_enabled(viewer.can_redo(), Button::new("↷ Rehacer resaltado"))
                    .clicked()
                {
                    viewer.redo();
                }
                ui.separator();
                if ui.button("⟳ Girar a la derecha").clicked() {
                    viewer.rotate(1);
                }
                if ui.button("⟲ Girar a la izquierda").clicked() {
                    viewer.rotate(3);
                }
                ui.separator();
                ui.radio_value(&mut self.tool, Tool::Select, "Seleccionar texto");
                ui.radio_value(&mut self.tool, Tool::Highlight, "Resaltar");
                ui.radio_value(&mut self.tool, Tool::Hand, "Mover con la mano");
                if ui
                    .add_enabled(viewer.selection.is_some(), Button::new("Copiar selección"))
                    .clicked()
                {
                    viewer.copy_selection(ui.ctx());
                    ui.close();
                }
                ui.separator();
            }
            ui.checkbox(&mut self.invert, "Invertir colores de la página");
            ui.menu_button("Tema", |ui| {
                let mut theme = ui.ctx().options(|o| o.theme_preference);
                for (value, label) in [
                    (egui::ThemePreference::System, "Como el sistema"),
                    (egui::ThemePreference::Light, "Claro"),
                    (egui::ThemePreference::Dark, "Oscuro"),
                ] {
                    if ui.radio_value(&mut theme, value, label).clicked() {
                        ui.ctx().set_theme(theme);
                        self.theme = match value {
                            egui::ThemePreference::System => "sistema",
                            egui::ThemePreference::Light => "claro",
                            egui::ThemePreference::Dark => "oscuro",
                        };
                    }
                }
            });
            ui.separator();
            if ui.button("Información").clicked() {
                self.show_about = true;
                ui.close();
            }
        });
    }

    fn search_bar(&mut self, ui: &mut egui::Ui) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        ui.horizontal(|ui| {
            if IS_MOBILE {
                let label = if viewer.search.input.is_empty() {
                    "Tocá para escribir…"
                } else {
                    &viewer.search.input
                };
                if ui.button(label).clicked() || std::mem::take(&mut self.focus_search) {
                    platform::ask_text(TextPurpose::Search, "Buscar", &viewer.search.input);
                }
            } else {
                let width = (ui.available_width() - 210.0).clamp(80.0, 280.0);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut viewer.search.input)
                        .hint_text("Buscar en el documento")
                        .desired_width(width),
                );
                if std::mem::take(&mut self.focus_search) {
                    response.request_focus();
                }
                if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    let back = ui.input(|i| i.modifiers.shift);
                    if !viewer.start_search() {
                        viewer.search_step(!back);
                    }
                    response.request_focus();
                }
            }

            let total = viewer.search.total();
            if ui
                .add_enabled(total > 0, Button::new("⏶"))
                .on_hover_text("Anterior (Mayús+F3)")
                .clicked()
            {
                viewer.search_step(false);
            }
            if ui
                .add_enabled(total > 0, Button::new("⏷"))
                .on_hover_text("Siguiente (F3)")
                .clicked()
            {
                viewer.search_step(true);
            }
            if viewer.search.is_active() {
                let searching = viewer.texts_loaded() < viewer.doc.page_count();
                let text = match (viewer.search.current_number(), total) {
                    (_, 0) if searching => "Buscando…".into(),
                    (_, 0) => "Sin resultados".into(),
                    (Some(n), _) => format!("{n} de {total}"),
                    (None, _) => format!("{total}"),
                };
                ui.label(text);
                if searching {
                    ui.spinner();
                }
            }
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, narrow: bool) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.sidebar_tab, SidebarTab::Pages, "Páginas");
            ui.selectable_value(&mut self.sidebar_tab, SidebarTab::Outline, "Índice");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("✖").on_hover_text("Ocultar (F4)").clicked() {
                    self.sidebar = false;
                }
            });
        });
        ui.separator();
        let mut navigated = false;
        match self.sidebar_tab {
            SidebarTab::Pages => navigated = viewer.thumbnails(ui),
            SidebarTab::Outline if viewer.doc.outline.is_empty() => {
                ui.weak("Este documento no tiene índice.");
            }
            SidebarTab::Outline => {
                let mut target = None;
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        outline_items(ui, &viewer.doc.outline, 0, &mut target)
                    });
                if let Some(dest) = target {
                    viewer.go_to(dest);
                    navigated = true;
                }
            }
        }
        if navigated && narrow {
            self.sidebar = false;
        }
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.32);
            ui.heading(crate::APP_NAME);
            ui.add_space(8.0);
            ui.label(if IS_MOBILE {
                "Elegí un PDF para empezar a leer."
            } else {
                "Abrí un PDF o arrastralo hasta esta ventana."
            });
            ui.add_space(16.0);
            if self.loading {
                ui.spinner();
            } else if ui
                .add(Button::new("🗁  Abrir PDF").min_size(vec2(160.0, 40.0)))
                .clicked()
            {
                self.pick_file(ui.ctx());
            }
        });
    }

    // --- Diálogos ------------------------------------------------------------------------

    fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(prompt) = &mut self.password {
            let mut submit = None;
            let mut cancel = false;
            let modal = egui::Modal::new(egui::Id::unique("password")).show(ctx, |ui| {
                ui.set_width(300.0);
                ui.heading("PDF protegido");
                ui.label(format!("{} necesita una contraseña.", prompt.source.name));
                if prompt.wrong {
                    ui.colored_label(ui.visuals().error_fg_color, "La contraseña no es correcta.");
                }
                ui.add_space(6.0);
                if !IS_MOBILE {
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut prompt.input)
                            .password(true)
                            .desired_width(f32::INFINITY),
                    );
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        submit = Some(prompt.input.clone());
                    } else {
                        edit.request_focus();
                    }
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Abrir").clicked() {
                        if IS_MOBILE {
                            platform::ask_text(TextPurpose::Password, "Contraseña del PDF", "");
                        } else {
                            submit = Some(prompt.input.clone());
                        }
                    }
                    cancel = ui.button("Cancelar").clicked();
                });
            });
            if let Some(password) = submit {
                self.try_password(ctx, password);
            } else if cancel || modal.should_close() {
                self.password = None;
            }
        }

        if let Some(e) = self.viewer.as_mut().and_then(|v| v.error.take()) {
            self.error = Some(("No se pudo modificar", e));
        }

        if self.leaving.is_some() && self.error.is_none() {
            let (mut save, mut discard, mut cancel) = (false, false, false);
            let modal = egui::Modal::new(egui::Id::unique("leaving")).show(ctx, |ui| {
                ui.set_width(330.0);
                ui.heading("Hay resaltados sin guardar");
                ui.label("¿Querés guardarlos antes de seguir?");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    save = ui.button("Guardar").clicked();
                    discard = ui.button("No guardar").clicked();
                    cancel = ui.button("Cancelar").clicked();
                });
            });
            if save {
                if self.save(ctx, false) {
                    self.leave(ctx);
                }
            } else if discard {
                self.leave(ctx);
            } else if cancel || modal.should_close() {
                self.leaving = None;
            }
        }

        if let Some((title, message)) = &self.error {
            let modal = egui::Modal::new(egui::Id::unique("error")).show(ctx, |ui| {
                ui.set_width(320.0);
                ui.heading(*title);
                ui.label(message);
                ui.add_space(8.0);
                ui.button("Aceptar").clicked()
            });
            if modal.inner || modal.should_close() {
                self.error = None;
            }
        }

        if self.show_about {
            let modal = egui::Modal::new(egui::Id::unique("about")).show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading(format!("{} {}", crate::APP_NAME, env!("CARGO_PKG_VERSION")));
                if let Some(viewer) = &self.viewer {
                    let doc = &viewer.doc;
                    ui.add_space(6.0);
                    egui::Grid::new("info").num_columns(2).show(ui, |ui| {
                        let mut row = |label: &str, value: &str| {
                            ui.weak(label);
                            ui.add(egui::Label::new(value).wrap());
                            ui.end_row();
                        };
                        row("Archivo", &viewer.name);
                        row("Título", doc.title.as_deref().unwrap_or("—"));
                        row("Autor", doc.author.as_deref().unwrap_or("—"));
                        row("Páginas", &doc.page_count().to_string());
                    });
                }
                ui.add_space(8.0);
                ui.button("Cerrar").clicked()
            });
            if modal.inner || modal.should_close() {
                self.show_about = false;
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_events(&ctx);

        if ctx.input(|i| i.viewport().close_requested()) && self.is_modified() && !self.allow_close
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.stop_presenting(&ctx);
            self.leaving = Some(Leave::Close);
        }

        if self.presenting
            && let Some(viewer) = &mut self.viewer
        {
            let exit = viewer.present(ui, self.invert);
            viewer.end_frame(&ctx);
            if exit {
                self.stop_presenting(&ctx);
            }
            return;
        }
        if self.leaving.is_none() && self.error.is_none() {
            self.shortcuts(&ctx);
        }

        // Lugar para la barra de estado y la de navegación de Android.
        let insets = platform::insets();
        let ppp = ctx.pixels_per_point();
        let background = egui::Frame::NONE.fill(ui.visuals().panel_fill);
        for (panel, size) in [
            (egui::Panel::top("inset_top"), insets.top),
            (egui::Panel::bottom("inset_bottom"), insets.bottom),
            (egui::Panel::left("inset_left"), insets.left),
            (egui::Panel::right("inset_right"), insets.right),
        ] {
            if size > 0.0 {
                panel
                    .exact_size(size / ppp)
                    .resizable(false)
                    .show_separator_line(false)
                    .frame(background)
                    .show(ui, |_| {});
            }
        }

        let width = ui.available_width();
        let narrow = width < NARROW;
        let has_doc = self.viewer.is_some();
        let bar = egui::Frame::side_top_panel(ui.style()).inner_margin(6.0);

        egui::Panel::top("toolbar")
            .frame(bar)
            .show(ui, |ui| self.toolbar(ui, narrow));
        if has_doc && self.search_open {
            egui::Panel::top("search")
                .frame(bar)
                .show(ui, |ui| self.search_bar(ui));
        }
        if has_doc && narrow {
            egui::Panel::bottom("bottom_bar").frame(bar).show(ui, |ui| {
                ui.horizontal(|ui| {
                    self.page_controls(ui);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add_space((ui.available_width() - 160.0).max(0.0));
                            self.zoom_controls(ui);
                        });
                    });
                });
            });
        }
        if has_doc && self.sidebar {
            egui::Panel::left("sidebar")
                .default_size(if narrow { width * 0.6 } else { 190.0 })
                .show(ui, |ui| self.sidebar(ui, narrow));
        }

        let options = Options {
            tool: self.tool,
            color: COLORS[self.color].1,
            invert: self.invert,
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(if ui.visuals().dark_mode {
                egui::Color32::from_gray(40)
            } else {
                egui::Color32::from_gray(208)
            }))
            .show(ui, |ui| match &mut self.viewer {
                Some(viewer) => viewer.canvas(ui, options),
                None => self.welcome(ui),
            });
        if let Some(viewer) = &mut self.viewer {
            viewer.end_frame(&ctx);
        }

        self.dialogs(&ctx);

        if let Some((text, until)) = &self.notice {
            let left = until - ctx.input(|i| i.time);
            if left > 0.0 {
                egui::Area::new(egui::Id::unique("aviso"))
                    .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -60.0))
                    .interactable(false)
                    .show(&ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(text));
                    });
                ctx.request_repaint_after_secs(left as f32);
            } else {
                self.notice = None;
            }
        }
    }

    /// Preferencias que se recuerdan entre sesiones.
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let sidebar = if self.sidebar { "si" } else { "no" };
        storage.set_string("miniaturas", sidebar.into());
        storage.set_string("color", self.color.to_string());
        storage.set_string("tema", self.theme.into());
    }
}

/// Escribe el archivo completo aparte y recién entonces reemplaza al anterior: si algo
/// falla a mitad de camino, el original sigue intacto.
fn write_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    // Si es un acceso directo simbólico, se escribe en el archivo al que apunta.
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let temp = path.with_file_name(name);
    let result = (|| {
        let mut file = std::fs::File::create(&temp)?;
        std::io::Write::write_all(&mut file, data)?;
        file.sync_all()?;
        drop(file);
        if let Ok(meta) = std::fs::metadata(&path) {
            std::fs::set_permissions(&temp, meta.permissions())?;
        }
        std::fs::rename(&temp, &path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

fn outline_items(
    ui: &mut egui::Ui,
    items: &[OutlineItem],
    depth: usize,
    target: &mut Option<crate::pdf::Destination>,
) {
    for (i, item) in items.iter().enumerate() {
        let title = if item.title.is_empty() {
            "(sin título)"
        } else {
            &item.title
        };
        let mut entry = |ui: &mut egui::Ui| {
            let button = Button::selectable(false, title).truncate();
            if ui.add(button).on_hover_text(title).clicked() {
                *target = item.dest;
            }
        };
        if item.children.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(ui.spacing().indent);
                entry(ui);
            });
        } else {
            let id = ui.make_persistent_id((depth, i, title));
            egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                id,
                depth == 0 && items.len() < 12,
            )
            .show_header(ui, |ui| entry(ui))
            .body(|ui| outline_items(ui, &item.children, depth + 1, target));
        }
    }
}
