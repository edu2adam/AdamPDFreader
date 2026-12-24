//! Temas de colores. La tabla la arma `build.rs` a partir de los archivos de `src/themes`.

/// Colores de un tema, en RGB.
#[derive(Debug, PartialEq)]
pub struct Theme {
    pub id: &'static str,
    pub name: &'static str,
    pub dark: bool,
    /// Botones y campos con borde visible.
    pub outlined: bool,
    /// Fondo detrás de las páginas.
    pub page: [u8; 3],
    /// Barra de arriba.
    pub bar: [u8; 3],
    /// Panel lateral.
    pub side: [u8; 3],
    /// Menús y diálogos.
    pub panel: [u8; 3],
    pub button: [u8; 3],
    pub button_open: [u8; 3],
    pub button_hover: [u8; 3],
    pub border: [u8; 3],
    pub text: [u8; 3],
    /// Fondo de los campos de texto.
    pub field: [u8; 3],
    pub accent: [u8; 3],
    pub link: [u8; 3],
    pub error: [u8; 3],
    /// Fondo de lo elegido, y el texto que va encima.
    pub selected: [u8; 3],
    pub selected_text: [u8; 3],
}

include!(concat!(env!("OUT_DIR"), "/temas.rs"));

/// Tema elegido por el usuario.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ThemeChoice {
    /// Claro u oscuro, según el sistema.
    System,
    Fixed(&'static Theme),
}

const SYSTEM: &str = "sistema";

impl ThemeChoice {
    /// Lee el nombre guardado; lo que no se reconoce vale como «el del sistema».
    pub fn from_id(id: &str) -> Self {
        // Hasta la versión 0.2.3 solo existían estos dos, con otro nombre.
        let id = match id {
            "claro" => "light",
            "oscuro" => "dark",
            id => id,
        };
        THEMES
            .iter()
            .find(|t| t.id == id)
            .map_or(Self::System, Self::Fixed)
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::System => SYSTEM,
            Self::Fixed(theme) => theme.id,
        }
    }

    /// Colores a usar; `dark` es lo que prefiere el sistema.
    pub fn colors(self, dark: bool) -> &'static Theme {
        match self {
            Self::Fixed(theme) => theme,
            Self::System => {
                let id = if dark { "dark" } else { "light" };
                THEMES.iter().find(|t| t.id == id).unwrap_or(&THEMES[0])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Contraste entre dos colores según WCAG: de 1 (iguales) a 21 (negro y blanco).
    fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
        let light = |c: [u8; 3]| {
            let [r, g, b] = c.map(|c| {
                let c = f32::from(c) / 255.0;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn todos_se_leen_bien() {
        assert_eq!(THEMES.len(), 35);
        for t in THEMES {
            for background in [t.bar, t.side, t.panel, t.button, t.button_hover, t.field] {
                let c = contrast(t.text, background);
                assert!(c >= 4.5, "{}: texto con contraste {c:.1}", t.id);
            }
            let c = contrast(t.selected_text, t.selected);
            assert!(c >= 3.0, "{}: texto elegido con contraste {c:.1}", t.id);
            let c = contrast(t.error, t.panel);
            assert!(c >= 3.0, "{}: error con contraste {c:.1}", t.id);
        }
    }

    #[test]
    fn nombres_guardados() {
        assert_eq!(ThemeChoice::from_id("sistema"), ThemeChoice::System);
        assert_eq!(ThemeChoice::from_id("no existe"), ThemeChoice::System);
        assert_eq!(ThemeChoice::from_id("claro").id(), "light");
        assert_eq!(ThemeChoice::from_id("oscuro").id(), "dark");
        for t in THEMES {
            assert_eq!(ThemeChoice::from_id(t.id), ThemeChoice::Fixed(t));
        }
        assert!(ThemeChoice::System.colors(true).dark);
        assert!(!ThemeChoice::System.colors(false).dark);
    }
}
