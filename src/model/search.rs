//! Búsqueda dentro del documento: ignora mayúsculas, acentos y cortes de renglón.

use super::pdf::text::PageChar;
use std::collections::BTreeMap;
use std::ops::Range;
use unicode_normalization::UnicodeNormalization;

#[derive(Default)]
pub struct Search {
    /// Lo que se ve en el campo de texto.
    pub input: String,
    /// Consulta activa, ya simplificada.
    query: Vec<char>,
    /// Coincidencias por página, como rangos de caracteres.
    pub matches: BTreeMap<usize, Vec<Range<usize>>>,
    /// Coincidencia actual: página y número dentro de ella.
    pub current: Option<(usize, usize)>,
    /// Página desde la que falta saltar a la primera coincidencia.
    pub pending_from: Option<usize>,
}

impl Search {
    /// Cambia la consulta. Devuelve `true` si hay algo nuevo que buscar.
    pub fn set_query(&mut self, text: &str, from_page: usize) -> bool {
        let query = normalize_query(text);
        if query == self.query {
            return false;
        }
        self.query = query;
        self.matches.clear();
        self.current = None;
        self.pending_from = (!self.query.is_empty()).then_some(from_page);
        !self.query.is_empty()
    }

    /// Olvida lo encontrado, para volver a buscar lo mismo.
    pub fn restart(&mut self) {
        self.matches.clear();
        self.current = None;
        self.pending_from = None;
    }

    pub fn is_active(&self) -> bool {
        !self.query.is_empty()
    }

    pub fn add_page(&mut self, page: usize, chars: &[PageChar]) {
        let found = find(chars, &self.query);
        if !found.is_empty() {
            self.matches.insert(page, found);
        }
    }

    pub fn total(&self) -> usize {
        self.matches.values().map(Vec::len).sum()
    }

    /// Número de orden de la coincidencia actual (desde 1).
    pub fn current_number(&self) -> Option<usize> {
        let (page, i) = self.current?;
        let before: usize = self.matches.range(..page).map(|(_, m)| m.len()).sum();
        Some(before + i + 1)
    }

    pub fn current_range(&self) -> Option<(usize, Range<usize>)> {
        let (page, i) = self.current?;
        Some((page, self.matches.get(&page)?.get(i)?.clone()))
    }

    /// Avanza o retrocede, dando la vuelta al llegar al final.
    pub fn step(&mut self, forward: bool, from_page: usize) {
        let first = self.matches.keys().next().map(|&p| (p, 0));
        let last = self
            .matches
            .iter()
            .next_back()
            .map(|(&p, m)| (p, m.len() - 1));
        self.pending_from = None;
        self.current = match (self.current, forward) {
            (None, _) => {
                let next = self.matches.range(from_page..).next().map(|(&p, _)| (p, 0));
                next.or(first)
            }
            (Some((page, i)), true) => {
                if self.matches.get(&page).is_some_and(|m| i + 1 < m.len()) {
                    Some((page, i + 1))
                } else {
                    let next = self.matches.range(page + 1..).next().map(|(&p, _)| (p, 0));
                    next.or(first)
                }
            }
            (Some((page, i)), false) => {
                if i > 0 {
                    Some((page, i - 1))
                } else {
                    let previous = self.matches.range(..page).next_back();
                    previous.map(|(&p, m)| (p, m.len() - 1)).or(last)
                }
            }
        };
    }

    /// Salta a la primera coincidencia desde la página inicial, si ya se puede saber
    /// cuál es. `loaded` indica qué páginas tienen el texto extraído.
    pub fn try_first_jump(&mut self, pages: usize, loaded: impl Fn(usize) -> bool) -> bool {
        let Some(from) = self.pending_from else {
            return false;
        };
        for page in (from..pages).chain(0..from) {
            if !loaded(page) {
                return false; // todavía no se sabe
            }
            if self.matches.contains_key(&page) {
                self.current = Some((page, 0));
                self.pending_from = None;
                return true;
            }
        }
        self.pending_from = None;
        false
    }
}

/// Una coincidencia con las palabras que la rodean, para mostrarla en una lista.
pub struct Context {
    pub before: String,
    pub found: String,
    pub after: String,
}

/// Arma el contexto de una coincidencia, en un solo renglón.
pub fn context(chars: &[PageChar], range: Range<usize>) -> Context {
    const BEFORE: usize = 24;
    const AFTER: usize = 70;
    let line = |chars: &[PageChar]| {
        let mut out = String::new();
        for ch in chars {
            if ch.c == '\n' && out.ends_with('-') {
                out.pop();
            } else if !ch.c.is_whitespace() {
                out.push(ch.c);
            } else if !out.ends_with(' ') {
                out.push(' ');
            }
        }
        out
    };
    let is_space = |i: &usize| chars[*i].c.is_whitespace();
    // Que no empiece ni termine en medio de una palabra.
    let mut start = range.start.saturating_sub(BEFORE);
    if start > 0 {
        start = (start..range.start)
            .find(is_space)
            .map_or(range.start, |i| i + 1);
    }
    let mut end = (range.end + AFTER).min(chars.len());
    if end < chars.len() {
        end = (range.end..end).rev().find(is_space).unwrap_or(range.end);
    }
    let mark = |cut: bool| if cut { "…" } else { "" };
    let before = line(&chars[start..range.start]);
    let after = line(&chars[range.end..end]);
    Context {
        before: format!("{}{}", mark(start > 0), before.trim_start()),
        found: line(&chars[range]),
        after: format!("{}{}", after.trim_end(), mark(end < chars.len())),
    }
}

/// Minúscula y sin acentos. Devuelve un solo carácter para conservar las posiciones.
fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let base = std::iter::once(c).nfd().next().unwrap_or(c);
    match base {
        '‘' | '’' => '\'',
        '“' | '”' => '"',
        '‐' | '‑' | '–' | '—' => '-',
        _ => base.to_lowercase().next().unwrap_or(base),
    }
}

fn normalize_query(text: &str) -> Vec<char> {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").nfkc().map(fold).collect()
}

fn find(chars: &[PageChar], query: &[char]) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    // Texto simplificado y, para cada carácter, su posición original.
    let mut text: Vec<char> = Vec::with_capacity(chars.len());
    let mut origin: Vec<usize> = Vec::with_capacity(chars.len());
    for (i, ch) in chars.iter().enumerate() {
        let c = if ch.c.is_whitespace() {
            ' '
        } else {
            fold(ch.c)
        };
        if c == ' ' && text.last().is_none_or(|&l| l == ' ') {
            continue;
        }
        // Palabra cortada al final del renglón: "ejem-\nplo" se busca como "ejemplo".
        if ch.c == '\n' && text.last() == Some(&'-') {
            text.pop();
            origin.pop();
            continue;
        }
        text.push(c);
        origin.push(i);
    }

    let mut out = Vec::new();
    let mut i = 0;
    while i + query.len() <= text.len() {
        if text[i..i + query.len()] == *query {
            out.push(origin[i]..origin[i + query.len() - 1] + 1);
            i += query.len();
        } else {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(text: &str) -> Vec<PageChar> {
        text.chars()
            .map(|c| PageChar {
                c,
                rect: [0.0, 0.0, 1.0, 1.0],
            })
            .collect()
    }

    fn search(text: &str, query: &str) -> Vec<Range<usize>> {
        find(&page(text), &normalize_query(query))
    }

    #[test]
    fn ignora_acentos_y_mayusculas() {
        assert_eq!(search("Función de TRANSFERENCIA", "funcion"), vec![0..7]);
        assert_eq!(search("el ano y el AÑO", "año").len(), 2);
    }

    #[test]
    fn cruza_renglones_y_palabras_cortadas() {
        assert_eq!(
            search("control\nde  procesos", "control de procesos").len(),
            1
        );
        assert_eq!(search("un ejem-\nplo", "ejemplo"), vec![3..12]);
    }

    #[test]
    fn muestra_el_contexto() {
        let text = "Primero viene una introducción larga y el lazo de con-\ntrol cerrado, que \
                    corrige el error medido en la salida del proceso con el tiempo muerto.";
        let chars = page(text);
        let found = find(&chars, &normalize_query("control")).remove(0);
        let c = context(&chars, found);
        assert_eq!(c.before, "…larga y el lazo de ");
        assert_eq!(c.found, "control");
        assert!(c.after.starts_with(" cerrado, que corrige") && c.after.ends_with('…'));
        let c = context(&page("uno dos"), 4..7);
        assert_eq!((&*c.before, &*c.after), ("uno ", ""));
    }

    #[test]
    fn recorre_y_da_la_vuelta() {
        let mut s = Search::default();
        assert!(s.set_query("a", 1));
        s.add_page(0, &page("a a"));
        s.add_page(2, &page("a"));
        assert!(!s.try_first_jump(3, |p| p == 0));
        assert!(s.try_first_jump(3, |_| true));
        assert_eq!((s.current, s.current_number()), (Some((2, 0)), Some(3)));
        s.step(true, 0);
        assert_eq!(s.current, Some((0, 0)));
        s.step(false, 0);
        assert_eq!(s.current, Some((2, 0)));
        s.step(false, 0);
        assert_eq!(s.current, Some((0, 1)));
    }
}
