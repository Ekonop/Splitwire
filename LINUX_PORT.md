# Splitwire on Linux

This branch adds a native Linux port next to the existing macOS and Windows clients.
The goal is parity, not a fork of the behaviour: the same endpoint hunt, the same
`ciadpi` flags, the same PAC semantics and the same 90-second health checks, wrapped in
a headless CLI/daemon that other tools can supervise and in a Tauri tray app for desktop
use.

Upstream compatibility is deliberate. Nothing in this repository knows about any
downstream consumer; the CLI exposes a small JSON protocol over a Unix socket.

## Layout

```
shared/                 Pure logic shared by the Windows and Linux clients
  src/probe.rs          curl classification: open / SNI reset / IP timeout
  src/pac.rs            Local PAC server + PAC script generation
  src/warp_endpoints.rs 188.114.96.0/22 candidates, warp-cli parsing, search state
linux/core/             Linux engine (no UI toolkit linked)
  warp.rs               warp-cli wrapper, registration, endpoint hunt, split tunnel
  byedpi.rs             ciadpi lifecycle, port checks, orphan sweep, flag validation
  pac.rs                PAC server bound to loopback or the hotspot gateway
  health.rs             90 s health loop over the active route
  platform.rs           Desktop proxy snapshot/restore (GNOME, KDE, headless)
  engine.rs             Start/stop state machine, settings, events
  daemon.rs             Newline-JSON Unix socket API
linux/cli/              splitwire-cli (headless)
linux/app/              splitwire-tray (Tauri 2 tray + panel)
linux/install.sh        User-local installer and systemd --user unit
linux/tests/teardown.sh SIGTERM teardown integration test
```

The Windows client now depends on `shared/` by path, so the endpoint list, PAC template
and probe classifier only exist once. `windows/core/src/{probe,pac}.rs` re-export the
shared modules and keep their previous public API.

## Build

Requirements: Rust 1.77+, `curl`, `make`, `gcc`, and `pkg-config`. The tray app also
needs WebKitGTK 4.1 and an AppIndicator implementation.

```sh
# Headless CLI + daemon
cargo build --release --manifest-path linux/Cargo.toml -p splitwire-cli

# Tray app (optional)
cargo build --release --manifest-path linux/Cargo.toml -p splitwire-linux-app
```

`linux/install.sh` automates the user-local install, builds the vendored `ciadpi` from
`vendor/byedpi`, writes `~/.config/systemd/user/splitwire.service` and, with `--tray`,
a desktop entry. It never writes outside `$HOME`.

## WARP backend

The backend drives Cloudflare's official `cloudflare-warp` package (`warp-svc` +
`warp-cli`). It detects the distro and prints the matching install hint:

| Distro | Package |
| --- | --- |
| Debian / Ubuntu | `cloudflare-warp` from `https://pkg.cloudflareclient.com/` |
| Fedora / RHEL | `cloudflare-warp` from Cloudflare's RPM repo |
| Arch | `cloudflare-warp-bin` |

Registration is reused when present. When the registration API is blocked the engine
returns a structured `needs_registration` error instead of silently failing; the tray
shows the one-time setup banner and the CLI exposes `splitwire-cli register`.

The endpoint hunt mirrors the upstream state machine: the candidates in
`188.114.96.0/22` are tried in order, each with an 18-second connect window and up to
16 attempts, and progress is published as `Trying other addresses: X of N`. The winning
override is kept; if nothing connects the previous endpoint is restored. Because full
tunnel mode is required for hotspot routing, the search forces the WireGuard protocol
first and reports `masque_fallback` when the account can only use MASQUE.

Before connecting, the hotspot LAN is added to WARP's split tunnel
(`warp-cli tunnel ip add-range 10.42.0.0/24`) and removed on stop. This keeps the
gateway and its UI reachable while client traffic follows the tunnel.

## SNI bypass backend

`ciadpi` is built from the pinned `vendor/byedpi` submodule. The engine appends only
`-i <bind> -p <port> -U`; user flags that would move the listener or daemonize are
rejected. On start the engine also sweeps any tagged `ciadpi` left behind by an unclean
exit.

The PAC server binds to loopback by default. For hotspot use, `lan_bind` can be set to
the AP gateway (e.g. `10.42.0.1`) so clients get the PAC file and SOCKS listener without
exposing either on the WAN. `0.0.0.0`, public addresses and invalid modes are rejected
by `Settings::validate`.

Desktop proxy changes are reversible by construction: the current GNOME `gsettings`
keys or KDE `kioslaverc` group are snapshotted to
`~/.local/state/splitwire/proxy-snapshot.json` before the first mutation. On stop,
`SIGINT`, `SIGTERM`, `SIGHUP` or the next launch after a crash, the snapshot is restored.
Headless sessions skip desktop mutation entirely and only expose the PAC/SOCKS URLs.

## IPC

`splitwire-cli daemon` listens on `$XDG_RUNTIME_DIR/splitwire/daemon.sock` (mode 0600)
and accepts one JSON object per line:

```json
{"cmd":"status"}
{"cmd":"start","mode":"warp"}
{"cmd":"set","key":"lan_bind","value":"10.42.0.1"}
{"cmd":"watch"}
```

Replies are JSON. `watch` streams state events and then every subsequent event, which is
what the tray app and external supervisors consume. `splitwire-cli` starts the daemon on
demand for mutating commands; read-only commands answer from a short-lived engine.

## Health checks

Every 90 seconds the engine probes the configured sites through the active path: the
WARP interface in full-tunnel mode, `socks5h://127.0.0.1:<port>` in bypass mode, and
never directly over the unfiltered interface. Results reuse upstream's classification
(`open`, `sni_reset`, `ip_timeout`, `unreachable`) and are published in the status
payload and event stream.

## Verification

```sh
# Unit and integration tests
cargo test --manifest-path linux/Cargo.toml --workspace
cargo test --manifest-path shared/Cargo.toml
linux/tests/teardown.sh

# WARP mode: must print warp=on
curl -s --noproxy '*' https://www.cloudflare.com/cdn-cgi/trace | grep '^warp='

# Bypass mode: through the local proxy only
curl -v --proxy socks5h://127.0.0.1:1080 https://example.com

# Clean teardown: no ciadpi, no socket, snapshot removed
pgrep -a ciadpi; ls ~/.local/state/splitwire
```

Health probes only ever leave through the tunnel or the local SOCKS listener, so a
failed check cannot leak the test host list over the unfiltered uplink.

Measured on the development machine (CachyOS, KDE Wayland, Cloudflare WARP
2026.8.2115.0):

| Check | Result |
| --- | --- |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo test --workspace` (linux) / shared | 23 + 16 passing |
| bypass start, PAC + SOCKS probe of normal sites | 200 through `socks5h://` |
| direct probe of the blocked test sites | TLS reset / timeout (IP-level block) |
| WARP endpoint hunt (MASQUE registration) | 16 candidates tried, no WireGuard handshake, `no_endpoint`, previous override restored |
| WARP with WireGuard registration | connected in ~2 s on `188.114.97.1:854`; `warp=on`; all six test sites open |
| `SIGTERM` teardown | daemon and ciadpi gone, port closed, snapshot and socket removed |
| `SIGKILL` recovery | next launch swept the tagged ciadpi and restored the proxy snapshot |

The same network blocks the six default test sites at the IP layer, so no SNI desync
preset can make them pass here; the health report classifies them as blocked rather than
pretending the bypass worked. Through the WARP tunnel the same six sites returned 200.

A MASQUE-only registration is the most common "WARP will not connect" cause on Linux.
The engine detects the P-256 key, forces WireGuard mode and calls
`warp-cli tunnel rotate-keys`; when Cloudflare's API is unreachable it returns
`masque_fallback` with the one-time instructions instead of starting a doomed hunt.

## Notes and limitations

- Full-tunnel WARP requires the WireGuard protocol on Linux; MASQUE-only accounts get
  `masque_fallback` with the exact `warp-cli` command to run.
- `warp-svc` must be running. The engine reports `warp_service_inactive` with the
  `systemctl` hint instead of trying to start a system service itself.
- On networks that block the destination at the IP layer (rather than on SNI), no SNI
  desync preset can recover the site. The health report distinguishes this from a
  working bypass by classifying the failure instead of claiming success.
- Policy routing/NAT for hotspot clients belongs to the hotspot manager, not to
  Splitwire; the CLI deliberately does not edit firewall tables.
