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
# --crate NAME runs only the guard lines of that crate, for work in progress. The
# output says PARTIAL RUN. Only a run of every line proves the guards.
#
# Each line builds the crate once more under a new hash, so the builds go in a
# folder of their own: guard-removal inside the target folder in use, or
# KB_GUARD_TARGET_DIR. The script makes that folder, puts a marker file in it
# and removes it when it ends, also after a failure or Ctrl+C. It refuses a
# folder that exists without its marker, and never removes one. Two runs at
# the same time need two folders.
# KB_GUARD_KEEP=1, accepted only in CI, builds in the target folder in use and
# removes nothing, so the workflow can cache it.
set -u -o pipefail
cd "$(dirname "$0")/.."
list=scripts/guards.txt
shard=${KB_GUARD_SHARD:-0}; shards=${KB_GUARD_SHARDS:-1}
if ! [[ "$shard" =~ ^[0-9]+$ && "$shards" =~ ^[0-9]+$ ]] || [ "$shards" -lt 1 ] || [ "$shard" -ge "$shards" ]; then
  echo "BAD SHARD: KB_GUARD_SHARD=$shard KB_GUARD_SHARDS=$shards (need numbers, count at least 1, shard below count)"; exit 1
fi
only=''
if [ $# -gt 0 ]; then
  if [ $# -ne 2 ] || [ "$1" != "--crate" ] || ! [[ "$2" =~ ^[A-Za-z0-9_-]+$ ]]; then
    echo "BAD ARGUMENT: $* (the only option is --crate NAME)"; exit 1
  fi
  only=$2
fi

# The build folder.
marker=.kb-guard-removal
marker_text='made by scripts/remove-guards'
base=${CARGO_TARGET_DIR:-target}
made=''
is_ours() { [ -n "$1" ] && [ -d "$1" ] && [ ! -L "$1" ] && [ -f "$1/$marker" ] && [ "$(tr -d '\r' < "$1/$marker")" = "$marker_text" ]; }
# Removes a folder only when it holds the marker. The marker goes last, so a
# removal that is cut short can be finished by the next run.
remove_folder() {
  is_ours "$1" || return 1
  for wait in 1 1 2 4 0; do # on Windows a program that just ended can still hold its file
    find "$1" -mindepth 1 -maxdepth 1 ! -name "$marker" -exec rm -rf {} + && break
    [ "$wait" -gt 0 ] || return 1
    sleep "$wait"
  done
  rm -f "$1/$marker" && rmdir "$1"
}
clean_up() {
  [ -n "$made" ] || return 0
  remove_folder "$made" || echo "GUARD FOLDER NOT REMOVED: $made"
  made=''
}
if [ -n "${KB_GUARD_KEEP:-}" ]; then
  if [ "$KB_GUARD_KEEP" != "1" ] || [ "${GITHUB_ACTIONS:-}" != "true" ]; then
    echo "KB_GUARD_KEEP is allowed only as 1 in CI. Unset it to build in a folder that is removed."; exit 1
  fi
  bash scripts/disk-check.sh "$base" || exit 1
else
  dir=${KB_GUARD_TARGET_DIR:-$base/guard-removal}
  dir=${dir%/} # with a slash at the end, a link would pass for its folder
  if [ -e "$dir" ] || [ -L "$dir" ]; then
    if ! is_ours "$dir"; then
      echo "GUARD FOLDER REFUSED: $dir exists and this script did not make it. Move it away, or set KB_GUARD_TARGET_DIR to a path that does not exist."; exit 1
    fi
    remove_folder "$dir" || { echo "GUARD FOLDER REFUSED: cannot remove $dir, left by an earlier run"; exit 1; }
  fi
  if [ -n "${KB_GUARD_TARGET_DIR:-}" ]; then measured=$dir; else measured=$base; fi
  bash scripts/disk-check.sh "$measured" || exit 1
  trap clean_up EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM HUP
  # mkdir without -p fails when the folder appeared in the meantime.
  mkdir -p "$(dirname "$dir")" && mkdir "$dir" && printf '%s\n' "$marker_text" > "$dir/$marker" ||
    { echo "GUARD FOLDER REFUSED: cannot make $dir"; exit 1; }
  made=$dir
  export CARGO_TARGET_DIR="$dir"
fi
# Every build here has a new hash, so incremental data is never used again.
export CARGO_INCREMENTAL=0

partial() { [ -z "$only" ] || echo "PARTIAL RUN: only the guard lines of $only. It does not replace the full run."; }
partial
index=0; listed=0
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
  [ -z "$only" ] || [ "$crate" = "$only" ] || continue
  listed=$((listed + 1))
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
if [ -n "$only" ] && [ "$listed" -eq 0 ]; then
  echo "NO GUARDS: scripts/guards.txt lists none for $only"; bad=1
fi
echo "shard $shard of $shards"
if [ -n "$only" ]; then echo "$count of $index guards"; else echo "$count guards"; fi
partial
exit "$bad"
