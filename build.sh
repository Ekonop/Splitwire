#!/bin/zsh
# Builds Splitwire.app next to this script.
#   1. compiles ciadpi (ByeDPI) from the vendor/byedpi submodule, in a scratch copy
#   2. compiles the Swift menu bar app
#   3. bundles both, universal (Apple Silicon + Intel), and signs ad-hoc
#
# Usage: ./build.sh            build only
#        ./build.sh install    build, then copy to ~/Applications (quits a running copy first)
set -euo pipefail
cd "${0:A:h}"

APP="Splitwire.app"
SRC=${BYEDPI_SRC:-vendor/byedpi}
ARCHS=(arm64 x86_64)
MIN_MACOS=14.0

if [[ ! -f "$SRC/main.c" ]]; then
  echo "==> fetching ByeDPI submodule"
  git submodule update --init --recursive
fi

rm -rf build "$APP"
mkdir -p build

echo "==> ciadpi (${ARCHS[*]})"
cp -R "$SRC" build/byedpi
make -C build/byedpi clean >/dev/null
ARCH_FLAGS=""; for a in $ARCHS; do ARCH_FLAGS="$ARCH_FLAGS -arch $a"; done
make -C build/byedpi CC="cc$ARCH_FLAGS -mmacosx-version-min=$MIN_MACOS" >/dev/null

echo "==> Swift app (${ARCHS[*]})"
for a in $ARCHS; do
  swiftc -O -swift-version 5 -target $a-apple-macos$MIN_MACOS \
    -framework AppKit -framework ServiceManagement -framework SystemConfiguration \
    Sources/*.swift -o build/Splitwire-$a
done
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create build/Splitwire-* -output "$APP/Contents/MacOS/Splitwire"

cp Info.plist "$APP/Contents/Info.plist"
cp build/byedpi/ciadpi "$APP/Contents/Resources/ciadpi"
cp brand/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
cp "$SRC/LICENSE" "$APP/Contents/Resources/LICENSE-ByeDPI.txt"
cp LICENSE "$APP/Contents/Resources/LICENSE.txt"
# The one-time hotspot picture (light and dark) and the picture guide the Help button opens.
cp brand/hotspot-once-light.png brand/hotspot-once-dark.png "$APP/Contents/Resources/"
cp "brand/guide/Start here (Mac).png" "$APP/Contents/Resources/Start here (Mac).png"
chmod 755 "$APP/Contents/Resources/ciadpi"

echo "==> sign (ad-hoc)"
codesign --force --sign - "$APP/Contents/Resources/ciadpi"
codesign --force --sign - "$APP"
codesign --verify --deep --strict "$APP"
for f in "$APP/Contents/MacOS/Splitwire" "$APP/Contents/Resources/ciadpi"; do
  echo "    ${f:t}: $(lipo -archs "$f")"
done

if [[ ${1:-} == install ]]; then
  mkdir -p ~/Applications
  osascript -e 'tell application id "io.github.arpanz.splitwire" to quit' >/dev/null 2>&1 || true
  sleep 1
  rm -rf ~/Applications/"$APP"
  cp -R "$APP" ~/Applications/
  echo "==> installed to ~/Applications/$APP"
fi
echo "done"
