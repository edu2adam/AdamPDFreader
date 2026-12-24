//! macOS: los PDF que se abren desde Finder (doble clic, «Abrir con» o soltados sobre el
//! icono del Dock) no llegan como argumento, sino como un aviso a la aplicación.

use super::PlatformEvent;
use eframe::egui;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSApplicationDelegate};
use objc2_foundation::{NSArray, NSObject, NSObjectProtocol, NSURL};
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

define_class!(
    // SAFETY: NSObject no pone condiciones para heredar de él, y la clase no define `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AdamPDFreaderDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _app: &NSApplication, urls: &NSArray<NSURL>) {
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
    }
);

/// Registra quién recibe los archivos. Hay que llamarla después de crear el bucle de
/// eventos y antes de arrancarlo.
pub fn receive_files() {
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let delegate = Delegate::alloc(main_thread).set_ivars(());
    // SAFETY: es el `init` de NSObject, que devuelve el objeto recién creado.
    let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
    let app = NSApplication::sharedApplication(main_thread);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // La aplicación no la retiene: tiene que existir hasta el final.
    std::mem::forget(delegate);
}

/// El archivo que haya que abrir. Se muestra uno por vez: si llegan varios, el último.
pub fn opened_files() -> Option<PlatformEvent> {
    let path = with_shared(|s| std::mem::take(&mut s.files)).pop()?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    Some(PlatformEvent::OpenFile {
        name: name.into_owned(),
        path,
    })
}

pub fn register_context(ctx: &egui::Context) {
    with_shared(|s| s.ctx = Some(ctx.clone()));
}
