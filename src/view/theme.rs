//! Aplica un tema a la interfaz.

use crate::model::themes::{Theme, ThemeChoice};
use eframe::egui::{self, Color32, Stroke};

pub fn color([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// Colores que corresponden ahora mismo.
pub fn current(choice: ThemeChoice, ui: &egui::Ui) -> &'static Theme {
    choice.colors(ui.visuals().dark_mode)
}

pub fn apply(ctx: &egui::Context, choice: ThemeChoice) {
    // egui guarda un estilo claro y otro oscuro, y elige según esta preferencia.
    for (mode, dark) in [(egui::Theme::Dark, true), (egui::Theme::Light, false)] {
        ctx.set_visuals_of(mode, visuals(choice.colors(dark), dark));
    }
    ctx.set_theme(match choice {
        ThemeChoice::System => egui::ThemePreference::System,
        ThemeChoice::Fixed(theme) if theme.dark => egui::ThemePreference::Dark,
        ThemeChoice::Fixed(_) => egui::ThemePreference::Light,
    });
}

fn visuals(theme: &Theme, dark: bool) -> egui::Visuals {
    let mut v = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    let text = Stroke::new(1.0, color(theme.text));
    let border = Stroke::new(1.0, color(theme.border));

    v.panel_fill = color(theme.side);
    v.window_fill = color(theme.panel);
    v.window_stroke = border;
    v.extreme_bg_color = color(theme.field);
    v.faint_bg_color = color(theme.button_open);
    v.hyperlink_color = color(theme.link);
    v.error_fg_color = color(theme.error);
    v.warn_fg_color = color(theme.accent);
    v.text_cursor.stroke.color = color(theme.accent);
    v.selection.bg_fill = color(theme.selected);
    v.selection.stroke.color = color(theme.selected_text);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = color(theme.panel);
    w.noninteractive.weak_bg_fill = color(theme.panel);
    w.noninteractive.bg_stroke = border;
    w.noninteractive.fg_stroke = text;
    for (widget, fill) in [
        (&mut w.inactive, theme.button),
        (&mut w.hovered, theme.button_hover),
        (&mut w.active, theme.button_hover),
        (&mut w.open, theme.button_open),
    ] {
        widget.bg_fill = color(fill);
        widget.weak_bg_fill = color(fill);
        widget.fg_stroke.color = color(theme.text);
    }
    // Las casillas usan `bg_fill`: necesitan un color que se distinga del menú.
    w.inactive.bg_fill = color(theme.button_hover);
    w.inactive.bg_stroke = if theme.outlined { border } else { Stroke::NONE };
    w.hovered.bg_stroke = border;
    w.active.bg_stroke = Stroke::new(1.0, color(theme.accent));
    w.open.bg_stroke = border;
    v
}

/// Un color más claro, para que se lea sobre un fondo oscuro.
pub fn lighter(color: Color32) -> Color32 {
    let [r, g, b, _] = color.to_array().map(|c| c / 2 + 127);
    Color32::from_rgb(r, g, b)
}
