# Fails if the core's dependency tree holds a platform or provider library.
# The tree covers every target, every feature, normal and build dependencies.
# A crate is banned when its name contains a banned word. Crates that belong
# to this workspace are never banned.
$ErrorActionPreference = 'Stop'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location (Split-Path -Parent $PSScriptRoot)
$words = 'wasm', 'worker', 'gloo', 'js-sys', 'web-sys', 'reqwest', 'hyper', 'tokio', 'octocrab', 'ureq', 'git2'
$tree = cargo tree -p kb-core --target all --all-features -e normal,build --prefix none
if ($LASTEXITCODE -ne 0) { Write-Output 'cargo tree failed'; exit 1 }
$members = cargo tree --workspace --depth 0 --prefix none
if ($LASTEXITCODE -ne 0) { Write-Output 'cargo tree failed'; exit 1 }
$memberNames = @($members | ForEach-Object { ($_ -split '\s+')[0] })
$names = $tree | ForEach-Object { ($_ -split '\s+')[0] } | Where-Object { $_ -match '^[A-Za-z0-9_-]+$' } | Sort-Object -Unique
$hits = @()
foreach ($n in $names) {
    if ($memberNames -contains $n) { continue }
    foreach ($w in $words) {
        if ($n.ToLowerInvariant().Contains($w)) { $hits += $n; break }
    }
}
if ($hits.Count -gt 0) {
    Write-Output 'kb-core depends on banned libraries:'
    $hits | ForEach-Object { Write-Output $_ }
    exit 1
}
Write-Output 'kb-core has no platform or provider dependency'
