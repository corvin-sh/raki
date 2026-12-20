---
id: "0015"
title: "raki propose --record, approve and apply: a spec write goes through raki"
status: proposed
created: 2026-12-06
updated: 2026-12-06
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0015: stored `raki propose`, `raki approve`, `raki apply`

## Context

`raki propose` (issue #52) tells an agent what a fragment would do to a
spec, and writes nothing. The write itself is then done with the host's
Edit tool, and that path cannot be gated: nothing checks that the text
written is the text that was checked, that the spec did not change in
between, that a conflict was looked at, or that a person agreed (issue
#124, D6 section 4).

This record adds a write path that raki owns. A fragment is checked and
stored as a pending proposal, a separate step records who approved it, and
only then does raki itself write the spec, under the store lock and
against the spec version that was checked. It is stage 2 of the MCP track.
`raki mcp`, a host hook that blocks a raw edit of a `*.reqspec` file,
detection of a spec edit that has no apply record, and signed or
out-of-band approval are later stages and are not decided here.

## Decision

### 1. Three commands

```
raki propose <spec> --fragment <file|-> --record [--store D] [--format json|text]
raki approve --proposal P --by WHO [--resolve CONFLICT=CLAIM]... [--store D] [--format json|text]
raki apply   --proposal P --token T [--expect-version V] [--store D] [--format json|text]
```

`--record` is the opt-in argument of the stored `propose`. Without it
`raki propose` is the read-only command of issue #52, byte for byte:
stdout, stderr and exit code, the usage error for `--store` included. With
it, the same fragment checker runs in process and its result is stored as
a pending proposal. `--store D` defaults to `.hueraki/store`. `--format json|text`
is accepted; text is the default. `propose --record` stores the spec path relative to the repository root of the store (the parent of `.hueraki`), never an absolute path, and refuses a spec outside that root with exit 2 and nothing written.
`approve` and `apply` resolve that relative path against the same root, so they
work from any working directory and from any clone or worktree (a legacy
record that holds an absolute path is still read as it is).

### 2. Proposal id, approval token and their random source

A proposal id is `prop-` followed by exactly 32 lowercase hexadecimal
digits (128 bits). An approval token is `appr-` followed by exactly 64
lowercase hexadecimal digits (256 bits). Every digit comes from bytes read
from the operating system's random source, the file `/dev/urandom`, opened
through `std`. Nothing else goes into an id or a token: not the clock, the
process id, the spec, the fragment or an FNV hash. When the bytes cannot be
read the command fails (`io_error`, exit 73) before it takes the lock, and
nothing is written.

A `--proposal` value is checked against the id format before any path is
built from it. A value of another form (one with `/`, `\`, `..`, an
upper-case digit, another length) is a usage error, and no file is opened
for it. A `--token` value is never used in a path.

### 3. Where proposal state lives

Proposal state is in the directory `proposals/` of the store directory, in
files of its own. `store.txt` is never written by `propose`, `approve` or
`apply`, so the store version (ADR-0012 section 3) is the same before and
after a whole run, and `Store::open` reads a store directory with proposal
files as it did before.

| File | Written by | Content |
|---|---|---|
| `proposals/<id>.proposal` | `propose --record`, once | The proposal record: `key: value` lines `schema: hueraki.proposal.v1`, `proposal`, `spec` (the spec path relative to the repository root of the store), `spec-version` (the content version of ADR-0012 section 3 of the spec bytes), `spec-sha256`, `fragment-sha256`, `candidate-sha256`, `verdict` (`ok` or `conflicts`), `created` (UTC date) and one `conflict` line per introduced conflict: the conflict id, its kind, its outcome (`resolved` or `escalate`) and the ids of its claims. |
| `proposals/<id>.fragment` | `propose --record`, once | The bytes of the fragment. |
| `proposals/<id>.approval` | `approve`, once | The approval record: `schema`, `proposal`, `approved-by`, `approved-on` (UTC date), `via` (the channel), `spec-version`, `token-sha256` and one `resolution` line per conflict resolved in the call. |
| `proposals/<id>.applied` | `apply`, once | The applied record: `schema`, `proposal`, `applied-on`, `old-spec-version`, `new-spec-version`, `new-spec-sha256`. |

A proposal is **pending** when it has a proposal record and no approval
record, **approved** when it has an approval record and no applied record,
and **applied** when it has an applied record. Every file is created with
create-new semantics: an existing one is never overwritten, by a later
`propose` or by anything else. Every write happens while `store.lock` of
the store directory is held (ADR-0012 section 1); a lock held by a running
process is exit 75 with every byte of the spec and under the store
directory unchanged, and no exit path leaves the lock file behind.

The approval record holds the SHA-256 digest of the approval token and
never the token. The token is printed once, by `approve`. The files under
the store directory therefore do not let a reader build a valid `apply`
call.

### 4. `propose --record`

`propose --record` reads the random bytes of the id and reads and buffers
the fragment (file or `-`) before taking `store.lock`, then runs the
fragment checker of the read-only form (the same function) and writes the
fragment file and then the proposal record. The candidate text is the one
`propose_candidate_text` builds (spec and fragment), keeping its SHA-256.

The verdict is `ok` when the fragment introduces no conflict and
`conflicts` when it introduces at least one. Both are stored: a proposal
with conflicts is what `approve` then gates. A fragment or a spec that
does not parse, a file that cannot be read and a usage error store no
proposal and return no proposal id. Stderr carries the lines of the
read-only form.

### 5. `approve` is the human step

`approve --proposal P --by WHO` is refused, with nothing written, when

- `P` is malformed (usage error) or the store holds no such proposal;
- the proposal is already approved or already applied;
- the spec file no longer has the spec version recorded at `propose`
  (exit 76);
- an introduced conflict is open.

**When a conflict counts as resolved.** An introduced conflict whose
outcome at `propose` was `resolved` (the defeasible adjudication of `raki
resolve` named a winner) is resolved. One whose outcome was `escalate` is
**open**. `approve` refuses a proposal with an open conflict unless the
call carries, for each open conflict, `--resolve CONFLICT=CLAIM`: the
conflict id and the id of the claim of that conflict that the approver
lets win. The refusal names the open conflicts and leaves the proposal
pending. A `--resolve` that names a conflict that is not an open conflict
of the proposal, or a claim that is not a claim of that conflict, is a
usage error. The resolutions are stored in the approval record with the
approver. They are a record of the decision; `apply` writes the fragment
as it was checked, and `raki conflicts` on the applied spec still reports
the conflict until the spec text itself settles it.

`WHO` is a non-empty identity without control characters, as `--by` of
`lineage attach`: an email address (ADR-0011
section 2). `approve` reads the random bytes of the token before it takes
the lock, and writes the approval record: who, the UTC date, the channel,
the spec version and the digest of the token. The channel is `tty` when
the standard input of `approve` is a terminal and `pipe` otherwise. It
prints the token.

**What the human step is, and what it cannot prove.** The human step is a
person running `raki approve` and naming themselves. It is a step of its
own, between a check that an agent ran and a write that needs the token
only this step gives out, and it leaves a record of who, when and through
which channel. It does not authenticate anyone. An agent that has a shell
can run `approve` with any `--by` value, and can allocate a terminal; the
record then says what that call claimed. Stage 2 makes approval explicit,
recorded and single-use. Making it unreachable for the agent (an MCP
elicitation, a signed token, a channel the agent has no handle on) is a
later stage.

### 6. `apply` is the only writer of the spec

`apply --proposal P --token T` takes the lock before it reads anything and
holds it until after the spec is renamed. It writes the spec only when all
of these hold:

- `P` is well formed and the store holds the proposal;
- the proposal is approved and not applied;
- the SHA-256 digest of `T` is the `token-sha256` of the approval record
  of `P` (a missing, malformed or wrong token, and the token of another
  proposal, do not match);
- the spec bytes hash to the `spec-version` and the `spec-sha256` recorded
  at `propose`;
- with `--expect-version V`, `V` is the current spec version;
- the fragment file has the recorded digest, and the candidate text built
  from the spec and the fragment has the recorded `candidate-sha256`.

The spec is then written by temp file and rename in the directory of the
spec, so a failed write leaves the old spec. The temp file is created with
`create_new` semantics (never following a symlink already sitting at the
temp name, retrying with a fresh suffix on collision), synced before
rename, and preserves the target file's permissions. If the spec path is a
symlink whose target stays within the directory of the recorded spec path,
`apply` resolves it to its target and performs the temp-file write and
rename in the target's directory so the symlink is preserved and its target
holds the new bytes; a dangling symlink or a symlink pointing outside the
directory of the recorded spec path is refused (`io_error`, exit 73) before
reading or writing the target. The file is, byte for byte, the candidate
text the checker evaluated at `propose`. After the rename `apply` writes
the applied record with the old and the new spec version, and reports both.

Every other case is refused with the spec file and the proposal state
byte for byte as they were. A spec that changed since `propose`, and an
`--expect-version` that names another version, are exit 76 with status
`version_mismatch`; the proposal is not consumed.

**Single use.** After one successful `apply` the applied record exists, so
a second `apply` with the same id and token is refused and the spec is not
written again. An approval record is created once, so a proposal cannot be
approved twice and has exactly one token. A later `propose` draws a new
id and never reuses or overwrites a proposal file.

### 7. JSON responses and `next`

With `--format json` every response of `propose --record`, `approve` and
`apply`, refusals and errors included, is one JSON object on one stdout
line. It has no `exit_code` key, and every key and enum value is
snake_case. The first keys are always `schema` (`hueraki.proposal.v1`),
`command` (`propose`, `approve`, `apply`) and `status`; the last two are
always `next` and `diagnostics`.

| Response | Keys between `status` and `next` |
|---|---|
| `propose`, status `ok` or `conflicts` | `proposal`, `verdict`, `spec`, `spec_version`, `summary`, `items` (the `summary` fields and the conflict items of the read-only form) |
| `approve`, status `approved` | `proposal`, `approved_by`, `approved_on`, `via`, `spec_version`, `resolutions` (`[{"conflict","winner"}]`), `token` |
| `apply`, status `applied` | `proposal`, `spec`, `old_spec_version`, `new_spec_version` |
| `approve`, status `open_conflicts` | `proposal`, `open_conflicts` (the conflict ids) |
| any other refusal or error | `proposal` (the id, or `null` when none is known) |

`next` is an array of strings from the closed vocabulary `propose`,
`approve`, `apply`. It names the commands the state of the proposal
allows:

| State after the call | `next` |
|---|---|
| a proposal was stored and has no open conflict | `["approve"]` |
| a proposal was stored and has an open conflict; an approve was refused for open conflicts | `["approve","propose"]` |
| the proposal was approved; an approve was refused because it is approved; an apply had a wrong token, an `--expect-version` of another version, a held lock or an IO error | `["apply"]` |
| the proposal was applied; an approve or apply was refused because it is applied; an apply wrote the spec and could not write the applied record | `[]` |
| an apply was refused because the proposal is pending; an approve hit a held lock or an IO error | `["approve"]` |
| the store holds no such proposal; the spec changed since propose; the proposal state is malformed; the spec cannot be read; a propose failed | `["propose"]` |
| usage error | the command itself |

After an `ok` propose `next` names `approve`, after `approve` it names
`apply`, after `apply` neither. In text mode the same list is the last
stdout line of a success (`next=...`) and a `next:` line on stderr of a
refusal. The text of `propose --record` is the text of the read-only form
followed by `proposal=<id>`, `spec_version=<v>` and the `next=` line; the
first stdout line of `approve` is the token.

### 8. Exit codes

The usage error is the one of ADR-0011 section 2,
for `approve` and `apply` too.

| Outcome | Status | Exit |
|---|---|---|
| `propose --record` stored a proposal without conflicts | `ok` | 0 |
| `propose --record` stored a proposal with conflicts | `conflicts` | 1 |
| `propose --record` stored a proposal with a claim above the priority cap and no conflict | `priority_above_cap` | 1 |
| `propose --record`: the spec or the fragment does not parse | `parse_error` | 1 |
| `propose --record`: usage error | `usage_error` | 64 |
| `approve` wrote the approval record | `approved` | 0 |
| `apply` wrote the spec | `applied` | 0 |
| `approve`, `apply`: usage error, malformed proposal id, bad `--resolve` | `usage_error` | 64 |
| `approve`: an introduced conflict is open | `open_conflicts` | 77 |
| `approve`: a claim above the priority cap and no `--allow-priority` that covers it | `priority_above_cap` | 77 |
| `approve`: the proposal is approved | `already_approved` | 77 |
| `approve`, `apply`: the proposal is applied | `already_applied` | 77 |
| `apply`: the proposal is pending | `not_approved` | 77 |
| `apply`: the token does not match | `wrong_token` | 77 |
| `approve`, `apply`: the store holds no proposal with that id | `unknown_proposal` | 66 |
| the spec or the fragment cannot be read | `unreadable` | 66 |
| a proposal file is malformed or does not have its recorded digest | `malformed_proposal` | 65 |
| the spec changed since `propose`; `--expect-version` names another version | `version_mismatch` | 76 |
| `store.lock` is held by a running process | `locked` | 75 |
| proposal file, spec write, unresolvable or escaping spec symlink, or random source IO error | `io_error` | 73 |

A refusal of `approve` or `apply` is therefore never in the presence band
0/1. Exit 77 is `EX_NOPERM` of sysexits: the call was understood and the
state of the proposal does not permit it.

### 9. The priority cap (issue #170)

`resolve` is priority-first, so a fragment that declares the highest
priority wins every conflict it introduces. The checker therefore caps the
priority of a fragment claim, and only the approver can lift the cap.

The cap is a priority label. By default it is the second-highest priority
the spec declares (`P1` for a spec that declares `P0`..`P3`), and the
highest one when the spec declares only one. `propose --max-priority LABEL`
names another cap for that call; `LABEL` must be a priority the spec
declares, else the call is a usage error (exit 64). Nothing else changes
the cap: no line of the spec or of the fragment is read for it, and the
ReqSpec grammar has no such line.

`propose` lists every fragment claim whose priority ranks above the cap: in
text one `priority_above_cap: claim=ID priority=LABEL cap=LABEL` line each,
in JSON the array `summary.priority_above_cap` of
`{"claim":ID,"priority":LABEL}` objects with `summary.priority_cap` next to
it. Both keys are absent when no claim is above the cap. A fragment with a
listed claim and no conflict has the status `priority_above_cap`; the exit
code is 1, as for a conflict.

`propose --record` stores the listed claims in the proposal record, one
`priority-above-cap: CLAIM LABEL` line each, after the `conflict` lines.
`approve` of such a proposal is refused with exit 77 and the status
`priority_above_cap`, writes nothing and leaves the proposal pending,
unless the call carries `--allow-priority LABEL` and no listed priority
ranks above `LABEL`. The approval record then has one
`priority-raised: CLAIM LABEL` line for each listed claim, next to
`approved-by`, and the response of `approve` names them in
`raised_priorities` with `allowed_priority`. `apply` is unchanged: it
writes what an approval permits.

The `propose` tool of `raki mcp` has the default cap and no argument for
another one; the `approve` tool has no argument that lifts the cap. A
raise is given on the command line of `raki approve`.

## Alternatives considered

### Derive the id as `task start` does

Rejected. A task id (ADR-0014 section 2) is FNV-1a of the versions, the
clock and the process id. It names a task; it does not have to be secret.
A proposal id and a token that can be computed from what an agent already
knows would let it skip the step that gives them out.

### Store the token

Rejected. Whoever can read the store directory could then apply. With the
digest only, the token exists in the output of `approve` and nowhere else.

### Proposal state in `store.txt`

Rejected, for the reason of ADR-0014: a version that the flow itself
changes cannot be checked by the flow, and the store format would have to
grow.

### Exit 1 or 2 for a gate refusal

Rejected. Exit 1 of `propose` means "the checker ran and found
something", and exit 2 is a refusal decided from the arguments alone. A refused
`approve` or `apply` is neither; 77 keeps it apart.

### Let `approve` rewrite the spec to settle a conflict

Rejected. What is applied must be the text that was checked. A conflict
that needs a change of the text is a new fragment and a new proposal.

## Consequences

- A spec write that went through raki is one whose text was checked, whose
  base version did not change, and for which an approval record exists.
- The spec file can still be edited by hand. Stage 2 gives the gated path;
  closing the ungated one is the host hook of a later stage.
- A store directory can hold a `proposals/` directory. Commands that list
  the store directory by hand see it; `Store::open` does not read it.
- A spec edit between `propose` and `apply` makes the proposal dead: it is
  proposed again against the new spec.
- `raki.reqspec` gains four claims: `claim_apply_needs_approved_proposal`,
  `claim_approve_refuses_open_conflicts`, `claim_proposal_token_single_use`
  and `claim_apply_refuses_changed_spec`.

## Related

- ADR-0011 (the CLI contract), ADR-0012 (store lock and versions), ADR-0014
  (task state in files of its own, `next`).
- Issues #52, #121, #123, #124.
