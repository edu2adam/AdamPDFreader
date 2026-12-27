//! Comparar dos documentos: qué texto se quitó, se agregó o cambió, y qué dibujos son
//! distintos.

use super::pdf::Document;
use super::pdf::redact::{differs, picture};
use super::pdf::rewrite::CANCELLED;
use super::pdf::text::PageText;
use eframe::egui::Id;
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Con documentos enormes y muy distintos, buscar la mejor comparación posible no termina
/// nunca: pasado este tiempo se da una aproximada.
const PATIENCE: Duration = Duration::from_secs(20);
const LOOK_DPI: f32 = 60.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Removed,
    Added,
    Changed,
    /// El texto es igual, pero algo se ve distinto.
    Look,
}

/// Lugar de un cambio en uno de los documentos.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spot {
    /// Dónde mostrarlo, aunque acá no haya nada (por ejemplo, donde falta un párrafo).
    pub page: usize,
    pub y: f32,
    pub rects: Vec<(usize, [f32; 4])>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub kind: ChangeKind,
    pub old: Spot,
    pub new: Spot,
}

/// Resultado, visto desde uno de los dos documentos.
#[derive(Clone)]
pub struct Comparison {
    pub other: Id,
    pub other_name: String,
    /// Este documento es la versión nueva.
    pub is_new: bool,
    pub changes: Arc<Vec<Change>>,
    pub current: Option<usize>,
    /// Hay páginas sin texto: solo se pudo comparar cómo se ven.
    pub without_text: bool,
}

impl Comparison {
    /// El lugar de un cambio en este documento.
    pub fn spot<'a>(&self, change: &'a Change) -> &'a Spot {
        if self.is_new {
            &change.new
        } else {
            &change.old
        }
    }
}

struct Word {
    text: String,
    page: usize,
    rects: Vec<[f32; 4]>,
}

/// Palabras de una página. Una cortada al final del renglón cuenta como una sola.
fn words(text: &PageText, page: usize, out: &mut Vec<Word>) {
    let mut current: Option<Word> = None;
    let mut chars = text.chars.iter().peekable();
    while let Some(ch) = chars.next() {
        if !ch.c.is_whitespace() {
            let word = current.get_or_insert_with(|| Word {
                text: String::new(),
                page,
                rects: Vec::new(),
            });
            word.text.push(ch.c);
            match word.rects.last_mut() {
                Some(r) if (r[1] - ch.rect[1]).abs() < (r[3] - r[1]) * 0.5 => {
                    let c = ch.rect;
                    *r = [
                        r[0].min(c[0]),
                        r[1].min(c[1]),
                        r[2].max(c[2]),
                        r[3].max(c[3]),
                    ];
                }
                _ => word.rects.push(ch.rect),
            }
            continue;
        }
        let follows = chars.peek().is_some_and(|next| next.c.is_lowercase());
        if ch.c == '\n'
            && follows
            && let Some(word) = &mut current
            && word.text.chars().count() > 2
            && word.text.ends_with('-')
        {
            word.text.pop();
            continue;
        }
        out.extend(current.take());
    }
    out.extend(current);
}

fn read(
    doc: &Document,
    step: &mut dyn FnMut() -> Result<(), String>,
) -> Result<(Vec<Word>, Vec<bool>), String> {
    let mut out = Vec::new();
    let mut has_text = Vec::new();
    for page in 0..doc.page_count() {
        step()?;
        let before = out.len();
        words(&PageText::extract(doc, page), page, &mut out);
        has_text.push(out.len() > before);
    }
    Ok((out, has_text))
}

/// Junta las palabras de un tramo. Si no hay, señala dónde estarían.
fn spot(words: &[Word], from: usize, to: usize) -> Spot {
    let part = &words[from..to];
    let texts: Vec<&str> = part.iter().map(|w| w.text.as_str()).collect();
    let mut rects: Vec<(usize, [f32; 4])> = Vec::new();
    for word in part {
        for &r in &word.rects {
            match rects.last_mut() {
                // La palabra que sigue en el mismo renglón.
                Some((page, last))
                    if *page == word.page
                        && (last[1] - r[1]).abs() < (last[3] - last[1]) * 0.4
                        && r[0] >= last[0]
                        && r[0] - last[2] < (last[3] - last[1]) * 2.0 =>
                {
                    *last = [
                        last[0],
                        last[1].min(r[1]),
                        last[2].max(r[2]),
                        last[3].max(r[3]),
                    ];
                }
                _ => rects.push((word.page, r)),
            }
        }
    }
    // Lo que falta estaba después de la palabra anterior.
    let near = part
        .first()
        .or_else(|| words.get(from.wrapping_sub(1)))
        .or_else(|| words.get(from));
    Spot {
        page: near.map_or(0, |w| w.page),
        y: near.and_then(|w| w.rects.first()).map_or(0.0, |r| r[1]),
        rects,
        text: texts.join(" "),
    }
}

/// Lista de cambios, y si hay páginas que no tienen texto.
pub fn compare(
    old: &Document,
    new: &Document,
    progress: &dyn Fn(usize, usize) -> bool,
) -> Result<(Vec<Change>, bool), String> {
    let total = old.page_count() + new.page_count() + old.page_count().min(new.page_count());
    let mut done = 0;
    let mut step = || {
        done += 1;
        progress(done - 1, total)
            .then_some(())
            .ok_or_else(|| CANCELLED.to_owned())
    };
    let (a, a_text) = read(old, &mut step)?;
    let (b, b_text) = read(new, &mut step)?;

    // Comparar números es mucho más rápido que comparar palabras.
    let mut table: HashMap<&str, u32> = HashMap::new();
    let all: Vec<u32> = (a.iter().chain(&b))
        .map(|word| {
            let next = table.len() as u32;
            *table.entry(&word.text).or_insert(next)
        })
        .collect();
    let (left, right) = all.split_at(a.len());
    let limit = Some(Instant::now() + PATIENCE);
    let ops = capture_diff_slices_deadline(Algorithm::Myers, left, right, limit);

    // Tramos distintos: de cuál a cuál palabra en cada documento.
    let mut parts: Vec<[usize; 4]> = Vec::new();
    // Páginas que se corresponden, y cuántas palabras iguales tienen en el mismo lugar.
    let mut pairs: HashMap<(usize, usize), usize> = HashMap::new();
    for op in &ops {
        if let DiffOp::Equal {
            old_index,
            new_index,
            len,
        } = *op
        {
            for (x, y) in a[old_index..old_index + len].iter().zip(&b[new_index..]) {
                let near = x.rects[0].iter().zip(&y.rects[0]);
                if near.clone().all(|(p, q)| (p - q).abs() < 2.0) {
                    *pairs.entry((x.page, y.page)).or_default() += 1;
                }
            }
            continue;
        }
        let (old, new) = (op.old_range(), op.new_range());
        match parts.last_mut() {
            // Una sola palabra igual en el medio no alcanza para separar dos cambios.
            Some(last) if old.start - last[1] <= 1 && new.start - last[3] <= 1 => {
                (last[1], last[3]) = (old.end, new.end);
            }
            _ => parts.push([old.start, old.end, new.start, new.end]),
        }
    }
    let mut changes: Vec<Change> = parts
        .iter()
        .map(|&[a0, a1, b0, b1]| Change {
            kind: match (a0 < a1, b0 < b1) {
                (true, false) => ChangeKind::Removed,
                (false, true) => ChangeKind::Added,
                _ => ChangeKind::Changed,
            },
            old: spot(&a, a0, a1),
            new: spot(&b, b0, b1),
        })
        .collect();

    // Las páginas con el mismo texto en el mismo lugar se comparan además como dibujos.
    let count = |words: &[Word], page: usize| words.iter().filter(|w| w.page == page).count();
    for page in 0..old.page_count().min(new.page_count()) {
        step()?;
        let same = if a_text[page] {
            let best = pairs.iter().filter(|((p, _), _)| *p == page);
            let best = best.max_by_key(|(_, n)| **n).map(|((_, q), n)| (*q, *n));
            best.filter(|&(q, n)| n == count(&a, page) && n == count(&b, q))
                .map(|(q, _)| q)
        } else {
            (!b_text[page]).then_some(page)
        };
        if let Some(other) = same {
            changes.extend(looks(old, page, new, other));
        }
    }
    changes.sort_by(|x, y| {
        let page = x.new.page.cmp(&y.new.page);
        page.then(x.new.y.total_cmp(&y.new.y))
    });
    let without_text = a_text.iter().chain(&b_text).any(|has| !has);
    Ok((changes, without_text))
}

/// Partes de dos páginas que se ven distintas.
fn looks(old: &Document, page: usize, new: &Document, other: usize) -> Vec<Change> {
    /// Lado de los cuadrados en los que se divide la página, en píxeles.
    const CELL: usize = 10;
    let (w, h, before) = picture(old, page, LOOK_DPI);
    let (w2, h2, after) = picture(new, other, LOOK_DPI);
    let change = |rect: [f32; 4]| {
        let spot = |page| Spot {
            page,
            y: rect[1],
            rects: vec![(page, rect)],
            text: String::new(),
        };
        Change {
            kind: ChangeKind::Look,
            old: spot(page),
            new: spot(other),
        }
    };
    if (w, h) != (w2, h2) {
        let (width, height) = new.sizes[other];
        return vec![change([0.0, 0.0, width, height])];
    }
    let (columns, rows) = (w.div_ceil(CELL), h.div_ceil(CELL));
    let mut cells = vec![0; columns * rows];
    for y in 0..h {
        for x in 0..w {
            if differs(&before, &after, w, h, x, y) {
                cells[y / CELL * columns + x / CELL] += 1;
            }
        }
    }
    // Los cuadrados vecinos son un solo cambio.
    let scale = old.sizes[page].0 / w as f32 * CELL as f32;
    let mut out = Vec::new();
    for start in 0..cells.len() {
        if cells[start] < 2 {
            continue;
        }
        let mut area = [columns, rows, 0, 0];
        let mut stack = vec![start];
        cells[start] = 0;
        while let Some(i) = stack.pop() {
            let (x, y) = (i % columns, i / columns);
            area = [
                area[0].min(x),
                area[1].min(y),
                area[2].max(x + 1),
                area[3].max(y + 1),
            ];
            for ny in y.saturating_sub(2)..(y + 3).min(rows) {
                for nx in x.saturating_sub(2)..(x + 3).min(columns) {
                    if std::mem::take(&mut cells[ny * columns + nx]) > 0 {
                        stack.push(ny * columns + nx);
                    }
                }
            }
        }
        out.push(change(area.map(|v| v as f32 * scale)));
    }
    out
}
