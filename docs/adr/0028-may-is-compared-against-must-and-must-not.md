---
id: "0028"
title: "A `may` assertion is compared against `must` and `must_not`"
status: proposed
created: 2026-12-13
updated: 2026-12-13
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0028: a `may` assertion is compared against `must` and `must_not`

## Context

ADR-0005 gave the solver a rule per modality. Its rule for `may` was: the
assertion takes no part in conflict search and can never be in a conflict.
The reason given was that a permission asserts nothing, so nothing can
contradict it.

The dev-loop research showed what that rule lets through (issue #215, item
G6 of the shared-glossary design). Two groups wrote "primary buttons may be
blue" against a spec whose brand rule says the colour of a primary button
must be `brand_green_600`. `raki propose` answered `ok` both times. The
author of the fragment believes blue is allowed. The rule says it is not.
One of the two is wrong, and nobody is told. The same holds for
`may order.cancel_after_ship == true` against
`must order.cancel_after_ship == false`.

This ADR amends the `may` row of ADR-0005 (section "Modality in the
solver") and the sentence "`may` never conflicts" of the same ADR. Every
other rule of ADR-0005 stays.

## Decision

### 1. What a `may` assertion means

`may x.y <op> V` is a permission: the author says that a state in which
`x.y <op> V` holds is allowed. A permission is contradicted when an
obligation on the same attribute rules out every such state.

### 2. The rule

A `may` assertion is compared with its written operator, and only against
an assertion whose modality is `must` or `must_not`. Such a pair is a
conflict when the two operators and values contradict one another under the
rules of the equality, numeric-bound and membership passes (the `must_not`
side is read with its negated operator, as before).
A pair in which one side is `may` and the other side is `may` or `should`
is never compared and is never a conflict, whatever its operators and
values.

| Assertions | Result |
|---|---|
| `must x.y == 30`, `may x.y == 7` | conflict: permits 7, requires 30 |
| `must_not x.y == 30`, `may x.y == 30` | conflict: permits 30, forbids 30 |
| `must x.y == 30`, `may x.y < 7` | conflict (numeric bound) |
| `must x.y == 30`, `may x.y != 7` | no conflict: 30 is not 7 |
| `must x.y == 30`, `may x.y > 7` | no conflict: 30 is above 7 |
| `must_not x.y == 30`, `may x.y == 7` | no conflict: 7 is not forbidden |
| `may x.y == 30`, `may x.y == 7` | not compared |
| `should x.y == 30`, `may x.y == 7` | not compared |

Membership: `may x.y contains V` is a positive membership. It conflicts
with `must_not x.y contains V` for the same value and with nothing else. A
`may contains` next to a `must contains` is no conflict. A pair of a
`contains` and a scalar assertion (`==`, `!=`, a bound) in which either
side is a `may` is not compared, gives no `undecided contains` diagnostic
and does not make the result `Unknown`.

Why not against `should`: a `should` is a preference, and a preference
already admits the other states. Why not against `may`: two permissions
never rule one another out.

### 3. The overlap test is unchanged

A `may` assertion is compared only when the overlap test of ADR-0026
section 3 holds: same profile, same full attribute id, overlapping
subjects, guards not disjoint. A `may` under a `where` guard that is
disjoint from the guard of the other side is not compared.

### 4. A `may` conflict is hard

A conflict with a `may` side has kind `hard_contradiction`. It is never
`soft_policy_conflict` and never `divergent_requirement`. It keeps the id
prefixes of its pass (`conflict_equality_`, `conflict_numeric_`,
`conflict_membership_`) and goes through the same priority resolution or
escalation as a conflict of two `must` assertions: the side with the higher
priority wins, and equal priorities escalate to the owners.

Reason: the obligation side is hard. If the permission were used, the
obligation would be broken, so the two texts cannot both stand. A soft kind
would say that the reader may leave the pair as it is, and that is the
silent pass this ADR removes. The author who meant a weaker statement has a
modality for it: `should`.

### 5. The explanation names the permission

The explanation of an equality or membership conflict uses the verb
`permits` for the `may` side and `requires` or `forbids` for the other:

```text
claim_a::assertion_a requires x.y Equals 30, while claim_b::assertion_b permits x.y Equals 7
```

### 6. No flag

The rule has no opt-in and no opt-out flag. A spec without a `may` line
gives the same result as before, constraint for constraint and conflict id
for conflict id. A spec with a `may` line may report conflicts it did not
report before; the changelog entry of the release says how to find them
(`grep` the spec for `may` lines, then run `raki conflicts`).

## Alternatives considered

- **Keep "`may` never conflicts".** Rejected: it is the silent pass of the
  context section.
- **Make a `may` conflict soft.** Rejected, see section 4.
- **Compare `may` against `should` too.** Rejected: a preference does not
  rule out the permitted state.
- **An opt-in flag for one release.** Rejected: the five spec files of this
  repository hold no `may` line, so the default costs nothing here, and a
  flag that defaults to off would keep the silent pass for every user who
  does not know the flag.
- **Read `may x == V` as "V is one allowed value among others" and report a
  conflict only when no state is left.** That is the rule of section 2 for
  `==`; for a bound it is the same emptiness test the numeric pass already
  runs. No second reading is needed.

## Consequences

- `raki propose` exits 1 for "primary buttons may be blue" against the
  brand colour rule, and for `may order.cancel_after_ship == true` against
  `must order.cancel_after_ship == false`.
- The solver unit test `may_never_conflicts` is replaced on purpose by
  tests of this rule. `modality_exit_codes` (CLI), `may_contains_is_sat`
  and `g3_modality` in `tools/agent-native-acceptance.sh` are updated.
- `raki.reqspec` gains `claim_may_conflicts_with_must_and_must_not`.
- `raki-declared.reqspec` loses the declared claim
  `claim_may_assertion_is_never_in_a_conflict` (pinned to line 113 of
  ADR-0005, which this ADR amends); the pins of the three other declared
  claims that cite the amended lines of ADR-0005 are renewed.
- Conflict ids of `must`/`must` and `must`/`should` pairs do not change.

### Limits left open

- A `may` with `derives_from`, `matches` or `always` is not decided, as for
  every modality.
- A `may contains` against a scalar obligation on the same attribute is not
  decided and is not reported as undecided.
- The numeric-bound explanation ("define incompatible numeric bounds") does
  not name the modalities.

## Dry run on the spec files of this repository

Issue #215 asks for the results of `raki solve` and `raki conflicts` before
and after the change, on five files. "Before" is the binary built from the
parent commit of the branch (`50664d7`), "after" the binary of this change.
`examples/raki-self.reqspec` is the file `make examples` generates.

| File | `may` lines | `solve` before | `solve` after | `conflicts` before | `conflicts` after |
|---|---|---|---|---|---|
| `raki.reqspec` | 0 | `status=Sat constraints=190 conflicts=0`, exit 0 | `status=Sat constraints=193 conflicts=0`, exit 0 | `no conflicts`, exit 0 | `no conflicts`, exit 0 |
| `raki-declared.reqspec` | 0 | `status=Sat constraints=1030 conflicts=0`, exit 0 | `status=Sat constraints=1028 conflicts=0`, exit 0 | `no conflicts`, exit 0 | `no conflicts`, exit 0 |
| `docs/examples/checkout.reqspec` | 0 | `status=Unsat constraints=8 conflicts=1`, exit 1 | the same | `status=Unsat conflicts=1` (`conflict_equality_532b7ebf1d34e6bb`, `hard_contradiction`), exit 1 | the same, same id |
| `docs/examples/checkout-next.reqspec` | 0 | `status=Unknown constraints=8 conflicts=0`, exit 3 | the same | `no conflicts`, exit 0 | the same |
| `examples/raki-self.reqspec` | 0 | `status=Sat constraints=0 conflicts=0`, exit 0 | the same | `no conflicts`, exit 0 | the same |

Result changes: 0 new conflicts, 0 changed statuses, 0 changed exit codes,
0 changed conflict ids. The `may` lines were counted with
`grep -cE '^\s*may\b' <file>`. The two constraint counts that differ are
edits of the spec files in the same change, not solver results: three
assertions of the new claim in `raki.reqspec`, and two assertions of the
withdrawn declared claim in `raki-declared.reqspec`.

## Related

- ADR-0005: modality in the solver (amended here). ADR-0026: overlap test.
- Issue #215; issues #82 and #89 (the rule this ADR reverses);
  issues #150, #78, #216, #217 (shared-glossary slice 1).
