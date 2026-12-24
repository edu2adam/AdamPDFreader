//! Lectura en voz alta: qué decir y en qué orden. Hablar es tarea de `platform`.

use super::pdf::text::PageChar;
use super::selection::Selection;
use eframe::egui::Id;
use std::ops::Range;

/// Velocidades entre las que se puede elegir; 1 es la normal de la voz.
pub const MIN_RATE: f32 = 0.5;
pub const MAX_RATE: f32 = 3.0;
/// Largo a partir del cual una frase se parte, para que pausar y saltar sea ágil.
const LONG: usize = 320;
/// Qué se dice en lugar de una ecuación.
const FORMULA: &str = "fórmula";

/// Voz que ofrece el sistema.
#[derive(Clone, Debug, PartialEq)]
pub struct Voice {
    pub id: String,
    pub name: String,
    /// Código del idioma, como `es` o `es-MX`.
    pub language: String,
}

impl Voice {
    pub fn speaks(&self, language: &str) -> bool {
        let base = self.language.split(['-', '_']).next().unwrap_or_default();
        base.eq_ignore_ascii_case(language)
    }
}

/// La voz a usar: la elegida por el usuario o, si no hay, una del idioma del documento.
pub fn choose_voice<'a>(voices: &'a [Voice], chosen: &str, language: &str) -> Option<&'a Voice> {
    voices
        .iter()
        .find(|v| !chosen.is_empty() && v.id == chosen)
        .or_else(|| voices.iter().find(|v| v.speaks(language)))
        .or_else(|| voices.first())
}

/// Parte de una página que se dice de una vez.
#[derive(Clone, Debug, PartialEq)]
pub struct Sentence {
    /// Lugar en el texto de la página, para resaltarla.
    pub range: Range<usize>,
    pub text: String,
}

/// Por dónde empezar en una página.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Start {
    First,
    Last,
    /// La primera que se ve si la vista empieza a esa altura.
    Below(f32),
    /// La que contiene esa letra.
    At(usize),
}

/// Lectura en curso.
pub struct Reading {
    pub document: Id,
    pub page: usize,
    /// Frases de la página; `None` mientras falta su texto.
    pub sentences: Option<Vec<Sentence>>,
    pub index: usize,
    pub start: Start,
    /// Si se pidió leer solo lo seleccionado.
    pub only: Option<Selection>,
    pub paused: bool,
    /// Ya se le pidió a la voz que diga la frase actual.
    pub speaking: bool,
    /// Última frase, por página y número, que se puso a la vista.
    pub followed: Option<(usize, usize)>,
    /// Ya se leyó algo, así que el documento tiene texto.
    pub started: bool,
}

impl Reading {
    pub fn new(document: Id, page: usize, start: Start, only: Option<Selection>) -> Self {
        Self {
            document,
            page,
            sentences: None,
            index: 0,
            start,
            only,
            paused: false,
            speaking: false,
            followed: None,
            started: false,
        }
    }

    pub fn current(&self) -> Option<&Sentence> {
        self.sentences.as_ref()?.get(self.index)
    }

    /// Va al principio o al final de otra página.
    pub fn turn_to(&mut self, page: usize, start: Start) {
        self.page = page;
        self.start = start;
        self.sentences = None;
        self.index = 0;
        self.speaking = false;
    }

    /// Recibe las frases de la página y se ubica en la que corresponde.
    pub fn load(&mut self, sentences: Vec<Sentence>, chars: &[PageChar]) {
        let bottom = |s: &Sentence| {
            let rects = chars[s.range.clone()].iter().filter(|c| !c.is_synthetic());
            rects.fold(0.0_f32, |y, c| y.max(c.rect[3]))
        };
        self.index = match self.start {
            Start::First => 0,
            Start::Last => sentences.len().saturating_sub(1),
            Start::Below(y) => (sentences.iter())
                .position(|s| bottom(s) > y + 4.0)
                .unwrap_or(sentences.len()),
            Start::At(i) => (sentences.iter())
                .position(|s| s.range.end > i)
                .unwrap_or(sentences.len()),
        };
        self.sentences = Some(sentences);
    }
}

// --- De la página a las frases -----------------------------------------------------------

struct Line {
    range: Range<usize>,
    text: String,
    top: f32,
    bottom: f32,
    /// Altura típica de sus letras.
    height: f32,
}

fn lines(chars: &[PageChar], limits: &Range<usize>) -> Vec<Line> {
    let mut out = Vec::new();
    let mut start = limits.start;
    while start < limits.end {
        let end = (start..limits.end)
            .find(|&i| chars[i].c == '\n')
            .unwrap_or(limits.end);
        let line = &chars[start..end];
        let mut heights: Vec<f32> = line
            .iter()
            .filter(|c| !c.is_synthetic() && !c.c.is_whitespace())
            .map(|c| c.rect[3] - c.rect[1])
            .collect();
        if !heights.is_empty() {
            heights.sort_by(f32::total_cmp);
            let real = || line.iter().filter(|c| !c.is_synthetic());
            out.push(Line {
                range: start..end,
                text: line.iter().map(|c| c.c).collect(),
                top: real().fold(f32::INFINITY, |y, c| y.min(c.rect[1])),
                bottom: real().fold(0.0, |y, c| y.max(c.rect[3])),
                height: heights[heights.len() / 2],
            });
        }
        start = end + 1;
    }
    out
}

/// Convierte el texto de una página en frases para leer.
///
/// `limits` es la parte pedida. `neighbors` son las páginas cercanas: lo que se repite
/// arriba o abajo en todas es un encabezado o un pie, y no se lee.
pub fn sentences(
    chars: &[PageChar],
    height: f32,
    limits: Range<usize>,
    neighbors: &[&[PageChar]],
) -> Vec<Sentence> {
    let lines = lines(chars, &limits);
    let repeated: Vec<(String, f32)> = neighbors
        .iter()
        .flat_map(|page| self::lines(page, &(0..page.len())))
        .filter(|l| in_margin(l, height))
        .map(|l| (without_numbers(&l.text), l.top))
        .collect();
    let is_furniture = |l: &Line| {
        if !in_margin(l, height) {
            return false;
        }
        let text = without_numbers(&l.text);
        is_page_number(&l.text)
            || (text.chars().filter(|c| c.is_alphabetic()).count() >= 3
                && repeated
                    .iter()
                    .any(|(other, top)| *other == text && (top - l.top).abs() < 6.0))
    };

    let mut out: Vec<Sentence> = Vec::new();
    // Párrafo que se está juntando: cada letra con su lugar en la página.
    let mut block: Vec<(char, usize)> = Vec::new();
    let mut previous: Option<&Line> = None;
    let formulas = formulas(&lines);
    for (line, is_formula) in lines.iter().zip(formulas) {
        if is_furniture(line) || is_equation_number(&line.text) {
            continue;
        }
        if is_formula {
            split(&mut block, &mut out);
            previous = None;
            match out.last_mut() {
                Some(last) if last.text == FORMULA => last.range.end = line.range.end,
                _ => out.push(Sentence {
                    range: line.range.clone(),
                    text: FORMULA.into(),
                }),
            }
            continue;
        }
        if let Some(before) = previous {
            let gap = line.top - before.bottom;
            let size = line.height.max(before.height);
            let resized = (line.height - before.height).abs() > size * 0.2;
            if gap > size * 0.8 || resized {
                split(&mut block, &mut out);
            }
        }
        previous = Some(line);

        // Une las palabras cortadas al final del renglón.
        while block.last().is_some_and(|(c, _)| *c == ' ') {
            block.pop();
        }
        let first = line.text.chars().find(|c| !c.is_whitespace());
        let cut = matches!(block[..], [.., (before, _), ('-' | '\u{AD}', _)]
            if before.is_alphabetic() && first.is_some_and(char::is_lowercase));
        if cut {
            block.pop();
        } else if !block.is_empty() {
            block.push((' ', line.range.start));
        }
        let letters = line.range.clone().map(|i| (chars[i].c, i));
        block.extend(letters.filter(|(c, _)| *c != '•' && *c != '▪'));
    }
    split(&mut block, &mut out);
    out
}

/// Parte un párrafo en frases y lo deja vacío.
fn split(block: &mut Vec<(char, usize)>, out: &mut Vec<Sentence>) {
    let block = std::mem::take(block);
    let mut start = 0;
    let mut i = 0;
    while i < block.len() {
        let ends = matches!(block[i].0, '.' | '!' | '?' | '…') && ends_sentence(&block, start, i);
        let length = i - start;
        let pause = length > LONG && matches!(block[i].0, ',' | ';' | ':');
        let forced = length > 2 * LONG && block[i].0 == ' ';
        if ends || pause || forced {
            // Las comillas y paréntesis que cierran van con la frase.
            while i + 1 < block.len() && matches!(block[i + 1].0, ')' | '"' | '”' | '»' | '’')
            {
                i += 1;
            }
            push(&block[start..=i], out);
            start = i + 1;
        }
        i += 1;
    }
    push(&block[start..], out);
}

fn push(part: &[(char, usize)], out: &mut Vec<Sentence>) {
    let mut text = String::new();
    let mut dots = 0;
    for &(c, _) in part {
        // Los puntos que unen un título con su página en un índice.
        dots = if c == '.' { dots + 1 } else { 0 };
        if dots == 4 {
            text.truncate(text.trim_end_matches(['.', ' ']).len());
            text.push(',');
        }
        if dots >= 4 || (c.is_whitespace() && (text.is_empty() || text.ends_with(' '))) {
            continue;
        }
        text.push(if c.is_whitespace() { ' ' } else { c });
    }
    let text = text.trim();
    if !text.chars().any(char::is_alphanumeric) {
        return;
    }
    let solid = |p: &&(char, usize)| !p.0.is_whitespace();
    let (Some(first), Some(last)) = (part.iter().find(solid), part.iter().rfind(solid)) else {
        return;
    };
    out.push(Sentence {
        range: first.1..last.1 + 1,
        text: text.to_owned(),
    });
}

/// ¿Ese punto termina la frase, o es de una abreviatura o un número?
fn ends_sentence(block: &[(char, usize)], start: usize, at: usize) -> bool {
    const SHORT: [&str; 28] = [
        "sr", "sra", "srta", "dr", "dra", "ing", "lic", "prof", "arq", "ud", "uds", "fig", "figs",
        "pág", "págs", "cap", "sec", "ec", "ecs", "núm", "nro", "vol", "ej", "vs", "mr", "mrs",
        "no", "eq",
    ];
    let mut next = at + 1;
    while next < block.len() && matches!(block[next].0, ')' | '"' | '”' | '»' | '’') {
        next += 1;
    }
    let Some(&(after, _)) = block.get(next) else {
        return true;
    };
    if !after.is_whitespace() {
        return false;
    }
    let following = block[next..].iter().find(|(c, _)| !c.is_whitespace());
    let Some(&(following, _)) = following else {
        return true;
    };
    // Una fila de puntos lleva de un título a su página: es todo una sola entrada.
    let leader = at >= start + 3 && block[at - 3..at].iter().all(|(c, _)| *c == '.');
    if following.is_lowercase() || leader {
        return false;
    }
    if block[at].0 != '.' {
        return true;
    }
    let mut word: Vec<char> = block[start..at]
        .iter()
        .rev()
        .map(|(c, _)| *c)
        .take_while(|c| c.is_alphanumeric())
        .collect();
    word.reverse();
    let word: String = word.into_iter().collect::<String>().to_lowercase();
    let initial = word.chars().count() == 1 && word.chars().all(char::is_alphabetic);
    let short = SHORT.contains(&word.as_str());
    // «Fig. 3» sigue; «el valor es no. 3» es raro, y «dijo que no. Después» termina.
    let number_word = matches!(word.as_str(), "no" | "sec" | "cap" | "ec");
    !(initial || short && (!number_word || following.is_ascii_digit()))
}

/// Cerca del borde de arriba o de abajo de la hoja.
fn in_margin(line: &Line, height: f32) -> bool {
    line.bottom < height * 0.12 || line.top > height * 0.88
}

fn without_numbers(text: &str) -> String {
    let kept: String = text
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_ascii_digit())
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// «12», «- 12 -», «Página 3 de 20», «xiv»…
fn is_page_number(text: &str) -> bool {
    let words: Vec<String> = text
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect();
    let number = |w: &String| w.chars().all(|c| c.is_ascii_digit());
    let roman = |w: &String| w.chars().all(|c| "ivxlc".contains(c));
    match &words[..] {
        [one] => number(one) || roman(one),
        _ => {
            words.iter().any(number)
                && words.iter().all(|w| {
                    number(w) || ["página", "pagina", "pág", "page", "de", "of"].contains(&&**w)
                })
        }
    }
}

/// Número de una ecuación, como «(3.12)», cuando quedó solo en su renglón.
fn is_equation_number(text: &str) -> bool {
    text.trim()
        .strip_prefix('(')
        .and_then(|t| t.strip_suffix(')'))
        .is_some_and(|t| {
            t.starts_with(|c: char| c.is_ascii_digit())
                && t.chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c == '-')
        })
}

/// Qué renglones son ecuaciones: tienen signos y casi ninguna palabra.
fn formulas(lines: &[Line]) -> Vec<bool> {
    let sure: Vec<bool> = lines.iter().map(|l| is_formula(&l.text)).collect();
    (0..lines.len())
        .map(|i| {
            // Un numerador o un exponente suelto, al lado de una ecuación.
            let near = i > 0 && sure[i - 1] || sure.get(i + 1) == Some(&true);
            let size = lines[i].text.chars().filter(|c| !c.is_whitespace()).count();
            sure[i] || near && size <= 4
        })
        .collect()
}

fn is_formula(text: &str) -> bool {
    const FUNCTIONS: [&str; 11] = [
        "sin", "sen", "cos", "tan", "log", "exp", "lim", "max", "min", "arg", "det",
    ];
    let is_math = |c: char| {
        "=+<>±×÷·∑∫∏√≤≥≠≈≡∂∞→⇒∈−^_{}|~∇∆′".contains(c)
            || ('α'..='ω').contains(&c)
            || ('Α'..='Ω').contains(&c)
            || ('\u{E000}'..='\u{F8FF}').contains(&c)
            || c == '\u{FFFD}'
    };
    let math = text.chars().filter(|&c| is_math(c)).count();
    let solid = text.chars().filter(|c| !c.is_whitespace()).count();
    let words: usize = text
        .split(|c: char| !c.is_alphabetic() || is_math(c))
        .filter(|w| w.chars().count() >= 3 && !FUNCTIONS.contains(&&*w.to_lowercase()))
        .map(|w| w.chars().count())
        .sum();
    math > 0 && solid >= 2 && words * 2 < solid
}

/// Idioma más probable, por sus palabras más comunes. Ante la duda, español.
pub fn guess_language(text: &str) -> &'static str {
    const COMMON: [(&str, &[&str]); 5] = [
        (
            "es",
            &[
                "el", "la", "los", "las", "de", "del", "que", "y", "en", "una", "un", "es", "por",
                "con", "para", "se",
            ],
        ),
        (
            "en",
            &[
                "the", "of", "and", "to", "in", "is", "that", "for", "with", "are", "this", "on",
                "by", "be",
            ],
        ),
        (
            "pt",
            &[
                "o", "a", "os", "as", "do", "da", "dos", "das", "que", "e", "em", "uma", "um",
                "não", "para", "com",
            ],
        ),
        (
            "fr",
            &[
                "le", "la", "les", "des", "du", "et", "que", "en", "une", "un", "est", "pour",
                "dans", "avec",
            ],
        ),
        (
            "it",
            &[
                "il", "lo", "gli", "di", "del", "della", "che", "e", "in", "una", "un", "è", "per",
                "con",
            ],
        ),
    ];
    let text = text.to_lowercase();
    let words: Vec<&str> = text.split(|c: char| !c.is_alphabetic()).collect();
    let mut best = ("es", 0);
    for (language, common) in COMMON {
        let count = words.iter().filter(|w| common.contains(*w)).count();
        if count > best.1 {
            best = (language, count);
        }
    }
    best.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Una página armada con renglones: altura, tamaño de letra y texto.
    fn page(lines: &[(f32, f32, &str)]) -> Vec<PageChar> {
        let mut out: Vec<PageChar> = Vec::new();
        for (i, &(y, size, text)) in lines.iter().enumerate() {
            if i > 0 {
                out.push(PageChar {
                    c: '\n',
                    rect: [0.0; 4],
                });
            }
            for (j, c) in text.chars().enumerate() {
                let x = 50.0 + j as f32 * size * 0.5;
                out.push(PageChar {
                    c,
                    rect: [x, y, x + size * 0.5, y + size],
                });
            }
        }
        out
    }

    fn read(lines: &[(f32, f32, &str)]) -> Vec<String> {
        let chars = page(lines);
        let all = sentences(&chars, 800.0, 0..chars.len(), &[]);
        all.into_iter().map(|s| s.text).collect()
    }

    #[test]
    fn une_renglones_y_separa_frases() {
        let text = read(&[
            (200.0, 10.0, "El sistema tiene un retar-"),
            (212.0, 10.0, "do puro. ¿Qué pasa si crece?"),
            (224.0, 10.0, "El Dr. Pérez midió 3.14 s, ver Fig. 2. Fin"),
        ]);
        assert_eq!(
            text,
            [
                "El sistema tiene un retardo puro.",
                "¿Qué pasa si crece?",
                "El Dr. Pérez midió 3.14 s, ver Fig. 2.",
                "Fin"
            ]
        );
    }

    #[test]
    fn los_titulos_y_parrafos_van_aparte() {
        let text = read(&[
            (200.0, 20.0, "Control PID"),
            (222.0, 10.0, "Es el más usado"),
            (260.0, 10.0, "otro párrafo"),
        ]);
        assert_eq!(text, ["Control PID", "Es el más usado", "otro párrafo"]);
    }

    #[test]
    fn las_ecuaciones_se_nombran() {
        let text = read(&[
            (200.0, 10.0, "La función de transferencia es"),
            (230.0, 10.0, "K"),
            (242.0, 10.0, "G(s) = e−θs"),
            (254.0, 10.0, "τs + 1"),
            (256.0, 10.0, "(3.12)"),
            (290.0, 10.0, "donde K = 2 es la ganancia."),
        ]);
        assert_eq!(
            text,
            [
                "La función de transferencia es",
                "fórmula",
                "donde K = 2 es la ganancia."
            ]
        );
    }

    #[test]
    fn no_lee_encabezados_ni_numeros_de_pagina() {
        let here = page(&[
            (20.0, 10.0, "Capítulo 3 · Sintonía"),
            (300.0, 10.0, "Hola."),
            (780.0, 10.0, "Página 41 de 200"),
        ]);
        let next = page(&[
            (20.0, 10.0, "Capítulo 3 · Sintonía"),
            (300.0, 10.0, "Chau."),
        ]);
        let read = sentences(&here, 800.0, 0..here.len(), &[&next]);
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].text, "Hola.");
        let range = read[0].range.clone();
        let covered: String = here[range].iter().map(|c| c.c).collect();
        assert_eq!(covered, "Hola.");
        // Lo mismo en el medio de la hoja sí se lee.
        assert_eq!(super::tests::read(&[(300.0, 10.0, "41")]), ["41"]);
    }

    #[test]
    fn indices_y_frases_largas() {
        assert_eq!(
            read(&[(200.0, 10.0, "Introducción ............ 7")]),
            ["Introducción, 7"]
        );
        let long = "palabra tras palabra, ".repeat(40);
        let parts = read(&[(200.0, 10.0, &long)]);
        assert!(parts.len() > 1 && parts.iter().all(|p| p.chars().count() < 2 * LONG));
    }

    #[test]
    fn empieza_donde_se_pide() {
        let chars = page(&[
            (100.0, 10.0, "Una."),
            (300.0, 10.0, "Dos."),
            (500.0, 10.0, "Tres."),
        ]);
        let all = sentences(&chars, 800.0, 0..chars.len(), &[]);
        for (start, expected) in [
            (Start::First, 0),
            (Start::Last, 2),
            (Start::Below(200.0), 1),
            (Start::Below(700.0), 3),
            (Start::At(6), 1),
        ] {
            let mut reading = Reading::new(Id::NULL, 0, start, None);
            reading.load(all.clone(), &chars);
            assert_eq!(reading.index, expected, "{start:?}");
        }
        // Solo una parte de la página.
        let part = sentences(&chars, 800.0, 5..9, &[]);
        assert_eq!(part.len(), 1);
        assert_eq!(part[0].text, "Dos.");
    }

    #[test]
    fn elige_idioma_y_voz() {
        assert_eq!(
            guess_language("La ganancia de los sistemas que se usan"),
            "es"
        );
        assert_eq!(
            guess_language("The gain of the system is used in this case"),
            "en"
        );
        assert_eq!(guess_language("123"), "es");
        let voice = |id: &str, language: &str| Voice {
            id: id.into(),
            name: id.into(),
            language: language.into(),
        };
        let voices = [
            voice("a", "en-US"),
            voice("b", "es_MX"),
            voice("c", "es-ES"),
        ];
        let id = |chosen, language| choose_voice(&voices, chosen, language).unwrap().id.clone();
        assert_eq!(id("", "es"), "b");
        assert_eq!(id("c", "en"), "c");
        assert_eq!(id("borrada", "fr"), "a");
    }
}
