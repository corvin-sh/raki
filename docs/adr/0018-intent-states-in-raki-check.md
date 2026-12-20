---
id: "0018"
title: "raki check reads the overlay: seven intent states, three flags, extends"
status: accepted
created: 2026-12-11
updated: 2026-12-11
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0018: intent states in `raki check`

## Context

A `url(...)` source cites a statement by a hash of its words (issue #181),
`hueraki_core::intent` verifies such a hash (issue #182) and `raki snap`
keeps the words in the overlay, outside git (issue #183, ADR-0017). Until
now nothing compared the two: `raki check` parsed the spec and printed its
`ok:` line, whatever the overlay held. A spec could cite a statement that
was later edited or deleted at its source and still pass.

Issue #184 folds that comparison into `raki check`, the one command people
already run, instead of a second command. The issue names the states, the
flags and the error codes, and leaves open how they order, which exit code
each has, and how a second spec file layers over the first. Those decisions
are recorded here.

## Decision

### 1. `raki check` reads the overlay, and only reads it

This replaces one sentence of ADR-0017 section 5, "`raki check` does not
read the overlay". From now on `raki check <spec>` reads the overlay
directory when the spec has at least one `url(...)` source. The directory is
`--overlay DIR` on `check`, else `$RAKI_OVERLAY` when it is set and not
empty, else `.raki/overlay`: the resolution of `raki snap`.

The check is offline. raki opens no network connection: it compares the
`quote_hash` of the spec with the snapshot the agent stored, through
`hueraki_core::intent::verify_quote` and no other hash code. `check` writes
no file, in the overlay or elsewhere. An overlay directory that is not there
is an overlay with no snapshot.

A spec with no `url(...)` source, checked without one of the flags of
section 5, gives the stdout, stderr and exit code it gave before.

### 2. One state line per `url(...)` source

For every `url(...)` source, in the order of the spec, `check` prints on
stdout

```text
source <alias>: <state>[ <reason>][ stated_by=<handle> (<form>)]
```

and after the last one

```text
intent: sources=N verified=N flagged=N lost=N
```

`sources` counts the `url(...)` sources, `verified` the ones in state
`verified`, `flagged` the ones that fail the check (section 4), `lost` the
ones in state `intent-lost`. The `ok:` line follows when the exit code is 0
and is not printed otherwise.

State lines are printed for `url(...)` sources only. A `markdown(...)`
source keeps its own check, the pin of ADR-0013 read by `drift-snapshot`.

### 3. The seven states and their order of precedence

The first rule that applies gives the state.

| # | Rule | State line |
|---|---|---|
| 1 | The source has no `quote_hash`. | `link-only (no quote_hash)` |
| 2 | Another `url(...)` source of the checked spec has `supersedes "<this hash>"`. | `superseded by <alias>` |
| 3 | A snapshot of the overlay records this hash, and its text is not there. | `unverifiable (snapshot has no text)` |
| 4 | The salt that keys the hash is not on hand. | `unverifiable (salt <kid> not present)`, or the legacy forms of `verify_quote` |
| 5 | The text of the snapshot does not give the hash. | `tampered (snapshot text does not match the hash)` |
| 6 | The latest re-fetch of the snapshot is `--deleted`. | `intent-lost (deleted at source)` |
| 7 | The text of the latest re-fetch does not give the hash. | `drift (quote changed at source)` |
| 8 | The snapshot verifies, and so does its latest re-fetch if it has one. | `verified` |
| 9 | No snapshot records the hash, and a tombstone names the URL and the alias of the source. | `intent-lost (purged)` |
| 10 | No snapshot records the hash. | `unverifiable (no snapshot)` |

Among several snapshots with the hash, the one with the URL of the source is
read, else the first. A re-fetch that differs from the snapshot in spacing
or line endings only has the same hash and stays `verified`. A tombstone
holds no hash (ADR-0017 section 5), so a purged source is matched by URL and
alias. A snapshot is looked up before a tombstone: a statement that was
purged and then stored again is judged by the snapshot.

Supersession is the lookup of rule 2 and nothing more. Whether the successor
is attested, a `supersedes` that names no source, and cycles are left to
issue #189.

**Only `verified` is evidence.** `verified=N` counts no other state, and no
other state is ever reported as support for a claim.

### 4. Exit codes

| State | Exit code | JSON `status` |
|---|---|---|
| `verified`, `unverifiable`, `link-only`, `superseded` | 0 | `ok` |
| `intent-lost (purged)` | 0 | `ok` |
| `drift`, `tampered`, `intent-lost (deleted at source)` | 1 | `drift` |

A changed or deleted statement is a report that is not clean: exit 1, as
`drift-snapshot` reports drift (ADR-0011). `tampered` is exit 1 as well:
`check` reports, it does not refuse, so the exit code 2 that
`QuoteVerdict::exit_code` carries is not used here. These three are the
`flagged` sources.

A purge is the project's own act and already has a record, the tombstone, so
the source reads `intent-lost (purged)` and `check` keeps exit 0
(`claim_snap_purge_leaves_no_words`). A project that wants every lost
statement to fail asks for it with `--require-intent`.

A snapshot record, a re-fetch record or a tombstone that does not parse is
exit 65 with status `invalid_fixture`; an overlay file that cannot be read is
exit 66 with status `unreadable`. Neither ever yields `verified`.

### 5. Three flags and their error codes

Each error is one line on stderr, `error: <code>: <alias> ...`, and makes the
exit code 1. In JSON the lines are in `diagnostics`, without `error: `, and
the status is the new value `source_error` unless a flagged source already
made it `drift`. Without the flag the condition is not reported at all:
stderr and the exit code do not change.

`--strict-sources`:

| Code | Condition |
|---|---|
| `unknown-host` | The host of a `url(...)` source is not in the `hosts` list of the spec. |
| `no-visibility` | A `url(...)` source has no `visibility`. |
| `private-unsalted` | A `url(...)` source has `visibility private` and a `sha256:` hash, which anyone who guesses the words can confirm. |
| `out-of-tree` | A `markdown(...)` source has an absolute path, or a path that leaves the source root through `..`. |
| `overlay-tracked` | The overlay directory exists and `git ls-files` lists at least one file under it: `error: overlay-tracked: <n> overlay file(s)`. |

`overlay-tracked` is the only place where `check` starts a program, and only
under `--strict-sources`: `git -C <overlay> ls-files`. An overlay that is
ignored, absent or outside a git repository, and a machine without `git`,
give no error.

`--public`: `private-in-public` for every source with `visibility private`
that the public spec file itself declares. A private source declared in the
overlay spec (section 6) is exempt.

`--require-intent`: `intent-lost` for every source in state `intent-lost`,
purged ones included.

### 6. `extends` and `--overlay-spec`

A public tree cannot hold a private source once `--public` is on. Private
sources go to a second spec file that is kept out of the public tree.

- `extends "<module>"` is the first statement of such a file, in place of a
  `module` line. `hueraki-spec` parses it and `ReqSpecDocument.extends` holds
  the name; the document's module is that name. `extends` after another
  statement, twice, together with `module`, or without a quoted name is a
  line-numbered diagnostic. `raki check overlay.reqspec` parses such a file
  on its own.
- `raki check public.reqspec --overlay-spec overlay.reqspec` checks both
  files as one spec, the public one first. The overlay file may cite the
  people, priorities and sources of the public file. A diagnostic of an
  overlay line names the overlay file and the line number in that file. The
  overlay file must start with `extends`, and the name must be the module of
  the public file; otherwise `check` names both files and exits 1. A file
  that cannot be read is exit 66.
- The origin of a source is `overlay` when the `--overlay-spec` file declares
  it, or when the checked file starts with `extends`; else `public`.

Left to issue #186: `$RAKI_OVERLAY_SPEC`, the `overlay-collision` wording
and claim-name collisions across the two files, routing of `propose` to the
overlay file, and the `intent <claim> source <alias>` annotation. Until then
an id declared in both files is the existing `duplicate` diagnostic.

### 7. `stated_by`

One function renders the `stated_by` of a state line. Its inputs are the
handle, whether the handle is the alias or the email of a `person` of the
spec, and the signer who attests the line, if any.

| | with a signer | without |
|---|---|---|
| a declared person | `stated_by=<h> (self, attested)` | `stated_by=<h> (self, unattested)` |
| any other handle | `stated_by=<h> (forge handle; vouched by <signer>)` | `stated_by=<h> (forge handle; unvouched)` |

Only a self-statement can count toward attestation. A third-party handle is
what the person who took the snapshot says; it is shown and never counted.
`check` verifies no signature yet and passes no signer, so it prints the two
right-hand forms. Issue #185 supplies the signer.

### 8. JSON

The envelope stays `hueraki.spec-report.v2`. `items` holds one object per
`url(...)` source: `alias`, `url`, `state` (one of the seven words),
`origin` (`public` or `overlay`), `evidence` (`true` exactly for
`verified`), `detail` (the reason, when there is one) and `stated_by` with
`stated_by_kind` (`self` or `forge_handle`) when the source has the
attribute. `summary` gains `url_sources`, `verified`, `flagged` and `lost`
when the spec has a `url(...)` source or one of the three flags is given.
`source_error` (exit 1) is the one new status.

## Alternatives considered

### A separate `intent-check` command

The prototype had one. A second command is a second thing to remember and to
wire into CI, and a spec that passes `check` while its intent has changed is
the failure this issue exists to remove.

### Exit 2 for `tampered`

`QuoteVerdict::exit_code` says 2. In the CLI contract 2 means "refused": the
command understood its arguments and declined to run. `check` did run and
reports a finding, which is exit 1.

### Exit 1 for a purged source

It would break `claim_snap_purge_leaves_no_words` and punish a project for
honouring a deletion request. `--require-intent` is the opt-in.

### Report the strict conditions as warnings without the flag

Existing callers compare stderr with the empty string. A warning that
nobody asked for is also the kind of output people learn to ignore.

### A tombstone before a snapshot

A tombstone has no hash. If it won over a snapshot, a source that cites a
new statement on the same page under the same alias would read `intent-lost`
while its words are on hand and verify.

## Consequences

- `raki check` on a spec with `url(...)` sources prints more lines and can
  exit 1 where it exited 0: after `raki snap refresh` recorded a change or a
  deletion, or when a snapshot text was edited.
- The status table gains `source_error`; `drift` and `invalid_fixture` are
  now statuses of `check` too.
- `raki.reqspec` gains four claims: `claim_check_flagged_source_fails`,
  `claim_check_only_verified_is_evidence`,
  `claim_strict_sources_refuses_unsafe_source` and
  `claim_public_refuses_private_source`.
- Left to later issues: signatures and the signer of `stated_by` (#185),
  the rest of layering (#186), supersession checks (#189).

## Related

- ADR-0001, ADR-0002, ADR-0003, ADR-0011 (the CLI contract), ADR-0013
  (pinned markdown sources), ADR-0017 (`raki snap` and the overlay).
- Issues #181, #182, #183, #184, #185, #186, #189.
