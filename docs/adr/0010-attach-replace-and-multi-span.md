---
id: "0010"
title: "Attach in replace mode and multi-span invariants"
status: proposed
created: 2026-12-06
updated: 2026-12-06
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0010: Attach in replace mode and multi-span invariants

## Context

`raki lineage attach` appends: a span whose identity key (`file`, lines,
`symbol`) is new for the invariant becomes one more lineage entry
(DEC-RAKI-003 D3). That is what makes an invariant with several spans
possible, and it is also what goes wrong after code moves: the attach with the
new range adds a second span, and the old one stays, reported `changed` or
`out-of-range`, until someone runs `raki lineage detach` with the old range.

Issue #102, from the same real-usage loop as ADR-0009, asks for two things:

1. a one-step way to say "this is where that span is now";
2. a stated way to cover a claim whose code is not contiguous.

The second already works and was only undocumented. The first needs a rule
for which stored span a new range replaces.

## Decision

### 1. `--replace` on a line-range attach

`raki lineage attach ... --lines C-D --replace` looks at the line-range
spans of `--invariant` in `--file` (the candidates) and:

| Candidates | Result |
|---|---|
| none | append, exactly as without `--replace` (including the `proposed`/`deferred` to `implemented` move) |
| one, same identity key | refresh in place, exactly as without `--replace` |
| one, other key | the new entry is stored in its place; stdout `replaced span FILE:A-B with FILE:C-D` |
| two or more | exit 1, nothing written, every candidate named on stderr |

The scope is one invariant and one file because that is the question the
operator answers when code moves: "the span of this rule in this file is now
here". A wider scope (all files) would turn a move of code between files into
a silent removal elsewhere; that case stays a detach and an attach.

### 2. Two or more candidates is a refusal, also for an equal range

With two line-range spans in the file the tool cannot know which one moved,
so it refuses and lists them. It refuses also when the new range equals one
of the stored ones. Picking "the other one" in the two-span case would be a
guess that removes a span, and a rule that depends on the count being exactly
two is hard to state. The operator has two exact tools: `raki lineage detach`
for the stale span, or attach without `--replace` to append.

### 3. Symbol-anchored spans are not candidates

A symbol-anchored span (ADR-0009) has the identity (`file`, `symbol`) and
finds its range again at every check; attaching it again refreshes it in
place. It has no stale range to replace, so:

- a symbol-anchored span is never removed and never counted by `--replace`;
- `--replace` without `--lines` is a usage error (exit 2) instead of a silent
  no-op, so a script does not believe it replaced something.

A span whose `anchor:` value this version does not know is not a candidate
either: its range cannot be trusted, so nothing is removed on its behalf.

### 4. The claim link survives the move

The replaced entry hands over its `claim` when the new attach has no
`--claim`; an explicit `--claim` wins. This is the rule of an in-place
refresh (issue #53) applied to a move: the code moved, what it implements did
not. Evidence, attribution, date, symbol label and digest are those of the
new attach, because they describe the new range.

### 5. The rule lives in the store, checks before mutation

`Store::attach_lineage_replacing` sits next to
`Store::attach_lineage_with_title` and shares its body. The order is: unknown
invariant, `invalid` status, title gate, then the candidate count; only then
is anything changed. The outcome is `AttachEntryAction::Replaced` with the
old range; the refusal is `StoreError::AmbiguousReplace` with the candidates.
The cli saves once, so the removal and the insertion are one write. A refused
attach therefore never removes the old span.

### 6. Multi-span invariants are the documented model

One invariant, and so one claim, may carry any number of spans in any number
of files, line-range and symbol-anchored mixed. Each span is judged on its
own; under `check --closure --strict` an invariant is `ok` only when every
span is `ok`. No grouping construct is added: the invariant is the group.
`docs/reference/cli.md`, section "Multi-span invariants", states this with a
tested example.

## Consequences

- Without `--replace` nothing changes: same stdout lines, same store bytes.
- `AttachEntryAction` and `StoreError` each gain a variant. Both are matched
  only in `hueraki-cli`.
- A move within a file is one command. A move to another file, or a file
  with several spans of one invariant, still needs `detach`; the refusal says
  so.

## Alternatives considered

- **`--replace A-B` naming the old range.** Exact, but it is `detach` plus
  `attach` with the same typing; the operator usually does not have the old
  range at hand, which is the reported pain.
- **Replace every span of the invariant in the file.** Destroys multi-span
  invariants, which decision 6 keeps.
- **Replace the nearest or overlapping span.** A heuristic; a wrong guess
  removes evidence without a trace.
