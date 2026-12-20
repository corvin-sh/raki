#!/usr/bin/env sh
# Run every CLI gate against the bundled examples, asserting exact exit codes.
#
# Extracted from the Makefile `examples` target (DEFER-RAKI-W4-2) so the
# exit-code expectations live in one reusable, reviewable place instead of being
# duplicated as inline `code=$$?; if [ ... ]` blocks. The `examples` target now
# just invokes this script.
#
# Overridable via environment:
#   RELEASE_BIN   path to the built `raki` binary (default target/release/raki)
#   EXAMPLE       primary reqspec fixture
#   EXAMPLE_NEXT  drift-comparison reqspec fixture
set -eu

RELEASE_BIN="${RELEASE_BIN:-target/release/raki}"
EXAMPLE="${EXAMPLE:-docs/examples/checkout.reqspec}"
EXAMPLE_NEXT="${EXAMPLE_NEXT:-docs/examples/checkout-next.reqspec}"

# expect_exit_code <expected> <label> <cmd> [args...]
# Run the command, capture its status, and abort the script unless it matches
# <expected>. The `if <cmd>` form deliberately suppresses `set -e` for the
# tested command so a non-zero status is inspected here rather than killing the
# script — that is the whole point for the gates that exit 1 by design
# (conflicting / changed fixtures).
expect_exit_code() {
  expected="$1"
  label="$2"
  shift 2
  if "$@"; then
    code=0
  else
    code=$?
  fi
  if [ "$code" -ne "$expected" ]; then
    echo "expected $label to exit $expected, got $code" >&2
    exit 1
  fi
}

"$RELEASE_BIN" check "$EXAMPLE"
expect_exit_code 1 "conflicts" "$RELEASE_BIN" conflicts "$EXAMPLE"
expect_exit_code 1 "conflicts --explain" "$RELEASE_BIN" conflicts "$EXAMPLE" --explain
"$RELEASE_BIN" lineage "$EXAMPLE" claim:claim_checkout_red_center_cta
"$RELEASE_BIN" inbox "$EXAMPLE" alice@example.com
expect_exit_code 1 "drift --from --to" "$RELEASE_BIN" drift --from "$EXAMPLE" --to "$EXAMPLE_NEXT"

mkdir -p examples
"$RELEASE_BIN" extract-version crates/hueraki-cli > examples/raki-self.reqspec
"$RELEASE_BIN" check examples/raki-self.reqspec
