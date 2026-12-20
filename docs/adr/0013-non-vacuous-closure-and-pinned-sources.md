---
id: "0013"
title: "Non-vacuous gates: coverage needs invariants and claims, drift reads pinned sources"
status: proposed
created: 2026-12-06
updated: 2026-12-16
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0013: Non-vacuous gates: coverage needs invariants and claims, drift reads pinned sources

## Context

A gate is vacuous when it passes because it looked at nothing. The
agent-native review of `raki` (issue #122, D6 §2 I-5..I-7) lists three such
passes of the two gates an agent runs before it says "done":

| Id | Vacuous pass |
|---|---|
| P-01 | `check --closure` stays green on a span whose code was edited, truncated or deleted. |
| P-17 | `check --closure` on a store that is not there, or that holds nothing, prints `total=0 failures=0` and exits 0. `--all-claims` on a spec without claims passes the same way. |
| P-08 / #77 | `drift-snapshot` stays `ok` when the file a source cites changes: the content hash of a `markdown(...)` source is a hash of its declaration line, and no command opens the cited file. |

### What is already covered

- **ADR-0004, `--strict`** covers P-01: a span whose state is not `ok`
  turns its row into `stale-lineage` and the run exits 1
  (`claim_strict_closure_fails_on_stale_span`). Nothing is added here.
- **ADR-0004, `--require-nonempty`** covers P-17 for a caller that passes
  the flag: a store with no invariant, a missing one included, exits 2. It
  was opt-in.
- **ADR-0004, `--claim ID`** fails for a claim without an implemented
  invariant, so a named claim never passes on an empty store.
- **ADR-0011 section 4** covers P-17 for an explicit
  `--store DIR` that is not a directory: exit 66. It leaves the default
  store alone: without `--store` a missing `./.hueraki/store` read as
  empty and exited 0.

### What is left

- A missing default store, and a store that opens but
  holds no invariant, still passed without `--require-nonempty`.
- `--all-claims` passed on a spec that declares no claim.
- Nothing of issue #77 is in the tree: no source is pinned to content and
  `drift-snapshot` reads no cited file.

The closure changes below hold for every call of `raki check --closure`;
no flag turns them on. The drift changes are opt-in by a new
clause of the spec language and by new flags; a spec without the clause
behaves as before.

## Decision

### 1. The closure gate needs a store with invariants

`raki check --closure`:

- exits 66 when the store directory is not an existing directory, whether
  it was named with `--store DIR` or is the default `.hueraki/store`.
  Stderr names the path and stdout is empty;
- exits 2 when the store opens and holds no invariant. Stderr names the
  store path and no `total=0 failures=0` report is printed, in table or in
  JSON mode. `--require-nonempty` asks for the same refusal;
  the flag is accepted and changes no exit code.

### 2. `--all-claims` needs a spec with claims

`raki check --closure --spec S --all-claims` exits 2
when `S` parses and declares no claim. Stderr names the spec and no closure
report is printed. A spec with at least one claim behaves as before, and so
does `--spec S` without `--all-claims`.

### 3. A markdown source can be pinned to the content it cites

A `markdown(...)` source may end with a `hash` clause:

```
source <alias> = markdown("<path>") lines <a>..<b> hash "<16 lowercase hex>"
```

The value is the evidence digest of lines `a..b` of the file
(`hueraki_spec::evidence_digest_of`: FNV-1a 64 over the raw bytes of the
lines, 1-based and inclusive, terminators included), the digest lineage
spans already use. A source with the clause is **pinned**: its artifact's
`content_hash` is the pin. Any other text after `hash` is a parse error
that names the alias. A source without the clause is **unpinned** and keeps
the `decl:` hash of its declaration line, so existing specs parse to the
same artifacts.

`raki source-hash FILE --lines A..B` prints the digest to paste.

### 4. `drift-snapshot` reads the cited lines of every pinned source

`raki drift-snapshot PREV CUR` reads, for every pinned markdown source of
`CUR`, the cited lines of the cited file and compares their digest with the
pin. A difference is a drift event of kind `SourceContentChanged` that
names the source and the claims that cite it; the run has status `drift`
and exits 1, also when `PREV` and `CUR` are the same file.

A pinned source that cannot be verified is never a pass. The run exits 66
(status `unreadable`), prints no drift report and names each such source
by alias with its reason on stderr: the file is missing, is not a regular
file, is outside the source root, cannot be read, or its line range is not
in the file. A file outside the source root is not opened.

The declaration comparison of `PREV` and `CUR` is unchanged and runs as
before; the events of both are reported together. File reading is in
`hueraki-cli`; `hueraki_oracles::detect_drift` stays a pure function.

### 5. The source root

A relative source path resolves against the **source root**: the directory
given with `--source-root DIR`; else the nearest ancestor of the directory
of the `CUR` spec file (that directory included) that contains `.hueraki/`;
else the working directory. Every file read for a pinned source must lie
under the source root after symbolic links are resolved; an absolute path
is held to the same rule. The result does not depend on the directory the
command is run from. A `--source-root` that is not a directory exits 66.

### 6. Verified and unpinned counts, `--require-pinned`

The JSON `summary` of `drift --from PREV --to CUR` (`drift-snapshot` until issue #318) has two more
keys: `sources_verified`, the number of pinned sources of `CUR` whose
cited lines were read and compared, and `sources_unpinned`, the number of
markdown sources of `CUR` without a `hash` clause. A status `ok` with
`sources_verified` 0 read no file. Text mode prints the two numbers on one
line, `sources_verified=N sources_unpinned=M`, on every run, also for a
spec with no pinned source and no flag (issue #156).

`--require-pinned` refuses a run in which `CUR` has at least one unpinned
markdown source: exit 2 (status `refused`), each unpinned alias on stderr,
no file read. `pdf`, `openapi` and `code` sources are neither read nor
counted.

### 7. Exit codes of the new errors

| Command | Condition | Exit |
|---|---|---|
| `check --closure` | store directory missing, default or explicit | 66 |
| `check --closure` | store holds no invariant | 2 |
| `check --closure --all-claims` | spec declares no claim | 2 |
| `drift-snapshot` | pinned source differs from its pin | 1 |
| `drift-snapshot` | pinned source cannot be verified, or `--source-root` is not a directory | 66 |
| `drift-snapshot --require-pinned` | an unpinned markdown source | 2 |
| `drift-snapshot` | `--source-root` without a value or given twice | 64 |
| `source-hash` | missing or malformed argument | 64 |
| `source-hash` | file missing, not a regular file or unreadable | 66 |
| `source-hash` | line range not in the file | 65 | both |

## Alternatives considered

### Keep the empty gate behind `--require-nonempty` only

Rejected (issue #143). A gate that passes on nothing unless a flag is
passed is the defect this record is about; `raki` has one contract
(ADR-0011) and in it the empty gate is refused.

### Hash the cited lines of every markdown source, with no clause

Rejected. The bundled examples cite files that do not exist, and a spec is
often checked away from the documents it cites. A source the author did
not pin would turn every such run into an error. The pin is the author's
statement that the file is there to be read; `--require-pinned` is for the
consumer who wants every source to carry one.

### Keep the pin in the store instead of the spec

Rejected. `drift-snapshot` compares two spec files and reads no store. A
pin in the declaration travels with the spec, and a moved pin is visible
as a `SourceContentChanged` event of the declaration comparison.

### A new drift kind for a pin mismatch

Rejected. `DriftKind` is a closed set that consumers match on, and a
changed cited file is what `SourceContentChanged` already says.

## Consequences

- An agent cannot pass the closure gate against a mistyped
  working directory or an empty store, and cannot pass `--all-claims`
  against a spec without claims.
- ADR-0011 section 4 once said that a missing default store still
  reads as empty. For `check --closure` this record replaces that sentence;
  the other read commands are unchanged.
- A consumer of `drift-snapshot` can tell a verified `ok` from one where
  nothing was read, and can require the former.
- After a deliberate edit of a cited document the author runs
  `raki source-hash` and moves the pin. The moved pin is itself a
  `SourceContentChanged` event against the previous snapshot, which routes
  the change to the owners of the citing claims.
- The spec-report status set gains `refused` (exit 2).
- `raki.reqspec` gains three claims: `claim_closure_gate_needs_invariants`,
  `claim_all_claims_gate_needs_claims` and `claim_drift_reads_pinned_source`.
  Its own sources stay unpinned until every consumer of the file runs a
  `raki` that knows the clause.

## Related

- ADR-0004 (strict closure, `--require-nonempty`), ADR-0011 (the CLI contract).
- Issues #74, #77, #80, #122.
