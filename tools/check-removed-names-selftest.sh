#!/usr/bin/env sh
# Self-test of tools/check-removed-names.sh: it must fail on a removed
# command and on a removed flag, and pass on the live --fragment flag.
set -eu
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT

expect() { # <want: pass|fail> <name> <line>
  printf '%s\n' "$3" > "$T/doc.md"
  if sh tools/check-removed-names.sh "$T/doc.md" > "$T/out" 2>&1; then got=pass; else got=fail; fi
  if [ "$got" != "$1" ]; then
    echo "check-removed-names-selftest: $2: want $1, got $got" >&2; cat "$T/out" >&2; exit 1
  fi
  echo "ok: $2 ($1)"
}

expect fail "removed command" 'Run `raki snap add` to store the quote.'
expect fail "removed flag" 'raki check --closure --spec raki.reqspec'
expect fail "removed flag at end of line" 'run raki check --closure'
expect fail "removed fragment form" 'raki code check --fragment f'
expect pass "live fragment flag" 'raki propose spec --fragment f'
expect pass "live coverage flag" 'raki check --coverage --strict'
expect pass "claim id with a removed name" '`claim_raki_code_keeps_its_own_contract`'
