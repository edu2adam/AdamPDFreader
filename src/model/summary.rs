//! Lista de todas las anotaciones de un documento, y su versión en texto.

use super::document::OpenDocument;
use super::pdf::annotations::Annotation;
use std::collections::BTreeMap;
use std::fmt::Write;

/// Una anotación y el texto del documento que marca.
pub struct Item {
    pub annotation: Annotation,
    pub excerpt: String,
}

struct PageItems {
    /// Con qué versión de la página se armó.
    revision: u32,
    has_text: bool,
    items: Vec<Item>,
}

#[derive(Default)]
pub struct Summary {
    pages: BTreeMap<usize, PageItems>,
    /// Ya se pidió el texto de todas las páginas.
    pub(super) requested: bool,
}

impl Summary {
    /// Páginas que tienen anotaciones, en orden.
    pub fn pages(&self) -> impl Iterator<Item = (usize, &[Item])> {
        self.pages
            .iter()
            .filter(|(_, p)| !p.items.is_empty())
            .map(|(&page, p)| (page, p.items.as_slice()))
    }

    pub fn is_empty(&self) -> bool {
        self.pages().next().is_none()
    }

    /// Todo lo que tiene texto, listo para leer fuera del programa.
    pub fn to_text(&self, name: &str, section: impl Fn(usize) -> Option<String>) -> String {
        let mut out = format!("Anotaciones de {name}\n");
        for (page, items) in self.pages() {
            let mut heading = Some(match section(page) {
                Some(section) => format!("\nPágina {} · {section}\n", page + 1),
                None => format!("\nPágina {}\n", page + 1),
            });
            for item in items {
                let comment = item.annotation.text.trim();
                if comment.is_empty() && item.excerpt.is_empty() {
                    continue; // un dibujo
                }
                out.push_str(&heading.take().unwrap_or_default());
                let _ = write!(out, "\n[{}]", item.annotation.kind.name());
                if !item.excerpt.is_empty() {
                    let _ = write!(out, " «{}»", item.excerpt);
                    if !comment.is_empty() {
                        out.push_str("\n    Comentario:");
                    }
                }
                if !comment.is_empty() {
                    let _ = write!(out, " {}", comment.replace('\n', "\n    "));
                }
                out.push('\n');
            }
        }
        out
    }
}

impl OpenDocument {
    /// Pone al día la lista. Solo rehace las páginas que cambiaron.
    pub fn refresh_summary(&mut self) {
        if !std::mem::replace(&mut self.summary.requested, true) {
            self.request_all_texts();
        }
        let mut pages: Vec<usize> = self.texts.keys().copied().collect();
        pages.extend(self.pending.iter().map(|a| a.page));
        for page in pages {
            let (revision, text) = (self.revision(page), self.texts.get(&page));
            let has_text = text.is_some();
            let old = self.summary.pages.get(&page);
            if old.is_some_and(|p| p.revision == revision && p.has_text == has_text) {
                continue;
            }
            let saved = text.into_iter().flat_map(|t| &t.marks);
            let saved = saved.map(|m| &m.annotation);
            let new = self.pending.iter().filter(|a| a.page == page);
            let mut items: Vec<Item> = saved
                .chain(new)
                .map(|annotation| Item {
                    annotation: annotation.clone(),
                    excerpt: text
                        .filter(|_| annotation.kind.marks_text())
                        .map(|t| t.text_in(&annotation.rects))
                        .unwrap_or_default(),
                })
                .collect();
            let place = |i: &Item| {
                i.annotation
                    .rects
                    .first()
                    .map_or((0.0, 0.0), |r| (r[1], r[0]))
            };
            items.sort_by(|a, b| {
                place(a)
                    .partial_cmp(&place(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            let entry = PageItems {
                revision,
                has_text,
                items,
            };
            self.summary.pages.insert(page, entry);
        }
    }

    /// La lista ya incluye todas las páginas.
    pub fn is_summary_complete(&self) -> bool {
        self.texts_loaded() >= self.doc.page_count()
    }

    pub fn summary_text(&self) -> String {
        self.summary
            .to_text(&self.name, |page| self.doc.section(page).map(str::to_owned))
    }
}

/// Las que tienen algo para exportar.
pub fn has_text(summary: &Summary) -> bool {
    summary
        .pages()
        .flat_map(|(_, items)| items)
        .any(|i| !i.excerpt.is_empty() || !i.annotation.text.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::pdf::annotations::Kind;

    #[test]
    fn exporta_a_texto() {
        let item = |kind, excerpt: &str, text: &str| {
            let mut annotation = Annotation::new(1, kind, vec![[0.0; 4]], [0; 3]);
            annotation.text = text.into();
            Item {
                annotation,
                excerpt: excerpt.into(),
            }
        };
        let page = |items| PageItems {
            revision: 0,
            has_text: true,
            items,
        };
        let mut summary = Summary::default();
        summary.pages.insert(1, page(vec![item(Kind::Ink, "", "")]));
        assert!(!has_text(&summary) && !summary.is_empty());
        let items = vec![
            item(Kind::Highlight, "el lazo cerrado", "Repasar"),
            item(Kind::Note, "", "Uno\nDos"),
        ];
        summary.pages.insert(4, page(items));
        assert!(has_text(&summary));
        let text = summary.to_text("a.pdf", |_| Some("Capítulo 2".into()));
        assert_eq!(
            text,
            "Anotaciones de a.pdf\n\nPágina 5 · Capítulo 2\n\n[Resaltado] «el lazo cerrado»\n    \
             Comentario: Repasar\n\n[Nota] Uno\n    Dos\n"
        );
    }
}
