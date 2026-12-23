# Local Windows release tooling (GITHUB_SPEC.md sections 6 and 7). No CI, no GitHub Actions.
#   .\scripts\release.ps1 -Version v0.1.0                 # prepare only (default): build, stage, hash. No network, no login.
#   .\scripts\release.ps1 -Version v0.1.0 -Publish -Repo OWNER/REPO -NotesFile notes.txt -GhPath <gh.exe>
#       publish a PREVIOUSLY PREPARED and owner-validated staging dir: tag + draft release, then verify.
#       Add -MakeLatest only after the draft was inspected (separate, second run) to publish it as Latest.
# Never rebuilds in -Publish mode. Never overwrites a prepared release or a published one. Credentials: gh's own login only.
[CmdletBinding()]
param(
  [Parameter(Mandatory)][string]$Version,
  [switch]$PrepareOnly,
  [switch]$Publish,
  [switch]$MakeLatest,
  [string]$Repo,
  [string]$NotesFile,
  [string]$GhPath = "gh",
  [switch]$SkipTests
)
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$Root = (& git rev-parse --show-toplevel).Trim()
Set-Location $Root
$CapBytes = 200000000   # updater hard cap is "200 MB"; the stricter decimal reading is used until the updater exists

function Fail($m) { Write-Error $m; exit 1 }
function Capture($exe, [string[]]$a) { $old = $ErrorActionPreference; $ErrorActionPreference = "Continue"; try { $out = & $exe @a 2>&1 | Out-String } finally { $ErrorActionPreference = $old }; return @{ Code = $LASTEXITCODE; Out = $out.Trim() } }
function Run($exe, [string[]]$a) { & $exe @a; if ($LASTEXITCODE -ne 0) { Fail "$exe $($a -join ' ') failed (exit $LASTEXITCODE)" } }

if ($Publish -and $PrepareOnly) { Fail "-Publish and -PrepareOnly conflict" }
if ($MakeLatest -and -not $Publish) { Fail "-MakeLatest needs -Publish" }
if ($Version -notmatch '^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$') { Fail "Version must be strict stable SemVer with v prefix (e.g. v0.1.0)" }
$Tag = $Version; $Ver = $Version.Substring(1)
$Stage = Join-Path $Root ".local\releases\$Tag"
$InstallerName = "Marlow_${Ver}_x64-setup.exe"
$Installer = Join-Path $Stage $InstallerName
$HashFile = "$Installer.sha256"
# The Android app is built and signed on its own; when it lies in the staging folder it is published too.
$Apk = Join-Path $Stage "Marlow_${Ver}_android.apk"
# Up to 0.3.6 the app was called Music, and those versions look for files of that name when they update: the same files once more.
function Extra-Assets {
  $files = @($Apk, "$Apk.sha256") | Where-Object { Test-Path -LiteralPath $_ }
  $files
  foreach ($f in @($Installer, $HashFile) + $files) {
    $old = Join-Path $Stage ((Split-Path $f -Leaf) -replace '^Marlow_', 'Music_')
    Copy-Item -LiteralPath $f -Destination $old -Force
    $old
  }
}

function Check-Staged {
  foreach ($f in @($Installer, $HashFile)) { if (-not (Test-Path -LiteralPath $f)) { Fail "Missing staged file $f" } }
  $rec = Get-Content -LiteralPath (Join-Path $Stage "build-record.json") -Raw | ConvertFrom-Json
  $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Installer).Hash.ToLowerInvariant()
  $bytes = [System.IO.File]::ReadAllBytes($HashFile)
  $text = [System.Text.Encoding]::ASCII.GetString($bytes)
  if ($bytes.Length -ne 65 -or $text -ne "$hash`n") { Fail "Hash file does not equal exactly '<sha256>\n' for the staged installer" }
  if ($hash -ne $rec.sha256 -or (Get-Item -LiteralPath $Installer).Length -ne $rec.installer_bytes) { Fail "Staged installer no longer matches build-record.json" }
  return $rec
}

if (-not $Publish) {
  # ---- PREPARE ----
  if (Test-Path -LiteralPath $Stage) { Fail "$Stage already exists. Remove it yourself (owner cleanup) to prepare this version again." }
  if (& git status --porcelain --untracked-files=no) { Fail "Tracked working tree is not clean; commit first (nothing is stashed or discarded)." }
  $commit = (& git rev-parse HEAD).Trim()
  $branch = (& git branch --show-current).Trim()
  # version agreement
  $tauri = (Get-Content apps\windows\src-tauri\tauri.conf.json -Raw | ConvertFrom-Json)
  $pkg = (Get-Content apps\windows\package.json -Raw | ConvertFrom-Json)
  $cargo = [regex]::Match((Get-Content Cargo.toml -Raw), '(?ms)\[workspace\.package\].*?^version\s*=\s*"([^"]+)"').Groups[1].Value
  if ($tauri.version -ne $Ver -or $pkg.version -ne $Ver -or $cargo -ne $Ver) { Fail "Version mismatch: tag $Ver, tauri $($tauri.version), package.json $($pkg.version), Cargo workspace $cargo" }
  if ($tauri.identifier -ne "app.music.windows" -or $tauri.productName -ne "Marlow") { Fail "Unexpected app identity in tauri.conf.json" }
  if (@($tauri.bundle.targets) -ne @("nsis") -or $tauri.bundle.windows.nsis.installMode -ne "currentUser") { Fail "Unexpected NSIS configuration" }
  $mpv = Join-Path $Root "apps\windows\vendor\libmpv\libmpv-2.dll"
  if (-not (Test-Path -LiteralPath $mpv)) { Fail "Local libmpv input missing: $mpv (see README)" }
  foreach ($f in "THIRD_PARTY_NOTICES.md", "licenses\GPL-2.0.txt", "licenses\GPL-3.0.txt") { if (-not (Test-Path -LiteralPath $f)) { Fail "Missing $f" } }
  $env:PATH = "$(Split-Path $mpv);$env:PATH"
  $tests = "skipped (-SkipTests)"
  if (-not $SkipTests) {
    # The interface first: the backend does not compile without it, which only a fresh checkout shows.
    Push-Location apps\windows; try { Run "npm" @("run", "check"); Run "npm" @("run", "build") } finally { Pop-Location }
    Run "cargo" @("test", "--offline")
    $tests = "cargo test --offline, npm run check, npm run build: passed"
  } else { Push-Location apps\windows; try { Run "npm" @("run", "build") } finally { Pop-Location } }
  # Compilers write source paths into the program. Without this the released app contains the name of the user's home folder.
  $map = @("--remap-path-prefix=$Root=/music", "--remap-path-prefix=$env:USERPROFILE\.cargo=/cargo", "--remap-path-prefix=$env:USERPROFILE\.rustup=/rustup", "-Clink-arg=/PDBALTPATH:%_PDB%")
  $env:CARGO_ENCODED_RUSTFLAGS = $map -join [char]0x1f
  # The same for the bundled C code (QuickJS): the compiler cuts this prefix off its file names. CL is its own variable for options;
  # CFLAGS is overwritten by the crate. Cargo does not see a change of CL, hence the clean.
  $env:CL = "`"/d1trimfile:$($Root.Replace('/', '\'))\\`""
  Run "cargo" @("clean", "--release", "-p", "rquickjs-sys")
  $started = Get-Date
  Push-Location apps\windows; try { Run "cargo" @("tauri", "build", "--bundles", "nsis") } finally { Pop-Location }
  # Older versions' installers may remain in the output folder; only the exact expected name counts, and it must be fresh.
  $built = @(Get-ChildItem (Join-Path $Root "target\release\bundle\nsis") -Filter $InstallerName -ErrorAction Stop)
  if ($built.Count -ne 1) { Fail "Expected exactly one installer named $InstallerName, found $($built.Count)" }
  if ($built[0].LastWriteTime -lt $started) { Fail "Installer predates this build (stale output)" }
  if ($built[0].Length -le 0 -or $built[0].Length -ge $CapBytes) { Fail "Installer size $($built[0].Length) outside (0, $CapBytes)" }
  # x64 PE check on the installer itself
  $fs = [System.IO.File]::OpenRead($built[0].FullName); try { $b = New-Object byte[] 4096; [void]$fs.Read($b, 0, 4096) } finally { $fs.Dispose() }
  $pe = [BitConverter]::ToInt32($b, 0x3C); $machine = [BitConverter]::ToUInt16($b, $pe + 4)
  if ($machine -ne 0x014C -and $machine -ne 0x8664) { Fail "Unexpected PE machine 0x$($machine.ToString('x'))" }  # NSIS stub is x86 by design; app inside is x64
  $exe = [System.IO.File]::ReadAllBytes((Join-Path $Root "target\release\music-windows.exe"))
  # Without the zero bytes, wide strings (UTF-16) read like plain ones.
  $text = [System.Text.Encoding]::GetEncoding(28591).GetString($exe).Replace("`0", "").Replace("/", "\")
  foreach ($p in @($env:USERPROFILE, $Root.Replace("/", "\"))) { if ($text.IndexOf($p, [StringComparison]::OrdinalIgnoreCase) -ge 0) { Fail "The built app contains the path $p" } }
  New-Item -ItemType Directory -Path $Stage | Out-Null
  try {
    Copy-Item -LiteralPath $built[0].FullName -Destination $Installer
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Installer).Hash.ToLowerInvariant()
    [System.IO.File]::WriteAllText($HashFile, "$hash`n", [System.Text.UTF8Encoding]::new($false))
    $size = (Get-Item -LiteralPath $Installer).Length
    [ordered]@{ tag = $Tag; version = $Ver; source_commit = $commit; branch = $branch; installer = $InstallerName; installer_bytes = $size; sha256 = $hash; tests = $tests; prepared_utc = (Get-Date).ToUniversalTime().ToString("o"); libmpv_dll_sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $mpv).Hash.ToLowerInvariant() } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Stage "build-record.json") -Encoding utf8
    [void](Check-Staged)
  } catch { Remove-Item -LiteralPath $Stage -Recurse -Force -ErrorAction SilentlyContinue; throw }
  "Prepared $Tag from $commit ($branch)"
  "  installer : $Installer ($size bytes)"
  "  sha256    : $hash"
  "  record    : $Stage\build-record.json (local only, not an updater asset)"
  "Nothing was tagged, pushed, launched or uploaded. Test the staged installer, then publish with -Publish after approval."
  exit 0
}

# ---- PUBLISH (draft first; -MakeLatest publishes the inspected draft) ----
if (-not $Repo -or $Repo -notmatch '^[\w.-]+/[\w.-]+$') { Fail "-Repo OWNER/REPO required" }
$rec = Check-Staged
if (& git status --porcelain --untracked-files=no) { Fail "Tracked working tree is not clean" }
# The tag goes on the commit the staged bytes were built from, even if docs-only commits followed it.
$head = $rec.source_commit
if (-not (& git cat-file -t $head 2>$null)) { Fail "Prepared build commit $head not found locally" }
$c = Capture $GhPath @("repo", "view", $Repo, "--json", "visibility,nameWithOwner"); if ($c.Code -ne 0) { Fail "Cannot read $Repo (auth/network): $($c.Out)" }
$m = $c.Out | ConvertFrom-Json
"Publishing to $($m.nameWithOwner) ($($m.visibility))"
$remoteHead = (& git ls-remote origin refs/heads/$($rec.branch)).Split("`t")[0]
if (-not $remoteHead) { Fail "Cannot read origin/$($rec.branch)" }
& git fetch origin $rec.branch --quiet; if ($LASTEXITCODE -ne 0) { Fail "git fetch failed" }
& git merge-base --is-ancestor $head $remoteHead; if ($LASTEXITCODE -ne 0) { Fail "Build commit $head is not on origin/$($rec.branch); push it first" }
if (-not $MakeLatest) {
  if (-not $NotesFile -or -not (Test-Path -LiteralPath $NotesFile)) { Fail "-NotesFile required" }
  if ((Get-Item -LiteralPath $NotesFile).Length -gt 4096) { Fail "Release notes exceed the updater's 4 KB display limit" }
  $c = Capture $GhPath @("release", "view", $Tag, "--repo", $Repo, "--json", "tagName")
  if ($c.Code -eq 0) { Fail "A release for $Tag already exists; corrections need a new version" }
  if ($c.Out -notmatch "release not found") { Fail "Uncertain remote release state (failing closed): $($c.Out)" }
  if (& git ls-remote --tags origin "refs/tags/$Tag") { Fail "Remote tag $Tag already exists" }
  $c = Capture $GhPath @("release", "list", "--repo", $Repo, "--limit", "100", "--json", "tagName,isDraft,isPrerelease"); if ($c.Code -ne 0) { Fail "Cannot list releases: $($c.Out)" }
  foreach ($r in ($c.Out | ConvertFrom-Json)) { if (-not $r.isDraft -and -not $r.isPrerelease -and $r.tagName -match '^v(\d+)\.(\d+)\.(\d+)$') { if ([version]"$($Matches[1]).$($Matches[2]).$($Matches[3])" -ge [version]$Ver) { Fail "Not newer than existing release $($r.tagName)" } } }
  if (& git tag --list $Tag) { if ((& git rev-parse "$Tag^{commit}").Trim() -ne $head) { Fail "Local tag $Tag exists on a different commit" } } else { Run "git" @("tag", "-a", $Tag, $head, "-m", "Release $Tag") }
  Run "git" @("push", "origin", "refs/tags/$Tag")
  Run $GhPath (@("release", "create", $Tag, $Installer, $HashFile) + @(Extra-Assets) + @("--repo", $Repo, "--verify-tag", "--draft", "--title", $Tag, "--notes-file", $NotesFile))
  & $GhPath release view $Tag --repo $Repo --json tagName,isDraft,isPrerelease,assets,url
  "Draft created. Inspect it (assets, sizes), then re-run with -MakeLatest to publish."
} else {
  $d = (& $GhPath release view $Tag --repo $Repo --json tagName,isDraft,assets | ConvertFrom-Json)
  if (-not $d.isDraft) { Fail "$Tag is not a draft" }
  $names = @($d.assets.name | Sort-Object)
  $want = @($InstallerName, "$InstallerName.sha256") + @(Extra-Assets | ForEach-Object { Split-Path $_ -Leaf })
  if (($names -join "|") -ne (($want | Sort-Object) -join "|")) { Fail "Draft assets are not exactly the staged files: $($names -join ', ')" }
  Run $GhPath @("release", "edit", $Tag, "--repo", $Repo, "--draft=false", "--latest")
  $l = (& $GhPath release view --repo $Repo --json tagName,isDraft,assets,url | ConvertFrom-Json)
  if ($l.tagName -ne $Tag -or $l.isDraft) { Fail "Latest release is $($l.tagName), expected $Tag" }
  "Published $Tag as Latest: $($l.url)"
}
