#!/bin/sh
# Unclaimed-code gate (issues #273, #294), run by `make verify`.
# Reads tools/unclaimed-allow.txt only. Exits 1 when:
# - the allow-list header contains UNAPPROVED;
# - an item that tools/unclaimed-code.py lists as `item unclaimed`
#   is not named (`<file>` `<item>` on a `- ` line) in the allow-list
#   (prints `unlisted: <file> <item>`);
# - an allow-list entry is no longer reported as `item unclaimed`, because
#   the item was deleted or is now claimed (prints `stale: <file> <item>`).
# Exits 2 when the allow-list is missing or the measurement cannot run,
# 0 otherwise. Uses sh, coreutils and the python3 standard library only.
# Run from the repository root.
set -u
ALLOW=tools/unclaimed-allow.txt
[ -f "$ALLOW" ] || { echo "unclaimed-check: missing $ALLOW" >&2; exit 2; }
if grep '^#' "$ALLOW" | grep -q UNAPPROVED; then
  echo "unclaimed-check: $ALLOW header says UNAPPROVED"
  exit 1
fi
out=$(python3 tools/unclaimed-code.py) || {
  echo "unclaimed-check: unclaimed-code.py failed" >&2; exit 2; }
tab=$(printf '\t')
items=$(printf '%s\n' "$out" | awk '$1=="item" && $2=="unclaimed" { split($3, a, ":"); print a[1] "\t" $5 }')
entries=$(awk -F'`' '/^- `/ { print $2 "\t" $4 }' "$ALLOW")
bad=0
IFS_OLD=$IFS
IFS='
'
for line in $items; do
  if ! printf '%s\n' "$entries" | grep -qxF "$line"; then
    echo "unlisted: ${line%%"$tab"*} ${line#*"$tab"}"
    bad=1
  fi
done
for line in $entries; do
  if ! printf '%s\n' "$items" | grep -qxF "$line"; then
    echo "stale: ${line%%"$tab"*} ${line#*"$tab"}"
    bad=1
  fi
done
IFS=$IFS_OLD
[ "$bad" -eq 0 ] || exit 1
echo "unclaimed-check: every unclaimed item is listed and no entry is stale"
exit 0
