# Release measurements that need no playback: cold start to first visible window, idle tree memory.
# Usage: powershell -File apps/windows/scripts/measure-release.ps1 -Exe <path\music-windows.exe> [-Runs 5]
param([Parameter(Mandatory)][string]$Exe, [int]$Runs = 5)
$ErrorActionPreference = "Stop"
Add-Type -Namespace K -Name W -MemberDefinition '[DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr h);'
function Tree($rootPid) {
  $all = Get-CimInstance Win32_Process
  $ids = [System.Collections.Generic.HashSet[int]]::new(); [void]$ids.Add($rootPid)
  do { $n = $ids.Count; foreach ($p in $all) { if ($ids.Contains([int]$p.ParentProcessId)) { [void]$ids.Add([int]$p.ProcessId) } } } while ($ids.Count -ne $n)
  $all | Where-Object { $ids.Contains([int]$_.ProcessId) }
}
for ($i = 1; $i -le $Runs; $i++) {
  $data = Join-Path $env:TEMP "music-measure-$i"
  if (Test-Path $data) { Remove-Item $data -Recurse -Force }
  New-Item -ItemType Directory $data | Out-Null
  $env:MUSIC_DATA_DIR = $data
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $p = Start-Process $Exe -PassThru
  $ms = $null
  while ($sw.ElapsedMilliseconds -lt 15000) {
    $p.Refresh()
    if ($p.MainWindowHandle -ne 0 -and [K.W]::IsWindowVisible($p.MainWindowHandle)) { $ms = $sw.ElapsedMilliseconds; break }
    Start-Sleep -Milliseconds 10
  }
  Start-Sleep -Seconds 5
  $procs = Tree $p.Id; $ws = 0; $priv = 0
  foreach ($q in $procs) { $g = Get-Process -Id $q.ProcessId -ErrorAction SilentlyContinue; if ($g) { $ws += $g.WorkingSet64; $priv += $g.PrivateMemorySize64 } }
  "run $i cold_start_to_visible_window_ms=$ms idle_visible procs=$(@($procs).Count) workingset=$([math]::Round($ws/1MB,1))MB private=$([math]::Round($priv/1MB,1))MB"
  Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
  Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -match [regex]::Escape($data) } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
  Start-Sleep -Seconds 1
}
