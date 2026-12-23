# Shared memory-measurement helpers (dot-sourced by measure-memory.ps1 and measure-fixture.ps1).
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public static class Mem {
  [StructLayout(LayoutKind.Sequential)] public struct EX2 {
    public uint cb, PageFaultCount; public UIntPtr PeakWorkingSetSize, WorkingSetSize, QuotaPeakPagedPoolUsage, QuotaPagedPoolUsage,
      QuotaPeakNonPagedPoolUsage, QuotaNonPagedPoolUsage, PagefileUsage, PeakPagefileUsage, PrivateUsage, PrivateWorkingSetSize;
    public ulong SharedCommitUsage; }
  [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint a, bool i, int pid);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32.dll", EntryPoint="K32GetProcessMemoryInfo")] static extern bool GPMI(IntPtr h, out EX2 c, uint cb);
  public static long[] Get(int pid) {
    IntPtr h = OpenProcess(0x1000, false, pid); if (h == IntPtr.Zero) return null;
    try { EX2 c; if (!GPMI(h, out c, (uint)Marshal.SizeOf(typeof(EX2)))) return null;
      return new long[] { (long)c.PrivateWorkingSetSize, (long)c.PrivateUsage, (long)c.WorkingSetSize, (long)c.PageFaultCount }; }
    finally { CloseHandle(h); } }
}
"@
function Get-Group($rootPid, $dataDir) {
  $all = Get-CimInstance Win32_Process
  $ids = [System.Collections.Generic.HashSet[int]]::new(); [void]$ids.Add($rootPid)
  do { $n = $ids.Count; foreach ($p in $all) { if ($ids.Contains([int]$p.ParentProcessId)) { [void]$ids.Add([int]$p.ProcessId) } } } while ($ids.Count -ne $n)
  foreach ($p in $all) { if ($p.Name -eq "msedgewebview2.exe" -and $p.CommandLine -and $p.CommandLine.Contains($dataDir)) { [void]$ids.Add([int]$p.ProcessId) } }
  $all | Where-Object { $ids.Contains([int]$_.ProcessId) } | ForEach-Object {
    $role = if ($_.ProcessId -eq $rootPid) { "app" } elseif ($_.Name -ne "msedgewebview2.exe") { "other:" + $_.Name }
      elseif ($_.CommandLine -match "--type=renderer") { "wv2-renderer" } elseif ($_.CommandLine -match "--type=gpu-process") { "wv2-gpu" }
      elseif ($_.CommandLine -match "--type=utility") { "wv2-utility" } elseif ($_.CommandLine -match "--type=crashpad") { "wv2-crashpad" }
      elseif ($_.CommandLine -match "--type=") { "wv2-other" } else { "wv2-browser" }
    [pscustomobject]@{ Pid = [int]$_.ProcessId; Role = $role }
  }
}
function Get-Gpu($pids) {
  $r = @{ ded = 0L; shr = 0L }
  try {
    $c = Get-Counter '\GPU Process Memory(*)\Dedicated Usage', '\GPU Process Memory(*)\Shared Usage' -ErrorAction Stop
    foreach ($s in $c.CounterSamples) { if ($s.InstanceName -match '^pid_(\d+)_') { if ($pids -contains [int]$Matches[1]) { if ($s.Path -like '*dedicated usage') { $r.ded += [int64]$s.CookedValue } else { $r.shr += [int64]$s.CookedValue } } } }
  } catch { $r.ded = -1; $r.shr = -1 }
  $r
}
function Sample($rootPid, $dataDir, $withGpu) {
  $g = @(Get-Group $rootPid $dataDir); $pws = 0L; $com = 0L; $ws = 0L; $by = @{}
  foreach ($q in $g) { $m = [Mem]::Get($q.Pid); if ($m) { $pws += $m[0]; $com += $m[1]; $ws += $m[2]; if (-not $by.ContainsKey($q.Role)) { $by[$q.Role] = 0L }; $by[$q.Role] += $m[0] } }
  $gp = if ($withGpu) { Get-Gpu ($g | ForEach-Object { $_.Pid }) } else { @{ ded = ""; shr = "" } }
  [pscustomobject]@{ t = (Get-Date).ToString("HH:mm:ss"); n = $g.Count; pws = $pws; commit = $com; ws = $ws; shared = $ws - $pws; gpu_ded = $gp.ded; gpu_shr = $gp.shr; by = ($by.GetEnumerator() | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join ";" }
}
function Pct($v, $p) { $s = @($v | Sort-Object); if ($s.Count -eq 0) { return 0 }; $s[[math]::Min($s.Count - 1, [math]::Ceiling($p * $s.Count) - 1)] }
function Summ($name, $rows) {
  $o = [ordered]@{ phase = $name; samples = $rows.Count }
  foreach ($k in "pws", "commit", "ws", "shared", "n") { $v = @($rows | ForEach-Object { $_.$k }); $o["$k.median"] = Pct $v 0.5; $o["$k.p95"] = Pct $v 0.95; $o["$k.max"] = ($v | Measure-Object -Maximum).Maximum }
  $gd = @($rows | Where-Object { $_.gpu_ded -ne "" -and $_.gpu_ded -ge 0 } | ForEach-Object { $_.gpu_ded }); if ($gd.Count) { $o["gpu_ded.median"] = Pct $gd 0.5 }
  $gs = @($rows | Where-Object { $_.gpu_shr -ne "" -and $_.gpu_shr -ge 0 } | ForEach-Object { $_.gpu_shr }); if ($gs.Count) { $o["gpu_shr.median"] = Pct $gs 0.5 }
  $o["by_role_last"] = $rows[-1].by
  [pscustomobject]$o
}
