//! Preferencias que se recuerdan entre sesiones.

use super::pdf::annotations::{COLORS, Kind, SIZES};
use super::speech::{MAX_RATE, MIN_RATE};
use super::themes::ThemeChoice;

#[derive(Clone, PartialEq, Debug)]
pub struct Preferences {
    /// Si se ve el panel de miniaturas e índice.
    pub sidebar: bool,
    /// Color del resaltador: posición en [`COLORS`].
    pub color: usize,
    /// Grosor de las líneas y tamaño de los textos: posición en [`SIZES`].
    pub size: usize,
    /// Qué hace la herramienta de anotar.
    pub mark: Kind,
    /// Velocidad de la lectura en voz alta.
    pub rate: f32,
    /// Voz elegida; vacío es la que corresponda al idioma del documento.
    pub voice: String,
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
            size: get("grosor")
                .and_then(|s| s.parse().ok())
                .filter(|&s| s < SIZES.len())
                .unwrap_or(1),
            color: if color < COLORS.len() { color } else { 0 },
            mark: Kind::ALL
                .into_iter()
                .find(|k| mark.as_deref() == Some(id(*k)))
                .unwrap_or(Kind::Highlight),
            rate: get("velocidad")
                .and_then(|r| r.parse().ok())
                .filter(|r: &f32| (MIN_RATE..=MAX_RATE).contains(r))
                .unwrap_or(1.0),
            voice: get("voz").unwrap_or_default(),
            theme: ThemeChoice::from_id(theme.as_deref().unwrap_or_default()),
        }
    }

    /// Las guarda con `set`, que recibe el nombre y el valor de cada una.
    pub fn store(&self, mut set: impl FnMut(&str, String)) {
        set("miniaturas", if self.sidebar { "si" } else { "no" }.into());
        set("color", self.color.to_string());
        set("velocidad", self.rate.to_string());
        set("voz", self.voice.clone());
        set("grosor", self.size.to_string());
        set("anotar", id(self.mark).into());
        set("tema", self.theme.id().into());
    }
}

/// Con qué nombre se guarda cada forma de anotar.
fn id(kind: Kind) -> &'static str {
    match kind {
        // En el PDF es una clase de línea.
        Kind::Arrow => "Arrow",
        _ => kind.subtype(),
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
                size: 0,
                mark: Kind::Arrow,
                rate: 1.25,
                voice: "una\tvoz".into(),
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
