// En Windows, la versión release no abre una consola detrás de la ventana.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn main() -> eframe::Result {
    adam_pdf_reader::run_desktop()
}

#[cfg(target_os = "ios")]
fn main() -> eframe::Result {
    adam_pdf_reader::run_ios()
}

// En Android se usa la biblioteca (ver `platform::android`), no este ejecutable.
#[cfg(target_os = "android")]
fn main() {}
