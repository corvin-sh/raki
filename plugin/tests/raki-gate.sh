#!/usr/bin/env sh
# Test for `make raki-gate`: it passes on the repository's own spec and store,
# and fails when the store is not a store, when the ratchet baseline is above
# the implemented-invariant count, and when the baseline is not an integer.
# The baselines it tries are written to a temporary directory, never to
# .hueraki/ratchet.baseline.
set -u

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd) || exit 1
repo_root=$(CDPATH= cd -- "$script_dir/../.." && pwd) || exit 1
tmp=$(mktemp -d) || exit 1
trap 'rm -rf "$tmp"' EXIT

fail=0
gate() { make -s -C "$repo_root" raki-gate "$@" >"$tmp/out" 2>&1; }

if ! gate; then
  echo "raki-gate.sh: make raki-gate failed on the repository" >&2
  cat "$tmp/out" >&2
  fail=1
fi

if gate STORE=Makefile; then
  echo "raki-gate.sh: make raki-gate STORE=Makefile exited 0" >&2
  fail=1
fi

echo 1000000 >"$tmp/high"
if gate RATCHET_BASELINE="$tmp/high"; then
  echo "raki-gate.sh: a baseline above the implemented count did not fail" >&2
  fail=1
elif ! grep -q 'ratchet:' "$tmp/out"; then
  echo "raki-gate.sh: a high baseline failed without the ratchet message" >&2
  cat "$tmp/out" >&2
  fail=1
fi

echo 'twelve' >"$tmp/bad"
if gate RATCHET_BASELINE="$tmp/bad"; then
  echo "raki-gate.sh: a non-integer baseline did not fail" >&2
  fail=1
elif ! grep -q 'does not hold an integer' "$tmp/out"; then
  echo "raki-gate.sh: a non-integer baseline failed without its message" >&2
  cat "$tmp/out" >&2
  fail=1
fi

[ "$fail" -eq 0 ] && echo "raki-gate.sh: ok"
exit "$fail"
