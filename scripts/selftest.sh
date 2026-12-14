#!/usr/bin/env bash
# Self test for the check scripts. Each scenario builds a broken copy of the
# repository in a temporary folder, runs the real script there and asserts the
# expected outcome. The real files are never edited. Prints one PASS or FAIL
# line per scenario and a total. Exits 1 on any FAIL.
set -u -o pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
export PATH="$HOME/.cargo/bin:$PATH"
mkdir -p "$root/target/selftest"
CARGO_TARGET_DIR=$(cygpath -m "$root/target/selftest" 2>/dev/null || echo "$root/target/selftest")
export CARGO_TARGET_DIR
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
pass=0; failn=0
out=''; code=0

em=$(printf '\xe2\x80\x94')
emoji=$(printf '\xf0\x9f\x98\x80')

fresh() {
  d="$work/$1"; rm -rf "$d"; mkdir -p "$d"
  (cd "$root" && git ls-files --cached --others --exclude-standard -z |
    while IFS= read -r -d '' f; do
      [ -f "$f" ] || continue
      mkdir -p "$d/$(dirname "$f")"; cp "$f" "$d/$f"
    done)
  git -C "$d" init -q
}
fp() { cygpath -m "$work/fake/$1" 2>/dev/null || echo "$work/fake/$1"; }
fake() {
  mkdir -p "$work/fake/$1/src"
  printf '[package]\nname = "%s"\nversion = "0.0.1"\nedition = "2024"\n' "$1" > "$work/fake/$1/Cargo.toml"
  : > "$work/fake/$1/src/lib.rs"
}
run() { d=$1; shift; out=$(cd "$d" && "$@" 2>&1); code=$?; }
check() {
  name=$1; shift
  if "$@"; then echo "PASS $name"; pass=$((pass + 1)); else echo "FAIL $name"; failn=$((failn + 1)); fi
}
failed_with() { [ "$code" -ne 0 ] && printf '%s' "$out" | grep -Fq -- "$1"; }
ok_with() { [ "$code" -eq 0 ] && printf '%s' "$out" | grep -Fq -- "$1"; }

# Core dependency scenarios.
deps_case() { # name, toml appended to kb-core, expected hit
  fresh "$1"; printf '%s\n' "$2" >> "$work/$1/src/core/Cargo.toml"
  run "$work/$1" bash scripts/core-deps.sh
}
fake wasm-bindgen; fake tokio; fake reqwest; fake serde-wasm-bindgen
fake serde; fake hkdf; fake chacha20poly1305

deps_case deps-target "[target.'cfg(target_arch = \"wasm32\")'.dependencies.wasm-bindgen]
path = \"$(fp wasm-bindgen)\""
check "core deps: target specific dependency fails" failed_with wasm-bindgen

deps_case deps-optional "[dependencies.tokio]
path = \"$(fp tokio)\"
optional = true"
check "core deps: optional dependency fails" failed_with tokio

fresh deps-build
printf '[build-dependencies.reqwest]\npath = "%s"\n' "$(fp reqwest)" >> "$work/deps-build/src/core/Cargo.toml"
printf 'fn main() {}\n' > "$work/deps-build/src/core/build.rs"
run "$work/deps-build" bash scripts/core-deps.sh
check "core deps: build dependency fails" failed_with reqwest

deps_case deps-substring "[dependencies.serde-wasm-bindgen]
path = \"$(fp serde-wasm-bindgen)\""
check "core deps: banned word inside a name fails" failed_with serde-wasm-bindgen

deps_case deps-allowed "[dependencies.serde]
path = \"$(fp serde)\"
[dependencies.hkdf]
path = \"$(fp hkdf)\"
[dependencies.chacha20poly1305]
path = \"$(fp chacha20poly1305)\""
check "core deps: serde, hkdf and chacha20poly1305 are allowed" ok_with "no platform"

fresh deps-member
mkdir -p "$work/deps-member/src/extra/src"
printf '[package]\nname = "kb-wasm-util"\nversion = "0.0.1"\nedition = "2024"\n' > "$work/deps-member/src/extra/Cargo.toml"
: > "$work/deps-member/src/extra/src/lib.rs"
sed -i 's|    "src/core",|    "src/core",\n    "src/extra",|' "$work/deps-member/Cargo.toml"
printf '[dependencies.kb-wasm-util]\npath = "../extra"\n' >> "$work/deps-member/src/core/Cargo.toml"
run "$work/deps-member" bash scripts/core-deps.sh
check "core deps: a workspace crate is never banned" ok_with "no platform"

fresh deps-clean
run "$work/deps-clean" bash scripts/core-deps.sh
check "core deps: the clean tree passes" ok_with "no platform"

# Guard harness scenarios, all on one copy with a feature g in kb-core.
fresh guards
cat > "$work/guards/src/core/Cargo.toml" <<'EOF'
[package]
name = "kb-core"
version.workspace = true
edition.workspace = true
license.workspace = true
rust-version.workspace = true

[features]
# Other workspace crates ask kb-core for this feature, as the GitHub
# adapter does for its tests. The fake must offer it to resolve.
test-support = []
rust-cipher = []
g = []

[dependencies]

[lints]
workspace = true
EOF
cat > "$work/guards/src/core/src/lib.rs" <<'EOF'
//! Self test crate.
#[cfg(test)]
mod other {
    #[test]
    fn my_guard() {
        assert!(!cfg!(feature = "g"));
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn real_guard() {
        assert!(!cfg!(feature = "g"));
    }
    #[test]
    fn noop() {}
}
EOF
guards() { printf "$1" > "$work/guards/scripts/guards.txt"; run "$work/guards" bash scripts/remove-guards.sh; }

guards ''
check "guards: an empty file fails" failed_with "NO GUARDS"
guards '# only a comment\n\n# another\n'
check "guards: only comments fails" failed_with "NO GUARDS"
guards '# c\nallow-empty\n'
check "guards: allow-empty alone passes" ok_with "0 guards"
guards 'allow-empty\nkb-core g real_guard\n'
check "guards: allow-empty with a guard still runs it" ok_with "noticed: kb-core g (real_guard)"
guards 'allow-empty\nkb-core g noop\n'
check "guards: allow-empty with an unnoticed guard fails" failed_with "NOT NOTICED"
guards 'kb-core g noop'
check "guards: last line without newline is checked" failed_with "NOT NOTICED"
guards 'kb-core g real_guard'
check "guards: last line without newline can be noticed" ok_with "noticed"
guards 'kb-core g\n'
check "guards: a line with two fields fails" failed_with "BAD LINE"
guards 'kb-core g guard\n'
check "guards: guard does not match other::my_guard" failed_with "NOT NOTICED"
guards 'kb-core g my_guard\n'
check "guards: a module prefixed test is noticed" ok_with "noticed"
guards 'kb-core g real_guard\r\n'
check "guards: a CRLF line is read" ok_with "noticed"

# A fake cargo prints a canned run: parallel tests can split the line
# "test x ... FAILED" with other output, so only the summary is reliable.
mkdir -p "$work/fakecargo"
cat > "$work/fakecargo/cargo" <<'EOF2'
#!/usr/bin/env bash
case " $* " in *" --features "*) cat "$FAKE_CARGO_OUT"; exit 101 ;; esac
exit 0
EOF2
chmod +x "$work/fakecargo/cargo"
fake_guards() { # guards line, canned output
  printf '%s\n' "$1" > "$work/guards/scripts/guards.txt"
  printf "$2" > "$work/fakecargo/out.txt"
  run "$work/guards" env PATH="$work/fakecargo:$PATH" FAKE_CARGO_OUT="$work/fakecargo/out.txt" bash scripts/remove-guards.sh
}
split_head='running 3 tests\ntest tests::split_guard ... test tests::noop ... ok\n'
split_head+="thread 'tests::split_guard' panicked at src/lib.rs:9:9:\n\0noise\nFAILED\n"
fake_guards 'kb-core g split_guard' "${split_head}"'\nfailures:\n\n---- tests::split_guard stdout ----\nnoise\n\nfailures:\n    tests::split_guard\n\ntest result: FAILED. 1 passed; 1 failed\n'
check "guards: a split FAILED line is noticed from the summary" ok_with "noticed: kb-core g (split_guard)"
fake_guards 'kb-core g split_guard' 'running 2 tests\ntest other::my_split_guard ... FAILED\n\nfailures:\n    other::my_split_guard\n\ntest result: FAILED. 0 passed; 1 failed\n'
check "guards: a summary naming only other::my_split_guard is not noticed" failed_with "NOT NOTICED"

# Shards of the guard removal. A fake cargo names the feature as the failing
# test, so each guard line "kb-core gN gN" is noticed when it is run.
mkdir -p "$work/shardcargo"
cat > "$work/shardcargo/cargo" <<'EOF2'
#!/usr/bin/env bash
prev=''; f=''
for a in "$@"; do [ "$prev" = "--features" ] && f=$a; prev=$a; done
if [ -n "$f" ]; then printf 'failures:\n    tests::%s\n' "$f"; exit 101; fi
exit 0
EOF2
chmod +x "$work/shardcargo/cargo"
seven='kb-core g0 g0\n# c\nkb-core g1 g1\n\nkb-core g2 g2\nkb-core g3 g3\nkb-core g4 g4\nkb-core g5 g5\nkb-core g6 g6\n'
shard_run() { # guards file content, then env assignments for the script
  c=$1; shift
  printf "$c" > "$work/guards/scripts/guards.txt"
  run "$work/guards" env -u KB_GUARD_SHARD -u KB_GUARD_SHARDS PATH="$work/shardcargo:$PATH" "$@" bash scripts/remove-guards.sh
}
only_noticed() { # the guards named in "noticed:" lines, space separated
  printf '%s\n' "$out" | grep '^noticed:' | sed -E 's/.*\((g[0-9]+)\)/\1/' | tr '\n' ' '
}
shard_exact() { [ "$code" -eq 0 ] && [ "$(only_noticed)" = "g1 g4 " ] && printf '%s' "$out" | grep -Fq "shard 1 of 3" && printf '%s' "$out" | grep -Fq "2 guards"; }
shard_run "$seven" KB_GUARD_SHARD=1 KB_GUARD_SHARDS=3
check "guards: shard 1 of 3 runs exactly its lines" shard_exact
shard_all=''
for i in 0 1 2; do
  shard_run "$seven" KB_GUARD_SHARD=$i KB_GUARD_SHARDS=3
  shard_all+="$(only_noticed)"
done
shard_cover() { [ "$(printf '%s' "$shard_all" | tr ' ' '\n' | sed '/^$/d' | sort | tr '\n' ' ')" = "g0 g1 g2 g3 g4 g5 g6 " ]; }
check "guards: all shards together cover every line exactly once" shard_cover
shard_run "$seven"
all_default() { [ "$code" -eq 0 ] && [ "$(only_noticed)" = "g0 g1 g2 g3 g4 g5 g6 " ] && printf '%s' "$out" | grep -Fq "shard 0 of 1"; }
check "guards: no shard variables runs every line" all_default
for pair in "3 3" "5 3" "x 3" "-1 3" "0 0" "0 abc" "0 -2" "1.5 3"; do
  set -- $pair
  shard_run "$seven" KB_GUARD_SHARD="$1" KB_GUARD_SHARDS="$2"
  check "guards: shard $1 of $2 is refused" failed_with "BAD SHARD"
done
shard_run "$seven" KB_GUARD_SHARD=1
check "guards: a shard without a count is refused" failed_with "BAD SHARD"
bad_ran() { [ -z "$(only_noticed)" ]; }
check "guards: a refused shard runs no guard" bad_ran
shard_run '' KB_GUARD_SHARD=1 KB_GUARD_SHARDS=2
check "guards: NO GUARDS applies to the whole file in a shard" failed_with "NO GUARDS"
shard_run 'kb-core g0 g0\n' KB_GUARD_SHARD=1 KB_GUARD_SHARDS=2
empty_shard() { ok_with "0 guards" && ! printf '%s' "$out" | grep -Fq "NO GUARDS"; }
check "guards: a shard with no lines passes when the file has guards" empty_shard
shard_run 'kb-core g0 g0\nkb-core g1\n' KB_GUARD_SHARD=1 KB_GUARD_SHARDS=2
check "guards: a bad line fails every shard" failed_with "BAD LINE"

# check.sh can skip the guard step only where the guard jobs run elsewhere,
# which is CI. The copy keeps only the steps that do not call cargo, and the
# other scripts are stubs, so the copy never runs the real checks or itself.
fresh skipcheck
grep -v cargo "$root/scripts/check.sh" > "$work/skipcheck/scripts/check.sh"
for s in core-deps remove-guards docs-style selftest; do printf 'exit 0\n' > "$work/skipcheck/scripts/$s.sh"; done
skip_run() { run "$work/skipcheck" env -u GITHUB_ACTIONS -u KB_SKIP_GUARDS "$@" bash scripts/check.sh; }
skip_run
check "check.sh: the guard step runs by default" ok_with "PASS guard removal"
skip_run KB_SKIP_GUARDS=1
refused_local() { failed_with "KB_SKIP_GUARDS" && ! printf '%s' "$out" | grep -Fq "PASS "; }
check "check.sh: KB_SKIP_GUARDS is refused outside CI and runs nothing" refused_local
skip_run KB_SKIP_GUARDS=1 GITHUB_ACTIONS=true
skipped_ci() { ok_with "SKIP guard removal" && printf '%s' "$out" | grep -Fq "PASS docs style" && ! printf '%s' "$out" | grep -Fq "PASS guard removal"; }
check "check.sh: KB_SKIP_GUARDS in CI skips only the guard step" skipped_ci
skip_run GITHUB_ACTIONS=true
check "check.sh: CI without KB_SKIP_GUARDS still runs the guards" ok_with "PASS guard removal"

# Docs style scenarios.
fresh style-rs
printf '// a %s b\n' "$em" >> "$work/style-rs/src/core/src/lib.rs"
run "$work/style-rs" bash scripts/docs-style.sh
check "docs style: an em dash in a .rs file fails" failed_with "src/core/src/lib.rs"
fresh style-emoji
printf 'hello %s\n' "$emoji" >> "$work/style-emoji/README.md"
run "$work/style-emoji" bash scripts/docs-style.sh
check "docs style: an emoji in a .md file fails" failed_with "README.md"
fresh style-yml
printf '# a %s b\n' "$em" >> "$work/style-yml/.github/workflows/ci.yml"
run "$work/style-yml" bash scripts/docs-style.sh
check "docs style: an em dash in a .yml file fails" failed_with "ci.yml"
fresh style-clean
run "$work/style-clean" bash scripts/docs-style.sh
check "docs style: the clean tree passes" ok_with "docs style ok"

# Release gate: a break_ feature compiles only under cargo test --lib,
# whatever the profile and its debug assertions.
gate='guard removal harness only'
run "$root" cargo build -p kb-core --features break_path_length
check "release gate: a dev build with a break_ feature fails" failed_with "$gate"
run "$root" cargo build --release -p kb-core --features break_path_length
check "release gate: a release build with a break_ feature fails" failed_with "$gate"
run "$root" env CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true cargo build --release -p kb-core --features break_path_length
check "release gate: a release build with debug assertions on fails" failed_with "$gate"
# Live gate: the live suite never builds with a guard removed, so
# cargo test --all-features cannot run it against a real repository with
# every guard off. --no-run builds only; nothing is sent.
run "$root" cargo test -p kb-storage-github --lib --no-run --features live-github,guard-removal
check "live gate: live-github with guard-removal fails to build" failed_with "live-github and guard-removal are never on together"

# The revoke script sends the key over https only, or over http to a
# loopback host. An invalid account stops it before it sends anything, so
# these runs send nothing and show only which check refused first.
revoke_run() { out=$(KB_REVOKE_KEY= bash "$root/scripts/revoke-grant.sh" list "$1" bad 2>&1); code=$?; }
revoke_run "http://kb.example.invalid"
check "revoke-grant.sh: http to a non loopback host is refused" failed_with "must use https"
revoke_run "http://kb.example.invalid:443"
check "revoke-grant.sh: http with a port to a non loopback host is refused" failed_with "must use https"
revoke_run "http://127.0.0.1:8787"
loopback_ok() { failed_with "account must be" && ! printf '%s' "$out" | grep -Fq "must use https"; }
check "revoke-grant.sh: http to a loopback host passes the base check" loopback_ok
revoke_run "https://kb.example.invalid"
check "revoke-grant.sh: https passes the base check" failed_with "account must be"
no_fixed_tmp() { ! grep -Fq "/tmp/" "$root/scripts/revoke-grant.sh" && grep -Fq "mktemp" "$root/scripts/revoke-grant.sh"; }
check "revoke-grant.sh: the answer goes to a mktemp file, not a fixed /tmp path" no_fixed_tmp

# new-key never prints the key: it hands it to a clipboard tool and prints
# only the SHA-256. The runs below use a folder of stand ins as the whole
# PATH: wrappers for the tools the script needs, a fake pbcopy that writes
# to a file, and, for the macOS case, a fake shasum with no sha256sum.
minbin="$work/minbin"; mkdir -p "$minbin"
for t in head od tr awk; do
  printf '#!/bin/bash\nexec "%s" "$@"\n' "$(command -v "$t")" > "$minbin/$t"; chmod +x "$minbin/$t"
done
newkey_run() { rm -f "$work/clip.txt"; out=$(PATH="$1" "$BASH" "$root/scripts/revoke-grant.sh" new-key 2>&1); code=$?; }
key_hidden() {
  [ "$code" -eq 0 ] && [ -f "$work/clip.txt" ] || return 1
  k=$(cat "$work/clip.txt")
  [[ "$k" =~ ^[0-9a-f]{64}$ ]] && ! printf '%s' "$out" | grep -Fq "$k" &&
    printf '%s' "$out" | grep -Fq "SHA-256 for REVOKE_KEY_SHA256: $(printf '%s' "$k" | sha256sum | awk '{print $1}')"
}
printf '#!/bin/bash\n[ "$*" = "-a 256" ] || exit 9\nexec "%s"\n' "$(command -v sha256sum)" > "$minbin/shasum"; chmod +x "$minbin/shasum"
newkey_run "$minbin"
no_clip() { failed_with "no clipboard tool found" && ! printf '%s' "$out" | grep -Eq '[0-9a-f]{64}'; }
check "revoke-grant.sh: new-key without a clipboard tool refuses and prints no key" no_clip
printf '#!/bin/bash\nexec "%s" > "%s"\n' "$(command -v cat)" "$work/clip.txt" > "$minbin/pbcopy"; chmod +x "$minbin/pbcopy"
newkey_run "$minbin"
check "revoke-grant.sh: new-key uses shasum -a 256 when sha256sum is missing, and never prints the key" key_hidden
printf '#!/bin/bash\nexec "%s" "$@"\n' "$(command -v sha256sum)" > "$minbin/sha256sum"
chmod +x "$minbin/sha256sum"; rm -f "$minbin/shasum"
newkey_run "$minbin"
check "revoke-grant.sh: new-key puts the key in the clipboard and never prints it" key_hidden

# Repository settings read from the real files.
check ".gitattributes pins guards.txt to LF" grep -Fqx "scripts/guards.txt text eol=lf" "$root/.gitattributes"
check "ci: checkout does not persist credentials" grep -Fq "persist-credentials: false" "$root/.github/workflows/ci.yml"
check "ci: job has a timeout of 60 minutes" grep -Fq "timeout-minutes: 60" "$root/.github/workflows/ci.yml"
ci_two_jobs() { [ "$(grep -c "timeout-minutes: 60" "$root/.github/workflows/ci.yml")" -eq 2 ]; }
check "ci: the check job and the guard job each have a 60 minute timeout" ci_two_jobs
ci_shards() {
  f="$root/.github/workflows/ci.yml"
  list=$(tr -d '\r' < "$f" | sed -nE 's/^[[:space:]]*shard: \[([0-9, ]+)\][[:space:]]*$/\1/p')
  n=$(printf '%s' "$list" | tr ',' '\n' | sed '/^[[:space:]]*$/d' | wc -l)
  [ "$n" -ge 2 ] && [ "$list" = "$(seq -s', ' 0 $((n - 1)))" ] &&
    grep -Eq "^[[:space:]]*KB_GUARD_SHARDS: \"?$n\"?[[:space:]]*$" "$f" &&
    grep -Fq 'KB_GUARD_SHARD: ${{ matrix.shard }}' "$f" &&
    grep -Eq 'KB_SKIP_GUARDS: "?1"?' "$f" && grep -Fq "bash scripts/remove-guards.sh" "$f"
}
check "ci: the shard list is 0 to N-1 and N is the shard count" ci_shards
ci_main() { tr -d '\r' < "$root/.github/workflows/ci.yml" | grep -Pzoq 'push:\n\s+branches:\s*\[?\s*main\s*\]?\n\s+pull_request:'; }
check "ci: runs on push to main and on pull_request only" ci_main
guards_real() { ! grep -Eq '^[[:space:]]*allow-empty[[:space:]]*$' "$root/scripts/guards.txt" && grep -Eq '^kb-core break_' "$root/scripts/guards.txt"; }
check "guards.txt lists guards and has no allow-empty line" guards_real

echo "self test: $pass passed, $failn failed"
[ "$failn" -eq 0 ]
