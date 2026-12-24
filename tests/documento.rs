//! Pruebas de punta a punta del motor, con PDF reales chicos (ver `tests/pdf`).

use adam_pdf_reader::model::pdf::annotations::{Annotation, Changes, Kind};
use adam_pdf_reader::model::pdf::form::{Field, FieldKind, OFF};
use adam_pdf_reader::model::pdf::render::{Job, JobKind, render};
use adam_pdf_reader::model::pdf::text::PageText;
use adam_pdf_reader::model::pdf::{Document, LinkTarget, OpenError};
use adam_pdf_reader::model::print::printable;
use adam_pdf_reader::model::search::Search;
use std::sync::Arc;

fn open(name: &str, password: &str) -> Result<Document, OpenError> {
    let path = format!("{}/tests/pdf/{name}", env!("CARGO_MANIFEST_DIR"));
    let data = std::fs::read(path).unwrap();
    Document::open(Arc::new(data), password, name.into())
}

#[test]
fn lee_datos_indice_y_enlaces() {
    let doc = open("basico.pdf", "").unwrap();
    assert_eq!(doc.page_count(), 3);
    assert_eq!(doc.title.as_deref(), Some("Guía de prueba — ñandú"));
    let (w, h) = doc.sizes[2];
    assert!(w > h, "la página 3 es apaisada");

    assert_eq!(doc.outline.len(), 3);
    assert_eq!(doc.outline[1].title, "Capítulo 2: Señales");
    assert_eq!(doc.outline[1].dest.unwrap().page, 1);

    let links = doc.links(0);
    assert_eq!(links.len(), 2);
    assert!(matches!(&links[0].target, LinkTarget::Internal(d) if d.page == 1));
    assert_eq!(
        links[1].target,
        LinkTarget::Url("https://example.com/".into())
    );
}

#[test]
fn pide_la_clave_y_abre_con_la_correcta() {
    assert_eq!(open("con-clave.pdf", "").err(), Some(OpenError::Password));
    assert_eq!(
        open("con-clave.pdf", "mala").err(),
        Some(OpenError::Password)
    );
    let doc = open("con-clave.pdf", "clave").unwrap();
    let text = PageText::extract(&doc, 0);
    assert!(text.text(0..text.chars.len()).contains("Capítulo 1"));
    // Los textos del índice también van cifrados dentro del archivo.
    assert_eq!(doc.outline[0].title, "Capítulo 1: Señales");
}

#[test]
fn extrae_texto_en_su_lugar() {
    let doc = open("basico.pdf", "").unwrap();
    let page = PageText::extract(&doc, 0);
    let text = page.text(0..page.chars.len());
    let line = "Línea 1: la función de transferencia del proceso depende del tiempo muerto.\n";
    assert!(text.contains(line), "{text}");

    let mut search = Search::default();
    search.set_query("FUNCION de transferencia", 0);
    search.add_page(0, &page.chars);
    assert_eq!(search.total(), 4);

    // El primer renglón se dibujó en y = alto − 140 desde abajo, o sea a 140 desde arriba.
    let [x0, y0, x1, y1] = page.highlight_rects(search.matches[&0][0].clone())[0];
    assert!(y0 < 140.0 && 140.0 < y1 && y1 - y0 < 15.0, "{y0}..{y1}");
    assert!(x0 > 60.0 && x1 > x0 + 80.0);

    let word = page.word_at(x0 + 3.0, 137.0).unwrap();
    assert_eq!(page.text(word), "función");

    search.set_query("cortada al final", 0);
    search.add_page(0, &page.chars);
    assert_eq!(search.total(), 1);
}

#[test]
fn la_zona_coincide_con_la_pagina_completa() {
    let doc = open("basico.pdf", "").unwrap();
    let cache = hayro::RenderCache::new();
    let scale = 1.5;
    for rotation in 0..4 {
        let (w, h) = doc.sizes[0];
        let (w, h) = if rotation % 2 == 0 { (w, h) } else { (h, w) };
        let size = ((w * scale) as u16, (h * scale) as u16);
        let full = Job::new(JobKind::Page, 0, size, scale, rotation, false);
        let full = render(&doc, &cache, &full, &[]);
        assert!(
            full.pixels().iter().any(|p| p.r() < 100),
            "página en blanco"
        );

        let kind = JobKind::Region { x: 64, y: 128 };
        let part = Job::new(kind, 0, (300, 300), scale, rotation, false);
        let part = render(&doc, &cache, &part, &[]);
        let mut different = 0;
        for y in 0..300 {
            for x in 0..300 {
                let (a, b) = (full[(x + 64, y + 128)], part[(x, y)]);
                different += usize::from(a.r().abs_diff(b.r()) > 40);
            }
        }
        assert!(
            different < 90,
            "rotación {rotation}: {different} píxeles distintos"
        );
    }
}

/// Resalta "función de transferencia" en la primera página y abre el resultado.
fn highlighted(name: &str, password: &str) -> (Document, Document) {
    let doc = open(name, password).unwrap();
    let text = PageText::extract(&doc, 0);
    let mut search = Search::default();
    search.set_query("función de transferencia", 0);
    search.add_page(0, &text.chars);
    let highlight = Annotation {
        page: 0,
        kind: Kind::Highlight,
        text: String::new(),
        rects: text.highlight_rects(search.matches[&0][0].clone()),
        color: [255, 226, 77],
    };
    let bytes = doc
        .with_changes(&Changes {
            added: &[highlight],
            ..Changes::default()
        })
        .unwrap();
    // La actualización es incremental: el original queda intacto al principio.
    let original = std::fs::read(format!("{}/tests/pdf/{name}", env!("CARGO_MANIFEST_DIR")));
    assert!(bytes.starts_with(&original.unwrap()));
    if let Ok(dir) = std::env::var("GUARDAR_PRUEBAS") {
        std::fs::write(format!("{dir}/{name}"), &**bytes).unwrap();
    }
    let new = doc.reopen(bytes).unwrap();
    (doc, new)
}

#[test]
fn resalta_y_quita() {
    // Tabla de objetos clásica, comprimida, cifrada, y página con rotación y /Annots aparte.
    for (name, password) in [
        ("basico.pdf", ""),
        ("comprimido.pdf", ""),
        ("con-clave.pdf", "clave"),
        ("girado.pdf", ""),
    ] {
        let (doc, new) = highlighted(name, password);
        assert_eq!(new.page_count(), doc.page_count(), "{name}");
        assert_eq!(new.title, doc.title, "{name}");
        assert_eq!(new.links(0).len(), doc.links(0).len(), "{name}");
        let marks = new.marks(0);
        assert_eq!(marks.len(), 1, "{name}");
        let text = PageText::extract(&new, 0);
        let [x0, y0, x1, y1] = marks[0].annotation.rects[0];
        let middle = text.word_at((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        assert!(
            middle.is_some(),
            "{name}: el resaltado no cae sobre el texto"
        );
        assert_eq!(marks[0].annotation.color, [255, 226, 77]);

        // Se puede volver a guardar encima, y quitar.
        let bytes = new
            .with_changes(&Changes {
                removed: &[(0, marks[0].clone())],
                ..Changes::default()
            })
            .unwrap();
        let clean = new.reopen(bytes).unwrap();
        assert!(clean.marks(0).is_empty(), "{name}");
        assert_eq!(clean.links(0).len(), doc.links(0).len(), "{name}");

        // Deshacer: vuelve exactamente el mismo.
        let bytes = clean
            .with_changes(&Changes {
                restored: &[(0, marks[0].clone())],
                ..Changes::default()
            })
            .unwrap();
        let back = clean.reopen(bytes).unwrap().marks(0);
        assert_eq!(back.len(), 1, "{name}");
        assert_eq!(
            (back[0].id, &back[0].annotation),
            (marks[0].id, &marks[0].annotation)
        );
        assert!(back[0].matches(&marks[0].annotation), "{name}");
    }
}

#[test]
fn el_resaltado_se_dibuja_debajo_del_texto() {
    let (_, new) = highlighted("basico.pdf", "");
    let [x0, y0, x1, y1] = new.marks(0)[0].annotation.rects[0];
    let (w, h) = new.sizes[0];
    let size = ((w * 2.0) as u16, (h * 2.0) as u16);
    let job = Job::new(JobKind::Page, 0, size, 2.0, 0, false);
    let image = render(&new, &hayro::RenderCache::new(), &job, &[]);
    let mut yellow = 0;
    let mut dark = 0;
    for y in (y0 * 2.0) as usize + 1..(y1 * 2.0) as usize - 1 {
        for x in (x0 * 2.0) as usize + 1..(x1 * 2.0) as usize - 1 {
            let p = image[(x, y)];
            yellow += usize::from(p.r() > 240 && p.b() < 100);
            dark += usize::from(p.r() < 80);
        }
    }
    assert!(
        yellow > 1000 && dark > 100,
        "amarillo {yellow}, letras {dark}"
    );
}

/// Un campo por su nombre; de los grupos de opciones, el que tiene ese valor.
fn field<'a>(doc: &'a Document, name: &str, on: Option<&str>) -> &'a Field {
    doc.fields
        .iter()
        .find(|f| {
            f.name == name
                && on.is_none_or(|v| matches!(&f.kind, FieldKind::Check { on, .. } if on == v))
        })
        .unwrap_or_else(|| panic!("falta el campo {name}"))
}

fn fill(doc: &Document, name: &str, value: &str) -> Document {
    let bytes = doc.with_field(field(doc, name, None).group, value).unwrap();
    doc.reopen(bytes).unwrap()
}

/// Cuántos píxeles oscuros hay dentro de un campo.
fn ink(doc: &Document, field: &Field) -> usize {
    let (w, h) = doc.sizes[field.page];
    let size = ((w * 2.0) as u16, (h * 2.0) as u16);
    let job = Job::new(JobKind::Page, field.page, size, 2.0, 0, false);
    let image = render(doc, &hayro::RenderCache::new(), &job, &[]);
    let [x0, y0, x1, y1] = field.rect.map(|c| (c * 2.0) as usize);
    let inside = (y0 + 4..y1 - 4).flat_map(|y| (x0 + 4..x1 - 4).map(move |x| (x, y)));
    inside.filter(|&p| image[p].r() < 110).count()
}

#[test]
fn lee_los_campos_del_formulario() {
    let doc = open("formulario.pdf", "").unwrap();
    assert_eq!(doc.fields.len(), 12);
    let name = field(&doc, "Nombre completo", None);
    assert_eq!((name.page, name.read_only), (0, false));
    assert!(field(&doc, "fijo", None).read_only);
    let dni = &field(&doc, "dni", None).kind;
    assert!(
        matches!(
            dni,
            FieldKind::Text {
                comb: true,
                max_len: Some(8),
                ..
            }
        ),
        "{dni:?}"
    );
    let notes = &field(&doc, "notas", None).kind;
    assert!(matches!(
        notes,
        FieldKind::Text {
            multiline: true,
            ..
        }
    ));
    let province = field(&doc, "provincia", None);
    assert_eq!(province.value, "SF");
    let FieldKind::Choice { options, list, .. } = &province.kind else {
        panic!("{province:?}");
    };
    assert_eq!(options[0], ("CB".into(), "Córdoba".into()));
    assert!(!list);
}

#[test]
fn completa_el_formulario() {
    let doc = open("formulario.pdf", "").unwrap();
    let original = doc.pdf.data().as_ref().to_vec();
    let long = "Primera línea con ñ y tildes, bastante larga para que se corte sola.\nSegunda.";
    let mut new = doc;
    for (name, value) in [
        ("Nombre completo", "Adán Núñez €"),
        ("dni", "12345678"),
        ("notas", long),
        ("provincia", "MZ"),
        ("materia", "Física"),
        ("ciudad", "Río Cuarto"),
    ] {
        let before = ink(&new, field(&new, name, None));
        new = fill(&new, name, value);
        let after = field(&new, name, None);
        assert_eq!(after.value, value);
        if name != "provincia" && name != "materia" {
            assert!(ink(&new, after) > before + 20, "{name}: no se dibujó");
        }
    }
    // El mismo campo aparece en las dos páginas, y cambia en las dos.
    let copies: Vec<_> = new
        .fields
        .iter()
        .filter(|f| f.name == "Nombre completo")
        .collect();
    assert_eq!(copies.len(), 2);
    for copy in copies {
        assert_eq!(copy.value, "Adán Núñez €");
        assert!(ink(&new, copy) > 100);
    }

    // Casilla: marcar y desmarcar.
    let on = match &field(&new, "acepto", None).kind {
        FieldKind::Check { on, radio: false } => on.clone(),
        other => panic!("{other:?}"),
    };
    let empty = ink(&new, field(&new, "acepto", None));
    new = fill(&new, "acepto", &on);
    assert!(field(&new, "acepto", None).is_checked());
    assert!(ink(&new, field(&new, "acepto", None)) > empty);
    new = fill(&new, "acepto", OFF);
    assert!(!field(&new, "acepto", None).is_checked());
    new = fill(&new, "acepto", &on);

    // Opciones: al marcar una se desmarca la otra.
    for chosen in ["tarde", "noche"] {
        new = fill(&new, "turno", chosen);
        for value in ["manana", "tarde", "noche"] {
            let checked = field(&new, "turno", Some(value)).is_checked();
            assert_eq!(checked, value == chosen, "{value}");
        }
    }

    let bytes = new.pdf.data().as_ref();
    assert!(bytes.starts_with(&original));
    if let Ok(dir) = std::env::var("GUARDAR_PRUEBAS") {
        std::fs::write(format!("{dir}/formulario.pdf"), bytes).unwrap();
    }
}

#[test]
fn anota_de_todas_las_formas() {
    for (name, password) in [
        ("basico.pdf", ""),
        ("girado.pdf", ""),
        ("comprimido.pdf", ""),
    ] {
        let doc = open(name, password).unwrap();
        let text = PageText::extract(&doc, 0);
        let line = text.highlight_rects(0..12);
        let mut added: Vec<Annotation> = [Kind::Highlight, Kind::Underline, Kind::StrikeOut]
            .into_iter()
            .map(|kind| Annotation {
                page: 0,
                kind,
                rects: line.clone(),
                color: kind.color(3),
                text: "Un comentario".into(),
            })
            .collect();
        let mut note = Annotation::note(&doc, 0, (300.0, 200.0), 0);
        note.text = "Nota con ñ, 你好\ny otro renglón (con paréntesis)".into();
        added.push(note);
        let bytes = doc
            .with_changes(&Changes {
                added: &added,
                ..Changes::default()
            })
            .unwrap();
        if let Ok(dir) = std::env::var("GUARDAR_PRUEBAS") {
            std::fs::write(format!("{dir}/anotado-{name}"), &**bytes).unwrap();
        }
        let new = doc.reopen(bytes).unwrap();
        let marks = new.marks(0);
        assert_eq!(marks.len(), 4, "{name}");
        for (mark, original) in marks.iter().zip(&added) {
            assert!(mark.matches(original), "{name}: {mark:?}");
            assert!(mark.has_appearance);
        }

        // Cambiar el texto de una que ya está en el PDF.
        let bytes = new
            .with_changes(&Changes {
                texts: &[(marks[3].clone(), "Otro".into())],
                ..Changes::default()
            })
            .unwrap();
        let again = new.reopen(bytes).unwrap().marks(0);
        assert_eq!(again.len(), 4);
        assert_eq!(again[3].annotation.text, "Otro");
        assert_eq!(again[0].annotation, marks[0].annotation);
    }
    // En un PDF protegido se puede marcar, pero no escribir textos.
    let doc = open("con-clave.pdf", "clave").unwrap();
    assert!(doc.is_encrypted());
    let mut annotation = Annotation::note(&doc, 0, (100.0, 100.0), 0);
    let changes = |a: &Annotation| {
        doc.with_changes(&Changes {
            added: std::slice::from_ref(a),
            ..Changes::default()
        })
    };
    assert!(changes(&annotation).is_ok());
    annotation.text = "x".into();
    assert!(changes(&annotation).is_err());
}

#[test]
fn imprime_los_protegidos_como_imagenes() {
    let doc = open("con-clave.pdf", "clave").unwrap();
    let copy = Document::open(Arc::new(printable(&doc)), "", "copia".into()).unwrap();
    assert!(!copy.is_encrypted());
    assert_eq!(copy.sizes, doc.sizes);
    let same = open("basico.pdf", "").unwrap();
    assert_eq!(printable(&same), same.pdf.data().as_ref());
}
