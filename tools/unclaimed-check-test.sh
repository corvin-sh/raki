#!/bin/sh
# Exercises tools/unclaimed-check.sh on a stub tree: pass, unlisted
# item, stale entry (absent from output, and now claimed), UNAPPROVED
# header, missing allow-list, failing measurement. Run from the repository
# root: sh tools/unclaimed-check-test.sh
set -u
CHECK=$(pwd)/tools/unclaimed-check.sh
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
mkdir -p "$T/tools"
cat > "$T/tools/unclaimed-code.py" <<'PY'
import os, sys
if os.environ.get("STUB_FAIL"):
    sys.exit(3)
print("item unclaimed crates/a/src/lib.rs:10 fn alpha")
print("item unclaimed crates/b/src/lib.rs:20 struct Beta")
print("item claimed crates/a/src/lib.rs:30 fn gamma")
PY
A=$T/tools/unclaimed-allow.txt
H='# Approved by operator 2026-12-15'
fail=0
run() { # expected-exit expected-output-substring
  out=$(cd "$T" && sh "$CHECK" 2>&1); rc=$?
  if [ "$rc" -ne "$1" ] || ! printf '%s\n' "$out" | grep -qF "$2"; then
    echo "FAIL: want exit $1 with '$2', got $rc: $out"; fail=1
  fi
}
ALPHA='- `crates/a/src/lib.rs` `alpha` - claim_x - used by x'
BETA='- `crates/b/src/lib.rs` `Beta` - claim_y - used by y'
printf '%s\n' "$H" "$ALPHA" "$BETA" > "$A"
run 0 'every unclaimed item is listed'
printf '%s\n' "$H" "$ALPHA" > "$A"
run 1 'unlisted: crates/b/src/lib.rs Beta'
printf '%s\n' "$H" "$ALPHA" "$BETA" '- `crates/c/src/lib.rs` `gone` - claim_z - deleted' > "$A"
run 1 'stale: crates/c/src/lib.rs gone'
printf '%s\n' "$H" "$ALPHA" "$BETA" '- `crates/a/src/lib.rs` `gamma` - claim_z - now claimed' > "$A"
run 1 'stale: crates/a/src/lib.rs gamma'
printf '%s\n' '# UNAPPROVED' "$ALPHA" "$BETA" > "$A"
run 1 'UNAPPROVED'
rm "$A"
run 2 'missing tools/unclaimed-allow.txt'
printf '%s\n' "$H" "$ALPHA" "$BETA" > "$A"
STUB_FAIL=1 run 2 'unclaimed-code.py failed'
[ "$fail" -eq 0 ] && echo "unclaimed-check-test: ok"
exit "$fail"
