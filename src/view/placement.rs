//! Conversión entre la pantalla y el espacio de una página.

use crate::model::pdf::render::rotation_transform;
use eframe::egui::{Pos2, Rect, vec2};
use hayro::kurbo;

/// Dónde y cómo está dibujada una página.
#[derive(Clone, Copy)]
pub struct Placement {
    pub page: usize,
    pub rect: Rect,
    /// Tamaño de la página en puntos PDF, sin girar.
    pub size: (f32, f32),
    pub rotation: u8,
    /// Unidades de pantalla por punto PDF.
    pub scale: f32,
}

impl Placement {
    /// De la pantalla al espacio de página.
    pub fn to_page(self, pos: Pos2) -> (f32, f32) {
        let p = (pos - self.rect.min) / self.scale;
        let p = rotation_transform(self.rotation, self.size).inverse()
            * kurbo::Point::new(p.x.into(), p.y.into());
        (p.x as f32, p.y as f32)
    }

    /// Un punto del espacio de página en la pantalla.
    pub fn point(self, [x, y]: [f32; 2]) -> Pos2 {
        let p =
            rotation_transform(self.rotation, self.size) * kurbo::Point::new(x.into(), y.into());
        self.rect.min + vec2(p.x as f32, p.y as f32) * self.scale
    }

    /// Un rectángulo del espacio de página en la pantalla.
    pub fn to_screen(self, [x0, y0, x1, y1]: [f32; 4]) -> Rect {
        let r = rotation_transform(self.rotation, self.size).transform_rect_bbox(kurbo::Rect::new(
            x0.into(),
            y0.into(),
            x1.into(),
            y1.into(),
        ));
        Rect::from_min_max(
            self.rect.min + vec2(r.x0 as f32, r.y0 as f32) * self.scale,
            self.rect.min + vec2(r.x1 as f32, r.y1 as f32) * self.scale,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn ida_y_vuelta_con_cada_giro() {
        for rotation in 0..4 {
            let placement = Placement {
                page: 0,
                rect: Rect::from_min_size(pos2(30.0, 50.0), vec2(400.0, 400.0)),
                size: (200.0, 100.0),
                rotation,
                scale: 2.0,
            };
            let on_screen = placement.to_screen([20.0, 10.0, 20.0, 10.0]).min;
            let (x, y) = placement.to_page(on_screen);
            assert!((x - 20.0).abs() < 0.01 && (y - 10.0).abs() < 0.01);
        }
    }
}
