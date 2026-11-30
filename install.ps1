# Installs (or updates) Splitwire for Windows. In PowerShell:
#
#   irm https://raw.githubusercontent.com/arpanz/Splitwire/main/install.ps1 | iex
#
# Downloads the latest release to %LOCALAPPDATA%\Programs\Splitwire, adds Splitwire to the
# Start menu and starts it. No admin rights needed. Files downloaded this way aren't marked
# as coming from the internet, so SmartScreen doesn't stop the app.
#
# For testing: $env:SPLITWIRE_ZIP = <path or URL> uses that zip, $env:SPLITWIRE_DIR = <folder>
# installs there, $env:SPLITWIRE_NO_OPEN = 1 neither starts it nor adds the shortcut.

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

    $warp = Join-Path $env:ProgramFiles 'Cloudflare\Cloudflare WARP\warp-cli.exe'
    if (-not (Test-Path $warp)) {
        Write-Host ''
        Write-Host "For WARP, also install Cloudflare's free WARP app: https://one.one.one.one/"
        Write-Host 'Open it once and accept its terms; Splitwire does the rest.'
    }
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
