//! Modelo: los datos y las reglas del programa. No dibuja ni conoce los botones.

pub mod compare;
pub mod document;
mod edit_contents;
mod edit_pages;
pub mod file;
mod history;
pub mod layout;
pub mod library;
pub mod navigation;
pub mod ocr;
pub mod pdf;
pub mod preferences;
pub mod print;
pub mod search;
pub mod selection;
pub mod signature;
pub mod speech;
pub mod summary;
pub mod tabs;
pub mod themes;
pub mod tools;

use document::OpenDocument;
use eframe::egui::Id;
use file::Source;
use library::Library;
use pdf::annotations::Annotation;
use preferences::Preferences;
use print::PrintDialog;
use signature::{Signature, SignatureEditor};
use speech::{Reading, Voice};
use tabs::Tabs;

/// Qué hace el puntero sobre las páginas.
#[derive(Clone, Copy, PartialEq)]
pub enum Tool {
    Select,
    /// Anotar: resaltar, dibujar, escribir, etc., según las preferencias.
    Mark,
    /// Elegir dónde va la firma.
    Sign,
    /// Marcar zonas para censurar.
    Redact,
    Hand,
}

#[derive(Clone, Copy, PartialEq)]
pub enum SidebarTab {
    Pages,
    Outline,
    Bookmarks,
    Annotations,
    /// Resultados de la búsqueda.
    Matches,
    /// Diferencias con otro documento.
    Changes,
}

/// Lo que se quería hacer cuando hubo que preguntar por los cambios sin guardar.
pub enum Leave {
    /// Cerrar el programa.
    App,
    /// Cerrar una pestaña.
    Tab(Id),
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

/// Marcador al que se le está cambiando el nombre.
pub struct BookmarkEditor {
    pub page: usize,
    pub title: String,
}

/// Estado completo del programa: la vista lo lee y el controlador lo cambia.
pub struct Model {
    pub tabs: Tabs,
    pub library: Library,
    pub preferences: Preferences,
    pub loading: bool,
    pub password: Option<PasswordPrompt>,
    /// Título y detalle.
    pub error: Option<(&'static str, String)>,
    /// Aviso breve y hasta cuándo se muestra.
    pub notice: Option<(String, f64)>,
    pub leaving: Option<Leave>,
    pub note: Option<NoteEditor>,
    pub bookmark: Option<BookmarkEditor>,
    pub print: Option<PrintDialog>,
    /// Diálogo de una de las herramientas.
    pub file_tool: Option<tools::Tool>,
    /// Trabajo largo en curso.
    pub working: Option<tools::Working>,
    /// Firma guardada, lista para usar.
    pub signature: Option<Signature>,
    /// Firma que se está creando.
    pub signing: Option<SignatureEditor>,
    /// Lectura en voz alta en curso.
    pub reading: Option<Reading>,
    /// Voces del sistema; `None` hasta que se necesitan.
    pub voices: Option<Vec<Voice>>,
    pub presenting: bool,
    pub sidebar_tab: SidebarTab,
    pub search_open: bool,
    pub invert: bool,
    pub tool: Tool,
    pub show_about: bool,
}

impl Model {
    pub fn new(preferences: Preferences, library: Library, tool: Tool) -> Self {
        Self {
            tabs: Tabs::default(),
            library,
            preferences,
            loading: false,
            password: None,
            error: None,
            notice: None,
            leaving: None,
            note: None,
            bookmark: None,
            print: None,
            file_tool: None,
            working: None,
            signature: None,
            signing: None,
            reading: None,
            voices: None,
            presenting: false,
            sidebar_tab: SidebarTab::Pages,
            search_open: false,
            invert: false,
            tool,
            show_about: false,
        }
    }

    /// El documento que se ve tiene cambios sin guardar.
    pub fn is_modified(&self) -> bool {
        self.tabs.current().is_some_and(OpenDocument::is_modified)
    }
}
