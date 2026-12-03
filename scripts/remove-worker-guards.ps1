# Guard removal for the guards that only a request to a running Worker can
# notice. For each line below: build the Worker with the break_ feature
# (KB_GUARD_REMOVAL=1 lets worker/build.rs accept it), run the scripted
# client test, and require that the build succeeded and that every named
# sub check is among the failed ones. Then run once with no breakage and
# require that everything passes.
#
# The guards of kb-platform-cloudflare that a unit test notices are in
# scripts/guards.txt and run with the other guards in check.ps1.
#
# It takes about two hours (a build and five Workers per
# line), so it is not a step of check.ps1 or check.sh. Run it before a
# merge of this slice and after any change to the worker crate:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\remove-worker-guards.ps1
# Results: logs\worker-guards\table.txt.
param([string]$Only = "")
$ErrorActionPreference = 'Continue'
$repo = Split-Path -Parent $PSScriptRoot
$root = Join-Path $repo 'logs\worker-guards'
New-Item -ItemType Directory -Force $root | Out-Null
$table = Join-Path $root 'table.txt'
# The header names the commit under test, and "dirty" when the working
# tree has changes, so a table can be matched to a commit.
$commit = (& git -C $repo rev-parse --short HEAD 2>$null)
if (-not $commit) { $commit = 'unknown' }
if (& git -C $repo status --porcelain --untracked-files=no 2>$null) { $commit = "$commit dirty" }
"remove-worker-guards $(Get-Date -Format o) commit $commit" | Out-File -Encoding utf8 $table
function Log([string]$s) { $s | Out-File -Append -Encoding utf8 $table; Write-Output $s }

# feature, expected failed sub checks (comma separated). The budget line
# breaks nothing in the code: it runs the test with a budget of one
# request, to show the subrequest check can fail.
$guards = @(
    @('break_settings_check', '1.missing_setting_refuses,1.local_switch_off_loopback'),
    @('break_unknown_path', '1.unknown_path_404'),
    @('break_cimd_redirect', '3.doc_redirected'),
    @('break_cimd_timeout', '3.doc_timeout'),
    @('break_cimd_content_type', '3.doc_wrong_type'),
    @('break_cimd_failure_cache', '3.doc_failure_cached'),
    @('break_consent_step', '4.consent_page'),
    @('break_consent_origin', '4.decide_other_origin_refused'),
    @('break_decide_cookie', '4.state_cookie_mismatch_decide'),
    @('break_callback_cookie', '4.state_cookie_mismatch_callback'),
    @('break_callback_take_first', '4.callback_without_cookie_keeps_sign_in'),
    @('break_callback_needs_consent', '4.callback_before_consent_refused'),
    @('break_allowlist', '6.not_allowed_refused'),
    @('break_identity_map', '6.no_folder_refused'),
    @('break_read_scope_tools', '7.read_grant_tools'),
    @('break_mcp_token', '10.no_token_401'),
    @('break_mcp_401_header', '10.www_authenticate'),
    @('break_body_cap', '11.body_cap_413'),
    @('break_revoke_command', '13.revoke_needs_key'),
    @('break_sweep_cron', '15.sweep_runs'),
    @('break_encrypting_store', '16.worker_writes_ciphertext,16.worker_opens_node_file'),
    @('break_backup_setting', '16.refused_before_backup'),
    @('break_webcrypto_aad', '16.worker_writes_ciphertext,16.node_opens_worker_file'),
    @('break_selftest_gate', '16.self_test_gate_503'),
    @('break_webcrypto_random', '16.two_writes_differ'),
    @('budget:1', '12.per_tool_counts')
)

$bad = 0
$count = 0
$env:KB_GUARD_REMOVAL = '1'
try {
    foreach ($g in $guards) {
        $feature = $g[0]
        if ($Only -and $feature -ne $Only) { continue }
        $count++
        $expected = $g[1].Split(',')
        $dir = Join-Path $root ($feature -replace '[^A-Za-z0-9_]', '_')
        $run = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $PSScriptRoot 'run-worker-test.ps1'), '-LogDir', $dir, '-SkipConformance', '-Profile', 'guard')
        if ($feature -like 'budget:*') { $run += @('-SubrequestBudget', $feature.Split(':')[1]) }
        else { $run += @('-Features', $feature) }
        & powershell @run | Out-Null
        $results = Join-Path $dir 'client-results.json'
        if (-not (Test-Path $results)) {
            Log "NOT NOTICED $feature (no client results: the build or a Worker failed, see $dir)"
            $bad++
            continue
        }
        $failed = @((Get-Content $results -Raw | ConvertFrom-Json).results | ForEach-Object { $_.failed } | Where-Object { $_ })
        $missing = @($expected | Where-Object { $failed -notcontains $_ })
        if ($missing.Count -eq 0) {
            Log "noticed $feature ($($expected -join ', '))"
        } else {
            Log "NOT NOTICED $feature (passed: $($missing -join ', '))"
            $bad++
        }
    }
} finally {
    Remove-Item Env:\KB_GUARD_REMOVAL -ErrorAction SilentlyContinue
}

# Restored: no breakage, everything passes.
if (-not $Only) {
    $dir = Join-Path $root 'restored'
    & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'run-worker-test.ps1') -LogDir $dir -Profile guard | Out-Null
    if ($LASTEXITCODE -eq 0) { Log "restored: all sub checks pass" }
    else { Log "RESTORED BUILD FAILS (see $dir)"; $bad++ }
}
Log "$count worker guards, $bad not noticed or failing"
exit [int]($bad -gt 0)
