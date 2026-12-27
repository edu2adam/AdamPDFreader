//! Pruebas de punta a punta del motor, con PDF reales chicos (ver `tests/pdf`).

use adam_pdf_reader::model::compare::{ChangeKind, compare};
use adam_pdf_reader::model::document::OpenDocument;
use adam_pdf_reader::model::file::Source;
use adam_pdf_reader::model::ocr::{Picture as Scan, Reader};
use adam_pdf_reader::model::pdf::annotations::{Annotation, Changes, Kind};
use adam_pdf_reader::model::pdf::contents::Word;
use adam_pdf_reader::model::pdf::form::{Field, FieldKind, OFF};
use adam_pdf_reader::model::pdf::redact::{Zones, picture};
use adam_pdf_reader::model::pdf::render::{Job, JobKind, render};
use adam_pdf_reader::model::pdf::rewrite::Rewrite;
use adam_pdf_reader::model::pdf::shrink::Images;
use adam_pdf_reader::model::pdf::sign::{Details, Identity, IdentityError, Integrity};
use adam_pdf_reader::model::pdf::text::PageText;
use adam_pdf_reader::model::pdf::{Document, LinkTarget, OpenError};
use adam_pdf_reader::model::print::printable;
use adam_pdf_reader::model::search::Search;
use adam_pdf_reader::model::signature::{Drawn, Picture, Signature};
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
    let highlight = Annotation::new(
        0,
        Kind::Highlight,
        text.highlight_rects(search.matches[&0][0].clone()),
        [255, 226, 77],
    );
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
                text: "Un comentario".into(),
                ..Annotation::new(0, kind, line.clone(), kind.color(3))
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
                edited: &[(
                    marks[3].clone(),
                    marks[3].annotation.with_text("Otro".into(), doc.sizes[0]),
                )],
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

/// Un dibujo de cada clase, un texto y las dos formas de firmar.
fn drawings(doc: &Document) -> Vec<Annotation> {
    let red = [205, 20, 20];
    let wave: Vec<[f32; 2]> = (0..60)
        .map(|i| [60.0 + i as f32 * 2.0, 300.0 + (i as f32 / 6.0).sin() * 15.0])
        .collect();
    let mut out = vec![Annotation::drawing(0, Kind::Ink, &wave, red, 2.5).unwrap()];
    for (i, kind) in [Kind::Line, Kind::Arrow, Kind::Rectangle, Kind::Ellipse]
        .into_iter()
        .enumerate()
    {
        let y = 340.0 + 30.0 * i as f32;
        let corners = [[60.0, y], [180.0, y + 22.0]];
        out.push(Annotation::drawing(0, kind, &corners, [20, 110, 220], 1.0).unwrap());
    }
    let text = Annotation::free_text(0, (220.0, 300.0), red, 14.0);
    out.push(text.with_text(
        "Revisar la función ñandú\nsegundo (2) renglón".into(),
        doc.sizes[0],
    ));
    let drawn = Signature::Drawn(Drawn {
        strokes: vec![wave.clone(), vec![[60.0, 320.0], [170.0, 318.0]]],
        color: [20, 50, 160],
    });
    out.push(drawn.annotation(0, (300.0, 400.0), doc.sizes[0]));
    let rgba = (0..80 * 40).flat_map(|i| match (i / 80 + i % 80) % 16 {
        0..8 => [10, 120, 60, 255],
        _ => [0, 0, 0, 0],
    });
    let picture = Signature::Picture(Arc::new(Picture {
        width: 80,
        height: 40,
        rgba: rgba.collect(),
    }));
    out.push(picture.annotation(0, (300.0, 480.0), doc.sizes[0]));
    out
}

#[test]
fn dibuja_escribe_y_firma() {
    for name in ["basico.pdf", "girado.pdf", "comprimido.pdf"] {
        let doc = open(name, "").unwrap();
        let added = drawings(&doc);
        let save = |doc: &Document, changes: &Changes| {
            let bytes = doc.with_changes(changes).unwrap();
            (doc.reopen(bytes.clone()).unwrap(), bytes)
        };
        let changes = Changes {
            added: &added,
            ..Changes::default()
        };
        let (new, bytes) = save(&doc, &changes);
        if let Ok(dir) = std::env::var("GUARDAR_PRUEBAS") {
            std::fs::write(format!("{dir}/dibujado-{name}"), &**bytes).unwrap();
        }
        let marks = new.marks(0);
        assert_eq!(marks.len(), added.len(), "{name}");
        for (mark, original) in marks.iter().zip(&added) {
            assert!(mark.matches(original), "{name}: {mark:#?}\n{original:#?}");
            assert!(mark.has_appearance);
        }

        // Se ve igual antes de guardarlo que después.
        let cache = hayro::RenderCache::new();
        let (w, h) = doc.sizes[0];
        let job = Job::new(JobKind::Page, 0, (w as u16, h as u16), 1.0, 0, false);
        let lines: Vec<Annotation> = (added.iter())
            .filter(|a| a.kind.is_drawing())
            .cloned()
            .collect();
        let before = render(&doc, &cache, &job, &lines);
        let cache = hayro::RenderCache::new();
        let changes = Changes {
            added: &lines,
            ..Changes::default()
        };
        let (only_lines, _) = save(&doc, &changes);
        let after = render(&only_lines, &cache, &job, &[]);
        let clean = render(&doc, &hayro::RenderCache::new(), &job, &[]);
        let different = |a: &eframe::egui::ColorImage, b: &eframe::egui::ColorImage| {
            let far = |(a, b): &(&eframe::egui::Color32, &eframe::egui::Color32)| {
                a.r().abs_diff(b.r()) > 90 || a.b().abs_diff(b.b()) > 90
            };
            a.pixels().iter().zip(b.pixels()).filter(far).count()
        };
        assert!(different(&before, &clean) > 500, "{name}: no se dibujó");
        assert!(different(&before, &after) < 15, "{name}");

        // Mover y cambiar lo que ya está en el PDF.
        for (i, mark) in marks.iter().enumerate() {
            let old = &mark.annotation;
            let [x0, y0, x1, y1] = old.rects[0];
            let mut target = old.placed_in([x0 + 30.0, y0 + 40.0, x1 + 30.0, y1 + 40.0]);
            if old.kind == Kind::FreeText {
                target = target.with_text("Otro".into(), doc.sizes[0]);
            }
            let changes = Changes {
                edited: &[(mark.clone(), target.clone())],
                ..Changes::default()
            };
            let (moved, _) = save(&new, &changes);
            let after = moved.marks(0);
            assert_eq!(after.len(), marks.len());
            assert!(after[i].matches(&target), "{name}: {:#?}", after[i]);
        }
    }
    // En un PDF protegido se puede dibujar, pero no escribir ni firmar.
    let doc = open("con-clave.pdf", "clave").unwrap();
    for annotation in drawings(&doc) {
        let result = doc.with_changes(&Changes {
            added: std::slice::from_ref(&annotation),
            ..Changes::default()
        });
        assert_eq!(result.is_ok(), annotation.kind.is_drawing());
        if let Ok(bytes) = result {
            let mark = doc.reopen(bytes).unwrap().marks(0).pop().unwrap();
            assert!(mark.matches(&annotation) && !mark.has_appearance);
        }
    }
}

#[test]
fn recupera_el_texto_marcado() {
    let doc = open("basico.pdf", "").unwrap();
    let page = PageText::extract(&doc, 0);
    let mut search = Search::default();
    search.set_query("transferencia del proceso", 0);
    search.add_page(0, &page.chars);
    let rects = page.highlight_rects(search.matches[&0][0].clone());
    assert_eq!(page.text_in(&rects), "transferencia del proceso");
    search.set_query("palabra cortada", 0);
    search.add_page(0, &page.chars);
    let rects = page.highlight_rects(search.matches[&0][0].clone());
    assert_eq!(page.text_in(&rects), "palabra cortada");
}

/// Texto de cada página, para saber cuál es cuál.
fn titles(doc: &Document) -> Vec<String> {
    (0..doc.page_count())
        .map(|p| {
            let page = PageText::extract(doc, p);
            let text = page.text(0..page.chars.len());
            text.lines().next().unwrap_or_default().to_owned()
        })
        .collect()
}

fn keep(name: &str, bytes: &[u8]) {
    if let Ok(dir) = std::env::var("GUARDAR_PRUEBAS") {
        std::fs::write(format!("{dir}/{name}"), bytes).unwrap();
    }
}

/// Si el archivo contiene un texto, mirando también adentro de lo comprimido.
fn holds(doc: &Document, needle: &str) -> bool {
    use hayro::hayro_syntax::object::Object;
    let needle: Vec<u8> = needle.bytes().collect();
    doc.pdf.objects().into_iter().any(|object| {
        let data = match &object {
            Object::Stream(s) => s.decoded_data().map(|d| d.to_vec()).unwrap_or_default(),
            Object::Dict(d) => d.data().to_vec(),
            _ => Vec::new(),
        };
        data.windows(needle.len()).any(|w| w == needle)
    })
}

#[test]
fn cambia_las_paginas_y_vuelve_atras() {
    for name in ["basico.pdf", "comprimido.pdf"] {
        let doc = open(name, "").unwrap();
        let list = doc.page_list().unwrap();
        let before = titles(&doc);
        let new = [list[2], list[0].turned(1)];
        let changed = doc.reopen(doc.with_pages(&new).unwrap()).unwrap();
        assert_eq!(titles(&changed)[0], before[2], "{name}");
        let (w, h) = doc.sizes[0];
        assert_eq!(changed.sizes[1], (h, w), "{name}: girada");
        assert_eq!(changed.page_list().unwrap(), new);

        // Deshacer: las páginas quitadas siguen en el archivo.
        let back = changed.reopen(changed.with_pages(&list).unwrap()).unwrap();
        assert_eq!(titles(&back), before);
        assert_eq!(back.sizes, doc.sizes);

        // Al guardar, no.
        let part = Document::open(doc.extract(&[0, 2]).unwrap(), "", "x".into()).unwrap();
        keep(&format!("parte-{name}"), part.pdf.data().as_ref());
        assert_eq!(titles(&part), [before[0].clone(), before[2].clone()]);
        let names: Vec<&str> = part.outline.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(names.len(), 2, "{name}: {names:?}");
        assert!(names[1].starts_with("Capítulo 3"));
        assert_eq!(part.outline[1].dest.unwrap().page, 1);
        assert!(part.pdf.len() < doc.pdf.len() + 8);
        assert_eq!(part.title, doc.title);
    }
}

#[test]
fn lo_borrado_no_queda_en_el_archivo() {
    // Un campo completado en una página que después se quita.
    let doc = open("formulario.pdf", "").unwrap();
    let only_first = |f: &&Field| {
        let mut same = doc.fields.iter().filter(|g| g.group == f.group);
        matches!(f.kind, FieldKind::Text { .. }) && same.all(|g| g.page == 0)
    };
    let first = doc.fields.iter().find(only_first).unwrap().group;
    let doc = doc
        .reopen(doc.with_field(first, "SECRETO").unwrap())
        .unwrap();
    let text = "<FEFF0053004500430052004500540 04F>".replace(' ', "");
    assert!(holds(&doc, &text));
    let part = Document::open(doc.extract(&[1]).unwrap(), "", "x".into()).unwrap();
    keep("sin-secreto.pdf", part.pdf.data().as_ref());
    assert!(!holds(&part, "S\\000E") && !holds(&part, &text) && !holds(&part, "SECRETO"));
    assert!(part.fields.iter().all(|f| f.value != "SECRETO"));
    let expected = doc.fields.iter().filter(|f| f.page == 1).count();
    assert_eq!(part.fields.len(), expected);
}

#[test]
fn une_documentos() {
    let doc = open("basico.pdf", "").unwrap();
    let others = [
        open("formulario.pdf", "").unwrap(),
        open("comprimido.pdf", "").unwrap(),
        open("girado.pdf", "").unwrap(),
    ];
    let joined = doc.with_documents(1, &others).unwrap();
    keep("unido.pdf", &joined);
    let joined = doc.reopen(joined).unwrap();
    let sizes: Vec<(f32, f32)> = [&doc.sizes[..1]]
        .into_iter()
        .chain(others.iter().map(|o| &o.sizes[..]))
        .chain([&doc.sizes[1..]])
        .flatten()
        .copied()
        .collect();
    assert_eq!(joined.sizes, sizes);
    let count: usize = others.iter().map(Document::page_count).sum();
    assert_eq!(joined.page_count(), doc.page_count() + count);
    assert_eq!(titles(&joined)[0], titles(&doc)[0]);
    // Los formularios se siguen completando, y el índice va a donde iba.
    assert_eq!(joined.fields.len(), others[0].fields.len());
    let field = joined.fields[0].group;
    let filled = joined.with_field(field, "Ana").unwrap();
    assert_eq!(joined.reopen(filled).unwrap().fields[0].value, "Ana");
    assert_eq!(joined.outline[1].dest.unwrap().page, 1 + count);
    // Cada página se ve como en su documento.
    let look = |doc: &Document, page: usize| {
        let (w, h) = doc.sizes[page];
        let job = Job::new(JobKind::Page, page, (w as u16, h as u16), 1.0, 0, false);
        render(doc, &hayro::RenderCache::new(), &job, &[])
    };
    let mut at = 1;
    for other in &others {
        for page in 0..other.page_count() {
            assert!(look(&joined, at) == look(other, page), "página {at}");
            at += 1;
        }
    }
    // Uno protegido no se puede cambiar sin quitarle antes la contraseña.
    let locked = open("con-clave.pdf", "clave").unwrap();
    assert!(locked.with_documents(0, &others).is_err());
}

#[test]
fn pone_y_quita_la_contrasena() {
    for name in ["basico.pdf", "comprimido.pdf", "formulario.pdf"] {
        let doc = open(name, "").unwrap();
        let locked = doc
            .rewritten(&Rewrite {
                password: Some("ñandú 1"),
                ..Rewrite::default()
            })
            .unwrap();
        keep(&format!("clave-{name}"), &locked);
        let read = |password: &str| Document::open(locked.clone(), password, name.into());
        assert_eq!(read("").err(), Some(OpenError::Password));
        assert_eq!(read("otra").err(), Some(OpenError::Password));
        let same = read("ñandú 1").unwrap();
        assert_eq!(titles(&same), titles(&doc));
        assert_eq!(same.title, doc.title);
        assert_eq!(same.outline.len(), doc.outline.len());
        assert!(same.has_all_rights() && same.require_open().is_err());

        let free = same.rewritten(&Rewrite::default()).unwrap();
        keep(&format!("libre-{name}"), &free);
        let free = Document::open(free, "", name.into()).unwrap();
        assert!(!free.is_encrypted());
        assert_eq!(titles(&free), titles(&doc));
        assert_eq!(free.fields.len(), doc.fields.len());
    }
}

#[test]
fn comprime() {
    let doc = open("basico.pdf", "").unwrap();
    // Una foto grande, sin comprimir, en la primera página.
    let rgba = (0..1600 * 1200).flat_map(|i: u32| {
        let (x, y) = (i % 1600, i / 1600);
        [(x / 7) as u8, (y / 5) as u8, ((x + y) / 11) as u8, 255]
    });
    let photo = Signature::Picture(Arc::new(Picture {
        width: 1600,
        height: 1200,
        rgba: rgba.collect(),
    }));
    let photo = photo.annotation(0, (300.0, 480.0), doc.sizes[0]);
    let bytes = doc
        .with_changes(&Changes {
            added: std::slice::from_ref(&photo),
            ..Changes::default()
        })
        .unwrap();
    let doc = doc.reopen(bytes.clone()).unwrap();
    let small = |images| {
        doc.rewritten(&Rewrite {
            compress: true,
            images,
            ..Rewrite::default()
        })
        .unwrap()
    };
    let lossless = small(None);
    let photo = small(Some(Images {
        max_side: 800,
        quality: 70,
    }));
    keep("comprimido-foto.pdf", &photo);
    assert!(
        lossless.len() <= bytes.len(),
        "{} {}",
        lossless.len(),
        bytes.len()
    );
    assert!(
        photo.len() * 2 < lossless.len(),
        "{} {}",
        photo.len(),
        lossless.len()
    );
    let photo = doc.reopen(photo).unwrap();
    let job = Job::new(JobKind::Page, 0, (595, 842), 1.0, 0, false);
    let look = |d: &Document| render(d, &hayro::RenderCache::new(), &job, &[]);
    let (a, b) = (look(&doc), look(&photo));
    let far = a.pixels().iter().zip(b.pixels());
    let far = far.filter(|(a, b)| a.r().abs_diff(b.r()) > 25 || a.g().abs_diff(b.g()) > 25);
    let count = far.count();
    assert!(count < 600, "{count}");
}

#[test]
fn respeta_las_restricciones_del_autor() {
    for (name, user) in [
        ("restringido-40.pdf", ""),
        ("restringido-128.pdf", ""),
        ("restringido-aes128.pdf", "lector"),
        ("restringido-aes256.pdf", ""),
    ] {
        let doc = open(name, user).unwrap();
        assert!(!doc.has_all_rights(), "{name}");
        assert!(!doc.gives_all_rights("otra") && !doc.gives_all_rights("lector"));
        assert!(doc.gives_all_rights("duenio"), "{name}");
        // Tampoco se pueden sacar sus páginas agregándolo a otro.
        let other = open("basico.pdf", "").unwrap();
        assert!(other.with_documents(0, &[doc]).is_err());
        let owner = open(name, "duenio").unwrap();
        assert!(owner.has_all_rights());
        let free = owner.rewritten(&Rewrite::default()).unwrap();
        let free = Document::open(free, "", name.into()).unwrap();
        assert_eq!(titles(&free), titles(&other));
    }
    // Con contraseña pero sin restricciones, alcanza con haberlo abierto.
    assert!(open("con-clave.pdf", "clave").unwrap().has_all_rights());
}

fn session(name: &str) -> OpenDocument {
    let doc = Arc::new(open(name, "").unwrap());
    let source = Source::new("x.pdf".into(), name.into(), String::new());
    OpenDocument::new(doc, source, &eframe::egui::Context::default())
}

/// Páginas y cantidad de anotaciones de cada una.
fn state(document: &OpenDocument) -> Vec<(String, (f32, f32), usize)> {
    let new = |p| document.pending.iter().filter(|a| a.page == p).count();
    let doc = &document.doc;
    let pages = titles(doc).into_iter().enumerate();
    pages
        .map(|(p, title)| (title, doc.sizes[p], doc.marks(p).len() + new(p)))
        .collect()
}

#[test]
fn deshace_paginas_y_anotaciones_mezcladas() {
    let mut document = session("basico.pdf");
    let mark = |page, y| {
        let rect = vec![[80.0, y, 200.0, y + 12.0]];
        Annotation::new(page, Kind::Highlight, rect, [255, 226, 77])
    };
    let mut states = vec![state(&document)];
    let steps: [&dyn Fn(&mut OpenDocument); 7] = [
        &|d| d.annotate(vec![mark(0, 100.0)]),
        &|d| {
            d.chosen = [0].into();
            d.move_pages(3);
        },
        &|d| d.annotate(vec![mark(0, 200.0), mark(2, 300.0)]),
        &|d| {
            d.chosen = [2].into();
            d.turn_pages(1);
        },
        &|d| {
            d.chosen = [0, 1].into();
            d.delete_pages();
        },
        &|d| d.insert_documents(0, &[open("comprimido.pdf", "").unwrap()]),
        &|d| {
            let mark = d.doc.marks(3)[0].annotation.clone();
            d.remove(&mark);
        },
    ];
    for step in steps {
        step(&mut document);
        assert_eq!(document.error, None);
        states.push(state(&document));
    }
    assert_eq!(states[2][2].0, states[0][0].0, "la primera pasó al final");
    assert_eq!(states[5].len(), 1);
    for _ in 0..2 {
        for expected in states.iter().rev().skip(1) {
            document.undo();
            assert_eq!(document.error, None);
            assert_eq!(&state(&document), expected);
        }
        assert!(!document.can_undo());
        for expected in &states[1..] {
            document.redo();
            assert_eq!(&state(&document), expected);
        }
    }
    // No se puede dejar el documento sin páginas.
    document.chosen = (0..document.doc.page_count()).collect();
    document.delete_pages();
    assert!(document.error.take().is_some());
}

#[test]
fn guarda_sin_lo_quitado_y_con_contrasena() {
    let mut document = session("basico.pdf");
    let before = titles(&document.doc);
    document.toggle_bookmark(2);
    document.chosen = [1].into();
    document.delete_pages();
    assert_eq!(
        document.bookmarks[0].page, 1,
        "el marcador siguió a su página"
    );
    let saved = Document::open(document.output().unwrap(), "", "x".into()).unwrap();
    assert_eq!(titles(&saved), [before[0].clone(), before[2].clone()]);
    assert!(saved.pdf.data().as_ref().len() < document.doc.pdf.data().as_ref().len());
    assert_eq!(saved.outline.len(), 2);

    document.new_password = Some("abc".into());
    let saved = document.output().unwrap();
    assert_eq!(
        Document::open(saved.clone(), "", "x".into()).err(),
        Some(OpenError::Password)
    );
    let locked = Document::open(saved, "abc", "x".into()).unwrap();
    assert_eq!(locked.page_count(), 2);

    // Al deshacer, vuelve a ser el original.
    document.new_password = None;
    document.undo();
    let saved = Document::open(document.output().unwrap(), "", "x".into()).unwrap();
    assert_eq!(titles(&saved), before);
    assert_eq!(document.bookmarks[0].page, 2);
}

/// Texto de una página, en minúsculas.
fn text_of(doc: &Document, page: usize) -> String {
    let text = PageText::extract(doc, page);
    text.text(0..text.chars.len()).to_lowercase()
}

/// Lugares donde aparece una palabra.
fn places(doc: &Document, page: usize, word: &str) -> Vec<[f32; 4]> {
    let text = PageText::extract(doc, page);
    let mut search = Search::default();
    search.set_query(word, 0);
    search.add_page(page, &text.chars);
    let matches = search.matches.get(&page).cloned().unwrap_or_default();
    let rects = matches.into_iter().map(|m| text.highlight_rects(m));
    rects.flatten().collect()
}

fn image_of(doc: &Document, page: usize) -> hayro::vello_cpu::Pixmap {
    let settings = hayro::PixmapSettings {
        bg_color: hayro::vello_cpu::color::palette::css::WHITE,
        ..Default::default()
    };
    hayro::render(
        &doc.pdf.pages()[page],
        &hayro::RenderCache::new(),
        &Default::default(),
        &Default::default(),
        &settings,
    )
}

#[test]
fn censura_de_verdad() {
    for name in ["basico.pdf", "girado.pdf", "comprimido.pdf"] {
        let doc = open(name, "").unwrap();
        let rects = places(&doc, 0, "transferencia");
        assert!(!rects.is_empty(), "{name}");
        let zones = Zones::from([(0, rects.clone())]);
        let done = doc.redacted(&zones, &|_, _| true).unwrap();
        assert!(done.flattened.is_empty(), "{name}: no hacía falta");
        let new = doc.reopen(done.bytes).unwrap();
        let clean = Rewrite {
            clean: true,
            ..Rewrite::default()
        };
        let bytes = new.rewritten(&clean).unwrap();
        keep(&format!("censurado-{name}"), &bytes);
        let new = doc.reopen(bytes).unwrap();
        // El resto del renglón sigue estando, y en el mismo lugar.
        assert!(!text_of(&new, 0).contains("transfer"), "{name}");
        let (before, after) = (places(&doc, 0, "proceso"), places(&new, 0, "proceso"));
        assert_eq!(before.len(), after.len(), "{name}");
        for (a, b) in before.iter().flatten().zip(after.iter().flatten()) {
            assert!((a - b).abs() < 0.1, "{name}: se corrió");
        }
        assert_eq!(text_of(&doc, 1), text_of(&new, 1), "{name}");
        let image = image_of(&new, 0);
        let [x0, y0, x1, y1] = rects[0];
        let (x, y) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let i = (y as usize * usize::from(image.width()) + x as usize) * 4;
        assert_eq!(image.data_as_u8_slice()[i..i + 3], [0; 3], "{name}");
    }
}

#[test]
fn censura_campos_y_enlaces() {
    let doc = fill(&open("formulario.pdf", "").unwrap(), "notas", "Secreto 42");
    let field = field(&doc, "notas", None);
    let (page, rect) = (field.page, field.rect);
    let zones = Zones::from([(page, vec![rect])]);
    let done = doc.redacted(&zones, &|_, _| true).unwrap();
    let new = doc.reopen(done.bytes).unwrap();
    assert!(new.fields.iter().all(|f| f.name != "notas"));
    let clean = Rewrite {
        clean: true,
        ..Rewrite::default()
    };
    let new = doc.reopen(new.rewritten(&clean).unwrap()).unwrap();
    // «Secreto», como se lo escribe en el valor del campo y en su dibujo.
    for hidden in ["00530065006300720065", "5365637265746F"] {
        assert!(holds(&doc, hidden) && !holds(&new, hidden), "{hidden}");
    }

    let doc = open("basico.pdf", "").unwrap();
    let link = doc.links(0)[1].rect;
    let zones = Zones::from([(0, vec![link])]);
    let done = doc.redacted(&zones, &|_, _| true).unwrap();
    assert_eq!(doc.reopen(done.bytes).unwrap().links(0).len(), 1);
}

#[test]
fn censura_se_deshace_y_se_guarda_limpia() {
    let mut document = session("basico.pdf");
    let zones = Zones::from([(0, places(&document.doc, 0, "transferencia"))]);
    let done = document.doc.redacted(&zones, &|_, _| true).unwrap();
    assert!(document.finish_redaction(&zones, &done).is_empty());
    assert!(!text_of(&document.doc, 0).contains("transferencia"));
    // En la memoria lo viejo sigue, para poder deshacer; en el archivo no.
    let saved = document.output().unwrap();
    let saved = Document::open(saved, "", "x".into()).unwrap();
    assert!(!text_of(&saved, 0).contains("transferencia"));
    assert_eq!(text_of(&saved, 0), text_of(&document.doc, 0));
    document.undo();
    assert!(text_of(&document.doc, 0).contains("transferencia"));
    document.redo();
    assert!(!text_of(&document.doc, 0).contains("transferencia"));
}

#[test]
fn firma_y_comprueba() {
    let folder = env!("CARGO_MANIFEST_DIR");
    let data = std::fs::read(format!("{folder}/tests/certificado.p12")).unwrap();
    let wrong = Identity::open(&data, "mala").err();
    assert_eq!(wrong, Some(IdentityError::WrongPassword));
    let identity = Identity::open(&data, "prueba").unwrap();
    assert_eq!(identity.name, "Ñandú de Prueba");

    for name in [
        "basico.pdf",
        "comprimido.pdf",
        "girado.pdf",
        "formulario.pdf",
    ] {
        let doc = open(name, "").unwrap();
        assert!(doc.signatures().is_empty());
        let details = Details {
            reason: "Revisión".into(),
            place: String::new(),
            shown: Some((0, [40.0, 40.0, 240.0, 100.0])),
        };
        let bytes = doc.signed(&identity, &details).unwrap();
        keep(&format!("firmado-{name}"), &bytes);
        let open = |b: &[u8]| Document::open(Arc::new(b.to_vec()), "", "x".into()).unwrap();
        let signed = open(&bytes);
        assert_eq!(signed.fields.len(), doc.fields.len(), "{name}");
        let [signature] = &signed.signatures()[..] else {
            panic!("{name}: tiene que haber una firma");
        };
        assert_eq!(signature.integrity, Integrity::Intact, "{name}");
        assert_eq!(
            (&*signature.reason, signature.self_signed),
            ("Revisión", true)
        );
        assert!(!signature.changed_after && !signature.out_of_date);

        // Otra firma encima: la primera sigue valiendo, pero ya no es lo último.
        let second = open(&signed.signed(&identity, &Details::default()).unwrap());
        let all = second.signatures();
        let seen: Vec<_> = all.iter().map(|s| (s.integrity, s.changed_after)).collect();
        assert_eq!(
            seen,
            [(Integrity::Intact, true), (Integrity::Intact, false)],
            "{name}"
        );

        // Un solo byte distinto en lo firmado.
        let mut broken = bytes.clone();
        let at = broken.windows(5).position(|w| w == b"/Type").unwrap();
        broken[at + 4] = b'x';
        if let Ok(doc) = Document::open(Arc::new(broken), "", "x".into()) {
            let found = doc.signatures();
            assert!(found.iter().all(|s| s.integrity == Integrity::Broken));
        }
    }
}

#[test]
fn compara_dos_versiones() {
    let old = open("basico.pdf", "").unwrap();
    let (same, without_text) = compare(&old, &old, &|_, _| true).unwrap();
    assert!(same.is_empty() && !without_text);

    let zones = Zones::from([(1, places(&old, 1, "transferencia"))]);
    let count = zones[&1].len();
    let done = old.redacted(&zones, &|_, _| true).unwrap();
    let new = old.reopen(done.bytes).unwrap();
    let (changes, _) = compare(&old, &new, &|_, _| true).unwrap();
    assert_eq!(changes.len(), count);
    for change in &changes {
        assert_eq!(change.kind, ChangeKind::Removed);
        assert_eq!((change.old.page, change.new.page), (1, 1));
        assert!(change.old.text.contains("transferencia") && change.new.rects.is_empty());
    }
    // Sin una página entera.
    let list = old.page_list().unwrap();
    let new = old.reopen(old.with_pages(&list[1..]).unwrap()).unwrap();
    let (changes, _) = compare(&new, &old, &|_, _| true).unwrap();
    assert!(
        changes
            .iter()
            .any(|c| c.kind == ChangeKind::Added && c.new.page == 0)
    );
}

#[test]
fn reconoce_el_texto_de_una_hoja_escaneada() {
    // Una página dibujada, sin su texto: como la que hace un escáner.
    let source = open("basico.pdf", "").unwrap();
    let (width, height, mut rgb) = picture(&source, 0, 130.0);
    let height = height / 4;
    rgb.truncate(width * height * 3);
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/modelos");
    let read = |name: &str| std::fs::read(format!("{folder}/{name}")).unwrap();
    let letters = String::from_utf8(read("letras.txt")).unwrap();
    let reader = Reader::new(
        read("detectar.onnx").into(),
        read("reconocer.onnx").into(),
        &letters,
    );
    let image = Scan { width, height, rgb };
    let words = reader.unwrap().words(&image, &|_| true).unwrap();
    let all: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
    let all = all.join(" ");
    assert!(
        all.contains("Línea 1: la función de transferencia"),
        "{all}"
    );

    // Se agrega a una página vacía, y se lo encuentra en el mismo lugar que el original.
    let scale = source.sizes[0].0 / width as f32;
    let words: Vec<Word> = (words.into_iter())
        .map(|w| Word {
            start: w.start.map(|v| v * scale),
            width: w.width * scale,
            height: w.height * scale,
            ..w
        })
        .collect();
    let mut blank = source.body(0).unwrap();
    blank.contents = b"[]".to_vec();
    let blank = source
        .reopen(source.with_bodies(&[blank]).unwrap())
        .unwrap();
    assert!(PageText::extract(&blank, 0).chars.is_empty());
    let new = blank.with_words(&[(0, words)]).unwrap();
    keep("reconocido.pdf", &new);
    let new = blank.reopen(new).unwrap();
    assert!(PageText::extract(&new, 0).is_hidden);
    let (a, b) = (
        places(&source, 0, "función")[0],
        places(&new, 0, "función")[0],
    );
    assert!(
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 3.0),
        "{a:?} {b:?}"
    );
    // No cambia lo que se ve.
    let look = |d: &Document| image_of(d, 0).data_as_u8_slice().to_vec();
    assert_eq!(look(&blank), look(&new));
}
