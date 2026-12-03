# Fails if the core's dependency tree holds a platform or provider library.
$ErrorActionPreference = 'Stop'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location (Split-Path -Parent $PSScriptRoot)
$banned = '^(worker|worker-[a-z0-9_-]+|reqwest|wasm-bindgen|wasm-bindgen-[a-z0-9_-]+|js-sys|web-sys|tokio|tokio-[a-z0-9_-]+)$'
$tree = cargo tree -p kb-core -e normal --prefix none
if ($LASTEXITCODE -ne 0) { Write-Output 'cargo tree failed'; exit 1 }
$hits = $tree | ForEach-Object { ($_ -split '\s+')[0] } | Where-Object { $_ -match $banned } | Sort-Object -Unique
if ($hits) {
    Write-Output 'kb-core depends on banned libraries:'
    $hits | ForEach-Object { Write-Output $_ }
    exit 1
}
Write-Output 'kb-core has no platform or provider dependency'
