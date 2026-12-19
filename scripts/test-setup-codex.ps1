# Tests scripts/setup-codex.ps1 against a temporary home folder. The real home
# folder is never read or written. Prints one PASS or FAIL line per check and
# a total. Exits 1 on any FAIL.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$script = Join-Path $root 'scripts/setup-codex.ps1'
$work = Join-Path ([IO.Path]::GetTempPath()) ('kb-setup-codex-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
$script:pass = 0; $script:failn = 0
$script:out = ''; $script:code = 0
$url = 'https://example-worker.workers.dev/mcp'

function Check([string]$name, [bool]$cond) {
    if ($cond) { $script:pass++; Write-Output "PASS $name" } else { $script:failn++; Write-Output "FAIL $name" }
}
function Count-In([string]$text, [string]$file) {
    if (-not (Test-Path $file)) { return 0 }
    $t = [IO.File]::ReadAllText($file)
    return ([regex]::Matches($t, [regex]::Escape($text))).Count
}
function Has([string]$file, [string]$text) {
    if (-not (Test-Path $file)) { return $false }
    return [IO.File]::ReadAllText($file).Contains($text)
}
function Write-Text([string]$file, [string]$text) {
    $dir = Split-Path -Parent $file
    if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
    [IO.File]::WriteAllText($file, $text, (New-Object Text.UTF8Encoding($false)))
}

# A fake codex that only records its arguments, so no login ever runs.
$bin = Join-Path $work 'bin'
New-Item -ItemType Directory -Path $bin | Out-Null
$log = Join-Path $work 'codex.log'
[IO.File]::WriteAllText((Join-Path $bin 'codex.cmd'), "@echo off`r`necho %* >> `"$log`"`r`n")

$realPath = $env:Path
$realProfile = $env:USERPROFILE
$realHome = $env:HOME
$realCodexHome = $env:CODEX_HOME
try {
    $env:Path = "$bin;$realPath"
    $env:CODEX_HOME = ''

    function New-Home([string]$n) {
        $h = Join-Path $work $n
        if (Test-Path $h) { Remove-Item -Recurse -Force $h }
        New-Item -ItemType Directory -Path $h | Out-Null
        $env:USERPROFILE = $h
        $env:HOME = $h
        return $h
    }
    function Run-Setup([string[]]$extra) {
        $ErrorActionPreference = 'Continue'
        $o = & powershell -NoProfile -ExecutionPolicy Bypass -File $script @extra 2>&1 | Out-String
        $script:code = $LASTEXITCODE
        $script:out = $o
    }
    function Snapshot([string]$h) {
        $sb = New-Object Text.StringBuilder
        Get-ChildItem -Recurse -File $h | Sort-Object FullName | ForEach-Object {
            [void]$sb.Append($_.FullName.Substring($h.Length)).Append("=").Append((Get-FileHash $_.FullName).Hash).Append(";")
        }
        return $sb.ToString()
    }

    # 1. Dry run changes nothing.
    $h = New-Home 'dry'
    Run-Setup @('-Name', 'kb', '-Url', $url, '-DryRun')
    Check 'dry run exits 0' ($script:code -eq 0)
    Check 'dry run creates nothing' (-not (Test-Path (Join-Path $h '.codex')))
    Check 'dry run says what it would do' ($script:out.Contains($url))

    # 2. Real run on an empty home.
    $h = New-Home 'real'
    $cfg = Join-Path $h '.codex/config.toml'
    $agents = Join-Path $h '.codex/AGENTS.md'
    if (Test-Path $log) { Remove-Item $log }
    Run-Setup @('-Name', 'kb', '-Url', $url)
    Check 'real run exits 0' ($script:code -eq 0)
    Check 'entry added once' ((Count-In '[mcp_servers.kb]' $cfg) -eq 1)
    Check 'entry holds the url' (Has $cfg "url = `"$url`"")
    Check 'template skill copied' (Test-Path (Join-Path $h '.codex/skills/kb-notes/SKILL.md'))
    Check 'AGENTS.md has one block' ((Count-In 'kb-server begin: kb' $agents) -eq 1)
    Check 'login command run' ((Test-Path $log) -and ([IO.File]::ReadAllText($log).Contains('mcp login kb')))

    # 3. Rerun adds nothing and makes no new backup.
    $before = Snapshot $h
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    $after = Snapshot $h
    Check 'rerun exits 0' ($script:code -eq 0)
    Check 'rerun keeps one entry' ((Count-In '[mcp_servers.kb]' $cfg) -eq 1)
    Check 'rerun keeps one AGENTS block' ((Count-In 'kb-server begin: kb' $agents) -eq 1)
    Check 'rerun changes no file' ($before -eq $after)

    # 4. Other tables and other AGENTS.md text survive, and backups are made.
    $h = New-Home 'other'
    $cfg = Join-Path $h '.codex/config.toml'
    $agents = Join-Path $h '.codex/AGENTS.md'
    Write-Text $cfg "model = `"m1`"`n`n[mcp_servers.other]`nurl = `"https://other.example/mcp`"`n`n[profiles.a]`nmodel = `"m2`"`n"
    Write-Text $agents "# My rules`n`nBe brief.`n"
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    $c = [IO.File]::ReadAllText($cfg)
    Check 'other config lines survive' ($c.Contains('model = "m1"') -and $c.Contains('[mcp_servers.other]') -and $c.Contains('[profiles.a]') -and $c.Contains('model = "m2"'))
    Check 'entry added next to them' ((Count-In '[mcp_servers.kb]' $cfg) -eq 1)
    Check 'AGENTS.md text survives' (Has $agents 'Be brief.')
    $names = (Get-ChildItem (Join-Path $h '.codex') | ForEach-Object { $_.Name })
    Check 'config backup made' (@($names | Where-Object { $_ -like 'config.toml.bak-*' }).Count -eq 1)
    Check 'AGENTS backup made' (@($names | Where-Object { $_ -like 'AGENTS.md.bak-*' }).Count -eq 1)
    $bak = Get-ChildItem (Join-Path $h '.codex') | Where-Object { $_.Name -like 'config.toml.bak-*' } | Select-Object -First 1
    Check 'backup holds the old config' ((-not [IO.File]::ReadAllText($bak.FullName).Contains('mcp_servers.kb')) -and [IO.File]::ReadAllText($bak.FullName).Contains('model = "m1"'))

    # 5. An existing entry with another url is not replaced without the switch.
    $h = New-Home 'exist'
    $cfg = Join-Path $h '.codex/config.toml'
    $agents = Join-Path $h '.codex/AGENTS.md'
    Write-Text $cfg "model = `"m1`"`n`n[mcp_servers.kb]`nurl = `"https://old.example/mcp`"`n"
    $beforeText = [IO.File]::ReadAllText($cfg)
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    Check 'existing entry stops the run' ($script:code -eq 2)
    Check 'existing entry is shown' ($script:out.Contains('https://old.example/mcp'))
    Check 'config unchanged' ([IO.File]::ReadAllText($cfg) -ceq $beforeText)
    Check 'nothing else written' ((-not (Test-Path $agents)) -and (-not (Test-Path (Join-Path $h '.codex/skills'))))
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin', '-Replace', '-DryRun')
    Check 'replace dry run changes nothing' ([IO.File]::ReadAllText($cfg) -ceq $beforeText)
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin', '-Replace')
    Check 'replace exits 0' ($script:code -eq 0)
    Check 'replace swaps the url' ((Has $cfg $url) -and -not (Has $cfg 'old.example'))
    Check 'replace keeps one entry' ((Count-In '[mcp_servers.kb]' $cfg) -eq 1)
    Check 'replace keeps other lines' (Has $cfg 'model = "m1"')

    # 6. An extra skill folder is copied, and the AGENTS block still appears once.
    $h = New-Home 'extra'
    $agents = Join-Path $h '.codex/AGENTS.md'
    $my = Join-Path $work 'myskill'
    Write-Text (Join-Path $my 'SKILL.md') "---`nname: myskill`ndescription: test`n---`nbody`n"
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin', '-ExtraSkill', $my)
    Check 'extra skill copied' (Test-Path (Join-Path $h '.codex/skills/myskill/SKILL.md'))
    Check 'block names the extra skill' (Has $agents 'myskill')
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin', '-ExtraSkill', $my)
    Check 'extra skill rerun keeps one block' ((Count-In 'kb-server begin: kb' $agents) -eq 1)
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    Check 'block without extra skill replaces the old block' (((Count-In 'kb-server begin: kb' $agents) -eq 1) -and -not (Has $agents 'myskill'))
    $no = Join-Path $work 'noskill'
    New-Item -ItemType Directory -Path $no | Out-Null
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin', '-ExtraSkill', $no)
    Check 'extra folder without SKILL.md refused' ($script:code -eq 1)

    # 7. Bad input is refused and writes nothing.
    $h = New-Home 'badin'
    Run-Setup @('-Name', 'kb', '-Url', "https://x.example/mcp`"`n[evil]")
    Check 'url with a quote refused' (($script:code -eq 1) -and -not (Test-Path (Join-Path $h '.codex')))
    Run-Setup @('-Name', 'bad name', '-Url', $url)
    Check 'name with a space refused' (($script:code -eq 1) -and -not (Test-Path (Join-Path $h '.codex')))
    Run-Setup @('-Name', 'kb', '-Url', 'ftp://x.example/mcp')
    Check 'non https url refused' (($script:code -eq 1) -and -not (Test-Path (Join-Path $h '.codex')))

    # 8. With -NoLogin the command is printed and codex is not called.
    $h = New-Home 'nologin'
    if (Test-Path $log) { Remove-Item $log }
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    Check 'no-login prints the login command' ($script:out.Contains('codex mcp login kb') -and -not (Test-Path $log))
}
finally {
    $env:Path = $realPath
    $env:USERPROFILE = $realProfile
    $env:HOME = $realHome
    $env:CODEX_HOME = $realCodexHome
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
Write-Output "$($script:pass) passed, $($script:failn) failed"
if ($script:failn -ne 0) { exit 1 }
