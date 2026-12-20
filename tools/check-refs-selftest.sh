#!/usr/bin/env sh
# Self-test of tools/check-refs.sh (gate G-REFS): exit 0 on a bare repo whose
# only ref is the declared one, 1 on an extra or a missing ref, 2 when the
# remote does not exist or is not a repository, 64 on a usage error.
# Repos are built with plumbing only; nothing is ever pushed.
set -eu
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
export GIT_AUTHOR_NAME=selftest GIT_AUTHOR_EMAIL=selftest@example.invalid
export GIT_COMMITTER_NAME=selftest GIT_COMMITTER_EMAIL=selftest@example.invalid
export GIT_CONFIG_NOSYSTEM=1 HOME="$T"

h=heads; t=tags; r=refs
MAIN="$r/$h/main"
EXTRA_BRANCH="$r/$h/$(printf 'ex%s' tra)"
EXTRA_TAG="$r/$t/$(printf 'v%s' 0.1)"
MISSING="$r/$h/$(printf 'rel%s' ease)"

mkbare() { # <dir> <ref>...
  d=$1; shift
  git init -q --bare "$d"
  tree=$(git --git-dir="$d" mktree < /dev/null)
  c=$(echo x | git --git-dir="$d" commit-tree "$tree")
  for ref in "$@"; do git --git-dir="$d" update-ref "$ref" "$c"; done
}

expect() { # <want-exit> <name> <args>...
  want=$1; name=$2; shift 2
  set +e; sh tools/check-refs.sh "$@" > "$T/out" 2>&1; got=$?; set -e
  if [ "$got" != "$want" ]; then
    echo "check-refs-selftest: $name: want $want, got $got" >&2; cat "$T/out" >&2; exit 1
  fi
  echo "ok: $name ($want)"
}

printf '# declared\n\n%s\n' "$MAIN" > "$T/refs-main"
printf '%s\n%s\n' "$MAIN" "$MISSING" > "$T/refs-missing"

mkbare "$T/clean.git" "$MAIN"
git --git-dir="$T/clean.git" symbolic-ref HEAD "$MAIN"
mkbare "$T/branch.git" "$MAIN" "$EXTRA_BRANCH"
mkbare "$T/tag.git" "$MAIN"
git --git-dir="$T/tag.git" tag -a -m t "${EXTRA_TAG#$r/$t/}" "$MAIN"
mkdir "$T/notrepo"

expect 0 "only main" "$T/clean.git" "$T/refs-main"
expect 1 "extra branch" "$T/branch.git" "$T/refs-main"
grep -q "^extra: $EXTRA_BRANCH\$" "$T/out" || { echo "check-refs-selftest: extra not labelled" >&2; exit 1; }
expect 1 "extra annotated tag" "$T/tag.git" "$T/refs-main"
expect 1 "missing ref" "$T/clean.git" "$T/refs-missing"
grep -q "^missing: $MISSING\$" "$T/out" || { echo "check-refs-selftest: missing not labelled" >&2; exit 1; }
expect 2 "nonexistent remote" "$T/no-such.git" "$T/refs-main"
expect 2 "not a repository" "$T/notrepo" "$T/refs-main"
expect 64 "no arguments"
expect 64 "one argument" "$T/clean.git"
expect 64 "missing refs file" "$T/clean.git" "$T/no-such-file"
