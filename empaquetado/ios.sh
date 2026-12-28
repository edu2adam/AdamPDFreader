#!/bin/sh
# Arma la aplicación de iPhone y iPad con el ejecutable ya compilado. Solo en una Mac.
# Uso: empaquetado/ios.sh              → dist/AdamPDFreader-ios.ipa, sin firmar
#      empaquetado/ios.sh simulador    → dist/simulador/AdamPDFreader.app, para probarla
set -eu
cd "$(dirname "$0")/.."
if [ "${1:-}" = simulador ]; then
    bin=target/aarch64-apple-ios-sim/release/AdamPDFreader
    carpeta=dist/simulador
else
    bin=target/aarch64-apple-ios/release/AdamPDFreader
    carpeta=dist/ios/Payload
fi
app="$carpeta/AdamPDFreader.app"
rm -rf "$app"
mkdir -p "$app"
cp "$bin" "$app/AdamPDFreader"
cp empaquetado/ios/*.png "$app/"
printf 'APPL????' > "$app/PkgInfo"
if [ "${1:-}" = simulador ]; then
    sed 's/>iPhoneOS</>iPhoneSimulator</' empaquetado/ios/Info.plist > "$app/Info.plist"
    codesign --force --sign - "$app"
    echo "Listo: $app"
else
    cp empaquetado/ios/Info.plist "$app/Info.plist"
    # Un .ipa es un .zip con la aplicación dentro de "Payload". La firma la pone quien la
    # instala, con su cuenta de Apple.
    rm -f dist/AdamPDFreader-ios.ipa
    (cd dist/ios && zip -qry ../AdamPDFreader-ios.ipa Payload)
    rm -r dist/ios
    echo "Listo: dist/AdamPDFreader-ios.ipa"
fi
