#!/bin/sh
# Arma el instalador .deb (Ubuntu, Debian, Linux Mint y similares) con el ejecutable ya
# compilado. Uso: empaquetado/linux-deb.sh ejecutable salida.deb
set -eu
bin="$1"
salida="$2"
proyecto="$(cd "$(dirname "$0")/.." && pwd)"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$proyecto/Cargo.toml" | head -n 1)
# La biblioteca de C más nueva que usa el programa: con una anterior no arrancaría.
glibc=$(grep -ao 'GLIBC_2\.[0-9]*' "$bin" | sort -uV | tail -n 1 | cut -d_ -f2)

armado=$(mktemp -d)
trap 'rm -rf "$armado"' EXIT
chmod 755 "$armado"
install -Dm755 "$bin" "$armado/usr/bin/AdamPDFreader"
install -Dm644 "$proyecto/empaquetado/adam-pdf-reader.desktop" \
    "$armado/usr/share/applications/adam-pdf-reader.desktop"
install -Dm644 "$proyecto/assets/icono.png" \
    "$armado/usr/share/icons/hicolor/256x256/apps/adam-pdf-reader.png"
install -Dm644 "$proyecto/assets/icono.svg" \
    "$armado/usr/share/icons/hicolor/scalable/apps/adam-pdf-reader.svg"
kilobytes=$(du -sk "$armado" | cut -f1)

# Recommends se instala solo, pero si falta no impide instalar: imprimir, elegir archivos
# y leer en voz alta.
mkdir "$armado/DEBIAN"
cat > "$armado/DEBIAN/control" <<FIN
Package: adampdfreader
Version: $version
Architecture: $(dpkg --print-architecture)
Maintainer: edu2adam <edu2adam@users.noreply.github.com>
Installed-Size: $kilobytes
Section: text
Priority: optional
Homepage: https://github.com/edu2adam/AdamPDFreader
Depends: libc6 (>= $glibc), libgcc-s1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libvulkan1 | libegl1
Recommends: mesa-vulkan-drivers, xdg-desktop-portal, cups-client, speech-dispatcher, espeak-ng
Description: Lector de PDF
 Lee, busca, resalta, anota, completa formularios, imprime, presenta y lee en
 voz alta documentos PDF.
FIN
# xz: los Debian anteriores al 12 no abren la compresión que usa Ubuntu por defecto.
mkdir -p "$(dirname "$salida")"
dpkg-deb --root-owner-group -Zxz --build "$armado" "$salida" >/dev/null
