//! Vista: dibuja el modelo y junta las órdenes del usuario. No cambia el modelo.

mod dialogs;
mod fields;
mod pages;
mod placement;
mod presentation;
mod sidebar;
mod textures;
mod theme;
mod toolbar;

use crate::controller::{Command, Commands};
use crate::model::Model;
use crate::model::themes::ThemeChoice;
use crate::platform::{self, IS_MOBILE};
use eframe::egui::{self, Align, Button, Layout, Pos2, vec2};
pub use pages::Shown;
use std::ops::Range;
use textures::Textures;

/// Por debajo de este ancho la barra se reparte entre arriba y abajo (teléfonos).
const NARROW: f32 = 620.0;

/// Lo que hace falta recordar entre un cuadro y otro solo para dibujar.
pub struct View {
    pub textures: Textures,
    /// Poner el cursor en el campo de búsqueda en el próximo cuadro.
    pub focus_search: bool,
    /// Número de página a medio escribir.
    page_input: Option<String>,
    /// Zona que se está marcando en una página sin texto: página y dos esquinas.
    area: Option<(usize, Pos2, Pos2)>,
    /// Campo del formulario que se está completando.
    editing: Option<fields::Editing>,
    /// Dónde se abrió el menú contextual: página y punto.
    menu_at: Option<(usize, f32, f32)>,
    /// Última actividad del puntero durante una presentación.
    pointer_active: f64,
    thumbs_visible: Range<usize>,
    thumbs_current: usize,
}

impl Default for View {
    fn default() -> Self {
        Self {
            textures: Textures::default(),
            focus_search: false,
            page_input: None,
            area: None,
            editing: None,
            menu_at: None,
            pointer_active: 0.0,
            thumbs_visible: 0..0,
            thumbs_current: usize::MAX,
        }
    }
}

impl View {
    /// Aspecto general, que se fija una sola vez al arrancar.
    pub fn set_style(ctx: &egui::Context) {
        ctx.all_styles_mut(|style| {
            style.spacing.button_padding = vec2(8.0, 5.0);
            style.spacing.interact_size.y = if IS_MOBILE { 38.0 } else { 26.0 };
            for font in style.text_styles.values_mut() {
                font.size *= if IS_MOBILE { 1.2 } else { 1.08 };
            }
        });
    }

    pub fn set_theme(ctx: &egui::Context, choice: ThemeChoice) {
        theme::apply(ctx, choice);
    }

    /// Todo lo que rodea al documento: márgenes del sistema, barras y panel lateral.
    pub fn bars(&mut self, ui: &mut egui::Ui, model: &Model, out: &mut Commands) {
        // Lugar para la barra de estado y la de navegación de Android.
        let insets = platform::insets();
        let ppp = ui.ctx().pixels_per_point();
        let bar_color = theme::color(theme::current(model.preferences.theme, ui).bar);
        let background = egui::Frame::NONE.fill(bar_color);
        for (panel, size) in [
            (egui::Panel::top("inset_top"), insets.top),
            (egui::Panel::bottom("inset_bottom"), insets.bottom),
            (egui::Panel::left("inset_left"), insets.left),
            (egui::Panel::right("inset_right"), insets.right),
        ] {
            if size > 0.0 {
                panel
                    .exact_size(size / ppp)
                    .resizable(false)
                    .show_separator_line(false)
                    .frame(background)
                    .show(ui, |_| {});
            }
        }

        let width = ui.available_width();
        let narrow = width < NARROW;
        let bar = egui::Frame::side_top_panel(ui.style())
            .fill(bar_color)
            .inner_margin(6.0);

        egui::Panel::top("toolbar")
            .frame(bar)
            .show(ui, |ui| self.toolbar(ui, model, narrow, out));
        let Some(document) = &model.document else {
            return;
        };
        if model.search_open {
            egui::Panel::top("search")
                .frame(bar)
                .show(ui, |ui| self.search_bar(ui, document, out));
        }
        if narrow {
            egui::Panel::bottom("bottom_bar").frame(bar).show(ui, |ui| {
                ui.horizontal(|ui| {
                    self.page_controls(ui, document, out);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add_space((ui.available_width() - 160.0).max(0.0));
                            self.zoom_controls(ui, document, out);
                        });
                    });
                });
            });
        }
        if model.preferences.sidebar {
            egui::Panel::left("sidebar")
                .default_size(if narrow { width * 0.6 } else { 190.0 })
                .show(ui, |ui| self.sidebar(ui, model, document, narrow, out));
        }
    }

    /// El centro de la ventana: las páginas o, sin documento, la bienvenida.
    pub fn center(
        &mut self,
        ui: &mut egui::Ui,
        model: &Model,
        out: &mut Commands,
    ) -> Option<Shown> {
        let background = theme::color(theme::current(model.preferences.theme, ui).page);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(background))
            .show(ui, |ui| match &model.document {
                Some(document) => Some(self.canvas(ui, model, document, out)),
                None => {
                    welcome(ui, model.loading, out);
                    None
                }
            })
            .inner
    }

    /// Se empezó a mostrar otro documento: lo recordado del anterior ya no sirve.
    pub fn document_changed(&mut self) {
        *self = Self {
            focus_search: self.focus_search,
            ..Self::default()
        };
    }
}

fn welcome(ui: &mut egui::Ui, loading: bool, out: &mut Commands) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.32);
        ui.heading(crate::APP_NAME);
        ui.add_space(8.0);
        ui.label(if IS_MOBILE {
            "Elegí un PDF para empezar a leer."
        } else {
            "Abrí un PDF o arrastralo hasta esta ventana."
        });
        ui.add_space(16.0);
        if loading {
            ui.spinner();
        } else if ui
            .add(Button::new("🗁  Abrir PDF").min_size(vec2(160.0, 40.0)))
            .clicked()
        {
            out.push(Command::PickFile);
        }
    });
}
