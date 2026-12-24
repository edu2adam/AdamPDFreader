use serde_json::Value;
use std::fmt::Write;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icono.ico");
    println!("cargo:rerun-if-changed=src/themes");

    let salida = std::env::var("OUT_DIR").expect("lo define cargo");
    let temas = generar_temas(Path::new("src/themes"));
    std::fs::write(Path::new(&salida).join("temas.rs"), temas).expect("no se pudo escribir");

    // Icono y datos de versión del .exe, también si se compila desde otro sistema.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut recursos = winresource::WindowsResource::new();
        recursos.set_icon("assets/icono.ico");
        recursos.set("ProductName", "AdamPDFreader");
        recursos.set("FileDescription", "AdamPDFreader");
        if let Err(e) = recursos.compile() {
            println!("cargo:warning=No se pudo incrustar el icono: {e}");
        }
    }
}

// --- Temas -------------------------------------------------------------------------------
//
// Los temas de src/themes describen variables CSS. Acá se eligen las que tienen un
// equivalente en este programa y se convierten en una tabla de Rust. Para agregar un tema
// alcanza con sumar su archivo y nombrarlo en temas.json.

/// Campo de `Theme` y variable CSS de la que sale. El primero es el fondo de todo: los
/// colores con transparencia se mezclan con él.
const COLORES: [(&str, &str); 15] = [
    ("page", "--c-fondo-pagina"),
    ("bar", "--c-barra-superior"),
    ("side", "--c-menu-lateral"),
    ("panel", "--c-panel"),
    ("button", "--c-panel-2"),
    ("button_open", "--c-panel-3"),
    ("button_hover", "--c-panel-4"),
    ("border", "--c-borde"),
    ("text", "--c-texto"),
    ("field", "--c-campo-fondo"),
    ("accent", "--c-acento"),
    ("link", "--c-info"),
    ("error", "--c-error-texto"),
    ("selected", "--c-azul"),
    ("selected_text", "--c-letra-sobre-color"),
];

fn leer(archivo: &Path) -> Value {
    let texto = std::fs::read_to_string(archivo)
        .unwrap_or_else(|e| panic!("no se pudo leer {}: {e}", archivo.display()));
    serde_json::from_str(&texto)
        .unwrap_or_else(|e| panic!("{} no es JSON válido: {e}", archivo.display()))
}

fn generar_temas(carpeta: &Path) -> String {
    let lista = leer(&carpeta.join("temas.json"));
    let mut salida = "pub static THEMES: &[Theme] = &[\n".to_owned();
    for tema in lista["temas"]
        .as_array()
        .expect("temas.json: falta «temas»")
    {
        // «Sincronizar con el sistema» no tiene archivo: es una regla, no una paleta.
        let Some(archivo) = tema["archivo"].as_str() else {
            continue;
        };
        let datos = leer(&carpeta.join(archivo));
        let id = tema["id"].as_str().expect("temas.json: falta «id»");
        let nombre = tema["nombre"].as_str().unwrap_or(id);
        let nombre = nombre.strip_prefix("Modo ").unwrap_or(nombre);
        let nombre = if id == "classic" { "Clásico" } else { nombre };

        let valor = |variable: &str| {
            datos["colores"]
                .as_array()
                .and_then(|c| c.iter().find(|c| c["variable"] == variable))
                .and_then(|c| c["valor"].as_str())
                .and_then(color)
                .unwrap_or_else(|| panic!("{archivo}: falta {variable} o no es un color"))
        };
        let fondo = valor(COLORES[0].1);
        let [r, g, b, _] = fondo;
        let oscuro = 0.299 * r + 0.587 * g + 0.114 * b < 128.0;
        // Temas que piden un contorno visible en botones y campos.
        let contorno = datos["efectos"]
            .as_array()
            .is_some_and(|e| e.iter().any(|e| e["variable"] == "--ef-contorno-control"));
        let _ = write!(
            salida,
            "Theme {{ id: {id:?}, name: {nombre:?}, dark: {oscuro}, outlined: {contorno}"
        );
        for (campo, variable) in COLORES {
            let [r, g, b, a] = valor(variable);
            let mezcla = |c: f32, fondo: f32| (c * a + fondo * (1.0 - a)).round() as u8;
            let (r, g, b) = (
                mezcla(r, fondo[0]),
                mezcla(g, fondo[1]),
                mezcla(b, fondo[2]),
            );
            let _ = write!(salida, ", {campo}: [{r}, {g}, {b}]");
        }
        salida.push_str(" },\n");
    }
    salida.push_str("];\n");
    salida
}

/// `#rgb`, `#rrggbb`, `rgb(…)` o `rgba(…)`, como rojo, verde, azul (0–255) y opacidad (0–1).
fn color(texto: &str) -> Option<[f32; 4]> {
    let texto = texto.trim();
    if let Some(hex) = texto.strip_prefix('#') {
        let n = u32::from_str_radix(hex, 16).ok()?;
        let canal = |i: u32| match hex.len() {
            6 => Some(((n >> (16 - 8 * i)) & 0xFF) as f32),
            3 => Some((((n >> (8 - 4 * i)) & 0xF) * 17) as f32),
            _ => None,
        };
        return Some([canal(0)?, canal(1)?, canal(2)?, 1.0]);
    }
    let dentro = texto.split_once('(')?.1.strip_suffix(')')?;
    let partes: Vec<f32> = dentro
        .split(',')
        .map(|p| p.trim().parse().ok())
        .collect::<Option<_>>()?;
    match partes[..] {
        [r, g, b] => Some([r, g, b, 1.0]),
        [r, g, b, a] => Some([r, g, b, a]),
        _ => None,
    }
}
