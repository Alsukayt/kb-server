#!/usr/bin/env bash
# Fails on an em dash or an en dash in any markdown file, with file and line.
set -u
cd "$(dirname "$0")/.."
em=$(printf '\xe2\x80\x94')
en=$(printf '\xe2\x80\x93')
bad=0
while IFS= read -r f; do
  [ -f "$f" ] || continue
  out=$(grep -n -F -e "$em" -e "$en" "$f") && { printf '%s\n' "$out" | sed "s|^|$f:|"; bad=1; }
done < <(git ls-files --cached --others --exclude-standard '*.md')
[ "$bad" -eq 0 ] && echo "docs style ok"
exit "$bad"
