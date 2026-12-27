//! Achicar los contenidos de un PDF: comprimirlos mejor y bajar la resolución de las
//! imágenes.

use super::rewrite::deflate;
use hayro::hayro_syntax::object::stream::{ImageColorSpace, ImageDecodeParams};
use hayro::hayro_syntax::object::{Array, Dict, Name, Object, Stream};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, GrayImage, RgbImage};

/// Qué hacer con las imágenes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Images {
    /// Lado mayor, en píxeles. Sale del tamaño de la página más grande: así ninguna queda
    /// con menos resolución que la pedida, aunque ocupe la página entera.
    pub max_side: u32,
    /// Calidad del JPEG, de 1 a 100.
    pub quality: u8,
}

/// Contenido nuevo para un objeto.
pub struct Small {
    pub data: Vec<u8>,
    /// Entradas que ya no valen, y las que van en su lugar.
    pub skip: Vec<&'static str>,
    pub extra: String,
}

/// La versión más chica de un contenido, o `None` si conviene dejarlo como está.
pub fn shrink(stream: &Stream<'_>, images: Option<&Images>, is_mask: bool) -> Option<Small> {
    let dict = stream.dict();
    let is = |key: &str, value: &str| {
        dict.get::<Name<'_>>(key)
            .is_some_and(|n| n.as_str() == value)
    };
    // Los metadatos se dejan a la vista, para los programas que los buscan sin leer el PDF.
    if is("Type", "Metadata") || dict.contains_key("F") {
        return None;
    }
    if is("Subtype", "Image")
        && !is_mask
        && let Some(images) = images
        && let Some(small) = shrink_image(stream, images)
    {
        return Some(small);
    }
    let old = stream.raw_data().len();
    if old < 64 {
        return None;
    }
    let data = deflate(&stream.decoded_data().ok()?).ok()?;
    (data.len() < old).then(|| Small {
        data,
        skip: vec!["Filter", "DecodeParms"],
        extra: "/Filter/FlateDecode".into(),
    })
}

/// Cantidad de colores básicos, solo para los casos comunes.
fn components(dict: &Dict<'_>) -> Option<u8> {
    let family = |name: &str| match name {
        "DeviceRGB" | "CalRGB" | "RGB" => Some(3),
        "DeviceGray" | "CalGray" | "G" => Some(1),
        _ => None,
    };
    match dict.get::<Object<'_>>("ColorSpace")? {
        Object::Name(n) => family(n.as_str()),
        Object::Array(a) => {
            let items: Vec<Object<'_>> = a.iter::<Object<'_>>().collect();
            match items.first()? {
                Object::Name(n) if n.as_str() == "ICCBased" => {
                    let Object::Stream(profile) = items.get(1)? else {
                        return None;
                    };
                    let n = profile.dict().get::<u8>("N")?;
                    matches!(n, 1 | 3).then_some(n)
                }
                Object::Name(n) => family(n.as_str()),
                _ => None,
            }
        }
        _ => None,
    }
}

fn shrink_image(stream: &Stream<'_>, images: &Images) -> Option<Small> {
    let dict = stream.dict();
    let (width, height) = (dict.get::<u32>("Width")?, dict.get::<u32>("Height")?);
    let special = dict.get::<bool>("ImageMask") == Some(true)
        || dict.get::<Array<'_>>("Mask").is_some()
        || dict.contains_key("Decode")
        || dict.get::<u8>("SMaskInData").is_some_and(|v| v != 0);
    if special || width == 0 || height == 0 || width.max(height) < 32 {
        return None;
    }
    let declared = components(dict);
    let bits = dict.get::<u8>("BitsPerComponent");
    if dict.contains_key("ColorSpace") && declared.is_none() {
        return None;
    }
    let decoded = stream
        .decoded_image(&ImageDecodeParams {
            is_indexed: false,
            bpc: bits,
            num_components: declared,
            target_dimension: None,
            width,
            height,
        })
        .ok()?;
    let (bits, count) = match &decoded.image_data {
        Some(data) if data.alpha.is_some() || (data.width, data.height) != (width, height) => {
            return None;
        }
        Some(data) => {
            let count = match data.color_space {
                Some(ImageColorSpace::Gray) => Some(1),
                Some(ImageColorSpace::Rgb) => Some(3),
                Some(_) => return None,
                None => declared,
            };
            (Some(data.bits_per_component), count)
        }
        None => (bits, declared),
    };
    let count = count.filter(|&n| declared.is_none_or(|d| d == n))?;
    let size = width as usize * height as usize * usize::from(count);
    if bits != Some(8) || decoded.data.len() < size {
        return None;
    }
    let samples = decoded.data[..size].to_vec();
    let mut image = if count == 1 {
        DynamicImage::from(GrayImage::from_raw(width, height, samples)?)
    } else {
        DynamicImage::from(RgbImage::from_raw(width, height, samples)?)
    };
    if width.max(height) > images.max_side {
        image = image.resize(images.max_side, images.max_side, FilterType::Triangle);
    }
    let mut data = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut data, images.quality);
    image.write_with_encoder(encoder).ok()?;
    // Volver a comprimir siempre pierde algo de calidad: tiene que valer la pena.
    if data.len() * 10 > stream.raw_data().len() * 9 {
        return None;
    }
    let mut extra = format!(
        "/Filter/DCTDecode/BitsPerComponent 8/Width {}/Height {}",
        image.width(),
        image.height()
    );
    if declared.is_none() {
        extra += if count == 1 {
            "/ColorSpace/DeviceGray"
        } else {
            "/ColorSpace/DeviceRGB"
        };
    }
    Some(Small {
        data,
        skip: vec![
            "Filter",
            "DecodeParms",
            "BitsPerComponent",
            "Width",
            "Height",
        ],
        extra,
    })
}
