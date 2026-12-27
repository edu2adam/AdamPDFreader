//! Herramientas que hacen archivos nuevos o tardan: exportar imágenes, dividir, comprimir,
//! reconocer texto y firmar. También los datos de todos sus diálogos.

use super::file::write_file;
use super::ocr::{Picture, Reader};
use super::pdf::Document;
use super::pdf::contents::Word;
use super::pdf::rewrite::{CANCELLED, Rewrite};
use super::pdf::shrink::Images;
use super::pdf::sign::{Details, Identity, Signature};
use super::pdf::text::PageText;
use super::print::{page_image, parse_pages};
use hayro::RenderCache;
use image::RgbImage;
use image::codecs::jpeg::JpegEncoder;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub const DPIS: [u32; 4] = [72, 150, 300, 600];

/// Diálogo abierto.
#[derive(Clone)]
pub enum Tool {
    Images(ExportImages),
    Split(Split),
    Compress(Compress),
    Password(PasswordTool),
    Recognize(Recognize),
    Certify(Certify),
    /// Firmas que tiene el documento, ya comprobadas.
    Signatures(Vec<Signature>),
    Compare(CompareTool),
}

#[derive(Clone)]
pub struct ExportImages {
    pub all: bool,
    /// Páginas escritas, como `1-3, 5`.
    pub pages: String,
    pub jpeg: bool,
    pub dpi: u32,
}

impl Default for ExportImages {
    fn default() -> Self {
        Self {
            all: true,
            pages: String::new(),
            jpeg: false,
            dpi: 150,
        }
    }
}

#[derive(Clone)]
pub struct Split {
    /// Dividir todo en partes; si no, hacer un PDF con algunas páginas.
    pub parts: bool,
    pub pages: String,
    pub every: usize,
}

#[derive(Clone, Default)]
pub struct Compress {
    /// Posición en [`LEVELS`].
    pub level: usize,
    /// Ya comprimido, a la espera de que se elija dónde guardarlo.
    pub result: Option<Arc<Vec<u8>>>,
}

pub struct Level {
    pub name: &'static str,
    pub help: &'static str,
    /// Puntos por pulgada y calidad de las imágenes; `None` si no se tocan.
    pub images: Option<(f32, u8)>,
}

pub const LEVELS: [Level; 3] = [
    Level {
        name: "Sin perder calidad",
        help: "Las imágenes quedan igual. Suele achicar poco.",
        images: None,
    },
    Level {
        name: "Equilibrada",
        help: "Imágenes a 150 puntos por pulgada: se lee e imprime bien.",
        images: Some((150.0, 75)),
    },
    Level {
        name: "La más chica",
        help: "Imágenes a 96 puntos por pulgada: para leer en pantalla o mandar por correo.",
        images: Some((96.0, 55)),
    },
];

#[derive(Clone, Default)]
pub struct PasswordTool {
    pub first: String,
    pub second: String,
    /// Contraseña de propietario, para quitar una protección ajena.
    pub owner: String,
    pub wrong: bool,
}

/// Reconocer el texto de páginas escaneadas.
#[derive(Clone, Default)]
pub struct Recognize {
    /// Solo las páginas escritas; si no, todas las que no tienen texto.
    pub some: bool,
    pub pages: String,
}

/// Firmar con un certificado.
#[derive(Clone)]
pub struct Certify {
    /// Archivo elegido: su nombre y su contenido.
    pub file: Option<(String, Arc<Vec<u8>>)>,
    pub password: String,
    pub wrong: bool,
    /// El certificado ya abierto.
    pub identity: Option<Arc<Identity>>,
    pub reason: String,
    pub place: String,
    pub corner: Corner,
}

impl Default for Certify {
    fn default() -> Self {
        Self {
            file: None,
            password: String::new(),
            wrong: false,
            identity: None,
            reason: String::new(),
            place: String::new(),
            corner: Corner::BottomRight,
        }
    }
}

/// En qué parte de la página se ve la firma.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Corner {
    BottomRight,
    BottomLeft,
    TopRight,
    TopLeft,
    Hidden,
}

impl Corner {
    pub const ALL: [(Self, &'static str); 5] = [
        (Self::BottomRight, "Abajo a la derecha"),
        (Self::BottomLeft, "Abajo a la izquierda"),
        (Self::TopRight, "Arriba a la derecha"),
        (Self::TopLeft, "Arriba a la izquierda"),
        (Self::Hidden, "Que no se vea en la página"),
    ];

    fn rect(self, (width, height): (f32, f32)) -> Option<[f32; 4]> {
        const MARGIN: f32 = 30.0;
        let (w, h) = (200.0_f32.min(width * 0.6), 64.0_f32.min(height * 0.3));
        let margin = MARGIN.min(width * 0.05).min(height * 0.05);
        let (right, bottom) = match self {
            Self::BottomRight => (true, true),
            Self::BottomLeft => (false, true),
            Self::TopRight => (true, false),
            Self::TopLeft => (false, false),
            Self::Hidden => return None,
        };
        let x = if right { width - margin - w } else { margin };
        let y = if bottom { height - margin - h } else { margin };
        Some([x, y, x + w, y + h])
    }
}

impl Certify {
    /// Lo que acompaña a la firma, si se la pone en esa página.
    pub fn details(&self, page: usize, size: (f32, f32)) -> Details {
        Details {
            reason: self.reason.clone(),
            place: self.place.clone(),
            shown: self.corner.rect(size).map(|r| (page, r)),
        }
    }
}

#[derive(Clone, Default)]
pub struct CompareTool {
    /// El documento abierto es la versión anterior.
    pub is_old: bool,
}

/// Trabajo largo en otro hilo.
pub struct Working {
    pub title: &'static str,
    pub progress: Arc<Progress>,
}

#[derive(Default)]
pub struct Progress {
    done: AtomicUsize,
    total: AtomicUsize,
    cancelled: AtomicBool,
}

impl Progress {
    /// Anota el avance. Devuelve `false` si el usuario canceló.
    pub fn set(&self, done: usize, total: usize) -> bool {
        self.done.store(done, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        !self.cancelled.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// Parte hecha, de 0 a 1.
    pub fn fraction(&self) -> f32 {
        let total = self.total.load(Ordering::Relaxed).max(1);
        self.done.load(Ordering::Relaxed) as f32 / total as f32
    }
}

/// Dónde van los archivos.
#[derive(Clone)]
pub enum Target {
    File(PathBuf),
    /// Carpeta que todavía no existe.
    Folder(PathBuf),
}

impl Target {
    fn write(&self, name: &str, data: &[u8]) -> Result<(), String> {
        let path = match self {
            Self::File(path) => path.clone(),
            Self::Folder(folder) => {
                std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
                folder.join(name)
            }
        };
        write_file(&path, data).map_err(|e| format!("No se pudo escribir {}: {e}", path.display()))
    }
}

/// Una carpeta nueva adentro de otra, sin pisar ninguna que ya esté.
pub fn new_folder(inside: &Path, name: &str) -> PathBuf {
    let names = std::iter::once(name.to_owned()).chain((2..).map(|n| format!("{name} {n}")));
    let mut paths = names.map(|n| inside.join(n));
    paths
        .find(|p| !p.exists())
        .unwrap_or_else(|| inside.join(name))
}

impl ExportImages {
    pub fn chosen(&self, count: usize) -> Option<Vec<usize>> {
        if self.all {
            Some((0..count).collect())
        } else {
            parse_pages(&self.pages, count)
        }
    }

    pub fn extension(&self) -> &'static str {
        if self.jpeg { "jpg" } else { "png" }
    }

    /// Dibuja cada página en un archivo. Devuelve cuántos hizo.
    pub fn run(
        &self,
        doc: &Document,
        stem: &str,
        target: &Target,
        progress: &Progress,
    ) -> Result<usize, String> {
        let pages = self.chosen(doc.page_count()).unwrap_or_default();
        let digits = doc.page_count().to_string().len();
        let mut cache = RenderCache::new();
        for (i, &page) in pages.iter().enumerate() {
            if !progress.set(i, pages.len()) {
                return Err(CANCELLED.into());
            }
            if i % 50 == 49 {
                cache = RenderCache::new(); // solo sabe crecer
            }
            let image = page_image(doc, &cache, page, self.dpi as f32);
            let [width, height] = image.resolution().map(|n| n as u32);
            let rgb: Vec<u8> = (image.pixels().iter())
                .flat_map(|p| [p.r(), p.g(), p.b()])
                .collect();
            let image = RgbImage::from_raw(width, height, rgb).ok_or("Página ilegible.")?;
            let data = self.encode(&image)?;
            let extension = self.extension();
            let name = format!("{stem} - página {:0digits$}.{extension}", page + 1);
            target.write(&name, &data)?;
        }
        Ok(pages.len())
    }

    /// Imagen con la resolución anotada, para que se imprima en su tamaño real.
    fn encode(&self, image: &RgbImage) -> Result<Vec<u8>, String> {
        let mut out = std::io::Cursor::new(Vec::new());
        if self.jpeg {
            let mut encoder = JpegEncoder::new_with_quality(&mut out, 90);
            encoder.set_pixel_density(image::codecs::jpeg::PixelDensity::dpi(self.dpi as u16));
            image.write_with_encoder(encoder)
        } else {
            image.write_to(&mut out, image::ImageFormat::Png)
        }
        .map_err(|e| e.to_string())?;
        let mut out = out.into_inner();
        if !self.jpeg {
            add_density(&mut out, self.dpi);
        }
        Ok(out)
    }
}

/// Agrega a un PNG el bloque que dice su resolución, después del primero.
fn add_density(png: &mut Vec<u8>, dpi: u32) {
    const HEADER: usize = 8 + 25;
    let per_meter = (f64::from(dpi) / 0.0254).round() as u32;
    let mut chunk = b"pHYs".to_vec();
    chunk.extend_from_slice(&per_meter.to_be_bytes());
    chunk.extend_from_slice(&per_meter.to_be_bytes());
    chunk.push(1);
    let mut crc = flate2::Crc::new();
    crc.update(&chunk);
    let block = [
        &9_u32.to_be_bytes()[..],
        &chunk,
        &crc.sum().to_be_bytes()[..],
    ];
    png.splice(HEADER..HEADER, block.concat());
}

impl Split {
    /// Páginas de cada archivo nuevo, si lo pedido tiene sentido.
    pub fn groups(&self, count: usize) -> Option<Vec<Vec<usize>>> {
        if self.parts {
            let every = self.every.max(1);
            let all: Vec<usize> = (0..count).collect();
            (every < count).then(|| all.chunks(every).map(<[usize]>::to_vec).collect())
        } else {
            Some(vec![parse_pages(&self.pages, count)?])
        }
    }

    pub fn run(
        &self,
        doc: &Document,
        stem: &str,
        target: &Target,
        progress: &Progress,
    ) -> Result<usize, String> {
        let groups = self.groups(doc.page_count()).unwrap_or_default();
        let digits = groups.len().to_string().len();
        for (i, pages) in groups.iter().enumerate() {
            if !progress.set(i, groups.len()) {
                return Err(CANCELLED.into());
            }
            let data = doc.extract(pages)?;
            target.write(&format!("{stem} - parte {:0digits$}.pdf", i + 1), &data)?;
        }
        Ok(groups.len())
    }
}

impl Compress {
    pub fn run(&self, doc: &Document, progress: &Progress) -> Result<Arc<Vec<u8>>, String> {
        let sides = doc.sizes.iter().map(|(w, h)| w.max(*h));
        let side = sides.fold(1.0, f32::max);
        doc.rewritten(&Rewrite {
            compress: true,
            images: LEVELS[self.level].images.map(|(dpi, quality)| Images {
                max_side: (side / 72.0 * dpi).ceil() as u32,
                quality,
            }),
            progress: &|done, total| progress.set(done, total),
            ..Rewrite::default()
        })
    }
}

/// Texto reconocido: cada página con sus palabras.
pub type Recognized = Vec<(usize, Vec<Word>)>;

impl Recognize {
    /// Puntos por pulgada con los que se lee la página.
    const DPI: f32 = 200.0;
    /// Con menos letras se considera que la página no tiene texto: puede ser solo un sello o
    /// un número.
    const FEW: usize = 20;

    /// Páginas para revisar.
    pub fn chosen(&self, count: usize) -> Option<Vec<usize>> {
        if self.some {
            parse_pages(&self.pages, count)
        } else {
            Some((0..count).collect())
        }
    }

    pub fn run(
        &self,
        doc: &Document,
        reader: &Reader,
        progress: &Progress,
    ) -> Result<Recognized, String> {
        let pages = self.chosen(doc.page_count()).unwrap_or_default();
        let mut out = Vec::new();
        for (i, &page) in pages.iter().enumerate() {
            // De a centésimos de página: cada una lleva unos segundos.
            let step = |part: f32| {
                let done = i * 100 + (part * 100.0) as usize;
                progress.set(done, pages.len() * 100)
            };
            if !step(0.0) {
                return Err(CANCELLED.into());
            }
            let text = PageText::extract(doc, page);
            let letters = || text.chars.iter().filter(|c| !c.c.is_whitespace());
            if !self.some && letters().count() >= Self::FEW {
                continue;
            }
            // Sin las anotaciones: esas ya tienen su texto.
            let (width, height, rgb) = super::pdf::redact::picture(doc, page, Self::DPI);
            let scale = doc.sizes[page].0 / width as f32;
            let words = reader.words(&Picture { width, height, rgb }, &step)?;
            let words: Vec<Word> = words
                .into_iter()
                .map(|word| Word {
                    start: word.start.map(|v| v * scale),
                    width: word.width * scale,
                    height: word.height * scale,
                    ..word
                })
                // Lo que ya se podía seleccionar no hace falta repetirlo.
                .filter(|word| {
                    let [x, y] = word.middle();
                    !letters().any(|c| super::pdf::text::contains(c.rect, x, y))
                })
                .collect();
            if !words.is_empty() {
                out.push((page, words));
            }
        }
        Ok(out)
    }
}

/// Tamaño de un archivo, para mostrarlo.
pub fn size_text(bytes: usize) -> String {
    let kb = bytes as f64 / 1024.0;
    let text = if kb < 1000.0 {
        format!("{kb:.0} KB")
    } else {
        format!("{:.1} MB", kb / 1024.0)
    };
    text.replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arma_los_grupos() {
        let split = |parts, pages: &str, every| Split {
            parts,
            pages: pages.into(),
            every,
        };
        let groups = split(true, "", 2).groups(5);
        assert_eq!(groups, Some(vec![vec![0, 1], vec![2, 3], vec![4]]));
        assert_eq!(split(true, "", 5).groups(5), None);
        assert_eq!(
            split(false, "2-3, 5", 1).groups(5),
            Some(vec![vec![1, 2, 4]])
        );
        assert_eq!(split(false, "6", 1).groups(5), None);
    }

    #[test]
    fn exporta_y_no_pisa_carpetas() {
        let path = format!("{}/tests/pdf/basico.pdf", env!("CARGO_MANIFEST_DIR"));
        let data = Arc::new(std::fs::read(path).unwrap());
        let doc = Document::open(data, "", "x".into()).unwrap();
        let base = std::env::temp_dir().join(format!("adam-exportar-{}", std::process::id()));
        let folder = new_folder(&base, "Salida");
        let progress = Progress::default();
        for jpeg in [false, true] {
            let export = ExportImages {
                all: false,
                pages: "1, 3".into(),
                jpeg,
                dpi: 72,
            };
            let target = Target::Folder(folder.clone());
            assert_eq!(export.run(&doc, "Apunte", &target, &progress), Ok(2));
            let file = format!("Apunte - página 3.{}", export.extension());
            let image = image::open(folder.join(file)).unwrap();
            let (w, h) = doc.sizes[2];
            assert_eq!(
                (image.width(), image.height()),
                (w.ceil() as u32, h.ceil() as u32)
            );
        }
        assert_eq!(new_folder(&base, "Salida"), base.join("Salida 2"));
        progress.cancel();
        let split = Split {
            parts: true,
            pages: String::new(),
            every: 1,
        };
        let target = Target::Folder(folder);
        assert_eq!(
            split.run(&doc, "x", &target, &progress),
            Err(CANCELLED.into())
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn muestra_los_tamanos() {
        assert_eq!(size_text(2048), "2 KB");
        assert_eq!(size_text(3_500_000), "3,3 MB");
    }
}
