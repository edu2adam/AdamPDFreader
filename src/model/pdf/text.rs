//! Extracción de texto con posiciones (para seleccionar, copiar y buscar).

use super::annotations::Mark;
use super::{Document, Link};
use eframe::egui;
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, interpret_page,
};
use hayro::kurbo::{BezPath, Point, Rect, Vec2};
use std::collections::VecDeque;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageChar {
    pub c: char,
    /// `[x0, y0, x1, y1]` en espacio de página. Vacío en los espacios y saltos de
    /// línea que agrega el extractor y que no existen en el PDF.
    pub rect: [f32; 4],
}

impl PageChar {
    fn synthetic(c: char) -> Self {
        Self { c, rect: [0.0; 4] }
    }

    pub fn is_synthetic(&self) -> bool {
        self.rect == [0.0; 4]
    }
}

/// Texto, enlaces y resaltados de una página.
#[derive(Default, Debug)]
pub struct PageText {
    pub chars: Vec<PageChar>,
    pub links: Vec<Link>,
    /// Resaltados que ya trae el PDF.
    pub marks: Vec<Mark>,
    /// El texto no se ve: está puesto encima de una hoja escaneada.
    pub is_hidden: bool,
}

impl PageText {
    pub fn extract(doc: &Document, page_index: usize) -> Self {
        let page = &doc.pdf.pages()[page_index];
        let cache = InterpreterCache::new();
        let mut context = Context::new(
            page.initial_transform(true).to_kurbo(),
            Rect::new(0.0, 0.0, 1.0, 1.0),
            &cache,
            page.xref(),
            InterpreterSettings::default(),
        );
        let mut extractor = Extractor::default();
        interpret_page(page, &mut context, &mut extractor);
        Self {
            chars: extractor.chars,
            links: doc.links(page_index),
            marks: doc.marks(page_index),
            is_hidden: extractor.hidden > extractor.visible,
        }
    }

    /// Texto que está adentro de esos rectángulos, en un solo renglón.
    pub fn text_in(&self, rects: &[[f32; 4]]) -> String {
        let mut out = String::new();
        let mut previous = None;
        for (i, ch) in self.chars.iter().enumerate() {
            let [x0, y0, x1, y1] = ch.rect;
            let (x, y) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
            if ch.is_synthetic() || !rects.iter().any(|&r| contains(r, x, y)) {
                continue;
            }
            let gap = previous.is_some_and(|p| p + 1 < i);
            // Palabra cortada al final del renglón.
            if gap && out.ends_with('-') && ch.c.is_lowercase() {
                out.pop();
            } else if (gap || ch.c.is_whitespace()) && !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            if !ch.c.is_whitespace() {
                out.push(ch.c);
            }
            previous = Some(i);
        }
        out.trim_end().to_owned()
    }

    pub fn text(&self, range: Range<usize>) -> String {
        self.chars[range].iter().map(|c| c.c).collect()
    }

    /// Posición del cursor (índice entre caracteres) más cercana a un punto.
    pub fn caret_at(&self, x: f32, y: f32) -> Option<usize> {
        let mut best: Option<(f32, usize)> = None;
        for (i, ch) in self.chars.iter().enumerate() {
            if ch.is_synthetic() {
                continue;
            }
            let [x0, y0, x1, y1] = ch.rect;
            let dx = (x0 - x).max(x - x1).max(0.0);
            let dy = (y0 - y).max(y - y1).max(0.0);
            // La distancia vertical pesa más: primero el renglón, después la letra.
            let distance = dx + dy * 8.0;
            if best.is_none_or(|(d, _)| distance < d) {
                best = Some((distance, i + usize::from(x > (x0 + x1) / 2.0)));
            }
        }
        best.map(|(_, i)| i)
    }

    /// ¿Hay una letra justo en ese punto?
    pub fn is_over_text(&self, x: f32, y: f32) -> bool {
        self.chars
            .iter()
            .any(|c| !c.is_synthetic() && contains(c.rect, x, y))
    }

    pub fn word_at(&self, x: f32, y: f32) -> Option<Range<usize>> {
        let hit = self
            .chars
            .iter()
            .position(|c| !c.is_synthetic() && contains(c.rect, x, y))?;
        let is_word = |i: usize| self.chars[i].c.is_alphanumeric() || self.chars[i].c == '_';
        if !is_word(hit) {
            return Some(hit..hit + 1);
        }
        let start = (0..hit).rev().take_while(|&i| is_word(i)).last();
        let end = (hit..self.chars.len()).take_while(|&i| is_word(i)).last();
        Some(start.unwrap_or(hit)..end.unwrap_or(hit) + 1)
    }

    pub fn link_at(&self, x: f32, y: f32) -> Option<&Link> {
        self.links.iter().find(|l| contains(l.rect, x, y))
    }

    /// Rectángulos para resaltar un rango: uno por tramo de renglón.
    pub fn highlight_rects(&self, range: Range<usize>) -> Vec<[f32; 4]> {
        let mut out: Vec<[f32; 4]> = Vec::new();
        let mut new_line = true;
        for ch in &self.chars[range] {
            if ch.is_synthetic() {
                new_line |= ch.c == '\n';
                continue;
            }
            let r = ch.rect;
            let same_line = !std::mem::take(&mut new_line);
            if let Some(last) = out.last_mut() {
                // `axis` 0: texto horizontal; 1: texto vertical (páginas giradas).
                let follows = |axis: usize| {
                    let across = 1 - axis;
                    let overlap = last[across + 2].min(r[across + 2]) - last[across].max(r[across]);
                    let height = (last[across + 2] - last[across]).min(r[across + 2] - r[across]);
                    let gap = (r[axis] - last[axis + 2]).max(last[axis] - r[axis + 2]);
                    overlap > height * 0.5 && gap < height * 2.0
                };
                if same_line && (follows(0) || follows(1)) {
                    *last = [
                        last[0].min(r[0]),
                        last[1].min(r[1]),
                        last[2].max(r[2]),
                        last[3].max(r[3]),
                    ];
                    continue;
                }
            }
            out.push(r);
        }
        out
    }
}

pub fn contains([x0, y0, x1, y1]: [f32; 4], x: f32, y: f32) -> bool {
    (x0..=x1).contains(&x) && (y0..=y1).contains(&y)
}

/// Lugar de una letra que avanza de `start` a `end`; `up` es el alto de la tipografía.
pub(super) fn glyph_rect(start: Point, end: Point, up: Vec2) -> [f32; 4] {
    let bbox = Rect::from_points(start - up * 0.22, end + up * 0.8)
        .union(Rect::from_points(start + up * 0.8, end - up * 0.22));
    [bbox.x0, bbox.y0, bbox.x1, bbox.y1].map(|v| v as f32)
}

/// "Dispositivo" de hayro que, en vez de dibujar, anota las letras y dónde están.
#[derive(Default)]
struct Extractor {
    chars: Vec<PageChar>,
    /// Fin de la última letra y su altura, para deducir espacios y renglones.
    previous: Option<(Point, f64)>,
    /// Origen y largo de la última tanda, para no duplicar el texto con relleno y borde.
    last_run: Option<(Point, usize)>,
    /// Cuántas letras no se ven, y cuántas sí.
    hidden: usize,
    visible: usize,
}

impl Extractor {
    fn push_glyph(&mut self, text: &BfString, origin: Point, advance: Vec2, up: Vec2) {
        let height = up.hypot();
        if !height.is_finite() || height <= 0.0 || !origin.is_finite() || !advance.is_finite() {
            return;
        }

        if let Some((end, prev_height)) = self.previous {
            let along = if advance.hypot() > 1e-6 {
                advance.normalize()
            } else {
                Vec2::new(up.y, -up.x) / -height
            };
            let delta = origin - end;
            let forward = delta.dot(along);
            let sideways = delta.cross(along).abs();
            let em = height.max(prev_height);
            let separator = if sideways > em * 0.5 || forward < -em || forward > em * 6.0 {
                Some('\n')
            } else if forward > em * 0.17 {
                Some(' ')
            } else {
                None
            };
            let after_space = self.chars.last().is_none_or(|c| c.c.is_whitespace());
            match separator {
                Some('\n') if self.chars.last().is_some_and(|c| c.c != '\n') => {
                    self.chars.push(PageChar::synthetic('\n'));
                }
                Some(' ') if !after_space => self.chars.push(PageChar::synthetic(' ')),
                _ => {}
            }
        }

        // NFKC separa ligaduras: "ﬁ" pasa a ser "fi" y así se puede buscar y copiar.
        let chars: Vec<char> = match text {
            BfString::Char(c) => std::iter::once(*c).nfkc().collect(),
            BfString::String(s) => s.nfkc().collect(),
        };
        let part = advance / chars.len().max(1) as f64;
        for (i, c) in chars.into_iter().enumerate() {
            let c = if c.is_whitespace() || c.is_control() {
                ' '
            } else {
                c
            };
            let start = origin + part * i as f64;
            let rect = glyph_rect(start, start + part, up);
            self.chars.push(PageChar { c, rect });
        }
        self.previous = Some((origin + advance, height));
    }
}

impl<'a> Device<'a> for Extractor {
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        let glyphs = run.glyphs();
        if matches!(mode, DrawMode::Invisible) {
            self.hidden += glyphs.len();
        } else {
            self.visible += glyphs.len();
        }
        let Some(first) = glyphs.first() else { return };
        let origin = props.transform * first.transform() * Point::ZERO;
        let this_run = (origin, glyphs.len());
        if self.last_run == Some(this_run) {
            return;
        }
        self.last_run = Some(this_run);

        for glyph in glyphs {
            let Some(text) = glyph.as_unicode() else {
                continue;
            };
            let width = match &**glyph {
                Glyph::Outline(g) => g.advance_width(),
                Glyph::Type3(g) => g.advance_width(),
            };
            // hayro entrega las letras en milésimas de em.
            let t = props.transform * glyph.transform();
            let origin = t * Point::ZERO;
            let advance = t * Point::new(width.unwrap_or(500.0).into(), 0.0) - origin;
            let up = t * Point::new(0.0, 1000.0) - origin;
            self.push_glyph(&text, origin, advance, up);
        }
    }

    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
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
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

// --- Hilo de extracción --------------------------------------------------------------

#[derive(Default)]
struct Queue {
    pages: Mutex<(VecDeque<usize>, bool)>,
    wake: Condvar,
}

/// Extrae texto en segundo plano, a pedido.
pub struct TextWorker {
    queue: Arc<Queue>,
    results: Receiver<(usize, PageText)>,
    requested: Vec<bool>,
}

impl TextWorker {
    pub fn new(doc: &Arc<Document>, ctx: &egui::Context) -> Self {
        let queue = Arc::new(Queue::default());
        let (sender, results) = channel();
        let requested = vec![false; doc.page_count()];
        let (doc, ctx, q) = (doc.clone(), ctx.clone(), queue.clone());
        std::thread::Builder::new()
            .name("texto".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                loop {
                    let page = {
                        let mut state = q.pages.lock().unwrap_or_else(PoisonError::into_inner);
                        loop {
                            if state.1 {
                                return;
                            }
                            if let Some(page) = state.0.pop_front() {
                                break page;
                            }
                            state = q.wake.wait(state).unwrap_or_else(PoisonError::into_inner);
                        }
                    };
                    let text = catch_unwind(AssertUnwindSafe(|| PageText::extract(&doc, page)))
                        .unwrap_or_default();
                    if sender.send((page, text)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            })
            .expect("no se pudo crear el hilo de texto");
        Self {
            queue,
            results,
            requested,
        }
    }

    /// Marca páginas que no hace falta volver a extraer.
    pub fn mark_done(&mut self, pages: impl IntoIterator<Item = usize>) {
        for page in pages {
            self.requested[page] = true;
        }
    }

    /// Pide páginas. Con `urgent` pasan adelante de lo que ya estaba en cola.
    pub fn request(&mut self, pages: impl IntoIterator<Item = usize>, urgent: bool) {
        let mut state = self
            .queue
            .pages
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for page in pages {
            if self.requested[page] {
                continue;
            }
            self.requested[page] = true;
            if urgent {
                state.0.push_front(page);
            } else {
                state.0.push_back(page);
            }
        }
        drop(state);
        self.queue.wake.notify_one();
    }

    pub fn poll(&self) -> Vec<(usize, PageText)> {
        self.results.try_iter().collect()
    }
}

impl Drop for TextWorker {
    fn drop(&mut self) {
        self.queue
            .pages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1 = true;
        self.queue.wake.notify_all();
    }
}
