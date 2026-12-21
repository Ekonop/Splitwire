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
linux/app/              splitwire-tray (Tauri 2 tray + panel, settings, logs window)
linux/install.sh        User-local installer and systemd --user unit
linux/tests/teardown.sh SIGTERM teardown integration test
```

## Desktop app

`splitwire-tray` mirrors the macOS and Windows clients instead of shipping a reduced
Linux-only panel:

- **Tray menu**: live state line and icon, turn WARP on/off, turn SNI bypass on/off,
  stop everything, check test sites now, open Logs & diagnostics, export diagnostics,
  Settings, Quit. Left-click opens the panel.
- **Panel**: the same split card as upstream with WARP and ByeDPI independent switches
  (both can run together). While WARP connects it shows `Trying other addresses: X of N`
  and the remaining estimate, the current endpoint, and the account's protocol. The
  one-time WARP setup card covers the hotspot hand-off and offers **Register WARP**,
  **Check again**, and **Diagnostics**. Failed WARP and bypass starts keep their
  problem details and a **Try again** action. Test sites are shown as rows with
  open / blocked verdicts (over SNI reset or IP timeout) and that check never leaks outside
  the tunnel.
- **Update banner**: shows a newer GitHub release, the reinstall command with a copy button, and a dismiss button.
- **Settings**: General (launch at login, check for updates, desktop proxy, bypass proxy mode PAC/SOCKS,
  gateway listener bind, SOCKS and PAC ports, bypass scope), Test Sites, Sites, WARP and
  hotspot options (exclude LAN from split tunnel, endpoint search, prefer WireGuard,
  health interval), Advanced flags and override endpoint, and Diagnostics/reset (open
  logs, export bundle, probe endpoints, cleanup, restore defaults).
- **Logs & diagnostics window**: Report, daemon and ByeDPI tabs, copy, export, auto
  refresh. The text report is built by the daemon so the UI, CLI and other consumers see
  the same facts.

Hotspot-facing settings: `lan_bind` pins the PAC/SOCKS listeners to the gateway address
(e.g. `10.42.0.1`) instead of loopback so clients can use the proxy without exposing it
on the WAN; `exclude_lan` adds the gateway subnet to WARP's split tunnel. The daemon never
edits firewall/NAT tables: hotspot managers own policy routing and NAT for their clients.
The CLI exposes the same surface for headless use:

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
installs the tray binary with a matching `io.splitwire.linux.desktop` launcher plus the
brand icon in every hicolor theme size (16–512 px) so KDE/GNOME panels and alt-tab show
it, and stamps the embedded icon on the panel, settings and logs windows. It never
writes outside `$HOME`.

```sh
splitwire-cli start --mode warp|bypass|both
splitwire-cli stop [--mode warp|bypass]
splitwire-cli status --json
splitwire-cli health --json
splitwire-cli probe [--limit N]       # TCP reachability of WARP candidates, reports honest limits
splitwire-cli register
splitwire-cli logs [--tail N]
splitwire-cli diagnostics [--export]
splitwire-cli dismiss | reset-settings | cleanup | shutdown
```

Every command supports `--json`. Read-only commands answer directly; mutating commands
talk to the daemon (and start it on demand).

## WARP backend

The backend drives Cloudflare's official `cloudflare-warp` package (`warp-svc` +
`warp-cli`). It detects the distro and prints the matching install hint:

| Distro | Package |
| --- | --- |
| Debian / Ubuntu | `cloudflare-warp` from `https://pkg.cloudflareclient.com/` |
| Fedora / RHEL | `cloudflare-warp` from Cloudflare's RPM repo — `sudo sh ~/.local/lib/splitwire/get-warp.sh` adds the repo and pins the newest Fedora release Cloudflare builds for |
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

After the tunnel is up the engine measures the route through `cloudflare.com/cdn-cgi/trace`
and, if it is far from the nearest colo, reconnects to a few other endpoints and keeps the
fastest route (`warp_route` in the status JSON). The last good route is remembered for a day
in `warp_routes.txt`. This is the same route-settling pass as upstream v0.5.

## Update check

The daemon asks GitHub once a day (with an hourly retry after a failed try) whether a newer
release exists. It only reads the `/releases/latest` redirect, sends nothing about the
machine, and never downloads or runs anything. When a newer version exists the panel shows
a banner with the reinstall command and a "What's new" link; the banner can be dismissed
until the next release. "Check for updates" in Settings turns this off or on.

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
| `cargo test --workspace` (linux) / shared | 24 + 16 passing |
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
- There is no prebuilt package yet: `linux/install.sh` is a user-local source install.
  A distro package can wrap the same binaries, systemd user unit, icons, and desktop file.

## Kernel WireGuard (`wgcf`) fallback: design

`cloudflare-warp` is the supported backend. Some kernels, containers, or distro builds
cannot run `warp-svc` alongside a routed hotspot. The fallback keeps the same endpoint
hunter and the same `WarpService` surface, but replaces only the tunnel backend:

1. **Detection.** If `warp-cli` is missing, `warp-svc` is inactive, or the user selects
   `WARP_BACKEND=wgcf`, the engine checks for `wgcf` and `wg-quick`. Missing tools return
   `wgcf_not_installed` with the upstream install hint instead of a generic failure.
2. **Registration.** `wgcf register --accept-tos` creates `wgcf-account.toml` under
   `$XDG_CONFIG_HOME/splitwire/wgcf/`. `wgcf generate` writes a profile template. The
   device key and address are reused across starts, exactly like WARP's saved key.
3. **Endpoint hunt.** The existing `188.114.96.0/22` prober is unchanged. For each
   candidate, the engine rewrites `Endpoint = <ip>:<port>` in the generated profile and
   calls the privileged helper `wg-quick up <profile>`, waits for a handshake, and calls
   `wg-quick down <profile>` on failure. Progress is the same `Trying other addresses:
   X of N` event; the winning endpoint is persisted in state.
4. **Privilege boundary.** `wg-quick` needs root. A single polkit-backed helper
   (`splitwire-wg-helper`) owns only `up`, `down`, and `status` for profiles under the
   Splitwire config directory. The user-facing CLI never runs arbitrary commands as root.
5. **MTU and routing.** The profile sets `MTU = 1280`. `wg-quick` installs the default
   route; the hotspot manager still owns NAT/MSS clamping and must exclude the hotspot
   LAN, exactly as it does for `CloudflareWARP`. The helper removes the interface and
   its routes on `down`, including after a crash (systemd unit `ExecStopPost`).
6. **Health checks.** They stay identical: probe through the `wgcf` interface name
   (`wg0` by default) or the local SOCKS listener. No probe goes over the uplink.

This is deliberately a backend seam, not a second product: `warp.rs` keeps one state
machine and swaps only the four operations `ensure_registered`, `set_endpoint`,
`connect`, and `disconnect`. It is documented rather than enabled by default because
`warp-svc` is the path Cloudflare supports and the one verified end-to-end here.
