#!/usr/bin/env sh
# Smoke test for the spec-author skill.
#
# Runs the raki calls that plugin/skills/spec-author/SKILL.md uses (propose
# with the fragment on stdin, then check and conflicts) against temporary
# copies of docs/examples/checkout.reqspec and checks the JSON envelope of
# each one. Also runs the full write step of the skill (both lines), the
# way to retire existing claims (`propose --supersede`, `approve --retire`,
# `apply`), and a fragment that holds a line
# `EOF`. The copies live in a temporary directory outside the repository that
# is removed on exit. Writes nothing into the repository.
#
# Also checks the two writing rules of the skill file (the unit in the
# attribute name, a fixed set of value words as an `enum`): each rule is in
# the text, and the example of the skill file, taken from that file, passes
# `raki check` and is refused once its enum value is a word outside the enum.
#
# Overridable via environment:
#   RAKI   path to the raki binary (default <repo>/target/release/raki, where
#          <repo> is found from the location of this script, not from the cwd)
#   SKILL  path to the skill file whose writing rules and example are checked
#          (default <repo>/plugin/skills/spec-author/SKILL.md)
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
SKILL="${SKILL:-$repo_root/plugin/skills/spec-author/SKILL.md}"
EXAMPLE="$repo_root/docs/examples/checkout.reqspec"
CLEAN_CLAIM="claim_checkout_cta_label"
BAD_CLAIM="claim_checkout_blue_cta"

fail() {
  echo "spec-author.sh: FAIL: $*" >&2
  exit 1
}

command -v python3 >/dev/null 2>&1 || fail "python3 is needed to check the JSON"

# The two writing rules of the skill, each checked on its own, in the text
# outside the fenced blocks (so the example alone does not count as the rule)
# and with line breaks read as spaces. Needs no raki binary.
[ -r "$SKILL" ] || fail "skill text: skill file not readable: $SKILL"
skill_rule() {
  rule="$1"
  shift
  missing=$(python3 -c '
import sys

text = open(sys.argv[1], encoding="utf-8").read()
prose, fenced = [], False
for line in text.split("\n"):
    if line.lstrip().startswith("```"):
        fenced = not fenced
    elif not fenced:
        prose.append(line)
prose = " ".join(" ".join(prose).split())
print(", ".join(repr(w) for w in sys.argv[2:] if w not in prose))
' "$SKILL" "$@") || fail "skill text: cannot read $SKILL"
  [ -z "$missing" ] || fail "skill text: the rule \"$rule\" is missing from $SKILL (not found: $missing)"
  echo "ok   skill text: $rule"
}
skill_rule "the unit goes into the attribute name" \
  'unit' 'attribute name' '`minimum_notice_minutes`, not `minimum_notice`'
skill_rule "a fixed set of value words is an enum, checked in a forall block or under a bound subject" \
  'fixed set of value words' '`enum`' 'type' '`forall`' 'subject bound to a term'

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

# 6. "The new claim wins": the skill retires the existing claims with
#    `propose --supersede`, tells the person which ones, and passes the ids
#    the person agreed to as `approve --retire`. `apply` writes the spec.
RED_CLAIM="claim_checkout_red_center_cta"
BRAND_CLAIM="claim_brand_primary_cta_color"
mkdir -p "$tmp_dir/retire/.hueraki/store" || fail "retire: temporary store"
STORE="$tmp_dir/retire/.hueraki/store"
SPEC_RETIRE="$tmp_dir/retire/checkout.reqspec"
cp "$EXAMPLE" "$SPEC_RETIRE" || fail "copy of the example spec to $SPEC_RETIRE"

# Before, the red claim wins over the blue one, and no claim is retired.
expect "propose blue fragment: the red claim wins" "$BAD" 1 propose conflicts \
  '[i["winner"] for i in items if "'"$RED_CLAIM"'" in [o["id"] for o in i["other_claims"]]] == ["'"$RED_CLAIM"'"] and "superseded_claims" not in s' \
  propose "$SPEC_RETIRE" --claims -

# With the red claim retired the brand policy still stands against blue: the
# skill reports what remains.
expect "propose --supersede red: only the brand policy is left" "$BAD" 1 propose conflicts \
  's["superseded_claims"] == [{"claim": "'"$RED_CLAIM"'", "owner": "alice"}] and [o["id"] for i in items for o in i["other_claims"]] == ["'"$BRAND_CLAIM"'"]' \
  propose "$SPEC_RETIRE" --claims - --supersede "$RED_CLAIM"

# With both retired nothing stands against blue. The brand policy is P0, above
# the default cap, so the approver has to allow that priority as well.
expect "propose --supersede of both: P0 is above the cap" "$BAD" 1 propose priority_above_cap \
  's["conflicts"] == 0 and items == [] and [c["claim"] for c in s["priority_above_cap"]] == ["'"$BRAND_CLAIM"'"]' \
  propose "$SPEC_RETIRE" --claims - --supersede "$RED_CLAIM" --supersede "$BRAND_CLAIM"
same "propose --supersede left the spec unchanged" "$SPEC_RETIRE" "$EXAMPLE"

# The stored form, the refusal that names the claims, the approval, the write.
"$RAKI" propose "$SPEC_RETIRE" --claims - --supersede "$RED_CLAIM" --supersede "$BRAND_CLAIM" \
  --record --store "$STORE" <"$BAD" >"$tmp_dir/record.out" 2>/dev/null
ID=$(sed -n 's/^proposal=//p' "$tmp_dir/record.out")
[ -n "$ID" ] || fail "retire: propose --record gave no proposal id"
out=$("$RAKI" approve --proposal "$ID" --by bruna --allow-priority P0 --store "$STORE" --format json 2>/dev/null </dev/null)
[ $? -eq 2 ] || fail "retire: approve without --retire was not refused"
case "$out" in
  *'"unconfirmed_claims":[{"claim":"'"$RED_CLAIM"'","owner":"alice"},{"claim":"'"$BRAND_CLAIM"'","owner":"bruna"}]'*) ;;
  *) fail "retire: the refusal does not name both claims: $out" ;;
esac
[ ! -e "$STORE/proposals/$ID.approval" ] || fail "retire: the refused approve wrote a record"
echo "ok   approve without --retire is refused and names both claims"
"$RAKI" approve --proposal "$ID" --by bruna --allow-priority P0 --retire "$RED_CLAIM" \
  --retire "$BRAND_CLAIM" --store "$STORE" </dev/null >"$tmp_dir/approve.out" 2>/dev/null \
  || fail "retire: approve with --retire"
head -n 1 "$tmp_dir/approve.out" | "$RAKI" apply --proposal "$ID" --token-stdin --store "$STORE" \
  >/dev/null 2>&1 || fail "retire: apply"
[ "$(grep -cx '  status superseded' "$SPEC_RETIRE")" -eq 2 ] || fail "retire: expected two status superseded lines"
grep -v -x '  status superseded' "$SPEC_RETIRE" >"$tmp_dir/retire.rest"
head -c "$(wc -c <"$EXAMPLE")" "$tmp_dir/retire.rest" | cmp -s - "$EXAMPLE" \
  || fail "retire: apply changed more of the old claims than their status"
echo "ok   apply wrote two status lines and the new claim"
expect "check after apply" /dev/null 0 check ok 's["claims"] == 7' check "$SPEC_RETIRE"

# `conflicts` names no conflict and the solver cannot decide the rest: the
# skill must report "the solver could not decide", not "none".
expect "conflicts after apply (unknown, 0 conflicts)" /dev/null 1 conflicts unknown \
  's["conflicts"] == 0 and s["solver_status"] == "unknown" and s["inactive_claims"] == ["'"$BRAND_CLAIM"'", "'"$RED_CLAIM"'"]' \
  conflicts "$SPEC_RETIRE"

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

# 8. The example of the two writing rules, taken from the skill file itself:
#    the one fenced block that names `minimum_notice_minutes`.
SKILL_SPEC="$tmp_dir/skill-example.reqspec"
SKILL_BAD="$tmp_dir/skill-example-outside.reqspec"
OUTSIDE_WORD="not_a_declared_word"
python3 -c '
import re, sys

skill, good, bad, outside = sys.argv[1:5]
blocks, cur = [], None
for line in open(skill, encoding="utf-8").read().split("\n"):
    if line.lstrip().startswith("```"):
        if cur is None:
            cur = []
        else:
            blocks.append(cur)
            cur = None
    elif cur is not None:
        cur.append(line)
if cur is not None:
    sys.exit("a fenced block is not closed")
found = [b for b in blocks if any("minimum_notice_minutes" in l for l in b)]
if len(found) != 1:
    sys.exit("%d fenced blocks name minimum_notice_minutes, expected one" % len(found))
lines = found[0]

def need(pattern, what):
    hit = [m for m in (re.match(pattern, l) for l in lines) if m]
    if not hit:
        sys.exit("the example has no %s" % what)
    return hit

enums = {m.group(1): [v.strip() for v in m.group(2).split(",")]
         for m in need(r"enum\s+(\w+)\s*=\s*(.+)$", "`enum <Name> = ...` line")}
need(r"term\s+\w+\s+owner\s+\w+\s+\"", "`term` line")
attrs = {m.group(1): m.group(2) for m in need(r"\s+attr\s+([\w.]+)\s*:\s*(\w+)", "`attr <name> : <type>` line")}
if "minimum_notice_minutes" not in attrs:
    sys.exit("the example has no attr minimum_notice_minutes")
typed = {a: enums[t] for a, t in attrs.items() if t in enums}
if not typed:
    sys.exit("no attr of the example has an enum as its type")

# The assertion to change: after a `forall` line or a bound `subject` line,
# `<var>.<attr> == <value>` on an attribute of an enum type.
bound, at = None, None
for n, l in enumerate(lines):
    m = re.match(r"\s*(?:forall|subject)\s+(\w+)\s*:\s*[\w.]+", l)
    if m:
        bound = m.group(1)
    elif l.strip() == "}":
        bound = None
    elif bound:
        m = re.match(r"(\s*\w+\s+%s\.([\w.]+)\s*==\s*)\"?([\w.-]+)\"?\s*$" % re.escape(bound), l)
        if m and m.group(2) in typed and m.group(3) in typed[m.group(2)]:
            at = (n, m.group(1))
            break
if at is None:
    sys.exit("no claim of the example uses an enum value in a forall block or under a bound subject")
if any(outside in v for v in enums.values()):
    sys.exit("%r is a value of an enum of the example" % outside)

open(good, "w", encoding="utf-8").write("\n".join(lines) + "\n")
changed = list(lines)
changed[at[0]] = at[1] + outside
open(bad, "w", encoding="utf-8").write("\n".join(changed) + "\n")
' "$SKILL" "$SKILL_SPEC" "$SKILL_BAD" "$OUTSIDE_WORD" 2>"$err_file" \
  || fail "skill example: $(cat "$err_file")"
echo "ok   skill example taken from the skill file"

expect "skill example passes check" /dev/null 0 check ok \
  's["claims"] >= 1 and s["enums"] >= 1 and s["terms"] >= 1 and any(a["name"] == "minimum_notice_minutes" for t in s["term_declarations"] for a in t["attributes"])' \
  check "$SKILL_SPEC"

# The same example with a word outside the enum: raki refuses it, so the
# value of the example is a checked word and not an unbound one.
expect "skill example with a word outside the enum is refused" /dev/null 1 check parse_error \
  'any(m["kind"] == "parse" and "'"$OUTSIDE_WORD"'" in m["message"] and "is not in enum" in m["message"] for m in d["diagnostics"])' \
  check "$SKILL_BAD"

# 9. The example in the repository was never touched.
same "docs/examples/checkout.reqspec unchanged" "$EXAMPLE" "$SNAPSHOT"

echo "spec-author.sh: all checks passed ($RAKI)"
