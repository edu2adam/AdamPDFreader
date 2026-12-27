//! Qué parte del documento se está viendo: página, zoom, giro y desplazamiento.

use super::layout::{Anchor, GAP, Layout, SPINE, Spread, UNITS, clamp_offset, rotated};
use super::pdf::Destination;
use eframe::egui::{Vec2, vec2};
use serde::{Deserialize, Serialize};

pub const MIN_ZOOM: f32 = 0.1;
pub const MAX_ZOOM: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Fit {
    None,
    Width,
    Page,
}

/// Por dónde iba la lectura, para volver al mismo lugar otro día.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    /// La primera que se ve.
    pub page: usize,
    /// Altura dentro de esa página.
    pub y: f32,
    pub zoom: f32,
    pub fit: Fit,
    pub rotation: u8,
    pub spread: Spread,
}

impl Default for Place {
    fn default() -> Self {
        Self {
            page: 0,
            y: 0.0,
            zoom: 1.0,
            fit: Fit::Width,
            rotation: 0,
            spread: Spread::Single,
        }
    }
}

pub struct Navigation {
    pub zoom: f32,
    pub fit: Fit,
    /// Cuartos de vuelta en sentido horario.
    pub rotation: u8,
    pub spread: Spread,
    pub layout: Layout,
    /// Parámetros con los que se calculó `layout`.
    layout_key: Option<(f32, u8, Vec2, Spread)>,
    offset: Vec2,
    viewport: Vec2,
    /// A dónde hay que desplazarse en el próximo cuadro.
    pending_offset: Option<Vec2>,
    pending_dest: Option<Destination>,
    /// Punto de la vista que queda fijo en el próximo cambio de zoom (por defecto, el centro).
    zoom_focus: Option<Vec2>,
    pub last_zoom_change: f64,
    pub current_page: usize,
}

impl Default for Navigation {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            fit: Fit::Width,
            rotation: 0,
            spread: Spread::Single,
            layout: Layout::default(),
            layout_key: None,
            offset: Vec2::ZERO,
            viewport: Vec2::ZERO,
            pending_offset: None,
            pending_dest: None,
            zoom_focus: None,
            last_zoom_change: f64::NEG_INFINITY,
            current_page: 0,
        }
    }
}

impl Navigation {
    /// Dónde se está. Antes de dibujar por primera vez no se sabe.
    pub fn place(&self) -> Option<Place> {
        // La primera cuya parte de abajo todavía se ve.
        let top = self.offset.y;
        let page = self.layout.visible(top + GAP, f32::INFINITY).start;
        let rect = self.layout.pages.get(page)?;
        let y = (top - rect.min.y + GAP / 2.0) / (self.zoom * UNITS);
        Some(Place {
            page,
            y: if y < 1.0 { 0.0 } else { y },
            zoom: self.zoom,
            fit: self.fit,
            rotation: self.rotation,
            spread: self.spread,
        })
    }

    pub fn restore(&mut self, place: Place, page_count: usize) {
        self.zoom = place.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        self.fit = place.fit;
        self.rotation = place.rotation % 4;
        self.spread = place.spread;
        self.go_to(Destination {
            page: place.page.min(page_count.saturating_sub(1)),
            y: (place.y > 0.0).then_some(place.y),
        });
    }

    /// Cambia la forma de acomodar las páginas, sin irse de la que se está viendo.
    pub fn set_spread(&mut self, spread: Spread) {
        self.spread = spread;
        self.go_to(Destination {
            page: self.current_page,
            y: None,
        });
    }

    pub fn go_to(&mut self, dest: Destination) {
        self.pending_dest = Some(dest);
    }

    pub fn scroll_by(&mut self, delta: Vec2) {
        let from = self.pending_offset.unwrap_or(self.offset);
        self.pending_offset = Some(clamp_offset(from + delta, &self.layout, self.viewport));
    }

    /// Avanza o retrocede casi una pantalla.
    pub fn scroll_screen(&mut self, forward: bool) {
        let screen = self.viewport.y * 0.9;
        self.scroll_by(vec2(0.0, if forward { screen } else { -screen }));
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        self.fit = Fit::None;
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    }

    /// Multiplica el zoom dejando fijo un punto de la vista.
    pub fn zoom_at(&mut self, factor: f32, focus: Vec2) {
        self.set_zoom(self.zoom * factor);
        self.zoom_focus = Some(focus);
    }

    pub fn zoom_step(&mut self, closer: bool) {
        const STEPS: [f32; 15] = [
            0.1, 0.25, 0.5, 0.67, 0.75, 0.9, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 10.0,
        ];
        let next = if closer {
            STEPS.iter().find(|&&s| s > self.zoom * 1.01)
        } else {
            STEPS.iter().rev().find(|&&s| s < self.zoom * 0.99)
        };
        if let Some(&zoom) = next {
            self.set_zoom(zoom);
        }
    }

    pub fn rotate(&mut self, quarter_turns: u8) {
        self.rotation = (self.rotation + quarter_turns) % 4;
        self.pending_dest = Some(Destination {
            page: self.current_page,
            y: None,
        });
    }

    /// Si la página se ve, aunque sea en parte.
    pub fn is_shown(&self, page: usize) -> bool {
        let top = self.offset.y;
        self.layout
            .visible(top, top + self.viewport.y)
            .contains(&page)
    }

    /// Alturas de una página que se ven ahora, en puntos PDF. Con la página girada no
    /// tienen sentido.
    fn seen(&self, page: usize) -> Option<(f32, f32)> {
        let rect = self.layout.pages.get(page)?;
        let scale = self.zoom * UNITS;
        let top = (self.offset.y - rect.min.y) / scale;
        (self.rotation == 0).then_some((top, top + self.viewport.y / scale))
    }

    /// Si se ve entera la franja entre esas dos alturas de una página.
    pub fn shows(&self, page: usize, top: f32, bottom: f32) -> bool {
        match self.seen(page) {
            Some((from, to)) => top >= from && bottom <= to,
            None => self.is_shown(page),
        }
    }

    /// Si esa altura está en la pantalla o a menos de una pantalla de distancia.
    pub fn is_near(&self, page: usize, y: f32) -> bool {
        self.seen(page).is_none_or(|(from, to)| {
            let screen = to - from;
            y > from - screen && y < to + screen
        })
    }

    /// Corre una altura hacia arriba, para que el lugar no quede pegado al borde.
    pub fn with_context(&self, y: f32) -> f32 {
        (y - self.viewport.y / (self.zoom * UNITS) * 0.3).max(0.0)
    }

    /// Prepara el próximo cuadro: calcula la disposición y resuelve el destino pendiente.
    pub fn arrange(&mut self, sizes: &[(f32, f32)], viewport: Vec2, now: f64) {
        self.viewport = viewport;
        self.update_layout(sizes, viewport, now);
        if let Some(dest) = self.pending_dest.take() {
            let rect = self.layout.pages[dest.page];
            // Con la página girada la altura del destino ya no es vertical: se va al inicio.
            let y = dest.y.filter(|_| self.rotation == 0).unwrap_or(0.0);
            let target = vec2(
                self.pending_offset.unwrap_or(self.offset).x,
                rect.min.y - GAP / 2.0 + y * self.zoom * UNITS,
            );
            self.pending_offset = Some(clamp_offset(target, &self.layout, viewport));
        }
    }

    /// Las páginas cambiaron: hay que acomodarlas de nuevo.
    pub fn pages_changed(&mut self) {
        self.layout_key = None;
        self.layout = Layout::default();
    }

    /// Recalcula zoom y disposición; si cambian, conserva el punto que se está mirando.
    fn update_layout(&mut self, sizes: &[(f32, f32)], viewport: Vec2, now: f64) {
        let mut widest = 1.0_f32;
        let mut tallest = 1.0_f32;
        for &size in sizes {
            let s = rotated(size, self.rotation) * UNITS;
            widest = widest.max(s.x);
            tallest = tallest.max(s.y);
        }
        let by_width = match self.spread {
            Spread::Single => (viewport.x - 2.0 * GAP) / widest,
            _ => (viewport.x - 2.0 * GAP - SPINE) / (2.0 * widest),
        };
        let by_height = (viewport.y - 2.0 * GAP) / tallest;
        match self.fit {
            Fit::None => {}
            Fit::Width => self.zoom = by_width.clamp(MIN_ZOOM, MAX_ZOOM),
            Fit::Page => self.zoom = by_width.min(by_height).clamp(MIN_ZOOM, MAX_ZOOM),
        }

        let key = (self.zoom, self.rotation, viewport, self.spread);
        if self.layout_key == Some(key) {
            return;
        }
        let layout = Layout::new(sizes, self.rotation, self.zoom, viewport, self.spread);
        if let Some((old_zoom, ..)) = self.layout_key {
            let zoomed = old_zoom != self.zoom;
            let default_focus = if zoomed && self.fit == Fit::None {
                viewport / 2.0
            } else {
                Vec2::ZERO
            };
            let focus = self.zoom_focus.unwrap_or(default_focus);
            let anchor = Anchor::new(
                &self.layout,
                self.pending_offset.unwrap_or(self.offset),
                focus,
            );
            self.pending_offset = Some(anchor.offset(&layout, viewport));
            if zoomed {
                self.last_zoom_change = now;
            }
        }
        self.zoom_focus = None;
        self.layout = layout;
        self.layout_key = Some(key);
    }

    /// Desplazamiento que la vista tiene que aplicar en este cuadro.
    pub fn pending_offset(&self) -> Option<Vec2> {
        self.pending_offset
    }

    /// Anota lo que se terminó viendo en el cuadro que se acaba de dibujar.
    pub fn shown(&mut self, offset: Vec2, current_page: usize) {
        self.pending_offset = None;
        self.offset = offset;
        self.current_page = current_page;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vuelve_al_mismo_lugar() {
        let sizes = [(600.0, 800.0); 9];
        let view = vec2(900.0, 700.0);
        for spread in [Spread::Single, Spread::Double, Spread::Book] {
            let mut first = Navigation::default();
            first.set_zoom(1.7);
            first.spread = spread;
            first.arrange(&sizes, view, 0.0);
            first.shown(vec2(0.0, 2500.0), 0);
            let place = first.place().unwrap();
            assert!(place.y > 0.0);

            // Con otra ventana y ya cerrado el programa.
            let text = serde_json::to_string(&place).unwrap();
            let mut second = Navigation::default();
            second.restore(serde_json::from_str(&text).unwrap(), sizes.len());
            second.arrange(&sizes, vec2(500.0, 400.0), 0.0);
            let offset = second.pending_offset().unwrap();
            second.shown(offset, 0);
            let again = second.place().unwrap();
            assert_eq!(again.page, place.page);
            assert!((again.y - place.y).abs() < 0.5, "{place:?} {again:?}");
            assert_eq!((again.zoom, again.spread), (1.7, spread));
        }
        // Si el archivo ahora tiene menos páginas, no se pasa.
        let mut shorter = Navigation::default();
        shorter.restore(
            Place {
                page: 50,
                ..Place::default()
            },
            3,
        );
        shorter.arrange(&sizes[..3], view, 0.0);
    }
}
