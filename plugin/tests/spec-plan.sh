#!/usr/bin/env sh
# Smoke test for the spec-plan skill.
#
# Runs the three raki calls that plugin/skills/spec-plan/SKILL.md uses (check,
# conflicts, rank) against docs/examples/checkout.reqspec, checks the
# JSON envelope of each one, then derives the plan the way the skill
# describes: planned = rank items minus the claims in conflicts items[].claims,
# in rank order. Writes nothing into the repository.
#
# Overridable via environment:
#   RAKI   path to the raki binary (default <repo>/target/release/raki, where
#          <repo> is found from the location of this script, not from the cwd)
set -u

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd) || {
  echo "spec-plan.sh: cannot find the directory of the script" >&2
  exit 1
}
repo_root=$(CDPATH= cd -- "$script_dir/../.." && pwd) || {
  echo "spec-plan.sh: cannot find the repository root" >&2
  exit 1
}

RAKI="${RAKI:-$repo_root/target/release/raki}"
SPEC="$repo_root/docs/examples/checkout.reqspec"

# The plan the skill must reach for the example, in order.
WANT_PLANNED="claim_checkout_api_contract claim_current_claims_owner_lineage claim_solver_unknown_not_success claim_conflict_has_owner_route"
WANT_EXCLUDED="claim_brand_primary_cta_color claim_checkout_red_center_cta"

fail() {
  echo "spec-plan.sh: FAIL: $*" >&2
  exit 1
}

command -v python3 >/dev/null 2>&1 || fail "python3 is needed to check the JSON"
[ -x "$RAKI" ] || fail "raki binary not found or not executable: $RAKI (run 'make build' or set RAKI)"
[ -r "$SPEC" ] || fail "example spec not readable: $SPEC"

tmp_dir=$(mktemp -d "${TMPDIR:-/tmp}/spec-plan.XXXXXX") || fail "mktemp failed"
trap 'rm -rf "$tmp_dir"' EXIT
trap 'exit 1' HUP INT TERM
err_file="$tmp_dir/err"

# expect <label> <exit> <command> <status> <python-expr> <raki args...>
# Runs "$RAKI" <raki args...> --format json, keeps stdout in
# "$tmp_dir/<command>.json", then checks the exit code, the envelope (schema,
# command, status, field types) and one more Python expression over
# the parsed envelope `d`.
expect() {
  label="$1"
  want_exit="$2"
  want_command="$3"
  want_status="$4"
  check="$5"
  shift 5
  out_file="$tmp_dir/$want_command.json"
  "$RAKI" "$@" --format json >"$out_file" 2>/dev/null
  code=$?
  if [ "$code" -ne "$want_exit" ]; then
    fail "$label: expected exit $want_exit, got $code"
  fi
  python3 -c '
import json, sys

want_exit, want_command, want_status, check, path = sys.argv[1:6]
try:
    with open(path) as f:
        d = json.load(f)
except ValueError as e:
    sys.exit("stdout is not JSON: %s" % e)

def need(cond, msg):
    if not cond:
        sys.exit(msg)

need(isinstance(d, dict), "envelope is not an object")
need(d.get("schema") == "raki.spec-report.v1", "schema is %r" % d.get("schema"))
need(d.get("command") == want_command, "command is %r, expected %r" % (d.get("command"), want_command))
need(d.get("status") == want_status, "status is %r, expected %r" % (d.get("status"), want_status))
need("exit_code" not in d, "the envelope has an exit_code key")
need(isinstance(d.get("summary"), dict), "summary is not an object")
need(isinstance(d.get("items"), list), "items is not an array")
need(isinstance(d.get("diagnostics"), list), "diagnostics is not an array")
try:
    ok = eval(check, {"d": d, "s": d["summary"], "items": d["items"]})
except Exception as e:
    sys.exit("check %r raised %s: %s" % (check, type(e).__name__, e))
need(ok, "check does not hold: %s" % check)
' "$want_exit" "$want_command" "$want_status" "$check" "$out_file" 2>"$err_file"
  py=$?
  if [ "$py" -ne 0 ]; then
    msg=$(cat "$err_file")
    fail "$label: $msg"
  fi
  echo "ok   $label"
}

# The gate: no plan unless check is ok.
expect "check" 0 check ok \
  's["module"] == "checkout" and s["claims"] == 6 and d["diagnostics"] == []' \
  check "$SPEC"

# Exit 1 with status conflicts is a result: these claims are excluded. The
# summary carries the solver status and the unsat core; status unknown (the
# solver could not decide) would fail here.
expect "conflicts" 1 conflicts conflicts \
  's["solver_status"] == "unsat" and len(s["unsat_core"]) >= 1 and all("::" in a for a in s["unsat_core"]) and isinstance(s["solver_diagnostics"], list) and s["conflicts"] == 1 and len(items) == 1 and items[0]["id"].startswith("conflict_") and items[0]["kind"] and items[0]["explanation"] and isinstance(items[0]["sides"], list) and len(items[0]["sides"]) == 2' \
  conflicts "$SPEC"

# The order of the tasks is the order of these items.
expect "rank" 0 rank ok \
  'len(items) == 6 and s["constraints"] == 6 and s["optimized"] == 0 and all(i["tier"] == "constraint" and i["id"] and i["kind"] and i["hardness"] for i in items)' \
  rank "$SPEC"

# Derive the plan from the JSON as the skill describes and compare it with the
# expected one.
python3 -c '
import json, sys

tmp_dir, want_planned, want_excluded = sys.argv[1:4]
want_planned = want_planned.split()
want_excluded = want_excluded.split()

def load(name):
    with open("%s/%s.json" % (tmp_dir, name)) as f:
        return json.load(f)

rank, conflicts = load("rank"), load("conflicts")

listed = [i["id"] for i in rank["items"]]
if len(set(listed)) != len(listed):
    sys.exit("rank lists a claim id twice: %r" % listed)

# Constraint tier first, then the optimized tier in ascending rank.
tiers = [i["tier"] for i in rank["items"]]
if tiers != sorted(tiers, key=lambda t: 0 if t == "constraint" else 1):
    sys.exit("rank items are not constraint tier first: %r" % tiers)
opt = [i["rank"] for i in rank["items"] if i["tier"] == "optimized"]
if opt != sorted(opt):
    sys.exit("optimized tier is not in ascending rank: %r" % opt)

conflict_of = {}
for row in conflicts["items"]:
    for cid in [x["claim"] for x in row["sides"]]:
        conflict_of.setdefault(cid, []).append(row["id"])

planned = [c for c in listed if c not in conflict_of]
excluded = [c for c in listed if c in conflict_of]

if planned != want_planned:
    sys.exit("planned claims are %r, expected %r" % (planned, want_planned))
if excluded != want_excluded:
    sys.exit("excluded claims are %r, expected %r" % (excluded, want_excluded))
unlisted = sorted(set(conflict_of) - set(listed))
if unlisted:
    sys.exit("conflicts names claims that rank does not list: %r" % unlisted)
for cid in excluded:
    if not all(conflict_of[cid]):
        sys.exit("excluded claim %s has no conflict id" % cid)

# One task per planned claim, none for an excluded one.
if len(planned) + len(excluded) != len(listed) or set(planned) & set(excluded):
    sys.exit("planned and excluded do not partition the rank items")

# The unsat core must name excluded claims only: a planned claim in the core
# would mean the core and the conflict items disagree, and the skill stops there.
core_claims = sorted({a.split("::", 1)[0] for a in conflicts["summary"]["unsat_core"]})
stray = [c for c in core_claims if c not in excluded]
if stray:
    sys.exit("unsat core names claims that are not excluded: %r" % stray)

print("ok   plan: %d tasks (%s); %d excluded (%s)" % (
    len(planned), ", ".join(planned), len(excluded), ", ".join(excluded)))
' "$tmp_dir" "$WANT_PLANNED" "$WANT_EXCLUDED" 2>"$err_file"
py=$?
if [ "$py" -ne 0 ]; then
  msg=$(cat "$err_file")
  fail "plan derived from rank and conflicts: $msg"
fi

echo "spec-plan.sh: all checks passed ($RAKI)"
