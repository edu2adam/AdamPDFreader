//! Ubicación de las páginas en el desplazamiento continuo.

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// Separación entre páginas y margen alrededor, en puntos de pantalla.
pub const GAP: f32 = 12.0;

/// Puntos de pantalla por punto PDF al 100 % (96 ppp contra 72).
pub const UNITS: f32 = 96.0 / 72.0;

/// Separación entre las dos hojas cuando se ven juntas.
pub const SPINE: f32 = 4.0;

/// Cómo se acomodan las páginas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Spread {
    /// Una debajo de la otra.
    #[default]
    Single,
    /// De a dos.
    Double,
    /// De a dos, con la primera sola a la derecha, como en un libro.
    Book,
}

impl Spread {
    /// Fila en la que va una página.
    fn row(self, page: usize) -> usize {
        match self {
            Self::Single => page,
            Self::Double => page / 2,
            Self::Book => page.div_ceil(2),
        }
    }

    fn is_right(self, page: usize) -> bool {
        match self {
            Self::Single => false,
            Self::Double => page % 2 == 1,
            Self::Book => page.is_multiple_of(2),
        }
    }
}

#[derive(Default)]
pub struct Layout {
    /// Rectángulo de cada página dentro del contenido desplazable.
    pub pages: Vec<Rect>,
    /// Desde dónde hasta dónde llega la fila de cada página.
    rows: Vec<(f32, f32)>,
    pub size: Vec2,
}

impl Layout {
    pub fn new(
        sizes: &[(f32, f32)],
        rotation: u8,
        zoom: f32,
        viewport: Vec2,
        spread: Spread,
    ) -> Self {
        let scaled: Vec<Vec2> = sizes
            .iter()
            .map(|&s| rotated(s, rotation) * zoom * UNITS)
            .collect();
        let widest = scaled.iter().fold(0.0_f32, |w, s| w.max(s.x));
        let needed = match spread {
            Spread::Single => widest,
            _ => 2.0 * widest + SPINE,
        };
        let width = viewport.x.max(needed + 2.0 * GAP);
        let mut pages = Vec::with_capacity(scaled.len());
        let mut rows = Vec::with_capacity(scaled.len());
        let mut y = GAP;
        let mut start = 0;
        while start < scaled.len() {
            let row = spread.row(start);
            let count = (start..scaled.len())
                .take_while(|&p| spread.row(p) == row)
                .count();
            let height = scaled[start..start + count]
                .iter()
                .fold(0.0_f32, |h, s| h.max(s.y));
            for (page, &s) in scaled.iter().enumerate().skip(start).take(count) {
                let x = match spread {
                    Spread::Single => (width - s.x) / 2.0,
                    _ if spread.is_right(page) => (width + SPINE) / 2.0,
                    _ => (width - SPINE) / 2.0 - s.x,
                };
                pages.push(Rect::from_min_size(pos2(x, y), s));
                rows.push((y, y + height));
            }
            y += height + GAP;
            start += count;
        }
        Self {
            pages,
            rows,
            size: vec2(width, y.max(viewport.y)),
        }
    }

    /// Páginas que tocan la franja vertical `top..bottom`.
    pub fn visible(&self, top: f32, bottom: f32) -> Range<usize> {
        let first = self.rows.partition_point(|r| r.1 < top);
        let last = self.rows.partition_point(|r| r.0 <= bottom);
        first..last.max(first)
    }

    /// Página más cercana a una altura; si hay dos, la de la izquierda.
    pub fn page_at(&self, y: f32) -> usize {
        self.rows
            .partition_point(|r| r.1 + GAP / 2.0 < y)
            .min(self.last_row_start())
    }

    fn last_row_start(&self) -> usize {
        let Some(last) = self.rows.last() else {
            return 0;
        };
        self.rows.partition_point(|r| r.0 < last.0)
    }

    /// Página más cercana a un punto.
    pub fn page_near(&self, p: Pos2) -> usize {
        let left = self.page_at(p.y);
        let next = left + 1;
        let same_row = self.rows.get(next).is_some_and(|r| *r == self.rows[left]);
        if same_row && p.x > self.pages[next].min.x - SPINE / 2.0 {
            next
        } else {
            left
        }
    }

    /// Primera página de la fila siguiente o de la anterior.
    pub fn step(&self, page: usize, forward: bool) -> Option<usize> {
        let row = *self.rows.get(page)?;
        if forward {
            let next = self.rows.partition_point(|r| r.0 <= row.0);
            (next < self.rows.len()).then_some(next)
        } else {
            let first = self.rows.partition_point(|r| r.0 < row.0);
            let above = *self.rows.get(first.checked_sub(1)?)?;
            Some(self.rows.partition_point(|r| r.0 < above.0))
        }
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
        let page = layout.page_near(p);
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
        let before = Layout::new(&SIZES, 0, 1.0, view, Spread::Single);
        let offset = vec2(100.0, 1300.0);
        let screen = vec2(200.0, 150.0);
        let anchor = Anchor::new(&before, offset, screen);
        let after = Layout::new(&SIZES, 0, 2.0, view, Spread::Single);
        let again = Anchor::new(&after, anchor.offset(&after, view), screen);
        assert_eq!(anchor.page, again.page);
        assert!((anchor.fraction - again.fraction).length() < 1e-3);
    }

    #[test]
    fn paginas_visibles() {
        let l = Layout::new(&SIZES, 0, 1.0 / UNITS, vec2(500.0, 400.0), Spread::Single);
        assert_eq!(l.visible(0.0, 400.0), 0..1);
        assert_eq!(l.visible(700.0, 900.0), 0..2);
        assert_eq!(l.page_at(1e9), 2);
    }

    #[test]
    fn de_a_dos_paginas() {
        let sizes = [(600.0, 800.0); 6];
        let view = vec2(2000.0, 700.0);
        let l = Layout::new(&sizes, 0, 1.0 / UNITS, view, Spread::Double);
        assert_eq!(l.pages[0].min.y, l.pages[1].min.y);
        assert!(l.pages[0].max.x < l.pages[1].min.x);
        assert!(l.pages[2].min.y > l.pages[1].max.y);
        assert_eq!(l.visible(0.0, 400.0), 0..2);
        assert_eq!((l.page_at(100.0), l.page_at(1000.0)), (0, 2));
        assert_eq!(l.page_at(1e9), 4);
        assert_eq!(l.page_near(pos2(1200.0, 100.0)), 1);
        assert_eq!(l.page_near(pos2(100.0, 100.0)), 0);
        assert_eq!((l.step(0, true), l.step(1, true)), (Some(2), Some(2)));
        assert_eq!((l.step(3, false), l.step(1, false)), (Some(0), None));
        assert_eq!(l.step(4, true), None);

        // Como libro: la portada sola a la derecha, y la última sola a la izquierda.
        let l = Layout::new(&sizes, 0, 1.0 / UNITS, view, Spread::Book);
        assert!(l.pages[0].min.x > view.x / 2.0);
        assert_eq!(l.pages[1].min.y, l.pages[2].min.y);
        assert!(l.pages[1].max.x < l.pages[2].min.x);
        assert!(l.pages[5].max.x < view.x / 2.0);
        assert_eq!(l.page_near(pos2(1990.0, 1e9)), 5);
        assert_eq!((l.step(0, true), l.step(2, false)), (Some(1), Some(0)));
    }
}
