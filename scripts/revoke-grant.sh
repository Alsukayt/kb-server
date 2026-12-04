#!/usr/bin/env bash
# The revoke command: deletes the grants of an account on a running server.
# Same as scripts/revoke-grant.ps1. The key is read from the variable
# KB_REVOKE_KEY, never from an argument, so it stays out of the shell history.
#
#   scripts/revoke-grant.sh new-key   # key to the clipboard, prints its SHA-256
#   read -rs KB_REVOKE_KEY; export KB_REVOKE_KEY   # paste the key, then Enter
#   scripts/revoke-grant.sh list   <base> github:<id>
#   scripts/revoke-grant.sh revoke <base> github:<id> [client_id]
#   unset KB_REVOKE_KEY
#
# new-key never prints the key. It hands it to the first clipboard tool it
# finds (pbcopy, wl-copy, xclip) and refuses when there is none. The digest
# comes from sha256sum, or from shasum -a 256 where sha256sum is missing
# (macOS).
#
# The server's revoke route is closed (404) unless REVOKE_KEY_SHA256 holds
# the key's SHA-256. See scripts/revoke-grant.ps1 for the steps.
set -u -o pipefail
cmd=${1:-}
sha256_hex() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then shasum -a 256 | awk '{print $1}'
  else return 1; fi
}
to_clipboard() {
  if command -v pbcopy >/dev/null 2>&1; then pbcopy
  elif command -v wl-copy >/dev/null 2>&1; then wl-copy
  elif command -v xclip >/dev/null 2>&1; then xclip -selection clipboard
  else return 1; fi
}
if [ "$cmd" = "new-key" ]; then
  key=$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')
  [[ "$key" =~ ^[0-9a-f]{64}$ ]] || { echo "NOT DONE: no random bytes"; exit 1; }
  digest=$(printf '%s' "$key" | sha256_hex) && [[ "$digest" =~ ^[0-9a-f]{64}$ ]] ||
    { echo "NOT DONE: neither sha256sum nor shasum is installed"; exit 1; }
  printf '%s' "$key" | to_clipboard ||
    { echo "NOT DONE: no clipboard tool found (pbcopy, wl-copy or xclip); the key was not kept"; exit 1; }
  unset key
  echo "A new revoke key is in the clipboard. Save it in your password manager now."
  echo "SHA-256 for REVOKE_KEY_SHA256: $digest"
  exit 0
fi
base=${2:-}; account=${3:-}; client=${4:-}
[[ "$cmd" = "list" || "$cmd" = "revoke" ]] || { echo "NOT DONE: first argument is new-key, list or revoke"; exit 1; }
[[ "$base" =~ ^https?://[^/?#]+$ ]] || { echo "NOT DONE: base must be the server origin"; exit 1; }
# The key travels in the Authorization header, so never in clear text:
# https, or http only to a loopback address (a local wrangler dev).
loopback_http='^http://(127\.0\.0\.1|localhost|\[::1\])(:[0-9]{1,5})?$'
[[ "$base" =~ ^https:// || "$base" =~ $loopback_http ]] || { echo "NOT DONE: base must use https (http only to a loopback address such as http://127.0.0.1:8787), so the key never travels in clear text"; exit 1; }
[[ "$account" =~ ^github:[0-9]{1,20}$ ]] || { echo "NOT DONE: account must be github:<permanent id>"; exit 1; }
[[ "$client" =~ ^[[:graph:]]*$ && "$client" != *\"* && "$client" != *'\'* ]] || { echo "NOT DONE: client_id holds a quote or a backslash"; exit 1; }
[[ "${KB_REVOKE_KEY:-}" =~ ^[[:graph:]]{32,200}$ ]] || { echo "NOT DONE: KB_REVOKE_KEY is not set to a revoke key"; exit 1; }
route=revoke; [ "$cmd" = "list" ] && route=connections
if [ -n "$client" ]; then body="{\"account\":\"$account\",\"client_id\":\"$client\"}"; else body="{\"account\":\"$account\"}"; fi
answer=$(mktemp) || { echo "NOT DONE: no temporary file"; exit 1; }
trap 'rm -f "$answer"' EXIT
code=$(curl -s -o "$answer" -w '%{http_code}' -X POST "$base/admin/$route" \
  -H "Content-Type: application/json" -H @- --data "$body" <<< "Authorization: Bearer $KB_REVOKE_KEY")
cat "$answer"; echo
[ "$code" = "200" ] && echo DONE || { echo "NOT DONE: the server answered $code"; exit 1; }
