//! Censurar: quitar de verdad lo que hay en una zona, no solo taparlo.
//!
//! Se saca del contenido de la página cada letra que cae en la zona, se borran esos píxeles de
//! las imágenes y arriba se pinta un rectángulo negro. Después se comprueba el resultado: que
//! no quede texto en la zona y que el resto se vea igual. Si la página tiene algo que no se
//! puede separar con seguridad, se la convierte en una imagen, con su texto aparte.

use super::contents::{Body, Word, failed, invisible_font, stream};
use super::rewrite::CANCELLED;
use super::text::{PageText, contains, glyph_rect};
use super::update::{
    Instruction, Update, array_items, dict_entries, instructions, remove_entry, string_bytes,
};
use super::{Document, annotations::rect_from};
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageData, ImageDrawProps,
    InterpreterCache, InterpreterSettings, Paint, RenderContent, SoftMask, interpret,
};
use hayro::hayro_syntax::content::TypedIter;
use hayro::hayro_syntax::object::{Dict, MaybeRef, Name, Object, ObjectIdentifier};
use hayro::kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use image::codecs::jpeg::JpegEncoder;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

/// Zonas para censurar de cada página, en espacio de página.
pub type Zones = BTreeMap<usize, Vec<[f32; 4]>>;

/// Puntos por pulgada de las páginas que se convierten en imagen.
const FLAT_DPI: f32 = 220.0;
const CHECK_DPI: f32 = 72.0;

pub struct Redacted {
    pub bytes: Arc<Vec<u8>>,
    /// Páginas que hubo que convertir en imagen.
    pub flattened: Vec<usize>,
}

/// La página tiene algo que no se puede separar.
struct Inseparable;

/// Parte común de dos rectángulos; `None` si no se tocan.
fn overlap(a: [f32; 4], b: [f32; 4]) -> Option<[f32; 4]> {
    let r = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ];
    (r[0] < r[2] && r[1] < r[3]).then_some(r)
}

/// Si una letra está en la zona. Rozarla no alcanza: los renglones vecinos suelen hacerlo.
fn hides(zones: &[[f32; 4]], rect: [f32; 4]) -> bool {
    const PART: f32 = 0.25;
    let [x0, y0, x1, y1] = rect;
    zones.iter().any(|&zone| {
        contains(zone, (x0 + x1) / 2.0, (y0 + y1) / 2.0)
            || overlap(zone, rect)
                .is_some_and(|r| r[2] - r[0] > (x1 - x0) * PART && r[3] - r[1] > (y1 - y0) * PART)
    })
}

fn touches(zones: &[[f32; 4]], rect: [f32; 4]) -> bool {
    zones.iter().any(|&zone| overlap(zone, rect).is_some())
}

/// Si queda completamente tapado por una de las zonas.
fn covered(zones: &[[f32; 4]], [x0, y0, x1, y1]: [f32; 4]) -> bool {
    const SLACK: f32 = 0.5;
    zones.iter().any(|z| {
        x0 >= z[0] - SLACK && y0 >= z[1] - SLACK && x1 <= z[2] + SLACK && y1 <= z[3] + SLACK
    })
}

// --- Qué dibuja cada instrucción ---------------------------------------------------------

/// Altura a la que se dibujan las marcas que separan una instrucción de la siguiente.
const MARK: f64 = -77_777.0;

/// Algo que dibujó una instrucción.
enum Event {
    Letters(Vec<Letter>),
    Path {
        path: BezPath,
        /// Es un relleno común, sin tramas ni máscaras.
        plain: bool,
    },
    Image {
        /// Del cuadrado unidad a la página.
        place: Affine,
        /// Ancho, alto y colores, si se la puede volver a escribir.
        pixels: Option<(u32, u32, Vec<u8>)>,
    },
}

#[derive(Clone, Copy)]
struct Letter {
    rect: [f32; 4],
    /// Lo que ocupa el dibujo, que puede salirse de su lugar.
    ink: [f32; 4],
    code: u32,
    /// Ancho en milésimas de em; `None` si no se lo sabe.
    width: Option<f32>,
}

/// Anota lo que se dibuja, separado por instrucción.
#[derive(Default)]
struct Recorder {
    current: Vec<Event>,
    done: BTreeMap<usize, Vec<Event>>,
}

impl<'a> Device<'a> for Recorder {
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        let letters = run.glyphs().iter().map(|glyph| {
            let width = match &**glyph {
                Glyph::Outline(g) => g.advance_width(),
                Glyph::Type3(g) => g.advance_width(),
            };
            let t = props.transform * glyph.transform();
            let start = t * Point::ZERO;
            let end = t * Point::new(width.unwrap_or(500.0).into(), 0.0);
            let rect = glyph_rect(start, end, t * Point::new(0.0, 1000.0) - start);
            let ink = match &**glyph {
                Glyph::Outline(g) => rect_of((t * g.outline()).bounding_box()),
                Glyph::Type3(_) => rect,
            };
            Letter {
                rect,
                ink,
                code: glyph.char_code(),
                width,
            }
        });
        self.current.push(Event::Letters(letters.collect()));
    }

    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, _: &DrawMode) {
        if let Some(PathEl::MoveTo(p)) = path.elements().first()
            && (p.y - MARK).abs() < 2.0
        {
            let events = std::mem::take(&mut self.current);
            self.done.insert(p.x.round() as usize, events);
            return;
        }
        self.current.push(Event::Path {
            path: props.transform * path.clone(),
            plain: props.soft_mask.is_none() && !matches!(props.paint, Paint::Pattern(_)),
        });
    }

    fn push_clip_path(&mut self, _: &ClipPath) {}

    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        let mut pixels = None;
        if let Image::Raster(image) = &image {
            image.with_rgba(
                |colors, alpha| {
                    if alpha.is_none() {
                        pixels = Some(match colors {
                            ImageData::Rgb(d) => (d.width, d.height, d.data),
                            ImageData::Luma(d) => {
                                let rgb = d.data.iter().flat_map(|&v| [v; 3]).collect();
                                (d.width, d.height, rgb)
                            }
                        });
                    }
                },
                None,
            );
        }
        self.current.push(Event::Image {
            place: props.transform,
            pixels,
        });
    }

    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

const TEXT: [&[u8]; 4] = [b"Tj", b"TJ", b"'", b"\""];
const PATHS: [&[u8]; 10] = [
    b"S", b"s", b"f", b"F", b"f*", b"B", b"B*", b"b", b"b*", b"n",
];
const BUILDING: [&[u8]; 7] = [b"m", b"l", b"c", b"v", b"y", b"h", b"re"];

fn draws(name: &[u8]) -> bool {
    TEXT.contains(&name) || (PATHS.contains(&name) && name != b"n") || {
        name == b"Do" || name == b"sh" || name.starts_with(b"BI")
    }
}

/// Lo que dibuja cada instrucción, según el motor.
fn record(doc: &Document, page: usize, data: &[u8], list: &[Instruction]) -> Recorder {
    // Después de cada una se agrega un cuadradito fuera de la página, para reconocerla.
    let mut marked = Vec::with_capacity(data.len() * 2);
    for (i, instruction) in list.iter().enumerate() {
        marked.extend_from_slice(&data[instruction.range()]);
        marked.push(b'\n');
        if draws(&data[instruction.operator.clone()]) {
            marked.extend_from_slice(format!("{i} {MARK} 1 1 re f\n").as_bytes());
        }
    }
    let page = &doc.pdf.pages()[page];
    let cache = InterpreterCache::new();
    let mut context = Context::new(
        page.initial_transform(true).to_kurbo(),
        Rect::new(0.0, 0.0, 1.0, 1.0),
        &cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut recorder = Recorder::default();
    interpret(
        TypedIter::new(&marked),
        page.resources(),
        &mut context,
        &mut recorder,
    );
    recorder
}

// --- Contenido nuevo ---------------------------------------------------------------------

/// Parte del estado del texto que hace falta para calcular cuánto avanza cada letra.
#[derive(Clone, Copy)]
struct TextState {
    spacing: f64,
    word_spacing: f64,
    size: f64,
    mode: i64,
}

/// Instrucciones de una página sin lo que había en las zonas.
struct Edited {
    data: Vec<u8>,
    /// Imágenes que reemplazan a otras: nombre nuevo, ancho, alto y colores.
    images: Vec<(String, u32, u32, Vec<u8>)>,
    /// Lugar de las letras que se quitaron, que puede sobresalir de la zona.
    letters: Vec<[f32; 4]>,
}

fn number(data: &[u8]) -> Option<f64> {
    std::str::from_utf8(data).ok()?.parse().ok()
}

fn edit(doc: &Document, page: usize, zones: &[[f32; 4]]) -> Result<Edited, Inseparable> {
    let data = doc.pdf.pages()[page].page_stream().unwrap_or_default();
    let list = instructions(data).ok_or(Inseparable)?;
    let mut recorder = record(doc, page, data, &list);
    let resources = doc.pdf.pages()[page].resources();

    let mut out = Edited {
        data: Vec::with_capacity(data.len()),
        images: Vec::new(),
        letters: Vec::new(),
    };
    let mut state = TextState {
        spacing: 0.0,
        word_spacing: 0.0,
        size: 1.0,
        mode: 0,
    };
    let mut stack = Vec::new();
    // Dónde empieza la figura que se está armando, y si además recorta.
    let mut path_start = None;
    let mut clips = false;
    for (i, instruction) in list.iter().enumerate() {
        let name = &data[instruction.operator.clone()];
        let operand = |n: usize| instruction.operands.get(n).map(|r| &data[r.clone()]);
        let value = |n: usize| operand(n).and_then(number);
        match name {
            b"q" => stack.push(state),
            b"Q" => state = stack.pop().unwrap_or(state),
            b"Tc" => state.spacing = value(0).unwrap_or(0.0),
            b"Tw" => state.word_spacing = value(0).unwrap_or(0.0),
            b"Tf" => state.size = value(1).unwrap_or(1.0),
            b"Tr" => state.mode = value(0).unwrap_or(0.0) as i64,
            b"\"" => {
                state.word_spacing = value(0).unwrap_or(0.0);
                state.spacing = value(1).unwrap_or(0.0);
            }
            _ if BUILDING.contains(&name) => {
                path_start.get_or_insert(out.data.len());
            }
            b"W" | b"W*" => clips = true,
            _ => {}
        }

        // Los textos alternativos dicen lo mismo que se está quitando.
        if name == b"BDC" && operand(0) != Some(b"/OC") {
            out.data.extend_from_slice(operand(0).unwrap_or(b"/Span"));
            out.data.extend_from_slice(b" BMC\n");
            continue;
        }
        if name == b"DP" {
            continue;
        }

        let raw = &data[instruction.range()];
        let mut replacement = None;
        if draws(name) {
            // Si no se dibujó, es de una capa oculta: no hay forma de saber dónde está.
            let events = recorder.done.remove(&i).ok_or(Inseparable)?;
            if TEXT.contains(&name) {
                replacement = without_letters(data, instruction, name, &events, zones, state)?;
                if let Some((_, gone)) = &replacement {
                    out.letters.extend(gone);
                }
                if replacement.is_some() && state.mode >= 4 {
                    return Err(Inseparable);
                }
            } else if name == b"Do" && is_image(resources, operand(0)) {
                replacement = without_pixels(&events, zones, &mut out)?;
            } else if name == b"Do" || name.starts_with(b"BI") {
                let all: Vec<[f32; 4]> = events.iter().flat_map(places).collect();
                if all.iter().any(|&r| touches(zones, r)) {
                    if !all.iter().all(|&r| covered(zones, r)) {
                        return Err(Inseparable);
                    }
                    replacement = Some((Vec::new(), Vec::new()));
                }
            } else if PATHS.contains(&name) && !keeps_path(&events, zones)? {
                if clips {
                    return Err(Inseparable);
                }
                out.data.truncate(path_start.unwrap_or(out.data.len()));
                replacement = Some((Vec::new(), Vec::new()));
            }
        }
        if PATHS.contains(&name) {
            path_start = None;
            clips = false;
        }
        match &replacement {
            Some((new, _)) => out.data.extend_from_slice(new),
            None => out.data.extend_from_slice(raw),
        }
        out.data.push(b'\n');
    }
    Ok(out)
}

fn is_image(resources: &hayro::hayro_syntax::page::Resources<'_>, operand: Option<&[u8]>) -> bool {
    let Some(name) = operand.and_then(|o| o.strip_prefix(b"/")) else {
        return false;
    };
    let Some(name) = Name::new(name) else {
        return false;
    };
    let subtype = resources
        .get_x_object(&name)
        .and_then(|x| x.dict().get::<Name<'_>>("Subtype"));
    subtype.is_some_and(|s| s.as_str() == "Image")
}

fn rect_of(r: Rect) -> [f32; 4] {
    [r.x0, r.y0, r.x1, r.y1].map(|v| v as f32)
}

/// Lugares que ocupa lo que se dibujó.
fn places(event: &Event) -> Vec<[f32; 4]> {
    match event {
        Event::Letters(letters) => letters.iter().map(|l| l.rect).collect(),
        Event::Path { path, .. } => vec![rect_of(path.bounding_box())],
        Event::Image { place, .. } => {
            vec![rect_of(
                place.transform_rect_bbox(Rect::new(0.0, 0.0, 1.0, 1.0)),
            )]
        }
    }
}

/// Si una figura se puede dejar: no llega a la zona, o es algo simple que solo la atraviesa,
/// como el borde de una tabla o un fondo de color. `false` si hay que quitarla entera.
fn keeps_path(events: &[Event], zones: &[[f32; 4]]) -> Result<bool, Inseparable> {
    /// Con más tramos ya puede ser una letra o un dibujo.
    const SIMPLE: usize = 6;
    for event in events {
        let Event::Path { path, plain } = event else {
            return Err(Inseparable);
        };
        let whole = rect_of(path.bounding_box().inflate(0.05, 0.05));
        if !touches(zones, whole) {
            continue;
        }
        if covered(zones, whole) {
            return Ok(false);
        }
        if !plain {
            return Err(Inseparable);
        }
        let mut part = BezPath::new();
        let mut parts = Vec::new();
        for element in path.elements() {
            if matches!(element, PathEl::MoveTo(_)) && !part.elements().is_empty() {
                parts.push(std::mem::take(&mut part));
            }
            part.push(*element);
        }
        parts.push(part);
        for part in parts {
            let place = rect_of(part.bounding_box().inflate(0.05, 0.05));
            let complex = part.elements().len() > SIMPLE + 1;
            if touches(zones, place) && (complex || covered(zones, place)) {
                return Err(Inseparable);
            }
        }
    }
    Ok(true)
}

type Replacement = Option<(Vec<u8>, Vec<[f32; 4]>)>;

/// La misma instrucción de texto sin las letras de la zona: en su lugar queda un espacio del
/// mismo ancho.
fn without_letters(
    data: &[u8],
    instruction: &Instruction,
    name: &[u8],
    events: &[Event],
    zones: &[[f32; 4]],
    state: TextState,
) -> Result<Replacement, Inseparable> {
    let letters = events.iter().find_map(|e| match e {
        Event::Letters(letters) => Some(letters),
        _ => None,
    });
    let Some(letters) = letters else {
        return Ok(None); // un texto vacío
    };
    if !letters.iter().any(|l| hides(zones, l.rect)) {
        return Ok(None);
    }
    let last = instruction.operands.last().ok_or(Inseparable)?;
    let raw = &data[last.clone()];
    let items: Vec<&[u8]> = match raw.strip_prefix(b"[").and_then(|r| r.strip_suffix(b"]")) {
        Some(inside) => {
            let ranges = array_items(inside).ok_or(Inseparable)?;
            ranges.into_iter().map(|r| &inside[r]).collect()
        }
        None => vec![raw],
    };
    let is_text = |item: &[u8]| matches!(item.first(), Some(b'(' | b'<'));
    let total: usize = (items.iter().filter(|i| is_text(i)))
        .map(|i| string_bytes(i).len())
        .sum();
    // Cada letra ocupa siempre un byte, o siempre dos.
    let size = if total == letters.len() {
        1
    } else if total == letters.len() * 2 {
        2
    } else {
        return Err(Inseparable);
    };

    let mut out = Vec::new();
    if name == b"\"" {
        for operand in instruction.operands.iter().take(2).zip(["Tw", "Tc"]) {
            out.extend_from_slice(&data[operand.0.clone()]);
            out.extend_from_slice(format!(" {} ", operand.1).as_bytes());
        }
    }
    if name == b"'" || name == b"\"" {
        out.extend_from_slice(b"T* ");
    }
    out.push(b'[');
    let mut gone = Vec::new();
    // Lo que hay que correr el texto por lo que se quitó, en milésimas de em. Se escribe todo
    // junto, para que no se pueda deducir el ancho de cada letra.
    let mut shift = 0.0;
    let mut hidden = false;
    let mut kept: Vec<u8> = Vec::new();
    let mut next = letters.iter();
    let flush_text = |out: &mut Vec<u8>, kept: &mut Vec<u8>| {
        if !kept.is_empty() {
            let hex: String = kept.iter().map(|b| format!("{b:02X}")).collect();
            out.extend_from_slice(format!("<{hex}>").as_bytes());
            kept.clear();
        }
    };
    for item in items {
        if !is_text(item) {
            let value = number(item).ok_or(Inseparable)?;
            flush_text(&mut out, &mut kept);
            shift += value;
            continue;
        }
        for code in string_bytes(item).chunks(size) {
            let letter = next.next().ok_or(Inseparable)?;
            let value = code.iter().fold(0, |v, &b| v << 8 | u32::from(b));
            if value != letter.code {
                return Err(Inseparable);
            }
            if hides(zones, letter.rect) {
                flush_text(&mut out, &mut kept);
                let mut extra = state.spacing;
                if size == 1 && value == 32 {
                    extra += state.word_spacing;
                }
                if state.size == 0.0 {
                    return Err(Inseparable);
                }
                let width = f64::from(letter.width.ok_or(Inseparable)?);
                shift -= width + extra * 1000.0 / state.size;
                gone.extend([letter.rect, letter.ink]);
                hidden = true;
            } else {
                if shift != 0.0 || hidden {
                    out.extend_from_slice(format!("{shift:.1}").as_bytes());
                    (shift, hidden) = (0.0, false);
                }
                kept.extend_from_slice(code);
            }
        }
    }
    flush_text(&mut out, &mut kept);
    if shift != 0.0 {
        out.extend_from_slice(format!("{shift:.1}").as_bytes());
    }
    out.extend_from_slice(b"] TJ");
    Ok(Some((out, gone)))
}

/// Dibuja otra imagen, con la zona en negro, en lugar de la que había.
fn without_pixels(
    events: &[Event],
    zones: &[[f32; 4]],
    out: &mut Edited,
) -> Result<Replacement, Inseparable> {
    let [Event::Image { place, pixels }] = events else {
        // Una imagen que no se pudo leer no se ve, pero podría verse en otro programa.
        return Err(Inseparable);
    };
    let whole = rect_of(place.transform_rect_bbox(Rect::new(0.0, 0.0, 1.0, 1.0)));
    if !touches(zones, whole) {
        return Ok(None);
    }
    if covered(zones, whole) {
        return Ok(Some((Vec::new(), Vec::new())));
    }
    let (width, height, rgb) = pixels.as_ref().ok_or(Inseparable)?;
    if place.determinant().abs() < 1e-9 {
        return Err(Inseparable);
    }
    let mut rgb = rgb.clone();
    // Un píxel más de cada lado: los del borde también muestran parte de lo tapado.
    let from_page = Affine::scale_non_uniform(f64::from(*width), f64::from(*height))
        * Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 1.0])
        * place.inverse();
    let to_page = from_page.inverse();
    for zone in zones {
        let [x0, y0, x1, y1] = zone.map(f64::from);
        let r = from_page.transform_rect_bbox(Rect::new(x0, y0, x1, y1));
        let r = r.inflate(1.0, 1.0);
        let columns = r.x0.max(0.0) as usize..(r.x1.ceil().max(0.0) as usize).min(*width as usize);
        let rows = r.y0.max(0.0) as usize..(r.y1.ceil().max(0.0) as usize).min(*height as usize);
        // Con la imagen inclinada, no todo ese rectángulo está en la zona.
        let step = to_page.transform_rect_bbox(Rect::new(0.0, 0.0, 1.0, 1.0));
        let near = Rect::new(x0, y0, x1, y1).inflate(step.width(), step.height());
        for y in rows {
            for x in columns.clone() {
                if near.contains(to_page * Point::new(x as f64 + 0.5, y as f64 + 0.5)) {
                    let i = (y * *width as usize + x) * 3;
                    rgb[i..i + 3].fill(0);
                }
            }
        }
    }
    let name = format!("AdamCensura{}", out.images.len());
    let drawing = format!("/{name} Do").into_bytes();
    out.images.push((name, *width, *height, rgb));
    Ok(Some((drawing, Vec::new())))
}

// --- El documento ------------------------------------------------------------------------

/// Agrega una imagen, de la forma en que ocupe menos sin que se note.
fn add_image(update: &mut Update<'_>, width: u32, height: u32, rgb: &[u8]) -> Result<u32, String> {
    let head = format!("/Type/XObject/Subtype/Image/Width {width}/Height {height}");
    let gray = rgb.chunks_exact(3).all(|p| p[0] == p[1] && p[1] == p[2]);
    let binary = gray && rgb.iter().all(|&v| v == 0 || v == 255);
    if binary {
        let rows = rgb.chunks_exact(width as usize * 3);
        let bits = |bits: &[u8]| {
            let set = bits.chunks(3).enumerate().filter(|(_, p)| p[0] != 0);
            set.fold(0_u8, |byte, (i, _)| byte | 0x80 >> i)
        };
        let data: Vec<u8> = rows.flat_map(|row| row.chunks(24).map(bits)).collect();
        let extra = format!("{head}/ColorSpace/DeviceGray/BitsPerComponent 1");
        return stream(update, &extra, &data);
    }
    let mut data = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut data, 90);
    let (space, result) = if gray {
        let pixels: Vec<u8> = rgb.chunks_exact(3).map(|p| p[0]).collect();
        let image = image::GrayImage::from_raw(width, height, pixels).ok_or_else(failed)?;
        ("DeviceGray", image.write_with_encoder(encoder))
    } else {
        let image = image::RgbImage::from_raw(width, height, rgb.to_vec()).ok_or_else(failed)?;
        ("DeviceRGB", image.write_with_encoder(encoder))
    };
    result.map_err(|e| e.to_string())?;
    let head = format!(
        "<<{head}/ColorSpace/{space}/BitsPerComponent 8/Filter/DCTDecode/Length {}>>\nstream\n",
        data.len()
    );
    Ok(update.add([head.as_bytes(), &data, b"\nendstream"].concat()))
}

/// Página dibujada sin las anotaciones: ancho, alto y colores.
pub fn picture(doc: &Document, page: usize, dpi: f32) -> (usize, usize, Vec<u8>) {
    let (w, h) = doc.sizes[page];
    let scale = (dpi / 72.0).min(8_000.0 / w.max(h));
    let settings = InterpreterSettings {
        render_content: RenderContent::PAGE,
        ..InterpreterSettings::default()
    };
    let pixmap = hayro::render(
        &doc.pdf.pages()[page],
        &RenderCache::new(),
        &settings,
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    let rgb = pixmap.data_as_u8_slice().chunks_exact(4);
    let rgb = rgb.flat_map(|p| [p[0], p[1], p[2]]).collect();
    (pixmap.width().into(), pixmap.height().into(), rgb)
}

/// Si dos dibujos del mismo tamaño son distintos en un punto. Una letra puede quedar corrida
/// menos de un píxel, por el redondeo: cada punto tiene que parecerse a alguno de los que lo
/// rodean en el otro.
pub(in crate::model) fn differs(
    a: &[u8],
    b: &[u8],
    width: usize,
    height: usize,
    x: usize,
    y: usize,
) -> bool {
    const TOLERANCE: u8 = 48;
    let one_way = |a: &[u8], b: &[u8]| {
        (0..3).any(|c| {
            let value = a[(y * width + x) * 3 + c];
            let mut range = (255, 0);
            for y in y.saturating_sub(1)..(y + 2).min(height) {
                for x in x.saturating_sub(1)..(x + 2).min(width) {
                    let near = b[(y * width + x) * 3 + c];
                    range = (near.min(range.0), near.max(range.1));
                }
            }
            value < range.0.saturating_sub(TOLERANCE) || value > range.1.saturating_add(TOLERANCE)
        })
    };
    let i = (y * width + x) * 3;
    a[i..i + 3] != b[i..i + 3] && (one_way(a, b) || one_way(b, a))
}

/// Pinta de negro las zonas de un dibujo de la página.
fn blacken(doc: &Document, page: usize, zones: &[[f32; 4]], image: &mut (usize, usize, Vec<u8>)) {
    let (width, height, rgb) = image;
    let scale = *width as f32 / doc.sizes[page].0;
    for zone in zones {
        let [x0, y0, x1, y1] = zone.map(|v| (v * scale).max(0.0));
        for y in y0 as usize..(y1.ceil() as usize).min(*height) {
            let row = y * *width;
            let columns = (x0 as usize).min(*width)..(x1.ceil() as usize).min(*width);
            rgb[(row + columns.start) * 3..(row + columns.end) * 3].fill(0);
        }
    }
}

/// Las palabras de una página que no están en las zonas.
fn words_outside(text: &PageText, zones: &[[f32; 4]]) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    let mut current: Option<(String, [f32; 4])> = None;
    let mut finish = |current: &mut Option<(String, [f32; 4])>, ends_line: bool| {
        if let Some((text, [x0, y0, x1, y1])) = current.take() {
            let size = (y1 - y0) / 1.02;
            out.push(Word {
                text,
                start: [x0, y1 - size * 0.22],
                along: [1.0, 0.0],
                width: (x1 - x0).max(0.5),
                height: size,
                ends_line,
            });
        } else if ends_line && let Some(last) = out.last_mut() {
            last.ends_line = true;
        }
    };
    for ch in &text.chars {
        if ch.c == '\n' {
            finish(&mut current, true);
        } else if ch.c.is_whitespace() || (!ch.is_synthetic() && hides(zones, ch.rect)) {
            finish(&mut current, false);
        } else if let Some((text, r)) = &mut current {
            text.push(ch.c);
            let c = ch.rect;
            *r = [
                r[0].min(c[0]),
                r[1].min(c[1]),
                r[2].max(c[2]),
                r[3].max(c[3]),
            ];
        } else {
            current = Some((ch.c.to_string(), ch.rect));
        }
    }
    finish(&mut current, true);
    out
}

impl Document {
    /// Quita todo lo que hay en esas zonas. Los datos viejos siguen en estos bytes, sin usar,
    /// para poder deshacer: los saca [`Document::rewritten`] con `clean` al guardar.
    pub fn redacted(
        &self,
        zones: &Zones,
        progress: &dyn Fn(usize, usize) -> bool,
    ) -> Result<Redacted, String> {
        self.require_open()?;
        let total = zones.len() * 2;
        let mut edits = BTreeMap::new();
        for (i, (&page, rects)) in zones.iter().enumerate() {
            if !progress(i, total) {
                return Err(CANCELLED.into());
            }
            if let Ok(edited) = edit(self, page, rects) {
                edits.insert(page, edited);
            }
        }
        if !edits.is_empty() {
            let bytes = self.write_redacted(zones, &edits)?;
            let doc = self.reopen(bytes).map_err(|_| failed())?;
            let mut i = zones.len();
            let mut cancelled = false;
            edits.retain(|&page, edited| {
                cancelled |= !progress(i, total);
                i += 1;
                !cancelled && self.is_right(&doc, page, &zones[&page], &edited.letters)
            });
            if cancelled {
                return Err(CANCELLED.into());
            }
        }
        let flattened = zones.keys().copied().filter(|p| !edits.contains_key(p));
        Ok(Redacted {
            flattened: flattened.collect(),
            bytes: self.write_redacted(zones, &edits)?,
        })
    }

    /// Comprueba una página: que no quede texto en las zonas y que afuera se vea igual.
    fn is_right(&self, new: &Self, page: usize, zones: &[[f32; 4]], letters: &[[f32; 4]]) -> bool {
        let left = PageText::extract(new, page);
        let mut visible = left.chars.iter().filter(|c| !c.is_synthetic());
        if visible.any(|c| !c.c.is_whitespace() && hides(zones, c.rect)) {
            return false;
        }
        let ((w, h, before), (w2, h2, after)) = (
            picture(self, page, CHECK_DPI),
            picture(new, page, CHECK_DPI),
        );
        if (w, h) != (w2, h2) {
            return false;
        }
        let scale = w as f32 / self.sizes[page].0;
        let mut ignored = vec![false; w * h];
        for r in zones.iter().chain(letters) {
            // Las letras pueden salirse un poco de su lugar.
            let margin = 2.0 + (r[3] - r[1]) * 0.15;
            let from = |v: f32| (v * scale - margin).max(0.0) as usize;
            let to = |v: f32, max: usize| ((v * scale + margin).max(0.0) as usize).min(max);
            for y in from(r[1])..to(r[3], h) {
                ignored[y * w + from(r[0]).min(w)..y * w + to(r[2], w)].fill(true);
            }
        }
        let changed = (0..w * h).filter(|&i| {
            let (x, y) = (i % w, i / w);
            !ignored[i] && differs(&before, &after, w, h, x, y)
        });
        changed.count() <= 4
    }

    fn write_redacted(
        &self,
        zones: &Zones,
        edits: &BTreeMap<usize, Edited>,
    ) -> Result<Arc<Vec<u8>>, String> {
        let mut update = Update::new(self)?;
        let mut font = None;
        // Imágenes y dibujos que se dejaron de usar en estas páginas.
        let mut gone = HashSet::new();
        for (&page, rects) in zones {
            let mut body = self.body(page)?;
            let to_pdf = self.pdf.pages()[page].initial_transform(true);
            let to_pdf = to_pdf.to_kurbo().inverse();
            let before = objects_in(self, &body);
            let mut data;
            if let Some(edited) = edits.get(&page) {
                data = [b"q\n", &edited.data[..], b"\nQ\n"].concat();
                for (name, width, height, rgb) in &edited.images {
                    let id = add_image(&mut update, *width, *height, rgb)?;
                    body.add_resource(&update, "XObject", name, id)?;
                }
            } else {
                let mut image = picture(self, page, FLAT_DPI);
                blacken(self, page, rects, &mut image);
                let id = add_image(&mut update, image.0 as u32, image.1 as u32, &image.2)?;
                let font = match font {
                    Some(font) => font,
                    None => *font.insert(invisible_font(&mut update)?),
                };
                let (w, h) = self.sizes[page];
                let place =
                    to_pdf * Affine::new([w.into(), 0.0, 0.0, -f64::from(h), 0.0, h.into()]);
                let m: Vec<String> = (place.as_coeffs().iter())
                    .map(|v| format!("{v:.4}"))
                    .collect();
                body.resources =
                    format!("<</XObject<</AdamPagina {id} 0 R>>/Font<</AdamTexto {font} 0 R>>>>")
                        .into_bytes();
                data = format!("q {} cm /AdamPagina Do Q\n", m.join(" ")).into_bytes();
                let words = words_outside(&PageText::extract(self, page), rects);
                data.extend_from_slice(self.invisible_text(page, &words).as_bytes());
            }
            data.extend_from_slice(b"q 0 g\n");
            for zone in rects {
                let r = rect_from(*zone, to_pdf);
                let _ = writeln!(
                    TextOut(&mut data),
                    "{:.2} {:.2} {:.2} {:.2} re f",
                    r.x0,
                    r.y0,
                    r.width(),
                    r.height()
                );
            }
            data.extend_from_slice(b"Q\n");
            drop_unused(self, &mut body, &data)?;
            let after = objects_in(self, &body);
            gone.extend(before.difference(&after));
            let id = stream(&mut update, "", &data)?;
            body.contents = format!("{id} 0 R").into_bytes();
            body.annots = self.annotations_outside(&update, page, rects)?;
            body.write(&mut update)?;
        }
        // En algunos archivos todas las páginas comparten la lista de imágenes: si otra
        // página también las nombra sin usarlas, seguirían en el archivo.
        if !gone.is_empty() {
            for page in (0..self.page_count()).filter(|p| !zones.contains_key(p)) {
                let mut body = self.body(page)?;
                if objects_in(self, &body).is_disjoint(&gone) {
                    continue;
                }
                let old = body.resources.clone();
                let data = self.pdf.pages()[page].page_stream().unwrap_or_default();
                drop_unused(self, &mut body, data)?;
                if body.resources != old {
                    body.write(&mut update)?;
                }
            }
        }
        Ok(Arc::new(update.write()))
    }

    /// Lista de anotaciones sin las que están en las zonas (enlaces, campos, notas…).
    fn annotations_outside(
        &self,
        update: &Update<'_>,
        page: usize,
        zones: &[[f32; 4]],
    ) -> Result<Option<Vec<u8>>, String> {
        let page = &self.pdf.pages()[page];
        let raw = page.raw();
        let Some(list) = raw.get::<hayro::hayro_syntax::object::Array<'_>>("Annots") else {
            return Ok(None);
        };
        let to_page = page.initial_transform(true).to_kurbo();
        let mut gone = Vec::new();
        for item in list.raw_iter() {
            let MaybeRef::Ref(reference) = item else {
                // No se la puede quitar por su número.
                continue;
            };
            let id = ObjectIdentifier::from(reference);
            let Some(dict) = self.pdf.xref().get::<Dict<'_>>(id) else {
                continue;
            };
            let rect: Vec<f64> = dict
                .get::<hayro::hayro_syntax::object::Array<'_>>("Rect")
                .into_iter()
                .flat_map(|a| a.iter::<Object<'_>>().collect::<Vec<_>>())
                .filter_map(Object::into_f32)
                .map(f64::from)
                .collect();
            let [x0, y0, x1, y1] = rect[..] else { continue };
            let place = to_page.transform_rect_bbox(Rect::new(x0, y0, x1, y1).abs());
            // Una parte alcanza: el resto suele decir lo mismo.
            let is_there = zones.iter().any(|&z| {
                overlap(z, rect_of(place)).is_some_and(|r| r[2] - r[0] > 1.0 && r[3] - r[1] > 1.0)
            });
            if is_there {
                gone.push(id);
                gone.extend(dict.get_ref("Popup").map(ObjectIdentifier::from));
            }
        }
        Ok(Some(update.annotations(raw, &gone, &[], &[])?))
    }
}

/// Para escribir texto en una lista de bytes.
struct TextOut<'a>(&'a mut Vec<u8>);

impl Write for TextOut<'_> {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0.extend_from_slice(text.as_bytes());
        Ok(())
    }
}

/// Nombres de una lista, con el valor de cada uno sin interpretar.
type NamedValues = Vec<(String, Vec<u8>)>;

/// Imágenes y dibujos que nombra la lista de recursos: nombre y objeto.
fn x_objects(doc: &Document, body: &Body) -> Option<(Vec<u8>, NamedValues)> {
    let entries = dict_entries(&body.resources)?;
    let (_, range) = entries.into_iter().find(|(k, _)| k == "XObject")?;
    let raw = &body.resources[range];
    let dict = if raw.starts_with(b"<<") {
        raw.to_vec()
    } else {
        let id = super::contents::reference(raw)?;
        doc.pdf.xref().get::<Dict<'_>>(id)?.data().to_vec()
    };
    let list = dict_entries(&dict)?;
    let list = list.into_iter().map(|(k, r)| (k, dict[r].to_vec()));
    let list = list.collect();
    Some((dict, list))
}

fn objects_in(doc: &Document, body: &Body) -> HashSet<ObjectIdentifier> {
    let (_, list) = x_objects(doc, body).unwrap_or_default();
    list.iter()
        .filter_map(|(_, raw)| super::contents::reference(raw))
        .collect()
}

/// Saca de los recursos las imágenes que el contenido ya no dibuja.
fn drop_unused(doc: &Document, body: &mut Body, data: &[u8]) -> Result<(), String> {
    let Some((mut dict, list)) = x_objects(doc, body) else {
        return Ok(());
    };
    let Some(instructions) = instructions(data) else {
        return Ok(());
    };
    let used: HashSet<&[u8]> = instructions
        .iter()
        .filter(|i| &data[i.operator.clone()] == b"Do")
        .filter_map(|i| data[i.operands.last()?.clone()].strip_prefix(b"/"))
        .collect();
    for (name, _) in list {
        if !used.contains(name.as_bytes()) {
            dict = remove_entry(&dict, &name).ok_or_else(failed)?;
        }
    }
    body.resources =
        super::update::replace_entry(&body.resources, "XObject", &dict).ok_or_else(failed)?;
    Ok(())
}
