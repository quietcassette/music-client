# v0.3.0 Phase 1: fixture-driven memory run. Needs a fixture build (see docs/v0.3.0-bench/README.md): the exe embeds `dist-fixture`
# (synthetic library + generated artwork from a loopback server), built with --features selftest. Real Rust backend and libmpv,
# synthetic data, isolated profile, own WebView2 profile folder. Samples ~1 Hz tagged with the driver's current phase.
param([Parameter(Mandatory)][string]$Exe, [string]$Label = "fx", [int]$NavCycles = 20, [int]$LongMin = 8, [int]$Port = 9340)
$ErrorActionPreference = "Stop"
. "$PSScriptRoot\memlib.ps1"
$root = Resolve-Path "$PSScriptRoot\..\..\.."
$out = Join-Path $root "scratch\mem"; New-Item -ItemType Directory -Force $out | Out-Null
$data = Join-Path $root ".local\fxrun-$Label"; if (Test-Path $data) { Remove-Item $data -Recurse -Force }
New-Item -ItemType Directory -Force "$data\audio-cache" | Out-Null
$tmp = Join-Path $data "t.webm"; & ffmpeg -loglevel error -y -f lavfi -i "sine=f=440:d=7200" -c:a libopus -b:a 64k $tmp
$size = (Get-Item $tmp).Length; Move-Item $tmp (Join-Path $data "audio-cache\a1-AAAAAAAAAAA_251_WebM_Opus.$size.webm")
$bench = Join-Path $root "docs\v0.3.0-bench"; $phaseFile = Join-Path $data "phase.txt"; Set-Content $phaseFile "start"
$art = Start-Process node -ArgumentList @("`"$root\apps\windows\src\fixtures\art-server.mjs`"", "`"$root\.local\fx-art`"") -PassThru -WindowStyle Hidden
$env:MUSIC_DATA_DIR = $data; $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $data "EBWebView"
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$Port"
$env:MUSIC_SELFTEST = "steady"; $env:MUSIC_SELFTEST_VISIBLE_S = "9000"; $env:MUSIC_SELFTEST_TRAY_S = "10"
$proc = Start-Process $Exe -PassThru; Start-Sleep -Milliseconds 500; if ($proc.HasExited) { throw "app exited at launch" }
$drv = Start-Process node -ArgumentList @("`"$bench\driver.mjs`"", "$Port", "`"$phaseFile`"", "$NavCycles", "$LongMin") -PassThru -WindowStyle Hidden -RedirectStandardOutput (Join-Path $out "$Label.driver.log")
$rows = [System.Collections.Generic.List[object]]::new(); $i = 0; $trayAt = $null; $drvGone = $null
try {
  while ($true) {
    $ph = (Get-Content $phaseFile -ErrorAction SilentlyContinue | Select-Object -First 1)
    if ($ph -eq "tray" -and -not $trayAt) { $trayAt = Get-Date }
    if ($trayAt -and ((Get-Date) - $trayAt).TotalSeconds -gt 75) { break }
    if ($drv.HasExited -and $ph -ne "tray") { if (-not $drvGone) { $drvGone = Get-Date } elseif (((Get-Date) - $drvGone).TotalSeconds -gt 5) { Write-Warning "driver exited early in phase $ph"; break } }
    $s = Sample $proc.Id $data (($i % 15) -eq 0); $s | Add-Member phase $ph; $rows.Add($s); $i++; Start-Sleep -Milliseconds 900
  }
} finally {
  foreach ($p in @($proc, $drv, $art)) { if ($p -and -not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue } }
  Remove-Item Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS -ErrorAction SilentlyContinue
}
$rows | Export-Csv (Join-Path $out "$Label.csv") -NoTypeInformation
$sum = foreach ($g in ($rows | Group-Object phase)) {
  $v = @($g.Group | ForEach-Object { $_.pws } | Sort-Object); $c = @($g.Group | ForEach-Object { $_.commit } | Sort-Object); $w = @($g.Group | ForEach-Object { $_.ws } | Sort-Object)
  $gd = @($g.Group | Where-Object { $_.gpu_ded -ne "" -and $_.gpu_ded -ge 0 } | ForEach-Object { $_.gpu_ded })
  $t = @($g.Group | ForEach-Object { $_.t })
  [pscustomobject]@{ phase = $g.Name; n = $g.Count; first = $t[0]; pws_med = [math]::Round($v[[int]($v.Count / 2)] / 1e6, 1); pws_max = [math]::Round($v[-1] / 1e6, 1); commit_med = [math]::Round($c[[int]($c.Count / 2)] / 1e6, 1); ws_med = [math]::Round($w[[int]($w.Count / 2)] / 1e6, 1); gpu_ded_med = if ($gd.Count) { [math]::Round(($gd | Sort-Object)[[int]($gd.Count / 2)] / 1e6, 1) } else { "" }; procs = $g.Group[-1].n }
}
$sum | ConvertTo-Json | Set-Content (Join-Path $out "$Label.json"); $sum | Format-Table -AutoSize | Out-String -Width 200
