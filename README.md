# Splitwire

A macOS menu bar app that gets sites past firewalls that block by **site name (SNI)**: the kind
many campus, office and some ISP networks use to block game stores, Discord, Reddit and so on.

It runs [ByeDPI](https://github.com/hufrea/byedpi) locally, points macOS at it with a proxy
auto-config file that **fails open**, checks every 90 seconds whether the bypass actually works,
and can also get the **Cloudflare WARP** client connected on networks that block WARP's usual
addresses.

Everything runs on your Mac: no servers, no accounts, no telemetry. It is not a VPN.

A Windows version (preview) lives in [`windows/`](windows), and an Android app (WARP only) in
[`android/`](android). See [Windows](#windows) and [Android](#android).

---

## Contents

- [Is this for you?](#is-this-for-you)
- [Features](#features)
- [Install](#install)
- [Windows](#windows)
- [Android](#android)
- [Using it](#using-it)
- [How it works](#how-it-works)
- [Cloudflare WARP](#cloudflare-warp)
- [Sites](#sites)
- [Flags](#flags)
- [What to expect](#what-to-expect)
- [Limitations](#limitations)
- [Troubleshooting](#troubleshooting)
- [Privacy and safety](#privacy-and-safety)
- [Uninstall](#uninstall)
- [Project layout](#project-layout)
- [Credits and license](#credits-and-license)

---

## Is this for you?

Run this on the network that blocks things:

```sh
curl -v https://store.steampowered.com -o /dev/null 2>&1 | grep -E 'Connected|reset|SSL'
```

| What you see | Meaning | Splitwire helps? |
|---|---|---|
| `Connected to …` then `Connection reset by peer` right after the TLS hello | Blocked by site name (SNI) | **Yes** |
| The connection never opens (`timed out`, `Couldn't connect`) | Blocked by IP address | No. Try the [WARP](#cloudflare-warp) part |
| The page loads | Not blocked | Not needed |

To confirm it's the name and not the server, send a harmless name to the same IP. If this answers
(any HTTP status, even 400), the block is by name:

```sh
IP=$(dig +short store.steampowered.com | tail -1)
curl -sk -o /dev/null -w '%{http_code}\n' --resolve www.example.com:443:$IP https://www.example.com
```

---

## Features

- **A panel, not a menu.** Click the shield for a panel with an on/off switch, every test
  site's result, Cloudflare WARP's state and its controls. It updates live while open, and nothing
  in it waits on a slow command: switching on or off, checks and WARP all run in the background.
  Right-click the shield for a short menu (Turn On/Off, Check Now, Settings, Quit).
- **The icon shows the state at a glance:**
  - `shield.slash`: off
  - `checkmark.shield`: on, all test sites open
  - `exclamationmark.shield`: on, some blocked
  - `xmark.shield`: none open, or an error
- **Health check every 90 s** (and after wake). Each test site goes through the bypass and is
  marked ✓ open, ✗ blocked (reset or no answer) or – unreachable (IP block), with the reason.
- **Fails open.** If ByeDPI or the app itself dies, your Mac goes direct and keeps working.
  Nothing can leave you without internet.
- **Restores your settings.** It saves your proxy settings before changing them and puts them
  back on Turn Off, on Quit, when ByeDPI exits, and on the next launch after a crash.
- **Automatic fallback.** The default flags retry a reset connection with stronger splitting and
  remember per IP what worked.
- **Route everything, or only listed domains.** 45 game, mod and chat domains are included.
- **Cloudflare WARP helper.** Shows WARP's state, connects and disconnects it, and finds a WARP
  endpoint the network doesn't block.
- **Safe flag editing.** New flags are test-run first. Flags that would expose the proxy to the
  network (`-i`, `-p`, `-D`…) are refused.
- **Open at Login**, single instance, and a plain-text log.
- Universal app (Apple Silicon and Intel), about 1 MB, macOS 14 or later.

---

## Install

You build it yourself; it takes about a minute. That also avoids Gatekeeper warnings, because
macOS trusts apps you build locally.

**Needs:** macOS 14+ and Xcode or the Command Line Tools (`xcode-select --install`).

```sh
git clone --recursive https://github.com/arpanz/Splitwire.git
cd Splitwire
./build.sh install
open ~/Applications/Splitwire.app
```

- `./build.sh` alone builds `Splitwire.app` in the repo folder without installing it.
- If you cloned without `--recursive`, the script fetches the ByeDPI submodule itself.
- `install` copies the app to `~/Applications`, quitting a running copy first.

Then click the shield in the menu bar and flip the switch.

> Used the earlier build called **ByeDPI Bar**? Quit it and delete it first, so two apps don't
> manage the proxy settings at once. Splitwire recognises and cleans up the settings it left.

---

## Windows

A Windows port lives in [`windows/`](windows): the same design, with a tray icon, a panel and
a Settings window. It is a **preview**. CI builds it and runs a self-test on a Windows machine
on every change, but it hasn't been tried on a real filtered network yet.

**Download:** `Splitwire-windows-x64.zip` from [Releases](https://github.com/arpanz/Splitwire/releases)
once there is one, or from the latest run of the
[Windows workflow](https://github.com/arpanz/Splitwire/actions/workflows/windows.yml) (artifact
`Splitwire-windows-x64`, needs a GitHub sign-in, and arrives as a zip inside a zip). It holds
`Splitwire.exe`, `ciadpi.exe`, both licences and `README-Windows.txt`, with a `.sha256` file next to
it. Builds from `main` carry a provenance attestation:

```sh
gh attestation verify Splitwire-windows-x64.zip -R arpanz/Splitwire
```

Extract the whole zip to a folder, keep `ciadpi.exe` next to `Splitwire.exe`, and run it. No
installer, no admin rights. Needs Windows 10 (1803 or later) or 11, x64, with the WebView2
runtime (built into Windows 11 and current Windows 10).

**What's different from macOS:**

| | macOS | Windows |
|---|---|---|
| Decoy packets | Not available | **Available.** The default flags add a fake-packet group (below) |
| Setting it changes | Auto-proxy URL of each hardware network service | Your per-user (WinINet) proxy settings: "Use setup script" on; "Automatically detect settings" and a manual proxy off while on. No admin |
| Restoring | Saved before any change; put back on Turn Off, Quit, ByeDPI exiting, logout, next launch after a crash | Same, including sign-out and shutdown. ciadpi dies with the app (Job Object) |
| Open at Login | Login Items | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `Splitwire` |
| Cloudflare WARP | `warp-cli` | Same, `warp-cli.exe` from the WARP client |
| Settings | `defaults` domain `io.github.arpanz.splitwire` | `%APPDATA%\Splitwire\` (`settings.json`, and `owned.json` while your old settings are saved) |
| Log | `~/Library/Logs/Splitwire.log` | `%LOCALAPPDATA%\Splitwire\Splitwire.log` |

Default flags on Windows:

```
--tlsrec 1+s -A torst,ssl_err --tlsrec 1:30:1+s -A torst,ssl_err --tlsrec 1+s --split 1+s --disorder 3+s -A torst,ssl_err --disorder 1 --fake -1
```

The first two groups match macOS. The third splits before sending out of order, because a bare
`--disorder` misbehaves on Windows. The last is upstream ByeDPI's Windows decoy recipe. It comes
last because decoys are the least stable option on Windows, so it only runs for IPs where the
others failed.

**Known limits:**

- **SmartScreen and antivirus.** The app isn't code-signed. On "Windows protected your PC", click
  **More info → Run anyway**. Defender may flag a tool that gets around network filters: if you
  trust the build (check the SHA256), allow it in *Windows Security → Virus & threat protection →
  Protection history*, then extract the zip again.
- **Apps that ignore the Windows proxy settings** don't use it. Browsers do. Some apps use
  WinHTTP or their own settings, and Microsoft Store apps may not reach a proxy on `127.0.0.1`.
  WARP covers everything.
- **VPN and dial-up connections** have their own proxy settings in Windows, and a VPN that carries
  all traffic takes precedence. The panel says when a VPN is active.
- **Untested on real blocked networks** on Windows so far.

To undo everything by hand, see `README-Windows.txt` in the zip.

**Build from source.** `ciadpi.exe` is cross-compiled with mingw-w64, on Linux or macOS (or WSL):

```sh
git clone --recursive https://github.com/arpanz/Splitwire.git
cd Splitwire
windows/build-ciadpi.sh    # needs: apt install gcc-mingw-w64-x86-64, or brew install mingw-w64
```

The app is built on Windows with stable Rust (MSVC toolchain):

```bat
cd windows
cargo build --release
copy dist\ciadpi.exe target\release\
target\release\Splitwire.exe
```

`target\release\splitwire-selftest.exe dist\ciadpi.exe` runs the same end-to-end check as CI. It
changes your proxy settings and puts them back.

---

## Android

An Android app lives in [`android/`](android). It does one thing: **Cloudflare WARP**, built
in, on networks that block WARP's usual addresses. There's no ByeDPI bypass on Android. Needs
Android 10 or later.

- **One switch.** Tap the switch or the status card. The first time, Android asks once whether
  Splitwire may run a VPN.
- **Set up inside the app.** Accept Cloudflare's terms, then *Set up WARP* registers a device
  with Cloudflare's client API. No account, and no WARP app needed. Registration tries each
  address the API resolves to, because some networks block one of Cloudflare's ranges but not
  the other.
- **Find a working endpoint** tries WARP endpoints (addresses and ports) until one answers,
  then keeps it. `188.114.97.1:854` is tried first.
- **Test sites** are checked through WARP every 90 seconds while it's on.
- **Excluded apps** (Settings) skip the VPN, for example banking apps.
- **Shortcuts:** a Quick Settings tile (Settings → Shortcuts → Add, Android 13+), a pinned
  home-screen switch, and *Turn on* / *Turn off* when you long-press the app icon.

**How it connects.** The tunnel is WireGuard ([wireguard-android](https://git.zx2c4.com/wireguard-android)'s
GoBackend). Cloudflare only answers WireGuard packets whose three "reserved" header bytes hold
the device's `client_id` from registration, and sets those bytes in its replies too. Stock
WireGuard sends zeros and drops such replies. So WireGuard sends to a small relay inside the app
on `127.0.0.1`. The relay writes the client id into each outgoing packet, zeroes it in each
reply, and talks to Cloudflare over a socket that bypasses the VPN. If the app dies, Android
takes the VPN down and the phone goes direct.

**Build from source.** Android Studio, or with the Android SDK installed:

```sh
cd android
./gradlew :app:assembleDebug    # app/build/outputs/apk/debug/app-debug.apk
./gradlew :app:testDebugUnitTest
```

---

## Using it

Click the shield in the menu bar to open the panel. **WARP comes first; the bypass is the
backup:**

| Part | What it does |
|---|---|
| **WARP** (top card, ⌘T) | Cloudflare WARP's state, endpoint and the main switch: on connects WARP (with the saved endpoint, or searching for one), off disconnects it. **Find a working endpoint** searches on demand. Without the WARP client it offers the download. See [Cloudflare WARP](#cloudflare-warp) |
| **Bypass** (⌘B) | The ByeDPI bypass and its own switch: starts ByeDPI and points macOS at it, or puts everything back |
| **Test sites** | Collapsed to a summary ("5 / 6 open"); click to see each site: open, blocked (with the reason) or unreachable, and when they were last checked. They're checked through the bypass when it's on, otherwise through WARP. ↻ (⌘R) checks now |
| **Settings…** (⌘,) | Opens the Settings window (below) |
| **Log** | Opens `~/Library/Logs/Splitwire.log` |
| **Quit** (⌘Q) | Quits and restores your proxy settings |

If something goes wrong, the panel says what, with **Try Again**. Right-click the shield for a
short menu with Turn WARP On/Off, Turn Bypass On/Off, Check Now, Settings and Quit. The menu bar
shield shows WARP's state first, then the bypass's.

"Check now" never probes sites directly as well. On a real filtered network, sending a blocked
site's name in the clear made the filter block that server for a while, which broke the bypass
for it too.

**Settings** has three tabs:

| Tab | What's there |
|---|---|
| **General** | **Open at Login** (if the bypass was on when you quit, it turns back on). **Route through ByeDPI**: all web traffic (default) or only the listed domains. **ByeDPI flags**: empty = default; new flags are test-run and rejected with ByeDPI's own error if they don't work |
| **Test Sites** | The sites checked every 90 s. Use ones that are blocked on your network |
| **Routed Domains** | The list used by "only listed domains". Subdomains included |

The text boxes don't do smart dashes or quotes, so `--tlsrec` stays `--tlsrec`.

---

## How it works

### The block

When you open an HTTPS site, the first packet (the TLS *ClientHello*) carries the site's name in
plain text: the SNI. A DPI firewall reads that name and, if it's on its list, sends a TCP reset.
The browser shows *connection reset*.

### The bypass

[ByeDPI](https://github.com/hufrea/byedpi) (`ciadpi`) runs as a local SOCKS5 proxy on
`127.0.0.1:1080`. For each new connection it reshapes the ClientHello so the firewall can't read
the name in one piece. The default splits the TLS record right at the site name (`--tlsrec 1+s`).
The server joins the pieces back together as TLS allows, so nothing breaks on its side.

> On Linux and Windows, ByeDPI can also send **decoy** packets with a short TTL, which is what
> GoodbyeDPI-based tools rely on. ByeDPI compiles decoys **out** on macOS, so on a Mac only
> splitting is available. That is why some names stay blocked on some networks (see
> [What to expect](#what-to-expect)).

### Pointing macOS at it, safely

Splitwire doesn't set a plain SOCKS proxy. It serves a **proxy auto-config (PAC)** file from
`http://127.0.0.1:19590/splitwire.pac` and sets that on every hardware network service (Wi-Fi,
Ethernet…). The PAC says:

```js
// local and private addresses always go direct
return "SOCKS5 127.0.0.1:1080; SOCKS 127.0.0.1:1080; DIRECT";
```

This matters because a PAC **fails open**:

| Situation | What macOS does |
|---|---|
| Everything running | Through ByeDPI |
| ByeDPI died | `DIRECT` fallback: normal internet, blocked sites blocked again |
| Splitwire crashed or was force-quit | The PAC URL stops answering: macOS goes direct |

A `file://` PAC would be simpler, but macOS ignores it, hence the tiny built-in HTTP server.
The URL carries a version (`?v=N`) that changes whenever the PAC changes, so browsers can't keep a
stale copy.

### Never leaving a mess

- Before touching any setting, Splitwire writes what it is about to change (and what was there
  before) to its preferences.
- Turn Off, Quit, ByeDPI exiting unexpectedly, logout, and `kill` (SIGTERM, SIGHUP or SIGINT) all
  restore the saved settings.
- On launch it kills any ciadpi left by a crash and restores settings left by an earlier run.
  Services that fail to restore are kept on the list and retried.
- ciadpi ignores SIGTERM on macOS, so Splitwire stops it with SIGKILL.

### Health check

Every 90 s (and 8 s after wake), each test site is opened with `curl` through the bypass, and the
app confirms the PAC is still being served:

| Result | Shown as | Meaning |
|---|---|---|
| Any HTTP answer | ✓ | Got through |
| Reset or timeout after the hello | ✗ | Still blocked by name |
| DNS or TCP failure | – | IP block or no network; splitting can't fix it |

**Check Now** also tries each site *without* the bypass, so you can see which ones aren't blocked
at all on the current network.

---

## Cloudflare WARP

If the [WARP client](https://one.one.one.one/) is installed (`warp-cli`), WARP is the panel's main
switch. Splitwire checks its state every 10 seconds (every 2 while the panel is open), so the menu
bar shield is right even when you change WARP elsewhere.

**Why it helps:** WARP tunnels everything to Cloudflare, so the firewall sees neither names nor
destinations. Sites that ByeDPI alone can't open, open with WARP on.

**The catch:** some networks block WARP's default addresses (`162.159.192.0/24` and neighbours,
`engage.cloudflareclient.com`) by IP, over both UDP and TCP. WARP then sits at *Connecting*
forever. On the network this was built on, some addresses in `188.114.96.0/22` were **not**
blocked, and WARP connected over WireGuard when forced to `188.114.97.1:854` or
`188.114.98.1:500`. MASQUE did not connect there.

- **Turning WARP on** uses the saved endpoint override. If there is none, or it doesn't connect within
  14 s, it searches.
- **Find a working endpoint** sets WireGuard and tries up to 16 candidate `IP:port` pairs with
  `warp-cli tunnel endpoint set`, keeping the first that connects. The override lives in WARP's
  own settings, so the WARP app's switch works too afterwards. If none connects, it removes the
  override and tells you.
- **Turning WARP off** disconnects it. The endpoint override stays in WARP's settings (it only
  affects WARP itself, never your normal connection).

To undo the override:

```sh
warp-cli tunnel endpoint reset
```

You can leave the Splitwire bypass on while WARP is connected. It just adds nothing.

Splitwire never accepts Cloudflare's terms for you. Set WARP up once in its own app first.

---

## Sites

**Test sites** (checked every 90 s, editable):
`store.steampowered.com`, `steamcommunity.com`, `epicgames.com`, `gog.com`, `discord.com`,
`www.reddit.com`.

**Routed domains** (used only when routing is set to *only listed domains*, editable in Settings; subdomains included):

| Group | Domains |
|---|---|
| Steam | steampowered.com, steamcommunity.com, steamstatic.com, steamserver.net, steamcontent.com, steamusercontent.com, valvesoftware.com, steam-chat.com |
| Epic | epicgames.com, epicgames.dev, epicgamescdn.com, unrealengine.com, fortnite.com |
| GOG | gog.com, gogalaxy.com, gog-statics.com |
| Other stores | ea.com, origin.com, ubisoft.com, ubi.com, battle.net, blizzard.com, riotgames.com, leagueoflegends.com, rockstargames.com, itch.io, itch.zone, humblebundle.com, xbox.com, playstation.com |
| Mods | nexusmods.com, moddb.com |
| Chat and communities | discord.com, discord.gg, discordapp.com, discordapp.net, discord.media, reddit.com, redd.it, redditmedia.com, redditstatic.com, telegram.org, t.me, twitch.tv, ttvnw.net |

With routing set to *all web traffic* (the default), **all** web traffic goes through ByeDPI, so
unlisted blocked sites work too. Turn it on if you'd rather leave everything else untouched.

---

## Flags

Default:

```
--tlsrec 1+s -A torst,ssl_err --tlsrec 1:30:1+s -A torst,ssl_err --tlsrec 1+s -d 1+s
```

| Part | Meaning |
|---|---|
| `--tlsrec 1+s` | Split the TLS record at the start of the site name |
| `-A torst,ssl_err` | If the server resets, times out or gives a bad TLS reply, retry with the next group and remember it for that IP |
| `--tlsrec 1:30:1+s` | Split into many small records around the name |
| `--tlsrec 1+s -d 1+s` | Split the record, then send the TCP pieces out of order |

Other things worth trying (**Settings → General → ByeDPI flags**):

```
--tlsrec 1+s
--tlsrec 1+s -m 1
--tlsrec 1+s -d 1:20:1+s
```

The full list is in the bundled binary's help, `~/Applications/Splitwire.app/Contents/Resources/ciadpi --help`,
which is the authority. ByeDPI's README describes some options that the macOS build doesn't have
(`-f`, `-t`, `-T`).

Splitwire always adds `-i 127.0.0.1 -p <port>` itself and refuses `-i`, `-p`, `-D` and `-w`.
ByeDPI's own default is to listen on `0.0.0.0`, which would be an open proxy for everyone on the
network.

---

## What to expect

Measured on one SNI-filtering campus network (macOS 26, Apple Silicon), WARP off, repeated
requests with flag sets interleaved:

| Site | Through Splitwire |
|---|---|
| epicgames.com, gog.com | open nearly every time |
| store.steampowered.com, steamcommunity.com | open about 2 times in 3; varied from minute to minute |
| store.epicgames.com, discord.com | never with ByeDPI alone; **open with WARP** |

All five flag sets tried scored within a couple of points of each other. The firewall's behaviour
drifting over time mattered more than the flags. Your network will differ. The health check tells
you what works on yours.

---

## Limitations

- **macOS ByeDPI has no decoys.** Splitting alone doesn't fool every firewall for every name.
  Linux, Windows ([Sidestep](https://github.com/Cosmic-Infinity/Sidestep), GoodbyeDPI) and Android
  ([ByeDPIAndroid](https://github.com/dovecoteescapee/ByeDPIAndroid)) can do more.
- **IP blocks can't be fixed** by reshaping the hello. Use WARP, or another network.
- **Only apps that follow macOS proxy settings** use it: Safari, Chrome, Brave, Edge, Firefox (with
  its default "use system proxy settings"), and most apps built on Apple's networking. Game
  launchers (Steam, Epic) and their downloads may ignore it. WARP covers everything.
- **A VPN that carries all traffic** (for example a full-tunnel corporate VPN) takes precedence; the
  panel says so.
- Chrome may keep going direct for a few minutes after the proxy was briefly unavailable.
- Tested on macOS 26 on Apple Silicon. The Intel build compiles but hasn't been run on an Intel Mac.

---

## Troubleshooting

**A site still won't load.** Open the panel and check its line. ✗ means splitting didn't fool the
firewall this time: try **Check Now** again in a minute, try other [flags](#flags), or connect
[WARP](#cloudflare-warp). – means an IP block.

**Nothing loads at all.** This shouldn't happen, but to reset everything by hand:

```sh
osascript -e 'tell application id "io.github.arpanz.splitwire" to quit'   # restores settings
scutil --proxy | grep -i autoconfig                                       # should show Enable : 0
networksetup -setautoproxystate "Wi-Fi" off                               # if it doesn't
pkill -9 -x ciadpi
```

**The icon says on, but a browser doesn't use it.** Check `scutil --proxy` shows
`ProxyAutoConfigEnable : 1`. In Firefox, set *Settings → Network Settings → Use system proxy
settings*.

**WARP: "could not connect".** Every candidate endpoint is blocked on this network. See the log
for the list tried. You can try others by hand: `warp-cli tunnel endpoint set IP:PORT`.

**Open at Login asks for approval.** Allow Splitwire in *System Settings → General → Login
Items*. After rebuilding, check the tick again: the new build has a new signature.

**Logs:** panel → *Log*, or `~/Library/Logs/Splitwire.log`.

---

## Privacy and safety

- ciadpi and the PAC server listen on `127.0.0.1` only.
- The only network requests Splitwire makes itself are the HTTPS health checks to your test sites
  (through the bypass every 90 s, and directly on **Check Now**) and `warp-cli` calls when you use
  the WARP items.
- It changes one system setting, the auto-proxy URL of your hardware network services, and puts
  it back.
- It is **not a VPN**. Your network still sees which IP addresses you connect to, and traffic is
  not re-encrypted. Only WARP hides destinations.
- Bypassing a network's filtering may break its rules. Check your campus or employer's
  acceptable-use policy. You are responsible for how you use this.

---

## Uninstall

1. Settings → General → turn off **Open at Login**.
2. Panel → **Quit**. This restores your proxy settings.
3. Remove the app and its preferences:

```sh
rm -rf ~/Applications/Splitwire.app
defaults delete io.github.arpanz.splitwire
rm -f ~/Library/Logs/Splitwire.log
warp-cli tunnel endpoint reset   # only if you used the WARP endpoint search
```

---

## Project layout

```
Sources/
  main.swift      app delegate: status item, panel (popover), Settings window, signals
  Model.swift     settings (UserDefaults) and the observable UI state
  Controller.swift  on/off, restore, health check, WARP jobs; slow work on a serial queue
  Views.swift     SwiftUI panel and Settings panes
  Snapshot.swift  `Splitwire --snapshot <dir>` renders the UI to PNGs, for development
  Proxy.swift     PAC server (Network framework) and networksetup wrapper
  Support.swift   ciadpi process (SIGKILL, orphan cleanup), probes, log, helpers
  Warp.swift      warp-cli wrapper and endpoint search
vendor/byedpi     ByeDPI, as a git submodule (pinned)
build.sh          builds the universal, ad-hoc-signed Splitwire.app
Info.plist        menu-bar-only app (LSUIElement)
windows/          the Windows port, a Cargo workspace
  core/           splitwire-core: proxy settings, ciadpi, PAC server, checks, WARP, controller
  core/src/bin/selftest.rs  splitwire-selftest, the end-to-end check CI runs on Windows
  app/            Splitwire.exe: the Tauri 2 shell (tray icon, panel, Settings window)
  build-ciadpi.sh cross-compiles ciadpi.exe with mingw-w64 into windows/dist/
  README-Windows.txt  the read-me shipped in the zip
.github/workflows/windows.yml  builds ciadpi.exe, tests, self-tests and packages the zip
android/          the Android app (Kotlin, Jetpack Compose), WARP only
  app/src/main/java/io/github/arpanz/splitwire/
    Controller.kt   on/off and WARP jobs, one at a time; the UI state
    warp/           registration, WireGuard tunnel, endpoint search, the reserved-bytes relay
    check/          site checks and host-list parsing
    vpn/ToggleTile.kt  the Quick Settings tile
    ui/             Compose screens, theme, shortcuts
```

No Xcode project: `build.sh` calls `swiftc` and `make` directly.

---

## Credits and license

- [ByeDPI](https://github.com/hufrea/byedpi) by hufrea (MIT) does the actual bypass. It is bundled
  in the app as `ciadpi`, with its licence in `Contents/Resources/LICENSE-ByeDPI.txt`.
- The Android app's tunnel is [wireguard-android](https://git.zx2c4.com/wireguard-android)'s
  `tunnel` library (Apache 2.0), which bundles [wireguard-go](https://git.zx2c4.com/wireguard-go) (MIT).
- Inspired by [Sidestep](https://github.com/Cosmic-Infinity/Sidestep) (Windows, GoodbyeDPI-based),
  whose idea of checking that the bypass actually works carried over here.
- Splitwire is released under the [MIT License](LICENSE).
