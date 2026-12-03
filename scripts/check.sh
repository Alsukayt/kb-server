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
# A release build of kb-keys holds no test only random source (compile check in tools/kb-keys/src/lib.rs).
step "kb-keys release build" cargo build -p kb-keys --release --features release-check
# The Worker crate has its own Cargo.lock and builds for wasm32 only (see its Cargo.toml).
step "worker fmt" bash -c 'cargo fmt --manifest-path src/adapters/platform/cloudflare/worker/Cargo.toml --check && cargo fmt --manifest-path src/adapters/platform/cloudflare/tools/wbg/Cargo.toml --check'
step "worker clippy (wasm32)" cargo clippy --locked --manifest-path src/adapters/platform/cloudflare/worker/Cargo.toml --target wasm32-unknown-unknown -- -D warnings
step "core dependencies" bash scripts/core-deps.sh
step "guard removal" bash scripts/remove-guards.sh
step "docs style" bash scripts/docs-style.sh
step "self test" bash scripts/selftest.sh
if [ "$fail" -eq 0 ]; then echo "PASS total ($total steps)"; else echo "FAIL total ($fail of $total steps failed, see $log)"; exit 1; fi
