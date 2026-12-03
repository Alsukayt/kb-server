#!/usr/bin/env bash
# Runs every local check in order. Output goes to logs/check.log.
set -u -o pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
log=logs/check.log
: > "$log"
fail=0; total=0
step() {
  name=$1; shift
  total=$((total + 1))
  echo "=== $name" >> "$log"
  if "$@" >> "$log" 2>&1; then echo "PASS $name"; else echo "FAIL $name"; fail=$((fail + 1)); fi
}
step "fmt" cargo fmt --all --check
step "clippy" cargo clippy --workspace --all-targets -- -D warnings
step "test" cargo test --workspace
step "wasm32 build" cargo build --workspace --target wasm32-unknown-unknown
step "core dependencies" bash scripts/core-deps.sh
step "guard removal" bash scripts/remove-guards.sh
step "docs style" bash scripts/docs-style.sh
step "self test" bash scripts/selftest.sh
if [ "$fail" -eq 0 ]; then echo "PASS total ($total steps)"; else echo "FAIL total ($fail of $total steps failed, see $log)"; exit 1; fi
