//! Presentación: una página por vez, a pantalla completa.

use super::View;
use super::pages::{UV, paper};
use super::placement::Placement;
use super::textures::Slot;
use crate::controller::{Command, Commands};
use crate::model::Model;
use crate::model::layout::rotated;
use crate::model::pdf::render::{Job, JobKind};
use crate::platform::IS_MOBILE;
use eframe::egui::{self, Color32, CursorIcon, Rect, Sense, vec2};

/// Segundos sin mover el puntero antes de ocultar los controles.
const IDLE: f64 = 2.0;

impl View {
    /// Al empezar se muestran los controles un momento.
    pub fn presentation_started(&mut self, now: f64) {
        self.pointer_active = now;
    }

    pub fn presentation(&mut self, ui: &mut egui::Ui, model: &Model, out: &mut Commands) {
        let Some(document) = model.tabs.current() else {
            return;
        };
        let ctx = ui.ctx().clone();
        let view = ui.max_rect();
        ui.painter().rect_filled(view, 0.0, Color32::BLACK);

        let sizes = &document.doc.sizes;
        let rotation = document.navigation.rotation;
        let last = document.doc.page_count() - 1;
        let page = document.navigation.current_page.min(last);
        let place = |page: usize| {
            let size = rotated(sizes[page], rotation);
            let scale = (view.width() / size.x).min(view.height() / size.y);
            Placement {
                page,
                rect: Rect::from_center_size(view.center(), size * scale),
                size: sizes[page],
                rotation,
                scale,
            }
        };
        let placement = place(page);

        let response = ui.interact(view, ui.scope_id().with("presentar"), Sense::click());
        let link = response
            .interact_pointer_pos()
            .or(response.hover_pos())
            .and_then(|pos| {
                let (x, y) = placement.to_page(pos);
                Some(document.texts.get(&page)?.link_at(x, y)?.target.clone())
            });
        if response.clicked() {
            // En pantallas táctiles, el borde izquierdo vuelve atrás.
            let left = response
                .interact_pointer_pos()
                .is_some_and(|p| p.x < view.min.x + view.width() * 0.3);
            out.push(match &link {
                Some(link) => Command::FollowLink(link.clone()),
                None if IS_MOBILE && left => Command::PreviousSlide,
                None => Command::NextSlide,
            });
        }
        if response.secondary_clicked() {
            out.push(Command::PreviousSlide);
        }

        // La página actual y las vecinas, para que el cambio sea instantáneo.
        let mut current = None;
        for p in [Some(page), Some(page + 1), page.checked_sub(1)] {
            let Some(p) = p.filter(|&p| p <= last) else {
                continue;
            };
            let Placement { rect, scale, .. } = place(p);
            let size = rect.size() * ctx.pixels_per_point();
            let max_side = ctx.input(|i| i.max_texture_side).min(8192) as f32;
            let limit = (max_side / size.max_elem()).min(1.0);
            let mut job = Job::new(
                JobKind::Presentation,
                p,
                (
                    (size.x * limit).round() as u16,
                    (size.y * limit).round() as u16,
                ),
                scale * ctx.pixels_per_point() * limit,
                rotation,
                model.invert,
            );
            job.revision = document.revision(p);
            let texture = self.textures.get(job, true);
            if p == page {
                current = texture;
            }
        }

        ui.painter()
            .rect_filled(placement.rect, 0.0, paper(model.invert));
        // Hasta que esté lista, se muestra ampliada la que se usaba en la vista normal.
        let texture = current.or_else(|| {
            let t = self.textures.entry(page, Slot::Page)?;
            let same = t.job.rotation == rotation && t.job.invert == model.invert;
            t.handle.clone().filter(|_| same)
        });
        if let Some(texture) = texture {
            ui.painter()
                .image(texture.id(), placement.rect, UV, Color32::WHITE);
        }
        self.draw_marks(ui, document, Slot::Presentation, &placement);

        let now = ctx.input(|i| i.time);
        if ctx.input(|i| i.pointer.velocity().length() > 5.0 || i.pointer.any_down()) {
            self.pointer_active = now;
        }
        let idle = now - self.pointer_active;
        if idle < IDLE {
            ctx.request_repaint_after_secs((IDLE + 0.05 - idle) as f32);
            controls(&ctx, document.id().with("controles"), page, last, out);
            if response.hovered() && link.is_some() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
        } else {
            ctx.set_cursor_icon(CursorIcon::None);
        }
    }
}

fn controls(ctx: &egui::Context, id: egui::Id, page: usize, last: usize, out: &mut Commands) {
    egui::Area::new(id)
        .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -20.0))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.add_enabled(page > 0, egui::Button::new("⏴")).clicked() {
                        out.push(Command::PreviousSlide);
                    }
                    ui.label(format!("{} / {}", page + 1, last + 1));
                    if ui
                        .add_enabled(page < last, egui::Button::new("⏵"))
                        .clicked()
                    {
                        out.push(Command::NextSlide);
                    }
                    ui.separator();
                    if ui.button("Salir").on_hover_text("Esc").clicked() {
                        out.push(Command::StopPresenting);
                    }
                });
            });
        });
}
