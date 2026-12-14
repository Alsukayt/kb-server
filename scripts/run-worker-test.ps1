# The scripted client test of the Worker, under wrangler dev in local mode.
#
# Builds the Worker (unless -SkipBuild), measures its size with
# "wrangler deploy --dry-run" (bundles locally, uploads nothing, needs no
# login), starts five Workers:
#   8787 complete local settings, the master key backup confirmed,
#   8788 NOTES_TOKEN missing,
#   8789 BASE_URL not a loopback address with a local only switch on,
#   8794 complete local settings, no master key backup confirmed,
#   8795 complete local settings, the cipher self test made to fail,
# 8787, 8794 and 8795 list the encrypted folders in KB_ENCRYPTED_FOLDERS,
# runs the crate's storage conformance suite against the real local
# Durable Object, runs worker/test/client.mjs, and stops the Workers.
# Every value is invented for the test. No Cloudflare login, no deploy, no
# --remote, metrics off.
#
# Output goes to logs\worker-test\ (or -LogDir). Exit code 0 only when the
# client test passes.
#
# Usage, from a fresh PowerShell window:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-worker-test.ps1
param(
    [string]$Features = "",
    [ValidateSet('release', 'guard')][string]$Profile = 'release',
    [string]$LogDir = "",
    [switch]$SkipBuild,
    [switch]$SkipConformance,
    [int]$SubrequestBudget = 0
)
$ErrorActionPreference = 'Continue'
$repo = Split-Path -Parent $PSScriptRoot
$worker = Join-Path $repo 'src\adapters\platform\cloudflare\worker'
if (-not $LogDir) { $LogDir = Join-Path $repo 'logs\worker-test' }
New-Item -ItemType Directory -Force $LogDir | Out-Null
$LogDir = (Resolve-Path $LogDir).Path
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
$env:WRANGLER_SEND_METRICS = 'false'
$env:CI = '1'
$summary = Join-Path $LogDir 'summary.txt'
"run-worker-test $(Get-Date -Format o) features='$Features' profile=$Profile" | Out-File -Encoding utf8 $summary
function Note([string]$s) { $s | Out-File -Append -Encoding utf8 $summary; Write-Host $s }

function Test-PortBusy([int]$port) {
    return [bool](Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue)
}

# Starts wrangler dev with its own state folder, deleted first.
function Start-Wrangler([int]$port, [int]$inspector, [string]$name, [string]$envFile, [string[]]$vars) {
    if (Test-PortBusy $port) { throw "port $port is already in use; stop the other server first" }
    $state = Join-Path $LogDir "state-$name"
    if (Test-Path $state) { Remove-Item -Recurse -Force $state }
    $log = Join-Path $LogDir "wrangler-$name.log"
    # --test-scheduled opens /__scheduled under wrangler dev only, so the
    # client test can run the cron sweep once.
    $all = @('--config', 'wrangler.local-test.toml', '--port', "$port", '--inspector-port', "$inspector", '--persist-to', "`"$state`"", '--env-file', "`"$envFile`"", '--test-scheduled')
    foreach ($v in $vars) { $all += @('--var', "`"$v`"") }
    $wargs = "/c npx wrangler dev --show-interactive-dev-session=false $($all -join ' ') > `"$log`" 2>&1"
    $p = Start-Process -FilePath 'cmd.exe' -ArgumentList $wargs -WorkingDirectory $worker -PassThru -WindowStyle Hidden
    return @{ Process = $p; Port = $port; Log = $log }
}

function Wait-Wrangler($w) {
    for ($i = 0; $i -lt 90; $i++) {
        if ($w.Process.HasExited) { return $false }
        if (Select-String -Path $w.Log -Pattern 'Ready on' -Quiet -ErrorAction SilentlyContinue) { return $true }
        Start-Sleep -Seconds 1
    }
    return $false
}

function Stop-Wrangler($w) {
    if ($w -and $w.Process -and -not $w.Process.HasExited) { & taskkill.exe /PID $w.Process.Id /T /F 2>&1 | Out-Null }
    for ($i = 0; $i -lt 15; $i++) { if (-not (Test-PortBusy $w.Port)) { return }; Start-Sleep -Seconds 1 }
    Note "WARNING: port $($w.Port) still busy after stopping wrangler"
}

$started = @()
$clientCode = 1
Push-Location $worker
try {
    if (-not (Test-Path (Join-Path $worker 'node_modules\.bin\wrangler.cmd'))) {
        & npm ci --no-fund --no-audit --prefer-offline *> (Join-Path $LogDir 'npm-ci.log')
        if ($LASTEXITCODE -ne 0) { throw "npm ci failed (see npm-ci.log)" }
    }

    # 1. Build.
    $built = $true
    if (-not $SkipBuild) {
        $bargs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $PSScriptRoot 'build-worker.ps1'), '-Profile', $Profile, '-LogFile', (Join-Path $LogDir 'build.log'))
        if ($Features) { $bargs += @('-Features', $Features) }
        & powershell @bargs
        if ($LASTEXITCODE -ne 0) { $built = $false }
    }
    Note "build: $(if ($built) { 'ok' } else { 'FAILED (see build.log)' })"
    if (-not $built) { exit 1 }

    # The local test runs without the search bindings: Workers AI and
    # Vectorize have no local mode and would need a Cloudflare login. The
    # copy drops the block between the two search binding marker lines, so
    # the test sees kb_search answer "not configured".
    $toml = Get-Content (Join-Path $worker 'wrangler.toml')
    $keep = $true
    $copy = foreach ($line in $toml) {
        if ($line -match '^# BEGIN search bindings') { $keep = $false }
        if ($keep) { $line }
        if ($line -match '^# END search bindings') { $keep = $true }
    }
    $copy | Set-Content -Encoding utf8 (Join-Path $worker 'wrangler.local-test.toml')

    # 2. Size, as Cloudflare counts it: wrangler's own bundle, uncompressed.
    $dist = Join-Path $worker 'dist'
    if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
    $sizeLog = Join-Path $LogDir 'size.log'
    & cmd.exe /c "npx wrangler deploy --dry-run --outdir dist > `"$sizeLog`" 2>&1"
    $line = Select-String -Path $sizeLog -Pattern 'Total Upload: [\d.]+ KiB / gzip: [\d.]+ KiB' | Select-Object -First 1
    if ($line) { Note "size: $($line.Matches[0].Value) (limit 64 MiB uncompressed)" } else { Note 'size: not measured (see size.log)' }

    # 3. Settings. The six required settings are secrets (wrangler.toml
    # [secrets] required), so they go in an env file per Worker; the
    # optional settings (the master key and the encrypted folders among
    # them) and the local switches go as --var.
    # A master key made for this run only, and the digest of its backup.
    $keyBytes = New-Object byte[] 32
    [System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($keyBytes)
    $masterKey = 'kbmk1_' + [Convert]::ToBase64String($keyBytes).TrimEnd('=').Replace('+', '-').Replace('/', '_')
    $masterDigest = ([BitConverter]::ToString([System.Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::ASCII.GetBytes($masterKey))) -replace '-', '').ToLower()
    function Write-EnvFile([string]$name, [string]$base, [switch]$NoToken) {
        $lines = @(
            "BASE_URL=$base",
            'GITHUB_CLIENT_ID=Iv1.localtestclient',
            'GITHUB_CLIENT_SECRET=local-test-client-secret',
            'ALLOWED_ACCOUNTS=github:1000001,github:1000003',
            'NOTES_REPOSITORY=example-owner/example-notes'
        )
        if (-not $NoToken) { $lines += 'NOTES_TOKEN=local-test-notes-token' }
        $path = Join-Path $LogDir "$name.env"
        (($lines -join "`n") + "`n") | Set-Content -Encoding ascii -NoNewline $path
        return $path
    }
    $mainEnv = Write-EnvFile 'main' 'http://127.0.0.1:8787'
    $missingEnv = Write-EnvFile 'missing' 'http://127.0.0.1:8788' -NoToken
    $remoteEnv = Write-EnvFile 'remote' 'https://kb.example.test'
    $nobackupEnv = Write-EnvFile 'nobackup' 'http://127.0.0.1:8794'
    $selftestEnv = Write-EnvFile 'selftest' 'http://127.0.0.1:8795'
    # The folders listed as encrypted; client.mjs (LISTED) names the same.
    $encrypted = @('KB_ENCRYPTED_FOLDERS:users/sample-user/personal,users/sample-user/vault,users/sample-user/locked')
    $bytes = New-Object byte[] 32
    [System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
    $revokeKey = ([BitConverter]::ToString($bytes) -replace '-', '').ToLower()
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $revokeHash = ([BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::ASCII.GetBytes($revokeKey))) -replace '-', '').ToLower()
    $common = @(
        'NOTES_BRANCH:main',
        'COMMIT_AUTHOR_NAME:Example Author',
        'COMMIT_AUTHOR_EMAIL:author@example.test',
        'LOCAL_GITHUB:http://127.0.0.1:8793',
        'LOCAL_CIMD_MAP:https://client.kb-local.test=http://127.0.0.1:8790',
        "KB_MASTER_KEY:$masterKey"
    )
    $main = Start-Wrangler 8787 9231 'main' $mainEnv ($common + $encrypted + @("REVOKE_KEY_SHA256:$revokeHash", 'LOCAL_LOGIN_STORE_PROXY:on', "KB_MASTER_KEY_BACKUP_SHA256:$masterDigest"))
    $started += $main
    $missing = Start-Wrangler 8788 9232 'missing' $missingEnv $common
    $started += $missing
    $remote = Start-Wrangler 8789 9233 'remote' $remoteEnv $common
    $started += $remote
    $nobackup = Start-Wrangler 8794 9234 'nobackup' $nobackupEnv ($common + $encrypted + @('KB_FIND_PLAN:paid'))
    $started += $nobackup
    $selftest = Start-Wrangler 8795 9235 'selftest' $selftestEnv ($common + $encrypted + @("KB_MASTER_KEY_BACKUP_SHA256:$masterDigest", 'LOCAL_BREAK_SELF_TEST:on'))
    $started += $selftest
    foreach ($w in $started) { if (-not (Wait-Wrangler $w)) { Note "wrangler on $($w.Port) did not start (see $($w.Log))" } }

    # 4. The storage conformance suite on the real local Durable Object.
    if (-not $SkipConformance) {
        $env:KB_LOGIN_STORE_URL = 'http://127.0.0.1:8787/__local/login-store'
        Push-Location $repo
        & cmd.exe /c "cargo test -p kb-platform-cloudflare --lib login_store_conforms_on_local_durable_object -- --nocapture > `"$(Join-Path $LogDir 'conformance.log')`" 2>&1"
        $code = $LASTEXITCODE
        Pop-Location
        Remove-Item Env:\KB_LOGIN_STORE_URL
        $ran = Select-String -Path (Join-Path $LogDir 'conformance.log') -Pattern '^RAN: ' -Quiet
        Note "conformance on the local Durable Object: exit $code, ran $ran"
    }

    # 5. The client test.
    $env:KB_MAIN = 'http://127.0.0.1:8787'
    $env:KB_MISSING = 'http://127.0.0.1:8788'
    $env:KB_REMOTE = 'http://127.0.0.1:8789'
    $env:KB_NOBACKUP = 'http://127.0.0.1:8794'
    $env:KB_SELFTEST = 'http://127.0.0.1:8795'
    $env:KB_RESULTS_FILE = Join-Path $LogDir 'client-results.json'
    $env:KB_TEST_WORKER_LOG = $main.Log
    $env:KB_REVOKE_KEY = $revokeKey
    $env:KB_MASTER_KEY_TEST = $masterKey
    if ($SubrequestBudget -gt 0) { $env:KB_SUBREQUEST_BUDGET = "$SubrequestBudget" }
    if (Test-Path $env:KB_RESULTS_FILE) { Remove-Item $env:KB_RESULTS_FILE }
    & cmd.exe /c "node test\client.mjs > `"$(Join-Path $LogDir 'client.log')`" 2>&1"
    $clientCode = $LASTEXITCODE
    Remove-Item Env:\KB_MAIN, Env:\KB_MISSING, Env:\KB_REMOTE, Env:\KB_NOBACKUP, Env:\KB_SELFTEST, Env:\KB_RESULTS_FILE, Env:\KB_TEST_WORKER_LOG, Env:\KB_REVOKE_KEY, Env:\KB_MASTER_KEY_TEST -ErrorAction SilentlyContinue
    Remove-Item Env:\KB_SUBREQUEST_BUDGET -ErrorAction SilentlyContinue
    Get-Content (Join-Path $LogDir 'client.log') | Where-Object { $_ -match '^(PASS|FAIL|TOTAL|COUNTS)|^  FAIL' } | ForEach-Object { Note $_ }
} finally {
    foreach ($w in $started) { Stop-Wrangler $w }
    Remove-Item (Join-Path $LogDir '*.env') -ErrorAction SilentlyContinue
    Pop-Location
}
if ($clientCode -eq 0) { Note 'RESULT: the client test passes' } else { Note 'RESULT: failures (see client.log)' }
exit $clientCode
