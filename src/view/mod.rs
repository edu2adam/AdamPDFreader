//! Vista: dibuja el modelo y junta las órdenes del usuario. No cambia el modelo.

mod advanced;
mod annotate;
mod dialogs;
mod fields;
mod lists;
mod pages;
mod placement;
mod presentation;
mod reading_bar;
mod sidebar;
mod signature;
mod tab_bar;
mod textures;
mod theme;
mod toolbar;
mod tools;

use crate::controller::{Command, Commands};
use crate::model::document::OpenDocument;
use crate::model::signature::Picture;
use crate::model::themes::ThemeChoice;
use crate::model::{Model, Tool};
use crate::platform::{self, IS_MOBILE};
use eframe::egui::{self, Align, Button, Layout, Pos2, vec2};
pub use pages::Shown;
use std::ops::Range;
use std::sync::Arc;
use tab_bar::tab_bar;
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
    /// Esa zona es para censurarla.
    area_is_zone: bool,
    /// Dibujo que se está haciendo con el puntero.
    drawing: Option<annotate::Drawing>,
    /// Página y momento en que se terminó el último trazo.
    last_stroke: Option<(usize, f64)>,
    /// Anotación que se está arrastrando.
    moving: Option<annotate::Moving>,
    /// Imagen elegida para la firma, lista para mostrarla.
    signature_preview: Option<(Arc<Picture>, egui::TextureHandle)>,
    /// Campo del formulario que se está completando.
    editing: Option<fields::Editing>,
    /// Dónde se abrió el menú contextual: página y punto.
    menu_at: Option<(usize, f32, f32)>,
    /// Última actividad del puntero durante una presentación.
    pointer_active: f64,
    thumbs_visible: Range<usize>,
    thumbs_current: usize,
    /// Lugar donde se van a soltar las páginas que se están arrastrando.
    drop_at: Option<usize>,
    /// Con qué versión de las páginas se hicieron las imágenes.
    pages_version: u32,
    /// Lo mismo para la lista de resultados.
    matches_visible: Range<usize>,
    match_shown: Option<(usize, usize)>,
    /// Diferencia a la que ya se desplazó la lista.
    change_shown: Option<usize>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            textures: Textures::default(),
            focus_search: false,
            page_input: None,
            area: None,
            area_is_zone: false,
            drawing: None,
            last_stroke: None,
            moving: None,
            signature_preview: None,
            editing: None,
            menu_at: None,
            pointer_active: 0.0,
            thumbs_visible: 0..0,
            thumbs_current: usize::MAX,
            drop_at: None,
            pages_version: 0,
            matches_visible: 0..0,
            match_shown: None,
            change_shown: None,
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
        // En el iPhone esos lugares los descuenta egui, y hay que pintarlos aparte.
        let screen = ui.ctx().viewport_rect();
        if screen != ui.ctx().content_rect() {
            ui.painter()
                .with_clip_rect(screen)
                .rect_filled(screen, 0.0, bar_color);
        }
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
        let Some(document) = model.tabs.current() else {
            return;
        };
        if model.tabs.len() > 1 {
            egui::Panel::top("tabs")
                .frame(bar)
                .show(ui, |ui| tab_bar(ui, model, out));
        }
        if model.search_open {
            egui::Panel::top("search")
                .frame(bar)
                .show(ui, |ui| self.search_bar(ui, document, out));
        }
        if model.tool == Tool::Redact {
            egui::Panel::top("censura")
                .frame(bar)
                .show(ui, |ui| advanced::redaction_bar(ui, document, out));
        }
        if let Some(reading) = &model.reading {
            egui::Panel::bottom("lectura")
                .frame(bar)
                .show(ui, |ui| reading_bar::reading_bar(ui, model, reading, out));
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
            egui::Panel::left("panel_lateral")
                .default_size(if narrow { width * 0.6 } else { 230.0 })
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
            .show(ui, |ui| match model.tabs.current() {
                Some(document) => Some(self.canvas(ui, model, document, out)),
                None => {
                    welcome(ui, model, out);
                    None
                }
            })
            .inner
    }

    /// Si cambiaron las páginas, descarta las imágenes que ya no corresponden.
    pub fn follow_pages(&mut self, document: &OpenDocument) {
        if self.pages_version != document.pages_version {
            self.pages_version = document.pages_version;
            self.textures = Textures::default();
            self.menu_at = None;
            self.moving = None;
            self.drawing = None;
            self.match_shown = None;
        }
    }

    /// El documento deja de verse, pero sigue abierto en otra pestaña.
    pub fn park(&mut self) {
        self.textures.park();
        self.focus_search = false;
        self.editing = None;
        self.area = None;
        self.drawing = None;
        self.moving = None;
        self.matches_visible = 0..0;
        self.match_shown = None;
        // Al volver, el panel se acomoda de nuevo a la página actual.
        self.thumbs_visible = 0..0;
        self.thumbs_current = usize::MAX;
    }
}

fn welcome(ui: &mut egui::Ui, model: &Model, out: &mut Commands) {
    let has_recent = model.library.recent().next().is_some();
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * if has_recent { 0.16 } else { 0.32 });
        ui.heading(crate::APP_NAME);
        ui.add_space(8.0);
        ui.label(if IS_MOBILE {
            "Elegí un PDF para empezar a leer."
        } else {
            "Abrí un PDF o arrastralo hasta esta ventana."
        });
        ui.add_space(16.0);
        if model.loading {
            ui.spinner();
        } else if ui
            .add(Button::new("🗁  Abrir PDF").min_size(vec2(160.0, 40.0)))
            .clicked()
        {
            out.push(Command::PickFile);
        }
        if has_recent {
            ui.add_space(24.0);
            ui.label(egui::RichText::new("Recientes").strong());
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| recent_files(ui, model, out));
        }
    });
}

/// Los últimos documentos abiertos, para volver a abrirlos con un clic.
fn recent_files(ui: &mut egui::Ui, model: &Model, out: &mut Commands) {
    let width = (ui.available_width() - 24.0).min(520.0);
    for entry in model.library.recent() {
        let folder = std::path::Path::new(&entry.location)
            .parent()
            .filter(|_| !IS_MOBILE)
            .map(|p| p.display().to_string());
        let page = format!("pág. {}", entry.place.page + 1);
        let detail = folder.map_or(page.clone(), |f| format!("{page}  ·  {f}"));
        if recent_file(ui, width, &entry.name, &detail)
            .on_hover_text(&entry.location)
            .clicked()
        {
            out.push(Command::OpenRecent(entry.location.clone()));
        }
    }
    ui.add_space(6.0);
    if ui.small_button("Vaciar la lista").clicked() {
        out.push(Command::ForgetRecent);
    }
}

/// Botón de dos renglones: el nombre y, más chico, dónde está.
fn recent_file(ui: &mut egui::Ui, width: f32, name: &str, detail: &str) -> egui::Response {
    let size = vec2(width, if IS_MOBILE { 56.0 } else { 44.0 });
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let look = *ui.style().interact(&response);
    let painter = ui.painter();
    painter.rect(
        rect,
        look.corner_radius,
        look.weak_bg_fill,
        look.bg_stroke,
        egui::StrokeKind::Inside,
    );
    let inside = rect.shrink2(vec2(12.0, 0.0));
    let line = |ui: &egui::Ui, text: &str, style, color, y: f32, align| {
        let galley = egui::WidgetText::from(text).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            inside.width(),
            style,
        );
        let y = match align {
            Align::Max => y - galley.size().y,
            _ => y,
        };
        ui.painter()
            .galley(egui::pos2(inside.min.x, y), galley, color);
    };
    let middle = rect.center().y + 2.0;
    let (strong, weak) = (look.text_color(), ui.visuals().weak_text_color());
    line(ui, name, egui::TextStyle::Body, strong, middle, Align::Max);
    line(ui, detail, egui::TextStyle::Small, weak, middle, Align::Min);
    response
}
