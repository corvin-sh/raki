#!/usr/bin/env sh
# Smoke test for the plugin's MCP registration and its PreToolUse hook.
#
# Checks that plugin/.mcp.json registers one stdio server running `raki mcp`,
# that plugin/hooks/hooks.json registers the hook for Edit, Write, MultiEdit
# and NotebookEdit, and feeds the hook script JSON tool inputs: a *.reqspec
# path and a .hueraki/store/ path must be blocked (exit 2, message naming
# propose, approve and apply), an ordinary source path allowed (exit 0). Also:
# an uppercase extension, a backslash (Windows) path, a tool input without a
# path (refused: the hook fails closed) and NotebookEdit's notebook_path.
# Needs no raki binary. Writes nothing into the repository.
set -u

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd) || exit 1
plugin_dir=$(CDPATH= cd -- "$script_dir/.." && pwd) || exit 1
HOOK="$plugin_dir/hooks/refuse-raw-spec-edit.sh"

fail() {
  echo "hooks-and-mcp.sh: FAIL: $*" >&2
  exit 1
}

command -v python3 >/dev/null 2>&1 || fail "python3 is needed to check the JSON"
[ -r "$HOOK" ] || fail "hook script not readable: $HOOK"

python3 -c '
import json, sys
d = json.load(open(sys.argv[1]))
servers = d.get("mcpServers", d)
assert len(servers) == 1, "expected one server, got %r" % list(servers)
s = list(servers.values())[0]
assert s.get("type", "stdio") == "stdio", s
assert s["command"] == "raki", s
assert s["args"] == ["mcp"], s
' "$plugin_dir/.mcp.json" || fail ".mcp.json does not register one stdio raki mcp server"
echo "ok   .mcp.json registers raki mcp (stdio)"

python3 -c '
import json, sys
d = json.load(open(sys.argv[1]))
entries = d["hooks"]["PreToolUse"]
m = [e for e in entries if "refuse-raw-spec-edit.sh" in json.dumps(e)]
assert len(m) == 1, m
tools = set(m[0]["matcher"].split("|"))
assert {"Edit", "Write", "MultiEdit", "NotebookEdit"} <= tools, tools
' "$plugin_dir/hooks/hooks.json" || fail "hooks.json does not register the hook for Edit|Write|MultiEdit|NotebookEdit"
echo "ok   hooks.json registers the PreToolUse hook"

err_file=$(mktemp) || fail "mktemp"
in_file=$(mktemp) || fail "mktemp"
trap 'rm -f "$err_file" "$in_file"' EXIT INT TERM

# run_input <label> <want: block|refuse|allow> <tool> <tool_input members>
# The fourth argument is the inside of the tool_input object, as JSON text.
run_input() {
  # A here-document, not printf: some sh builds expand \uXXXX in printf
  # arguments, which would hide the escape from the hook under test.
  cat >"$in_file" <<EOF_HOOK_INPUT
{"session_id":"s","hook_event_name":"PreToolUse","tool_name":"$3","tool_input":{$4}}
EOF_HOOK_INPUT
  sh "$HOOK" <"$in_file" 2>"$err_file"
  code=$?
  case "$2" in
    block)
      [ "$code" -eq 2 ] || fail "$1: expected exit 2 (block), got $code"
      for w in propose approve apply; do
        grep -q "$w" "$err_file" || fail "$1: block message does not name $w"
      done
      ;;
    refuse)
      [ "$code" -eq 2 ] || fail "$1: expected exit 2 (path not resolved), got $code"
      grep -q "could not be resolved" "$err_file" \
        || fail "$1: message does not say the path could not be resolved: $(cat "$err_file")"
      ;;
    allow)
      [ "$code" -eq 0 ] || fail "$1: expected exit 0 (allow), got $code: $(cat "$err_file")"
      ;;
    *) fail "$1: unknown expectation $2" ;;
  esac
  echo "ok   $1"
}

# run_hook <label> <want> <tool> <file_path, as the inside of a JSON string>
run_hook() {
  run_input "$1" "$2" "$3" "\"file_path\":\"$4\",\"content\":\"x\""
}

# run_notebook <label> <want> <notebook_path, as the inside of a JSON string>
run_notebook() {
  run_input "$1" "$2" NotebookEdit "\"notebook_path\":\"$3\",\"new_source\":\"x\""
}

# input_has <label> <text>: the bytes of the last hook input, as od -c prints
# them with the blanks removed, hold <text>. od -c prints one \ per backslash
# byte, so a JSON-escaped backslash shows as two.
input_has() {
  od -An -c "$in_file" | tr -d ' \n' | grep -q -F -e "$2" \
    || fail "$1: the hook input does not hold the bytes $2"
  echo "ok   $1"
}

run_hook "Edit of a .reqspec is blocked" block Edit "/work/repo/raki.reqspec"
run_hook "Write under .hueraki/store/ is blocked" block Write "/work/repo/.hueraki/store/store.txt"
run_hook "MultiEdit of a relative .reqspec is blocked" block MultiEdit "docs/examples/checkout.reqspec"
run_hook "Write under a relative .hueraki/ path is blocked" block Write ".hueraki/store/store.txt"
run_hook "Edit of a .reqspec with an escaped quote is blocked" block Edit '/r/a\"b/spec.reqspec'
run_hook "Write under .hueraki/ with an escaped quote is blocked" block Write '/r/a\"b/.hueraki/store/store.txt'
run_hook "Write under .hueraki\/ (escaped slash, needs decoding) is blocked" block Write '.hueraki\/store/store.txt'
run_hook "Write of a .reqspec hidden behind a \u escape is blocked" block Write '/r/spec.reqspe\u0063'
run_hook "Write with a \u escape in an ordinary path is refused (fail closed)" block Write '/r/a\u002ers'
run_hook "Edit of a source path with an escaped backslash is allowed" allow Edit '/r/a\\b/main.rs'
run_hook "Edit of a source path with an escaped slash is allowed (needs decoding)" allow Edit '/r\/src/main.rs'
run_hook "Edit of a source file is allowed" allow Edit "/work/repo/crates/hueraki-cli/src/main.rs"
run_hook "Write of a .reqspec.md note is allowed" allow Write "/work/repo/notes/a.reqspec.md"

# Case: the match is case-insensitive.
run_hook "Write of x.REQSPEC (uppercase extension) is blocked" block Write "x.REQSPEC"
run_hook "Edit of a mixed-case .ReqSpec is blocked" block Edit "/work/repo/Raki.ReqSpec"
run_hook "Write under an uppercase .HUERAKI/ is blocked" block Write "/work/repo/.HUERAKI/store/store.txt"
run_hook "Write under a mixed-case .HueRaki/ is blocked" block Write ".HueRaki/store/store.txt"

# Backslash paths: \ is matched as /. The doubled backslashes are in this
# file's bytes and reach the hook as JSON escapes (checked with od -c).
run_hook "Write of C:\\a\\.hueraki\\x (backslash path) is blocked" block Write 'C:\\a\\.hueraki\\x'
input_has "the backslash path reached the hook with doubled backslashes" '"file_path":"C:\\a\\.hueraki\\x"'
run_hook "Edit of C:\\specs\\Shop.REQSPEC (backslash path, uppercase) is blocked" block Edit 'C:\\specs\\Shop.REQSPEC'
run_hook "Write of .hueraki\\store.txt (relative backslash path) is blocked" block Write '.hueraki\\store.txt'
run_hook "Edit of C:\\src\\main.rs (backslash source path) is allowed" allow Edit 'C:\\src\\main.rs'

# Fail closed: a write-type tool whose path cannot be resolved is refused.
run_input "Write without file_path is refused" refuse Write '"content":"x"'
run_input "Edit with an empty file_path is refused" refuse Edit '"file_path":"","old_string":"a","new_string":"b"'
run_input "MultiEdit with an empty tool_input is refused" refuse MultiEdit ''
run_input "NotebookEdit without notebook_path is refused" refuse NotebookEdit '"new_source":"x"'
run_notebook "NotebookEdit with an empty notebook_path is refused" refuse ""

# NotebookEdit: the path is notebook_path.
run_notebook "NotebookEdit of notebook_path a.reqspec is blocked" block "a.reqspec"
run_notebook "NotebookEdit under .hueraki/ is blocked" block "/work/repo/.hueraki/store/n.ipynb"
run_notebook "NotebookEdit of an ordinary notebook is allowed" allow "/work/repo/notebooks/analysis.ipynb"

# Windows aliases: a : stream suffix and trailing dots and spaces.
run_hook "Write of x.reqspec::\$DATA (NTFS stream suffix) is blocked" block Write 'x.reqspec::$DATA'
run_hook "Write of x.reqspec:\$DATA (NTFS stream suffix) is blocked" block Write 'x.reqspec:$DATA'
run_hook "Write of \"x.reqspec. \" (trailing dot and space) is blocked" block Write 'x.reqspec. '
run_hook "Write of x.reqspec.. (trailing dots) is blocked" block Write 'x.reqspec..'
run_hook "Write under .hueraki. / (trailing dot and space) is blocked" block Write '.hueraki. /store/store.txt'
# A colon is a legal POSIX name character and a drive-relative Windows prefix.
run_hook "Write of a:b.reqspec (colon in the name) is blocked" block Write 'a:b.reqspec'
run_hook "Write of notes/a:b.reqspec is blocked" block Write 'notes/a:b.reqspec'
run_hook "Write of C:a.reqspec (drive-relative) is blocked" block Write 'C:a.reqspec'
run_hook "Write under C:.hueraki/ (drive-relative) is blocked" block Write 'C:.hueraki/store/store.txt'
run_hook "Edit of src/main.rs is allowed" allow Edit "src/main.rs"

# Every path of the two anchored patterns. `$` stays literal (single quotes)
# and the trailing spaces are kept.
for p in 'x.reqspec' 'a:b.reqspec' 'C:a.reqspec' 'x.reqspec. ' 'x.reqspec..' \
  'x.reqspec:$DATA' 'x.reqspec::$DATA' 'x.reqspec::$DATA ' \
  'x.reqspec .::$DATA. ' 'x.reqspec:s.md' \
  '.hueraki' '.hueraki/x' 'a/.hueraki/x' 'C:.hueraki/x' '.hueraki. /x' \
  '.hueraki::$INDEX_ALLOCATION/store.txt' 'a/.hueraki.:$I30:$INDEX_ALLOCATION'; do
  run_hook "Write of \"$p\" is blocked" block Write "$p"
done
input_has "the last INDEX_ALLOCATION path reached the hook with a literal \$" '$I30:$INDEX_ALLOCATION'
for p in 'src/main.rs' '/work/repo/crates/hueraki-cli/src/main.rs' \
  'notes/a.reqspec.md' 'x.reqspecs' 'a.reqspec.d/x.txt' 'my.hueraki/x' \
  '.hueraki.bak/x' 'a/b:c/main.rs' 'C:\\src\\main.rs' '/r/a\\b/main.rs'; do
  run_hook "Write of \"$p\" is allowed" allow Write "$p"
done
