//! Diálogos de las herramientas y avance de los trabajos largos.

use super::advanced;
use crate::controller::{Command, Commands};
use crate::model::Model;
use crate::model::document::OpenDocument;
use crate::model::print::parse_pages;
use crate::model::tools::{
    Certify, CompareTool, Compress, DPIS, ExportImages, LEVELS, PasswordTool, Recognize, Split,
    Tool, Working, size_text,
};
use crate::platform::{IS_MOBILE, TextPurpose};
use eframe::egui::{self, Button, Key};

pub(super) fn working(ctx: &egui::Context, work: &Working, out: &mut Commands) {
    egui::Modal::new(egui::Id::unique("trabajo")).show(ctx, |ui| {
        ui.set_width(300.0);
        ui.heading(work.title);
        ui.add_space(6.0);
        ui.add(egui::ProgressBar::new(work.progress.fraction()).show_percentage());
        ui.add_space(8.0);
        if ui.button("Cancelar").clicked() {
            out.push(Command::CancelWork);
        }
    });
}

/// Entradas del menú de herramientas.
pub(super) fn menu(ui: &mut egui::Ui, document: &OpenDocument, out: &mut Commands) {
    let count = document.doc.page_count();
    let chosen: Vec<String> = (document.chosen.iter())
        .map(|p| (p + 1).to_string())
        .collect();
    let chosen = chosen.join(", ");
    let recognize = Recognize {
        some: !chosen.is_empty(),
        pages: chosen.clone(),
    };
    for (label, command) in [
        ("Unir con otros PDF…", Command::InsertPdf(count)),
        (
            "Dividir o separar páginas…",
            Command::OpenTool(Tool::Split(Split {
                parts: false,
                pages: chosen.clone(),
                every: 10.min(count.saturating_sub(1)).max(1),
            })),
        ),
        (
            "Exportar como imágenes…",
            Command::OpenTool(Tool::Images(ExportImages {
                all: chosen.is_empty(),
                pages: chosen,
                ..Default::default()
            })),
        ),
        (
            "Comprimir…",
            Command::OpenTool(Tool::Compress(Compress {
                level: 1,
                result: None,
            })),
        ),
        (
            "Contraseña…",
            Command::OpenTool(Tool::Password(PasswordTool::default())),
        ),
        ("", Command::CancelTool),
        (
            "Reconocer texto (OCR)…",
            Command::OpenTool(Tool::Recognize(recognize)),
        ),
        (
            "Comparar con otro PDF…",
            Command::OpenTool(Tool::Compare(CompareTool::default())),
        ),
        ("Censurar…", Command::StartRedacting),
        (
            "Firmar con certificado…",
            Command::OpenTool(Tool::Certify(Certify::default())),
        ),
        ("Ver las firmas digitales", Command::ShowSignatures),
    ] {
        if label.is_empty() {
            ui.separator();
            continue;
        }
        if ui.button(label).clicked() {
            out.push(command);
            ui.close();
        }
    }
}

pub(super) fn dialog(ctx: &egui::Context, model: &Model, tool: &Tool, out: &mut Commands) {
    let Some(document) = model.tabs.current() else {
        return;
    };
    let mut answer = None;
    let modal = egui::Modal::new(egui::Id::unique("herramienta")).show(ctx, |ui| {
        ui.set_width(360.0_f32.min(ui.ctx().content_rect().width() - 40.0));
        answer = match tool {
            Tool::Images(tool) => images(ui, document, tool, out),
            Tool::Split(tool) => split(ui, document, tool, out),
            Tool::Compress(tool) => compress(ui, document, tool, out),
            Tool::Password(tool) => password(ui, document, tool, out),
            Tool::Recognize(tool) => advanced::recognize(ui, document, tool, out),
            Tool::Certify(tool) => advanced::certify(ui, document, tool, out),
            Tool::Signatures(list) => advanced::signatures(ui, list),
            Tool::Compare(tool) => advanced::compare(ui, model, document, tool, out),
        };
    });
    let closed = modal.should_close().then_some(Command::CancelTool);
    if let Some(command) = answer.or(closed) {
        out.push(command);
    }
}

/// Botón principal y Cancelar.
pub(super) fn buttons(
    ui: &mut egui::Ui,
    label: &str,
    ready: bool,
    command: Command,
) -> Option<Command> {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let mut answer = None;
        if ui.add_enabled(ready, Button::new(label)).clicked() {
            answer = Some(command);
        }
        if ui.button("Cancelar").clicked() {
            answer = Some(Command::CancelTool);
        }
        answer
    })
    .inner
}

/// Campo de texto; en el teléfono, un botón que abre el teclado del sistema. Devuelve el
/// texto nuevo, si cambió.
pub(super) fn field(
    ui: &mut egui::Ui,
    text: &str,
    hint: &str,
    purpose: TextPurpose,
    out: &mut Commands,
) -> Option<String> {
    let secret = !matches!(
        purpose,
        TextPurpose::Pages | TextPurpose::Reason | TextPurpose::Place
    );
    if IS_MOBILE {
        let label = match text {
            "" => hint.to_owned(),
            text if secret => "•".repeat(text.chars().count()),
            text => text.to_owned(),
        };
        if ui.button(label).clicked() {
            out.push(Command::AskText(purpose));
        }
        return None;
    }
    let mut new = text.to_owned();
    let edit = egui::TextEdit::singleline(&mut new)
        .password(secret)
        .hint_text(hint)
        .desired_width(f32::INFINITY);
    ui.add(edit).changed().then_some(new)
}

pub(super) fn wrong_pages(ui: &mut egui::Ui, pages: &str, count: usize) {
    if !pages.is_empty() && parse_pages(pages, count).is_none() {
        let message = format!("Escribí páginas entre 1 y {count}, como 1-3, 5.");
        ui.colored_label(ui.visuals().error_fg_color, message);
    }
}

fn images(
    ui: &mut egui::Ui,
    document: &OpenDocument,
    tool: &ExportImages,
    out: &mut Commands,
) -> Option<Command> {
    let count = document.doc.page_count();
    let mut new = tool.clone();
    ui.heading("Exportar como imágenes");
    ui.label("Una imagen por página, con las anotaciones incluidas.");
    ui.add_space(6.0);
    let mut changed = ui.radio_value(&mut new.all, true, "Todas").changed();
    changed |= ui.radio_value(&mut new.all, false, "Estas:").changed();
    if let Some(pages) = field(ui, &tool.pages, "1-3, 5", TextPurpose::Pages, out) {
        new.pages = pages;
        new.all = false;
        changed = true;
    }
    if !new.all {
        wrong_pages(ui, &new.pages, count);
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label("Formato");
        changed |= ui.radio_value(&mut new.jpeg, false, "PNG").changed();
        changed |= ui.radio_value(&mut new.jpeg, true, "JPG").changed();
    });
    ui.horizontal(|ui| {
        ui.label("Puntos por pulgada");
        for dpi in DPIS {
            let button = ui.selectable_label(new.dpi == dpi, dpi.to_string());
            if button.clicked() {
                new.dpi = dpi;
                changed = true;
            }
        }
    });
    ui.weak(match new.dpi {
        72 => "Para miniaturas o vistas rápidas.",
        150 => "Para ver en pantalla.",
        300 => "Para imprimir.",
        _ => "Para imprimir con mucho detalle. Son archivos grandes.",
    });
    let ready = new.chosen(count).is_some();
    if changed {
        out.push(Command::ChangeTool(Tool::Images(new)));
    }
    buttons(ui, "Exportar…", ready, Command::SubmitTool)
}

fn split(
    ui: &mut egui::Ui,
    document: &OpenDocument,
    tool: &Split,
    out: &mut Commands,
) -> Option<Command> {
    let count = document.doc.page_count();
    let mut new = tool.clone();
    ui.heading("Dividir o separar páginas");
    ui.label("Hace archivos nuevos. Este documento no cambia.");
    ui.add_space(6.0);
    let mut changed = ui
        .radio_value(&mut new.parts, false, "Un PDF con estas páginas:")
        .changed();
    if let Some(pages) = field(ui, &tool.pages, "1-3, 5", TextPurpose::Pages, out) {
        new.pages = pages;
        new.parts = false;
        changed = true;
    }
    if !new.parts {
        wrong_pages(ui, &new.pages, count);
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let radio = ui.radio_value(&mut new.parts, true, "Dividir todo en partes de");
        changed |= radio.changed();
        let last = count.saturating_sub(1).max(1);
        let drag = ui.add(egui::DragValue::new(&mut new.every).range(1..=last));
        if drag.changed() {
            new.parts = true;
            changed = true;
        }
        ui.label("páginas");
    });
    let groups = new.groups(count);
    if new.parts
        && let Some(groups) = &groups
    {
        ui.weak(format!("Salen {} archivos.", groups.len()));
    }
    if changed {
        out.push(Command::ChangeTool(Tool::Split(new)));
    }
    buttons(ui, "Guardar en…", groups.is_some(), Command::SubmitTool)
}

fn compress(
    ui: &mut egui::Ui,
    document: &OpenDocument,
    tool: &Compress,
    out: &mut Commands,
) -> Option<Command> {
    ui.heading("Comprimir");
    let before = document.doc.pdf.data().as_ref().len();
    if let Some(data) = &tool.result {
        let saved = 100.0 - data.len() as f64 / before as f64 * 100.0;
        ui.label(format!(
            "De {} a {}.",
            size_text(before),
            size_text(data.len())
        ));
        let again = || {
            Command::ChangeTool(Tool::Compress(Compress {
                level: tool.level,
                result: None,
            }))
        };
        if saved < 1.0 {
            ui.label("Ya estaba bien comprimido: con este nivel no se achica.");
            return buttons(ui, "Probar otro nivel", true, again());
        }
        ui.strong(format!("{saved:.0} % más chico"));
        ui.weak("Se guarda como una copia: el original queda como está.");
        let answer = buttons(ui, "Guardar copia…", true, Command::SubmitTool);
        if ui.small_button("Probar otro nivel").clicked() {
            return Some(again());
        }
        return answer;
    }
    ui.label(format!("Ahora ocupa {}.", size_text(before)));
    ui.add_space(6.0);
    for (i, level) in LEVELS.iter().enumerate() {
        if ui.radio(tool.level == i, level.name).clicked() {
            out.push(Command::ChangeTool(Tool::Compress(Compress {
                level: i,
                result: None,
            })));
        }
        ui.indent(i, |ui| ui.weak(level.help));
    }
    buttons(ui, "Comprimir", true, Command::SubmitTool)
}

fn password(
    ui: &mut egui::Ui,
    document: &OpenDocument,
    tool: &PasswordTool,
    out: &mut Commands,
) -> Option<Command> {
    ui.heading("Contraseña");
    let mut new = tool.clone();
    if document.doc.is_encrypted() {
        if document.doc.has_all_rights() {
            ui.label("Este PDF está protegido con contraseña.");
            return buttons(ui, "Quitar la contraseña", true, Command::Unprotect);
        }
        ui.label(
            "El autor de este PDF limitó lo que se puede hacer con él. Para quitar la \
             protección hace falta la contraseña de propietario.",
        );
        ui.add_space(6.0);
        let hint = "Contraseña de propietario";
        if let Some(text) = field(ui, &tool.owner, hint, TextPurpose::OwnerPassword, out) {
            new.owner = text;
            new.wrong = false;
            out.push(Command::ChangeTool(Tool::Password(new)));
        }
        if tool.wrong {
            ui.colored_label(ui.visuals().error_fg_color, "La contraseña no es correcta.");
        }
        let ready = !tool.owner.is_empty();
        return buttons(ui, "Quitar la protección", ready, Command::Unprotect);
    }

    let has = document.new_password.is_some();
    ui.label(if has {
        "Al guardarlo queda protegido. Podés cambiar la contraseña o quitarla."
    } else {
        "Para abrirlo va a hacer falta esta contraseña, en cualquier programa."
    });
    ui.add_space(6.0);
    let mut changed = false;
    if let Some(text) = field(
        ui,
        &tool.first,
        "Contraseña nueva",
        TextPurpose::NewPassword,
        out,
    ) {
        new.first = text;
        changed = true;
    }
    if let Some(text) = field(
        ui,
        &tool.second,
        "Otra vez",
        TextPurpose::RepeatPassword,
        out,
    ) {
        new.second = text;
        changed = true;
    }
    if changed {
        out.push(Command::ChangeTool(Tool::Password(new)));
    }
    if !tool.second.is_empty() && tool.first != tool.second {
        ui.colored_label(ui.visuals().error_fg_color, "No son iguales.");
    }
    ui.weak("Anotala: si se pierde, no hay forma de recuperar el documento.");
    let ready = !tool.first.is_empty() && tool.first == tool.second;
    if ready && ui.input(|i| i.key_pressed(Key::Enter)) {
        return Some(Command::SubmitTool);
    }
    let answer = buttons(ui, "Poner contraseña", ready, Command::SubmitTool);
    if has && ui.button("Quitar la contraseña").clicked() {
        return Some(Command::Unprotect);
    }
    answer
}
