#!/usr/bin/env sh
# Fail when a public doc names a removed `raki` command or a removed flag.
#
# Usage: sh tools/check-removed-names.sh [FILE...]
# Without FILE it scans every *.md under docs/, except docs/reports,
# docs/adr and docs/history (records of their time, not teaching pages).
#
# Banned:
# - `raki <name>` for the removed commands solve, owner-inbox, code, snap,
#   task, why, axes, resolve, vocab, watch, dashboard;
# - the removed flags --closure (now --coverage) and --expect-version.
# `--fragment` (raki propose) and `--require-attested` (raki check) are live
# flags, so they are banned only in their removed forms: on a line that also
# runs a removed command (for example `raki code ... --fragment`).
#
# Prints each hit as file:line: text and exits 1 on any; exits 0 otherwise.
set -eu

if [ "$#" -eq 0 ]; then
  set -- $(find docs -name '*.md' \
    -not -path 'docs/reports/*' -not -path 'docs/adr/*' -not -path 'docs/history/*' | sort)
fi

awk '
BEGIN {
  cmd = "raki (solve|owner-inbox|code|snap|task|why|axes|resolve|vocab|watch|dashboard)([^A-Za-z0-9_-]|$)"
  flag = "--(closure|expect-version)([^A-Za-z0-9_-]|$)"
  bad = 0
}
{
  why = ""
  if ($0 ~ cmd) why = "removed command"
  else if ($0 ~ flag) why = "removed flag"
  if (why != "") {
    printf "%s:%d: %s: %s\n", FILENAME, FNR, why, $0
    bad = 1
  }
}
END { exit bad }
' "$@" || {
  echo "check-removed-names: a doc names a removed command or flag (lines above)" >&2
  exit 1
}
