# v0.3.0 Phase 1 attribution: apply one CSS ablation at a time to the live fixture app (steady playback on Home) and record the
# renderer, GPU and group private working set after a settle. Diagnostic only; the ablated UI is never shipped.
param([Parameter(Mandatory)][string]$Exe, [string]$Label = "ablate", [int]$Port = 9341, [int]$SettleS = 20)
$ErrorActionPreference = "Stop"; . "$PSScriptRoot\memlib.ps1"
$root = Resolve-Path "$PSScriptRoot\..\..\.."; $bench = Join-Path $root "docs\v0.3.0-bench"
$data = Join-Path $root ".local\ablate-$Label"; if (Test-Path $data) { Remove-Item $data -Recurse -Force }; New-Item -ItemType Directory "$data\audio-cache" | Out-Null
$t = Join-Path $data "t.webm"; & ffmpeg -loglevel error -y -f lavfi -i "sine=f=440:d=3000" -c:a libopus -b:a 64k $t; $sz = (Get-Item $t).Length; Move-Item $t "$data\audio-cache\a1-AAAAAAAAAAA_251_WebM_Opus.$sz.webm"
$art = Start-Process node -ArgumentList @("`"$root\apps\windows\src\fixtures\art-server.mjs`"", "`"$root\.local\fx-art`"") -PassThru -WindowStyle Hidden
$env:MUSIC_DATA_DIR = $data; $env:WEBVIEW2_USER_DATA_FOLDER = "$data\EBWebView"; $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$Port"
$env:MUSIC_SELFTEST = "steady"; $env:MUSIC_SELFTEST_VISIBLE_S = "3000"; $env:MUSIC_SELFTEST_TRAY_S = "5"
$proc = Start-Process $Exe -PassThru
$cases = [ordered]@{
  "control" = "-"
  "no-seek-wave" = ".wave{display:none !important}"
  "no-ambient" = ".amb{display:none !important}"
  "no-animations" = "*,*::before,*::after{animation:none !important;transition:none !important}"
  "no-backdrop-filter" = "*{backdrop-filter:none !important;-webkit-backdrop-filter:none !important}"
  "no-filter" = "*{filter:none !important}"
  "no-box-shadow" = "*{box-shadow:none !important;text-shadow:none !important}"
  "no-will-change" = "*{will-change:auto !important}"
  "no-images" = "img{display:none !important}"
  "no-fonts-hint" = "*{font-synthesis:none !important}"
  "control-again" = "-"
}
try {
  Start-Sleep 45
  function Snap($g, $o) { $d = @(Get-Group $proc.Id $data); $by = @{}; $tot = 0L; foreach ($q in $d) { $m = [Mem]::Get($q.Pid); if ($m) { $tot += $m[0]; $by[$q.Role] = [int64]($by[$q.Role]) + $m[0] } }; "{0,-20} total={1,6:N1} renderer={2,5:N1} gpu={3,5:N1} app={4,5:N1} browser={5,5:N1} MB" -f $g, ($tot / 1e6), ($by["wv2-renderer"] / 1e6), ($by["wv2-gpu"] / 1e6), ($by["app"] / 1e6), ($by["wv2-browser"] / 1e6) }
  $audit = Get-Content "$bench\audit.js" -Raw
  foreach ($v in @("go('home')", "library('all')", "library('albums')", "go('playlist','fx-pl-1')", "go('artist','fx-ar-7')", "go('search')")) {
    & node "$bench\inject.mjs" $Port "-" "window.__fx.$v" | Out-Null; Start-Sleep 5; "audit $v " + (& node "$bench\inject.mjs" $Port "-" $audit)
  }
  & node "$bench\inject.mjs" $Port "-" "window.__fx.go('home')" | Out-Null; Start-Sleep 10
  foreach ($k in $cases.Keys) {
    & node "$bench\inject.mjs" $Port $cases[$k] | Out-Null; Start-Sleep $SettleS
    $best = $null; $vals = 1..5 | ForEach-Object { $d = @(Get-Group $proc.Id $data); $s = 0L; foreach ($q in $d) { $m = [Mem]::Get($q.Pid); if ($m) { $s += $m[0] } }; Start-Sleep 1; $s }
    Snap $k $null
  }
} finally { foreach ($p in @($proc, $art)) { if ($p -and -not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue } }; Remove-Item Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS -ErrorAction SilentlyContinue }
