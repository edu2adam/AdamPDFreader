//! Dibujo de páginas en hilos de fondo.
//!
//! En cada cuadro la interfaz publica la lista completa de lo que necesita
//! ([`RenderPool::set_wanted`]); lo que dejó de hacer falta se descarta sin dibujarse.

use super::Document;
use super::annotations::Annotation;
use super::drawing::{Shape, shapes};
use eframe::egui;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_interpret::util::TransformExt;
use hayro::kurbo::{Affine, BezPath, Cap, Join, Rect, Stroke};
use hayro::vello_cpu::color::AlphaColor;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
use hayro::{RenderCache, RenderSettings, render_into};
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

/// Cada tantos dibujos se descarta la caché de letras de hayro, que solo sabe crecer.
const RENDERS_PER_CACHE: usize = 150;
/// Hay PDF con formularios muy anidados; la pila por defecto (2 MB) puede quedar corta.
const STACK_SIZE: usize = 16 * 1024 * 1024;

/// Abre un hilo en el que se pueden dibujar páginas.
pub fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .name(name.to_owned())
        .stack_size(STACK_SIZE)
        .spawn(work)
        .expect("no se pudo crear el hilo de dibujo");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum JobKind {
    /// Página completa.
    Page,
    /// Miniatura para el panel lateral.
    Thumbnail,
    /// Página ajustada a la pantalla completa.
    Presentation,
    /// Solo una zona, para ver nítido con mucho zoom sin dibujar toda la página.
    Region { x: u32, y: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Job {
    pub kind: JobKind,
    pub page: usize,
    /// Tamaño del resultado, en píxeles.
    pub width: u16,
    pub height: u16,
    /// Píxeles por punto PDF (bits de un `f32`, para poder comparar y usar como clave).
    scale_bits: u32,
    /// Giros de 90° en sentido horario pedidos por el usuario (0–3).
    pub rotation: u8,
    pub invert: bool,
    /// Versión de las anotaciones de la página; al cambiar, hay que volver a dibujar.
    pub revision: u32,
}

/// Anotaciones por página que hay que pintar encima de lo que trae el PDF.
pub type Overlays = Arc<Mutex<HashMap<usize, Vec<Annotation>>>>;

impl Job {
    pub fn new(
        kind: JobKind,
        page: usize,
        (width, height): (u16, u16),
        scale: f32,
        rotation: u8,
        invert: bool,
    ) -> Self {
        Self {
            kind,
            page,
            width: width.max(1),
            height: height.max(1),
            scale_bits: scale.to_bits(),
            rotation,
            invert,
            revision: 0,
        }
    }

    pub fn scale(&self) -> f32 {
        f32::from_bits(self.scale_bits)
    }
}

pub struct Rendered {
    pub job: Job,
    /// `None` si el motor no pudo con esta página.
    pub image: Option<egui::ColorImage>,
}

#[derive(Default)]
struct State {
    wanted: Vec<Job>,
    in_flight: HashSet<Job>,
    quit: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Espera el próximo trabajo; `None` significa terminar.
    fn next(&self) -> Option<Job> {
        let mut state = self.lock();
        loop {
            if state.quit {
                return None;
            }
            if !state.wanted.is_empty() {
                let job = state.wanted.remove(0);
                state.in_flight.insert(job);
                return Some(job);
            }
            state = self
                .wake
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

pub struct RenderPool {
    shared: Arc<Shared>,
    results: Receiver<Rendered>,
}

impl RenderPool {
    pub fn new(doc: &Arc<Document>, overlays: &Overlays, ctx: &egui::Context) -> Self {
        let shared = Arc::new(Shared::default());
        let (sender, results) = channel();
        let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
        for i in 0..(cores / 2).clamp(1, 3) {
            let (doc, shared, sender, ctx) =
                (doc.clone(), shared.clone(), sender.clone(), ctx.clone());
            let overlays = overlays.clone();
            spawn(&format!("render-{i}"), move || {
                worker(&doc, &overlays, &shared, &sender, &ctx);
            });
        }
        Self { shared, results }
    }

    /// Reemplaza la cola de trabajo. El orden es la prioridad.
    pub fn set_wanted(&self, mut jobs: Vec<Job>) {
        let mut state = self.shared.lock();
        jobs.retain(|job| !state.in_flight.contains(job));
        let wake = !jobs.is_empty();
        state.wanted = jobs;
        drop(state);
        if wake {
            self.shared.wake.notify_all();
        }
    }

    pub fn poll(&self) -> Vec<Rendered> {
        let done: Vec<_> = self.results.try_iter().collect();
        if !done.is_empty() {
            let mut state = self.shared.lock();
            for r in &done {
                state.in_flight.remove(&r.job);
            }
        }
        done
    }
}

impl Drop for RenderPool {
    fn drop(&mut self) {
        self.shared.lock().quit = true;
        self.shared.wake.notify_all();
    }
}

fn worker(
    doc: &Document,
    overlays: &Overlays,
    shared: &Shared,
    sender: &Sender<Rendered>,
    ctx: &egui::Context,
) {
    loop {
        let cache = RenderCache::new();
        for _ in 0..RENDERS_PER_CACHE {
            let Some(job) = shared.next() else { return };
            // Ante un error interno del motor se pierde una página, no el programa.
            let marks = overlays
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&job.page)
                .cloned()
                .unwrap_or_default();
            let image = catch_unwind(AssertUnwindSafe(|| render(doc, &cache, &job, &marks))).ok();
            let failed = image.is_none();
            if sender.send(Rendered { job, image }).is_err() {
                return;
            }
            ctx.request_repaint();
            if failed {
                log::warn!("No se pudo dibujar la página {}", job.page + 1);
                break; // la caché pudo quedar a medio modificar
            }
        }
    }
}

/// Transformación del espacio de página al de la página girada por el usuario.
pub fn rotation_transform(rotation: u8, (w, h): (f32, f32)) -> Affine {
    let (w, h) = (f64::from(w), f64::from(h));
    match rotation % 4 {
        0 => Affine::IDENTITY,
        1 => Affine::new([0.0, 1.0, -1.0, 0.0, h, 0.0]),
        2 => Affine::new([-1.0, 0.0, 0.0, -1.0, w, h]),
        _ => Affine::new([0.0, -1.0, 1.0, 0.0, 0.0, w]),
    }
}

/// Pinta las líneas de los dibujos encima de la página.
fn draw_lines(rc: &mut RenderContext, shapes: &[Shape], from_page: Affine) {
    let mut ready = false;
    for shape in shapes {
        let Shape::Line {
            points,
            color: [r, g, b],
            width,
        } = shape
        else {
            continue;
        };
        if !std::mem::replace(&mut ready, true) {
            rc.set_transform(from_page);
            rc.reset_paint_transform();
        }
        let mut path = BezPath::new();
        for (i, &[x, y]) in points.iter().enumerate() {
            if i == 0 {
                path.move_to((x, y));
            }
            // También en el primero: un punto solo tiene que verse.
            if i > 0 || points.len() == 1 {
                path.line_to((x + if points.len() == 1 { 0.01 } else { 0.0 }, y));
            }
        }
        rc.set_paint(AlphaColor::from_rgb8(*r, *g, *b));
        rc.set_stroke(
            Stroke::new(f64::from(*width))
                .with_caps(Cap::Round)
                .with_join(Join::Round),
        );
        rc.stroke_path(&path);
    }
}

pub fn render<'a>(
    doc: &'a Document,
    cache: &RenderCache<'a>,
    job: &Job,
    marks: &[Annotation],
) -> egui::ColorImage {
    let page = &doc.pdf.pages()[job.page];
    let (x, y) = match job.kind {
        JobKind::Region { x, y } => (f64::from(x), f64::from(y)),
        _ => (0.0, 0.0),
    };
    let from_page = Affine::translate((-x, -y))
        * Affine::scale(job.scale().into())
        * rotation_transform(job.rotation, doc.sizes[job.page]);
    let transform = from_page * page.initial_transform(true).to_kurbo();

    let mut rc = RenderContext::new(job.width, job.height);
    render_into(
        page,
        cache,
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &mut rc,
        transform,
    );
    let shapes: Vec<Shape> = marks.iter().flat_map(shapes).collect();
    draw_lines(&mut rc, &shapes, from_page);
    rc.flush();
    let mut pixmap = Pixmap::new(job.width, job.height);
    rc.render_with(
        &mut pixmap,
        &mut Resources::default(),
        RasterizerSettings {
            target_init: TargetInit::Clear(WHITE),
            ..Default::default()
        },
    );

    let (width, height) = (usize::from(job.width), usize::from(job.height));
    let pixels = pixmap.data_as_u8_slice_mut();
    for shape in &shapes {
        if let Shape::Block {
            rect,
            color,
            multiply,
        } = shape
        {
            let [x0, y0, x1, y1] = *rect;
            let r = from_page.transform_rect_bbox(Rect::new(
                x0.into(),
                y0.into(),
                x1.into(),
                y1.into(),
            ));
            // La conversión a entero recorta lo que cae fuera de la imagen.
            let columns = (r.x0.round() as usize).min(width)..(r.x1.round() as usize).min(width);
            // Las líneas finas no pueden desaparecer al alejar.
            let bottom = r.y1.round().max(r.y0.round() + 1.0);
            for row in (r.y0.round() as usize).min(height)..(bottom as usize).min(height) {
                let start = row * width * 4;
                for px in
                    pixels[start + columns.start * 4..start + columns.end * 4].chunks_exact_mut(4)
                {
                    for (c, m) in px.iter_mut().zip(*color) {
                        *c = if *multiply {
                            // Como un marcador real: las letras siguen negras.
                            (u16::from(*c) * u16::from(m) / 255) as u8
                        } else {
                            m
                        };
                    }
                }
            }
        }
    }

    if job.invert {
        for px in pixmap.data_as_u8_slice_mut().chunks_exact_mut(4) {
            for c in &mut px[..3] {
                // Fondo gris muy oscuro en vez de negro puro: cansa menos la vista.
                *c = 24 + ((255 - u16::from(*c)) * 206 / 255) as u8;
            }
        }
    }
    // El fondo es opaco, así que "premultiplicado" y "sin premultiplicar" coinciden.
    egui::ColorImage::from_rgba_premultiplied(
        [job.width.into(), job.height.into()],
        pixmap.data_as_u8_slice(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use hayro::kurbo::Point;

    #[test]
    fn la_rotacion_conserva_la_pagina_en_el_primer_cuadrante() {
        let size = (100.0, 200.0);
        for (rotation, expected) in [
            (0, (0., 0.)),
            (1, (200., 0.)),
            (2, (100., 200.)),
            (3, (0., 100.)),
        ] {
            let p = rotation_transform(rotation, size) * Point::ZERO;
            assert_eq!((p.x, p.y), expected, "rotación {rotation}");
        }
    }
}
