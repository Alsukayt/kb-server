# Sets up Codex on this machine for a kb-server that is already running.
# Works in Windows PowerShell 5.1 and later.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\setup-codex.ps1 -Name <name> -Url https://<your-worker>.workers.dev/mcp
#
# Parameters:
#   -Name <name>        Name of the server entry, for example kb.
#   -Url <url>          Server address, ending in /mcp.
#   -ExtraSkill <dir>   A second skill folder to copy. It needs a SKILL.md.
#   -Replace            Replace an existing entry with the same name.
#   -DryRun             Print what would change and change nothing.
#   -NoLogin            Print the login command instead of running it.
#
# In order it: adds the entry to %USERPROFILE%\.codex\config.toml, copies
# skill\kb-notes (and the extra skill) into .codex\skills, adds a block to
# .codex\AGENTS.md, and runs codex mcp login <name>. It handles no token or
# secret. config.toml and AGENTS.md are copied to a .bak-<date> file before a
# change. A rerun with the same input changes nothing.
# Exit codes: 0 done, 1 bad input or error, 2 an entry with this name exists.
param(
    [string]$Name = '',
    [string]$Url = '',
    [string]$ExtraSkill = '',
    [switch]$Replace,
    [switch]$DryRun,
    [switch]$NoLogin
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

function Stop-Setup([string]$msg, [int]$code = 1) {
    [Console]::Error.WriteLine("Error: $msg")
    exit $code
}
$utf8 = New-Object System.Text.UTF8Encoding($false)
function Read-Raw([string]$path) {
    if (Test-Path -LiteralPath $path) { return [IO.File]::ReadAllText($path, $utf8) }
    return ''
}
function Write-Raw([string]$path, [string]$text) { [IO.File]::WriteAllText($path, $text, $utf8) }
# Splits text into lines, whichever line ending it uses.
function Split-Lines([string]$text) {
    if ($text.Length -eq 0) { return @() }
    $t = $text -replace "`r`n", "`n"
    if ($t.EndsWith("`n")) { $t = $t.Substring(0, $t.Length - 1) }
    return ,@($t -split "`n")
}
function Join-Block([string[]]$kept, [string]$block, [string]$eol) {
    $k = @($kept)
    while ($k.Count -gt 0 -and $k[$k.Count - 1].Trim() -eq '') { $k = $k[0..($k.Count - 2)] }
    $text = ''
    if ($k.Count -gt 0) { $text = ($k -join $eol) + $eol + $eol }
    return $text + (($block -replace "`r`n", "`n") -replace "`n", $eol) + $eol
}

if ($Name -eq '') { Stop-Setup '-Name is required' }
if ($Url -eq '') { Stop-Setup '-Url is required' }
if ($Name -notmatch '^[A-Za-z0-9_-]+$') { Stop-Setup 'the name may hold only letters, digits, - and _' }
if ($Url -match '["\\\s]') { Stop-Setup 'the url may not hold a quote, a backslash, a space or a line break' }
if ($Url -notmatch '^(https://|http://localhost|http://127\.0\.0\.1)') { Stop-Setup 'the url must start with https://' }
$skillSrc = Join-Path $repo 'skill/kb-notes'
if (-not (Test-Path (Join-Path $skillSrc 'SKILL.md'))) { Stop-Setup "the template skill folder is missing: $skillSrc" }
$extraName = ''
if ($ExtraSkill -ne '') {
    if (-not (Test-Path -LiteralPath (Join-Path $ExtraSkill 'SKILL.md'))) { Stop-Setup "the extra skill folder needs a SKILL.md: $ExtraSkill" }
    $ExtraSkill = (Resolve-Path -LiteralPath $ExtraSkill).Path
    $extraName = Split-Path -Leaf $ExtraSkill
    if ($extraName -notmatch '^[A-Za-z0-9_-]+$') { Stop-Setup 'the extra skill folder name may hold only letters, digits, - and _' }
    if ($extraName -eq 'kb-notes') { Stop-Setup 'the extra skill folder may not be named kb-notes' }
}
$home1 = $env:USERPROFILE
if (-not $home1) { $home1 = $env:HOME }
if (-not $home1) { Stop-Setup 'USERPROFILE is not set' }

$codexDir = Join-Path $home1 '.codex'
$cfg = Join-Path $codexDir 'config.toml'
$agents = Join-Path $codexDir 'AGENTS.md'
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'

# --- 1. config.toml ---------------------------------------------------------
$headerRe = '^\s*\[mcp_servers\.(' + [regex]::Escape($Name) + '|"' + [regex]::Escape($Name) + '")\]\s*(#.*)?$'
$want = @("[mcp_servers.$Name]", "url = `"$Url`"")
$oldCfg = Read-Raw $cfg
$eol = "`n"
if ($oldCfg.Contains("`r`n")) { $eol = "`r`n" }
$lines = Split-Lines $oldCfg
$start = -1
for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match $headerRe) { $start = $i; break } }
$end = -1
if ($start -ge 0) {
    $end = $lines.Count
    for ($i = $start + 1; $i -lt $lines.Count; $i++) { if ($lines[$i] -match '^\s*\[') { $end = $i; break } }
}
$needCfg = $true
if ($start -ge 0) {
    $existing = @($lines[$start..($end - 1)])
    $trimmed = @($existing | Where-Object { $_.Trim() -ne '' } | ForEach-Object { $_.TrimEnd() })
    if (($trimmed -join "`n") -ceq ($want -join "`n")) {
        Write-Output "Config: the entry $Name is already set."
        $needCfg = $false
    }
    elseif (-not $Replace) {
        Write-Output "Config: an entry named $Name already exists in ${cfg}:"
        $existing | ForEach-Object { Write-Output "  $_" }
        Write-Output 'Nothing was changed. Run again with -Replace to replace it.'
        exit 2
    }
}
if ($needCfg) {
    $kept = @($lines)
    if ($start -ge 0) {
        $kept = @()
        if ($start -gt 0) { $kept += $lines[0..($start - 1)] }
        if ($end -lt $lines.Count) { $kept += $lines[$end..($lines.Count - 1)] }
    }
    $verb = 'add'; $past = 'added'
    if ($start -ge 0) { $verb = 'replace'; $past = 'replaced' }
    $newCfg = Join-Block $kept ($want -join "`n") $eol
    if ($DryRun) {
        Write-Output "Would: $verb this in ${cfg}:"
        $want | ForEach-Object { Write-Output "  $_" }
        if (Test-Path -LiteralPath $cfg) { Write-Output "Would: back up $cfg to $cfg.bak-$stamp" }
    }
    else {
        New-Item -ItemType Directory -Force -Path $codexDir | Out-Null
        if (Test-Path -LiteralPath $cfg) { Copy-Item -LiteralPath $cfg -Destination "$cfg.bak-$stamp" -Force; Write-Output "Backup: $cfg.bak-$stamp" }
        Write-Raw $cfg $newCfg
        Write-Output "Done: $past the entry $Name in $cfg"
    }
}

# --- 2. skills --------------------------------------------------------------
function Get-TreeHash([string]$dir) {
    $base = (Resolve-Path -LiteralPath $dir).Path.TrimEnd('\', '/')
    $parts = Get-ChildItem -LiteralPath $base -Recurse -File | Sort-Object FullName | ForEach-Object {
        $rel = $_.FullName.Substring($base.Length).Replace('\', '/')
        $rel + '=' + (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash
    }
    return ($parts -join ';')
}
function Copy-Skill([string]$src, [string]$skillName) {
    $dst = Join-Path (Join-Path $codexDir 'skills') $skillName
    $backupDir = Join-Path $codexDir 'skills-backup'
    if ((Test-Path -LiteralPath $dst) -and ((Get-TreeHash $src) -ceq (Get-TreeHash $dst))) {
        Write-Output "Skill: $skillName is already up to date."
        return
    }
    if ($DryRun) {
        Write-Output "Would: copy $src to $dst"
        if (Test-Path -LiteralPath $dst) { Write-Output "Would: move the old $dst to $backupDir\$skillName.bak-$stamp" }
        return
    }
    New-Item -ItemType Directory -Force -Path (Join-Path $codexDir 'skills') | Out-Null
    if (Test-Path -LiteralPath $dst) {
        New-Item -ItemType Directory -Force -Path $backupDir | Out-Null
        Move-Item -LiteralPath $dst -Destination (Join-Path $backupDir "$skillName.bak-$stamp")
        Write-Output "Backup: $backupDir\$skillName.bak-$stamp"
    }
    Copy-Item -LiteralPath $src -Destination $dst -Recurse
    Write-Output "Done: copied the skill $skillName to $dst"
}
Copy-Skill $skillSrc 'kb-notes'
if ($extraName -ne '') { Copy-Skill $ExtraSkill $extraName }

# --- 3. AGENTS.md -----------------------------------------------------------
$begin = "<!-- kb-server begin: $Name -->"
$endM = "<!-- kb-server end: $Name -->"
$blockLines = @(
    $begin,
    "The notes server is the MCP server ``$Name``. Use its kb_* tools for the",
    "user's notes, and read the rules kb_router returns before you write.",
    'The skill `kb-notes` says how to work with the notes.'
)
if ($extraName -ne '') { $blockLines += "The skill ``$extraName`` holds the user's own notes rules." }
$blockLines += $endM
$block = $blockLines -join "`n"
$oldAg = Read-Raw $agents
$eolA = "`n"
if ($oldAg.Contains("`r`n")) { $eolA = "`r`n" }
$agLines = Split-Lines $oldAg
$keptAg = @()
$skip = $false
foreach ($l in $agLines) {
    if (-not $skip -and $l -ceq $begin) { $skip = $true; continue }
    if ($skip -and $l -ceq $endM) { $skip = $false; continue }
    if (-not $skip) { $keptAg += $l }
}
$newAg = Join-Block $keptAg $block $eolA
$oldNorm = $oldAg
if ((Test-Path -LiteralPath $agents) -and ($newAg -ceq $oldNorm)) {
    Write-Output "AGENTS.md: the block for $Name is already set."
}
elseif ($DryRun) {
    Write-Output "Would: write this block in ${agents}:"
    $blockLines | ForEach-Object { Write-Output "  $_" }
    if (Test-Path -LiteralPath $agents) { Write-Output "Would: back up $agents to $agents.bak-$stamp" }
}
else {
    New-Item -ItemType Directory -Force -Path $codexDir | Out-Null
    if (Test-Path -LiteralPath $agents) { Copy-Item -LiteralPath $agents -Destination "$agents.bak-$stamp" -Force; Write-Output "Backup: $agents.bak-$stamp" }
    Write-Raw $agents $newAg
    Write-Output "Done: wrote the block for $Name in $agents"
}

# --- 4. login ---------------------------------------------------------------
$codex = Get-Command codex -ErrorAction SilentlyContinue
if ($DryRun) {
    Write-Output "Would: run codex mcp login $Name"
}
elseif ($NoLogin -or -not $codex) {
    Write-Output 'Next step: run this command and sign in in the browser:'
    Write-Output "  codex mcp login $Name"
}
else {
    Write-Output "Running: codex mcp login $Name"
    & codex mcp login $Name
    if ($LASTEXITCODE -ne 0) { Write-Output "The login did not finish. Run it again: codex mcp login $Name"; exit 1 }
}
exit 0
