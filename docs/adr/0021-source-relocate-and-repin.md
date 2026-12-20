---
id: "0021"
title: "Source repair: source repin (bulk and single alias) and the rewrite form of a proposal"
status: proposed
created: 2026-12-11
updated: 2026-12-16
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0021: source repin (bulk and single alias) and the rewrite form of a proposal

## Context

ADR-0013 pins a markdown source to the digest of the lines it cites.
`raki drift-snapshot` reads those lines. A pinned file that was moved or
renamed is `is missing under the source root`, exit 66, and a pinned file
whose cited lines were edited is a drift event, exit 1. Both are loud, and
neither has a repair path: the operator edits the `source` line by hand.

ADR-0015 says that a spec file is written by `raki apply` of an approved
proposal and by nothing else. A proposal of ADR-0015 can only add text: its
candidate is the spec followed by the fragment. A repair of a `source` line
changes text that is already in the spec, so it does not fit that form
(issue #187).

This ADR extends ADR-0013 and ADR-0015. It changes neither: the texts of
both stay as they are.

## Decision

### 1. Two commands that only read the spec

`raki source repin SPEC [--source-root DIR] [--write [--store DIR]]`
finds the new path of every pinned markdown source whose file is missing.
`raki source repin ALIAS --spec SPEC [--source-root DIR] [--store DIR]`
computes the new digest of the cited lines of one pinned markdown source.

Neither command writes the spec file. `relocate` without `--write` writes
nothing at all. `relocate --write` and `repin` store one pending proposal
under `store.lock` (ADR-0012), and the spec is written by `raki apply`
after `raki approve`, with every gate of ADR-0015.

The source root is resolved by the rule of ADR-0013 section 5, and a file
is read with the confinement of ADR-0013 section 4.

### 2. How relocate finds a file

A source is looked at only when it is a markdown source with a `hash`
clause and its path does not exist under the source root. For each one the
candidates are the files `git ls-files` lists under the source root. A
candidate matches when its lines `A..B`, the line range of the source, have
the pinned digest (the digest of `raki source-hash`).

- One match: the source is relocatable to that path, relative to the source
  root.
- No match, or several: the call fails with exit 66 and names the alias,
  and for several matches every candidate. raki does not choose. With
  `--write` no proposal is stored for the call.

An untracked file is never a candidate: a stray copy in the working tree
must not become the cited evidence. `git` is started with `GIT_DIR`,
`GIT_WORK_TREE` and `GIT_INDEX_FILE` removed from the environment, and
through no shell.

The file name plays no part. The pin is the identity of the cited lines, so
a renamed file is found, and a file with the old name and other content is
not.

### 3. The rewrite form of a proposal

A proposal of a source repair has the four files of ADR-0015 section 3,
with two differences:

- The proposal record ends with one more line, `rewrite: source-lines`. It
  comes after every line of ADR-0015. A record without it is a proposal of
  ADR-0015 and is read, approved and applied as before; no key of that
  record changed.
- `proposals/ID.fragment` holds the edits instead of spec text, one per
  line, in the order of the spec:
  - `path ALIAS NEW-PATH`: replace the path string of the `markdown("...")`
    call in the `source ALIAS = ...` line.
  - `hash ALIAS NEW-DIGEST`: replace the 16 hex digits of the `hash` clause
    of that line.

`fragment-sha256` is the digest of the edits file, `candidate-sha256` the
digest of the candidate text, `verdict` is `ok` and there is no `conflict`
line: an edit of a path or of a pin changes no claim.

The candidate text is the spec with the named byte ranges replaced. Before
a proposal is stored, the candidate is parsed and its markdown sources are
compared with those of the spec: they must be equal except for the edited
field of the edited aliases. A candidate that fails this is not stored.

### 4. Approve and apply

`raki approve` is unchanged: it reads the record, requires the spec to
have the recorded version, and writes the approval record.

`raki apply` is the one place that changed. For a record with the
`rewrite` line it builds the candidate from the spec bytes and the edits
file instead of appending the fragment. Everything else is the path of
ADR-0015 section 6: the state must be approved, the token must match, the
spec must have the recorded version (else exit 76 and the proposal is not
consumed), the edits file must have the recorded digest, the candidate
must have the recorded digest, the write is one rename under the lock, and
the applied record makes a second `apply` exit 77.

A build of raki older than this ADR reads a record with the `rewrite`
line as malformed, exit 65, and writes nothing.

### 5. Arguments and exit codes

Both commands take their flags in any position; a flag takes its value as
the next argument. There is no `--format`: the output is text. `--help`
prints the help text and exits 0 before anything is read.

| Exit | Meaning |
|---|---|
| 0 | Nothing to repair, a printed relocation, or a stored proposal. |
| 64 | Usage error; stdout is empty. |
| 65 | The spec does not parse; `repin`: the alias is not a pinned markdown source of the spec, or the line range is not in the file. |
| 66 | The spec, the source root or the list of tracked files cannot be read; `relocate`: no match or several; `repin`: the file cannot be read. |
| 73 | The proposal files cannot be written. |
| 75 | `store.lock` is held by a running process. |

## Consequences

- A moved or edited pinned file has a repair path that ends in the same
  approval as any other spec change.
- A relocation changes the path string only. Alias, line range and pin are
  the same bytes, so a claim that cites the source is untouched.
- `apply` stays the only function that writes a spec file.
- A repair of several sources of one spec is one proposal and one approval.

## Alternatives considered

- **Write the spec directly with `--write`.** Rejected: it is a second
  writer of the spec, outside the approval of ADR-0015.
- **Store the whole rewritten spec as the fragment.** Rejected: the
  approver would have to compare two whole files to see one changed path.
  The edits file is the change, and `apply` rebuilds the text from it.
- **A new proposal schema or new keys in the record.** Rejected: every
  stored proposal would need a migration. One trailing line leaves the
  records of ADR-0015 as they are.
- **Match by file name, or by the content of the whole file.** Rejected:
  a rename changes the name, and an edit outside the cited lines changes
  the file while the evidence is intact. The pin is on the cited lines.
- **Choose the closest path among several matches.** Rejected: a wrong
  choice would silently cite another file. The operator removes the
  ambiguity or edits through a proposal.
- **Offer untracked files.** Rejected: see section 2.
- **Relocate unpinned sources.** Rejected: without a pin there is nothing
  to match on.

## Amendment (issue #317): one `source repin` command

The two commands of this ADR are one subcommand since issue #317, with no
alias for the old name:

- **Bulk form** (was `source relocate`): `raki source repin SPEC
  [--source-root DIR] [--write [--store DIR]]`. Without `--spec` the
  positional argument is the spec, and every rule of sections 1 and 2 holds
  as written for "relocate".
- **Single-alias form**: `raki source repin ALIAS --spec SPEC
  [--source-root DIR] [--store DIR]`, unchanged. The presence of `--spec`
  selects it.

Where the sections above say `relocate`, read the bulk form of `source
repin`. The old subcommand name is now a usage error (exit 64) that names
the valid subcommands, `hash` and `repin`. The digest command of ADR-0013
is `raki source hash` (was the top-level `raki source-hash`). The restore
note is in ADR-0031 (tag `pre-cut/detach-source-hash-relocate`).
