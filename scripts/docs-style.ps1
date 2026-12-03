# Fails on an em dash, an en dash or an emoji in any tracked text file
# (md, rs, toml, yml, yaml, ps1, sh, txt), with file and line.
# Emoji means code points U+1F300 to U+1FAFF and U+2600 to U+27BF.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)
$bs = [string][char]92
$pattern = ("[BSu2013BSu2014BSu2600-BSu27BF]|BSuD83C[BSuDF00-BSuDFFF]|BSuD83D[BSuDC00-BSuDFFF]|BSuD83E[BSuDC00-BSuDEFF]").Replace("BS", $bs)
$bad = $false
$files = git ls-files --cached --others --exclude-standard '*.md' '*.rs' '*.toml' '*.yml' '*.yaml' '*.ps1' '*.sh' '*.txt'
foreach ($f in $files) {
    if (-not (Test-Path -LiteralPath $f)) { continue }
    $n = 0
    foreach ($line in [System.IO.File]::ReadAllLines((Resolve-Path -LiteralPath $f), [System.Text.Encoding]::UTF8)) {
        $n++
        if ($line -match $pattern) { Write-Output "${f}:${n}: dash or emoji found"; $bad = $true }
    }
}
if ($bad) { exit 1 }
Write-Output 'docs style ok'
