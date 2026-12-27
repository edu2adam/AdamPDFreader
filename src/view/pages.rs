//! Las páginas del documento y lo que se hace sobre ellas con el puntero.

use super::View;
use super::advanced::{draw_changes, draw_zones};
use super::annotate::paint;
use super::fields::field_at;
use super::placement::Placement;
use super::textures::{Slot, Texture};
use crate::controller::{Command, Commands};
use crate::model::document::OpenDocument;
use crate::model::layout::{Spread, UNITS, rotated};
use crate::model::navigation::Navigation;
use crate::model::pdf::LinkTarget;
use crate::model::pdf::annotations::{Annotation, Kind};
use crate::model::pdf::drawing::shapes;
use crate::model::pdf::form::{Field, FieldKind};
use crate::model::pdf::render::{Job, JobKind};
use crate::model::selection::Selection;
use crate::model::{Model, Tool};
use crate::platform::IS_MOBILE;
use eframe::egui::{self, Color32, CursorIcon, Pos2, Rect, Sense, Vec2, pos2, vec2};
use std::ops::Range;

/// Tope de píxeles de una página completa. Con más zoom se dibuja solo la zona visible.
const MAX_PAGE_PIXELS: f32 = if IS_MOBILE { 5.0e6 } else { 9.0e6 };
/// Las zonas se piden en múltiplos de este tamaño, para no redibujar por cada píxel.
const REGION_STEP: f32 = 256.0;
/// Tiempo sin cambios de zoom antes de volver a dibujar en la resolución final.
const ZOOM_SETTLE: f64 = 0.12;

/// La textura completa, para dibujarla sin recortes.
pub(super) const UV: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));

/// Lo que se terminó viendo en un cuadro.
pub struct Shown {
    pub offset: Vec2,
    pub current_page: usize,
    pub pages: Range<usize>,
}

/// Color del papel, que se ve hasta que la página está dibujada.
pub(super) fn paper(invert: bool) -> Color32 {
    if invert {
        Color32::from_gray(24)
    } else {
        Color32::WHITE
    }
}

fn placement(document: &OpenDocument, page: usize, rect: Rect) -> Placement {
    Placement {
        page,
        rect,
        size: document.doc.sizes[page],
        rotation: document.navigation.rotation,
        scale: document.navigation.zoom * UNITS,
    }
}

impl View {
    pub(super) fn canvas(
        &mut self,
        ui: &mut egui::Ui,
        model: &Model,
        document: &OpenDocument,
        out: &mut Commands,
    ) -> Shown {
        let navigation = &document.navigation;
        let view = ui.available_rect_before_wrap();

        // Ctrl+rueda o pellizco: zoom centrado en el puntero.
        let (zoom_delta, pointer, touch) = ui
            .ctx()
            .input(|i| (i.zoom_delta(), i.pointer.latest_pos(), i.multi_touch()));
        let focus = touch.map(|t| t.center_pos).or(pointer);
        if let Some(focus) = focus.filter(|&p| zoom_delta != 1.0 && view.contains(p)) {
            out.push(Command::ZoomAt(zoom_delta, focus - view.min));
        }

        let mut area = egui::ScrollArea::both()
            .id_salt(document.id())
            .auto_shrink(false)
            .content_margin(0.0)
            .scroll_source(egui::scroll_area::ScrollSource {
                drag: match model.tool {
                    Tool::Hand => egui::scroll_area::DragScroll::Always,
                    _ => egui::scroll_area::DragScroll::Never,
                },
                ..Default::default()
            });
        if let Some(offset) = navigation.pending_offset() {
            area = area.scroll_offset(offset);
            // Si el documento se alargó, egui todavía no lo sabe: creería que se pasó del
            // final y volvería atrás con el rebote.
            ui.spacing_mut().scroll.kinetic.rubber_band = false;
        }
        // Sin el difuminado de los bordes, que taparía parte del documento.
        ui.spacing_mut().scroll.fade.strength = 0.0;
        let output = area.show_viewport(ui, |ui, visible| {
            let content = ui.max_rect().min;
            ui.allocate_rect(
                Rect::from_min_size(content, navigation.layout.size),
                Sense::empty(),
            );
            let shown = navigation.layout.visible(visible.min.y, visible.max.y);
            self.pages(ui, content.to_vec2(), &shown, view, model, document, out);
            let current = visible.min.y + visible.height() * 0.35;
            (shown, navigation.layout.page_at(current))
        });
        let (pages, current_page) = output.inner;
        Shown {
            offset: output.state.clamped_offset(),
            current_page,
            pages,
        }
    }

    #[expect(clippy::too_many_arguments)]
    fn pages(
        &mut self,
        ui: &mut egui::Ui,
        content: Vec2,
        shown: &Range<usize>,
        view: Rect,
        model: &Model,
        document: &OpenDocument,
        out: &mut Commands,
    ) {
        let sense = match model.tool {
            Tool::Hand => Sense::click(),
            _ => Sense::click_and_drag(),
        };
        let response = ui.interact(view, ui.scope_id().with("paginas"), sense);
        self.interact(ui, &response, content, model, document, out);
        response.context_menu(|ui| self.context_menu(ui, document, out));

        // Primero las páginas visibles; después, las vecinas, para que el avance sea fluido.
        for page in shown.clone() {
            let rect = document.navigation.layout.pages[page].translate(content);
            let placement = self.draw_page(ui, document, page, rect, view, model.invert);
            self.draw_fields(ui, document, &placement, out);
            draw_sentence(ui, model, document, &placement);
            self.show_drawing(ui, model, &placement);
            if let Some(response) = self.show_picked(ui, document, &placement, out) {
                if response.secondary_clicked()
                    && let Some(pos) = response.interact_pointer_pos()
                {
                    let (x, y) = placement.to_page(pos);
                    self.menu_at = Some((page, x, y));
                }
                response.context_menu(|ui| self.context_menu(ui, document, out));
            }
        }
        let start = shown.start;
        let neighbors = [
            shown.end,
            start.wrapping_sub(1),
            shown.end + 1,
            start.wrapping_sub(2),
        ];
        // De a dos páginas, la fila vecina tiene dos.
        let count = if document.navigation.spread == Spread::Single {
            2
        } else {
            4
        };
        for page in neighbors.into_iter().take(count) {
            if page < document.doc.page_count() {
                self.page_texture(ui.ctx(), document, page, model.invert);
            }
        }
    }

    fn context_menu(&self, ui: &mut egui::Ui, document: &OpenDocument, out: &mut Commands) {
        let Some((page, x, y)) = self.menu_at else {
            return;
        };
        let mut option = |ui: &mut egui::Ui, label: &str, command: Command| {
            if ui.button(label).clicked() {
                out.push(command);
                ui.close();
            }
        };
        if document.selection.is_some() {
            option(ui, "Copiar", Command::CopySelection);
            option(ui, "Leer en voz alta", Command::Read);
            for (label, kind) in [
                ("Resaltar", Kind::Highlight),
                ("Subrayar", Kind::Underline),
                ("Tachar", Kind::StrikeOut),
            ] {
                option(ui, label, Command::MarkSelection(kind));
            }
            ui.separator();
        }
        if let Some(annotation) = document.annotation_at(page, x, y) {
            match annotation.kind {
                Kind::Note => option(ui, "Editar nota…", Command::EditNote(page, x, y)),
                Kind::FreeText => option(ui, "Editar texto…", Command::EditNote(page, x, y)),
                Kind::Signature => {}
                _ => option(ui, "Comentario…", Command::EditNote(page, x, y)),
            }
            if annotation.kind.is_movable() && document.picked.as_ref() != Some(annotation) {
                option(ui, "Mover", Command::Pick(Some(annotation.clone())));
            }
            let remove = format!("Quitar {}", annotation.kind.name().to_lowercase());
            option(ui, &remove, Command::RemoveAnnotation(page, x, y));
            ui.separator();
        }
        option(ui, "Leer desde acá", Command::ReadFrom(page, x, y));
        option(ui, "Agregar nota acá…", Command::AddNote(page, x, y));
        option(ui, "Escribir texto acá…", Command::AddText(page, x, y));
    }

    // --- Dibujo ------------------------------------------------------------------------------

    /// Textura de la página completa, aunque todavía sea de otra resolución.
    fn page_texture(
        &mut self,
        ctx: &egui::Context,
        document: &OpenDocument,
        page: usize,
        invert: bool,
    ) -> Option<egui::TextureHandle> {
        let (_, scale) = scales(ctx, document, page);
        let rotation = document.navigation.rotation;
        let size = rotated(document.doc.sizes[page], rotation) * scale;
        let mut job = Job::new(
            JobKind::Page,
            page,
            (size.x.round() as u16, size.y.round() as u16),
            scale,
            rotation,
            invert,
        );
        job.revision = document.revision(page);
        self.textures.get(job, settled(ctx, &document.navigation))
    }

    fn draw_page(
        &mut self,
        ui: &egui::Ui,
        document: &OpenDocument,
        page: usize,
        rect: Rect,
        view: Rect,
        invert: bool,
    ) -> Placement {
        let ctx = ui.ctx();
        let painter = ui.painter();
        let ppp = ctx.pixels_per_point();
        // Alineada a píxeles enteros, para que el texto no salga borroso.
        let snap = |p: Pos2| pos2((p.x * ppp).round() / ppp, (p.y * ppp).round() / ppp);
        let rect = Rect::from_min_size(snap(rect.min), rect.size());

        let shadow = egui::epaint::Shadow {
            offset: [0, 1],
            blur: 6,
            spread: 0,
            color: Color32::from_black_alpha(70),
        };
        painter.add(shadow.as_shape(rect, 0.0));
        painter.rect_filled(rect, 0.0, paper(invert));

        let (ideal, capped) = scales(ctx, document, page);
        if let Some(texture) = self.page_texture(ctx, document, page, invert) {
            let exact = texture.resolution_vec2() / ppp;
            let same_size = (exact - rect.size()).abs().max_elem() < 1.5 / ppp;
            let target = if same_size {
                Rect::from_min_size(rect.min, exact)
            } else {
                rect
            };
            painter.image(texture.id(), target, UV, Color32::WHITE);
        } else if let Some(Texture { handle: None, .. }) = self.textures.entry(page, Slot::Page) {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "No se pudo mostrar esta página",
                egui::FontId::proportional(16.0),
                Color32::GRAY,
            );
        }

        if ideal > capped * 1.02 {
            self.draw_region(ui, document, page, rect, view, ideal, invert);
        }
        let placement = placement(document, page, rect);
        self.draw_marks(ui, document, Slot::Page, &placement);
        self.draw_overlays(ui, document, &placement);
        draw_changes(ui, document, &placement);
        draw_zones(ui, document, &placement);
        placement
    }

    /// Con mucho zoom, encima de la página se dibuja la zona visible en alta resolución.
    #[expect(clippy::too_many_arguments)]
    fn draw_region(
        &mut self,
        ui: &egui::Ui,
        document: &OpenDocument,
        page: usize,
        rect: Rect,
        view: Rect,
        scale: f32,
        invert: bool,
    ) {
        let navigation = &document.navigation;
        let ctx = ui.ctx();
        let ppp = ctx.pixels_per_point();
        let full = rotated(document.doc.sizes[page], navigation.rotation) * scale;
        let seen = rect.intersect(view);
        if !seen.is_positive() {
            return;
        }
        let min = (((seen.min - rect.min) * ppp) / REGION_STEP).floor() * REGION_STEP;
        let max = ((((seen.max - rect.min) * ppp) / REGION_STEP).ceil() * REGION_STEP).min(full);
        let max_side = ctx.input(|i| i.max_texture_side).min(8192) as f32;
        let size = (max - min).min(Vec2::splat(max_side));
        let mut job = Job::new(
            JobKind::Region {
                x: min.x as u32,
                y: min.y as u32,
            },
            page,
            (size.x.ceil() as u16, size.y.ceil() as u16),
            scale,
            navigation.rotation,
            invert,
        );
        job.revision = document.revision(page);
        if let Some(texture) = self.textures.get(job, settled(ctx, navigation)) {
            // Puede ser la zona de hace un instante: se ubica según sus propios datos.
            let Some(entry) = self.textures.entry(page, Slot::Region) else {
                return;
            };
            let JobKind::Region { x, y } = entry.job.kind else {
                return;
            };
            let to_screen = navigation.zoom * UNITS / entry.job.scale();
            let target = Rect::from_min_size(
                rect.min + vec2(x as f32, y as f32) * to_screen,
                texture.resolution_vec2() * to_screen,
            );
            ui.painter().image(texture.id(), target, UV, Color32::WHITE);
        }
    }

    /// Pinta las anotaciones de forma provisoria, hasta que esté listo el dibujo que las
    /// incluye.
    pub(super) fn draw_marks(
        &self,
        ui: &egui::Ui,
        document: &OpenDocument,
        slot: Slot,
        placement: &Placement,
    ) {
        let page = placement.page;
        let revision = document.revision(page);
        if self
            .textures
            .entry(page, slot)
            .is_none_or(|t| t.job.revision == revision)
        {
            return;
        }
        let paint = |annotation: &Annotation| {
            for shape in shapes(annotation) {
                paint(ui.painter(), placement, &shape);
            }
        };
        for annotation in document.pending.iter().filter(|a| a.page == page) {
            paint(annotation);
        }
        if let Some(text) = document.texts.get(&page) {
            for mark in text.marks.iter().filter(|m| !m.has_appearance) {
                paint(&mark.annotation);
            }
        }
    }

    /// Zona que se está marcando, coincidencias de la búsqueda y texto seleccionado.
    fn draw_overlays(&self, ui: &egui::Ui, document: &OpenDocument, placement: &Placement) {
        let page = placement.page;
        // Zona que se está marcando.
        if let Some((p, a, b)) = self.area
            && p == page
        {
            let r = Rect::from_two_pos(a, b);
            let r = placement.to_screen([r.min.x, r.min.y, r.max.x, r.max.y]);
            let color = if self.area_is_zone {
                Color32::from_black_alpha(130)
            } else {
                Color32::from_rgba_unmultiplied(255, 210, 0, 90)
            };
            ui.painter().rect_filled(r, 0.0, color);
        }
        let Some(text) = document.texts.get(&page) else {
            return;
        };
        let paint = |range: Range<usize>, color: Color32| {
            for r in text.highlight_rects(range) {
                ui.painter().rect_filled(placement.to_screen(r), 2.0, color);
            }
        };
        let current = document.search.current_range();
        for range in document.search.matches.get(&page).into_iter().flatten() {
            let is_current = current
                .as_ref()
                .is_some_and(|(p, r)| *p == page && r == range);
            let color = if is_current {
                Color32::from_rgba_unmultiplied(255, 120, 0, 120)
            } else {
                Color32::from_rgba_unmultiplied(255, 210, 0, 90)
            };
            paint(range.clone(), color);
        }
        if let Some(range) = document.selected_range(page) {
            paint(range, Color32::from_rgba_unmultiplied(40, 120, 255, 85));
        }
    }

    // --- Puntero -----------------------------------------------------------------------------

    fn interact(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        content: Vec2,
        model: &Model,
        document: &OpenDocument,
        out: &mut Commands,
    ) {
        let tool = model.tool;
        let Some(pos) = response.interact_pointer_pos().or(response.hover_pos()) else {
            return;
        };
        // Página que está a esa altura y punto dentro de ella.
        let layout = &document.navigation.layout;
        let locate = |pos: Pos2| {
            let page = layout.page_near(pos - content);
            let placement = placement(document, page, layout.pages[page].translate(content));
            let (x, y) = placement.to_page(pos);
            (page, placement.rect, x, y)
        };
        let (page, page_rect, x, y) = locate(pos);
        let text = document.texts.get(&page);
        let link = text
            .filter(|_| page_rect.contains(pos))
            .and_then(|t| t.link_at(x, y))
            .map(|l| l.target.clone());

        let on_page = page_rect.contains(pos);
        let field = field_at(document, page, x, y).filter(|_| on_page);
        let annotation = document.annotation_at(page, x, y);

        if response.secondary_clicked() {
            self.menu_at = Some((page, x, y));
        }

        let mark = model.preferences.mark;
        if tool == Tool::Mark && mark.is_drawing() {
            let at = |pos: Pos2| {
                let (page, _, x, y) = locate(pos);
                (page, x, y)
            };
            self.draw_with_pointer(ui, response, at, model, document, out);
            if response.clicked() || response.drag_started() {
                self.finish_field(document, out);
            }
            if response.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            }
            return;
        }
        // Las notas y los textos se ponen con un clic; al arrastrar, seleccionan como siempre.
        let marking = tool == Tool::Mark && mark.marks_text();
        if response.drag_stopped() && marking {
            if let Some((page, a, b)) = self.area.take() {
                let r = Rect::from_two_pos(a, b);
                if r.width() > 3.0 && r.height() > 3.0 {
                    out.push(Command::AddAnnotation(Annotation::new(
                        page,
                        mark,
                        vec![[r.min.x, r.min.y, r.max.x, r.max.y]],
                        mark.color(model.preferences.color),
                    )));
                }
            }
            out.push(Command::MarkSelection(mark));
            return;
        }

        let redacting = tool == Tool::Redact;
        if response.drag_stopped() && redacting {
            if let Some((page, a, b)) = self.area.take() {
                let r = Rect::from_two_pos(a, b);
                if r.width() > 2.0 && r.height() > 2.0 {
                    let zone = [r.min.x, r.min.y, r.max.x, r.max.y];
                    out.push(Command::AddZone(page, zone));
                }
            } else {
                out.push(Command::AddSelectedZones);
            }
            return;
        }

        if response.dragged_by(egui::PointerButton::Primary) && tool != Tool::Hand {
            let mut selection = document.selection;
            // El arrastre empieza donde se apretó el botón, no donde egui lo detectó.
            if response.drag_started()
                && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            {
                let (page, _, x, y) = locate(origin);
                let text = document.texts.get(&page);
                // En una página escaneada no hay letras: se marca un rectángulo.
                let no_text = text.is_some_and(|t| t.chars.is_empty());
                // Al censurar, también cuando no se empieza justo sobre una letra.
                let off_text = text.is_none_or(|t| !t.is_over_text(x, y));
                let by_area = (no_text && marking) || (off_text && redacting);
                self.area = by_area.then_some((page, pos2(x, y), pos2(x, y)));
                self.area_is_zone = redacting;
                let caret = text.filter(|_| !by_area).and_then(|t| t.caret_at(x, y));
                selection = caret.map(|i| Selection {
                    anchor: (page, i),
                    head: (page, i),
                });
            }
            if let Some((start_page, _, end)) = &mut self.area {
                if *start_page == page {
                    let (w, h) = document.doc.sizes[page];
                    *end = pos2(x.clamp(0.0, w), y.clamp(0.0, h));
                }
            } else if let Some(caret) = text.and_then(|t| t.caret_at(x, y))
                && let Some(selection) = &mut selection
            {
                selection.head = (page, caret);
            }
            if selection != document.selection {
                out.push(Command::Select(selection));
            }
            autoscroll(ui, response.rect, pos, out);
            ui.ctx().set_cursor_icon(CursorIcon::Text);
            return;
        }

        if redacting {
            if response.clicked() {
                out.push(Command::Select(None));
                self.finish_field(document, out);
                out.push(Command::RemoveZone(page, x, y));
            }
            if response.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            }
            return;
        }

        if response.double_clicked() {
            let word = text.and_then(|t| t.word_at(x, y));
            out.push(Command::Select(word.map(|word| Selection {
                anchor: (page, word.start),
                head: (page, word.end),
            })));
            if marking {
                out.push(Command::MarkSelection(mark));
            }
        } else if response.clicked() {
            out.push(Command::Select(None));
            self.finish_field(document, out);
            let movable = annotation.filter(|a| on_page && a.kind.is_movable());
            out.push(Command::Pick(movable.cloned()));
            if tool == Tool::Sign {
                if on_page {
                    out.push(Command::PlaceSignature(page, x, y));
                }
            } else if movable.is_some() {
                // Ya quedó elegida.
            } else if let Some(field) = field {
                self.open_field(field, out);
            } else if on_page && annotation.is_some_and(|a| a.kind == Kind::Note) {
                out.push(Command::EditNote(page, x, y));
            } else if on_page && tool == Tool::Mark && mark == Kind::Note {
                out.push(Command::AddNote(page, x, y));
            } else if on_page && tool == Tool::Mark && mark == Kind::FreeText {
                out.push(Command::AddText(page, x, y));
            } else if let Some(link) = &link {
                out.push(Command::FollowLink(link.clone()));
            }
        }

        if response.hovered() {
            let on_text_field = |f: &Field| matches!(f.kind, FieldKind::Text { .. });
            let icon = if tool == Tool::Sign {
                CursorIcon::Crosshair
            } else if field.is_some_and(on_text_field) {
                CursorIcon::Text
            } else if link.is_some()
                || field.is_some()
                || annotation.is_some_and(|a| a.kind == Kind::Note || a.kind.is_movable())
            {
                CursorIcon::PointingHand
            } else if tool == Tool::Hand {
                if ui.input(|i| i.pointer.primary_down()) {
                    CursorIcon::Grabbing
                } else {
                    CursorIcon::Grab
                }
            } else if text.is_some_and(|t| t.is_over_text(x, y)) {
                CursorIcon::Text
            } else {
                CursorIcon::Default
            };
            ui.ctx().set_cursor_icon(icon);
            // Mostrar a dónde lleva un enlace antes de abrirlo.
            if let Some(LinkTarget::Url(url)) = link
                && !IS_MOBILE
            {
                response.clone().on_hover_text_at_pointer(url);
            } else if let Some(annotation) =
                annotation.filter(|a| !a.text.is_empty() && !a.kind.is_immediate())
                && on_page
                && !IS_MOBILE
            {
                response.clone().on_hover_text_at_pointer(&annotation.text);
            }
        }
    }
}

/// Resalta la frase que se está leyendo en voz alta.
fn draw_sentence(ui: &egui::Ui, model: &Model, document: &OpenDocument, placement: &Placement) {
    if let Some(reading) = &model.reading
        && reading.page == placement.page
        && let Some(sentence) = reading.current()
        && let Some(text) = document.texts.get(&reading.page)
    {
        let color = Color32::from_rgba_unmultiplied(0, 170, 130, 75);
        for rect in text.highlight_rects(sentence.range.clone()) {
            ui.painter()
                .rect_filled(placement.to_screen(rect), 2.0, color);
        }
    }
}

/// Si pasó un instante sin cambios de zoom y ya vale la pena dibujar.
fn settled(ctx: &egui::Context, navigation: &Navigation) -> bool {
    let wait = ZOOM_SETTLE - (ctx.input(|i| i.time) - navigation.last_zoom_change);
    if wait > 0.0 {
        ctx.request_repaint_after_secs(wait as f32 + 0.01);
    }
    wait <= 0.0
}

/// Escala en píxeles por punto PDF: la ideal y la que entra en el tope de memoria.
fn scales(ctx: &egui::Context, document: &OpenDocument, page: usize) -> (f32, f32) {
    let ideal = document.navigation.zoom * UNITS * ctx.pixels_per_point();
    let (w, h) = document.doc.sizes[page];
    let max_side = ctx.input(|i| i.max_texture_side).min(8192) as f32;
    let limit = (MAX_PAGE_PIXELS / (w * h)).sqrt().min(max_side / w.max(h));
    (ideal, ideal.min(limit))
}

/// Al seleccionar cerca del borde, la vista avanza sola.
fn autoscroll(ui: &egui::Ui, view: Rect, pos: Pos2, out: &mut Commands) {
    let speed = if pos.y < view.min.y + 20.0 {
        pos.y - (view.min.y + 20.0)
    } else if pos.y > view.max.y - 20.0 {
        pos.y - (view.max.y - 20.0)
    } else {
        return;
    };
    let dt = ui.input(|i| i.stable_dt).min(0.1);
    out.push(Command::ScrollBy(vec2(0.0, speed * 12.0 * dt)));
}
