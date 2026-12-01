Splitwire for Windows
=====================

Splitwire gets sites past firewalls that block by site name (SNI): the kind many campus,
office and some ISP networks use to block game stores, Discord, Reddit and so on.

The panel's main switch is Cloudflare WARP (the free Cloudflare WARP app, installed separately):
it connects WARP, and if WARP's own addresses don't connect within 14 seconds (some networks
block them) it searches for an endpoint that gets through. All traffic then goes through
Cloudflare.

Under it is the bypass: ByeDPI (ciadpi.exe) as a proxy on 127.0.0.1 only, with Windows pointed
at it by a proxy auto-config (PAC) file that fails open. It works with or without WARP.

The test sites (folded away under the two switches) are checked every 90 seconds: through the
bypass when it is on, otherwise through WARP while it is connected in a mode that carries all
traffic (not the DNS-only or proxy modes). They are never checked
directly on the open network: on a filtered network that makes the filter block those servers
for a while.

Splitwire itself runs on your PC: no servers, no accounts, no telemetry.

More: https://github.com/arpanz/Splitwire


Start
-----

1. Extract the whole zip to a folder (for example Documents\Splitwire). Keep ciadpi.exe
   next to Splitwire.exe. Don't run it from inside the zip.
2. Run Splitwire.exe. It lives in the notification area (tray), next to the clock.
3. Turn on WARP, or the bypass, or both. If WARP isn't installed, "Get Cloudflare WARP"
   downloads Cloudflare's installer to your Downloads folder, checks it is signed by Cloudflare
   and starts it. Windows asks for admin permission for it (WARP runs as a service). Then open
   WARP once and accept its terms. If the download is blocked, the button opens
   https://one.one.one.one/ instead; if that doesn't load either, download WARP once on your
   phone's hotspot.

No installer and no admin rights: it changes only your own (per-user) proxy settings. (Only
WARP's own installer asks for admin rights.)
Needs Windows 10 (1803 or later) or 11, x64, with the WebView2 runtime (built into
Windows 11 and current Windows 10).


Windows warnings
----------------

The app is not code-signed.

- SmartScreen ("Windows protected your PC"): click "More info", then "Run anyway".
- Microsoft Defender or another antivirus may flag ciadpi.exe or Splitwire.exe, because
  tools that get around network filters are often flagged. If you trust this build (check
  the SHA256 next to the download), allow it: Windows Security > Virus & threat protection >
  Protection history > the item > Actions > Allow. Then extract the zip again.


Where things are
----------------

Settings         %APPDATA%\Splitwire\settings.json
Saved settings   %APPDATA%\Splitwire\owned.json  (your proxy settings from before Splitwire
                 changed them; only there while Splitwire is on, or after a crash)
Log              %LOCALAPPDATA%\Splitwire\Splitwire.log
Open at Login    HKCU\Software\Microsoft\Windows\CurrentVersion\Run, value "Splitwire"


Turning it off and undoing it
-----------------------------

Turning the bypass off, and quitting, put your proxy settings back (setup script, "Automatically
detect settings" and any manual proxy, on every connection) and stop ciadpi. So does the next
start after a crash. If Splitwire crashes, Windows goes direct by itself: the PAC address stops
answering and ciadpi dies with it.

Turning WARP off disconnects it. WARP never touches the proxy settings, so the two switches can
be turned off in either order. Quitting leaves a WARP connection that is up as it is (WARP is its
own app, with its own tray icon); quitting while Splitwire is still connecting WARP disconnects
it, unless it has just got through.

The endpoint search changes two settings inside the WARP app, which only affect WARP: an
endpoint override and the WireGuard tunnel protocol. They stay, so WARP keeps connecting.

To undo everything by hand:

1. Quit it from the tray icon if you can (that restores your settings). If it won't quit:
   taskkill /im Splitwire.exe /f  and  taskkill /im ciadpi.exe /f
2. Settings > Network & internet > Proxy: turn off "Use setup script" (its address starts
   with http://127.0.0.1:). While on, Splitwire also turns off "Automatically detect
   settings" and any manual proxy: turn those back on if you had them. The old values are
   in owned.json if it is still there.
   Same place in the old dialog: Win+R, inetcpl.cpl, Connections, LAN settings. A VPN or
   dial-up connection has its own Settings button on that tab.
3. Open at Login off:
   reg delete HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v Splitwire /f
4. Remove the folder, %APPDATA%\Splitwire and %LOCALAPPDATA%\Splitwire.
5. Only if you used the WARP endpoint search and want WARP's own defaults back:
   warp-cli tunnel endpoint reset   (and, for the protocol, warp-cli tunnel protocol set MASQUE)


Limits
------

- Apps that ignore the Windows proxy settings don't use it. Some apps use WinHTTP or have
  their own network settings; Microsoft Store apps may not reach a 127.0.0.1 proxy. WARP
  covers everything.
- A VPN that carries all traffic takes precedence.
- IP blocks can't be fixed by reshaping the hello. Use WARP, or another network.
- Not yet tested on a real filtered network on Windows.


Licences
--------

Splitwire: MIT, LICENSE.txt. ByeDPI (ciadpi.exe) by hufrea: MIT, LICENSE-ByeDPI.txt.
Bypassing a network's filtering may break its rules. You are responsible for how you use this.
