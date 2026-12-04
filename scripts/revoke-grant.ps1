# The revoke command: deletes the grants of an account on a running server.
#
# The allowed list is checked only when a grant is issued, so taking a
# person off the list does not cut a token they already hold. This does.
# It calls the Worker's revoke route, which is closed (404) unless the
# setting REVOKE_KEY_SHA256 holds the SHA-256 of a revoke key.
#
# 1. Make a key. It goes to the clipboard only; the digest is printed:
#      powershell -NoProfile -ExecutionPolicy Bypass -File scripts\revoke-grant.ps1 -NewKey
#    Set the printed digest as the secret REVOKE_KEY_SHA256 of the Worker
#    (under wrangler dev: --var REVOKE_KEY_SHA256:<digest>).
#    Save the key in your password manager before you copy anything else.
# 2. With the key in the clipboard (copied again from the password
#    manager), list, then revoke:
#      ... revoke-grant.ps1 -Base https://<your worker> -Account github:<id> -List
#      ... revoke-grant.ps1 -Base https://<your worker> -Account github:<id>
#      ... revoke-grant.ps1 -Base https://<your worker> -Account github:<id> -Client <client_id>
# 3. Delete the REVOKE_KEY_SHA256 secret again if you like; the route then
#    answers 404.
param(
    [string]$Base = "",
    [string]$Account = "",
    [string]$Client = "",
    [switch]$List,
    [switch]$NewKey
)
$ErrorActionPreference = 'Stop'

function Get-Sha256Hex([string]$s) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    return ([BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($s))) -replace '-', '').ToLower()
}

if ($NewKey) {
    $bytes = New-Object byte[] 32
    [System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
    $key = ([BitConverter]::ToString($bytes) -replace '-', '').ToLower()
    Set-Clipboard -Value $key
    Write-Output "A new revoke key is in the clipboard. Its SHA-256, for REVOKE_KEY_SHA256:"
    Write-Output (Get-Sha256Hex $key)
    exit 0
}

if (-not ($Base -match '^https?://[^/?#]+$')) { Write-Output 'NOT DONE: -Base must be the server origin, for example https://kb.example.workers.dev'; exit 1 }
# The key travels in the Authorization header, so never in clear text:
# https, or http only to a loopback address (a local wrangler dev).
$loopbackHttp = $Base -match '^http://(127\.0\.0\.1|localhost|\[::1\])(:[0-9]{1,5})?$'
if (-not ($Base -match '^https://') -and -not $loopbackHttp) { Write-Output 'NOT DONE: -Base must use https (http only to a loopback address such as http://127.0.0.1:8787), so the key never travels in clear text'; exit 1 }
if (-not ($Account -match '^github:[0-9]{1,20}$')) { Write-Output 'NOT DONE: -Account must be github:<permanent id>'; exit 1 }
$key = "$(Get-Clipboard)".Trim()
if (-not ($key -match '^[\x21-\x7e]{32,200}$')) { Write-Output 'NOT DONE: the clipboard does not hold a revoke key'; exit 1 }

$body = @{ account = $Account }
if ($Client) { $body.client_id = $Client }
$route = if ($List) { 'connections' } else { 'revoke' }
try {
    $answer = Invoke-RestMethod -Method Post -Uri "$Base/admin/$route" -ContentType 'application/json' `
        -Headers @{ Authorization = "Bearer $key" } -Body ($body | ConvertTo-Json -Compress)
    $answer | ConvertTo-Json -Depth 5
    Write-Output 'DONE'
} catch {
    $status = $_.Exception.Response.StatusCode.value__
    Write-Output "NOT DONE: the server answered $status (404: the revoke route is closed, 401: wrong key)"
    exit 1
}
