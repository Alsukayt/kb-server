# Self test for the check scripts. Each scenario builds a broken copy of the
# repository in a temporary folder, runs the real script there and asserts the
# expected outcome. The real files are never edited. Prints one PASS or FAIL
# line per scenario and a total. Exits 1 on any FAIL.
$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
$root = Split-Path -Parent $PSScriptRoot
# A folder inside the target folder in use, as a full path because the
# scenarios run in other folders.
$inUse = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
$oldTarget = $env:CARGO_TARGET_DIR
$env:CARGO_TARGET_DIR = [System.IO.Path]::GetFullPath([System.IO.Path]::Combine($root, $inUse, 'selftest'))
New-Item -ItemType Directory -Force $env:CARGO_TARGET_DIR | Out-Null
# The scenarios must not depend on how full this drive is. The disk check has
# scenarios of its own, which set their own limits.
$env:KB_DISK_MIN_FREE_GB = '0'; $env:KB_TARGET_MAX_GB = '1000'
$work = Join-Path ([System.IO.Path]::GetTempPath()) ("kbselftest" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force $work | Out-Null
$script:pass = 0
$script:failn = 0
$script:out = ''
$script:code = 0
$utf8 = New-Object System.Text.UTF8Encoding $false
$em = [string][char]0x2014
$emoji = [char]::ConvertFromUtf32(0x1F600)

function Write-Text([string]$path, [string]$text) {
    [System.IO.File]::WriteAllText($path, $text, $utf8)
}
function Add-Text([string]$path, [string]$text) {
    [System.IO.File]::AppendAllText($path, $text, $utf8)
}
function New-Copy([string]$name) {
    $d = Join-Path $work $name
    New-Item -ItemType Directory -Force $d | Out-Null
    Push-Location $root
    $files = git ls-files --cached --others --exclude-standard
    Pop-Location
    foreach ($f in $files) {
        $src = Join-Path $root $f
        if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { continue }
        $dst = Join-Path $d $f
        New-Item -ItemType Directory -Force (Split-Path -Parent $dst) | Out-Null
        Copy-Item -LiteralPath $src -Destination $dst
    }
    Push-Location $d
    git init -q 2>&1 | Out-Null
    Pop-Location
    return $d
}
function Get-Fake([string]$name) {
    $p = Join-Path $work "fake\$name"
    New-Item -ItemType Directory -Force "$p\src" | Out-Null
    Write-Text "$p\Cargo.toml" "[package]`nname = `"$name`"`nversion = `"0.0.1`"`nedition = `"2024`"`n"
    Write-Text "$p\src\lib.rs" ''
    return ($p -replace '\\', '/')
}
function Invoke-Script([string]$d, [string]$script) {
    Push-Location $d
    $script:out = (& powershell -NoProfile -ExecutionPolicy Bypass -File "scripts\$script" 2>&1 | ForEach-Object { "$_" }) -join "`n"
    $script:code = $LASTEXITCODE
    Pop-Location
}
function Test-Case([string]$name, [bool]$ok) {
    if ($ok) { Write-Output "PASS $name"; $script:pass++ } else { Write-Output "FAIL $name"; $script:failn++ }
}
function Test-FailedWith([string]$text) { return ($script:code -ne 0 -and $script:out.Contains($text)) }
function Test-OkWith([string]$text) { return ($script:code -eq 0 -and $script:out.Contains($text)) }

try {
    # Core dependency scenarios.
    $wb = Get-Fake 'wasm-bindgen'; $tk = Get-Fake 'tokio'; $rq = Get-Fake 'reqwest'
    $swb = Get-Fake 'serde-wasm-bindgen'; $sd = Get-Fake 'serde'; $sh = Get-Fake 'hkdf'; $ag = Get-Fake 'chacha20poly1305'

    $d = New-Copy 'deps-target'
    Add-Text "$d\src\core\Cargo.toml" "`n[target.'cfg(target_arch = `"wasm32`")'.dependencies.wasm-bindgen]`npath = `"$wb`"`n"
    Invoke-Script $d 'core-deps.ps1'
    Test-Case 'core deps: target specific dependency fails' (Test-FailedWith 'wasm-bindgen')

    $d = New-Copy 'deps-optional'
    Add-Text "$d\src\core\Cargo.toml" "`n[dependencies.tokio]`npath = `"$tk`"`noptional = true`n"
    Invoke-Script $d 'core-deps.ps1'
    Test-Case 'core deps: optional dependency fails' (Test-FailedWith 'tokio')

    $d = New-Copy 'deps-build'
    Add-Text "$d\src\core\Cargo.toml" "`n[build-dependencies.reqwest]`npath = `"$rq`"`n"
    Write-Text "$d\src\core\build.rs" "fn main() {}`n"
    Invoke-Script $d 'core-deps.ps1'
    Test-Case 'core deps: build dependency fails' (Test-FailedWith 'reqwest')

    $d = New-Copy 'deps-substring'
    Add-Text "$d\src\core\Cargo.toml" "`n[dependencies.serde-wasm-bindgen]`npath = `"$swb`"`n"
    Invoke-Script $d 'core-deps.ps1'
    Test-Case 'core deps: banned word inside a name fails' (Test-FailedWith 'serde-wasm-bindgen')

    $d = New-Copy 'deps-allowed'
    Add-Text "$d\src\core\Cargo.toml" "`n[dependencies.serde]`npath = `"$sd`"`n[dependencies.hkdf]`npath = `"$sh`"`n[dependencies.chacha20poly1305]`npath = `"$ag`"`n"
    Invoke-Script $d 'core-deps.ps1'
    Test-Case 'core deps: serde, hkdf and chacha20poly1305 are allowed' (Test-OkWith 'no platform')

    $d = New-Copy 'deps-member'
    New-Item -ItemType Directory -Force "$d\src\extra\src" | Out-Null
    Write-Text "$d\src\extra\Cargo.toml" "[package]`nname = `"kb-wasm-util`"`nversion = `"0.0.1`"`nedition = `"2024`"`n"
    Write-Text "$d\src\extra\src\lib.rs" ''
    $rootToml = [System.IO.File]::ReadAllText("$d\Cargo.toml").Replace('"src/core",', "`"src/core`",`n    `"src/extra`",")
    Write-Text "$d\Cargo.toml" $rootToml
    Add-Text "$d\src\core\Cargo.toml" "`n[dependencies.kb-wasm-util]`npath = `"../extra`"`n"
    Invoke-Script $d 'core-deps.ps1'
    Test-Case 'core deps: a workspace crate is never banned' (Test-OkWith 'no platform')

    $d = New-Copy 'deps-clean'
    Invoke-Script $d 'core-deps.ps1'
    Test-Case 'core deps: the clean tree passes' (Test-OkWith 'no platform')

    # Guard harness scenarios, all on one copy with a feature g in kb-core.
    $g = New-Copy 'guards'
    Write-Text "$g\src\core\Cargo.toml" @'
[package]
name = "kb-core"
version.workspace = true
edition.workspace = true
license.workspace = true
rust-version.workspace = true

[features]
# Other workspace crates ask kb-core for this feature, as the GitHub
# adapter does for its tests. The fake must offer it to resolve.
test-support = []
rust-cipher = []
g = []

[dependencies]

[lints]
workspace = true
'@
    Write-Text "$g\src\core\src\lib.rs" @'
//! Self test crate.
#[cfg(test)]
mod other {
    #[test]
    fn my_guard() {
        assert!(!cfg!(feature = "g"));
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn real_guard() {
        assert!(!cfg!(feature = "g"));
    }
    #[test]
    fn noop() {}
}
'@
    function Invoke-Guards([string]$content) {
        Write-Text "$g\scripts\guards.txt" $content
        Invoke-Script $g 'remove-guards.ps1'
    }
    Invoke-Guards ''
    Test-Case 'guards: an empty file fails' (Test-FailedWith 'NO GUARDS')
    Invoke-Guards "# only a comment`n`n# another`n"
    Test-Case 'guards: only comments fails' (Test-FailedWith 'NO GUARDS')
    Invoke-Guards "# c`nallow-empty`n"
    Test-Case 'guards: allow-empty alone passes' (Test-OkWith '0 guards')
    Invoke-Guards "allow-empty`nkb-core g real_guard`n"
    Test-Case 'guards: allow-empty with a guard still runs it' (Test-OkWith 'noticed: kb-core g (real_guard)')
    Invoke-Guards "allow-empty`nkb-core g noop`n"
    Test-Case 'guards: allow-empty with an unnoticed guard fails' (Test-FailedWith 'NOT NOTICED')
    Invoke-Guards 'kb-core g noop'
    Test-Case 'guards: last line without newline is checked' (Test-FailedWith 'NOT NOTICED')
    Invoke-Guards 'kb-core g real_guard'
    Test-Case 'guards: last line without newline can be noticed' (Test-OkWith 'noticed')
    Invoke-Guards "kb-core g`n"
    Test-Case 'guards: a line with two fields fails' (Test-FailedWith 'BAD LINE')
    Invoke-Guards "kb-core g guard`n"
    Test-Case 'guards: guard does not match other::my_guard' (Test-FailedWith 'NOT NOTICED')
    Invoke-Guards "kb-core g my_guard`n"
    Test-Case 'guards: a module prefixed test is noticed' (Test-OkWith 'noticed')
    Invoke-Guards "kb-core g real_guard`r`n"
    Test-Case 'guards: a CRLF line is read' (Test-OkWith 'noticed')

    # A fake cargo prints a canned run: parallel tests can split the line
    # "test x ... FAILED" with other output, so only the summary is reliable.
    $fc = Join-Path $work 'fakecargo'
    New-Item -ItemType Directory -Force $fc | Out-Null
    Write-Text "$fc\cargo.ps1" @'
if ($args -contains '--features') { Get-Content -LiteralPath $env:FAKE_CARGO_OUT; exit 101 }
exit 0
'@
    function Invoke-FakeGuards([string]$line, [string]$canned) {
        Write-Text "$g\scripts\guards.txt" "$line`n"
        Write-Text "$fc\out.txt" $canned
        $env:KB_GUARDS_CARGO = "$fc\cargo.ps1"; $env:FAKE_CARGO_OUT = "$fc\out.txt"
        try { Invoke-Script $g 'remove-guards.ps1' } finally { Remove-Item Env:KB_GUARDS_CARGO, Env:FAKE_CARGO_OUT }
    }
    $splitHead = "running 3 tests`ntest tests::split_guard ... test tests::noop ... ok`nthread 'tests::split_guard' panicked at src/lib.rs:9:9:`n`0noise`nFAILED`n"
    Invoke-FakeGuards 'kb-core g split_guard' ($splitHead + "`nfailures:`n`n---- tests::split_guard stdout ----`nnoise`n`nfailures:`n    tests::split_guard`n`ntest result: FAILED. 1 passed; 1 failed`n")
    Test-Case 'guards: a split FAILED line is noticed from the summary' (Test-OkWith 'noticed: kb-core g (split_guard)')
    Invoke-FakeGuards 'kb-core g split_guard' "running 2 tests`ntest other::my_split_guard ... FAILED`n`nfailures:`n    other::my_split_guard`n`ntest result: FAILED. 0 passed; 1 failed`n"
    Test-Case 'guards: a summary naming only other::my_split_guard is not noticed' (Test-FailedWith 'NOT NOTICED')

    # Shards of the guard removal. A fake cargo names the feature as the
    # failing test, so each guard line "kb-core gN gN" is noticed when run.
    $sc = Join-Path $work 'shardcargo'
    New-Item -ItemType Directory -Force $sc | Out-Null
    Write-Text "$sc\cargo.ps1" @'
$i = [array]::IndexOf($args, '--features')
if ($i -ge 0) { "failures:"; "    tests::$($args[$i + 1])"; exit 101 }
exit 0
'@
    $seven = "kb-core g0 g0`n# c`nkb-core g1 g1`n`nkb-core g2 g2`nkb-core g3 g3`nkb-core g4 g4`nkb-core g5 g5`nkb-core g6 g6`n"
    function Invoke-Shard([string]$content, [string]$shard, [string]$shards) {
        Write-Text "$g\scripts\guards.txt" $content
        $env:KB_GUARDS_CARGO = "$sc\cargo.ps1"
        if ($shard -ne '') { $env:KB_GUARD_SHARD = $shard }
        if ($shards -ne '') { $env:KB_GUARD_SHARDS = $shards }
        try { Invoke-Script $g 'remove-guards.ps1' }
        finally { Remove-Item Env:KB_GUARDS_CARGO, Env:KB_GUARD_SHARD, Env:KB_GUARD_SHARDS -ErrorAction SilentlyContinue }
    }
    function Get-Noticed {
        $n = foreach ($l in ($script:out -split "`n")) { if ($l -match '^noticed: .*\((g\d+)\)') { $Matches[1] } }
        return (@($n) -join ' ')
    }
    Invoke-Shard $seven '1' '3'
    Test-Case 'guards: shard 1 of 3 runs exactly its lines' (($script:code -eq 0) -and ((Get-Noticed) -eq 'g1 g4') -and $script:out.Contains('shard 1 of 3') -and $script:out.Contains('2 guards'))
    $all = @()
    foreach ($i in 0, 1, 2) { Invoke-Shard $seven "$i" '3'; $all += (Get-Noticed) -split ' ' }
    Test-Case 'guards: all shards together cover every line exactly once' ((($all | Sort-Object) -join ' ') -eq 'g0 g1 g2 g3 g4 g5 g6')
    Invoke-Shard $seven '' ''
    Test-Case 'guards: no shard variables runs every line' (($script:code -eq 0) -and ((Get-Noticed) -eq 'g0 g1 g2 g3 g4 g5 g6') -and $script:out.Contains('shard 0 of 1'))
    foreach ($pair in @(@('3', '3'), @('5', '3'), @('x', '3'), @('-1', '3'), @('0', '0'), @('0', 'abc'), @('0', '-2'), @('1.5', '3'))) {
        Invoke-Shard $seven $pair[0] $pair[1]
        Test-Case "guards: shard $($pair[0]) of $($pair[1]) is refused" (Test-FailedWith 'BAD SHARD')
    }
    Invoke-Shard $seven '1' ''
    Test-Case 'guards: a shard without a count is refused' (Test-FailedWith 'BAD SHARD')
    Test-Case 'guards: a refused shard runs no guard' ((Get-Noticed) -eq '')
    Invoke-Shard '' '1' '2'
    Test-Case 'guards: NO GUARDS applies to the whole file in a shard' (Test-FailedWith 'NO GUARDS')
    Invoke-Shard "kb-core g0 g0`n" '1' '2'
    Test-Case 'guards: a shard with no lines passes when the file has guards' ((Test-OkWith '0 guards') -and -not $script:out.Contains('NO GUARDS'))
    Invoke-Shard "kb-core g0 g0`nkb-core g1`n" '1' '2'
    Test-Case 'guards: a bad line fails every shard' (Test-FailedWith 'BAD LINE')

    # The build folder of the guard removal. This fake cargo records how it
    # was called, leaves a file in the target folder as a build would, and
    # throws or waits when a scenario asks it to.
    $bc = Join-Path $work 'buildcargo'
    New-Item -ItemType Directory -Force $bc | Out-Null
    Write-Text "$bc\cargo.ps1" @'
[System.IO.File]::AppendAllText($env:REC, "incremental=$($env:CARGO_INCREMENTAL) target=$($env:CARGO_TARGET_DIR) $args`n")
New-Item -ItemType Directory -Force "$($env:CARGO_TARGET_DIR)\debug" | Out-Null
[System.IO.File]::WriteAllText("$($env:CARGO_TARGET_DIR)\debug\built", 'x')
if ($env:FAKE_CARGO_DO -eq 'throw') { throw 'fake cargo stops the script' }
if ($env:FAKE_CARGO_DO -eq 'wait') { Start-Sleep -Seconds 60 }
$i = [array]::IndexOf($args, '--features')
if ($i -ge 0) { "failures:"; "    tests::$($args[$i + 1])"; exit 101 }
exit 0
'@
    $bt = Join-Path $work 'bt'; $gr = Join-Path $bt 'guard-removal'; $rec = Join-Path $work 'rec.txt'
    $two = "kb-core g0 g0`nkb-keys g1 g1`n"
    $marker = '.kb-guard-removal'
    function Invoke-With([hashtable]$vars, [scriptblock]$cmd) { # sets variables for one call, then puts them back
        $old = @{}
        foreach ($k in $vars.Keys) { $old[$k] = [Environment]::GetEnvironmentVariable($k); [Environment]::SetEnvironmentVariable($k, $vars[$k]) }
        try { & $cmd } finally { foreach ($k in $old.Keys) { [Environment]::SetEnvironmentVariable($k, $old[$k]) } }
    }
    function Invoke-File([string]$d, [string]$script, [string[]]$params) {
        Push-Location $d
        $script:out = (& powershell -NoProfile -ExecutionPolicy Bypass -File "scripts\$script" @params 2>&1 | ForEach-Object { "$_" }) -join "`n"
        $script:code = $LASTEXITCODE
        Pop-Location
    }
    function Get-BuildEnv([hashtable]$vars) {
        $all = @{ KB_GUARDS_CARGO = "$bc\cargo.ps1"; REC = $rec; CARGO_TARGET_DIR = $bt; GITHUB_ACTIONS = $null; KB_GUARD_SHARD = $null; KB_GUARD_SHARDS = $null; KB_GUARD_TARGET_DIR = $null; KB_GUARD_KEEP = $null }
        foreach ($k in $vars.Keys) { $all[$k] = $vars[$k] }
        return $all
    }
    function Invoke-Build([string]$content, [hashtable]$vars, [string[]]$params = @()) {
        Write-Text $rec ''; New-Item -ItemType Directory -Force $bt | Out-Null
        Write-Text "$g\scripts\guards.txt" $content
        Invoke-With (Get-BuildEnv $vars) { Invoke-File $g 'remove-guards.ps1' $params }
    }
    function Get-Calls { return @([System.IO.File]::ReadAllLines($rec) | Where-Object { $_ }) }
    function Test-BuiltIn([string]$folder) { # every call used this folder
        $c = @(Get-Calls)
        return ($c.Count -gt 0) -and (@($c | Where-Object { -not $_.Contains("target=$folder ") }).Count -eq 0)
    }
    function Test-NoBuild { return (@(Get-Calls).Count -eq 0) }

    Invoke-Build $two @{ CARGO_INCREMENTAL = '1' }
    $calls = @(Get-Calls)
    Test-Case 'guard build: every cargo call has CARGO_INCREMENTAL=0' (($script:code -eq 0) -and ($calls.Count -gt 0) -and (@($calls | Where-Object { -not $_.StartsWith('incremental=0 ') }).Count -eq 0))
    Test-Case 'guard build: runs in guard-removal inside the target folder and removes it' (($script:code -eq 0) -and (Test-BuiltIn $gr) -and -not (Test-Path $gr) -and (Test-Path $bt))
    Invoke-Build "kb-core g0 other`n" @{}
    Test-Case 'guard build: the folder is removed after a failed run' ((Test-FailedWith 'NOT NOTICED') -and (Test-BuiltIn $gr) -and -not (Test-Path $gr))
    Invoke-Build $two @{ KB_GUARD_TARGET_DIR = "$work\elsewhere" }
    Test-Case 'guard build: KB_GUARD_TARGET_DIR names another folder, removed too' (($script:code -eq 0) -and (Test-BuiltIn "$work\elsewhere") -and -not (Test-Path "$work\elsewhere"))
    Invoke-Build $two @{ FAKE_CARGO_DO = 'throw' }
    Test-Case 'guard build: the folder is removed when an error ends the run' (($script:code -ne 0) -and (@(Get-Calls).Count -eq 1) -and (Test-BuiltIn $gr) -and -not (Test-Path $gr))

    # Stop() on a running pipeline is what Ctrl+C does. A child process runs
    # the script, waits for the first build, stops it and reports.
    Write-Text "$work\stop.ps1" @'
param([string]$script)
$ps = [powershell]::Create()
[void]$ps.AddScript("& '$script'")
$run = $ps.BeginInvoke()
$built = Join-Path $env:CARGO_TARGET_DIR 'guard-removal\debug\built'
for ($i = 0; $i -lt 150 -and -not (Test-Path $built); $i++) { Start-Sleep -Milliseconds 200 }
"built before stop: $(Test-Path $built)"
$ps.Stop()
"target after stop: $env:CARGO_TARGET_DIR"
'@
    Write-Text $rec ''
    Invoke-With (Get-BuildEnv @{ FAKE_CARGO_DO = 'wait' }) {
        $script:out = (& powershell -NoProfile -ExecutionPolicy Bypass -File "$work\stop.ps1" "$g\scripts\remove-guards.ps1" 2>&1 | ForEach-Object { "$_" }) -join "`n"
    }
    Test-Case 'guard build: the folder is removed when the run is stopped' ($script:out.Contains('built before stop: True') -and (@(Get-Calls).Count -eq 1) -and -not (Test-Path $gr))
    Test-Case 'guard build: a stopped run puts CARGO_TARGET_DIR back' ($script:out.Contains('built before stop: True') -and $script:out.Contains("target after stop: $bt") -and -not $script:out.Contains('guard-removal'))

    New-Item -ItemType Directory -Force $gr | Out-Null; Write-Text "$gr\keep.txt" 'keep'
    Invoke-Build $two @{}
    Test-Case 'guard build: a folder without the marker is refused and kept' ((Test-FailedWith 'GUARD FOLDER REFUSED') -and (Test-NoBuild) -and (Test-Path "$gr\keep.txt"))
    New-Item -ItemType Directory -Force $gr | Out-Null; Write-Text "$gr\keep.txt" 'keep'; Write-Text "$gr\$marker" "something else`n"
    Invoke-Build $two @{}
    Test-Case 'guard build: a folder with a marker of other content is refused and kept' ((Test-FailedWith 'GUARD FOLDER REFUSED') -and (Test-NoBuild) -and (Test-Path "$gr\keep.txt"))
    Remove-Item -Recurse -Force -LiteralPath $gr -ErrorAction SilentlyContinue; New-Item -ItemType Directory -Force $gr | Out-Null
    Invoke-Build $two @{}
    Test-Case 'guard build: an empty folder it did not make is refused and kept' ((Test-FailedWith 'GUARD FOLDER REFUSED') -and (Test-NoBuild) -and (Test-Path $gr))
    Remove-Item -Recurse -Force -LiteralPath $gr -ErrorAction SilentlyContinue
    Invoke-Build $two @{ KB_GUARD_TARGET_DIR = $bt }
    Test-Case 'guard build: the target folder in use is refused as the guard folder' ((Test-FailedWith 'GUARD FOLDER REFUSED') -and (Test-NoBuild) -and (Test-Path $bt))
    New-Item -ItemType Directory -Force $gr | Out-Null; Write-Text "$gr\old.txt" 'old'; Write-Text "$gr\$marker" "made by scripts/remove-guards`n"
    Invoke-Build $two @{}
    Test-Case 'guard build: a marked folder left by a killed run is cleaned and reused' (($script:code -eq 0) -and (Test-BuiltIn $gr) -and -not (Test-Path $gr))
    Remove-Item -Recurse -Force -LiteralPath $gr -ErrorAction SilentlyContinue

    Invoke-Build $two @{ KB_GUARD_KEEP = '1' }
    Test-Case 'guard build: KB_GUARD_KEEP is refused outside CI' ((Test-FailedWith 'KB_GUARD_KEEP') -and (Test-NoBuild))
    Invoke-Build $two @{ KB_GUARD_KEEP = '1'; GITHUB_ACTIONS = 'true' }
    Test-Case 'guard build: KB_GUARD_KEEP in CI builds in the cached target folder and keeps it' (($script:code -eq 0) -and (Test-BuiltIn $bt) -and (Test-Path "$bt\debug\built"))

    # The guard lines of one crate only.
    Invoke-Build $two @{} @('-Crate', 'kb-keys')
    Test-Case 'guards: -Crate runs only that crate and says the run is partial' (($script:code -eq 0) -and ((Get-Noticed) -eq 'g1') -and $script:out.Contains('PARTIAL RUN') -and $script:out.Contains('1 of 2 guards'))
    Invoke-Build $two @{} @('-Crate', 'kb-nothing')
    Test-Case 'guards: -Crate with a crate that has no line fails' ((Test-FailedWith 'NO GUARDS') -and (Test-NoBuild))
    Invoke-Build $two @{} @('-Crat3', 'kb-core')
    Test-Case 'guards: an unknown argument is refused' (($script:code -ne 0) -and (Test-NoBuild))
    Invoke-Build $two @{}
    Test-Case 'guards: a full run does not say it is partial' (($script:code -eq 0) -and ((Get-Noticed) -eq 'g0 g1') -and -not $script:out.Contains('PARTIAL RUN'))

    # The disk check. Limits no drive meets, or that any file breaks, stand
    # in for a full drive and a large folder.
    $full = Join-Path $work 'full'; New-Item -ItemType Directory -Force $full | Out-Null
    [System.IO.File]::WriteAllBytes("$full\file", (New-Object byte[] 200000))
    function Invoke-Disk($free, $max, [string[]]$params, [hashtable]$more = @{}) {
        $vars = @{ KB_DISK_MIN_FREE_GB = $free; KB_TARGET_MAX_GB = $max }
        foreach ($k in $more.Keys) { $vars[$k] = $more[$k] }
        Invoke-With $vars { Invoke-File $g 'disk-check.ps1' $params }
    }
    Invoke-Disk '0' '1' @($full)
    Test-Case 'disk check: enough space and a small folder pass' (Test-OkWith 'disk:')
    Invoke-Disk '999999' $null @($full)
    Test-Case 'disk check: a drive under the free limit is refused' (Test-FailedWith 'DISK REFUSED: the drive')
    Invoke-Disk '0' '0' @($full)
    Test-Case 'disk check: a folder over the size limit is refused' (Test-FailedWith 'DISK REFUSED: the folder')
    Invoke-Disk '0' '0' @("$work\not\there\yet")
    Test-Case 'disk check: a folder that does not exist yet passes' (Test-OkWith 'disk:')
    Invoke-Disk $null $null @($full)
    Test-Case 'disk check: the default limits are 50 GB free and 20 GB' ($script:out.Contains('need 50') -and $script:out.Contains('limit 20'))
    Invoke-Disk '0' '0' @() @{ CARGO_TARGET_DIR = $full }
    Test-Case 'disk check: without an argument it reads CARGO_TARGET_DIR' (Test-FailedWith 'DISK REFUSED: the folder')
    foreach ($v in 'x', '-1', '1.5') {
        Invoke-Disk $v $null @($full)
        Test-Case "disk check: a free limit of $v is refused" (Test-FailedWith 'BAD DISK LIMIT')
        Invoke-Disk $null $v @($full)
        Test-Case "disk check: a size limit of $v is refused" (Test-FailedWith 'BAD DISK LIMIT')
    }
    Invoke-Build $two @{ KB_DISK_MIN_FREE_GB = '999999' }
    Test-Case 'guards: the disk check runs before any build' ((Test-FailedWith 'DISK REFUSED') -and (Test-NoBuild) -and -not (Test-Path $gr))

    # check.ps1 can skip the guard step only where the guard jobs run
    # elsewhere, which is CI. The copy keeps only the steps that do not call
    # cargo, and the other scripts are stubs, so it never runs the real checks.
    $sk = New-Copy 'skipcheck'
    $kept = [System.IO.File]::ReadAllLines("$root\scripts\check.ps1") | Where-Object { $_ -notmatch 'cargo' }
    Write-Text "$sk\scripts\check.ps1" (($kept -join "`n") + "`n")
    foreach ($n in 'core-deps', 'remove-guards', 'docs-style', 'selftest') { Write-Text "$sk\scripts\$n.ps1" "exit 0`n" }
    function Invoke-Skip([hashtable]$vars) {
        Remove-Item Env:GITHUB_ACTIONS, Env:KB_SKIP_GUARDS -ErrorAction SilentlyContinue
        foreach ($k in $vars.Keys) { Set-Item "Env:$k" $vars[$k] }
        try { Invoke-Script $sk 'check.ps1' }
        finally { Remove-Item Env:GITHUB_ACTIONS, Env:KB_SKIP_GUARDS -ErrorAction SilentlyContinue }
    }
    Invoke-Skip @{}
    Test-Case 'check.ps1: the guard step runs by default' (Test-OkWith 'PASS guard removal')
    Invoke-Skip @{ KB_SKIP_GUARDS = '1' }
    Test-Case 'check.ps1: KB_SKIP_GUARDS is refused outside CI and runs nothing' ((Test-FailedWith 'KB_SKIP_GUARDS') -and -not $script:out.Contains('PASS '))
    Invoke-Skip @{ KB_SKIP_GUARDS = '1'; GITHUB_ACTIONS = 'true' }
    Test-Case 'check.ps1: KB_SKIP_GUARDS in CI skips only the guard step' ((Test-OkWith 'SKIP guard removal') -and $script:out.Contains('PASS docs style') -and -not $script:out.Contains('PASS guard removal'))
    Invoke-Skip @{ GITHUB_ACTIONS = 'true' }
    Test-Case 'check.ps1: CI without KB_SKIP_GUARDS still runs the guards' (Test-OkWith 'PASS guard removal')
    Invoke-With @{ KB_DISK_MIN_FREE_GB = '999999' } { Invoke-Skip @{} }
    Test-Case 'check.ps1: the disk check stops it before any step' ((Test-FailedWith 'DISK REFUSED') -and -not $script:out.Contains('PASS '))

    # Docs style scenarios.
    $d = New-Copy 'style-rs'
    Add-Text "$d\src\core\src\lib.rs" "// a $em b`n"
    Invoke-Script $d 'docs-style.ps1'
    Test-Case 'docs style: an em dash in a .rs file fails' (Test-FailedWith 'lib.rs')
    $d = New-Copy 'style-emoji'
    Add-Text "$d\README.md" "hello $emoji`n"
    Invoke-Script $d 'docs-style.ps1'
    Test-Case 'docs style: an emoji in a .md file fails' (Test-FailedWith 'README.md')
    $d = New-Copy 'style-yml'
    Add-Text "$d\.github\workflows\ci.yml" "# a $em b`n"
    Invoke-Script $d 'docs-style.ps1'
    Test-Case 'docs style: an em dash in a .yml file fails' (Test-FailedWith 'ci.yml')
    $d = New-Copy 'style-clean'
    Invoke-Script $d 'docs-style.ps1'
    Test-Case 'docs style: the clean tree passes' (Test-OkWith 'docs style ok')

    # check.ps1 step handling: dot source the step library and run steps.
    $lib = Join-Path $root 'scripts\step-lib.ps1'
    $stepOk = $false; $stepLeak = $false; $stepThrow = $false
    if (Test-Path -LiteralPath $lib) {
        $sd2 = Join-Path $work 'steps'; New-Item -ItemType Directory -Force $sd2 | Out-Null
        Write-Text "$sd2\boom.ps1" "cargo --version | Out-Null`nthrow 'boom'`n"
        Write-Text "$sd2\leak.ps1" "Write-Output 'fine'`n"
        $log = Join-Path $sd2 'step.log'
        $res = & powershell -NoProfile -ExecutionPolicy Bypass -Command @"
. '$lib'
Initialize-Steps '$log'
Invoke-Step 'boom' { & '$sd2\boom.ps1' }
cmd /c exit 3
Invoke-Step 'leak' { & '$sd2\leak.ps1' }
Invoke-Step 'native' { cmd /c exit 2 }
Write-Output "FAILCOUNT=`$(`$global:KbStepFail)"
"@ 2>&1 | ForEach-Object { "$_" }
        $txt = $res -join "`n"
        $stepThrow = $txt.Contains('FAIL boom')
        $stepLeak = $txt.Contains('PASS leak')
        $stepOk = $txt.Contains('FAIL native') -and $txt.Contains('FAILCOUNT=2')
    }
    Test-Case 'check.ps1: a step that throws after a native success is FAIL' $stepThrow
    Test-Case 'check.ps1: a stale exit code does not fail a later step' $stepLeak
    Test-Case 'check.ps1: a non zero native exit is FAIL and counted' $stepOk

    # Release gate: a break_ feature compiles only under cargo test --lib,
    # whatever the profile and its debug assertions.
    $gate = 'guard removal harness only'
    Push-Location $root
    $o = (& cargo build -p kb-core --features break_path_length 2>&1 | ForEach-Object { "$_" }) -join "`n"; $c = $LASTEXITCODE
    Test-Case 'release gate: a dev build with a break_ feature fails' (($c -ne 0) -and $o.Contains($gate))
    $o = (& cargo build --release -p kb-core --features break_path_length 2>&1 | ForEach-Object { "$_" }) -join "`n"; $c = $LASTEXITCODE
    Test-Case 'release gate: a release build with a break_ feature fails' (($c -ne 0) -and $o.Contains($gate))
    $env:CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS = 'true'
    $o = (& cargo build --release -p kb-core --features break_path_length 2>&1 | ForEach-Object { "$_" }) -join "`n"; $c = $LASTEXITCODE
    Remove-Item Env:CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS
    Test-Case 'release gate: a release build with debug assertions on fails' (($c -ne 0) -and $o.Contains($gate))
    # Live gate: the live suite never builds with a guard removed, so
    # cargo test --all-features cannot run it against a real repository with
    # every guard off. --no-run builds only; nothing is sent.
    $o = (& cargo test -p kb-storage-github --lib --no-run --features live-github,guard-removal 2>&1 | ForEach-Object { "$_" }) -join "`n"; $c = $LASTEXITCODE
    Test-Case 'live gate: live-github with guard-removal fails to build' (($c -ne 0) -and $o.Contains('live-github and guard-removal are never on together'))
    Pop-Location

    # The revoke script sends the key over https only, or over http to a
    # loopback host. An invalid account stops the script before it reads
    # the clipboard or sends anything, so these runs send nothing and show
    # only which check refused first.
    function Invoke-Revoke([string]$base) {
        $o = (& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root 'scripts\revoke-grant.ps1') -Base $base -Account 'bad' 2>&1 | ForEach-Object { "$_" }) -join "`n"
        return @{ Out = $o; Code = $LASTEXITCODE }
    }
    $r = Invoke-Revoke 'http://kb.example.invalid'
    Test-Case 'revoke-grant.ps1: http to a non loopback host is refused' (($r.Code -ne 0) -and $r.Out.Contains('must use https'))
    $r = Invoke-Revoke 'http://kb.example.invalid:443'
    Test-Case 'revoke-grant.ps1: http with a port to a non loopback host is refused' (($r.Code -ne 0) -and $r.Out.Contains('must use https'))
    $r = Invoke-Revoke 'http://127.0.0.1:8787'
    Test-Case 'revoke-grant.ps1: http to a loopback host passes the base check' (($r.Code -ne 0) -and $r.Out.Contains('-Account must be') -and -not $r.Out.Contains('must use https'))
    $r = Invoke-Revoke 'https://kb.example.invalid'
    Test-Case 'revoke-grant.ps1: https passes the base check' (($r.Code -ne 0) -and $r.Out.Contains('-Account must be'))

    # Repository settings read from the real files.
    $attr = [System.IO.File]::ReadAllText("$root\.gitattributes")
    Test-Case '.gitattributes pins guards.txt to LF' ($attr -match '(?m)^scripts/guards\.txt text eol=lf\s*$')
    $ci = [System.IO.File]::ReadAllText("$root\.github\workflows\ci.yml")
    Test-Case 'ci: checkout does not persist credentials' $ci.Contains('persist-credentials: false')
    Test-Case 'ci: job has a timeout of 60 minutes' $ci.Contains('timeout-minutes: 60')
    Test-Case 'ci: the check job and the guard job each have a 60 minute timeout' (([regex]::Matches($ci, 'timeout-minutes: 60')).Count -eq 2)
    $sm = [regex]::Match($ci, '(?m)^\s*shard: \[([0-9, ]+)\]\s*$')
    $shardOk = $false
    if ($sm.Success) {
        $ids = @($sm.Groups[1].Value -split ',' | ForEach-Object { $_.Trim() } | Where-Object { $_ -ne '' })
        $n = $ids.Count
        $shardOk = ($n -ge 2) -and (($ids -join ', ') -eq ((0..($n - 1)) -join ', ')) -and ($ci -match "(?m)^\s*KB_GUARD_SHARDS: ""?$n""?\s*$") -and $ci.Contains('KB_GUARD_SHARD: ${{ matrix.shard }}') -and ($ci -match 'KB_SKIP_GUARDS: "?1"?') -and $ci.Contains('bash scripts/remove-guards.sh')
    }
    Test-Case 'ci: the shard list is 0 to N-1 and N is the shard count' $shardOk
    $envOk = $true # every workflow that builds sets these three for all its jobs
    foreach ($f in 'ci', 'release') {
        $y = [regex]::Match([System.IO.File]::ReadAllText("$root\.github\workflows\$f.yml").Replace("`r", ''), '(?ms)^env:\n.*?^$').Value
        if (-not ($y -match '(?m)^  CARGO_INCREMENTAL: "0"$' -and $y -match '(?m)^  KB_DISK_MIN_FREE_GB: "[0-9]+"$' -and $y -match '(?m)^  KB_TARGET_MAX_GB: "[0-9]+"$')) { $envOk = $false }
    }
    Test-Case 'ci and release: no incremental builds, and disk limits for the runners' $envOk
    Test-Case 'ci: the guard jobs build in the target folder that is cached' (([regex]::Matches($ci, '(?m)^\s+KB_GUARD_KEEP: "1"')).Count -eq 1)
    Test-Case 'ci: runs on push to main and on pull_request only' ($ci -match '(?s)push:\s*\r?\n\s+branches:\s*\[?\s*main\s*\]?\s*\r?\n\s+pull_request:')
    $gt = [System.IO.File]::ReadAllText("$root\scripts\guards.txt")
    Test-Case 'guards.txt lists guards and has no allow-empty line' (($gt -notmatch '(?m)^\s*allow-empty\s*$') -and ($gt -match '(?m)^kb-core break_'))
}
finally {
    Remove-Item -Recurse -Force -LiteralPath $work -ErrorAction SilentlyContinue
    [Environment]::SetEnvironmentVariable('CARGO_TARGET_DIR', $oldTarget)
}
Write-Output "self test: $($script:pass) passed, $($script:failn) failed"
if ($script:failn -ne 0) { exit 1 }
# Expected native failures above leave LASTEXITCODE set; the result is the
# count of failed scenarios only.
exit 0
