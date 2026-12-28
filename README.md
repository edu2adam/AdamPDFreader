# AdamPDFreader

Lector de PDF escrito en Rust para **Windows, Linux, macOS, Android, iPhone y iPad**, con el mismo código para todos.

## Qué hace

- Lectura continua, zoom de 10 % a 1000 % (nítido en todos los niveles), ajuste al ancho o a la página, giro.
- Varios documentos a la vez, en pestañas, y dos páginas lado a lado, con o sin tapa.
- Recuerda por dónde iba cada documento, los abiertos hace poco y los marcadores del usuario. Todo queda en la computadora, en un archivo propio: no se agrega nada al PDF.
- Búsqueda en todo el documento sin distinguir acentos ni mayúsculas.
- Selección y copia de texto.
- Resaltar, subrayar, tachar y poner notas; dibujar a mano, con líneas, flechas, rectángulos y elipses; y escribir textos sobre la página. En seis colores y tres grosores. Se guarda en el mismo PDF o en una copia, como anotaciones estándar que también muestran otros lectores.
- Firma: se dibuja o se toma de una foto, a la que se le quita el fondo del papel, y se pone donde haga falta. Queda guardada solo en el dispositivo. Es una firma a la vista; la firma digital con certificado está en Herramientas.
- Lista de anotaciones de todo el documento, que se puede exportar como texto o copiar, y lista de resultados de la búsqueda.
- Formularios: textos, casillas, opciones y listas, que se completan sobre la página.
- Páginas: reordenarlas arrastrando las miniaturas, girarlas y quitarlas, de a una o varias, y deshacerlo. Lo que se quita no queda escondido en el archivo guardado.
- Herramientas: unir con otros PDF, dividir o separar páginas, exportar como PNG o JPG, comprimir en una copia, y poner o quitar la contraseña (AES de 256 bits).
- Reconocimiento de texto (OCR) de hojas escaneadas, sin internet: agrega el texto sin cambiar lo que se ve, para poder buscarlo, copiarlo, resaltarlo y escucharlo. Endereza las hojas torcidas o giradas y respeta las columnas.
- Censura: quita de verdad el texto, las imágenes, los enlaces y los campos de las zonas elegidas o de todos los resultados de una búsqueda, y las deja en negro.
- Comparación de dos versiones de un PDF: lista lo agregado, lo quitado, lo cambiado y lo que se ve distinto, y lo marca en los dos documentos.
- Firma digital con certificado (`.p12` o `.pfx`), a la vista o no, y comprobación de las firmas que ya tenga el documento.
- Impresión, con las anotaciones y los formularios incluidos.
- Lectura en voz alta, con las voces del sistema: resalta la frase que va leyendo, pasa sola las páginas y saltea encabezados, pies y números de página. Se eligen la voz y la velocidad. El texto no sale del dispositivo.
- Modo presentación: una página por vez a pantalla completa.
- Panel lateral con miniaturas, índice, marcadores, anotaciones y resultados, que se puede ocultar, y enlaces (internos y web).
- PDF con contraseña.
- 35 temas de colores, además de seguir el claro u oscuro del sistema, e inversión de colores de la página.
- En escritorio: abrir desde el diálogo, arrastrando o con `AdamPDFreader archivo.pdf`. En Mac, también desde Finder.
- En iPhone y iPad: desde la aplicación Archivos, «Compartir» y «Abrir con…».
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
| Clic derecho | Comentar o quitar una marca, agregar una nota o un texto |
| Clic en un dibujo, texto o firma | Elegirlo: se arrastra para moverlo y se quita con Supr. Doble clic en un texto para editarlo |
| Ctrl+clic / Mayús+clic en las miniaturas | Elegir varias páginas; Supr las quita |
| Mayús al dibujar | Líneas derechas, cuadrados y círculos |
| Tab / Mayús+Tab | En un formulario, campo de texto siguiente / anterior |
| Ctrl+Z / Ctrl+Y | Deshacer / rehacer anotaciones y campos, incluso después de guardar |
| Ctrl+Tab / Ctrl+Mayús+Tab / Ctrl+W | Pestaña siguiente / anterior / cerrar |
| Ctrl+D | Marcar la página, o quitarle la marca |
| Ctrl+L | Leer en voz alta lo seleccionado o desde donde se está; pausar y seguir (Esc para terminar) |
| Ctrl+S / Ctrl+Mayús+S | Guardar / guardar como |
| Ctrl+P | Imprimir |
| F4 | Mostrar u ocultar el panel lateral |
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

Las versiones de Mac, iPhone y iPad solo se pueden compilar en una Mac o en GitHub.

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

### iPhone y iPad (iOS 15 o posterior)

En una Mac, con Xcode 26:

```
rustup target add aarch64-apple-ios
cargo build --release --target aarch64-apple-ios
sh empaquetado/ios.sh               # arma dist/AdamPDFreader-ios.ipa
```

No usar Xcode 27 por ahora: exige a las aplicaciones un ciclo de vida (UIScene) que la biblioteca de ventanas todavía no tiene, y la aplicación no arrancaría.

El `.ipa` sale **sin firmar**, y un iPhone solo instala aplicaciones firmadas. Desde Windows se puede firmar e instalar por cable con [Sideloadly](https://sideloadly.org) y una cuenta de Apple:

- Con una cuenta gratuita deja de abrir a los 7 días, y hay que volver a instalarla.
- Con el programa de desarrolladores de Apple, que es pago, dura un año.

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

Las versiones de Mac y de iPhone pueden fallar sin frenar a las demás. En ese caso, el motivo aparece en el resumen de la ejecución. Las capturas de cada una abierta con un PDF quedan en `pruebas-macos` y `pruebas-ios`.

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
| `history.rs` | Anotar, mover, quitar, completar campos, deshacer y rehacer |
| `edit_pages.rs` | Mover, girar, quitar y agregar páginas, y qué se guarda en el disco |
| `edit_contents.rs` | Texto reconocido y censura en el documento abierto |
| `tools.rs` | Dividir, exportar imágenes, comprimir y reconocer texto, y los datos de los diálogos |
| `ocr.rs`, `compare.rs` | Leer el texto de una imagen, y comparar dos documentos |
| `signature.rs`, `summary.rs` | La firma del usuario, y la lista de anotaciones |
| `navigation.rs`, `layout.rs` | Página, zoom, giro y posición de las páginas |
| `search.rs`, `selection.rs` | Búsqueda y texto seleccionado |
| `preferences.rs`, `themes.rs` | Lo que se recuerda entre sesiones, y los temas |
| `speech.rs` | Separar el texto en frases para leerlo, y elegir la voz |
| `print.rs` | Qué se imprime y cómo se prepara |
| `file.rs` | Escritura segura en el disco |
| `pdf/` | Motor: apertura, dibujo en hilos de fondo, texto, anotaciones (`annotations.rs`, `drawing.rs`), formularios (`form.rs`), páginas (`pages.rs`), contraseña (`protection.rs`), contenido de las páginas (`contents.rs`), censura (`redact.rs`), firma digital (`sign.rs`), y escritura: de los cambios (`update.rs`) o del archivo entero (`rewrite.rs`, `shrink.rs`) |
| **`src/view/`** | **Vista** |
| `mod.rs` | Disposición general de la ventana |
| `toolbar.rs`, `tab_bar.rs`, `sidebar.rs`, `lists.rs` | Barras y menú, pestañas y panel lateral |
| `dialogs.rs`, `signature.rs`, `tools.rs` | Diálogos |
| `advanced.rs` | Reconocer texto, firmas digitales, censura y comparación |
| `pages.rs`, `fields.rs`, `presentation.rs` | Páginas con el puntero, campos de formulario y presentación |
| `annotate.rs` | Dibujar sobre las páginas y mover lo dibujado |
| `reading_bar.rs` | Controles de la lectura en voz alta |
| `theme.rs` | Aplica los colores de un tema |
| `textures.rs`, `placement.rs` | Imágenes en memoria de vídeo y coordenadas |
| **`src/controller/`** | **Controlador** |
| `mod.rs` | Ventana y ejecución de las órdenes |
| `command.rs` | Lista de órdenes |
| `shortcuts.rs` | Teclado |
| `files.rs` | Abrir y guardar |
| `tabs.rs` | Cambiar y cerrar pestañas, y recordar por dónde iba cada documento |
| `annotate.rs` | Textos, firma y exportar las anotaciones |
| `tools.rs` | Herramientas sobre el archivo, en segundo plano |
| `advanced.rs` | Reconocer texto, firmar, censurar y comparar |
| `speech.rs` | Lectura en voz alta: pasar de frase y de página |
| **`src/platform/`** | Lo propio de cada sistema, incluidas la impresión y la voz |
| **`src/themes/`** | Colores de cada tema. `build.rs` los incorpora al compilar: para agregar uno, se suma su archivo y se lo nombra en `temas.json` |
| `modelos/` | Modelos que reconocen texto. Van dentro del programa; en Android, dentro del APK |
| `compilar.bat` | Compila para cada sistema desde Windows |
| `empaquetado/` | Archivos e instaladores para Linux, macOS, iPhone y iPad |
| `android/` | Proyecto de Android y su única clase Java |
| `tests/` | Pruebas con PDF reales (`cargo test`) |

Bibliotecas principales: [hayro](https://github.com/LaurenzV/hayro) (motor PDF, 100 % Rust), [egui](https://github.com/emilk/egui) (interfaz) y [rten](https://github.com/robertknight/rten) (corre los modelos de OCR).

Los modelos de `modelos/` son de [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR) (PP-OCRv5, licencia Apache 2.0), convertidos a ONNX por [oar-ocr](https://github.com/GreatV/oar-ocr).

## Limitaciones conocidas

- En los PDF protegidos se puede resaltar, subrayar, tachar, dibujar y marcar casillas, pero no escribir notas ni textos, ni poner la firma. Para eso, o para cambiar sus páginas, primero hay que quitarles la contraseña. Si el autor limitó lo que se puede hacer, hace falta la de propietario.
- Al unir documentos no se suma el índice de los agregados.
- Reescribir el archivo (al quitar páginas, comprimir o cambiar la contraseña) invalida las firmas digitales que tuviera.
- Al comprimir no se tocan las imágenes en CMYK, en blanco y negro puro ni con paleta.
- Los formularios no hacen cálculos automáticos (JavaScript) ni validan lo escrito.
- Los textos sobre la página usan una sola tipografía (Helvetica), con las letras de los idiomas de Europa occidental.
- En Android, iPhone y iPad quedan hasta cinco documentos abiertos, y lo que envía otra aplicación (por ejemplo, un mensaje) normalmente no se puede reabrir desde Recientes.
- En iPhone y iPad los cambios también se guardan como una copia, y la aplicación no se probó todavía en un equipo real.
- De los temas se usan los colores, no los efectos (degradados, resplandores, tipografías).
- En Android los cambios se guardan siempre como una copia, en el lugar que elija el usuario.
- La lectura en voz alta dice «fórmula» en lugar de las ecuaciones, y puede desordenar tablas y páginas con varias columnas. En Linux necesita `speech-dispatcher` o `espeak-ng`. En Android se detiene al pasar a otra aplicación, y solo ofrece voces que funcionan sin internet.
- hayro todavía no admite algunos efectos de transparencia poco comunes (grupos aislados y *knockout*).
- El OCR lee textos impresos en español y otros idiomas con alfabeto latino. La letra manuscrita y las fórmulas no salen bien, y suele perder el signo «¡».
- La censura no cambia el título, el índice ni los archivos adjuntos del PDF; si el título o el índice repiten lo quitado, avisa. Cuando algo no se puede separar con seguridad (por ejemplo, un dibujo incrustado de otro PDF), convierte la página en imagen y conserva aparte el resto de su texto.
- La firma digital no admite certificados en token USB o tarjeta, y no agrega un sello de tiempo. Al comprobar firmas se ve si el documento cambió, pero no si la autoridad que emitió el certificado es de confianza ni si lo revocó.
- La comparación junta como «algo que no es texto» lo que cambia en dibujos e imágenes, y solo lo busca en las páginas cuyo texto quedó igual y en el mismo lugar.
