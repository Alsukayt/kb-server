# For each guard in scripts/guards.txt: run the crate's lib unit tests with
# the feature that removes the guard and check the named test fails. A
# break_ feature compiles only under cargo test --lib. Then run without features
# and check everything passes. An empty list fails unless the file holds the
# line allow-empty. A bad line fails the run.
# KB_GUARD_SHARD (0 based) and KB_GUARD_SHARDS (count) split the list: the
# guard line with index i among the guard lines belongs to shard i mod count.
# The default is shard 0 of 1, which runs every line. Every shard reads the
# whole file, so a bad line or an empty list fails in each of them.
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
$index = 0
$count = 0
$bad = $false
$allow = $false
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
if ($index -eq 0 -and -not $allow) {
    Write-Output 'NO GUARDS: scripts/guards.txt lists none and has no allow-empty line'; $bad = $true
}
Write-Output "shard $shard of $shards"
Write-Output "$count guards"
if ($bad) { exit 1 }
