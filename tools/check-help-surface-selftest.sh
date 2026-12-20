#!/usr/bin/env sh
# Self-test of tools/check-help-surface.sh: it must pass on the live binary
# and fail when a banned word or id is injected into the checked text, so the
# lint cannot pass vacuously. Usage: sh tools/check-help-surface-selftest.sh
set -eu
BIN=${RAKI_BIN:-./target/debug/raki}
[ -x "$BIN" ] || cargo build -q -p hueraki-cli --locked
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT

expect() { # <want: pass|fail> <name> <injected text>
  if HELP_SURFACE_INJECT="$3" sh tools/check-help-surface.sh "$BIN" > "$T/out" 2>&1; then got=pass; else got=fail; fi
  if [ "$got" != "$1" ]; then
    echo "check-help-surface-selftest: $2: want $1, got $got" >&2; cat "$T/out" >&2; exit 1
  fi
  echo "ok: $2 ($1)"
}

expect pass "live surface" ""
expect pass "plain text" "check the spec and its sources"
expect fail "banned word, mixed case" "ingest a Corvin repository"
expect fail "banned word desirability" "ranked by desirability"
expect fail "internal id REQ-" "see REQ-RAKI-002"
expect fail "internal id ADR-" "per ADR-0031"
expect fail "Wave" "raki backlog - Wave 30"
expect fail "banned word outside the allow-list" "the fragment of a spec"
