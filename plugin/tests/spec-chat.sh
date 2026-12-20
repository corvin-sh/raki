#!/usr/bin/env sh
# Smoke test for the spec-chat skill.
#
# Runs every raki call that plugin/skills/spec-chat/SKILL.md uses against
# docs/examples/checkout.reqspec and checks the JSON envelope of each one,
# plus `conflicts` on docs/examples/checkout-next.reqspec for the case in
# which the solver cannot decide.
# Writes nothing into the repository.
#
# Overridable via environment:
#   RAKI   path to the raki binary (default <repo>/target/release/raki, where
#          <repo> is found from the location of this script, not from the cwd)
set -u

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd) || {
  echo "spec-chat.sh: cannot find the directory of the script" >&2
  exit 1
}
repo_root=$(CDPATH= cd -- "$script_dir/../.." && pwd) || {
  echo "spec-chat.sh: cannot find the repository root" >&2
  exit 1
}

RAKI="${RAKI:-$repo_root/target/release/raki}"
SPEC="$repo_root/docs/examples/checkout.reqspec"
SPEC_UNDECIDED="$repo_root/docs/examples/checkout-next.reqspec"
CLAIM="claim_checkout_red_center_cta"
OWNER="alice@example.com"

fail() {
  echo "spec-chat.sh: FAIL: $*" >&2
  exit 1
}

command -v python3 >/dev/null 2>&1 || fail "python3 is needed to check the JSON"
[ -x "$RAKI" ] || fail "raki binary not found or not executable: $RAKI (run 'make build' or set RAKI)"
[ -r "$SPEC" ] || fail "example spec not readable: $SPEC"
[ -r "$SPEC_UNDECIDED" ] || fail "example spec not readable: $SPEC_UNDECIDED"

# expect <label> <exit> <command> <status> <python-expr> <raki args...>
# Runs "$RAKI" <raki args...> --format json, then checks the exit code, the
# envelope (schema, command, status, field types) and one more
# Python expression over the parsed envelope `d`.
expect() {
  label="$1"
  want_exit="$2"
  want_command="$3"
  want_status="$4"
  check="$5"
  shift 5
  out=$("$RAKI" "$@" --format json 2>/dev/null)
  code=$?
  if [ "$code" -ne "$want_exit" ]; then
    fail "$label: expected exit $want_exit, got $code"
  fi
  printf '%s' "$out" | python3 -c '
import json, sys

label, want_exit, want_command, want_status, check = sys.argv[1:6]
try:
    d = json.load(sys.stdin)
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
' "$label" "$want_exit" "$want_command" "$want_status" "$check" 2>"$err_file"
  py=$?
  if [ "$py" -ne 0 ]; then
    msg=$(cat "$err_file")
    fail "$label: $msg"
  fi
  echo "ok   $label"
}

err_file=$(mktemp "${TMPDIR:-/tmp}/spec-chat.XXXXXX") || fail "mktemp failed"
trap 'rm -f "$err_file"' EXIT HUP INT TERM

expect "check" 0 check ok \
  's["module"] == "checkout" and s["claims"] == 6' \
  check "$SPEC"

expect "rank" 0 rank ok \
  '"'"$CLAIM"'" in [i["id"] for i in items] and len(items) == 6 and all(i["kind"] for i in items)' \
  rank "$SPEC"

expect "lineage claim:$CLAIM" 0 lineage ok \
  's["node"]["id"] == "claim:'"$CLAIM"'" and [i["from"] for i in items if i["relation"] == "owns" and i["to"] == "claim:'"$CLAIM"'"] == ["owner:'"$OWNER"'"] and any(i["relation"] == "conflicts_with" for i in items)' \
  lineage "$SPEC" "claim:$CLAIM"

expect "inbox $OWNER" 0 inbox ok \
  's["owner"] == "'"$OWNER"'" and s["claims"] == 5 and "'"$CLAIM"'" in [i["id"] for i in items if i["type"] == "claim"] and any(i["type"] == "conflict" for i in items)' \
  inbox "$SPEC" "$OWNER"

expect "conflicts" 1 conflicts conflicts \
  's["solver_status"] == "unsat" and any(a.startswith("'"$CLAIM"'::") for a in s["unsat_core"]) and isinstance(s["solver_diagnostics"], list) and s["conflicts"] == 1 and len(items) == 1 and "'"$CLAIM"'" in [x["claim"] for x in items[0]["sides"]] and "claim_brand_primary_cta_color" in [x["claim"] for x in items[0]["sides"]] and items[0]["id"].startswith("conflict_") and items[0]["explanation"]' \
  conflicts "$SPEC"

# The undecided case: exit 1, status unknown and 0 conflicts: the solver could
# not decide. The skill must then say "the solver could not decide", never
# "no conflicts"; this pins the envelope that answer is read from.
expect "conflicts of checkout-next (unknown, 0 conflicts, solver undecided)" 1 conflicts unknown \
  's["conflicts"] == 0 and items == [] and s["solver_status"] == "unknown" and s["unsat_core"] == [] and len(s["solver_diagnostics"]) == 2' \
  conflicts "$SPEC_UNDECIDED"

# Error statuses are reported in the envelope, not only by the exit code.
expect "lineage of an unknown claim" 1 lineage not_found \
  'len(d["diagnostics"]) >= 1 and items == []' \
  lineage "$SPEC" "claim:no_such_claim"

expect "check of a missing file" 2 check missing_input \
  'len(d["diagnostics"]) >= 1 and d["diagnostics"][0]["kind"] == "not_found" and s == {} and items == []' \
  check "$repo_root/docs/examples/no-such-file.reqspec"

echo "spec-chat.sh: all checks passed ($RAKI)"
