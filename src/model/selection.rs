//! Texto seleccionado, que puede abarcar varias páginas.

use std::ops::Range;

/// Posición en el texto: página e índice entre caracteres.
pub type Caret = (usize, usize);

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Selection {
    pub anchor: Caret,
    pub head: Caret,
}

impl Selection {
    /// Parte seleccionada de una página que tiene `len` caracteres.
    pub fn range_in(&self, page: usize, len: usize) -> Option<Range<usize>> {
        let (start, end) = if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        };
        if page < start.0 || page > end.0 {
            return None;
        }
        let from = if page == start.0 { start.1.min(len) } else { 0 };
        let to = if page == end.0 { end.1.min(len) } else { len };
        (from < to).then_some(from..to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seleccion_entre_paginas() {
        let s = Selection {
            anchor: (3, 4),
            head: (1, 7),
        };
        assert_eq!(s.range_in(0, 10), None);
        assert_eq!(s.range_in(1, 10), Some(7..10));
        assert_eq!(s.range_in(2, 10), Some(0..10));
        assert_eq!(s.range_in(3, 10), Some(0..4));
        assert_eq!(s.range_in(3, 2), Some(0..2));
    }
}
