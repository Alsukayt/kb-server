#!/usr/bin/env bash
# Tests scripts/setup-codex.sh against a temporary home folder. The real home
# folder is never read or written. Prints one PASS or FAIL line per check and
# a total. Exits 1 on any FAIL.
set -u -o pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
script="$root/scripts/setup-codex.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
pass=0; failn=0
out=''; code=0

ok() { pass=$((pass + 1)); echo "PASS $1"; }
bad() { failn=$((failn + 1)); echo "FAIL $1"; }
check() { if [ "$2" = "yes" ]; then ok "$1"; else bad "$1"; fi; }
count() { grep -c -F -e "$1" "$2" 2>/dev/null || true; }

# A fake codex that only records its arguments, so no login ever runs.
mkdir -p "$work/bin"
cat > "$work/bin/codex" <<'FAKE'
#!/usr/bin/env bash
echo "$*" >> "$KB_FAKE_CODEX_LOG"
FAKE
chmod +x "$work/bin/codex"

newhome() { h="$work/$1"; rm -rf "$h"; mkdir -p "$h"; }
run() {
  out=$(HOME="$h" USERPROFILE="$h" CODEX_HOME='' KB_FAKE_CODEX_LOG="$work/codex.log" KB_SETUP_STAMP="${stampenv:-}" \
    PATH="${extrapath:+$extrapath:}$work/bin:$PATH" bash "$script" "$@" 2>&1); code=$?
}
url='https://example-worker.workers.dev/mcp'
cfg() { echo "$h/.codex/config.toml"; }
agents() { echo "$h/.codex/AGENTS.md"; }

# 1. Dry run changes nothing.
newhome dry
run --name kb --url "$url" --dry-run
check "dry run exits 0" "$([ "$code" -eq 0 ] && echo yes)"
check "dry run creates nothing" "$([ ! -e "$h/.codex" ] && echo yes)"
check "dry run says what it would do" "$(printf '%s' "$out" | grep -q -F "$url" && echo yes)"

# 2. Real run on an empty home.
newhome real
: > "$work/codex.log"
run --name kb --url "$url"
check "real run exits 0" "$([ "$code" -eq 0 ] && echo yes)"
check "entry added once" "$([ "$(count '[mcp_servers.kb]' "$(cfg)")" = 1 ] && echo yes)"
check "entry holds the url" "$(grep -q -F "url = \"$url\"" "$(cfg)" && echo yes)"
check "template skill copied" "$([ -f "$h/.codex/skills/kb-notes/SKILL.md" ] && echo yes)"
check "AGENTS.md has one block" "$([ "$(count 'kb-server begin: kb' "$(agents)")" = 1 ] && echo yes)"
check "login command run" "$(grep -q -F 'mcp login kb' "$work/codex.log" && echo yes)"

# 3. Rerun adds nothing and makes no new backup.
before=$(find "$h" -type f | sort | xargs cat | cksum)
run --name kb --url "$url" --no-login
after=$(find "$h" -type f | sort | xargs cat | cksum)
check "rerun exits 0" "$([ "$code" -eq 0 ] && echo yes)"
check "rerun keeps one entry" "$([ "$(count '[mcp_servers.kb]' "$(cfg)")" = 1 ] && echo yes)"
check "rerun keeps one AGENTS block" "$([ "$(count 'kb-server begin: kb' "$(agents)")" = 1 ] && echo yes)"
check "rerun changes no file" "$([ "$before" = "$after" ] && echo yes)"

# 4. Other tables and other AGENTS.md text survive, and backups are made.
newhome other
mkdir -p "$h/.codex"
printf 'model = "m1"\n\n[mcp_servers.other]\nurl = "https://other.example/mcp"\n\n[profiles.a]\nmodel = "m2"\n' > "$(cfg)"
printf '# My rules\n\nBe brief.\n' > "$(agents)"
run --name kb --url "$url" --no-login
check "other config lines survive" "$(grep -q 'model = "m1"' "$(cfg)" && grep -q '^\[mcp_servers.other\]' "$(cfg)" && grep -q '^\[profiles.a\]' "$(cfg)" && grep -q 'model = "m2"' "$(cfg)" && echo yes)"
check "entry added next to them" "$([ "$(count '[mcp_servers.kb]' "$(cfg)")" = 1 ] && echo yes)"
check "AGENTS.md text survives" "$(grep -q 'Be brief.' "$(agents)" && echo yes)"
check "config backup made" "$(ls "$h/.codex" | grep -q '^config.toml.bak-' && echo yes)"
check "AGENTS backup made" "$(ls "$h/.codex" | grep -q '^AGENTS.md.bak-' && echo yes)"
check "backup holds the old config" "$(grep -q -v 'mcp_servers.kb' "$h/.codex"/config.toml.bak-* && ! grep -q 'mcp_servers.kb' "$h/.codex"/config.toml.bak-* && echo yes)"

# 5. An existing entry with another url is not replaced without the switch.
newhome exist
mkdir -p "$h/.codex"
printf 'model = "m1"\n\n[mcp_servers.kb]\nurl = "https://old.example/mcp"\n' > "$(cfg)"
cp "$(cfg)" "$work/exist.before"
run --name kb --url "$url" --no-login
check "existing entry stops the run" "$([ "$code" -eq 2 ] && echo yes)"
check "existing entry is shown" "$(printf '%s' "$out" | grep -q -F 'https://old.example/mcp' && echo yes)"
check "config unchanged" "$(cmp -s "$(cfg)" "$work/exist.before" && echo yes)"
check "nothing else written" "$([ ! -e "$(agents)" ] && [ ! -e "$h/.codex/skills" ] && echo yes)"
run --name kb --url "$url" --no-login --replace --dry-run
check "replace dry run changes nothing" "$(cmp -s "$(cfg)" "$work/exist.before" && echo yes)"
run --name kb --url "$url" --no-login --replace
check "replace exits 0" "$([ "$code" -eq 0 ] && echo yes)"
check "replace swaps the url" "$(grep -q -F "$url" "$(cfg)" && ! grep -q 'old.example' "$(cfg)" && echo yes)"
check "replace keeps one entry" "$([ "$(count '[mcp_servers.kb]' "$(cfg)")" = 1 ] && echo yes)"
check "replace keeps other lines" "$(grep -q 'model = "m1"' "$(cfg)" && echo yes)"

# 6. An extra skill folder is copied, and the AGENTS block still appears once.
newhome extra
mkdir -p "$work/myskill"
printf -- '---\nname: myskill\ndescription: test\n---\nbody\n' > "$work/myskill/SKILL.md"
run --name kb --url "$url" --no-login --extra-skill "$work/myskill"
check "extra skill copied" "$([ -f "$h/.codex/skills/myskill/SKILL.md" ] && echo yes)"
check "block names the extra skill" "$(grep -q 'myskill' "$(agents)" && echo yes)"
run --name kb --url "$url" --no-login --extra-skill "$work/myskill"
check "extra skill rerun keeps one block" "$([ "$(count 'kb-server begin: kb' "$(agents)")" = 1 ] && echo yes)"
run --name kb --url "$url" --no-login
check "block without extra skill replaces the old block" "$([ "$(count 'kb-server begin: kb' "$(agents)")" = 1 ] && ! grep -q 'myskill' "$(agents)" && echo yes)"
mkdir -p "$work/noskill"
run --name kb --url "$url" --no-login --extra-skill "$work/noskill"
check "extra folder without SKILL.md refused" "$([ "$code" -eq 1 ] && echo yes)"

# Helpers for the cases below.
nl='
'
put() { mkdir -p "$(dirname "$1")"; printf '%b' "$2" > "$1"; }
same() { cmp -s "$1" "$2" && echo yes; }
codex_files() { ls -A "$h/.codex" | tr '\n' ' '; }
pnum() { tr -cd "$1" < "$2" | wc -c | tr -d ' '; }

# 7. Bad input is refused and writes nothing.
bad_url() { newhome bu; run --name kb --url "$2"; check "url refused: $1" "$([ "$code" -eq 1 ] && [ ! -e "$h/.codex" ] && echo yes)"; }
bad_url 'quote' 'https://x.example/mcp"'
bad_url 'line break' "https://x.example/mcp${nl}[evil]"
bad_url 'tab' "$(printf 'https://x.example/\tmcp')"
bad_url 'carriage return' "$(printf 'https://x.example/mcp\r')"
bad_url 'control character' "$(printf 'https://x.example/mcp\001')"
bad_url 'backslash' 'https://x.example\mcp'
bad_url 'space' 'https://x.example/m cp'
bad_url 'ftp scheme' 'ftp://x.example/mcp'
bad_url 'http with a user part' 'http://localhost@evil.example/mcp'
bad_url 'http host that starts with 127.0.0.1' 'http://127.0.0.1.evil.com/mcp'
bad_url 'http host that starts with localhost' 'http://localhostx/mcp'
bad_url 'http other host' 'http://example.com/mcp'
bad_name() { newhome bn; run --name "$2" --url "$url"; check "name refused: $1" "$([ "$code" -eq 1 ] && [ ! -e "$h/.codex" ] && echo yes)"; }
bad_name 'space' 'bad name'
bad_name 'leading hyphen' '-x'
bad_name 'leading underscore' '_x'
bad_name 'trailing line break' "kb${nl}"
for u in 'http://localhost:8787/mcp' 'http://127.0.0.1/mcp' 'http://localhost/mcp'; do
  newhome gu; run --name kb --url "$u" --dry-run
  check "local http url accepted: $u" "$([ "$code" -eq 0 ] && echo yes)"
done

# 8. Without the switch, no codex on the path means the command is printed.
newhome nologin
: > "$work/codex.log"
run --name kb --url "$url" --no-login
check "no-login prints the login command" "$(printf '%s' "$out" | grep -q -F 'codex mcp login kb' && [ ! -s "$work/codex.log" ] && echo yes)"

# 9. Markers that do not pair are refused, and nothing changes.
marker_case() {
  newhome mk; put "$(agents)" "$2"; cp "$(agents)" "$work/mk.before"
  run --name kb --url "$url" --no-login
  check "markers refused: $1" "$([ "$code" -eq 1 ] && echo yes)"
  check "markers refused, AGENTS.md as it was: $1" "$(same "$(agents)" "$work/mk.before")"
  check "markers refused, nothing else written: $1" "$([ "$(codex_files)" = 'AGENTS.md ' ] && echo yes)"
}
marker_case 'begin without end' '# Mine\n\n<!-- kb-server begin: kb -->\nold\n\nMy text after\n'
marker_case 'end without begin' '# Mine\n<!-- kb-server end: kb -->\nMy text\n'
marker_case 'end before begin' '<!-- kb-server end: kb -->\nx\n<!-- kb-server begin: kb -->\n'
marker_case 'two blocks' '<!-- kb-server begin: kb -->\na\n<!-- kb-server end: kb -->\n<!-- kb-server begin: kb -->\nb\n<!-- kb-server end: kb -->\n'

# 10. Files that hold only blank lines.
newhome blank
put "$(cfg)" '\n\n\n'; put "$(agents)" '\n\n'
run --name kb --url "$url" --no-login
check "blank only files: exit 0" "$([ "$code" -eq 0 ] && echo yes)"
check "blank only files: entry present" "$([ "$(count '[mcp_servers.kb]' "$(cfg)")" = 1 ] && echo yes)"
check "blank only files: block present" "$([ "$(count 'kb-server begin: kb' "$(agents)")" = 1 ] && echo yes)"

# 11. Shapes of config.toml the script does not edit: exit 2, nothing changes,
# with or without --replace.
shape_case() {
  newhome sh; put "$(cfg)" "$2"; cp "$(cfg)" "$work/sh.before"
  run --name kb --url "$url" --no-login
  check "existing entry stops: $1" "$([ "$code" -eq 2 ] && echo yes)"
  run --name kb --url "$url" --no-login --replace
  check "replace refused: $1" "$([ "$code" -eq 2 ] && echo yes)"
  check "config unchanged: $1" "$(same "$(cfg)" "$work/sh.before")"
  check "nothing else written: $1" "$([ "$(codex_files)" = 'config.toml ' ] && echo yes)"
}
old='url = "https://old.example/mcp"'
shape_case 'multi line array' "[mcp_servers.kb]\n$old\nargs = [\n  \"a\",\n]\n\n[next]\nx = 1\n"
shape_case 'array line that starts with a bracket' "[mcp_servers.kb]\n$old\nmatrix = [\n  [1, 2],\n  [3, 4],\n]\n\n[next]\nx = 1\n"
shape_case 'multi line string' "[mcp_servers.kb]\n$old\nnote = \"\"\"\n[next]\n\"\"\"\n"
shape_case 'table with inline entry' "[mcp_servers]\nkb = { url = \"https://old.example/mcp\" }\n"
shape_case 'table with dotted key' "[mcp_servers]\n\"kb\".url = \"https://old.example/mcp\"\n"
shape_case 'dotted key at the top' "mcp_servers.kb.url = \"https://old.example/mcp\"\n[other]\nx = 1\n"
shape_case 'inline mcp_servers at the top' "mcp_servers = { kb = { url = \"https://old.example/mcp\" } }\n"
shape_case 'single quoted header' "[mcp_servers.'kb']\n$old\n"
shape_case 'spaces in the header' "[ mcp_servers.kb ]\n$old\n"
shape_case 'sub table of the entry' "[mcp_servers.kb]\n$old\n\n[mcp_servers.kb.http_headers]\nA = \"b\"\n"
shape_case 'entry twice' "[mcp_servers.kb]\n$old\n\n[mcp_servers.kb]\n$old\n"

# 12. Replace works in place and keeps what belongs to the next table.
newhome inplace
put "$(cfg)" "model = \"m1\"\n\n[mcp_servers.kb]\n$old\n\n# about the next table\n[next]\nx = 1\n\n[tail]\ny = 2\n"
put "$work/inplace.want" "model = \"m1\"\n\n[mcp_servers.kb]\nurl = \"$url\"\n\n# about the next table\n[next]\nx = 1\n\n[tail]\ny = 2\n"
run --name kb --url "$url" --no-login --replace
check "replace in place keeps comments and blanks of the next table" "$(same "$(cfg)" "$work/inplace.want")"

# 13. Array lines in another table survive an add, byte for byte.
newhome arrays
put "$(cfg)" '[other]\nmatrix = [\n  [1, 2],\n  [3, 4],\n]\n'
put "$work/arrays.want" "[other]\nmatrix = [\n  [1, 2],\n  [3, 4],\n]\n\n[mcp_servers.kb]\nurl = \"$url\"\n"
run --name kb --url "$url" --no-login
check "add keeps array lines of another table" "$(same "$(cfg)" "$work/arrays.want")"

# 14. A failed write or backup is an error, and nothing is overwritten.
newhome ro
put "$(cfg)" 'model = "m1"\n'; cp "$(cfg)" "$work/ro.before"; chmod 444 "$(cfg)"
if [ -w "$(cfg)" ]; then
  echo "SKIP failed write of config.toml (this user can write a read only file)"
else
  run --name kb --url "$url" --no-login
  check "failed config write exits 1" "$([ "$code" -eq 1 ] && echo yes)"
  check "failed config write does not say Done" "$(printf '%s' "$out" | grep -q 'Done: added' || echo yes)"
  check "failed config write leaves the file" "$(same "$(cfg)" "$work/ro.before")"
fi
chmod 644 "$(cfg)"
newhome roag
put "$(agents)" '# Mine\n'; cp "$(agents)" "$work/roag.before"; chmod 444 "$(agents)"
if [ -w "$(agents)" ]; then
  echo "SKIP failed write of AGENTS.md (this user can write a read only file)"
else
  run --name kb --url "$url" --no-login
  check "failed AGENTS write exits 1" "$([ "$code" -eq 1 ] && echo yes)"
  check "failed AGENTS write does not say Done" "$(printf '%s' "$out" | grep -q 'Done: wrote' || echo yes)"
  check "failed AGENTS write leaves the file" "$(same "$(agents)" "$work/roag.before")"
fi
chmod 644 "$(agents)"
mkdir -p "$work/badcp"
printf '#!/usr/bin/env bash\nexit 1\n' > "$work/badcp/cp"; chmod +x "$work/badcp/cp"
newhome nobak
put "$(cfg)" 'model = "m1"\n'; cp "$(cfg)" "$work/nobak.before"
extrapath="$work/badcp"; run --name kb --url "$url" --no-login; extrapath=''
check "failed backup exits 1" "$([ "$code" -eq 1 ] && echo yes)"
check "failed backup leaves config.toml as it was" "$(same "$(cfg)" "$work/nobak.before")"

# 15. TOML keys are case sensitive, so other cases are other entries.
newhome case
put "$(cfg)" '[mcp_servers.KB]\nurl = "https://other.example/mcp"\n\n[MCP_SERVERS.kb]\nurl = "https://third.example/mcp"\n'
run --name kb --url "$url" --no-login
check "other case is not an existing entry" "$([ "$code" -eq 0 ] && [ "$(count '[mcp_servers.kb]' "$(cfg)")" = 1 ] && grep -q -F 'https://other.example/mcp' "$(cfg)" && grep -q -F 'https://third.example/mcp' "$(cfg)" && echo yes)"

# 16. Line endings: a CRLF file stays CRLF and a rerun changes nothing.
newhome crlf
put "$(cfg)" 'model = "m1"\r\n\r\n[profiles.a]\r\nx = 1\r\n'
put "$(agents)" '# Mine\r\n\r\nBe brief.\r\n'
run --name kb --url "$url" --no-login
check "CRLF config stays CRLF" "$([ "$(pnum '\r' "$(cfg)")" -gt 0 ] && [ "$(pnum '\r' "$(cfg)")" = "$(pnum '\n' "$(cfg)")" ] && echo yes)"
check "CRLF AGENTS.md stays CRLF" "$([ "$(pnum '\r' "$(agents)")" -gt 0 ] && [ "$(pnum '\r' "$(agents)")" = "$(pnum '\n' "$(agents)")" ] && echo yes)"
check "CRLF entry present" "$([ "$(count '[mcp_servers.kb]' "$(cfg)")" = 1 ] && echo yes)"
before=$(find "$h" -type f | sort | xargs cat | cksum)
run --name kb --url "$url" --no-login
after=$(find "$h" -type f | sort | xargs cat | cksum)
check "CRLF rerun exits 0" "$([ "$code" -eq 0 ] && echo yes)"
check "CRLF rerun changes nothing" "$([ "$before" = "$after" ] && echo yes)"
check "CRLF rerun keeps one block" "$([ "$(count 'kb-server begin: kb' "$(agents)")" = 1 ] && echo yes)"
run --name kb --url 'https://second.example/mcp' --no-login --replace
check "CRLF replace stays CRLF" "$([ "$(pnum '\r' "$(cfg)")" = "$(pnum '\n' "$(cfg)")" ] && grep -q -F 'second.example' "$(cfg)" && echo yes)"

# 17. A block in the middle of AGENTS.md is replaced where it is.
newhome mid
put "$(agents)" '# Top\n\n<!-- kb-server begin: kb -->\nold text\n<!-- kb-server end: kb -->\n\n# Bottom\nmore\n'
run --name kb --url "$url" --no-login
check "block replaced in place" "$(awk '/kb-server begin: kb/{b=NR} /^# Bottom/{t=NR} END{exit !(b>0 && t>b)}' "$(agents)" && ! grep -q 'old text' "$(agents)" && [ "$(count 'kb-server begin: kb' "$(agents)")" = 1 ] && grep -q '^more$' "$(agents)" && echo yes)"
before=$(cat "$(agents)" | cksum)
run --name kb --url "$url" --no-login
check "rerun leaves the block where it is" "$([ "$before" = "$(cat "$(agents)" | cksum)" ] && echo yes)"

# 18. A backup is a byte for byte copy, and never overwrites an older one.
newhome bak
put "$(cfg)" 'model = "m1"\n'; put "$(agents)" '# Mine\n'
cp "$(cfg)" "$work/bak.cfg"; cp "$(agents)" "$work/bak.ag"
stampenv=fixed; run --name kb --url "$url" --no-login
check "config backup is byte identical" "$(same "$h/.codex/config.toml.bak-fixed" "$work/bak.cfg")"
check "AGENTS backup is byte identical" "$(same "$h/.codex/AGENTS.md.bak-fixed" "$work/bak.ag")"
run --name kb --url 'https://second.example/mcp' --no-login --replace
stampenv=''
check "second backup in the same second keeps the first" "$(cmp -s "$h/.codex/config.toml.bak-fixed" "$work/bak.cfg" && [ "$(ls "$h/.codex" | grep -c '^config.toml.bak-')" = 2 ] && echo yes)"

echo "$pass passed, $failn failed"
[ "$failn" -eq 0 ]
