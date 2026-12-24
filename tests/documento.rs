//! Pruebas de punta a punta del motor, con PDF reales chicos (ver `tests/pdf`).

use adam_pdf_reader::pdf::highlight::Highlight;
use adam_pdf_reader::pdf::render::{Job, JobKind, render};
use adam_pdf_reader::pdf::text::PageText;
use adam_pdf_reader::pdf::{Document, LinkTarget, OpenError};
use adam_pdf_reader::search::Search;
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
    let highlight = Highlight {
        page: 0,
        rects: text.highlight_rects(search.matches[&0][0].clone()),
        color: [255, 226, 77],
    };
    let bytes = doc.with_changes(&[highlight], &[], &[]).unwrap();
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
        let [x0, y0, x1, y1] = marks[0].rects[0];
        let middle = text.word_at((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        assert!(
            middle.is_some(),
            "{name}: el resaltado no cae sobre el texto"
        );
        assert_eq!(marks[0].color, [255, 226, 77]);

        // Se puede volver a guardar encima, y quitar.
        let bytes = new
            .with_changes(&[], &[(0, marks[0].clone())], &[])
            .unwrap();
        let clean = new.reopen(bytes).unwrap();
        assert!(clean.marks(0).is_empty(), "{name}");
        assert_eq!(clean.links(0).len(), doc.links(0).len(), "{name}");

        // Deshacer: vuelve exactamente el mismo.
        let bytes = clean
            .with_changes(&[], &[], &[(0, marks[0].clone())])
            .unwrap();
        let back = clean.reopen(bytes).unwrap().marks(0);
        assert_eq!(back.len(), 1, "{name}");
        assert_eq!((back[0].id, &back[0].rects), (marks[0].id, &marks[0].rects));
        let same = Highlight {
            page: 0,
            rects: marks[0].rects.clone(),
            color: marks[0].color,
        };
        assert!(back[0].matches(&same), "{name}");
    }
}

#[test]
fn el_resaltado_se_dibuja_debajo_del_texto() {
    let (_, new) = highlighted("basico.pdf", "");
    let [x0, y0, x1, y1] = new.marks(0)[0].rects[0];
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
