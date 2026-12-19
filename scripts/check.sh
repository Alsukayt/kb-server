#!/usr/bin/env bash
# Runs every local check in order. Output goes to logs/check.log.
set -u -o pipefail
cd "$(dirname "$0")/.."
bash scripts/disk-check.sh || exit 1
mkdir -p logs
log=logs/check.log
: > "$log"
fail=0; total=0
# KB_SKIP_GUARDS=1 skips the guard removal step. CI sets it in its check job
# and runs the guard removal in its own sharded jobs. Anywhere else a skipped
# guard step would be a check that never ran, so it is refused.
skip_guards=0
if [ "${KB_SKIP_GUARDS:-}" != "" ]; then
  if [ "${KB_SKIP_GUARDS}" = "1" ] && [ "${GITHUB_ACTIONS:-}" = "true" ]; then
    skip_guards=1
  else
    echo "KB_SKIP_GUARDS is allowed only as 1 in CI, where the guard jobs run elsewhere. Unset it to run every check."; exit 1
  fi
fi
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
if [ "$skip_guards" -eq 1 ]; then
  total=$((total + 1)); echo "SKIP guard removal (run by the guard jobs)"; echo "=== guard removal (skipped)" >> "$log"
else
  step "guard removal" bash scripts/remove-guards.sh
fi
step "docs style" bash scripts/docs-style.sh
step "self test" bash scripts/selftest.sh
step "setup codex test" bash scripts/test-setup-codex.sh
if [ "$fail" -eq 0 ]; then echo "PASS total ($total steps)"; else echo "FAIL total ($fail of $total steps failed, see $log)"; exit 1; fi
