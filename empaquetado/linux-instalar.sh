#!/bin/sh
# Instala el programa para el usuario actual (en ~/.local), con su entrada en el menú.
# Uso: empaquetado/linux-instalar.sh [ruta-del-ejecutable]
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
# En el paquete descargado el ejecutable está al lado; en el proyecto, en target/release.
bin="$here/../AdamPDFreader"
[ -f "$bin" ] || bin="$here/../target/release/AdamPDFreader"
bin="${1:-$bin}"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm755 "$bin" "$HOME/.local/bin/AdamPDFreader"
install -Dm644 "$here/../assets/icono.png" "$data/icons/hicolor/256x256/apps/adam-pdf-reader.png"
mkdir -p "$data/applications"
sed "s|^Exec=.*|Exec=\"$HOME/.local/bin/AdamPDFreader\" %f|" \
    "$here/adam-pdf-reader.desktop" > "$data/applications/adam-pdf-reader.desktop"
update-desktop-database "$data/applications" 2>/dev/null || true
echo "Instalado. Buscá AdamPDFreader en el menú de aplicaciones."
