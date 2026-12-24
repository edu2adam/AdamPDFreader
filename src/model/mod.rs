//! Modelo: los datos y las reglas del programa. No dibuja ni conoce los botones.

pub mod document;
pub mod file;
mod history;
pub mod layout;
pub mod navigation;
pub mod pdf;
pub mod preferences;
pub mod print;
pub mod search;
pub mod selection;
pub mod themes;

use document::OpenDocument;
use file::Source;
use pdf::annotations::Annotation;
use preferences::Preferences;
use print::PrintDialog;

/// Qué hace el puntero sobre las páginas.
#[derive(Clone, Copy, PartialEq)]
pub enum Tool {
    Select,
    /// Anotar: resaltar, subrayar, tachar o poner notas, según las preferencias.
    Mark,
    Hand,
}

#[derive(Clone, Copy, PartialEq)]
pub enum SidebarTab {
    Pages,
    Outline,
}

/// Lo que se quería hacer cuando hubo que preguntar por los cambios sin guardar.
pub enum Leave {
    Close,
    Open(Source),
}

/// Pedido de contraseña en curso.
pub struct PasswordPrompt {
    pub source: Source,
    pub input: String,
    pub wrong: bool,
}

/// Nota que se está escribiendo.
pub struct NoteEditor {
    pub annotation: Annotation,
    /// Todavía no está en el documento.
    pub is_new: bool,
    pub text: String,
}

/// Estado completo del programa: la vista lo lee y el controlador lo cambia.
pub struct Model {
    pub document: Option<OpenDocument>,
    pub preferences: Preferences,
    pub loading: bool,
    pub password: Option<PasswordPrompt>,
    /// Título y detalle.
    pub error: Option<(&'static str, String)>,
    /// Aviso breve y hasta cuándo se muestra.
    pub notice: Option<(String, f64)>,
    pub leaving: Option<Leave>,
    pub note: Option<NoteEditor>,
    pub print: Option<PrintDialog>,
    pub presenting: bool,
    pub sidebar_tab: SidebarTab,
    pub search_open: bool,
    pub invert: bool,
    pub tool: Tool,
    pub show_about: bool,
}

impl Model {
    pub fn new(preferences: Preferences, tool: Tool) -> Self {
        Self {
            document: None,
            preferences,
            loading: false,
            password: None,
            error: None,
            notice: None,
            leaving: None,
            note: None,
            print: None,
            presenting: false,
            sidebar_tab: SidebarTab::Pages,
            search_open: false,
            invert: false,
            tool,
            show_about: false,
        }
    }

    /// Hay cambios sin guardar.
    pub fn is_modified(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(OpenDocument::is_modified)
    }
}
