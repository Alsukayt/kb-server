#!/usr/bin/env bash
# Fails if the core's dependency tree holds a platform or provider library.
set -u
cd "$(dirname "$0")/.."
banned='worker|worker-[a-z0-9_-]+|reqwest|wasm-bindgen|wasm-bindgen-[a-z0-9_-]+|js-sys|web-sys|tokio|tokio-[a-z0-9_-]+'
tree=$(cargo tree -p kb-core -e normal --prefix none) || { echo "cargo tree failed"; exit 1; }
hits=$(printf '%s\n' "$tree" | awk '{print $1}' | grep -E "^($banned)\$" | sort -u)
if [ -n "$hits" ]; then
  echo "kb-core depends on banned libraries:"
  printf '%s\n' "$hits"
  exit 1
fi
echo "kb-core has no platform or provider dependency"
