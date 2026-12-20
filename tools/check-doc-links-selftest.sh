#!/usr/bin/env sh
# Self-test of tools/check-doc-links.sh: it must fail on a broken .md link,
# a broken same-file #anchor and a broken cross-file #anchor, and pass on
# links that resolve.
set -eu
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
printf '# Other Page\n\n## The `raki.x.v1` envelope\n' > "$T/other.md"

expect() { # <want: pass|fail> <name> <line>
  printf '# Doc\n\n## Exit codes\n\n%s\n' "$3" > "$T/doc.md"
  if sh tools/check-doc-links.sh "$T/doc.md" > "$T/out" 2>&1; then got=pass; else got=fail; fi
  if [ "$got" != "$1" ]; then
    echo "check-doc-links-selftest: $2: want $1, got $got" >&2; cat "$T/out" >&2; exit 1
  fi
  echo "ok: $2 ($1)"
}

expect fail "missing file" 'See [x](missing.md).'
expect fail "missing same-file anchor" 'See [x](#no-such-heading).'
expect fail "missing cross-file anchor" 'See [x](other.md#no-such-heading).'
expect pass "existing file" 'See [x](other.md).'
expect pass "existing same-file anchor" 'See [x](#exit-codes).'
expect pass "existing cross-file anchor" 'See [x](other.md#the-rakixv1-envelope).'
