# Offline Windows verification: transport, gapless, tray destruction, SMTC, media keys, restore, exit.
# Needs a build with `--features selftest` and ffmpeg on PATH. No network, no real account.
# Usage: powershell -File apps/windows/scripts/verify-offline.ps1 [-SkipMediaKey]
# -SkipMediaKey: the physical media key is system-wide and also reaches other apps' media sessions (a
# user's music player may pause); skip it and verify only this app's own SMTC session.
param([switch]$SkipMediaKey)
$ErrorActionPreference = "Stop"
$root = Resolve-Path "$PSScriptRoot\..\..\.."
# MUSIC_EXE overrides the exe (e.g. a release build with --features selftest in another target dir).
$exe = if ($env:MUSIC_EXE) { $env:MUSIC_EXE } else { Join-Path $root "target\debug\music-windows.exe" }
$data = Join-Path $root ".local\selftest-offline"
if (Test-Path $data) { Remove-Item $data -Recurse -Force }
New-Item -ItemType Directory -Force "$data\audio-cache" | Out-Null
foreach ($t in @(@("AAAAAAAAAAA", 440), @("BBBBBBBBBBB", 660))) {
  $tmp = Join-Path $data "$($t[0]).webm"
  & ffmpeg -loglevel error -y -f lavfi -i "sine=f=$($t[1]):d=40" -c:a libopus -b:a 64k $tmp
  $size = (Get-Item $tmp).Length
  Move-Item $tmp (Join-Path $data "audio-cache\a1-$($t[0])_251_WebM_Opus.$size.webm")
}

Add-Type -AssemblyName System.Runtime.WindowsRuntime
Add-Type -Namespace K -Name U -MemberDefinition '[DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, int flags, int extra);'
$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($op, $type) { $t = $asTask.MakeGenericMethod($type).Invoke($null, @($op)); $t.Wait(-1) | Out-Null; $t.Result }
[void][Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType = WindowsRuntime]
function Smtc-Report($label) {
  $mgr = Await ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]::RequestAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager])
  $cur = $mgr.GetCurrentSession()
  foreach ($s in $mgr.GetSessions()) {
    $pb = $s.GetPlaybackInfo()
    $p = Await ($s.TryGetMediaPropertiesAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties])
    $tl = $s.GetTimelineProperties()
    $isCur = ($cur -ne $null -and $cur.SourceAppUserModelId -eq $s.SourceAppUserModelId)
    "SMTC[$label] app=$($s.SourceAppUserModelId) current=$isCur status=$($pb.PlaybackStatus) title='$($p.Title)' artist='$($p.Artist)' album='$($p.AlbumTitle)' pos=$($tl.Position.TotalSeconds)s end=$($tl.EndTime.TotalSeconds)s next=$($pb.Controls.IsNextEnabled) prev=$($pb.Controls.IsPreviousEnabled)"
  }
}
function Tree($rootPid) {
  $all = Get-CimInstance Win32_Process
  $ids = [System.Collections.Generic.HashSet[int]]::new(); [void]$ids.Add($rootPid)
  do { $n = $ids.Count; foreach ($p in $all) { if ($ids.Contains([int]$p.ParentProcessId)) { [void]$ids.Add([int]$p.ProcessId) } } } while ($ids.Count -ne $n)
  $all | Where-Object { $ids.Contains([int]$_.ProcessId) }
}
function Sample($label, $rootPid) {
  $procs = Tree $rootPid
  $ws = 0; $priv = 0; $cpu = 0
  foreach ($p in $procs) { $g = Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue; if ($g) { $ws += $g.WorkingSet64; $priv += $g.PrivateMemorySize64; $cpu += $g.TotalProcessorTime.TotalSeconds } }
  $wv = ($procs | Where-Object { $_.Name -eq "msedgewebview2.exe" }).Count
  "MEM[$label] procs=$($procs.Count) webview2=$wv workingset=$([math]::Round($ws/1MB,1))MB private=$([math]::Round($priv/1MB,1))MB cpu_s=$([math]::Round($cpu,2))"
}

$env:MUSIC_SELFTEST = "offline"; $env:MUSIC_DATA_DIR = $data
$env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $env:MUSIC_DATA_DIR "EBWebView" # apart from a running installed app
$proc = Start-Process $exe -PassThru
$log = Join-Path $data "selftest.log"
$seen = 0; $done = $false; $deadline = (Get-Date).AddSeconds(200)
$cpuMark = $null
while (-not $done -and (Get-Date) -lt $deadline) {
  Start-Sleep -Milliseconds 400
  if (-not (Test-Path $log)) { continue }
  $lines = Get-Content $log
  for (; $seen -lt $lines.Count; $seen++) {
    $l = $lines[$seen]; $l
    if ($l -match "MARK window_visible_playing") { Sample "visible" $proc.Id; Smtc-Report "visible" }
    elseif ($l -match "MARK WEBVIEW_DESTROYED") { Sample "tray" $proc.Id; Smtc-Report "tray"; $cpuMark = @{ t = Get-Date; c = (Get-Process -Id $proc.Id).TotalProcessorTime.TotalSeconds } }
    elseif ($l -match "MARK tray_playing_steady") {
      $dt = ((Get-Date) - $cpuMark.t).TotalSeconds; $dc = (Get-Process -Id $proc.Id).TotalProcessorTime.TotalSeconds - $cpuMark.c
      "CPU[tray] avg=$([math]::Round(100*$dc/$dt/[Environment]::ProcessorCount,2))% of total CPU over $([math]::Round($dt,1))s (process tree minus webview, main exe only)"
    }
    elseif ($l -match "READY_FOR_KEYS(2)?") {
      Smtc-Report "before-key"
      if ($SkipMediaKey) { "SKIP: system media key not sent (-SkipMediaKey)" } else { [K.U]::keybd_event(0xB3, 0, 0, 0); [K.U]::keybd_event(0xB3, 0, 2, 0) }   # VK_MEDIA_PLAY_PAUSE down+up
      Start-Sleep -Milliseconds 1500
      Smtc-Report "after-key"
    }
    elseif ($l -match "MARK window_restored") { Sample "restored" $proc.Id }
    elseif ($l -match "DONE") { $done = $true }
  }
}
Start-Sleep -Seconds 2
"EXIT: process_exited=$($proc.HasExited) code=$(if ($proc.HasExited) { $proc.ExitCode })"
$left = Get-Process -Name "music-windows" -ErrorAction SilentlyContinue | Where-Object Path -eq (Resolve-Path $exe).Path
"EXIT: leftover music-windows processes=$(@($left).Count)"
$wvleft = Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -match "music-windows" }
"EXIT: leftover webview2 for this app=$(@($wvleft).Count)"
"EXIT: partial files left=$(@(Get-ChildItem "$data\audio-cache" -Filter *.partial.* -ErrorAction SilentlyContinue).Count)"
if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force }
