//! Teclado: traduce las teclas a órdenes.

use super::{App, Command, Commands};
use crate::model::SidebarTab;
use crate::model::navigation::Fit;
use crate::model::pdf::annotations::Kind;
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers, vec2};

const fn ctrl(key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(Modifiers::COMMAND, key)
}

const fn ctrl_shift(key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), key)
}

const fn shift(key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(Modifiers::SHIFT, key)
}

const fn plain(key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(Modifiers::NONE, key)
}

impl App {
    /// Órdenes que corresponden a las teclas de este cuadro.
    pub(super) fn keyboard(&mut self, ctx: &egui::Context) -> Commands {
        let mut out = Commands::default();
        if self.model.presenting {
            self.presentation_keys(ctx, &mut out);
        } else if self.model.leaving.is_none()
            && self.model.error.is_none()
            && self.model.note.is_none()
            && self.model.print.is_none()
            && self.model.bookmark.is_none()
            && self.model.signing.is_none()
            && self.model.file_tool.is_none()
            && self.model.working.is_none()
        {
            self.shortcuts(ctx, &mut out);
        }
        // Guardar o imprimir incluye el campo que se está completando.
        if out.needs_fields()
            && let Some(document) = self.model.tabs.current()
        {
            self.view.finish_field(document, &mut out);
        }
        out
    }

    fn shortcuts(&self, ctx: &egui::Context, out: &mut Commands) {
        let pressed = |s: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&s));

        if pressed(ctrl(Key::O)) {
            out.push(Command::PickFile);
        }
        if pressed(plain(Key::F11)) {
            out.push(Command::ToggleFullscreen);
        }
        if pressed(plain(Key::F5)) {
            out.push(Command::StartPresenting);
            return;
        }
        if pressed(plain(Key::F4)) {
            out.push(Command::SetSidebar(!self.model.preferences.sidebar));
        }
        // Primero la combinación con más teclas: la otra también la aceptaría.
        if pressed(ctrl_shift(Key::S)) {
            out.push(Command::SaveAs);
        } else if pressed(ctrl(Key::S)) {
            out.push(Command::Save);
        }
        if self.model.tabs.is_empty() {
            return;
        }
        if pressed(ctrl_shift(Key::Tab)) {
            out.push(Command::NextTab(false));
        } else if pressed(ctrl(Key::Tab)) {
            out.push(Command::NextTab(true));
        }
        if pressed(ctrl(Key::W)) {
            out.push(Command::CloseTab(self.model.tabs.active()));
        }
        if pressed(ctrl(Key::D)) {
            out.push(Command::ToggleBookmark);
        }
        if pressed(ctrl(Key::L)) {
            out.push(Command::Read);
        }
        if pressed(ctrl(Key::P)) {
            out.push(Command::Print);
        }
        if pressed(ctrl(Key::H)) {
            out.push(Command::MarkSelection(Kind::Highlight));
        }
        if pressed(ctrl(Key::U)) {
            out.push(Command::MarkSelection(Kind::Underline));
        }
        if pressed(ctrl(Key::T)) {
            out.push(Command::MarkSelection(Kind::StrikeOut));
        }
        if pressed(ctrl(Key::F)) {
            out.push(Command::OpenSearch);
        }
        if pressed(ctrl(Key::Plus)) || pressed(ctrl(Key::Equals)) {
            out.push(Command::ZoomStep(true));
        }
        if pressed(ctrl(Key::Minus)) {
            out.push(Command::ZoomStep(false));
        }
        if pressed(ctrl(Key::Num0)) {
            out.push(Command::SetZoom(1.0));
        }
        if pressed(ctrl(Key::Num1)) {
            out.push(Command::SetFit(Fit::Width));
        }
        if pressed(ctrl(Key::Num2)) {
            out.push(Command::SetFit(Fit::Page));
        }
        if pressed(shift(Key::F3)) {
            out.push(Command::SearchStep(false));
        } else if pressed(plain(Key::F3)) {
            out.push(Command::SearchStep(true));
        }
        // Con un menú abierto, Esc cierra el menú (de eso se ocupa egui). Y si se está
        // completando un campo, lo cancela.
        if !egui::Popup::is_any_open(ctx)
            && !self.view.is_editing_field()
            && pressed(plain(Key::Escape))
        {
            out.push(Command::Escape);
        }

        // Las teclas sueltas no deben actuar mientras se escribe en un campo.
        if ctx.egui_wants_keyboard_input() || self.model.password.is_some() {
            return;
        }
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            out.push(Command::CopySelection);
        }
        if pressed(plain(Key::Delete)) || pressed(plain(Key::Backspace)) {
            let document = self.model.tabs.current();
            let pages = self.model.preferences.sidebar
                && self.model.sidebar_tab == SidebarTab::Pages
                && document.is_some_and(|d| d.picked.is_none() && !d.chosen.is_empty());
            out.push(if pages {
                Command::DeletePages
            } else {
                Command::RemovePicked
            });
        }
        if pressed(ctrl_shift(Key::Z)) || pressed(ctrl(Key::Y)) {
            out.push(Command::Redo);
        } else if pressed(ctrl(Key::Z)) {
            out.push(Command::Undo);
        }
        for (key, delta) in [
            (Key::ArrowDown, vec2(0.0, 60.0)),
            (Key::ArrowUp, vec2(0.0, -60.0)),
            (Key::ArrowLeft, vec2(-60.0, 0.0)),
            (Key::ArrowRight, vec2(60.0, 0.0)),
        ] {
            if pressed(plain(key)) {
                out.push(Command::ScrollBy(delta));
            }
        }
        // Mayús+Espacio va antes que Espacio, que también la aceptaría.
        for (keys, forward) in [
            (plain(Key::PageDown), true),
            (plain(Key::PageUp), false),
            (shift(Key::Space), false),
            (plain(Key::Space), true),
        ] {
            if pressed(keys) {
                out.push(Command::ScrollScreen(forward));
            }
        }
        if pressed(plain(Key::Home)) {
            out.push(Command::GoToPage(0));
        }
        if pressed(plain(Key::End)) {
            out.push(Command::GoToPage(usize::MAX));
        }
    }

    /// Teclas y rueda durante una presentación.
    fn presentation_keys(&mut self, ctx: &egui::Context, out: &mut Commands) {
        let count = |keys: &[Key]| {
            ctx.input_mut(|i| {
                keys.iter()
                    .map(|&k| i.count_and_consume_key(Modifiers::NONE, k))
                    .sum::<usize>()
            })
        };
        // Los controles inalámbricos para presentar envían Av Pág y Re Pág.
        let mut forward = count(&[
            Key::ArrowRight,
            Key::ArrowDown,
            Key::PageDown,
            Key::Space,
            Key::Enter,
        ]);
        let mut back = count(&[Key::ArrowLeft, Key::ArrowUp, Key::PageUp, Key::Backspace]);
        let wheel: f32 = ctx.input(|i| {
            i.events
                .iter()
                .map(|e| match e {
                    egui::Event::MouseWheel { delta, .. } => delta.y,
                    _ => 0.0,
                })
                .sum()
        });
        if wheel != 0.0 {
            // Un gesto de panel táctil manda muchos eventos: cuenta como un solo paso.
            let now = ctx.input(|i| i.time);
            if now - self.last_wheel > 0.2 {
                forward += usize::from(wheel < 0.0);
                back += usize::from(wheel > 0.0);
            }
            self.last_wheel = now;
        }
        for _ in 0..forward {
            out.push(Command::NextSlide);
        }
        for _ in 0..back {
            out.push(Command::PreviousSlide);
        }
        if count(&[Key::Home]) > 0 {
            out.push(Command::GoToPage(0));
        }
        if count(&[Key::End]) > 0 {
            out.push(Command::GoToPage(usize::MAX));
        }
        if count(&[Key::Escape, Key::F5]) > 0 {
            out.push(Command::StopPresenting);
        }
    }
}
