#!/bin/sh
# Arma dist/AdamPDFreader.app con el ejecutable ya compilado.
# Uso: empaquetado/macos.sh [ruta-del-ejecutable]
set -eu
cd "$(dirname "$0")/.."
bin="${1:-target/release/AdamPDFreader}"
app="dist/AdamPDFreader.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/AdamPDFreader"
cp empaquetado/Info.plist "$app/Contents/Info.plist"
cp assets/icono.icns "$app/Contents/Resources/icono.icns"
# Firma local: sin ninguna firma, los Mac con Apple Silicon no lo ejecutan.
codesign --force --sign - "$app"
echo "Listo: $app"
