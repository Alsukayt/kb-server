#!/usr/bin/env bash
# Refuses to go on when a build could fill the drive: less than
# KB_DISK_MIN_FREE_GB free on the drive that holds the target folder (default
# 50), or a target folder over KB_TARGET_MAX_GB (default 20). check.sh and
# remove-guards.sh call it before any build. The workflows set lower limits,
# because their runners have small drives.
# Usage: disk-check.sh [folder]. The default is the target folder in use.
set -u -o pipefail
cd "$(dirname "$0")/.."
folder=${1:-${CARGO_TARGET_DIR:-target}}
min_free=${KB_DISK_MIN_FREE_GB:-50}; max_size=${KB_TARGET_MAX_GB:-20}
if ! [[ "$min_free" =~ ^[0-9]{1,6}$ && "$max_size" =~ ^[0-9]{1,6}$ ]]; then
  echo "BAD DISK LIMIT: KB_DISK_MIN_FREE_GB=$min_free KB_TARGET_MAX_GB=$max_size (need whole numbers of GB)"; exit 1
fi
min_free=$((10#$min_free)); max_size=$((10#$max_size))
gb=1048576 # in the KB that df and du report
# The folder may not exist yet: ask its nearest parent that does.
near=$folder
while [ ! -d "$near" ] && [ "$near" != "$(dirname "$near")" ]; do near=$(dirname "$near"); done
# The fourth column of df, read from the percent sign because names can hold spaces.
free=$(df -Pk "$near" 2>/dev/null | sed -nE '2s/.*[[:space:]]([0-9]+)[[:space:]]+[0-9]+%.*/\1/p')
size=0
# A build can remove files while du reads. It still prints the total.
[ -d "$folder" ] && size=$(du -sk "$folder" 2>/dev/null | awk '{ print $1 }')
if ! [[ "$free" =~ ^[0-9]+$ && "$size" =~ ^[0-9]+$ ]]; then
  echo "DISK REFUSED: cannot measure $folder"; exit 1
fi
echo "disk: $((free / gb)) GB free (need $min_free), target folder $((size / gb)) GB (limit $max_size): $folder"
bad=0
if [ "$free" -lt $((min_free * gb)) ]; then
  echo "DISK REFUSED: the drive of $folder has $((free / gb)) GB free, need $min_free. Free some space, or set CARGO_TARGET_DIR to a folder on another drive."; bad=1
fi
if [ "$size" -gt $((max_size * gb)) ]; then
  echo "DISK REFUSED: the folder $folder is over the limit of $max_size GB. Run cargo clean."; bad=1
fi
exit "$bad"
