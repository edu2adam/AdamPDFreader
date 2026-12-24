//! AdamPDFreader: lector de PDF multiplataforma.
//!
//! - [`pdf`]: abrir documentos, dibujar páginas, extraer texto, índice y enlaces.
//! - [`app`]: la interfaz (igual en todos los sistemas).
//! - [`platform`]: lo que cambia según el sistema (abrir archivos, portapapeles…).

pub mod app;
pub mod layout;
pub mod pdf;
pub mod platform;
pub mod search;

pub const APP_NAME: &str = "AdamPDFreader";

#[cfg(not(target_os = "android"))]
pub use platform::run_desktop;
