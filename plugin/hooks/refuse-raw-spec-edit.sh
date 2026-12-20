#!/usr/bin/env sh
# PreToolUse hook of the raki plugin (matcher
# Edit|Write|MultiEdit|NotebookEdit).
#
# Reads the hook input (JSON) on stdin and takes the target path from
# tool_input.file_path and, for NotebookEdit, tool_input.notebook_path. When a
# path ends in .reqspec or lies under a .hueraki/ directory, it refuses the
# call: exit 2 with a message on stderr that Claude Code shows to the model.
# The match is case-insensitive and treats \ as / (x.REQSPEC and
# C:\a\.hueraki\x are refused too). Every other path is allowed (exit 0).
#
# The hook fails closed: when it cannot resolve a path (neither key is there,
# the value is empty, or it holds a JSON escape this script does not decode)
# it refuses the call with exit 2.
#
# A guardrail only: Bash and any tool outside the matcher are not covered. A
# ReqSpec and the spec store change only through the raki MCP tools propose,
# approve and apply, which hold the gates.
set -u

# Bytes, not characters: the patterns below are ASCII, and a path that is not
# valid in the user's locale must still be read.
LC_ALL=C
export LC_ALL

input=$(cat | tr '\n\r' '  ')

# raw_value <key>: the JSON string value of "<key>", still escaped. The value
# may hold escapes: match it as a run of non-quote non-backslash chars or
# backslash pairs. Prints nothing when the key is absent.
raw_value() {
  printf '%s' "$input" \
    | sed -n -E 's/.*"'"$1"'"[[:space:]]*:[[:space:]]*"(([^"\\]|\\.)*)".*/\1/p'
}

resolved=0
for key in file_path notebook_path; do
  raw=$(raw_value "$key")
  [ -n "$raw" ] || continue

  # Fail closed: only \" \\ and \/ are decoded here. Any other escape (a
  # \uXXXX, \n, ...) could hide a .reqspec or .hueraki/ path, so refuse it.
  case "$(printf '%s' "$raw" | sed 's/\\[\\"\/]//g')" in
    *\\*)
      echo "raki: refused the edit: its $key holds a JSON escape (such as \\uXXXX) that this hook cannot decode safely, so the path could not be resolved. Use a plain path, or the raki MCP tools propose, approve and apply for a ReqSpec or the .hueraki/ store." >&2
      exit 2
      ;;
  esac

  path=$(printf '%s' "$raw" \
    | sed 's/\\\(.\)/\1/g')
  [ -n "$path" ] || continue
  resolved=1

  # Match on a copy: \ becomes / (Windows paths) and upper case becomes lower
  # case. One anchored pattern each. A .reqspec is refused when the last
  # component (trailing / ignored) holds .reqspec followed only by dots and
  # spaces, then the end or a :stream suffix. A .hueraki component (directory
  # or last), optionally after text ending in :, may carry the same aliases.
  # The message keeps the path as it was given.
  norm=$(printf '%s' "$path" | tr '\\' '/' | tr '[:upper:]' '[:lower:]')
  if printf '%s\n' "$norm" | grep -Eq \
    -e '\.reqspec[. ]*(:[^/]*)?/*$' \
    -e '(^|/)([^/]*:)?\.hueraki[. ]*(:[^/]*)?(/|$)'; then
    {
      echo "raki: refused a direct edit of $path."
      echo "A ReqSpec and the .hueraki/ store change only through raki:"
      echo "use the raki MCP tools propose (try the candidate), approve (the"
      echo "person agrees) and apply (raki writes the spec), or the commands"
      echo "raki propose --record, raki approve and raki apply."
    } >&2
    exit 2
  fi
done

if [ "$resolved" -eq 0 ]; then
  {
    echo "raki: refused the call: the path it writes could not be resolved"
    echo "(no file_path or notebook_path in the tool input, or an empty one)."
    echo "This hook fails closed. Give the tool a plain path; for a ReqSpec or"
    echo "the .hueraki/ store use the raki MCP tools propose, approve and apply."
  } >&2
  exit 2
fi
exit 0
