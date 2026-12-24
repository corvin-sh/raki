---
id: "0036"
title: "A declared term is a known name for `propose` and `show --names`"
status: proposed
created: 2026-12-25
updated: 2026-12-25
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0036: A declared term is a known name for `propose` and `show --names`

## Context

`raki propose` warns about a name that reaches no claim of the spec, and
`--strict-names` fails on it
([ADR-0027](0027-fragment-name-check-and-vocabulary.md)). The check reads the
claims only. A spec can also declare its words with `term` and `attr`
([ADR-0029](0029-term-and-enum-declarations.md)), and the first claim about
a declared word was still reported as `unknown_entity` and
`unknown_attribute`. So `--strict-names` could not be used for new rules, and
a declaration, which has an owner and a definition, counted for less than any
claim that happened to use the word.

This record adds to these places of earlier records. None of those files is
edited, and the rest of each holds unchanged.

- ADR-0027 section 1, the vocabulary, and the rows `unknown_entity` and
  `unknown_attribute` of section 2.
- ADR-0029, "Limits left open": the name warnings of `propose` now read the
  declared terms.
- [ADR-0033](0033-mcp-show-tool-and-strict-names.md) section 4, the list of
  `show --names`: it gets one more kind of item.

## Decision

### 1. The name check reads the declared terms

The terms are those of the base (the spec, joined with the overlay spec when
there is one) and those that the candidate itself declares. A `forall` type
names a term as in ADR-0029 section 4: `T` names the term whose name is `T`
or the last segment of `T`.

- A `forall` type that names a declared term is a known entity, unless claims
  in force of the base already use that term under other full types. Then the
  term stands for those types only: with `shop.Order` in use,
  `billing.Order` is `unknown_entity`, and the text names `shop.Order`. Its
  attributes are then not known through the term. A claim that the same
  proposal retires (ADR-0035) still counts as in force here, so that a
  replacement cannot move to another type unseen.
- Under such a type, an attribute on the `forall` variable that the term
  declares with an `attr` line is a known attribute. The name must be equal
  as a whole: `shipping.country` is not declared by `attr shipping : String`.
- An attribute that the term does not declare is known only when a claim
  of the base uses it, as before. Otherwise it is `unknown_attribute`, and
  the text also says "and is not declared by term" with its name.

The kinds, the status, the exit codes and the JSON keys do not change. A name
that only a claim of the candidate uses is still not a known name. A
`subject` names one thing and not a type, so no term makes it known. A base
with no claim still gives no name warning.

### 2. `show --names` lists the terms

After the subjects, the `forall` types and the attributes, `raki show SPEC
--names` lists every declared term, sorted by name. An item has `kind`
(`term`), `name` and `attributes`, the names of its `attr` lines in the order
written. The text line is `term NAME`, followed by ` attributes=A,B` when it
has any. A spec without a term has the list it had.

The list and the check read one vocabulary. The list is of one file, so the
terms of a candidate or of an overlay spec are not on it.

## Alternatives considered

- **List a term as a `forall` type.** Rejected: a term has no module prefix,
  and any type that ends in its name matches it. The reader would copy a name
  that is not a type of the spec.
- **Only the terms of the spec, not of the candidate.** Rejected: a new word
  and its first rule belong in one proposal. The approver sees both, and the
  declaration names an owner and a definition.
- **Check that a rule uses only declared attributes.** Rejected: a spec may
  declare a few of its words. An attribute that claims use already stays
  known.

## Consequences

- `--strict-names` can be used for a new rule: declare the word, then use it.
- A candidate can make a misspelt type pass by declaring the misspelt word.
  The declaration is in the candidate, where the approver can see it.
- "Known" no longer means "compared with a claim". The first claim about a
  declared word is compared with nothing, and there is no warning that says
  so.
- Two modules that each have an `Order` share the one term of the spec, as in
  ADR-0029. The first claim in force decides which full type the term makes
  known; the first claim about the second type gets a name warning.
