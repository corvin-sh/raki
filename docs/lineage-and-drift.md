---
id: lineage-and-drift
title: "Lineage And Drift"
status: stable
updated: 2026-12-06
tags: [concept, lineage, drift, traceability, graph]
---

# Lineage And Drift

HueRaki treats traceability as a graph, not as comments in generated files.

## Lineage Graph

The lineage graph contains:

- source artifacts and source segments;
- claims and assertion-level facts;
- owners;
- conflicts and decision routes;
- data assets such as datasets and columns from ETL/ELT assertions;
- no oracle nodes: `LineageNodeKind::Oracle` (and `Job`, with the `Consumes`
  and `Produces` edge kinds) is declared, but `build_requirement_lineage`
  never adds one.

ReqSpec data-lineage requirements compile into graph edges. For example:

```text
must lineage.column("mart.current_claims.owner_email") derives_from lineage.column("attr_Person_email.value")
```

adds a `DerivesFrom` edge from `attr_Person_email.value` to
`mart.current_claims.owner_email`, while still preserving the source segment,
claim, assertion, and owner route.

Inspect a node:

```sh
cargo run -q -p hueraki-cli -- lineage docs/examples/checkout.reqspec claim:claim_checkout_red_center_cta
```

## Drift Detection

Drift detection compares two snapshots:

- source artifact URI plus content hash;
- claim IDs and assertion fingerprints;
- oracle coverage edges.

It emits routeable drift events:

- `SourceContentChanged`;
- `ClaimAssertionsChanged`;
- `ClaimRemoved`;
- `ClaimAdded`;
- `OracleCoverageLost`.

Compare two ReqSpec files:

```sh
cargo run -q -p hueraki-cli -- drift --from docs/examples/checkout.reqspec --to docs/examples/checkout-next.reqspec
```

`raki drift --from A --to B` exits 1 when events are found. That makes it usable as a CI
gate. (`raki drift` with two positional files is a usage error, exit 2 (`usage_error`): that
name now takes `--upstream` and `--target`; the positional form was renamed
`drift --from A --to B`.)

### What the content hash of a source is

The "content hash" of a source artifact is one of three things, depending on
how the source is declared:

| Declaration | Content hash | Does `raki` read the cited file? |
|---|---|---|
| `markdown("p.md") lines a..b` | `decl:` plus a hash of the declaration line | No. The hash changes when the path or the line range in the spec changes, not when the document does. |
| `markdown("p.md") lines a..b hash "<digest>"` | The digest: the evidence digest of lines `a..b` as the author pinned them | Yes. `raki drift --from A --to B` reads lines `a..b` of the file and compares their digest with the pin. |
| `pdf(...)`, `openapi(...)` | `decl:` plus a hash of the declaration line | No. |
| `code(...) hash "<h>"` | `<h>` as written | No. |

So for an unpinned source `SourceContentChanged` means "the declaration
changed between the two spec files". For a pinned source it has a second
cause, which needs no second spec file: the cited lines of the document no
longer hash to the pin. That event names the source and every claim that
cites it, and it is reported even when the previous and the current spec are
the same file.

A pinned source that cannot be read (file missing, not a regular file,
outside the source root, line range past the end of the file) is an error,
exit 2 (`missing_input`), never "no drift". The JSON summary carries `sources_verified` and
`sources_unpinned`, so a result of `ok` that read nothing can be told from
one that verified every source; `--require-pinned` refuses a spec with an
unpinned markdown source. The digest is the one lineage spans use
(`evidence_digest_of`: FNV-1a 64 over the raw bytes of the lines), and
`raki source-hash <file> --lines <a>..<b>` prints it. Details, the source
root rule and the exit codes are in `docs/reference/cli.md`, section "Pinned
sources", and in ADR-0013.

## Requirements in a RAL program

Write `// satisfies accounts.claim_link_dies_fast by ResetLink.valid_minutes`
at the start of a line. Separate paths with commas. After `ralc check`,
`raki lineage attach --ral-receipts rc --spec accounts.reqspec --by dev@example.com`
reads those comments from the newest frozen source per file. A bad link
rejects the batch. A rejected check never falls back to an older success.

Use `check --coverage --ral-receipts rc --spec accounts.reqspec` on the
working program. A different source is `changed`: run the compiler again.
Missing receipts, wrong saved answers, absent names and failed bounds are
`broken`. The `out-of-range` state still applies to line spans. Strict mode
also replays the linked SMT queries; a field need not have a query.

An `ok` field **discharges** a single unguarded comparison when the entire
range implies it. For `must l.valid_minutes <= 60`, `[0,60]` works but
`[0,36000]` fails. `must_not` negates the comparison. An obligation instead
**enforces (declared)**: a checked label mentions the attribute. Even
`after.row.valid_minutes == after.row.valid_minutes` can do that without
limiting minutes. Do not treat this as formula implication. A proposed
claim remains proposed. Units are not checked.

With `--strict --require-discharge`, select a claim or all claims and
provide the receipts. An implemented link is required for each selected
active claim. The predicate of a named invariant (`row.x`) or transition
postcondition (`after.row.x`) must imply the claimed integer bound.
Single-field formulas compare the field, optionally plus or minus a signed
64-bit constant, to a signed 64-bit constant with `<`, `<=`, `==`, `>=`
or `>`; combine comparisons with `&&`. The interval must overlap the
declared field range. For example `after.row.x + 1 <= 60` implies `x <= 59`,
not `x <= 58`, even if the operation always sets `x` to zero. A guard,
a reflexive equality and an empty interval all fail. `discharges (postcondition only)`
does not cover other operations or the initial state. `discharges (invariant)`
relies on the initial invariant and its checked preservation. The compiler
and receipt directory remain trusted inputs.

For a multi-field RAL predicate, use `+` and `-` on integer fields and
constants, compare the sums (also `!=`), and combine comparisons with `&&`
and `||`. As in RAL, `&&` binds more tightly; parentheses can group conditions.
Use `row` in an invariant and `after.row` for the result of an `ensure`. The
checker requires a possible row in all declared domains. It then drops the
claimed field's domain and asks Z3 whether the predicate still permits a
violation. Only `sat` followed by `unsat` discharges the bound. A solver
failure, an unsupported term or a type-only guarantee fails this check.
For example `stock + reserved + buffer == 60` and `buffer >= 2` imply
`stock <= 58` if `reserved` is nonnegative. They allow `(58, 0, 2)`, so
`stock <= 57` fails. Invariant replay also requires one preservation query
for every declared transition and every transaction participant of the table.

An enum can select a branch of the relation. For example, link the following
ReqSpec body to `Tasks.invariant.assignment` in `agent-tasks.ral`:

```text
forall t : queue.Tasks
where t.status != Open
must t.assignee > 0
```

The RAL predicate compares `row.status` with `Status.Open`. In ReqSpec
use one `where` with `==` or `!=` and the bare variant, on the same row.
The guard is checked in both queries, so an impossible case fails. Changing
`Open` to `Done` also fails: an open task with no assignee is a counterexample.
A witness need not be reachable from an application's initial state.

A transition's `ensure` may also relate the result to `row` (before the
operation) and named, bounded inputs. For `Account.credit.ensure.credited`
in `ensured-transfer.ral`, the old balance plus `amount` must be at most
100, and the new balance equals that sum. This proves `balance <= 100`
after credit, but not `balance <= 99`: 50 plus 50 is possible. Only the
old balance keeps its type range during the counterexample search.
The checker replays the transition's guard domain and postcondition,
and includes the same transition's `require` clauses in both implication
queries. A condition on the old balance alone does not constrain the new
balance. Unsupported guards fail the two-state check. This says nothing
about `transfer` or other operations.

<!-- doc-verified: commit=598a6ef1 date=2026-06-22 anchors-checked=11 raki-ingest-exit=0 raki-backlog-findings=0 -->
