//! Listas del panel lateral: anotaciones y resultados de la búsqueda.

use super::{View, theme};
use crate::controller::{Command, Commands};
use crate::model::document::OpenDocument;
use crate::model::pdf::Destination;
use crate::model::pdf::text::PageText;
use crate::model::search::context;
use crate::model::summary::{Item, has_text};
use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{self, Align, Button, Layout, RichText, Sense, TextStyle, vec2};

/// Todas las anotaciones del documento. Devuelve a dónde ir, si se eligió una.
pub(super) fn annotations(
    ui: &mut egui::Ui,
    document: &OpenDocument,
    out: &mut Commands,
) -> Option<Destination> {
    let (summary, complete) = (&document.summary, document.is_summary_complete());
    let ready = complete && has_text(summary);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(ready, Button::new("Exportar…"))
            .on_hover_text("Guardar lo marcado y las notas en un archivo de texto")
            .clicked()
        {
            out.push(Command::ExportSummary);
        }
        if ui
            .add_enabled(ready, Button::new("Copiar"))
            .on_hover_text("Copiar lo marcado y las notas, para pegarlo en otro programa")
            .clicked()
        {
            out.push(Command::CopySummary);
        }
        if !complete {
            ui.spinner();
        }
    });
    ui.add_space(4.0);
    if summary.is_empty() {
        ui.weak(if complete {
            "Todavía no hay anotaciones en este documento."
        } else {
            "Buscando anotaciones…"
        });
    }
    let mut target = None;
    egui::ScrollArea::vertical()
        .id_salt("anotaciones")
        .auto_shrink(false)
        .show(ui, |ui| {
            for (page, items) in summary.pages() {
                ui.add_space(4.0);
                ui.label(RichText::new(format!("Página {}", page + 1)).strong());
                for (i, item) in items.iter().enumerate() {
                    ui.push_id((page, i), |ui| {
                        if annotation(ui, item, out) {
                            let y = item.annotation.rects.first().map(|r| r[1]);
                            let y = y.map(|y| document.navigation.with_context(y));
                            target = Some(Destination { page, y });
                        }
                    });
                }
            }
        });
    target
}

/// Una entrada de la lista. Devuelve si se la eligió.
fn annotation(ui: &mut egui::Ui, item: &Item, out: &mut Commands) -> bool {
    let annotation = &item.annotation;
    let normal = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    let font = TextStyle::Body.resolve(ui.style());
    let small = TextStyle::Small.resolve(ui.style());
    let mut job = LayoutJob::default();
    let dot = TextFormat::simple(font.clone(), theme::color(annotation.color));
    job.append("⏺ ", 0.0, dot);
    let (text, note) = (item.excerpt.as_str(), annotation.text.trim());
    let main = [text, note, annotation.kind.name()];
    let main = main.into_iter().find(|t| !t.is_empty()).unwrap_or_default();
    job.append(&shorten(main, 160), 0.0, TextFormat::simple(font, normal));
    if !text.is_empty() && !note.is_empty() {
        let note = format!("\n{}", shorten(note, 100));
        job.append(&note, 0.0, TextFormat::simple(small, weak));
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        // Lo que queda después del botón de quitar.
        let width = (ui.available_width() - 34.0).max(60.0);
        let entry = ui.allocate_ui_with_layout(
            vec2(width, 0.0),
            Layout::top_down_justified(Align::Min),
            |ui| {
                let button = Button::new(job).frame_when_inactive(false).wrap();
                ui.add(button).on_hover_text(annotation.kind.name())
            },
        );
        if ui.small_button("✖").on_hover_text("Quitar").clicked() {
            out.push(Command::Remove(annotation.clone()));
        }
        entry.inner.clicked()
    })
    .inner
}

/// En un renglón y sin pasarse de `max` letras.
pub(super) fn shorten(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).collect();
    if text.chars().nth(max).is_some() {
        out.push('…');
    }
    out.replace('\n', " ")
}

impl View {
    /// Resultados de la búsqueda, con las palabras que rodean a cada uno.
    pub(super) fn matches(
        &mut self,
        ui: &mut egui::Ui,
        document: &OpenDocument,
        narrow: bool,
        out: &mut Commands,
    ) {
        let search = &document.search;
        if !search.is_active() {
            if ui.button("Buscar…").on_hover_text("Ctrl+F").clicked() {
                out.push(Command::OpenSearch);
            }
            ui.add_space(4.0);
            ui.weak("Acá va a aparecer cada lugar donde está lo que busques.");
            return;
        }
        let (total, loaded) = (search.total(), document.texts_loaded());
        ui.horizontal(|ui| {
            ui.label(match total {
                0 => "Sin resultados".to_owned(),
                1 => "1 resultado".to_owned(),
                n => format!("{n} resultados"),
            });
            if loaded < document.doc.page_count() {
                ui.spinner();
            }
        });
        ui.add_space(4.0);

        let font = TextStyle::Body.resolve(ui.style());
        let line = ui.text_style_height(&TextStyle::Body);
        let row = line * 2.0 + 10.0;
        let step = row + ui.spacing().item_spacing.y;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("resultados")
            .auto_shrink(false);
        // Que se vea en la lista el que se está mostrando en la página.
        if self.match_shown != search.current {
            self.match_shown = search.current;
            if let Some(n) = search.current_number()
                && !self.matches_visible.contains(&(n - 1))
            {
                let center = (n - 1) as f32 * step - ui.available_height() / 2.0;
                area = area.vertical_scroll_offset((center + step / 2.0).max(0.0));
            }
        }
        let output = area.show_rows(ui, row, total, |ui, range| {
            let pages = search.matches.iter();
            let all = pages.flat_map(|(&page, m)| (0..m.len()).map(move |i| (page, i)));
            for (page, i) in all.skip(range.start).take(range.len()) {
                let size = vec2(ui.available_width(), row);
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                let selected = search.current == Some((page, i));
                let look = ui.style().interact_selectable(&response, selected);
                if selected || response.hovered() {
                    ui.painter().rect_filled(rect, 3.0, look.weak_bg_fill);
                }
                let color = if selected {
                    look.text_color()
                } else {
                    ui.visuals().text_color()
                };
                let inside = rect.shrink2(vec2(6.0, 4.0));
                let number = ui.painter().text(
                    inside.right_top(),
                    egui::Align2::RIGHT_TOP,
                    page + 1,
                    font.clone(),
                    if selected {
                        color
                    } else {
                        ui.visuals().weak_text_color()
                    },
                );
                if let Some(text) = document.texts.get(&page) {
                    let mut job = excerpt(text, &search.matches[&page][i], &font, color);
                    job.wrap = TextWrapping {
                        max_width: inside.width() - number.width() - 8.0,
                        max_rows: 2,
                        ..Default::default()
                    };
                    let galley = ui.painter().layout_job(job);
                    ui.painter().galley(inside.min, galley, color);
                }
                if response.clicked() {
                    self.match_shown = Some((page, i));
                    out.push(Command::GoToMatch(page, i));
                    if narrow {
                        out.push(Command::SetSidebar(false));
                    }
                }
            }
            range
        });
        self.matches_visible = output.inner;
    }
}

fn excerpt(
    text: &PageText,
    range: &std::ops::Range<usize>,
    font: &egui::FontId,
    color: egui::Color32,
) -> LayoutJob {
    let context = context(&text.chars, range.clone());
    let plain = TextFormat::simple(font.clone(), color);
    let found = TextFormat {
        background: egui::Color32::from_rgba_unmultiplied(255, 190, 0, 90),
        ..plain.clone()
    };
    let mut job = LayoutJob::default();
    job.append(&context.before, 0.0, plain.clone());
    job.append(&context.found, 0.0, found);
    job.append(&context.after, 0.0, plain);
    job
}
