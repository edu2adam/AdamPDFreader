//! Windows, Linux y macOS.

use super::{Insets, PlatformEvent, TextPurpose};
use eframe::egui;
use std::path::{Path, PathBuf};

pub const IS_MOBILE: bool = false;

/// Punto de entrada de escritorio. Acepta la ruta de un PDF como primer argumento.
pub fn run_desktop() -> eframe::Result {
    env_logger::init();
    let initial = std::env::args_os().nth(1).map(PathBuf::from);

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(crate::APP_NAME)
        .with_app_id("adam-pdf-reader")
        .with_inner_size([1100.0, 800.0])
        .with_min_inner_size([360.0, 320.0])
        .with_drag_and_drop(true);
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }

    eframe::run_native(
        crate::APP_NAME,
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |cc| Ok(Box::new(crate::app::App::new(cc, initial)))),
    )
}

fn load_icon() -> Option<egui::IconData> {
    let image = image::load_from_memory(include_bytes!("../../assets/icono.png"))
        .ok()?
        .into_rgba8();
    let (width, height) = image.dimensions();
    Some(egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    })
}

/// Muestra el diálogo "Abrir" del sistema.
pub fn pick_file() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Abrir PDF")
        .add_filter("Documentos PDF", &["pdf", "PDF"])
        .add_filter("Todos los archivos", &["*"])
        .pick_file()
}

/// Pregunta dónde guardar.
pub fn save_dialog(current: &Path, name: &str) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new()
        .set_title("Guardar PDF")
        .add_filter("Documentos PDF", &["pdf"])
        .set_file_name(name);
    if let Some(dir) = current.parent() {
        dialog = dialog.set_directory(dir);
    }
    let mut path = dialog.save_file()?;
    if path.extension().is_none() {
        path.set_extension("pdf");
    }
    Some(path)
}

/// Solo existe en Android; en escritorio se escribe directamente el archivo.
pub fn export_file(_data: &[u8], _name: &str) -> Result<(), String> {
    Err("No disponible en este sistema.".into())
}

pub fn set_immersive(_on: bool) {}

pub fn copy_text(ctx: &egui::Context, text: String) {
    ctx.copy_text(text);
}

/// En escritorio los campos de texto son los de egui; no hace falta un diálogo.
pub fn ask_text(_purpose: TextPurpose, _title: &str, _initial: &str) {}

pub fn drain_events() -> Vec<PlatformEvent> {
    Vec::new()
}

pub fn insets() -> Insets {
    Insets::default()
}

pub fn register_context(_ctx: &egui::Context) {}
