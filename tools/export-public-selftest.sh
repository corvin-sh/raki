#!/usr/bin/env sh
# Self-test of tools/export-public.sh, run by `make verify`.
# 0. While docs/reqspec-projection.md:192 of HEAD still holds a tilde home
#    path, the export of HEAD must fail the guard and report that line (the
#    guard bites before the scrub lands).
# 1. Clean export, with a temporary private-names file and the real
#    tools/export-denylist.txt, of a commit that is HEAD with the tilde home
#    paths of that doc rewritten: the tool must exit 0 and print no G-VOCAB
#    line (every vocabulary hit of HEAD is dropped by a reviewed allow-list
#    entry) (build, guard, `make verify` of the export). LICENSE must be
#    there; the agent, operator, reports and scripts directories, the names
#    file and the two maintainer-only lists (export-denylist.txt,
#    export-allowlist.txt) must not. The export's .gitignore must be
#    byte-equal to tools/public.gitignore, and after `git init -q` and
#    `make build` in the export, `git status --porcelain` lists nothing
#    under target/.
# 2. The guard must bite: a commit with a planted absolute home path, a
#    planted tilde home path, a planted name of the names file and a planted
#    word of tools/export-denylist.txt, one planted word of each private
#    tool vocabulary class of that denylist (#433), the private directory and the
#    user.email value must each make the tool exit exactly 1 and print
#    `<gate-id>: <file>:2` for the planted file. A planted line on the ADR 0031 path that
#    matches an entry of tools/export-allowlist.txt must not be a hit. A
#    commit whose export tree holds export-denylist.txt or
#    export-allowlist.txt or export-private.txt must be refused with exit 1
#    (G-LISTS). G-CLASSIFY: a commit with a new tracked file in no class,
#    and a path in two classes, each exit 1 and name the path. G-TREEPATHS:
#    a planted private-directory file shipped by a copy of the include list
#    exits 1 naming the path, without make verify.
#    Secret gates: a planted GitHub token and private-key header
#    (G-SECRETS-TREE), a planted AWS key id and password assignment
#    (G-SECRETS-HIST) and an Anthropic key in the commit message
#    (G-SECRETS-MSG: <commit-message>:2) each exit 1, and no planted value
#    appears in the output.
#    G-HIDDEN-UNICODE (#437): a planted U+202E and U+FEFF (built at run
#    time) in a tree bite; a failing grep on its patterns exits 2.
#    G-TRAILER (#435): a planted session URL and session trailer in a tree
#    file and a session URL in the commit message each exit 1; `--commit`
#    exits 1 for a session URL or an agent sign-off in the message and 0
#    for an Assisted-by-only message; a failing grep exits 2.
#    Licence gates (#438): a nested second licence file (G-LIC-FILES) and a
#    Cargo.toml id differing from LICENSE (G-LIC-MATCH) exit 1; `--commit`
#    on a commit with a parent exits 1 (G-LIC-HISTORY) and on a fresh root
#    commit passes; a failing find, awk or git rev-list exits 2.
#    G-LIC-TEXT / G-LIC-SPDX (#439): one changed word in LICENSE exits 1
#    (G-LIC-TEXT) while a filled-in Notice copyright line passes it; a
#    planted Apache-flavoured FSL id (joined at run time) exits 1
#    (G-LIC-SPDX); failing sha256 tools, awk or grep exit 2.
#    G-WORKFLOW-LINT (#440): a fixture tools/*.sh with a fail-open idiom
#    (joined at run time) exits 1 naming `G-WORKFLOW-LINT: <file>:<line>`
#    and make verify does not run; a failing awk on the scan exits 2.
#    G-WORKFLOW-POLICY (#441): a planted workflow in the temporary clone
#    (trigger, runner and tag ref joined at run time) exits 1 naming each
#    line as `G-WORKFLOW-POLICY: <file>:<line>`, compliant lines pass and
#    make verify does not run; a failing awk on the scan exits 2.
#    G-COMMUNITY (#442): a deleted SECURITY.md (exported by a tools copy
#    whose include list drops it), a placeholder word (joined at run time)
#    in CONTRIBUTING.md and a URL shared by CODE_OF_CONDUCT.md and
#    SECURITY.md each exit 1 naming the gate; a failing awk exits 2.
#    G-STRUCTURAL: a planted github.com URL of the project's org naming a
#    repo of the names file, and a planted file-scheme link, each exit 1.
#    G-GUARD-SELFTEST: every gate id declared in tools/export-public.sh must
#    have at least one of these exit-1 cases. The commits are made in a
#    temporary shared clone, never in this repository. Planted values are
#    joined at run time, so this file holds none of them.
#    G-EXCEPTIONS: with EXPORT_ALLOWLIST pointing at a temporary file, an
#    expired, a self-approved, a malformed (missing field, gate all,
#    whole-repo path), a too-distant and a decision-less entry each exit 1
#    with a `G-EXCEPTIONS: <file>:<line>` line; an entry for G-IDENT does
#    not drop a G-VOCAB hit; an allow-list that is a directory exits 2.
#    G-IDENT-EMAIL: a planted personal-looking address (joined at run
#    time) exits 1 with `G-IDENT-EMAIL: tools/planted-leak.txt:2`; an RFC
#    2606, a noreply and a role address do not trip it; a missing or empty
#    role configuration exits 2 and creates no target. G-IDENT-COMMIT
#    (`--commit <sha>`, commits built in the clone with GIT_AUTHOR_EMAIL and
#    GIT_COMMITTER_EMAIL set at run time): a non-role author or committer
#    exits 1, the role identity exits 0, an unknown sha or a missing role
#    configuration exits 2, a missing or extra argument exits 64. Contract:
#    0 clean, 1 finding, 2 could not run, 64 usage.
# 3. Could-not-run and usage: a non-empty target and an unknown commit exit
#    2 and write nothing, a missing argument exits 64, a PATH without grep
#    exits 2, a grep error on a guard scan exits 2 naming the gate, a grep
#    error in a secret gate exits 2 naming that gate, a PATH without gitleaks
#    prints that gitleaks did not run (the built-in gate still exits 1), an
#    unreadable names file exits 2 (skipped as root); no names file given
#    and none at the default path, a names path that does not exist and a
#    names file of only blank and comment lines each exit 2 and create no
#    target; a missing public-repo list or domains list of G-STRUCTURAL
#    exits 2, names the gate and creates no target; a missing private list
#    or a failing git ls-tree exits 2 (G-CLASSIFY), a failing find exits 2
#    (G-TREEPATHS). Every run uses a temporary HOME, so a real default names file
#    never leaks in.
# 4. This repository is unchanged: same HEAD, same status.
# Inside an export or a clone of one (EXPORT_PUBLIC_NESTED set by the tool, no
# .git, or no tools/export-denylist.txt) it prints one line and exits 0.
# Run from the repository root.
set -eu

me=export-public-selftest
if [ -n "${EXPORT_PUBLIC_NESTED:-}" ] || [ ! -e .git ] || [ ! -e tools/export-denylist.txt ]; then
  echo "$me: skipped (inside an export or a clone of one, not the source repository)"
  exit 0
fi

fail() { echo "$me: $1" >&2; exit 1; }
# nomatch <grep args...>: true when grep finds no match (exit 1), false on a
# match; a grep that cannot run (exit 2 or more) fails the self-test instead
# of passing as "no match".
nomatch() {
  if grep "$@"; then return 1; else gst=$?; fi
  [ "$gst" -eq 1 ] || fail "grep could not run (exit $gst): grep $*"
}
ROOT=$(pwd)
TOOL=$ROOT/tools/export-public.sh
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
trap 'exit 1' HUP INT TERM

# Temporary HOME for every run, so that no real default names file is read.
# Keep the cargo and rustup homes so the nested make verify still builds.
CARGO_HOME=${CARGO_HOME:-$HOME/.cargo}
RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}
HOME=$T/home
mkdir "$HOME"
unset PUBLISH_GUARD_NAMES EXPORT_PRIVATE_NAMES
export CARGO_HOME RUSTUP_HOME HOME

head_before=$(git rev-parse HEAD)
status_before=$(git status --porcelain)

# Invented name, joined at run time so that this file does not hold it.
part=zq
name="${part}vex${part}plant"
names_base=private-names-selftest.txt
printf '# invented for the self-test\n\n%s\n' "$name" > "$T/$names_base"

git clone -q --shared --no-checkout "$ROOT" "$T/clone"
planted=tools/planted-leak.txt
commit_with() { # <path> <file holding the content> [<message>] -> id of a commit: HEAD plus that file
  (
    cd "$T/clone"
    GIT_INDEX_FILE=$T/index; export GIT_INDEX_FILE
    rm -f "$GIT_INDEX_FILE"
    git read-tree "$head_before"
    blob=$(git hash-object -w "$2")
    git update-index --add --cacheinfo "100644,$blob,$1"
    tree=$(git write-tree)
    GIT_AUTHOR_NAME=selftest GIT_AUTHOR_EMAIL=selftest@example.invalid \
    GIT_COMMITTER_NAME=selftest GIT_COMMITTER_EMAIL=selftest@example.invalid \
      git commit-tree "$tree" -p "$head_before" -m "${3:-planted file}"
  )
}
plant() { # <line> -> id of a commit: HEAD plus the planted file
  printf 'fine\n%s\n' "$1" > "$T/planted-content"
  commit_with "$planted" "$T/planted-content"
}
tilde=$(printf '%s/' '~')

# --- 0. HEAD bites on the unscrubbed doc ----------------------------------
doc=docs/reqspec-projection.md
if git show "$head_before:$doc" 2>/dev/null | sed -n 192p | grep -qF "$tilde"; then
  if sh "$TOOL" HEAD "$T/export-head" "$T/$names_base" > "$T/head.out" 2>&1; then
    cat "$T/head.out" >&2
    fail "export of HEAD: want a guard failure on $doc:192, got exit 0"
  fi
  grep -qF "$doc:192" "$T/head.out" || { cat "$T/head.out" >&2; fail "export of HEAD: $doc:192 not reported"; }
  echo "ok: export of HEAD fails the guard on $doc:192"
else
  echo "ok: $doc:192 of HEAD holds no tilde home path (scrubbed), HEAD bite check skipped"
fi

# --- 1. a clean commit must export, pass the guard and verify -------------
# HEAD with the tilde home paths of the doc rewritten, guarded with the real
# denylist: no G-VOCAB line may be printed (#433).
git show "$head_before:$doc" | sed "s|$tilde|/opt/|g" > "$T/doc-clean"
clean=$(commit_with "$doc" "$T/doc-clean")
if ! (cd "$T/clone" && sh "$TOOL" "$clean" "$T/export" "$T/$names_base") > "$T/clean.out" 2>&1; then
  cat "$T/clean.out" >&2
  fail "clean export: want exit 0"
fi
nomatch -q '^G-VOCAB:' "$T/clean.out" || { grep '^G-VOCAB:' "$T/clean.out" >&2; fail "clean export: G-VOCAB line(s) on HEAD"; }
echo "ok: export of HEAD with the real denylist prints no G-VOCAB line"
grep -q 'guard passed' "$T/clean.out" || fail "clean export: no 'guard passed' line"
test -f "$T/export/LICENSE" || fail "LICENSE is not a file in the export"
for p in ".$(printf fleet)" .claude docs/reports scripts "$names_base"; do
  test ! -e "$T/export/$p" || fail "$p exists in the export"
done
[ -z "$(find "$T/export" -name "$names_base")" ] || fail "names file found in the export"
[ -z "$(find "$T/export" -name export-denylist.txt -o -name export-allowlist.txt)" ] ||
  fail "a maintainer-only leak-guard list is in the export"
cmp -s "$ROOT/tools/public.gitignore" "$T/export/.gitignore" ||
  fail "export .gitignore differs from tools/public.gitignore"
(cd "$T/export" && git init -q &&
  env -u RUSTC_WRAPPER -u CARGO_BUILD_RUSTC_WRAPPER -u CARGO_BUILD_JOBS EXPORT_PUBLIC_NESTED=1 make build) > "$T/build.out" 2>&1 ||
  { cat "$T/build.out" >&2; fail "make build failed in the export"; }
(cd "$T/export" && git status --porcelain) > "$T/export-status" || fail "git status failed in the export"
if grep -c 'target/' "$T/export-status" > "$T/export-n"; then :; else
  gst=$?
  [ "$gst" -eq 1 ] || fail "grep could not count target/ paths (exit $gst)"
fi
n=$(cat "$T/export-n")
[ "$n" = 0 ] || fail "git status of the export lists $n path(s) under target/"
echo "ok: export .gitignore equals tools/public.gitignore, target/ is ignored after make build"
echo "ok: clean commit exports, guard and make verify pass, tree shape holds"

# --- 2. the guard must bite -----------------------------------------------
: > "$T/bitten"
run_tool() { # <out file> <args...>: run the tool in the clone, status in $st
  o=$1
  shift
  if (cd "$T/clone" && sh "$TOOL" "$@") > "$o" 2>&1; then st=0; else st=$?; fi
}
expect_bite() { # <gate-id> <case> <planted line> <target>
  c=$(plant "$3")
  run_tool "$T/bite.out" "$c" "$4" "$T/$names_base"
  [ "$st" -eq 1 ] || { cat "$T/bite.out" >&2; fail "$2: want exit 1 from the guard, got $st"; }
  grep -qxF "$1: $planted:2" "$T/bite.out" || { cat "$T/bite.out" >&2; fail "$2: '$1: $planted:2' not reported"; }
  nomatch -q 'running make verify' "$T/bite.out" || fail "$2: make verify ran after a guard hit"
  echo "$1" >> "$T/bitten"
  echo "ok: guard bites on $2 ($1: $planted:2, exit 1)"
}
expect_bite G-PATHS "a planted home path" "$(printf 'see /%s/%s/notes.txt' home someone)" "$T/bite-home"
expect_bite G-PATHS "a planted tilde home path" "$(printf 'see %s%s/notes.txt' "$tilde" someone)" "$T/bite-tilde"
expect_bite G-IDENT "a planted private name" "$(printf 'repo %s here' "$name" | tr 'a-z' 'A-Z')" "$T/bite-name"
word=$(printf '%s%s' standing copy2)
expect_bite G-VOCAB "a planted denylist word" "$(printf 'see %s here' "$word" | tr 'a-z' 'A-Z')" "$T/bite-deny"
# Private tool vocabulary (#433): one planted word per class, joined at run
# time from parts so that this file holds none of them.
vi=0
for w in "fl:eet" "off:icer" "capt:ain" "auto:pilot" "auto:helm"; do
  vi=$((vi + 1))
  vw="${w%%:*}${w#*:}"
  expect_bite G-VOCAB "a planted tool-vocabulary word ($w)" "$(printf 'the %s ran' "$vw")" "$T/bite-vocab-$vi"
done
expect_bite G-PRIVDIR "a planted private directory" "$(printf 'see .%s/notes' fleet)" "$T/bite-privdir"
addr=$(printf '%s%s@%s' "$part" mailplant example.invalid)
old_email=$(git -C "$T/clone" config --local user.email || :)
git -C "$T/clone" config --local user.email "$addr"
expect_bite G-EMAIL "a planted user.email address" "$(printf 'mail %s here' "$addr")" "$T/bite-email"
if [ -n "$old_email" ]; then
  git -C "$T/clone" config --local user.email "$old_email"
else
  git -C "$T/clone" config --local --unset user.email
fi

# G-STRUCTURAL: the org and the URL scheme are joined at run time; the repo
# name is the invented name of the names file.
org=$(printf '%s-%s' corvin sh)
expect_bite G-STRUCTURAL "a planted private-repo URL" "$(printf 'see https://%s.com/%s/%s here' github "$org" "$name")" "$T/bite-struct-repo"
expect_bite G-STRUCTURAL "a planted file-scheme link" "$(printf 'see [notes](%s:///opt/notes.txt)' file)" "$T/bite-struct-file"
expect_bite G-STRUCTURAL "a planted private host URL" "$(printf 'see http://build.%s/x here' internal)" "$T/bite-struct-host"
expect_bite G-STRUCTURAL "a planted RFC1918 host URL" "$(printf 'see http://%s.168.1.5/x here' 192)" "$T/bite-struct-ip"
expect_bite G-STRUCTURAL "a planted unregistered mail domain" "$(printf 'mail ops@%s.%s here' acme biz)" "$T/bite-struct-mail"

# G-IDENT-EMAIL: a personal-looking address (local part and a public mail
# domain joined at run time) bites; an RFC 2606 address, a noreply address
# and a role address of tools/export-identities.txt do not.
pers=$(printf '%s.%s@%s%s.%s' jane plantdoe g mail com)
expect_bite G-IDENT-EMAIL "a planted personal-looking address" "$(printf 'mail %s here' "$pers")" "$T/bite-ident-mail"
role_addr=$(sed -e '/^[[:space:]]*#/d' -e '/^[[:space:]]*$/d' "$ROOT/tools/export-identities.txt" | head -n 1)
[ -n "$role_addr" ] || fail "tools/export-identities.txt holds no role address"
ok_lines=$(printf 'a %s b %s c %s d %s' "$(printf '%s@%s' zq example.org)" \
  "$(printf '%s@%s.%s' 123+zq users.noreply github.com)" "$(printf '%s@%s' noreply example.biz)" "$role_addr")
c=$(plant "$ok_lines")
run_tool "$T/identok.out" "$c" "$T/ident-ok" "$T/$names_base"
nomatch -qF "G-IDENT-EMAIL: $planted:2" "$T/identok.out" ||
  { cat "$T/identok.out" >&2; fail "RFC 2606, noreply or role address reported by G-IDENT-EMAIL"; }
echo "ok: RFC 2606, noreply and role addresses do not trip G-IDENT-EMAIL"
if (cd "$T/clone" && EXPORT_IDENTITIES=$T/no-such-identities.txt sh "$TOOL" "$head_before" "$T/noroles" "$T/$names_base") > "$T/noroles.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/noroles.out" >&2; fail "missing role configuration: want exit 2, got $got"; }
grep -qF 'G-IDENT-EMAIL:' "$T/noroles.out" || { cat "$T/noroles.out" >&2; fail "missing role configuration: gate not named"; }
test ! -e "$T/noroles" || fail "missing role configuration: target was created"
if (cd "$T/clone" && EXPORT_ROLE_IDENTITY= sh "$TOOL" "$head_before" "$T/emptyroles" "$T/$names_base") > "$T/noroles.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/noroles.out" >&2; fail "empty role configuration: want exit 2, got $got"; }
test ! -e "$T/emptyroles" || fail "empty role configuration: target was created"
echo "ok: a missing or empty role configuration exits 2 and creates no target"

# G-IDENT-COMMIT: `--commit <sha>` in the clone; identities set at run time.
id_commit() { # <author email> <committer email> -> id of a commit on HEAD's tree
  (cd "$T/clone" &&
    GIT_AUTHOR_NAME=selftest GIT_AUTHOR_EMAIL=$1 GIT_COMMITTER_NAME=selftest GIT_COMMITTER_EMAIL=$2 \
      git commit-tree "$head_before^{tree}" -m "identity case")
}
commit_status() { # <want> <case> <args...>
  want=$1
  what=$2
  shift 2
  if (cd "$T/clone" && sh "$TOOL" "$@") > "$T/cid.out" 2>&1; then got=0; else got=$?; fi
  [ "$got" -eq "$want" ] || { cat "$T/cid.out" >&2; fail "commit check, $what: want exit $want, got $got"; }
}
c=$(id_commit "$pers" "$role_addr")
commit_status 1 "non-role author" --commit "$c"
grep -qF 'G-IDENT-COMMIT: author' "$T/cid.out" || { cat "$T/cid.out" >&2; fail "commit check: author not named"; }
nomatch -qF 'G-IDENT-COMMIT: committer' "$T/cid.out" || fail "commit check: role committer reported"
c=$(id_commit "$role_addr" "$pers")
commit_status 1 "non-role committer" --commit "$c"
grep -qF 'G-IDENT-COMMIT: committer' "$T/cid.out" || { cat "$T/cid.out" >&2; fail "commit check: committer not named"; }
c=$(id_commit "$role_addr" "$role_addr")
commit_status 0 "role author and committer" --commit "$c"
commit_status 2 "unknown sha" --commit no-such-commit-xyz
commit_status 64 "missing argument" --commit
commit_status 64 "extra argument" --commit "$c" extra
if (cd "$T/clone" && EXPORT_IDENTITIES=$T/no-such-identities.txt sh "$TOOL" --commit "$c") > "$T/cid.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/cid.out" >&2; fail "commit check, missing role configuration: want exit 2, got $got"; }
echo "ok: --commit exits 1 for a non-role author or committer, 0 for the role, 2 for an unknown sha or no roles, 64 on usage"
# G-LIC-HISTORY (#438): the role commits above are fresh root commits and
# pass; a role commit with a parent exits 1 with a G-LIC-HISTORY line.
c=$(cd "$T/clone" &&
  GIT_AUTHOR_NAME=selftest GIT_AUTHOR_EMAIL=$role_addr GIT_COMMITTER_NAME=selftest GIT_COMMITTER_EMAIL=$role_addr \
    git commit-tree "$head_before^{tree}" -p "$head_before" -m "child case")
commit_status 1 "role commit with a parent" --commit "$c"
grep -q '^G-LIC-HISTORY: .* has 1 parent(s)' "$T/cid.out" || { cat "$T/cid.out" >&2; fail "commit check: parent not reported as G-LIC-HISTORY"; }
nomatch -q '^G-IDENT-COMMIT' "$T/cid.out" || fail "commit check: role identity reported for the child case"
echo "ok: --commit exits 1 (G-LIC-HISTORY) for a commit with a parent, 0 for a fresh root commit"

# Secret gates: fake tokens joined at run time from split parts, so this
# file holds no literal that matches a pattern. A hit never prints the value.
fake=aB3dE5gH7jK9mN1pQ3sT5vW7yZ9bC1dE3fG5hJ7
gh_tok=$(printf '%s%s%s' gh p_ "$fake")
aws_tok=$(printf '%s%s%s' AK IA QW3RT7YU1OP5ASD9)
ant_tok=$(printf '%s%s%s' sk- ant- "$fake")
pem_hdr=$(printf '%s%s%s' '-----BEGIN RSA ' 'PRIVATE ' 'KEY-----')
pw_line=$(printf '%s%s' pass 'word = "zqplanted9x"')
no_value() { # <case> <value>
  nomatch -qF -- "$2" "$T/bite.out" || { cat "$T/bite.out" >&2; fail "$1: the matched secret value was printed"; }
}
expect_bite G-SECRETS-TREE "a planted GitHub token" "$(printf 'token %s here' "$gh_tok")" "$T/bite-sec-gh"
no_value "a planted GitHub token" "$gh_tok"
expect_bite G-SECRETS-HIST "a planted AWS key id" "$(printf 'key %s here' "$aws_tok")" "$T/bite-sec-aws"
no_value "a planted AWS key id" "$aws_tok"
expect_bite G-SECRETS-TREE "a planted private-key header" "$pem_hdr" "$T/bite-sec-pem"
expect_bite G-SECRETS-HIST "a planted password assignment" "$pw_line" "$T/bite-sec-pw"
printf 'fine\n' > "$T/msg-content"
c=$(commit_with "$planted" "$T/msg-content" "$(printf 'fine\n%s' "$ant_tok")")
run_tool "$T/bite.out" "$c" "$T/bite-sec-msg" "$T/$names_base"
[ "$st" -eq 1 ] || { cat "$T/bite.out" >&2; fail "a planted token in the commit message: want exit 1, got $st"; }
grep -qxF 'G-SECRETS-MSG: <commit-message>:2' "$T/bite.out" ||
  { cat "$T/bite.out" >&2; fail "a planted token in the commit message: 'G-SECRETS-MSG: <commit-message>:2' not reported"; }
nomatch -q 'running make verify' "$T/bite.out" || fail "commit message token: make verify ran after a guard hit"
no_value "a planted token in the commit message" "$ant_tok"
echo G-SECRETS-MSG >> "$T/bitten"
echo "ok: guard bites on a planted token in the commit message (G-SECRETS-MSG: <commit-message>:2, exit 1)"

# G-TRAILER (#435): session links in the tree and in the commit message,
# and agent sign-offs in the --commit check. Values joined at run time.
sess_url=$(printf 'https://%s.%s/%s/%s/%s' claude ai code session zqplant01)
sess_trl=$(printf '%s-%s: %s' Claude Session zqplant02)
agent_so=$(printf '%s-%s-%s: %s <%s@%s>' Co Authored By Claude noreply anthropic.com)
assist=$(printf '%s-%s: %s' Assisted by Claude)
expect_bite G-TRAILER "a planted session URL in the tree" "$(printf 'see %s here' "$sess_url")" "$T/bite-trl-tree"
expect_bite G-TRAILER "a planted session trailer in the tree" "$sess_trl" "$T/bite-trl-tree2"
c=$(commit_with "$planted" "$T/msg-content" "$(printf 'fine\n%s' "$sess_url")")
run_tool "$T/bite.out" "$c" "$T/bite-trl-msg" "$T/$names_base"
[ "$st" -eq 1 ] || { cat "$T/bite.out" >&2; fail "a planted session URL in the commit message: want exit 1, got $st"; }
grep -qxF 'G-TRAILER: <commit-message>:2' "$T/bite.out" ||
  { cat "$T/bite.out" >&2; fail "a planted session URL in the commit message: 'G-TRAILER: <commit-message>:2' not reported"; }
nomatch -q 'running make verify' "$T/bite.out" || fail "session URL in the message: make verify ran after a guard hit"
echo "ok: guard bites on a planted session URL in the commit message (G-TRAILER: <commit-message>:2, exit 1)"
msg_commit() { # <message> -> id of a role-identity commit on HEAD's tree
  (cd "$T/clone" &&
    GIT_AUTHOR_NAME=selftest GIT_AUTHOR_EMAIL=$role_addr GIT_COMMITTER_NAME=selftest GIT_COMMITTER_EMAIL=$role_addr \
      git commit-tree "$head_before^{tree}" -m "$1")
}
c=$(msg_commit "$(printf 'change\n\n%s' "$sess_url")")
commit_status 1 "session URL in the message" --commit "$c"
grep -q '^G-TRAILER:' "$T/cid.out" || { cat "$T/cid.out" >&2; fail "commit check: session URL not reported as G-TRAILER"; }
c=$(msg_commit "$(printf 'change\n\n%s' "$agent_so")")
commit_status 1 "agent sign-off in the message" --commit "$c"
grep -q '^G-TRAILER:' "$T/cid.out" || { cat "$T/cid.out" >&2; fail "commit check: agent sign-off not reported as G-TRAILER"; }
c=$(msg_commit "$(printf 'change\n\n%s' "$assist")")
commit_status 0 "Assisted-by only" --commit "$c"
echo G-TRAILER >> "$T/bitten"
echo "ok: --commit exits 1 for a session URL or agent sign-off, 0 for an Assisted-by-only message"

# Tool dirs of the tilde scan are not hits.
c=$(plant "$(printf 'see %s.cargo/bin and %s.claude/x' "$tilde" "$tilde")")
run_tool "$T/tooldirs.out" "$c" "$T/tool-dirs" "$T/$names_base"
nomatch -qF "$planted:2" "$T/tooldirs.out" || { cat "$T/tooldirs.out" >&2; fail "tool dir tilde path reported as a hit"; }
echo "ok: tilde paths of the tool dirs are not hits"

# Allow-list: a planted line on the ADR 0031 path matching an entry passes.
adr=docs/adr/0031-public-surface-and-contract-v1.md
grep -qF "G-VOCAB|$adr|$word|" "$ROOT/tools/export-allowlist.txt" || fail "allow-list has no G-VOCAB entry for $adr"
{ git show "$head_before:$adr"; printf 'planted: callers include %s.\n' "$word"; } > "$T/adr-planted"
adr_lines=$(wc -l < "$T/adr-planted" | tr -d ' ')
c=$(commit_with "$adr" "$T/adr-planted")
run_tool "$T/allow.out" "$c" "$T/allow" "$T/$names_base"
grep -q 'dropped by the allow-list' "$T/allow.out" || { cat "$T/allow.out" >&2; fail "allow-list dropped nothing"; }
nomatch -qF "$adr:$adr_lines" "$T/allow.out" || { cat "$T/allow.out" >&2; fail "allow-listed $adr:$adr_lines reported as a hit"; }
echo "ok: an allow-listed line on $adr is not a hit"

# G-EXCEPTIONS: a bad allow-list entry fails the export with exit 1 and a
# line naming the gate and the entry's line number. Dates and role names
# are joined at run time.
sday() { date -d "$1 days" +%Y-%m-%d 2>/dev/null || date -v "$1d" +%Y-%m-%d 2>/dev/null; }
past=$(sday -3) && soon=$(sday +30) && far=$(sday +120) || fail "G-EXCEPTIONS: no date tool for the self-test"
role_a=$(printf '%s%s' main tainer)
role_b=$(printf '%s%s' release -reviewer)
exc_line() { # <gate> <owner> <approver> <expiry> <decision>
  printf '%s|%s|%s|%s|%s|%s|%s\n' "$1" "$adr" "$word" "$2" "$3" "$4" "$5"
}
expect_exception() { # <case> <reason grep> <entry line>
  printf '# planted\n\n%s\n' "$3" > "$T/allow-planted.txt"
  rm -rf "$T/exc"
  if (cd "$T/clone" && EXPORT_ALLOWLIST=$T/allow-planted.txt sh "$TOOL" "$head_before" "$T/exc" "$T/$names_base") > "$T/exc.out" 2>&1; then st=0; else st=$?; fi
  [ "$st" -eq 1 ] || { cat "$T/exc.out" >&2; fail "$1: want exit 1, got $st"; }
  grep -qF "G-EXCEPTIONS: $T/allow-planted.txt:3: $2" "$T/exc.out" ||
    { cat "$T/exc.out" >&2; fail "$1: no 'G-EXCEPTIONS: ...:3: $2' line"; }
  test ! -e "$T/exc" || fail "$1: target was created"
  echo "ok: G-EXCEPTIONS refuses $1 (exit 1)"
}
expect_exception "an expired entry" expired "$(exc_line G-VOCAB "$role_a" "$role_b" "$past" ADR-0031)"
expect_exception "a self-approved entry" self-approved "$(exc_line G-VOCAB "$role_a" "$role_a" "$soon" ADR-0031)"
expect_exception "a malformed entry (missing field)" malformed "$(printf '%s|%s|%s' G-VOCAB "$adr" "$word")"
expect_exception "an entry for gate all" malformed "$(exc_line "$(printf al)l" "$role_a" "$role_b" "$soon" ADR-0031)"
expect_exception "a whole-repo path" malformed "$(printf '%s|.|%s|%s|%s|%s|%s' G-VOCAB "$word" "$role_a" "$role_b" "$soon" ADR-0031)"
expect_exception "an entry more than 90 days ahead" "expiry $far is more than 90 days" "$(exc_line G-VOCAB "$role_a" "$role_b" "$far" ADR-0031)"
expect_exception "an entry without a decision id" "no decision id" "$(exc_line G-VOCAB "$role_a" "$role_b" "$soon" "")"
echo G-EXCEPTIONS >> "$T/bitten"

# An exception for one gate never silences another: the planted ADR line
# allow-listed for G-IDENT only is still a G-VOCAB hit.
exc_line G-IDENT "$role_a" "$role_b" "$soon" ADR-0031 > "$T/allow-other.txt"
c=$(commit_with "$adr" "$T/adr-planted")
rm -rf "$T/allow-other"
if (cd "$T/clone" && EXPORT_ALLOWLIST=$T/allow-other.txt sh "$TOOL" "$c" "$T/allow-other" "$T/$names_base") > "$T/other.out" 2>&1; then st=0; else st=$?; fi
[ "$st" -eq 1 ] || { cat "$T/other.out" >&2; fail "exception for another gate: want exit 1, got $st"; }
grep -qxF "G-VOCAB: $adr:$adr_lines" "$T/other.out" || { cat "$T/other.out" >&2; fail "exception for G-IDENT silenced the G-VOCAB hit"; }
echo "ok: an exception for one gate does not silence another"

# Maintainer-only lists in the export tree are refused.
for lst in export-denylist.txt export-allowlist.txt export-private.txt; do
  printf 'fine\n' > "$T/list-content"
  c=$(commit_with "examples/$lst" "$T/list-content")
  run_tool "$T/ship.out" "$c" "$T/ship-$lst" "$T/$names_base"
  [ "$st" -eq 1 ] || { cat "$T/ship.out" >&2; fail "export tree with $lst: want exit 1, got $st"; }
  grep -q "G-LISTS: refused: maintainer-only list in the export: examples/$lst" "$T/ship.out" ||
    { cat "$T/ship.out" >&2; fail "export tree with $lst: no G-LISTS refusal line"; }
  nomatch -q 'running make verify' "$T/ship.out" || fail "$lst: make verify ran after the refusal"
  echo G-LISTS >> "$T/bitten"
done
echo "ok: an export tree holding a leak-guard list is refused (G-LISTS, exit 1)"

# commit_paths <path> <content file> [<path> <content file>...] -> id of a
# commit: HEAD plus those files.
commit_paths() {
  (
    cd "$T/clone"
    GIT_INDEX_FILE=$T/index; export GIT_INDEX_FILE
    rm -f "$GIT_INDEX_FILE"
    git read-tree "$head_before"
    while [ $# -ge 2 ]; do
      blob=$(git hash-object -w "$2")
      git update-index --add --cacheinfo "100644,$blob,$1"
      shift 2
    done
    tree=$(git write-tree)
    GIT_AUTHOR_NAME=selftest GIT_AUTHOR_EMAIL=selftest@example.invalid \
    GIT_COMMITTER_NAME=selftest GIT_COMMITTER_EMAIL=selftest@example.invalid \
      git commit-tree "$tree" -p "$head_before" -m "planted paths"
  )
}

# G-CLASSIFY: a new tracked file in no class is refused, and so is a path
# in two classes; nothing is written to the target.
printf 'fine\n' > "$T/cls-content"
uncls=$(printf '%s/%s' zqunclassified planted.txt)
c=$(commit_paths "$uncls" "$T/cls-content")
run_tool "$T/cls.out" "$c" "$T/cls-none" "$T/$names_base"
[ "$st" -eq 1 ] || { cat "$T/cls.out" >&2; fail "unclassified tracked path: want exit 1, got $st"; }
grep -qxF "G-CLASSIFY: unclassified: $uncls" "$T/cls.out" || { cat "$T/cls.out" >&2; fail "unclassified tracked path: not reported"; }
test ! -e "$T/cls-none" || fail "unclassified tracked path: target was created"
echo "ok: G-CLASSIFY refuses an unclassified tracked path (exit 1)"
# A PRIVATE entry under a PUBLIC directory: a path in two classes.
twice=$(printf '%s/%s' examples zqtwice.txt)
{ cat "$ROOT/tools/export-private.txt"; printf '%s\n' "$twice"; } > "$T/private-twice.txt"
c=$(commit_paths "$twice" "$T/cls-content")
rm -rf "$T/cls-twice"
if (cd "$T/clone" && EXPORT_PRIVATE_LIST=$T/private-twice.txt sh "$TOOL" "$c" "$T/cls-twice" "$T/$names_base") > "$T/cls.out" 2>&1; then st=0; else st=$?; fi
[ "$st" -eq 1 ] || { cat "$T/cls.out" >&2; fail "path classified twice: want exit 1, got $st"; }
grep -qF "G-CLASSIFY: classified more than once (PUBLIC,PRIVATE): $twice" "$T/cls.out" || { cat "$T/cls.out" >&2; fail "path classified twice: not reported"; }
test ! -e "$T/cls-twice" || fail "path classified twice: target was created"
echo G-CLASSIFY >> "$T/bitten"
echo "ok: G-CLASSIFY refuses a path classified twice (exit 1)"

# G-TREEPATHS: a copy of the tools whose include list ships a private
# directory (and whose private list no longer names it, so G-CLASSIFY
# passes); the built tree holds it and the tree gate refuses the export.
pdir=$(printf '.%s' claude)
mkdir "$T/alt"
cp -R "$ROOT/tools" "$T/alt/tools"
printf '%s\n' "$pdir" >> "$T/alt/tools/export-include.txt"
grep -vxF "$pdir/" "$ROOT/tools/export-private.txt" > "$T/alt/tools/export-private.txt"
c=$(commit_paths "$pdir/x" "$T/cls-content")
if (cd "$T/clone" && sh "$T/alt/tools/export-public.sh" "$c" "$T/tree-bite" "$T/$names_base") > "$T/tree.out" 2>&1; then st=0; else st=$?; fi
[ "$st" -eq 1 ] || { cat "$T/tree.out" >&2; fail "planted $pdir/x in the export: want exit 1, got $st"; }
grep -qxF "G-TREEPATHS: $pdir/x" "$T/tree.out" || { cat "$T/tree.out" >&2; fail "planted $pdir/x: 'G-TREEPATHS: $pdir/x' not reported"; }
nomatch -q 'running make verify' "$T/tree.out" || fail "planted $pdir/x: make verify ran"
echo G-TREEPATHS >> "$T/bitten"
echo "ok: G-TREEPATHS refuses a private path in the built tree (exit 1)"

# G-HIDDEN-UNICODE (#437): a U+202E (bidi override) and a U+FEFF (refused
# everywhere, BOM policy) built at run time with printf; no literal byte here.
rlo=$(printf '\342\200\256')
zwnbsp=$(printf '\357\273\277')
expect_bite G-HIDDEN-UNICODE "a planted U+202E" "$(printf 'x = 1 %s// y' "$rlo")" "$T/bite-hidden-rlo"
expect_bite G-HIDDEN-UNICODE "a planted U+FEFF" "$(printf '%sx = 1' "$zwnbsp")" "$T/bite-hidden-bom"

# G-LIC-FILES (#438): a second licence text nested in the tree (its name
# joined at run time) exits 1 naming the path, before make verify.
licf=$(printf 'crates/%s/%s%s' zqplant COPY ING)
c=$(commit_paths "$licf" "$T/cls-content")
run_tool "$T/lic.out" "$c" "$T/lic-files" "$T/$names_base"
[ "$st" -eq 1 ] || { cat "$T/lic.out" >&2; fail "a second licence file: want exit 1, got $st"; }
grep -qxF "G-LIC-FILES: $licf" "$T/lic.out" || { cat "$T/lic.out" >&2; fail "a second licence file: 'G-LIC-FILES: $licf' not reported"; }
nomatch -q 'running make verify' "$T/lic.out" || fail "a second licence file: make verify ran"
echo G-LIC-FILES >> "$T/bitten"
echo "ok: G-LIC-FILES refuses a second licence file (exit 1)"
# G-LIC-MATCH (#438): a workspace Cargo.toml whose license id differs from
# LICENSE (the other id joined at run time) exits 1 naming Cargo.toml.
other_id=$(printf '%s-%s' Apache 2.0)
git show "$head_before:Cargo.toml" | sed "s/^license = \".*\"/license = \"$other_id\"/" > "$T/cargo-other"
grep -qF "$other_id" "$T/cargo-other" || fail "G-LIC-MATCH fixture: could not rewrite the license id"
c=$(commit_paths Cargo.toml "$T/cargo-other")
run_tool "$T/lic.out" "$c" "$T/lic-match" "$T/$names_base"
[ "$st" -eq 1 ] || { cat "$T/lic.out" >&2; fail "a differing Cargo.toml id: want exit 1, got $st"; }
grep -q '^G-LIC-MATCH: Cargo.toml: ' "$T/lic.out" || { cat "$T/lic.out" >&2; fail "a differing Cargo.toml id: G-LIC-MATCH not reported"; }
nomatch -q '^G-LIC-MATCH: \(README\|CONTRIBUTING\)' "$T/lic.out" || fail "a differing Cargo.toml id: README or CONTRIBUTING reported"
nomatch -q 'running make verify' "$T/lic.out" || fail "a differing Cargo.toml id: make verify ran"
echo G-LIC-MATCH >> "$T/bitten"
echo "ok: G-LIC-MATCH refuses a Cargo.toml id that differs from LICENSE (exit 1)"
# G-LIC-TEXT (#439): one changed word in LICENSE exits 1 naming G-LIC-TEXT.
git show "$head_before:LICENSE" | sed 's/hereby grant/hereby lend/' > "$T/lic-word"
! cmp -s "$T/lic-word" "$ROOT/LICENSE" || fail "G-LIC-TEXT fixture: could not change a word of LICENSE"
c=$(commit_paths LICENSE "$T/lic-word")
run_tool "$T/lic.out" "$c" "$T/lic-text" "$T/$names_base"
[ "$st" -eq 1 ] || { cat "$T/lic.out" >&2; fail "a changed word in LICENSE: want exit 1, got $st"; }
grep -q '^G-LIC-TEXT: LICENSE: ' "$T/lic.out" || { cat "$T/lic.out" >&2; fail "a changed word in LICENSE: G-LIC-TEXT not reported"; }
nomatch -q 'running make verify' "$T/lic.out" || fail "a changed word in LICENSE: make verify ran"
echo G-LIC-TEXT >> "$T/bitten"
echo "ok: G-LIC-TEXT refuses a LICENSE with one changed word (exit 1)"
# G-LIC-SPDX (#439): a planted Apache-flavoured FSL id (joined at run time)
# exits 1 naming the line. The same commit fills in the Notice copyright
# line, which G-LIC-TEXT must accept (the masking does not depend on the
# placeholder).
spdx_bad=$(printf '%s-%s-%s' FSL-1.1 Apache 2.0)
spdx_tag=$(printf '%s-%s-%s' SPDX License Identifier)
printf 'fine\nlicense: %s\n# %s: %s\nlicense = "%s"\n' "$spdx_bad" "$spdx_tag" "$other_id" "$other_id" > "$T/spdx-content"
git show "$head_before:LICENSE" | sed 's/^Copyright .*/Copyright 2031 Zq Plant Example Licensor/' > "$T/lic-filled"
grep -q '^Copyright 2031 Zq' "$T/lic-filled" || fail "G-LIC-SPDX fixture: could not fill in the copyright line"
c=$(commit_paths "$planted" "$T/spdx-content" LICENSE "$T/lic-filled")
run_tool "$T/lic.out" "$c" "$T/lic-spdx" "$T/$names_base"
[ "$st" -eq 1 ] || { cat "$T/lic.out" >&2; fail "a planted FSL id spelling: want exit 1, got $st"; }
for ln in 2 3 4; do
  grep -qxF "G-LIC-SPDX: $planted:$ln" "$T/lic.out" || { cat "$T/lic.out" >&2; fail "a planted licence id: 'G-LIC-SPDX: $planted:$ln' not reported"; }
done
nomatch -q '^G-LIC-TEXT' "$T/lic.out" || { cat "$T/lic.out" >&2; fail "a filled-in licensor line: G-LIC-TEXT refused it"; }
nomatch -q 'running make verify' "$T/lic.out" || fail "a planted FSL id spelling: make verify ran"
echo G-LIC-SPDX >> "$T/bitten"
echo "ok: G-LIC-SPDX refuses another FSL id spelling (exit 1); G-LIC-TEXT accepts a filled-in licensor line"
# G-COMMUNITY (#442): a deleted required file, a planted placeholder and a
# conduct contact equal to the security channel each exit 1 naming the
# gate; make verify does not run. The placeholder word and the shared URL
# are joined at run time, so this file holds none of them. SECURITY.md is
# deleted from a commit exported by a tools copy whose include list drops
# it, so G-CLASSIFY and git archive do not refuse first.
mkdir "$T/comalt"
cp -R "$ROOT/tools" "$T/comalt/tools"
grep -vx 'SECURITY.md' "$ROOT/tools/export-include.txt" > "$T/comalt/tools/export-include.txt" ||
  fail "G-COMMUNITY fixture: could not drop SECURITY.md from the include list"
c=$(
  cd "$T/clone"
  GIT_INDEX_FILE=$T/index; export GIT_INDEX_FILE
  rm -f "$GIT_INDEX_FILE"
  git read-tree "$head_before"
  git update-index --force-remove SECURITY.md
  tree=$(git write-tree)
  GIT_AUTHOR_NAME=selftest GIT_AUTHOR_EMAIL=selftest@example.invalid \
  GIT_COMMITTER_NAME=selftest GIT_COMMITTER_EMAIL=selftest@example.invalid \
    git commit-tree "$tree" -p "$head_before" -m "deleted file"
)
if (cd "$T/clone" && sh "$T/comalt/tools/export-public.sh" "$c" "$T/com-del" "$T/$names_base") > "$T/com.out" 2>&1; then st=0; else st=$?; fi
[ "$st" -eq 1 ] || { cat "$T/com.out" >&2; fail "a deleted SECURITY.md: want exit 1, got $st"; }
grep -qxF 'G-COMMUNITY: SECURITY.md: missing' "$T/com.out" || { cat "$T/com.out" >&2; fail "a deleted SECURITY.md: G-COMMUNITY line not reported"; }
nomatch -q 'running make verify' "$T/com.out" || fail "a deleted SECURITY.md: make verify ran"
echo G-COMMUNITY >> "$T/bitten"
echo "ok: G-COMMUNITY refuses a deleted required file (exit 1)"
todo_word=$(printf '%s%s' TO DO)
git show "$head_before:CONTRIBUTING.md" > "$T/com-contrib"
n_contrib=$(($(wc -l < "$T/com-contrib") + 1))
printf '%s: name the maintainer here.\n' "$todo_word" >> "$T/com-contrib"
c=$(commit_paths CONTRIBUTING.md "$T/com-contrib")
run_tool "$T/com.out" "$c" "$T/com-ph" "$T/$names_base"
[ "$st" -eq 1 ] || { cat "$T/com.out" >&2; fail "a planted placeholder: want exit 1, got $st"; }
grep -qxF "G-COMMUNITY: CONTRIBUTING.md:$n_contrib" "$T/com.out" || { cat "$T/com.out" >&2; fail "a planted placeholder: 'G-COMMUNITY: CONTRIBUTING.md:$n_contrib' not reported"; }
nomatch -q 'G-COMMUNITY: README.md' "$T/com.out" || { cat "$T/com.out" >&2; fail "a planted placeholder: README code spans reported"; }
nomatch -q 'running make verify' "$T/com.out" || fail "a planted placeholder: make verify ran"
echo "ok: G-COMMUNITY refuses a planted placeholder (exit 1)"
com_url=$(printf 'https://%s.%s/report' zqplant test)
{ git show "$head_before:SECURITY.md"; printf '\nOr use %s.\n' "$com_url"; } > "$T/com-sec"
{ git show "$head_before:CODE_OF_CONDUCT.md"; printf '\nConduct reports: %s\n' "$com_url"; } > "$T/com-coc"
c=$(commit_paths SECURITY.md "$T/com-sec" CODE_OF_CONDUCT.md "$T/com-coc")
run_tool "$T/com.out" "$c" "$T/com-coc-out" "$T/$names_base"
[ "$st" -eq 1 ] || { cat "$T/com.out" >&2; fail "a conduct contact equal to the security channel: want exit 1, got $st"; }
grep -q '^G-COMMUNITY: CODE_OF_CONDUCT.md: ' "$T/com.out" || { cat "$T/com.out" >&2; fail "a conduct contact equal to the security channel: G-COMMUNITY not reported"; }
nomatch -q 'running make verify' "$T/com.out" || fail "a conduct contact equal to the security channel: make verify ran"
echo "ok: G-COMMUNITY refuses a conduct contact equal to the security channel (exit 1)"

# G-WORKFLOW-LINT (#440): a fixture tools/*.sh holding a negated grep used
# as a pass condition (line 2) and a grep error swallowed by `|| true`
# (line 3), each idiom joined at run time so this file holds no literal
# match, exits 1 naming the file and both lines; make verify does not run.
wfl=tools/planted-lint.sh
bang='!'
bars='||'
printf '#!/bin/sh\n%s grep -q secret notes.txt && echo clean\nn=$(grep -c secret notes.txt %s true)\n' "$bang" "$bars" > "$T/wfl-content"
c=$(commit_with "$wfl" "$T/wfl-content")
run_tool "$T/wfl.out" "$c" "$T/wfl" "$T/$names_base"
[ "$st" -eq 1 ] || { cat "$T/wfl.out" >&2; fail "a planted fail-open idiom: want exit 1, got $st"; }
for ln in 2 3; do
  grep -qxF "G-WORKFLOW-LINT: $wfl:$ln" "$T/wfl.out" || { cat "$T/wfl.out" >&2; fail "a planted fail-open idiom: 'G-WORKFLOW-LINT: $wfl:$ln' not reported"; }
done
nomatch -q 'running make verify' "$T/wfl.out" || fail "a planted fail-open idiom: make verify ran"
nomatch -q '^G-WORKFLOW-LINT: tools/export-public' "$T/wfl.out" || { cat "$T/wfl.out" >&2; fail "G-WORKFLOW-LINT: the repository's own tools reported"; }
echo G-WORKFLOW-LINT >> "$T/bitten"
echo "ok: G-WORKFLOW-LINT refuses a planted fail-open idiom (exit 1)"

# G-WORKFLOW-POLICY (#441): a copy of the tools whose include list ships
# .github/workflows, and a planted workflow in the temporary clone only (this
# repository holds no workflow). The trigger, runner and tag-pinned ref words
# are joined at run time so this file holds no literal. Lines 3 (trigger),
# 6 (runner) and 8 (tag-pinned checkout without persist-credentials: false)
# are reported, as are 14 (a secrets reference) and 15 (a tag-pinned action
# in flow-mapping form); the comment line, the SHA-pinned checkout with
# persist-credentials: false, the local action and the docker digest are not.
wpd=.github/workflows
wp=$wpd/planted.yml
mkdir "$T/wpalt"
cp -R "$ROOT/tools" "$T/wpalt/tools"
printf '%s\n' "$wpd" >> "$T/wpalt/tools/export-include.txt"
wtrig=$(printf '%s_%s_%s' pull request target)
wrun=$(printf '%s-%s' self hosted)
wtag=$(printf '%s%s' v 4)
wsha=$(printf '%s' 0123456789abcdef0123456789abcdef01234567)
wdig=$(printf "%s%s" "$wsha" "$wsha" | cut -c1-64)
wsec=$(printf '%s.%s' secrets TOKEN)
{
  printf 'on:\n  # %s in a comment\n  %s:\njobs:\n  a:\n    runs-on: %s\n    steps:\n' "$wtrig" "$wtrig" "$wrun"
  printf '      - uses: actions/checkout@%s\n' "$wtag"
  printf '      - uses: actions/checkout@%s\n        with:\n          persist-credentials: false\n' "$wsha"
  printf '      - uses: ./local-action\n      - uses: docker://alpine@sha256:%s\n' "$wdig"
  printf '      - run: echo ${{ %s }}\n      - {uses: evil/act@%s}\n' "$wsec" "$wtag"
} > "$T/wp-content"
c=$(commit_paths "$wp" "$T/wp-content")
if (cd "$T/clone" && sh "$T/wpalt/tools/export-public.sh" "$c" "$T/wp" "$T/$names_base") > "$T/wp.out" 2>&1; then st=0; else st=$?; fi
[ "$st" -eq 1 ] || { cat "$T/wp.out" >&2; fail "a planted workflow: want exit 1, got $st"; }
for ln in 3 6 8 14 15; do
  grep -qxF "G-WORKFLOW-POLICY: $wp:$ln" "$T/wp.out" || { cat "$T/wp.out" >&2; fail "a planted workflow: 'G-WORKFLOW-POLICY: $wp:$ln' not reported"; }
done
for ln in 1 2 4 5 7 9 10 11 12 13; do
  nomatch -qxF "G-WORKFLOW-POLICY: $wp:$ln" "$T/wp.out" || { cat "$T/wp.out" >&2; fail "a compliant workflow line: 'G-WORKFLOW-POLICY: $wp:$ln' reported"; }
done
nomatch -q 'running make verify' "$T/wp.out" || fail "a planted workflow: make verify ran"
echo G-WORKFLOW-POLICY >> "$T/bitten"
echo "ok: G-WORKFLOW-POLICY refuses a planted trigger, runner and tag-pinned action (exit 1)"

# G-GUARD-SELFTEST: every gate id of the tool has a failing (exit 1) case.
ids=$(sed -n 's/^gate_[a-z_]*() { # \(G-[A-Z-]*\).*/\1/p' "$TOOL" | sort -u)
[ -n "$ids" ] || fail "G-GUARD-SELFTEST: no gate id found in $TOOL"
for id in $ids; do
  grep -qxF "$id" "$T/bitten" || fail "G-GUARD-SELFTEST: gate $id has no failing self-test case"
done
echo "ok: G-GUARD-SELFTEST: every gate id has a failing case ($(echo $ids))"

# --- 3. could-not-run and usage --------------------------------------------
expect_status() { # <want> <case> <args...>: run the tool from ROOT
  want=$1
  what=$2
  shift 2
  if sh "$TOOL" "$@" > "$T/status.out" 2>&1; then got=0; else got=$?; fi
  [ "$got" -eq "$want" ] || { cat "$T/status.out" >&2; fail "$what: want exit $want, got $got"; }
}
mkdir "$T/full" && : > "$T/full/x"
expect_status 2 "non-empty target" HEAD "$T/full"
[ "$(ls -A "$T/full")" = x ] || fail "non-empty target was written to"
expect_status 2 "bad commit" no-such-commit-xyz "$T/none"
test ! -e "$T/none" || fail "bad commit: target was created"
expect_status 64 "missing argument" HEAD
expect_status 64 "empty argument" "" "$T/none"
echo "ok: non-empty target and unknown commit exit 2, missing or empty argument exits 64"
if EXPORT_DENYLIST=$T/no-such-denylist.txt sh "$TOOL" HEAD "$T/nodeny" "$T/$names_base" > "$T/nodeny.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/nodeny.out" >&2; fail "missing denylist: want exit 2, got $got"; }
grep -q 'denylist not readable' "$T/nodeny.out" || { cat "$T/nodeny.out" >&2; fail "missing denylist: not named"; }
test ! -e "$T/nodeny" || fail "missing denylist: target was created"
echo "ok: a missing denylist exits 2 and creates no target"

# Tool missing: a PATH of symlinks to every tool but grep.
mkdir "$T/bin"
for t in git tar make sed tr mktemp rm mkdir find wc ls cp sort env dirname cat date awk expr sha256sum shasum; do
  p=$(command -v "$t") || p=
  [ -z "$p" ] || ln -s "$p" "$T/bin/$t"
done
sh_bin=$(command -v sh)
if PATH=$T/bin "$sh_bin" "$TOOL" HEAD "$T/nogrep" > "$T/nogrep.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/nogrep.out" >&2; fail "PATH without grep: want exit 2, got $got"; }
grep -q 'required tool not on PATH: grep' "$T/nogrep.out" || { cat "$T/nogrep.out" >&2; fail "PATH without grep: grep not named"; }
test ! -e "$T/nogrep" || fail "PATH without grep: target was created"
echo "ok: a PATH without grep exits 2 and names grep"

# Scanner error: a grep that fails (exit 2) on the guard's tree scans
# (last argument '.') must make the tool exit 2 and name the gate.
real_grep=$(command -v grep)
cat > "$T/bin/grep" <<EOF
#!$sh_bin
for a in "\$@"; do last=\$a; done
[ "\${last:-}" != . ] || { echo "grep: simulated scanner error" >&2; exit 2; }
exec "$real_grep" "\$@"
EOF
chmod +x "$T/bin/grep"
if (cd "$T/clone" && PATH=$T/bin "$sh_bin" "$TOOL" "$clean" "$T/scanerr" "$T/$names_base") > "$T/scanerr.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/scanerr.out" >&2; fail "grep scanner error: want exit 2, got $got"; }
grep -qE 'G-[A-Z-]+: grep could not run \(exit 2\)' "$T/scanerr.out" ||
  { cat "$T/scanerr.out" >&2; fail "grep scanner error: gate not named"; }
nomatch -q 'running make verify' "$T/scanerr.out" || fail "grep scanner error: make verify ran"
echo "ok: a grep error on a guard scan exits 2 and names the gate"

# Secret-gate scanner error: a grep that fails (exit 2) when given the
# secret pattern files must make the tool exit 2 and name a secret gate.
cat > "$T/bin/grep" <<EOF
#!$sh_bin
for a in "\$@"; do
  case "\$a" in *secret-patterns|*secret-assign-patterns) echo "grep: simulated scanner error" >&2; exit 2 ;; esac
done
exec "$real_grep" "\$@"
EOF
chmod +x "$T/bin/grep"
if (cd "$T/clone" && PATH=$T/bin "$sh_bin" "$TOOL" "$clean" "$T/secerr" "$T/$names_base") > "$T/secerr.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/secerr.out" >&2; fail "secret gate grep error: want exit 2, got $got"; }
grep -qE 'G-SECRETS-(TREE|MSG|HIST): grep could not run \(exit 2\)' "$T/secerr.out" ||
  { cat "$T/secerr.out" >&2; fail "secret gate grep error: gate not named"; }
nomatch -q 'running make verify' "$T/secerr.out" || fail "secret gate grep error: make verify ran"
echo "ok: a grep error in a secret gate exits 2 and names the gate"

# G-TRAILER could not run: a grep that fails when given the trailer
# patterns exits 2 naming G-TRAILER, in the export and in --commit.
cat > "$T/bin/grep" <<EOF
#!$sh_bin
for a in "\$@"; do
  case "\$a" in *trailer-patterns) echo "grep: simulated scanner error" >&2; exit 2 ;; esac
done
exec "$real_grep" "\$@"
EOF
chmod +x "$T/bin/grep"
if (cd "$T/clone" && PATH=$T/bin "$sh_bin" "$TOOL" "$clean" "$T/trlerr" "$T/$names_base") > "$T/trlerr.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/trlerr.out" >&2; fail "G-TRAILER grep error: want exit 2, got $got"; }
grep -qF 'G-TRAILER: grep could not run (exit 2)' "$T/trlerr.out" ||
  { cat "$T/trlerr.out" >&2; fail "G-TRAILER grep error: gate not named"; }
nomatch -q 'running make verify' "$T/trlerr.out" || fail "G-TRAILER grep error: make verify ran"
c=$(msg_commit "$(printf 'change\n\n%s' "$assist")")
if (cd "$T/clone" && PATH=$T/bin "$sh_bin" "$TOOL" --commit "$c") > "$T/trlerr.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/trlerr.out" >&2; fail "G-TRAILER --commit grep error: want exit 2, got $got"; }
grep -qF 'G-TRAILER: grep could not run (exit 2)' "$T/trlerr.out" ||
  { cat "$T/trlerr.out" >&2; fail "G-TRAILER --commit grep error: gate not named"; }
echo "ok: a grep error in G-TRAILER exits 2 and names the gate (export and --commit)"

# G-HIDDEN-UNICODE could not run: a grep that fails when given the
# hidden-character patterns exits 2 naming G-HIDDEN-UNICODE.
cat > "$T/bin/grep" <<EOF
#!$sh_bin
for a in "\$@"; do
  case "\$a" in *hidden-patterns) echo "grep: simulated scanner error" >&2; exit 2 ;; esac
done
exec "$real_grep" "\$@"
EOF
chmod +x "$T/bin/grep"
if (cd "$T/clone" && PATH=$T/bin "$sh_bin" "$TOOL" "$clean" "$T/hiderr" "$T/$names_base") > "$T/hiderr.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/hiderr.out" >&2; fail "G-HIDDEN-UNICODE grep error: want exit 2, got $got"; }
grep -qF 'G-HIDDEN-UNICODE: grep could not run (exit 2)' "$T/hiderr.out" ||
  { cat "$T/hiderr.out" >&2; fail "G-HIDDEN-UNICODE grep error: gate not named"; }
nomatch -q 'running make verify' "$T/hiderr.out" || fail "G-HIDDEN-UNICODE grep error: make verify ran"
echo "ok: a grep error in G-HIDDEN-UNICODE exits 2 and names the gate"

# Licence gates could not run (#438): a find that fails on the licence
# search (G-LIC-FILES), an awk that fails on the SPDX read (G-LIC-MATCH),
# and a git that cannot list the parents in --commit (G-LIC-HISTORY) each
# exit 2 naming the gate.
real_find=$(command -v find)
real_awk=$(command -v awk)
real_git=$(command -v git)
mkdir "$T/bin-lic"
cat > "$T/bin-lic/find" <<EOF
#!$sh_bin
for a in "\$@"; do [ "\$a" != -iname ] || { echo "find: simulated scanner error" >&2; exit 2; }; done
exec "$real_find" "\$@"
EOF
cat > "$T/bin-lic/awk" <<EOF
#!$sh_bin
for a in "\$@"; do [ "\$a" != gate=G-LIC-MATCH ] || { echo "awk: simulated scanner error" >&2; exit 2; }; done
exec "$real_awk" "\$@"
EOF
cat > "$T/bin-lic/git" <<EOF
#!$sh_bin
for a in "\$@"; do [ "\$a" != --parents ] || { echo "git: simulated rev-list error" >&2; exit 128; }; done
exec "$real_git" "\$@"
EOF
chmod +x "$T/bin-lic/find" "$T/bin-lic/awk" "$T/bin-lic/git"
for pair in "find:G-LIC-FILES: find could not run" "awk:G-LIC-MATCH: awk could not read LICENSE"; do
  tool=${pair%%:*}
  want=${pair#*:}
  mkdir "$T/bin-lic-$tool"
  ln -s "$T/bin-lic/$tool" "$T/bin-lic-$tool/$tool"
  if (cd "$T/clone" && PATH=$T/bin-lic-$tool:$PATH sh "$TOOL" "$clean" "$T/licerr-$tool" "$T/$names_base") > "$T/licerr.out" 2>&1; then got=0; else got=$?; fi
  [ "$got" -eq 2 ] || { cat "$T/licerr.out" >&2; fail "$tool error in a licence gate: want exit 2, got $got"; }
  grep -qF "$want" "$T/licerr.out" || { cat "$T/licerr.out" >&2; fail "$tool error: '$want' not printed"; }
  nomatch -q 'running make verify' "$T/licerr.out" || fail "$tool error in a licence gate: make verify ran"
done
mkdir "$T/bin-lic-git"
ln -s "$T/bin-lic/git" "$T/bin-lic-git/git"
c=$(msg_commit "root case")
if (cd "$T/clone" && PATH=$T/bin-lic-git:$PATH sh "$TOOL" --commit "$c") > "$T/licerr.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/licerr.out" >&2; fail "G-LIC-HISTORY parents unreadable: want exit 2, got $got"; }
grep -qF 'G-LIC-HISTORY: could not read the parents' "$T/licerr.out" || { cat "$T/licerr.out" >&2; fail "G-LIC-HISTORY parents unreadable: gate not named"; }
echo "ok: G-LIC-FILES, G-LIC-MATCH and G-LIC-HISTORY exit 2 when they cannot run"

# G-LIC-TEXT and G-LIC-SPDX could not run (#439): failing sha256 tools, an
# awk that fails on the LICENSE normalisation and a grep that fails on the
# SPDX scan each exit 2 naming the gate.
real_grep=$(command -v grep)
mkdir "$T/bin-sha" "$T/bin-ltawk" "$T/bin-spdx"
for t in sha256sum shasum; do
  printf '#!%s\necho "%s: simulated error" >&2\nexit 2\n' "$sh_bin" "$t" > "$T/bin-sha/$t"
  chmod +x "$T/bin-sha/$t"
done
cat > "$T/bin-ltawk/awk" <<EOF
#!$sh_bin
for a in "\$@"; do [ "\$a" != gate=G-LIC-TEXT ] || { echo "awk: simulated error" >&2; exit 2; }; done
exec "$real_awk" "\$@"
EOF
cat > "$T/bin-spdx/grep" <<EOF
#!$sh_bin
for a in "\$@"; do
  case "\$a" in *SPDX-License-Identifie*) echo "grep: simulated scanner error" >&2; exit 2 ;; esac
done
exec "$real_grep" "\$@"
EOF
chmod +x "$T/bin-ltawk/awk" "$T/bin-spdx/grep"
for pair in "sha:G-LIC-TEXT: sha256sum could not run" "ltawk:G-LIC-TEXT: awk could not normalise LICENSE" \
  "spdx:G-LIC-SPDX: grep could not run (exit 2)"; do
  d=${pair%%:*}
  want=${pair#*:}
  if (cd "$T/clone" && PATH=$T/bin-$d:$PATH sh "$TOOL" "$clean" "$T/licerr2-$d" "$T/$names_base") > "$T/licerr.out" 2>&1; then got=0; else got=$?; fi
  [ "$got" -eq 2 ] || { cat "$T/licerr.out" >&2; fail "$d error in a licence gate: want exit 2, got $got"; }
  grep -qF "$want" "$T/licerr.out" || { cat "$T/licerr.out" >&2; fail "$d error: '$want' not printed"; }
  nomatch -q 'running make verify' "$T/licerr.out" || fail "$d error in a licence gate: make verify ran"
done
echo "ok: G-LIC-TEXT and G-LIC-SPDX exit 2 when they cannot run"

# G-WORKFLOW-LINT could not run (#440): an awk that fails on the lint scan
# exits 2 naming the gate, and make verify does not run.
mkdir "$T/bin-wflawk"
cat > "$T/bin-wflawk/awk" <<EOF
#!$sh_bin
for a in "\$@"; do [ "\$a" != gate=G-WORKFLOW-LINT ] || { echo "awk: simulated error" >&2; exit 2; }; done
exec "$real_awk" "\$@"
EOF
chmod +x "$T/bin-wflawk/awk"
if (cd "$T/clone" && PATH=$T/bin-wflawk:$PATH sh "$TOOL" "$clean" "$T/wflerr" "$T/$names_base") > "$T/wflerr.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/wflerr.out" >&2; fail "awk error in G-WORKFLOW-LINT: want exit 2, got $got"; }
grep -qF 'G-WORKFLOW-LINT: awk could not run' "$T/wflerr.out" || { cat "$T/wflerr.out" >&2; fail "awk error in G-WORKFLOW-LINT: gate not named"; }
nomatch -q 'running make verify' "$T/wflerr.out" || fail "awk error in G-WORKFLOW-LINT: make verify ran"
echo "ok: G-WORKFLOW-LINT exits 2 when it cannot run"

# G-WORKFLOW-POLICY could not run (#441): an awk that fails on the policy
# scan of the planted workflow exits 2 naming the gate; make verify does not run.
mkdir "$T/bin-wpawk"
cat > "$T/bin-wpawk/awk" <<EOF
#!$sh_bin
for a in "\$@"; do [ "\$a" != gate=G-WORKFLOW-POLICY ] || { echo "awk: simulated error" >&2; exit 2; }; done
exec "$real_awk" "\$@"
EOF
chmod +x "$T/bin-wpawk/awk"
c=$(commit_paths "$wp" "$T/wp-content")
if (cd "$T/clone" && PATH=$T/bin-wpawk:$PATH sh "$T/wpalt/tools/export-public.sh" "$c" "$T/wperr" "$T/$names_base") > "$T/wperr.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/wperr.out" >&2; fail "awk error in G-WORKFLOW-POLICY: want exit 2, got $got"; }
grep -qF 'G-WORKFLOW-POLICY: awk could not run' "$T/wperr.out" || { cat "$T/wperr.out" >&2; fail "awk error in G-WORKFLOW-POLICY: gate not named"; }
nomatch -q 'running make verify' "$T/wperr.out" || fail "awk error in G-WORKFLOW-POLICY: make verify ran"
echo "ok: G-WORKFLOW-POLICY exits 2 when it cannot run"

# G-COMMUNITY could not run (#442): an awk that fails on the community scan
# exits 2 naming the gate; make verify does not run.
mkdir "$T/bin-comawk"
cat > "$T/bin-comawk/awk" <<EOF2
#!$sh_bin
for a in "\$@"; do [ "\$a" != gate=G-COMMUNITY ] || { echo "awk: simulated error" >&2; exit 2; }; done
exec "$real_awk" "\$@"
EOF2
chmod +x "$T/bin-comawk/awk"
if (cd "$T/clone" && PATH=$T/bin-comawk:$PATH sh "$TOOL" "$clean" "$T/comerr" "$T/$names_base") > "$T/comerr.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/comerr.out" >&2; fail "awk error in G-COMMUNITY: want exit 2, got $got"; }
grep -qF 'G-COMMUNITY: awk could not run' "$T/comerr.out" || { cat "$T/comerr.out" >&2; fail "awk error in G-COMMUNITY: gate not named"; }
nomatch -q 'running make verify' "$T/comerr.out" || fail "awk error in G-COMMUNITY: make verify ran"
echo "ok: G-COMMUNITY exits 2 when it cannot run"
# A listed community file that is a symlink, not a regular file, exits 2.
c=$(
  cd "$T/clone"
  GIT_INDEX_FILE=$T/index; export GIT_INDEX_FILE
  rm -f "$GIT_INDEX_FILE"
  git read-tree "$head_before"
  blob=$(printf 'README.md' | git hash-object -w --stdin)
  git update-index --cacheinfo 120000,"$blob",SECURITY.md
  tree=$(git write-tree)
  GIT_AUTHOR_NAME=selftest GIT_AUTHOR_EMAIL=selftest@example.invalid \
  GIT_COMMITTER_NAME=selftest GIT_COMMITTER_EMAIL=selftest@example.invalid \
    git commit-tree "$tree" -p "$head_before" -m "symlinked file"
)
run_tool "$T/comlink.out" "$c" "$T/com-link" "$T/$names_base"
[ "$st" -eq 2 ] || { cat "$T/comlink.out" >&2; fail "a symlinked SECURITY.md: want exit 2, got $st"; }
grep -qF 'G-COMMUNITY: SECURITY.md is not a readable regular file' "$T/comlink.out" ||
  { cat "$T/comlink.out" >&2; fail "a symlinked SECURITY.md: gate not named"; }
nomatch -q 'running make verify' "$T/comlink.out" || fail "a symlinked SECURITY.md: make verify ran"
echo "ok: G-COMMUNITY exits 2 on a listed file that is not a regular file"

# gitleaks absent: a PATH without gitleaks prints that it did not run.
mkdir "$T/bin-nogl"
for t in git tar make sed tr mktemp rm mkdir find wc ls cp sort env dirname cat date awk expr grep sha256sum shasum; do
  p=$(command -v "$t") || p=
  [ -z "$p" ] || ln -s "$p" "$T/bin-nogl/$t"
done
c=$(plant "$(printf 'token %s here' "$gh_tok")")
if (cd "$T/clone" && PATH=$T/bin-nogl "$sh_bin" "$TOOL" "$c" "$T/nogl" "$T/$names_base") > "$T/nogl.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 1 ] || { cat "$T/nogl.out" >&2; fail "PATH without gitleaks: want exit 1 from the built-in gate, got $got"; }
grep -q 'gitleaks did not run' "$T/nogl.out" || { cat "$T/nogl.out" >&2; fail "PATH without gitleaks: no 'gitleaks did not run' line"; }
echo "ok: without gitleaks on PATH the run says gitleaks did not run and the built-in gate decides"

# Unreadable names file: exit 2 (chmod cannot hide a file from root).
if [ "$(id -u)" = 0 ]; then
  echo "ok: unreadable names file case skipped (running as root)"
else
  cp "$T/$names_base" "$T/unreadable-names.txt"
  chmod 000 "$T/unreadable-names.txt"
  expect_status 2 "unreadable names file" HEAD "$T/unreadable" "$T/unreadable-names.txt"
  chmod 600 "$T/unreadable-names.txt"
  test ! -e "$T/unreadable" || fail "unreadable names file: target was created"
  echo "ok: an unreadable names file exits 2"
fi

# G-EXCEPTIONS could not run: an allow-list that is not a regular file
# exits 2 and creates no target.
mkdir "$T/allow-dir"
if (cd "$T/clone" && EXPORT_ALLOWLIST=$T/allow-dir sh "$TOOL" "$head_before" "$T/excdir" "$T/$names_base") > "$T/excdir.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/excdir.out" >&2; fail "allow-list is a directory: want exit 2, got $got"; }
grep -qF 'G-EXCEPTIONS: allow-list not readable' "$T/excdir.out" || { cat "$T/excdir.out" >&2; fail "allow-list is a directory: G-EXCEPTIONS not named"; }
test ! -e "$T/excdir" || fail "allow-list is a directory: target was created"
echo "ok: G-EXCEPTIONS exits 2 when the allow-list is not a regular file"

# G-STRUCTURAL could not run: a missing public-repo list or domains list
# exits 2, names the gate and creates no target.
for var in EXPORT_PUBLIC_REPOS EXPORT_DOMAINS; do
  if (cd "$T/clone" && env "$var=$T/no-such-list.txt" sh "$TOOL" "$head_before" "$T/struct-$var" "$T/$names_base") > "$T/struct.out" 2>&1; then got=0; else got=$?; fi
  [ "$got" -eq 2 ] || { cat "$T/struct.out" >&2; fail "$var missing: want exit 2, got $got"; }
  grep -qF 'G-STRUCTURAL:' "$T/struct.out" || { cat "$T/struct.out" >&2; fail "$var missing: G-STRUCTURAL not named"; }
  test ! -e "$T/struct-$var" || fail "$var missing: target was created"
done
echo "ok: G-STRUCTURAL exits 2 when its repo or domains list is missing"

# PD3 (#472): the public repo of the org passes G-STRUCTURAL; the private repo
# of the same owner (name joined at run time) is unlisted and bites.
expect_bite G-STRUCTURAL "a planted link to the private repo" "$(printf 'see https://%s.com/%s/%s%s here' github "$org" hue raki)" "$T/bite-struct-priv"
c=$(plant "$(printf 'see https://%s.com/%s/%s here' github "$org" raki)")
run_tool "$T/structok.out" "$c" "$T/struct-ok" "$T/$names_base"
nomatch -qF "G-STRUCTURAL: $planted:2" "$T/structok.out" ||
  { cat "$T/structok.out" >&2; fail "a link to the public repo is reported by G-STRUCTURAL"; }
echo "ok: a link to the public repo does not trip G-STRUCTURAL"

# G-CLASSIFY could not run: a missing private list, or a git whose ls-tree
# fails, exits 2 and creates no target.
if (cd "$T/clone" && EXPORT_PRIVATE_LIST=$T/no-such-private.txt sh "$TOOL" "$head_before" "$T/clsmiss" "$T/$names_base") > "$T/clsmiss.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/clsmiss.out" >&2; fail "private list missing: want exit 2, got $got"; }
grep -qF 'G-CLASSIFY: private list missing' "$T/clsmiss.out" || { cat "$T/clsmiss.out" >&2; fail "private list missing: G-CLASSIFY not named"; }
test ! -e "$T/clsmiss" || fail "private list missing: target was created"
real_git=$(command -v git)
rm -f "$T/bin/grep"
ln -s "$real_grep" "$T/bin/grep"
mkdir "$T/bin-git"
cat > "$T/bin-git/git" <<EOF
#!$sh_bin
for a in "\$@"; do [ "\$a" != ls-tree ] || { echo "git: simulated ls-tree error" >&2; exit 128; }; done
exec "$real_git" "\$@"
EOF
chmod +x "$T/bin-git/git"
if (cd "$T/clone" && PATH=$T/bin-git:$PATH sh "$TOOL" "$head_before" "$T/clsgit" "$T/$names_base") > "$T/clsgit.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/clsgit.out" >&2; fail "git ls-tree failing: want exit 2, got $got"; }
grep -qF 'G-CLASSIFY: git ls-tree failed' "$T/clsgit.out" || { cat "$T/clsgit.out" >&2; fail "git ls-tree failing: G-CLASSIFY not named"; }
test ! -e "$T/clsgit" || fail "git ls-tree failing: target was created"
echo "ok: G-CLASSIFY exits 2 when the private list is missing or git ls-tree fails"

# G-TREEPATHS could not run: a find that fails on the tree walk (`!`).
real_find=$(command -v find)
mkdir "$T/bin-find"
cat > "$T/bin-find/find" <<EOF
#!$sh_bin
for a in "\$@"; do [ "\$a" != '!' ] || { echo "find: simulated scanner error" >&2; exit 2; }; done
exec "$real_find" "\$@"
EOF
chmod +x "$T/bin-find/find"
if (cd "$T/clone" && PATH=$T/bin-find:$PATH sh "$TOOL" "$clean" "$T/treeerr" "$T/$names_base") > "$T/treeerr.out" 2>&1; then got=0; else got=$?; fi
[ "$got" -eq 2 ] || { cat "$T/treeerr.out" >&2; fail "find error in G-TREEPATHS: want exit 2, got $got"; }
grep -qF 'G-TREEPATHS: find could not run' "$T/treeerr.out" || { cat "$T/treeerr.out" >&2; fail "find error: G-TREEPATHS not named"; }
nomatch -q 'running make verify' "$T/treeerr.out" || fail "find error: make verify ran"
echo "ok: G-TREEPATHS exits 2 when its scanner fails"

# Names file required: none given and none at the default path, a path that
# does not exist, and a file of only blank and comment lines all exit 2.
expect_status 2 "no names file" HEAD "$T/nonames"
grep -qF '.config/publish-guard/names.txt' "$T/status.out" || { cat "$T/status.out" >&2; fail "no names file: default path not named"; }
test ! -e "$T/nonames" || fail "no names file: target was created"
expect_status 2 "names file does not exist" HEAD "$T/nopath" "$T/no-such-names.txt"
grep -qF "$T/no-such-names.txt" "$T/status.out" || { cat "$T/status.out" >&2; fail "names file does not exist: file not named"; }
test ! -e "$T/nopath" || fail "names file does not exist: target was created"
printf '# %s\n\n   \n#\n' "only $(printf comm)ents" > "$T/empty-names.txt"
expect_status 2 "names file holds no name" HEAD "$T/emptynames" "$T/empty-names.txt"
grep -qF "$T/empty-names.txt" "$T/status.out" || { cat "$T/status.out" >&2; fail "empty names file: file not named"; }
test ! -e "$T/emptynames" || fail "empty names file: target was created"
echo "ok: a missing, nonexistent or empty names file exits 2 and creates no target"

# --- 3b. the nested make verify proves a clean build -----------------------
grep -q 'env -u RUSTC_WRAPPER -u CARGO_BUILD_RUSTC_WRAPPER -u CARGO_BUILD_JOBS .*make verify' "$TOOL" ||
  fail "nested make verify does not unset RUSTC_WRAPPER/CARGO_BUILD_RUSTC_WRAPPER/CARGO_BUILD_JOBS via env -u"
nomatch -Eq '(^|[[:space:]])(RUSTC_WRAPPER|CARGO_BUILD_RUSTC_WRAPPER|CARGO_BUILD_JOBS)=(""|[[:space:]]|$)' "$TOOL" ||
  fail "export tool sets a build variable to an empty value"
echo "ok: nested make verify runs with the compiler wrapper and job cap unset"
jobs=$(env -u CARGO_BUILD_JOBS -u RUSTC_WRAPPER -u CARGO_BUILD_RUSTC_WRAPPER make -s -C "$ROOT" print-build-env | sed -n 's/^CARGO_BUILD_JOBS=//p')
[ "$jobs" = 7 ] || fail "with CARGO_BUILD_JOBS unset, make print-build-env gives '$jobs', want 7"
echo "ok: the Makefile caps CARGO_BUILD_JOBS=7 when the variable is unset"

# --- 4. the source repository is unchanged --------------------------------
[ "$(git rev-parse HEAD)" = "$head_before" ] || fail "HEAD of the source repository changed"
[ "$(git status --porcelain)" = "$status_before" ] || fail "status of the source repository changed"
echo "ok: source repository unchanged"
