---
id: "0023"
title: "supersedes: approved successors, two errors, superseded-only claims and the citation edit"
status: proposed
created: 2026-12-11
updated: 2026-12-11
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0023: supersedes: approved successors, two errors, superseded-only claims and the citation edit

## Context

A `url(...)` source cites a statement by a hash of its words. When the
statement is edited at its source, `raki check` reports `drift` and exits 1
(ADR-0018). Sometimes the edit is legitimate: the person changed their
mind, and the spec should follow. Drift must then clear through an act that
somebody can be held to, not by writing a new hash over the old one.

The spec language has had the attribute for that act since issue #181: a
new source line with `supersedes "<quote hash of the old source>"`.
ADR-0018 gave it one meaning, rule 2 of its state table (the old source
reads `superseded by <alias>`), and left three things to issue #189:
whether the successor must be attested, a `supersedes` that names no
source, and cycles.

A superseded source is not evidence (ADR-0018 section 3). A claim that
cites it keeps citing the old alias, so the claim loses its `verified`
evidence and nothing says so; and nothing offers the edit that points the
claim at the successor. Issue #189 asks for both.

This ADR extends ADR-0018 sections 3 to 5, ADR-0019 and ADR-0021. Their
texts stay as they are.

## Decision

### 1. Without `--require-attested` supersession is unconditional

"Attestation is not required" means: `raki check` was called without
`--require-attested`. Then rule 2 of ADR-0018 holds as it was. A source
whose `quote_hash` is the `supersedes` value of another `url(...)` source
of the checked spec reads `superseded by <alias>`, whatever the overlay
holds, and the exit code is 0.

### 2. Under `--require-attested` only an attested successor supersedes

Under `raki check --require-attested --trust-rev REV` the `source` line of
the successor must be attested (ADR-0019 section 5: `attested=yes`). A
successor whose line is not attested does not supersede:

- the older source gets the state it would have with no successor, for
  example `drift (quote changed at source)`;
- stderr has one line per such successor,

  ```text
  warning: successor <alias> unattested (<reason>) for <older alias>; not superseded
  ```

  where `<reason>` is the reason of the `attested=no (...)` text of the
  successor line. In JSON the same line, with `warning: `, is in
  `diagnostics`;
- the `error: unattested: <alias> (<reason>)` line of ADR-0019 stays, so
  the exit code is 1.

An agent that writes a successor line and commits it with its own key
therefore clears nothing. When the trust root cannot be read, no line is
attested and no source is superseded.

When several sources supersede the same hash, the first one (by alias)
that may supersede is the one named.

### 3. Two errors, not behind a flag

Both are one line on stderr, `error: <code>: ...`, make the exit code 1
and are in JSON `diagnostics` without `error: `. The JSON status is
`source_error`, or `drift` when a source is also flagged. No new status
value and no new key is added for them. They are reported with or without
flags: a `supersedes` that cannot be resolved is a mistake in the spec,
not a policy that a project opts into.

**`supersedes-unknown`.** The `supersedes` value of a source is the
`quote_hash` of no `url(...)` source of the checked spec (with
`--overlay-spec`, of both files):

```text
error: supersedes-unknown: <alias> (supersedes names the quote_hash of no url source of the spec)
```

`<alias>` is the source that carries `supersedes`.

**`supersedes-cycle`.** The `supersedes` values form a loop: two sources
that supersede each other, a longer loop, or a source that names its own
hash.

```text
error: supersedes-cycle: <alias> -> <alias>[ -> <alias>]...
```

Each arrow reads "supersedes". A cycle is reported once: one line names
each member once, starting with the member that comes first in the spec. A
source that names its own hash reads `<alias> -> <alias>`. No member of a
cycle supersedes anything and none reads `superseded`: each gets the state
it would have with no successor.

### 4. Tombstones are not matched

The issue text says "no source and no tombstone". A tombstone of
`raki snap purge` holds the URL and the alias of the purged snapshot and
no hash (ADR-0017 section 5, `claim_snap_purge_leaves_no_words`): a hash
in a tombstone would let anyone confirm the purged words by guessing them.
So a `supersedes` value cannot be looked up in a tombstone, and the
tombstone format does not change.

It does not need to be. A hash is known when a `source` line of the spec
has it as `quote_hash`. After the old snapshot is purged the old `source`
line is still in the spec, so its hash is still known and the old source
still reads `superseded by <alias>`, exit 0. A project that deletes the
old `source` line must delete the `supersedes` attribute with it.

### 5. Exit codes: drift stays 1

The issue text has "drift, exit 2" for an edited statement with no
successor. That number is from the prototype. `raki check` exits 1 for a
flagged source (ADR-0018 section 4, `claim_check_flagged_source_fails`),
and this ADR changes the exit code of no existing state.

| Case | State of the older source | Exit code |
|---|---|---|
| Edited at source, no successor | `drift (quote changed at source)` | 1 |
| Successor, no `--require-attested` | `superseded by <alias>` | 0 |
| Attested successor under `--require-attested` | `superseded by <alias>` | 0 |
| Unattested successor under `--require-attested` | as with no successor | 1 |
| `supersedes-unknown`, `supersedes-cycle` | as with no successor | 1 |
| Old snapshot deleted at source or purged, successor in place | `superseded by <alias>` | 0 |

A superseded source is neither drift nor lost and is not evidence: it is
counted in none of `verified`, `flagged` and `lost`, its JSON item has
`"evidence":false`, and `--require-intent` reports no error for it.

### 6. `evidence: superseded-only`

When at least one source is in state `superseded`, `raki check` prints,
after the `source` lines and before the `intent:` line, one line per claim
that cites at least one source and whose every cited source is in state
`superseded`:

```text
claim <name>: evidence: superseded-only
```

The cited sources of a claim are the `source` line of its header and the
`intent <claim> source <alias>` statements of the overlay spec. A claim
that also cites a source in another state, or a `markdown(...)` source,
gets no line.

In JSON the `summary` has the key `superseded_only` when at least one
source is superseded: an array of
`{"claim": NAME, "sources": [ALIAS, ...], "evidence": "superseded-only"}`.

The line is a report. It changes neither the status nor the exit code: the
supersession itself was the attested act, and a spec whose claims have not
been edited yet is not wrong.

### 7. `raki propose --cite-successors`

```text
raki propose <spec> --cite-successors [--overlay-spec FILE] [--into public|overlay] [--record [--store DIR]]
```

A form of `propose` without `--fragment`. For every citation of a
`superseded-only` claim it prints

```text
claim <name>: source <old alias> -> <successor alias>
```

The successor is the last source of the supersession chain that is not
itself superseded. Supersession is judged as in section 1, without
attestation: `propose` starts no git process. Without `--record` no file
is created or changed. A spec with no such claim gives empty stdout and
exit 0.

With `--record` the edits are stored as one pending rewrite proposal of
ADR-0021: the record ends with `rewrite: source-lines` and the fragment
file holds one line per edit, the new kind

```text
cite <claim name> <old alias> <successor alias>
```

`apply` rebuilds the candidate from the file and the edits: in the
`source <old alias>` line of the header of each claim with that name, and
in `intent <claim name> source <old alias>` lines, the alias word is
replaced and every other byte is copied. The token, version and single-use
gates of ADR-0015 are unchanged. No `propose` call writes a spec file.

One proposal writes one file. Citations of the public file and of the
overlay spec are edits of two files: `--into public|overlay` selects the
edits of one file, and `--record` without `--into` is a usage error when
both files have edits. A proposal for the overlay spec is routed as in
ADR-0020 section 8 (the record names the overlay spec and its version); it
is the one kind of rewrite proposal that is.

Once the citations of one file are applied, the claim cites a source that
is not superseded. It is then no longer `superseded-only`, and its
citations in the other file are no longer offered: the report of section 6
is about claims with no live evidence, not about every stale alias.

A call that would write the alias of a `visibility private` successor
into the public spec file is refused: exit 64, empty stdout, nothing
stored. `--cite-successors` together with `--fragment`, given twice, or
with an unknown flag is exit 64 with empty stdout. A candidate that does
not parse, or that changes more than the cited aliases, is exit 65 and
nothing is stored.

## Alternatives considered

- **Require attestation always.** Rejected: `check` without
  `--require-attested` starts no git process (ADR-0019), and the existing
  behaviour of rule 2 is a hard claim of the spec.
- **Put the two errors behind `--strict-sources`.** Rejected: an
  unresolvable `supersedes` is never intended, and a cycle would otherwise
  hide two drifting sources behind each other.
- **Store a hash in the tombstone.** Rejected: see section 4.
- **Exit 2 for drift.** Rejected: see section 5.
- **Make `superseded-only` fail the check.** Rejected: see section 6. A
  project that wants it to fail can read the JSON key.
- **Let `propose --cite-successors` write the spec.** Rejected: a spec
  write goes through `approve` and `apply` (ADR-0015).
- **Rewrite the citations as part of the supersession.** Rejected: the
  successor says the statement changed; whether the claim still follows
  from the new statement is a judgment of the claim owner.

## Consequences

- A spec whose `supersedes` names no source failed silently before and
  now exits 1. The fixture of `tests/url_source.rs` had such a value and
  was changed to name a source.
- A spec with no `supersedes` attribute prints what it printed before.
- Under `--require-attested` the attestation is computed before the
  states; without the flag nothing changes in what `check` starts.
- The fragment file of a rewrite proposal has a third kind of line.

## Related

- ADR-0015: propose, approve, apply.
- ADR-0017: the overlay and tombstones.
- ADR-0018: intent states in `raki check`.
- ADR-0019: attested lines and approvals.
- ADR-0020: overlay spec layering.
- ADR-0021: source relocate and repin.
- Issue #189.
