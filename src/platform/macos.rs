//! macOS: los PDF que se abren desde Finder (doble clic, «Abrir con» o soltados sobre el
//! icono del Dock) no llegan como argumento, sino como un aviso a la aplicación.

use super::PlatformEvent;
use eframe::egui;
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSArray, NSURL};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

struct Shared {
    /// Archivos que todavía no se abrieron. El primero suele llegar antes que la ventana.
    files: Vec<PathBuf>,
    ctx: Option<egui::Context>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    files: Vec::new(),
    ctx: None,
});

fn with_shared<T>(f: impl FnOnce(&mut Shared) -> T) -> T {
    f(&mut SHARED.lock().unwrap_or_else(PoisonError::into_inner))
}

/// `application:openURLs:`, lo que llama macOS para abrir archivos.
extern "C-unwind" fn open_urls(
    _delegate: &AnyObject,
    _selector: Sel,
    _app: &AnyObject,
    urls: &NSArray<NSURL>,
) {
    let files = urls
        .iter()
        .filter(|url| url.isFileURL())
        .filter_map(|url| url.path())
        .map(|path| PathBuf::from(path.to_string()));
    let ctx = with_shared(|s| {
        s.files.extend(files);
        s.ctx.clone()
    });
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}

/// Prepara a la aplicación para recibir archivos. Hay que llamarla después de crear el
/// bucle de eventos y antes de arrancarlo.
///
/// El "delegate" de la aplicación es de winit, que lo necesita para funcionar: no se lo
/// puede reemplazar. En cambio, se le agrega el método que le falta. Si algo no es como se
/// espera no se toca nada: el programa anda igual, sin abrir desde Finder.
pub fn receive_files() {
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(main_thread);
    let Some(delegate) = app.delegate() else {
        log::warn!("La aplicación no tiene delegate: no se podrá abrir desde Finder");
        return;
    };
    let object: &AnyObject = delegate.as_ref();
    let class = std::ptr::from_ref(object.class()).cast_mut();
    let function: extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &NSArray<NSURL>) = open_urls;
    // SAFETY: la clase está registrada y vive siempre. La función tiene la forma que
    // describe "v@:@@": no devuelve nada y recibe el objeto, el selector, la aplicación y
    // la lista. Si el método ya existe, no lo cambia y devuelve falso.
    let added = unsafe {
        objc2::ffi::class_addMethod(
            class,
            sel!(application:openURLs:),
            std::mem::transmute::<
                extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &NSArray<NSURL>),
                Imp,
            >(function),
            c"v@:@@".as_ptr(),
        )
    };
    if !added.as_bool() {
        log::warn!("No se pudo preparar la apertura desde Finder");
        return;
    }
    // Al asignarlo, AppKit anota qué métodos tiene: hay que asignarlo de nuevo.
    app.setDelegate(None);
    app.setDelegate(Some(&delegate));
}

/// Los archivos que haya que abrir.
pub fn opened_files() -> Vec<PlatformEvent> {
    let files = with_shared(|s| std::mem::take(&mut s.files));
    let event = |path: PathBuf| PlatformEvent::OpenFile {
        name: (path.file_name().unwrap_or_default())
            .to_string_lossy()
            .into_owned(),
        location: crate::model::file::location(&path),
        path,
    };
    files.into_iter().map(event).collect()
}

pub fn register_context(ctx: &egui::Context) {
    with_shared(|s| s.ctx = Some(ctx.clone()));
}
