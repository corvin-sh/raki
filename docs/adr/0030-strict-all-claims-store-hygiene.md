---
id: "0030"
title: "Strict all-claims coverage counts orphan invariants and untagged tests/ spans"
status: proposed
created: 2026-12-15
updated: 2026-12-15
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0030: Strict all-claims coverage counts orphan invariants and untagged tests/ spans

## Context

Issue #292 (V4-006, V4-007; class-C decisions, option 4 and option 3 under
`--strict`). Two kinds of store record pass every closure gate today
without anyone looking at them: an invariant whose `claim:` id names no
claim of the spec, and a lineage span in a `tests/` directory that was
attached without `--span-kind`, so it reads as an `impl` span.

## Decision

`raki check --closure --strict --all-claims --spec <file>` counts two
store-hygiene problems as closure failures (exit 1, added to `failures`),
one stderr line each:

1. Orphan invariant: a store invariant whose `claim:` id is not declared in
   the `--spec` file. The line names the invariant and the claim id.
2. Untagged test span: a lineage span whose path has a `tests` directory
   component and has no `span-kind:` line. The line names the span
   (`path:lines`) and its invariant. The check only reports the gap; it
   never writes or sets a span kind.

Scope guard: both checks run only when `--strict`, `--all-claims` and
`--spec` are all given. Without `--strict`, with `--strict --claim ID`
alone, and inside `raki task finish` (which builds the strict closure over
the whole store) neither check runs, so one unrelated record cannot fail a
per-claim gate or a task. Spans outside a `tests/` directory, such as
inline `#[cfg(test)]` regions in `src/lib.rs`, are not checked.

## Consequences

The whole-store gate (`make verify`) now fails on a stray orphan or an
untagged `tests/` span; the fix is `raki invariant` / `raki lineage attach
--span-kind`. Undo: the checks are one added branch in the closure code;
reverting the commit restores the old behaviour. No store or spec data
changes.
