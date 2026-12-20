#!/usr/bin/env sh
# Replay docs/tutorials/getting-started.md against the freshly built binary.
#
# Every line of every ```sh fenced block is a command. The commands run in
# order, in a scratch directory that holds a copy of docs/examples and a
# target/release/raki that points at the built binary. A command must exit 0,
# or the code written next to it as a trailing comment: `<cmd>  # exit 1`.
#
# A plain ``` fenced block that follows a ```sh block is an expected-output
# block: it is compared with the combined stdout+stderr of the last command of
# that sh block, after masking volatile values (see mask()). A mismatch fails.
#
# Overridable via environment:
#   RELEASE_BIN  path to the built `raki` binary (default target/release/raki)
#   TUTORIAL     tutorial to replay (default docs/tutorials/getting-started.md)
set -eu

RELEASE_BIN="${RELEASE_BIN:-target/release/raki}"
TUTORIAL="${TUTORIAL:-docs/tutorials/getting-started.md}"
ROOT=$(pwd)
case "$RELEASE_BIN" in /*) ;; *) RELEASE_BIN="$ROOT/$RELEASE_BIN" ;; esac
[ -x "$RELEASE_BIN" ] || { echo "check-tutorial: no binary at $RELEASE_BIN" >&2; exit 2; }
[ -f "$TUTORIAL" ] || { echo "check-tutorial: no tutorial at $TUTORIAL" >&2; exit 2; }

SCRATCH=$(mktemp -d)
trap 'rm -rf "$SCRATCH"' EXIT
mkdir -p "$SCRATCH/work/docs" "$SCRATCH/work/target/release"
cp -R "$ROOT/docs/examples" "$SCRATCH/work/docs/examples"
ln -s "$RELEASE_BIN" "$SCRATCH/work/target/release/raki"

# Volatile values: the commit hash of `raki --version` and timings.
mask() {
  sed -e 's/([0-9a-f]\{7,40\}[^)]*)/(<hash>)/g' \
      -e 's/^\(raki [0-9][0-9.]*\) (<hash>)$/\1/' \
      -e 's/[0-9][0-9.]*m\{0,1\}s\b/<time>/g'
}

# Records: C<TAB>cmd (command line), E<TAB>line (expected line), X (end of an
# expected block), O (expected block of a skipped command: nothing to compare).
awk '
  /^```sh[ \t]*$/ { mode = "sh"; seen_sh = 1; next }
  /^```[ \t]*$/ && mode == "" {
    if (seen_sh) { mode = "exp"; print "B" } else { mode = "other" }
    seen_sh = 0
    next
  }
  /^```/ {
    if (mode == "exp") print "X"
    if (mode == "" && $0 != "```") { mode = "other"; seen_sh = 0 } else mode = ""
    next
  }
  mode == "sh" && $0 !~ /^[ \t]*(#|$)/ { print "C\t" $0; next }
  mode == "exp" { print "E\t" $0; next }
' "$TUTORIAL" > "$SCRATCH/records"

fail=0
last_out="$SCRATCH/last.out"
: > "$last_out"
skipped_last=0
n=0
cd "$SCRATCH/work"
while IFS= read -r rec; do
  kind=${rec%%"	"*}
  body=${rec#*"	"}
  case "$kind" in
    C)
      n=$((n + 1))
      want=0
      case "$body" in *"# exit "[0-9]*) want=${body##*# exit }; body=${body%%#*} ;; esac
      # Explicit mapping rules for steps that cannot run offline or would
      # recurse; each one is reported, never silently dropped.
      case "$body" in
        "git clone "*)    echo "skip[$n]: $body (network; the scratch dir stands in for the clone)"; skipped_last=1; continue ;;
        "cd hueraki"*|"cd raki"*)    echo "skip[$n]: $body (scratch dir is the clone root)"; skipped_last=1; continue ;;
        "make build"*)    echo "skip[$n]: $body (the binary under test is already built)"; skipped_last=1; continue ;;
        "make examples"*) echo "skip[$n]: $body (would recurse into this script)"; skipped_last=1; continue ;;
        "make run ARGS="*)
          args=${body#make run ARGS=}
          body="./target/release/raki $(eval "printf '%s' $args")"
          ;;
      esac
      skipped_last=0
      set +e
      sh -c "$body" > "$last_out" 2>&1
      code=$?
      set -e
      if [ "$code" -ne "$want" ]; then
        echo "FAIL[$n]: $body exited $code, tutorial says $want" >&2
        sed 's/^/  | /' "$last_out" >&2
        fail=1
      else
        echo "ok[$n]: $body (exit $code)"
      fi
      ;;
    B) : > "$SCRATCH/expected" ;;
    E) printf '%s\n' "$body" >> "$SCRATCH/expected" ;;
    X)
      if [ "$skipped_last" -eq 1 ]; then
        echo "skip: expected-output block of a skipped command"
        continue
      fi
      mask < "$SCRATCH/expected" > "$SCRATCH/expected.m"
      mask < "$last_out" > "$SCRATCH/actual.m"
      if diff -u "$SCRATCH/expected.m" "$SCRATCH/actual.m" > "$SCRATCH/diff"; then
        echo "ok: expected output matches"
      else
        echo "FAIL: expected output differs from the real output:" >&2
        cat "$SCRATCH/diff" >&2
        fail=1
      fi
      ;;
  esac
done < "$SCRATCH/records"

if [ "$fail" -ne 0 ]; then
  echo "check-tutorial: $TUTORIAL is out of date with the binary" >&2
  exit 1
fi
echo "check-tutorial: $TUTORIAL ok ($n commands)"
