# Runs every local check in order. Output goes to logs/check.log.
$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location (Split-Path -Parent $PSScriptRoot)
New-Item -ItemType Directory -Force logs | Out-Null
$log = Join-Path (Get-Location) 'logs/check.log'
Set-Content -Path $log -Value '' -Encoding utf8
$script:fail = 0
$script:total = 0
function Invoke-Step([string]$name, [scriptblock]$cmd) {
    $script:total++
    Add-Content -Path $log -Value "=== $name" -Encoding utf8
    $out = & $cmd 2>&1 | ForEach-Object { "$_" }
    $code = $LASTEXITCODE
    Add-Content -Path $log -Value $out -Encoding utf8
    if ($code -eq 0) { Write-Output "PASS $name" } else { Write-Output "FAIL $name"; $script:fail++ }
}
Invoke-Step 'fmt' { cargo fmt --all --check }
Invoke-Step 'clippy' { cargo clippy --workspace --all-targets -- -D warnings }
Invoke-Step 'test' { cargo test --workspace }
Invoke-Step 'wasm32 build' { cargo build --workspace --target wasm32-unknown-unknown }
Invoke-Step 'core dependencies' { & "$PSScriptRoot/core-deps.ps1" }
Invoke-Step 'guard removal' { & "$PSScriptRoot/remove-guards.ps1" }
Invoke-Step 'docs style' { & "$PSScriptRoot/docs-style.ps1" }
if ($script:fail -eq 0) { Write-Output "PASS total ($($script:total) steps)" }
else { Write-Output "FAIL total ($($script:fail) of $($script:total) steps failed, see logs/check.log)"; exit 1 }
