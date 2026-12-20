#!/usr/bin/env sh
# Acceptance checks for issue #74.
#   item 1 (g1_*): strict closure and claim coverage
#     (docs/adr/0004-strict-closure-and-claim-coverage.md)
#   item 2 (g3_*, issue #82): claim status and modality in the solver
#     (docs/adr/0005-claim-status-and-modality-in-the-solver.md)
#
# Usage, from the repository root:
#
#   make build && sh tools/agent-native-acceptance.sh
#
# Prints one `PASS <check>` or `FAIL <check>` line per check and exits 0 only
# when every check passes. The four g1_* checks fail on a binary built before
# issue #74 and the four g3_* checks on one built before issue #82; `compat`
# passes before and after.
#
# Overridable via environment:
#   RAKI      path of the raki binary (default <repo>/target/release/raki,
#             where <repo> is found from the location of this script)
#   EXAMPLES  directory of the example specs (default <repo>/docs/examples)
#
# Needs python3 (JSON assertions). Works in temporary directories only and
# writes nothing into the repository.
set -u

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd) || {
  echo "agent-native-acceptance.sh: cannot find the directory of the script" >&2
  exit 2
}
repo_root=$(CDPATH= cd -- "$script_dir/.." && pwd) || {
  echo "agent-native-acceptance.sh: cannot find the repository root" >&2
  exit 2
}

R="${RAKI:-$repo_root/target/release/raki}"
EX="${EXAMPLES:-$repo_root/docs/examples}"

# The checks change directory, so both paths must be absolute.
case "$R" in /*) ;; *) R="$(pwd)/$R" ;; esac
case "$EX" in /*) ;; *) EX="$(pwd)/$EX" ;; esac

command -v python3 >/dev/null 2>&1 || {
  echo "agent-native-acceptance.sh: python3 is needed to check the JSON" >&2
  exit 2
}
[ -x "$R" ] || {
  echo "agent-native-acceptance.sh: raki binary not found or not executable: $R (run 'make build' or set RAKI)" >&2
  exit 2
}
[ -r "$EX/checkout.reqspec" ] || {
  echo "agent-native-acceptance.sh: example spec not readable: $EX/checkout.reqspec" >&2
  exit 2
}

tmp_root=$(mktemp -d "${TMPDIR:-/tmp}/agent-native-acceptance.XXXXXX") || {
  echo "agent-native-acceptance.sh: mktemp failed" >&2
  exit 2
}
trap 'cd / && rm -rf "$tmp_root"' EXIT
trap 'exit 2' HUP INT TERM

fails=0

# ac <check>: run the check function in a subshell under `set -e`, so the
# first command of it that fails fails the check.
ac() {
  ( set -e; "$1" ) >/dev/null 2>&1
  if [ $? -eq 0 ]; then
    echo "PASS $1"
  else
    echo "FAIL $1"
    fails=$((fails + 1))
  fi
}

# js <python-expr>: stdin is one JSON value `d`; succeeds when the expression
# over `d` is true.
js() {
  python3 -c 'import json, sys
d = json.load(sys.stdin)
sys.exit(0 if eval(sys.argv[1]) else 1)' "$1"
}

# code <exit> <command...>: succeeds when the command exits with <exit>.
code() {
  want="$1"
  shift
  rc=0
  "$@" >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq "$want" ]
}

# ws: a new working tree with one source file, one cited document and a spec
# with one claim (`claim_a`); the current directory becomes that tree.
ws() {
  d=$(mktemp -d "$tmp_root/ws.XXXXXX")
  cd "$d"
  mkdir -p src docs spec
  printf '//! REQ-X-001 guard\npub fn guard() -> bool { true }\n' >src/lib.rs
  printf 'line one\nline two\nline three\n' >docs/policy.md
  cat >spec/s.reqspec <<'S'
module m
person al {
  email = "al@example.com"
}
priority P0 = 0
priority P1 = 1
source pol = markdown("docs/policy.md") lines 2..3
requirement a
  owner al
  priority P0
  source pol
{
  subject s.t
  must x.y == 1
}
S
}

# store: invariant REQ-INV-001 for `claim_a`, with the span src/lib.rs:1-2.
store() {
  "$R" port --upstream . --target .
  c=$("$R" invariant list --candidates | awk '/ tag /{print $1; exit}')
  "$R" invariant promote --candidate "$c" --id REQ-INV-001 --claim claim_a --spec spec/s.reqspec
  "$R" lineage attach --invariant REQ-INV-001 --file src/lib.rs --lines 1-2 \
    --by al@example.com --claim claim_a --spec spec/s.reqspec
}

# Attach, then edit the span: --strict fails, the default run does not.
g1_strict_changed() {
  ws
  store
  "$R" check --coverage --strict --format json |
    js 'd["failures"]==0 and d["strict"] is True and d["entries"][0]["spans"]==[{"file":"src/lib.rs","line_start":1,"line_end":2,"state":"ok"}] and d["span_states"]=={"ok":1,"changed":0,"out-of-range":0,"broken":0}'
  code 0 "$R" check --coverage --strict
  printf '//! REQ-X-001 guard\npub fn guard() -> bool { false }\n' >src/lib.rs
  code 1 "$R" check --coverage --strict
  "$R" check --coverage --strict --format json |
    js 'd["failures"]==1 and d["entries"][0]["status"]=="stale-lineage" and d["entries"][0]["spans"][0]["state"]=="changed" and d["span_states"]["changed"]==1'
  code 0 "$R" check --coverage
  "$R" check --coverage --format json |
    js 'd["failures"]==0 and d["strict"] is False and d["entries"][0]["status"]=="ok" and d["entries"][0]["reason"]=="closure-satisfied" and d["entries"][0]["spans"][0]["state"]=="changed"'
  # Table stdout is the unchanged footer; the summary is on stderr and does
  # not carry the per-span advisory token.
  [ "$("$R" check --coverage 2>/dev/null)" = "coverage: total=1 failures=0 claim_failures=0" ]
  "$R" check --coverage 2>&1 >/dev/null | grep -q -- '--strict'
  if "$R" check --coverage 2>&1 >/dev/null | grep -q 'semantic-drift:'; then return 1; fi
}

# Delete the only file a span points at.
g1_strict_broken() {
  ws
  store
  rm src/lib.rs
  code 1 "$R" check --coverage --strict
  "$R" check --coverage --strict --format json |
    js 'd["failures"]==1 and d["entries"][0]["status"]=="stale-lineage" and d["entries"][0]["spans"][0]["state"]=="broken" and d["span_states"]["broken"]==1'
  code 0 "$R" check --coverage
  [ "$("$R" check --coverage 2>/dev/null)" = "coverage: total=1 failures=0 claim_failures=0" ]
  "$R" check --coverage 2>&1 >/dev/null | grep -q '1 broken'
  "$R" check --coverage --verbose 2>&1 >/dev/null | grep -q '^broken-target: REQ-INV-001 src/lib.rs:1-2 '
}

# A claim with an invariant passes --claim; a claim without one fails it.
g1_claim_gate() {
  ws
  store
  "$R" check --coverage --strict --spec spec/s.reqspec --claim claim_a --format json |
    js 'd["strict"] is True and d["failures"]==0 and d["claim_failures"]==0 and d["claims"]==[{"id":"claim_a","status":"accepted","coverage":"implemented","invariants":["REQ-INV-001"]}]'
  code 0 "$R" check --coverage --strict --spec spec/s.reqspec --claim claim_a
  printf 'requirement b\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n' >>spec/s.reqspec
  code 1 "$R" check --coverage --spec spec/s.reqspec --claim claim_b
  "$R" check --coverage --spec spec/s.reqspec --claim claim_b --format json |
    js 'd["failures"]==0 and d["claim_failures"]==1 and [c["coverage"] for c in d["claims"] if c["id"]=="claim_b"]==["none"]'
  code 1 "$R" check --coverage --spec spec/s.reqspec --all-claims
  code 0 "$R" check --coverage --spec spec/s.reqspec
  "$R" check --coverage --spec spec/s.reqspec --format json | js 'd["claim_failures"]==0 and len(d["claims"])==2'
  # Errors are neither 0 nor 1.
  code 2 "$R" check --coverage --spec spec/s.reqspec --claim claim_nope
  code 2 "$R" check --coverage --claim claim_a
  code 2 "$R" check --coverage --all-claims
  code 2 "$R" check --coverage --spec
  code 2 "$R" check --coverage --spec spec/s.reqspec --claim
  code 2 "$R" check --coverage --spec spec/no-such.reqspec
  printf 'not a reqspec\n' >spec/bad.reqspec
  code 2 "$R" check --coverage --spec spec/bad.reqspec
}

# An empty or missing store, and --store without a value.
g1_nonempty() {
  ws
  code 2 "$R" check --coverage --require-nonempty
  "$R" check --coverage --require-nonempty 2>&1 >/dev/null | grep -q -- '--require-nonempty'
  code 0 "$R" check --coverage
  code 0 "$R" check --coverage --store /nonexistent/raki-store
  code 2 "$R" check --coverage --store /nonexistent/raki-store --require-nonempty
  code 2 "$R" check --coverage --store
  store
  code 0 "$R" check --coverage --require-nonempty
}

# two <line-a> <line-b> [<status-of-b>]: write t.reqspec in the current
# directory, with the claims `claim_a` (P0) and `claim_b` (P1) under the same
# subject, one assertion line each. Both are `proposed` unless a status for
# `claim_b` is given.
two() {
  printf 'module m\nperson al {\n  email = "al@example.com"\n}\npriority P0 = 0\npriority P1 = 1\nrequirement a\n  owner al\n  priority P0\n  status proposed\n{\n  subject s.t\n  %s\n}\nrequirement b\n  owner al\n  priority P1\n  status %s\n{\n  subject s.t\n  %s\n}\n' \
    "$1" "${3:-proposed}" "$2" >t.reqspec
}

# g3dir: a new empty directory for a g3_* check becomes the current one.
g3dir() {
  d=$(mktemp -d "$tmp_root/g3.XXXXXX")
  cd "$d"
}

# A claim with an inactive status is not solved, by `conflicts` (with and
# without `--explain`); `summary.inactive_claims` names it
# and is absent otherwise.
g3_status() {
  g3dir
  two 'must x.y == 1' 'must x.y == 2'
  code 1 "$R" conflicts t.reqspec
  code 1 "$R" conflicts t.reqspec --explain
  "$R" conflicts t.reqspec --format json | js '"inactive_claims" not in d["summary"]'
  "$R" conflicts t.reqspec --format json |
    js 'd["status"]=="conflicts" and d["summary"]["solver_status"]=="unsat" and len(d["summary"]["unsat_core"])==2'
  for s in superseded waived rejected; do
    two 'must x.y == 1' 'must x.y == 2' "$s"
    code 0 "$R" check t.reqspec
    code 0 "$R" conflicts t.reqspec
    "$R" conflicts t.reqspec --format json |
      js 'd["status"]=="ok" and d["summary"]["conflicts"]==0 and d["items"]==[] and d["summary"]["inactive_claims"]==["claim_b"]'
    code 0 "$R" conflicts t.reqspec --explain
    "$R" conflicts t.reqspec --format json |
      js 'd["status"]=="ok" and d["summary"]["solver_status"]=="sat" and d["summary"]["constraints"]==1 and d["summary"]["unsat_core"]==[] and d["summary"]["inactive_claims"]==["claim_b"]'
  done
}

# must_not negates must; may is compared against must and must_not only, and
# its conflict is hard (ADR-0028, #215); should is a soft conflict that still
# exits 1.
g3_modality() {
  g3dir
  two 'must x.y == 30' 'must_not x.y == 30'
  code 1 "$R" conflicts t.reqspec
  "$R" conflicts t.reqspec --format json |
    js 'd["summary"]["conflicts"]==1 and d["items"][0]["kind"]=="hard_contradiction"'
  two 'must x.y == 30' 'must_not x.y == 7'
  code 0 "$R" conflicts t.reqspec
  two 'must x.y > 10' 'must_not x.y > 5'
  code 1 "$R" conflicts t.reqspec
  two 'must x.y > 1' 'must_not x.y > 5'
  code 0 "$R" conflicts t.reqspec
  two 'must x.y == 30' 'may x.y == 7'
  code 1 "$R" conflicts t.reqspec
  "$R" conflicts t.reqspec --format json |
    js 'd["summary"]["conflicts"]==1 and len(d["items"])==1 and d["items"][0]["kind"]=="hard_contradiction"'
  two 'must_not x.y == 30' 'may x.y == 30'
  code 1 "$R" conflicts t.reqspec
  two 'must x.y == 30' 'may x.y == 30'
  code 0 "$R" conflicts t.reqspec
  two 'may x.y == 30' 'may x.y == 7'
  code 0 "$R" conflicts t.reqspec
  "$R" conflicts t.reqspec --format json | js 'd["summary"]["conflicts"]==0 and d["items"]==[]'
  two 'should x.y == 30' 'may x.y == 7'
  code 0 "$R" conflicts t.reqspec
  two 'must x.y == 30' 'should x.y == 7'
  "$R" conflicts t.reqspec --format json |
    js 'd["status"]=="conflicts" and d["summary"]["conflicts"]==1 and len(d["items"])==1 and d["items"][0]["kind"]=="soft_policy_conflict"'
  code 1 "$R" conflicts t.reqspec
  code 1 "$R" conflicts t.reqspec --explain
}

# A value that contains `api.` does not move its assertion to another profile.
g3_profile() {
  g3dir
  two 'must retention.mode == api.Mode.keep' 'must retention.mode == other.Mode.drop'
  code 1 "$R" conflicts t.reqspec
  "$R" conflicts t.reqspec --format json | js 'd["summary"]["conflicts"]==1'
}

# One numeric contradiction is one conflict, not an equality and a numeric one.
g3_single_count() {
  g3dir
  two 'must x.y == 30' 'must x.y == 7'
  "$R" conflicts t.reqspec --format json |
    js 'd["summary"]["conflicts"]==1 and len(d["items"])==1 and d["items"][0]["id"].startswith("conflict_equality_")'
  "$R" conflicts t.reqspec --format json |
    js 'd["status"]=="conflicts" and d["summary"]["solver_status"]=="unsat" and d["summary"]["conflicts"]==1 and len(d["items"])==1'
}

# What must not change: the example gates and the default closure report of
# an all-ok store.
compat() {
  code 0 "$R" check "$EX/checkout.reqspec"
  code 1 "$R" conflicts "$EX/checkout.reqspec"
  code 1 "$R" conflicts "$EX/checkout.reqspec" --explain
  code 1 "$R" conflicts "$EX/checkout-next.reqspec"
  code 1 "$R" drift --from "$EX/checkout.reqspec" --to "$EX/checkout-next.reqspec"
  "$R" conflicts "$EX/checkout.reqspec" --format json |
    js 'd["summary"]["conflicts"]==1 and len(d["items"])==1 and d["items"][0]["id"]=="conflict_equality_532b7ebf1d34e6bb"'
  ws
  store
  code 0 "$R" check --coverage
  [ "$("$R" check --coverage 2>/dev/null)" = "coverage: total=1 failures=0 claim_failures=0" ]
  "$R" check --coverage --format json |
    js 'd["total"]==1 and d["failures"]==0 and len(d["entries"])==1 and d["entries"][0]["id"]=="REQ-INV-001" and d["entries"][0]["status"]=="ok" and d["entries"][0]["reason"]=="closure-satisfied" and list(d)[:3]==["total","failures","entries"] and list(d["entries"][0])[:3]==["id","status","reason"]'
}

for t in g1_strict_changed g1_strict_broken g1_claim_gate g1_nonempty \
  g3_status g3_modality g3_profile g3_single_count compat; do
  ac "$t"
done

if [ "$fails" -ne 0 ]; then
  echo "agent-native-acceptance.sh: $fails check(s) failed ($R)" >&2
  exit 1
fi
echo "agent-native-acceptance.sh: all checks passed ($R)" >&2
