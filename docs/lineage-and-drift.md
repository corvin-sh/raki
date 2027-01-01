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
- claim IDs and the content of each claim, without its line numbers;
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

### What counts as a changed rule

A claim that is in both files is reported once, as `ClaimAssertionsChanged`,
when any part of the rule changed. The `explanation` of the event names each
part that changed, in this order:

| Part | Changed when |
|---|---|
| `kind`, `status`, `hardness` | The claim header says another kind (`requirement`, `policy`, ...), another `status`, or gained or lost `soft`. |
| `modality` | A line went from one of `must`, `must_not`, `should`, `may` to another. |
| `priority` | The label stands for another rank. |
| `owner` | The owner is another person, told by the email. |
| `source` | The claim cites another source alias. |
| `subject` | The `subject` line changed, its type included. |
| `condition` | A `forall` or `where` line changed. |
| `assertions` | A line was added or removed, or its profile, property, operator or value changed. A quoted `"72"` and a bare `72` are two values. |
| `number of declarations` | One claim name is declared more often or less often than before. |

A moved line is not a change. Blank lines, comment lines, indentation, the
order of the claims and the order of the assertion lines in one claim are not
compared, and neither are assertion ids, which hold line numbers. An
assertion line that stands twice counts twice, so removing one of the two is
a change.

The tests that `and` joins on one `where` line may stand in any order when
each is a path with a dot (`x.late`) or a path, one of `==`, `!=`, `<`, `<=`,
`>`, `>=`, and one value, with spaces between them. The value is in double
quotes or has only letters, digits and `_ . - / : @ % + * # $ ? ~ , = &`. A line with anything
else, such as `or`, `||`, `xor`, `not`, `between` or a parenthesis, is compared
in the order written: `a and b or c` is not `c and b or a`. The order of the
`forall` and `where` lines themselves counts.

Not compared:

- **`term` and `enum` declarations.** A reworded term or an added enum value
  gives no event.
- The `forall` and `where` lines of a claim without an assertion line, which
  limit nothing.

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

<!-- doc-verified: commit=598a6ef1 date=2026-06-22 anchors-checked=11 raki-ingest-exit=0 raki-backlog-findings=0 -->
