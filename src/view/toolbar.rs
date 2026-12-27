//! Barra principal, menú, controles de página y zoom, y barra de búsqueda.

use super::{View, theme, tools};
use crate::controller::{Command, Commands};
use crate::model::document::OpenDocument;
use crate::model::layout::Spread;
use crate::model::navigation::Fit;
use crate::model::pdf::annotations::{COLORS, Kind, SIZES};
use crate::model::themes::{THEMES, Theme, ThemeChoice};
use crate::model::{Model, Tool};
use crate::platform::{IS_MOBILE, TextPurpose};
use eframe::egui::{self, Align, Button, Key, Layout, RichText, Sense, vec2};

impl View {
    pub(super) fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        model: &Model,
        narrow: bool,
        out: &mut Commands,
    ) {
        // Con poco lugar, los botones muestran solo el icono.
        let wide = ui.available_width() > 960.0;
        let label = |icon: &str, text: &str| {
            if wide {
                format!("{icon} {text}")
            } else {
                icon.to_owned()
            }
        };
        ui.horizontal(|ui| {
            let sidebar = model.preferences.sidebar;
            if !model.tabs.is_empty()
                && ui
                    .selectable_label(sidebar, label("☰", "Páginas"))
                    .on_hover_text("Mostrar u ocultar el panel: páginas, índice, marcadores y anotaciones (F4)")
                    .clicked()
            {
                out.push(Command::SetSidebar(!sidebar));
            }
            if ui
                .button(label("🗁", "Abrir"))
                .on_hover_text("Abrir un PDF (Ctrl+O)")
                .clicked()
            {
                out.push(Command::PickFile);
            }
            if model.library.recent().next().is_some() {
                ui.menu_button("⏷", |ui| recent_menu(ui, model, out))
                    .response
                    .on_hover_text("Abiertos hace poco");
            }
            if (model.is_modified() || self.is_editing_field())
                && ui
                    .button(label("💾", "Guardar"))
                    .on_hover_text("Guardar los cambios (Ctrl+S)")
                    .clicked()
            {
                out.push(Command::Save);
            }
            if let Some(document) = model.tabs.current() {
                if !narrow {
                    ui.separator();
                    self.page_controls(ui, document, out);
                    ui.separator();
                    self.zoom_controls(ui, document, out);
                    ui.separator();
                }
                let (icon, text) = mark_name(model.preferences.mark);
                mark_controls(ui, model, document, &label(icon, text), narrow, out);
                if ui
                    .button(label("🖵", "Presentar"))
                    .on_hover_text("Presentar a pantalla completa (F5)")
                    .clicked()
                {
                    out.push(Command::StartPresenting);
                }
            }
            // En el teléfono no hay lugar: está en el menú.
            if !model.tabs.is_empty()
                && !narrow
                && ui
                    .selectable_label(model.reading.is_some(), "🔊")
                    .on_hover_text("Leer en voz alta desde acá, o lo seleccionado (Ctrl+L)")
                    .clicked()
            {
                out.push(Command::Read);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                main_menu(ui, model, out);
                if !model.tabs.is_empty()
                    && ui
                        .selectable_label(model.search_open, "🔍")
                        .on_hover_text("Buscar (Ctrl+F)")
                        .clicked()
                {
                    out.push(if model.search_open {
                        Command::CloseSearch
                    } else {
                        Command::OpenSearch
                    });
                }
                if model.loading {
                    ui.spinner();
                }
                if let Some(document) = model.tabs.current() {
                    let name = if document.is_modified() {
                        format!("{} (sin guardar)", document.name)
                    } else {
                        document.name.clone()
                    };
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(name).weak()).truncate());
                    });
                }
            });
        });
    }

    pub(super) fn page_controls(
        &mut self,
        ui: &mut egui::Ui,
        document: &OpenDocument,
        out: &mut Commands,
    ) {
        let (current, count) = (document.navigation.current_page, document.doc.page_count());
        let layout = &document.navigation.layout;
        if ui
            .add_enabled(layout.step(current, false).is_some(), Button::new("⏴"))
            .on_hover_text("Página anterior")
            .clicked()
        {
            out.push(Command::StepPage(false));
        }
        let label = (current + 1).to_string();
        if IS_MOBILE {
            if ui.button(format!("{label} / {count}")).clicked() {
                out.push(Command::AskText(TextPurpose::Page));
            }
        } else {
            let mut text = self.page_input.clone().unwrap_or(label);
            let response = ui.add(
                egui::TextEdit::singleline(&mut text)
                    .desired_width(40.0)
                    .align(egui::Align2::CENTER_CENTER),
            );
            if response.has_focus() || response.changed() {
                self.page_input = Some(text.clone());
            }
            if response.lost_focus() {
                self.page_input = None;
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    out.push(Command::GoToPageText(text));
                }
            }
            ui.label(format!("/ {count}"));
        }
        if ui
            .add_enabled(layout.step(current, true).is_some(), Button::new("⏵"))
            .on_hover_text("Página siguiente")
            .clicked()
        {
            out.push(Command::StepPage(true));
        }
    }

    pub(super) fn zoom_controls(
        &self,
        ui: &mut egui::Ui,
        document: &OpenDocument,
        out: &mut Commands,
    ) {
        let (zoom, fit) = (document.navigation.zoom, document.navigation.fit);
        if ui.button("➖").on_hover_text("Alejar (Ctrl −)").clicked() {
            out.push(Command::ZoomStep(false));
        }
        ui.menu_button(format!("{:.0} %", zoom * 100.0), |ui| {
            for (value, label) in [
                (Fit::Width, "Ajustar al ancho"),
                (Fit::Page, "Página completa"),
            ] {
                if ui.radio(fit == value, label).clicked() {
                    out.push(Command::SetFit(value));
                    ui.close();
                }
            }
            ui.separator();
            for (spread, label) in [
                (Spread::Single, "Una página"),
                (Spread::Double, "Dos páginas"),
                (Spread::Book, "Dos páginas, con tapa"),
            ] {
                if ui
                    .radio(document.navigation.spread == spread, label)
                    .clicked()
                {
                    out.push(Command::SetSpread(spread));
                    ui.close();
                }
            }
            ui.separator();
            for percent in [50, 75, 100, 125, 150, 200, 300, 400] {
                if ui.button(format!("{percent} %")).clicked() {
                    out.push(Command::SetZoom(percent as f32 / 100.0));
                    ui.close();
                }
            }
        });
        if ui.button("➕").on_hover_text("Acercar (Ctrl +)").clicked() {
            out.push(Command::ZoomStep(true));
        }
    }

    pub(super) fn search_bar(
        &mut self,
        ui: &mut egui::Ui,
        document: &OpenDocument,
        out: &mut Commands,
    ) {
        let search = &document.search;
        ui.horizontal(|ui| {
            let focus = std::mem::take(&mut self.focus_search);
            if IS_MOBILE {
                let label = if search.input.is_empty() {
                    "Tocá para escribir…"
                } else {
                    &search.input
                };
                if ui.button(label).clicked() || focus {
                    out.push(Command::AskText(TextPurpose::Search));
                }
            } else {
                let width = (ui.available_width() - 245.0).clamp(80.0, 280.0);
                let mut text = search.input.clone();
                let response = ui.add(
                    egui::TextEdit::singleline(&mut text)
                        .hint_text("Buscar en el documento")
                        .desired_width(width),
                );
                if focus {
                    response.request_focus();
                }
                if response.changed() {
                    out.push(Command::TypeSearch(text));
                }
                if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    let back = ui.input(|i| i.modifiers.shift);
                    out.push(Command::SubmitSearch(!back));
                    response.request_focus();
                }
            }

            let total = search.total();
            if ui
                .add_enabled(total > 0, Button::new("⏶"))
                .on_hover_text("Anterior (Mayús+F3)")
                .clicked()
            {
                out.push(Command::SearchStep(false));
            }
            if ui
                .add_enabled(total > 0, Button::new("⏷"))
                .on_hover_text("Siguiente (F3)")
                .clicked()
            {
                out.push(Command::SearchStep(true));
            }
            if search.is_active()
                && ui
                    .button("☰")
                    .on_hover_text("Ver todos los resultados en una lista")
                    .clicked()
            {
                out.push(Command::ShowMatches);
            }
            if search.is_active() {
                let searching = document.texts_loaded() < document.doc.page_count();
                let text = match (search.current_number(), total) {
                    (_, 0) if searching => "Buscando…".into(),
                    (_, 0) => "Sin resultados".into(),
                    (Some(n), _) => format!("{n} de {total}"),
                    (None, _) => format!("{total}"),
                };
                ui.label(text);
                if searching {
                    ui.spinner();
                }
            }
        });
    }
}

fn recent_menu(ui: &mut egui::Ui, model: &Model, out: &mut Commands) {
    ui.set_max_width(320.0);
    for entry in model.library.recent() {
        let button = Button::new(&entry.name).truncate();
        if ui.add(button).on_hover_text(&entry.location).clicked() {
            out.push(Command::OpenRecent(entry.location.clone()));
            ui.close();
        }
    }
    ui.separator();
    if ui.button("Vaciar la lista").clicked() {
        out.push(Command::ForgetRecent);
        ui.close();
    }
}

/// Icono y nombre de cada forma de anotar.
fn mark_name(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Highlight => ("🖊", "Resaltar"),
        Kind::Underline => ("U\u{332}", "Subrayar"),
        Kind::StrikeOut => ("S\u{336}", "Tachar"),
        Kind::Note => ("💬", "Nota"),
        Kind::Ink => ("✏", "Dibujar"),
        Kind::Line => ("—", "Línea"),
        Kind::Arrow => ("↗", "Flecha"),
        Kind::Rectangle => ("◻", "Rectángulo"),
        Kind::Ellipse => ("○", "Elipse"),
        Kind::FreeText => ("T", "Texto"),
        Kind::Signature => ("✒", "Firmar"),
    }
}

/// Botón de anotar y, al lado, qué hace y con qué color.
fn mark_controls(
    ui: &mut egui::Ui,
    model: &Model,
    document: &OpenDocument,
    label: &str,
    narrow: bool,
    out: &mut Commands,
) {
    let mark = model.preferences.mark;
    let help = match mark {
        Kind::Highlight => "Marcá el texto con el puntero (Ctrl+H resalta la selección)",
        Kind::Underline => "Marcá el texto con el puntero (Ctrl+U subraya la selección)",
        Kind::StrikeOut => "Marcá el texto con el puntero (Ctrl+T tacha la selección)",
        Kind::Note => "Hacé clic en la página donde quieras la nota",
        Kind::Ink => "Dibujá sobre la página con el puntero",
        Kind::Line | Kind::Arrow => "Arrastrá de una punta a la otra (con Mayús sale derecha)",
        Kind::Rectangle | Kind::Ellipse => {
            "Arrastrá de una esquina a la otra (con Mayús sale regular)"
        }
        Kind::FreeText => "Hacé clic en la página donde quieras escribir",
        Kind::Signature => "",
    };
    if ui
        .selectable_label(model.tool == Tool::Mark, label)
        .on_hover_text(help)
        .clicked()
    {
        out.push(Command::ToggleMarker);
    }
    let swatch = |i: usize| RichText::new("⏺").color(theme::color(mark.color(i)));
    let color = model.preferences.color;
    ui.menu_button(swatch(color), |ui| {
        for kind in Kind::ALL {
            if kind == Kind::Signature {
                continue; // es de otra forma: está más abajo
            }
            if kind == Kind::Ink {
                ui.separator();
            }
            if ui.radio(mark == kind, mark_name(kind).1).clicked() {
                out.push(Command::SetMark(kind));
                ui.close();
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (i, (name, ..)) in COLORS.iter().enumerate() {
                let button = ui.selectable_label(color == i, swatch(i));
                if button.on_hover_text(*name).clicked() {
                    out.push(Command::SetColor(i));
                    ui.close();
                }
            }
        });
        if mark.is_drawing() || mark == Kind::FreeText {
            ui.horizontal(|ui| {
                for (i, (name, ..)) in SIZES.iter().enumerate() {
                    let selected = model.preferences.size == i;
                    if ui.selectable_label(selected, *name).clicked() {
                        out.push(Command::SetSize(i));
                        ui.close();
                    }
                }
            });
        }
        ui.separator();
        if ui.button("✒ Firmar").clicked() {
            out.push(Command::UseSignature);
            ui.close();
        }
        if model.signature.is_some() && ui.button("Cambiar mi firma…").clicked() {
            out.push(Command::ChangeSignature);
            ui.close();
        }
    })
    .response
    .on_hover_text("Cómo anotar y con qué color");
    // En el teléfono no hay lugar: están en el menú.
    if !narrow {
        if ui
            .add_enabled(document.can_undo(), Button::new("↩"))
            .on_hover_text("Deshacer (Ctrl+Z)")
            .clicked()
        {
            out.push(Command::Undo);
        }
        if ui
            .add_enabled(document.can_redo(), Button::new("↪"))
            .on_hover_text("Rehacer (Ctrl+Y)")
            .clicked()
        {
            out.push(Command::Redo);
        }
    }
}

fn main_menu(ui: &mut egui::Ui, model: &Model, out: &mut Commands) {
    ui.menu_button("⚙", |ui| {
        if let Some(document) = model.tabs.current() {
            let modified = document.is_modified();
            if !IS_MOBILE && ui.add_enabled(modified, Button::new("Guardar")).clicked() {
                out.push(Command::Save);
                ui.close();
            }
            if ui.button("Guardar como…").clicked() {
                out.push(Command::SaveAs);
                ui.close();
            }
            if ui.button("Imprimir…").clicked() {
                out.push(Command::Print);
                ui.close();
            }
            ui.menu_button("Herramientas", |ui| tools::menu(ui, document, out));
            ui.separator();
            if ui
                .add_enabled(document.can_undo(), Button::new("↩ Deshacer"))
                .clicked()
            {
                out.push(Command::Undo);
            }
            if ui
                .add_enabled(document.can_redo(), Button::new("↪ Rehacer"))
                .clicked()
            {
                out.push(Command::Redo);
            }
            ui.separator();
            let marked = document.is_bookmarked(document.navigation.current_page);
            let label = if marked {
                "Quitar el marcador"
            } else {
                "Marcar esta página"
            };
            if ui.button(label).clicked() {
                out.push(Command::ToggleBookmark);
                ui.close();
            }
            if ui.button("Leer en voz alta").clicked() {
                out.push(Command::Read);
                ui.close();
            }
            if ui.button("⟳ Girar la vista a la derecha").clicked() {
                out.push(Command::Rotate(1));
            }
            if ui.button("⟲ Girar la vista a la izquierda").clicked() {
                out.push(Command::Rotate(3));
            }
            ui.separator();
            for (tool, label) in [
                (Tool::Select, "Seleccionar texto"),
                (Tool::Mark, mark_name(model.preferences.mark).1),
                (Tool::Hand, "Mover con la mano"),
            ] {
                if ui.radio(model.tool == tool, label).clicked() {
                    out.push(Command::SetTool(tool));
                }
            }
            if ui
                .add_enabled(
                    document.selection.is_some(),
                    Button::new("Copiar selección"),
                )
                .clicked()
            {
                out.push(Command::CopySelection);
                ui.close();
            }
            ui.separator();
        }
        let mut invert = model.invert;
        if ui
            .checkbox(&mut invert, "Invertir colores de la página")
            .changed()
        {
            out.push(Command::SetInvert(invert));
        }
        ui.menu_button("Tema", |ui| theme_menu(ui, model.preferences.theme, out));
        ui.separator();
        if ui.button("Información").clicked() {
            out.push(Command::ShowAbout(true));
            ui.close();
        }
    });
}

/// Lista de temas. El menú queda abierto al elegir uno, para poder ir probando.
fn theme_menu(ui: &mut egui::Ui, current: ThemeChoice, out: &mut Commands) {
    if ui
        .radio(current == ThemeChoice::System, "Como el sistema")
        .clicked()
    {
        out.push(Command::SetTheme(ThemeChoice::System));
    }
    ui.separator();
    egui::ScrollArea::vertical()
        .max_height((ui.ctx().content_rect().height() * 0.7).min(560.0))
        .show(ui, |ui| {
            for option in THEMES {
                ui.horizontal(|ui| {
                    sample(ui, option);
                    let choice = ThemeChoice::Fixed(option);
                    if ui.radio(current == choice, option.name).clicked() {
                        out.push(Command::SetTheme(choice));
                    }
                });
            }
        });
}

/// Muestra de los colores principales de un tema.
fn sample(ui: &mut egui::Ui, option: &Theme) {
    let height = ui.text_style_height(&egui::TextStyle::Body);
    let (rect, _) = ui.allocate_exact_size(vec2(height * 2.4, height), Sense::hover());
    let mut part = rect;
    for (i, c) in [option.page, option.panel, option.accent, option.selected]
        .into_iter()
        .enumerate()
    {
        part.min.x = rect.min.x + rect.width() * i as f32 / 4.0;
        ui.painter().rect_filled(part, 0.0, theme::color(c));
    }
    let border = ui.visuals().widgets.noninteractive.bg_stroke;
    ui.painter()
        .rect_stroke(rect, 0.0, border, egui::StrokeKind::Outside);
}
