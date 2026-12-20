---
id: "0007"
title: "Planned work: invariant defer, attach from deferred, and the defer-by line"
status: proposed
created: 2026-12-06
updated: 2026-12-06
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0007: Planned work: `invariant defer`, attach from `deferred`, and the `defer-by` line

## Context

`raki check --closure` accepts two states of an invariant: `implemented` with
complete lineage, and `deferred` with a non-empty `defer-trigger`
(REQ-INV-005). ADR-0004 builds claim coverage on that: a claim whose linked
invariants are all `deferred` and `ok` has coverage `deferred`, and
`--all-claims` does not fail on it.

The `deferred` state could be read but not written (issue #93, found in the
first requirements-first product on raki):

- `raki promote` and `raki invariant add` (ADR-0006) create `proposed`
  invariants only. No command set `status: deferred` or a trigger. The only
  way to reach the state was to edit `.hueraki/store/store.txt` by hand.
- `Store::attach_lineage` rejected a `deferred` invariant (DEC-RAKI-003 D3
  transition table: `proposed → implemented`, `implemented` stays,
  `deferred` and `invalid` rejected). So a deferred invariant could not be
  implemented either without a second hand edit back to `proposed`.

A planning tool that turns each claim into an issue therefore could not
record the plan in the store. `--all-claims` failed on every claim until its
code existed, and could not tell "planned in issue #14" from "nobody looked
at this claim".

What must not move: `promote` and `invariant add` stay create-only and create
`proposed`; closure rules and claim coverage are unchanged; an `invalid`
invariant stays out of every transition; a store written by an older raki
still opens and re-saves byte-identically.

## Decision

### 1. `raki invariant defer` writes `deferred` + trigger

```
raki invariant defer --id <id> --trigger <text>
     [--claim <claim-id> [--spec <path>]] [--title <text>] --by <email>
     [--store <dir>]
```

| The id is | Result |
|---|---|
| in the store, `proposed` | `status: deferred`, `defer-trigger: <text>`, `defer-by: <email>`. No other field, invariant or lineage record changes. |
| in the store, `deferred` | Trigger and `defer-by` are replaced. Same values again: `store.txt` is byte-identical. |
| in the store, `implemented` or `invalid` | Refused, exit 1, nothing written. |
| not in the store, with `--claim` | One invariant is created with the fields of `invariant add` (`detection: manual`, `confidence: 3`, `upstream-ref: claim:<claim-id>`, the claim link, seam `model`, kind `validation`), but `status: deferred` with the trigger and `defer-by`. Title: `--title`, else `Planned work for <claim-id>`. |
| not in the store, without `--claim` | Refused, exit 1, nothing written. |

Reasons for the cases:

- **Create needs `--claim`.** ADR-0006 allows a hand-made invariant because
  its origin is a validated claim. The same holds here; a deferred invariant
  without a claim would be a record nobody can trace, and it would not help
  `--all-claims`, which looks at claim links.
- **Create is allowed at all**, although `invariant add` followed by
  `invariant defer` would do the same in two commands. The planning use is
  "one deferred invariant per claim", and a `proposed` invariant between the
  two commands fails closure. One command keeps the store valid at every
  step, and running it again is a re-defer, so a planner can run it
  repeatedly.
- **`implemented` is refused**, not demoted. The invariant has lineage; a
  defer would leave attached spans under a status that says no code exists.
  The existing path is `raki lineage detach` (demotes to `proposed` on the
  last span), then `defer`.
- **`invalid` is refused.** It marks a record that should not be relied on;
  planning work for it is a decision to revive it, which this command does
  not make.
- **`--claim` on an existing invariant** must be the stored claim link, or
  fills a missing one. A different claim is refused (exit 1): changing which
  claim an invariant implements is not a side effect of planning.
- **`--title` on an existing invariant is ignored.** It is a create-time
  value, and a planner that always passes it must not fail on the second run.

`--claim` / `--spec` go through `resolve_claim_link` before the store is
opened, as in `promote` and `invariant add`: same messages, same exit codes
(2, 66, 1). `--id`, `--trigger` and `--by` are required, stored trimmed, and
may not be empty or hold a control character (exit 2 with the usage line).

The store side is one mutator, `Store::defer_invariant`, which checks
everything before it changes anything and returns `DeferOutcome::Created` or
`DeferOutcome::Deferred { from }`. Refusals that are not about status
(another claim link, an empty trigger) are the new
`StoreError::DeferRejected`.

### 2. `lineage attach` implements a `deferred` invariant

The attach transition table of DEC-RAKI-003 D3 changes in one row:

| Status before attach | Before this record | Now |
|---|---|---|
| `proposed` | `implemented` | `implemented` |
| `implemented` | stays (span appended or refreshed) | unchanged |
| `deferred` | rejected (`RejectedStatus`) | `implemented`; `defer_trigger` and `defer_by` cleared |
| `invalid` | rejected (`RejectedStatus`) | unchanged |

`AttachOutcome::status_change` reports `(deferred, implemented)`, and the cli
prints `deferred → implemented`.

Attaching code is the statement that the work was done, which is what the
trigger was waiting for. Rejecting it forced a hand edit of the store for the
normal end of every planned item. The trigger and attribution are removed
because an `implemented` block with a `defer-trigger` line would describe two
states at once; the issue number stays in the history of the committed store.

`invalid` stays rejected: unlike `deferred` it is not a state that waits for
code.

#### 2a. `--title` on attach replaces the placeholder title (issue #95)

An invariant created by `invariant defer --claim` without `--title` is
titled `Planned work for <claim-id>`. Attach kept that title, so the first
product that planned with `defer` ended with implemented invariants named
"planned work", and the implementer fixed it by editing `store.txt` by hand.

```
raki lineage attach … [--title <text>]
```

| Status before attach | With `--title` |
|---|---|
| `deferred` | `implemented`, trigger and `defer-by` cleared, title replaced. No other field of the block and no other invariant changes. |
| `proposed`, `implemented` | Refused, exit 1, nothing written (no span added or refreshed). |
| `invalid`, unknown id | The existing refusals, unchanged. |

Without `--title` attach is unchanged for every status and keeps the stored
title.

- **On attach, not a separate `invariant retitle`.** The title becomes wrong
  at one moment, when the work lands, and that is the attach. One command
  keeps the store right at every step and adds no general "edit a field"
  surface to a store whose records are otherwise create-only.
- **Only on the `deferred → implemented` move.** A `proposed` invariant got
  its title from `promote` or `invariant add`, where a person or a candidate
  chose it; an `implemented` one is already relied on under its title.
  Renaming those is a different decision that this flag does not make. The
  rule is about the status, not the title text: a deferred invariant created
  with its own `--title` may be retitled too.
- **Refused, not ignored**, unlike `invariant defer --title` on an existing
  invariant. That flag is passed by planners on every run; this one is typed
  by the person who wants the title changed, and a silent no-op would leave
  the placeholder in place.

The value is validated in the cli like `invariant add --title` before the
store is opened (trimmed; missing, empty or a control character is exit 2
with the usage line). The store side is `Store::attach_lineage_with_title`
(`attach_lineage` is the same call with no title): it checks the id, the
`invalid` gate and the title gate before it changes anything, sets the title
together with the status flip, and reports a title on a non-deferred
invariant as the new `StoreError::TitleRejected`. The cli saves once.

### 3. `defer-by` is an optional store line

`Invariant` gets `defer_by: Option<String>`, written as `defer-by: <value>`
directly after `defer-trigger`, only when set. `Invariant::parse` reads an
absent line as `None`. A store without the line opens and re-saves
byte-identically, and a `deferred` block written by hand without it stays
valid: closure looks at `defer-trigger` only.

It is a separate line and not part of the trigger text because the trigger is
what a reader or tool matches on (`issue #14`), and because lineage records
already keep attribution in its own field (`attributed-by`).

## Alternatives considered

- **`invariant add --status deferred --trigger …`.** It covers create but not
  the move of an existing `proposed` invariant, and `add` is create-only by
  ADR-0006; a re-run would fail instead of updating the trigger.
- **Keep attach rejecting `deferred`, add `invariant undefer`.** Two commands
  for the normal end of planned work, and a `proposed` invariant in between
  that fails closure.
- **Keep the trigger after attach** as history. The block would then carry a
  trigger that no longer triggers anything, and `deferred-no-trigger` /
  coverage logic would need to know to ignore it.
- **No `--by`.** The issue asks for it, and a deferral is a decision someone
  made; `lineage attach` requires `--by` for the same reason.
- **A new status `planned`.** `deferred` + trigger already has the closure
  and coverage semantics that are needed; a fifth status would change the
  closure oracle, the JSON output and every consumer.

## Consequences

- A plan can be recorded with one command per claim, and `raki check
  --closure --spec <spec> --all-claims` then fails only on claims nobody
  planned or that are stuck at `proposed`.
- The store format gains the optional line `defer-by:`. A raki older than
  this record ignores unknown keys of an invariant block when it parses and
  drops the line on its next save; a store without the line is unchanged.
- A script that relied on `raki lineage attach` exiting 1 for a `deferred`
  invariant now gets exit 0 and a status change. No such use is known; the
  state could only be produced by a hand edit.
- `StoreError::RejectedStatus` no longer means "attach" only; its `Display`
  text drops the word `attach`. `StoreError` and `Invariant` gain a variant
  and a field, which is a source change for code that matches or builds them
  exhaustively (`hueraki-extract` and `hueraki-oracles` build `Invariant`
  and were updated with `defer_by: None`).
- `DEC-RAKI-003` lives in the requirements repository and is not edited by
  this change; D3 there should get a pointer to this record. ADR-0006 says
  that only `lineage attach` moves a hand-added invariant to `implemented`
  and that D3 is unchanged; the first still holds, the second is amended by
  this record.

### Known limits

- `raki lineage detach` of the last span demotes to `proposed`, also for an
  invariant that was `deferred` before the attach. The old trigger is gone;
  run `invariant defer` again if the work is planned again.
- The trigger is free text. Nothing checks that `issue #14` exists or is
  open, and nothing fires when it closes.
- `--by` is not checked to be an email address, as in `lineage attach`.
- `invariant defer` has no `--seam` / `--kind`. A created invariant gets the
  defaults of `invariant add`; use `invariant add` followed by `invariant
  defer` for other values.
- Out of scope: moving planning tools (`spec-plan`) to this command.

## References

- Issue #93; issue #95 (section 2a).
- DEC-RAKI-003 D2 (create paths), D3 (attach transitions); REQ-INV-005
  (closure).
- ADR-0004 (claim coverage `deferred`), ADR-0006 (`invariant add`,
  `detection: manual`).
- `docs/reference/cli.md`, section "Planned work: `invariant defer`".
- `crates/hueraki-cli/tests/invariant_defer.rs` and the inline tests of
  `crates/hueraki-spec/src/lib.rs`: `attach_implements_deferred_and_clears_trigger`,
  `attach_still_rejects_invalid`,
  `attach_with_title_retitles_a_deferred_invariant`,
  `attach_with_title_rejects_non_deferred_and_changes_nothing`,
  `defer_by_round_trips_and_is_optional`,
  `store_without_defer_by_resaves_byte_identically` and the
  `defer_*` tests of `Store::defer_invariant`.
