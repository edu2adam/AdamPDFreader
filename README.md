# AdamPDFreader

Lector de PDF escrito en Rust para **Windows, Linux, macOS y Android**, con el mismo código para todos.

## Qué hace

- Lectura continua, zoom de 10 % a 1000 % (nítido en todos los niveles), ajuste al ancho o a la página, giro.
- Varios documentos a la vez, en pestañas, y dos páginas lado a lado, con o sin tapa.
- Recuerda por dónde iba cada documento, los abiertos hace poco y los marcadores del usuario. Todo queda en la computadora, en un archivo propio: no se agrega nada al PDF.
- Búsqueda en todo el documento sin distinguir acentos ni mayúsculas.
- Selección y copia de texto.
- Resaltar, subrayar, tachar y poner notas, en cuatro colores. Se guarda en el mismo PDF o en una copia, como anotaciones estándar que también muestran otros lectores.
- Formularios: textos, casillas, opciones y listas, que se completan sobre la página.
- Impresión, con las anotaciones y los formularios incluidos.
- Lectura en voz alta, con las voces del sistema: resalta la frase que va leyendo, pasa sola las páginas y saltea encabezados, pies y números de página. Se eligen la voz y la velocidad. El texto no sale del dispositivo.
- Modo presentación: una página por vez a pantalla completa.
- Panel de miniaturas e índice, que se puede ocultar, y enlaces (internos y web).
- PDF con contraseña.
- 35 temas de colores, además de seguir el claro u oscuro del sistema, e inversión de colores de la página.
- En escritorio: abrir desde el diálogo, arrastrando o con `AdamPDFreader archivo.pdf`. En Mac, también desde Finder.
- En Android: selector del sistema y "Abrir con…". No pide permisos. El botón Volver cierra lo que esté abierto (menú, búsqueda, presentación) y después deja la aplicación en segundo plano, con el documento donde estaba.

### Atajos

| Tecla | Acción |
|---|---|
| Ctrl+O / Ctrl+F / Ctrl+C | Abrir / buscar / copiar |
| F3, Mayús+F3 | Resultado siguiente, anterior |
| Ctrl + / Ctrl − / Ctrl+rueda | Zoom |
| Ctrl+0 / Ctrl+1 / Ctrl+2 | 100 % / ajustar al ancho / página completa |
| Flechas, Re Pág, Av Pág, Espacio, Inicio, Fin | Moverse |
| Ctrl+H / Ctrl+U / Ctrl+T | Resaltar / subrayar / tachar lo seleccionado |
| Clic derecho | Comentar o quitar una marca, agregar una nota |
| Tab / Mayús+Tab | En un formulario, campo de texto siguiente / anterior |
| Ctrl+Z / Ctrl+Y | Deshacer / rehacer anotaciones y campos, incluso después de guardar |
| Ctrl+Tab / Ctrl+Mayús+Tab / Ctrl+W | Pestaña siguiente / anterior / cerrar |
| Ctrl+D | Marcar la página, o quitarle la marca |
| Ctrl+L | Leer en voz alta lo seleccionado o desde donde se está; pausar y seguir (Esc para terminar) |
| Ctrl+S / Ctrl+Mayús+S | Guardar / guardar como |
| Ctrl+P | Imprimir |
| F4 | Mostrar u ocultar las miniaturas |
| F5 | Presentar (Esc para salir) |
| F11 | Pantalla completa |

En Mac, Cmd en lugar de Ctrl.

## Compilar

Hace falta [Rust](https://rustup.rs) 1.95 o posterior.

### Desde Windows, con `compilar.bat`

Doble clic en `compilar.bat` y elegir en el menú: Windows, Windows ARM, Linux, Android o todos. Los programas quedan en `dist`, con su nombre y versión. También se puede usar por consola: `compilar.bat windows`, `compilar.bat android`, `compilar.bat todo`, etc.

La opción 6 (`compilar.bat revisar`) muestra qué está instalado y cómo instalar lo que falta:

| Para compilar | Hace falta |
|---|---|
| Windows | "Desarrollo para el escritorio con C++" de Visual Studio |
| Windows ARM | Además, el componente ARM64/ARM64EC de MSVC |
| Linux | WSL con Rust y `build-essential`, o Docker abierto |
| Android | Java 17 o posterior y el SDK, que descarga la opción 7 (`compilar.bat preparar-android`) |

macOS solo se puede compilar en una Mac o en GitHub.

Lo que sigue explica cómo compilar cada sistema a mano.

### Windows

Requiere las "Herramientas de compilación de C++" de Visual Studio (el instalador de Rust ofrece instalarlas).

```
cargo build --release
```

Resultado: `target\release\AdamPDFreader.exe`, un solo archivo que no necesita instalación.

### Linux

```
sh empaquetado/linux-paquete.sh
```

Deja en `dist` dos archivos:

- **`.deb`**, el instalador para Ubuntu, Debian, Linux Mint y similares. Se instala con doble clic o con `sudo apt install ./AdamPDFreader-vX.Y.Z-linux.deb`, y se quita con `sudo apt remove adampdfreader`.
- **`.tar.gz`**, para las demás distribuciones. Se descomprime y se ejecuta `sh empaquetado/linux-instalar.sh`, que lo instala solo para el usuario actual; con `--quitar` lo desinstala.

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

El APK queda en `android/app/build/outputs/apk/release/`.

#### Firma

Android solo instala una versión encima de otra si las dos tienen la misma firma. `compilar.bat crear-firma` crea una propia, una sola vez, en `AdamPDFreader-firma`, dentro de la carpeta del usuario y fuera del proyecto. **Hay que guardar una copia de esa carpeta**: si se pierde, no se puede actualizar la aplicación sin desinstalarla.

Para que GitHub use la misma firma, `compilar.bat firma-github` guía la carga de los secretos `FIRMA_ANDROID` y `FIRMA_ANDROID_CLAVE`. Sin firma propia, el APK lleva una de prueba.

### Todos a la vez, sin instalar nada

Subiendo el proyecto a GitHub, `.github/workflows/compilar.yml` compila todo en cada cambio. Los programas se descargan desde la pestaña *Actions* → ejecución → *Artifacts*.

## Organización del código

El código sigue el esquema Modelo-Vista-Controlador:

1. La **vista** dibuja lo que dice el modelo y junta *órdenes* («guardar», «ir a la página 5»). Lee el modelo, pero no puede cambiarlo.
2. El **controlador** ejecuta las órdenes, vengan de un botón, del teclado o del sistema.
3. El **modelo** guarda el documento y las reglas, sin saber de botones ni de ventanas.

Para agregar una función: se suma la orden en `command.rs`, se decide qué hace en `App::execute` (`controller/mod.rs`) y se emite desde el botón o la tecla que corresponda.

| Archivo | Contenido |
|---|---|
| **`src/model/`** | **Modelo** |
| `mod.rs` | Estado completo del programa |
| `tabs.rs`, `library.rs` | Documentos abiertos, y lo que se recuerda de cada uno |
| `document.rs` | Documento abierto: texto, búsqueda, selección y guardado en memoria |
| `history.rs` | Anotar, quitar, completar campos, deshacer y rehacer |
| `navigation.rs`, `layout.rs` | Página, zoom, giro y posición de las páginas |
| `search.rs`, `selection.rs` | Búsqueda y texto seleccionado |
| `preferences.rs`, `themes.rs` | Lo que se recuerda entre sesiones, y los temas |
| `speech.rs` | Separar el texto en frases para leerlo, y elegir la voz |
| `print.rs` | Qué se imprime y cómo se prepara |
| `file.rs` | Escritura segura en el disco |
| `pdf/` | Motor: apertura, dibujo en hilos de fondo, texto, anotaciones (`annotations.rs`), formularios (`form.rs`) y escritura de los cambios (`update.rs`) |
| **`src/view/`** | **Vista** |
| `mod.rs` | Disposición general de la ventana |
| `toolbar.rs`, `tab_bar.rs`, `sidebar.rs`, `dialogs.rs` | Barras y menú, pestañas, miniaturas, índice y marcadores, diálogos |
| `pages.rs`, `fields.rs`, `presentation.rs` | Páginas con el puntero, campos de formulario y presentación |
| `reading_bar.rs` | Controles de la lectura en voz alta |
| `theme.rs` | Aplica los colores de un tema |
| `textures.rs`, `placement.rs` | Imágenes en memoria de vídeo y coordenadas |
| **`src/controller/`** | **Controlador** |
| `mod.rs` | Ventana y ejecución de las órdenes |
| `command.rs` | Lista de órdenes |
| `shortcuts.rs` | Teclado |
| `files.rs` | Abrir y guardar |
| `tabs.rs` | Cambiar y cerrar pestañas, y recordar por dónde iba cada documento |
| `speech.rs` | Lectura en voz alta: pasar de frase y de página |
| **`src/platform/`** | Lo propio de cada sistema, incluidas la impresión y la voz |
| **`src/themes/`** | Colores de cada tema. `build.rs` los incorpora al compilar: para agregar uno, se suma su archivo y se lo nombra en `temas.json` |
| `compilar.bat` | Compila para cada sistema desde Windows |
| `empaquetado/` | Archivos e instaladores para Linux y macOS |
| `android/` | Proyecto de Android y su única clase Java |
| `tests/` | Pruebas con PDF reales (`cargo test`) |

Bibliotecas principales: [hayro](https://github.com/LaurenzV/hayro) (motor PDF, 100 % Rust) y [egui](https://github.com/emilk/egui) (interfaz).

## Limitaciones conocidas

- En los PDF protegidos se puede resaltar, subrayar, tachar y marcar casillas, pero no escribir notas ni textos.
- Los formularios no hacen cálculos automáticos (JavaScript) ni validan lo escrito, y no se pueden firmar.
- En Android quedan hasta cinco documentos abiertos, y lo que envía otra aplicación (por ejemplo, un mensaje) normalmente no se puede reabrir desde Recientes.
- De los temas se usan los colores, no los efectos (degradados, resplandores, tipografías).
- En Android los cambios se guardan siempre como una copia, en el lugar que elija el usuario.
- La lectura en voz alta dice «fórmula» en lugar de las ecuaciones, y puede desordenar tablas y páginas con varias columnas. En Linux necesita `speech-dispatcher` o `espeak-ng`. En Android se detiene al pasar a otra aplicación, y solo ofrece voces que funcionan sin internet.
- hayro todavía no admite algunos efectos de transparencia poco comunes (grupos aislados y *knockout*).
- En los PDF escaneados sin OCR no hay texto para buscar, copiar ni leer en voz alta.
