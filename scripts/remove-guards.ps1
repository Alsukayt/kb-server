# For each guard in scripts/guards.txt: run the crate's lib unit tests with
# the feature that removes the guard and check the named test fails. A
# break_ feature compiles only under cargo test --lib. Then run without features
# and check everything passes. An empty list fails unless the file holds the
# line allow-empty. A bad line fails the run.
# KB_GUARD_SHARD (0 based) and KB_GUARD_SHARDS (count) split the list: the
# guard line with index i among the guard lines belongs to shard i mod count.
# The default is shard 0 of 1, which runs every line. Every shard reads the
# whole file, so a bad line or an empty list fails in each of them.
# -Crate NAME runs only the guard lines of that crate, for work in progress. The
# output says PARTIAL RUN. Only a run of every line proves the guards.
#
# Each line builds the crate once more under a new hash, so the builds go in a
# folder of their own: guard-removal inside the target folder in use, or
# KB_GUARD_TARGET_DIR. The script makes that folder, puts a marker file in it
# and removes it when it ends, also after a failure or Ctrl+C. It refuses a
# folder that exists without its marker, and never removes one. Two runs at
# the same time need two folders.
# KB_GUARD_KEEP=1, accepted only in CI, builds in the target folder in use and
# removes nothing, so the workflow can cache it.
[CmdletBinding()]
param([string]$Crate = '')
$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location (Split-Path -Parent $PSScriptRoot)
# KB_GUARDS_CARGO lets the self test put a fake cargo in place.
$cargo = if ($env:KB_GUARDS_CARGO) { $env:KB_GUARDS_CARGO } else { 'cargo' }
$shardText = if ($env:KB_GUARD_SHARD) { $env:KB_GUARD_SHARD } else { '0' }
$shardsText = if ($env:KB_GUARD_SHARDS) { $env:KB_GUARD_SHARDS } else { '1' }
if ($shardText -notmatch '^[0-9]{1,6}$' -or $shardsText -notmatch '^[0-9]{1,6}$' -or [int]$shardsText -lt 1 -or [int]$shardText -ge [int]$shardsText) {
    Write-Output "BAD SHARD: KB_GUARD_SHARD=$shardText KB_GUARD_SHARDS=$shardsText (need numbers, count at least 1, shard below count)"; exit 1
}
$shard = [int]$shardText; $shards = [int]$shardsText
$only = $Crate
if ($PSBoundParameters.ContainsKey('Crate') -and $only -notmatch '^[A-Za-z0-9_-]+$') {
    Write-Output "BAD ARGUMENT: -Crate '$only' (need the name of a crate)"; exit 1
}

# The build folder. Full paths, because .NET does not follow Set-Location.
$marker = '.kb-guard-removal'
$markerText = 'made by scripts/remove-guards'
function Test-Ours([string]$path) {
    if (-not $path -or -not [System.IO.Directory]::Exists($path)) { return $false }
    if ([System.IO.File]::GetAttributes($path) -band [System.IO.FileAttributes]::ReparsePoint) { return $false }
    $m = [System.IO.Path]::Combine($path, $marker)
    return [System.IO.File]::Exists($m) -and ([System.IO.File]::ReadAllText($m).Trim() -ceq $markerText)
}
# Removes a folder only when it holds the marker. The marker goes last, so a
# removal that is cut short can be finished by the next run. It returns the
# error text, or nothing. Only .NET calls: after Ctrl+C no cmdlet can run.
function Remove-Folder([string]$path) {
    if (-not (Test-Ours $path)) { return 'it does not hold the marker' }
    $last = ''
    for ($try = 0; $try -lt 10; $try++) { # a program that just ended can still hold its file
        try {
            foreach ($d in [System.IO.Directory]::GetDirectories($path)) { [System.IO.Directory]::Delete($d, $true) }
            foreach ($f in [System.IO.Directory]::GetFiles($path)) { if ([System.IO.Path]::GetFileName($f) -ne $marker) { [System.IO.File]::Delete($f) } }
            [System.IO.File]::Delete([System.IO.Path]::Combine($path, $marker))
            [System.IO.Directory]::Delete($path)
            return ''
        } catch { $last = $_.Exception.Message; [System.Threading.Thread]::Sleep(300) }
    }
    return $last
}
$here = (Get-Location).Path
$baseText = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
$base = [System.IO.Path]::GetFullPath([System.IO.Path]::Combine($here, $baseText))
$made = ''
if ($env:KB_GUARD_KEEP) {
    if ($env:KB_GUARD_KEEP -ne '1' -or $env:GITHUB_ACTIONS -ne 'true') {
        Write-Output 'KB_GUARD_KEEP is allowed only as 1 in CI. Unset it to build in a folder that is removed.'; exit 1
    }
    & "$PSScriptRoot/disk-check.ps1" $base
    if ($LASTEXITCODE -ne 0) { exit 1 }
    $dir = ''
} else {
    $dir = if ($env:KB_GUARD_TARGET_DIR) { [System.IO.Path]::GetFullPath([System.IO.Path]::Combine($here, $env:KB_GUARD_TARGET_DIR)) } else { [System.IO.Path]::Combine($base, 'guard-removal') }
    if ([System.IO.Directory]::Exists($dir) -or [System.IO.File]::Exists($dir)) {
        if (-not (Test-Ours $dir)) {
            Write-Output "GUARD FOLDER REFUSED: $dir exists and this script did not make it. Move it away, or set KB_GUARD_TARGET_DIR to a path that does not exist."; exit 1
        }
        $left = Remove-Folder $dir
        if ($left) { Write-Output "GUARD FOLDER REFUSED: cannot remove $dir, left by an earlier run ($left)"; exit 1 }
    }
    $measured = if ($env:KB_GUARD_TARGET_DIR) { $dir } else { $base }
    & "$PSScriptRoot/disk-check.ps1" $measured
    if ($LASTEXITCODE -ne 0) { exit 1 }
}
$oldTarget = $env:CARGO_TARGET_DIR
$oldIncremental = $env:CARGO_INCREMENTAL
$index = 0
$listed = 0
$count = 0
$bad = $false
$allow = $false
$notice = "PARTIAL RUN: only the guard lines of $only. It does not replace the full run."
try {
if ($dir) {
    [void][System.IO.Directory]::CreateDirectory($dir)
    $made = $dir
    [System.IO.File]::WriteAllText([System.IO.Path]::Combine($dir, $marker), "$markerText`n")
    $env:CARGO_TARGET_DIR = $dir
}
# Every build here has a new hash, so incremental data is never used again.
$env:CARGO_INCREMENTAL = '0'
if ($only) { Write-Output $notice }
foreach ($line in [System.IO.File]::ReadAllLines((Resolve-Path 'scripts/guards.txt'))) {
    $t = $line.Trim()
    if ($t -eq '' -or $t.StartsWith('#')) { continue }
    if ($t -ceq 'allow-empty') { $allow = $true; continue }
    $p = @($t -split '\s+')
    if ($p.Count -lt 3) { Write-Output "BAD LINE (need crate, feature, test): $t"; $bad = $true; continue }
    $crate = $p[0]; $feature = $p[1]; $test = $p[2]
    if ($crate -notmatch '^[A-Za-z0-9_-]+$' -or $feature -notmatch '^[A-Za-z0-9_.-]+$' -or $test -notmatch '^[A-Za-z0-9_:]+$') {
        Write-Output "BAD LINE (unexpected characters): $t"; $bad = $true; continue
    }
    $mine = ($index % $shards) -eq $shard
    $index++
    if ($only -and $crate -ne $only) { continue }
    $listed++
    if (-not $mine) { continue }
    $count++
    # Parallel tests can split the line "test x ... FAILED" with other output,
    # so the named test is matched in the failure summary after the last
    # "failures:" line, which cargo prints whole. NUL bytes are dropped first.
    $out = (& $cargo test -p $crate --lib --features $feature 2>&1 | ForEach-Object { "$_" }) -join "`n"
    $code = $LASTEXITCODE
    $out = $out.Replace("`0", '').Replace("`r", '')
    $m = [regex]::Matches($out, '(?m)^failures:$')
    $failed = if ($m.Count -gt 0) { $out.Substring($m[$m.Count - 1].Index) } else { '' }
    if ($code -ne 0 -and $failed -match "(?m)^    (.*::)?$([regex]::Escape($test))$") {
        Write-Output "noticed: $crate $feature ($test)"
    } else {
        Write-Output "NOT NOTICED: $crate $feature ($test) exit=$code"; $bad = $true
    }
    & $cargo test -p $crate *> $null
    if ($LASTEXITCODE -ne 0) { Write-Output "BASELINE FAILS: $crate without features"; $bad = $true }
}
} finally {
    [System.Environment]::SetEnvironmentVariable('CARGO_TARGET_DIR', $oldTarget)
    [System.Environment]::SetEnvironmentVariable('CARGO_INCREMENTAL', $oldIncremental)
    if ($made) {
        $left = Remove-Folder $made
        if ($left) { [System.Console]::Out.WriteLine("GUARD FOLDER NOT REMOVED: $made ($left)") }
    }
}
if ($index -eq 0 -and -not $allow) {
    Write-Output 'NO GUARDS: scripts/guards.txt lists none and has no allow-empty line'; $bad = $true
}
if ($only -and $listed -eq 0) {
    Write-Output "NO GUARDS: scripts/guards.txt lists none for $only"; $bad = $true
}
Write-Output "shard $shard of $shards"
if ($only) { Write-Output "$count of $index guards"; Write-Output $notice } else { Write-Output "$count guards" }
if ($bad) { exit 1 }
