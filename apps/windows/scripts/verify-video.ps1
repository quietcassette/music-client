# Run the --features selftest build only. No installed data, other media sessions or credentials.
param([string]$Exe = "$PSScriptRoot\..\..\..\target\debug\music-windows.exe",
      [ValidateRange(1, 150)][int]$Soak = 120, [switch]$Quick, [switch]$Software, [switch]$Fixture,
      [string]$Track = 'dQw4w9WgXcQ', [string]$Second = '9bZkp7q19f0')
$ErrorActionPreference = 'Stop'
if (($Quick -and $Software) -or ($Fixture -and ($Quick -or $Software))) { throw 'Choose one test mode.' }
if (Get-Process music-windows -ErrorAction SilentlyContinue | Where-Object Path -eq (Resolve-Path $Exe).Path) { throw 'Music is already running. No test started.' }
. "$PSScriptRoot\memlib.ps1"
$root = (Resolve-Path "$PSScriptRoot\..\..\..").Path
$data = Join-Path $root ('.local\phase3-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory "$data\shots" -Force | Out-Null
"Test directory $data"
$binary = (Resolve-Path $Exe).Path
if (![Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($binary)).Contains('MUSIC_TEST_STRESS')) { throw 'Build music-windows with --features selftest first.' }
$start = [Diagnostics.ProcessStartInfo]::new($binary)
$start.UseShellExecute = $false
$start.CreateNoWindow = $true
foreach ($k in @($start.EnvironmentVariables.Keys)) {
    if ($k -like 'MUSIC_*' -or $k -like 'WEBVIEW2_*') { $start.EnvironmentVariables.Remove($k) }
}
$envs = $start.EnvironmentVariables
$envs['MUSIC_DATA_DIR'] = $data
$envs['WEBVIEW2_USER_DATA_FOLDER'] = "$data\EBWebView"
# Stay off the main monitor when there is another one.
Add-Type -AssemblyName System.Windows.Forms
$other = [Windows.Forms.Screen]::AllScreens | Where-Object { !$_.Primary -and $_.WorkingArea.Width -ge 1100 } | Select-Object -First 1
if ($other) { $envs['MUSIC_TEST_WINDOW'] = "$($other.WorkingArea.X + 100),$($other.WorkingArea.Y + 100)" }
$envs['MUSIC_SELFTEST'] = 'videoreal'
$envs['MUSIC_SELFTEST_TRACK'] = $Track
$envs['MUSIC_SELFTEST_ID2'] = $Second
$envs['MUSIC_SELFTEST_SOAK_S'] = "$Soak"
$envs['MUSIC_SELFTEST_HOLD_Q'] = '8'
$envs['MUSIC_SELFTEST_SHOTDIR'] = "$data\shots"
if ($Fixture) {
    # Use silence even before the controller receives the volume command.
    New-Item -ItemType Directory -Path "$data\audio-cache" | Out-Null
    & ffmpeg -nostdin -loglevel error -f lavfi -i 'anullsrc=r=48000:cl=stereo' -t 300 -c:a libopus "$data\silent.webm"
    if ($LASTEXITCODE) { throw 'Failed to generate local audio' }
    $size = (Get-Item -LiteralPath "$data\silent.webm").Length
    Move-Item -LiteralPath "$data\silent.webm" -Destination "$data\audio-cache\a1-AAAAAAAAAAA_251_WebM_Opus.$size.webm"
    foreach ($res in '854x480','1280x720') {
        & ffmpeg -nostdin -loglevel error -f lavfi -i "testsrc2=size=${res}:rate=24" -t 40 -c:v libx264 -preset ultrafast -threads 3 -g 24 "$data\$res.mp4"
        if ($LASTEXITCODE) { throw 'Failed to generate test pattern' }
    }
    $envs['MUSIC_SELFTEST'] = 'video'
    $envs['MUSIC_SELFTEST_HOLD_S'] = '2'
    $envs['MUSIC_SELFTEST_VIDEO_A'] = "$data\854x480.mp4"
    $envs['MUSIC_SELFTEST_VIDEO_B'] = "$data\1280x720.mp4"
}
if ($Quick) { $envs['MUSIC_TEST_QUICK'] = '1' }
if ($Software) {
    $envs['MUSIC_MPV_VIDEO_OPTS'] = 'hwdec=no'
    $envs['MUSIC_TEST_STRESS'] = '1'
}
$proc = [Diagnostics.Process]::Start($start)
$log = "$data\selftest.log"
$phase = 'start'
$until = (Get-Date).AddSeconds(300 + $Soak)
$rows = @()
while (!$proc.HasExited -and (Get-Date) -lt $until) {
    if (Test-Path $log) {
        $last = Select-String -Path $log -Pattern 'MARK (\w+)' | Select-Object -Last 1
        if ($last) { $phase = $last.Matches[0].Groups[1].Value }
    }
    if (!$Quick) {
        $row = Sample $proc.Id $data ($rows.Count % 4 -eq 0)
        $row | Add-Member phase $phase
        $rows += $row
    }
    Start-Sleep -Milliseconds 800
}
if (!$proc.HasExited) { throw "Timed out waiting for isolated test PID $($proc.Id)" }
if ($rows.Count) { $rows | Export-Csv "$data\memory.csv" -NoTypeInformation }
Get-Content $log | Select-String 'A later:|B later:|open |auto:|pause:|seek |quality |soak |track change|closed:|CHECK |DONE|playing='
if ($Fixture) {
    foreach ($pattern in 'playing=true .*cache=hit','audio-only video state: .*configured=false',
        'A: .*configured=true .*854x480 .*status=Playing','A later: .*854x480 .*avsync=-?0\.0\d\d',
        'B: .*configured=true .*1280x720 .*status=Playing','B later: .*1280x720 .*avsync=-?0\.0\d\d',
        'closed: .*configured=false .*surface_open=false .*status=Playing') {
        if (!(Select-String -Path $log -Pattern $pattern)) { throw "Missing fixture check $pattern" }
    }
    $required = 'MARK end'
}
elseif ($Software) { $required = 'CHECK PASS bad map leaves audio playing' }
elseif ($Quick) { $required = 'MARK video_auto' }
else { $required = 'MARK end' }
if (!(Select-String -Path $log -Pattern $required)) { throw 'Incomplete video scenario' }
if ($proc.ExitCode -ne 0 -or (!$Fixture -and !(Select-String -Path $log -Pattern 'open auto -> phase=playing')) -or (Select-String -Path $log -Pattern 'CHECK FAIL') -or !(Select-String -Path $log -Pattern 'DONE')) { throw 'Video test failed' }
