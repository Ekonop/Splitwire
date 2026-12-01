# Installs (or updates) Splitwire for Windows. In PowerShell:
#
#   irm https://raw.githubusercontent.com/arpanz/Splitwire/main/install.ps1 | iex
#
# Downloads the latest release to %LOCALAPPDATA%\Programs\Splitwire, adds Splitwire to the
# Start menu and starts it. No admin rights needed. Files downloaded this way aren't marked
# as coming from the internet, so SmartScreen doesn't stop the app.
#
# If Cloudflare WARP isn't installed, offers to download its installer (an .msi signed by
# Cloudflare) and start it. That installer asks Windows for admin permission; Splitwire itself
# never does. WARP's terms are accepted by the user in WARP's own app.
#
# For testing: $env:SPLITWIRE_ZIP = <path or URL> uses that zip, $env:SPLITWIRE_DIR = <folder>
# installs there, $env:SPLITWIRE_NO_OPEN = 1 neither starts it nor adds the shortcut (nor
# offers WARP), $env:SPLITWIRE_NO_WARP = 1 doesn't offer WARP. Nor does a run without a
# console to answer in, or in CI.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'  # Invoke-WebRequest is far slower with the progress bar

$zip = if ($env:SPLITWIRE_ZIP) { $env:SPLITWIRE_ZIP } else { 'https://github.com/arpanz/Splitwire/releases/latest/download/Splitwire-windows-x64.zip' }
$dir = if ($env:SPLITWIRE_DIR) { $env:SPLITWIRE_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\Splitwire' }
$exe = Join-Path $dir 'Splitwire.exe'

function Say($text) { Write-Host $text -ForegroundColor Cyan }

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("splitwire-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    Say 'Downloading Splitwire...'
    $file = Join-Path $tmp 'Splitwire.zip'
    if (Test-Path -LiteralPath $zip) { Copy-Item -LiteralPath $zip $file } else { Invoke-WebRequest -UseBasicParsing -Uri $zip -OutFile $file }
    Expand-Archive -LiteralPath $file -DestinationPath (Join-Path $tmp 'x')
    if (-not (Test-Path (Join-Path $tmp 'x\Splitwire.exe'))) { throw "The download doesn't contain Splitwire.exe." }

    # Quit the copy being replaced; quitting restores the proxy settings it changed.
    $running = Get-Process -Name Splitwire -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }
    if ($running) {
        Say 'Quitting the running Splitwire...'
        Start-Process -FilePath $exe -ArgumentList '--quit' -Wait
        $running | Wait-Process -Timeout 15 -ErrorAction SilentlyContinue
        $running | Where-Object { -not $_.HasExited } | Stop-Process -Force
        Start-Sleep -Milliseconds 500
    }

    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Copy-Item -Path (Join-Path $tmp 'x\*') -Destination $dir -Recurse -Force
    Get-ChildItem -LiteralPath $dir -Recurse -File | Unblock-File
    Say "Installed to $dir"

    if (-not $env:SPLITWIRE_NO_OPEN) {
        $programs = [Environment]::GetFolderPath('Programs')
        $shell = New-Object -ComObject WScript.Shell
        $link = $shell.CreateShortcut((Join-Path $programs 'Splitwire.lnk'))
        $link.TargetPath = $exe
        $link.WorkingDirectory = $dir
        $link.Description = 'Splitwire: Cloudflare WARP and a local bypass'
        $link.Save()
        Start-Process -FilePath $exe
        Say 'Splitwire is running: click the shield in the taskbar tray (under ^ if hidden).'
    }
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

# Cloudflare WARP. Nothing here fails the install: the bypass works without WARP.
$programFiles = if ($env:ProgramW6432) { $env:ProgramW6432 } else { $env:ProgramFiles }  # 64-bit, even from 32-bit PowerShell
$warp = Join-Path $programFiles 'Cloudflare\Cloudflare WARP\warp-cli.exe'
if (-not (Test-Path $warp)) {
    Write-Host ''
    $ask = -not ($env:SPLITWIRE_NO_WARP -or $env:SPLITWIRE_NO_OPEN -or $env:CI) -and
        [Environment]::UserInteractive -and -not [Console]::IsInputRedirected
    $answer = 'n'
    if ($ask) {
        Write-Host "Splitwire's main switch uses Cloudflare's free WARP app, which isn't installed."
        # Some hosts look interactive but can't read input: then treat it as a no.
        $answer = try { Read-Host 'Download and start its installer now? (about 70 MB; skip if you only want the bypass) [Y/n]' } catch { 'n' }
    }
    if ($answer -match '^\s*n') {
        Write-Host "For WARP, also install Cloudflare's free WARP app: https://one.one.one.one/"
        Write-Host 'Its installer asks for admin permission. Then open WARP once and accept its terms; Splitwire does the rest.'
    }
    else {
        try {
            $downloads = try { (New-Object -ComObject Shell.Application).NameSpace('shell:Downloads').Self.Path } catch { $null }
            if (-not $downloads) { $downloads = Join-Path $env:USERPROFILE 'Downloads' }
            New-Item -ItemType Directory -Force -Path $downloads | Out-Null
            $msi = Join-Path $downloads 'Cloudflare_WARP.msi'
            Say 'Downloading Cloudflare WARP...'
            Invoke-WebRequest -UseBasicParsing -Uri 'https://downloads.cloudflareclient.com/v1/download/windows/ga' -OutFile $msi
            # A network's block page or captive portal also downloads fine: only start what Cloudflare
            # signed. (Checked under its .msi name: Windows picks the signature format partly by extension.)
            $sig = Get-AuthenticodeSignature -LiteralPath $msi
            if ($sig.Status -ne 'Valid' -or -not $sig.SignerCertificate -or $sig.SignerCertificate.GetNameInfo('SimpleName', $false) -ne 'Cloudflare, Inc.') {
                Remove-Item -LiteralPath $msi -Force -ErrorAction SilentlyContinue
                throw "what came back isn't Cloudflare's signed installer; the network may have replaced it"
            }
            Start-Process -FilePath 'msiexec.exe' -ArgumentList '/i', "`"$msi`""
            Say "Cloudflare's installer is starting: finish it (Windows asks for permission), then accept WARP's terms in its app."
        }
        catch {
            Write-Host "Couldn't download WARP ($($_.Exception.Message))." -ForegroundColor Yellow
            Write-Host "Get it from https://one.one.one.one/ instead. If Cloudflare's sites don't load on this network,"
            Write-Host 'download it once on your phone''s hotspot.'
        }
    }
}
