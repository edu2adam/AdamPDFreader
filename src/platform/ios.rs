//! iPhone y iPad. Lo mismo que en Android hace `MainActivity.java`, acá se hace llamando
//! directamente a UIKit: elegir y guardar archivos, pedir textos, imprimir y leer en voz alta.
//!
//! UIKit solo se puede usar desde el hilo principal, y mostrar una ventana del sistema en
//! medio de un cuadro confundiría a winit: por eso todo pasa por [`on_main`].

use super::{Insets, PlatformEvent, TextPurpose};
use crate::model::pdf::Document;
use crate::model::print::{Settings, printable};
use crate::model::speech::Voice;
use block2::RcBlock;
use dispatch2::DispatchQueue;
use eframe::egui;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_avf_audio::{
    AVAudioSession, AVAudioSessionCategoryPlayback, AVSpeechBoundary, AVSpeechSynthesisVoice,
    AVSpeechSynthesizer, AVSpeechSynthesizerDelegate, AVSpeechUtterance,
    AVSpeechUtteranceDefaultSpeechRate, AVSpeechUtteranceMaximumSpeechRate,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSError, NSFileCoordinator, NSFileCoordinatorReadingOptions,
    NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol, NSString, NSURL,
    NSURLBookmarkCreationOptions, NSURLBookmarkResolutionOptions,
};
use objc2_ui_kit::{
    UIAlertAction, UIAlertActionStyle, UIAlertController, UIAlertControllerStyle, UIApplication,
    UIApplicationDelegate, UIApplicationDidFinishLaunchingNotification, UIBarButtonItem,
    UIBarButtonSystemItem, UIColor, UIDocumentPickerDelegate, UIDocumentPickerViewController,
    UIFont, UIImage, UIImagePickerController, UIImagePickerControllerDelegate,
    UIImagePickerControllerInfoKey, UIImagePickerControllerOriginalImage, UIKeyboardType,
    UINavigationController, UINavigationControllerDelegate, UIPasteboard, UIPrintInfo,
    UIPrintInfoOutputType, UIPrintInteractionController, UITextField, UITextInputTraits,
    UITextView, UIUserInterfaceIdiom, UIViewController, UIWindowScene,
};
use objc2_uniform_type_identifiers::{UTType, UTTypeData, UTTypePDF};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

pub const IS_MOBILE: bool = true;

// --- Avisos ------------------------------------------------------------------------------

/// Avisos a la espera de que la interfaz los procese. Pueden llegar antes de que exista.
struct Shared {
    events: Vec<PlatformEvent>,
    ctx: Option<egui::Context>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    events: Vec::new(),
    ctx: None,
});

fn with_shared<T>(f: impl FnOnce(&mut Shared) -> T) -> T {
    f(&mut SHARED.lock().unwrap_or_else(PoisonError::into_inner))
}

fn push_event(event: PlatformEvent) {
    let ctx = with_shared(|s| {
        s.events.push(event);
        s.ctx.clone()
    });
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}

pub fn drain_events() -> Vec<PlatformEvent> {
    with_shared(|s| std::mem::take(&mut s.events))
}

pub fn register_context(ctx: &egui::Context) {
    with_shared(|s| s.ctx = Some(ctx.clone()));
}

/// Los márgenes de la pantalla (la muesca, la barra de abajo) ya los descuenta egui.
pub fn insets() -> Insets {
    Insets::default()
}

/// Hace algo en el hilo principal, cuando termine lo que se está dibujando.
fn on_main(f: impl FnOnce(MainThreadMarker, &Helper) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        if let Some(main) = MainThreadMarker::new() {
            HELPER.with(|helper| f(main, helper.get_or_init(|| Helper::new(main))));
        }
    });
}

// --- Arranque ----------------------------------------------------------------------------

/// Punto de entrada. Acepta rutas de PDF como argumentos, que en un iPhone no existen: sirve
/// para probarlo en el simulador.
pub fn run_ios() -> eframe::Result {
    let initial = std::env::args_os().skip(1).map(PathBuf::from).collect();
    // Lo que haya quedado de la vez anterior.
    let _ = std::fs::remove_dir_all(temporary());
    receive_files();
    eframe::run_native(
        crate::APP_NAME,
        eframe::NativeOptions::default(),
        Box::new(move |cc| Ok(Box::new(crate::controller::App::new(cc, initial)))),
    )
}

/// Los PDF que se abren desde otras aplicaciones le llegan al «delegate» de la aplicación.
/// winit no pone ninguno: se agrega apenas la aplicación existe, antes de que iOS avise.
fn receive_files() {
    let block = RcBlock::new(|_: NonNull<NSNotification>| {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        HELPER.with(|helper| {
            let helper = helper.get_or_init(|| Helper::new(main));
            let app = UIApplication::sharedApplication(main);
            // SAFETY: la aplicación no se queda con él, pero `Helper` no se libera nunca.
            unsafe { app.setDelegate(Some(ProtocolObject::from_ref(&**helper))) };
        });
    });
    // SAFETY: es un aviso que existe siempre, y se lo recibe en el hilo que lo manda, que es
    // el principal.
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(UIApplicationDidFinishLaunchingNotification),
            None,
            None,
            &block,
        )
    };
    // Tiene que durar lo mismo que el programa.
    std::mem::forget(observer);
}

// --- Quien recibe las respuestas de iOS --------------------------------------------------

/// Para qué se abrió el selector de archivos.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Picking {
    Open,
    Insert,
    Certificate,
    /// Guardar archivos que hizo el programa.
    Export,
}

/// Texto que se está pidiendo.
enum Asked {
    Line(Retained<UITextField>),
    /// Varios renglones: tiene su propia pantalla.
    Page(Retained<UITextView>, Retained<UIViewController>),
}

impl Asked {
    fn text(&self) -> String {
        match self {
            Self::Line(field) => field.text().map(|t| t.to_string()).unwrap_or_default(),
            Self::Page(view, _) => view.text().to_string(),
        }
    }
}

struct State {
    picking: Cell<Picking>,
    asked: RefCell<Option<(TextPurpose, Asked)>>,
    /// Quien habla, y quien recibe sus avisos.
    voice: OnceCell<(Retained<AVSpeechSynthesizer>, Retained<Listener>)>,
    /// La frase que se está diciendo. Hay que conservarla para que [`SPOKEN`] sirva.
    spoken: RefCell<Option<Retained<AVSpeechUtterance>>>,
}

/// La frase que se está diciendo: su número y el objeto, que se reconoce por su dirección.
static SPOKEN: Mutex<Option<(u32, usize)>> = Mutex::new(None);

fn set_spoken(value: Option<(u32, usize)>) {
    *SPOKEN.lock().unwrap_or_else(PoisonError::into_inner) = value;
}

define_class!(
    // SAFETY: NSObject no pide nada a las clases que lo heredan, y `Listener` no tiene `Drop`.
    #[unsafe(super(NSObject))]
    struct Listener;

    unsafe impl NSObjectProtocol for Listener {}

    unsafe impl AVSpeechSynthesizerDelegate for Listener {
        #[unsafe(method(speechSynthesizer:didFinishSpeechUtterance:))]
        fn finished(&self, _synthesizer: &AVSpeechSynthesizer, utterance: &AVSpeechUtterance) {
            let address = std::ptr::from_ref(utterance) as usize;
            // Puede ser el aviso atrasado de una frase que ya se cambió por otra.
            let current = *SPOKEN.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((token, _)) = current.filter(|(_, a)| *a == address) {
                push_event(PlatformEvent::Spoken(token));
            }
        }
    }
);

define_class!(
    // SAFETY: NSObject no pide nada a las clases que lo heredan, y `Helper` no tiene `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = State]
    struct Helper;

    unsafe impl NSObjectProtocol for Helper {}

    unsafe impl UIApplicationDelegate for Helper {
        #[unsafe(method(application:openURL:options:))]
        fn open_url(
            &self,
            _app: &UIApplication,
            url: &NSURL,
            _options: &NSDictionary<NSString, AnyObject>,
        ) -> bool {
            let is_file = url.isFileURL();
            if is_file {
                open(url.into());
            }
            is_file
        }
    }

    unsafe impl UIDocumentPickerDelegate for Helper {
        #[unsafe(method(documentPicker:didPickDocumentsAtURLs:))]
        fn picked(&self, _picker: &UIDocumentPickerViewController, urls: &NSArray<NSURL>) {
            let urls: Vec<Retained<NSURL>> = urls.iter().collect();
            match self.ivars().picking.get() {
                Picking::Open => urls.into_iter().for_each(open),
                Picking::Insert => insert(urls),
                Picking::Certificate => urls.into_iter().take(1).for_each(certificate),
                Picking::Export => push_event(PlatformEvent::Saved),
            }
        }
    }

    unsafe impl UINavigationControllerDelegate for Helper {}

    unsafe impl UIImagePickerControllerDelegate for Helper {
        #[unsafe(method(imagePickerController:didFinishPickingMediaWithInfo:))]
        fn picked_image(
            &self,
            picker: &UIImagePickerController,
            info: &NSDictionary<UIImagePickerControllerInfoKey, AnyObject>,
        ) {
            picker.dismissViewControllerAnimated_completion(true, None);
            // SAFETY: es una constante de UIKit.
            let key = unsafe { UIImagePickerControllerOriginalImage };
            let image = info.objectForKey(key).and_then(|i| i.downcast::<UIImage>().ok());
            // Las fotos del iPhone suelen ser HEIC: se la pide en un formato común.
            let data = image.and_then(|i| i.jpeg_representation(0.95));
            let result = data
                .ok_or_else(|| "iOS no la entregó.".to_owned())
                .and_then(|data| {
                    let path = new_folder()?.join("imagen.jpg");
                    std::fs::write(&path, data.to_vec()).map_err(|e| e.to_string())?;
                    Ok(path)
                });
            push_event(match result {
                Ok(path) => PlatformEvent::Image(path),
                Err(e) => PlatformEvent::Error(format!("No se pudo leer la imagen: {e}")),
            });
        }
    }

    impl Helper {
        #[unsafe(method(acceptText))]
        fn accept_text(&self) {
            self.close_text(true);
        }

        #[unsafe(method(cancelText))]
        fn cancel_text(&self) {
            self.close_text(false);
        }
    }
);

thread_local! {
    /// Solo existe en el hilo principal.
    static HELPER: OnceCell<Retained<Helper>> = const { OnceCell::new() };
}

impl Helper {
    fn new(main: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(State {
            picking: Cell::new(Picking::Open),
            asked: RefCell::new(None),
            voice: OnceCell::new(),
            spoken: RefCell::new(None),
        });
        // SAFETY: es el constructor de NSObject.
        unsafe { msg_send![super(this), init] }
    }

    fn close_text(&self, accept: bool) {
        let Some((purpose, asked)) = self.ivars().asked.take() else {
            return;
        };
        if let Asked::Page(_, screen) = &asked {
            screen.dismissViewControllerAnimated_completion(true, None);
        }
        if accept {
            let value = asked.text();
            push_event(PlatformEvent::Text { purpose, value });
        }
    }

    fn voice(&self) -> &AVSpeechSynthesizer {
        let (voice, _) = self.ivars().voice.get_or_init(|| {
            // SAFETY: el sintetizador no se queda con quien recibe los avisos: se los guarda
            // juntos. `init` es el constructor de NSObject.
            unsafe {
                let listener: Retained<Listener> = msg_send![Listener::alloc(), init];
                let voice = AVSpeechSynthesizer::new();
                voice.setDelegate(Some(ProtocolObject::from_ref(&*listener)));
                (voice, listener)
            }
        });
        voice
    }

    /// Muestra una pantalla encima de lo que haya.
    fn show(&self, main: MainThreadMarker, screen: &UIViewController) {
        if let Some(top) = top_screen(main) {
            top.presentViewController_animated_completion(screen, true, None);
        }
    }

    fn pick(&self, main: MainThreadMarker, picking: Picking) {
        self.ivars().picking.set(picking);
        // SAFETY: son constantes del sistema. Los certificados no tienen un tipo propio en
        // todas las aplicaciones: se deja elegir cualquier archivo.
        let kind = unsafe {
            if picking == Picking::Certificate {
                UTTypeData
            } else {
                UTTypePDF
            }
        };
        let picker = UIDocumentPickerViewController::initForOpeningContentTypes(
            UIDocumentPickerViewController::alloc(main),
            &NSArray::<UTType>::from_slice(&[kind]),
        );
        picker.setAllowsMultipleSelection(matches!(picking, Picking::Open | Picking::Insert));
        picker.setDelegate(Some(ProtocolObject::from_ref(self)));
        self.show(main, &picker);
    }

    fn export(&self, main: MainThreadMarker, files: &[PathBuf]) {
        self.ivars().picking.set(Picking::Export);
        let urls: Vec<Retained<NSURL>> = files.iter().map(|f| file_url(f)).collect();
        let picker = UIDocumentPickerViewController::initForExportingURLs_asCopy(
            UIDocumentPickerViewController::alloc(main),
            &NSArray::from_retained_slice(&urls),
            true,
        );
        picker.setDelegate(Some(ProtocolObject::from_ref(self)));
        self.show(main, &picker);
    }
}

/// La pantalla que está adelante de todo.
fn top_screen(main: MainThreadMarker) -> Option<Retained<UIViewController>> {
    let scenes = UIApplication::sharedApplication(main).connectedScenes();
    let mut screen = scenes
        .iter()
        .filter_map(|scene| scene.downcast::<UIWindowScene>().ok())
        .find_map(|scene| {
            let window = scene.keyWindow().or_else(|| scene.windows().firstObject());
            window?.rootViewController()
        })?;
    while let Some(next) = screen.presentedViewController() {
        if next.isBeingDismissed() {
            break;
        }
        screen = next;
    }
    Some(screen)
}

// --- Archivos ----------------------------------------------------------------------------

/// Carpeta para lo que se usa y se borra.
fn temporary() -> PathBuf {
    std::env::temp_dir().join("adam-pdf-reader")
}

/// Una carpeta vacía dentro de [`temporary`]: así cada archivo conserva su nombre.
fn new_folder() -> Result<PathBuf, String> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let folder = temporary().join(NEXT.fetch_add(1, Ordering::Relaxed).to_string());
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    Ok(folder)
}

fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

fn path_of(url: &NSURL) -> Option<PathBuf> {
    url.path().map(|p| PathBuf::from(p.to_string()))
}

fn name_of(url: &NSURL) -> String {
    url.lastPathComponent()
        .map_or_else(|| "documento.pdf".into(), |n| n.to_string())
}

/// Copia un archivo elegido por el usuario. Puede estar en iCloud y no haberse descargado:
/// iOS lo hace durante la lectura, así que esto puede tardar.
fn copy(url: &NSURL) -> Result<PathBuf, String> {
    // Permiso para leer algo que está fuera de la aplicación. No siempre hace falta.
    // SAFETY: cada pedido aceptado se devuelve abajo.
    let allowed = unsafe { url.startAccessingSecurityScopedResource() };
    let target = new_folder().map(|f| f.join("documento"));
    let result = RefCell::new(None);
    let mut error: Option<Retained<NSError>> = None;
    if let Ok(target) = &target {
        let read = RcBlock::new(|actual: NonNull<NSURL>| {
            // SAFETY: iOS entrega una dirección válida mientras dura la llamada.
            let path = path_of(unsafe { actual.as_ref() });
            let copied = path
                .ok_or_else(|| "no tiene una ruta.".to_owned())
                .and_then(|p| std::fs::copy(p, target).map_err(|e| e.to_string()));
            *result.borrow_mut() = Some(copied);
        });
        NSFileCoordinator::new().coordinateReadingItemAtURL_options_error_byAccessor(
            url,
            NSFileCoordinatorReadingOptions::empty(),
            Some(&mut error),
            &read,
        );
    }
    if allowed {
        // SAFETY: corresponde al pedido de arriba.
        unsafe { url.stopAccessingSecurityScopedResource() };
    }
    let target = target?;
    match result.into_inner() {
        Some(Ok(_)) => Ok(target),
        Some(Err(e)) => Err(e),
        None => Err(error.map_or_else(
            || "iOS no lo entregó.".into(),
            |e| e.localizedDescription().to_string(),
        )),
    }
}

/// Dónde se guarda el permiso para volver a abrir un archivo otro día.
fn permission_file(location: &str) -> Option<PathBuf> {
    let name = Sha256::digest(location.as_bytes());
    let name: String = name.iter().take(16).map(|b| format!("{b:02x}")).collect();
    Some(data_folder()?.join("permisos").join(name))
}

/// Guarda ese permiso. Devuelve con qué pedirlo, o vacío si no se puede: es lo que pasa con
/// los archivos que otra aplicación mandó como copia.
fn keep_access(url: &NSURL) -> String {
    let Some(path) = path_of(url) else {
        return String::new();
    };
    if path.components().any(|c| c.as_os_str() == "Inbox") {
        return String::new();
    }
    let location = path.to_string_lossy().into_owned();
    // SAFETY: cada pedido aceptado se devuelve abajo.
    let allowed = unsafe { url.startAccessingSecurityScopedResource() };
    let data = url.bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
        NSURLBookmarkCreationOptions::empty(),
        None,
        None,
    );
    if allowed {
        // SAFETY: corresponde al pedido de arriba.
        unsafe { url.stopAccessingSecurityScopedResource() };
    }
    let saved = data
        .ok()
        .zip(permission_file(&location))
        .map(|(data, file)| {
            if let Some(folder) = file.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::write(file, data.to_vec())
        });
    match saved {
        Some(Ok(())) => location,
        _ => String::new(),
    }
}

fn open(url: Retained<NSURL>) {
    std::thread::spawn(move || {
        let name = name_of(&url);
        match copy(&url) {
            Ok(path) => {
                let location = keep_access(&url);
                discard_inbox(&url);
                push_event(PlatformEvent::OpenFile {
                    path,
                    name,
                    location,
                });
            }
            Err(e) => push_event(PlatformEvent::Error(format!(
                "No se pudo leer «{name}»: {e}"
            ))),
        }
    });
}

/// Lo que mandan otras aplicaciones queda en una carpeta propia que nadie vacía.
fn discard_inbox(url: &NSURL) {
    if let Some(path) = path_of(url)
        && let Some(home) = std::env::home_dir()
        && path.components().any(|c| c.as_os_str() == "Inbox")
        && (path.starts_with(&home)
            || path
                .starts_with(Path::new("/private").join(home.strip_prefix("/").unwrap_or(&home))))
    {
        let _ = std::fs::remove_file(path);
    }
}

fn insert(urls: Vec<Retained<NSURL>>) {
    std::thread::spawn(move || {
        let mut files = Vec::new();
        for url in urls {
            let name = name_of(&url);
            match copy(&url) {
                Ok(path) => files.push((path, name)),
                Err(e) => {
                    push_event(PlatformEvent::Error(format!(
                        "No se pudo leer «{name}»: {e}"
                    )));
                    return;
                }
            }
        }
        push_event(PlatformEvent::Insert(files));
    });
}

fn certificate(url: Retained<NSURL>) {
    std::thread::spawn(move || {
        push_event(match copy(&url) {
            Ok(path) => PlatformEvent::Certificate(path, name_of(&url)),
            Err(e) => PlatformEvent::Error(format!("No se pudo leer el certificado: {e}")),
        });
    });
}

/// Abre el selector de iOS. La respuesta llega después, como `PlatformEvent::OpenFile`.
pub fn pick_files() -> Vec<PathBuf> {
    on_main(|main, helper| helper.pick(main, Picking::Open));
    Vec::new()
}

/// Pide PDF para agregarlos a otro. Llegan como `PlatformEvent::Insert`.
pub fn pick_insert(_ctx: &egui::Context) {
    on_main(|main, helper| helper.pick(main, Picking::Insert));
}

/// Pide un certificado para firmar. Llega como `PlatformEvent::Certificate`.
pub fn pick_certificate(_ctx: &egui::Context) {
    on_main(|main, helper| helper.pick(main, Picking::Certificate));
}

/// Pide una foto. Llega como `PlatformEvent::Image`. No necesita permiso para ver las
/// demás: el selector es de iOS, y solo entrega la elegida.
pub fn pick_image(_ctx: &egui::Context) {
    on_main(|main, helper| {
        let picker = UIImagePickerController::new(main);
        // SAFETY: `Helper` cumple con los dos protocolos que pide, y no se libera nunca.
        unsafe {
            let delegate: &AnyObject = helper;
            let () = msg_send![&picker, setDelegate: delegate];
        }
        helper.show(main, &picker);
    });
}

/// Vuelve a abrir un documento reciente. Llega después, como `PlatformEvent::OpenFile`.
pub fn reopen(location: &str) -> Option<PathBuf> {
    let read = || {
        let data = std::fs::read(permission_file(location)?).ok()?;
        let mut stale = Bool::NO;
        // SAFETY: `stale` es válido durante la llamada.
        unsafe {
            NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(
                &NSData::with_bytes(&data),
                NSURLBookmarkResolutionOptions::empty(),
                None,
                &raw mut stale,
            )
        }
        .ok()
    };
    match read() {
        Some(url) => open(url),
        None => push_event(PlatformEvent::Error(
            "El archivo ya no está donde estaba, o iOS no permite volver a abrirlo.".into(),
        )),
    }
    None
}

/// Carpeta privada en la que la aplicación guarda sus datos.
pub fn data_folder() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join("Library/Application Support/adam-pdf-reader"))
}

/// En iOS el lugar se elige con [`export_folder`].
pub fn pick_folder(_current: &Path) -> Option<PathBuf> {
    None
}

/// En iOS el lugar se elige con [`export_file`].
pub fn save_dialog(_current: &Path, _name: &str) -> Option<PathBuf> {
    None
}

/// Pregunta dónde guardar una copia. Al terminar llega `PlatformEvent::Saved`; si se
/// cancela, no llega nada.
pub fn export_file(data: &[u8], name: &str) -> Result<(), String> {
    let failed = |e: String| format!("No se pudo preparar la copia: {e}");
    // Es el nombre que propone iOS.
    let path = new_folder().map_err(failed)?.join(name.replace('/', "-"));
    std::fs::write(&path, data).map_err(|e| failed(e.to_string()))?;
    on_main(move |main, helper| helper.export(main, &[path]));
    Ok(())
}

/// Pregunta dónde guardar todos los archivos de una carpeta de la aplicación.
pub fn export_folder(folder: &Path) -> Result<(), String> {
    let entries = std::fs::read_dir(folder).map_err(|e| e.to_string())?;
    let mut files: Vec<PathBuf> = entries.filter_map(|e| Some(e.ok()?.path())).collect();
    files.retain(|f| f.is_file());
    files.sort();
    on_main(move |main, helper| helper.export(main, &files));
    Ok(())
}

/// Los modelos que reconocen texto: el que encuentra los renglones y el que los lee.
pub fn ocr_models() -> Result<[Cow<'static, [u8]>; 2], String> {
    Ok([
        Cow::Borrowed(include_bytes!("../../modelos/detectar.onnx")),
        Cow::Borrowed(include_bytes!("../../modelos/reconocer.onnx")),
    ])
}

// --- Textos ------------------------------------------------------------------------------

pub fn copy_text(_ctx: &egui::Context, text: String) {
    on_main(move |_, _| {
        // SAFETY: es un texto común.
        unsafe { UIPasteboard::generalPasteboard().setString(Some(&NSString::from_str(&text))) };
    });
}

/// Pide un texto con un diálogo de iOS: así funcionan bien el teclado, los acentos, el
/// dictado y el autocorrector, que los campos de egui no tienen.
pub fn ask_text(purpose: TextPurpose, title: &str, initial: &str) {
    let (title, initial) = (title.to_owned(), initial.to_owned());
    on_main(move |main, helper| {
        let (title, initial) = (NSString::from_str(&title), NSString::from_str(&initial));
        // Si quedaba otro pedido, este lo reemplaza.
        helper.ivars().asked.take();
        if matches!(purpose, TextPurpose::Note | TextPurpose::LongField) {
            ask_page(main, helper, purpose, &title, &initial);
        } else {
            ask_line(main, helper, purpose, &title, &initial);
        }
    });
}

fn ask_line(
    main: MainThreadMarker,
    helper: &Helper,
    purpose: TextPurpose,
    title: &NSString,
    initial: &NSString,
) {
    let alert = UIAlertController::alertControllerWithTitle_message_preferredStyle(
        Some(title),
        None,
        UIAlertControllerStyle::Alert,
        main,
    );
    let field: RefCell<Option<Retained<UITextField>>> = RefCell::new(None);
    let field = std::rc::Rc::new(field);
    let created = field.clone();
    alert.addTextFieldWithConfigurationHandler(Some(&RcBlock::new(
        move |new: NonNull<UITextField>| {
            // SAFETY: iOS entrega un campo válido, recién creado.
            created.replace(unsafe { Retained::retain(new.as_ptr()) });
        },
    )));
    let Some(field) = field.take() else { return };
    field.setText(Some(initial));
    let secret = matches!(
        purpose,
        TextPurpose::Password
            | TextPurpose::NewPassword
            | TextPurpose::RepeatPassword
            | TextPurpose::OwnerPassword
            | TextPurpose::CertificatePassword
    );
    field.setSecureTextEntry(secret);
    match purpose {
        TextPurpose::Page => field.setKeyboardType(UIKeyboardType::NumberPad),
        TextPurpose::Pages => field.setKeyboardType(UIKeyboardType::NumbersAndPunctuation),
        _ => {}
    }
    helper
        .ivars()
        .asked
        .replace(Some((purpose, Asked::Line(field))));

    for (label, style, accept) in [
        ("Cancelar", UIAlertActionStyle::Cancel, false),
        ("Aceptar", UIAlertActionStyle::Default, true),
    ] {
        let action = UIAlertAction::actionWithTitle_style_handler(
            Some(&NSString::from_str(label)),
            style,
            Some(&RcBlock::new(move |_: NonNull<UIAlertAction>| {
                on_main(move |_, helper| helper.close_text(accept));
            })),
            main,
        );
        alert.addAction(&action);
        if accept {
            // La que elige la tecla Intro.
            alert.setPreferredAction(Some(&action));
        }
    }
    helper.show(main, &alert);
}

/// Textos de varios renglones, en una pantalla con «Cancelar» y «OK» arriba.
fn ask_page(
    main: MainThreadMarker,
    helper: &Helper,
    purpose: TextPurpose,
    title: &NSString,
    initial: &NSString,
) {
    let view = UITextView::new(main);
    view.setText(Some(initial));
    view.setFont(Some(&UIFont::systemFontOfSize(17.0)));
    view.setBackgroundColor(Some(&UIColor::systemBackgroundColor()));
    view.setAlwaysBounceVertical(true);
    let screen = UIViewController::new(main);
    screen.setTitle(Some(title));
    screen.setView(Some(&view));
    let target: &AnyObject = helper;
    let button = |item, action| {
        // SAFETY: `Helper` tiene esos métodos, que no reciben nada, y no se libera nunca.
        unsafe {
            UIBarButtonItem::initWithBarButtonSystemItem_target_action(
                UIBarButtonItem::alloc(main),
                item,
                Some(target),
                Some(action),
            )
        }
    };
    let bar = screen.navigationItem();
    bar.setLeftBarButtonItem(Some(&button(
        UIBarButtonSystemItem::Cancel,
        sel!(cancelText),
    )));
    bar.setRightBarButtonItem(Some(&button(UIBarButtonSystemItem::Done, sel!(acceptText))));
    let whole = UINavigationController::initWithRootViewController(
        UINavigationController::alloc(main),
        &screen,
    );
    // Que no se pierda lo escrito al arrastrarla hacia abajo sin querer.
    whole.setModalInPresentation(true);
    helper.show(main, &whole);
    view.becomeFirstResponder();
    let asked = Asked::Page(view, Retained::into_super(whole));
    helper.ivars().asked.replace(Some((purpose, asked)));
}

// --- Imprimir ----------------------------------------------------------------------------

/// El diálogo lo pone iOS.
pub const OWN_PRINT_DIALOG: bool = false;

pub fn find_printers(_ctx: &egui::Context) {}

/// Le entrega el documento a AirPrint, que muestra su diálogo.
pub fn print(_ctx: &egui::Context, doc: Arc<Document>, name: String, _: Option<Settings>) {
    // En otro hilo: si está protegido hay que dibujar todas las páginas.
    crate::model::pdf::render::spawn("imprimir", move || {
        let data = printable(&doc).to_vec();
        on_main(move |main, _| {
            let printer = UIPrintInteractionController::sharedPrintController(main);
            let info = UIPrintInfo::printInfo(main);
            info.setJobName(&NSString::from_str(&name));
            info.setOutputType(UIPrintInfoOutputType::General);
            printer.setPrintInfo(Some(&info));
            // SAFETY: AirPrint acepta los bytes de un PDF. No hace falta saber cómo termina:
            // los errores los muestra iOS.
            unsafe {
                let data = NSData::with_bytes(&data);
                printer.setPrintingItem(Some(&data));
                let nothing = std::ptr::null_mut();
                let device = objc2_ui_kit::UIDevice::currentDevice(main);
                let view = top_screen(main).and_then(|s| s.view());
                match view {
                    // En el iPad sale de un punto de la pantalla.
                    Some(view) if device.userInterfaceIdiom() == UIUserInterfaceIdiom::Pad => {
                        let size = view.bounds().size;
                        let from = CGRect::new(
                            CGPoint::new(size.width / 2.0, size.height / 2.0),
                            CGSize::new(1.0, 1.0),
                        );
                        printer.presentFromRect_inView_animated_completionHandler(
                            from, &view, true, nothing,
                        );
                    }
                    _ => {
                        printer.presentAnimated_completionHandler(true, nothing);
                    }
                }
            }
        });
    });
}

// --- Voz ---------------------------------------------------------------------------------

/// Qué hacer si no se encontró ninguna voz.
pub const NO_VOICES: &str = "No hay voces instaladas. Se agregan en Ajustes → Accesibilidad → \
                             Contenido hablado → Voces.";

/// Busca las voces. Llegan después, como `PlatformEvent::Voices`.
pub fn find_voices(_ctx: &egui::Context) {
    // La primera vez tarda.
    std::thread::spawn(|| {
        // SAFETY: esta lista se puede pedir desde cualquier hilo.
        let voices = unsafe { AVSpeechSynthesisVoice::speechVoices() };
        let voices = voices.iter().map(|voice| {
            // SAFETY: son datos fijos de cada voz.
            unsafe {
                Voice {
                    id: voice.identifier().to_string(),
                    name: voice.name().to_string(),
                    language: voice.language().to_string(),
                }
            }
        });
        push_event(PlatformEvent::Voices(voices.collect()));
    });
}

/// Dice una frase, cortando la anterior. Al terminar llega `PlatformEvent::Spoken`.
pub fn speak(_ctx: &egui::Context, token: u32, text: &str, voice: &str, rate: f32) {
    let (text, voice) = (text.to_owned(), voice.to_owned());
    on_main(move |main, helper| {
        // Si no, con la pantalla apagada iOS detiene la aplicación y se corta.
        UIApplication::sharedApplication(main).setIdleTimerDisabled(true);
        // SAFETY: son objetos nuevos, que solo usa este hilo.
        unsafe {
            // Que se escuche aunque el teléfono esté en silencio, como la música.
            if let Some(category) = AVAudioSessionCategoryPlayback {
                let _ = AVAudioSession::sharedInstance().setCategory_error(category);
            }
            let utterance =
                AVSpeechUtterance::speechUtteranceWithString(&NSString::from_str(&text));
            if !voice.is_empty() {
                let voice = NSString::from_str(&voice);
                let voice = AVSpeechSynthesisVoice::voiceWithIdentifier(&voice);
                utterance.setVoice(voice.as_deref());
            }
            utterance.setRate(speed(rate));
            let synthesizer = helper.voice();
            // Antes de cortar la anterior, para no confundir su aviso con el de esta.
            set_spoken(Some((token, Retained::as_ptr(&utterance) as usize)));
            synthesizer.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate);
            synthesizer.speakUtterance(&utterance);
            helper.ivars().spoken.replace(Some(utterance));
        }
    });
}

/// La velocidad de iOS va de 0 a 1, con la normal en el medio. Del medio para arriba crece
/// mucho más rápido: el doble no es el máximo, sino bastante menos.
fn speed(rate: f32) -> f32 {
    // SAFETY: son constantes del sistema.
    let (normal, maximum) = unsafe {
        (
            AVSpeechUtteranceDefaultSpeechRate,
            AVSpeechUtteranceMaximumSpeechRate,
        )
    };
    let speed = if rate > 1.0 {
        normal + (rate - 1.0) * 0.12
    } else {
        normal * (0.4 + rate * 0.6)
    };
    speed.clamp(0.0, maximum)
}

pub fn stop_speaking() {
    on_main(|main, helper| {
        UIApplication::sharedApplication(main).setIdleTimerDisabled(false);
        set_spoken(None);
        helper.ivars().spoken.replace(None);
        if let Some((voice, _)) = helper.ivars().voice.get() {
            // SAFETY: sin nada que cortar, no hace nada.
            unsafe { voice.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate) };
        }
    });
}

// --- Pantalla ----------------------------------------------------------------------------

/// Al presentar, que la pantalla no se apague sola.
pub fn set_immersive(on: bool) {
    on_main(move |main, _| {
        UIApplication::sharedApplication(main).setIdleTimerDisabled(on);
    });
}

/// iOS no tiene botón Volver, y no permite que una aplicación se cierre sola.
pub fn send_to_background() {}
