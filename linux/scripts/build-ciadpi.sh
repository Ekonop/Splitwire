#!/usr/bin/env bash
# Builds the vendored ciadpi (hufrea/byedpi) for the host architecture.
# The output is vendor/byedpi/ciadpi, which install.sh copies to ~/.local/lib/splitwire.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SRC="$ROOT/vendor/byedpi"
if [ ! -d "$SRC" ]; then
  echo "vendor/byedpi is missing; run: git submodule update --init --recursive" >&2
  exit 1
fi
make -C "$SRC" -j"$(nproc)"
echo "built $SRC/ciadpi"
