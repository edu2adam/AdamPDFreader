//! Órdenes: lo que el usuario pidió con un botón, el teclado o el puntero.
//!
//! La vista y el teclado las juntan en una lista y el controlador las ejecuta. Para
//! agregar una función alcanza con sumar una orden acá, ejecutarla en `App::execute` y
//! emitirla desde donde corresponda.

use crate::model::layout::Spread;
use crate::model::navigation::Fit;
use crate::model::pdf::annotations::{Annotation, Kind};
use crate::model::pdf::{Destination, LinkTarget};
use crate::model::print::PrintDialog;
use crate::model::selection::Selection;
use crate::model::themes::ThemeChoice;
use crate::model::{SidebarTab, Tool};
use crate::platform::TextPurpose;
use eframe::egui::Vec2;
use hayro::hayro_syntax::object::ObjectIdentifier;

pub enum Command {
    // Archivo
    PickFile,
    /// Vuelve a abrir uno de los recientes, por su ubicación.
    OpenRecent(String),
    ForgetRecent,
    ActivateTab(usize),
    CloseTab(usize),
    /// Pasa a la pestaña siguiente (`true`) o a la anterior.
    NextTab(bool),
    /// Guarda en el mismo archivo.
    Save,
    /// Guarda con otro nombre.
    SaveAs,
    /// Abre el diálogo de impresión.
    Print,
    /// Cambia lo elegido en el diálogo propio.
    ChangePrint(PrintDialog),
    SubmitPrint,
    CancelPrint,
    TypePassword(String),
    SubmitPassword,
    CancelPassword,
    /// Respuestas a «hay cambios sin guardar».
    LeaveSaving,
    LeaveDiscarding,
    CancelLeaving,

    // Navegación
    GoToPage(usize),
    /// Ir a la página escrita por el usuario.
    GoToPageText(String),
    GoTo(Destination),
    FollowLink(LinkTarget),
    ScrollBy(Vec2),
    /// Avanza (`true`) o retrocede casi una pantalla.
    ScrollScreen(bool),
    SetZoom(f32),
    /// Acerca (`true`) o aleja un paso.
    ZoomStep(bool),
    /// Multiplica el zoom dejando fijo un punto de la vista.
    ZoomAt(f32, Vec2),
    SetFit(Fit),
    SetSpread(Spread),
    /// Página siguiente (`true`) o anterior; de a dos si se ven de a dos.
    StepPage(bool),
    /// Cuartos de vuelta en sentido horario.
    Rotate(u8),

    // Marcadores
    /// Marca la página que se está viendo, o le quita la marca.
    ToggleBookmark,
    RemoveBookmark(usize),
    /// Empieza a cambiarle el nombre al marcador de esa página.
    EditBookmark(usize),
    TypeBookmark(String),
    SubmitBookmark,
    CancelBookmark,

    // Búsqueda
    OpenSearch,
    CloseSearch,
    TypeSearch(String),
    /// Busca lo escrito; si ya se había buscado, avanza (`true`) o retrocede.
    SubmitSearch(bool),
    SearchStep(bool),

    // Selección, anotaciones y formularios
    Select(Option<Selection>),
    CopySelection,
    /// Botón de anotar: marca lo seleccionado o cambia de herramienta.
    ToggleMarker,
    MarkSelection(Kind),
    AddAnnotation(Annotation),
    /// Quita la anotación que está en ese punto de la página.
    RemoveAnnotation(usize, f32, f32),
    /// Empieza a escribir una nota nueva en ese punto.
    AddNote(usize, f32, f32),
    /// Edita el texto de la anotación que está en ese punto.
    EditNote(usize, f32, f32),
    TypeNote(String),
    SubmitNote,
    CancelNote,
    /// Completa un campo del formulario.
    Fill(ObjectIdentifier, String),
    /// Va hasta la página de un campo, si no se ve.
    ShowField(ObjectIdentifier),
    /// Pide el texto de un campo con el teclado del sistema (Android).
    AskField(ObjectIdentifier),
    Undo,
    Redo,

    // Lectura en voz alta
    /// Empieza a leer, o pausa y sigue si ya estaba leyendo.
    Read,
    /// Lee desde ese punto de la página.
    ReadFrom(usize, f32, f32),
    PauseReading(bool),
    StopReading,
    NextSentence,
    PreviousSentence,
    SetRate(f32),
    /// Identificador de la voz; vacío para elegirla según el idioma.
    SetVoice(String),

    // Presentación
    StartPresenting,
    StopPresenting,
    NextSlide,
    PreviousSlide,

    // Aspecto
    SetTool(Tool),
    SetColor(usize),
    /// Qué hace la herramienta de anotar.
    SetMark(Kind),
    SetTheme(ThemeChoice),
    SetInvert(bool),
    SetSidebar(bool),
    SetSidebarTab(SidebarTab),
    ToggleFullscreen,
    ShowAbout(bool),
    DismissError,
    /// Escape: cierra la búsqueda; si no hay, termina la lectura en voz alta; y si
    /// tampoco, quita la selección.
    Escape,
    /// Pedir un texto con el teclado del sistema (Android).
    AskText(TextPurpose),
}

/// Lista de órdenes que se va armando mientras se dibuja.
#[derive(Default)]
pub struct Commands(Vec<Command>);

impl Commands {
    pub fn push(&mut self, command: Command) {
        self.0.push(command);
    }

    /// Pone primero los campos recién completados: si en el mismo cuadro se pidió guardar
    /// o imprimir, tienen que estar incluidos.
    pub fn fields_first(&mut self) {
        self.0.sort_by_key(|c| !matches!(c, Command::Fill(..)));
    }

    /// Si alguna orden usa el documento entero, como guardar o imprimir.
    pub fn needs_fields(&self) -> bool {
        self.0
            .iter()
            .any(|c| matches!(c, Command::Save | Command::SaveAs | Command::Print))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl IntoIterator for Commands {
    type Item = Command;
    type IntoIter = std::vec::IntoIter<Command>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}
