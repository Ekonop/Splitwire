#!/usr/bin/env bash
# Signal-teardown integration test.
#
# Starts the real daemon with a fake ciadpi that listens on the SOCKS port, then sends
# SIGTERM. Asserts: process tree gone, port released, state off, proxy snapshot absent.
# Runs entirely inside a throwaway XDG tree, so it never touches the user's session.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CLI="$ROOT/linux/target/debug/splitwire-cli"
TMP="$(mktemp -d)"
export XDG_CONFIG_HOME="$TMP/config" XDG_STATE_HOME="$TMP/state" XDG_DATA_HOME="$TMP/data"
export XDG_RUNTIME_DIR="$TMP/run"
export SPLITWIRE_DESKTOP=headless
mkdir -p "$XDG_RUNTIME_DIR" "$TMP/bin"
chmod 700 "$XDG_RUNTIME_DIR"

SOCKS=18080
PAC=19080

cat > "$TMP/bin/ciadpi" <<'PY'
#!/usr/bin/env python3
import socket, sys, signal, time
port = int(sys.argv[sys.argv.index("-p") + 1])
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", port))
s.listen(8)
open(sys.argv[0] + ".ready", "w").write("ok")
while True:
    c, _ = s.accept()
    c.close()
PY
chmod +x "$TMP/bin/ciadpi"
export SPLITWIRE_CIADPI="$TMP/bin/ciadpi"

cleanup() {
  [ -n "${DAEMON:-}" ] && kill "$DAEMON" 2>/dev/null || true
  rm -rf "$TMP"
}
trap cleanup EXIT

[ -x "$CLI" ] || { echo "build first: (cd $ROOT/linux && cargo build -p splitwire-cli)"; exit 1; }

"$CLI" set socks_port "$SOCKS" >/dev/null
"$CLI" set pac_port "$PAC" >/dev/null
"$CLI" set desktop_proxy false >/dev/null
echo "starting bypass mode"
"$CLI" start --mode bypass --json >/dev/null

DAEMON="$(cat "$XDG_RUNTIME_DIR/splitwire/daemon.pid")"
CIADPI="$(awk '{print $1}' "$XDG_RUNTIME_DIR/splitwire/ciadpi.pid")"
[ -n "$DAEMON" ] && [ -n "$CIADPI" ] || { echo "FAIL: missing pids"; exit 1; }
kill -0 "$DAEMON"
kill -0 "$CIADPI"
python3 - "$SOCKS" <<'PY'
import socket, sys
s = socket.create_connection(("127.0.0.1", int(sys.argv[1])), timeout=2)
s.close()
PY
echo "daemon=$DAEMON ciadpi=$CIADPI listening"

kill -TERM "$DAEMON"
for _ in $(seq 1 50); do
  kill -0 "$DAEMON" 2>/dev/null || break
  sleep 0.1
done
kill -0 "$DAEMON" 2>/dev/null && { echo "FAIL: daemon ignored SIGTERM"; exit 1; }
kill -0 "$CIADPI" 2>/dev/null && { echo "FAIL: ciadpi orphaned"; exit 1; }
DAEMON=""

python3 - "$SOCKS" <<'PY'
import socket, sys
s = socket.socket()
try:
    s.connect(("127.0.0.1", int(sys.argv[1])))
    raise SystemExit("FAIL: SOCKS port still open")
except ConnectionRefusedError:
    pass
finally:
    s.close()
PY

python3 - "$XDG_STATE_HOME/splitwire/state.json" <<'PY'
import json, sys
st = json.load(open(sys.argv[1]))
assert st["phase"] == "off", f"FAIL: phase {st['phase']}"
assert st["mode"] == "off", f"FAIL: mode {st['mode']}"
print("state:", st["phase"], st["mode"])
PY
[ -e "$XDG_STATE_HOME/splitwire/proxy-snapshot.json" ] && { echo "FAIL: proxy snapshot left behind"; exit 1; }
[ -e "$XDG_RUNTIME_DIR/splitwire/daemon.sock" ] && { echo "FAIL: socket left behind"; exit 1; }

echo "PASS: SIGTERM teardown restored everything"

# Crash path: SIGKILL the daemon, then confirm the next launch sweeps the tagged ciadpi and
# restores the proxy snapshot instead of leaving an unattributable listener behind.
"$CLI" start --mode bypass --json >/dev/null
CRASH_PID="$(cat "$XDG_RUNTIME_DIR/splitwire/daemon.pid")"
kill -KILL "$CRASH_PID"
sleep 0.3
start_again=0
"$CLI" status --json >/dev/null || start_again=1
[ "$start_again" -eq 0 ] || { echo "FAIL: status after crash"; exit 1; }
sleep 0.3
CIADPI2="$(awk '{print $1}' "$XDG_RUNTIME_DIR/splitwire/ciadpi.pid" 2>/dev/null || true)"
if [ -n "${CIADPI2:-}" ] && kill -0 "$CIADPI2" 2>/dev/null; then
  echo "FAIL: ciadpi survived crash recovery"
  exit 1
fi
[ -e "$XDG_STATE_HOME/splitwire/proxy-snapshot.json" ] && { echo "FAIL: snapshot survived crash recovery"; exit 1; }
echo "PASS: SIGKILL crash recovery swept ciadpi and restored the proxy"
