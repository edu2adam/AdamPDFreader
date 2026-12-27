//! Escribir un PDF de nuevo, entero.
//!
//! Los cambios de todos los días se agregan al final del archivo (ver `update.rs`). Esto se
//! usa cuando eso no alcanza: para que lo borrado no quede adentro, para comprimir, y para
//! poner o quitar la contraseña. Los objetos conservan su número.

use super::protection::Key;
use super::shrink::{Images, shrink};
use super::update::{Update, replace_entry, text_string};
use super::{Document, OutlineItem};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_syntax::object::{Array, Dict, MaybeRef, Name, Object, ObjectIdentifier, Stream};
use hayro::kurbo::Point;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::Write as _;
use std::sync::Arc;

/// Objetos que van juntos en un bloque comprimido.
const PER_PACK: usize = 150;

/// Avisa el avance (hechos y conocidos hasta ahora). Devuelve `false` para cancelar.
pub type Progress<'a> = &'a dyn Fn(usize, usize) -> bool;

/// Mensaje de error de lo que canceló el usuario.
pub const CANCELLED: &str = "Cancelado";

pub struct Rewrite<'a> {
    /// Se quitaron páginas: sacar también lo que solo tenía que ver con ellas.
    pub clean: bool,
    /// Contraseña nueva.
    pub password: Option<&'a str>,
    /// Hacerlo más chico, y si se puede, bajando la calidad de las imágenes.
    pub compress: bool,
    pub images: Option<Images>,
    pub progress: Progress<'a>,
}

impl Default for Rewrite<'_> {
    fn default() -> Self {
        Self {
            clean: false,
            password: None,
            compress: false,
            images: None,
            progress: &|_, _| true,
        }
    }
}

/// Dice con qué número se escribe la referencia a un objeto; `None` si no se la conserva.
pub type Links<'a> = &'a mut dyn FnMut(ObjectIdentifier) -> Option<ObjectIdentifier>;

/// Escribe objetos, cifrando los textos si hace falta.
pub struct Printer<'a> {
    pub links: Links<'a>,
    pub key: Option<&'a Key>,
}

impl Printer<'_> {
    pub fn object(&mut self, out: &mut Vec<u8>, object: &Object<'_>) -> Result<(), String> {
        match object {
            Object::Null(_) => out.extend_from_slice(b"null"),
            Object::Boolean(b) => out.extend_from_slice(b.to_string().as_bytes()),
            Object::Number(n) => {
                let n = n.as_f64();
                if n.fract() == 0.0 && n.abs() < 1e15 {
                    out.extend_from_slice(format!("{}", n as i64).as_bytes());
                } else {
                    let text = format!("{n:.6}");
                    out.extend_from_slice(text.trim_end_matches('0').as_bytes());
                }
            }
            Object::String(s) => match self.key {
                Some(key) => string(out, &key.encrypt(s.as_bytes())?),
                None => string(out, s.as_bytes()),
            },
            Object::Name(n) => name(out, n.as_ref()),
            Object::Dict(d) => {
                out.extend_from_slice(b"<<");
                self.entries(out, d, &[])?;
                out.extend_from_slice(b">>");
            }
            Object::Array(a) => self.array(out, a, false)?,
            // Un contenido nunca está adentro de otro objeto.
            Object::Stream(_) => out.extend_from_slice(b"null"),
        }
        Ok(())
    }

    fn array(&mut self, out: &mut Vec<u8>, array: &Array<'_>, sparse: bool) -> Result<(), String> {
        out.push(b'[');
        for (i, item) in array.raw_iter().enumerate() {
            let start = out.len();
            if i > 0 {
                out.push(b' ');
            }
            if !self.item(out, &item)? && sparse {
                out.truncate(start);
            }
        }
        out.push(b']');
        Ok(())
    }

    /// Devuelve `false` si era una referencia que no se conserva.
    pub fn item(&mut self, out: &mut Vec<u8>, item: &MaybeRef<Object<'_>>) -> Result<bool, String> {
        match item {
            MaybeRef::NotRef(object) => self.object(out, object)?,
            MaybeRef::Ref(r) => {
                let Some(id) = (self.links)(ObjectIdentifier::from(*r)) else {
                    out.extend_from_slice(b"null");
                    return Ok(false);
                };
                out.extend_from_slice(format!("{} {} R", id.obj_number, id.gen_number).as_bytes());
            }
        }
        Ok(true)
    }

    /// Las entradas de un diccionario, menos algunas.
    pub fn entries(
        &mut self,
        out: &mut Vec<u8>,
        dict: &Dict<'_>,
        skip: &[&str],
    ) -> Result<(), String> {
        for (key, value) in dict.entries() {
            if skip.contains(&key.as_str()) {
                continue;
            }
            let start = out.len();
            name(out, key.as_ref());
            out.push(b' ');
            // En las listas de cosas, lo que ya no está no deja un hueco.
            let list = matches!(key.as_str(), "Kids" | "Fields" | "Annots" | "CO");
            let kept = match &value {
                MaybeRef::NotRef(Object::Array(a)) if list => {
                    self.array(out, a, true)?;
                    true
                }
                value => self.item(out, value)?,
            };
            if !kept {
                out.truncate(start);
            }
        }
        Ok(())
    }

    /// Un objeto con contenido. `extra` son entradas que reemplazan a las de `skip`.
    pub fn stream(
        &mut self,
        out: &mut Vec<u8>,
        dict: &Dict<'_>,
        skip: &[&str],
        extra: &str,
        data: &[u8],
    ) -> Result<(), String> {
        let encrypted = match self.key {
            Some(key) => Some(key.encrypt(data)?),
            None => None,
        };
        let data = encrypted.as_deref().unwrap_or(data);
        out.extend_from_slice(b"<<");
        let skip: Vec<&str> = skip.iter().copied().chain(["Length"]).collect();
        self.entries(out, dict, &skip)?;
        out.extend_from_slice(format!("{extra}/Length {}>>\nstream\n", data.len()).as_bytes());
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream");
        Ok(())
    }

    /// Un objeto con contenido, tal como está.
    pub fn copy_stream(&mut self, out: &mut Vec<u8>, stream: &Stream<'_>) -> Result<(), String> {
        let first = stream.dict().get::<Name<'_>>("Filter").or_else(|| {
            let list = stream.dict().get::<Array<'_>>("Filter")?;
            list.iter::<Name<'_>>().next()
        });
        // Tenía un cifrado propio, que ya no vale.
        if first.is_some_and(|f| f.as_str() == "Crypt") {
            let data = stream.decoded_data().map_err(|_| unreadable())?;
            return self.stream(out, stream.dict(), &["Filter", "DecodeParms"], "", &data);
        }
        self.stream(out, stream.dict(), &[], "", &stream.raw_data())
    }
}

fn unreadable() -> String {
    "El PDF tiene partes dañadas que no se pueden copiar.".into()
}

fn name(out: &mut Vec<u8>, name: &[u8]) {
    out.push(b'/');
    for &b in name {
        if b.is_ascii_graphic() && !b"()<>[]{}/%#".contains(&b) {
            out.push(b);
        } else {
            out.extend_from_slice(format!("#{b:02X}").as_bytes());
        }
    }
}

fn string(out: &mut Vec<u8>, text: &[u8]) {
    out.push(b'(');
    for &b in text {
        match b {
            b'(' | b')' | b'\\' => out.extend_from_slice(&[b'\\', b]),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\n' => out.extend_from_slice(b"\\n"),
            _ => out.push(b),
        }
    }
    out.push(b')');
}

pub fn deflate(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    let done = encoder.write_all(data).and_then(|()| encoder.finish());
    done.map_err(|e| e.to_string())
}

/// Decide qué objetos siguen formando parte del documento.
struct Reach<'a> {
    doc: &'a Document,
    pages: HashSet<ObjectIdentifier>,
    /// Los campos que están en alguna página. `None` si no hace falta filtrar.
    widgets: Option<HashSet<ObjectIdentifier>>,
    /// Lo que ya se decidió.
    known: HashMap<ObjectIdentifier, bool>,
    queue: VecDeque<ObjectIdentifier>,
}

impl<'a> Reach<'a> {
    fn new(doc: &'a Document, clean: bool) -> Self {
        let pages = doc.pdf.pages();
        let ids = |a: Array<'a>| {
            a.raw_iter()
                .filter_map(|i| i.as_obj_ref().map(ObjectIdentifier::from))
        };
        let widgets = pages
            .iter()
            .filter_map(|p| p.raw().get::<Array<'_>>("Annots"))
            .flat_map(ids);
        Self {
            pages: pages.iter().filter_map(|p| p.raw().obj_id()).collect(),
            widgets: clean.then(|| widgets.collect()),
            doc,
            known: HashMap::new(),
            queue: VecDeque::new(),
        }
    }

    fn link(&mut self, id: ObjectIdentifier) -> Option<ObjectIdentifier> {
        if let Some(&kept) = self.known.get(&id) {
            return kept.then_some(id);
        }
        let kept = self.keeps(id);
        self.known.insert(id, kept);
        if kept {
            self.queue.push_back(id);
        }
        kept.then_some(id)
    }

    fn keeps(&self, id: ObjectIdentifier) -> bool {
        let xref = self.doc.pdf.xref();
        let Some(object) = xref.get::<Object<'_>>(id) else {
            return false;
        };
        let Object::Dict(dict) = object else {
            return true;
        };
        let kind = dict.get::<Name<'_>>("Type");
        if kind.is_some_and(|k| k.as_str() == "Page") {
            return self.pages.contains(&id);
        }
        !self.is_dead_field(id, &dict, 0)
    }

    /// Campo de formulario que solo estaba en páginas que se quitaron.
    fn is_dead_field(&self, id: ObjectIdentifier, dict: &Dict<'_>, depth: usize) -> bool {
        let Some(widgets) = &self.widgets else {
            return false;
        };
        let is_widget = dict.get::<Name<'_>>("Subtype");
        if is_widget.is_some_and(|s| s.as_str() == "Widget") {
            return !widgets.contains(&id);
        }
        let is_field = dict.contains_key("T") || dict.contains_key("FT");
        let Some(kids) = dict.get::<Array<'_>>("Kids").filter(|_| is_field) else {
            return false;
        };
        let mut kids = kids.raw_iter().filter_map(|k| k.as_obj_ref());
        depth < 16
            && kids.all(|kid| {
                let kid = ObjectIdentifier::from(kid);
                let dict = self.doc.pdf.xref().get::<Dict<'_>>(kid);
                dict.is_none_or(|d| self.is_dead_field(kid, &d, depth + 1))
            })
    }
}

/// Archivo que se está armando.
struct File {
    out: Vec<u8>,
    /// Número → (tipo, posición o bloque, generación o lugar en el bloque).
    table: BTreeMap<u32, (u8, u64, u16)>,
    /// Objetos chicos que esperan para ir juntos.
    small: Vec<(u32, Vec<u8>)>,
}

impl File {
    fn put(&mut self, id: ObjectIdentifier, body: &[u8]) {
        let entry = (1, self.out.len() as u64, id.gen_number as u16);
        self.table.insert(id.obj_number, entry);
        let head = format!("{} {} obj\n", id.obj_number, id.gen_number);
        self.out.extend_from_slice(head.as_bytes());
        self.out.extend_from_slice(body);
        self.out.extend_from_slice(b"\nendobj\n");
    }

    fn pack(&mut self, next: &mut u32) -> Result<(), String> {
        for group in std::mem::take(&mut self.small).chunks(PER_PACK) {
            let (mut index, mut data) = (String::new(), Vec::new());
            for (i, (id, body)) in group.iter().enumerate() {
                index += &format!("{id} {} ", data.len());
                data.extend_from_slice(body);
                data.push(b'\n');
                self.table.insert(*id, (2, u64::from(*next), i as u16));
            }
            let first = index.len();
            let data = deflate(&[index.as_bytes(), &data].concat())?;
            let mut body = format!(
                "<</Type/ObjStm/N {}/First {first}/Filter/FlateDecode/Length {}>>\nstream\n",
                group.len(),
                data.len()
            )
            .into_bytes();
            body.extend(data);
            body.extend_from_slice(b"\nendstream");
            self.put(ObjectIdentifier::new(*next, 0), &body);
            *next += 1;
        }
        Ok(())
    }

    fn finish(mut self, id: u32, trailer: &str) -> Result<Vec<u8>, String> {
        let start = self.out.len();
        self.table.insert(0, (0, 0, 65535));
        self.table.insert(id, (1, start as u64, 0));
        let mut data = Vec::new();
        // Tramos de números seguidos: el primero y cuántos.
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for (&id, (kind, a, b)) in &self.table {
            match runs.last_mut() {
                Some((first, count)) if *first + *count == id => *count += 1,
                _ => runs.push((id, 1)),
            }
            data.push(*kind);
            // Con otros anchos hay lectores (el motor de este programa, por ejemplo) que
            // no entienden la tabla y tienen que reconstruirla.
            let a = u32::try_from(*a).map_err(|_| "El PDF es demasiado grande.")?;
            data.extend_from_slice(&a.to_be_bytes());
            data.extend_from_slice(&b.to_be_bytes());
        }
        let runs: Vec<String> = runs.iter().map(|(a, n)| format!("{a} {n}")).collect();
        let data = deflate(&data)?;
        let head = format!(
            "{id} 0 obj\n<</Type/XRef/Size {}/W[1 4 2]/Index[{}]{trailer}/Filter/FlateDecode\
             /Length {}>>\nstream\n",
            id + 1,
            runs.join(" "),
            data.len()
        );
        self.out.extend_from_slice(head.as_bytes());
        self.out.extend_from_slice(&data);
        let tail = format!("\nendstream\nendobj\nstartxref\n{start}\n%%EOF\n");
        self.out.extend_from_slice(tail.as_bytes());
        Ok(self.out)
    }
}

impl Document {
    /// Bytes del documento escrito de nuevo, ya comprobados.
    pub fn rewritten(&self, options: &Rewrite<'_>) -> Result<Arc<Vec<u8>>, String> {
        let bytes = Arc::new(self.rewrite(options)?);
        let password = options.password.unwrap_or_default();
        let failed = || "El PDF tiene una estructura que no permite guardarlo así.".to_owned();
        let check = Self::open(bytes.clone(), password, self.name.clone()).map_err(|_| failed())?;
        if check.sizes != self.sizes || (options.password.is_some() != check.is_encrypted()) {
            return Err(failed());
        }
        Ok(bytes)
    }

    fn rewrite(&self, options: &Rewrite<'_>) -> Result<Vec<u8>, String> {
        let xref = self.pdf.xref();
        let root_id = xref.root_id();
        let key = options.password.map(Key::new).transpose()?;
        let update = Update::new(self).ok();
        let mut reach = Reach::new(self, options.clean);
        // Las máscaras de transparencia no admiten la compresión con pérdida.
        let mut masks = HashSet::new();
        let mut file = File {
            out: if key.is_some() {
                b"%PDF-2.0\n%\xE2\xE3\xCF\xD3\n".to_vec()
            } else {
                b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec()
            },
            table: BTreeMap::new(),
            small: Vec::new(),
        };
        reach.link(root_id);
        let info = update.as_ref().and_then(|u| u.reference("Info"));
        let info = info.and_then(|id| reach.link(id));

        let mut root = Vec::new();
        let mut last = root_id.obj_number;
        let mut done = 0;
        while let Some(id) = reach.queue.pop_front() {
            done += 1;
            if !(options.progress)(done, reach.known.len()) {
                return Err(CANCELLED.into());
            }
            last = last.max(id.obj_number);
            let Some(object) = xref.get::<Object<'_>>(id) else {
                continue;
            };
            let mut body = Vec::new();
            let mut link = |id| reach.link(id);
            let mut printer = Printer {
                links: &mut link,
                key: key.as_ref(),
            };
            match &object {
                Object::Stream(stream) => {
                    if let Some(mask) = stream.dict().get_ref("SMask") {
                        masks.insert(ObjectIdentifier::from(mask));
                    }
                    let is_mask = masks.contains(&id);
                    let small = options
                        .compress
                        .then(|| shrink(stream, options.images.as_ref(), is_mask))
                        .flatten();
                    match small {
                        Some(s) => {
                            printer.stream(&mut body, stream.dict(), &s.skip, &s.extra, &s.data)?;
                        }
                        None => printer.copy_stream(&mut body, stream)?,
                    }
                }
                Object::Dict(dict) => {
                    let skip: &[&str] = if id == root_id && options.clean {
                        &["Outlines", "StructTreeRoot", "MarkInfo", "PageLabels"]
                    } else if options.compress || options.clean {
                        // Datos privados de los programas que lo hicieron, y miniaturas que
                        // muestran la página como era.
                        &["PieceInfo", "Thumb"]
                    } else {
                        &[]
                    };
                    body.extend_from_slice(b"<<");
                    printer.entries(&mut body, dict, skip)?;
                    body.extend_from_slice(b">>");
                }
                other => printer.object(&mut body, other)?,
            }
            if id == root_id {
                root = body;
            } else if key.is_some() || id.gen_number != 0 || matches!(object, Object::Stream(_)) {
                file.put(id, &body);
            } else {
                file.small.push((id.obj_number, body));
            }
        }

        let mut next = last + 1;
        if options.clean
            && let Some(id) = self.write_outline(&mut file, &mut next, key.as_ref())?
        {
            root = replace_entry(&root, "Outlines", format!("{id} 0 R").as_bytes())
                .ok_or_else(unreadable)?;
        }
        file.put(root_id, &root);
        file.pack(&mut next)?;
        let mut trailer = format!("/Root {} {} R", root_id.obj_number, root_id.gen_number);
        if let Some(info) = info {
            trailer += &format!("/Info {} {} R", info.obj_number, info.gen_number);
        }
        if let Some(id) = update.as_ref().and_then(Update::id) {
            trailer += &format!("/ID {id}");
        } else if key.is_some() {
            trailer += "/ID[<00><00>]";
        }
        if let Some(key) = &key {
            file.put(ObjectIdentifier::new(next, 0), key.dict.as_bytes());
            trailer += &format!("/Encrypt {next} 0 R");
            next += 1;
        }
        file.finish(next, &trailer)
    }

    /// Escribe el índice de nuevo, sin lo que llevaba a páginas que ya no están.
    fn write_outline(
        &self,
        file: &mut File,
        next: &mut u32,
        key: Option<&Key>,
    ) -> Result<Option<u32>, String> {
        let items = alive(&self.outline);
        if items.is_empty() {
            return Ok(None);
        }
        let id = *next;
        *next += 1;
        let (first, last, count) = self.write_outline_level(file, next, &items, id, key)?;
        let body = format!("<</Type/Outlines/First {first} 0 R/Last {last} 0 R/Count {count}>>");
        file.put(ObjectIdentifier::new(id, 0), body.as_bytes());
        Ok(Some(id))
    }

    fn write_outline_level(
        &self,
        file: &mut File,
        next: &mut u32,
        items: &[OutlineItem],
        parent: u32,
        key: Option<&Key>,
    ) -> Result<(u32, u32, usize), String> {
        let first = *next;
        *next += items.len() as u32;
        for (i, item) in items.iter().enumerate() {
            let id = first + i as u32;
            let mut body = b"<</Title ".to_vec();
            match key {
                Some(key) => {
                    let utf16 = item.title.encode_utf16().flat_map(u16::to_be_bytes);
                    let title: Vec<u8> = [0xFE, 0xFF].into_iter().chain(utf16).collect();
                    string(&mut body, &key.encrypt(&title)?);
                }
                None => body.extend_from_slice(text_string(&item.title).as_bytes()),
            }
            let mut rest = format!("/Parent {parent} 0 R");
            if i > 0 {
                rest += &format!("/Prev {} 0 R", id - 1);
            }
            if i + 1 < items.len() {
                rest += &format!("/Next {} 0 R", id + 1);
            }
            if let Some(dest) = item.dest
                && let Some(page) = self.pdf.pages().get(dest.page)
                && let Some(page_id) = page.raw().obj_id()
            {
                let to_pdf = page.initial_transform(true).to_kurbo().inverse();
                let top = to_pdf * Point::new(0.0, dest.y.unwrap_or(0.0).into());
                rest += &format!(
                    "/Dest[{} {} R/XYZ null {:.1} null]",
                    page_id.obj_number, page_id.gen_number, top.y
                );
            }
            if !item.children.is_empty() {
                let (a, b, n) = self.write_outline_level(file, next, &item.children, id, key)?;
                // Negativo: se muestra cerrado.
                rest += &format!("/First {a} 0 R/Last {b} 0 R/Count -{n}");
            }
            body.extend_from_slice(rest.as_bytes());
            body.extend_from_slice(b">>");
            file.put(ObjectIdentifier::new(id, 0), &body);
        }
        Ok((first, first + items.len() as u32 - 1, items.len()))
    }
}

/// Entradas del índice que llevan a algún lado, o tienen adentro alguna que lo hace.
fn alive(items: &[OutlineItem]) -> Vec<OutlineItem> {
    let items = items.iter().map(|item| OutlineItem {
        children: alive(&item.children),
        ..item.clone()
    });
    items
        .filter(|i| i.dest.is_some() || !i.children.is_empty())
        .collect()
}
