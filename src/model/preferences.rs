//! Preferencias que se recuerdan entre sesiones.

use super::pdf::annotations::{COLORS, Kind};
use super::themes::ThemeChoice;

#[derive(Clone, PartialEq, Debug)]
pub struct Preferences {
    /// Si se ve el panel de miniaturas e índice.
    pub sidebar: bool,
    /// Color del resaltador: posición en [`COLORS`].
    pub color: usize,
    /// Qué hace la herramienta de anotar.
    pub mark: Kind,
    pub theme: ThemeChoice,
}

impl Preferences {
    /// Las lee con `get`, que devuelve el valor guardado con cada nombre.
    pub fn load(get: impl Fn(&str) -> Option<String>, sidebar_by_default: bool) -> Self {
        let color = get("color").and_then(|c| c.parse().ok()).unwrap_or(0);
        let theme = get("tema");
        let mark = get("anotar");
        Self {
            sidebar: get("miniaturas").map_or(sidebar_by_default, |v| v == "si"),
            color: if color < COLORS.len() { color } else { 0 },
            mark: Kind::ALL
                .into_iter()
                .find(|k| mark.as_deref() == Some(k.subtype()))
                .unwrap_or(Kind::Highlight),
            theme: ThemeChoice::from_id(theme.as_deref().unwrap_or_default()),
        }
    }

    /// Las guarda con `set`, que recibe el nombre y el valor de cada una.
    pub fn store(&self, mut set: impl FnMut(&str, String)) {
        set("miniaturas", if self.sidebar { "si" } else { "no" }.into());
        set("color", self.color.to_string());
        set("anotar", self.mark.subtype().into());
        set("tema", self.theme.id().into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn guardar_y_leer() {
        for id in ["sistema", "nord", "sepia"] {
            let original = Preferences {
                sidebar: false,
                color: 2,
                mark: Kind::Underline,
                theme: ThemeChoice::from_id(id),
            };
            let mut saved = HashMap::new();
            original.store(|key, value| {
                saved.insert(key.to_owned(), value);
            });
            assert_eq!(
                Preferences::load(|key| saved.get(key).cloned(), true),
                original
            );
        }
    }

    #[test]
    fn valores_ausentes_o_invalidos() {
        let by_default = Preferences::load(|_| None, true);
        assert!(by_default.sidebar);
        assert_eq!(
            (by_default.color, by_default.theme),
            (0, ThemeChoice::System)
        );
        let invalid = Preferences::load(|_| Some("999".into()), true);
        assert!(!invalid.sidebar);
        assert_eq!((invalid.color, invalid.theme), (0, ThemeChoice::System));
    }
}
