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
# Exit codes: 0 done, 1 bad input or error, 2 an entry with this name exists,
# or a form of one that this script does not edit. A file in a shape it does
# not fully understand is never edited: the script says so and stops.
set -u
export LC_ALL=C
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
case "$name" in
  *[!A-Za-z0-9_-]*) die "the name may hold only letters, digits, - and _" ;;
  [!A-Za-z0-9]*) die "the name must start with a letter or a digit" ;;
esac
case "$url" in
  *[[:cntrl:]]*|*'"'*|*" "*|*'\'*) die "the url may not hold a quote, a backslash, a space or a control character such as a tab or a line break" ;;
esac
re_http='^http://(localhost|127\.0\.0\.1)(:[0-9]+)?(/|$)'
case "$url" in
  https://?*) ;;
  *) [[ $url =~ $re_http ]] || die "the url must start with https://, or be http:// with the host localhost or 127.0.0.1" ;;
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
stamp=${KB_SETUP_STAMP:-$(date +%Y%m%d-%H%M%S)}
tmp=$(mktemp -d) || die "cannot make a temporary folder"
trap 'rm -rf "$tmp"' EXIT

say() { echo "$*"; }
act() { if [ "$dry" -eq 1 ]; then say "Would: $*"; else say "Done: $*"; fi; }

# Backups never overwrite an older one: a number is added when the name is taken.
free_name() {
  free=$1; k=1
  while [ -e "$free" ]; do free="$1-$k"; k=$((k + 1)); done
}
make_backup() {
  free_name "$1.bak-$stamp"
  if cp "$1" "$free" 2>/dev/null && cmp -s "$1" "$free"; then
    say "Backup: $free"
  else
    rm -f "$free"
    die "cannot back up $1, so nothing was changed there"
  fi
}

# Reads a file into the array F_LINES without line endings. Sets F_EOL to the
# file's own line ending and F_FINAL to 1 when the last line ends the line.
# A file that mixes line endings is refused.
cr=$'\r'
F_LINES=(); F_EOL=$'\n'; F_FINAL=1
load_file() {
  F_LINES=(); F_EOL=$'\n'; F_FINAL=1
  [ -e "$1" ] || return 0
  [ -f "$1" ] || die "$1 is not a regular file"
  local ncr nlf line
  ncr=$(tr -cd '\r' < "$1" | wc -c | tr -d ' ')
  nlf=$(tr -cd '\n' < "$1" | wc -c | tr -d ' ')
  if [ "$ncr" -gt 0 ]; then
    [ "$ncr" -eq "$nlf" ] || die "$1 mixes line endings. Nothing was changed. Make them all the same and run again."
    F_EOL=$'\r\n'
  fi
  if [ -s "$1" ] && [ -n "$(tail -c 1 "$1")" ]; then F_FINAL=0; fi
  while IFS= read -r line || [ -n "$line" ]; do
    F_LINES+=("${line%"$cr"}")
  done < "$1"
}
OUT=()
# Writes the array OUT to the file $1, ending each line with F_EOL. The last
# line ends it only when $2 is 1.
write_out() {
  local n=${#OUT[@]} i
  { : > "$1"; } 2>/dev/null || return 1
  for ((i = 0; i < n; i++)); do
    if [ $((i + 1)) -lt "$n" ] || [ "$2" -eq 1 ]; then
      printf '%s%s' "${OUT[$i]}" "$F_EOL" >> "$1" || return 1
    else
      printf '%s' "${OUT[$i]}" >> "$1" || return 1
    fi
  done
  return 0
}
is_blank() { [[ $1 =~ ^[[:space:]]*$ ]]; }
is_comment() { [[ $1 =~ ^[[:space:]]*# ]]; }
trim_end() { local s=$1; while [[ $s =~ [[:space:]]$ ]]; do s=${s%?}; done; printf '%s' "$s"; }

# --- 1. config.toml: look at it first, change nothing yet --------------------
want_hdr="[mcp_servers.$name]"
want_url="url = \"$url\""
re_exact='^[[:space:]]*\[mcp_servers\.('"$name"'|"'"$name"'")\][[:space:]]*(#.*)?$'
q="(\"$name\"|'$name'|$name)"
re_any='^[[:space:]]*\[\[?[[:space:]]*mcp_servers[[:space:]]*\.[[:space:]]*'"$q"'[[:space:]]*(\.|\])'
re_mcps='^[[:space:]]*\[[[:space:]]*mcp_servers[[:space:]]*\]'
re_inbody='^[[:space:]]*'"$q"'[[:space:]]*(=|\.)'
re_dotted='^[[:space:]]*mcp_servers[[:space:]]*\.[[:space:]]*'"$q"'[[:space:]]*(\.|=)'
re_inline='^[[:space:]]*mcp_servers[[:space:]]*='
re_header='^[[:space:]]*\['
re_simple='^[[:space:]]*[A-Za-z0-9_-]+[[:space:]]*=[[:space:]]*("[^"\\]*"|'"'"'[^'"'"']*'"'"'|[A-Za-z0-9_.+:-]+|\[[^][]*\]|\{[^{}]*\})[[:space:]]*(#.*)?$'

load_file "$cfg"
cn=${#F_LINES[@]}
c_eol=$F_EOL; c_final=$F_FINAL
cur=root; c_start=-1; c_exact=0; c_odd=''; c_oddn=0
for ((i = 0; i < cn; i++)); do
  line=${F_LINES[$i]}
  if [[ $line =~ $re_header ]]; then
    if [[ $line =~ $re_exact ]]; then
      c_exact=$((c_exact + 1)); [ "$c_start" -ge 0 ] || c_start=$i
      cur=other
    elif [[ $line =~ $re_any ]]; then
      [ -n "$c_odd" ] || { c_odd=$line; c_oddn=$((i + 1)); }
      cur=other
    elif [[ $line =~ $re_mcps ]]; then cur=mcps
    else cur=other
    fi
    continue
  fi
  case "$cur" in
    mcps) if [[ $line =~ $re_inbody ]] && [ -z "$c_odd" ]; then c_odd=$line; c_oddn=$((i + 1)); fi ;;
    root) if { [[ $line =~ $re_dotted ]] || [[ $line =~ $re_inline ]]; } && [ -z "$c_odd" ]; then c_odd=$line; c_oddn=$((i + 1)); fi ;;
  esac
done
if [ "$c_exact" -gt 1 ] && [ -z "$c_odd" ]; then c_odd=${F_LINES[$c_start]}; c_oddn=$((c_start + 1)); fi
if [ -n "$c_odd" ]; then
  say "Config: $cfg already holds an entry named $name, or a setting that may hold it, in a form this script does not edit:"
  say "  line $c_oddn: $c_odd"
  say "Nothing was changed. Edit the file by hand."
  exit 2
fi

cfg_mode=add   # add, replace or set
if [ "$c_start" -ge 0 ]; then
  c_end=$cn
  for ((i = c_start + 1; i < cn; i++)); do
    if [[ ${F_LINES[$i]} =~ $re_header ]]; then c_end=$i; break; fi
  done
  c_tail=$c_end   # first line of the blank and comment lines kept after the entry
  while [ "$c_tail" -gt $((c_start + 1)) ]; do
    l=${F_LINES[$((c_tail - 1))]}
    if is_blank "$l" || is_comment "$l"; then c_tail=$((c_tail - 1)); else break; fi
  done
  hdr=$(trim_end "${F_LINES[$c_start]}")
  keys=(); simple=1; badn=0; badl=''
  for ((i = c_start + 1; i < c_tail; i++)); do
    l=${F_LINES[$i]}
    is_blank "$l" && continue
    is_comment "$l" && continue
    keys+=("$(trim_end "$l")")
    if ! [[ $l =~ $re_simple ]] && [ "$simple" -eq 1 ]; then simple=0; badn=$((i + 1)); badl=$l; fi
  done
  if [ "$hdr" = "$want_hdr" ] && [ "${#keys[@]}" -eq 1 ] && [ "${keys[0]}" = "$want_url" ]; then
    say "Config: the entry $name is already set."
    cfg_mode=set
  elif [ "$replace" -eq 0 ]; then
    say "Config: an entry named $name already exists in $cfg:"
    for ((i = c_start; i < c_tail; i++)); do say "  ${F_LINES[$i]}"; done
    say "Nothing was changed. Run again with --replace to replace it."
    exit 2
  elif [ "$simple" -eq 0 ]; then
    say "Config: the entry $name in $cfg holds a line this script cannot replace safely:"
    say "  line $badn: $badl"
    say "Nothing was changed. Edit the file by hand."
    exit 2
  else
    cfg_mode=replace
  fi
fi
OUT=()
if [ "$cfg_mode" = replace ]; then
  for ((i = 0; i < c_start; i++)); do OUT+=("${F_LINES[$i]}"); done
  OUT+=("$want_hdr" "$want_url")
  for ((i = c_tail; i < c_end; i++)); do OUT+=("${F_LINES[$i]}"); done
  if [ "$c_tail" -eq "$c_end" ] && [ "$c_end" -lt "$cn" ]; then OUT+=(""); fi
  for ((i = c_end; i < cn; i++)); do OUT+=("${F_LINES[$i]}"); done
  c_out_final=$c_final
elif [ "$cfg_mode" = add ]; then
  m=$cn
  while [ "$m" -gt 0 ] && is_blank "${F_LINES[$((m - 1))]}"; do m=$((m - 1)); done
  for ((i = 0; i < m; i++)); do OUT+=("${F_LINES[$i]}"); done
  [ "$m" -gt 0 ] && OUT+=("")
  OUT+=("$want_hdr" "$want_url")
  c_out_final=1
fi
if [ "$cfg_mode" != set ]; then
  write_out "$tmp/config.new" "$c_out_final" || die "cannot write a temporary file"
fi

# --- 3. AGENTS.md: look at it first, change nothing yet ----------------------
begin="<!-- kb-server begin: $name -->"
end="<!-- kb-server end: $name -->"
BLOCK=("$begin"
  "The notes server is the MCP server \`$name\`. Use its kb_* tools for the"
  "user's notes, and read the rules kb_router returns before you write."
  "The skill \`kb-notes\` says how to work with the notes.")
[ -n "$extra_name" ] && BLOCK+=("The skill \`$extra_name\` holds the user's own notes rules.")
BLOCK+=("$end")

load_file "$agents"
an=${#F_LINES[@]}
a_exists=0; [ -f "$agents" ] && a_exists=1
nb=0; ne=0; bi=-1; ei=-1
for ((i = 0; i < an; i++)); do
  if [ "${F_LINES[$i]}" = "$begin" ]; then nb=$((nb + 1)); bi=$i; fi
  if [ "${F_LINES[$i]}" = "$end" ]; then ne=$((ne + 1)); ei=$i; fi
done
if ! { [ "$nb" -eq 0 ] && [ "$ne" -eq 0 ]; } && ! { [ "$nb" -eq 1 ] && [ "$ne" -eq 1 ] && [ "$bi" -lt "$ei" ]; }; then
  die "$agents holds the markers for $name in a way this script does not edit (it needs one begin line and, after it, one end line). Nothing was changed. Fix the file by hand."
fi
OUT=()
if [ "$nb" -eq 1 ]; then
  for ((i = 0; i < bi; i++)); do OUT+=("${F_LINES[$i]}"); done
  OUT+=("${BLOCK[@]}")
  for ((i = ei + 1; i < an; i++)); do OUT+=("${F_LINES[$i]}"); done
  a_final=$F_FINAL
else
  m=$an
  while [ "$m" -gt 0 ] && is_blank "${F_LINES[$((m - 1))]}"; do m=$((m - 1)); done
  for ((i = 0; i < m; i++)); do OUT+=("${F_LINES[$i]}"); done
  [ "$m" -gt 0 ] && OUT+=("")
  OUT+=("${BLOCK[@]}")
  a_final=1
fi
write_out "$tmp/agents.new" "$a_final" || die "cannot write a temporary file"
ag_mode=change
if [ "$a_exists" -eq 1 ] && cmp -s "$tmp/agents.new" "$agents"; then ag_mode=set; fi

# --- Now the changes, in order -----------------------------------------------
# 1. config.toml
if [ "$cfg_mode" != set ]; then
  verb=add; past=added
  if [ "$cfg_mode" = replace ]; then verb=replace; past=replaced; fi
  if [ "$dry" -eq 1 ]; then
    say "Would: $verb this in $cfg:"
    say "  $want_hdr"; say "  $want_url"
    [ -f "$cfg" ] && say "Would: back up $cfg to $cfg.bak-$stamp"
  else
    mkdir -p "$codex_dir" || die "cannot make $codex_dir"
    if [ -f "$cfg" ]; then make_backup "$cfg"; fi
    cat "$tmp/config.new" > "$cfg" 2>/dev/null || die "cannot write $cfg. Nothing was lost: the backup is a full copy."
    say "Done: $past the entry $name in $cfg"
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
    mkdir -p "$codex_dir/skills-backup" || die "cannot make the skills backup folder"
    free_name "$codex_dir/skills-backup/$2.bak-$stamp"
    mv "$dst" "$free" || die "cannot back up $dst"
    say "Backup: $free"
  fi
  cp -R "$src" "$dst" || die "cannot copy the skill $2"
  say "Done: copied the skill $2 to $dst"
}
copy_skill "$skill_src" kb-notes
[ -n "$extra_name" ] && copy_skill "$extra" "$extra_name"

# --- 3. AGENTS.md -----------------------------------------------------------
if [ "$ag_mode" = set ]; then
  say "AGENTS.md: the block for $name is already set."
elif [ "$dry" -eq 1 ]; then
  say "Would: write this block in $agents:"
  printf '  %s\n' "${BLOCK[@]}"
  [ -f "$agents" ] && say "Would: back up $agents to $agents.bak-$stamp"
else
  mkdir -p "$codex_dir" || die "cannot make $codex_dir"
  if [ -f "$agents" ]; then make_backup "$agents"; fi
  cat "$tmp/agents.new" > "$agents" 2>/dev/null || die "cannot write $agents. Nothing was lost: the backup is a full copy."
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
