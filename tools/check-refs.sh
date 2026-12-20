#!/usr/bin/env sh
# Gate G-REFS: the refs published on a remote equal a declared list exactly.
#
# Usage: tools/check-refs.sh <remote> <refs-file>
#
# <refs-file> holds one full ref name per line (e.g. refs/heads/main); blank
# lines and lines starting with # are ignored. The ref names reported by
# `git ls-remote --refs <remote>` (HEAD and peeled ^{} entries excluded) must
# equal that set. Each extra or missing ref is printed on its own line.
#
# Read-only: it never pushes, never fetches into a ref and never changes a
# remote or the local repository. It only runs `git ls-remote`.
#
# Exit: 0 equal, 1 extra or missing ref, 2 could not run (ls-remote failed),
# 64 usage.
set -u

usage() { echo "usage: tools/check-refs.sh <remote> <refs-file>" >&2; exit 64; }
[ "$#" -eq 2 ] || usage
remote=$1
refs_file=$2
{ [ -f "$refs_file" ] && [ -r "$refs_file" ]; } || usage

T=$(mktemp -d) || { echo "check-refs: cannot create a temp dir" >&2; exit 2; }
trap 'rm -rf "$T"' EXIT

if ! git ls-remote --refs -- "$remote" > "$T/raw" 2> "$T/err"; then
  echo "check-refs: git ls-remote failed for '$remote':" >&2
  cat "$T/err" >&2
  exit 2
fi

awk '{ r = $2; if (r == "" || r == "HEAD" || r ~ /\^\{\}$/) next; print r }' \
  "$T/raw" | LC_ALL=C sort -u > "$T/remote"
sed -e 's/[[:space:]]*$//' -e 's/^[[:space:]]*//' "$refs_file" \
  | grep -v -e '^$' -e '^#' | LC_ALL=C sort -u > "$T/declared"

LC_ALL=C comm -23 "$T/remote" "$T/declared" > "$T/extra"
LC_ALL=C comm -13 "$T/remote" "$T/declared" > "$T/missing"

status=0
while IFS= read -r r; do echo "extra: $r"; status=1; done < "$T/extra"
while IFS= read -r r; do echo "missing: $r"; status=1; done < "$T/missing"
[ "$status" -eq 0 ] && echo "check-refs: ok ($(wc -l < "$T/remote" | tr -d ' ') refs match)"
exit "$status"
