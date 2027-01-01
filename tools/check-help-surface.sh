#!/usr/bin/env sh
# Help-surface lint: fail when the user-facing text of raki names an internal
# id or a retired jargon word. It checks:
#   1. `raki help` and `raki help <command>` for every command of the index
#      (read from `raki help` at run time, so a new command is covered);
#   2. the usage-error path of every command (no arguments, and an invalid
#      flag), stdout and stderr;
#   3. read-only example runs on docs/examples/*.reqspec, stdout and stderr.
#
# Usage: sh tools/check-help-surface.sh [<raki-binary>]
#   RAKI_BIN overrides the binary; HELP_SURFACE_INJECT=<text> appends text to
#   every checked output (used by the self-test to prove the lint bites).
set -u
BIN=${1:-${RAKI_BIN:-./target/debug/raki}}
INJECT=${HELP_SURFACE_INJECT:-}

# Banned: internal ids (case-sensitive) and jargon words (case-insensitive).
BAN_IDS='ADR-|REQ-|V4-|#[0-9]+|\bv2\b|Wave'
BAN_WORDS='corvin|desirability|fragment|attested|closure|snapshot|assertion|anchor|huemul|\bwave\b'

# ALLOW-LIST. The only allowed hits are the output words owned by the
# vocabulary-rename issue (go-public audit 2026-12-16 item B6, the follow-up
# of #372 that renames `fragment`, `attested`, `closure-satisfied` and the
# `assertion` words of the conflicts and drift output; #372 only adds this gate). Each entry is an extended
# regex removed from a line before the ban is applied. This list MUST be
# empty when the vocabulary-rename issue merges. No other hit may be added.
ALLOW='--fragment|fragment:|attested=|closure-satisfied|assertions=|assertion_line_[0-9]+|Assertion:|ClaimAssertionsChanged|resolution: ([a-z]+, )*assertions'

T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
fail=0

lint() { # <label> <file>
  [ -n "$INJECT" ] && printf '%s\n' "$INJECT" >> "$2"
  if [ -n "$ALLOW" ]; then sed -E "s/$ALLOW//g" "$2" > "$2.a"; else cp "$2" "$2.a"; fi
  { grep -nE "$BAN_IDS" "$2.a"; grep -niE "$BAN_WORDS" "$2.a"; } | sort -u > "$T/hit"
  if [ -s "$T/hit" ]; then
    sed "s|^|$1: |" "$T/hit" >&2
    echo "help-lint: banned token in '$1' (lines above)" >&2
    fail=1
  fi
}

run() { # <label> <args...>: run raki, lint stdout and stderr
  label=$1; shift
  (cd "$T/ex" && "$BIN" "$@") > "$T/out" 2> "$T/err" < /dev/null
  lint "$label (stdout)" "$T/out"
  lint "$label (stderr)" "$T/err"
}

[ -x "$BIN" ] || { echo "help-lint: no raki binary at $BIN" >&2; exit 2; }
case $BIN in /*) ;; *) BIN=$(pwd)/$BIN ;; esac

# Every run happens in a scratch copy of docs/examples, so no tree file
# changes and the store of the checkout does not leak into the output.
mkdir -p "$T/ex"
cp docs/examples/*.reqspec "$T/ex/" 2>/dev/null

"$BIN" help > "$T/index" 2>&1 || { echo "help-lint: raki help failed" >&2; exit 2; }
topics=$(sed -n '/^Commands:/,/^$/p' "$T/index" | sed -n 's/^  \([a-z][a-z-]*\) .*/\1/p')
[ -n "$topics" ] || { echo "help-lint: no command found in the raki help index" >&2; exit 2; }

run "raki help" help
for t in $topics; do
  run "raki help $t" help "$t"
  case $t in help) continue ;; esac
  # mcp with no argument serves on stdin; stdin is /dev/null so it exits.
  run "raki $t" "$t"
  run "raki $t --no-such-flag" "$t" --no-such-flag
done

# A scratch store with one invariant, so the coverage report has rows.
(cd "$T/ex" && "$BIN" invariant add --id inv_example \
  --claim claim_checkout_red_center_cta --title "the example invariant" \
  --spec checkout.reqspec) > /dev/null 2>&1
printf '%s\n' 'requirement example_extra' '  owner alice' '  priority P2' \
  '  source product_note' '{' '  subject checkout.primary_cta' \
  '  must checkout.primary_cta.visible == true' '}' > "$T/candidate"
for ex in "$T"/ex/*.reqspec; do
  [ -f "$ex" ] || continue
  b=$(basename "$ex")
  n=docs/examples/$b
  run "raki check $n" check "$b"
  run "raki check --coverage --format json $n" check --coverage --format json --spec "$b"
  run "raki propose $n" propose "$b" --claims "$T/candidate"
  run "raki conflicts $n" conflicts "$b"
done
if [ -f "$T/ex/checkout.reqspec" ] && [ -f "$T/ex/checkout-next.reqspec" ]; then
  run "raki drift checkout -> checkout-next" drift --from checkout.reqspec --to checkout-next.reqspec
fi

exit $fail
