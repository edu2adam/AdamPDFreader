//! Biblioteca: qué documentos se abrieron, por dónde iba cada uno y sus marcadores.
//!
//! Se guarda en un archivo JSON propio, en la carpeta de datos del programa. Los PDF no se
//! modifican.

use super::file::write_file;
use super::navigation::Place;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Cuántos se ofrecen para volver a abrir.
pub const RECENT: usize = 12;
/// Cuántos se recuerdan en total. Los que tienen marcadores no cuentan.
const MAX_ENTRIES: usize = 500;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    pub page: usize,
    pub title: String,
}

/// Lo que se recuerda de un documento.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// Ruta del archivo o, en Android, su dirección. Vacío si no se lo puede reabrir.
    pub location: String,
    pub name: String,
    /// Identificador interno del PDF: permite reconocerlo si se lo movió de carpeta.
    pub id: String,
    /// Última vez que se abrió, en segundos desde 1970.
    pub opened: u64,
    /// Aparece en la lista de recientes.
    pub recent: bool,
    pub place: Place,
    pub bookmarks: Vec<Bookmark>,
}

#[derive(Default)]
pub struct Library {
    file: Option<PathBuf>,
    entries: Vec<Entry>,
}

impl Library {
    /// La lee de la carpeta de datos. Sin carpeta funciona igual, pero no recuerda nada.
    pub fn open(folder: Option<PathBuf>) -> Self {
        let mut library = Self {
            file: folder.map(|f| f.join("biblioteca.json")),
            entries: Vec::new(),
        };
        library.reload();
        library
    }

    /// Vuelve a leer el archivo: puede haberlo cambiado otra ventana del programa.
    fn reload(&mut self) {
        let Some(file) = &self.file else { return };
        let Ok(text) = std::fs::read(file) else {
            return; // todavía no existe
        };
        match serde_json::from_slice(&text) {
            Ok(entries) => self.entries = entries,
            Err(e) => {
                // No se pisa: ahí pueden estar los marcadores del usuario.
                log::warn!("No se pudo leer la biblioteca: {e}");
                let _ = std::fs::rename(file, file.with_extension("dañado.json"));
            }
        }
    }

    fn save(&mut self) {
        self.entries.sort_by_key(|e| std::cmp::Reverse(e.opened));
        let mut plain = 0;
        self.entries.retain(|e| {
            plain += usize::from(e.bookmarks.is_empty());
            !e.bookmarks.is_empty() || plain <= MAX_ENTRIES
        });
        let Some(file) = &self.file else { return };
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let written = serde_json::to_vec_pretty(&self.entries)
            .map_err(std::io::Error::from)
            .and_then(|text| write_file(file, &text));
        if let Err(e) = written {
            log::warn!("No se pudo guardar la biblioteca: {e}");
        }
    }

    /// Lo que se sabe de un documento: por su lugar o, si se lo movió, por su contenido.
    pub fn find(&self, location: &str, id: &str) -> Option<&Entry> {
        let by_location = |e: &&Entry| !location.is_empty() && e.location == location;
        let by_id = |e: &&Entry| !id.is_empty() && e.id == id;
        self.entries
            .iter()
            .find(by_location)
            .or_else(|| self.entries.iter().find(by_id))
    }

    /// Guarda lo que se sabe de un documento, en lugar de lo anterior.
    pub fn record(&mut self, mut entry: Entry) {
        self.reload();
        // En Android, lo que llega de otra aplicación no se puede reabrir. Si es un
        // documento conocido, se conserva el lugar que sí sirve.
        if entry.location.is_empty()
            && !entry.id.is_empty()
            && let Some(old) = self.entries.iter().find(|e| e.id == entry.id)
        {
            entry.location.clone_from(&old.location);
        }
        self.entries.retain(|e| {
            let same_place = !entry.location.is_empty() && e.location == entry.location;
            let same_document = !entry.id.is_empty() && e.id == entry.id;
            // El mismo documento en otro lugar: si aquel ya no existe es que se movió.
            let moved = same_document && !Path::new(&e.location).exists();
            !same_place && !moved
        });
        self.entries.push(entry);
        self.save();
    }

    /// Los últimos que se pueden volver a abrir.
    pub fn recent(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|e| e.recent && !e.location.is_empty())
            .take(RECENT)
    }

    /// Saca un documento de los recientes; la posición y los marcadores quedan.
    pub fn hide(&mut self, location: &str) {
        self.change(|e| {
            if e.location == location {
                e.recent = false;
            }
        });
    }

    /// Vacía la lista de recientes.
    pub fn hide_all(&mut self) {
        self.change(|e| e.recent = false);
    }

    fn change(&mut self, change: impl FnMut(&mut Entry)) {
        self.reload();
        self.entries.iter_mut().for_each(change);
        self.save();
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("adam-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder
    }

    fn entry(location: &str, id: &str, opened: u64) -> Entry {
        Entry {
            location: location.into(),
            id: id.into(),
            opened,
            recent: true,
            ..Entry::default()
        }
    }

    #[test]
    fn recuerda_y_ordena() {
        let folder = folder("orden");
        let mut library = Library::open(Some(folder.clone()));
        library.record(entry("/a.pdf", "", 1));
        library.record(entry("/b.pdf", "", 2));
        let mut again = entry("/a.pdf", "", 3);
        again.bookmarks.push(Bookmark {
            page: 4,
            title: "Acá".into(),
        });
        library.record(again.clone());

        let mut library = Library::open(Some(folder.clone()));
        let recent: Vec<_> = library.recent().map(|e| e.location.as_str()).collect();
        assert_eq!(recent, ["/a.pdf", "/b.pdf"]);
        assert_eq!(library.find("/a.pdf", ""), Some(&again));

        library.hide_all();
        assert_eq!(library.recent().count(), 0);
        assert_eq!(library.find("/a.pdf", "").unwrap().bookmarks.len(), 1);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn reconoce_un_archivo_movido() {
        let mut library = Library::default();
        library.record(entry("/no-existe/viejo.pdf", "abc", 1));
        assert!(library.find("/nuevo.pdf", "abc").is_some());
        assert!(library.find("/nuevo.pdf", "").is_none());
        library.record(entry("/nuevo.pdf", "abc", 2));
        assert_eq!(library.recent().count(), 1, "el lugar viejo ya no sirve");
    }

    #[test]
    fn un_archivo_dañado_no_se_pisa() {
        let folder = folder("danado");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("biblioteca.json"), "[{ roto").unwrap();
        let mut library = Library::open(Some(folder.clone()));
        library.record(entry("/a.pdf", "", 1));
        let kept = std::fs::read_to_string(folder.join("biblioteca.dañado.json")).unwrap();
        assert_eq!(kept, "[{ roto");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn los_marcadores_no_se_pierden_por_cantidad() {
        let mut library = Library::default();
        let mut marked = entry("/marcado.pdf", "", 0);
        marked.bookmarks.push(Bookmark {
            page: 0,
            title: String::new(),
        });
        library.entries = vec![marked];
        library
            .entries
            .extend((1..700).map(|i| entry(&format!("/{i}.pdf"), "", i)));
        library.save();
        assert_eq!(library.entries.len(), MAX_ENTRIES + 1);
        assert!(library.find("/marcado.pdf", "").is_some());
    }
}
