#!/usr/bin/env bash
# For each guard in scripts/guards.txt: run the tests with the feature that
# removes the guard and check the named test fails. Then run without features
# and check everything passes.
set -u
cd "$(dirname "$0")/.."
list=scripts/guards.txt
count=0; bad=0
while read -r crate feature test _rest; do
  case "$crate" in ''|'#'*) continue ;; esac
  count=$((count + 1))
  out=$(cargo test -p "$crate" --features "$feature" 2>&1); code=$?
  if [ "$code" -ne 0 ] && printf '%s\n' "$out" | grep -Eq "^test .*${test} \.\.\. FAILED"; then
    echo "noticed: $crate $feature ($test)"
  else
    echo "NOT NOTICED: $crate $feature ($test) exit=$code"; bad=1
  fi
  if ! cargo test -p "$crate" >/dev/null 2>&1; then
    echo "BASELINE FAILS: $crate without features"; bad=1
  fi
done < "$list"
echo "$count guards"
exit "$bad"
