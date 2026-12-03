# For each guard in scripts/guards.txt: run the tests with the feature that
# removes the guard and check the named test fails. Then run without features
# and check everything passes.
$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location (Split-Path -Parent $PSScriptRoot)
$count = 0
$bad = $false
foreach ($line in Get-Content scripts/guards.txt) {
    $t = $line.Trim()
    if ($t -eq '' -or $t.StartsWith('#')) { continue }
    $p = $t -split '\s+'
    $crate = $p[0]; $feature = $p[1]; $test = $p[2]
    $count++
    $out = (& cargo test -p $crate --features $feature 2>&1 | ForEach-Object { "$_" }) -join "`n"
    $code = $LASTEXITCODE
    if ($code -ne 0 -and $out -match "(?m)^test .*$([regex]::Escape($test)) \.\.\. FAILED") {
        Write-Output "noticed: $crate $feature ($test)"
    } else {
        Write-Output "NOT NOTICED: $crate $feature ($test) exit=$code"; $bad = $true
    }
    & cargo test -p $crate *> $null
    if ($LASTEXITCODE -ne 0) { Write-Output "BASELINE FAILS: $crate without features"; $bad = $true }
}
Write-Output "$count guards"
if ($bad) { exit 1 }
