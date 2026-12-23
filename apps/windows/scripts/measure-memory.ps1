# v0.3.0 Phase 0 memory measurement (read-only, isolated profile). Raw unit: bytes.
# Metrics per sample, summed over every attributable process:
#   pws    = private working set (resident private pages)  <- primary metric (PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize)
#   commit = private commit / Private Bytes (what old scripts called "private": Process.PrivateMemorySize64)
#   ws     = working set (includes shared pages counted once per process: overstates the group)
#   shared = ws - pws (shared/mapped pages: DLLs, file maps; overlaps between processes, never added into a RAM total)
# Attribution: the app PID plus its whole descendant tree PLUS any msedgewebview2 whose command line names this run's
# private --user-data-dir (WebView2 helpers can be re-parented). Other apps' WebView2 are never touched or counted.
# Modes: idle   -> launch a normal (non-selftest) release exe on a fresh data dir, settle, sample, no playback.
#        steady -> launch a selftest release exe (MUSIC_SELFTEST=steady: fixture audio, visible then tray), sample both phases.
param(
  [Parameter(Mandatory)][string]$Exe,
  [ValidateSet("idle", "steady")][string]$Mode = "idle",
  [string]$Label = "run",
  [int]$SettleS = 60, [int]$SampleS = 120, [int]$TraySettleS = 20, [int]$TraySampleS = 40,
  [int]$GpuEvery = 10,
  [string]$OutDir = ""
)
$ErrorActionPreference = "Stop"
$root = Resolve-Path "$PSScriptRoot\..\..\.."
if (-not $OutDir) { $OutDir = Join-Path $root "scratch\mem" }
New-Item -ItemType Directory -Force $OutDir | Out-Null
. "$PSScriptRoot\memlib.ps1"
$data = Join-Path $root ".local\mem-$Label"
if (Test-Path $data) { Remove-Item $data -Recurse -Force }
New-Item -ItemType Directory -Force "$data\audio-cache" | Out-Null
$env:MUSIC_DATA_DIR = $data; $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $data "EBWebView"
$sel = $Mode -eq "steady"
if ($sel) {
  $tmp = Join-Path $data "t.webm"
  & ffmpeg -loglevel error -y -f lavfi -i "sine=f=440:d=900" -c:a libopus -b:a 64k $tmp
  $size = (Get-Item $tmp).Length; Move-Item $tmp (Join-Path $data "audio-cache\a1-AAAAAAAAAAA_251_WebM_Opus.$size.webm")
  $env:MUSIC_SELFTEST = "steady"; $env:MUSIC_SELFTEST_VISIBLE_S = "$($SettleS + $SampleS + 5)"; $env:MUSIC_SELFTEST_TRAY_S = "$($TraySettleS + $TraySampleS + 5)"
} else { Remove-Item Env:MUSIC_SELFTEST -ErrorAction SilentlyContinue }
$proc = Start-Process $Exe -PassThru; Start-Sleep -Milliseconds 500; if ($proc.HasExited) { throw "app exited at launch: $($proc.ExitCode)" }
$res = @{}; $csv = Join-Path $OutDir "$Label.csv"; $all = [System.Collections.Generic.List[object]]::new()
function Run-Phase($name, $settle, $len) {
  Start-Sleep -Seconds $settle
  $rows = [System.Collections.Generic.List[object]]::new(); $end = (Get-Date).AddSeconds($len); $i = 0
  while ((Get-Date) -lt $end) { $s = Sample $proc.Id $data (($i % $GpuEvery) -eq 0); $s | Add-Member phase $name; $rows.Add($s); $all.Add($s); $i++; Start-Sleep -Milliseconds 700 }
  Summ $name $rows
}
try {
  if ($sel) {
    $log = Join-Path $data "selftest.log"; $dl = (Get-Date).AddSeconds(90)
    while (-not ((Test-Path $log) -and (Select-String -Path $log -Pattern "MARK visible_start" -Quiet)) -and (Get-Date) -lt $dl) { Start-Sleep -Milliseconds 300 }
    $summ = @(Run-Phase "visible-playing" $SettleS $SampleS)
    $dl = (Get-Date).AddSeconds(60)
    while (-not (Select-String -Path $log -Pattern "MARK tray_start" -Quiet) -and (Get-Date) -lt $dl) { Start-Sleep -Milliseconds 300 }
    $summ += Run-Phase "tray-playing" $TraySettleS $TraySampleS
  } else {
    $summ = @(Run-Phase "visible-idle" $SettleS $SampleS)
  }
} finally { if ($proc -and -not $proc.HasExited) { Stop-Process -Id $proc.Id -Force } ; Start-Sleep 2 }
$all | Export-Csv $csv -NoTypeInformation
$summ | ConvertTo-Json -Depth 3 | Set-Content (Join-Path $OutDir "$Label.json")
foreach ($s in $summ) { "{0}: n={1} pws median={2:N1} MB p95={3:N1} max={4:N1} | commit median={5:N1} MB | ws median={6:N1} MB | procs={7} | gpu_ded={8} gpu_shr={9}`n  roles(last)={10}" -f $s.phase, $s.samples, ($s."pws.median"/1e6), ($s."pws.p95"/1e6), ($s."pws.max"/1e6), ($s."commit.median"/1e6), ($s."ws.median"/1e6), $s."n.median", $s."gpu_ded.median", $s."gpu_shr.median", $s.by_role_last }
