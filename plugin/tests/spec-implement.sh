#!/usr/bin/env sh
# Smoke test for the spec-implement skill.
#
# Walks the raki calls that plugin/skills/spec-implement/SKILL.md uses, in a
# temporary directory outside the repository:
#
#   0. the capability probe: check --coverage --strict refuses an empty store
#      with exit 2
#   1. copy the spec to .hueraki/snapshots/<task-id>.reqspec
#   2. put an invariant into the store from a REQ-INV-NNN tag comment
#      (port, invariant list --candidates, invariant promote of the `tag` candidate)
#   3. check --coverage before the attach: not done (exit 1)
#   4. lineage attach ... --claim <claim-id>
#   5. check --coverage: done (exit 0, failures 0, the invariant ok)
#   5a. the strict claim gate: check --coverage --strict --spec --claim holds
#   5b. the claim gate fails on a claim without an invariant (exit 1)
#   5c. edit after attach: the strict gate fails (exit 1); detach and
#       re-attach: it holds again (exit 0)
#   6. lineage <spec> claim:<claim-id>: the claim link is stored
#   7. drift --from <snapshot> --to <spec>: no drift (exit 0)
#   8. drift --from <snapshot> --to <changed spec>: drift (exit 1)
#
# Writes nothing into the repository.
#
# Overridable via environment:
#   RAKI   path to the raki binary (default <repo>/target/release/raki, where
#          <repo> is found from the location of this script, not from the cwd)
set -u

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd) || {
  echo "spec-implement.sh: cannot find the directory of the script" >&2
  exit 1
}
repo_root=$(CDPATH= cd -- "$script_dir/../.." && pwd) || {
  echo "spec-implement.sh: cannot find the repository root" >&2
  exit 1
}

RAKI="${RAKI:-$repo_root/target/release/raki}"
EXAMPLE="$repo_root/docs/examples/checkout.reqspec"
EXAMPLE_NEXT="$repo_root/docs/examples/checkout-next.reqspec"

# The one claim of the task, its task id and the invariant it is tied to.
CLAIM="claim_checkout_red_center_cta"
TASK_ID="$CLAIM"
INVARIANT="REQ-INV-001"

fail() {
  echo "spec-implement.sh: FAIL: $*" >&2
  exit 1
}

command -v python3 >/dev/null 2>&1 || fail "python3 is needed to check the JSON"
[ -x "$RAKI" ] || fail "raki binary not found or not executable: $RAKI (run 'make build' or set RAKI)"
case "$RAKI" in
  /*) ;;
  *) fail "RAKI must be an absolute path (the script changes directory): $RAKI" ;;
esac
[ -r "$EXAMPLE" ] || fail "example spec not readable: $EXAMPLE"
[ -r "$EXAMPLE_NEXT" ] || fail "changed example spec not readable: $EXAMPLE_NEXT"

tmp_dir=$(mktemp -d "${TMPDIR:-/tmp}/spec-implement.XXXXXX") || fail "mktemp failed"
trap 'cd / && rm -rf "$tmp_dir"' EXIT
trap 'exit 1' HUP INT TERM
tmp_dir=$(CDPATH= cd -- "$tmp_dir" && pwd -P) || fail "cannot resolve the temporary directory"
case "$tmp_dir/" in
  "$(CDPATH= cd -- "$repo_root" && pwd -P)"/*) fail "temporary directory is inside the repository: $tmp_dir" ;;
esac

# The working tree of the task. Every raki call below runs here, so the store
# (.hueraki/store), the port output and the snapshot land in the temp dir.
work="$tmp_dir/work"
mkdir -p "$work" || fail "cannot create $work"
cd "$work" || fail "cannot enter $work"
out_dir="$tmp_dir/out"
mkdir -p "$out_dir" || fail "cannot create $out_dir"
err_file="$out_dir/err"

SPEC="checkout.reqspec"
SNAP=".hueraki/snapshots/$TASK_ID.reqspec"

# run <label> <exit> <name> <raki args...>
# Runs "$RAKI" <raki args...>, keeps stdout in "$out_dir/<name>.out" and
# stderr in "$out_dir/<name>.err", and checks the exit code.
run() {
  label="$1"
  want_exit="$2"
  name="$3"
  shift 3
  "$RAKI" "$@" >"$out_dir/$name.out" 2>"$out_dir/$name.err"
  code=$?
  if [ "$code" -ne "$want_exit" ]; then
    msg=$(cat "$out_dir/$name.err")
    fail "$label: expected exit $want_exit, got $code${msg:+ ($msg)}"
  fi
}

# check_json <label> <name> <python-expr>
# Parses "$out_dir/<name>.out" as one JSON value `d` and checks the Python
# expression over it.
check_json() {
  label="$1"
  name="$2"
  check="$3"
  python3 -c '
import json, sys

path, check, invariant, claim = sys.argv[1:5]
try:
    with open(path) as f:
        d = json.load(f)
except ValueError as e:
    sys.exit("stdout is not JSON: %s" % e)
if not isinstance(d, dict):
    sys.exit("stdout is not a JSON object")
try:
    ok = eval(check, {"d": d, "INVARIANT": invariant, "CLAIM": claim})
except Exception as e:
    sys.exit("check %r raised %s: %s" % (check, type(e).__name__, e))
if not ok:
    sys.exit("check does not hold: %s; got %s" % (check, json.dumps(d)[:400]))
' "$out_dir/$name.out" "$check" "$INVARIANT" "$CLAIM" 2>"$err_file"
  py=$?
  if [ "$py" -ne 0 ]; then
    msg=$(cat "$err_file")
    fail "$label: $msg"
  fi
  echo "ok   $label"
}

# The spec-report envelope of drift --from/--to, for the two drift checks.
ENVELOPE='d.get("schema") == "raki.spec-report.v1" and d.get("command") == "drift" and isinstance(d.get("summary"), dict) and isinstance(d.get("items"), list) and isinstance(d.get("diagnostics"), list)'

# snapshot_step: step 1 of the skill, as written in SKILL.md. Copies the spec
# only when the task has no snapshot yet; an existing snapshot is kept.
snapshot_step() {
  mkdir -p .hueraki/snapshots
  if [ -e "$SNAP" ]; then
    echo "snapshot exists, kept: $SNAP"
  else
    cp "$SPEC" "$SNAP" && cmp -s "$SPEC" "$SNAP" || echo "snapshot FAILED"
  fi
}

# --- 0. the capability probe: the first raki call of the skill -------------
# An empty store in a new temporary directory. A binary that knows --strict
# refuses the gate over an empty store: exit 2, the reason on stderr, and on
# stdout the error envelope with status `refused`. A binary without --strict
# also exits 2 on the unknown flag, with another reason on stderr.
probe_dir=$(mktemp -d "$tmp_dir/probe.XXXXXX") || fail "probe: mktemp failed"
probe=$("$RAKI" check --coverage --strict --store "$probe_dir" --format json 2>"$err_file")
probe_code=$?
rmdir "$probe_dir" || fail "probe: the probe wrote into its store directory"
case "$probe_code:$probe:$(cat "$err_file")" in
  2:*'"status":"refused"'*:*'holds no invariants'*) ;;
  *) fail "probe: $RAKI does not support 'check --coverage --strict' (exit $probe_code: $(cat "$err_file")); run 'make build' or set RAKI" ;;
esac
echo "ok   capability probe (check --coverage --strict refuses an empty store with exit 2)"
# A store path that does not exist is a missing input (exit 2 too), not an
# empty gate.
"$RAKI" check --coverage --store "$tmp_dir/no-such-store" --format json >/dev/null 2>&1
probe_code=$?
[ "$probe_code" -eq 2 ] || fail "probe: a missing store directory gave exit $probe_code, not 2"
echo "ok   a missing store directory exits 2"

# --- 1. snapshot: the first step, before any other change -----------------
cp "$EXAMPLE" "$SPEC" || fail "copy of the example spec: cp failed"
[ ! -e "$SNAP" ] || fail "snapshot: $SNAP exists before the task started"
snap_out=$(snapshot_step) || fail "snapshot: the snapshot step failed"
[ -z "$snap_out" ] || fail "snapshot: first start printed '$snap_out'"
[ -f "$SNAP" ] || fail "snapshot: $SNAP was not created"
cmp -s "$SPEC" "$SNAP" || fail "snapshot: $SNAP is not byte-identical to $SPEC"
cmp -s "$EXAMPLE" "$SNAP" || fail "snapshot: $SNAP is not byte-identical to $EXAMPLE"
echo "ok   snapshot $SNAP"

# A resumed task keeps its baseline. The spec changes after the first start,
# then the second start runs the same snapshot step: the snapshot must still
# be the original, byte for byte. (A step that copied unconditionally would
# leave the changed spec in the snapshot and fail here.)
cp "$EXAMPLE_NEXT" "$SPEC" || fail "snapshot: cp of the changed spec failed"
cmp -s "$SPEC" "$SNAP" && fail "snapshot: the changed spec does not differ from the snapshot"
snap_out=$(snapshot_step) || fail "snapshot: the snapshot step failed on resume"
[ "$snap_out" = "snapshot exists, kept: $SNAP" ] || fail "snapshot: resume printed '$snap_out'"
cmp -s "$EXAMPLE" "$SNAP" || fail "snapshot: an existing snapshot was overwritten on resume"
cmp -s "$EXAMPLE_NEXT" "$SNAP" && fail "snapshot: the snapshot now holds the changed spec"
echo "ok   snapshot kept on resume"
# Back to the spec the task started with, for the steps below.
cp "$EXAMPLE" "$SPEC" || fail "snapshot: restore of the spec copy failed"

# --- 2. the "implementation", and an invariant in the store ----------------
mkdir -p src || fail "implement: cannot create src"
cat >src/lib.rs <<'EOF' || fail "implement: cannot write src/lib.rs"
// REQ-INV-001 the checkout call to action is validated before render
pub fn validate_checkout_cta(_color: &str) -> bool { true }
EOF
mkdir -p tests || fail "implement: cannot create tests"
cat >tests/cta.rs <<'EOF' || fail "implement: cannot write tests/cta.rs"
// REQ-CHECKOUT-001 test of the checkout call to action
pub fn validate_checkout_cta_holds() -> bool { true }
EOF

# The tag path of SKILL.md step 3: the candidate whose detection is `tag` and
# whose file:line is the line of the REQ-INV-NNN comment. Never the first
# line of the list, never a candidate of another detection or of a test file.
run "port" 0 port port --upstream . --target .
run "invariant list --candidates" 0 candidates invariant list --candidates
cand=$(awk '$4 == "tag" && $NF == "src/lib.rs:1" { print $1 }' "$out_dir/candidates.out")
case "$cand" in
  INV-CAND-*[!0-9a-f]*) fail "invariant list --candidates: not exactly one tag candidate at src/lib.rs:1: '$cand'" ;;
  INV-CAND-?*) ;;
  *) fail "invariant list --candidates: no tag candidate at src/lib.rs:1: '$cand'" ;;
esac
# The list also holds candidates the skill must not promote.
awk '$4 != "tag" || $NF !~ /^src\// { found = 1 } END { exit found ? 0 : 1 }' "$out_dir/candidates.out" \
  || fail "invariant list --candidates: expected a non-tag or test-file candidate next to the tag candidate"
echo "ok   tag candidate $cand at src/lib.rs:1"
# Before promote the claim has no invariant and no span.
run "lineage claim before promote" 0 lineage-first lineage "$SPEC" "claim:$CLAIM" --format json
check_json "lineage claim:$CLAIM before promote (no link)" lineage-first \
  'd["status"] == "ok" and d["summary"]["invariants"] == [] and d["summary"]["spans"] == []'

# The promote form of SKILL.md step 3: with the claim link.
run "invariant promote" 0 promote invariant promote --candidate "$cand" --id "$INVARIANT" \
  --claim "$CLAIM" --spec "$SPEC"
echo "ok   invariant $INVARIANT in the store (from $cand)"

# --- 3. closure before the attach: the task is not done --------------------
run "check --coverage before attach" 1 closure-before check --coverage --format json
check_json "check --coverage before attach (exit 1, not done)" closure-before \
  'd["total"] >= 1 and d["failures"] >= 1 and any(e["id"] == INVARIANT and e["status"] != "ok" and e["reason"] for e in d["entries"])'

# promote --claim linked the invariant to the claim; no code span yet.
run "lineage claim before attach" 0 lineage-before lineage "$SPEC" "claim:$CLAIM" --format json
check_json "lineage claim:$CLAIM before attach ($INVARIANT linked by promote, no span)" lineage-before \
  'd["status"] == "ok" and [i["id"] for i in d["summary"]["invariants"]] == [INVARIANT] and d["summary"]["spans"] == []'

# --- 4. lineage attach --claim ---------------------------------------------
# An unknown claim id is refused and writes nothing.
store_sum_before=$(cksum <.hueraki/store/store.txt) || fail "attach: cannot read the store"
run "lineage attach --claim (unknown claim)" 1 attach-unknown \
  lineage attach --invariant "$INVARIANT" --file src/lib.rs --lines 1-2 \
  --by dev@example.com --claim claim_no_such_claim --spec "$SPEC"
store_sum_after=$(cksum <.hueraki/store/store.txt) || fail "attach: cannot read the store"
[ "$store_sum_before" = "$store_sum_after" ] || fail "lineage attach --claim (unknown claim): the store changed"
echo "ok   lineage attach --claim refuses an unknown claim"

run "lineage attach --claim" 0 attach \
  lineage attach --invariant "$INVARIANT" --file src/lib.rs --lines 1-2 \
  --by dev@example.com --claim "$CLAIM" --spec "$SPEC"
echo "ok   lineage attach --invariant $INVARIANT --claim $CLAIM"

# --- 5. closure gate: done -------------------------------------------------
run "check --coverage" 0 closure check --coverage --format json
check_json "check --coverage (exit 0, failures 0, $INVARIANT ok)" closure \
  'd["failures"] == 0 and d["total"] >= 1 and any(e["id"] == INVARIANT and e["status"] == "ok" for e in d["entries"]) and all(e["status"] == "ok" for e in d["entries"])'

# --- 5a. gate 1 of the skill: strict, and for this claim -------------------
GATE='d["strict"] is True and d["failures"] == 0 and d["claim_failures"] == 0'
run "strict claim gate" 0 gate check --coverage --strict --spec "$SPEC" --claim "$CLAIM" --format json
check_json "check --coverage --strict --spec --claim (exit 0, strict, 0 failures, 0 claim failures)" gate \
  "$GATE"' and any(c["id"] == CLAIM and c["coverage"] == "implemented" and c["invariants"] == [INVARIANT] for c in d["claims"]) and all(s["state"] == "ok" for e in d["entries"] for s in e["spans"])'

# --- 5b. the claim gate fails on a claim without an invariant --------------
OTHER_CLAIM="claim_checkout_api_contract"
run "claim gate (claim without invariant)" 1 gate-none check --coverage --strict --spec "$SPEC" --claim "$OTHER_CLAIM" --format json
check_json "claim gate on $OTHER_CLAIM (exit 1, coverage none, not done)" gate-none \
  'd["strict"] is True and d["failures"] == 0 and d["claim_failures"] == 1 and any(c["id"] == "'"$OTHER_CLAIM"'" and c["coverage"] == "none" and c["invariants"] == [] for c in d["claims"])'
# A claim id the spec does not have is an error (exit 2), not "not done".
run "claim gate (unknown claim)" 2 gate-unknown check --coverage --strict --spec "$SPEC" --claim claim_no_such_claim --format json
check_json "claim gate refuses an unknown claim (exit 2, missing_input, no report)" gate-unknown \
  'd["schema"] == "raki.spec-report.v1" and d["status"] == "missing_input" and d["summary"] == {} and d["items"] == [] and d["diagnostics"][0]["kind"] == "not_found"'

# --- 5c. edit after attach: stale span, then detach and re-attach ----------
cat >src/lib.rs <<'EOF' || fail "edit: cannot rewrite src/lib.rs"
// REQ-INV-001 the checkout call to action is validated before render
pub fn validate_checkout_cta(color: &str) -> bool { color == "red" }
EOF
run "strict claim gate after edit" 1 gate-stale check --coverage --strict --spec "$SPEC" --claim "$CLAIM" --format json
check_json "strict gate after an edit of the attached span (exit 1, stale-lineage)" gate-stale \
  'd["strict"] is True and d["failures"] == 1 and d["claim_failures"] == 1 and any(e["id"] == INVARIANT and e["status"] == "stale-lineage" and [(s["file"], s["line_start"], s["line_end"], s["state"]) for s in e["spans"]] == [("src/lib.rs", 1, 2, "changed")] for e in d["entries"]) and d["span_states"]["changed"] == 1'
# Without --strict the same store still passes: that is why the gate is strict.
run "check --coverage after edit (not strict)" 0 closure-stale check --coverage --format json
check_json "check --coverage without --strict does not see the edit (exit 0)" closure-stale \
  'd["strict"] is False and d["failures"] == 0 and d["span_states"]["changed"] == 1'

run "lineage attach --remove (stale span)" 0 detach \
  lineage attach --remove --invariant "$INVARIANT" --file src/lib.rs --lines 1-2
run "lineage attach --claim (re-attach)" 0 reattach \
  lineage attach --invariant "$INVARIANT" --file src/lib.rs --lines 1-2 \
  --by dev@example.com --claim "$CLAIM" --spec "$SPEC"
run "strict claim gate after re-attach" 0 gate-again check --coverage --strict --spec "$SPEC" --claim "$CLAIM" --format json
check_json "strict gate after detach and re-attach (exit 0)" gate-again \
  "$GATE"' and d["span_states"] == {"ok": 1, "changed": 0, "out-of-range": 0, "broken": 0}'

# --- 6. the claim link was stored ------------------------------------------
run "lineage claim" 0 lineage lineage "$SPEC" "claim:$CLAIM" --store .hueraki/store --format json
check_json "lineage claim:$CLAIM lists $INVARIANT and its span" lineage \
  'd["schema"] == "raki.spec-report.v1" and d["command"] == "lineage" and d["status"] == "ok" and any(i["id"] == INVARIANT for i in d["summary"]["invariants"]) and any(s["invariant"] == INVARIANT and s["file"] == "src/lib.rs" and s["line_start"] == 1 and s["line_end"] == 2 for s in d["summary"]["spans"])'

# Another claim of the same spec is not linked.
run "lineage other claim" 0 lineage-other lineage "$SPEC" "claim:claim_checkout_api_contract" --store .hueraki/store --format json
check_json "lineage of another claim lists nothing" lineage-other \
  'd["status"] == "ok" and d["summary"]["invariants"] == [] and d["summary"]["spans"] == []'

# --- 7. drift gate: the spec is unchanged ----------------------------------
cmp -s "$EXAMPLE" "$SPEC" || fail "drift --from/--to: the spec copy changed during the task"
run "drift --from/--to (unchanged spec)" 0 drift-ok drift --from "$SNAP" --to "$SPEC" --format json
check_json "drift --from/--to snapshot vs spec (exit 0, ok, 0 events)" drift-ok \
  "$ENVELOPE"' and d["status"] == "ok" and d["summary"]["drift_events"] == 0 and d["items"] == []'

# --- 8. drift gate, not-done side: the spec changed ------------------------
cp "$EXAMPLE_NEXT" changed.reqspec || fail "drift --from/--to: cp of the changed spec failed"
run "drift --from/--to (changed spec)" 1 drift-changed drift --from "$SNAP" --to changed.reqspec --format json
check_json "drift --from/--to snapshot vs changed spec (exit 1, drift)" drift-changed \
  "$ENVELOPE"' and d["status"] == "drift" and d["summary"]["drift_events"] >= 1 and len(d["items"]) >= 1 and len(d["items"]) == d["summary"]["drift_events"] and all(i["kind"] and i["explanation"] and isinstance(i["impacts"], list) for i in d["items"]) and any(p["kind"] == "claim" and p["id"] == CLAIM for i in d["items"] for p in i["impacts"])'

# A missing snapshot is an error, not a pass.
run "drift --from/--to (missing snapshot)" 2 drift-missing drift --from .hueraki/snapshots/no-such-task.reqspec --to "$SPEC" --format json
check_json "drift --from/--to with a missing snapshot (exit 2, missing_input)" drift-missing \
  'd["schema"] == "raki.spec-report.v1" and d["status"] == "missing_input" and len(d["diagnostics"]) >= 1 and d["diagnostics"][0]["kind"] == "not_found"'

# The snapshot is still the baseline at the end of the task.
cmp -s "$EXAMPLE" "$SNAP" || fail "snapshot: $SNAP changed during the task"

echo "spec-implement.sh: all checks passed ($RAKI)"
