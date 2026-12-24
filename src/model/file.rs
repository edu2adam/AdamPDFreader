//! El archivo en el disco: leerlo, saber si otro lo cambió y guardarlo sin riesgos.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// Un archivo que se está abriendo. Los datos se conservan para reintentar con contraseña.
#[derive(Clone)]
pub struct Source {
    pub path: PathBuf,
    pub name: String,
    pub data: Option<Arc<Vec<u8>>>,
    /// Tamaño y fecha al leerlo, para no pisar cambios hechos por otro programa.
    pub stamp: Option<Stamp>,
}

impl Source {
    pub fn new(path: PathBuf, name: String) -> Self {
        Self {
            path,
            name,
            data: None,
            stamp: None,
        }
    }
}

pub type Stamp = (u64, SystemTime);

pub fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// Escribe el archivo completo aparte y recién entonces reemplaza al anterior: si algo
/// falla a mitad de camino, el original sigue intacto.
pub fn write_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    // Si es un acceso directo simbólico, se escribe en el archivo al que apunta.
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let temp = path.with_file_name(name);
    let result = (|| {
        let mut file = std::fs::File::create(&temp)?;
        std::io::Write::write_all(&mut file, data)?;
        file.sync_all()?;
        drop(file);
        if let Ok(meta) = std::fs::metadata(&path) {
            std::fs::set_permissions(&temp, meta.permissions())?;
        }
        std::fs::rename(&temp, &path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}
