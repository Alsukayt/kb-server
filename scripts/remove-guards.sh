#!/usr/bin/env bash
# For each guard in scripts/guards.txt: run the crate's lib unit tests with
# the feature that removes the guard and check the named test fails. A
# break_ feature compiles only under cargo test --lib. Then run without features
# and check everything passes. An empty list fails unless the file holds the
# line allow-empty. A bad line fails the run.
# KB_GUARD_SHARD (0 based) and KB_GUARD_SHARDS (count) split the list: the
# guard line with index i among the guard lines belongs to shard i mod count.
# The default is shard 0 of 1, which runs every line. Every shard reads the
# whole file, so a bad line or an empty list fails in each of them.
set -u -o pipefail
cd "$(dirname "$0")/.."
list=scripts/guards.txt
shard=${KB_GUARD_SHARD:-0}; shards=${KB_GUARD_SHARDS:-1}
if ! [[ "$shard" =~ ^[0-9]+$ && "$shards" =~ ^[0-9]+$ ]] || [ "$shards" -lt 1 ] || [ "$shard" -ge "$shards" ]; then
  echo "BAD SHARD: KB_GUARD_SHARD=$shard KB_GUARD_SHARDS=$shards (need numbers, count at least 1, shard below count)"; exit 1
fi
index=0
count=0; bad=0; allow=0
while IFS= read -r line || [ -n "$line" ]; do
  line=${line%$'\r'}
  line="${line#"${line%%[![:space:]]*}"}"
  line="${line%"${line##*[![:space:]]}"}"
  case "$line" in ''|'#'*) continue ;; esac
  if [ "$line" = "allow-empty" ]; then allow=1; continue; fi
  read -ra f <<< "$line"
  if [ "${#f[@]}" -lt 3 ]; then
    echo "BAD LINE (need crate, feature, test): $line"; bad=1; continue
  fi
  crate=${f[0]}; feature=${f[1]}; test=${f[2]}
  if ! [[ "$crate" =~ ^[A-Za-z0-9_-]+$ && "$feature" =~ ^[A-Za-z0-9_.-]+$ && "$test" =~ ^[A-Za-z0-9_:]+$ ]]; then
    echo "BAD LINE (unexpected characters): $line"; bad=1; continue
  fi
  mine=$(( index % shards == shard )); index=$((index + 1))
  [ "$mine" -eq 1 ] || continue
  count=$((count + 1))
  # Parallel tests can split the line "test x ... FAILED" with other output,
  # so the named test is matched in the failure summary after the last
  # "failures:" line, which cargo prints whole. NUL bytes are dropped first.
  out=$(cargo test -p "$crate" --lib --features "$feature" 2>&1 < /dev/null | tr -d '\000'); code=$?
  failed=$(printf '%s\n' "$out" | tr -d '\r' | awk '/^failures:$/ { n = NR; s = "" } n && NR > n { s = s $0 "\n" } END { printf "%s", s }')
  if [ "$code" -ne 0 ] && printf '%s\n' "$failed" | grep -Eq "^    (.*::)?${test}\$"; then
    echo "noticed: $crate $feature ($test)"
  else
    echo "NOT NOTICED: $crate $feature ($test) exit=$code"; bad=1
  fi
  if ! cargo test -p "$crate" >/dev/null 2>&1 < /dev/null; then
    echo "BASELINE FAILS: $crate without features"; bad=1
  fi
done < "$list"
if [ "$index" -eq 0 ] && [ "$allow" -eq 0 ]; then
  echo "NO GUARDS: scripts/guards.txt lists none and has no allow-empty line"; bad=1
fi
echo "shard $shard of $shards"
echo "$count guards"
exit "$bad"
