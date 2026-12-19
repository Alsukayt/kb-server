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
# Exit codes: 0 done, 1 bad input or error, 2 an entry with this name exists,
# or a form of one that this script does not edit. A file in a shape it does
# not fully understand is never edited: the script says so and stops.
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
# Any error not handled below ends the run with exit code 1 and a message.
trap {
    [Console]::Error.WriteLine("Error: $($_.Exception.Message)")
    exit 1
}
$utf8 = New-Object System.Text.UTF8Encoding($false)

# A file read into lines without line endings. Eol is the file's own line
# ending and Final says whether the last line ends the line. A file that mixes
# line endings is refused.
function Read-Lines([string]$path) {
    $res = [pscustomobject]@{ Lines = [string[]]@(); Eol = "`n"; Final = $true; Exists = $false }
    if (-not (Test-Path -LiteralPath $path)) { return $res }
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { Stop-Setup "$path is not a regular file" }
    $res.Exists = $true
    $text = $utf8.GetString([IO.File]::ReadAllBytes($path))
    if ($text.Length -eq 0) { return $res }
    $ncr = $text.Split("`r").Count - 1
    $nlf = $text.Split("`n").Count - 1
    if ($ncr -gt 0) {
        if ($ncr -ne $nlf) { Stop-Setup "$path mixes line endings. Nothing was changed. Make them all the same and run again." }
        $res.Eol = "`r`n"
    }
    $parts = $text -split "`n"
    if ($parts[$parts.Count - 1] -eq '') {
        $parts = $parts[0..($parts.Count - 2)]
    }
    else { $res.Final = $false }
    $res.Lines = [string[]]@($parts | ForEach-Object { if ($_.EndsWith("`r")) { $_.Substring(0, $_.Length - 1) } else { $_ } })
    return $res
}
function Join-Lines($out, [string]$eol, [bool]$final) {
    $text = ($out -join $eol)
    if ($final -and $out.Count -gt 0) { $text += $eol }
    return $text
}
function Test-Blank([string]$l) { return $l -cmatch '^\s*$' }
function Test-Comment([string]$l) { return $l -cmatch '^\s*#' }

if ($Name -eq '') { Stop-Setup '-Name is required' }
if ($Url -eq '') { Stop-Setup '-Url is required' }
if ($Name -cnotmatch '\A[A-Za-z0-9_-]+\z') { Stop-Setup 'the name may hold only letters, digits, - and _' }
if ($Name -cnotmatch '\A[A-Za-z0-9]') { Stop-Setup 'the name must start with a letter or a digit' }
if ($Url -cmatch '["\\\x00-\x20\x7f]') { Stop-Setup 'the url may not hold a quote, a backslash, a space or a control character such as a tab or a line break' }
if (($Url -cnotmatch '\Ahttps://.') -and ($Url -cnotmatch '\Ahttp://(localhost|127\.0\.0\.1)(:[0-9]+)?(/|\z)')) { Stop-Setup 'the url must start with https://, or be http:// with the host localhost or 127.0.0.1' }
$skillSrc = Join-Path $repo 'skill/kb-notes'
if (-not (Test-Path (Join-Path $skillSrc 'SKILL.md'))) { Stop-Setup "the template skill folder is missing: $skillSrc" }
$extraName = ''
if ($ExtraSkill -ne '') {
    if (-not (Test-Path -LiteralPath (Join-Path $ExtraSkill 'SKILL.md'))) { Stop-Setup "the extra skill folder needs a SKILL.md: $ExtraSkill" }
    $ExtraSkill = (Resolve-Path -LiteralPath $ExtraSkill).Path
    $extraName = Split-Path -Leaf $ExtraSkill
    if ($extraName -cnotmatch '\A[A-Za-z0-9_-]+\z') { Stop-Setup 'the extra skill folder name may hold only letters, digits, - and _' }
    if ($extraName -ceq 'kb-notes') { Stop-Setup 'the extra skill folder may not be named kb-notes' }
}
$home1 = $env:USERPROFILE
if (-not $home1) { $home1 = $env:HOME }
if (-not $home1) { Stop-Setup 'USERPROFILE is not set' }

$codexDir = Join-Path $home1 '.codex'
$cfg = Join-Path $codexDir 'config.toml'
$agents = Join-Path $codexDir 'AGENTS.md'
$stamp = $env:KB_SETUP_STAMP
if (-not $stamp) { $stamp = Get-Date -Format 'yyyyMMdd-HHmmss' }

# Backups never overwrite an older one: a number is added when the name is taken.
function Get-FreeName([string]$base) {
    $p = $base
    $k = 1
    while (Test-Path -LiteralPath $p) { $p = "$base-$k"; $k++ }
    return $p
}
function Backup-File([string]$path) {
    $b = Get-FreeName "$path.bak-$stamp"
    try {
        Copy-Item -LiteralPath $path -Destination $b
        $same = (Get-FileHash -LiteralPath $path).Hash -ceq (Get-FileHash -LiteralPath $b).Hash
    }
    catch { $same = $false }
    if (-not $same) {
        Remove-Item -LiteralPath $b -Force -ErrorAction SilentlyContinue
        Stop-Setup "cannot back up $path, so nothing was changed there"
    }
    Write-Output "Backup: $b"
}

# --- 1. config.toml: look at it first, change nothing yet --------------------
$wantHdr = "[mcp_servers.$Name]"
$wantUrl = "url = `"$Url`""
$e = [regex]::Escape($Name)
$reExact = '^\s*\[mcp_servers\.(' + $e + '|"' + $e + '")\]\s*(#.*)?$'
$q = '("' + $e + '"|''' + $e + '''|' + $e + ')'
$reAny = '^\s*\[\[?\s*mcp_servers\s*\.\s*' + $q + '\s*(\.|\])'
$reMcps = '^\s*\[\s*mcp_servers\s*\]'
$reInBody = '^\s*' + $q + '\s*(=|\.)'
$reDotted = '^\s*mcp_servers\s*\.\s*' + $q + '\s*(\.|=)'
$reInline = '^\s*mcp_servers\s*='
$reHeader = '^\s*\['
$reSimple = '^\s*[A-Za-z0-9_-]+\s*=\s*("[^"\\]*"|''[^'']*''|[A-Za-z0-9_.+:-]+|\[[^\]\[]*\]|\{[^{}]*\})\s*(#.*)?$'

$cf = Read-Lines $cfg
$cl = $cf.Lines
$cn = $cl.Count
$cur = 'root'; $cStart = -1; $cExact = 0; $cOdd = ''; $cOddN = 0
for ($i = 0; $i -lt $cn; $i++) {
    $line = $cl[$i]
    if ($line -cmatch $reHeader) {
        if ($line -cmatch $reExact) {
            $cExact++
            if ($cStart -lt 0) { $cStart = $i }
            $cur = 'other'
        }
        elseif ($line -cmatch $reAny) {
            if ($cOdd -eq '') { $cOdd = $line; $cOddN = $i + 1 }
            $cur = 'other'
        }
        elseif ($line -cmatch $reMcps) { $cur = 'mcps' }
        else { $cur = 'other' }
        continue
    }
    if ($cOdd -ne '') { continue }
    if (($cur -eq 'mcps') -and ($line -cmatch $reInBody)) { $cOdd = $line; $cOddN = $i + 1 }
    elseif (($cur -eq 'root') -and (($line -cmatch $reDotted) -or ($line -cmatch $reInline))) { $cOdd = $line; $cOddN = $i + 1 }
}
if (($cExact -gt 1) -and ($cOdd -eq '')) { $cOdd = $cl[$cStart]; $cOddN = $cStart + 1 }
if ($cOdd -ne '') {
    Write-Output "Config: $cfg already holds an entry named $Name, or a setting that may hold it, in a form this script does not edit:"
    Write-Output "  line ${cOddN}: $cOdd"
    Write-Output 'Nothing was changed. Edit the file by hand.'
    exit 2
}

$cfgMode = 'add'
if ($cStart -ge 0) {
    $cEnd = $cn
    for ($i = $cStart + 1; $i -lt $cn; $i++) {
        if ($cl[$i] -cmatch $reHeader) { $cEnd = $i; break }
    }
    $cTail = $cEnd
    while ($cTail -gt ($cStart + 1)) {
        $l = $cl[$cTail - 1]
        if ((Test-Blank $l) -or (Test-Comment $l)) { $cTail-- } else { break }
    }
    $hdr = $cl[$cStart].TrimEnd()
    $keys = New-Object System.Collections.Generic.List[string]
    $simple = $true; $badN = 0; $badL = ''
    for ($i = $cStart + 1; $i -lt $cTail; $i++) {
        $l = $cl[$i]
        if ((Test-Blank $l) -or (Test-Comment $l)) { continue }
        $keys.Add($l.TrimEnd())
        if (($l -cnotmatch $reSimple) -and $simple) { $simple = $false; $badN = $i + 1; $badL = $l }
    }
    if (($hdr -ceq $wantHdr) -and ($keys.Count -eq 1) -and ($keys[0] -ceq $wantUrl)) {
        Write-Output "Config: the entry $Name is already set."
        $cfgMode = 'set'
    }
    elseif (-not $Replace) {
        Write-Output "Config: an entry named $Name already exists in ${cfg}:"
        for ($i = $cStart; $i -lt $cTail; $i++) { Write-Output "  $($cl[$i])" }
        Write-Output 'Nothing was changed. Run again with -Replace to replace it.'
        exit 2
    }
    elseif (-not $simple) {
        Write-Output "Config: the entry $Name in $cfg holds a line this script cannot replace safely:"
        Write-Output "  line ${badN}: $badL"
        Write-Output 'Nothing was changed. Edit the file by hand.'
        exit 2
    }
    else { $cfgMode = 'replace' }
}
$out = New-Object System.Collections.Generic.List[string]
$cOutFinal = $true
if ($cfgMode -eq 'replace') {
    for ($i = 0; $i -lt $cStart; $i++) { $out.Add($cl[$i]) }
    $out.Add($wantHdr); $out.Add($wantUrl)
    for ($i = $cTail; $i -lt $cEnd; $i++) { $out.Add($cl[$i]) }
    if (($cTail -eq $cEnd) -and ($cEnd -lt $cn)) { $out.Add('') }
    for ($i = $cEnd; $i -lt $cn; $i++) { $out.Add($cl[$i]) }
    $cOutFinal = $cf.Final
}
elseif ($cfgMode -eq 'add') {
    $m = $cn
    while (($m -gt 0) -and (Test-Blank $cl[$m - 1])) { $m-- }
    for ($i = 0; $i -lt $m; $i++) { $out.Add($cl[$i]) }
    if ($m -gt 0) { $out.Add('') }
    $out.Add($wantHdr); $out.Add($wantUrl)
}
$newCfg = Join-Lines $out $cf.Eol $cOutFinal

# --- 3. AGENTS.md: look at it first, change nothing yet ----------------------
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

$af = Read-Lines $agents
$al = $af.Lines
$an = $al.Count
$nb = 0; $ne = 0; $bi = -1; $ei = -1
for ($i = 0; $i -lt $an; $i++) {
    if ($al[$i] -ceq $begin) { $nb++; $bi = $i }
    if ($al[$i] -ceq $endM) { $ne++; $ei = $i }
}
$paired = (($nb -eq 0) -and ($ne -eq 0)) -or (($nb -eq 1) -and ($ne -eq 1) -and ($bi -lt $ei))
if (-not $paired) {
    Stop-Setup "$agents holds the markers for $Name in a way this script does not edit (it needs one begin line and, after it, one end line). Nothing was changed. Fix the file by hand."
}
$out = New-Object System.Collections.Generic.List[string]
if ($nb -eq 1) {
    for ($i = 0; $i -lt $bi; $i++) { $out.Add($al[$i]) }
    foreach ($b in $blockLines) { $out.Add($b) }
    for ($i = $ei + 1; $i -lt $an; $i++) { $out.Add($al[$i]) }
    $aFinal = $af.Final
}
else {
    $m = $an
    while (($m -gt 0) -and (Test-Blank $al[$m - 1])) { $m-- }
    for ($i = 0; $i -lt $m; $i++) { $out.Add($al[$i]) }
    if ($m -gt 0) { $out.Add('') }
    foreach ($b in $blockLines) { $out.Add($b) }
    $aFinal = $true
}
$newAg = Join-Lines $out $af.Eol $aFinal
$agSet = $false
if ($af.Exists -and ($newAg -ceq $utf8.GetString([IO.File]::ReadAllBytes($agents)))) { $agSet = $true }

# --- Now the changes, in order -----------------------------------------------
# 1. config.toml
if ($cfgMode -ne 'set') {
    $verb = 'add'; $past = 'added'
    if ($cfgMode -eq 'replace') { $verb = 'replace'; $past = 'replaced' }
    if ($DryRun) {
        Write-Output "Would: $verb this in ${cfg}:"
        Write-Output "  $wantHdr"
        Write-Output "  $wantUrl"
        if (Test-Path -LiteralPath $cfg) { Write-Output "Would: back up $cfg to $cfg.bak-$stamp" }
    }
    else {
        New-Item -ItemType Directory -Force -Path $codexDir | Out-Null
        if (Test-Path -LiteralPath $cfg) { Backup-File $cfg }
        [IO.File]::WriteAllBytes($cfg, $utf8.GetBytes($newCfg))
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
        $moved = Get-FreeName (Join-Path $backupDir "$skillName.bak-$stamp")
        Move-Item -LiteralPath $dst -Destination $moved
        Write-Output "Backup: $moved"
    }
    Copy-Item -LiteralPath $src -Destination $dst -Recurse
    Write-Output "Done: copied the skill $skillName to $dst"
}
Copy-Skill $skillSrc 'kb-notes'
if ($extraName -ne '') { Copy-Skill $ExtraSkill $extraName }

# --- 3. AGENTS.md -----------------------------------------------------------
if ($agSet) {
    Write-Output "AGENTS.md: the block for $Name is already set."
}
elseif ($DryRun) {
    Write-Output "Would: write this block in ${agents}:"
    $blockLines | ForEach-Object { Write-Output "  $_" }
    if (Test-Path -LiteralPath $agents) { Write-Output "Would: back up $agents to $agents.bak-$stamp" }
}
else {
    New-Item -ItemType Directory -Force -Path $codexDir | Out-Null
    if (Test-Path -LiteralPath $agents) { Backup-File $agents }
    [IO.File]::WriteAllBytes($agents, $utf8.GetBytes($newAg))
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
