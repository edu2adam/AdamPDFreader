//! Reconocer texto, firmas digitales, censura y comparación: diálogos, barra y lista.

use super::tools::{buttons, field, wrong_pages};
use super::{View, lists, placement::Placement, theme};
use crate::controller::{Command, Commands};
use crate::model::Model;
use crate::model::compare::{Change, ChangeKind};
use crate::model::document::OpenDocument;
use crate::model::pdf::sign::{Integrity, Signature};
use crate::model::tools::{Certify, CompareTool, Corner, Recognize, Tool};
use crate::platform::TextPurpose;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align, Button, Color32, Key, Layout, Rect, RichText, Stroke, StrokeKind, TextStyle,
};

const REMOVED: Color32 = Color32::from_rgb(214, 48, 49);
const ADDED: Color32 = Color32::from_rgb(22, 150, 70);
const LOOK: Color32 = Color32::from_rgb(225, 130, 0);

/// Los colores de las marcas, usados como texto, se leen mal en los temas oscuros.
fn readable(ui: &egui::Ui, color: Color32) -> Color32 {
    if ui.visuals().dark_mode {
        theme::lighter(color)
    } else {
        color
    }
}

// --- Reconocer texto ---------------------------------------------------------------------

pub(super) fn recognize(
    ui: &mut egui::Ui,
    document: &OpenDocument,
    tool: &Recognize,
    out: &mut Commands,
) -> Option<Command> {
    let count = document.doc.page_count();
    let mut new = tool.clone();
    ui.heading("Reconocer texto (OCR)");
    ui.label(
        "Lee las hojas escaneadas para poder buscar, copiar, resaltar y escuchar su texto. Las \
         páginas se ven igual que antes.",
    );
    ui.add_space(6.0);
    let mut changed = ui
        .radio_value(&mut new.some, false, "Todas las que no tienen texto")
        .changed();
    changed |= ui.radio_value(&mut new.some, true, "Estas:").changed();
    if let Some(pages) = field(ui, &tool.pages, "1-3, 5", TextPurpose::Pages, out) {
        new.pages = pages;
        new.some = true;
        changed = true;
    }
    if new.some {
        wrong_pages(ui, &new.pages, count);
    }
    ui.add_space(4.0);
    ui.weak(
        "Se hace en este equipo, sin internet, y tarda unos segundos por página. Funciona con \
         textos impresos en español y otros idiomas con el mismo alfabeto; la letra manuscrita \
         no sale bien.",
    );
    let ready = new.chosen(count).is_some();
    if changed {
        out.push(Command::ChangeTool(Tool::Recognize(new)));
    }
    buttons(ui, "Reconocer", ready, Command::SubmitTool)
}

// --- Firmas digitales --------------------------------------------------------------------

pub(super) fn certify(
    ui: &mut egui::Ui,
    document: &OpenDocument,
    tool: &Certify,
    out: &mut Commands,
) -> Option<Command> {
    ui.heading("Firmar con certificado");
    let mut new = tool.clone();
    let mut changed = false;
    let error = ui.visuals().error_fg_color;
    let Some((file, _)) = &tool.file else {
        ui.label(
            "Hace falta tu certificado digital con su clave, en un archivo .p12 o .pfx. Los que \
             están en un token USB o en una tarjeta no se pueden usar.",
        );
        return buttons(ui, "Elegir certificado…", true, Command::PickCertificate);
    };
    let Some(identity) = &tool.identity else {
        ui.label(format!("Certificado: {file}"));
        ui.add_space(6.0);
        let purpose = TextPurpose::CertificatePassword;
        if let Some(text) = field(
            ui,
            &tool.password,
            "Contraseña del certificado",
            purpose,
            out,
        ) {
            new.password = text;
            new.wrong = false;
            changed = true;
        }
        if tool.wrong {
            ui.colored_label(error, "La contraseña no es correcta.");
        }
        if changed {
            out.push(Command::ChangeTool(Tool::Certify(new)));
        }
        if ui.input(|i| i.key_pressed(Key::Enter)) {
            return Some(Command::OpenCertificate);
        }
        return buttons(ui, "Continuar", true, Command::OpenCertificate);
    };

    ui.strong(&identity.name);
    ui.weak(format!("Emitido por {}", identity.issuer));
    let until = identity.valid_until.format("%d/%m/%Y");
    let current = identity.is_current();
    if current {
        ui.weak(format!("Vale hasta el {until}"));
    } else {
        let from = identity.valid_from.format("%d/%m/%Y");
        let message = format!("No está vigente: vale del {from} al {until}.");
        ui.colored_label(error, message);
    }
    ui.add_space(6.0);
    if let Some(text) = field(
        ui,
        &tool.reason,
        "Motivo (opcional)",
        TextPurpose::Reason,
        out,
    ) {
        new.reason = text;
        changed = true;
    }
    if let Some(text) = field(ui, &tool.place, "Lugar (opcional)", TextPurpose::Place, out) {
        new.place = text;
        changed = true;
    }
    ui.add_space(6.0);
    let page = document.navigation.current_page + 1;
    ui.label(format!("Dónde se ve, en la página {page}:"));
    for (corner, label) in Corner::ALL {
        changed |= ui.radio_value(&mut new.corner, corner, label).changed();
    }
    ui.add_space(4.0);
    ui.weak(
        "Se guarda como un archivo nuevo. Tiene que ser lo último que le hagas al documento: si \
         después se lo cambia, la firma lo va a mostrar.",
    );
    if changed {
        out.push(Command::ChangeTool(Tool::Certify(new)));
    }
    buttons(ui, "Firmar y guardar…", current, Command::SubmitTool)
}

pub(super) fn signatures(ui: &mut egui::Ui, list: &[Signature]) -> Option<Command> {
    ui.heading("Firmas digitales");
    if list.is_empty() {
        ui.label("Este documento no tiene firmas digitales.");
    }
    egui::ScrollArea::vertical()
        .max_height((ui.ctx().content_rect().height() * 0.6).max(120.0))
        .show(ui, |ui| {
            for signature in list {
                ui.add_space(6.0);
                one_signature(ui, signature);
            }
        });
    if !list.is_empty() {
        ui.add_space(6.0);
        ui.weak(
            "Se comprueba que el documento no haya cambiado desde que se firmó. Este programa no \
             consulta si la autoridad que emitió el certificado es de confianza ni si lo revocó.",
        );
    }
    ui.add_space(8.0);
    ui.button("Cerrar").clicked().then_some(Command::CancelTool)
}

fn one_signature(ui: &mut egui::Ui, signature: &Signature) {
    let name = if signature.name.is_empty() {
        "Firma sin nombre"
    } else {
        &signature.name
    };
    ui.strong(name);
    let (color, text) = match signature.integrity {
        Integrity::Intact if signature.changed_after => (
            LOOK,
            "✔ Lo firmado no cambió. Después se agregó algo al archivo, como anotaciones u otra \
             firma.",
        ),
        Integrity::Intact => (ADDED, "✔ El documento no cambió desde que se firmó."),
        Integrity::Broken => (
            REMOVED,
            "✖ El documento cambió después de firmarlo, o la firma está dañada.",
        ),
        Integrity::Unknown => (LOOK, "Usa un tipo de firma que este programa no comprueba."),
    };
    ui.colored_label(readable(ui, color), text);
    if let Some(date) = &signature.date {
        ui.weak(format!("Fecha, según quien firmó: {date}"));
    }
    if signature.self_signed {
        ui.weak("El certificado lo hizo la misma persona: ninguna autoridad lo respalda.");
    } else if !signature.issuer.is_empty() {
        ui.weak(format!("Certificado emitido por {}", signature.issuer));
    }
    if signature.out_of_date {
        ui.colored_label(
            readable(ui, LOOK),
            "El certificado no estaba vigente en esa fecha.",
        );
    }
    if !signature.reason.is_empty() {
        ui.weak(format!("Motivo: {}", signature.reason));
    }
}

// --- Censurar ----------------------------------------------------------------------------

/// Barra que se ve mientras se eligen las zonas.
pub(super) fn redaction_bar(ui: &mut egui::Ui, document: &OpenDocument, out: &mut Commands) {
    let count = document.zone_count();
    ui.horizontal_wrapped(|ui| {
        ui.strong("Censurar");
        ui.label(match count {
            0 => "Arrastrá el puntero sobre lo que quieras tapar.".to_owned(),
            1 => "1 zona marcada.".to_owned(),
            n => format!("{n} zonas marcadas."),
        });
        if document.search.total() > 0
            && ui
                .button("Marcar los resultados de la búsqueda")
                .on_hover_text("Todos los que encontró, en todas las páginas")
                .clicked()
        {
            out.push(Command::AddMatchesZones);
        }
        let apply = ui.add_enabled(count > 0, Button::new(RichText::new("Censurar").strong()));
        if apply
            .on_hover_text("Quita lo que está debajo de las zonas y las deja en negro")
            .clicked()
        {
            out.push(Command::ApplyRedaction);
        }
        if ui.button("Cancelar").clicked() {
            out.push(Command::CancelRedaction);
        }
        if count > 0 {
            ui.weak("Un clic sobre una marca la quita.");
        }
    });
}

/// Las zonas marcadas, sin tapar del todo lo que hay abajo.
pub(super) fn draw_zones(ui: &egui::Ui, document: &OpenDocument, placement: &Placement) {
    for &zone in document.zones.get(&placement.page).into_iter().flatten() {
        ui.painter().rect(
            placement.to_screen(zone),
            0.0,
            Color32::from_black_alpha(130),
            Stroke::new(1.5, REMOVED),
            StrokeKind::Outside,
        );
    }
}

// --- Comparar ----------------------------------------------------------------------------

pub(super) fn compare(
    ui: &mut egui::Ui,
    model: &Model,
    document: &OpenDocument,
    tool: &CompareTool,
    out: &mut Commands,
) -> Option<Command> {
    ui.heading("Comparar con otro PDF");
    ui.label("Busca qué se agregó, se quitó o cambió entre dos versiones de un documento.");
    ui.add_space(6.0);
    ui.label(format!("«{}» es:", document.name));
    let mut new = tool.clone();
    let mut changed = ui
        .radio_value(&mut new.is_old, false, "la versión nueva")
        .changed();
    changed |= ui
        .radio_value(&mut new.is_old, true, "la versión anterior")
        .changed();
    if changed {
        out.push(Command::ChangeTool(Tool::Compare(new)));
    }
    ui.add_space(6.0);
    let mut answer = None;
    let others: Vec<&OpenDocument> = (model.tabs.iter())
        .filter(|d| d.id() != document.id())
        .collect();
    if !others.is_empty() {
        ui.label("Compararlo con:");
        for other in others {
            let button = Button::new(&other.name).truncate();
            if ui.add(button).on_hover_text(&other.name).clicked() {
                answer = Some(Command::CompareWith(other.id()));
            }
        }
    }
    answer.or(buttons(
        ui,
        "Elegir un archivo…",
        true,
        Command::CompareWithFile,
    ))
}

fn color(kind: ChangeKind, is_new: bool) -> Color32 {
    match kind {
        ChangeKind::Removed => REMOVED,
        ChangeKind::Added => ADDED,
        ChangeKind::Changed if is_new => ADDED,
        ChangeKind::Changed => REMOVED,
        ChangeKind::Look => LOOK,
    }
}

/// Marca los cambios sobre la página.
pub(super) fn draw_changes(ui: &egui::Ui, document: &OpenDocument, placement: &Placement) {
    let Some(comparison) = &document.comparison else {
        return;
    };
    for (i, change) in comparison.changes.iter().enumerate() {
        let spot = comparison.spot(change);
        let color = color(change.kind, comparison.is_new);
        let current = comparison.current == Some(i);
        let fill = if change.kind == ChangeKind::Look {
            Color32::TRANSPARENT
        } else {
            color.gamma_multiply(if current { 0.42 } else { 0.24 })
        };
        let border = if current || change.kind == ChangeKind::Look {
            Stroke::new(if current { 2.0 } else { 1.2 }, color)
        } else {
            Stroke::NONE
        };
        for (_, rect) in spot.rects.iter().filter(|(p, _)| *p == placement.page) {
            let rect = placement.to_screen(*rect);
            ui.painter()
                .rect(rect, 1.0, fill, border, StrokeKind::Outside);
        }
        // Acá no hay nada que marcar: se señala el renglón, al costado.
        if spot.rects.is_empty() && spot.page == placement.page {
            let mark = placement.to_screen([4.0, spot.y, 8.0, spot.y + 14.0]);
            let width = if current { 5.0 } else { 3.0 };
            let mark = Rect::from_center_size(mark.center(), egui::vec2(width, mark.height()));
            ui.painter().rect_filled(mark, 1.0, color);
        }
    }
}

/// Lista de diferencias del panel lateral.
pub(super) fn changes(
    ui: &mut egui::Ui,
    view: &mut View,
    model: &Model,
    document: &OpenDocument,
    narrow: bool,
    out: &mut Commands,
) {
    let Some(comparison) = &document.comparison else {
        ui.weak("Este documento no se está comparando con otro.");
        ui.add_space(4.0);
        if ui.button("Comparar…").clicked() {
            let tool = Tool::Compare(CompareTool::default());
            out.push(Command::OpenTool(tool));
        }
        return;
    };
    let (with, side) = if comparison.is_new {
        ("Versión anterior", "Se está viendo la nueva.")
    } else {
        ("Versión nueva", "Se está viendo la anterior.")
    };
    ui.add(egui::Label::new(format!("{with}: {}", comparison.other_name)).truncate());
    ui.weak(side);
    let count = comparison.changes.len();
    ui.horizontal_wrapped(|ui| {
        let current = comparison.current;
        let previous = current.and_then(|c| c.checked_sub(1));
        let next = current.map_or(Some(0), |c| Some(c + 1).filter(|&n| n < count));
        for (icon, help, to) in [("⏶", "Anterior", previous), ("⏷", "Siguiente", next)] {
            let button = ui.add_enabled(to.is_some(), Button::new(icon));
            if button.on_hover_text(help).clicked()
                && let Some(to) = to
            {
                out.push(Command::GoToChange(to));
            }
        }
        ui.label(match current {
            Some(current) => format!("{} de {count}", current + 1),
            None => format!("{count}"),
        });
        let open = model.tabs.position(comparison.other).is_some();
        if ui
            .add_enabled(open, Button::new("Ver en el otro"))
            .on_hover_text("Muestra el mismo lugar en el otro documento")
            .clicked()
        {
            out.push(Command::SeeInOther);
        }
        if ui.button("Terminar").clicked() {
            out.push(Command::CloseComparison);
        }
    });
    if comparison.without_text {
        ui.weak(
            "Hay páginas sin texto, que solo se comparan como imágenes. Para comparar lo que \
             dicen, primero reconocé el texto de los dos documentos.",
        );
    }
    ui.add_space(4.0);
    let follow = view.change_shown != comparison.current;
    view.change_shown = comparison.current;
    egui::ScrollArea::vertical()
        .id_salt("cambios")
        .auto_shrink(false)
        .show(ui, |ui| {
            let mut page = None;
            for (i, change) in comparison.changes.iter().enumerate() {
                let here = comparison.spot(change).page;
                if page != Some(here) {
                    page = Some(here);
                    ui.add_space(4.0);
                    ui.strong(format!("Página {}", here + 1));
                }
                let selected = comparison.current == Some(i);
                let entry = ui
                    .with_layout(Layout::top_down_justified(Align::Min), |ui| {
                        let job = description(ui, change, selected);
                        ui.add(Button::new(job).selected(selected).wrap())
                    })
                    .inner;
                if selected && follow {
                    entry.scroll_to_me(None);
                }
                if entry.clicked() {
                    out.push(Command::GoToChange(i));
                    if narrow {
                        out.push(Command::SetSidebar(false));
                    }
                }
            }
        });
}

fn description(ui: &egui::Ui, change: &Change, selected: bool) -> LayoutJob {
    let font = TextStyle::Body.resolve(ui.style());
    let readable = |color: Color32| {
        if selected {
            ui.visuals().selection.stroke.color
        } else {
            readable(ui, color)
        }
    };
    let mut job = LayoutJob::default();
    if change.kind == ChangeKind::Look {
        let text = "Cambió algo que no es texto";
        job.append(text, 0.0, TextFormat::simple(font, readable(LOOK)));
        return job;
    }
    let (old, new) = (&change.old.text, &change.new.text);
    if !old.is_empty() {
        let color = readable(REMOVED);
        let format = TextFormat {
            strikethrough: Stroke::new(1.0, color),
            ..TextFormat::simple(font.clone(), color)
        };
        job.append(&lists::shorten(old, 200), 0.0, format);
    }
    if !new.is_empty() {
        let separator = if old.is_empty() { "" } else { "\n" };
        let text = format!("{separator}{}", lists::shorten(new, 200));
        job.append(&text, 0.0, TextFormat::simple(font, readable(ADDED)));
    }
    job
}
