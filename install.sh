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
have_warp() { [[ -x /usr/local/bin/warp-cli || -x /opt/homebrew/bin/warp-cli ]]; }

# What to do when this network keeps the download from working. Goes after the first line.
retry_steps() {
  echo "  1. If this Wi-Fi has a sign-in page, sign in in your browser first."
  echo "  2. Or connect this Mac to your phone's hotspot."
  echo "Then run the same command again."
}

[[ $(uname -s) == Darwin ]] || { echo "This installer is only for Mac. For Windows or Android, see https://github.com/arpanz/Splitwire#install" >&2; exit 1; }
major=$(sw_vers -productVersion | cut -d. -f1)
if (( major < 14 )); then
  echo "Splitwire needs macOS 14 (Sonoma) or newer. This Mac has macOS $(sw_vers -productVersion)." >&2
  # System Settings is macOS 13 and newer; older Macs have System Preferences.
  if (( major >= 13 )); then where='System Settings > General > Software Update'; else where='System Preferences > Software Update'; fi
  echo "Update it in $where, then run this command again." >&2
  exit 1
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

say "Downloading Splitwire…"
# On failure, the tool's own exit code (as before), after its own error line and these.
if [[ -f $ZIP ]]; then cp "$ZIP" "$tmp/s.zip"; else
  curl -fL --progress-bar -o "$tmp/s.zip" "$ZIP" || {
    rc=$?
    { echo "Couldn't download Splitwire. This network may block GitHub."; retry_steps; } >&2
    exit $rc
  }
fi
ditto -x -k "$tmp/s.zip" "$tmp/x" || {
  rc=$?
  { echo "This network sent a sign-in or block page instead of Splitwire."; retry_steps; } >&2
  exit $rc
}
[[ -d $tmp/x/Splitwire.app ]] || { echo "The download didn't contain Splitwire. Wait a few minutes and run the same command again." >&2; exit 1; }

# Quit the copy being replaced if it's running; quitting restores the proxy settings it changed.
if pgrep -qf "^$APP/Contents/MacOS/Splitwire"; then
  say "Closing the old Splitwire…"
  osascript -e 'tell application id "io.github.arpanz.splitwire" to quit' >/dev/null 2>&1 || true
  for _ in 1 2 3 4 5 6 7 8 9 10; do pgrep -qf "^$APP/Contents/MacOS/Splitwire" || break; sleep 0.5; done
fi

mkdir -p "$DIR"
rm -rf "$APP"
ditto "$tmp/x/Splitwire.app" "$APP"
xattr -dr com.apple.quarantine "$APP" 2>/dev/null || true
if [[ $DIR == "$HOME/Applications" ]]; then
  say "Installed Splitwire in your own Applications folder ($APP)."
else
  say "Installed to $APP"
fi

if [[ -z ${SPLITWIRE_NO_OPEN:-} ]]; then
  open "$APP"
  say "Splitwire is running. Click the shield in the menu bar, at the top right of the screen."
  if have_warp; then
    echo "Turn the WARP switch on and wait until it says \"WARP is on\". On a network that blocks WARP, this can take up to 7 minutes."
  fi
fi

# Cloudflare WARP. Nothing here fails the install: the bypass works without WARP.
WARP_PKG_URL=https://downloads.cloudflareclient.com/v1/download/macos/ga
WARP_SIGNER='Developer ID Installer: Cloudflare Inc. (68WVV388M8)'

warp_hint() {
  echo "Splitwire's WARP switch needs Cloudflare WARP, a free app from Cloudflare."
  echo "To get it later: click Splitwire's shield, then Get Cloudflare WARP."
  echo "If the download or WARP's setup doesn't work on this network, do it once on your phone's hotspot."
}

# Downloads Cloudflare's installer and opens it. Kept in Splitwire's caches folder, not
# Downloads (which would make macOS ask Terminal for access). Called after ||, so set -e is off
# in here: every step returns on failure itself. Returns 2 when the network sent something else
# (it then says so itself), 1 on any other failure.
get_warp() {
  local dir="$HOME/Library/Caches/io.github.arpanz.splitwire" pkg sig
  pkg="$dir/Cloudflare_WARP.pkg"
  mkdir -p "$dir" || return 1
  say "Downloading Cloudflare WARP (about 180 MB). This can take a few minutes…"
  # Gives up on a stall (under 1 KB/s for a minute), not on a slow but working link.
  curl -fL --progress-bar --connect-timeout 20 --speed-limit 1024 --speed-time 60 -o "$pkg.part" "$WARP_PKG_URL" \
    || { rm -f "$pkg.part"; return 1; }
  # A network's block page or captive portal also downloads fine: only open what Cloudflare signed.
  sig=$(pkgutil --check-signature "$pkg.part" 2>/dev/null) || sig=''
  if [[ $sig != *"Status: signed by a developer certificate issued by Apple"* || $sig != *"$WARP_SIGNER"* ]]; then
    rm -f "$pkg.part"
    echo "This network sent a sign-in or block page instead of WARP." >&2
    return 2
  fi
  mv -f "$pkg.part" "$pkg" || return 1
  open "$pkg" || return 1
  say "Cloudflare's installer is open. Next:"
  echo "  1. Finish the installer. It asks for your Mac's password."
  echo "  2. Open the Cloudflare WARP app (the cloud icon in the menu bar) and accept its terms."
  echo "  3. Click Splitwire's shield and turn WARP on. Wait until it says \"WARP is on\" or \"Done. WARP is set up.\""
  echo "If step 2 or 3 doesn't work on this network, do them once on your phone's hotspot."
  echo "Then go back to your usual Wi-Fi. WARP turns on by itself in a minute or two."
}

if ! have_warp; then
  echo
  # Under `curl | bash` the script itself is stdin, so ask on the terminal; no terminal, no question.
  if [[ -z ${SPLITWIRE_NO_WARP:-}${SPLITWIRE_NO_OPEN:-} ]] && (: </dev/tty) 2>/dev/null; then
    printf "Splitwire's main switch needs Cloudflare WARP, a free app from Cloudflare. It isn't on this Mac yet.\n"
    printf 'Download it now? About 180 MB. (Without it, only the bypass for websites works.)\n'
    printf 'Press Return for yes, or type n and press Return to skip: '
    read -r answer </dev/tty || answer=n
    case $answer in
      [nN]*) warp_hint ;;
      *) get_warp || {
           # 2: get_warp already said what the network sent instead.
           (( $? == 2 )) || echo "Couldn't download Cloudflare WARP. This network probably blocks Cloudflare."
           echo "  1. Connect this Mac to your phone's hotspot."
           echo "  2. Click Splitwire's shield, then Get Cloudflare WARP."
           echo "  3. Stay on the hotspot until WARP is installed, its terms are accepted, and Splitwire says \"WARP is on\" or \"Done. WARP is set up.\""
           echo "  4. Go back to your usual Wi-Fi. WARP turns on by itself in a minute or two."
         } ;;
    esac
  else
    warp_hint
  fi
fi

# The picture guide ships inside the app; the Help button opens it.
if [[ -f "$APP/Contents/Resources/Start here (Mac).png" ]]; then
  echo
  echo "Help with pictures: click Splitwire's shield, then Help."
fi
