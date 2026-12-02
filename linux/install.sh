#!/usr/bin/env bash
# Builds and installs Splitwire for the current user (no root, no quarantine attr).
#
#   ./linux/install.sh                 # CLI + daemon + ciadpi + systemd --user unit
#   ./linux/install.sh --tray          # also build the Tauri tray app (needs WebKitGTK)
#   ./linux/install.sh --prefix DIR    # install prefix (default ~/.local)
#   ./linux/install.sh --no-service    # skip the systemd unit
#
# WARP itself is Cloudflare's package: the script prints the distro command, it never
# installs system packages behind your back.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
BIN="$PREFIX/bin"
LIB="$PREFIX/lib/splitwire"
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
WITH_TRAY=0
WITH_SERVICE=1

while [ $# -gt 0 ]; do
  case "$1" in
    --tray) WITH_TRAY=1 ;;
    --no-service) WITH_SERVICE=0 ;;
    --prefix) PREFIX="$2"; BIN="$PREFIX/bin"; LIB="$PREFIX/lib/splitwire"; shift ;;
    -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

say() { printf '\033[1m==>\033[0m %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

command -v cargo >/dev/null || die "cargo is required (install rustup: https://rustup.rs)"
command -v cc >/dev/null || die "a C compiler is required to build ciadpi"

say "building splitwire-cli (release)"
( cd "$ROOT/linux" && cargo build --release -p splitwire-cli )

say "building ciadpi from vendor/byedpi"
bash "$ROOT/linux/scripts/build-ciadpi.sh"

say "installing into $PREFIX"
install -d "$BIN" "$LIB" "$UNIT_DIR"
install -m 0755 "$ROOT/linux/target/release/splitwire-cli" "$BIN/splitwire-cli"
install -m 0755 "$ROOT/vendor/byedpi/ciadpi" "$LIB/ciadpi"

if [ "$WITH_TRAY" = 1 ]; then
  say "building the tray app (WebKitGTK)"
  ( cd "$ROOT/linux" && cargo build --release -p splitwire-linux-app )
  install -m 0755 "$ROOT/linux/target/release/splitwire-tray" "$BIN/splitwire-tray"
  install -d "$PREFIX/share/applications"
  cat > "$PREFIX/share/applications/splitwire.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Splitwire
Comment=WARP unblocker and SNI bypass
Exec=$BIN/splitwire-tray --show
Icon=splitwire
Terminal=false
Categories=Network;Utility;
EOF
fi

if [ "$WITH_SERVICE" = 1 ]; then
  say "installing systemd --user unit"
  cat > "$UNIT_DIR/splitwire.service" <<EOF
[Unit]
Description=Splitwire daemon (WARP / SNI bypass)
After=network-online.target

[Service]
Type=simple
ExecStart=$BIN/splitwire-cli daemon --foreground
Restart=on-failure
RestartSec=2

[Install]
WantedBy=default.target
EOF
  systemctl --user daemon-reload || true
  say "enable at login with: systemctl --user enable --now splitwire.service"
fi

if ! command -v warp-cli >/dev/null; then
  case "$( . /etc/os-release 2>/dev/null; echo "${ID:-unknown}" )" in
    arch|manjaro) hint="yay -S cloudflare-warp-bin   # or pacman -S cloudflare-warp" ;;
    fedora|rhel|centos) hint="sudo dnf install cloudflare-warp" ;;
    *) hint="sudo apt install cloudflare-warp   # https://pkg.cloudflareclient.com/" ;;
  esac
  say "Cloudflare WARP is not installed (only needed for WARP mode):"
  echo "    $hint"
fi

say "done"
echo "    splitwire-cli status"
echo "    splitwire-cli start --mode bypass"
echo "    splitwire-cli start --mode warp"
echo "    splitwire-cli daemon --foreground   # if not using systemd"
