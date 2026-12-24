//! Diferencias entre sistemas operativos. Ambos módulos exponen las mismas funciones.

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
}

/// Avisos que llegan desde el sistema (desde Android y macOS).
#[derive(Debug)]
pub enum PlatformEvent {
    OpenFile {
        path: PathBuf,
        name: String,
    },
    Text {
        purpose: TextPurpose,
        value: String,
    },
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

#[cfg(target_os = "macos")]
mod macos;

#[cfg(all(unix, not(target_os = "android")))]
#[path = "print_unix.rs"]
mod print;
#[cfg(windows)]
#[path = "print_windows.rs"]
mod print;
#[cfg(not(target_os = "android"))]
pub use print::{OWN_PRINT_DIALOG, find_printers, print};

#[cfg(not(target_os = "android"))]
mod desktop;
#[cfg(not(target_os = "android"))]
pub use desktop::*;
