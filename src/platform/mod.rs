//! Diferencias entre sistemas operativos. Ambos módulos exponen las mismas funciones.

use std::path::PathBuf;

/// Para qué se pidió un texto con [`ask_text`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextPurpose {
    Search = 0,
    Password = 1,
    Page = 2,
}

/// Avisos que llegan desde el sistema (hoy, solo desde Android).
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
    /// La copia que se pidió con [`export_file`] quedó guardada.
    Saved,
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

#[cfg(not(target_os = "android"))]
mod desktop;
#[cfg(not(target_os = "android"))]
pub use desktop::*;
