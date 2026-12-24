//! Ubicación de las páginas en la columna continua.

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};
use std::ops::Range;

/// Separación entre páginas y margen alrededor, en puntos de pantalla.
pub const GAP: f32 = 12.0;

/// Puntos de pantalla por punto PDF al 100 % (96 ppp contra 72).
pub const UNITS: f32 = 96.0 / 72.0;

#[derive(Default)]
pub struct Layout {
    /// Rectángulo de cada página dentro del contenido desplazable.
    pub pages: Vec<Rect>,
    pub size: Vec2,
}

impl Layout {
    pub fn new(sizes: &[(f32, f32)], rotation: u8, zoom: f32, viewport: Vec2) -> Self {
        let scaled: Vec<Vec2> = sizes
            .iter()
            .map(|&s| rotated(s, rotation) * zoom * UNITS)
            .collect();
        let widest = scaled.iter().fold(0.0_f32, |w, s| w.max(s.x));
        let width = viewport.x.max(widest + 2.0 * GAP);
        let mut y = GAP;
        let pages = scaled
            .iter()
            .map(|&s| {
                let rect = Rect::from_min_size(pos2((width - s.x) / 2.0, y), s);
                y += s.y + GAP;
                rect
            })
            .collect();
        Self {
            pages,
            size: vec2(width, y.max(viewport.y)),
        }
    }

    /// Páginas que tocan la franja vertical `top..bottom`.
    pub fn visible(&self, top: f32, bottom: f32) -> Range<usize> {
        let first = self.pages.partition_point(|r| r.max.y < top);
        let last = self.pages.partition_point(|r| r.min.y <= bottom);
        first..last.max(first)
    }

    /// Página más cercana a una altura.
    pub fn page_at(&self, y: f32) -> usize {
        self.pages
            .partition_point(|r| r.max.y + GAP / 2.0 < y)
            .min(self.pages.len().saturating_sub(1))
    }
}

pub fn rotated((w, h): (f32, f32), rotation: u8) -> Vec2 {
    if rotation.is_multiple_of(2) {
        vec2(w, h)
    } else {
        vec2(h, w)
    }
}

/// Punto fijo de la vista: al cambiar el zoom, esa parte del documento no se mueve.
#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    page: usize,
    /// Posición relativa dentro de la página (0–1).
    fraction: Vec2,
    /// Dónde está ese punto, medido desde la esquina de la vista.
    screen: Vec2,
}

impl Anchor {
    pub fn new(layout: &Layout, offset: Vec2, screen: Vec2) -> Self {
        let p: Pos2 = (offset + screen).to_pos2();
        let page = layout.page_at(p.y);
        let rect = layout.pages[page];
        Self {
            page,
            fraction: (p - rect.min) / rect.size(),
            screen,
        }
    }

    /// Desplazamiento que vuelve a poner el punto en su lugar con otra disposición.
    pub fn offset(&self, layout: &Layout, viewport: Vec2) -> Vec2 {
        let rect = layout.pages[self.page];
        clamp_offset(
            rect.min.to_vec2() + self.fraction * rect.size() - self.screen,
            layout,
            viewport,
        )
    }
}

pub fn clamp_offset(offset: Vec2, layout: &Layout, viewport: Vec2) -> Vec2 {
    offset.min(layout.size - viewport).max(Vec2::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZES: [(f32, f32); 3] = [(600.0, 800.0), (800.0, 600.0), (600.0, 800.0)];

    #[test]
    fn el_zoom_no_mueve_el_punto_ancla() {
        let view = vec2(500.0, 400.0);
        let before = Layout::new(&SIZES, 0, 1.0, view);
        let offset = vec2(100.0, 1300.0);
        let screen = vec2(200.0, 150.0);
        let anchor = Anchor::new(&before, offset, screen);
        let after = Layout::new(&SIZES, 0, 2.0, view);
        let again = Anchor::new(&after, anchor.offset(&after, view), screen);
        assert_eq!(anchor.page, again.page);
        assert!((anchor.fraction - again.fraction).length() < 1e-3);
    }

    #[test]
    fn paginas_visibles() {
        let l = Layout::new(&SIZES, 0, 1.0 / UNITS, vec2(500.0, 400.0));
        assert_eq!(l.visible(0.0, 400.0), 0..1);
        assert_eq!(l.visible(700.0, 900.0), 0..2);
        assert_eq!(l.page_at(1e9), 2);
    }
}
