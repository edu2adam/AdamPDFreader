//! Dibujar sobre las páginas y mover lo que ya se dibujó.

use super::View;
use super::placement::Placement;
use crate::controller::{Command, Commands};
use crate::model::Model;
use crate::model::document::OpenDocument;
use crate::model::pdf::annotations::{Annotation, Kind, SIZES};
use crate::model::pdf::drawing::{Shape, shapes};
use crate::platform::IS_MOBILE;
use eframe::egui::{self, Color32, CursorIcon, Pos2, Rect, Sense, Stroke, StrokeKind, vec2};

/// Segundos entre un trazo y otro para que cuenten como un solo dibujo.
const PAUSE: f64 = 1.0;
const FRAME: Color32 = Color32::from_rgb(40, 120, 255);

/// Dibujo que se está haciendo.
pub(super) struct Drawing {
    page: usize,
    points: Vec<[f32; 2]>,
    /// Sigue al trazo anterior.
    follows: bool,
}

/// Anotación que se está arrastrando.
pub(super) struct Moving {
    /// Punto de la página donde se la agarró.
    from: (f32, f32),
    resize: bool,
    rect: [f32; 4],
}

impl View {
    /// Junta los puntos por los que pasa el puntero. `at` da el lugar de cada uno: página y
    /// punto dentro de ella.
    pub(super) fn draw_with_pointer(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        at: impl Fn(Pos2) -> (usize, f32, f32),
        model: &Model,
        document: &OpenDocument,
        out: &mut Commands,
    ) {
        let kind = model.preferences.mark;
        let now = ui.input(|i| i.time);
        // Con dos dedos se está haciendo zoom.
        if ui.input(|i| i.multi_touch().is_some()) {
            self.drawing = None;
            return;
        }
        let limit = |page: usize, x: f32, y: f32| {
            let (w, h) = document.doc.sizes[page];
            [x.clamp(0.0, w), y.clamp(0.0, h)]
        };
        let start = |pos: Pos2, last: Option<(usize, f64)>| {
            let (page, x, y) = at(pos);
            Drawing {
                page,
                points: vec![limit(page, x, y)],
                follows: last.is_some_and(|(p, time)| p == page && now - time < PAUSE),
            }
        };
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            self.drawing = Some(start(origin, self.last_stroke));
        }
        if response.dragged_by(egui::PointerButton::Primary)
            && let Some(drawing) = &mut self.drawing
        {
            // Todos los movimientos del cuadro: si no, un trazo rápido queda con esquinas.
            let moves: Vec<Pos2> = ui.input(|i| {
                let moves = i.events.iter().filter_map(|e| match e {
                    egui::Event::PointerMoved(pos) => Some(*pos),
                    _ => None,
                });
                moves.chain(i.pointer.latest_pos()).collect()
            });
            let straight = ui.input(|i| i.modifiers.shift);
            for pos in moves {
                let (page, x, y) = at(pos);
                if page != drawing.page {
                    continue;
                }
                let point = limit(page, x, y);
                if kind == Kind::Ink {
                    if drawing.points.last() != Some(&point) {
                        drawing.points.push(point);
                    }
                } else {
                    drawing.points.truncate(1);
                    let first = drawing.points[0];
                    drawing.points.push(if straight {
                        regular(kind, first, point)
                    } else {
                        point
                    });
                }
            }
        }
        let mut done = None;
        if response.drag_stopped() {
            done = self.drawing.take();
        } else if response.clicked()
            && kind == Kind::Ink
            && let Some(pos) = response.interact_pointer_pos()
        {
            done = Some(start(pos, self.last_stroke));
        }
        if let Some(done) = done
            && let Some(new) = finished(&done, model)
        {
            out.push(Command::Draw(new, done.follows));
            self.last_stroke = Some((done.page, now));
        }
    }

    /// El dibujo que se está haciendo, todavía sin terminar.
    pub(super) fn show_drawing(&self, ui: &egui::Ui, model: &Model, placement: &Placement) {
        if let Some(drawing) = &self.drawing
            && drawing.page == placement.page
            && let Some(annotation) = finished(drawing, model)
        {
            for shape in shapes(&annotation) {
                paint(ui.painter(), placement, &shape);
            }
        }
    }

    /// Marco de la anotación elegida, con el que se la mueve. Devuelve su respuesta, para
    /// que también tenga menú contextual.
    pub(super) fn show_picked(
        &mut self,
        ui: &mut egui::Ui,
        document: &OpenDocument,
        placement: &Placement,
        out: &mut Commands,
    ) -> Option<egui::Response> {
        let picked = document.picked.as_ref();
        let picked = picked.filter(|a| a.page == placement.page)?;
        let original = *picked.rects.first()?;
        let shown = self.moving.as_ref().map_or(original, |m| m.rect);
        let frame = placement.to_screen(shown).expand(3.0);
        // Solo la firma cambia de tamaño: es lo único que se pone de una medida fija.
        let handle = (picked.kind == Kind::Signature).then(|| {
            let corner = placement.point([shown[2], shown[3]]);
            Rect::from_center_size(
                corner,
                egui::Vec2::splat(if IS_MOBILE { 30.0 } else { 14.0 }),
            )
        });
        let id = document.id().with("elegida");
        let body = ui.interact(frame.expand(3.0), id, Sense::click_and_drag());
        let grip = handle.map(|r| ui.interact(r.expand(3.0), id.with("tamaño"), Sense::drag()));

        for (response, resize) in [(Some(&body), false), (grip.as_ref(), true)] {
            let Some(response) = response else { continue };
            if response.drag_started_by(egui::PointerButton::Primary)
                && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            {
                self.moving = Some(Moving {
                    from: placement.to_page(origin),
                    resize,
                    rect: original,
                });
            }
            if let Some(moving) = self.moving.as_mut().filter(|m| m.resize == resize)
                && let Some(pos) = response.interact_pointer_pos()
            {
                let (x, y) = placement.to_page(pos);
                let by = (x - moving.from.0, y - moving.from.1);
                let limits = document.doc.sizes[placement.page];
                moving.rect = if resize {
                    resized(original, by, limits)
                } else {
                    moved(original, by, limits)
                };
            }
            if response.drag_stopped()
                && let Some(moving) = self.moving.take()
                && moving.rect != original
            {
                out.push(Command::MovePicked(moving.rect));
            }
            if response.hovered() || response.dragged() {
                ui.ctx().set_cursor_icon(if resize {
                    CursorIcon::ResizeNwSe
                } else {
                    CursorIcon::Move
                });
            }
        }
        if body.double_clicked() && picked.kind == Kind::FreeText {
            let [x0, y0, x1, y1] = original;
            out.push(Command::EditNote(
                picked.page,
                (x0 + x1) / 2.0,
                (y0 + y1) / 2.0,
            ));
        }

        let painter = ui.painter();
        painter.rect_stroke(frame, 2.0, Stroke::new(1.5, FRAME), StrokeKind::Outside);
        if let Some(handle) = handle {
            painter.circle(
                handle.center(),
                handle.width() * 0.4,
                Color32::WHITE,
                Stroke::new(1.5, FRAME),
            );
        }
        Some(body)
    }
}

fn finished(drawing: &Drawing, model: &Model) -> Option<Annotation> {
    let preferences = &model.preferences;
    let kind = preferences.mark;
    let (color, width) = (kind.color(preferences.color), SIZES[preferences.size].1);
    Annotation::drawing(drawing.page, kind, &drawing.points, color, width)
}

/// Con Mayús: líneas derechas o en diagonal, y cuadrados y círculos perfectos.
fn regular(kind: Kind, from: [f32; 2], to: [f32; 2]) -> [f32; 2] {
    let by = vec2(to[0] - from[0], to[1] - from[1]);
    let by = if matches!(kind, Kind::Line | Kind::Arrow) {
        let step = std::f32::consts::FRAC_PI_4;
        egui::Vec2::angled((by.angle() / step).round() * step) * by.length()
    } else {
        let side = by.x.abs().max(by.y.abs());
        vec2(side.copysign(by.x), side.copysign(by.y))
    };
    [from[0] + by.x, from[1] + by.y]
}

/// Corre un rectángulo sin sacarlo de la página.
fn moved(r: [f32; 4], by: (f32, f32), (w, h): (f32, f32)) -> [f32; 4] {
    let shift = |low: f32, high: f32, by: f32, end: f32| by.min(end - high).max(-low);
    let (x, y) = (shift(r[0], r[2], by.0, w), shift(r[1], r[3], by.1, h));
    [r[0] + x, r[1] + y, r[2] + x, r[3] + y]
}

/// Lo agranda o achica desde la esquina de abajo, sin deformarlo.
fn resized(r: [f32; 4], by: (f32, f32), (w, h): (f32, f32)) -> [f32; 4] {
    let (width, height) = (r[2] - r[0], r[3] - r[1]);
    let scale = ((width + by.0) / width).max((height + by.1) / height);
    let most = ((w - r[0]) / width).min((h - r[1]) / height);
    let scale = scale.min(most).max(20.0 / width.max(height));
    [r[0], r[1], r[0] + width * scale, r[1] + height * scale]
}

/// Pinta de forma provisoria una parte de una anotación.
pub(super) fn paint(painter: &egui::Painter, placement: &Placement, shape: &Shape) {
    match shape {
        Shape::Block {
            rect,
            color: [r, g, b],
            multiply,
        } => {
            let alpha = if *multiply { 120 } else { 255 };
            let color = Color32::from_rgba_unmultiplied(*r, *g, *b, alpha);
            painter.rect_filled(placement.to_screen(*rect), 0.0, color);
        }
        Shape::Line {
            points,
            color: [r, g, b],
            width,
        } => {
            let color = Color32::from_rgb(*r, *g, *b);
            let width = width * placement.scale;
            let points: Vec<Pos2> = points.iter().map(|&p| placement.point(p)).collect();
            // egui no redondea las puntas.
            for end in [points.first(), points.last()].into_iter().flatten() {
                painter.circle_filled(*end, width / 2.0, color);
            }
            painter.add(egui::Shape::line(points, Stroke::new(width, color)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mover_y_agrandar_sin_salirse() {
        let (r, page) = ([10.0, 10.0, 110.0, 60.0], (200.0, 300.0));
        assert_eq!(moved(r, (5.0, 6.0), page), [15.0, 16.0, 115.0, 66.0]);
        assert_eq!(moved(r, (500.0, -50.0), page), [100.0, 0.0, 200.0, 50.0]);
        assert_eq!(resized(r, (100.0, 0.0), page), [10.0, 10.0, 200.0, 105.0]);
        assert_eq!(resized(r, (-50.0, -25.0), page), [10.0, 10.0, 60.0, 35.0]);
        assert_eq!(resized(r, (-500.0, -500.0), page)[2], 30.0);
    }

    #[test]
    fn mayus_endereza() {
        let [x, y] = regular(Kind::Line, [0.0, 0.0], [100.0, 8.0]);
        assert!(x > 99.0 && y.abs() < 0.01);
        assert_eq!(
            regular(Kind::Ellipse, [5.0, 5.0], [35.0, -5.0]),
            [35.0, -25.0]
        );
    }
}
