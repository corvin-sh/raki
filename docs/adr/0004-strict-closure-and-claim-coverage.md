---
id: "0004"
title: "Strict coverage, span states and claim coverage in raki check --coverage"
status: proposed
created: 2026-12-05
updated: 2026-12-05
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0004: Strict coverage, span states and claim coverage in raki check --coverage

## Context

`raki check --closure` is the gate an agent uses to decide that a claim is
implemented. Before this record it could pass without the thing it stands for
being true (issue #74; probes against `raki 0.4.0 (88bf01b)`):

- A span whose code was edited, truncated or deleted after `lineage attach`
  left the result at `failures=0`, exit 0. The only signal was a
  `semantic-drift:` line on stderr, printed under `--verbose` only, and
  nothing at all for a deleted file.
- A claim with no invariant passed, because the check looks at the invariants
  of the store and never at the claims of a spec.
- `--store /nonexistent` gave `total=0 failures=0`, exit 0, and `--store`
  without a value fell back to the default store without a word.

The default behaviour is relied on: existing process tests pin the table
stdout, the exit codes, and that a run without `--verbose` prints no
`semantic-drift:` line. DEC-RAKI-004 D3 defines the digest comparison as
advisory, and DEC-RAKI-005 defines the exit band (`0` / `1` for the result,
other codes for errors).

## Decision

Everything below is in `hueraki-cli`. `hueraki_oracles::closure_check` stays a
pure function over the parsed store and does not read files.

### 1. Every span has a state

`check --closure` reads each lineage span of each invariant and gives it
exactly one state. The first row that applies decides:

| State | When |
|---|---|
| `broken` | The file is outside the allowed roots, missing, not a regular file, or unreadable. |
| `out-of-range` | The file is readable and `line_end` is past its last line (also `line_start` 0, or `line_start` greater than `line_end`). |
| `changed` | The recomputed evidence digest differs from the stored one. |
| `ok` | A well-formed stored digest equals the recomputed one. |

**A span with a missing or malformed stored digest gets the state `changed`.**
It cannot be verified, and "not verifiable" must not count as `ok`: otherwise
a store without digests would pass the strict gate with no evidence at all.
`changed` is chosen over a fifth state because the remedy is the same as for a
real change (`lineage detach`, then `lineage attach`, which records a digest),
and because a consumer has four values to handle, not five.

`out-of-range` uses `line_end`, the rule the `(stale: broken target)`
annotation of `raki lineage` already uses.

Reading keeps the confinement of the semantic-drift advisory. A file outside
the allowed roots (the workspace root derived from the store path, or
`--upstream`) is reported `broken` without being opened, with the same reason
as a missing file. A non-regular file is never read. The file is streamed up to
the end of the span, and at most `MAX_TARGET_BYTES` (8 MiB) of it is held in
memory: the span's own lines. A span past the first 8 MiB of a large file is
therefore still found and verified; a cut read is never taken for the whole
file. A span whose own lines exceed 8 MiB cannot be verified and is `broken`.

A relative span file is resolved against the working directory, as before. The
same store checked from another directory reports those spans as `broken`.
Under `--strict` this fails closed. It is documented, not changed.

### 2. `--strict` makes a stale span a failure

With `--strict`, an invariant that would be `ok` and has at least one span
whose state is not `ok` is reported with status `stale-lineage`. It counts in
`failures`, and the command exits 1. Without `--strict` the same store reports
the entry as `ok`, with the same `failures` and exit code as before.

`stale-lineage` is a status string of the CLI. It is not a new
`hueraki_oracles::ClosureStatus` variant, because the oracle does not read
files and its enum is public API of another crate.

### 3. Additions to the closure JSON

```text
{"total":N,"failures":N,
 "entries":[{"id":"…","status":"…","reason":"…",
             "spans":[{"file":"…","line_start":N,"line_end":N,"state":"…"}]}],
 "span_states":{"ok":N,"changed":N,"out-of-range":N,"broken":N},
 "strict":true|false,
 "claims":[{"id":"…","status":"…","coverage":"…","invariants":["…"]}],
 "claim_failures":N}
```

- `spans` follows `reason` in every entry. `span_states` and `strict` follow
  `entries`. `claims` and `claim_failures` are present only with `--spec`.
- `total`, `failures`, `entries[].id`, `entries[].status` and
  `entries[].reason` keep their position, and without `--strict` their values.
- `strict` is `true` only when `--strict` was passed. A binary that does not
  know the flag exits 2, so `"strict":true` in the output proves that the
  strict rule was applied. Callers that depend on the rule check the key.

### 4. Claim coverage

`--spec <reqspec>` reports, for every claim of the spec, the invariants linked
to it (the invariant record or one of its lineage records carries
`claim: <id>`) and a coverage:

| Coverage | When |
|---|---|
| `none` | No invariant is linked. |
| `implemented` | At least one linked invariant has store status `implemented` and is `ok` in `entries`. |
| `deferred` | Every linked invariant has store status `deferred` and is `ok` (has a trigger). |
| `open` | Invariants are linked and neither row above applies. |

Under `--strict` a `stale-lineage` entry is not `ok`, so a stale span takes
its claim from `implemented` to `open`.

- `--spec` alone never adds a failure.
- `--claim <id>` fails unless the coverage of that claim is `implemented`.
  This is the gate of one task.
- `--all-claims` fails when a claim with status `accepted` or `proposed` has
  coverage `open` or `none`. `deferred` passes, as a deferred invariant with a
  trigger passes closure today. This is the gate of a whole plan.

Failing claims are counted in `claim_failures`, not in `failures`:
`failures` is documented as the number of invariant rows that are not `ok`.

### 5. `--require-nonempty` and `--store` without a value

`--require-nonempty` refuses a store with no invariant, which includes a
`--store` path that does not exist. `--store` without a value is a usage
error. Both were silent passes.

### 6. Exit codes

| Code | Meaning |
|---|---|
| 0 | `failures` is 0 and `claim_failures` is 0. |
| 1 | `failures` > 0 (with `--strict` this includes `stale-lineage`), or `claim_failures` > 0. |
| 2 | Unknown flag; `--store`, `--spec`, `--claim` or `--format` without a value; `--claim` or `--all-claims` without `--spec`; a `--claim` id that is not in the spec; `--require-nonempty` on a store with no invariant. |
| 65 | Malformed store, or the `--spec` file does not parse. |
| 66 | The `--spec` file (or the `--upstream` path) cannot be read. |
| 73 | Store IO error. |

An error never exits 0 or 1, and prints no report on stdout (DEC-RAKI-005).

### 7. Text mode and stderr

Table stdout is unchanged: `closure: total=N failures=N`, and with
`--verbose` one line per failing invariant.

- When at least one span is not `ok`, one line is written to stderr, with or
  without `--verbose`:
  `closure: <c> span(s) point at changed code, <o> out of range, <b> broken target(s); --verbose lists them, --strict fails on them`.
  It does not contain the token `semantic-drift:`, which stays reserved for
  the per-span lines of `--verbose`.
- With `--verbose`, one `broken-target: <invariant> <file>:<a>-<b> — <reason>`
  line for every `broken` or `out-of-range` span. This is the DEC-RAKI-003 D5
  warning that `raki check` did not print before.
- With `--verbose`, one
  `unverified-span: <invariant> <file>:<a>-<b> — <reason>` line for every
  `changed` span that has no stored digest. Such a span has no
  `semantic-drift:` line (there is nothing to compare), so without this line
  the summary would count a span that `--verbose` does not name.
- A failing claim is named on stderr.

## Considered Options

- **Fail on stale spans by default.** Rejected: it changes the exit code of
  existing stores and breaks DEC-RAKI-004 D3 and the tests that pin it. The
  flag is opt-in, and the `strict` key makes the opt-in checkable.
- **A fifth span state `unverified` for a missing digest.** Rejected, see
  section 1.
- **A new `ClosureStatus::StaleLineage` in `hueraki-oracles`.** Rejected: the
  oracle would have to read files, or the CLI would have to construct a
  variant the oracle never returns.
- **Compute span states only under `--strict` or `--verbose`.** Rejected: the
  default JSON would then say nothing about spans, and a consumer would have
  to run the check twice. The cost is file reads in the default run, confined
  and capped as described.
- **Claim coverage as a separate command.** Rejected: coverage depends on the
  closure status of the linked invariants, including the strict override, so
  one run has to compute both.

## Consequences

- The default run now reads span files (before: only under `--verbose`), and
  may print one more stderr line. Stdout in table mode, `failures` and the
  exit code are unchanged without the new flags.
- The default JSON has new keys. A consumer that compares the whole line, or
  that expects the object to end with the `entries` array, must be updated;
  one existing process test (`closure_json_unsatisfied_run_emits_envelope_and_suppresses_nudge`)
  pinned that suffix and now pins the new one. `docs/reference/cli.md` and
  `docs/drift-format.md` change in the same commit.
- A store attached before evidence digests existed fails `--strict` until its
  spans are re-attached.
- `tools/agent-native-acceptance.sh` checks the decisions of this record
  against a built binary.

## Not decided here

Issue #74 also asks for solver semantics: claim status (`rejected`,
`superseded`, `waived` not solved) and modality (`must_not`, `may`, `should`).
They are deferred to a follow-up issue and get their own record. This record
does not change `hueraki-solver`, `docs/solver.md`, or the `solve`,
`conflicts`, `resolve` and `propose` commands.
