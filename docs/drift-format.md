---
id: drift-format
title: "Drift Format"
status: stable
updated: 2026-06-22
tags: [reference, drift, port, format, on-disk]
---

# Drift Format

This document specifies the `.hueraki/port/drift.json` envelope that `raki port`
writes and `raki drift` reads. It is the on-disk contract for Level 1 candidate
ingestion. The envelope's typed primitive lives in `hueraki-spec`
(`PortDriftEnvelope`, `serialize_port_drift_envelope`,
`parse_port_drift_envelope`); the CLI builds and consumes it through that
primitive so the format cannot drift between the writer and the reader.

## Where the file lives

`raki port --upstream <up> --target <tgt>` scaffolds a port workspace under the
target's `.hueraki/port/` directory. One of the artifacts it writes is:

```
<target>/.hueraki/port/drift.json
```

`raki drift --upstream <up> --target <tgt>` reads that same file. The upstream
path is validated for consistency but the diff itself is computed from the
on-disk envelope, not by re-walking the upstream tree.

## Envelope

The envelope is a single JSON object with three keys, serialized spaceless with
a stable key order (`schema`, `invariants`, `candidates`):

```json
{"schema":1,"invariants":[],"candidates":[
  {"id":"INV-CAND-01f30d49e7504caf","upstream_ref":"src/lib.rs:1","seam":"resource","kind":"feature-presence","detection":"heuristic","confidence":0,"target_state":"not_linked"}
]}
```

| Field | Type | Meaning |
|---|---|---|
| `schema` | integer | Wire schema version. Always `1` (`PORT_DRIFT_SCHEMA_CURRENT`). Required: an envelope without the key, or with another value, is rejected. |
| `invariants` | array of `DriftEntry` | Hard-drift rows. **This is the array that determines whether `raki drift` reports drift** (exit `1`) or a clean run (exit `0`) — see [Exit-code semantics](#exit-code-semantics-of-raki-drift). The *count* of non-`matched` rows is reported in the table footer / derived from this array under `--format json`; it is not the exit code. Empty on a fresh port. |
| `candidates` | array of `CandidateDrift` | Candidate-drift rows — informational only. Never contributes to the exit code. |

### Example with populated `invariants`

The example above shows a fresh-port baseline (`"invariants":[]`). Once
obligations are verified, the `invariants` array carries `DriftEntry` rows. Here
is an envelope with one `matched` and one `missing` invariant alongside a
candidate, so a consumer can validate field names, order, and types against a
real shape:

```json
{"schema":1,"invariants":[{"invariant_id":"REQ-INV-001","status":"matched","evidence":"charset guard present in target validator","location":"src/checkout/validator.go:42","severity":"info"},{"invariant_id":"REQ-INV-002","status":"missing","evidence":"no length bound on order_id in target","location":"(target)","severity":"high"}],"candidates":[{"id":"INV-CAND-01f30d49e7504caf","upstream_ref":"src/lib.rs:1","seam":"resource","kind":"feature-presence","detection":"heuristic","confidence":0,"target_state":"not_linked"}]}
```

This is the **byte-exact on-disk shape**: a single spaceless line, top-level key
order `schema`, `invariants`, `candidates`; `DriftEntry` field order
`invariant_id`, `status`, `evidence`, `location`, `severity`; `CandidateDrift`
field order `id`, `upstream_ref`, `seam`, `kind`, `detection`, `confidence`,
`target_state` (the `detection` / `confidence` grading pair sits between `kind`
and `target_state`). It is produced
by `serialize_port_drift_envelope` in `hueraki-spec` and is what
`parse_port_drift_envelope` round-trips. (The fresh-port example above is line-
wrapped only for readability — the file itself is always a single line.)

For this envelope, `raki drift` exits `1` — **drift is present** (the one
`missing` row counts; the `matched` row does not, and the candidate never
contributes). The exit code signals *presence* (`0` clean
/ `1` drift), not the count: an envelope with five non-`matched` rows also exits
`1`. The count (here, `1`) appears in the table footer (`drift: 1 row(s) with
status != matched`); under `--format json` the consumer derives it as the number
of non-`matched` rows. `raki drift --format json` emits just the two
`DriftEntry` objects as a bare array (matched rows included — the consumer
filters):

```json
[{"invariant_id":"REQ-INV-001","status":"matched","evidence":"charset guard present in target validator","location":"src/checkout/validator.go:42","severity":"info"},{"invariant_id":"REQ-INV-002","status":"missing","evidence":"no length bound on order_id in target","location":"(target)","severity":"high"}]
```

### `DriftEntry` (the `invariants` array)

Each hard-drift row is a curated, verified obligation. The schema reuses the
existing drift-entry type:

| Field | Type | Meaning |
|---|---|---|
| `invariant_id` | string | The authored `REQ-INV-*` invariant this row tracks. |
| `status` | string | One of `matched`, `missing`, `partial`, `divergent`. |
| `evidence` | string | Why the status was assigned. |
| `location` | string | Where in the target tree the check resolved (or `(target)` when absent). |
| `severity` | string | **Consumer-opaque — for display only; do NOT compare programmatically.** In the walking skeleton this is a free-form string with no closed enum and no parser validation (`hueraki-spec` accepts any value; see `DriftEntry::severity`). The in-tree test fixtures use `info` / `med` / `high` / `low`, but those values are illustrative, **not** a contract — a closed severity enum is deferred until REQ-INV-004 / 005 ship. Treat the field as an opaque label until then. |

On a fresh `raki port` this array is **empty** — a port has detected candidates,
not yet verified obligations, so it computes zero hard drift.

### `CandidateDrift` (the `candidates` array)

Each candidate-drift row mirrors the subset of a detected `Invariant` that the
first-run baseline carries, plus a reconciliation state:

| Field | Type | Meaning |
|---|---|---|
| `id` | string | Deterministic candidate id, `INV-CAND-<16hex>`. Re-runs upsert by id. |
| `upstream_ref` | string | Provenance reference. Reuses the invariant `upstream_ref` convention; there is no separate provenance field. Per REQ-INV-002 this may be **either** a `file:line` reference (e.g. `src/lib.rs:42`) **or** a symbol reference (e.g. `RES-XPROD-INV-001`). Consumers must accept both shapes. |
| `seam` | string | Architectural seam the candidate touches. One of `wire`, `storage`, `model`, `resource`, `auth`, `concurrency`. |
| `kind` | string | Enforcement-intent category. One of `charset`, `bound`, `validation`, `feature-presence`, `observability`, `redaction`. |
| `detection` | string | How the candidate was found One of `tag`, `signature`, `heuristic` — graded by reach `tag` > `signature` > `heuristic`. Required. |
| `confidence` | integer | Detection strength, `0..3` (bounded by `INVARIANT_CONFIDENCE_MAX = 3`). Emitted as a bare JSON number. Required. |
| `target_state` | string | Reconciliation state. Currently always `not_linked` on a fresh port. |

**`drift.json` candidates are now self-describing for grading.** Each `CandidateDrift` row carries `detection` and `confidence` inline, so a consumer reading `drift.json` *alone* — without the sibling `graph.json` — keeps the full candidate-grading signal: `detection` is how the candidate was found (graded by reach `tag` > `signature` > `heuristic`) and `confidence` is the `0..3` strength. `graph.json` still carries the full typed `Invariant` nodes for everything else, but per-candidate grading no longer requires reading it. Both fields are required: a candidate object without `detection` or without `confidence` is rejected, like one without any other field.

There is also **no `status` field** on a `CandidateDrift` row. Every entry in the `candidates` array is, by definition, `status: proposed`: array membership **is** the proposed signal. Consumers infer `proposed` from the fact that a row appears in `candidates`; it is never a per-entry wire field. See the [cross-product consumer note](#cross-product-consumer-note-informational).

## `target_state: not_linked` semantics

`not_linked` means **candidate drift, unverified** — a heuristically detected
candidate that has not yet been linked to an authored `REQ-INV-*` invariant. It
is explicitly **not** a proven obligation and **not** a hard `missing`:

- Candidates are confidence-scored proposals with provenance, never proofs
  (the port-mode ingestion decision).
- They keep closure-check (REQ-INV-005) honest: a candidate stays `proposed`
  and is surfaced for human authoring (the `req-inv-drafts/` scaffold) rather
  than silently relabeled as implemented.
- They do **not** contribute to the `raki drift` exit code. They are reported
  as an operator-facing count only:

  ```
  raki drift: 9 candidate(s) not yet linked (candidate drift baseline; run `raki lineage` to attach).
  ```

The hard-drift / exit-code path is the `invariants` array, never `candidates`.

## Exit-code semantics of `raki drift`

> **Breaking change.** `raki drift`'s exit code is no longer
> the drift *count* — it is now **presence**: `0` = no drift, `1` = drift
> present, regardless of how many rows drifted. Any script that read the exit
> code as a count **must change**:
>
> - "did anything drift?" — replace count comparisons like `[ $? -gt 0 ]` or
>   `[ $? -gt 3 ]` with **`[ $? -eq 1 ]`** (and treat `≥ 2` as an operational
>   error, not drift).
> - "how many rows drifted?" — the count is no longer in the exit code. Parse the
>   `--format table` footer line (`drift: N row(s) with status != matched`) on
>   stdout, or use `--format json` and count the rows whose `status != matched`.
>
> **Audit target:** the `apex diff-references` wrapper (REQ-INV-010) shells out to
> `raki drift` and should be audited for count-as-exit-code assumptions and
> migrated to the presence contract. (Flagged for the apex maintainers — this document has not
> audited the apex call site here.)

`raki drift` reports **presence**, not a count. A completed run exits `0`
(no drift) or `1` (drift present); every error exits `2`. The earlier
"exit code = drift count, clamped to 255" contract was removed because the
count band (`1..N`) numerically aliased the command's own error codes, making a
count indistinguishable from an error.

| Exit code | Meaning |
|---|---|
| `0` | ok: completed run, **no drift** — every `invariants` row is `matched` (or the array is empty, e.g. a fresh port). `not_linked` candidates never affect this. |
| `1` | findings: completed run, **drift present** — at least one `invariants` row is `missing`, `partial`, or `divergent`. The *number* of such rows does not change the exit code (one row or fifty → still `1`). |
| `2` | raki error: a usage error (missing `--upstream` / `--target`, unknown flag, unknown `--format` value, a flag without its value or given twice); `drift.json` is malformed or missing (run `raki port` first to scaffold the workspace); an I/O error reading it; the upstream path does not exist; or an **upstream mismatch**: `--upstream` is not the directory the last `raki port` scanned — see [Upstream-mismatch refusal](#upstream-mismatch-refusal). |

This matches `raki help drift`: `0` no drift, `1` drift, `2` error.
Because a `1` exit signals drift and every
error exits `2`, `raki drift` is usable directly as a CI gate: it fails
the build exactly when a verified invariant is missing, partial, or divergent in
the target tree, and a non-drift failure (bad args, missing/garbled stub) is
distinguishable by its higher code.

### Upstream-mismatch refusal

`drift.json` describes the directory the last `raki port` scanned, not the
`--upstream` of the `raki drift` call. `raki port` records that directory in
the store under the target as `port-upstream-root`, relative to the target
directory (`.`, `crates/core`, `../upstream`; ADR-0006). When
`<target>/.hueraki/store` holds such a relative value and it resolves, against
the target, to a different directory than `--upstream`, `raki drift` exits
**`2`** before it prints anything to stdout. The stderr message names both
directories and the command to run:

```text
raki drift: --upstream /work/other is not the directory the last `raki port` scanned.
The store at ./.hueraki/store records /work/app (port-upstream-root: .), so .hueraki/port/drift.json describes that directory, not /work/other.
Run `raki port --upstream ../other --target .` to scan it, then run `raki drift` again.
```

The check compares canonical directories, so any spelling of the recorded
directory is accepted. It does not apply, and `raki drift` behaves as before,
when the store has no `port-upstream-root`, when the store cannot be read, and
when the recorded value is an absolute path written by an older raki (the next
`raki port` replaces it by the relative form). The recorded value is never
used as a read root.

### Precedence — errors dominate drift

Any operational error **dominates** the drift presence band: an error exits
`2`, and drift is at most `1`, so they can
never collide. The ordering is structural, not merely conventional — every error
arm in `drift_report` (`crates/hueraki-cli/src/main.rs`) calls `process::exit`
**before** the drift presence check runs (which itself runs after
`render_drift`). So an error always returns its own code (`2`) and never
collapses to `1`; `raki drift` never both hits an error condition and reports
drift presence in the same run.

In short: **error → `2`; `1` only for a completed run with `≥ 1` non-`matched`
row; `0` for a completed clean run.** The count of non-`matched` rows is surfaced
separately — see [The drift count](#the-drift-count-stdout-footer--json-rows)
below.

### The drift count (stdout footer / JSON rows)

The count is still visible, just not as the exit code:

- **`--format table`** prints a footer line on **stdout** stating the count for
  every run (clean or drifted):

  ```
  drift: 2 row(s) with status != matched
  ```

  A clean run prints `drift: 0 row(s) with status != matched`.
- **`--format json`** emits the full `invariants` array (matched rows included);
  the consumer derives the count as the number of rows whose `status != matched`.

Because the count no longer maps to the exit code, the former POSIX 8-bit
truncation hazard (a count of `256` wrapping to `0` at the shell) is gone
entirely — the exit code is now always one of the small fixed set above.

### `--format json` — machine-readable output

`raki drift` accepts `--format json|table` (default `table`). The `json` form is
the contract for programmatic consumers:

- It emits a **bare JSON array of `DriftEntry` objects** — the `invariants`
  array only. It is **not** the full envelope and it does **not** include
  `candidates`.
- Each object uses the fixed `DriftEntry` field order
  `invariant_id`, `status`, `evidence`, `location`, `severity` (matching
  `DriftEntry::to_json`).
- Output is spaceless and emitted on a single line on **stdout**.

```json
[{"invariant_id":"REQ-INV-001","status":"missing","evidence":"no charset guard found in target validator","location":"src/checkout/validator.go:42","severity":"high"}]
```

**Candidate asymmetry (be aware).** The candidate count is surfaced **only** on
stderr as a human-readable line (`raki drift: N candidate(s) not yet linked …`);
candidates never appear in the `--format json` array. A JSON consumer that needs
candidate data must read `drift.json` (the `candidates` array) or `graph.json`
directly — do not write a parser that expects candidates inside the `raki drift
--format json` output.

The exit code is unchanged by `--format`: `json` and `table` both exit `0` (no
drift) or `1` (drift present) per the
[presence contract](#exit-code-semantics-of-raki-drift). The difference is only
in *where* the count surfaces — the `table` footer on stdout, or derived from the
non-`matched` rows of the `json` array.

## Semantic-drift advisory (`evidence_digest`)

Alongside the port-mode drift report, `raki drift` (and `raki lineage`, and
`raki check --coverage --verbose`) emits an **advisory** when a lineage entry's
recorded code span has *changed content* since it was attached, even though its
line numbers are still in range. This is distinct from the
broken-target annotation: broken-target catches a vanished file
or an out-of-range span; semantic-drift catches an intact span whose bytes
changed under it.

Each lineage entry can carry an `evidence_digest` — the FNV-1a-64 hash of the
raw bytes of its span, captured at `raki lineage attach` time. On a later run,
the tool recomputes the digest of the current span and, if it differs, prints to
**stderr**:

```
semantic-drift: lineage for REQ-INV-001 at src/checkout/validator.rs:42-58 points at changed code since attach (digest 1a2b3c4d..→ 9f8e7d6c..); re-attach to confirm
```

This signal is **advisory only**: it never changes any exit code (in particular
it never affects the default `raki check --coverage` pass/fail, and never
increments the coverage failure count), and at `raki check --coverage` it is shown
only under `--verbose`. Entries with no captured digest (legacy lineage, or a file
that was unreadable / not a regular file at attach time) emit no
`semantic-drift:` line until re-attached.

`raki check --coverage --strict` is the opt-in gate on the same comparison: there
a span whose state is not `ok` fails the run. The closure report counts a span
with no captured digest as `changed`. See "Span states" below.

**Store location (`raki drift --store`).** When the advisory runs under
`raki drift`, it scans the spec store at `--store <dir>` if given, otherwise the
default `<target>/.hueraki/store`. Pass `--store` when your spec store lives
outside the target tree (parallel to `raki lineage --store` / `raki check
--store`) — without it, a store kept elsewhere would never be scanned and no
advisories would surface. `raki lineage` and `raki check --coverage` take the same
`--store` flag and already default to `./.hueraki/store`.

**Non-regular targets are never read (DoS guard).** Before reading a lineage
target to compute or compare a digest, the cli requires a **regular file**. A
target that is a FIFO/named pipe, device, socket, or directory is treated as a
broken target (no digest captured at attach; no semantic-drift signal at check /
lineage / drift) rather than read — reading a FIFO would hang the process
indefinitely and a special device such as `/dev/zero` could exhaust memory.

**Operator note — line endings (Windows / `core.autocrlf`).** The digest
comparison is **byte-exact and preserves line terminators** (no CRLF/LF
normalization). On Windows with `git config
core.autocrlf=true`, a digest captured against LF endings will *not* match a CRLF
working-tree checkout, so the advisory will fire (a **false** positive) on every
run even when the logical content is unchanged. For repositories that use lineage
digests, set a consistent line-ending policy — e.g. a `.gitattributes` entry such
as `* text=lf` (normalize to LF) or `* -text` (disable autocrlf conversion) — so
the attached bytes and the checked-out bytes agree.

## One schema, no legacy envelope

The parser reads schema `1` and nothing else.
An envelope without `"schema":1` is rejected: the bare `{}` object, the
walking-skeleton form `{"invariants":[ ... ]}` that predates the `schema`
and `candidates` keys, and an envelope with any other `schema` value.
A command that reads `.hueraki/port/drift.json` (`raki drift`,
`raki drift --gate`) exits `2` on such a file and names the reason on
stderr. To get a current file, run `raki port` again.

The parser is strict in every other respect too: it fully types the
`candidates` array (validating `seam`, `kind`, `detection`, `confidence` and
`target_state`, and rejecting unknown or missing candidate fields), rejects
unknown top-level envelope keys (`unknown envelope key …`), and accepts only
a bare integer for `schema`. An artifact it does not understand fails
loudly; no candidate is dropped silently.

### Evolving the format

- The `schema` integer is the **version signal**. Readers understand
  `schema 1`.
- A future `schema: 2` will be **rejected** by every current reader.
  There is **no** lenient "parse what you know, drop the rest" behavior.
- Therefore a schema bump is a **breaking change requiring coordinated consumer
  upgrade**. Producers must not emit `schema: 2` artifacts until every reader
  has been upgraded to understand them.

## Coverage JSON output (`raki check --coverage --format json`)

`raki check --coverage` accepts `--format json|table` (default `table`).
The two formats share the same exit band — `0` coverage satisfied / `1`
coverage not satisfied / `2` raki error — and differ only in what goes on
stdout. This section documents the JSON envelope; the table form on stdout is
the `coverage: total=N failures=N claim_failures=M` footer plus a
`--verbose` per-failure enumeration.

Span states, `--strict`, claim coverage (`--spec`, `--claim`, `--all-claims`)
and `--require-nonempty` are recorded in
`docs/adr/0004-strict-closure-and-claim-coverage.md`.

> **Sibling format, not an alias.** This envelope is structurally distinct
> from the `raki drift --format json` array above — closure JSON is an
> *object* with `total`, `failures`, and `entries`; drift JSON is a *bare
> array* of `DriftEntry` objects. The two commands answer different questions
> (does every authored invariant satisfy its closure predicate vs. does the
> port-mode drift envelope hold non-`matched` rows) and intentionally do not
> share a wire schema. A `jq` consumer cannot use one pipeline for both.

### Wire shape

The envelope is a single JSON object emitted on a single spaceless line on
stdout. Top-level key order is fixed: `total`, `failures`, `entries`,
`span_states`, `strict`, and with `--spec` also `claims`, `claim_failures`:

```json
{"total":2,"failures":1,"entries":[{"id":"REQ-INV-001","status":"ok","reason":"covered","spans":[{"file":"src/lib.rs","line_start":1,"line_end":2,"state":"ok"}]},{"id":"REQ-INV-002","status":"missing-lineage","reason":"no LineageEntry rows for this invariant","spans":[]}],"span_states":{"ok":1,"changed":0,"out-of-range":0,"broken":0},"strict":false}
```

`total`, `failures`, `entries` and, in each entry, `id`, `status`, `reason`
are the keys the envelope had before span states were added. They keep their position, and
without `--strict` their values. Every other key is an addition; a consumer
that reads keys by name is not affected.

| Field | Type | Meaning |
|---|---|---|
| `total` | integer | Number of invariants in the store — equals `entries.len()`. Always present, including on an empty store (`0`). |
| `failures` | integer | Number of `entries` whose `status != "ok"`. Same value as the table footer's `failures=N`. Drives the exit code under the presence band (`failures > 0 → exit 1`). |
| `entries` | array of objects | One row per invariant in the store, **including satisfied (`status: ok`) rows** — the JSON form is the full report, not the failures-only subset that `--verbose` table prints. Empty array on an empty store. |
| `span_states` | object | Number of spans per state over all entries. Always the four keys `ok`, `changed`, `out-of-range`, `broken`, in that order. |
| `strict` | boolean | `true` only when `--strict` was passed. A binary without span states exits 2 on `--strict`, so `"strict":true` in the output proves the strict rule was applied. |
| `claims` | array of objects | Only with `--spec`: one object per claim of the spec, in the order of the spec. |
| `claim_failures` | integer | Only with `--spec`: number of claims that fail `--claim` or `--all-claims` (a claim that fails both counts once). `0` when neither flag is given. Not included in `failures`. |
| `unreferenced_symbols` | integer | Only with `--callers`: number of spans whose `callers` value is `unreferenced`. Always the last key. See [Caller scan](#caller-scan---callers). |

Each `entries[*]` object uses the fixed field order `id`, `status`, `reason`,
`spans`:

| Field | Type | Meaning |
|---|---|---|
| `id` | string | The authored `REQ-INV-*` invariant id from the spec store. |
| `status` | string | Kebab-case mapping of `hueraki_oracles::ClosureStatus`: `ok`, `missing-lineage`, `incomplete-lineage`, `deferred-no-trigger`, `invalid-status`, `adv-cov-unsatisfied`; or, only under `--strict`, `stale-lineage`; or, only under `--strict` with `--callers`, `unreferenced-symbol`. |
| `reason` | string | Short one-line human-readable string per status — display-only and CLI-owned, not a wire contract a consumer should pattern-match on; gate logic on `status` instead. The current reason set is documented inline in `hueraki-cli` (`closure_status_reason`) and may be reworded; treat the value as a free-form label. |
| `spans` | array of objects | One object per lineage record of the invariant, in store order: `file` (string, as stored), `line_start`, `line_end` (integers, 1-based, inclusive), `state` (string, see below), and only with `--callers` a fifth key `callers` (string: `referenced`, `unreferenced` or `not-checked`) after `state`. Empty when the invariant has no lineage. |

### Span states

`state` is exactly one of four values. The checks run in this order and the
first that applies decides:

| `state` | When |
|---|---|
| `broken` | The file is outside the allowed roots, is missing, is not a regular file (directory, FIFO, device), or cannot be read. A file outside the allowed roots is never opened, and it gets the same state and the same reason as a missing file. |
| `out-of-range` | The file can be read, and `line_end` is past its last line (or `line_start` is 0 or greater than `line_end`). |
| `changed` | The digest of the current span differs from the stored `evidence_digest`. Also: the stored digest is missing or is not 16 lowercase hex characters. Such a span cannot be verified, so it is never `ok`; `lineage detach` and `lineage attach` record a digest. |
| `ok` | A well-formed stored digest equals the digest of the current span. |

**Symbol-anchored spans.** A span attached without `--lines` carries
`anchor: symbol` in the store (see
`docs/adr/0009-symbol-anchored-lineage-spans.md`). Before the checks above,
the definition of its `symbol` is looked up in the file, and the checks then
run on the range found: `line_start` and `line_end` in the JSON are that
range, so they change when lines above the definition are added or removed
while `state` stays `ok`. When the symbol does not resolve to exactly one
definition (renamed, deleted, defined twice), or the `anchor` value is
unknown, the span is `broken` and `line_start`/`line_end` are the stored
range. Under `--strict` the `reason` of the `stale-lineage` row then ends
with the cause, which names the symbol. A `broken` span has no
`semantic-drift:` line.

**Span files are read relative to the working directory.** `lineage attach`
stores `file` as given; a relative path is resolved against the directory
`raki check --coverage` runs in. The same store checked from another directory
reports those spans as `broken`. Run the command from the directory the spans
were attached from (normally the repository root).

**Allowed roots.** As for the semantic-drift advisory: the workspace root
derived from the store path (the parent of the directory that holds
`.hueraki/`), or the `--upstream PATH` directory when given. A store whose path
has no `.hueraki` component has no allowed root without `--upstream`, so all
its spans are `broken`. A file is streamed up to the end of the span with at
most 8 MiB held in memory (the span's own lines), so a span past the first
8 MiB of a large file is still verified; a span whose own lines exceed 8 MiB
is `broken`.

Reading the spans is part of the default run: an older binary read span files
only under `--verbose`.

### `--strict` and `stale-lineage`

Without `--strict`, span states do not change `status`, `failures` or the exit
code: an entry with a `changed` or `broken` span is still `ok`.

With `--strict`, an entry that would be `ok` and has at least one span whose
state is not `ok` gets `"status":"stale-lineage"`, with a reason that gives the
counts (`1 span(s) changed, 0 out of range, 0 broken`). It counts in
`failures`, and the command exits 1. An entry that already fails for another
reason keeps that status.

```json
{"total":1,"failures":1,"entries":[{"id":"REQ-INV-001","status":"stale-lineage","reason":"1 span(s) changed, 0 out of range, 0 broken","spans":[{"file":"src/lib.rs","line_start":1,"line_end":2,"state":"changed"}]}],"span_states":{"ok":0,"changed":1,"out-of-range":0,"broken":0},"strict":true}
```

`stale-lineage` is produced by the CLI. It is not a
`hueraki_oracles::ClosureStatus` variant: the oracle does not read files.

### Caller scan (`--callers`)

See `docs/adr/0008-caller-scan-and-title-limit.md`. Only with
`--callers <dir>` (repeatable) the envelope has two more keys; without the
flag neither is present and every byte is as described above.

- `callers`, a string, after `state` in every element of `spans`:

  | `callers` | When |
  |---|---|
  | `not-checked` | The span has no `symbol` (or one with no identifier character to search for, such as `::` or `+`), or its file is a test file. |
  | `unreferenced` | The last identifier segment of the symbol (split on `::`, `.`, `#`, `/`, after dropping an argument list `(...)` and type parameters `<...>`) occurs as a whole word in no non-test source text under the `--callers` directories, other than on the span's own lines. |
  | `referenced` | Otherwise. |

- `unreferenced_symbols`, an integer, the last key of the object: the number
  of spans with `"callers":"unreferenced"`.

The position and the value of every other key are unchanged.

```json
{"total":1,"failures":0,"entries":[{"id":"REQ-INV-001","status":"ok","reason":"covered","spans":[{"file":"src/approval.rs","line_start":1,"line_end":3,"state":"ok","callers":"unreferenced"}]}],"span_states":{"ok":1,"changed":0,"out-of-range":0,"broken":0},"strict":false,"unreferenced_symbols":1}
```

Without `--strict` an `unreferenced` span changes neither `status`, nor
`failures`, nor the exit code. With `--strict` an entry that would be `ok` and
has at least one `unreferenced` span gets `"status":"unreferenced-symbol"`,
counts in `failures`, and the command exits 1; with `--spec` the coverage of
its claim is `open` instead of `implemented`. An entry that is already
`stale-lineage` keeps that status. Like `stale-lineage`, `unreferenced-symbol`
is produced by the CLI and is not a `ClosureStatus` variant.

Test code (a path component `tests`, `test` or `__tests__`; a file name with
`_test.`, `.test.` or `.spec.` or starting with `test_`; in a `.rs` file
everything from the first `#[cfg(test)]` line on) is not a reference. The scan
is a text match, not a call graph: an import, a re-export or a same-named
identifier counts as a reference, and `referenced` does not mean reachable
from an entry point.

Stderr, format-independent: one summary line when `unreferenced_symbols > 0`,
`coverage: <n> linked symbol(s) have no non-test reference under --callers; --verbose lists them, --strict fails on them`,
and with `--verbose` one line per such span,
`unreferenced-symbol: <invariant> <file>:<a>-<b> — symbol `<symbol>` has no non-test reference under --callers`.

### Stderr lines for spans

Format-independent, and never on stdout:

- When at least one span is not `ok`, one summary line, with or without
  `--verbose`:
  `coverage: <c> span(s) point at changed code, <o> out of range, <b> broken target(s); --verbose lists them, --strict fails on them`
- With `--verbose`, one line for every `broken` or `out-of-range` span:
  `broken-target: <invariant> <file>:<a>-<b> — <reason>`
- With `--verbose`, one line for every `changed` span that has no stored
  digest (it has no `semantic-drift:` line, as there is nothing to compare):
  `unverified-span: <invariant> <file>:<a>-<b> — <reason>`
- With `--verbose`, the `semantic-drift:` lines described above, as before.

### Claim coverage (`--spec`, `--claim`, `--all-claims`)

`--spec <reqspec-path>` adds `claims` and `claim_failures`. Each `claims[*]`
object has the fixed field order `id`, `status`, `coverage`, `invariants`:

| Field | Type | Meaning |
|---|---|---|
| `id` | string | Claim id, for example `claim_checkout_red_center_cta`. |
| `status` | string | Claim status in the spec: `proposed`, `accepted`, `rejected`, `superseded`, `waived`. |
| `coverage` | string | `implemented`, `deferred`, `open` or `none` (below). |
| `invariants` | array of strings | Ids of the invariants linked to the claim, sorted. An invariant is linked when its record, or one of its lineage records, carries `claim: <id>` (the same rule as `raki lineage <spec> claim:<id>`). |

| `coverage` | When |
|---|---|
| `none` | No invariant is linked to the claim. |
| `implemented` | At least one linked invariant has store status `implemented` and `"status":"ok"` in `entries`. Under `--strict` a `stale-lineage` entry is not `ok`, so a stale span takes the claim to `open`. |
| `deferred` | Every linked invariant has store status `deferred` and is `ok` (it has a trigger). |
| `open` | Invariants are linked, and neither of the two rows above applies. |

- `--spec` alone reports coverage and never fails the run.
- `--claim <id>` (may be repeated): the run exits 1 unless the coverage of that
  claim is `implemented`.
- `--all-claims`: the run exits 1 when a claim with status `accepted` or
  `proposed` has coverage `open` or `none`. `deferred` passes; claims with
  another status are not required to be covered.

In table mode stdout stays the `coverage: total=N failures=N claim_failures=M` footer. Each
failing claim is named on stderr:
`coverage: claim <id> has coverage `<coverage>` (invariants: <ids or none>)`.

### `--require-nonempty`

By default a store with no invariant passes (`total=0 failures=0`, exit 0),
and a `--store` path that does not exist is such a store. With
`--require-nonempty` that run exits 2, prints a message on stderr and nothing
on stdout. `--store` without a value also exits 2.

### Status → reason mapping (current)

These are the reasons emitted today. Treat them as display strings, not a
contract — `status` is the wire enum, `reason` is operator UX.

| `status` | `reason` |
|---|---|
| `ok` | `covered` |
| `missing-lineage` | `no LineageEntry rows for this invariant` |
| `incomplete-lineage` | `LineageEntry rows present but none carry both attributed_by + date` |
| `deferred-no-trigger` | `status=deferred but defer_trigger is empty` |
| `invalid-status` | `invariant status is Invalid` |
| `adv-cov-unsatisfied` | `adversarial-coverage bitmap reports no probes (NOTE: currently a walking-skeleton stub in hueraki_oracles::closure_check, never emitted today)` |

The `adv-cov-unsatisfied` value never appears in practice today (the
adversarial-coverage bitmap is a walking-skeleton stub in
`hueraki-oracles::closure_check`). Consumers should still accept it — the
oracle will emit it once REQ-INV-012 hardens the predicate.

### Suppression contract (no garbage upstream of the envelope)

Under `--format json`, stdout carries **only** the JSON object. Three
table-mode lines that the operator surface emits are suppressed:

- the `coverage: total=N failures=N claim_failures=M` footer — its data lives in the envelope's
  `total` and `failures` fields;
- the `--verbose` per-failure enumeration (`  REQ-INV-NNN — <token>` lines)
  — its data lives in the envelope's `entries` array;
- the `coverage: re-run with --verbose to list failing invariants` stderr
  nudge — a JSON consumer already has every entry in the envelope, so the
  nudge would point them at a flag they don't need.

The advisory semantic-drift scan (`semantic-drift: lineage for … points at
changed code since attach …`) is **format-independent** —
it always writes to stderr and never touches stdout, so the JSON envelope is
not polluted regardless of format. A consumer that wants the advisory signal
alongside JSON output can combine `--format json --verbose` and read stderr
separately.

### Exit-band parity with table

`--format json` does not change the exit code. The presence band is
identical between the two formats:

- `0` — ok: completed run, coverage satisfied (`failures = 0` and
  `claim_failures = 0`).
- `1` — findings: completed run, coverage not satisfied: `failures > 0` (under `--strict`
  this includes `stale-lineage` entries and, with `--callers`,
  `unreferenced-symbol` entries), or `claim_failures > 0` (only with
  `--claim` or `--all-claims`).
- `2` — raki error: a usage error or refusal: an unknown flag; `--store`, `--spec`, `--claim`,
  `--callers` or `--format` without a value; `--claim` or `--all-claims` without `--spec`;
  a `--claim` id that is not in the spec; `--require-nonempty` on a store with
  no invariant.
  It is also the code of every raki error: a malformed store, a `--spec` file
  that does not parse, a `--spec` file or `--upstream` path that cannot be
  read, a `--callers` path that does not exist or is not a directory, and a
  store IO error.

Code `2` dominates the presence branch: it is returned before the presence
check, and no JSON envelope is emitted. An error never exits `0` or
`1`.

A `--format unknown` value is a usage error and exits `2` with the same
wording as `raki drift --format unknown`:

```
raki check: unknown --format value `yaml` (expected json|table)
```

## Cross-product consumer note (informational)

Per the port-mode ingestion decision, products that read `graph.json` / `drift.json`
**MUST treat candidates as proposals, never verified invariants.** This is a
contract about how to interpret `not_linked` candidate drift, not a binding
`proven` signal:

- a bug-hunting tool reading `graph.json` (REQ-INV-010)
- an optional external caller (REQ-INV-020)
- an invariant-extraction tool (REQ-INV-031)

Each consumer should carry a candidate forward as **proposed** drift —
equivalently, with its on-disk `target_state: not_linked` — never promoting it to
a verified invariant.

**`proposed` is implied by array membership, not a wire field.** There is no
`status` field on a `CandidateDrift` row (see the [CandidateDrift
section](#candidatedrift-the-candidates-array)). Every entry in the `candidates`
array is, by definition, `status: proposed`:
appearing in `candidates` **is** the proposed signal. A consumer that models
candidates with an internal `status: proposed` field is welcome to — but it must
**infer** that value from array membership, not parse it out of the JSON, because
the format does not emit it per entry. Do not look for a `status` key on a
candidate; you will not find one, and its absence is correct.

If a consumer later needs a binding `proven` signal, that cross-product contract
is a separate, future decision.

## Resolved limitations

- **Per-candidate grading in `drift.json`.** `CandidateDrift` carries
  `detection` and `confidence` inline (see the
  [CandidateDrift section](#candidatedrift-the-candidates-array)), so a single
  artifact carries both reconciliation state (`target_state`) and the grading
  signal. A consumer needing per-candidate confidence does not have to read the
  sibling `graph.json`. Both fields are required on read; the `schema` stays `1`.

- **Exit-code range overlapping the error band.** The drift-count-as-exit-code
  contract made the count band (`1..N`) numerically alias the error codes, with
  POSIX 8-bit mod-256 wraparound on top. `raki drift` and
  `raki check --coverage` now both report **presence**: `0` ok, `1` findings
  (drift, or coverage not satisfied), `2` raki error. The count moves to the
  stdout footer (`drift: N row(s) with status != matched`,
  `coverage: total=N failures=N claim_failures=M`) or the JSON rows (see
  [Exit-code semantics](#exit-code-semantics-of-raki-drift)). Errors are
  classified before the presence branch, so an unreadable store can never
  alias `1`. Scripts that branched on the exit code as a count must read the
  footer instead.

## References

- Typed primitive: `hueraki-spec` — `PortDriftEnvelope`,
  `serialize_port_drift_envelope`, `parse_port_drift_envelope`.
- Related: [Lineage and Drift](./lineage-and-drift.md) — the ReqSpec drift
  detector (`raki drift <a> <b>`), distinct from the port-mode `raki drift`
  documented here.

<!-- doc-verified: commit=598a6ef1 date=2026-06-22 anchors-checked=47 raki-ingest-exit=0 raki-backlog-findings=0 -->
