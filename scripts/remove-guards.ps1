# For each guard in scripts/guards.txt: run the crate's lib unit tests with
# the feature that removes the guard and check the named test fails. A
# break_ feature compiles only under cargo test --lib. Then run without features
# and check everything passes. An empty list fails unless the file holds the
# line allow-empty. A bad line fails the run.
$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location (Split-Path -Parent $PSScriptRoot)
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
    $count++
    $out = (& cargo test -p $crate --lib --features $feature 2>&1 | ForEach-Object { "$_" }) -join "`n"
    $code = $LASTEXITCODE
    if ($code -ne 0 -and $out -match "(?m)^test (.*::)?$([regex]::Escape($test)) \.\.\. FAILED") {
        Write-Output "noticed: $crate $feature ($test)"
    } else {
        Write-Output "NOT NOTICED: $crate $feature ($test) exit=$code"; $bad = $true
    }
    & cargo test -p $crate *> $null
    if ($LASTEXITCODE -ne 0) { Write-Output "BASELINE FAILS: $crate without features"; $bad = $true }
}
if ($count -eq 0 -and -not $allow) {
    Write-Output 'NO GUARDS: scripts/guards.txt lists none and has no allow-empty line'; $bad = $true
}
Write-Output "$count guards"
if ($bad) { exit 1 }
