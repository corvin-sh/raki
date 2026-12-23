---
id: store
title: "Store Model"
status: stable
updated: 2026-06-22
tags: [concept, storage, anchor, append-only]
---

# Store Model

HueRaki stores requirements in the store, an append-only anchor model.

The immutable source of truth is:

```text
Anchor(id, kind, created_at)
Attribute(anchor_id, name, value, valid_from, asserted_at, source_anchor)
Tie(from_anchor, to_anchor, kind, valid_from, asserted_at, source_anchor)
```

Anchors are stable business identities: people, source artifacts, source
segments, claims, assertions, conflicts, waivers, oracles, and drift events.
Attributes are append-only temporal facts about one anchor. Ties are append-only
relationships between anchors.

## Why Anchor Modeling Fits Requirements

Requirements are not static rows. A requirement can be proposed, accepted,
superseded, waived, contradicted, traced to a changed document, or linked to a
new oracle without losing history. Anchor modeling keeps those changes as new
facts:

- adding a requirement creates a claim anchor and assertion anchors;
- changing priority appends a new `priority` attribute;
- superseding a requirement adds a `supersedes` tie;
- source provenance is represented by claim/assertion-to-source ties;
- conflicts are anchors tied to claims and decision owners;
- drift events are anchors tied to changed sources, claims, and oracles.

This preserves auditability and lets materialized views be rebuilt.

## Teleo: Defeats

Objectives and contribution edges are not persisted in the store. They live in
the ReqSpec document as the core types `Objective`, `Contribution` and `Guard`
(a contribution without a guard always counts; a guarded one counts only while
every guard claim holds its expected status), and the commands `rank` and
`propose` read them from the parsed document. The store records only the
outcome of a defeasible conflict resolution, with the same
anchor/attribute/tie primitives as everything else — no new record types.

**Defeats / supersessions** are recorded by `apply_resolution`. A
`Resolution::Resolved(defeat)` supersedes EVERY claim in `defeat.losers` (the
full defeated set): for each loser present
as an anchor it appends a new `status = superseded` attribute (the stored value
is `ClaimStatus::Superseded.stable_name()`; history is preserved — the prior
status fact remains) and moves the materialized claim's status so
`current_claims()` reflects it. When the winner is present as a claim anchor it
also records, per loser, a `defeat_basis` attribute holding that loser's own
basis (`defeat.loser_bases[i]`, falling back to the single `basis` when the list
is short; TELEO-19) and a `defeats` tie winner→loser, plus one
`conflict_resolved_by` tie conflict→winner. A `Resolution::Escalate(owners)`
tags the conflict anchor with a `decision_required` attribute and a
`conflict_requires_owner` tie per owner, and changes no claim status. A loser id
with no matching anchor is skipped and counted in `skipped_losers` of the
returned `ResolutionOutcome`. A winner with no matching anchor is neither skipped
nor counted: the losers are still superseded, only the `defeat_basis`
attributes and the `defeats` and `conflict_resolved_by` ties are left out.

## Materialized Views

The current implementation provides in-process views over the same facts:

- `current_claims`: every materialized claim object, whatever its status,
  sorted by priority then id;
- `owner_inbox(email)`: claims owned by the person plus conflicts requiring
  their decision;
- `open_conflicts`: every materialized conflict, ordered by id (a resolved
  conflict is not filtered out);
- `lineage_for_anchor(id)`: all ties touching an anchor.

The storage crate is deliberately separated from a concrete database driver.
The same anchor, attribute, and tie records can be persisted in anchor-model tables,
SQLite, Postgres, or exported into a Zettel vault without changing parser,
solver, lineage, or CLI callers.

A proposal record under `proposals/` stores its `spec` (and `overlay-spec`)
path relative to the repository root of the store, the parent of the
`.hueraki` directory, never as an absolute path; `approve` and `apply`
resolve it against that root, and a legacy absolute path is read as it is.

## RAL lineage records

`anchor: obligation` and `obligation: ResetLink.valid_minutes` occur together.
The `receipt` names the check used at attachment. The identity is invariant,
file and obligation path. The stored line is for display; a later check can
move the declaration and refresh the receipt without adding a span.

`raki lineage attach --ral-receipts rc --spec accounts.reqspec --by dev@example.com`
imports e.g. `// satisfies accounts.claim_link_dies_fast by ResetLink.valid_minutes`.
Each path gives one invariant titled `FILE PATH`, with ID `INV-` plus the first
twelve hex digits of SHA-256 over `MODULE.CLAIM FILE PATH` (single spaces,
no newline). The `claim` is the local ID; `upstream-ref` keeps the qualified
name prefixed by `ral:`. Missing links are reported as `gone`, not removed.
An implemented record still needs a successful coverage check.

<!-- doc-verified: commit=598a6ef1 date=2026-06-22 anchors-checked=4 raki-ingest-exit=0 raki-backlog-findings=0 -->
