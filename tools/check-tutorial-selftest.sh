#!/usr/bin/env sh
# Self-test of tools/check-tutorial.sh: each fixture tutorial below must make
# it exit 1 (exit-code mismatch, expected-output mismatch).
set -eu
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT

expect_fail() { # <name> <fixture>
  if RELEASE_BIN="${RELEASE_BIN:-target/release/raki}" TUTORIAL="$2" \
     sh tools/check-tutorial.sh > "$T/out" 2>&1; then
    echo "check-tutorial-selftest: $1 was not detected" >&2; cat "$T/out" >&2; exit 1
  fi
  grep -q '^FAIL' "$T/out" || { echo "check-tutorial-selftest: $1 failed without FAIL line" >&2; cat "$T/out" >&2; exit 1; }
  echo "ok: $1 detected"
}

printf '```sh\nfalse\n```\n' > "$T/exit.md"
expect_fail "exit-code mismatch" "$T/exit.md"

printf '```sh\ntrue  # exit 1\n```\n' > "$T/exit-doc.md"
expect_fail "documented non-zero exit not met" "$T/exit-doc.md"

printf '```sh\necho real\n```\n\n```\nwrong\n```\n' > "$T/out.md"
expect_fail "expected-output mismatch" "$T/out.md"
