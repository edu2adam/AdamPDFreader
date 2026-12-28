//! Windows, Linux y macOS.

use super::{Insets, PlatformEvent, TextPurpose};
use eframe::egui;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

pub const IS_MOBILE: bool = false;

const APP_ID: &str = "adam-pdf-reader";

/// Punto de entrada de escritorio. Acepta las rutas de los PDF como argumentos.
pub fn run_desktop() -> eframe::Result {
    env_logger::init();
    let initial = std::env::args_os().skip(1).map(PathBuf::from).collect();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(crate::APP_NAME)
        .with_app_id(APP_ID)
        .with_inner_size([1100.0, 800.0])
        .with_min_inner_size([360.0, 320.0])
        .with_drag_and_drop(true);
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    run(
        options,
        Box::new(move |cc| Ok(Box::new(crate::controller::App::new(cc, initial)))),
    )
}

#[cfg(not(target_os = "macos"))]
fn run(options: eframe::NativeOptions, creator: eframe::AppCreator<'_>) -> eframe::Result {
    eframe::run_native(crate::APP_NAME, options, creator)
}

/// En macOS hay que crear el bucle de eventos a mano: entre su creación y el arranque es
/// el único momento en que se puede registrar quién recibe los archivos de Finder.
#[cfg(target_os = "macos")]
fn run(options: eframe::NativeOptions, creator: eframe::AppCreator<'_>) -> eframe::Result {
    let event_loop =
        winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event().build()?;
    super::macos::receive_files();
    let mut app = eframe::create_native(crate::APP_NAME, options, creator, &event_loop);
    Ok(event_loop.run_app(&mut app)?)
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

/// Muestra el diálogo "Abrir" del sistema. Se pueden elegir varios.
pub fn pick_files() -> Vec<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Abrir PDF")
        .add_filter("Documentos PDF", &["pdf", "PDF"])
        .add_filter("Todos los archivos", &["*"])
        .pick_files()
        .unwrap_or_default()
}

/// Pide PDF para agregarlos a otro. Llegan como `PlatformEvent::Insert`.
pub fn pick_insert(ctx: &egui::Context) {
    let files = rfd::FileDialog::new()
        .set_title("Elegir los PDF para agregar")
        .add_filter("Documentos PDF", &["pdf", "PDF"])
        .pick_files()
        .unwrap_or_default();
    let named = files.into_iter().map(|path| {
        let name = path.file_name().unwrap_or_default();
        let name = name.to_string_lossy().into_owned();
        (path, name)
    });
    push_event(ctx, PlatformEvent::Insert(named.collect()));
}

/// Pregunta en qué carpeta guardar.
pub fn pick_folder(current: &Path) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().set_title("Elegir dónde guardar");
    if let Some(dir) = current.parent() {
        dialog = dialog.set_directory(dir);
    }
    dialog.pick_folder()
}

/// Solo existe en Android e iPhone; en escritorio los archivos ya están en su lugar.
pub fn export_folder(_folder: &Path) -> Result<(), String> {
    Err("No disponible en este sistema.".into())
}

/// Pide una imagen. Llega como `PlatformEvent::Image`.
pub fn pick_image(ctx: &egui::Context) {
    let path = rfd::FileDialog::new()
        .set_title("Elegir imagen")
        .add_filter("Imágenes", &["png", "PNG", "jpg", "JPG", "jpeg", "JPEG"])
        .pick_file();
    if let Some(path) = path {
        push_event(ctx, PlatformEvent::Image(path));
    }
}

/// Pide un certificado para firmar. Llega como `PlatformEvent::Certificate`.
pub fn pick_certificate(ctx: &egui::Context) {
    let path = rfd::FileDialog::new()
        .set_title("Elegir el certificado")
        .add_filter("Certificados", &["p12", "P12", "pfx", "PFX"])
        .pick_file();
    if let Some(path) = path {
        let name = path.file_name().unwrap_or_default();
        let name = name.to_string_lossy().into_owned();
        push_event(ctx, PlatformEvent::Certificate(path, name));
    }
}

/// Los modelos que reconocen texto: el que encuentra los renglones y el que los lee.
pub fn ocr_models() -> Result<[Cow<'static, [u8]>; 2], String> {
    Ok([
        Cow::Borrowed(include_bytes!("../../modelos/detectar.onnx")),
        Cow::Borrowed(include_bytes!("../../modelos/reconocer.onnx")),
    ])
}

/// Ruta de un documento reciente.
pub fn reopen(location: &str) -> Option<PathBuf> {
    Some(PathBuf::from(location))
}

/// Carpeta en la que el programa guarda sus datos.
pub fn data_folder() -> Option<PathBuf> {
    eframe::storage_dir(APP_ID)
}

/// Pregunta dónde guardar.
pub fn save_dialog(current: &Path, name: &str) -> Option<PathBuf> {
    let extension = Path::new(name).extension().and_then(|e| e.to_str());
    let (title, kind, extension) = match extension {
        Some("txt") => ("Exportar anotaciones", "Texto", "txt"),
        Some("png") => ("Exportar imagen", "Imagen PNG", "png"),
        Some("jpg") => ("Exportar imagen", "Imagen JPG", "jpg"),
        _ => ("Guardar PDF", "Documentos PDF", "pdf"),
    };
    let mut dialog = rfd::FileDialog::new()
        .set_title(title)
        .add_filter(kind, &[extension])
        .set_file_name(name);
    if let Some(dir) = current.parent() {
        dialog = dialog.set_directory(dir);
    }
    let mut path = dialog.save_file()?;
    if path.extension().is_none() {
        path.set_extension(extension);
    }
    Some(path)
}

/// Solo existe en Android e iPhone; en escritorio se escribe directamente el archivo.
pub fn export_file(_data: &[u8], _name: &str) -> Result<(), String> {
    Err("No disponible en este sistema.".into())
}

pub fn set_immersive(_on: bool) {}

/// En escritorio el botón Volver de algunos teclados no minimiza la ventana.
pub fn send_to_background() {}

pub fn copy_text(ctx: &egui::Context, text: String) {
    ctx.copy_text(text);
}

/// En escritorio los campos de texto son los de egui; no hace falta un diálogo.
pub fn ask_text(_purpose: TextPurpose, _title: &str, _initial: &str) {}

/// Avisos de otros hilos, por ejemplo el de impresión.
static EVENTS: Mutex<Vec<PlatformEvent>> = Mutex::new(Vec::new());

pub(super) fn push_event(ctx: &egui::Context, event: PlatformEvent) {
    EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(event);
    ctx.request_repaint();
}

pub fn drain_events() -> Vec<PlatformEvent> {
    let events = std::mem::take(&mut *EVENTS.lock().unwrap_or_else(PoisonError::into_inner));
    #[cfg(target_os = "macos")]
    let events = super::macos::opened_files()
        .into_iter()
        .chain(events)
        .collect();
    events
}

pub fn insets() -> Insets {
    Insets::default()
}

pub fn register_context(_ctx: &egui::Context) {
    #[cfg(target_os = "macos")]
    super::macos::register_context(_ctx);
}
