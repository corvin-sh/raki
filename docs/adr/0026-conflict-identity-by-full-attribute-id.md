---
id: "0026"
title: "Conflict identity: two assertions are compared by the full attribute id"
status: proposed
created: 2026-12-13
updated: 2026-12-13
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0026: two assertions are compared by the full attribute id

## Context

The finite-domain solver compares two assertions only when they overlap.
Until this ADR the overlap test was: same profile, same last segment of the
property path, overlapping subjects, guards not disjoint (issue #149).

The last segment is too little. Under one subject, `retention.days == 30`
and `erasure.days == 7` share only `days`, and the solver reported a
conflict. So did `border.color == blue` against `text.color == white` under
`checkout.primary_cta`. Authors worked around it with flat, globally unique
attribute names (`raki.reqspec` does that). Issue #78, item G4 of the
shared-glossary design, asks to compare the full attribute id instead.

Constraints:

- `docs/examples/checkout.reqspec` keeps its demo conflict: `b.color` under
  `forall b : design_ui.Button` against `design_ui.color` under
  `subject checkout.primary_cta`.
- The `requires` exemption stays.
- No new ReqSpec grammar.

## Decision

### 1. The full attribute id

The full attribute id of an assertion is built from its written property
and the `forall` line of its block:

- When the block has `forall v : T` and the property starts with `v.`, the
  variable is replaced by its type: the id is `T.` followed by the rest of
  the property. The id is then *`forall`-typed*.
- In every other case the id is the property as written, and it is not
  `forall`-typed.

| Block | Property | Full attribute id | `forall`-typed |
|---|---|---|---|
| `forall b : design_ui.Button` | `b.color` | `design_ui.Button.color` | yes |
| `forall o : shop.Order` | `o.state` | `shop.Order.state` | yes |
| `forall o : shop.Order` | `shop.limit` | `shop.limit` | no |
| `subject checkout.primary_cta` | `design_ui.color` | `design_ui.color` | no |
| `subject checkout.primary_cta` | `border.color` | `border.color` | no |

The name of the variable is not part of the id: `a.state` and `b.state`
under two blocks with `forall … : shop.Order` are one attribute.

### 2. When two ids are the same attribute

Two full attribute ids are the same attribute when:

1. they are equal; or
2. exactly one of them is `forall`-typed, and that one, with the last
   segment of its `forall` type removed, equals the other
   (`design_ui.Button.color` without `Button` is `design_ui.color`).

Rule 2 is how an id written under a `subject` (or in a block with neither
`subject` nor `forall`) meets a `forall`-typed one. The subject carries no
type, so the solver cannot know that `checkout.primary_cta` is a
`design_ui.Button`. It takes the id written under the subject as the
attribute of *some* entity of the same namespace. A block with a `forall`
has no subject and so overlaps every subject, as before.

Two `forall`-typed ids are the same attribute only by rule 1: two blocks
conflict on `v.attr` only when both variables have the same `forall` type.

### 3. The overlap test

Two assertions are compared when all of these hold:

- same profile;
- same attribute (section 2);
- overlapping subjects: equal, or one side has none (unchanged; the match
  is exact, with no prefix and no hierarchy);
- guards not disjoint (issue #149, unchanged).

The equality, numeric-bound and membership passes all use this test, and so
does the `undecided contains` diagnostic.

### 4. The `requires` exemption stays

Two assertions whose properties both end in `requires` are compared as
before this ADR: by the last segment, whatever their profiles and whatever
the rest of the property path. The per-AC `requires` blocks and the
`divergent_requirement` kind depend on it.

### 5. The rule only narrows

Every pair that is the same attribute by section 2 has the same last
segment. So no pair of assertions that was not compared before is compared
now; the kinds and the ids of the conflicts that stay do not change. The
formula of a constraint is unchanged: the id is derived from the `property`
and `condition` fields it already holds.

## Alternatives considered

- **Exact match of the written property only.** Rejected: `b.color` and
  `design_ui.color` differ, the checkout demo conflict would disappear, and
  two `forall` blocks with different variable names would never meet.
- **Compare a `forall`-typed id with a subject id by last segment.**
  Rejected: that is the old rule for the most common pair.
- **Resolve the type of a subject.** Needs term declarations (issue #217).
  Until then a policy over `design_ui.Button` meets every subject that
  writes `design_ui.color`.
- **Add grammar that relates two attributes.** Out of scope, see below.

## Consequences

- `retention.days` and `erasure.days` under one subject do not conflict;
  `border.color` and `text.color` do not either.
- Two `forall` blocks of different types no longer conflict on an attribute
  of the same name. Before, such a pair was compared, and only the guard
  rule of #149 declined to call it disjoint.
- `raki.reqspec` gains `claim_different_attributes_do_not_conflict`.
- `docs/examples/checkout.reqspec` reports the same single conflict.

### Limits left open

- **No relation between different attributes (P-07).** "Keep receipts for
  seven years" against "erase personal data in 30 days" is a contradiction
  for a person, and two different attributes for the solver. Saying that
  two attributes constrain one another needs grammar and its own ADR.
- **Subject matching is exact (F-24).** A claim under `checkout.cta.label`
  is not reached by a claim under `checkout.cta`. No prefix, no hierarchy.
- **A subject has no type.** Section 2 rule 2 cannot tell a subject that is
  a `design_ui.Button` from one that is not (issue #217).

## Related

- ADR-0005: modality in the solver. Issue #149: disjoint guards.
- Issue #78; issues #215, #216, #217, #150 (shared-glossary slice 1).
