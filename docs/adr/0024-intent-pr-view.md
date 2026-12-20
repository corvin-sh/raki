---
id: "0024"
title: "raki intent pr-view: the claims a change touches, as markdown for the pull request"
status: withdrawn
created: 2026-12-11
updated: 2026-12-11
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0024: `raki intent pr-view`

## Context

`raki check` reports the intent state of every `url(...)` source of a spec
(ADR-0018) and, under `--require-attested --trust-rev REV`, whether an
allowed signer vouches for each `source` line (ADR-0019). Both reports are
about the whole spec, and they are text for a terminal.

A reviewer of a pull request asks a narrower question: which claims does
this change touch, and is the intent behind each of them verified and
attested? Issue #190 asks for a command that answers it on the pull
request itself: a read-only, offline query whose output is markdown, which
the agent or the CI job posts. raki does not post.

The issue fixes the name (`raki intent pr-view <base>..<head>`), the
columns (Claim, Source, State, Stated by, Attested) and an example of the
summary line. It leaves open where the spec comes from, what "touched"
means, which revision holds the trusted signers, and the exit codes. This
ADR decides them. It adds to ADR-0018, ADR-0019, ADR-0020 and ADR-0023;
their texts stay as they are.

## Decision

### 1. Grammar

```text
raki intent pr-view <spec> <base>..<head> [--trust-rev <rev>] [--overlay <dir>] [--overlay-spec <file>] [--store <dir>]
```

`intent` is a new command word with one subcommand. The spec path is a
required positional argument, the first one: no raki command has a default
spec. The flags stand before or after the two positional arguments, as
the flags of `check` do.

`raki intent` with no subcommand or an unknown one is a usage error (exit
64, empty stdout).

### 2. What is read: the working tree, and the diff for the changed lines

The spec, the overlay spec (`--overlay-spec`, else `$RAKI_OVERLAY_SPEC`),
the overlay and the store are the files of the working tree, read exactly
as `raki check` and `raki lineage` read them. The caller has `<head>`
checked out; a CI job does.

Only the changed lines come from git: `git diff -U0 --no-renames <base>
<head>` in the repository of the spec file, with both sides resolved to
commits first. This is the two-dot form, as the issue writes it. A
three-dot range is a usage error and not a silent merge-base: the caller
names the base it means.

Reading the spec at `<head>` out of git instead was rejected: the overlay
and the store are not in git or need not be, the attestation check blames
lines of the working tree (ADR-0019), and two views of one spec in one
report would disagree in ways the reader cannot see.

### 3. Which claim is touched

A hunk counts at the lines it has on the `<head>` side. A hunk that only
deletes lines counts at the line its header names there (line 1 for a
deletion at the start of a file). A claim is touched when one of two rules
holds, and a claim that matches neither has no row:

1. **Spec text.** A hunk changes, in the spec file or the overlay spec
   file, a line of the declaration of the claim (header to closing `}`),
   an `intent <claim> source <alias>` statement that names it, or the
   `source` line of a source it cites.
2. **Code.** A hunk overlaps `line-start..line-end` of a lineage entry of
   the store whose `claim` is that claim, in the same file. A
   symbol-anchored span is taken at the range its symbol resolves to now,
   as `raki lineage` lists it, and at the stored range when it does not
   resolve.

Matching on the file alone was rejected: in a single-file crate every
change would list every claim. `--no-renames` makes a renamed file a
deleted and an added one, so the result does not depend on the rename
configuration of the caller; every line of the new file then counts as
changed.

### 4. Output

Stdout is markdown only:

```text
### raki: intent touched by this PR
| Claim | Source | State | Stated by | Attested |
|---|---|---|---|---|
| `red_cta` | [ask](https://example.com/issues/7) | verified | al | yes: al@example.com (63c1d72) |
| `blue_cta` | [wish](https://example.com/issues/9) | link-only (no quote_hash) | - | **no: unsigned commit 9f0c2aa** |

1 claim needs a signed commit by an allowed signer before merge.
```

One row per touched claim and source it cites: claims in the order of the
spec, sources in the order the claim cites them (the `source` line of the
header, then the `intent` statements).

- Claim: the claim name in backticks.
- Source: `[alias](url)` for a `url(...)` source. Another kind of source
  shows its alias and `-` in the three cells after it; a claim that cites
  no source has one row with `-` in the last four cells.
- State: the state text `raki check` prints for the source.
- Stated by: the `stated_by` handle as the spec writes it, or `-`.
- Attested: `yes: <principal> (<short commit>)` for an attested line. For
  every other `url(...)` source the cell is bold, `**no: <reason>**`, with
  the reason of ADR-0019. No code path prints `yes` for a line whose
  verdict is not attested: the cell is rendered from the verdict value by
  one function.

Every cell is one line; a `|` in cell text is written `\|` and a control
character as a space, so a URL, a handle or a reason cannot add a column
or a row.

One empty line stands between the last row and the summary line. Without
it a markdown renderer reads the summary as one more row of the table.

The summary line counts the touched claims with at least one `url(...)`
row that is not attested: `No claim needs a signed commit before merge.`
for 0, `1 claim needs a signed commit by an allowed signer before merge.`
for 1, `<N> claims need a signed commit by an allowed signer before
merge.` for more. When no claim is touched, stdout is the heading line and
`No claim is touched by this diff.`, with no table.

The sample comment of the design notes showed a date after `verified` and
linked `@handle` forms. They are not copied: a cell shows what `check`
shows, and a handle is written as the spec writes it.

There is no `--format json` and no MCP tool for this command, and it is
not one of the commands of the spec-report envelope.

### 5. Trust root: `<base>` by default

The allowed signers are read at `--trust-rev <rev>` when given, and at
`<base>` otherwise. ADR-0019 gives `check` no default trust root, because
`check` has nothing to derive one from. Here the caller names the base of
the change in the range, and it is the one revision the change cannot have
written. A key that the head side adds to the signers file therefore does
not attest.

The verdicts and the states are computed by the functions that `check
--require-attested --trust-rev` uses (`trusted_signers`,
`attest_source_line`, `Supersession`, `intent_state`), not by a second
implementation. For the same working tree and revision a row shows the
state and the attested yes or no of `check`. Under them only an attested
successor supersedes (ADR-0023 section 2); the warning of an unattested
successor goes to stderr.

When the trust root cannot be read, or the signers file differs from the
trusted one (`signers-tampered`), the message `check` gives is printed on
stderr and also on stdout, after the summary, as a line that starts with
`> **warning:** `: the comment must carry it, since stderr is not posted.
With an unreadable trust root every `url(...)` row reads `**no: no trusted
signers**`.

Approval records are not listed. They are about proposals, not about the
claims of a diff; `check --require-attested` lists them.

### 6. Exit codes

Exit 0 means the report was printed, whatever the states and the
attestations are. This command is a query; `check --require-attested`
stays the gate, and a CI job that wants both runs both.

| Exit | Meaning |
|---|---|
| 0 | The report was printed. |
| 1 | The spec does not parse, or the overlay spec does not extend it. |
| 2 | A side of the range does not resolve to a commit, or the spec is not in a git repository. |
| 64 | Usage error (section 1; a range that is not `<base>..<head>` with two non-empty sides, a side that starts with `-`). |
| 65 | A record of the overlay or of the store does not parse. |
| 66 | The spec, the overlay spec or the overlay cannot be read; an explicit `--store` that is not a directory. |
| 73 | The store cannot be read. |

Stdout is empty for every code other than 0. A missing default
`./.hueraki/store` reads as an empty store.

### 7. Read-only and offline

The command creates, changes and deletes no file in the working tree, the
store, the overlay or the git repository, and takes no store lock. The one
file it writes is the temporary signers file of ADR-0019 under the system
temp directory, removed before exit. Git is started only through the
function of the attestation check, with its environment scrubbing; a
revision is resolved with `--end-of-options` and a side that starts with
`-` is refused before git runs. Nothing opens a network connection.

## Alternatives considered

- **Exit 1 when a row is not attested.** Rejected: two gates with two
  definitions drift apart. `check --require-attested` is the gate.
- **Default trust root `<head>` or the working tree.** Rejected: the
  change could then add its own key.
- **No default trust root, as in `check`.** Rejected: the range names the
  base already, and a second mandatory flag that repeats it invites a
  wrong value.
- **A three-dot range.** Rejected for now: it needs a merge base, and the
  trust root would then be a commit the caller did not name.
- **Post the comment from raki.** Rejected by the issue: raki is offline.
- **JSON output.** Not asked for; the envelope of the spec commands is a
  hard claim and stays as it is.

## Consequences

- `intent` is a new top-level command word. `raki help` and
  `docs/reference/cli.md` document it.
- `check` is unchanged in what it prints. The part of its attestation
  check that judges source lines is now a function both commands call.
- The report on a repository whose store has only stale line ranges shows
  fewer claims than the change touches; `check --closure` reports such
  spans.

## Related

- ADR-0018: intent states in `raki check`.
- ADR-0019: attested lines and approvals.
- ADR-0020: overlay spec layering.
- ADR-0023: supersedes on sources and claims.
- Issue #190.
