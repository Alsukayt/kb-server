#!/usr/bin/env bash
# The revoke command: deletes the grants of an account on a running server.
# Same as scripts/revoke-grant.ps1. The key is read from the variable
# KB_REVOKE_KEY, never from an argument, so it stays out of the shell history.
#
#   scripts/revoke-grant.sh new-key            # prints a key and its SHA-256
#   KB_REVOKE_KEY=... scripts/revoke-grant.sh list   <base> github:<id>
#   KB_REVOKE_KEY=... scripts/revoke-grant.sh revoke <base> github:<id> [client_id]
#
# The server's revoke route is closed (404) unless REVOKE_KEY_SHA256 holds
# the key's SHA-256. See scripts/revoke-grant.ps1 for the steps.
set -u -o pipefail
cmd=${1:-}
if [ "$cmd" = "new-key" ]; then
  key=$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')
  echo "revoke key (keep it private): $key"
  printf '%s' "$key" | sha256sum | awk '{print "SHA-256 for REVOKE_KEY_SHA256: " $1}'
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
