Splitwire for Windows
=====================

Splitwire gets sites past firewalls that block by site name (SNI): the kind many campus,
office and some ISP networks use to block game stores, Discord, Reddit and so on.

It runs ByeDPI (ciadpi.exe) as a proxy on 127.0.0.1 only, points Windows at it with a proxy
auto-config (PAC) file that fails open, checks every 90 seconds whether the bypass works, and
can get the Cloudflare WARP client connected on networks that block WARP's usual addresses.
Everything runs on your PC: no servers, no accounts, no telemetry. It is not a VPN.

More: https://github.com/arpanz/Splitwire


Start
-----

1. Extract the whole zip to a folder (for example Documents\Splitwire). Keep ciadpi.exe
   next to Splitwire.exe. Don't run it from inside the zip.
2. Run Splitwire.exe. It lives in the notification area (tray), next to the clock.
3. Turn it on.

No installer and no admin rights: it changes only your own (per-user) proxy settings.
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

Turn Off and Quit put your proxy settings back. So does the next start after a crash.
If Splitwire crashes, Windows goes direct by itself: the PAC address stops answering.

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
5. Only if you used the WARP endpoint search:  warp-cli tunnel endpoint reset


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
