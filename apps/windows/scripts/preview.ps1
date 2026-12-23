# Local release preview. Unpacks the built NSIS installer into scratch\preview\app WITHOUT installing it
# (no installer is run, no Uninstall entry, no change to %LOCALAPPDATA%\Music) and starts it on a separate data folder.
# Your installed Music app and its database are never touched.
#
#   .\apps\windows\scripts\preview.ps1                 # empty profile: sign in yourself, or use -SeedDemoStats
#   .\apps\windows\scripts\preview.ps1 -SeedDemoStats  # fills Stats with 146 demo sessions (fake, preview only)
#   .\apps\windows\scripts\preview.ps1 -CopyLiveDb     # YOU opt in: copies your live app.db (read-only copy) into the preview
#                                                       profile so the preview shows your library; the copy is migrated, the original is not
#   .\apps\windows\scripts\preview.ps1 -Reset          # wipe the preview profile first
#
# Known notes:
#  * The script records the ytmusic-client:// handler before starting and restores it when the preview exits.
#  * Only one Music instance can run at a time (single-instance lock): close the installed Music first.
param(
  [string]$Installer = "$PSScriptRoot\..\..\..\target\release\bundle\nsis\Music_0.2.0_x64-setup.exe",
  [switch]$SeedDemoStats, [switch]$CopyLiveDb, [switch]$Reset, [switch]$NoWait
)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path "$PSScriptRoot\..\..\..").Path
$pv = Join-Path $root "scratch\preview"
$app = Join-Path $pv "app"; $data = Join-Path $pv "data"
$sevenZip = "C:\Program Files\7-Zip\7z.exe"
if (-not (Test-Path $Installer)) { throw "Installer not found: $Installer" }
if (-not (Test-Path $sevenZip)) { throw "7-Zip not found at $sevenZip" }

$running = Get-Process music-windows -ErrorAction SilentlyContinue
if ($running) {
  Write-Host "A Music process is already running:" -ForegroundColor Yellow
  $running | Select-Object Id, Path | Format-Table -AutoSize | Out-String | Write-Host
  throw "Close it first (single-instance lock would hand the preview over to it). This script never stops processes."
}

if ($Reset -and (Test-Path $data)) { Remove-Item -Recurse -Force $data }
if (Test-Path $app) { Remove-Item -Recurse -Force $app }
New-Item -ItemType Directory -Force $app, $data | Out-Null
& $sevenZip x -y "-o$app" $Installer | Out-Null
Remove-Item -Recurse -Force (Join-Path $app '$PLUGINSDIR') -ErrorAction SilentlyContinue
$exe = Join-Path $app "music-windows.exe"
if (-not (Test-Path $exe)) { throw "music-windows.exe missing after extraction" }
"Preview exe : $exe  (version $((Get-Item $exe).VersionInfo.ProductVersion))"
"Preview data: $data"

if ($CopyLiveDb) {
  $live = Join-Path $env:LOCALAPPDATA "app.music.windows\app.db"
  if (-not (Test-Path $live)) { throw "Live database not found at $live" }
  if (Test-Path (Join-Path $data "app.db")) { throw "Preview profile already has a database; use -Reset to replace it" }
  # Copy the database with its WAL/SHM side files (the app is closed, so the set is consistent).
  foreach ($n in "app.db", "app.db-wal", "app.db-shm") {
    $src = Join-Path (Split-Path $live) $n
    if (Test-Path $src) { Copy-Item -LiteralPath $src (Join-Path $data $n) }
  }
  Write-Host "Copied app.db (the copy will be migrated to schema 3 on first launch; the original stays at schema 1/2)."
}
if ($SeedDemoStats) {
  $dev = Join-Path $root "target\debug\music-dev.exe"
  if (-not (Test-Path $dev)) { throw "music-dev.exe not built (cargo build -p dev-cli)" }
  & $dev --data-dir $data seed-stats-demo
}

# Safety net: remember the link handler and put it back when the preview exits. (Since 0.2.0 the app itself no longer
# registers the handler when MUSIC_DATA_DIR is set or in debug builds; this guards older exes and any other change.)
$regKey = "HKCU\Software\Classes\ytmusic-client\shell\open\command"
function Get-Handler { $o = reg query $regKey /ve 2>$null | Select-String "REG_SZ"; if ($o) { ($o.Line -replace '^\s*\(Default\)\s+REG_SZ\s+', '').Trim() } else { $null } }
$before = Get-Handler
Write-Host "ytmusic-client:// handler before: $before"

$env:MUSIC_DATA_DIR = $data
$p = Start-Process $exe -PassThru
"Started preview, pid $($p.Id). Close the window or use the tray Quit when done; this script then checks the handler."
if ($NoWait) { return }
$p.WaitForExit()
$after = Get-Handler
if ($after -ne $before) {
  Write-Host "Handler changed during the preview ($after); restoring." -ForegroundColor Yellow
  if ($before) {
    $tmp = Join-Path $env:TEMP "handler-restore.reg"
    $esc = $before.Replace('\', '\\').Replace('"', '\"')
    "Windows Registry Editor Version 5.00`r`n`r`n[HKEY_CURRENT_USER\Software\Classes\ytmusic-client\shell\open\command]`r`n@=`"$esc`"" | Set-Content -Encoding Unicode $tmp
    reg import $tmp | Out-Null; Remove-Item $tmp
  }
} else { Write-Host "ytmusic-client:// handler unchanged." }
