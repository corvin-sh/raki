---
id: "0005"
title: "Claim status and assertion modality in the solver commands"
status: proposed
created: 2026-12-05
updated: 2026-12-15
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0005: Claim status and assertion modality in the solver commands

## Context

`raki conflicts` is the gate an agent uses to decide that a spec is free of
contradictions, and `raki propose` is the same gate for a fragment that is not
written yet. Before this record the solver read neither the status of a claim
nor the modality of an assertion (issues #74 and #82; probes against
`raki 0.4.0`):

- **Status was ignored.** A claim with `status rejected`, `status superseded`
  or `status waived` was solved like an accepted one. A conflict the owners
  had already decided could only be removed from the report by deleting or
  rewriting the losing assertion line by hand, which loses the record of what
  was decided.
- **Modality was ignored.** The parser stores the modality of a non-`must`
  assertion as the text `modality=<Name>` in `assertion.condition`, and nothing
  read it. `must x.y == 30` with `must_not x.y == 30` was no conflict;
  `must x.y == 30` with `must_not x.y == 7` was one; a `may` assertion
  conflicted like a `must`.
- **The value chose the profile.** For an assertion without an explicit
  profile the solver looked for `api.`, `design_ui.` and similar text in the
  property, the condition and the value. Two assertions on the same property
  land in different profiles when only one value contains `api.`, and
  assertions in different profiles are never compared: the conflict is hidden.
- **One contradiction was counted twice.** `x == 30` against `x == 7` was
  reported as an equality conflict and as a numeric conflict of the same two
  assertions.

What must not move: the conflict ids, labels and formulas of `must`
assertions (`docs/examples/checkout.reqspec` reports
`conflict_equality_532b7ebf1d34e6bb`), the default text output, and the
verbatim JSON blocks of `docs/reference/cli.md`, which
`crates/hueraki-cli/tests/doc_examples.rs` compares byte for byte.

## Decision

### 1. Inactive statuses are not solved

| Status | Takes part in conflict search |
|---|---|
| `proposed` | yes |
| `accepted` | yes |
| `rejected` | no |
| `superseded` | no |
| `waived` | no |

`proposed` stays active: a proposed claim must be able to conflict, that is
what `propose` is for.

The filter is in `hueraki-cli`, in the one function every spec command uses to
run the solver (`solve_document`). It applies to:

- `raki conflicts`, `raki resolve`, `raki propose`;
- the conflicts that `raki owner-inbox` and `raki lineage` derive from the
  same solver run.

It does not apply to:

- `raki check`: every claim is parsed, validated and counted;
- the lineage graph: an inactive claim keeps its node and its edges;
- `raki ingest --solve`: its claims are projected documents with their own
  lifecycle;
- `raki check --closure --spec`: claim coverage has its own status rule
  (ADR-0004).

`hueraki_solver::solve_claims` itself does not filter. It solves the claims it
is given; the caller decides which claims those are.

An inactive claim is left out whole. Its assertions are not compiled, so
`summary.constraints` of `conflicts` counts the active claims only, and an
unsupported operator in an inactive claim does not make the result `unknown`.

### 2. `summary.inactive_claims`

The JSON `summary` of `conflicts`, `resolve`, `propose`, `owner-inbox`
and `lineage` gets the key `inactive_claims`: the ids of the claims left out,
in document order. For `propose` these are the inactive claims of the spec and
of the fragment; for `owner-inbox` every inactive claim of the spec, whoever
owns it (it stays listed in `items`); for `lineage` the spec's inactive claims
for a node of any kind.

The key is present **only when at least one claim is inactive**. A spec
without inactive claims keeps its summary byte for byte. A consumer reads it
as "absent means empty".

`resolve` gets the key as well (issue #88): a caller that adjudicates conflicts
must be able to tell that the solver left a claim out, as it can for `conflicts`.

In text mode the same claims are named in one line on stderr
(`raki <command>: <n> inactive claim(s) not solved (…): <ids>`). Stdout is
unchanged.

### 3. Modality

The solver reads the modality from the `modality=<Name>` prefix of the
assertion condition. No prefix means `must`.

| Modality | Rule |
|---|---|
| `must` | Compared with its operator, as before. |
| `must_not` | Compared with the negated operator (table below). |
| `may` | *Amended by ADR-0028 (issue #215).* Compared with its operator against `must` and `must_not` assertions only; such a conflict is a `hard_contradiction`. Not compared against a `may` or a `should`. Before ADR-0028 it took no part in conflict search. |
| `should` | Compared with its operator, as `must`. A conflict with a `should` assertion on either side has kind `soft_policy_conflict`. |

Negation under `must_not`:

| Written | Compared as |
|---|---|
| `==` | `!=` |
| `!=` | `==` |
| `>` | `<=` |
| `>=` | `<` |
| `<` | `>=` |
| `<=` | `>` |

So `must x.y == 30` with `must_not x.y == 30` is a conflict, and
`must x.y == 30` with `must_not x.y == 7` is not.

**Operators without a negation.** `must_not` with `contains`, `derives_from`,
`matches` or `always` is not negated. Such an assertion takes no part in
conflict search. The backend does not decide these operators under any
modality, so the assertion is listed as `unsupported operator …` in the
solver diagnostics and, when no conflict is found, the solver status is
`unknown`, exactly as for the `must` form.

*Changed for `contains` by issue #87.* `contains` is now decided as set
membership: `must`/`should` `contains V` against `must_not contains V` of the
same value is a conflict (for `may` see ADR-0028), and the operator alone no
longer gives `unknown`. A `contains` that overlaps an `==`, `!=` or bound
assertion on the same property is still `unknown`. The rule is in
`docs/solver.md`, section Membership. The paragraph above still holds for
`derives_from`, `matches` and `always`.

**`requires`.** `requires` is not an operator. It is a property name
(`x.requires == "…"`), so the `==` row applies: `must_not x.requires == "A"`
conflicts with `must x.requires == "A"` and with nothing else. That conflict
has kind `hard_contradiction`. The kind `divergent_requirement` stays reserved
for two assertions that are both compared as `==` and disagree on the value.

The atom keeps the operator as written. The formula
(`operator=…;…;condition=modality=MustNot`), the label and therefore the
conflict id do not depend on the modality rules, and nothing changes for a
`must` assertion.

The explanation of an equality conflict names what each side does: `requires`
(`must`), `forbids` (`must_not`), `prefers` (`should`).

### 4. A soft-only result is still a failing result

A soft conflict is reported and counted like any other conflict. The kind is
the only difference. For a spec whose only conflict is soft:

| Command | Status | Exit code |
|---|---|---|
| `conflicts` | `conflicts` | 1 |
| `propose`, when the fragment introduces it | `conflicts` | 1 |
| `resolve` | `ok`; the conflict is adjudicated like a hard one and counted in `resolved` or `escalated` | 0 |

A caller that wants to let soft conflicts pass reads `items[].kind`. There is
no flag for it.

### 5. The profile is chosen by property and condition

For an assertion without an explicit profile, the solver looks for the
profile prefixes (`design_ui.`, `api.`, `lineage.`, `security.`,
`accessibility.`) in the property and the condition only. The value is not
read.

The existing exemption stays: two assertions on a `requires` property are
compared whatever their profiles are.

### 6. One contradiction, one conflict

A `numeric` conflict whose sorted set of assertion labels equals that of an
equality conflict is dropped. `must x.y == 30` with `must x.y == 7` is one
item, `conflict_equality_…`. The unsat core is the same as before.

### 7. No `--strict` on `conflicts` and `propose`

A solver status of `unknown` with no conflict is not a pass for `conflicts`
(issue #304): the envelope status is `unknown`,
and the exit code is 1, as for a listed conflict. A listed conflict
stays `conflicts` / exit 1 whatever the solver status is, and `sat` with no
conflict stays `ok` / exit 0. In text mode the run prints `solver could not
decide: <n> unsupported rule(s); run 'raki conflicts --explain'` and never
`no conflicts`. There is still no `--strict` flag on `conflicts` and
`propose`: the argument is refused with exit 64, as any unknown flag is.

The JSON `summary` of `conflicts` always carries `constraints`, `unsat_core`
(the conflicting rules, not guaranteed minimal) and `solver_diagnostics`
(the rules the solver could not model).

`conflicts --explain` adds the same facts to the text output: the `status=`
line, an `unsat_core=` line when the core is not empty, and one `diagnostic=`
line per solver diagnostic. It changes neither the exit code nor the JSON.

`propose` is not covered by the rule for `conflicts` (issue #218).
The read-only `propose`
solves the base on its own, without the fragment: the spec, or the spec
joined with the overlay spec. When the solver status of the base is
`unknown`, the fragment could not be judged, so the run never has the
status `ok`: with no introduced conflict and no claim above the priority
cap the status is `unknown` and the exit code is 3. An
introduced conflict the solver can see stays `conflicts` / exit 1, and a
claim above the cap stays `priority_above_cap` / exit 1. In all three cases
the report names the base status and the solver diagnostics: one
`base: status=Unknown diagnostic=...` line in text, `base_status` and
`base_solver_diagnostics` in the JSON `summary`. `propose --record` keeps
its verdict (`ok` or `conflicts`) and its exit codes.

## Considered Options

- **Filter inside `hueraki_solver::solve_claims`.** Rejected: `ingest --solve`
  and library callers pass claim sets with their own lifecycle, and the report
  could not say which claims were left out without a change of its public
  type. One helper in the CLI covers all four commands.
- **`inactive_claims` always present.** Rejected: it changes the summary of
  every spec and the documented JSON examples.
- **Soft-only result exits 0 for `conflicts`.** Rejected: before this record a
  `should` assertion conflicted like a `must` (exit 1), `conflicts` maps "any
  item" to exit 1, and a new meaning of exit 0 could not be told from the old
  one by a caller. The kind is machine-readable instead.
- **A new status or exit code for soft conflicts.** Rejected for the same
  reason, and because every consumer of the envelope would have to learn it.
- **Store the negated operator in the atom.** Rejected: the formula and the
  explanation would no longer show what the author wrote.
- **`conflicts --strict` / `propose --strict`.** Rejected: on this binary a
  trailing argument of `conflicts` is ignored, so an older or newer binary
  could not be told apart by the caller. Neither command needs the flag: on
  a solver status of `unknown` `conflicts` exits 1 and `propose` is never
  `ok` (section 7).
- **Full-property identity instead of the last path segment.** Out of scope:
  the bundled checkout example depends on the tail match.

## Consequences

- A conflict the owners decided is closed in the spec by `status superseded`
  or `status waived` in the header of the losing claim. The claim, its
  assertion and its source stay in the file.
- Specs with `must_not`, `may` or `should` assertions, or with a value that
  contains a profile prefix, can report other conflicts than before. Specs
  with `must` assertions only, no inactive claim and no such value report the
  same conflicts, except that a doubled numeric conflict is now one item.
- `summary.conflicts` and the length of `items` drop by one for each doubled
  pair. The ids of the conflicts that stay do not change.

### Known limits

- The parser writes `modality=<Name>` at the start of the condition slot and
  appends the `where` / `forall` text of the block after it
  (`modality=MustNot && forall b : design_ui.Button`), so a non-`must`
  assertion keeps a profile that only the condition names and is compared
  with its `must` twin. The formula of a non-`must` assertion inside such a
  block holds that longer condition text; a `must` formula is unchanged. The
  solver reads only the names the parser writes (`MustNot`, `Should`, `May`).
- Conditions are not interpreted. Two assertions under different `where`
  clauses are compared as if unconditional, as before.
- A `must_not` over an operator without a negation is not checked (section 3).
- A soft conflict is adjudicated by `resolve` with the same precedence as a
  hard one. The modality of the assertion is not a tier of that precedence;
  the hardness of the claim (`soft` modifier) is.

## References

- Issue #74 (umbrella) and issue #82 (this item).
- ADR-0004, the first item of the same umbrella.
- `docs/solver.md`, `docs/reference/cli.md`.
- `tools/agent-native-acceptance.sh`: `g3_status`, `g3_modality`,
  `g3_profile`, `g3_single_count`.
- `crates/hueraki-cli/tests/claim_status.rs` and the inline tests of
  `crates/hueraki-solver/src/lib.rs`.
