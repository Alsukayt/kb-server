# Runs every local check in order. Output goes to logs/check.log.
$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location (Split-Path -Parent $PSScriptRoot)
# KB_SKIP_GUARDS=1 skips the guard removal step. CI sets it in its check job
# and runs the guard removal in its own sharded jobs. Anywhere else a skipped
# guard step would be a check that never ran, so it is refused.
$skipGuards = $false
if ($env:KB_SKIP_GUARDS) {
    if ($env:KB_SKIP_GUARDS -eq '1' -and $env:GITHUB_ACTIONS -eq 'true') { $skipGuards = $true }
    else { Write-Output 'KB_SKIP_GUARDS is allowed only as 1 in CI, where the guard jobs run elsewhere. Unset it to run every check.'; exit 1 }
}
& "$PSScriptRoot/disk-check.ps1"
if ($LASTEXITCODE -ne 0) { exit 1 }
New-Item -ItemType Directory -Force logs | Out-Null
. "$PSScriptRoot/step-lib.ps1"
Initialize-Steps (Join-Path (Get-Location) 'logs/check.log')
Invoke-Step 'fmt' { cargo fmt --all --check }
Invoke-Step 'clippy' { cargo clippy --workspace --all-targets -- -D warnings }
Invoke-Step 'test' { cargo test --workspace }
Invoke-Step 'wasm32 build' { cargo build --workspace --target wasm32-unknown-unknown }
# A release build of kb-keys holds no test only random source (compile check in tools/kb-keys/src/lib.rs).
Invoke-Step 'kb-keys release build' { cargo build -p kb-keys --release --features release-check }
# The Worker crate has its own Cargo.lock and builds for wasm32 only (see its Cargo.toml).
Invoke-Step 'worker fmt' { cargo fmt --manifest-path src/adapters/platform/cloudflare/worker/Cargo.toml --check; if ($LASTEXITCODE -eq 0) { cargo fmt --manifest-path src/adapters/platform/cloudflare/tools/wbg/Cargo.toml --check } }
Invoke-Step 'worker clippy (wasm32)' { cargo clippy --locked --manifest-path src/adapters/platform/cloudflare/worker/Cargo.toml --target wasm32-unknown-unknown -- -D warnings }
Invoke-Step 'core dependencies' { & "$PSScriptRoot/core-deps.ps1" }
if ($skipGuards) {
    $global:KbStepTotal++
    Write-Output 'SKIP guard removal (run by the guard jobs)'
    Add-Content -Path $global:KbStepLog -Value '=== guard removal (skipped)' -Encoding utf8
} else {
    Invoke-Step 'guard removal' { & "$PSScriptRoot/remove-guards.ps1" }
}
Invoke-Step 'docs style' { & "$PSScriptRoot/docs-style.ps1" }
Invoke-Step 'self test' { & "$PSScriptRoot/selftest.ps1" }
Invoke-Step 'setup codex test' { & "$PSScriptRoot/test-setup-codex.ps1" }
if ($global:KbStepFail -eq 0) { Write-Output "PASS total ($($global:KbStepTotal) steps)" }
else { Write-Output "FAIL total ($($global:KbStepFail) of $($global:KbStepTotal) steps failed, see logs/check.log)"; exit 1 }
