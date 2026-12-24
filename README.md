# AdamPDFreader

Lector de PDF escrito en Rust para **Windows, Linux, macOS y Android**, con el mismo código para todos.

## Qué hace

- Lectura continua, zoom de 10 % a 1000 % (nítido en todos los niveles), ajuste al ancho o a la página, giro.
- Búsqueda en todo el documento sin distinguir acentos ni mayúsculas.
- Selección y copia de texto.
- Resaltador en cuatro colores. Se guarda en el mismo PDF o en una copia, como anotación estándar que también muestran otros lectores.
- Modo presentación: una página por vez a pantalla completa.
- Panel de miniaturas e índice, que se puede ocultar, y enlaces (internos y web).
- PDF con contraseña.
- Tema claro/oscuro e inversión de colores de la página.
- En escritorio: abrir desde el diálogo, arrastrando o con `AdamPDFreader archivo.pdf`.
- En Android: selector del sistema y "Abrir con…". No pide permisos.

### Atajos

| Tecla | Acción |
|---|---|
| Ctrl+O / Ctrl+F / Ctrl+C | Abrir / buscar / copiar |
| F3, Mayús+F3 | Resultado siguiente, anterior |
| Ctrl + / Ctrl − / Ctrl+rueda | Zoom |
| Ctrl+0 / Ctrl+1 / Ctrl+2 | 100 % / ajustar al ancho / página completa |
| Flechas, Re Pág, Av Pág, Espacio, Inicio, Fin | Moverse |
| Ctrl+H | Resaltar lo seleccionado |
| Ctrl+Z / Ctrl+Y | Deshacer / rehacer cambios en los resaltados, incluso después de guardar |
| Ctrl+S / Ctrl+Mayús+S | Guardar / guardar como |
| F4 | Mostrar u ocultar las miniaturas |
| F5 | Presentar (Esc para salir) |
| F11 | Pantalla completa |

En Mac, Cmd en lugar de Ctrl.

## Compilar

Hace falta [Rust](https://rustup.rs) 1.95 o posterior. Cada sistema de escritorio se compila en ese mismo sistema.

### Windows

Requiere las "Herramientas de compilación de C++" de Visual Studio (el instalador de Rust ofrece instalarlas).

```
cargo build --release
```

Resultado: `target\release\AdamPDFreader.exe`, un solo archivo que no necesita instalación.

### Linux

```
cargo build --release
sh empaquetado/linux-instalar.sh    # opcional: lo agrega al menú de aplicaciones
```

### macOS

```
cargo build --release
sh empaquetado/macos.sh             # arma dist/AdamPDFreader.app
```

La aplicación no está firmada con una cuenta de desarrollador de Apple. En otra Mac, la primera vez hay que autorizarla en Ajustes → Privacidad y seguridad.

### Android (8.0 o posterior)

1. Instalar [Android Studio](https://developer.android.com/studio) y, en su SDK Manager, *Android 16 (API 36)*, *Build-Tools 36.0.0* y *NDK 28.2.13676358*.
2. Preparar Rust:
   ```
   rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
   cargo install cargo-ndk --locked
   ```
3. Abrir la carpeta `android` en Android Studio y ejecutar. Por consola, con JDK 17 o posterior, desde la carpeta `android`: `gradlew.bat assembleRelease` (en Linux y macOS, `sh gradlew assembleRelease`).

El APK queda en `android/app/build/outputs/apk/release/`. Está firmado con una clave de depuración: sirve para instalarlo a mano, no para publicarlo en Google Play.

### Los cuatro a la vez, sin instalar nada

Subiendo el proyecto a GitHub, `.github/workflows/compilar.yml` compila todo en cada cambio. Los programas se descargan desde la pestaña *Actions* → ejecución → *Artifacts*.

## Organización del código

| Archivo | Contenido |
|---|---|
| `src/app.rs` | Ventana, barras, menús, atajos y diálogos |
| `src/app/viewer.rs` | Vista del documento: desplazamiento, zoom, selección, miniaturas |
| `src/layout.rs` | Posición de las páginas |
| `src/search.rs` | Búsqueda |
| `src/pdf/mod.rs` | Apertura, índice y enlaces |
| `src/pdf/highlight.rs` | Lectura y guardado de resaltados |
| `src/pdf/render.rs` | Dibujo de páginas en hilos de fondo |
| `src/pdf/text.rs` | Extracción de texto con posiciones |
| `src/platform/` | Lo propio de cada sistema |
| `android/` | Proyecto de Android y su única clase Java |
| `tests/` | Pruebas con PDF reales (`cargo test`) |

Bibliotecas principales: [hayro](https://github.com/LaurenzV/hayro) (motor PDF, 100 % Rust) y [egui](https://github.com/emilk/egui) (interfaz).

## Limitaciones conocidas

- No completa formularios ni imprime, y la única anotación que agrega es el resaltado.
- En Android los resaltados se guardan siempre como una copia, en el lugar que elija el usuario.
- hayro todavía no admite algunos efectos de transparencia poco comunes (grupos aislados y *knockout*).
- En los PDF escaneados sin OCR no hay texto para buscar ni copiar.
- En macOS falta recibir archivos con doble clic desde Finder; se abren desde el programa o arrastrándolos.
