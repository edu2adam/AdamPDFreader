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
use crate::model::signature::SignatureEditor;
use crate::model::themes::ThemeChoice;
use crate::model::tools;
use crate::model::{SidebarTab, Tool};
use crate::platform::TextPurpose;
use eframe::egui::{self, Vec2};
use hayro::hayro_syntax::object::ObjectIdentifier;
use std::collections::BTreeSet;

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
    /// Va a una coincidencia: página y número dentro de ella.
    GoToMatch(usize, usize),
    /// Muestra la lista de resultados en el panel lateral.
    ShowMatches,

    // Selección, anotaciones y formularios
    Select(Option<Selection>),
    CopySelection,
    /// Botón de anotar: marca lo seleccionado o cambia de herramienta.
    ToggleMarker,
    MarkSelection(Kind),
    AddAnnotation(Annotation),
    /// Quita la anotación que está en ese punto de la página.
    RemoveAnnotation(usize, f32, f32),
    /// Quita esta anotación.
    Remove(Annotation),
    /// Agrega un trazo a mano; `true` si es la continuación del anterior.
    Draw(Annotation, bool),
    /// Elige una anotación para moverla o quitarla.
    Pick(Option<Annotation>),
    MovePicked([f32; 4]),
    RemovePicked,
    /// Empieza a escribir un texto sobre la página.
    AddText(usize, f32, f32),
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
    /// Pide el texto de un campo con el teclado del sistema (Android y iPhone).
    AskField(ObjectIdentifier),
    Undo,
    Redo,
    /// Guarda la lista de anotaciones en un archivo de texto.
    ExportSummary,
    CopySummary,

    // Firma
    /// Elige dónde ponerla; si todavía no hay, primero se la crea.
    UseSignature,
    /// Crea otra en lugar de la que hay.
    ChangeSignature,
    /// Cambia la que se está preparando.
    EditSignature(SignatureEditor),
    /// Elige una imagen para usarla de firma.
    PickImage,
    SubmitSignature,
    CancelSignature,
    PlaceSignature(usize, f32, f32),

    // Páginas y herramientas
    /// Elige páginas en el panel lateral.
    ChoosePages(BTreeSet<usize>),
    /// Las gira en el archivo, en cuartos de vuelta en sentido horario.
    TurnPages(i32),
    DeletePages,
    /// Las lleva antes de la que ahora está en esa posición.
    MovePages(usize),
    /// Agrega las páginas de otros PDF en esa posición.
    InsertPdf(usize),
    OpenTool(tools::Tool),
    ChangeTool(tools::Tool),
    /// Texto escrito con el teclado del sistema (Android y iPhone).
    TypeTool(TextPurpose, String),
    SubmitTool,
    CancelTool,
    Unprotect,
    /// Comprueba las firmas digitales y las muestra.
    ShowSignatures,
    /// Elige el archivo del certificado para firmar.
    PickCertificate,
    /// Lo abre con la contraseña escrita.
    OpenCertificate,

    // Censurar
    StartRedacting,
    /// Marca un rectángulo de una página.
    AddZone(usize, [f32; 4]),
    /// Marca el texto seleccionado.
    AddSelectedZones,
    /// Marca todos los resultados de la búsqueda.
    AddMatchesZones,
    /// Quita la marca que está en ese punto.
    RemoveZone(usize, f32, f32),
    CancelRedaction,
    ApplyRedaction,

    // Comparar
    /// Compara con otro documento abierto.
    CompareWith(egui::Id),
    /// Elige un archivo para comparar.
    CompareWithFile,
    GoToChange(usize),
    /// Muestra el mismo cambio en el otro documento.
    SeeInOther,
    CloseComparison,

    /// Interrumpe el trabajo en curso.
    CancelWork,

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
    /// Grosor de las líneas y tamaño de los textos.
    SetSize(usize),
    /// Qué hace la herramienta de anotar.
    SetMark(Kind),
    SetTheme(ThemeChoice),
    SetInvert(bool),
    SetSidebar(bool),
    SetSidebarTab(SidebarTab),
    ToggleFullscreen,
    ShowAbout(bool),
    DismissError,
    /// Escape: suelta la anotación elegida; si no hay, cierra la búsqueda; después termina la
    /// lectura en voz alta; y si tampoco, quita la selección.
    Escape,
    /// Pedir un texto con el teclado del sistema (Android y iPhone).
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
        self.0.iter().any(|c| {
            matches!(
                c,
                Command::Save
                    | Command::SaveAs
                    | Command::Print
                    | Command::TurnPages(_)
                    | Command::DeletePages
                    | Command::MovePages(_)
                    | Command::InsertPdf(_)
                    | Command::OpenTool(_)
                    | Command::ApplyRedaction
            )
        })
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
