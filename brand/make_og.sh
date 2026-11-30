#!/bin/bash
# Renders brand/og-card.html to docs/og.png (1200x630), the website's share image (og:image).
# Needs Google Chrome and python3. Serves the repo over 127.0.0.1 so the card's fonts load.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
CHROME=${CHROME:-"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"}
PORT=${PORT:-8791}

python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$ROOT" >/dev/null 2>&1 &
SERVER=$!
trap 'kill $SERVER 2>/dev/null' EXIT
for _ in 1 2 3 4 5 6 7 8 9 10; do curl -s "http://127.0.0.1:$PORT/" >/dev/null && break; sleep 0.3; done

"$CHROME" --headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor=1 \
  --window-size=1200,630 --virtual-time-budget=4000 \
  --screenshot="$ROOT/docs/og.png" "http://127.0.0.1:$PORT/brand/og-card.html" 2>/dev/null

echo "wrote docs/og.png ($(wc -c < "$ROOT/docs/og.png" | tr -d ' ') bytes)"
