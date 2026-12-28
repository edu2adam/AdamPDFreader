//! Diferencias entre sistemas operativos. Ambos módulos exponen las mismas funciones.

use crate::model::speech::Voice;
use std::path::PathBuf;

/// Para qué se pidió un texto con [`ask_text`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextPurpose {
    Search = 0,
    Password = 1,
    Page = 2,
    /// Una nota: puede tener varios renglones.
    Note = 3,
    Field = 4,
    /// Un campo de formulario de varios renglones.
    LongField = 5,
    /// Nombre de un marcador.
    Bookmark = 6,
    /// Páginas, como `1-3, 5`.
    Pages = 7,
    NewPassword = 8,
    RepeatPassword = 9,
    OwnerPassword = 10,
    CertificatePassword = 11,
    /// Motivo y lugar de una firma digital.
    Reason = 12,
    Place = 13,
}

/// Avisos que llegan desde el sistema.
#[derive(Debug)]
pub enum PlatformEvent {
    OpenFile {
        path: PathBuf,
        name: String,
        /// Con qué se lo puede volver a abrir otro día; vacío si no se puede.
        location: String,
    },
    Text {
        purpose: TextPurpose,
        value: String,
    },
    /// La imagen que se pidió con [`pick_image`].
    Image(PathBuf),
    /// El certificado que se pidió con [`pick_certificate`], con su nombre.
    Certificate(PathBuf, String),
    /// Los PDF que se pidieron con [`pick_insert`], con su nombre.
    Insert(Vec<(PathBuf, String)>),
    /// El botón o gesto Volver.
    Back,
    /// La copia que se pidió con [`export_file`] quedó guardada.
    Saved,
    /// Impresoras encontradas, con la predeterminada primero.
    Printers(Vec<String>),
    /// Empezó a imprimir.
    Printing,
    /// Terminó de mandar un documento a la impresora.
    Printed(Result<(), String>),
    /// Voces del sistema para leer en voz alta.
    Voices(Vec<Voice>),
    /// Terminó de decir la frase con ese número.
    Spoken(u32),
    SpeechError(String),
    Error(String),
}

/// Márgenes ocupados por el sistema (barra de estado, navegación), en píxeles.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
pub use android::*;

#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "ios")]
pub use ios::*;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(all(unix, not(any(target_os = "android", target_os = "ios"))))]
#[path = "print_unix.rs"]
mod print;
#[cfg(windows)]
#[path = "print_windows.rs"]
mod print;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use print::{OWN_PRINT_DIALOG, find_printers, print};

#[cfg(all(unix, not(any(target_os = "android", target_os = "ios"))))]
#[path = "speech_unix.rs"]
mod speech;
#[cfg(windows)]
#[path = "speech_windows.rs"]
mod speech;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use speech::{NO_VOICES, find_voices, speak, stop_speaking};

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod desktop;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use desktop::*;
