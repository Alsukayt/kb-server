#!/usr/bin/env bash
# Fails on an em dash, an en dash or an emoji in any tracked text file
# (md, rs, toml, yml, yaml, ps1, sh, txt), with file and line.
# Emoji means code points U+1F300 to U+1FAFF and U+2600 to U+27BF.
set -u -o pipefail
cd "$(dirname "$0")/.."
pattern='\xe2\x80[\x93\x94]|\xe2[\x98-\x9e][\x80-\xbf]|\xf0\x9f[\x8c-\xab][\x80-\xbf]'
bad=0
while IFS= read -r f; do
  [ -f "$f" ] || continue
  out=$(LC_ALL=C grep -n -P -e "$pattern" "$f") && { printf '%s\n' "$out" | cut -d: -f1 | sed "s|^|$f:|; s|\$|: dash or emoji found|"; bad=1; }
done < <(git ls-files --cached --others --exclude-standard '*.md' '*.rs' '*.toml' '*.yml' '*.yaml' '*.ps1' '*.sh' '*.txt')
[ "$bad" -eq 0 ] && echo "docs style ok"
exit "$bad"
