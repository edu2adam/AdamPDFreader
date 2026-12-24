#!/bin/sh
# Compila para Linux y arma, en dist, el instalador AdamPDFreader-vX.Y.Z-linux.deb y
# AdamPDFreader-vX.Y.Z-linux.tar.gz, para las distribuciones que no usan .deb.
# Lo usa compilar.bat (a través de WSL o Docker), y también sirve en un Linux común.
# Con --revisar solo comprueba que esté lo necesario.
set -eu
cd "$(dirname "$0")/.."

# rustup agrega cargo al PATH de las consolas interactivas, y esta no lo es.
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"

falta=0
if ! command -v cc >/dev/null 2>&1; then
    echo "  [ERROR] En tu Linux falta el compilador de C. Abri WSL y ejecuta:"
    echo "          sudo apt update && sudo apt install -y build-essential"
    falta=1
fi
if ! command -v cargo >/dev/null 2>&1; then
    echo "  [ERROR] En tu Linux falta Rust (es aparte del de Windows). Abri WSL y ejecuta:"
    echo "          curl https://sh.rustup.rs -sSf | sh"
    falta=1
fi
[ "$falta" = 0 ] || exit 1
[ "${1:-}" != "--revisar" ] || exit 0

# Dentro de WSL, compilar sobre el disco de Windows es muchísimo más lento.
if [ -z "${CARGO_TARGET_DIR:-}" ] && grep -qi microsoft /proc/version 2>/dev/null; then
    CARGO_TARGET_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/adampdfreader"
fi
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
case "$(uname -m)" in
    x86_64) sistema=linux ;;
    aarch64) sistema=linux-arm64 ;;
    *) sistema="linux-$(uname -m)" ;;
esac
salida="dist/AdamPDFreader-v$version-$sistema"

cargo build --release --locked --bin AdamPDFreader

armado=$(mktemp -d)
trap 'rm -rf "$armado"' EXIT
mkdir -p dist "$armado/empaquetado" "$armado/assets"
install -m755 "$CARGO_TARGET_DIR/release/AdamPDFreader" "$armado/AdamPDFreader"
install -m755 empaquetado/linux-instalar.sh "$armado/empaquetado/"
install -m644 empaquetado/adam-pdf-reader.desktop "$armado/empaquetado/"
install -m644 assets/icono.png "$armado/assets/"
chmod 755 "$armado"
tar -C "$armado" -czf "$salida.tar.gz" .

echo
if command -v dpkg-deb >/dev/null 2>&1; then
    sh empaquetado/linux-deb.sh "$CARGO_TARGET_DIR/release/AdamPDFreader" "$salida.deb"
    echo "  Listo: $salida.deb (instalador para Ubuntu, Debian, Mint...)"
else
    echo "  [AVISO] No se armo el .deb: solo se puede en Ubuntu, Debian o similares."
fi
echo "  Listo: $salida.tar.gz (para las demas distribuciones)"
echo "  Funciona en distribuciones con glibc $(getconf GNU_LIBC_VERSION | cut -d' ' -f2) o posterior."
