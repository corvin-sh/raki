#!/usr/bin/env sh
# Build the public export of this repository from one commit.
#
#   sh tools/export-public.sh <commit> <target-dir> [<private-names-file>]
#   sh tools/export-public.sh --commit <sha>
#
# The private-names file is resolved in this order: the third argument, the
# PUBLISH_GUARD_NAMES variable, the EXPORT_PRIVATE_NAMES variable (an older
# alias), then $HOME/.config/publish-guard/names.txt. A missing, unreadable
# or empty names file fails the export with exit 2.
#
# Run it from inside the source repository. Steps, in order:
# 1. Refuse a missing argument, a commit that does not resolve and a target
#    directory that exists and is not empty. Nothing is written before these
#    checks pass.
# 1b. G-CLASSIFY: every path of `git ls-tree -r --name-only <commit>` must
#    be in exactly one of three classes: PUBLIC (the set git archive gives
#    for the pathspecs of tools/export-include.txt), PRIVATE or DELETE (the
#    entries of tools/export-private.txt, or EXPORT_PRIVATE_LIST; a DELETE
#    entry starts with `delete `). A path in no class or in two prints
#    `G-CLASSIFY: <reason>: <path>` and exits 1 before <target-dir> is
#    written; a missing or unreadable private list, or git ls-tree, git
#    archive, tar or awk failing, exits 2.
# 2. `git archive <commit>` with the pathspecs of tools/export-include.txt,
#    piped to tar, into <target-dir>.
# 3. Copy tools/public.gitignore to <target-dir>/.gitignore (the root
#    .gitignore of the source is private and never exported); refuse when
#    tools/public.gitignore is missing. The guard below scans the copy.
# 4. Refuse the export (before the guard and make verify) when a file named
#    export-denylist.txt or export-allowlist.txt is anywhere in the tree:
#    both lists are maintainer-only and tools/export-include.txt excludes them.
#    tools/export-private.txt is refused the same way.
# 4b. G-TREEPATHS: walk the files actually present in <target-dir> and print
#    `G-TREEPATHS: <path>` and exit 1 (before the guard and make verify) for
#    a path with a component .claude, .fleet, .fleet-worktrees or .omp, a
#    path under scripts/, docs/plans/, docs/reports/ or docs/history/, a
#    file named CLAUDE.md or .solve.yaml at any depth, or any *.jsonl file,
#    whatever tools/export-include.txt lists. A find or awk failure exits 2.
# 4c. Licence gates (issue #438), on the export tree, before the guard and
#    make verify. Neither records line hits, so neither is an allow-list gate.
#    G-LIC-FILES  exactly one licence text: the root LICENSE. Any other file
#               whose basename starts with LICENSE, LICENCE, COPYING or
#               UNLICENSE (without regard to case, at any depth, the root
#               included) prints `G-LIC-FILES: <path>`, and a missing root
#               LICENSE prints `G-LIC-FILES: LICENSE: missing`; exit 1. A
#               LICENSE that is not a readable regular file, or a find or
#               awk failure, exits 2.
#    G-LIC-MATCH  one SPDX id everywhere. The id is the first non-blank line
#               under `## Abbreviation` in LICENSE (the only source of
#               truth); the workspace Cargo.toml `license = "<id>"` must
#               equal it and README.md and CONTRIBUTING.md must name it in
#               backticks. Each file that differs or lacks the id prints
#               `G-LIC-MATCH: <file>: ...`, exit 1. A file that is not a
#               readable regular file, or an awk or grep failure, exits 2.
#    G-LIC-TEXT  LICENSE is the official FSL-1.1-ALv2 text. LICENSE is
#               normalised (CR line endings and trailing whitespace dropped),
#               the single `Copyright <year> <licensor>` line under
#               `## Notice` is masked, and the sha256 of the result must equal
#               the hash pinned in this script (lic_text_sha256), so filling in
#               the licensor and year passes and any other changed word fails
#               with `G-LIC-TEXT: LICENSE: ...`, exit 1. A LICENSE that is not
#               a readable regular file, no sha256 tool (sha256sum or
#               shasum -a 256) or a failing awk exits 2.
#    G-LIC-SPDX  every SPDX id of the export tree is FSL-1.1-ALv2. Every text
#               file is scanned for SPDX-License-Identifier lines, Cargo
#               `license = "<id>"` values and any FSL-1.1 id spelling; each
#               line that holds another id prints `G-LIC-SPDX: <file>:<line>`,
#               exit 1. A grep (the tree walk) or awk failure exits 2.
#    G-LIC-HISTORY  with --commit only (see below): <sha> must be a fresh
#               root commit, so no earlier licence travels with the export.
# 4d. G-COMMUNITY (issue #442), on the export tree, after the licence gates
#    and before the guard and make verify; not an allow-list gate.
#    Required: README.md, LICENSE, SECURITY.md, CONTRIBUTING.md,
#    CODE_OF_CONDUCT.md (a file stating that there is no conduct contact
#    counts), .github/ISSUE_TEMPLATE/bug.yml and config.yml; one absent or
#    empty prints `G-COMMUNITY: <path>: missing`. A placeholder (the word
#    TODO, `[INSERT`, `@example` or an angle-bracket `<word>`) in SECURITY.md,
#    CONTRIBUTING.md, CODE_OF_CONDUCT.md, README.md, bug.yml or config.yml
#    prints `G-COMMUNITY: <file>:<line>`; fenced code blocks and inline
#    backtick spans of the Markdown files are not scanned. An e-mail address
#    or URL of CODE_OF_CONDUCT.md that is also named in SECURITY.md prints
#    `G-COMMUNITY: CODE_OF_CONDUCT.md: ...` (the conduct contact must not be
#    the security channel). Any finding exits 1; a listed file that is not a
#    readable regular file, or an awk failure, exits 2.
# 5. Leak guard over every file of the export, one shell function per gate,
#    each with a stable id. Every hit is printed as `<gate-id>: <file>:<line>`.
#    G-EMAIL    the user.email value of the source repository;
#    G-PATHS    an absolute home-directory path (Linux or macOS form), the
#               value of HOME, and a tilde home path (a `~` followed by
#               `/name/`; the tool dirs .cargo, .omp and .claude are skipped);
#    G-PRIVDIR  the name of the private working directory;
#    G-VOCAB    each word of the denylist;
#    G-IDENT    each name of the private-names file;
#    G-IDENT-EMAIL  every e-mail address outside the allowed set (step 5b);
#    G-STRUCTURAL  links and URLs to private places: a github.com URL whose
#               owner is an owner of tools/export-public-repos.txt (or
#               EXPORT_PUBLIC_REPOS; lines owner/repo) and whose repository
#               is not listed there, or whose repository is a name of the
#               private-names file; a URL of the file scheme; an absolute
#               local path or file URL as a link target (a markdown link, an
#               angle-bracket link or an href attribute); a URL whose host is a private name (ending
#               .local .lan .internal .home.arpa .corp) or an RFC1918 or
#               loopback IP; an email address whose domain is not on
#               tools/export-domains.txt (or EXPORT_DOMAINS; a subdomain of
#               a listed domain passes). Reserved documentation domains
#               (example.com .org .net, *.example, *.invalid, *.test,
#               *.localhost) and noreply addresses pass. A missing or
#               unreadable repo or domain list exits 2.
#    Words and names are fixed strings matched without regard to case.
#    The denylist is tools/export-denylist.txt next to this script, or the
#    EXPORT_DENYLIST variable. The names file is resolved as described at
#    the top; it is read in place and never copied. It is required: G-IDENT
#    always runs.
#    A hit is then dropped when an entry of the allow-list
#    (tools/export-allowlist.txt, or EXPORT_ALLOWLIST) has gate equal to the
#    hit's gate id, path equal to the hit's file and pattern contained in
#    the hit's line; an exception for one gate never silences another.
#    G-EXCEPTIONS  checks every allow-list entry before anything is written
#    to <target-dir>. An entry is one line of seven `|`-separated fields,
#    gate|path|pattern|owner|approver|expiry|decision:
#    gate one gate id of the guard (G-EMAIL G-PATHS G-PRIVDIR G-VOCAB G-IDENT
#    G-IDENT-EMAIL G-STRUCTURAL G-SECRETS-TREE G-SECRETS-MSG G-SECRETS-HIST
#    G-TRAILER G-HIDDEN-UNICODE G-WORKFLOW-LINT G-WORKFLOW-POLICY), never
#    `all`; path one file
#    relative to the export root (or <commit-message>), never empty, `.`, an
#    absolute path, a directory or a glob; pattern a fixed string, not
#    empty; owner and approver role names (lower-case letters, digits, `-`)
#    that differ; expiry a date YYYY-MM-DD, not before today and at most 90
#    days ahead; decision the id of the decision that allows it (every guard
#    gate is tier-0, so it is required). A malformed, expired, too-distant
#    or self-approved entry, or one without a decision id, prints
#    `G-EXCEPTIONS: <allow-list>:<line>: <reason>` and exits 1; an allow-list
#    that is not a readable regular file, or no date tool that can add 90
#    days (GNU `date -d` or BSD `date -v`), exits 2.
#    Step 4 is gate G-LISTS. A grep exit 1 (no match) is clean; a grep exit
#    of 2 or more means the gate could not run and the tool exits 2.
#    Secret scan, three gates with one built-in POSIX `grep -E` pattern set:
#    G-SECRETS-TREE  every file of the export tree;
#    G-SECRETS-MSG   the full commit message of <commit> (git log -1
#                    --format=%B), hits printed as
#                    `G-SECRETS-MSG: <commit-message>:<line>`; a message
#                    that cannot be read exits 2;
#    G-SECRETS-HIST  the content of the one exported commit: its tree as
#                    git archive gives it (the export is one fresh commit,
#                    so this is all of its history).
#    G-HIDDEN-UNICODE  hidden characters (Trojan Source, issue #437): every
#                   text file of the export tree (binary files skipped) is
#                   searched under LC_ALL=C with `grep -F -f` for the UTF-8
#                   bytes of the bidi controls U+202A..U+202E and
#                   U+2066..U+2069, the zero-width characters U+200B..U+200F
#                   and U+FEFF. BOM policy: U+FEFF is refused everywhere,
#                   a leading byte-order mark included. The byte patterns
#                   are written at run time with printf octal escapes, so
#                   this file holds none of them. Hits print as
#                   `G-HIDDEN-UNICODE: <file>:<line>`, exit 1; a printf or
#                   grep failure exits 2.
#    G-TRAILER      session links (issue #435): every line of the export
#                   tree and of the commit message (git log -1 --format=%B)
#                   holding a Claude Code session URL (host claude.ai, path
#                   /code/session) or a `Claude-Session` trailer, without
#                   regard to case; hits printed as `G-TRAILER: <file>:<line>`
#                   or `G-TRAILER: <commit-message>:<line>`, exit 1. A message
#                   that cannot be read, or a grep failure, exits 2.
#    G-WORKFLOW-LINT  fail-open idioms (issue #440) in every tools/*.sh,
#                   the Makefile and every .github/workflows/* file of the
#                   export tree. Comment lines are skipped. A hit is
#                   (a) a negated grep or git grep used as a pass condition
#                   (a grep that cannot run exits 2, the negation makes
#                   that 0, a pass); (b) `|| true` or `|| :` on a line that
#                   runs grep, git grep, rg or a scan (an error is
#                   swallowed); (c) a missing tool treated as pass: a
#                   `command -v X` or `which X` test whose failure branch is
#                   `exit 0`, `return 0`, `continue`, `true` or `:`, on the
#                   same line or as the first lines of an `if ! command -v`
#                   block. Hits print as `G-WORKFLOW-LINT: <file>:<line>`
#                   and pass through the allow-list (a deliberate use needs
#                   an entry with this gate id), exit 1 before make verify;
#                   a scanned file that is not a readable regular file, or
#                   an awk failure, exits 2. Fix a hit by testing the exit
#                   status: 0 match, 1 no match, 2 or more die.
#    G-WORKFLOW-POLICY  workflow policy (issue #441) for every
#                   .github/workflows/* file of the export tree; no such
#                   directory, or an empty one, is clean (hueraki ships no
#                   workflow). Comment lines and trailing comments are
#                   ignored. A hit is (a) a pull_request_target trigger;
#                   (b) a runs-on value naming self-hosted, scalar or list
#                   form (GitHub-hosted runners only); (c) a uses: reference
#                   to a remote action whose ref after `@` is not a
#                   40-hex-character commit SHA (a tag or branch pin, or no
#                   ref); local actions (`./...`) pass and a docker://
#                   reference passes only with an @sha256: digest; (d) an
#                   actions/checkout step without `persist-credentials:
#                   false`; (e) any `secrets.` reference. Hits print as
#                   `G-WORKFLOW-POLICY: <file>:<line>` and pass through the
#                   allow-list, exit 1 before make verify; a workflow entry
#                   that is not a readable regular file, or an awk failure,
#                   exits 2.
#    Pattern families: GitHub tokens (ghp_ gho_ ghu_ ghs_ ghr_ github_pat_),
#    Anthropic keys (sk-ant-), OpenAI keys (sk- and sk-proj-, 32 or more
#    characters), AWS access key ids (AKIA or ASIA and 16 upper-case letters
#    or digits), Slack tokens (xoxa- xoxb- xoxp- xoxr- xoxs-) and webhook
#    URLs, Google API keys (AIza and 35 characters), PEM private-key headers
#    and password=, passwd=, secret= style assignments of a quoted or bare
#    literal (without regard to case). Hits never print the matched value
#    and pass through the allow-list below; its entry for
#    crates/hueraki-cli/tests/new_code_invariants.rs allows the known test
#    line there (a variable named secret that holds a path).
#    gitleaks: when it is on PATH it also runs in no-git (directory) mode
#    over the export tree; its result line and exit status are printed and
#    a finding fails the guard (exit 1), any other failure exits 2. When it
#    is not on PATH the tool prints that gitleaks did not run, and the
#    built-in gates alone decide.
# 5b. Identities (issue #434). G-IDENT-EMAIL reports `G-IDENT-EMAIL:
#    <file>:<line>` and fails the export with exit 1 for every e-mail
#    address in the export tree that is not a GitHub noreply address
#    (users.noreply.github.com, or a noreply local part), not on an RFC 2606
#    reserved domain (example.com .org .net and their subdomains, *.example,
#    *.invalid, *.test, *.localhost) and not a configured role address.
#    The role addresses are configuration, not code: the EXPORT_ROLE_IDENTITY
#    variable (addresses separated by blanks or commas) when it is set,
#    else tools/export-identities.txt (or EXPORT_IDENTITIES), a tracked list
#    holding only role addresses. A missing, unreadable or empty role
#    configuration exits 2 before <target-dir> is written.
#    Commit check: `sh tools/export-public.sh --commit <sha>` reads the
#    author and committer e-mail (git log -1 --format=%ae and %ce) of the
#    commit to be pushed and exits 0 only when both are a configured role
#    address; it exits 1 with `G-IDENT-COMMIT: author|committer <address>
#    is not a role identity` for each one that is not, 2 when the commit does
#    not resolve, git fails or the role configuration is missing or empty,
#    and 64 on a missing or extra argument. It writes nothing.
#    The same check reads the full message of <sha> (git log -1 --format=%B)
#    and exits 1 with `G-TRAILER: <commit-message>:<line>: ...` for every
#    line holding a session URL, a `Claude-Session` trailer or an agent
#    sign-off or co-author trailer (Co-Authored-By or Signed-off-by naming
#    an AI agent such as Claude); `Assisted-by` is the only agent trailer
#    allowed. A message that cannot be read or a grep failure exits 2.
#    G-LIC-HISTORY: the same check reads the parents of <sha> (git rev-list
#    --parents -n 1) and exits 1 with `G-LIC-HISTORY: <sha> has <n>
#    parent(s), not a fresh root commit` when it has any; a parent list that
#    cannot be read exits 2.
# 6. `make verify` with the export as working directory.
#
# Exit status:
#   0   ran and clean: build, guard and make verify passed;
#   1   finding: an e-mail address outside the allowed set (G-IDENT-EMAIL)
#       or, with --commit, a non-role author or committer (G-IDENT-COMMIT)
#       or a session link or agent sign-off in the message (G-TRAILER),
#       a session link in the tree or message (G-TRAILER),
#       a tracked path not classified exactly once (G-CLASSIFY),
#       a private path in the export tree (G-TREEPATHS), a second licence
#       file or a missing LICENSE (G-LIC-FILES), an SPDX id that differs
#       or is absent (G-LIC-MATCH), a LICENSE that is not the official
#       text (G-LIC-TEXT), an SPDX id other than FSL-1.1-ALv2 (G-LIC-SPDX),
#       a missing or empty community file, a placeholder in one, or a
#       conduct contact equal to the security channel (G-COMMUNITY),
#       a fail-open idiom in a script, the Makefile or a workflow
#       (G-WORKFLOW-LINT), a workflow breaking the runner, pinning,
#       trigger, checkout or secrets policy (G-WORKFLOW-POLICY),
#       with --commit a commit that has a
#       parent (G-LIC-HISTORY), a guard hit
#       (secret gates and gitleaks included), a bad
#       allow-list entry (G-EXCEPTIONS), a
#       maintainer-only list in the export tree, or make verify failing in
#       the export;
#   2   could not run: a missing tool (git, tar, grep, make), an unreadable
#       list, denylist or allow-list, a names file that is missing, not a
#       regular file, unreadable or holds no name, a commit that does not
#       resolve, not inside a git repository, a non-empty target, git archive
#       or tar failing, a commit message that cannot be read, a public-repo
#       or registered-domains list of G-STRUCTURAL that is missing or
#       unreadable, a role configuration that is missing, unreadable or
#       empty, a scanned file of G-WORKFLOW-LINT or G-WORKFLOW-POLICY that
#       is unreadable, a community file of G-COMMUNITY that is not a
#       readable regular file, or a
#       scanner error (grep, awk or gitleaks);
#   64  usage: wrong argument count or an empty argument.
#
# The tool only reads the source repository: it writes inside <target-dir>
# and a temporary directory, and it contacts no other repository.
set -eu

me=export-public
die() { echo "$me: $1" >&2; exit "${2:-2}"; }

# load_roles <out file>: the role addresses, one per line and lower-case,
# from EXPORT_ROLE_IDENTITY when set, else the identities list. A missing,
# unreadable or empty configuration exits 2.
load_roles() {
  if [ -n "${EXPORT_ROLE_IDENTITY+set}" ]; then
    printf '%s\n' "$EXPORT_ROLE_IDENTITY" | tr ', \t' '\n\n\n' | sed '/^$/d' |
      tr 'A-Z' 'a-z' > "$1" || die "G-IDENT-EMAIL: could not read EXPORT_ROLE_IDENTITY" 2
    [ -s "$1" ] || die "G-IDENT-EMAIL: EXPORT_ROLE_IDENTITY is set but holds no address" 2
  else
    idents=${EXPORT_IDENTITIES:-$(cd "$(dirname "$0")" && pwd)/export-identities.txt}
    [ -f "$idents" ] && [ -r "$idents" ] ||
      die "G-IDENT-EMAIL: role identity list missing or not readable: $idents" 2
    tr -d '\r' < "$idents" | sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//' \
      -e '/^$/d' -e '/^#/d' | tr 'A-Z' 'a-z' > "$1" ||
      die "G-IDENT-EMAIL: role identity list not readable: $idents" 2
    [ -s "$1" ] || die "G-IDENT-EMAIL: role identity list holds no address: $idents" 2
  fi
  if grep -v '^[^@[:space:]][^@[:space:]]*@[^@[:space:]][^@[:space:]]*$' "$1" > /dev/null; then
    die "G-IDENT-EMAIL: role configuration holds a line that is not one e-mail address" 2
  fi
}

# trailer_pats <out file> [signoff]: the G-TRAILER patterns (POSIX ERE,
# matched without regard to case), written at run time; bracket expressions
# keep the source of this file from matching them. With `signoff` the agent
# sign-off/co-author trailers are added (the --commit check only).
trailer_pats() {
  {
    printf '%s\n' 'claude[.]ai/code/session'
    printf '%s\n' 'claude-session[:]'
    if [ "${2:-}" = signoff ]; then
      printf '%s\n' '^[[:space:]]*(co-authored-by|signed-off-by)[[:space:]]*[:].*(claude|anthropic|copilot|chatgpt|openai|gemini|codex|cursor|devin|aider)'
    fi
  } > "$1" || die "G-TRAILER: could not write the trailer patterns" 2
}

# --- commit identity and trailer check (G-IDENT-COMMIT, G-TRAILER) --------
if [ "${1:-}" = --commit ]; then
  [ $# -eq 2 ] && [ -n "$2" ] || die "usage: sh tools/export-public.sh --commit <sha>" 64
  command -v git > /dev/null 2>&1 || die "required tool not on PATH: git" 2
  ctmp=$(mktemp -d) || die "mktemp failed" 2
  trap 'rm -rf "$ctmp"' EXIT
  trap 'exit 2' HUP INT TERM
  load_roles "$ctmp/roles"
  git rev-parse --show-toplevel > /dev/null 2>&1 || die "G-IDENT-COMMIT: not inside a git repository: $(pwd)" 2
  csha=$(git rev-parse --verify --quiet "$2^{commit}" 2>/dev/null) ||
    die "G-IDENT-COMMIT: commit does not resolve: $2" 2
  ae=$(git log -1 --format=%ae "$csha") || die "G-IDENT-COMMIT: git log failed for $csha" 2
  ce=$(git log -1 --format=%ce "$csha") || die "G-IDENT-COMMIT: git log failed for $csha" 2
  git log -1 --format=%B "$csha" > "$ctmp/msg" 2>/dev/null ||
    die "G-TRAILER: could not read the commit message of $csha" 2
  bad=0
  trailer_pats "$ctmp/trailer-patterns" signoff
  if grep -naiE -f "$ctmp/trailer-patterns" "$ctmp/msg" > "$ctmp/trailer.out"; then :; else
    st=$?
    [ "$st" -eq 1 ] || die "G-TRAILER: grep could not run (exit $st)" 2
  fi
  if [ -s "$ctmp/trailer.out" ]; then
    sed -n 's/^\([0-9][0-9]*\):.*/G-TRAILER: <commit-message>:\1: session link or agent sign-off (only Assisted-by is allowed)/p' \
      "$ctmp/trailer.out" >&2
    bad=1
  fi
  # G-LIC-HISTORY: the export commit must be a fresh root commit.
  plist=$(git rev-list --parents -n 1 "$csha" 2>/dev/null) ||
    die "G-LIC-HISTORY: could not read the parents of $csha" 2
  [ -n "$plist" ] || die "G-LIC-HISTORY: could not read the parents of $csha" 2
  # shellcheck disable=SC2086
  np=$(set -- $plist; echo $(($# - 1)))
  if [ "$np" -gt 0 ]; then
    echo "G-LIC-HISTORY: $csha has $np parent(s), not a fresh root commit" >&2
    bad=1
  fi
  for who in author committer; do
    if [ "$who" = author ]; then addr=$ae; else addr=$ce; fi
    low=$(printf '%s' "$addr" | tr 'A-Z' 'a-z')
    if [ -n "$low" ] && grep -qxF -- "$low" "$ctmp/roles"; then :; else
      st=$?
      [ -z "$low" ] || [ "$st" -eq 1 ] || die "G-IDENT-COMMIT: grep could not run (exit $st)" 2
      echo "G-IDENT-COMMIT: $who <$addr> is not a role identity" >&2
      bad=1
    fi
  done
  [ "$bad" = 0 ] || die "refused: commit $csha is not authored and committed by the role identity, has a parent, or its message holds a session link or agent sign-off" 1
  echo "$me: ok: author and committer of $csha are the role identity, it is a root commit, no session link or agent sign-off in its message"
  exit 0
fi

[ $# -ge 2 ] && [ $# -le 3 ] ||
  die "usage: sh tools/export-public.sh <commit> <target-dir> [<private-names-file>] (names default: \$PUBLISH_GUARD_NAMES, \$EXPORT_PRIVATE_NAMES, then \$HOME/.config/publish-guard/names.txt)" 64
commit=$1
target=$2
names=${3:-${PUBLISH_GUARD_NAMES:-${EXPORT_PRIVATE_NAMES:-${HOME:-}/.config/publish-guard/names.txt}}}
[ -n "$commit" ] || die "empty <commit>" 64
[ -n "$target" ] || die "empty <target-dir>" 64

for tool in git tar grep make; do
  command -v "$tool" > /dev/null 2>&1 || die "required tool not on PATH: $tool" 2
done

tools_dir=$(cd "$(dirname "$0")" && pwd)
list=$tools_dir/export-include.txt
[ -f "$list" ] || die "missing list file $list"
public_gitignore=$tools_dir/public.gitignore
[ -f "$public_gitignore" ] || die "missing public ignore file $public_gitignore"
denylist=${EXPORT_DENYLIST:-$tools_dir/export-denylist.txt}
allowlist=${EXPORT_ALLOWLIST:-$tools_dir/export-allowlist.txt}
[ -f "$denylist" ] && [ -r "$denylist" ] || die "denylist not readable: $denylist"
private_list=${EXPORT_PRIVATE_LIST:-$tools_dir/export-private.txt}
public_repos=${EXPORT_PUBLIC_REPOS:-$tools_dir/export-public-repos.txt}
domains=${EXPORT_DOMAINS:-$tools_dir/export-domains.txt}
[ -f "$public_repos" ] && [ -r "$public_repos" ] ||
  die "G-STRUCTURAL: public-repo allow-list missing or not readable: $public_repos" 2
[ -f "$domains" ] && [ -r "$domains" ] ||
  die "G-STRUCTURAL: registered-domains list missing or not readable: $domains" 2

src=$(git rev-parse --show-toplevel 2>/dev/null) ||
  die "not inside a git repository: $(pwd)"
sha=$(git rev-parse --verify --quiet "$commit^{commit}" 2>/dev/null) ||
  die "commit does not resolve: $commit"

if [ -e "$target" ] || [ -L "$target" ]; then
  [ -d "$target" ] || die "target exists and is not a directory: $target"
  [ -z "$(ls -A "$target")" ] || die "target directory is not empty: $target"
fi
[ -e "$names" ] || die "private-names file missing: $names"
[ -f "$names" ] || die "private-names file is not a regular file: $names"
[ -r "$names" ] || die "private-names file not readable: $names"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
trap 'exit 2' HUP INT TERM

# Names: drop blank lines, comment lines and carriage returns; a file left
# with no name exits 2 before anything is written to <target-dir>.
tr -d '\r' < "$names" | sed -e '/^[[:space:]]*$/d' -e '/^[[:space:]]*#/d' > "$tmp/names"
[ -s "$tmp/names" ] || die "private-names file holds no name: $names"
load_roles "$tmp/roles"
tr -d '\r' < "$denylist" | sed -e '/^[[:space:]]*$/d' -e '/^[[:space:]]*#/d' > "$tmp/denylist"
tr -d '\r' < "$public_repos" | sed -e '/^[[:space:]]*$/d' -e '/^[[:space:]]*#/d' > "$tmp/public-repos" ||
  die "G-STRUCTURAL: public-repo allow-list not readable: $public_repos" 2
tr -d '\r' < "$domains" | sed -e '/^[[:space:]]*$/d' -e '/^[[:space:]]*#/d' > "$tmp/domains" ||
  die "G-STRUCTURAL: registered-domains list not readable: $domains" 2

# --- allow-list entries (G-EXCEPTIONS) -------------------------------------
# Exception gates: the ids of the guard gates that record hits.
exception_gates="G-EMAIL G-PATHS G-PRIVDIR G-VOCAB G-IDENT G-IDENT-EMAIL G-STRUCTURAL G-SECRETS-TREE G-SECRETS-MSG G-SECRETS-HIST G-TRAILER G-HIDDEN-UNICODE G-WORKFLOW-LINT G-WORKFLOW-POLICY"
# date_plus <days>: the date <days> after today as YYYY-MM-DD (GNU or BSD).
date_plus() {
  date -d "+$1 days" +%Y-%m-%d 2>/dev/null || date -v "+$1d" +%Y-%m-%d 2>/dev/null
}
# is_date <YYYY-MM-DD>: a real calendar date.
is_date() {
  case "$1" in [0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]) ;; *) return 1 ;; esac
  d=$(date -d "$1" +%Y-%m-%d 2>/dev/null || date -j -f %Y-%m-%d "$1" +%Y-%m-%d 2>/dev/null) || return 1
  [ "$d" = "$1" ]
}
gate_exceptions() { # G-EXCEPTIONS
  [ -f "$allowlist" ] && [ -r "$allowlist" ] ||
    die "G-EXCEPTIONS: allow-list not readable or not a regular file: $allowlist" 2
  today=$(date_plus 0) && maxday=$(date_plus 90) && is_date "$today" && is_date "$maxday" ||
    die "G-EXCEPTIONS: no date tool can compute today plus 90 days" 2
  tr -d '\r' < "$allowlist" > "$tmp/allowlist.raw" ||
    die "G-EXCEPTIONS: allow-list not readable: $allowlist" 2
  : > "$tmp/allowlist"
  : > "$tmp/exceptions"
  ln=0
  while IFS= read -r entry || [ -n "$entry" ]; do
    ln=$((ln + 1))
    trimmed=${entry#"${entry%%[! 	]*}"}
    case "$trimmed" in ''|'#'*) continue ;; esac
    why=
    nf=$(printf '%s\n' "$entry" | awk -F'|' '{ print NF }')
    if [ "$nf" -ne 7 ]; then
      why="malformed: $nf field(s), want 7 (gate|path|pattern|owner|approver|expiry|decision)"
    else
      IFS='|' read -r egate epath epat eowner eappr eexp edec <<EOT
$entry
EOT
      case " $exception_gates " in *" $egate "*) ;; *) why="malformed: gate '$egate' is not a gate id of the guard (never all)" ;; esac
      if [ -z "$why" ]; then
        case "$epath" in
          ''|.|./|/*|*/|*'*'*|*'?'*|*'['*|..|../*|*/..|*/../*) why="malformed: path '$epath' is not one file of the export" ;;
        esac
      fi
      [ -n "$why" ] || [ -n "$epat" ] || why="malformed: empty pattern"
      if [ -z "$why" ]; then
        case "$eowner" in ''|*[!a-z0-9-]*) why="malformed: owner '$eowner' is not a role name" ;; esac
      fi
      if [ -z "$why" ]; then
        case "$eappr" in ''|*[!a-z0-9-]*) why="malformed: approver '$eappr' is not a role name" ;; esac
      fi
      [ -n "$why" ] || [ "$eowner" != "$eappr" ] || why="self-approved: owner equals approver ($eowner)"
      [ -n "$why" ] || is_date "$eexp" || why="malformed: expiry '$eexp' is not a date YYYY-MM-DD"
      if [ -z "$why" ]; then
        if expr "$eexp" \< "$today" > /dev/null; then
          why="expired: expiry $eexp is before today ($today)"
        elif expr "$eexp" \> "$maxday" > /dev/null; then
          why="expiry $eexp is more than 90 days ahead (latest $maxday)"
        fi
      fi
      if [ -z "$why" ]; then
        case "$edec" in ''|*[!A-Za-z0-9._#/-]*) why="no decision id for tier-0 gate $egate" ;; esac
      fi
    fi
    if [ -n "$why" ]; then
      echo "G-EXCEPTIONS: $allowlist:$ln: $why" >> "$tmp/exceptions"
    else
      printf '%s|%s|%s\n' "$egate" "$epath" "$epat" >> "$tmp/allowlist"
    fi
  done < "$tmp/allowlist.raw"
  if [ -s "$tmp/exceptions" ]; then
    cat "$tmp/exceptions" >&2
    die "refused: $(wc -l < "$tmp/exceptions" | tr -d ' ') bad allow-list entr(y/ies); nothing exported" 1
  fi
}
gate_exceptions

# Pathspecs of the list file become the arguments of git archive.
set --
while IFS= read -r line || [ -n "$line" ]; do
  case "$line" in ''|'#'*) continue ;; esac
  set -- "$@" "$line"
done < "$list"
[ $# -gt 0 ] || die "no pathspec in $list"

# --- every tracked path classified exactly once (G-CLASSIFY) --------------
# PUBLIC is the set git archive gives for the include pathspecs; PRIVATE and
# DELETE come from the private list. Runs before <target-dir> is written.
gate_classify() { # G-CLASSIFY
  [ -f "$private_list" ] && [ -r "$private_list" ] ||
    die "G-CLASSIFY: private list missing or not readable: $private_list" 2
  tr -d '\r' < "$private_list" | sed -e '/^[[:space:]]*$/d' -e '/^[[:space:]]*#/d' > "$tmp/private" ||
    die "G-CLASSIFY: private list not readable: $private_list" 2
  (cd "$src" && git -c core.quotepath=off ls-tree -r --name-only "$sha") > "$tmp/tracked" ||
    die "G-CLASSIFY: git ls-tree failed for $sha" 2
  { (cd "$src" && git archive --format=tar "$sha" -- "$@") || echo failed > "$tmp/cls-failed"; } |
    tar -tf - > "$tmp/public.raw" || die "G-CLASSIFY: tar could not list the public set" 2
  [ ! -e "$tmp/cls-failed" ] || die "G-CLASSIFY: git archive failed" 2
  awk -v pub="$tmp/public.raw" -v priv="$tmp/private" '
    BEGIN {
      while ((getline l < pub) > 0) { sub(/^\.\//, "", l); if (l !~ /\/$/) p[l] = 1 }
      n = 0
      while ((getline l < priv) > 0) {
        sub(/^[ \t]+/, "", l); sub(/[ \t]+$/, "", l)
        c = "PRIVATE"
        if (l ~ /^delete /) { c = "DELETE"; sub(/^delete +/, "", l) }
        sub(/\/+$/, "", l)
        if (l == "") continue
        n++; e[n] = l; ec[n] = c
      }
    }
    {
      k = 0; cs = ""
      if ($0 in p) { k++; cs = "PUBLIC" }
      for (i = 1; i <= n; i++)
        if ($0 == e[i] || index($0, e[i] "/") == 1) { k++; cs = cs (cs == "" ? "" : ",") ec[i] }
      if (k == 0) print "G-CLASSIFY: unclassified: " $0
      else if (k > 1) print "G-CLASSIFY: classified more than once (" cs "): " $0
    }' "$tmp/tracked" > "$tmp/classify" || die "G-CLASSIFY: awk could not run" 2
  if [ -s "$tmp/classify" ]; then
    cat "$tmp/classify" >&2
    die "refused: $(wc -l < "$tmp/classify" | tr -d ' ') tracked path(s) not classified exactly once; nothing exported" 1
  fi
}
gate_classify "$@"

mkdir -p "$target"
target=$(cd "$target" && pwd)

echo "$me: source $src, commit $sha"
echo "$me: target $target"
{ (cd "$src" && git archive --format=tar "$sha" -- "$@") || echo failed > "$tmp/archive-failed"; } |
  tar -xf - -C "$target" || die "tar failed"
[ ! -e "$tmp/archive-failed" ] || die "git archive failed"
cp "$public_gitignore" "$target/.gitignore" || die "copy of $public_gitignore failed"
echo "$me: built $(find "$target" -type f | wc -l | tr -d ' ') files"

# --- maintainer-only lists must not ship (G-LISTS) -------------------------
gate_lists() { # G-LISTS
  shipped=$(cd "$target" && find . \( -name export-denylist.txt -o -name export-allowlist.txt -o -name export-private.txt \) -print | sed 's|^\./||')
  if [ -n "$shipped" ]; then
    echo "$shipped" | sed "s/^/G-LISTS: refused: maintainer-only list in the export: /" >&2
    die "refused: the export tree holds a leak-guard list; guard and make verify not run" 1
  fi
}
gate_lists

# --- private paths in the built tree (G-TREEPATHS) --------------------------
# Walks the files present in <target-dir>, whatever the include list says.
gate_treepaths() { # G-TREEPATHS
  (cd "$target" && find . ! -type d -print) > "$tmp/tree" ||
    die "G-TREEPATHS: find could not run" 2
  awk '
    {
      f = $0; sub(/^\.\//, "", f); hit = 0
      m = split(f, c, "/")
      for (i = 1; i <= m; i++)
        if (c[i] == ".claude" || c[i] == ".fleet" || c[i] == ".fleet-worktrees" || c[i] == ".omp") hit = 1
      if (f ~ /^(scripts|docs\/plans|docs\/reports|docs\/history)\//) hit = 1
      if (c[m] == "CLAUDE.md" || c[m] == ".solve.yaml" || c[m] ~ /\.jsonl$/) hit = 1
      if (hit) print "G-TREEPATHS: " f
    }' "$tmp/tree" > "$tmp/treepaths" || die "G-TREEPATHS: awk could not run" 2
  if [ -s "$tmp/treepaths" ]; then
    sort "$tmp/treepaths" >&2
    die "refused: the export tree holds $(wc -l < "$tmp/treepaths" | tr -d ' ') private path(s); guard and make verify not run" 1
  fi
}
gate_treepaths

# --- licence files, SPDX id and text (G-LIC-FILES/MATCH/TEXT/SPDX) ---------
gate_lic_files() { # G-LIC-FILES
  if [ -e "$target/LICENSE" ] && { [ ! -f "$target/LICENSE" ] || [ ! -r "$target/LICENSE" ]; }; then
    die "G-LIC-FILES: LICENSE is not a readable regular file" 2
  fi
  (cd "$target" && find . \( -iname 'licen[cs]e*' -o -iname 'copying*' -o -iname 'unlicense*' \) ! -type d -print) \
    > "$tmp/licfiles" || die "G-LIC-FILES: find could not run" 2
  awk '{ f = $0; sub(/^\.\//, "", f); if (f != "LICENSE") print "G-LIC-FILES: " f }' \
    "$tmp/licfiles" > "$tmp/licbad" || die "G-LIC-FILES: awk could not run" 2
  [ -f "$target/LICENSE" ] || echo "G-LIC-FILES: LICENSE: missing" >> "$tmp/licbad"
  if [ -s "$tmp/licbad" ]; then
    sort "$tmp/licbad" >&2
    die "refused: the export tree must hold exactly one licence text, the root LICENSE; guard and make verify not run" 1
  fi
}
gate_lic_files

gate_lic_match() { # G-LIC-MATCH
  for f in LICENSE Cargo.toml README.md CONTRIBUTING.md; do
    if [ -e "$target/$f" ] && { [ ! -f "$target/$f" ] || [ ! -r "$target/$f" ]; }; then
      die "G-LIC-MATCH: $f is not a readable regular file" 2
    fi
  done
  : > "$tmp/licmatch"
  lic_id=$(awk -v gate=G-LIC-MATCH '
    /^##[[:space:]]+Abbreviation[[:space:]]*$/ { on = 1; next }
    on && /^##/ { exit }
    on && NF { gsub(/^[[:space:]]+|[[:space:]]+$/, ""); print; exit }' "$target/LICENSE") ||
    die "G-LIC-MATCH: awk could not read LICENSE" 2
  if [ -z "$lic_id" ]; then
    echo "G-LIC-MATCH: LICENSE: no SPDX id under '## Abbreviation'" >&2
    die "refused: LICENSE states no SPDX id; guard and make verify not run" 1
  fi
  if [ -f "$target/Cargo.toml" ]; then
    cargo_id=$(awk -v gate=G-LIC-MATCH '
      /^\[/ { ws = ($0 ~ /^\[workspace\.package\][[:space:]]*$/); next }
      ws && /^license[[:space:]]*=/ { v = $0; sub(/^[^=]*=[[:space:]]*"/, "", v); sub(/".*$/, "", v); print v; exit }' \
      "$target/Cargo.toml") || die "G-LIC-MATCH: awk could not read Cargo.toml" 2
  else
    cargo_id=
  fi
  [ "$cargo_id" = "$lic_id" ] ||
    echo "G-LIC-MATCH: Cargo.toml: workspace license '${cargo_id:-<absent>}' differs from LICENSE '$lic_id'" >> "$tmp/licmatch"
  for f in README.md CONTRIBUTING.md; do
    if [ ! -f "$target/$f" ]; then
      echo "G-LIC-MATCH: $f: missing" >> "$tmp/licmatch"
      continue
    fi
    if grep -qF -- "\`$lic_id\`" "$target/$f"; then :; else
      st=$?
      [ "$st" -eq 1 ] || die "G-LIC-MATCH: grep could not run (exit $st)" 2
      echo "G-LIC-MATCH: $f: does not name the SPDX id '$lic_id' of LICENSE" >> "$tmp/licmatch"
    fi
  done
  if [ -s "$tmp/licmatch" ]; then
    cat "$tmp/licmatch" >&2
    die "refused: the SPDX id differs or is absent; guard and make verify not run" 1
  fi
}
gate_lic_match

# G-LIC-TEXT: sha256 of the official FSL-1.1-ALv2 text, normalised and with
# the Notice copyright line masked (see the awk below).
lic_text_sha256=8032a16b3ee417d9e62dffd8b291776427a6ffe23fe52591d23debb2133c709c
gate_lic_text() { # G-LIC-TEXT
  if [ ! -f "$target/LICENSE" ] || [ ! -r "$target/LICENSE" ]; then
    die "G-LIC-TEXT: LICENSE is not a readable regular file" 2
  fi
  if command -v sha256sum > /dev/null 2>&1; then
    sha_cmd=sha256sum
  elif command -v shasum > /dev/null 2>&1; then
    sha_cmd="shasum -a 256"
  else
    die "G-LIC-TEXT: no sha256 tool (sha256sum or shasum -a 256) on PATH" 2
  fi
  awk -v gate=G-LIC-TEXT '
    { sub(/\r$/, ""); sub(/[ \t]+$/, "") }
    /^##[ \t]/ { notice = ($0 ~ /^##[ \t]+Notice$/) }
    notice && !m && /^Copyright[ \t]/ { print "Copyright <masked>"; m = 1; next }
    { print }' "$target/LICENSE" > "$tmp/licnorm" ||
    die "G-LIC-TEXT: awk could not normalise LICENSE" 2
  lic_sum=$($sha_cmd < "$tmp/licnorm") || die "G-LIC-TEXT: $sha_cmd could not run" 2
  lic_sum=${lic_sum%% *}
  [ -n "$lic_sum" ] || die "G-LIC-TEXT: $sha_cmd printed no hash" 2
  if [ "$lic_sum" != "$lic_text_sha256" ]; then
    echo "G-LIC-TEXT: LICENSE: not the official FSL-1.1-ALv2 text (normalised sha256 $lic_sum, want $lic_text_sha256)" >&2
    die "refused: LICENSE differs from the official licence text; guard and make verify not run" 1
  fi
}
gate_lic_text

gate_lic_spdx() { # G-LIC-SPDX
  # The patterns are written so that this file does not match them itself.
  if (cd "$target" && grep -rnIE -e 'SPDX-License-Identifie[r]' \
    -e '^[[:space:]]*license[[:space:]]*=[[:space:]]*"' -e 'FSL-1[.]1-' .) > "$tmp/spdx.out"; then :; else
    st=$?
    [ "$st" -eq 1 ] || die "G-LIC-SPDX: grep could not run (exit $st)" 2
  fi
  awk -v gate=G-LIC-SPDX -v want=FSL-1.1-ALv2 '
    function chk(id) { sub(/[.,;:]+$/, "", id); if (id != "" && id != want) bad = 1 }
    {
      if (!match($0, /^\.\/[^:]*:[0-9]+:/)) next
      loc = substr($0, 3, RLENGTH - 3); c = substr($0, RLENGTH + 1); bad = 0
      if (match(c, /SPDX-License-Identifie[r]:/)) {
        e = substr(c, RSTART + RLENGTH)
        sub(/(\*\/|-->).*$/, "", e)
        n = split(e, t, /[[:space:]()]+/)
        for (i = 1; i <= n; i++) if (t[i] != "AND" && t[i] != "OR" && t[i] != "WITH") chk(t[i])
      }
      if (c ~ /^[[:space:]]*license[[:space:]]*=[[:space:]]*"/) {
        v = c; sub(/^[^"]*"/, "", v); sub(/".*$/, "", v); chk(v)
      }
      r = c
      while (match(r, /FSL-1[.]1-[A-Za-z0-9.+-]+/)) { chk(substr(r, RSTART, RLENGTH)); r = substr(r, RSTART + RLENGTH) }
      if (bad) print "G-LIC-SPDX: " loc
    }' "$tmp/spdx.out" > "$tmp/spdxbad" || die "G-LIC-SPDX: awk could not run" 2
  if [ -s "$tmp/spdxbad" ]; then
    sort "$tmp/spdxbad" >&2
    die "refused: an SPDX id other than FSL-1.1-ALv2 is in the export tree; guard and make verify not run" 1
  fi
}
gate_lic_spdx

# --- community files (G-COMMUNITY) -----------------------------------------
gate_community() { # G-COMMUNITY
  : > "$tmp/community"
  for f in README.md LICENSE SECURITY.md CONTRIBUTING.md CODE_OF_CONDUCT.md \
    .github/ISSUE_TEMPLATE/bug.yml .github/ISSUE_TEMPLATE/config.yml; do
    if [ ! -e "$target/$f" ] && [ ! -L "$target/$f" ]; then
      echo "G-COMMUNITY: $f: missing" >> "$tmp/community"
      continue
    fi
    if [ -L "$target/$f" ] || [ ! -f "$target/$f" ] || [ ! -r "$target/$f" ]; then
      die "G-COMMUNITY: $f is not a readable regular file" 2
    fi
    [ -s "$target/$f" ] || echo "G-COMMUNITY: $f: missing" >> "$tmp/community"
  done
  # Placeholders: TODO, [INSERT, @example, or <word ...>. In the Markdown
  # files, fenced code blocks and inline backtick spans are not scanned.
  for f in SECURITY.md CONTRIBUTING.md CODE_OF_CONDUCT.md README.md \
    .github/ISSUE_TEMPLATE/bug.yml .github/ISSUE_TEMPLATE/config.yml; do
    [ -s "$target/$f" ] || continue
    case $f in *.md) md=1 ;; *) md=0 ;; esac
    awk -v gate=G-COMMUNITY -v f="$f" -v md="$md" '
      md && /^[ \t]*(```|~~~)/ { fence = !fence; next }
      md && fence { next }
      {
        l = $0
        if (md) gsub(/`[^`]*`/, "", l)
        if (l ~ /(^|[^A-Za-z0-9_])TODO([^A-Za-z0-9_]|$)/ || index(l, "[INSERT") ||
          index(l, "@example") || l ~ /<[A-Za-z][A-Za-z0-9 _.-]*>/)
          print "G-COMMUNITY: " f ":" NR
      }' "$target/$f" >> "$tmp/community" || die "G-COMMUNITY: awk could not run" 2
  done
  # The conduct contact must not be the security reporting channel.
  for f in CODE_OF_CONDUCT.md SECURITY.md; do
    if [ -s "$target/$f" ]; then
      awk -v gate=G-COMMUNITY '{
        l = $0
        while (match(l, /[A-Za-z][A-Za-z0-9+.-]*:\/\/[^][ \t<>()"`]+|[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]+/)) {
          v = substr(l, RSTART, RLENGTH); sub(/[.,;:]+$/, "", v); print tolower(v)
          l = substr(l, RSTART + RLENGTH)
        }
      }' "$target/$f" > "$tmp/contacts.$(basename "$f" .md)" || die "G-COMMUNITY: awk could not run" 2
    else
      : > "$tmp/contacts.$(basename "$f" .md)"
    fi
  done
  if [ -s "$tmp/contacts.CODE_OF_CONDUCT" ] && [ -s "$tmp/contacts.SECURITY" ]; then
    awk -v gate=G-COMMUNITY 'NR == FNR { sec[$0] = 1; next }
      ($0 in sec) && !seen[$0]++ { print "G-COMMUNITY: CODE_OF_CONDUCT.md: contact " $0 " is the security reporting channel of SECURITY.md" }' \
      "$tmp/contacts.SECURITY" "$tmp/contacts.CODE_OF_CONDUCT" >> "$tmp/community" ||
      die "G-COMMUNITY: awk could not run" 2
  fi
  if [ -s "$tmp/community" ]; then
    cat "$tmp/community" >&2
    die "refused: a community file is missing, holds a placeholder or shares the security channel; guard and make verify not run" 1
  fi
}
gate_community

# --- leak guard -----------------------------------------------------------
# Raw hits are `file:line<TAB>gate-id`; the allow-list filter formats them.
raw=$tmp/raw
hits=$tmp/hits
: > "$raw"
: > "$hits"
tab=$(printf '\t')
# grep_tree <gate-id> <grep options...>: grep over the export into
# $tmp/grep.out. Exit 1 (no match) is clean; 2 or more exits 2.
grep_tree() {
  g=$1
  shift
  if (cd "$target" && grep "$@" .) > "$tmp/grep.out"; then :; else
    st=$?
    [ "$st" -eq 1 ] || die "$g: grep could not run (exit $st)" 2
  fi
}
record() { # <gate-id> < $tmp/grep.out lines
  sed -n 's/^\.\/\([^:]*:[0-9][0-9]*\):.*/\1/p' | sed "s/\$/$tab$1/" >> "$raw"
}

gate_email() { # G-EMAIL
  email=$(cd "$src" && git config user.email || :)
  if [ -n "$email" ]; then
    grep_tree G-EMAIL -rnaF -e "$email"
    record G-EMAIL < "$tmp/grep.out"
  else
    echo "$me: guard: user.email is empty in the source repository, G-EMAIL skipped"
  fi
}
gate_paths() { # G-PATHS
  grep_tree G-PATHS -rnaE -e '/(home|Users)/[A-Za-z0-9._-]+/'
  record G-PATHS < "$tmp/grep.out"
  home=${HOME:-}
  case "$home" in
    ''|/) echo "$me: guard: HOME is empty, HOME value check skipped" ;;
    *)
      grep_tree G-PATHS -rnaF -e "$home"
      record G-PATHS < "$tmp/grep.out"
      ;;
  esac
  grep_tree G-PATHS -rnoaE -e '~/[A-Za-z0-9._-]+/'
  if grep -vE ':~/\.(cargo|omp|claude)/$' "$tmp/grep.out" > "$tmp/grep.kept"; then :; else
    st=$?
    [ "$st" -eq 1 ] || die "G-PATHS: grep could not run (exit $st)" 2
  fi
  record G-PATHS < "$tmp/grep.kept"
}
gate_privdir() { # G-PRIVDIR
  grep_tree G-PRIVDIR -rnaF -e "$(printf '.%s/' fleet)"
  record G-PRIVDIR < "$tmp/grep.out"
}
gate_vocab() { # G-VOCAB
  if [ -s "$tmp/denylist" ]; then
    grep_tree G-VOCAB -rnaiF -f "$tmp/denylist"
    record G-VOCAB < "$tmp/grep.out"
  else
    echo "$me: guard: denylist holds no word, G-VOCAB skipped"
  fi
}
gate_ident() { # G-IDENT
  grep_tree G-IDENT -rnaiF -f "$tmp/names"
  record G-IDENT < "$tmp/grep.out"
}
# awk_keep <gate-id> is defined below; G-IDENT-EMAIL uses it too.
gate_ident_email() { # G-IDENT-EMAIL
  # Every address must be a GitHub noreply address, on an RFC 2606
  # reserved domain, or a configured role address.
  grep_tree G-IDENT-EMAIL -rnoaE -e '[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+([.][A-Za-z0-9-]+)*[.][A-Za-z]{2,}'
  awk_keep G-IDENT-EMAIL -v roles="$tmp/roles" '
    BEGIN { while ((getline l < roles) > 0) role[l] = 1 }
    {
      a = $0; sub(/^[.]\/[^:]*:[0-9]+:/, "", a); a = tolower(a)
      if (a in role) next
      at = index(a, "@"); local = substr(a, 1, at - 1); d = substr(a, at + 1)
      if (local ~ /^no-?reply$/ || d == "users.noreply.github.com") next
      if (d ~ /(^|[.])example[.](com|org|net)$/) next
      if (d ~ /(^|[.])(example|invalid|test|localhost)$/) next
      print
    }'
  record G-IDENT-EMAIL < "$tmp/grep.kept"
}
# awk_keep <gate-id> <awk program> <awk args...>: filter $tmp/grep.out into
# $tmp/grep.kept; an awk failure exits 2.
awk_keep() {
  g=$1
  shift
  awk "$@" "$tmp/grep.out" > "$tmp/grep.kept" || die "$g: awk could not run" 2
}
gate_structural() { # G-STRUCTURAL
  # GitHub URLs: an owner of the public-repo list with an unlisted repo, or
  # a repo named in the private-names file.
  grep_tree G-STRUCTURAL -rnoaE -e 'github[.]com/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+'
  awk_keep G-STRUCTURAL -v repos="$tmp/public-repos" -v names="$tmp/names" '
    BEGIN {
      while ((getline l < repos) > 0) {
        gsub(/^[ \t]+|[ \t]+$/, "", l); l = tolower(l)
        split(l, p, "/"); org[p[1]] = 1; pub[l] = 1
      }
      while ((getline l < names) > 0) {
        gsub(/^[ \t]+|[ \t]+$/, "", l); priv[tolower(l)] = 1
      }
    }
    {
      u = $0; sub(/^.*github[.]com\//, "", u); u = tolower(u)
      split(u, p, "/"); r = p[2]; sub(/[.]+$/, "", r); sub(/[.]git$/, "", r)
      if (r in priv || ((p[1] in org) && !((p[1] "/" r) in pub))) print
    }'
  record G-STRUCTURAL < "$tmp/grep.kept"
  # File-scheme URLs and absolute local paths as link targets.
  grep_tree G-STRUCTURAL -rnaiE -e 'file[:]/' -e '[]][(][[:space:]]*(/|file:)' -e '<file[:]' -e 'href=["'"'"']?(/|file:)'
  record G-STRUCTURAL < "$tmp/grep.out"
  # URLs to private hosts: private name suffixes, RFC1918 and loopback IPs.
  grep_tree G-STRUCTURAL -rnaiE \
    -e '[a-z][a-z0-9+.-]*://([^/@[:space:]]*@)?[a-z0-9.-]+[.](local|lan|internal|home[.]arpa|corp)([:/?#"'"'"'<>)[:space:]]|$)' \
    -e '[a-z][a-z0-9+.-]*://([^/@[:space:]]*@)?(10|127)[.][0-9]+[.][0-9]+[.][0-9]+' \
    -e '[a-z][a-z0-9+.-]*://([^/@[:space:]]*@)?192[.]168[.][0-9]+[.][0-9]+' \
    -e '[a-z][a-z0-9+.-]*://([^/@[:space:]]*@)?172[.](1[6-9]|2[0-9]|3[01])[.][0-9]+[.][0-9]+'
  record G-STRUCTURAL < "$tmp/grep.out"
  # Email domains not on the registered-domains list.
  grep_tree G-STRUCTURAL -rnoaE -e '[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+([.][A-Za-z0-9-]+)*[.][A-Za-z]{2,}'
  awk_keep G-STRUCTURAL -v doms="$tmp/domains" '
    BEGIN {
      while ((getline l < doms) > 0) { gsub(/^[ \t]+|[ \t]+$/, "", l); reg[tolower(l)] = 1 }
      reg["example.com"] = 1; reg["example.org"] = 1; reg["example.net"] = 1
      reg["example"] = 1; reg["invalid"] = 1; reg["test"] = 1; reg["localhost"] = 1
    }
    {
      a = $0; sub(/^[.]\/[^:]*:[0-9]+:/, "", a); a = tolower(a)
      at = index(a, "@"); local = substr(a, 1, at - 1); d = substr(a, at + 1)
      if (local ~ /^(no-?reply|[0-9]+[+][^@]*)$/ || d ~ /(^|[.])noreply[.]/) next
      while (d != "") {
        if (d in reg) next
        i = index(d, "."); if (i == 0) break
        d = substr(d, i + 1)
      }
      print
    }'
  record G-STRUCTURAL < "$tmp/grep.kept"
}

# --- secret scan (G-SECRETS-TREE, G-SECRETS-MSG, G-SECRETS-HIST) ----------
# The patterns are written at run time; bracket expressions keep the source
# of this file from matching them.
secret_pats=$tmp/secret-patterns
secret_assign=$tmp/secret-assign-patterns
{
  printf '%s\n' '(^|[^A-Za-z0-9_])gh[pousr]_[A-Za-z0-9]{30,}'
  printf '%s\n' 'github_pat_[A-Za-z0-9_]{22,}'
  printf '%s\n' '(^|[^A-Za-z0-9_-])sk-ant-[A-Za-z0-9_-]{20,}'
  printf '%s\n' '(^|[^A-Za-z0-9_-])sk-(proj-)?[A-Za-z0-9_-]{32,}'
  printf '%s\n' '(^|[^A-Za-z0-9])(AKIA|ASIA)[0-9A-Z]{16}([^0-9A-Za-z]|$)'
  printf '%s\n' '(^|[^A-Za-z0-9_])xox[abprs]-[0-9A-Za-z-]{10,}'
  printf '%s\n' 'hooks[.]slack[.]com/services/T[0-9A-Z]{6,}/B[0-9A-Z]{6,}/[0-9A-Za-z]{16,}'
  printf '%s\n' 'AIza[0-9A-Za-z_-]{35}'
  printf '%s\n' '-----BEGIN ([A-Z0-9]+ )*PRIVATE KEY-----'
} > "$secret_pats"
printf '%s\n' "(password|passwd|secret)[a-z_]*[[:space:]]*=[[:space:]]*(\"[^\"[:space:]]{4,}\"|'[^'[:space:]]{4,}'|[A-Za-z0-9_./+-]{6,})" > "$secret_assign"
# grep_secrets <gate-id> <dir>: both pattern sets over every file of <dir>,
# hits recorded as file:line only.
grep_secrets() {
  for opts in -rnaE -rnaiE; do
    pf=$secret_pats
    [ "$opts" = -rnaE ] || pf=$secret_assign
    if (cd "$2" && grep "$opts" -f "$pf" .) > "$tmp/grep.out"; then :; else
      st=$?
      [ "$st" -eq 1 ] || die "$1: grep could not run (exit $st)" 2
    fi
    record "$1" < "$tmp/grep.out"
  done
}
gate_secrets_tree() { # G-SECRETS-TREE
  grep_secrets G-SECRETS-TREE "$target"
}
gate_secrets_hist() { # G-SECRETS-HIST
  grep_secrets G-SECRETS-HIST "$tmp/hist"
}
gate_secrets_msg() { # G-SECRETS-MSG
  (cd "$src" && git log -1 --format=%B "$sha") > "$tmp/msg" ||
    die "G-SECRETS-MSG: could not read the commit message of $sha" 2
  for opts in -naE -naiE; do
    pf=$secret_pats
    [ "$opts" = -naE ] || pf=$secret_assign
    if grep "$opts" -f "$pf" "$tmp/msg" > "$tmp/grep.out"; then :; else
      st=$?
      [ "$st" -eq 1 ] || die "G-SECRETS-MSG: grep could not run (exit $st)" 2
    fi
    sed -n 's/^\([0-9][0-9]*\):.*/<commit-message>:\1/p' "$tmp/grep.out" | sed "s/\$/${tab}G-SECRETS-MSG/" >> "$raw"
  done
}
# --- session links in the tree and the message (G-TRAILER) ----------------
trailer_tree_pats=$tmp/trailer-patterns
trailer_pats "$trailer_tree_pats"
gate_trailer() { # G-TRAILER
  grep_tree G-TRAILER -rnaiE -f "$trailer_tree_pats"
  record G-TRAILER < "$tmp/grep.out"
  [ -f "$tmp/msg" ] || (cd "$src" && git log -1 --format=%B "$sha") > "$tmp/msg" ||
    die "G-TRAILER: could not read the commit message of $sha" 2
  if grep -naiE -f "$trailer_tree_pats" "$tmp/msg" > "$tmp/grep.out"; then :; else
    st=$?
    [ "$st" -eq 1 ] || die "G-TRAILER: grep could not run (exit $st)" 2
  fi
  sed -n 's/^\([0-9][0-9]*\):.*/<commit-message>:\1/p' "$tmp/grep.out" | sed "s/\$/${tab}G-TRAILER/" >> "$raw"
}
# --- hidden characters in the tree (G-HIDDEN-UNICODE) ---------------------
# One pattern per line, the UTF-8 bytes built with printf octal escapes:
# U+200B..U+200F, U+202A..U+202E, U+2066..U+2069, U+FEFF (refused
# everywhere, a leading BOM too).
hidden_pats=$tmp/hidden-patterns
{
  for b in 213 214 215 216 217 252 253 254 255 256; do printf "\\342\\200\\$b\\n"; done &&
    for b in 246 247 250 251; do printf "\\342\\201\\$b\\n"; done &&
    printf '\357\273\277\n'
} > "$hidden_pats" || die "G-HIDDEN-UNICODE: printf could not write the patterns" 2
[ "$(wc -l < "$hidden_pats" | tr -d ' ')" = 15 ] || die "G-HIDDEN-UNICODE: printf could not write the patterns" 2
gate_hidden_unicode() { # G-HIDDEN-UNICODE
  if (cd "$target" && LC_ALL=C grep -rnIF -f "$hidden_pats" .) > "$tmp/grep.out"; then :; else
    st=$?
    [ "$st" -eq 1 ] || die "G-HIDDEN-UNICODE: grep could not run (exit $st)" 2
  fi
  LC_ALL=C sed -n 's/^\.\/\([^:]*:[0-9][0-9]*\):.*/\1/p' "$tmp/grep.out" | sed "s/\$/${tab}G-HIDDEN-UNICODE/" >> "$raw"
}
# --- fail-open idioms in scripts and workflows (G-WORKFLOW-LINT) -----------
# The regexes use bracket expressions so that this file does not match them.
gate_workflow_lint() { # G-WORKFLOW-LINT
  : > "$tmp/wflist"
  for f in "$target"/tools/*.sh "$target"/Makefile "$target"/.github/workflows/*; do
    [ -e "$f" ] || [ -L "$f" ] || continue
    rel=${f#"$target"/}
    [ -f "$f" ] && [ -r "$f" ] || die "G-WORKFLOW-LINT: $rel is not a readable regular file" 2
    printf '%s\n' "$rel" >> "$tmp/wflist"
  done
  [ -s "$tmp/wflist" ] || return 0
  : > "$tmp/wflint"
  # File names hold no newline (they come from the export tree of git).
  while IFS= read -r rel; do
  (cd "$target" && awk -v gate=G-WORKFLOW-LINT -v tab="$tab" '
    FNR == 1 { pend = 0 }
    {
      l = $0
      if (l ~ /^[[:space:]]*#/) next
      hit = 0
      if (l ~ /(^|[;&|({[:space:]])[!][[:space:]]+(git[[:space:]]+)?gre[p]([[:space:]]|$)/) hit = 1
      if (l ~ /(^|[^A-Za-z0-9_-])(gre[p]|r[g]|scan[A-Za-z0-9_-]*)([[:space:]]|$)/ &&
          l ~ /[|][|][[:space:]]*(tru[e]|:)([[:space:];)}`]|$)/) hit = 1
      if (l ~ /(comman[d][[:space:]]+-v|(^|[^A-Za-z0-9_-])whic[h])[[:space:]]/ &&
          l ~ /[|][|][[:space:]]*[{]?[[:space:]]*(exi[t][[:space:]]+0|retur[n][[:space:]]+0|continu[e]|tru[e]|:)([[:space:];)}`]|$)/) hit = 1
      if (pend && FNR - pend <= 3 && l ~ /(^|[[:space:];])(exi[t][[:space:]]+0|retur[n][[:space:]]+0|continu[e])([[:space:];]|$)/) {
        print FILENAME ":" pline tab gate; pend = 0
      }
      if (l ~ /i[f][[:space:]]+[!][[:space:]]*(comman[d][[:space:]]+-v|whic[h])[[:space:]]/) { pend = FNR; pline = FNR }
      if (hit) print FILENAME ":" FNR tab gate
    }' "$rel") >> "$tmp/wflint" || die "G-WORKFLOW-LINT: awk could not run on $rel" 2
  done < "$tmp/wflist"
  cat "$tmp/wflint" >> "$raw"
}

# --- workflow policy (G-WORKFLOW-POLICY) ------------------------------------
# Every .github/workflows/* file of the export tree. No workflow directory,
# or an empty one, is clean. The regexes use bracket expressions so that
# this file does not match them.
gate_workflow_policy() { # G-WORKFLOW-POLICY
  : > "$tmp/wplist"
  for f in "$target"/.github/workflows/*; do
    [ -e "$f" ] || [ -L "$f" ] || continue
    rel=${f#"$target"/}
    [ -f "$f" ] && [ -r "$f" ] || die "G-WORKFLOW-POLICY: $rel is not a readable regular file" 2
    printf '%s\n' "$rel" >> "$tmp/wplist"
  done
  [ -s "$tmp/wplist" ] || return 0
  : > "$tmp/wpolicy"
  while IFS= read -r rel; do
  (cd "$target" && awk -v gate=G-WORKFLOW-POLICY -v tab="$tab" '
    function hex(s, n) { return length(s) == n && s ~ /^[0-9a-f]+$/ }
    function flush() { if (ins && sck && !spc) print FILENAME ":" sck tab gate; ins = 0; sck = 0; spc = 0 }
    {
      l = $0
      if (l ~ /^[[:space:]]*#/ || l ~ /^[[:space:]]*$/) next
      sub(/[[:space:]]+#.*$/, "", l)
      ind = match(l, /[^ ]/) - 1
      if (ins && ind <= insd) flush()
      if (ron && ind <= rind) ron = 0
      if (!ins && l ~ /^[[:space:]]*-([[:space:]]|$)/) { ins = 1; insd = ind; sck = 0; spc = 0 }
      hit = 0
      if (l ~ /pull_request_targe[t]/) hit = 1
      if (l ~ /(^|[[:space:]-])runs-o[n]:/) {
        v = l; sub(/^.*runs-o[n]:[[:space:]]*/, "", v)
        if (v == "") { ron = 1; rind = ind } else if (v ~ /self-hoste[d]/) hit = 1
      } else if (ron && l ~ /self-hoste[d]/) hit = 1
      if (l ~ /(^|[[:space:]{,\042\047-])use[s][\042\047]?:[[:space:]]*[^[:space:]]/) {
        v = l; sub(/^.*use[s][\042\047]?:[[:space:]]*/, "", v); gsub(/[\042\047]/, "", v); sub(/[[:space:]},].*$/, "", v)
        if (v ~ /^[.][.]?\//) {
        } else if (v ~ /^docke[r]:\/\//) {
          d = v; if (sub(/^.*@sha256:/, "", d) == 0 || !hex(d, 64)) hit = 1
        } else {
          r = v; if (sub(/^.*@/, "", r) == 0 || !hex(r, 40)) hit = 1
        }
        if (v ~ /^actions\/checkou[t]@/) { if (!ins) { ins = 1; insd = ind - 2 } sck = FNR }
      }
      if (l ~ /persist-credential[s]:[[:space:]]*[\042\047]?fals[e]/) spc = 1
      if (l ~ /secret[s][[:space:]]*[.[]/) hit = 1
      if (hit) print FILENAME ":" FNR tab gate
    }
    END { flush() }' "$rel") >> "$tmp/wpolicy" || die "G-WORKFLOW-POLICY: awk could not run on $rel" 2
  done < "$tmp/wplist"
  cat "$tmp/wpolicy" >> "$raw"
}

# The commit's content as archived, for G-SECRETS-HIST.
mkdir "$tmp/hist"
{ (cd "$src" && git archive --format=tar "$sha" -- "$@") || echo failed > "$tmp/hist-failed"; } |
  tar -xf - -C "$tmp/hist" || die "G-SECRETS-HIST: tar failed" 2
[ ! -e "$tmp/hist-failed" ] || die "G-SECRETS-HIST: git archive failed" 2

gate_email
gate_paths
gate_privdir
gate_vocab
gate_ident
gate_ident_email
gate_structural
gate_secrets_tree
gate_secrets_msg
gate_secrets_hist
gate_trailer
gate_hidden_unicode
gate_workflow_lint
gate_workflow_policy

# gitleaks, when installed: no-git (directory) mode over the export tree.
gitleaks_found=0
if command -v gitleaks > /dev/null 2>&1; then
  if gitleaks detect --no-git --no-banner --redact --config "$tools_dir/gitleaks.toml" --source "$target" > "$tmp/gitleaks.out" 2>&1; then gst=0; else gst=$?; fi
  # Display only: awk prints the last summary line, or nothing.
  glsum=$(awk 'tolower($0) ~ /leaks found|no leaks/ { l = $0 } END { print l }' "$tmp/gitleaks.out") ||
    die "G-SECRETS-TREE: awk could not read the gitleaks output" 2
  echo "$me: gitleaks: $glsum (exit $gst)"
  case "$gst" in
    0) ;;
    1) gitleaks_found=1 ;;
    *) die "G-SECRETS-TREE: gitleaks could not run (exit $gst)" 2 ;;
  esac
else
  echo "$me: guard: gitleaks is not on PATH, gitleaks did not run (the built-in secret gates decide)"
fi
# grep.out may hold hit lines; remove it so the allow-list stage starts clean.
rm -f "$tmp/grep.out" "$tmp/grep.kept"

# Allow-list: drop a hit when its gate equals gate, its file equals path
# and its line contains pattern (entries checked by G-EXCEPTIONS).
allowed() { # <file> <line number> <gate-id>
  [ -s "$tmp/allowlist" ] || return 1
  while IFS='|' read -r agate apath apat || [ -n "$agate" ]; do
    [ "$agate" = "$3" ] || continue
    [ "$apath" = "$1" ] || continue
    afile=$target/$1
    [ "$1" != "<commit-message>" ] || afile=$tmp/msg
    sed -n "${2}p" "$afile" | grep -qF -- "$apat" && return 0
  done < "$tmp/allowlist"
  return 1
}
dropped=0
sort -u "$raw" | while IFS="$tab" read -r loc class; do
  f=${loc%:*}
  n=${loc##*:}
  if allowed "$f" "$n" "$class"; then
    echo "$loc" >> "$tmp/dropped"
  else
    echo "$class: $loc" >> "$hits"
  fi
done
[ ! -s "$tmp/dropped" ] || dropped=$(sort -u "$tmp/dropped" | wc -l | tr -d ' ')
[ "$dropped" = 0 ] || echo "$me: guard: $dropped line(s) dropped by the allow-list"

[ "$gitleaks_found" = 0 ] || echo "G-SECRETS-TREE: gitleaks: finding(s) in the export tree" >> "$hits"
if [ -s "$hits" ]; then
  sort -u "$hits" >&2
  die "guard failed: $(sort -u "$hits" | wc -l | tr -d ' ') offending line(s); make verify not run" 1
fi
echo "$me: guard passed"

# --- make verify inside the export ----------------------------------------
# EXPORT_PUBLIC_NESTED tells tools/export-public-selftest.sh of the export
# not to start another export.
echo "$me: running make verify in $target"
(cd "$target" && env -u RUSTC_WRAPPER -u CARGO_BUILD_RUSTC_WRAPPER -u CARGO_BUILD_JOBS EXPORT_PUBLIC_NESTED=1 make verify) ||
  die "make verify failed in the export" 1
echo "$me: ok: build, guard and make verify passed for $sha"
