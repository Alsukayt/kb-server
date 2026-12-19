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
$realLocalAppData = $env:LOCALAPPDATA
$realAppData = $env:APPDATA
try {
    $env:Path = "$bin;$realPath"
    $env:CODEX_HOME = ''

    function New-Home([string]$n) {
        $h = Join-Path $work $n
        if (Test-Path $h) { Remove-Item -Recurse -Force $h }
        New-Item -ItemType Directory -Path $h | Out-Null
        $env:USERPROFILE = $h
        $env:HOME = $h
        # Keep every cache a child PowerShell writes (such as ModuleAnalysisCache) inside the temporary work folder, outside the home.
        $env:LOCALAPPDATA = Join-Path $work 'appdata/Local'
        $env:APPDATA = Join-Path $work 'appdata/Roaming'
        New-Item -ItemType Directory -Force -Path $env:LOCALAPPDATA, $env:APPDATA | Out-Null
        return $h
    }
    function Run-Setup([string[]]$extra) {
        $psi = New-Object Diagnostics.ProcessStartInfo
        $psi.FileName = (Get-Process -Id $PID).Path
        $quoted = @($extra | ForEach-Object { '"' + (($_ -replace '(\\*)"', '$1$1\"') -replace '(\\+)$', '$1$1') + '"' })
        $psi.Arguments = '-NoProfile -ExecutionPolicy Bypass -File "' + $script + '" ' + ($quoted -join ' ')
        $psi.UseShellExecute = $false
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        $psi.CreateNoWindow = $true
        $p = [Diagnostics.Process]::Start($psi)
        $so = $p.StandardOutput.ReadToEndAsync()
        $se = $p.StandardError.ReadToEndAsync()
        if ($p.WaitForExit(90000)) {
            $p.WaitForExit()
            $script:code = $p.ExitCode
        }
        else {
            try { $p.Kill() } catch {}
            $script:code = -1
        }
        $script:out = ''
        try { $script:out = $so.Result + $se.Result } catch {}
    }
    function Same([string]$a, [string]$b) {
        if (-not ((Test-Path -LiteralPath $a) -and (Test-Path -LiteralPath $b))) { return $false }
        return (Get-FileHash -LiteralPath $a).Hash -eq (Get-FileHash -LiteralPath $b).Hash
    }
    function Raw([string]$file) { [IO.File]::ReadAllText($file) }
    function Codex-Files([string]$h) { return ((Get-ChildItem -Force (Join-Path $h '.codex') | ForEach-Object { $_.Name }) -join ' ') }
    function Count-Bytes([string]$file, [byte]$b) { return @([IO.File]::ReadAllBytes($file) | Where-Object { $_ -eq $b }).Count }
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
    function Bad-Url([string]$label, [string]$value) {
        $h = New-Home 'bu'
        Run-Setup @('-Name', 'kb', '-Url', $value)
        Check "url refused: $label" (($script:code -eq 1) -and -not (Test-Path (Join-Path $h '.codex')))
    }
    Bad-Url 'quote' 'https://x.example/mcp"'
    Bad-Url 'line break' "https://x.example/mcp`n[evil]"
    Bad-Url 'tab' "https://x.example/`tmcp"
    Bad-Url 'carriage return' "https://x.example/mcp`r"
    Bad-Url 'control character' "https://x.example/mcp$([char]1)"
    Bad-Url 'backslash' 'https://x.example\mcp'
    Bad-Url 'space' 'https://x.example/m cp'
    Bad-Url 'ftp scheme' 'ftp://x.example/mcp'
    Bad-Url 'http with a user part' 'http://localhost@evil.example/mcp'
    Bad-Url 'http host that starts with 127.0.0.1' 'http://127.0.0.1.evil.com/mcp'
    Bad-Url 'http host that starts with localhost' 'http://localhostx/mcp'
    Bad-Url 'http other host' 'http://example.com/mcp'
    function Bad-Name([string]$label, [string]$value) {
        $h = New-Home 'bn'
        Run-Setup @("-Name:$value", '-Url', $url)
        Check "name refused: $label" (($script:code -eq 1) -and -not (Test-Path (Join-Path $h '.codex')))
    }
    Bad-Name 'space' 'bad name'
    Bad-Name 'leading hyphen' '-x'
    Bad-Name 'leading underscore' '_x'
    Bad-Name 'trailing line break' "kb`n"
    foreach ($u in @('http://localhost:8787/mcp', 'http://127.0.0.1/mcp', 'http://localhost/mcp')) {
        $h = New-Home 'gu'
        Run-Setup @('-Name', 'kb', '-Url', $u, '-DryRun')
        Check "local http url accepted: $u" ($script:code -eq 0)
    }

    # 8. With -NoLogin the command is printed and codex is not called.
    $h = New-Home 'nologin'
    if (Test-Path $log) { Remove-Item $log }
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    Check 'no-login prints the login command' ($script:out.Contains('codex mcp login kb') -and -not (Test-Path $log))

    # 9. Markers that do not pair are refused, and nothing changes.
    function Marker-Case([string]$label, [string]$text) {
        $h = New-Home 'mk'
        $ag = Join-Path $h '.codex/AGENTS.md'
        Write-Text $ag $text
        Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
        Check "markers refused: $label" ($script:code -eq 1)
        Check "markers refused, AGENTS.md as it was: $label" ([IO.File]::ReadAllText($ag) -ceq $text)
        Check "markers refused, nothing else written: $label" ((Codex-Files $h) -eq 'AGENTS.md')
    }
    Marker-Case 'begin without end' "# Mine`n`n<!-- kb-server begin: kb -->`nold`n`nMy text after`n"
    Marker-Case 'end without begin' "# Mine`n<!-- kb-server end: kb -->`nMy text`n"
    Marker-Case 'end before begin' "<!-- kb-server end: kb -->`nx`n<!-- kb-server begin: kb -->`n"
    Marker-Case 'two blocks' "<!-- kb-server begin: kb -->`na`n<!-- kb-server end: kb -->`n<!-- kb-server begin: kb -->`nb`n<!-- kb-server end: kb -->`n"

    # 10. Files that hold only blank lines.
    $h = New-Home 'blank'
    $cfg = Join-Path $h '.codex/config.toml'
    $agents = Join-Path $h '.codex/AGENTS.md'
    Write-Text $cfg "`n`n`n"
    Write-Text $agents "`n`n"
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    Check 'blank only files: exit 0' ($script:code -eq 0)
    Check 'blank only files: entry present' ((Count-In '[mcp_servers.kb]' $cfg) -eq 1)
    Check 'blank only files: block present' ((Count-In 'kb-server begin: kb' $agents) -eq 1)

    # 11. Shapes of config.toml the script does not edit: exit 2, nothing
    # changes, with or without -Replace.
    function Shape-Case([string]$label, [string]$text) {
        $h = New-Home 'sh'
        $cfg = Join-Path $h '.codex/config.toml'
        Write-Text $cfg $text
        Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
        Check "existing entry stops: $label" ($script:code -eq 2)
        Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin', '-Replace')
        Check "replace refused: $label" ($script:code -eq 2)
        Check "config unchanged: $label" ([IO.File]::ReadAllText($cfg) -ceq $text)
        Check "nothing else written: $label" ((Codex-Files $h) -eq 'config.toml')
    }
    $old = 'url = "https://old.example/mcp"'
    Shape-Case 'multi line array' "[mcp_servers.kb]`n$old`nargs = [`n  `"a`",`n]`n`n[next]`nx = 1`n"
    Shape-Case 'array line that starts with a bracket' "[mcp_servers.kb]`n$old`nmatrix = [`n  [1, 2],`n  [3, 4],`n]`n`n[next]`nx = 1`n"
    Shape-Case 'multi line string' "[mcp_servers.kb]`n$old`nnote = `"`"`"`n[next]`n`"`"`"`n"
    Shape-Case 'table with inline entry' "[mcp_servers]`nkb = { url = `"https://old.example/mcp`" }`n"
    Shape-Case 'table with dotted key' "[mcp_servers]`n`"kb`".url = `"https://old.example/mcp`"`n"
    Shape-Case 'dotted key at the top' "mcp_servers.kb.url = `"https://old.example/mcp`"`n[other]`nx = 1`n"
    Shape-Case 'inline mcp_servers at the top' "mcp_servers = { kb = { url = `"https://old.example/mcp`" } }`n"
    Shape-Case 'single quoted header' "[mcp_servers.'kb']`n$old`n"
    Shape-Case 'spaces in the header' "[ mcp_servers.kb ]`n$old`n"
    Shape-Case 'sub table of the entry' "[mcp_servers.kb]`n$old`n`n[mcp_servers.kb.http_headers]`nA = `"b`"`n"
    Shape-Case 'entry twice' "[mcp_servers.kb]`n$old`n`n[mcp_servers.kb]`n$old`n"

    # 12. Replace works in place and keeps what belongs to the next table.
    $h = New-Home 'inplace'
    $cfg = Join-Path $h '.codex/config.toml'
    Write-Text $cfg "model = `"m1`"`n`n[mcp_servers.kb]`n$old`n`n# about the next table`n[next]`nx = 1`n`n[tail]`ny = 2`n"
    $want = "model = `"m1`"`n`n[mcp_servers.kb]`nurl = `"$url`"`n`n# about the next table`n[next]`nx = 1`n`n[tail]`ny = 2`n"
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin', '-Replace')
    Check 'replace in place keeps comments and blanks of the next table' ([IO.File]::ReadAllText($cfg) -ceq $want)

    # 13. Array lines in another table survive an add, byte for byte.
    $h = New-Home 'arrays'
    $cfg = Join-Path $h '.codex/config.toml'
    Write-Text $cfg "[other]`nmatrix = [`n  [1, 2],`n  [3, 4],`n]`n"
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    Check 'add keeps array lines of another table' ([IO.File]::ReadAllText($cfg) -ceq "[other]`nmatrix = [`n  [1, 2],`n  [3, 4],`n]`n`n[mcp_servers.kb]`nurl = `"$url`"`n")

    # 14. A failed write is an error, and nothing is overwritten.
    $h = New-Home 'ro'
    $cfg = Join-Path $h '.codex/config.toml'
    Write-Text $cfg "model = `"m1`"`n"
    Set-ItemProperty -LiteralPath $cfg -Name IsReadOnly -Value $true
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    Check 'failed config write exits 1' ($script:code -eq 1)
    Check 'failed config write does not say Done' (-not $script:out.Contains('Done: added'))
    Check 'failed config write leaves the file' ([IO.File]::ReadAllText($cfg) -ceq "model = `"m1`"`n")
    Set-ItemProperty -LiteralPath $cfg -Name IsReadOnly -Value $false
    $h = New-Home 'roag'
    $agents = Join-Path $h '.codex/AGENTS.md'
    Write-Text $agents "# Mine`n"
    Set-ItemProperty -LiteralPath $agents -Name IsReadOnly -Value $true
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    Check 'failed AGENTS write exits 1' ($script:code -eq 1)
    Check 'failed AGENTS write does not say Done' (-not $script:out.Contains('Done: wrote'))
    Check 'failed AGENTS write leaves the file' ([IO.File]::ReadAllText($agents) -ceq "# Mine`n")
    Set-ItemProperty -LiteralPath $agents -Name IsReadOnly -Value $false

    # 15. TOML keys are case sensitive, so other cases are other entries.
    $h = New-Home 'case'
    $cfg = Join-Path $h '.codex/config.toml'
    Write-Text $cfg "[mcp_servers.KB]`nurl = `"https://other.example/mcp`"`n`n[MCP_SERVERS.kb]`nurl = `"https://third.example/mcp`"`n"
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    Check 'other case is not an existing entry' (($script:code -eq 0) -and ((Count-In '[mcp_servers.kb]' $cfg) -eq 1) -and (Has $cfg 'https://other.example/mcp') -and (Has $cfg 'https://third.example/mcp'))

    # 16. Line endings: a CRLF file stays CRLF and a rerun changes nothing.
    $h = New-Home 'crlf'
    $cfg = Join-Path $h '.codex/config.toml'
    $agents = Join-Path $h '.codex/AGENTS.md'
    Write-Text $cfg "model = `"m1`"`r`n`r`n[profiles.a]`r`nx = 1`r`n"
    Write-Text $agents "# Mine`r`n`r`nBe brief.`r`n"
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    Check 'CRLF config stays CRLF' (((Count-Bytes $cfg 13) -gt 0) -and ((Count-Bytes $cfg 13) -eq (Count-Bytes $cfg 10)))
    Check 'CRLF AGENTS.md stays CRLF' (((Count-Bytes $agents 13) -gt 0) -and ((Count-Bytes $agents 13) -eq (Count-Bytes $agents 10)))
    Check 'CRLF entry present' ((Count-In '[mcp_servers.kb]' $cfg) -eq 1)
    $before = Snapshot $h
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    Check 'CRLF rerun exits 0' ($script:code -eq 0)
    Check 'CRLF rerun changes nothing' ($before -eq (Snapshot $h))
    Check 'CRLF rerun keeps one block' ((Count-In 'kb-server begin: kb' $agents) -eq 1)
    Run-Setup @('-Name', 'kb', '-Url', 'https://second.example/mcp', '-NoLogin', '-Replace')
    Check 'CRLF replace stays CRLF' (((Count-Bytes $cfg 13) -eq (Count-Bytes $cfg 10)) -and (Has $cfg 'second.example'))

    # 17. A block in the middle of AGENTS.md is replaced where it is.
    $h = New-Home 'mid'
    $agents = Join-Path $h '.codex/AGENTS.md'
    Write-Text $agents "# Top`n`n<!-- kb-server begin: kb -->`nold text`n<!-- kb-server end: kb -->`n`n# Bottom`nmore`n"
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    $t = [IO.File]::ReadAllText($agents)
    Check 'block replaced in place' (($t.IndexOf('kb-server begin: kb') -ge 0) -and ($t.IndexOf('kb-server begin: kb') -lt $t.IndexOf('# Bottom')) -and -not $t.Contains('old text') -and ((Count-In 'kb-server begin: kb' $agents) -eq 1) -and $t.Contains("more`n"))
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    Check 'rerun leaves the block where it is' ([IO.File]::ReadAllText($agents) -ceq $t)

    # 18. A backup is a byte for byte copy, and never overwrites an older one.
    $h = New-Home 'bak'
    $cfg = Join-Path $h '.codex/config.toml'
    $agents = Join-Path $h '.codex/AGENTS.md'
    Write-Text $cfg "model = `"m1`"`n"
    Write-Text $agents "# Mine`n"
    Copy-Item $cfg (Join-Path $work 'bak.cfg')
    Copy-Item $agents (Join-Path $work 'bak.ag')
    $env:KB_SETUP_STAMP = 'fixed'
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    Check 'config backup is byte identical' (Same "$cfg.bak-fixed" (Join-Path $work 'bak.cfg'))
    Check 'AGENTS backup is byte identical' (Same "$agents.bak-fixed" (Join-Path $work 'bak.ag'))
    Run-Setup @('-Name', 'kb', '-Url', 'https://second.example/mcp', '-NoLogin', '-Replace')
    $env:KB_SETUP_STAMP = ''
    Check 'second backup in the same second keeps the first' ((Same "$cfg.bak-fixed" (Join-Path $work 'bak.cfg')) -and (@(Get-ChildItem (Join-Path $h '.codex') | Where-Object { $_.Name -like 'config.toml.bak-*' }).Count -eq 2))

    # 19. No byte order mark in what the script writes.
    $h = New-Home 'bom'
    $cfg = Join-Path $h '.codex/config.toml'
    $agents = Join-Path $h '.codex/AGENTS.md'
    Run-Setup @('-Name', 'kb', '-Url', $url, '-NoLogin')
    $bc = [IO.File]::ReadAllBytes($cfg)
    $ba = [IO.File]::ReadAllBytes($agents)
    Check 'config.toml has no byte order mark' (($bc.Length -gt 3) -and -not (($bc[0] -eq 239) -and ($bc[1] -eq 187) -and ($bc[2] -eq 191)))
    Check 'AGENTS.md has no byte order mark' (($ba.Length -gt 3) -and -not (($ba[0] -eq 239) -and ($ba[1] -eq 187) -and ($ba[2] -eq 191)))
}
finally {
    $env:KB_SETUP_STAMP = ''
    $env:Path = $realPath
    $env:USERPROFILE = $realProfile
    $env:HOME = $realHome
    $env:CODEX_HOME = $realCodexHome
    $env:LOCALAPPDATA = $realLocalAppData
    $env:APPDATA = $realAppData
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
Write-Output "$($script:pass) passed, $($script:failn) failed"
if ($script:failn -ne 0) { exit 1 }
