//! Impresión en Windows: el diálogo del sistema y las páginas dibujadas con GDI.

use super::{PlatformEvent, desktop::push_event};
use crate::model::pdf::{Document, render};
use crate::model::print::{Settings, page_image};
use eframe::egui;
use hayro::RenderCache;
use std::sync::Arc;
use windows_sys::Win32::Foundation::GlobalFree;
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteDC, GetDeviceCaps, HALFTONE, HDC,
    HORZRES, LOGPIXELSX, SRCCOPY, SetStretchBltMode, StretchDIBits, VERTRES,
};
use windows_sys::Win32::Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
use windows_sys::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, PD_ALLPAGES, PD_NOSELECTION, PD_PAGENUMS, PD_RETURNDC,
    PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGW, PrintDlgW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;

/// El diálogo lo pone Windows.
pub const OWN_PRINT_DIALOG: bool = false;

/// Más resolución que esta no se nota y ocupa mucha memoria.
const MAX_DPI: f32 = 400.0;

pub fn find_printers(_ctx: &egui::Context) {}

/// "Contexto de dispositivo" de la impresora. Se cierra solo.
struct Printer(HDC);

// SAFETY: es un identificador; lo usa un solo hilo por vez, porque se entrega entero.
unsafe impl Send for Printer {}

impl Drop for Printer {
    fn drop(&mut self) {
        // SAFETY: el identificador es válido y nadie más lo tiene.
        unsafe { DeleteDC(self.0) };
    }
}

/// Muestra el diálogo e imprime en otro hilo. El resultado llega como
/// `PlatformEvent::Printed`; si se cancela, no llega nada.
pub fn print(ctx: &egui::Context, doc: Arc<Document>, name: String, _settings: Option<Settings>) {
    let ctx = ctx.clone();
    match choose_printer(doc.page_count()) {
        Ok(Some((printer, pages))) => {
            push_event(&ctx, PlatformEvent::Printing);
            render::spawn("imprimir", move || {
                let result = send(&doc, &name, &printer, &pages);
                push_event(&ctx, PlatformEvent::Printed(result));
            });
        }
        Ok(None) => {}
        Err(e) => push_event(&ctx, PlatformEvent::Printed(Err(e))),
    }
}

/// Diálogo "Imprimir". Devuelve la impresora y las páginas, desde 0.
fn choose_printer(count: usize) -> Result<Option<(Printer, Vec<usize>)>, String> {
    let last = u16::try_from(count).unwrap_or(u16::MAX);
    // SAFETY: es una estructura de C sin inicializar en la que todo cero es válido.
    let mut dialog: PRINTDLGW = unsafe { std::mem::zeroed() };
    dialog.lStructSize = size_of::<PRINTDLGW>() as u32;
    // SAFETY: no recibe nada; devuelve la ventana del programa o nulo.
    dialog.hwndOwner = unsafe { GetActiveWindow() };
    dialog.Flags = PD_RETURNDC | PD_ALLPAGES | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE;
    dialog.nMinPage = 1;
    dialog.nMaxPage = last;
    dialog.nFromPage = 1;
    dialog.nToPage = last;
    // SAFETY: la estructura está completa y vive durante toda la llamada.
    let accepted = unsafe { PrintDlgW(&mut dialog) } != 0;
    // SAFETY: Windows reserva estos dos bloques y pide que los libere quien llama.
    unsafe {
        for memory in [dialog.hDevMode, dialog.hDevNames] {
            if !memory.is_null() {
                GlobalFree(memory);
            }
        }
    }
    if !accepted {
        // SAFETY: solo consulta el último error del diálogo; 0 es que se canceló.
        let error = unsafe { CommDlgExtendedError() };
        return match error {
            0 => Ok(None),
            0x1008 => Err("No hay ninguna impresora instalada.".into()),
            e => Err(format!(
                "Windows no pudo mostrar el diálogo (error {e:#x})."
            )),
        };
    }
    if dialog.hDC.is_null() {
        return Err("La impresora no respondió.".into());
    }
    let pages = if dialog.Flags & PD_PAGENUMS != 0 {
        let from = usize::from(dialog.nFromPage).clamp(1, count);
        let to = usize::from(dialog.nToPage).clamp(from, count);
        (from - 1..to).collect()
    } else {
        (0..count).collect()
    };
    Ok(Some((Printer(dialog.hDC), pages)))
}

fn send(doc: &Document, name: &str, printer: &Printer, pages: &[usize]) -> Result<(), String> {
    let failed = || {
        let e = std::io::Error::last_os_error();
        format!("La impresora rechazó el documento: {e}")
    };
    let title: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: es una estructura de C sin inicializar en la que todo cero es válido.
    let mut info: DOCINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<DOCINFOW>() as i32;
    info.lpszDocName = title.as_ptr();
    let dc = printer.0;
    // SAFETY: `info` y el título viven durante la llamada, y `dc` es de una impresora.
    if unsafe { StartDocW(dc, &info) } <= 0 {
        return Err(failed());
    }
    let cache = RenderCache::new();
    for &page in pages {
        // SAFETY: `dc` tiene un documento empezado.
        let ok = unsafe { StartPage(dc) > 0 }
            && draw(doc, &cache, dc, page)
            && unsafe { EndPage(dc) > 0 };
        if !ok {
            let error = failed();
            // SAFETY: cancela el documento empezado.
            unsafe { AbortDoc(dc) };
            return Err(error);
        }
    }
    // SAFETY: `dc` tiene un documento empezado y ninguna página abierta.
    if unsafe { EndDoc(dc) } <= 0 {
        return Err(failed());
    }
    Ok(())
}

/// Dibuja una página ajustada a la zona imprimible y centrada.
fn draw<'a>(doc: &'a Document, cache: &RenderCache<'a>, dc: HDC, page: usize) -> bool {
    // SAFETY: solo consulta datos de la impresora.
    let (paper_w, paper_h, dpi) = unsafe {
        (
            GetDeviceCaps(dc, HORZRES as i32),
            GetDeviceCaps(dc, VERTRES as i32),
            GetDeviceCaps(dc, LOGPIXELSX as i32),
        )
    };
    let image = page_image(doc, cache, page, (dpi as f32).clamp(72.0, MAX_DPI));
    let [w, h] = image.resolution();
    // Una página apaisada en papel vertical (o al revés) se gira para aprovecharlo.
    let turn = (w > h) != (paper_w > paper_h);
    // GDI espera azul, verde, rojo y un byte sin uso.
    let pixels = image.pixels();
    let pixel = |x: usize, y: usize| {
        let p = pixels[y * w + x];
        [p.b(), p.g(), p.r(), 0]
    };
    let (w, h, data): (usize, usize, Vec<u8>) = if turn {
        let rows = (0..w).flat_map(|x| (0..h).rev().map(move |y| (x, y)));
        (h, w, rows.flat_map(|(x, y)| pixel(x, y)).collect())
    } else {
        let rows = (0..h).flat_map(|y| (0..w).map(move |x| (x, y)));
        (w, h, rows.flat_map(|(x, y)| pixel(x, y)).collect())
    };
    let scale = (paper_w as f32 / w as f32).min(paper_h as f32 / h as f32);
    let (to_w, to_h) = ((w as f32 * scale) as i32, (h as f32 * scale) as i32);

    // SAFETY: es una estructura de C sin inicializar en la que todo cero es válido.
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: -(h as i32), // negativo: la primera fila es la de arriba
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..info.bmiHeader
    };
    // SAFETY: `data` tiene exactamente ancho × alto × 4 bytes, como dice `info`.
    unsafe {
        SetStretchBltMode(dc, HALFTONE);
        StretchDIBits(
            dc,
            (paper_w - to_w) / 2,
            (paper_h - to_h) / 2,
            to_w,
            to_h,
            0,
            0,
            w as i32,
            h as i32,
            data.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        ) != 0
    }
}
