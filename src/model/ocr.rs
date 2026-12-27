//! Reconocer el texto de una imagen (OCR), sin conexión.
//!
//! Son dos modelos de PaddleOCR: uno encuentra los renglones y el otro lee cada uno. Acá está
//! lo que va en el medio: preparar las imágenes, separar los renglones, enderezarlos y pasar
//! las respuestas a palabras con su lugar.

use super::pdf::contents::Word;
use super::pdf::rewrite::CANCELLED;
use rten::Model;
use rten_tensor::NdTensor;
use rten_tensor::prelude::*;
use std::borrow::Cow;

/// Lado mayor de la imagen en la que se buscan los renglones.
const DETECT_SIDE: f32 = 1920.0;
/// Alto con el que se lee cada renglón.
const LINE_HEIGHT: usize = 48;
const MAX_LINE_WIDTH: usize = 4096;
/// Seguridad mínima para dar por bueno un renglón, de 0 a 1.
const MIN_SCORE: f32 = 0.6;
const MIN_CONFIDENCE: f32 = 0.6;
/// Renglones con los que se averigua si la hoja está cabeza abajo.
const SAMPLE: usize = 5;

/// Imagen en color, de a tres bytes por píxel.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

impl Picture {
    /// Color en un punto cualquiera, promediando los píxeles que lo rodean. Afuera es blanco.
    fn sample(&self, x: f32, y: f32) -> [f32; 3] {
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let pixel = |x: f32, y: f32| -> [f32; 3] {
            if x < 0.0 || y < 0.0 || x >= self.width as f32 || y >= self.height as f32 {
                return [255.0; 3];
            }
            let i = (y as usize * self.width + x as usize) * 3;
            [0, 1, 2].map(|c| f32::from(self.rgb[i + c]))
        };
        let corners = [
            (pixel(x0, y0), (1.0 - fx) * (1.0 - fy)),
            (pixel(x0 + 1.0, y0), fx * (1.0 - fy)),
            (pixel(x0, y0 + 1.0), (1.0 - fx) * fy),
            (pixel(x0 + 1.0, y0 + 1.0), fx * fy),
        ];
        [0, 1, 2].map(|c| corners.iter().map(|(p, w)| p[c] * w).sum())
    }

    /// Color promedio alrededor de un punto: sirve para achicar sin perder trazos finos.
    fn area(&self, x: f32, y: f32, step_x: [f32; 2], step_y: [f32; 2], n: usize) -> [f32; 3] {
        if n <= 1 {
            return self.sample(x, y);
        }
        let mut sum = [0.0; 3];
        for i in 0..n * n {
            let (a, b) = (i % n, i / n);
            let [a, b] = [a, b].map(|v| (v as f32 + 0.5) / n as f32 - 0.5);
            let color = self.sample(
                x + step_x[0] * a + step_y[0] * b,
                y + step_x[1] * a + step_y[1] * b,
            );
            (0..3).for_each(|c| sum[c] += color[c]);
        }
        sum.map(|v| v / (n * n) as f32)
    }
}

/// Renglón: un rectángulo que puede estar inclinado.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Line {
    center: [f32; 2],
    along: [f32; 2],
    width: f32,
    height: f32,
}

impl Line {
    fn point(&self, a: f32, b: f32) -> [f32; 2] {
        let [ux, uy] = self.along;
        [
            self.center[0] + ux * a - uy * b,
            self.center[1] + uy * a + ux * b,
        ]
    }

    /// El mismo renglón, leído en otro sentido (en cuartos de vuelta).
    fn turned(self, quarters: usize) -> Self {
        let mut line = self;
        for _ in 0..quarters {
            line.along = [-line.along[1], line.along[0]];
            (line.width, line.height) = (line.height, line.width);
        }
        line
    }
}

pub struct Reader {
    detect: Model,
    read: Model,
    letters: Vec<char>,
}

impl Reader {
    pub fn new(
        detect: Cow<'static, [u8]>,
        read: Cow<'static, [u8]>,
        letters: &str,
    ) -> Result<Self, String> {
        let load = |data: Cow<'static, [u8]>| {
            Model::load(data.into_owned())
                .map_err(|e| format!("No se pudo preparar el reconocimiento de texto: {e}"))
        };
        Ok(Self {
            detect: load(detect)?,
            read: load(read)?,
            letters: letters.lines().filter_map(|l| l.chars().next()).collect(),
        })
    }

    /// Todas las palabras de una imagen, renglón por renglón. `progress` recibe la parte hecha,
    /// de 0 a 1, y devuelve `false` para interrumpir.
    pub fn words(
        &self,
        picture: &Picture,
        progress: &dyn Fn(f32) -> bool,
    ) -> Result<Vec<Word>, String> {
        let mut lines = self.lines(picture)?;
        let turn = self.orientation(picture, &lines)?;
        for line in &mut lines {
            *line = straighten(*line, turn);
        }
        sort(&mut lines);
        let mut out = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            // Encontrar los renglones lleva cerca de la quinta parte del tiempo.
            if !progress(0.2 + 0.8 * i as f32 / lines.len() as f32) {
                return Err(CANCELLED.into());
            }
            let read = self.read(picture, line)?;
            if read.confidence >= MIN_CONFIDENCE {
                out.extend(words(line, &read));
            }
        }
        Ok(out)
    }

    fn lines(&self, picture: &Picture) -> Result<Vec<Line>, String> {
        let (w, h) = (picture.width as f32, picture.height as f32);
        let scale = (DETECT_SIDE / w.max(h)).min(1.0);
        let round = |v: f32| ((v * scale / 32.0).round().max(1.0) * 32.0) as usize;
        let (width, height) = (round(w), round(h));
        let (sx, sy) = (w / width as f32, h / height as f32);
        // Los modelos se entrenaron con los colores en el orden azul, verde, rojo.
        const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
        const DEVIATION: [f32; 3] = [0.229, 0.224, 0.225];
        let n = sx.max(sy).ceil() as usize;
        let mut data = vec![0.0; 3 * width * height];
        for y in 0..height {
            for x in 0..width {
                let (px, py) = ((x as f32 + 0.5) * sx - 0.5, (y as f32 + 0.5) * sy - 0.5);
                let color = picture.area(px, py, [sx, 0.0], [0.0, sy], n);
                for c in 0..3 {
                    data[(c * height + y) * width + x] =
                        (color[2 - c] / 255.0 - MEAN[c]) / DEVIATION[c];
                }
            }
        }
        let map = run(&self.detect, [1, 3, height, width], data)?;
        let boxes = regions(&map, width, height);
        Ok(boxes
            .into_iter()
            .map(|l| Line {
                center: [l.center[0] * sx, l.center[1] * sy],
                width: l.width * sx,
                height: l.height * sy,
                ..l
            })
            .collect())
    }

    /// Cuartos de vuelta que hay que darle a la hoja para poder leerla.
    fn orientation(&self, picture: &Picture, lines: &[Line]) -> Result<usize, String> {
        let long = lines.iter().filter(|l| l.width.max(l.height) > 40.0);
        let mut long: Vec<Line> = long.copied().collect();
        let upright = |l: &Line| {
            let l = straighten(*l, 0);
            l.height > l.width * 1.5
        };
        let length = |l: &Line| l.width.max(l.height);
        let total: f32 = long.iter().map(length).sum();
        let vertical: f32 = long.iter().filter(|l| upright(l)).map(length).sum();
        let sideways = usize::from(vertical > total / 2.0);
        long.retain(|l| usize::from(upright(l)) == sideways);
        long.sort_by(|a, b| length(b).total_cmp(&length(a)));
        let mut scores = [0.0; 2];
        for line in long.iter().take(SAMPLE) {
            for (i, score) in scores.iter_mut().enumerate() {
                let line = straighten(*line, sideways + i * 2);
                let read = self.read(picture, &line)?;
                *score += read.confidence * read.letters.len() as f32;
            }
        }
        // Ante la duda, como está.
        let flipped = scores[1] > scores[0] * 1.15;
        Ok(sideways + if flipped { 2 } else { 0 })
    }

    fn read(&self, picture: &Picture, line: &Line) -> Result<Reading, String> {
        let scale = line.height / LINE_HEIGHT as f32;
        let steps = (line.width / scale / 8.0).ceil() as usize;
        let width = (steps * 8).clamp(16, MAX_LINE_WIDTH);
        let across = line.width / width as f32;
        let [ux, uy] = line.along;
        let (step_x, step_y) = ([ux * across, uy * across], [-uy * scale, ux * scale]);
        let n = scale.max(across).ceil().max(1.0) as usize;
        let mut data = vec![0.0; 3 * width * LINE_HEIGHT];
        for y in 0..LINE_HEIGHT {
            for x in 0..width {
                let a = (x as f32 + 0.5) * across - line.width / 2.0;
                let b = (y as f32 + 0.5) * scale - line.height / 2.0;
                let [px, py] = line.point(a, b);
                let color = picture.area(px - 0.5, py - 0.5, step_x, step_y, n);
                for c in 0..3 {
                    data[(c * LINE_HEIGHT + y) * width + x] = color[2 - c] / 127.5 - 1.0;
                }
            }
        }
        let output = run(&self.read, [1, 3, LINE_HEIGHT, width], data)?;
        Ok(self.decode(&output))
    }

    /// Para cada franja del renglón, el modelo dice qué letra ve (0 es ninguna). Una letra que
    /// ocupa varias franjas seguidas es una sola.
    fn decode(&self, output: &[f32]) -> Reading {
        let classes = self.letters.len() + 2;
        let steps = output.len() / classes;
        let mut letters: Vec<(char, f32)> = Vec::new();
        let (mut sum, mut last) = (0.0, 0);
        for (t, scores) in output.chunks_exact(classes).enumerate() {
            let best = scores.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1));
            let (class, &score) = best.unwrap_or((0, &0.0));
            if class != 0 && class != last {
                let c = self.letters.get(class - 1).copied().unwrap_or(' ');
                letters.push((c, (t as f32 + 0.5) / steps as f32));
                sum += score;
            }
            last = class;
        }
        Reading {
            confidence: sum / letters.len().max(1) as f32,
            letters,
        }
    }
}

/// Lo que se leyó en un renglón: cada letra y a qué altura de él está (de 0 a 1).
struct Reading {
    letters: Vec<(char, f32)>,
    confidence: f32,
}

fn run(model: &Model, shape: [usize; 4], data: Vec<f32>) -> Result<Vec<f32>, String> {
    let failed = |e: &dyn std::fmt::Display| format!("No se pudo reconocer el texto: {e}");
    let input = NdTensor::from_data(shape, data);
    let output = model
        .run_one(input.view().into(), None)
        .map_err(|e| failed(&e))?;
    let output: rten_tensor::Tensor<f32> = output.try_into().map_err(|_| failed(&"formato"))?;
    Ok(output.to_vec())
}

/// Deja el renglón de izquierda a derecha, y le da los cuartos de vuelta pedidos.
fn straighten(line: Line, turn: usize) -> Line {
    let mut line = line;
    for _ in 0..4 {
        // La dirección que está a menos de 45 grados de la horizontal.
        if line.along[0] >= line.along[1].abs() {
            break;
        }
        line = line.turned(1);
    }
    line.turned(turn)
}

/// Ordena los renglones como se leen: de arriba hacia abajo, y columna por columna.
fn sort(lines: &mut Vec<Line>) {
    let Some(first) = lines.first() else { return };
    let [ux, uy] = first.along;
    let boxes: Vec<Block> = lines
        .iter()
        .map(|&line| {
            let across = line.center[0] * ux + line.center[1] * uy;
            let down = line.center[1] * ux - line.center[0] * uy;
            Block {
                line,
                x: (across - line.width / 2.0, across + line.width / 2.0),
                y: (down - line.height / 2.0, down + line.height / 2.0),
            }
        })
        .collect();
    lines.clear();
    split(boxes, lines, 0);
}

/// Renglón con su lugar en la hoja derecha.
#[derive(Clone, Copy)]
struct Block {
    line: Line,
    x: (f32, f32),
    y: (f32, f32),
}

/// Espacios en blanco que atraviesan un grupo de renglones: el lugar y el ancho de cada uno.
fn gaps(blocks: &[Block], side: fn(&Block) -> (f32, f32)) -> Vec<(f32, f32)> {
    let mut ranges: Vec<(f32, f32)> = blocks.iter().map(side).collect();
    ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut end = f32::MAX;
    let mut out = Vec::new();
    for (from, to) in ranges {
        if from > end {
            out.push(((from + end) / 2.0, from - end));
        }
        end = if end == f32::MAX { to } else { end.max(to) };
    }
    out
}

/// Separa primero en columnas y, si no hay, por el espacio más grande entre renglones.
fn split(mut blocks: Vec<Block>, out: &mut Vec<Line>, depth: usize) {
    /// En una tabla los renglones son cortos: ahí se lee fila por fila.
    const COLUMN: f32 = 8.0;
    if blocks.len() > 1 && depth < 200 {
        let is_column = |part: &[Block]| {
            let wide = |b: &&Block| b.line.width > b.line.height * COLUMN;
            part.len() >= 3 && part.iter().filter(wide).count() * 2 > part.len()
        };
        for (at, _) in gaps(&blocks, |b| b.x) {
            let (left, right): (Vec<_>, Vec<_>) =
                blocks.iter().partition(|b| (b.x.0 + b.x.1) / 2.0 < at);
            if is_column(&left) && is_column(&right) {
                split(left, out, depth + 1);
                split(right, out, depth + 1);
                return;
            }
        }
        // Un título ocupa todo el ancho: hay que apartarlo para que se vean las columnas.
        let widest = gaps(&blocks, |b| b.y)
            .into_iter()
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((at, _)) = widest {
            let (top, bottom): (Vec<_>, Vec<_>) =
                blocks.iter().partition(|b| (b.y.0 + b.y.1) / 2.0 < at);
            split(top, out, depth + 1);
            split(bottom, out, depth + 1);
            return;
        }
    }
    rows(&mut blocks);
    out.extend(blocks.iter().map(|b| b.line));
}

/// De arriba hacia abajo y, lo que está a la misma altura, de izquierda a derecha.
fn rows(blocks: &mut [Block]) {
    let middle = |b: &Block| (b.y.0 + b.y.1) / 2.0;
    blocks.sort_by(|a, b| middle(a).total_cmp(&middle(b)));
    let mut start = 0;
    while start < blocks.len() {
        let first = blocks[start];
        let height = |b: &Block| b.line.height;
        let same = blocks[start..].iter();
        let same = same
            .take_while(|b| middle(b) - middle(&first) < height(&first).min(height(b)) * 0.5)
            .count();
        let end = start + same.max(1);
        blocks[start..end].sort_by(|a, b| a.x.0.total_cmp(&b.x.0));
        start = end;
    }
}

/// Separa el renglón en palabras y calcula dónde está cada una.
fn words(line: &Line, read: &Reading) -> Vec<Word> {
    let letters = &read.letters;
    let count = letters.len();
    let pitch = 1.0 / count.max(1) as f32;
    let middle = |i: usize| (letters[i].1 + letters[i + 1].1) / 2.0;
    // El rectángulo del renglón deja un margen alrededor de las letras.
    let height = line.height * 0.72;
    let baseline = line.height * 0.24;
    let mut out: Vec<Word> = Vec::new();
    let mut i = 0;
    while i < count {
        if letters[i].0.is_whitespace() {
            i += 1;
            continue;
        }
        let rest = letters[i..].iter();
        let end = i + rest.take_while(|(c, _)| !c.is_whitespace()).count();
        let near = |a: f32, b: f32| (a - b).abs().min(pitch * 0.6);
        let from = if i == 0 {
            letters[0].1 - pitch * 0.5
        } else {
            letters[i].1 - near(letters[i].1, middle(i - 1))
        };
        let to = if end == count {
            letters[end - 1].1 + pitch * 0.5
        } else {
            letters[end - 1].1 + near(middle(end - 1), letters[end - 1].1)
        };
        let (from, to) = (from.clamp(0.0, 1.0), to.clamp(0.0, 1.0));
        out.push(Word {
            text: letters[i..end].iter().map(|l| l.0).collect(),
            start: line.point((from - 0.5) * line.width, baseline),
            along: line.along,
            width: ((to - from) * line.width).max(1.0),
            height,
            ends_line: false,
        });
        i = end;
    }
    if let Some(last) = out.last_mut() {
        last.ends_line = true;
    }
    out
}

/// Zonas con texto en el mapa que da el modelo, como rectángulos.
fn regions(map: &[f32], width: usize, height: usize) -> Vec<Line> {
    const THRESHOLD: f32 = 0.3;
    /// El modelo marca el centro de los renglones: hay que agrandarlos para que entren enteros.
    const GROW: f32 = 1.6;
    let mut seen = vec![false; map.len()];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..map.len() {
        if seen[start] || map[start] <= THRESHOLD {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let (mut sum, mut count) = (0.0, 0);
        // Los extremos de cada fila alcanzan para saber el contorno.
        let mut rows: std::collections::BTreeMap<usize, (usize, usize)> = Default::default();
        while let Some(i) = stack.pop() {
            let (x, y) = (i % width, i / width);
            sum += map[i];
            count += 1;
            let row = rows.entry(y).or_insert((x, x));
            *row = (row.0.min(x), row.1.max(x));
            for ny in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                    let n = ny * width + nx;
                    if !seen[n] && map[n] > THRESHOLD {
                        seen[n] = true;
                        stack.push(n);
                    }
                }
            }
        }
        if count < 12 || sum / (count as f32) < MIN_SCORE {
            continue;
        }
        let points: Vec<[f32; 2]> = rows
            .iter()
            .flat_map(|(&y, &(a, b))| {
                let (y, a, b) = (y as f32, a as f32, b as f32);
                [[a, y], [a, y + 1.0], [b + 1.0, y], [b + 1.0, y + 1.0]]
            })
            .collect();
        let mut line = smallest_rect(&points);
        let grow = line.width * line.height * GROW / (2.0 * (line.width + line.height));
        line.width += grow * 2.0;
        line.height += grow * 2.0;
        out.push(line);
    }
    out
}

/// El rectángulo más chico, inclinado o no, que contiene todos los puntos.
fn smallest_rect(points: &[[f32; 2]]) -> Line {
    let hull = hull(points);
    let mut best: Option<Line> = None;
    for (i, a) in hull.iter().enumerate() {
        let b = hull[(i + 1) % hull.len()];
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let length = dx.hypot(dy);
        if length < 1e-3 {
            continue;
        }
        let u = [dx / length, dy / length];
        let range = |v: [f32; 2]| {
            let values = hull.iter().map(|p| p[0] * v[0] + p[1] * v[1]);
            values.fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p), hi.max(p)))
        };
        let v = [-u[1], u[0]];
        let ((a0, a1), (b0, b1)) = (range(u), range(v));
        let (width, height) = (a1 - a0, b1 - b0);
        if best.is_none_or(|l| width * height < l.width * l.height) {
            let (a, b) = ((a0 + a1) / 2.0, (b0 + b1) / 2.0);
            best = Some(Line {
                center: [u[0] * a + v[0] * b, u[1] * a + v[1] * b],
                along: u,
                width,
                height,
            });
        }
    }
    best.unwrap_or(Line {
        center: points.first().copied().unwrap_or_default(),
        along: [1.0, 0.0],
        width: 1.0,
        height: 1.0,
    })
}

/// Contorno convexo.
fn hull(points: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut sorted = points.to_vec();
    sorted.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    let half = |points: &mut dyn Iterator<Item = [f32; 2]>| {
        let mut out: Vec<[f32; 2]> = Vec::new();
        for p in points {
            while let [.., a, b] = out[..]
                && (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) <= 0.0
            {
                out.pop();
            }
            out.push(p);
        }
        out.pop();
        out
    };
    let mut out = half(&mut sorted.iter().copied());
    out.extend(half(&mut sorted.iter().rev().copied()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(x: f32, y: f32, width: f32) -> Line {
        Line {
            center: [x + width / 2.0, y],
            along: [1.0, 0.0],
            width,
            height: 20.0,
        }
    }

    #[test]
    fn el_rectangulo_sigue_la_inclinacion() {
        let u = [0.96, 0.28];
        let corner = |a: f32, b: f32| [u[0] * a - u[1] * b, u[1] * a + u[0] * b];
        let points = [
            corner(0.0, 0.0),
            corner(100.0, 0.0),
            corner(100.0, 10.0),
            corner(0.0, 10.0),
            corner(50.0, 5.0),
        ];
        let line = straighten(smallest_rect(&points), 0);
        assert!((line.width - 100.0).abs() < 0.1 && (line.height - 10.0).abs() < 0.1);
        assert!((line.along[0] - 0.96).abs() < 0.01 && (line.along[1] - 0.28).abs() < 0.01);
        // De costado, el ancho y el alto se cambian.
        assert!((line.turned(1).width - 10.0).abs() < 0.1);
    }

    #[test]
    fn lee_las_columnas_una_por_una() {
        let mut lines = vec![line(300.0, 100.0, 220.0), line(20.0, 10.0, 500.0)];
        for i in 0..4 {
            let y = 100.0 + i as f32 * 25.0;
            lines.push(line(20.0, y + 3.0, 230.0));
            if i > 0 {
                lines.push(line(300.0, y, 220.0));
            }
        }
        sort(&mut lines);
        let x: Vec<f32> = lines.iter().map(|l| l.center[0] - l.width / 2.0).collect();
        assert_eq!(
            x,
            [20.0, 20.0, 20.0, 20.0, 20.0, 300.0, 300.0, 300.0, 300.0]
        );
        // Una tabla, en cambio, se lee por filas.
        let mut cells: Vec<Line> = (0..8)
            .map(|i| line((i % 2) as f32 * 200.0, (i / 2) as f32 * 30.0, 60.0))
            .collect();
        cells.reverse();
        sort(&mut cells);
        assert!(
            cells
                .chunks(2)
                .all(|row| row[0].center[0] < row[1].center[0])
        );
    }

    #[test]
    fn separa_las_palabras() {
        let read = Reading {
            letters: "ab cd".chars().zip([0.1, 0.3, 0.5, 0.7, 0.9]).collect(),
            confidence: 1.0,
        };
        let found = words(&line(0.0, 50.0, 100.0), &read);
        let texts: Vec<&str> = found.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, ["ab", "cd"]);
        assert!((found[0].start[0], found[1].start[0]) == (0.0, 60.0));
        assert!(!found[0].ends_line && found[1].ends_line);
    }
}
