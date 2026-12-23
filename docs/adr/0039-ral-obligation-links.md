---
id: "0039"
title: "Link a claim to a field or proved obligation in a RAL receipt"
status: proposed
created: 2026-12-25
updated: 2026-12-25
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0039: Link a claim to a RAL receipt

## Context

A span can be fresh while the linked program admits 36000 minutes instead
of 60. A line or symbol anchor does not say which bound the program sets.

## Decision

An obligation anchor identifies a field or contract by file and path, not
by line. Require the latest check for that file and its saved verdicts.
Import `// satisfies MODULE.claim_name by Table.field` from frozen source
only after validating every link. A second import keeps the same identities;
report gone links without deleting them. Reject ambiguous manual anchors.

A field discharges a claim only if all its possible values meet the bound.
A proved obligation mentioning the attribute is declared enforcement, not a
proof of the claim. Compare working source to checked source and, in strict
mode, replay linked queries with Z3. Never trust a wrong saved verdict.

## Consequences

The existing store and MCP write protocol remain in use. In the schema of
`lineage_attach`, file and invariant are conditional on manual mode. Neither
an import nor a receipt approves a proposed requirement. A receipt directory
is a trusted compiler output: replay checks the supplied queries, not their
translation from the program, their origin, units or the intent of the owner.
A misspelled comment prefix is free text. Use the all-claims gate to catch a
missing implementation; review the reported gone links on each import.

## Optional implication and inventory checks

Require discharge only with strict replay and explicit claim selection.
An integer predicate must have a witness in the field domain, and imply
the claim without help from the transition guard. Reject unsupported
expressions rather than reading another bound attribute or arithmetic
as a ReqSpec literal. A postcondition speaks only about its transition.
An invariant concerns rows satisfying it and its preservation, not creation
of the initial state. Inventory unlinked named obligations without writing
to the store; the owner, not the checker, decides what requirement to add.

## Relational evidence

An invariant needs one preservation query per transition and transaction
participant of its table. Reject missing, duplicate and wrong-kind queries.
For a sum or difference over several integer fields, require a witness in
their declared domains. To credit the relation rather than the claimed
field's type, check that it excludes a violation even without that field's
range. Replay the compiler's queries separately. A bound on the resulting
row still applies only after the operation if it comes from a postcondition.

## Guarded relations

For an integer bound guarded by one enum comparison, resolve the variant
in the declared type of the guard field. Preserve grouping and the higher
precedence of `&&` over `||`. Apply the guard both to the witness and to
the search for violations. An impossible guard must not discharge a claim.

## Transition-local bounds

Distinguish parameters, the old row and the resulting row in an `ensure`.
For a two-state proof, replay the same transition's guard domain and its
postcondition. Keep the input ranges and all its `require` clauses but drop
the claimed output range when seeking a violation. Credit only that operation.
