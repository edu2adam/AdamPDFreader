//! Impresión en Linux y macOS, con los comandos de CUPS que traen los dos sistemas.

use super::{PlatformEvent, desktop::push_event};
use crate::model::pdf::{Document, render};
use crate::model::print::{Settings, printable};
use eframe::egui;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::process::{Command, Stdio};
use std::sync::Arc;

/// El sistema no ofrece un diálogo fácil de usar desde acá: lo muestra el programa.
pub const OWN_PRINT_DIALOG: bool = true;

fn output(command: &str, arguments: &[&str]) -> Option<String> {
    let result = Command::new(command)
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    result
        .status
        .success()
        .then(|| String::from_utf8_lossy(&result.stdout).into_owned())
}

/// Busca las impresoras. Llegan después, como `PlatformEvent::Printers`, con la
/// predeterminada primero.
pub fn find_printers(ctx: &egui::Context) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let mut printers: Vec<String> = output("lpstat", &["-e"])
            .unwrap_or_default()
            .lines()
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect();
        // "system default destination: Nombre"
        let default = output("lpstat", &["-d"]).unwrap_or_default();
        if let Some((_, default)) = default.trim().split_once(": ")
            && let Some(i) = printers.iter().position(|p| p == default)
        {
            printers[..=i].rotate_right(1);
        }
        push_event(&ctx, PlatformEvent::Printers(printers));
    });
}

/// Imprime en otro hilo. El resultado llega como `PlatformEvent::Printed`.
pub fn print(ctx: &egui::Context, doc: Arc<Document>, name: String, settings: Option<Settings>) {
    let Some(settings) = settings else {
        return;
    };
    let ctx = ctx.clone();
    render::spawn("imprimir", move || {
        let result = send(&doc, &name, &settings);
        push_event(&ctx, PlatformEvent::Printed(result));
    });
}

fn send(doc: &Document, name: &str, settings: &Settings) -> Result<(), String> {
    let path = std::env::temp_dir().join(format!("adampdfreader-{}.pdf", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600) // el documento puede ser privado y la carpeta es compartida
        .open(&path)
        .and_then(|mut file| file.write_all(&printable(doc)));
    let result = match written {
        Ok(()) => {
            let mut command = Command::new("lp");
            command
                .arg("-d")
                .arg(&settings.printer)
                .arg("-n")
                .arg(settings.copies.to_string())
                .args(["-o", "fit-to-page", "-t"])
                .arg(name);
            if !settings.pages.is_empty() {
                let pages: Vec<String> =
                    settings.pages.iter().map(|p| (p + 1).to_string()).collect();
                command.arg("-P").arg(pages.join(","));
            }
            // `lp` copia el archivo a su propia cola antes de terminar.
            match command.arg("--").arg(&path).stdin(Stdio::null()).output() {
                Ok(out) if out.status.success() => Ok(()),
                Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()),
                Err(e) => Err(format!(
                    "No se encontró el sistema de impresión (CUPS): {e}"
                )),
            }
        }
        Err(e) => Err(format!("No se pudo preparar el documento: {e}")),
    };
    let _ = std::fs::remove_file(&path);
    result
}
