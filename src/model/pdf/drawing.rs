//! Geometría de las anotaciones: cómo se dibuja cada una y cómo se la mueve.
//!
//! Todo está en espacio de página: puntos PDF desde la esquina de arriba a la izquierda.

use super::annotations::{Annotation, Kind};

/// Línea que pasa por varios puntos.
pub type Stroke = Vec<[f32; 2]>;

/// Parte del dibujo de una anotación.
pub enum Shape {
    Block {
        rect: [f32; 4],
        color: [u8; 3],
        /// Se mezcla con lo que hay debajo, como un marcador, en vez de taparlo.
        multiply: bool,
    },
    Line {
        points: Stroke,
        color: [u8; 3],
        width: f32,
    },
}

/// Cómo se dibuja una anotación. Lo usan los hilos de dibujo, la interfaz y el PDF que se
/// guarda, para que se vea igual en todos lados.
///
/// Los textos y las firmas con imagen no están acá: se guardan en el documento apenas se
/// agregan y los dibuja el motor.
pub fn shapes(annotation: &Annotation) -> Vec<Shape> {
    let color = annotation.color;
    let solid = |rect, color| Shape::Block {
        rect,
        color,
        multiply: false,
    };
    let line = |[x0, y0, x1, y1]: [f32; 4], at: f32| {
        let (width, height) = (x1 - x0, y1 - y0);
        // Un renglón mucho más alto que ancho es texto vertical: la línea va a lo largo.
        if height > 30.0 && height > 2.5 * width {
            let x = x1 - width * at;
            return solid([x - (width * 0.08).max(1.0), y0, x, y1], color);
        }
        let y = y0 + height * at;
        solid([x0, y, x1, y + (height * 0.08).max(1.0)], color)
    };
    let stroke = |points| Shape::Line {
        points,
        color,
        width: annotation.width,
    };
    let rects = &annotation.rects;
    match annotation.kind {
        Kind::Highlight => (rects.iter())
            .map(|&rect| Shape::Block {
                rect,
                color,
                multiply: true,
            })
            .collect(),
        Kind::Underline => rects.iter().map(|&r| line(r, 0.9)).collect(),
        Kind::StrikeOut => rects.iter().map(|&r| line(r, 0.54)).collect(),
        Kind::Note => {
            let mut out = Vec::new();
            for &[x0, y0, x1, y1] in rects {
                let u = (x1 - x0).min(y1 - y0) / 20.0;
                let ink = color.map(|c| (f32::from(c) * 0.38) as u8);
                out.push(solid([x0, y0, x1, y1], ink));
                out.push(solid([x0 + u, y0 + u, x1 - u, y1 - u], color));
                for (i, end) in [(0, 4.0), (1, 4.0), (2, 9.0)] {
                    let y = y0 + (5.0 + 4.5 * i as f32) * u;
                    out.push(solid([x0 + 4.0 * u, y, x1 - end * u, y + 1.4 * u], ink));
                }
            }
            out
        }
        Kind::Ink | Kind::Line | Kind::Signature => {
            annotation.strokes.iter().cloned().map(stroke).collect()
        }
        Kind::Arrow => {
            let mut out: Vec<Shape> = annotation.strokes.iter().cloned().map(stroke).collect();
            if let Some([.., from, tip]) = annotation.strokes.first().map(Vec::as_slice) {
                out.push(stroke(arrow_head(*from, *tip, annotation.width)));
            }
            out
        }
        Kind::Rectangle => rects
            .iter()
            .map(|&r| {
                let [x0, y0, x1, y1] = inset(r, annotation.width / 2.0);
                stroke(vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]])
            })
            .collect(),
        Kind::Ellipse => rects
            .iter()
            .map(|&r| stroke(ellipse(inset(r, annotation.width / 2.0))))
            .collect(),
        Kind::FreeText => Vec::new(),
    }
}

fn inset([x0, y0, x1, y1]: [f32; 4], by: f32) -> [f32; 4] {
    [x0 + by, y0 + by, x1 - by, y1 - by]
}

fn ellipse([x0, y0, x1, y1]: [f32; 4]) -> Stroke {
    const SIDES: usize = 128;
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    (0..=SIDES)
        .map(|i| {
            let (sin, cos) = (i as f32 / SIDES as f32 * std::f32::consts::TAU).sin_cos();
            [cx + (x1 - x0) / 2.0 * cos, cy + (y1 - y0) / 2.0 * sin]
        })
        .collect()
}

fn arrow_head(from: [f32; 2], tip: [f32; 2], width: f32) -> Stroke {
    let angle = (from[1] - tip[1]).atan2(from[0] - tip[0]);
    let size = 6.0 + width * 3.0;
    let side = |turn: f32| {
        let (sin, cos) = (angle + turn).sin_cos();
        [tip[0] + size * cos, tip[1] + size * sin]
    };
    vec![side(0.45), tip, side(-0.45)]
}

/// Rectángulo que contiene todos los puntos.
pub fn bounds<'a>(points: impl IntoIterator<Item = &'a [f32; 2]>) -> Option<[f32; 4]> {
    points.into_iter().fold(None, |r, &[x, y]| {
        let [x0, y0, x1, y1] = r.unwrap_or([x, y, x, y]);
        Some([x0.min(x), y0.min(y), x1.max(x), y1.max(y)])
    })
}

impl Annotation {
    /// Un dibujo hecho con el puntero. `points` son los puntos por los que pasó.
    pub fn drawing(
        page: usize,
        kind: Kind,
        points: &[[f32; 2]],
        color: [u8; 3],
        width: f32,
    ) -> Option<Self> {
        let (&first, &last) = (points.first()?, points.last()?);
        let distance = (last[0] - first[0]).hypot(last[1] - first[1]);
        let mut new = Self::new(page, kind, Vec::new(), color);
        new.width = width;
        match kind {
            Kind::Ink => new.strokes = vec![smooth(points)],
            // Un clic sin arrastrar no llega a ser una figura.
            _ if distance < 4.0 => return None,
            Kind::Line | Kind::Arrow => new.strokes = vec![vec![first, last]],
            _ => {
                let r = bounds(&[first, last])?;
                new.rects = vec![inset(r, -width / 2.0)];
            }
        }
        new.fit_rect();
        Some(new)
    }

    /// Ajusta el rectángulo a lo que ocupan los trazos.
    pub fn fit_rect(&mut self) {
        if self.strokes.is_empty() {
            return;
        }
        let lines = shapes(self);
        let points = lines.iter().flat_map(|s| match s {
            Shape::Line { points, .. } => points.as_slice(),
            Shape::Block { .. } => &[],
        });
        if let Some(r) = bounds(points) {
            self.rects = vec![inset(r, -self.width / 2.0 - 0.5)];
        }
    }

    /// Junta en un solo dibujo lo que se trazó seguido, como las letras de una palabra.
    pub fn joined(&self, other: &Self) -> Self {
        let mut new = self.clone();
        new.strokes.extend(other.strokes.iter().cloned());
        new.fit_rect();
        new
    }

    /// La misma anotación en otro lugar o de otro tamaño.
    pub fn placed_in(&self, rect: [f32; 4]) -> Self {
        let mut new = self.clone();
        let Some(&old) = self.rects.first() else {
            return new;
        };
        let scale = |i: usize| {
            let size = old[i + 2] - old[i];
            if size > 0.0 {
                (rect[i + 2] - rect[i]) / size
            } else {
                1.0
            }
        };
        let (sx, sy) = (scale(0), scale(1));
        for p in new.strokes.iter_mut().flatten() {
            *p = [
                rect[0] + (p[0] - old[0]) * sx,
                rect[1] + (p[1] - old[1]) * sy,
            ];
        }
        if self.kind == Kind::Signature {
            new.width *= sx;
        }
        new.rects = vec![rect];
        new
    }

    /// ¿Ese punto toca la anotación? Las figuras vacías solo se tocan en el borde, para no
    /// tapar lo que tienen adentro.
    pub fn touches(&self, x: f32, y: f32) -> bool {
        let inside = |[x0, y0, x1, y1]: [f32; 4], margin: f32| {
            (x0 - margin..=x1 + margin).contains(&x) && (y0 - margin..=y1 + margin).contains(&y)
        };
        if !self.kind.is_drawing() {
            return self.rects.iter().any(|&r| inside(r, 0.0));
        }
        let reach = self.width / 2.0 + 4.0;
        self.rects.iter().any(|&r| inside(r, reach))
            && shapes(self).iter().any(|shape| match shape {
                Shape::Line { points, .. } => {
                    points.len() == 1
                        || points
                            .windows(2)
                            .any(|s| distance_to([x, y], s[0], s[1]) <= reach)
                }
                Shape::Block { .. } => false,
            })
    }
}

fn distance_to(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a[0] + t * dx - p[0]).hypot(a[1] + t * dy - p[1])
}

/// Quita los puntos que sobran y redondea las esquinas del trazo a mano.
pub fn smooth(points: &[[f32; 2]]) -> Stroke {
    let mut line = simplify(points, 0.25);
    for _ in 0..3 {
        if line.len() < 3 {
            break;
        }
        let mut out = vec![line[0]];
        for s in line.windows(2) {
            let mix = |t: f32| {
                [
                    s[0][0] + (s[1][0] - s[0][0]) * t,
                    s[0][1] + (s[1][1] - s[0][1]) * t,
                ]
            };
            out.extend([mix(0.25), mix(0.75)]);
        }
        out.push(line[line.len() - 1]);
        line = simplify(&out, 0.02);
    }
    line
}

/// Deja solo los puntos que se apartan más de `tolerance` de la recta entre los demás.
fn simplify(points: &[[f32; 2]], tolerance: f32) -> Stroke {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut pending = vec![(0, points.len() - 1)];
    while let Some((from, to)) = pending.pop() {
        let far = (from + 1..to)
            .map(|i| (distance_to(points[i], points[from], points[to]), i))
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((distance, i)) = far
            && distance > tolerance
        {
            keep[i] = true;
            pending.extend([(from, i), (i, to)]);
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(&p, keep)| keep.then_some(p))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suaviza_sin_mover_los_extremos() {
        let points: Vec<[f32; 2]> = (0..200)
            .map(|i| [i as f32, (i as f32 / 15.0).sin() * 20.0])
            .collect();
        let line = smooth(&points);
        assert_eq!((line[0], line[line.len() - 1]), (points[0], points[199]));
        assert!(line.len() < 199, "{}", line.len());
        for p in &points {
            let near = line.windows(2).map(|s| distance_to(*p, s[0], s[1]));
            assert!(near.fold(f32::MAX, f32::min) < 1.0);
        }
        assert_eq!(smooth(&[[3.0, 4.0]]), vec![[3.0, 4.0]]);
    }

    #[test]
    fn una_figura_se_toca_solo_en_el_borde() {
        let corners = [[10.0, 10.0], [110.0, 60.0]];
        let r = Annotation::drawing(0, Kind::Rectangle, &corners, [0; 3], 2.0).unwrap();
        assert!(r.touches(10.0, 30.0) && r.touches(60.0, 61.0));
        assert!(!r.touches(60.0, 35.0) && !r.touches(130.0, 35.0));
        assert!(Annotation::drawing(0, Kind::Line, &corners[..1], [0; 3], 2.0).is_none());
        // Un clic con el lápiz deja un punto.
        let dot = Annotation::drawing(0, Kind::Ink, &corners[..1], [0; 3], 2.0).unwrap();
        assert!(dot.touches(10.0, 10.0));
    }

    #[test]
    fn mover_lleva_los_trazos() {
        let line = [[10.0, 10.0], [50.0, 30.0]];
        let arrow = Annotation::drawing(0, Kind::Arrow, &line, [0; 3], 1.0).unwrap();
        let [x0, y0, x1, y1] = arrow.rects[0];
        let moved = arrow.placed_in([x0 + 5.0, y0 + 7.0, x1 + 5.0, y1 + 7.0]);
        let [a, b] = moved.strokes[0][..] else {
            panic!()
        };
        assert!((a[0] - 15.0).abs() < 0.01 && (b[1] - 37.0).abs() < 0.01);
    }
}
