# Step runner shared by check.ps1 and the self test. Dot source it.
function Initialize-Steps([string]$logPath) {
    $global:KbStepLog = $logPath
    $global:KbStepFail = 0
    $global:KbStepTotal = 0
    Set-Content -Path $logPath -Value '' -Encoding utf8
}
function Invoke-Step([string]$name, [scriptblock]$cmd) {
    $global:KbStepTotal++
    Add-Content -Path $global:KbStepLog -Value "=== $name" -Encoding utf8
    $global:LASTEXITCODE = 0
    $ok = $true
    try {
        $out = & $cmd 2>&1 | ForEach-Object { "$_" }
        if ($global:LASTEXITCODE -ne 0) { $ok = $false }
    } catch {
        $out = @("$_")
        $ok = $false
    }
    Add-Content -Path $global:KbStepLog -Value $out -Encoding utf8
    if ($ok) { Write-Output "PASS $name" } else { Write-Output "FAIL $name"; $global:KbStepFail++ }
}
