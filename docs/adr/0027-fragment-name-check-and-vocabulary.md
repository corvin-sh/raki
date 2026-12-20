---
id: "0027"
title: "Name word check: `propose` warns on a name that reaches no claim, `raki vocab` lists the names"
status: proposed
created: 2026-12-13
updated: 2026-12-13
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0027: Name word check: `propose` warns on a name that reaches no claim, `raki vocab` lists the names

## Context

`raki propose` reports the conflicts a fragment introduces. The solver
compares two assertions only when they are the same attribute under
overlapping subjects (ADR-0026). A fragment written in names the spec never
uses is therefore compared with nothing, and `propose` answered `ok` with
`introduced=0` (issue #150). The answer is true and it misleads: a rule that
contradicts an existing claim, written as `forall t : raki.InvariantTitle` /
`t.max_chars` against a spec that calls the same thing by another name,
passed as if it had been checked.

The same holds for a fragment that uses a known attribute under a subject
the spec never uses it under, and a fragment claim with no subject is
compared with claims under every subject, which its author may not expect.

An author, and above all an agent, also has no command that prints the names
a spec uses.

## Decision

### 1. The vocabulary of a spec

The vocabulary is read from the claims of the spec, whatever their status:

- an **entity** is the name after `subject` of a claim, or the type of a
  `forall` line of a claim that has at least one assertion;
- an **attribute** is the full attribute id of an assertion (ADR-0026
  section 1), with the entities of its block: the subject, the `forall`
  type, or both.

Values are not part of the vocabulary and are not checked. A typo in a value
(`shiped` for `shipped`) waits for the declared enums of issue #217.

### 2. The name check of `propose`

`raki propose` runs the name check on every fragment claim, that is, every
claim whose id the base does not have. The base is the spec, and with an
overlay spec the spec joined with the overlay spec. Names that only another
claim of the same fragment uses are not known names. A base with no claim
gives no name warning.

There are four kinds of name warning:

| Kind | When | `name` |
|---|---|---|
| `unknown_entity` | the `subject` of the fragment claim is the subject of no base claim, or its `forall` type is the `forall` type of no base claim | the subject or the type |
| `unknown_attribute` | the full attribute id of a fragment assertion is the same attribute as no base assertion | the full attribute id |
| `not_under_subject` | the attribute is the same attribute as base assertions, and none of them has a subject that overlaps the subject of the fragment assertion | the full attribute id |
| `no_subject` | the fragment assertion has neither a subject nor a `forall`, and every base assertion of the same attribute has a subject | the full attribute id |

"The same attribute" is the rule of ADR-0026 section 2, with the `requires`
exemption of its section 4, and "overlaps" is the subject rule of its
section 3: equal, or one side has none. The check calls the functions of
`hueraki-solver` that the conflict search calls; there is no second copy of
the rule. The profile and the guards of an assertion are not part of the
check.

A `not_under_subject` warning names the subject of the fragment and the
subjects the spec uses the attribute under. A `no_subject` warning says that
the claim is compared with claims under every subject, and names those
subjects. A subject-less claim is not unreachable: it overlaps every
subject, so the warning is about reaching more than the author may mean.

One warning is given per fragment claim, kind and name.

### 3. A name warning does not change the status

A fragment name that reaches no spec claim is reported, and the default
status and exit code of `propose` do not change: a run without
`--strict-names` has the stdout and the exit code it had before this ADR.

- Text: each warning is one stderr line,
  `raki propose: name warning: claim=<id> kind=<kind> name=<name>: <text>`.
- `--format json`: the same strings, without the `raki propose: ` prefix,
  are in `diagnostics`, and `summary.name_warnings` is an array of objects
  with `claim`, `kind`, `name` and `message`; a `not_under_subject` or
  `no_subject` object also has `spec_subjects`, and a `not_under_subject`
  object has `subject`. The key is absent when there is no warning.
- `propose --record` and the MCP `propose` tool report the same strings in
  `diagnostics` and store the proposal with the verdict they stored before.

### 4. `--strict-names`

With `--strict-names` a name warning is never status `ok`: the read-only
`propose` reports the status `name_warnings` and exits 1 when there is at
least one name warning, the fragment introduces no conflict and no fragment
claim is above the priority cap.

- `conflicts` and `priority_above_cap` take precedence over `name_warnings`.
- `name_warnings` takes precedence over `unknown` (exit 3) of a base with
  solver status `Unknown`: a name that reaches nothing is a finding about
  the fragment, whatever the solver could decide about the base.
- With no name warning the flag changes nothing.
- The flag has no value and is given at most once.
- `--strict-names` together with `--record` is a usage error (exit 64) and
  nothing is written: a stored proposal has the verdict `ok` or `conflicts`
  only.

`name_warnings` is a status of the `hueraki.spec-report.v2` envelope with
exit code 1. It is not an error status: `summary` and `items` are filled.

### 5. `raki vocab`

`raki vocab REQSPEC-PATH [--format json|text]` lists the entities and the
attributes of a spec. It prints one line for every entity, with `subject` or
`forall` for which of the two it is, and one line for every full attribute
id, with the entities it is used under. The lines are sorted. The command
exits 0 with the status `ok`, also for a spec with no claim, and writes
nothing.

```text
vocab: module=shop entities=2 attributes=2
entity shop.Order forall
entity shop.cart subject
attribute shop.Order.state under=shop.Order alias=shop.state
attribute shop.cart.max_items under=shop.cart
```

`alias` is printed for a `forall`-typed id: the id a claim under a `subject`
writes for the same attribute (ADR-0026 section 2). `under=-` is an
attribute of a block with neither `subject` nor `forall`.

`--format json` prints the spec-report envelope with `command` `vocab`,
which is the eleventh spec-report command. `summary` has `module`,
`entities`, `attributes` and `spec_version`; `items` has one object per
entity (`kind` `entity`, `name`, `role`) and per attribute (`kind`
`attribute`, `name`, `alias`, `under`).

The command reads one spec file. `--overlay-spec` is refused as for `rank`
and `axes`, and a trailing argument is a usage error (exit 64).

## Alternatives considered

- **Fail by default.** Rejected: a fragment that introduces a new entity is
  legitimate, and every caller of `propose` would break.
- **Check the last segment only.** Rejected: that is the rule ADR-0026
  removed; `erasure.days` would be "known" because `retention.days` is.
- **A copy of the attribute rule in the CLI.** Rejected: it drifts from the
  solver, and then the warning lies about what the solver compares.
- **Did-you-mean suggestions.** Left for issue #217: they need declared
  terms and enums.

## Consequences

- `raki.reqspec` gains `claim_propose_warns_on_unreachable_fragment_name`,
  `claim_strict_names_fails_on_name_warning` and
  `claim_vocab_lists_entities_and_attributes`.
- The envelope has eleven spec-report commands and one more status.
- An agent can run `raki vocab` before it writes a fragment, and a gate can
  run `propose --strict-names`.

### Limits left open

- **Values are not checked** (issue #217).
- **No `vocab` over two spec files** and no MCP `vocab` tool.
- **A new entity always warns.** A fragment that introduces a first claim
  about a new subject gets `unknown_entity`; with `--strict-names` it fails.
  The flag is for changes that must stay inside the existing names.

## Related

- ADR-0026: the full attribute id. ADR-0015: `propose --record`.
- Issue #150; issues #78, #215, #216, #217 (shared-glossary slice 1).
