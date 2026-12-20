#!/usr/bin/env sh
# Smoke test for the spec-author skill.
#
# Runs the raki calls that plugin/skills/spec-author/SKILL.md uses (propose
# with the fragment on stdin, then check and conflicts) against temporary
# copies of docs/examples/checkout.reqspec and checks the JSON envelope of
# each one. Also runs the full write step of the skill (both lines), the
# documented edit of an existing claim (a `status superseded` or `status
# waived` line in its header), and a fragment that holds a line
# `EOF`. The copies live in a temporary directory outside the repository that
# is removed on exit. Writes nothing into the repository.
#
# Overridable via environment:
#   RAKI   path to the raki binary (default <repo>/target/release/raki, where
#          <repo> is found from the location of this script, not from the cwd)
set -u

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd) || {
  echo "spec-author.sh: cannot find the directory of the script" >&2
  exit 1
}
repo_root=$(CDPATH= cd -- "$script_dir/../.." && pwd) || {
  echo "spec-author.sh: cannot find the repository root" >&2
  exit 1
}

RAKI="${RAKI:-$repo_root/target/release/raki}"
EXAMPLE="$repo_root/docs/examples/checkout.reqspec"
CLEAN_CLAIM="claim_checkout_cta_label"
BAD_CLAIM="claim_checkout_blue_cta"

fail() {
  echo "spec-author.sh: FAIL: $*" >&2
  exit 1
}

command -v python3 >/dev/null 2>&1 || fail "python3 is needed to check the JSON"
[ -x "$RAKI" ] || fail "raki binary not found or not executable: $RAKI (run 'make build' or set RAKI)"
[ -r "$EXAMPLE" ] || fail "example spec not readable: $EXAMPLE"

tmp_dir=$(mktemp -d "${TMPDIR:-/tmp}/spec-author.XXXXXX") || fail "mktemp -d failed"
trap 'rm -rf "$tmp_dir"' EXIT
trap 'exit 1' HUP INT TERM
tmp_dir=$(CDPATH= cd -- "$tmp_dir" && pwd -P) || fail "cannot resolve the temporary directory"
real_root=$(CDPATH= cd -- "$repo_root" && pwd -P) || fail "cannot resolve the repository root"
case "$tmp_dir/" in
  "$real_root"/*) fail "temporary directory $tmp_dir is inside the repository; set TMPDIR to a path outside it" ;;
esac

SPEC="$tmp_dir/checkout.reqspec"
SNAPSHOT="$tmp_dir/checkout.before"
CLEAN="$tmp_dir/clean.fragment"
BAD="$tmp_dir/conflicting.fragment"
err_file="$tmp_dir/check.err"

cp "$EXAMPLE" "$SPEC" || fail "copy of the example spec to $SPEC"
cp "$EXAMPLE" "$SNAPSHOT" || fail "snapshot of the example spec"

# Fragments: ReqSpec without a module line, using the aliases the spec declares.
cat > "$CLEAN" <<'EOF' || fail "write of the clean fragment"
requirement checkout_cta_label
  owner alice
  priority P2
  source product_note
{
  subject checkout.primary_cta
  must design_ui.label == "Pay now"
}
EOF

cat > "$BAD" <<'EOF' || fail "write of the conflicting fragment"
requirement checkout_blue_cta
  owner alice
  priority P2
  source product_note
{
  subject checkout.primary_cta
  must design_ui.color == design_ui.Color.blue_600
}
EOF

# expect <label> <stdin-file> <exit> <command> <status> <python-expr> <raki args...>
# Runs "$RAKI" <raki args...> --format json with <stdin-file> on stdin, then
# checks the exit code, the envelope (schema, command, status,
# field types) and one more Python expression over the parsed envelope `d`.
expect() {
  label="$1"
  stdin_file="$2"
  want_exit="$3"
  want_command="$4"
  want_status="$5"
  check="$6"
  shift 6
  out=$("$RAKI" "$@" --format json <"$stdin_file" 2>/dev/null)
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

# same <label> <file-a> <file-b>: the two files are byte-identical.
same() {
  cmp -s "$2" "$3" || fail "$1: $2 differs from $3"
  echo "ok   $1"
}

# write_step <spec> <fragment>: step 5 of the skill, both lines, as written
# (the trailing-newline guard, then the append); raki apply now writes the spec.
write_step() {
  SPEC_W="$1"
  FRAG_W="$2"
  [ -z "$(tail -c 1 "$SPEC_W")" ] || printf '\n' >> "$SPEC_W"
  { printf '\n'; cat "$FRAG_W"; } >> "$SPEC_W"
}

# own_line <label> <spec> <line>: <line> is a whole line of <spec>, exactly
# once, and the line before it is empty.
own_line() {
  python3 -c '
import sys
spec, want = sys.argv[1:3]
lines = open(spec, "rb").read().decode().split("\n")
at = [n for n, l in enumerate(lines) if l == want]
if len(at) != 1:
    sys.exit("%r is a whole line %d times, expected once" % (want, len(at)))
if at[0] == 0 or lines[at[0] - 1] != "":
    sys.exit("the line before %r is not empty" % want)
' "$2" "$3" 2>"$err_file" || fail "$1: $(cat "$err_file")"
  echo "ok   $1"
}


# 1. A clean fragment: nothing to ask, the skill may go on to agreement.
expect "propose clean fragment" "$CLEAN" 0 propose ok \
  's["conflicts"] == 0 and items == [] and s["proposed_claims"] == ["'"$CLEAN_CLAIM"'"] and s["module"] == "checkout"' \
  propose "$SPEC" --claims -

# 2. A conflicting fragment: exit 1 is a result, each item gives the skill
#    what it needs to ask the person (the other claim, its owner, the outcome).
expect "propose conflicting fragment" "$BAD" 1 propose conflicts \
  's["conflicts"] >= 1 and s["conflicts"] == len(items) and s["proposed_claims"] == ["'"$BAD_CLAIM"'"] and all("'"$BAD_CLAIM"'" in i["proposed_claims"] and i["outcome"] and i["explanation"] and i["id"].startswith("conflict_") and isinstance(i["sides"], list) and "winner" in i and isinstance(i["losers"], list) and "loser" not in i for i in items) and {"id": "claim_brand_primary_cta_color", "owner": "bruna@example.com"} in [o for i in items for o in i["other_claims"]] and {"id": "claim_checkout_red_center_cta", "owner": "alice@example.com"} in [o for i in items for o in i["other_claims"]]' \
  propose "$SPEC" --claims -

# 3. A fragment that does not parse is reported in the envelope, with
#    diagnostics, and is the agent's to fix.
printf 'module other\n' > "$tmp_dir/broken.fragment" || fail "write of the broken fragment"
expect "propose fragment with a module line" "$tmp_dir/broken.fragment" 1 propose parse_error \
  'len(d["diagnostics"]) >= 1 and s == {} and items == []' \
  propose "$SPEC" --claims -

# 4. propose writes nothing: the copy is still the example, byte for byte.
same "propose left the spec copy unchanged" "$SPEC" "$EXAMPLE"

# 5. The write the skill does after agreement: the full step 5, both lines.
#    5a. The spec copy ends with a newline (the example does).
[ -z "$(tail -c 1 "$SPEC")" ] || fail "write step: the example spec is expected to end with a newline"
write_step "$SPEC" "$CLEAN" || fail "write step on $SPEC"

expect "check after the write (spec ends with a newline)" /dev/null 0 check ok \
  's["module"] == "checkout" and s["claims"] == 7' \
  check "$SPEC"
own_line "fragment starts on its own line (spec ends with a newline)" "$SPEC" "requirement checkout_cta_label"

# The example already has one conflict; the write must not add another.
expect "conflicts after the write" /dev/null 1 conflicts conflicts \
  's["conflicts"] == 1 and len(items) == 1 and sorted(x["claim"] for x in items[0]["sides"]) == ["claim_brand_primary_cta_color", "claim_checkout_red_center_cta"] and "'"$CLEAN_CLAIM"'" not in [x["claim"] for x in items[0]["sides"]]' \
  conflicts "$SPEC"

#    5b. The last byte of the spec copy is not a newline: without the first
#        line of the step the fragment would be glued to the closing brace.
SPEC_NONL="$tmp_dir/checkout-no-newline.reqspec"
python3 -c '
import sys
data = open(sys.argv[1], "rb").read().rstrip(b"\n")
open(sys.argv[2], "wb").write(data)
' "$EXAMPLE" "$SPEC_NONL" || fail "write of the spec copy without a trailing newline"
[ -n "$(tail -c 1 "$SPEC_NONL")" ] || fail "write step: $SPEC_NONL still ends with a newline"
expect "check before the write (spec without a trailing newline)" /dev/null 0 check ok \
  's["claims"] == 6' \
  check "$SPEC_NONL"
write_step "$SPEC_NONL" "$CLEAN" || fail "write step on $SPEC_NONL"

expect "check after the write (spec without a trailing newline)" /dev/null 0 check ok \
  's["module"] == "checkout" and s["claims"] == 7' \
  check "$SPEC_NONL"
own_line "fragment starts on its own line (spec without a trailing newline)" "$SPEC_NONL" "requirement checkout_cta_label"
same "both write cases give the same spec" "$SPEC" "$SPEC_NONL"

# 6. "The new claim wins" / "the existing one is waived": the edit of an
#    existing claim that the skill documents. The losing claim gets a status
#    line in its header; it stays in the file and is no longer solved.
RED_CLAIM="claim_checkout_red_center_cta"
BRAND_CLAIM="claim_brand_primary_cta_color"
SPEC_EDIT="$tmp_dir/checkout-edit.reqspec"
BEFORE_EDIT="$tmp_dir/spec.before-edit"
cp "$EXAMPLE" "$SPEC_EDIT" || fail "copy of the example spec to $SPEC_EDIT"

# Before the edit the red claim wins over the blue one, and no claim is
# inactive: the key is absent.
expect "propose blue fragment: the red claim wins" "$BAD" 1 propose conflicts \
  '[i["winner"] for i in items if "'"$RED_CLAIM"'" in [o["id"] for o in i["other_claims"]]] == ["'"$RED_CLAIM"'"] and "inactive_claims" not in s' \
  propose "$SPEC_EDIT" --claims -

# set_status <spec> <claim id> <status>: the edit itself. Adds `status
# <status>` as the last header line of the claim, directly above `{`, or
# changes the value of the status line the header already has. (The skill
# does this with its Edit tool; the bytes that result are the same.)
set_status() {
  python3 -c '
import sys
spec, claim, status = sys.argv[1:4]
name = claim[len("claim_"):]
lines = open(spec).read().split("\n")
starts = [i for i, l in enumerate(lines) if l.split() and l.split()[-1] == name and not l.startswith(" ")]
if len(starts) != 1:
    sys.exit("expected one header line of %s, got %d" % (claim, len(starts)))
start = starts[0]
brace = min(i for i in range(start, len(lines)) if lines[i] == "{")
header = range(start + 1, brace)
if not any(lines[i].split()[:1] == ["owner"] for i in header):
    sys.exit("lines %d..%d are not the header of %s" % (start + 1, brace + 1, claim))
have = [i for i in header if lines[i].split()[:1] == ["status"]]
if len(have) > 1:
    sys.exit("%s has more than one status line" % claim)
if have:
    lines[have[0]] = "  status " + status
else:
    lines.insert(brace, "  status " + status)
open(spec, "w").write("\n".join(lines))
' "$1" "$2" "$3" 2>"$err_file" || fail "edit: $(cat "$err_file")"
}

# The edit: keep a copy, then one status line in the header of the red claim.
cp "$SPEC_EDIT" "$BEFORE_EDIT" || fail "edit: copy of the spec before the edit"
set_status "$SPEC_EDIT" "$RED_CLAIM" superseded
[ "$(wc -l <"$SPEC_EDIT")" -eq "$(($(wc -l <"$BEFORE_EDIT") + 1))" ] || fail "edit: expected exactly one line more than before"
[ "$(grep -cx '  status superseded' "$SPEC_EDIT")" -eq 1 ] || fail "edit: expected one status superseded line"
# Every line of the claim is still there: nothing was removed by hand.
[ "$(grep -v -x '  status superseded' "$SPEC_EDIT" | cmp -s - "$BEFORE_EDIT"; echo $?)" -eq 0 ] \
  || fail "edit: the spec differs from the copy by more than the status line"
echo "ok   edit: status superseded in the header of $RED_CLAIM"

# Re-run check, propose and conflicts; the edit counts only on what they say.
# `check` still sees every claim.
expect "check after the edit" /dev/null 0 check ok \
  's["module"] == "checkout" and s["claims"] == 6' \
  check "$SPEC_EDIT"

# The red claim is named as inactive and is gone from the propose result. The
# brand policy still stands against blue: the skill reports what remains and
# writes nothing yet.
expect "propose after the edit: the red claim is inactive and no longer stands against blue" "$BAD" 1 propose conflicts \
  's["proposed_claims"] == ["'"$BAD_CLAIM"'"] and s["inactive_claims"] == ["'"$RED_CLAIM"'"] and all("'"$RED_CLAIM"'" not in [o["id"] for o in i["other_claims"]] and i["winner"] != "'"$RED_CLAIM"'" for i in items) and [o for i in items for o in i["other_claims"]] == [{"id": "'"$BRAND_CLAIM"'", "owner": "bruna@example.com"}]' \
  propose "$SPEC_EDIT" --claims -

# With the red claim inactive `conflicts` names no conflict, and the solver
# cannot decide: the skill must report "the solver could not decide", not
# "none".
expect "conflicts after the edit (unknown, 0 conflicts, solver undecided)" /dev/null 1 conflicts unknown \
  's["conflicts"] == 0 and items == [] and s["solver_status"] == "unknown" and s["inactive_claims"] == ["'"$RED_CLAIM"'"]' \
  conflicts "$SPEC_EDIT"

# A second run of the edit on the same claim changes the value of the status
# line; the header does not get a second one.
SPEC_WAIVED="$tmp_dir/checkout-waived.reqspec"
cp "$SPEC_EDIT" "$SPEC_WAIVED" || fail "edit: copy for the second status"
set_status "$SPEC_WAIVED" "$RED_CLAIM" waived
[ "$(wc -l <"$SPEC_WAIVED")" -eq "$(wc -l <"$SPEC_EDIT")" ] || fail "edit: a second status line was added"
expect "propose with the red claim waived: same result as superseded" "$BAD" 1 propose conflicts \
  's["inactive_claims"] == ["'"$RED_CLAIM"'"] and [o["id"] for i in items for o in i["other_claims"]] == ["'"$BRAND_CLAIM"'"]' \
  propose "$SPEC_WAIVED" --claims -

# The owners also waive the brand policy for this button. Now nothing stands
# against the blue fragment, and propose names both claims it left out, in the
# order of the spec. The solver cannot decide the base spec (its lineage and
# temporal assertions), so propose exits 1 with status unknown (#218, ADR-0031).
set_status "$SPEC_EDIT" "$BRAND_CLAIM" waived
expect "check after the second edit" /dev/null 0 check ok \
  's["claims"] == 6' \
  check "$SPEC_EDIT"
expect "propose after both edits: unknown base, the losing claims are inactive" "$BAD" 1 propose unknown \
  's["proposed_claims"] == ["'"$BAD_CLAIM"'"] and s["conflicts"] == 0 and items == [] and s["base_status"] == "unknown" and s["inactive_claims"] == ["'"$BRAND_CLAIM"'", "'"$RED_CLAIM"'"]' \
  propose "$SPEC_EDIT" --claims -

# The copy made before the edit puts the spec back, byte for byte.
cp "$BEFORE_EDIT" "$SPEC_EDIT" || fail "edit: restore of the copy"
same "the copy puts the spec back" "$SPEC_EDIT" "$EXAMPLE"

# 7. A fragment with a line that is exactly `EOF`, followed by a line that
#    would be a shell command. The skill writes the fragment with its
#    file-writing tool to a file in a fresh temporary directory and passes
#    only the path to the shell; here the same file is written by a program
#    that gets the text as data. The text is never part of a shell command.
FRAG_DIR=$(mktemp -d "$tmp_dir/spec-author.XXXXXX") || fail "mktemp -d for the fragment"
FRAG="$FRAG_DIR/fragment"
CANARY="$tmp_dir/canary"
EOF_TEXT=$(printf '%s\n' \
  'requirement checkout_cta_label' \
  '  owner alice' \
  '  priority P2' \
  '  source product_note' \
  '{' \
  '  subject checkout.primary_cta' \
  '  must design_ui.label == "Pay now"' \
  '}' \
  'EOF' \
  "touch \"$CANARY\"" \
  "\$(touch \"$CANARY\")")
FRAG_TEXT="$EOF_TEXT" python3 -c '
import os, sys
open(sys.argv[1], "w").write(os.environ["FRAG_TEXT"] + "\n")
' "$FRAG" || fail "write of the fragment with an EOF line"
[ "$(sed -n 9p "$FRAG")" = "EOF" ] || fail "fragment with an EOF line: line 9 is not exactly EOF"
[ "$(sed -n 10p "$FRAG")" = "touch \"$CANARY\"" ] || fail "fragment with an EOF line: line 10 is not the command text"
[ "$(wc -l <"$FRAG")" -eq 11 ] || fail "fragment with an EOF line: expected 11 lines in $FRAG"

# The bytes that reach propose hold the EOF line: the parser names it, by its
# line number. (ReqSpec has no statement `EOF`, so this is a parse error.)
SPEC_EOF="$tmp_dir/checkout-eof.reqspec"
cp "$EXAMPLE" "$SPEC_EOF" || fail "copy of the example spec to $SPEC_EOF"
expect "propose fragment with an EOF line: the line reaches raki" "$FRAG" 1 propose parse_error \
  'any(m["kind"] == "parse" and m["line"] == 9 and m["message"].startswith("line 9:") and m["message"].endswith("EOF") for m in d["diagnostics"])' \
  propose "$SPEC_EOF" --claims -
same "propose left the spec copy unchanged (EOF fragment)" "$SPEC_EOF" "$EXAMPLE"
[ ! -e "$CANARY" ] || fail "propose of the EOF fragment: text after the EOF line was run as a shell command"
echo "ok   propose: nothing after the EOF line was run"

# The write step keeps the same bytes. (The skill never writes a fragment
# that does not parse; this only shows what the step does with the content.)
write_step "$SPEC_EOF" "$FRAG" || fail "write step with the EOF fragment"
{ cat "$EXAMPLE"; printf '\n'; cat "$FRAG"; } > "$tmp_dir/checkout-eof.expected" || fail "expected spec for the EOF fragment"
same "the spec after the write holds the EOF fragment unchanged" "$SPEC_EOF" "$tmp_dir/checkout-eof.expected"
own_line "the EOF fragment starts on its own line" "$SPEC_EOF" "requirement checkout_cta_label"
[ "$(grep -cx 'EOF' "$SPEC_EOF")" -eq 1 ] || fail "write step: the spec does not hold the line EOF exactly once"
[ ! -e "$CANARY" ] || fail "write step with the EOF fragment: text after the EOF line was run as a shell command"
echo "ok   write: nothing after the EOF line was run"

# 8. The example in the repository was never touched.
same "docs/examples/checkout.reqspec unchanged" "$EXAMPLE" "$SNAPSHOT"

echo "spec-author.sh: all checks passed ($RAKI)"
