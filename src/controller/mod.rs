//! Controlador: recibe lo que hizo el usuario o avisó el sistema y cambia el modelo.
//!
//! En cada cuadro ([`App::ui`]) pasa siempre lo mismo:
//!
//! 1. se incorporan los avisos del sistema y lo que terminaron los hilos de fondo;
//! 2. el teclado ([`shortcuts`]) genera órdenes y se ejecutan;
//! 3. la vista dibuja el modelo, sin cambiarlo, y junta las órdenes de los botones;
//! 4. esas órdenes se ejecutan ([`App::execute`]) y se ven en el cuadro siguiente.

mod advanced;
mod annotate;
mod command;
mod files;
mod shortcuts;
mod speech;
mod tabs;
mod tools;

use crate::model::file::Source;
use crate::model::library::Library;
use crate::model::pdf::LinkTarget;
use crate::model::pdf::annotations::{Annotation, Kind};
use crate::model::pdf::form::FieldKind;
use crate::model::preferences::Preferences;
use crate::model::print::PrintDialog;
use crate::model::signature::Signature;
use crate::model::{BookmarkEditor, Model, NoteEditor, SidebarTab, Tool};
use crate::platform::{self, IS_MOBILE, PlatformEvent, TextPurpose};
use crate::view::{Shown, View};
pub use command::{Command, Commands};
use eframe::egui;
use files::Opener;
use hayro::hayro_syntax::object::ObjectIdentifier;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use tabs::Memory;
use tools::Jobs;

pub struct App {
    model: Model,
    view: View,
    /// Lo que recuerda la vista de los documentos que no se están viendo.
    parked: HashMap<egui::Id, View>,
    opener: Opener,
    /// Protegidos que esperan que se les pida la contraseña.
    locked: VecDeque<Source>,
    memory: Memory,
    jobs: Jobs,
    /// Documento y lugar para las páginas de otro PDF que se está eligiendo.
    inserting: Option<(egui::Id, usize)>,
    /// Documento que espera a otro que se está abriendo para compararse, y si es la versión
    /// anterior.
    comparing: Option<(egui::Id, bool)>,
    /// Número de la última frase que se le pidió a la voz.
    spoken: u32,
    /// Preferencias ya guardadas, donde no las guarda la interfaz (Android y iPhone).
    saved_preferences: Option<Preferences>,
    /// Documento que se está guardando con el diálogo del sistema (Android y iPhone).
    saving: Option<egui::Id>,
    /// Reciente que se le pidió al sistema (Android y iPhone).
    reopening: Option<String>,
    /// El usuario ya decidió qué hacer con los cambios: se puede cerrar.
    allow_close: bool,
    /// Si la ventana ya estaba en pantalla completa antes de presentar.
    was_fullscreen: bool,
    /// Campo cuyo texto se le pidió al sistema (Android y iPhone).
    asked_field: Option<ObjectIdentifier>,
    /// Último paso dado con la rueda durante una presentación.
    last_wheel: f64,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Vec<PathBuf>) -> Self {
        let ctx = &cc.egui_ctx;
        platform::register_context(ctx);
        // Ctrl +/- se usa para el zoom del documento, no de la interfaz.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        View::set_style(ctx);

        let folder = platform::data_folder();
        // En Android la interfaz no guarda nada por su cuenta.
        let file = match cc.storage {
            None => preferences_file(),
            Some(_) => None,
        };
        let values: HashMap<String, String> = file
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default();
        let stored = |key: &str| match cc.storage {
            Some(storage) => storage.get_string(key),
            None => values.get(key).cloned(),
        };
        let preferences = Preferences::load(stored, !IS_MOBILE);
        View::set_theme(ctx, preferences.theme);
        let tool = if IS_MOBILE { Tool::Hand } else { Tool::Select };

        let mut app = Self {
            saved_preferences: cc.storage.is_none().then(|| preferences.clone()),
            model: Model::new(preferences, Library::open(folder), tool),
            view: View::default(),
            parked: HashMap::new(),
            opener: Opener::default(),
            locked: VecDeque::new(),
            memory: Memory::default(),
            jobs: Jobs::default(),
            inserting: None,
            comparing: None,
            spoken: 0,
            saving: None,
            reopening: None,
            allow_close: false,
            was_fullscreen: false,
            asked_field: None,
            last_wheel: 0.0,
        };
        app.model.signature = platform::data_folder().and_then(|f| Signature::load(&f));
        for path in initial {
            app.open_path(ctx, &path);
        }
        app
    }

    // --- Avisos --------------------------------------------------------------------------

    fn handle_events(&mut self, ctx: &egui::Context) {
        while let Some(opened) = self.opener.finished() {
            self.finish_open(ctx, opened);
        }
        for event in platform::drain_events() {
            self.handle_platform_event(ctx, event);
        }
        // Hasta Android 12, Volver llega como una tecla y no como `PlatformEvent::Back`.
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::BrowserBack)) {
            self.back(ctx);
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            let files = i.raw.dropped_files.iter();
            files.map(|f| f.path().to_owned()).collect()
        });
        for path in dropped {
            self.open_path(ctx, &path);
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            // Que no se pierda lo que se estaba escribiendo en un formulario.
            self.finish_field(ctx);
        }
        if ctx.input(|i| i.viewport().close_requested())
            && self.model.tabs.iter().any(|d| d.is_modified())
            && !self.allow_close
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_app(ctx);
        }
    }

    fn handle_platform_event(&mut self, ctx: &egui::Context, event: PlatformEvent) {
        match event {
            PlatformEvent::OpenFile {
                path,
                name,
                location,
            } => self.open(ctx, Source::new(path, name, location), String::new()),
            PlatformEvent::Text { purpose, value } => match purpose {
                TextPurpose::Search => {
                    if let Some(document) = self.model.tabs.current_mut() {
                        document.search.input = value;
                        document.start_search();
                    }
                }
                TextPurpose::Password => self.try_password(ctx, value),
                TextPurpose::Page => self.execute(ctx, Command::GoToPageText(value)),
                TextPurpose::Note => {
                    self.execute(ctx, Command::TypeNote(value));
                    self.execute(ctx, Command::SubmitNote);
                }
                TextPurpose::Pages
                | TextPurpose::NewPassword
                | TextPurpose::RepeatPassword
                | TextPurpose::OwnerPassword
                | TextPurpose::CertificatePassword
                | TextPurpose::Reason
                | TextPurpose::Place => {
                    self.execute(ctx, Command::TypeTool(purpose, value));
                }
                TextPurpose::Bookmark => {
                    self.execute(ctx, Command::TypeBookmark(value));
                    self.execute(ctx, Command::SubmitBookmark);
                }
                TextPurpose::Field | TextPurpose::LongField => {
                    if let Some(widget) = self.asked_field.take()
                        && let Some(document) = self.model.tabs.current()
                        && let Some(field) = document.field(widget)
                    {
                        let group = field.group;
                        self.execute(ctx, Command::Fill(group, value));
                    }
                }
            },
            PlatformEvent::Insert(files) => self.insert_files(ctx, files),
            PlatformEvent::Certificate(path, name) => self.receive_certificate(&path, name),
            PlatformEvent::Image(path) => self.receive_image(&path),
            PlatformEvent::Back => self.back(ctx),
            PlatformEvent::Saved => {
                let saved = self.saving.take();
                for document in self.model.tabs.iter_mut() {
                    if Some(document.id()) == saved {
                        document.mark_saved();
                    }
                }
                self.notify(ctx, "Copia guardada");
                self.leave(ctx);
            }
            PlatformEvent::Printers(printers) => {
                if let Some(dialog) = &mut self.model.print {
                    dialog.printer = printers.first().cloned().unwrap_or_default();
                    dialog.printers = Some(printers);
                }
            }
            event @ (PlatformEvent::Voices(_)
            | PlatformEvent::Spoken(_)
            | PlatformEvent::SpeechError(_)) => self.handle_speech_event(event),
            PlatformEvent::Printing => self.notify(ctx, "Imprimiendo…"),
            PlatformEvent::Printed(Ok(())) => self.notify(ctx, "Enviado a la impresora"),
            PlatformEvent::Printed(Err(message)) => {
                self.model.error = Some(("No se pudo imprimir", message));
            }
            PlatformEvent::Error(message) => {
                if let Some(location) = self.reopening.take() {
                    self.model.library.hide(&location);
                }
                self.model.error = Some(("Hubo un problema", message));
            }
        }
    }

    /// Volver: cierra lo último que se abrió y, si no hay nada, sale de la aplicación
    /// sin cerrar el documento.
    fn back(&mut self, ctx: &egui::Context) {
        let model = &mut self.model;
        if egui::Popup::is_any_open(ctx) {
            egui::Popup::close_all(ctx);
        } else if model.error.is_some() {
            model.error = None;
        } else if model.show_about {
            model.show_about = false;
        } else if model.leaving.is_some() {
            self.cancel_leaving();
        } else if model.password.is_some() {
            self.close_password();
        } else if model.print.is_some() {
            model.print = None;
        } else if let Some(work) = &model.working {
            work.progress.cancel();
        } else if model.file_tool.is_some() {
            model.file_tool = None;
        } else if model.signing.is_some() {
            model.signing = None;
        } else if !IS_MOBILE && model.note.is_some() {
            // En el teléfono la nota se escribe en un diálogo del sistema.
            model.note = None;
        } else if !IS_MOBILE && model.bookmark.is_some() {
            model.bookmark = None;
        } else if model.tabs.current().is_some_and(|d| d.picked.is_some()) {
            self.execute(ctx, Command::Pick(None));
        } else if model.tool == Tool::Redact {
            self.execute(ctx, Command::CancelRedaction);
        } else if model.presenting {
            self.execute(ctx, Command::StopPresenting);
        } else if model.reading.is_some() {
            self.stop_reading();
        } else if model.search_open {
            self.execute(ctx, Command::CloseSearch);
        } else if IS_MOBILE && model.preferences.sidebar && !model.tabs.is_empty() {
            model.preferences.sidebar = false;
        } else {
            platform::send_to_background();
        }
    }

    fn notify(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        self.model.notice = Some((text.into(), ctx.input(|i| i.time) + 3.5));
    }

    // --- Órdenes -------------------------------------------------------------------------

    fn execute_all(&mut self, ctx: &egui::Context, mut commands: Commands) {
        commands.fields_first();
        for command in commands {
            self.execute(ctx, command);
        }
    }

    fn execute(&mut self, ctx: &egui::Context, command: Command) {
        match command {
            Command::PickFile => {
                self.comparing = None;
                self.pick_files(ctx);
            }
            Command::OpenRecent(location) => self.open_recent(ctx, &location),
            Command::ForgetRecent => self.model.library.hide_all(),
            Command::ActivateTab(index) => self.change_tabs(ctx, |tabs| tabs.activate(index)),
            Command::CloseTab(index) => self.close_tab(ctx, index),
            Command::NextTab(forward) => self.change_tabs(ctx, |tabs| tabs.step(forward)),
            Command::EditBookmark(page) => self.edit_bookmark(page),
            Command::Escape if self.model.reading.is_some() && !self.model.search_open => {
                self.stop_reading();
            }
            Command::Read
            | Command::ReadFrom(..)
            | Command::PauseReading(_)
            | Command::StopReading
            | Command::NextSentence
            | Command::PreviousSentence
            | Command::SetRate(_)
            | Command::SetVoice(_) => self.execute_reading(ctx, command),
            Command::InsertPdf(_)
            | Command::OpenTool(_)
            | Command::ChangeTool(_)
            | Command::TypeTool(..)
            | Command::SubmitTool
            | Command::CancelTool
            | Command::Unprotect
            | Command::CancelWork => self.execute_tool(ctx, command),
            Command::ShowSignatures
            | Command::PickCertificate
            | Command::OpenCertificate
            | Command::StartRedacting
            | Command::AddZone(..)
            | Command::AddSelectedZones
            | Command::AddMatchesZones
            | Command::RemoveZone(..)
            | Command::CancelRedaction
            | Command::ApplyRedaction
            | Command::CompareWith(_)
            | Command::CompareWithFile
            | Command::GoToChange(_)
            | Command::SeeInOther
            | Command::CloseComparison => self.execute_advanced(ctx, command),
            Command::TurnPages(_) | Command::DeletePages | Command::MovePages(_) => {
                if self.can_restructure() {
                    self.stop_reading();
                    self.execute_on_document(ctx, command);
                }
            }
            Command::AddText(..)
            | Command::UseSignature
            | Command::ChangeSignature
            | Command::EditSignature(_)
            | Command::PickImage
            | Command::SubmitSignature
            | Command::CancelSignature
            | Command::PlaceSignature(..)
            | Command::ExportSummary
            | Command::CopySummary => self.execute_annotating(ctx, command),
            Command::CancelPassword => self.close_password(),
            Command::Save => {
                self.save(ctx, false);
            }
            Command::SaveAs => {
                self.save(ctx, true);
            }
            Command::Print => self.start_printing(ctx),
            Command::SubmitPrint => self.print(ctx),
            Command::AddNote(page, x, y) => {
                let color = self.model.preferences.color;
                if self.can_write()
                    && let Some(document) = self.model.tabs.current()
                {
                    let note = Annotation::note(&document.doc, page, (x, y), color);
                    self.edit_note(note, true);
                }
            }
            Command::EditNote(page, x, y) => {
                let document = self.model.tabs.current();
                let found = document.and_then(|d| d.annotation_at(page, x, y)).cloned();
                if let Some(annotation) = found {
                    self.edit_note(annotation, false);
                }
            }
            Command::AskField(widget) => self.ask_field(widget),
            Command::SubmitPassword => {
                if let Some(prompt) = &self.model.password {
                    let password = prompt.input.clone();
                    self.try_password(ctx, password);
                }
            }
            Command::LeaveSaving => {
                if self.save(ctx, false) {
                    self.leave(ctx);
                }
            }
            Command::LeaveDiscarding => {
                if let Some(document) = self.model.tabs.current_mut() {
                    document.abandoned = true;
                }
                self.leave(ctx);
            }
            Command::CancelLeaving => self.cancel_leaving(),
            Command::StartPresenting => self.start_presenting(ctx),
            Command::StopPresenting => {
                self.stop_presenting(ctx);
                if let Some(document) = self.model.tabs.current_mut() {
                    document.go_to_page(document.navigation.current_page);
                }
            }
            Command::SetTheme(theme) => {
                self.model.preferences.theme = theme;
                View::set_theme(ctx, theme);
            }
            Command::ToggleFullscreen => {
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
            }
            Command::AskText(purpose) => self.ask_text(purpose),
            command => {
                if let Some(command) = self.execute_on_model(command) {
                    self.execute_on_document(ctx, command);
                }
            }
        }
    }

    /// Órdenes que solo cambian el estado general. Devuelve las que no son de esta clase.
    fn execute_on_model(&mut self, command: Command) -> Option<Command> {
        let model = &mut self.model;
        match command {
            Command::TypePassword(text) => {
                if let Some(prompt) = &mut model.password {
                    prompt.input = text;
                }
            }
            Command::ChangePrint(dialog) => model.print = Some(dialog),
            Command::CancelPrint => model.print = None,
            Command::TypeNote(text) => {
                if let Some(note) = &mut model.note {
                    note.text = text;
                }
            }
            Command::CancelNote => model.note = None,
            Command::TypeBookmark(title) => {
                if let Some(editor) = &mut model.bookmark {
                    editor.title = title;
                }
            }
            Command::CancelBookmark => model.bookmark = None,
            Command::SetMark(kind) => {
                model.preferences.mark = kind;
                // Si se la elige es para usarla.
                model.tool = Tool::Mark;
            }
            Command::DismissError => model.error = None,
            Command::ShowAbout(show) => model.show_about = show,
            Command::SetTool(tool) => model.tool = tool,
            Command::SetColor(color) => model.preferences.color = color,
            Command::SetSize(size) => model.preferences.size = size,
            Command::SetInvert(invert) => model.invert = invert,
            Command::SetSidebar(show) => model.preferences.sidebar = show,
            Command::SetSidebarTab(tab) => model.sidebar_tab = tab,
            Command::ShowMatches => {
                model.preferences.sidebar = true;
                model.sidebar_tab = SidebarTab::Matches;
            }
            command => return Some(command),
        }
        None
    }

    /// Órdenes sobre el documento abierto; sin documento no hacen nada.
    fn execute_on_document(&mut self, ctx: &egui::Context, command: Command) {
        let model = &mut self.model;
        let Some(document) = model.tabs.current_mut() else {
            return;
        };
        let color = model.preferences.color;
        let last = document.doc.page_count() - 1;
        let current = document.navigation.current_page;
        match command {
            // Al presentar no hay desplazamiento: se cambia de página y nada más.
            Command::GoToPage(page) if model.presenting => {
                document.navigation.current_page = page.min(last);
            }
            Command::GoToPage(page) => document.go_to_page(page),
            Command::GoToPageText(text) => {
                if let Ok(n) = text.trim().parse::<usize>() {
                    document.go_to_page(n.saturating_sub(1));
                }
            }
            Command::GoTo(dest) => document.go_to(dest),
            Command::FollowLink(link) => match link {
                LinkTarget::Url(url) => {
                    ctx.open_url(egui::OpenUrl::new_tab(url));
                }
                LinkTarget::Internal(dest) if model.presenting => {
                    document.navigation.current_page = dest.page.min(last);
                }
                LinkTarget::Internal(dest) => document.go_to(dest),
            },
            Command::NextSlide => document.navigation.current_page = (current + 1).min(last),
            Command::PreviousSlide => {
                document.navigation.current_page = current.saturating_sub(1);
            }
            Command::ScrollBy(delta) => document.navigation.scroll_by(delta),
            Command::ScrollScreen(forward) => document.navigation.scroll_screen(forward),
            Command::SetZoom(zoom) => document.navigation.set_zoom(zoom),
            Command::ZoomStep(closer) => document.navigation.zoom_step(closer),
            Command::ZoomAt(factor, focus) => document.navigation.zoom_at(factor, focus),
            Command::SetFit(fit) => document.navigation.fit = fit,
            Command::SetSpread(spread) => document.navigation.set_spread(spread),
            Command::StepPage(forward) => {
                if let Some(page) = document.navigation.layout.step(current, forward) {
                    document.go_to_page(page);
                }
            }

            Command::ToggleBookmark => {
                document.toggle_bookmark(current);
                let text = if document.is_bookmarked(current) {
                    "Página marcada"
                } else {
                    "Marcador quitado"
                };
                self.notify(ctx, text);
                return;
            }
            Command::RemoveBookmark(page) => document.bookmarks.retain(|b| b.page != page),
            Command::SubmitBookmark => {
                if let Some(editor) = model.bookmark.take() {
                    let title = editor.title.trim();
                    let mut marks = document.bookmarks.iter_mut();
                    if let Some(mark) = marks.find(|b| b.page == editor.page)
                        && !title.is_empty()
                    {
                        mark.title = title.to_owned();
                    }
                }
            }
            Command::Rotate(turns) => document.navigation.rotate(turns),

            Command::OpenSearch => {
                model.search_open = true;
                self.view.focus_search = true;
            }
            Command::CloseSearch => {
                model.search_open = false;
                self.view.focus_search = false;
                document.clear_search();
            }
            Command::TypeSearch(text) => document.search.input = text,
            Command::SubmitSearch(forward) => {
                if !document.start_search() {
                    document.search_step(forward);
                }
            }
            Command::SearchStep(forward) => document.search_step(forward),
            Command::GoToMatch(page, index) => document.go_to_match(page, index),
            Command::Escape if document.picked.is_some() => document.picked = None,
            Command::Escape if model.tool == Tool::Redact && document.zones.is_empty() => {
                model.tool = Tool::Select;
            }
            Command::Escape if model.tool == Tool::Sign => model.tool = Tool::Select,
            Command::Escape if model.search_open => {
                model.search_open = false;
                document.clear_search();
            }
            Command::Escape => document.selection = None,

            Command::Select(selection) => document.selection = selection,
            Command::CopySelection => {
                if let Some(text) = document.selected_text() {
                    platform::copy_text(ctx, text);
                }
            }
            Command::ToggleMarker => {
                let on = model.tool == Tool::Mark;
                let kind = model.preferences.mark;
                // Si ya había texto seleccionado, se marca eso y la herramienta no cambia.
                if !on && kind.marks_text() && document.selection.is_some() {
                    document.mark_selection(kind, color);
                } else {
                    model.tool = match on {
                        false => Tool::Mark,
                        true if IS_MOBILE => Tool::Hand,
                        true => Tool::Select,
                    };
                }
            }
            Command::MarkSelection(kind) => document.mark_selection(kind, color),
            Command::AddAnnotation(annotation) => document.annotate(vec![annotation]),
            Command::Draw(stroke, follows) => document.draw(stroke, follows),
            Command::RemoveAnnotation(page, x, y) => {
                if let Some(annotation) = document.annotation_at(page, x, y).cloned() {
                    document.remove(&annotation);
                }
            }
            Command::Remove(annotation) => document.remove(&annotation),
            Command::Pick(annotation) => document.picked = annotation,
            Command::MovePicked(rect) => document.move_picked(rect),
            Command::RemovePicked => {
                if let Some(annotation) = document.picked.take() {
                    document.remove(&annotation);
                }
            }
            Command::SubmitNote => {
                if let Some(note) = model.note.take() {
                    let text = note.text.trim_end().to_owned();
                    if !note.is_new {
                        document.rewrite(&note.annotation, text);
                    } else if !text.is_empty() {
                        let size = document.doc.sizes[note.annotation.page];
                        let new = note.annotation.with_text(text, size);
                        document.annotate(vec![new.clone()]);
                        // Los textos quedan elegidos, para acomodarlos.
                        document.picked = Some(new).filter(|a| a.kind.is_immediate());
                    }
                }
            }
            Command::Fill(group, value) => document.fill(group, value),
            Command::ShowField(widget) => {
                let page = document.field(widget).map(|f| f.page);
                if let Some(page) = page.filter(|&p| !document.navigation.is_shown(p)) {
                    document.go_to_page(page);
                }
            }
            Command::ChoosePages(pages) => document.chosen = pages,
            Command::TurnPages(quarters) => document.turn_pages(quarters),
            Command::DeletePages => document.delete_pages(),
            Command::MovePages(to) => document.move_pages(to),
            Command::Undo => document.undo(),
            Command::Redo => document.redo(),
            // Ya se ejecutaron antes. Se nombran una por una para que, al agregar una orden
            // nueva, el compilador avise si falta decidir qué hace.
            Command::ShowSignatures
            | Command::PickCertificate
            | Command::OpenCertificate
            | Command::StartRedacting
            | Command::AddZone(..)
            | Command::AddSelectedZones
            | Command::AddMatchesZones
            | Command::RemoveZone(..)
            | Command::CancelRedaction
            | Command::ApplyRedaction
            | Command::CompareWith(_)
            | Command::CompareWithFile
            | Command::GoToChange(_)
            | Command::SeeInOther
            | Command::CloseComparison
            | Command::AddText(..)
            | Command::UseSignature
            | Command::ChangeSignature
            | Command::EditSignature(_)
            | Command::PickImage
            | Command::SubmitSignature
            | Command::CancelSignature
            | Command::PlaceSignature(..)
            | Command::ExportSummary
            | Command::CopySummary
            | Command::PickFile
            | Command::InsertPdf(_)
            | Command::OpenTool(_)
            | Command::ChangeTool(_)
            | Command::TypeTool(..)
            | Command::SubmitTool
            | Command::CancelTool
            | Command::Unprotect
            | Command::CancelWork
            | Command::ShowMatches
            | Command::SetSize(_)
            | Command::Read
            | Command::ReadFrom(..)
            | Command::PauseReading(_)
            | Command::StopReading
            | Command::NextSentence
            | Command::PreviousSentence
            | Command::SetRate(_)
            | Command::SetVoice(_)
            | Command::OpenRecent(_)
            | Command::ForgetRecent
            | Command::ActivateTab(_)
            | Command::CloseTab(_)
            | Command::NextTab(_)
            | Command::EditBookmark(_)
            | Command::TypeBookmark(_)
            | Command::CancelBookmark
            | Command::Save
            | Command::SaveAs
            | Command::Print
            | Command::ChangePrint(_)
            | Command::SubmitPrint
            | Command::CancelPrint
            | Command::AddNote(..)
            | Command::EditNote(..)
            | Command::TypeNote(_)
            | Command::CancelNote
            | Command::AskField(_)
            | Command::SetMark(_)
            | Command::TypePassword(_)
            | Command::SubmitPassword
            | Command::CancelPassword
            | Command::LeaveSaving
            | Command::LeaveDiscarding
            | Command::CancelLeaving
            | Command::StartPresenting
            | Command::StopPresenting
            | Command::SetTool(_)
            | Command::SetColor(_)
            | Command::SetTheme(_)
            | Command::SetInvert(_)
            | Command::SetSidebar(_)
            | Command::SetSidebarTab(_)
            | Command::ToggleFullscreen
            | Command::ShowAbout(_)
            | Command::DismissError
            | Command::AskText(_) => {}
        }
        if let Some(e) = document.error.take() {
            model.error = Some(("No se pudo modificar", e));
        }
    }

    /// Abre el teclado del sistema; la respuesta llega como `PlatformEvent::Text`.
    fn ask_text(&self, purpose: TextPurpose) {
        let document = self.model.tabs.current();
        let (title, initial) = match purpose {
            TextPurpose::Search => ("Buscar", document.map_or("", |d| &d.search.input)),
            TextPurpose::Password => ("Contraseña del PDF", ""),
            TextPurpose::Page => ("Ir a la página", ""),
            TextPurpose::Pages => ("Páginas (por ejemplo, 1-3, 5)", ""),
            TextPurpose::NewPassword => ("Contraseña nueva", ""),
            TextPurpose::RepeatPassword => ("Repetí la contraseña", ""),
            TextPurpose::OwnerPassword => ("Contraseña de propietario", ""),
            TextPurpose::CertificatePassword => ("Contraseña del certificado", ""),
            TextPurpose::Reason => ("Motivo de la firma", ""),
            TextPurpose::Place => ("Lugar", ""),
            // Estos tienen su propio pedido, porque hace falta saber de cuál se trata.
            TextPurpose::Note
            | TextPurpose::Field
            | TextPurpose::LongField
            | TextPurpose::Bookmark => return,
        };
        platform::ask_text(purpose, title, initial);
    }

    /// Abre una nota para escribirla.
    fn edit_note(&mut self, annotation: Annotation, is_new: bool) {
        if IS_MOBILE {
            let title = match annotation.kind {
                Kind::FreeText => "Texto",
                Kind::Note => "Nota",
                _ => "Comentario",
            };
            platform::ask_text(TextPurpose::Note, title, &annotation.text);
        }
        self.model.note = Some(NoteEditor {
            text: annotation.text.clone(),
            annotation,
            is_new,
        });
    }

    fn edit_bookmark(&mut self, page: usize) {
        let document = self.model.tabs.current();
        let mark = document.and_then(|d| d.bookmarks.iter().find(|b| b.page == page));
        let Some(mark) = mark else { return };
        if IS_MOBILE {
            platform::ask_text(TextPurpose::Bookmark, "Nombre del marcador", &mark.title);
        }
        self.model.bookmark = Some(BookmarkEditor {
            page,
            title: mark.title.clone(),
        });
    }

    fn ask_field(&mut self, widget: ObjectIdentifier) {
        let document = self.model.tabs.current();
        let Some(field) = document.and_then(|d| d.field(widget)) else {
            return;
        };
        self.asked_field = Some(widget);
        let purpose = if matches!(
            field.kind,
            FieldKind::Text {
                multiline: true,
                ..
            }
        ) {
            TextPurpose::LongField
        } else {
            TextPurpose::Field
        };
        let title = if field.name.is_empty() {
            "Completar"
        } else {
            &field.name
        };
        platform::ask_text(purpose, title, &field.value);
    }

    /// Aplica ya mismo lo que se estaba escribiendo en un campo.
    fn finish_field(&mut self, ctx: &egui::Context) {
        let mut out = Commands::default();
        if let Some(document) = self.model.tabs.current() {
            self.view.finish_field(document, &mut out);
        }
        self.execute_all(ctx, out);
    }

    // --- Imprimir ------------------------------------------------------------------------

    fn start_printing(&mut self, ctx: &egui::Context) {
        if self.model.tabs.is_empty() {
            return;
        }
        if platform::OWN_PRINT_DIALOG {
            self.model.print = Some(PrintDialog::default());
            platform::find_printers(ctx);
        } else {
            self.print(ctx);
        }
    }

    fn print(&mut self, ctx: &egui::Context) {
        let Some(document) = self.model.tabs.current_mut() else {
            return;
        };
        let mut settings = None;
        if let Some(dialog) = &self.model.print {
            let current = document.navigation.current_page;
            settings = dialog.settings(current, document.doc.page_count());
            if settings.is_none() {
                return;
            }
        }
        self.model.print = None;
        // Se imprime lo que se ve: también lo que todavía no se guardó en el disco.
        if let Err(e) = document.commit() {
            self.model.error = Some(("No se pudo imprimir", e));
            return;
        }
        let (doc, name) = (document.doc.clone(), document.name.clone());
        if platform::OWN_PRINT_DIALOG {
            self.notify(ctx, "Imprimiendo…");
        }
        platform::print(ctx, doc, name, settings);
    }

    // --- Presentación --------------------------------------------------------------------

    fn start_presenting(&mut self, ctx: &egui::Context) {
        self.stop_reading();
        if let Some(document) = self.model.tabs.current_mut() {
            document.selection = None;
            document.picked = None;
            self.view.presentation_started(ctx.input(|i| i.time));
            self.model.presenting = true;
            self.was_fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            platform::set_immersive(true);
        }
    }

    fn stop_presenting(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.model.presenting) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.was_fullscreen));
            platform::set_immersive(false);
        }
    }

    // --- Un cuadro -----------------------------------------------------------------------

    /// Incorpora lo que terminaron los hilos de fondo.
    fn receive(&mut self, ctx: &egui::Context) {
        if let Some(document) = self.model.tabs.current_mut() {
            self.view.follow_pages(document);
            self.view.textures.begin_frame(ctx, document.take_images());
            document.receive_texts();
        }
        if let Some((_, until)) = &self.model.notice
            && ctx.input(|i| i.time) >= *until
        {
            self.model.notice = None;
        }
    }

    /// Dibuja la ventana normal: barras, panel lateral y páginas.
    fn draw(&mut self, ui: &mut egui::Ui, out: &mut Commands) {
        if self.model.preferences.sidebar
            && self.model.sidebar_tab == SidebarTab::Annotations
            && let Some(document) = self.model.tabs.current_mut()
        {
            document.refresh_summary();
        }
        self.view.bars(ui, &self.model, out);
        // Recién ahora se sabe cuánto lugar queda para las páginas.
        let (room, now) = (ui.available_rect_before_wrap().size(), ui.input(|i| i.time));
        if let Some(document) = self.model.tabs.current_mut() {
            document.arrange(room, now);
        }
        let shown = self.view.center(ui, &self.model, out);
        if let (Some(document), Some(shown)) = (self.model.tabs.current_mut(), shown) {
            let Shown {
                offset,
                current_page,
                pages,
            } = shown;
            document.navigation.shown(offset, current_page);
            document.request_texts(pages);
        }
        self.view.dialogs(ui.ctx(), &self.model, out);
        self.view.notice(ui.ctx(), &self.model);
    }

    /// Dibuja la presentación a pantalla completa.
    fn draw_presentation(&mut self, ui: &mut egui::Ui, out: &mut Commands) {
        self.view.presentation(ui, &self.model, out);
        if let Some(document) = self.model.tabs.current_mut() {
            document.request_texts([document.navigation.current_page]);
        }
    }

    /// Guarda las preferencias que cambiaron, donde no lo hace la interfaz.
    fn save_preferences(&mut self) {
        let current = &self.model.preferences;
        if self.saved_preferences.as_ref().is_none_or(|p| p == current) {
            return;
        }
        let mut values = HashMap::new();
        current.store(|key, value| {
            values.insert(key.to_owned(), value);
        });
        if let (Some(file), Ok(text)) = (preferences_file(), serde_json::to_vec(&values))
            && let Err(e) = crate::model::file::write_file(&file, &text)
        {
            log::warn!("No se pudieron guardar las preferencias: {e}");
        }
        self.saved_preferences = Some(current.clone());
    }

    /// Pide a los hilos los dibujos que faltaron en este cuadro.
    fn request_images(&mut self, ctx: &egui::Context) {
        if let Some(document) = self.model.tabs.current() {
            document.request_images(self.view.textures.end_frame());
            // Mientras se busca, la barra muestra el avance.
            if document.search.pending_from.is_some() {
                ctx.request_repaint_after_secs(0.1);
            }
        }
    }
}

/// Archivo de preferencias, para los sistemas en los que no las guarda la interfaz.
fn preferences_file() -> Option<PathBuf> {
    Some(platform::data_folder()?.join("preferencias.json"))
}

impl eframe::App for App {
    /// También se llama con la ventana minimizada, cuando no hay nada que dibujar: así la
    /// lectura en voz alta sigue.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.model.reading.is_some() {
            for event in platform::drain_events() {
                self.handle_platform_event(ctx, event);
            }
            if let Some(document) = self.model.tabs.current_mut() {
                document.receive_texts();
            }
            self.keep_reading(ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_events(&ctx);
        self.receive(&ctx);
        self.finish_jobs(&ctx);

        let keyboard = self.keyboard(&ctx);
        self.execute_all(&ctx, keyboard);

        let mut commands = Commands::default();
        if self.model.presenting {
            self.draw_presentation(ui, &mut commands);
        } else {
            self.draw(ui, &mut commands);
        }
        self.request_images(&ctx);

        if !commands.is_empty() {
            self.execute_all(&ctx, commands);
            ctx.request_repaint();
        }
        self.remember_when_settled(&ctx);
        self.save_preferences();
    }

    fn on_exit(&mut self) {
        self.stop_reading();
        self.remember();
    }

    /// Preferencias que se recuerdan entre sesiones.
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.model
            .preferences
            .store(|key, value| storage.set_string(key, value));
    }
}
