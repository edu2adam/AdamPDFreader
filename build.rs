fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icono.ico");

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
