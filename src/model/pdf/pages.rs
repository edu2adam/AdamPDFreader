//! Cambiar las páginas de un documento: orden, giro, quitar, sumar las de otros y separar.

use super::Document;
use super::rewrite::{Printer, Rewrite};
use super::update::{Update, array_items, dict_entries, remove_entry, replace_entry};
use hayro::hayro_syntax::object::{Array, Dict, Name, Object, ObjectIdentifier};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// Lo que una página puede tomar del grupo al que pertenece.
const INHERITED: [&str; 4] = ["Resources", "MediaBox", "CropBox", "Rotate"];

/// Una página del documento, tal como la nombra el archivo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageEntry {
    pub id: ObjectIdentifier,
    /// Giro guardado en el archivo, en grados.
    pub rotation: i32,
}

impl PageEntry {
    /// La misma, con cuartos de vuelta de más en sentido horario.
    pub fn turned(self, quarters: i32) -> Self {
        Self {
            rotation: (self.rotation + quarters * 90).rem_euclid(360),
            ..self
        }
    }
}

fn failed() -> String {
    "El PDF tiene una estructura que no permite cambiar sus páginas.".into()
}

/// Bytes del valor de una clave, de la página o del grupo del que lo toma.
fn inherited(page: &Dict<'_>, key: &str) -> Option<Vec<u8>> {
    let mut node = page.clone();
    for _ in 0..64 {
        if node.contains_key(key) {
            let data = node.data();
            let (_, range) = dict_entries(data)?.into_iter().find(|(k, _)| k == key)?;
            return Some(data[range].to_vec());
        }
        node = node.get::<Dict<'_>>("Parent")?;
    }
    None
}

impl Document {
    /// Las páginas en su orden actual.
    pub fn page_list(&self) -> Result<Vec<PageEntry>, String> {
        let pages = self.pdf.pages().iter();
        pages
            .map(|page| {
                let raw = page.raw();
                let mut node = raw.clone();
                let mut rotation = node.get::<i32>("Rotate");
                for _ in 0..64 {
                    let Some(parent) = node.get::<Dict<'_>>("Parent") else {
                        break;
                    };
                    if rotation.is_some() {
                        break;
                    }
                    node = parent;
                    rotation = node.get::<i32>("Rotate");
                }
                Some(PageEntry {
                    id: raw.obj_id()?,
                    rotation: rotation.unwrap_or(0).rem_euclid(360),
                })
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(failed)
    }

    /// Bytes del documento con estas páginas, en este orden. Las que no están en la lista
    /// quedan en el archivo, sin usar: así se puede deshacer. Las saca [`Document::rewritten`].
    pub fn with_pages(&self, list: &[PageEntry]) -> Result<Arc<Vec<u8>>, String> {
        let mut update = self.start_pages()?;
        let kids: Vec<ObjectIdentifier> = list.iter().map(|p| p.id).collect();
        self.write_pages(&mut update, list, &kids)?;
        self.checked(update, list.len())
    }

    /// Bytes del documento con todas las páginas de otros, en la posición `at`.
    pub fn with_documents(&self, at: usize, others: &[Self]) -> Result<Arc<Vec<u8>>, String> {
        let mut update = self.start_pages()?;
        let list = self.page_list()?;
        let mut kids: Vec<ObjectIdentifier> = list.iter().map(|p| p.id).collect();
        let mut new = Vec::new();
        let mut fields = Vec::new();
        let mut form = None;
        for other in others {
            let copied = copy_pages(&mut update, other, self.pages_root()?)?;
            new.extend(copied.pages);
            fields.extend(copied.fields);
            form = form.or(copied.form);
        }
        let at = at.min(kids.len());
        kids.splice(at..at, new);
        self.write_pages(&mut update, &list, &kids)?;
        self.join_fields(&mut update, &fields, form, false)?;
        self.checked(update, kids.len())
    }

    /// PDF nuevo con solo algunas páginas.
    pub fn extract(&self, pages: &[usize]) -> Result<Arc<Vec<u8>>, String> {
        let list = self.page_list()?;
        let some: Vec<PageEntry> = pages.iter().map(|&p| list[p]).collect();
        let part = self.reopen(self.with_pages(&some)?).map_err(|_| failed())?;
        part.rewritten(&Rewrite {
            clean: true,
            ..Rewrite::default()
        })
    }

    fn start_pages(&self) -> Result<Update<'_>, String> {
        self.require_open()?;
        Update::new(self)
    }

    fn pages_root(&self) -> Result<ObjectIdentifier, String> {
        let catalog = self.catalog().ok_or_else(failed)?;
        let root = catalog.get_ref("Pages").ok_or_else(failed)?;
        Ok(root.into())
    }

    fn checked(&self, update: Update<'_>, count: usize) -> Result<Arc<Vec<u8>>, String> {
        let bytes = Arc::new(update.write());
        let check = self.reopen(bytes.clone()).map_err(|_| failed())?;
        if check.page_count() == count {
            Ok(bytes)
        } else {
            Err(failed())
        }
    }

    /// Pone todas las páginas en un solo grupo. `list` son las que ya eran del documento;
    /// `kids`, todas.
    fn write_pages(
        &self,
        update: &mut Update<'_>,
        list: &[PageEntry],
        kids: &[ObjectIdentifier],
    ) -> Result<(), String> {
        let xref = self.pdf.xref();
        let root_id = self.pages_root()?;
        let root = xref.get::<Dict<'_>>(root_id).ok_or_else(failed)?;
        let old = self.page_list()?;
        for entry in list {
            let page = xref.get::<Dict<'_>>(entry.id).ok_or_else(failed)?;
            let parent = page.get_ref("Parent").map(ObjectIdentifier::from);
            if parent == Some(root_id) && old.contains(entry) {
                continue;
            }
            let mut body = update.dict(&page)?;
            for key in INHERITED {
                if key != "Rotate"
                    && !page.contains_key(key)
                    && let Some(value) = inherited(&page, key)
                {
                    body = replace_entry(&body, key, &value).ok_or_else(failed)?;
                }
            }
            let parent = format!("{} {} R", root_id.obj_number, root_id.gen_number);
            let rotation = entry.rotation.to_string();
            body = replace_entry(&body, "Parent", parent.as_bytes())
                .and_then(|b| replace_entry(&b, "Rotate", rotation.as_bytes()))
                .ok_or_else(failed)?;
            update.replace(entry.id, body);
        }
        let count = kids.len().to_string();
        let kids: String = kids
            .iter()
            .map(|k| format!("{} {} R ", k.obj_number, k.gen_number))
            .collect();
        let body = update.dict(&root)?;
        let body = replace_entry(&body, "Kids", format!("[{kids}]").as_bytes())
            .and_then(|b| replace_entry(&b, "Count", count.as_bytes()))
            .ok_or_else(failed)?;
        update.replace(root_id, body);
        Ok(())
    }

    /// Suma campos al formulario del documento.
    pub(super) fn join_fields(
        &self,
        update: &mut Update<'_>,
        fields: &[ObjectIdentifier],
        form: Option<Vec<u8>>,
        signed: bool,
    ) -> Result<(), String> {
        if fields.is_empty() {
            return Ok(());
        }
        let new: String = fields
            .iter()
            .map(|f| format!("{} {} R ", f.obj_number, f.gen_number))
            .collect();
        let catalog = self.catalog().ok_or_else(failed)?;
        let own = catalog.get::<Dict<'_>>("AcroForm");
        let mut list = b"[".to_vec();
        if let Some(old) = own.as_ref().and_then(|f| f.get::<Array<'_>>("Fields")) {
            for range in array_items(old.data()).ok_or_else(failed)? {
                list.extend_from_slice(&old.data()[range]);
                list.push(b' ');
            }
        }
        list.extend_from_slice(new.as_bytes());
        list.push(b']');
        // Si no había formulario, sirven los datos generales del otro.
        let body = match &own {
            Some(own) => update.dict(own)?,
            None => form.unwrap_or_else(|| b"<<>>".to_vec()),
        };
        let body = replace_entry(&body, "Fields", &list)
            .and_then(|b| remove_entry(&b, "XFA"))
            .ok_or_else(failed)?;
        let body = if signed {
            // Avisa que hay firmas y que los cambios van siempre al final del archivo.
            replace_entry(&body, "SigFlags", b"3").ok_or_else(failed)?
        } else {
            body
        };
        if let Some(id) = catalog.get_ref("AcroForm").filter(|_| own.is_some()) {
            update.replace(id.into(), body);
        } else {
            let root = update.dict(&catalog)?;
            let root = replace_entry(&root, "AcroForm", &body).ok_or_else(failed)?;
            update.replace(self.pdf.xref().root_id(), root);
        }
        Ok(())
    }
}

struct Copied {
    pages: Vec<ObjectIdentifier>,
    fields: Vec<ObjectIdentifier>,
    /// Datos generales del formulario, sin la lista de campos.
    form: Option<Vec<u8>>,
}

/// Copia objetos de un documento a otro, dándoles números nuevos.
struct Copier<'u, 'd, 's> {
    update: &'u mut Update<'d>,
    source: &'s Document,
    /// Número en el origen → número nuevo, o `None` si no se copia.
    numbers: HashMap<ObjectIdentifier, Option<ObjectIdentifier>>,
    queue: VecDeque<ObjectIdentifier>,
}

impl Copier<'_, '_, '_> {
    fn add(&mut self, id: ObjectIdentifier) -> ObjectIdentifier {
        let new = ObjectIdentifier::new(self.update.new_id(), 0);
        self.numbers.insert(id, Some(new));
        self.queue.push_back(id);
        new
    }

    fn link(&mut self, id: ObjectIdentifier) -> Option<ObjectIdentifier> {
        if let Some(known) = self.numbers.get(&id) {
            return *known;
        }
        let kept = match self.source.pdf.xref().get::<Object<'_>>(id) {
            None => false,
            // Los grupos de páginas y las páginas sueltas son del otro documento.
            Some(Object::Dict(dict)) => !dict
                .get::<Name<'_>>("Type")
                .is_some_and(|k| matches!(k.as_str(), "Page" | "Pages" | "Catalog")),
            Some(_) => true,
        };
        if kept {
            Some(self.add(id))
        } else {
            self.numbers.insert(id, None);
            None
        }
    }

    /// Una página, con lo que tomaba de su grupo.
    fn page(&mut self, page: &Dict<'_>, parent: ObjectIdentifier) -> Result<Vec<u8>, String> {
        let mut link = |id| self.link(id);
        let mut printer = Printer {
            links: &mut link,
            key: None,
        };
        let mut body = b"<<".to_vec();
        printer.entries(&mut body, page, &["Parent", "StructParents", "B", "Tabs"])?;
        for key in INHERITED {
            let mut node = page.clone();
            for _ in 0..64 {
                if let Some(value) = node.get_raw::<Object<'_>>(key) {
                    if node.obj_id() != page.obj_id() {
                        body.extend_from_slice(format!("/{key} ").as_bytes());
                        printer.item(&mut body, &value)?;
                    }
                    break;
                }
                let Some(up) = node.get::<Dict<'_>>("Parent") else {
                    break;
                };
                node = up;
            }
        }
        let parent = format!("/Parent {} {} R>>", parent.obj_number, parent.gen_number);
        body.extend_from_slice(parent.as_bytes());
        Ok(body)
    }

    fn other(&mut self, object: &Object<'_>) -> Result<Vec<u8>, String> {
        let mut link = |id| self.link(id);
        let mut printer = Printer {
            links: &mut link,
            key: None,
        };
        let mut body = Vec::new();
        match object {
            Object::Stream(stream) => printer.copy_stream(&mut body, stream)?,
            object => printer.object(&mut body, object)?,
        }
        Ok(body)
    }
}

/// Copia las páginas de otro documento, con todo lo que usan.
fn copy_pages(
    update: &mut Update<'_>,
    source: &Document,
    parent: ObjectIdentifier,
) -> Result<Copied, String> {
    if !source.has_all_rights() {
        return Err(format!(
            "{} está protegido por su autor: no permite usar sus páginas.",
            source.name
        ));
    }
    let mut copier = Copier {
        update,
        source,
        numbers: HashMap::new(),
        queue: VecDeque::new(),
    };
    let mut pages = HashMap::new();
    let mut order = Vec::new();
    for page in source.pdf.pages().iter() {
        let id = page.raw().obj_id().ok_or_else(failed)?;
        order.push(copier.add(id));
        pages.insert(id, page.raw());
    }
    let mut fields = Vec::new();
    let mut general = None;
    let catalog = source.catalog();
    if let Some(form) = catalog.and_then(|c| c.get::<Dict<'_>>("AcroForm")) {
        let list = form.get::<Array<'_>>("Fields");
        for field in list.iter().flat_map(Array::raw_iter) {
            let id = field.as_obj_ref().map(ObjectIdentifier::from);
            fields.extend(id.and_then(|id| copier.link(id)));
        }
        let mut link = |id| copier.link(id);
        let mut printer = Printer {
            links: &mut link,
            key: None,
        };
        let mut body = b"<<".to_vec();
        printer.entries(&mut body, &form, &["Fields", "XFA", "CO"])?;
        body.extend_from_slice(b">>");
        general = Some(body);
    }
    while let Some(id) = copier.queue.pop_front() {
        let body = match (pages.get(&id), source.pdf.xref().get::<Object<'_>>(id)) {
            (Some(page), _) => copier.page(page, parent)?,
            (None, Some(object)) => copier.other(&object)?,
            (None, None) => b"null".to_vec(),
        };
        if let Some(Some(new)) = copier.numbers.get(&id) {
            copier.update.replace(*new, body);
        }
    }
    Ok(Copied {
        pages: order,
        fields,
        form: general,
    })
}
