#!/usr/bin/env bash
# For each guard in scripts/guards.txt: run the crate's lib unit tests with
# the feature that removes the guard and check the named test fails. A
# break_ feature compiles only under cargo test --lib. Then run without features
# and check everything passes. An empty list fails unless the file holds the
# line allow-empty. A bad line fails the run.
set -u -o pipefail
cd "$(dirname "$0")/.."
list=scripts/guards.txt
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
  count=$((count + 1))
  out=$(cargo test -p "$crate" --lib --features "$feature" 2>&1 < /dev/null); code=$?
  if [ "$code" -ne 0 ] && printf '%s\n' "$out" | grep -Eq "^test (.*::)?${test} \.\.\. FAILED"; then
    echo "noticed: $crate $feature ($test)"
  else
    echo "NOT NOTICED: $crate $feature ($test) exit=$code"; bad=1
  fi
  if ! cargo test -p "$crate" >/dev/null 2>&1 < /dev/null; then
    echo "BASELINE FAILS: $crate without features"; bad=1
  fi
done < "$list"
if [ "$count" -eq 0 ] && [ "$allow" -eq 0 ]; then
  echo "NO GUARDS: scripts/guards.txt lists none and has no allow-empty line"; bad=1
fi
echo "$count guards"
exit "$bad"
