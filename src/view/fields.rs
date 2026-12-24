//! Formularios: campos sobre la página, para completarlos en el lugar.

use super::View;
use super::placement::Placement;
use crate::controller::{Command, Commands};
use crate::model::document::OpenDocument;
use crate::model::pdf::form::{Field, FieldKind, OFF};
use crate::platform::IS_MOBILE;
use eframe::egui::{self, Color32, Key, Rect};
use hayro::hayro_syntax::object::ObjectIdentifier;

/// Campo que se está completando.
pub(super) struct Editing {
    widget: ObjectIdentifier,
    text: String,
    /// Recién abierto: falta poner el cursor o desplegar la lista.
    fresh: bool,
}

/// El campo que está en ese punto, si se puede completar.
pub(super) fn field_at(document: &OpenDocument, page: usize, x: f32, y: f32) -> Option<&Field> {
    document
        .doc
        .fields
        .iter()
        .rev()
        .find(|f| f.page == page && !f.read_only && crate::model::pdf::text::contains(f.rect, x, y))
}

fn is_text(field: &Field) -> bool {
    matches!(field.kind, FieldKind::Text { .. })
}

impl View {
    /// Se hizo clic en un campo.
    pub(super) fn open_field(&mut self, field: &Field, out: &mut Commands) {
        match &field.kind {
            FieldKind::Check { on, radio } => {
                if !field.is_checked() {
                    out.push(Command::Fill(field.group, on.clone()));
                } else if !radio {
                    out.push(Command::Fill(field.group, OFF.into()));
                }
            }
            FieldKind::Text { .. } if IS_MOBILE => out.push(Command::AskField(field.widget)),
            _ => {
                self.editing = Some(Editing {
                    widget: field.widget,
                    text: field.value.clone(),
                    fresh: true,
                });
            }
        }
    }

    /// Hay un campo de texto a medio completar.
    pub fn is_editing_field(&self) -> bool {
        self.editing.is_some()
    }

    /// Da por terminado el campo que se está completando.
    pub fn finish_field(&mut self, document: &OpenDocument, out: &mut Commands) {
        let Some(editing) = self.editing.take() else {
            return;
        };
        let field = document
            .doc
            .fields
            .iter()
            .find(|f| f.widget == editing.widget);
        if let Some(field) = field
            && field.value != editing.text
        {
            out.push(Command::Fill(field.group, editing.text));
        }
    }

    /// Marca los campos de una página y, si se está completando uno, lo muestra.
    pub(super) fn draw_fields(
        &mut self,
        ui: &mut egui::Ui,
        document: &OpenDocument,
        placement: &Placement,
        out: &mut Commands,
    ) {
        for (i, field) in document.doc.fields.iter().enumerate() {
            if field.page != placement.page || field.read_only {
                continue;
            }
            let rect = placement.to_screen(field.rect);
            if self
                .editing
                .as_ref()
                .is_none_or(|e| e.widget != field.widget)
            {
                let tint = Color32::from_rgba_unmultiplied(60, 130, 255, 34);
                ui.painter().rect_filled(rect, 1.0, tint);
            } else if is_text(field) {
                self.edit_text(ui, document, i, rect, placement.scale, out);
            } else {
                self.choose(ui, document, i, rect, out);
            }
        }
    }

    fn edit_text(
        &mut self,
        ui: &mut egui::Ui,
        document: &OpenDocument,
        index: usize,
        rect: Rect,
        scale: f32,
        out: &mut Commands,
    ) {
        let field = &document.doc.fields[index];
        let FieldKind::Text {
            multiline,
            password,
            max_len,
            ..
        } = field.kind
        else {
            return;
        };
        let Some(editing) = &mut self.editing else {
            return;
        };
        // Sobre el papel, con los colores del papel, aunque el tema sea oscuro.
        ui.painter().rect_filled(rect, 1.0, Color32::WHITE);
        let border = egui::Stroke::new(1.5, Color32::from_rgb(40, 110, 230));
        ui.painter()
            .rect_stroke(rect, 1.0, border, egui::StrokeKind::Outside);
        let font = egui::FontId::proportional((field.font_size * scale).clamp(6.0, 200.0));
        let mut edit = if multiline {
            egui::TextEdit::multiline(&mut editing.text)
        } else {
            egui::TextEdit::singleline(&mut editing.text)
        };
        edit = edit
            .id_salt(("campo", index))
            .password(password)
            .font(font)
            .text_color(Color32::BLACK)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::symmetric(2, 0))
            .min_size(rect.size())
            .desired_width(rect.width())
            .align(if multiline {
                egui::Align2::LEFT_TOP
            } else {
                egui::Align2::LEFT_CENTER
            });
        if let Some(max) = max_len {
            edit = edit.char_limit(max);
        }
        let response = ui
            .scope(|ui| {
                ui.visuals_mut().text_cursor.stroke.color = Color32::BLACK;
                ui.visuals_mut().selection.bg_fill = Color32::from_rgb(170, 205, 255);
                ui.put(rect, edit)
            })
            .inner;
        if std::mem::take(&mut editing.fresh) {
            response.request_focus();
            return;
        }
        if response.has_focus() {
            return;
        }
        let (cancel, tab, back) = ui.input(|i| {
            (
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Tab),
                i.modifiers.shift,
            )
        });
        if cancel {
            self.editing = None;
            return;
        }
        self.finish_field(document, out);
        if tab {
            // Tab pasa al campo de texto siguiente, dando la vuelta al final.
            let fields = &document.doc.fields;
            let step = if back { fields.len() - 1 } else { 1 };
            let next = (1..=fields.len())
                .map(|n| (index + n * step) % fields.len())
                .find(|&i| is_text(&fields[i]) && !fields[i].read_only);
            if let Some(next) = next.filter(|&i| i != index) {
                self.open_field(&fields[next], out);
                out.push(Command::ShowField(fields[next].widget));
            }
        }
    }

    /// Lista de opciones, desplegada debajo del campo.
    fn choose(
        &mut self,
        ui: &mut egui::Ui,
        document: &OpenDocument,
        index: usize,
        rect: Rect,
        out: &mut Commands,
    ) {
        let field = &document.doc.fields[index];
        let FieldKind::Choice {
            options, editable, ..
        } = &field.kind
        else {
            return;
        };
        let Some(editing) = &mut self.editing else {
            return;
        };
        let id = document.id().with(("opciones", index));
        if std::mem::take(&mut editing.fresh) {
            // Recién en el próximo cuadro: el clic que la abre también la cerraría.
            egui::Popup::open_id(ui.ctx(), id);
            ui.ctx().request_repaint();
            return;
        }
        if !egui::Popup::is_id_open(ui.ctx(), id) {
            self.finish_field(document, out);
            return;
        }
        let mut chosen = None;
        egui::Popup::new(id, ui.ctx().clone(), rect, ui.layer_id())
            .open_memory(None)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(rect.width().clamp(120.0, 400.0));
                if *editable {
                    let edit = ui.text_edit_singleline(&mut editing.text);
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        chosen = Some(editing.text.clone());
                    }
                    ui.separator();
                }
                egui::ScrollArea::vertical()
                    .max_height(260.0)
                    .show(ui, |ui| {
                        for (value, label) in options {
                            let label = if label.is_empty() { "(vacío)" } else { label };
                            if ui.selectable_label(*value == field.value, label).clicked() {
                                chosen = Some(value.clone());
                            }
                        }
                    });
            });
        if let Some(value) = chosen {
            egui::Popup::close_id(ui.ctx(), id);
            editing.text = value;
            self.finish_field(document, out);
        }
    }
}
