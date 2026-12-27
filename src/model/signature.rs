//! La firma del usuario: un dibujo o una imagen que se pone sobre las páginas.
//!
//! Es solo visual, como firmar un papel. No es una firma digital con certificado.

use super::file::write_file;
use super::pdf::annotations::{Annotation, Kind};
use super::pdf::drawing::{Stroke, bounds};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Lado mayor de la imagen que se guarda: alcanza para imprimirla bien.
const MAX_SIDE: u32 = 1200;
/// Ancho con el que se la pone en la página, en puntos.
const WIDTH: f32 = 150.0;

/// Tamaño del lugar para dibujarla.
pub const PAD: [f32; 2] = [420.0, 170.0];
/// Grosor del trazo en ese lugar.
pub const PEN: f32 = 2.6;
pub const INKS: [(&str, [u8; 3]); 2] = [("Negro", [0, 0, 0]), ("Azul", [20, 50, 160])];

/// Imagen con transparencia.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Signature {
    Drawn(Drawn),
    Picture(Arc<Picture>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Drawn {
    pub strokes: Vec<Stroke>,
    pub color: [u8; 3],
}

/// Firma que se está preparando.
#[derive(Clone, Default)]
pub struct SignatureEditor {
    pub strokes: Vec<Stroke>,
    /// Posición en [`INKS`].
    pub ink: usize,
    /// Imagen elegida, como vino.
    pub original: Option<Arc<Picture>>,
    /// La misma, lista para usar.
    pub picture: Option<Arc<Picture>>,
    /// Quitarle el fondo blanco del papel.
    pub remove_paper: bool,
}

impl SignatureEditor {
    pub fn set_picture(&mut self, original: Arc<Picture>) {
        self.original = Some(original);
        self.remove_paper = true;
        self.prepare();
    }

    /// Vuelve a preparar la imagen, después de cambiar una opción.
    pub fn prepare(&mut self) {
        self.picture = self
            .original
            .as_ref()
            .map(|p| Arc::new(prepare(p, self.remove_paper)));
    }

    pub fn finish(&self) -> Option<Signature> {
        if let Some(picture) = &self.picture {
            return Some(Signature::Picture(picture.clone()));
        }
        (!self.strokes.is_empty()).then(|| {
            Signature::Drawn(Drawn {
                strokes: self.strokes.clone(),
                color: INKS[self.ink].1,
            })
        })
    }
}

impl Signature {
    /// La firma centrada en un punto de la página, sin salirse.
    pub fn annotation(&self, page: usize, (x, y): (f32, f32), size: (f32, f32)) -> Annotation {
        let mut new = Annotation::new(page, Kind::Signature, Vec::new(), [0; 3]);
        let (w, h) = match self {
            Self::Drawn(drawn) => {
                new.color = drawn.color;
                new.strokes.clone_from(&drawn.strokes);
                new.width = PEN;
                new.fit_rect();
                let r = new.rects.first().copied().unwrap_or([0.0, 0.0, 1.0, 1.0]);
                (r[2] - r[0], r[3] - r[1])
            }
            Self::Picture(picture) => {
                new.picture = Some(picture.clone());
                (picture.width as f32, picture.height as f32)
            }
        };
        let scale = (WIDTH.min(size.0 * 0.5) / w).min(size.1 * 0.2 / h);
        let (w, h) = (w * scale, h * scale);
        let x = (x - w / 2.0).clamp(0.0, (size.0 - w).max(0.0));
        let y = (y - h / 2.0).clamp(0.0, (size.1 - h).max(0.0));
        let rect = [x, y, x + w, y + h];
        if new.strokes.is_empty() {
            new.rects = vec![rect];
            new
        } else {
            new.placed_in(rect)
        }
    }

    // --- En el disco -------------------------------------------------------------------------

    fn files(folder: &Path) -> (PathBuf, PathBuf) {
        (folder.join("firma.json"), folder.join("firma.png"))
    }

    /// La que se guardó la última vez.
    pub fn load(folder: &Path) -> Option<Self> {
        let (drawn, picture) = Self::files(folder);
        if let Ok(text) = std::fs::read(drawn) {
            return serde_json::from_slice(&text).ok().map(Self::Drawn);
        }
        let picture = Picture::read(&std::fs::read(picture).ok()?).ok()?;
        Some(Self::Picture(Arc::new(picture)))
    }

    /// La guarda en este dispositivo, en lugar de la anterior.
    pub fn save(&self, folder: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(folder)?;
        let (drawn, picture) = Self::files(folder);
        let (file, data, other) = match self {
            Self::Drawn(d) => (drawn, serde_json::to_vec(d)?, picture),
            Self::Picture(p) => (picture, p.png().map_err(std::io::Error::other)?, drawn),
        };
        write_file(&file, &data)?;
        match std::fs::remove_file(other) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

impl Picture {
    /// Lee una imagen PNG o JPEG.
    pub fn read(data: &[u8]) -> Result<Self, String> {
        let read = || -> image::ImageResult<DynamicImage> {
            let mut decoder = ImageReader::new(Cursor::new(data))
                .with_guessed_format()?
                .into_decoder()?;
            // Las fotos del teléfono suelen venir acostadas, con la indicación de girarlas.
            let orientation = decoder.orientation()?;
            let mut image = DynamicImage::from_decoder(decoder)?;
            image.apply_orientation(orientation);
            Ok(image)
        };
        let image = read().map_err(|e| {
            log::warn!("Imagen de la firma: {e}");
            "No se pudo leer la imagen. Tiene que ser PNG o JPG."
        })?;
        let image = if image.width().max(image.height()) > MAX_SIDE {
            image.thumbnail(MAX_SIDE, MAX_SIDE)
        } else {
            image
        };
        let image = image.into_rgba8();
        Ok(Self {
            width: image.width(),
            height: image.height(),
            rgba: image.into_raw(),
        })
    }

    fn png(&self) -> Result<Vec<u8>, String> {
        let image = RgbaImage::from_raw(self.width, self.height, self.rgba.clone());
        let mut out = Cursor::new(Vec::new());
        image
            .ok_or("tamaño incorrecto")?
            .write_to(&mut out, image::ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        Ok(out.into_inner())
    }
}

/// Vuelve transparente el papel, si se pide, y recorta los bordes vacíos.
fn prepare(picture: &Picture, remove_paper: bool) -> Picture {
    let mut rgba = picture.rgba.clone();
    if remove_paper {
        let light = |px: &[u8]| {
            let [r, g, b] = [px[0], px[1], px[2]].map(u32::from);
            (r * 299 + g * 587 + b * 114) / 1000
        };
        // El papel es lo que más abunda entre lo claro: en una foto no llega a ser blanco.
        let mut count = [0_u32; 256];
        for px in rgba.chunks_exact(4).filter(|px| px[3] > 0) {
            count[light(px) as usize] += 1;
        }
        let half = count.iter().sum::<u32>() / 2;
        let mut sum = 0;
        let paper = count.iter().position(|n| {
            sum += n;
            sum > half
        });
        let paper = paper.unwrap_or(255) as f32;
        let (full, none) = (paper * 0.5, paper * 0.84);
        for px in rgba.chunks_exact_mut(4) {
            let ink = ((none - light(px) as f32) / (none - full).max(1.0)).clamp(0.0, 1.0);
            px[3] = (f32::from(px[3]) * ink) as u8;
        }
    }
    let (w, h) = (picture.width as usize, picture.height as usize);
    let used: Vec<[f32; 2]> = (0..w * h)
        .filter(|i| rgba[i * 4 + 3] > 40)
        .map(|i| [(i % w) as f32, (i / w) as f32])
        .collect();
    let Some(r) = bounds(&used) else {
        // No quedó nada: mejor la imagen tal como vino.
        return picture.clone();
    };
    let [x0, y0] = [r[0], r[1]].map(|v| (v as usize).saturating_sub(4));
    let (x1, y1) = ((r[2] as usize + 5).min(w), (r[3] as usize + 5).min(h));
    let cropped = (y0..y1).flat_map(|y| &rgba[(y * w + x0) * 4..(y * w + x1) * 4]);
    Picture {
        width: (x1 - x0) as u32,
        height: (y1 - y0) as u32,
        rgba: cropped.copied().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Una hoja grisácea con un trazo oscuro en el medio.
    fn photo() -> Picture {
        let mut rgba = Vec::new();
        for y in 0..100 {
            for x in 0..200 {
                let ink = (60..140).contains(&x) && (45..55).contains(&y);
                let c = if ink { 30 } else { 205 + (x % 10) as u8 };
                rgba.extend([c, c, c, 255]);
            }
        }
        Picture {
            width: 200,
            height: 100,
            rgba,
        }
    }

    #[test]
    fn quita_el_papel_y_recorta() {
        let clean = prepare(&photo(), true);
        assert_eq!((clean.width, clean.height), (88, 18));
        assert_eq!(clean.rgba[3], 0, "el papel es transparente");
        let middle = (9 * 88 + 44) * 4;
        assert_eq!(clean.rgba[middle + 3], 255, "la tinta no");
        let same = prepare(&photo(), false);
        assert_eq!((same.width, same.height), (200, 100));
    }

    #[test]
    fn lee_fotos_y_las_endereza() {
        let image = RgbaImage::from_fn(60, 20, |x, _| {
            let c = if x < 30 { 0 } else { 255 };
            image::Rgba([c, c, c, 255])
        });
        let mut jpeg = Cursor::new(Vec::new());
        let rgb = DynamicImage::from(image).into_rgb8();
        rgb.write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
        let mut jpeg = jpeg.into_inner();
        let plain = Picture::read(&jpeg).unwrap();
        assert_eq!((plain.width, plain.height), (60, 20));
        // Un bloque EXIF que solo dice «girar 90 grados», como los de los teléfonos.
        let exif = b"\xFF\xE1\x00\x22Exif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        jpeg.splice(2..2, exif.iter().copied());
        let turned = Picture::read(&jpeg).unwrap();
        assert_eq!((turned.width, turned.height), (20, 60));
        assert!(turned.rgba[0] < 60 && turned.rgba[59 * 20 * 4] > 200);
        assert!(Picture::read(b"esto no es una imagen").is_err());
    }

    #[test]
    fn guarda_una_sola() {
        let folder = std::env::temp_dir().join(format!("adam-firma-{}", std::process::id()));
        assert!(Signature::load(&folder).is_none());
        let drawn = Signature::Drawn(Drawn {
            strokes: vec![vec![[1.0, 2.0], [30.5, 4.0]]],
            color: INKS[1].1,
        });
        drawn.save(&folder).unwrap();
        assert_eq!(Signature::load(&folder), Some(drawn));
        let picture = Signature::Picture(Arc::new(photo()));
        picture.save(&folder).unwrap();
        assert_eq!(Signature::load(&folder), Some(picture));
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn no_se_sale_de_la_pagina() {
        let picture = Signature::Picture(Arc::new(photo()));
        let a = picture.annotation(0, (590.0, 5.0), (600.0, 800.0));
        let [x0, y0, x1, y1] = a.rects[0];
        assert!(x0 > 0.0 && y0 >= 0.0 && x1 <= 600.0);
        assert!(
            ((x1 - x0) / (y1 - y0) - 2.0).abs() < 0.01,
            "conserva la forma"
        );
    }
}
