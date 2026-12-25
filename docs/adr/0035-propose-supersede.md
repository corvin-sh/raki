---
id: "0035"
title: "`propose --supersede`: a proposal retires claims together with its new ones"
status: accepted
created: 2026-12-25
updated: 2026-12-25
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0035: `propose --supersede`: a proposal retires claims together with its new ones

## Context

A claim is never deleted. A claim that no longer holds gets the status
`superseded` in its head and is then no longer solved
([ADR-0005](0005-claim-status-and-modality-in-the-solver.md)). But no
command could set that status. `raki propose` adds text to the end of the spec
and refuses a claim id that is declared already, so a rule could not be
replaced through `propose`, `approve` and `apply`
([ADR-0015](0015-propose-approve-apply.md)). People edited the spec by hand
instead, without a check, an approver or a record. And the new rule, proposed
first, was reported as a conflict with the old one it was meant to replace.

This record changes these places of earlier records. None of those files is
edited, and the rest of each holds unchanged.

- ADR-0015 section 6, "The file is, byte for byte, the candidate text the
  checker evaluated at `propose`": this still holds, and section 1 below says
  what the candidate text is when claims are retired.
- ADR-0015 section 3, the lines of the proposal record: section 3 below adds
  one kind of line.
- ADR-0015 section 5, when `approve` is refused, and the lines of the approval
  record: section 3 below adds the confirmation of each retired claim.
- ADR-0015 section 9, the priority cap: section 4 below also counts the
  retired claims.
- [ADR-0016](0016-raki-mcp-stdio-server.md) section 4, the arguments of the
  `propose` and `approve` tools: section 5 below adds one to each.

## Decision

### 1. The flag and what it writes

`raki propose SPEC --claims FILE --supersede CLAIM-ID` names a claim of the
spec that the proposal retires. The flag can be given more than once, and in
both forms of the command, with and without `--record`.

The candidate text is the spec with the status `superseded` in the head of
each named claim, followed by the fragment. A head without a `status` line
gets the line `status superseded` after its last field, with the indentation
and the line end of that field. In a head with a `status` line only the word
is replaced. Every other byte of the spec stays. No claim is deleted.

The checker judges that text: a retired claim no longer counts, in the
conflicts the fragment introduces and in the ones the spec has. The names of
a retired claim stay known names (ADR-0027). The parse errors of the
fragment keep their line numbers.

Retiring a claim can also change the outcome of a conflict between two claims
that stay: a contribution with the guard `when CLAIM=accepted` counts only
while that claim is accepted. A contribution in the fragment can do the same.
When a proposal retires a claim, `propose` compares the winner of each such
conflict before and after the whole change and reports a difference, without
naming a cause, as an `outcome changed` line on stderr and in `diagnostics`,
and in JSON as `summary.changed_outcomes`. The status does not change.

`--claims` stays required. An empty fragment retires claims and adds nothing.

### 2. What is refused

Each of these is a usage error (exit 2), and nothing is stored:

- an id that the spec does not declare;
- an id that the spec declares more than once, because it does not say which
  claim is meant;
- a claim that is not in force: status `superseded`, `rejected` or `waived`;
- one id twice in a call;
- with an overlay spec, a claim of the file that the proposal does not write.
  One proposal writes one file
  ([ADR-0020](0020-overlay-spec-layering.md) section 8), and `--into` chooses
  it.

A fragment that declares the id of a retired claim again is refused as
before: the id stays taken.

### 3. The approver confirms each retired claim

The report of `propose` names each retired claim and the alias of its owner:
one text line `superseded_claim: claim=ID owner=ALIAS` each, and in JSON
`summary.superseded_claims`, an array of `{"claim","owner"}`.

`approve` needs `--retire CLAIM-ID` for each of these claims. To retire a claim
ends its conflicts, so without this a proposal could go round the
`--resolve` that an open conflict needs. A call that does not name every one
is refused (exit 2, `not_permitted`) and writes nothing; the message and the
JSON key `unconfirmed_claims` name the claims that are missing and their
owners. A `--retire` of a claim that the proposal does not retire, or the same
claim twice, is a usage error. The approval record gets one line
`retire-confirmed: ID ALIAS` per claim, after the `priority-raised` lines, and
the response of `approve` has the lines and the key `superseded_claims`.
Without `--supersede` the lines and the keys are absent, and every output is
what it was.

The proposal record keeps the list, one line `superseded-claim: ID ALIAS`
each, after the `priority-above-cap` lines. An older raki does not know the
line and refuses the record as malformed; it cannot apply half of the
proposal.

`apply` builds the candidate text from the spec, the list and the fragment and
compares it with the recorded `candidate-sha256`, as it did before. A list
that was edited after `propose` gives another text and is refused. `apply`
also compares the `retire-confirmed` lines of the approval record with the
list and refuses when they differ (`malformed_input`, nothing written). The
version of the spec, the token, its single use and the store lock are checked
as before. The idempotency key covers the flag, as it covers every argument.

### 4. The priority cap counts retired claims

A retired claim whose priority ranks above the cap is listed with the claims
above the cap, and `approve` needs `--allow-priority` for it. Without this
rule the cap could be passed by: a claim of priority `P1` that loses to a
`P0` claim would win by retiring it. The `approve` tool of `raki mcp` has no
argument for the cap, so such a claim is retired from the command line only.

### 5. MCP

The `propose` tool gets the optional argument `supersede`, an array of claim
ids, passed as one `--supersede` each. It works with `strict_names` too. The
`approve` tool gets the optional argument `retire`, passed as one `--retire`
each. Its refusal names the claims, so that an agent can put them before the
person and call again with what the person agreed to.

## Alternatives considered

- **Let the fragment redeclare the id.** Rejected: the old wording would be
  gone from the spec, and an id would mean two things over time.
- **A separate command that sets a status.** Rejected: old and new rule would
  then change in two writes with a wrong spec in between, and the second gate
  would need its own approval.
- **Name the ids inside the fragment.** Rejected: that needs new grammar in
  the claims text. A flag needs none.
- **Print the retired claims after the approval only.** Rejected: the approver
  would learn what was decided when it is recorded already.
- **Accept a retired claim that is `waived` or `rejected`.** Rejected: it is
  not in force, so there is nothing to replace, and its status says why.

## Consequences

- A rule can be replaced with a check, an approver and a record, in one
  write.
- There is no flag to put a retired claim back in force or to set another
  status. That is still an edit by hand.
- The invariants and spans of a retired claim stay in the store and stay
  linked to it. Moving them to the new claim is not part of this record.
- The owner of a retired claim is named, not asked. `approve` records who
  approved; it does not check that this is the owner.
- As with `--resolve`, an agent that can call `approve` can also name the
  claims. The record says that they were named, not that a person read them.
- A changed outcome is looked for only when the proposal retires a claim. A
  fragment that changes a winner without `--supersede` gets no such line.
- A changed outcome is reported by `propose` and not kept in the proposal
  record, so `approve` does not repeat it.
