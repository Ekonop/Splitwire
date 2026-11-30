#!/usr/bin/env bash
# Builds ciadpi.exe (ByeDPI for Windows, x86-64) with mingw-w64, from the vendor/byedpi
# submodule, in a scratch copy (the submodule is never touched). Static, so no MinGW DLLs.
#
#   Ubuntu:  sudo apt-get install gcc-mingw-w64-x86-64
#   macOS:   brew install mingw-w64
#
# Output: windows/dist/ciadpi.exe and windows/dist/LICENSE-ByeDPI.txt
# Usage:  windows/build-ciadpi.sh        (from anywhere)
# Env:    MINGW_CC   compiler (default x86_64-w64-mingw32-gcc)
#         BYEDPI_SRC ByeDPI source dir (default vendor/byedpi)
set -euo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$HERE/.." && pwd)
SRC=${BYEDPI_SRC:-$ROOT/vendor/byedpi}
CC=${MINGW_CC:-x86_64-w64-mingw32-gcc}
SCRATCH="$HERE/build/byedpi"
DIST="$HERE/dist"

if ! command -v "$CC" >/dev/null 2>&1; then
  echo "error: $CC not found. Install mingw-w64:" >&2
  echo "  Ubuntu: sudo apt-get install gcc-mingw-w64-x86-64" >&2
  echo "  macOS:  brew install mingw-w64" >&2
  exit 1
fi

if [[ ! -f "$SRC/main.c" ]]; then
  echo "==> fetching ByeDPI submodule"
  git -C "$ROOT" submodule update --init --recursive
fi

echo "==> ciadpi.exe ($CC)"
rm -rf "$SCRATCH"
mkdir -p "$(dirname "$SCRATCH")" "$DIST"
cp -R "$SRC" "$SCRATCH"
make -C "$SCRATCH" clean >/dev/null
# The Makefile's `windows` target links with $(WIN_LDFLAGS); -static adds libgcc/winpthread.
make -C "$SCRATCH" windows CC="$CC" WIN_LDFLAGS="-lws2_32 -lmswsock -static" >/dev/null

STRIP=${CC%gcc}strip
if command -v "$STRIP" >/dev/null 2>&1; then
  "$STRIP" "$SCRATCH/ciadpi.exe"
fi

if [[ $(head -c 2 "$SCRATCH/ciadpi.exe") != "MZ" ]]; then
  echo "error: $SCRATCH/ciadpi.exe is not a Windows executable" >&2
  exit 1
fi

cp "$SCRATCH/ciadpi.exe" "$DIST/ciadpi.exe"
cp "$SRC/LICENSE" "$DIST/LICENSE-ByeDPI.txt"

echo "    ByeDPI $(git -C "$SRC" rev-parse --short HEAD 2>/dev/null || echo '(not a git checkout)')"
echo "    $DIST/ciadpi.exe ($(wc -c <"$DIST/ciadpi.exe" | tr -d ' ') bytes)"
if command -v file >/dev/null 2>&1; then
  echo "    $(file -b "$DIST/ciadpi.exe")"
fi
echo "done"
