//! Formularios (AcroForm): leer los campos y completarlos.
//!
//! Cada lector muestra el dibujo que trae el campo, no su valor. Por eso, al cambiar un
//! valor, también se genera el dibujo nuevo.

use super::update::{Update, remove_entry, replace_entry, text_string};
use super::{Document, decode_text};
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_syntax::object::{Array, Dict, MaybeRef, Name, Object, ObjectIdentifier};
use hayro::kurbo::Rect;
use std::fmt::Write;
use std::sync::Arc;
use unicode_normalization::UnicodeNormalization;

/// Valor de una casilla sin marcar.
pub const OFF: &str = "Off";
/// Espacio entre el borde de un campo y su texto, en puntos.
const PADDING: f32 = 2.0;
pub(super) const LINE_HEIGHT: f32 = 1.15;

#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    Text {
        multiline: bool,
        password: bool,
        max_len: Option<usize>,
        /// Una letra por casillero, repartidas en todo el ancho.
        comb: bool,
    },
    /// Casilla o botón de opción; `on` es el valor cuando está marcado.
    Check { on: String, radio: bool },
    /// Lista de opciones: valor y texto que se muestra.
    Choice {
        options: Vec<(String, String)>,
        /// Se puede escribir algo que no está en la lista.
        editable: bool,
        /// Muestra varias opciones a la vez, en lugar de desplegarse.
        list: bool,
    },
}

/// Un campo tal como aparece en una página.
#[derive(Clone, Debug)]
pub struct Field {
    pub widget: ObjectIdentifier,
    /// El campo al que pertenece. Es el mismo si aparece en varias páginas, y también para
    /// todos los botones de un grupo de opciones.
    pub group: ObjectIdentifier,
    pub page: usize,
    /// En espacio de página.
    pub rect: [f32; 4],
    pub name: String,
    pub kind: FieldKind,
    pub value: String,
    pub read_only: bool,
    /// Tamaño de letra, en puntos.
    pub font_size: f32,
}

impl Field {
    pub fn is_checked(&self) -> bool {
        matches!(&self.kind, FieldKind::Check { on, .. } if *on == self.value)
    }

    /// Texto que se muestra: en las listas no es lo mismo que el valor.
    fn shown(&self, value: &str) -> String {
        match &self.kind {
            FieldKind::Choice { options, .. } => options
                .iter()
                .find(|(v, _)| v == value)
                .map_or(value, |(_, label)| label)
                .to_owned(),
            FieldKind::Text { password: true, .. } => "*".repeat(value.chars().count()),
            _ => value.to_owned(),
        }
    }
}

impl Document {
    /// Todos los campos que se pueden mostrar, en orden de lectura del archivo.
    pub(super) fn read_fields(&self) -> Vec<Field> {
        let mut out = Vec::new();
        let Some(form) = self.catalog().and_then(|c| c.get::<Dict<'_>>("AcroForm")) else {
            return out;
        };
        for page in 0..self.page_count() {
            for (id, widget) in self.widgets(page) {
                out.extend(self.read_field(&form, page, id, &widget));
            }
        }
        out
    }

    fn widgets(&self, page: usize) -> Vec<(ObjectIdentifier, Dict<'_>)> {
        let annots = self.pdf.pages()[page].raw().get::<Array<'_>>("Annots");
        let ids = annots.iter().flat_map(|a| a.raw_iter()).filter_map(|item| {
            // Los que no son objetos aparte no se podrían reemplazar.
            match item {
                MaybeRef::Ref(r) => Some(ObjectIdentifier::from(r)),
                MaybeRef::NotRef(_) => None,
            }
        });
        ids.filter_map(|id| Some((id, self.pdf.xref().get::<Dict<'_>>(id)?)))
            .filter(|(_, d)| {
                let subtype = d.get::<Name<'_>>("Subtype");
                subtype.is_some_and(|n| n.as_str() == "Widget")
            })
            .collect()
    }

    fn read_field(
        &self,
        form: &Dict<'_>,
        page: usize,
        id: ObjectIdentifier,
        widget: &Dict<'_>,
    ) -> Option<Field> {
        let hidden = widget.get::<i32>("F").unwrap_or(0) & 0b10_0010 != 0;
        if hidden {
            return None;
        }
        let nodes = self.ancestry(id, widget);
        let flags = inherited::<i32>(&nodes, "Ff").unwrap_or(0);
        let flag = |bit: u32| flags & (1 << (bit - 1)) != 0;
        let max_len = inherited::<i32>(&nodes, "MaxLen")
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n > 0);

        let kind = match inherited::<Name<'_>>(&nodes, "FT")?.as_str() {
            "Tx" => FieldKind::Text {
                multiline: flag(13),
                password: flag(14),
                comb: flag(25) && max_len.is_some() && !flag(13) && !flag(14),
                max_len,
            },
            "Btn" if !flag(17) => FieldKind::Check {
                on: on_state(widget)?,
                radio: flag(16),
            },
            "Ch" => FieldKind::Choice {
                options: inherited::<Array<'_>>(&nodes, "Opt")
                    .map(|a| a.iter::<Object<'_>>().filter_map(option).collect())
                    .unwrap_or_default(),
                editable: flag(18) && flag(19),
                list: !flag(18),
            },
            _ => return None, // botones de acción y firmas
        };
        let value = match (&kind, inherited::<Object<'_>>(&nodes, "V")) {
            (FieldKind::Check { .. }, _) => widget
                .get::<Name<'_>>("AS")
                .map_or_else(|| OFF.into(), |n| n.as_str().to_owned()),
            (_, Some(Object::Array(a))) => {
                a.iter::<Object<'_>>().find_map(string).unwrap_or_default()
            }
            (_, Some(value)) => string(value).unwrap_or_default(),
            _ => String::new(),
        };

        // El campo es el primero, desde abajo, que tiene nombre propio.
        let group = nodes
            .iter()
            .find(|(_, d)| d.contains_key("T"))
            .map_or(id, |&(id, _)| id);
        let mut name: Vec<String> = nodes
            .iter()
            .filter_map(|(_, d)| d.get::<Object<'_>>("T").and_then(string))
            .collect();
        name.reverse();
        // /TU es el nombre pensado para mostrarle a una persona.
        let title = inherited::<Object<'_>>(&nodes, "TU").and_then(string);

        let numbers = numbers(widget, "Rect");
        let [x0, y0, x1, y1] = numbers[..] else {
            return None;
        };
        let to_page = self.pdf.pages()[page].initial_transform(true).to_kurbo();
        let r = to_page
            .transform_rect_bbox(Rect::new(x0.into(), y0.into(), x1.into(), y1.into()).abs());
        let rect = [r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32];
        if r.width() < 1.0 || r.height() < 1.0 {
            return None;
        }

        let mut field = Field {
            widget: id,
            group,
            page,
            rect,
            name: title.unwrap_or_else(|| name.join(".")),
            kind,
            value,
            read_only: flag(1),
            font_size: 0.0,
        };
        let look = Look::new(form, &nodes, widget);
        field.font_size = look.fit(&field, &field.shown(&field.value));
        Some(field)
    }

    /// El campo y los que lo contienen, desde el más chico.
    fn ancestry<'a>(
        &'a self,
        id: ObjectIdentifier,
        widget: &Dict<'a>,
    ) -> Vec<(ObjectIdentifier, Dict<'a>)> {
        let mut out = vec![(id, widget.clone())];
        while out.len() < 32 {
            let last = &out[out.len() - 1].1;
            let Some(parent) = last.get_ref("Parent").map(ObjectIdentifier::from) else {
                break;
            };
            let Some(dict) = self.pdf.xref().get::<Dict<'_>>(parent) else {
                break;
            };
            out.push((parent, dict));
        }
        out
    }

    /// Bytes del documento con un campo cambiado, ya comprobados.
    pub fn with_field(&self, group: ObjectIdentifier, value: &str) -> Result<Arc<Vec<u8>>, String> {
        let failed = || "No se pudo completar ese campo del formulario.".to_owned();
        let catalog = self.catalog().ok_or_else(failed)?;
        let form = catalog.get::<Dict<'_>>("AcroForm").ok_or_else(failed)?;
        let mut update = Update::new(self)?;

        let members: Vec<&Field> = self.fields.iter().filter(|f| f.group == group).collect();
        let first = members.first().ok_or_else(failed)?;
        let is_check = matches!(first.kind, FieldKind::Check { .. });
        let new_value = if is_check {
            name(value)
        } else {
            update.allow_texts()?;
            text_string(value)
        };

        let node = self.pdf.xref().get::<Dict<'_>>(group).ok_or_else(failed)?;
        let body = update.dict(&node)?;
        // /I y /RV repiten el valor de otra forma; si quedaran, mandarían ellos.
        let body = ["I", "RV"]
            .iter()
            .try_fold(body, |body, key| remove_entry(&body, key))
            .and_then(|body| replace_entry(&body, "V", new_value.as_bytes()))
            .ok_or_else(failed)?;
        update.replace(group, body);

        let mut font = None;
        for field in members {
            let widget = self
                .pdf
                .xref()
                .get::<Dict<'_>>(field.widget)
                .ok_or_else(failed)?;
            let body = update.dict(&widget)?;
            let body = if let FieldKind::Check { on, .. } = &field.kind {
                let state = if on == value { on } else { OFF };
                replace_entry(&body, "AS", name(state).as_bytes())
            } else {
                let font = *font.get_or_insert_with(|| {
                    update.add(
                        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
                          /Encoding /WinAnsiEncoding >>"
                            .to_vec(),
                    )
                });
                let nodes = self.ancestry(field.widget, &widget);
                let look = Look::new(&form, &nodes, &widget);
                let id = update.add(look.draw(field, value, font));
                replace_entry(&body, "AP", format!("<< /N {id} 0 R >>").as_bytes())
            };
            update.replace(field.widget, body.ok_or_else(failed)?);
        }
        self.drop_xfa(&mut update, &catalog, &form)?;

        let bytes = Arc::new(update.write());
        let check = self.reopen(bytes.clone()).map_err(|_| failed())?;
        let expected = |f: &Field| match &f.kind {
            FieldKind::Check { on, .. } if on != value => f.value == OFF,
            _ => f.value == value,
        };
        let same_group = check.fields.iter().filter(|f| f.group == group);
        if check.sizes != self.sizes
            || check.fields.len() != self.fields.len()
            || !same_group.clone().all(expected)
        {
            return Err(failed());
        }
        Ok(bytes)
    }

    /// Algunos formularios traen una segunda copia en otro formato (XFA) que Acrobat
    /// prefiere. Como no se actualiza, hay que quitarla para que se vea lo completado.
    fn drop_xfa(
        &self,
        update: &mut Update<'_>,
        catalog: &Dict<'_>,
        form: &Dict<'_>,
    ) -> Result<(), String> {
        if !form.contains_key("XFA") {
            return Ok(());
        }
        let failed = || "No se pudo modificar el formulario.".to_owned();
        if let Some(id) = catalog.get_ref("AcroForm").map(ObjectIdentifier::from) {
            let body = remove_entry(&update.dict(form)?, "XFA").ok_or_else(failed)?;
            update.replace(id, body);
        } else {
            let form = remove_entry(&update.copy(form.data())?, "XFA").ok_or_else(failed)?;
            let body = update.copy(catalog.data())?;
            let body = replace_entry(&body, "AcroForm", &form).ok_or_else(failed)?;
            update.replace(self.pdf.xref().root_id(), body);
        }
        Ok(())
    }
}

/// Busca una clave en el campo o, si no está, en los que lo contienen.
trait FromDict<'a>: Sized {
    fn read(dict: &Dict<'a>, key: &str) -> Option<Self>;
}

macro_rules! from_dict {
    ($($type:ty),*) => {$(
        impl<'a> FromDict<'a> for $type {
            fn read(dict: &Dict<'a>, key: &str) -> Option<Self> {
                dict.get::<$type>(key)
            }
        }
    )*};
}
from_dict!(i32, Name<'a>, Array<'a>, Object<'a>);

fn inherited<'a, T: FromDict<'a>>(nodes: &[(ObjectIdentifier, Dict<'a>)], key: &str) -> Option<T> {
    nodes.iter().find_map(|(_, d)| T::read(d, key))
}

fn string(object: Object<'_>) -> Option<String> {
    let text = object.into_string().map(|s| decode_text(s.as_bytes()))?;
    Some(text.replace("\r\n", "\n").replace('\r', "\n"))
}

fn numbers(dict: &Dict<'_>, key: &str) -> Vec<f32> {
    dict.get::<Array<'_>>(key)
        .map(|a| {
            a.iter::<Object<'_>>()
                .filter_map(Object::into_f32)
                .collect()
        })
        .unwrap_or_default()
}

/// Una opción puede ser un texto o un par `[valor texto]`.
fn option(object: Object<'_>) -> Option<(String, String)> {
    if let Object::Array(pair) = object {
        let mut pair = pair.iter::<Object<'_>>().filter_map(string);
        return Some((pair.next()?, pair.next()?));
    }
    let text = string(object)?;
    Some((text.clone(), text))
}

/// Nombre del estado «marcado»: el dibujo que no se llama /Off.
fn on_state(widget: &Dict<'_>) -> Option<String> {
    let states = widget.get::<Dict<'_>>("AP")?.get::<Dict<'_>>("N")?;
    let on = states.keys().find(|k| k.as_str() != OFF)?;
    Some(on.as_str().to_owned())
}

/// Escribe un nombre de PDF, con `#xx` en lugar de los caracteres especiales.
fn name(text: &str) -> String {
    let mut out = "/".to_owned();
    for b in text.bytes() {
        if b.is_ascii_graphic() && !b"()<>[]{}/%#".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "#{b:02X}");
        }
    }
    out
}

// --- Dibujo de los campos ----------------------------------------------------------------

/// Aspecto de un campo.
struct Look {
    /// Ya con el giro del campo descontado.
    width: f32,
    height: f32,
    /// Giro en grados, en sentido antihorario.
    rotation: i32,
    /// Operador de color del texto, como `0 0 0.5 rg`.
    color: String,
    /// Tamaño pedido; 0 significa automático.
    size: f32,
    /// 0 izquierda, 1 centro, 2 derecha.
    align: i32,
    background: Option<String>,
    border: Option<String>,
    border_width: f32,
}

impl Look {
    fn new(form: &Dict<'_>, nodes: &[(ObjectIdentifier, Dict<'_>)], widget: &Dict<'_>) -> Self {
        let default = inherited::<Object<'_>>(nodes, "DA")
            .or_else(|| form.get::<Object<'_>>("DA"))
            .and_then(string)
            .unwrap_or_default();
        let (size, color) = default_appearance(&default);
        let rect = numbers(widget, "Rect");
        let (mut width, mut height) = match rect[..] {
            [x0, y0, x1, y1] => ((x1 - x0).abs(), (y1 - y0).abs()),
            _ => (0.0, 0.0),
        };
        let mk = widget.get::<Dict<'_>>("MK").unwrap_or_default();
        let rotation = mk.get::<i32>("R").unwrap_or(0).rem_euclid(360) / 90 * 90;
        if rotation % 180 != 0 {
            std::mem::swap(&mut width, &mut height);
        }
        let paint = |key: &str, operators: [&str; 3]| {
            let c = numbers(&mk, key);
            let operator = match c.len() {
                1 => operators[0],
                3 => operators[1],
                4 => operators[2],
                _ => return None,
            };
            let c: Vec<String> = c.iter().map(|c| format!("{c:.3}")).collect();
            Some(format!("{} {operator}", c.join(" ")))
        };
        let border = paint("BC", ["G", "RG", "K"]);
        Self {
            width,
            height,
            rotation,
            color,
            size,
            align: inherited::<i32>(nodes, "Q")
                .or_else(|| form.get::<i32>("Q"))
                .unwrap_or(0),
            background: paint("BG", ["g", "rg", "k"]),
            border_width: if border.is_some() {
                widget
                    .get::<Dict<'_>>("BS")
                    .and_then(|bs| bs.get::<f32>("W"))
                    .unwrap_or(1.0)
            } else {
                0.0
            },
            border,
        }
    }

    fn inner_width(&self) -> f32 {
        (self.width - 2.0 * (PADDING + self.border_width)).max(1.0)
    }

    /// Tamaño de letra: el pedido o, si es automático, el que entra en el campo.
    fn fit(&self, field: &Field, text: &str) -> f32 {
        if self.size > 0.0 {
            return self.size;
        }
        let room = self.height - 2.0 * self.border_width;
        match field.kind {
            FieldKind::Text {
                multiline: true, ..
            } => {
                let mut size: f32 = 12.0;
                while size > 4.0
                    && wrap(text, size, self.inner_width()).len() as f32 * size * LINE_HEIGHT
                        + 2.0 * PADDING
                        > room
                {
                    size -= 0.5;
                }
                size
            }
            FieldKind::Choice { list: true, .. } => 12.0,
            _ => {
                let natural = (room * 0.7).clamp(4.0, 12.0);
                let width = text_width(text, natural);
                if width > self.inner_width() {
                    (natural * self.inner_width() / width).max(4.0)
                } else {
                    natural
                }
            }
        }
    }

    /// Objeto con el dibujo del campo mostrando `value`.
    fn draw(&self, field: &Field, value: &str, font: u32) -> Vec<u8> {
        let (w, h, bw) = (self.width, self.height, self.border_width);
        let mut out = String::new();
        if let Some(color) = &self.background {
            let _ = writeln!(out, "{color} 0 0 {w:.3} {h:.3} re f");
        }
        if let Some(color) = &self.border {
            let _ = writeln!(
                out,
                "{color} {bw:.3} w {:.3} {:.3} {:.3} {:.3} re S",
                bw / 2.0,
                bw / 2.0,
                w - bw,
                h - bw
            );
        }

        let text = field.shown(value);
        let size = self.fit(field, &text);
        let color = &self.color;
        let _ = writeln!(
            out,
            "/Tx BMC q {bw:.3} {bw:.3} {:.3} {:.3} re W n",
            w - 2.0 * bw,
            h - 2.0 * bw
        );
        let mut line = |x: f32, y: f32, text: &str| {
            let _ = writeln!(
                out,
                "BT /Helv {size:.3} Tf {color} {x:.3} {y:.3} Td {} Tj ET",
                literal(text)
            );
        };
        let left = bw + PADDING;
        let start = |text: &str| {
            let free = self.inner_width() - text_width(text, size);
            left + match self.align {
                1 => free / 2.0,
                2 => free,
                _ => 0.0,
            }
        };
        // La altura de una mayúscula es 0,72 del tamaño: así queda centrada a la vista.
        let middle = (h - size * 0.72) / 2.0;
        let from_top = |row: f32| h - bw - PADDING - size * (0.85 + LINE_HEIGHT * row);
        match &field.kind {
            FieldKind::Text {
                comb: true,
                max_len: Some(cells),
                ..
            } => {
                let cell = w / *cells as f32;
                for (i, c) in text.chars().take(*cells).enumerate() {
                    let c = c.to_string();
                    let x = cell * (i as f32 + 0.5) - text_width(&c, size) / 2.0;
                    line(x, middle, &c);
                }
            }
            FieldKind::Text {
                multiline: true, ..
            } => {
                let lines = wrap(&text, size, self.inner_width());
                for (i, text) in lines.iter().enumerate() {
                    line(start(text), from_top(i as f32), text);
                }
            }
            FieldKind::Choice {
                list: true,
                options,
                ..
            } => {
                let rows = ((h - 2.0 * bw) / (size * LINE_HEIGHT)).floor().max(1.0) as usize;
                let chosen = options.iter().position(|(v, _)| v == value);
                let first = chosen.map_or(0, |i| (i + 1).saturating_sub(rows));
                let mut shown = Vec::new();
                for (i, (_, label)) in options.iter().enumerate().skip(first).take(rows) {
                    shown.push((from_top((i - first) as f32), label, Some(i) == chosen));
                }
                if let Some((y, ..)) = shown.iter().find(|(.., chosen)| *chosen) {
                    let _ = writeln!(
                        out,
                        "0.6 0.76 0.96 rg {bw:.3} {:.3} {:.3} {:.3} re f",
                        y - size * 0.25,
                        w - 2.0 * bw,
                        size * LINE_HEIGHT
                    );
                }
                for (y, label, _) in shown {
                    let _ = writeln!(
                        out,
                        "BT /Helv {size:.3} Tf {color} {left:.3} {y:.3} Td {} Tj ET",
                        literal(label)
                    );
                }
            }
            _ => line(start(&text), middle, &text),
        }
        out.push_str("Q EMC\n");

        let matrix = match self.rotation {
            90 => "0 1 -1 0 0 0",
            180 => "-1 0 0 -1 0 0",
            270 => "0 -1 1 0 0 0",
            _ => "1 0 0 1 0 0",
        };
        format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 {w:.3} {h:.3}] /Matrix [{matrix}] \
             /Resources << /Font << /Helv {font} 0 R >> >> /Length {} >>\nstream\n{out}\nendstream",
            out.len()
        )
        .into_bytes()
    }
}

/// Tamaño y color de una "default appearance", como `/Helv 12 Tf 0 0 1 rg`.
pub(super) fn default_appearance(text: &str) -> (f32, String) {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut size = 0.0;
    let mut color = "0 g".to_owned();
    for (i, &token) in tokens.iter().enumerate() {
        let count = match token {
            "Tf" => {
                size = i
                    .checked_sub(1)
                    .and_then(|i| tokens[i].parse().ok())
                    .unwrap_or(0.0);
                continue;
            }
            "g" => 1,
            "rg" => 3,
            "k" => 4,
            _ => continue,
        };
        let numbers = i.checked_sub(count).map(|start| &tokens[start..i]);
        if let Some(numbers) = numbers
            && numbers.iter().all(|n| n.parse::<f32>().is_ok())
        {
            color = format!("{} {token}", numbers.join(" "));
        }
    }
    (size, color)
}

/// Corta el texto en renglones, por palabras y respetando los saltos escritos.
pub(super) fn wrap(text: &str, size: f32, width: f32) -> Vec<String> {
    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_inclusive(' ') {
            let mut word = word;
            if !line.is_empty()
                && text_width(&line, size) + text_width(word.trim_end(), size) > width
            {
                out.push(std::mem::take(&mut line));
            }
            // Una palabra más larga que el renglón se corta donde haga falta.
            while text_width(word.trim_end(), size) > width {
                let mut end = 0;
                let mut used = 0.0;
                for (i, c) in word.char_indices() {
                    used += char_width(c) * size;
                    if used > width && i > 0 {
                        break;
                    }
                    end = i + c.len_utf8();
                }
                if end >= word.len() {
                    break;
                }
                out.push(word[..end].to_owned());
                word = &word[end..];
            }
            line.push_str(word);
        }
        out.push(line);
    }
    out
}

/// Texto literal de PDF en la codificación WinAnsi.
pub(super) fn literal(text: &str) -> String {
    // Se escribe en hexadecimal: evita los escapes y mantiene el archivo en ASCII.
    let mut out = "<".to_owned();
    for c in text.nfc() {
        let _ = write!(out, "{:02X}", win_ansi(c).unwrap_or(b'?'));
    }
    out.push('>');
    out
}

fn win_ansi(c: char) -> Option<u8> {
    const SPECIAL: &str = "€\u{81}‚ƒ„…†‡ˆ‰Š‹Œ\u{8D}Ž\u{8F}\u{90}‘’“”•–—˜™š›œ\u{9D}žŸ";
    match c {
        ' '..='~' | '\u{A0}'..='\u{FF}' => u8::try_from(u32::from(c)).ok(),
        _ => {
            let i = SPECIAL.chars().position(|s| s == c)?;
            u8::try_from(0x80 + i).ok()
        }
    }
}

pub(super) fn text_width(text: &str, size: f32) -> f32 {
    text.nfc().map(char_width).sum::<f32>() * size
}

/// Ancho de una letra en Helvetica, como fracción del tamaño.
fn char_width(c: char) -> f32 {
    /// Desde el espacio hasta `~`, en milésimas.
    const WIDTHS: [u16; 95] = [
        278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556,
        556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722,
        722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722,
        667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556,
        556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500,
        500, 334, 260, 334, 584,
    ];
    // Las letras acentuadas miden lo mismo que sin acento.
    let base = std::iter::once(c).nfd().next().unwrap_or(c);
    let width = match base {
        ' '..='~' => WIDTHS[base as usize - 0x20],
        '…' | '—' | '™' | '‰' => 1000,
        '‘' | '’' | '‚' => 222,
        '¡' | '“' | '”' | '„' => 333,
        '•' | '°' => 350,
        _ => 556,
    };
    f32::from(width) / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_la_apariencia_predeterminada() {
        assert_eq!(
            default_appearance("/Helv 9.5 Tf 0 0 0.5 rg"),
            (9.5, "0 0 0.5 rg".into())
        );
        assert_eq!(default_appearance("0.2 g /F1 0 Tf"), (0.0, "0.2 g".into()));
        assert_eq!(default_appearance("rg Tf"), (0.0, "0 g".into()));
    }

    #[test]
    fn corta_en_renglones() {
        let lines = wrap(
            "uno dos tres\ncuatro",
            10.0,
            text_width("uno dos", 10.0) + 1.0,
        );
        let lines: Vec<&str> = lines.iter().map(|l| l.trim_end()).collect();
        assert_eq!(lines, ["uno dos", "tres", "cuatro"]);
        let long = wrap(&"x".repeat(50), 10.0, 100.0);
        assert!(long.len() > 1 && long.concat() == "x".repeat(50));
        assert_eq!(wrap("ñandú", 10.0, 0.5).concat(), "ñandú");
    }

    #[test]
    fn escribe_nombres_y_textos() {
        assert_eq!(name("Sí (1)"), "/S#C3#AD#20#281#29");
        assert_eq!(literal("Ñ€?"), "<D1803F>");
        assert_eq!(literal("Ω"), "<3F>");
    }
}
