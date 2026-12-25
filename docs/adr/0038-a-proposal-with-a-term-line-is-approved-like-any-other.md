---
id: "0038"
title: "A proposal that declares or extends a term is approved like any other proposal"
status: accepted
created: 2026-12-25
updated: 2026-12-25
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0038: a proposal that declares or extends a term is approved like any other

## Context

[ADR-0036](0036-term-extension-and-term-owner-approval.md) decided two things
in one record. A later text may repeat the header of a term and add `attr`
lines to it. And a proposal whose fragment has a `term` line is approved by
the owner of that term only, so a fragment may name one owner.

The owner of the project accepted the first: a claims file may extend a term
that the spec declares. The second was not accepted. Who may approve a change
of something that has an owner was deferred: in a team, or with a manager,
people other than the owner of a term approve each other's work, and a rule
that names the owner alone would refuse them. The rule was written into
ADR-0036 and into the code before that decision reached the change. Nothing
was released with it.

This record takes the two approval rules out and keeps the rest. It puts no
other rule in their place.

It replaces these places of ADR-0036. That file is not edited.

- Section 4, "One proposal, one term owner": replaced by section 2 below.
- Section 5, "The term owner approves": replaced by section 1 below.
- Section 8, the sentence "Section 5 holds: the owner of the term approves":
  replaced by section 1 below. The rest of section 8 holds.
- Section 6, the two sentences that give the owner as the reason for the
  check ("The owner is read from the fragment file of the proposal" and
  "would hide its `term` line"): the check holds as written, and section 3
  below gives its reason.
- Context, the point on [ADR-0022](0022-approval-alias-and-attested-line.md)
  section 3: that section holds again for every proposal. The point on
  [ADR-0015](0015-propose-approve-apply.md) section 5: `approve` gets one
  refusal more, that of section 6, not two.
- Consequences: `claim_declaration_proposal_approved_by_term_owner_only` is
  retired, `claim_undeclared_by_is_a_warning_not_a_refusal` holds for every
  proposal, and a pending proposal that declares a term is approved as every
  other one.
- Limits left open, "A term of two owners in one change needs two
  proposals": it needs one.

The rest of ADR-0036 holds: sections 1, 2, 3, 7 and 9, section 6 as said
above, and section 8 but for that one sentence.

## Decision

### 1. `approve --by` reads no `term` line

`raki approve --proposal P --by WHO` does for a proposal whose fragment has a
`term` line, for a new term or for an extension, what it does for every other
proposal. ADR-0022 holds for it as written:

- `WHO` is the alias or the declared email of a person: the approval is
  recorded with the alias of that person. Any declared person may approve.
  The owner that the `term` line names is not compared with `WHO`.
- `WHO` names nobody declared: the approval is recorded with the value as
  given, the exit code is 0, and stderr has the warning of ADR-0022 section
  3.

The people are those of the spec the proposal was checked against (ADR-0022
section 1); for a proposal that is routed to an overlay spec, those of the
public file and of the overlay file. A person that only the fragment declares
is not one of them: until `apply` has written the fragment, a `--by` that
names that person is a value that names nobody declared.

The `not_permitted` refusal of ADR-0036 section 5, for a `WHO` that is not
the owner of the term, is no longer given.

### 2. A fragment may name terms of more than one owner

`propose` stores a fragment whose `term` lines, new terms and extensions
together, name more than one owner. It is one proposal with one approval
record, and `apply` writes it as ADR-0036 section 7 says. The refusal ``the
claims file declares or extends terms of more than one owner`` is no longer
given.

### 3. The check of the stored fragment stays

`approve` compares the bytes of the fragment file with `fragment-sha256` of
the proposal record before it decides anything else, for every proposal, and
refuses a file that differs or cannot be read with `malformed_input`, exit 2
and nothing written (ADR-0036 section 6). The reason is the one that holds
without an owner rule: an approval is given for the text that `propose`
checked. A file changed after `propose` is refused where the approver is
asked, not only later at `apply`.

### 4. What does not change

- The parser, the refusals of ADR-0036 section 2, their messages of section
  3, the candidate text of section 7 and the overlay rules of section 8.
- No status value, no key of a JSON response, no exit code and no flag is
  added or removed. `not_permitted` stays a status of `approve` for its other
  refusals.
- The proposal record and the approval record have the lines they had.
- A stored approval is not judged again.

## Alternatives considered

- **Keep the owner rule until the question of who may approve is decided.**
  Rejected: the rule refuses what a team does every day, and a release with
  it would make every later answer a breaking change of `approve`.
- **Keep it as a warning: say on stderr that `WHO` is not the owner.**
  Rejected: it is a rule about who should approve under another name. This
  record adds none.
- **Keep "one owner per fragment" without the approval rule.** Rejected: its
  only reason was that one proposal has one approver who must be the owner.
- **Count a person that the fragment declares as declared.** Rejected: that
  was part of the owner rule, so that a new person could approve the new
  term of that person. Without that rule ADR-0022 section 1 is enough, and
  the people stay those of a spec that was written through an approval.
- **Edit ADR-0036.** Rejected: an accepted record is not edited in place.

## Consequences

- A team in which one person proposes a change of a term and another
  approves it works with `propose`, `approve` and `apply` as it does for a
  claim.
- The approval record of a proposal with a `term` line may name a person who
  does not own the term, and a value that names nobody. Whether a record
  counts is what the attested line of
  [ADR-0019](0019-attested-lines-and-approvals.md) answers, as for every
  record.
- In `raki.reqspec` the claim
  `declaration_proposal_approved_by_term_owner_only` has the status
  `superseded`, set through `propose --supersede`
  ([ADR-0035](0035-propose-supersede.md)), and
  `undeclared_by_is_a_warning_not_a_refusal` has no guard on `term` lines.
  The invariant of the retired claim stays in the store, with spans on the
  check of section 3.

### Limits left open

- **Who may approve a change of something that has an owner is decided
  later.** The owner, a member of the team of the owner, a manager, or any
  of them: raki has no rule for it today, for a term or for a claim.
- **`--by` does not prove who runs the command** (ADR-0022 section 4). A
  rule about who may approve needs an answer to that first, or it stops only
  a call that names the wrong person.
- **The owner of an `enum` is not written anywhere**, and **the definition
  of a term is compared as text**: both as in ADR-0036.

## Related

- ADR-0036: the term extension, which holds. ADR-0022: `--by`, the people
  and the approval record. ADR-0015 and ADR-0035: propose, approve, apply and
  the retirement of a claim. ADR-0019: the attested line.
