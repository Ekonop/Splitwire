#!/bin/bash
# Installs (or updates) Splitwire for macOS:
#
#   curl -fsSL https://raw.githubusercontent.com/arpanz/Splitwire/main/install.sh | bash
#
# Downloads the latest release into ~/Applications and opens it. No password needed.
# Files fetched with curl aren't quarantined, so macOS opens the app without the
# "can't be opened" warning a browser download gets.
#
# For testing: SPLITWIRE_ZIP=<path or URL> uses that zip, SPLITWIRE_DIR=<folder> installs
# there, SPLITWIRE_NO_OPEN=1 doesn't open the app.
set -euo pipefail

ZIP=${SPLITWIRE_ZIP:-https://github.com/arpanz/Splitwire/releases/latest/download/Splitwire-macos.zip}
DIR=${SPLITWIRE_DIR:-$HOME/Applications}
APP="$DIR/Splitwire.app"

say() { printf '\033[1m%s\033[0m\n' "$*"; }

[[ $(uname -s) == Darwin ]] || { echo "This installer is for macOS. See https://github.com/arpanz/Splitwire#install" >&2; exit 1; }
major=$(sw_vers -productVersion | cut -d. -f1)
(( major >= 14 )) || { echo "Splitwire needs macOS 14 or later (this Mac has $(sw_vers -productVersion))." >&2; exit 1; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

say "Downloading Splitwire…"
if [[ -f $ZIP ]]; then cp "$ZIP" "$tmp/s.zip"; else curl -fL --progress-bar -o "$tmp/s.zip" "$ZIP"; fi
ditto -x -k "$tmp/s.zip" "$tmp/x"
[[ -d $tmp/x/Splitwire.app ]] || { echo "The download doesn't contain Splitwire.app." >&2; exit 1; }

# Quit the copy being replaced if it's running; quitting restores the proxy settings it changed.
if pgrep -qf "^$APP/Contents/MacOS/Splitwire"; then
  say "Quitting the running Splitwire…"
  osascript -e 'tell application id "io.github.arpanz.splitwire" to quit' >/dev/null 2>&1 || true
  for _ in 1 2 3 4 5 6 7 8 9 10; do pgrep -qf "^$APP/Contents/MacOS/Splitwire" || break; sleep 0.5; done
fi

mkdir -p "$DIR"
rm -rf "$APP"
ditto "$tmp/x/Splitwire.app" "$APP"
xattr -dr com.apple.quarantine "$APP" 2>/dev/null || true
say "Installed to $APP"

if [[ -z ${SPLITWIRE_NO_OPEN:-} ]]; then
  open "$APP"
  say "Splitwire is running: click the shield in the menu bar."
fi
if ! [[ -x /usr/local/bin/warp-cli || -x /opt/homebrew/bin/warp-cli ]]; then
  echo
  echo "For WARP, also install Cloudflare's free WARP app: https://one.one.one.one/"
  echo "Open it once and accept its terms; Splitwire does the rest."
fi
