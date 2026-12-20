#!/usr/bin/env sh
# Check that every relative `.md` link and every `#anchor` link resolves.
#
# Usage: sh tools/check-doc-links.sh [FILE...]
# Default files: docs/reqspec.md docs/index.md docs/drift-format.md.
#
# A link is the target of a Markdown inline link `[text](target)`, outside
# fenced code blocks and inline code. Checked targets:
# - `#anchor` (same file) and `path.md#anchor` / `path.md` (relative path):
#   the file must exist and the anchor must be the GitHub-style slug of one of
#   its headings (lowercase; punctuation other than `-` and `_` dropped;
#   spaces to `-`; a repeated slug gets `-1`, `-2`, ...).
# URLs (`scheme:`), absolute paths and links to non-.md files are skipped.
#
# Prints each broken link as file:line: target and exits 1 on any.
set -eu

[ "$#" -eq 0 ] && set -- docs/reqspec.md docs/index.md docs/drift-format.md

# Print the anchors of a Markdown file, one per line.
anchors() {
  awk '
  /^[ \t]*(```|~~~)/ { fence = !fence; next }
  fence { next }
  /^#{1,6}[ \t]/ {
    h = $0
    sub(/^#+[ \t]+/, "", h); sub(/[ \t]+#+[ \t]*$/, "", h)
    h = tolower(h)
    s = ""
    n = length(h)
    for (i = 1; i <= n; i++) {
      c = substr(h, i, 1)
      if (c == " ") s = s "-"
      else if (c ~ /[a-z0-9_-]/) s = s c
      else if (c ~ /[\001-\177]/) continue
      else s = s c
    }
    if (s in seen) { k = seen[s]; seen[s] = k + 1; print s "-" k } else { seen[s] = 1; print s }
  }
  /<a (name|id)="[^"]*"/ {
    t = $0; sub(/.*<a (name|id)="/, "", t); sub(/".*/, "", t); print t
  }
  ' "$1"
}

# Print `line<TAB>target` for every inline link of a Markdown file.
links() {
  awk '
  /^[ \t]*(```|~~~)/ { fence = !fence; next }
  fence { next }
  {
    l = $0
    gsub(/`[^`]*`/, "", l)
    while (match(l, /\]\([^) \t]+\)/)) {
      t = substr(l, RSTART + 2, RLENGTH - 3)
      print FNR "\t" t
      l = substr(l, RSTART + RLENGTH)
    }
  }
  ' "$1"
}

bad=0
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
for f in "$@"; do
  [ -f "$f" ] || { echo "$f: no such file" >&2; bad=1; continue; }
  dir=$(dirname "$f")
  links "$f" > "$T/links"
  while IFS='	' read -r line target; do
    case "$target" in
      *:*|/*) continue ;;
    esac
    path=${target%%#*}
    anchor=
    case "$target" in *'#'*) anchor=${target#*#} ;; esac
    if [ -z "$path" ]; then
      file=$f
    else
      case "$path" in *.md) ;; *) continue ;; esac
      file=$dir/$path
      if [ ! -f "$file" ]; then
        echo "$f:$line: $target: no such file" >&2; bad=1; continue
      fi
    fi
    if [ -n "$anchor" ]; then
      if ! anchors "$file" | awk -v a="$anchor" '$0 == a { found = 1 } END { exit !found }'; then
        echo "$f:$line: $target: no such anchor" >&2; bad=1
      fi
    fi
  done < "$T/links"
done
if [ "$bad" -ne 0 ]; then
  echo "check-doc-links: broken links (lines above)" >&2
  exit 1
fi
