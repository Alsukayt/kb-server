# Fails on an em dash or an en dash in any markdown file, with file and line.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)
$em = [string][char]0x2014
$en = [string][char]0x2013
$bad = $false
$files = git ls-files --cached --others --exclude-standard '*.md'
foreach ($f in $files) {
    if (-not (Test-Path -LiteralPath $f)) { continue }
    $n = 0
    foreach ($line in [System.IO.File]::ReadAllLines((Resolve-Path -LiteralPath $f), [System.Text.Encoding]::UTF8)) {
        $n++
        if ($line.Contains($em) -or $line.Contains($en)) { Write-Output "${f}:${n}: dash found"; $bad = $true }
    }
}
if ($bad) { exit 1 }
Write-Output 'docs style ok'
