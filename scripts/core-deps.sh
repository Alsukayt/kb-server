#!/usr/bin/env bash
# Fails if the core's dependency tree holds a platform or provider library.
# The tree covers every target, every feature, normal and build dependencies.
# A crate is banned when its name contains a banned word. Crates that belong
# to this workspace are never banned.
set -u -o pipefail
cd "$(dirname "$0")/.."
words='wasm worker gloo js-sys web-sys reqwest hyper tokio octocrab ureq git2'
tree=$(cargo tree -p kb-core --target all --all-features -e normal,build --prefix none) || { echo "cargo tree failed"; exit 1; }
members=$(cargo tree --workspace --depth 0 --prefix none) || { echo "cargo tree failed"; exit 1; }
members=$(printf '%s\n' "$members" | awk '{print $1}')
names=$(printf '%s\n' "$tree" | awk '{print $1}' | grep -E '^[A-Za-z0-9_-]+$' | sort -u) || true
hits=''
for n in $names; do
  case $'\n'"$members"$'\n' in *$'\n'"$n"$'\n'*) continue ;; esac
  for w in $words; do
    case "$n" in *"$w"*) hits="$hits$n"$'\n'; break ;; esac
  done
done
if [ -n "$hits" ]; then
  echo "kb-core depends on banned libraries:"
  printf '%s' "$hits"
  exit 1
fi
echo "kb-core has no platform or provider dependency"
