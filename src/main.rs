// En Windows, la versión release no abre una consola detrás de la ventana.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_os = "android"))]
fn main() -> eframe::Result {
    adam_pdf_reader::run_desktop()
}

// En Android se usa la biblioteca (ver `platform::android`), no este ejecutable.
#[cfg(target_os = "android")]
fn main() {}
