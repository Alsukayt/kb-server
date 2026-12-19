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
  out=$(HOME="$h" USERPROFILE="$h" CODEX_HOME='' KB_FAKE_CODEX_LOG="$work/codex.log" \
    PATH="$work/bin:$PATH" bash "$script" "$@" 2>&1); code=$?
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

# 7. Bad input is refused and writes nothing.
newhome badin
run --name kb --url 'https://x.example/mcp"
[evil]'
check "url with a quote refused" "$([ "$code" -eq 1 ] && [ ! -e "$h/.codex" ] && echo yes)"
run --name 'bad name' --url "$url"
check "name with a space refused" "$([ "$code" -eq 1 ] && [ ! -e "$h/.codex" ] && echo yes)"
run --name kb --url 'ftp://x.example/mcp'
check "non https url refused" "$([ "$code" -eq 1 ] && [ ! -e "$h/.codex" ] && echo yes)"

# 8. Without the switch, no codex on the path means the command is printed.
newhome nologin
: > "$work/codex.log"
run --name kb --url "$url" --no-login
check "no-login prints the login command" "$(printf '%s' "$out" | grep -q -F 'codex mcp login kb' && [ ! -s "$work/codex.log" ] && echo yes)"

echo "$pass passed, $failn failed"
[ "$failn" -eq 0 ]
