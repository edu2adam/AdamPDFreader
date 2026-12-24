//! AdamPDFreader: lector de PDF multiplataforma.
//!
//! El programa está organizado como Modelo-Vista-Controlador:
//!
//! - [`model`]: el documento, la búsqueda, los resaltados y las preferencias.
//! - [`view`]: lo que se ve. Lee el modelo, nunca lo cambia, y junta órdenes.
//! - [`controller`]: ejecuta esas órdenes, las del teclado y los avisos del sistema.
//! - [`platform`]: lo que cambia según el sistema (abrir archivos, portapapeles…).

pub mod controller;
pub mod model;
pub mod platform;
pub mod view;

pub const APP_NAME: &str = "AdamPDFreader";

#[cfg(not(target_os = "android"))]
pub use platform::run_desktop;
