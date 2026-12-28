//! Diálogos y avisos.

use super::{View, tools};
use crate::controller::{Command, Commands};
use crate::model::pdf::annotations::Kind;
use crate::model::print::{PrintDialog, Range, parse_pages};
use crate::model::{BookmarkEditor, Model, NoteEditor, PasswordPrompt};
use crate::platform::{IS_MOBILE, TextPurpose};
use eframe::egui::{self, Key, Modifiers, vec2};

impl View {
    pub fn dialogs(&mut self, ctx: &egui::Context, model: &Model, out: &mut Commands) {
        if let Some(prompt) = &model.password {
            password(ctx, prompt, out);
        }
        // En el teléfono la nota se escribe en un diálogo del sistema.
        if let Some(editor) = &model.note
            && !IS_MOBILE
        {
            note(ctx, editor, out);
        }
        if let Some(editor) = &model.bookmark
            && !IS_MOBILE
        {
            bookmark(ctx, editor, out);
        }
        if let (Some(dialog), Some(document)) = (&model.print, model.tabs.current()) {
            print(ctx, dialog, document.doc.page_count(), out);
        }
        if let Some(tool) = &model.file_tool {
            tools::dialog(ctx, model, tool, out);
        }
        if let Some(work) = &model.working {
            tools::working(ctx, work, out);
        }
        if let Some(editor) = &model.signing {
            self.signature(ctx, editor, out);
        } else {
            self.signature_preview = None;
        }
        if model.leaving.is_some() && model.error.is_none() {
            let name = model.tabs.current().map_or("", |d| &d.name);
            unsaved(ctx, name, out);
        }
        if let Some((title, message)) = &model.error {
            let modal = egui::Modal::new(egui::Id::unique("error")).show(ctx, |ui| {
                ui.set_width(320.0);
                ui.heading(*title);
                ui.label(message);
                ui.add_space(8.0);
                ui.button("Aceptar").clicked()
            });
            if modal.inner || modal.should_close() {
                out.push(Command::DismissError);
            }
        }
        if model.show_about {
            about(ctx, model, out);
        }
    }

    /// Aviso breve al pie de la ventana. Quién lo quita es el controlador.
    pub fn notice(&self, ctx: &egui::Context, model: &Model) {
        let Some((text, until)) = &model.notice else {
            return;
        };
        let left = until - ctx.input(|i| i.time);
        egui::Area::new(egui::Id::unique("aviso"))
            .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -60.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .show(ui, |ui| ui.add(egui::Label::new(text).extend()));
            });
        ctx.request_repaint_after_secs(left.max(0.0) as f32);
    }
}

fn password(ctx: &egui::Context, prompt: &PasswordPrompt, out: &mut Commands) {
    let (mut submit, mut cancel) = (false, false);
    let modal = egui::Modal::new(egui::Id::unique("password")).show(ctx, |ui| {
        ui.set_width(300.0);
        ui.heading("PDF protegido");
        ui.label(format!("{} necesita una contraseña.", prompt.source.name));
        if prompt.wrong {
            ui.colored_label(ui.visuals().error_fg_color, "La contraseña no es correcta.");
        }
        ui.add_space(6.0);
        if !IS_MOBILE {
            let mut input = prompt.input.clone();
            let edit = ui.add(
                egui::TextEdit::singleline(&mut input)
                    .password(true)
                    .desired_width(f32::INFINITY),
            );
            if edit.changed() {
                out.push(Command::TypePassword(input));
            }
            if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                submit = true;
            } else {
                edit.request_focus();
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Abrir").clicked() {
                if IS_MOBILE {
                    out.push(Command::AskText(TextPurpose::Password));
                } else {
                    submit = true;
                }
            }
            cancel = ui.button("Cancelar").clicked();
        });
    });
    if submit {
        out.push(Command::SubmitPassword);
    } else if cancel || modal.should_close() {
        out.push(Command::CancelPassword);
    }
}

fn note(ctx: &egui::Context, editor: &NoteEditor, out: &mut Commands) {
    let mut answer = None;
    let modal = egui::Modal::new(egui::Id::unique("note")).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.heading(match editor.annotation.kind {
            Kind::FreeText => "Texto sobre la página",
            Kind::Note if editor.is_new => "Nota nueva",
            Kind::Note => "Nota",
            _ => "Comentario",
        });
        ui.add_space(6.0);
        // Antes que el campo, que si no lo tomaría como un renglón nuevo.
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
            answer = Some(Command::SubmitNote);
        }
        let mut text = editor.text.clone();
        egui::ScrollArea::vertical()
            .max_height(300.0)
            .show(ui, |ui| {
                let edit = ui.add(
                    egui::TextEdit::multiline(&mut text)
                        .desired_rows(6)
                        .desired_width(f32::INFINITY),
                );
                if ui.memory(|m| m.focused().is_none()) {
                    edit.request_focus();
                }
                if edit.changed() {
                    out.push(Command::TypeNote(text));
                }
            });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Aceptar").on_hover_text("Ctrl+Enter").clicked() {
                answer = Some(Command::SubmitNote);
            }
            if ui.button("Cancelar").clicked() {
                answer = Some(Command::CancelNote);
            }
        });
    });
    let closed = modal.should_close().then_some(Command::CancelNote);
    if let Some(command) = answer.or(closed) {
        out.push(command);
    }
}

fn print(ctx: &egui::Context, dialog: &PrintDialog, count: usize, out: &mut Commands) {
    let mut answer = None;
    let modal = egui::Modal::new(egui::Id::unique("print")).show(ctx, |ui| {
        ui.set_width(360.0);
        ui.heading("Imprimir");
        ui.add_space(6.0);
        let mut new = PrintDialog {
            printers: dialog.printers.clone(),
            printer: dialog.printer.clone(),
            pages: dialog.pages.clone(),
            ..*dialog
        };
        let mut changed = false;
        match &dialog.printers {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Buscando impresoras…");
                });
            }
            Some(list) if list.is_empty() => {
                ui.label("No hay ninguna impresora instalada en el sistema.");
            }
            Some(list) => {
                egui::Grid::new("imprimir").num_columns(2).show(ui, |ui| {
                    ui.label("Impresora");
                    egui::ComboBox::from_id_salt("impresora")
                        .width(220.0)
                        .selected_text(&dialog.printer)
                        .show_ui(ui, |ui| {
                            for name in list {
                                changed |= ui
                                    .selectable_value(&mut new.printer, name.clone(), name)
                                    .changed();
                            }
                        });
                    ui.end_row();
                    ui.label("Copias");
                    let copies = egui::DragValue::new(&mut new.copies).range(1..=999);
                    changed |= ui.add(copies).changed();
                    ui.end_row();
                    ui.label("Páginas");
                    ui.vertical(|ui| {
                        for (range, label) in [
                            (Range::All, "Todas"),
                            (Range::Current, "La que se está viendo"),
                            (Range::Written, "Estas:"),
                        ] {
                            changed |= ui.radio_value(&mut new.range, range, label).changed();
                        }
                        let edit = ui.add(
                            egui::TextEdit::singleline(&mut new.pages)
                                .hint_text("1-3, 5")
                                .desired_width(200.0),
                        );
                        if edit.changed() {
                            new.range = Range::Written;
                            changed = true;
                        }
                    });
                    ui.end_row();
                });
            }
        }
        let wrong = dialog.range == Range::Written && parse_pages(&dialog.pages, count).is_none();
        if wrong && !dialog.pages.is_empty() {
            let message = format!("Escribí páginas entre 1 y {count}, como 1-3, 5.");
            ui.colored_label(ui.visuals().error_fg_color, message);
        }
        if changed {
            out.push(Command::ChangePrint(new));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let ready = !dialog.printer.is_empty() && !wrong;
            if ui
                .add_enabled(ready, egui::Button::new("Imprimir"))
                .clicked()
            {
                answer = Some(Command::SubmitPrint);
            }
            if ui.button("Cancelar").clicked() {
                answer = Some(Command::CancelPrint);
            }
        });
    });
    let closed = modal.should_close().then_some(Command::CancelPrint);
    if let Some(command) = answer.or(closed) {
        out.push(command);
    }
}

fn bookmark(ctx: &egui::Context, editor: &BookmarkEditor, out: &mut Commands) {
    let mut answer = None;
    let modal = egui::Modal::new(egui::Id::unique("bookmark")).show(ctx, |ui| {
        ui.set_width(320.0);
        ui.heading("Nombre del marcador");
        ui.add_space(6.0);
        let mut title = editor.title.clone();
        let edit = ui.add(egui::TextEdit::singleline(&mut title).desired_width(f32::INFINITY));
        if edit.changed() {
            out.push(Command::TypeBookmark(title));
        }
        if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            answer = Some(Command::SubmitBookmark);
        } else if ui.memory(|m| m.focused().is_none()) {
            edit.request_focus();
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Aceptar").clicked() {
                answer = Some(Command::SubmitBookmark);
            }
            if ui.button("Cancelar").clicked() {
                answer = Some(Command::CancelBookmark);
            }
        });
    });
    let closed = modal.should_close().then_some(Command::CancelBookmark);
    if let Some(command) = answer.or(closed) {
        out.push(command);
    }
}

fn unsaved(ctx: &egui::Context, name: &str, out: &mut Commands) {
    let modal = egui::Modal::new(egui::Id::unique("leaving")).show(ctx, |ui| {
        ui.set_width(330.0);
        ui.heading("Hay cambios sin guardar");
        ui.label(format!("{name}: ¿querés guardarlos antes de cerrar?"));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let mut answer = None;
            for (label, command) in [
                ("Guardar", Command::LeaveSaving),
                ("No guardar", Command::LeaveDiscarding),
                ("Cancelar", Command::CancelLeaving),
            ] {
                if ui.button(label).clicked() {
                    answer = Some(command);
                }
            }
            answer
        })
        .inner
    });
    let closed = modal.should_close().then_some(Command::CancelLeaving);
    if let Some(command) = modal.inner.or(closed) {
        out.push(command);
    }
}

fn about(ctx: &egui::Context, model: &Model, out: &mut Commands) {
    let modal = egui::Modal::new(egui::Id::unique("about")).show(ctx, |ui| {
        ui.set_width(340.0);
        ui.heading(format!("{} {}", crate::APP_NAME, env!("CARGO_PKG_VERSION")));
        if let Some(document) = model.tabs.current() {
            let doc = &document.doc;
            ui.add_space(6.0);
            egui::Grid::new("info").num_columns(2).show(ui, |ui| {
                let mut row = |label: &str, value: &str| {
                    ui.weak(label);
                    ui.add(egui::Label::new(value).wrap());
                    ui.end_row();
                };
                row("Archivo", &document.name);
                row("Título", doc.title.as_deref().unwrap_or("—"));
                row("Autor", doc.author.as_deref().unwrap_or("—"));
                row("Páginas", &doc.page_count().to_string());
            });
        }
        ui.add_space(8.0);
        ui.button("Cerrar").clicked()
    });
    if modal.inner || modal.should_close() {
        out.push(Command::ShowAbout(false));
    }
}
