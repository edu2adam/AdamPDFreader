//! Pestañas de los documentos abiertos.

use crate::controller::{Command, Commands};
use crate::model::Model;
use eframe::egui::{self, Align, Button, Layout, RichText, vec2};

/// Ancho que se intenta dar a cada pestaña; con muchas se achican hasta el mínimo.
const WIDTH: f32 = 220.0;
const MIN_WIDTH: f32 = 90.0;

pub(super) fn tab_bar(ui: &mut egui::Ui, model: &Model, out: &mut Commands) {
    let count = model.tabs.len() as f32;
    let spacing = ui.spacing().item_spacing.x;
    let width = ((ui.available_width() + spacing) / count - spacing).clamp(MIN_WIDTH, WIDTH);
    egui::ScrollArea::horizontal()
        .id_salt("pestañas")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for (i, document) in model.tabs.iter().enumerate() {
                    let active = i == model.tabs.active();
                    let response = tab(ui, width, active, |ui| {
                        // De derecha a izquierda: la cruz tiene su lugar y el nombre se corta.
                        let close = ui
                            .add(Button::new(RichText::new("✖").small()).frame(false))
                            .on_hover_text("Cerrar (Ctrl+W)");
                        if close.clicked() {
                            out.push(Command::CloseTab(i));
                        }
                        if document.is_modified() {
                            ui.label("⏺").on_hover_text("Sin guardar");
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let name = RichText::new(&document.name);
                            let name = if active { name.strong() } else { name };
                            ui.add(egui::Label::new(name).truncate().selectable(false));
                        });
                    });
                    let response = response.on_hover_text(&document.name);
                    if response.middle_clicked() {
                        out.push(Command::CloseTab(i));
                    } else if response.clicked() {
                        out.push(Command::ActivateTab(i));
                    }
                    if active && ui.ctx().input(|i| i.pointer.any_released()) {
                        response.scroll_to_me(None);
                    }
                }
            });
        });
}

fn tab(
    ui: &mut egui::Ui,
    width: f32,
    active: bool,
    content: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let height = ui.spacing().interact_size.y;
    // Primero el fondo: lo que se dibuja después, como la cruz, recibe los clics antes.
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), egui::Sense::click());
    let visuals = &ui.visuals().widgets;
    let look = if active {
        &visuals.open
    } else if response.hovered() {
        &visuals.hovered
    } else {
        &visuals.inactive
    };
    ui.painter().rect(
        rect,
        look.corner_radius,
        look.weak_bg_fill,
        look.bg_stroke,
        egui::StrokeKind::Inside,
    );
    if active {
        let mut line = rect;
        line.min.y = line.max.y - 2.0;
        let color = ui.visuals().selection.bg_fill;
        ui.painter().rect_filled(line, 0.0, color);
    }
    let inside = rect.shrink2(vec2(8.0, 0.0));
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(inside)
            .layout(Layout::right_to_left(Align::Center)),
        content,
    );
    response
}
