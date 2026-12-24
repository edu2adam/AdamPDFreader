//! Controles de la lectura en voz alta.

use crate::controller::{Command, Commands};
use crate::model::Model;
use crate::model::speech::{MAX_RATE, MIN_RATE, Reading, Voice};
use eframe::egui::{self, Align, Button, Layout};

pub(super) fn reading_bar(ui: &mut egui::Ui, model: &Model, reading: &Reading, out: &mut Commands) {
    ui.horizontal(|ui| {
        if ui.button("⏮").on_hover_text("Frase anterior").clicked() {
            out.push(Command::PreviousSentence);
        }
        let (icon, help) = if reading.paused {
            ("▶", "Seguir (Ctrl+L)")
        } else {
            ("⏸", "Pausar (Ctrl+L)")
        };
        if ui.button(icon).on_hover_text(help).clicked() {
            out.push(Command::PauseReading(!reading.paused));
        }
        if ui.button("⏭").on_hover_text("Frase siguiente").clicked() {
            out.push(Command::NextSentence);
        }
        ui.separator();

        let rate = model.preferences.rate;
        if ui
            .add_enabled(rate > MIN_RATE, Button::new("➖"))
            .on_hover_text("Más lento")
            .clicked()
        {
            out.push(Command::SetRate(rate - 0.25));
        }
        ui.label(format!("{rate:.2}×").replace('.', ","));
        if ui
            .add_enabled(rate < MAX_RATE, Button::new("➕"))
            .on_hover_text("Más rápido")
            .clicked()
        {
            out.push(Command::SetRate(rate + 0.25));
        }
        if let Some(voices) = &model.voices {
            ui.separator();
            ui.menu_button("Voz", |ui| {
                voice_menu(ui, voices, &model.preferences.voice, out);
            });
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .button("✖")
                .on_hover_text("Terminar la lectura")
                .clicked()
            {
                out.push(Command::StopReading);
            }
            let text = match reading.current() {
                _ if model.voices.is_none() => "Preparando la voz…".to_owned(),
                Some(_) if reading.paused => "En pausa".to_owned(),
                _ => format!("Leyendo la página {}", reading.page + 1),
            };
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(text).truncate());
            });
        });
    });
}

fn voice_menu(ui: &mut egui::Ui, voices: &[Voice], chosen: &str, out: &mut Commands) {
    ui.set_max_width(340.0);
    let mut option = |ui: &mut egui::Ui, id: &str, label: &str| {
        if ui.radio(chosen == id, label).clicked() {
            out.push(Command::SetVoice(id.to_owned()));
            ui.close();
        }
    };
    option(ui, "", "Según el idioma del documento");
    ui.separator();
    egui::ScrollArea::vertical()
        .max_height(320.0)
        .show(ui, |ui| {
            // Primero las de español, que son las que más se van a usar.
            for spanish in [true, false] {
                for voice in voices.iter().filter(|v| v.speaks("es") == spanish) {
                    if !voice.id.is_empty() {
                        let label = format!("{} · {}", voice.name, voice.language);
                        option(ui, &voice.id, &label);
                    }
                }
            }
        });
}
