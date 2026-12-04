# Runs every local check in order. Output goes to logs/check.log.
$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location (Split-Path -Parent $PSScriptRoot)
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
Invoke-Step 'guard removal' { & "$PSScriptRoot/remove-guards.ps1" }
Invoke-Step 'docs style' { & "$PSScriptRoot/docs-style.ps1" }
Invoke-Step 'self test' { & "$PSScriptRoot/selftest.ps1" }
if ($global:KbStepFail -eq 0) { Write-Output "PASS total ($($global:KbStepTotal) steps)" }
else { Write-Output "FAIL total ($($global:KbStepFail) of $($global:KbStepTotal) steps failed, see logs/check.log)"; exit 1 }
