# Steady-state release measurements (selftest scenario `steady`): visible playback, then tray playback.
# Needs a release build with `--features selftest` (set MUSIC_EXE) and ffmpeg on PATH. No network.
# CPU = tree CPU-seconds delta / wall seconds, reported as % of ONE core and as % of ALL logical cores.
param([int]$VisibleS = 60, [int]$TrayS = 60)
$ErrorActionPreference = "Stop"
$root = Resolve-Path "$PSScriptRoot\..\..\.."
$exe = if ($env:MUSIC_EXE) { $env:MUSIC_EXE } else { Join-Path $root "target\release\music-windows.exe" }
$data = Join-Path $root ".local\selftest-steady"
if (Test-Path $data) { Remove-Item $data -Recurse -Force }
New-Item -ItemType Directory -Force "$data\audio-cache" | Out-Null
$tmp = Join-Path $data "t.webm"
& ffmpeg -loglevel error -y -f lavfi -i "sine=f=440:d=300" -c:a libopus -b:a 64k $tmp
$size = (Get-Item $tmp).Length
Move-Item $tmp (Join-Path $data "audio-cache\a1-AAAAAAAAAAA_251_WebM_Opus.$size.webm")
function Tree($rootPid) {
  $all = Get-CimInstance Win32_Process
  $ids = [System.Collections.Generic.HashSet[int]]::new(); [void]$ids.Add($rootPid)
  do { $n = $ids.Count; foreach ($p in $all) { if ($ids.Contains([int]$p.ParentProcessId)) { [void]$ids.Add([int]$p.ProcessId) } } } while ($ids.Count -ne $n)
  $all | Where-Object { $ids.Contains([int]$_.ProcessId) }
}
function Snap($rootPid) {
  $procs = Tree $rootPid; $ws = 0; $priv = 0; $cpu = 0
  foreach ($q in $procs) { $g = Get-Process -Id $q.ProcessId -ErrorAction SilentlyContinue; if ($g) { $ws += $g.WorkingSet64; $priv += $g.PrivateMemorySize64; $cpu += $g.TotalProcessorTime.TotalSeconds } }
  @{ t = Get-Date; cpu = $cpu; ws = $ws; priv = $priv; n = @($procs).Count; wv = @($procs | Where-Object { $_.Name -eq "msedgewebview2.exe" }).Count }
}
function Report($label, $a, $b, $snapMem) {
  $dt = ($b.t - $a.t).TotalSeconds; $dc = $b.cpu - $a.cpu; $cores = [Environment]::ProcessorCount
  "STEADY[$label] interval=$([math]::Round($dt,1))s cpu=$([math]::Round(100*$dc/$dt,2))% of one core = $([math]::Round(100*$dc/$dt/$cores,2))% of all $cores logical cores; procs=$($snapMem.n) webview2=$($snapMem.wv) workingset=$([math]::Round($snapMem.ws/1MB,1))MB private=$([math]::Round($snapMem.priv/1MB,1))MB"
}
$env:MUSIC_SELFTEST = "steady"; $env:MUSIC_DATA_DIR = $data
$env:MUSIC_SELFTEST_VISIBLE_S = "$VisibleS"; $env:MUSIC_SELFTEST_TRAY_S = "$TrayS"
$start = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
$proc = Start-Process $exe -PassThru
$log = Join-Path $data "selftest.log"; $seen = 0; $done = $false; $mark = @{}
$deadline = (Get-Date).AddSeconds($VisibleS + $TrayS + 90)
while (-not $done -and (Get-Date) -lt $deadline) {
  Start-Sleep -Milliseconds 300
  if (-not (Test-Path $log)) { continue }
  $lines = @(Get-Content $log)
  for (; $seen -lt $lines.Count; $seen++) {
    $l = $lines[$seen]; $l
    if ($l -match "first_page_loaded_unix_ms=Some\((\d+)\)") { "COLD[start to first page loaded] = $([int64]$Matches[1] - $start) ms (process launch call to WebView page load finished)" }
    if ($l -match "MARK visible_start") { $mark.vs = Snap $proc.Id }
    elseif ($l -match "MARK visible_end") { $ve = Snap $proc.Id; Report "visible" $mark.vs $ve $ve }
    elseif ($l -match "MARK tray_start") { $mark.ts = Snap $proc.Id }
    elseif ($l -match "MARK tray_end") { $te = Snap $proc.Id; Report "tray" $mark.ts $te $te }
    elseif ($l -match "DONE") { $done = $true }
  }
}
Start-Sleep -Seconds 2
"EXIT: process_exited=$($proc.HasExited) code=$(if ($proc.HasExited) { $proc.ExitCode })"
if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force }
