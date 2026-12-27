//! Diálogo para crear la firma: dibujarla o elegir una imagen.

use super::View;
use crate::controller::{Command, Commands};
use crate::model::pdf::drawing::smooth;
use crate::model::signature::{INKS, PAD, PEN, Picture, SignatureEditor};
use eframe::egui::{self, Button, Color32, Pos2, Rect, RichText, Sense, Stroke, pos2, vec2};
use std::sync::Arc;

impl View {
    pub(super) fn signature(
        &mut self,
        ctx: &egui::Context,
        editor: &SignatureEditor,
        out: &mut Commands,
    ) {
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("firma")).show(ctx, |ui| {
            // En el teléfono no entra entera.
            let width = PAD[0].min(ui.ctx().content_rect().width() - 40.0);
            ui.set_width(width);
            ui.heading("Tu firma");
            ui.label(if editor.picture.is_some() {
                "Así va a quedar sobre el papel."
            } else {
                "Dibujala acá, o elegí una foto o un escaneo de tu firma en papel."
            });
            ui.add_space(6.0);
            let size = vec2(width, width * PAD[1] / PAD[0]);
            let (area, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
            ui.painter().rect(
                area,
                4.0,
                Color32::WHITE,
                ui.visuals().widgets.noninteractive.bg_stroke,
                egui::StrokeKind::Outside,
            );
            let mut new = editor.clone();
            let mut changed = false;
            if let Some(picture) = &editor.picture {
                self.preview(ui, area, picture);
            } else {
                changed |= pad(ui, area, &response, &mut new);
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if editor.picture.is_some() {
                    let check = ui.checkbox(&mut new.remove_paper, "Quitar el fondo del papel");
                    if check.changed() {
                        new.prepare();
                        changed = true;
                    }
                } else {
                    for (i, (name, [r, g, b])) in INKS.into_iter().enumerate() {
                        let dot = RichText::new("⏺").color(Color32::from_rgb(r, g, b));
                        ui.label(dot);
                        if ui.radio(editor.ink == i, name).clicked() {
                            new.ink = i;
                            changed = true;
                        }
                    }
                }
                let empty = editor.strokes.is_empty() && editor.picture.is_none();
                if ui.add_enabled(!empty, Button::new("Borrar")).clicked() {
                    new = SignatureEditor {
                        ink: editor.ink,
                        ..Default::default()
                    };
                    changed = true;
                }
                if ui.button("Elegir imagen…").clicked() {
                    answer = Some(Command::PickImage);
                }
            });
            if changed {
                out.push(Command::EditSignature(new));
            }
            ui.add_space(6.0);
            ui.weak(
                "Se guarda solo en este dispositivo. Es una firma a la vista, como en papel: no \
                 es una firma digital con certificado.",
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let ready = editor.picture.is_some() || !editor.strokes.is_empty();
                if ui
                    .add_enabled(ready, Button::new("Usar esta firma"))
                    .clicked()
                {
                    answer = Some(Command::SubmitSignature);
                }
                if ui.button("Cancelar").clicked() {
                    answer = Some(Command::CancelSignature);
                }
            });
        });
        let closed = modal.should_close().then_some(Command::CancelSignature);
        if let Some(command) = answer.or(closed) {
            out.push(command);
        }
    }

    fn preview(&mut self, ui: &egui::Ui, area: Rect, picture: &Arc<Picture>) {
        let current = self.signature_preview.as_ref();
        if current.is_none_or(|(p, _)| !Arc::ptr_eq(p, picture)) {
            let size = [picture.width as usize, picture.height as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, &picture.rgba);
            let options = egui::TextureOptions::LINEAR;
            let texture = ui.ctx().load_texture("firma", image, options);
            self.signature_preview = Some((picture.clone(), texture));
        }
        if let Some((_, texture)) = &self.signature_preview {
            let (size, room) = (texture.resolution_vec2(), area.size() * 0.9);
            let size = size * (room.x / size.x).min(room.y / size.y);
            let rect = Rect::from_center_size(area.center(), size);
            ui.painter()
                .image(texture.id(), rect, super::pages::UV, Color32::WHITE);
        }
    }
}

/// El lugar para dibujar. Devuelve si cambió algo.
fn pad(ui: &egui::Ui, area: Rect, response: &egui::Response, editor: &mut SignatureEditor) -> bool {
    let scale = area.width() / PAD[0];
    let to_pad = |p: Pos2| {
        let p = (area.clamp(p) - area.min) / scale;
        [p.x, p.y]
    };
    let mut changed = false;
    if (response.drag_started() || response.clicked())
        && let Some(origin) = ui
            .input(|i| i.pointer.press_origin())
            .or(response.interact_pointer_pos())
    {
        editor.strokes.push(vec![to_pad(origin)]);
        changed = true;
    }
    if response.dragged()
        && let Some(stroke) = editor.strokes.last_mut()
    {
        ui.input(|i| {
            for event in &i.events {
                if let egui::Event::PointerMoved(pos) = event {
                    let point = to_pad(*pos);
                    if stroke.last() != Some(&point) {
                        stroke.push(point);
                        changed = true;
                    }
                }
            }
        });
    }
    if response.drag_stopped()
        && let Some(stroke) = editor.strokes.last_mut()
    {
        *stroke = smooth(stroke);
        changed = true;
    }

    let painter = ui.painter_at(area);
    let y = area.min.y + area.height() * 0.78;
    let guide = Stroke::new(1.0, Color32::from_gray(205));
    painter.hline(area.x_range().shrink(24.0), y, guide);
    let [r, g, b] = INKS[editor.ink].1;
    let (color, width) = (Color32::from_rgb(r, g, b), PEN * scale);
    for stroke in &editor.strokes {
        let points: Vec<Pos2> = stroke
            .iter()
            .map(|p| area.min + pos2(p[0], p[1]).to_vec2() * scale)
            .collect();
        for end in [points.first(), points.last()].into_iter().flatten() {
            painter.circle_filled(*end, width / 2.0, color);
        }
        painter.add(egui::Shape::line(points, Stroke::new(width, color)));
    }
    changed
}
