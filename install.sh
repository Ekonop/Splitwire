#!/bin/bash
# Installs (or updates) Splitwire for macOS:
#
#   curl -fsSL https://raw.githubusercontent.com/arpanz/Splitwire/main/install.sh | bash
#
# Downloads the latest release into ~/Applications and opens it. No password needed.
# Files fetched with curl aren't quarantined, so macOS opens the app without the
# "can't be opened" warning a browser download gets.
#
# If Cloudflare WARP isn't installed, offers to download its installer (signed by Cloudflare)
# and open it. That installer asks for the password; Splitwire itself never does. WARP's
# terms are accepted by the user in WARP's own app.
#
# For testing: SPLITWIRE_ZIP=<path or URL> uses that zip, SPLITWIRE_DIR=<folder> installs
# there, SPLITWIRE_NO_OPEN=1 doesn't open the app (and doesn't offer WARP),
# SPLITWIRE_NO_WARP=1 doesn't offer WARP.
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

# Cloudflare WARP. Nothing here fails the install: the bypass works without WARP.
WARP_PKG_URL=https://downloads.cloudflareclient.com/v1/download/macos/ga
WARP_SIGNER='Developer ID Installer: Cloudflare Inc. (68WVV388M8)'

warp_hint() {
  echo "For WARP, also install Cloudflare's free WARP app: https://one.one.one.one/"
  echo "Its installer asks for your password. Then open WARP once and accept its terms; Splitwire does the rest."
}

# Downloads Cloudflare's installer and opens it. Kept in Splitwire's caches folder, not
# Downloads (which would make macOS ask Terminal for access). Called after ||, so set -e is off
# in here: every step returns on failure itself.
get_warp() {
  local dir="$HOME/Library/Caches/io.github.arpanz.splitwire" pkg sig
  pkg="$dir/Cloudflare_WARP.pkg"
  mkdir -p "$dir" || return 1
  say "Downloading Cloudflare WARP…"
  # Gives up on a stall (under 1 KB/s for a minute), not on a slow but working link.
  curl -fL --progress-bar --connect-timeout 20 --speed-limit 1024 --speed-time 60 -o "$pkg.part" "$WARP_PKG_URL" \
    || { rm -f "$pkg.part"; return 1; }
  # A network's block page or captive portal also downloads fine: only open what Cloudflare signed.
  sig=$(pkgutil --check-signature "$pkg.part" 2>/dev/null) || sig=''
  if [[ $sig != *"Status: signed by a developer certificate issued by Apple"* || $sig != *"$WARP_SIGNER"* ]]; then
    rm -f "$pkg.part"
    echo "What came back isn't Cloudflare's signed installer; the network may have replaced it." >&2
    return 1
  fi
  mv -f "$pkg.part" "$pkg" || return 1
  open "$pkg" || return 1
  say "Cloudflare's installer is open: finish it (it asks for your password), then accept WARP's terms in its app."
}

if ! [[ -x /usr/local/bin/warp-cli || -x /opt/homebrew/bin/warp-cli ]]; then
  echo
  # Under `curl | bash` the script itself is stdin, so ask on the terminal; no terminal, no question.
  if [[ -z ${SPLITWIRE_NO_WARP:-}${SPLITWIRE_NO_OPEN:-} ]] && (: </dev/tty) 2>/dev/null; then
    printf "Splitwire's main switch uses Cloudflare's free WARP app, which isn't installed.\n"
    printf 'Download and open its installer now? (about 180 MB; skip if you only want the bypass) [Y/n] '
    read -r answer </dev/tty || answer=n
    case $answer in
      [nN]*) warp_hint ;;
      *) get_warp || {
           echo "Couldn't download WARP. Get it from https://one.one.one.one/ instead. If Cloudflare's"
           echo "sites don't load on this network, download it once on your phone's hotspot."
         } ;;
    esac
  else
    warp_hint
  fi
fi
