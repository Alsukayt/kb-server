#!/usr/bin/env bash
# Sets up Codex on this machine for a kb-server that is already running.
#
#   bash scripts/setup-codex.sh --name <name> --url https://<your-worker>.workers.dev/mcp
#
# Options:
#   --name <name>         Name of the server entry, for example kb.
#   --url <url>           Server address, ending in /mcp.
#   --extra-skill <dir>   A second skill folder to copy. It needs a SKILL.md.
#   --replace             Replace an existing entry with the same name.
#   --dry-run             Print what would change and change nothing.
#   --no-login            Print the login command instead of running it.
#
# In order it: adds the entry to ~/.codex/config.toml, copies skill/kb-notes
# (and the extra skill) into ~/.codex/skills, adds a block to
# ~/.codex/AGENTS.md, and runs codex mcp login <name>. It handles no token or
# secret. config.toml and AGENTS.md are copied to a .bak-<date> file before a
# change. A rerun with the same input changes nothing.
# Exit codes: 0 done, 1 bad input or error, 2 an entry with this name exists.
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(dirname "$here")

name=''; url=''; extra=''; replace=0; dry=0; nologin=0
die() { echo "Error: $*" >&2; exit 1; }
while [ $# -gt 0 ]; do
  case "$1" in
    --name) [ $# -ge 2 ] || die "--name needs a value"; name=$2; shift 2 ;;
    --url) [ $# -ge 2 ] || die "--url needs a value"; url=$2; shift 2 ;;
    --extra-skill) [ $# -ge 2 ] || die "--extra-skill needs a value"; extra=$2; shift 2 ;;
    --replace) replace=1; shift ;;
    --dry-run) dry=1; shift ;;
    --no-login) nologin=1; shift ;;
    *) die "unknown option $1" ;;
  esac
done

[ -n "$name" ] || die "--name is required"
[ -n "$url" ] || die "--url is required"
case "$name" in *[!A-Za-z0-9_-]*) die "the name may hold only letters, digits, - and _" ;; esac
nl='
'
case "$url" in *'"'*|*"$nl"*|*' '*|*'\'*) die "the url may not hold a quote, a backslash, a space or a line break" ;; esac
case "$url" in
  https://*|http://localhost*|http://127.0.0.1*) ;;
  *) die "the url must start with https://" ;;
esac
skill_src="$repo/skill/kb-notes"
[ -f "$skill_src/SKILL.md" ] || die "the template skill folder is missing: $skill_src"
extra_name=''
if [ -n "$extra" ]; then
  [ -f "$extra/SKILL.md" ] || die "the extra skill folder needs a SKILL.md: $extra"
  extra_name=$(basename "$(cd "$extra" && pwd)")
  case "$extra_name" in *[!A-Za-z0-9_-]*) die "the extra skill folder name may hold only letters, digits, - and _" ;; esac
  [ "$extra_name" != "kb-notes" ] || die "the extra skill folder may not be named kb-notes"
fi
[ -n "${HOME:-}" ] || die "HOME is not set"

codex_dir="$HOME/.codex"
cfg="$codex_dir/config.toml"
agents="$codex_dir/AGENTS.md"
stamp=$(date +%Y%m%d-%H%M%S)
tmp=$(mktemp -d) || die "cannot make a temporary folder"
trap 'rm -rf "$tmp"' EXIT

say() { echo "$*"; }
act() { if [ "$dry" -eq 1 ]; then say "Would: $*"; else say "Done: $*"; fi; }

# --- 1. config.toml ---------------------------------------------------------
header_re="^[[:space:]]*\\[mcp_servers\\.(${name}|\"${name}\")\\][[:space:]]*(#.*)?\$"
want="[mcp_servers.$name]
url = \"$url\""
old=''
[ -f "$cfg" ] && old=$(cat "$cfg")
# The existing table: its header and the lines up to the next table header.
existing=$(printf '%s\n' "$old" | HDR_RE="$header_re" awk '
  $0 ~ ENVIRON["HDR_RE"] { on = 1; print; next }
  on && /^[[:space:]]*\[/ { on = 0 }
  on { print }')
cfg_new_needed=1
if [ -n "$existing" ]; then
  trimmed=$(printf '%s\n' "$existing" | grep -v '^[[:space:]]*$' | sed 's/[[:space:]]*$//')
  if [ "$trimmed" = "$want" ]; then
    say "Config: the entry $name is already set."
    cfg_new_needed=0
  elif [ "$replace" -eq 0 ]; then
    say "Config: an entry named $name already exists in $cfg:"
    printf '%s\n' "$existing" | sed 's/^/  /'
    say "Nothing was changed. Run again with --replace to replace it."
    exit 2
  fi
fi
if [ "$cfg_new_needed" -eq 1 ]; then
  rest="$old"
  if [ -n "$existing" ]; then
    rest=$(printf '%s\n' "$old" | HDR_RE="$header_re" awk '
      $0 ~ ENVIRON["HDR_RE"] { skip = 1; next }
      skip && /^[[:space:]]*\[/ { skip = 0 }
      !skip { print }')
  fi
  if [ -n "$rest" ]; then newcfg=$(printf '%s\n\n%s\n' "$rest" "$want"); else newcfg=$(printf '%s\n' "$want"); fi
  if [ "$dry" -eq 1 ]; then
    say "Would: $( [ -n "$existing" ] && echo replace || echo add ) this in $cfg:"
    printf '%s\n' "$want" | sed 's/^/  /'
    [ -f "$cfg" ] && say "Would: back up $cfg to $cfg.bak-$stamp"
  else
    mkdir -p "$codex_dir" || die "cannot make $codex_dir"
    if [ -f "$cfg" ]; then cp "$cfg" "$cfg.bak-$stamp" && say "Backup: $cfg.bak-$stamp"; fi
    printf '%s\n' "$newcfg" > "$cfg"
    say "Done: $( [ -n "$existing" ] && echo replaced || echo added ) the entry $name in $cfg"
  fi
fi

# --- 2. skills --------------------------------------------------------------
same_dir() { diff -r -q "$1" "$2" >/dev/null 2>&1; }
copy_skill() {
  src=$1; dst="$codex_dir/skills/$2"
  if [ -d "$dst" ] && same_dir "$src" "$dst"; then say "Skill: $2 is already up to date."; return; fi
  if [ "$dry" -eq 1 ]; then
    say "Would: copy $src to $dst"
    [ -d "$dst" ] && say "Would: move the old $dst to $codex_dir/skills-backup/$2.bak-$stamp"
    return
  fi
  mkdir -p "$codex_dir/skills" || die "cannot make the skills folder"
  if [ -d "$dst" ]; then
    mkdir -p "$codex_dir/skills-backup" && mv "$dst" "$codex_dir/skills-backup/$2.bak-$stamp" || die "cannot back up $dst"
    say "Backup: $codex_dir/skills-backup/$2.bak-$stamp"
  fi
  cp -R "$src" "$dst" || die "cannot copy the skill $2"
  say "Done: copied the skill $2 to $dst"
}
copy_skill "$skill_src" kb-notes
[ -n "$extra_name" ] && copy_skill "$extra" "$extra_name"

# --- 3. AGENTS.md -----------------------------------------------------------
begin="<!-- kb-server begin: $name -->"
end="<!-- kb-server end: $name -->"
block="$begin
The notes server is the MCP server \`$name\`. Use its kb_* tools for the
user's notes, and read the rules kb_router returns before you write.
The skill \`kb-notes\` says how to work with the notes."
[ -n "$extra_name" ] && block="$block
The skill \`$extra_name\` holds the user's own notes rules."
block="$block
$end"
oldag=''
[ -f "$agents" ] && oldag=$(cat "$agents")
restag=$(printf '%s\n' "$oldag" | awk -v b="$begin" -v e="$end" '
  $0 == b { skip = 1; next }
  skip && $0 == e { skip = 0; next }
  !skip { print }')
if [ -n "$restag" ]; then newag=$(printf '%s\n\n%s\n' "$restag" "$block"); else newag=$(printf '%s\n' "$block"); fi
if [ -f "$agents" ] && [ "$newag" = "$oldag" ]; then
  say "AGENTS.md: the block for $name is already set."
elif [ "$dry" -eq 1 ]; then
  say "Would: write this block in $agents:"
  printf '%s\n' "$block" | sed 's/^/  /'
  [ -f "$agents" ] && say "Would: back up $agents to $agents.bak-$stamp"
else
  mkdir -p "$codex_dir" || die "cannot make $codex_dir"
  if [ -f "$agents" ]; then cp "$agents" "$agents.bak-$stamp" && say "Backup: $agents.bak-$stamp"; fi
  printf '%s\n' "$newag" > "$agents"
  say "Done: wrote the block for $name in $agents"
fi

# --- 4. login ---------------------------------------------------------------
if [ "$dry" -eq 1 ]; then
  say "Would: run codex mcp login $name"
elif [ "$nologin" -eq 1 ] || ! command -v codex >/dev/null 2>&1; then
  say "Next step: run this command and sign in in the browser:"
  say "  codex mcp login $name"
else
  say "Running: codex mcp login $name"
  codex mcp login "$name" || { say "The login did not finish. Run it again: codex mcp login $name"; exit 1; }
fi
exit 0
