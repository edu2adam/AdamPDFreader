//! Panel lateral: miniaturas e índice.

use super::View;
use super::pages::UV;
use super::placement::Placement;
use super::textures::Slot;
use crate::controller::{Command, Commands};
use crate::model::document::OpenDocument;
use crate::model::layout::rotated;
use crate::model::pdf::render::{Job, JobKind};
use crate::model::pdf::{Destination, OutlineItem};
use crate::model::{Model, SidebarTab};
use eframe::egui::{self, Align, Button, Color32, Layout, Rect, Sense, Stroke, pos2, vec2};

impl View {
    pub(super) fn sidebar(
        &mut self,
        ui: &mut egui::Ui,
        model: &Model,
        document: &OpenDocument,
        narrow: bool,
        out: &mut Commands,
    ) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (tab, label) in [
                (SidebarTab::Pages, "Páginas"),
                (SidebarTab::Outline, "Índice"),
                (SidebarTab::Bookmarks, "🔖"),
            ] {
                let button = ui.selectable_label(model.sidebar_tab == tab, label);
                let button = match tab {
                    SidebarTab::Bookmarks => button.on_hover_text("Marcadores"),
                    _ => button,
                };
                if button.clicked() {
                    out.push(Command::SetSidebarTab(tab));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("✖").on_hover_text("Ocultar (F4)").clicked() {
                    out.push(Command::SetSidebar(false));
                }
            });
        });
        ui.separator();
        let mut target = None;
        match model.sidebar_tab {
            SidebarTab::Pages => {
                target = self
                    .thumbnails(ui, document)
                    .map(|page| Destination { page, y: None });
            }
            SidebarTab::Bookmarks => target = bookmarks(ui, document, out),
            SidebarTab::Outline if document.doc.outline.is_empty() => {
                ui.weak("Este documento no tiene índice.");
            }
            SidebarTab::Outline => {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        outline_items(ui, &document.doc.outline, 0, &mut target)
                    });
            }
        }
        if let Some(dest) = target {
            out.push(Command::GoTo(dest));
            // En el teléfono el panel tapa la página: ya cumplió su función.
            if narrow {
                out.push(Command::SetSidebar(false));
            }
        }
    }

    /// Dibuja las miniaturas. Devuelve la página que se haya elegido.
    fn thumbnails(&mut self, ui: &mut egui::Ui, document: &OpenDocument) -> Option<usize> {
        let doc = &document.doc;
        let rotation = document.navigation.rotation;
        let current = document.navigation.current_page;
        // Las miniaturas crecen con el panel, en escalones para no redibujarlas a cada píxel.
        let width = ((ui.available_width() - 24.0) / 20.0).floor() * 20.0;
        let width = width.clamp(80.0, 300.0);
        let thumb = vec2(width, width * 1.3);
        let row = thumb.y + 26.0;
        let step = row + ui.spacing().item_spacing.y;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("miniaturas")
            .auto_shrink(false);
        if self.thumbs_current != current {
            self.thumbs_current = current;
            if !self.thumbs_visible.contains(&current) {
                let center = current as f32 * step - ui.available_height() / 2.0;
                area = area.vertical_scroll_offset((center + step / 2.0).max(0.0));
            }
        }

        let mut clicked = None;
        let output = area.show_rows(ui, row, doc.page_count(), |ui, range| {
            for page in range.clone() {
                let (cell, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), row), Sense::click());
                if response.clicked() {
                    clicked = Some(page);
                }
                let size = rotated(doc.sizes[page], rotation);
                let size = size * (thumb.x / size.x).min(thumb.y / size.y);
                let center = pos2(cell.center().x, cell.min.y + thumb.y / 2.0 + 3.0);
                let rect = Rect::from_center_size(center, size);

                let ppp = ui.ctx().pixels_per_point();
                let pixels = size * ppp;
                let scale = pixels.x / rotated(doc.sizes[page], rotation).x;
                let mut job = Job::new(
                    JobKind::Thumbnail,
                    page,
                    (pixels.x.round() as u16, pixels.y.round() as u16),
                    scale,
                    rotation,
                    false,
                );
                job.revision = document.revision(page);
                ui.painter().rect_filled(rect, 0.0, Color32::WHITE);
                if let Some(texture) = self.textures.get(job, true) {
                    ui.painter().image(texture.id(), rect, UV, Color32::WHITE);
                }
                let placement = Placement {
                    page,
                    rect,
                    size: doc.sizes[page],
                    rotation,
                    scale: scale / ppp,
                };
                self.draw_marks(ui, document, Slot::Thumbnail, &placement);
                if document.is_bookmarked(page) {
                    ribbon(ui, rect);
                }
                let selected = page == current;
                let visuals = ui.visuals();
                let stroke = if selected {
                    Stroke::new(2.5, visuals.selection.bg_fill)
                } else if response.hovered() {
                    Stroke::new(1.5, visuals.widgets.hovered.fg_stroke.color)
                } else {
                    visuals.widgets.noninteractive.bg_stroke
                };
                ui.painter()
                    .rect_stroke(rect, 0.0, stroke, egui::StrokeKind::Outside);
                let color = if selected {
                    visuals.strong_text_color()
                } else {
                    visuals.weak_text_color()
                };
                ui.painter().text(
                    pos2(cell.center().x, cell.max.y - 10.0),
                    egui::Align2::CENTER_CENTER,
                    page + 1,
                    egui::FontId::proportional(13.0),
                    color,
                );
            }
            range
        });
        self.thumbs_visible = output.inner;
        clicked
    }
}

/// Señal de página marcada, en la esquina de la miniatura.
fn ribbon(ui: &egui::Ui, page: Rect) {
    let (x, y) = (page.max.x - 18.0, page.min.y);
    let shape = [
        pos2(x, y),
        pos2(x + 10.0, y),
        pos2(x + 10.0, y + 18.0),
        pos2(x + 5.0, y + 13.0),
        pos2(x, y + 18.0),
    ];
    // La muesca de abajo no es convexa: se dibuja en dos mitades.
    let color = Color32::from_rgb(214, 48, 49);
    for half in [[0, 1, 2, 3], [0, 1, 3, 4]] {
        let points = half.map(|i| shape[i]).to_vec();
        ui.painter()
            .add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
    }
}

/// Marcadores del usuario. Devuelve a dónde ir, si se eligió uno.
fn bookmarks(
    ui: &mut egui::Ui,
    document: &OpenDocument,
    out: &mut Commands,
) -> Option<Destination> {
    let current = document.navigation.current_page;
    let label = if document.is_bookmarked(current) {
        "Quitar de esta página"
    } else {
        "Marcar esta página"
    };
    if ui.button(label).on_hover_text("Ctrl+D").clicked() {
        out.push(Command::ToggleBookmark);
    }
    ui.add_space(4.0);
    if document.bookmarks.is_empty() {
        ui.weak("Todavía no marcaste ninguna página.");
    }
    let mut target = None;
    egui::ScrollArea::vertical()
        .id_salt("marcadores")
        .auto_shrink(false)
        .show(ui, |ui| {
            for mark in &document.bookmarks {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("✖").on_hover_text("Quitar").clicked() {
                            out.push(Command::RemoveBookmark(mark.page));
                        }
                        let rename = ui.small_button("✏").on_hover_text("Cambiar el nombre");
                        if rename.clicked() {
                            out.push(Command::EditBookmark(mark.page));
                        }
                        ui.weak((mark.page + 1).to_string());
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let selected = mark.page == current;
                            let button = Button::selectable(selected, &mark.title).truncate();
                            if ui.add(button).on_hover_text(&mark.title).clicked() {
                                target = Some(Destination {
                                    page: mark.page,
                                    y: None,
                                });
                            }
                        });
                    });
                });
            }
        });
    target
}

fn outline_items(
    ui: &mut egui::Ui,
    items: &[OutlineItem],
    depth: usize,
    target: &mut Option<Destination>,
) {
    for (i, item) in items.iter().enumerate() {
        let title = if item.title.is_empty() {
            "(sin título)"
        } else {
            &item.title
        };
        let mut entry = |ui: &mut egui::Ui| {
            let button = Button::selectable(false, title).truncate();
            if ui.add(button).on_hover_text(title).clicked() {
                *target = item.dest;
            }
        };
        if item.children.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(ui.spacing().indent);
                entry(ui);
            });
        } else {
            let id = ui.make_persistent_id((depth, i, title));
            egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                id,
                depth == 0 && items.len() < 12,
            )
            .show_header(ui, |ui| entry(ui))
            .body(|ui| outline_items(ui, &item.children, depth + 1, target));
        }
    }
}
