---
id: product-spec
title: "Product Spec"
status: stable
updated: 2026-06-22
tags: [concept, product, requirements, spec]
---

# Product Spec

HueRaki is a requirements compiler, consistency solver, lineage graph, and
owner-mediated conflict workbench.

## Product Goal

Users bring requirements in imperfect source forms:

- Markdown and structured product docs;
- brand books and policy PDFs;
- OpenAPI/GraphQL/AsyncAPI/Protobuf schemas;
- screenshots, images, Figma notes, voice transcripts, chat, and issues;
- code contracts, best practices, ADRs, and company procedures;
- ETL/ELT lineage artifacts such as dbt manifests, OpenLineage events, Airflow
  DAG metadata, warehouse catalogs, and SQL transformations.

HueRaki normalizes those inputs into a typed requirement graph. The graph is
then compiled into deterministic solver/oracle inputs and into human views:
conflicts, owner inboxes, lineage, and drift events.

## Transformation Pipeline

```text
User sources
  -> SourceArtifact
  -> SourceSegment
  -> CandidateClaim
  -> Accepted Claim + Assertion graph
  -> Huemul anchors/attributes/ties
  -> SolverBundle + OracleCoverage + LineageGraph
  -> Conflict / DriftEvent / OwnerInbox
```

Source artifacts are immutable snapshots with content hashes. Segments locate
the exact source span: Markdown lines, PDF page/block, image region, audio
range, code range, or whole artifact.

Claims carry lifecycle status, priority, owner, scope, provenance, and
assertion-level facts. Assertions are the smallest checkable units: property,
operator, value, profile, condition, and source spans.

## One Language, Multiple Solvers

ReqSpec is intentionally monolithic because all requirement types share one
semantic kernel:

```text
owner + priority + lifecycle + scope + provenance + subject + condition + assertion
```

This common layer is the part users and agents need to reason over uniformly.
Without it, every source type would invent incompatible priority, ownership,
waiver, provenance, and drift semantics.

ReqSpec is not a monolithic solver. Profiles route assertion subsets to the
right backend:

- `DesignUi`: finite-domain logic, visual checks, design-token oracles;
- `ApiContract`: schema conformance and contract tests;
- `DataLineage`: graph reachability, column-level lineage, freshness checks;
- `CodeContract`: pre/postconditions, property tests, symbolic execution;
- `TemporalWorkflow`: temporal/model-checking backends;
- `SecurityPolicy`, `Accessibility`, `Regulatory`: domain-specific oracles.

Unsupported operators return `Unknown`; they are not counted as success.

## Adding A New Requirement

1. Ingest or reference a source artifact.
2. Create one or more source segments.
3. Parse or extract a ReqSpec claim with `owner`, `priority`, `source`, scope,
   and assertions.
4. Validate core invariants: contactable owner, numeric priority, source
   provenance, explicit scope, assertion presence.
5. Append the claim into the Huemul anchor store.
6. Recompile solver bundles and lineage graph.
7. Emit one of:
   - accepted/no conflict;
   - `Unsat` conflict with owner routes and unsat core;
   - `Unknown` diagnostics for uncovered semantics;
   - drift events when the new claim changes existing behavior.

If a product owner requests a red CTA while the brand policy requires green,
the finite-domain solver emits a hard contradiction. The conflict references
both assertion labels, both claims, and both owners. The owner inbox becomes the
communication surface for resolution, waiver, rejection, or supersession.

## Storage

HueRaki stores truth as Huemul-style anchors:

```text
Anchor(id, kind, created_at)
Attribute(anchor_id, name, value, valid_from, asserted_at, source_anchor)
Tie(from_anchor, to_anchor, kind, valid_from, asserted_at, source_anchor)
```

Materialized views are derived:

- current claims;
- open conflicts;
- owner inbox;
- source/claim/assertion lineage;
- drift events;
- oracle coverage.

This matches requirements because requirements change over time and must remain
auditable. Edits append facts rather than rewriting history.

## Drift Detection

Drift compares snapshots and emits routeable events:

- source artifact hash changed;
- claim assertion set changed;
- claim added or removed;
- oracle coverage edge disappeared.

Each event includes impacted source/claim/assertion/oracle IDs and owner routes.
CI can fail on drift, while the product UI can ask the responsible people for a
decision.

## ETL/ELT Lineage

Data lineage requirements compile into the same graph as product requirements.
This lets a warehouse-column change answer product questions:

- which requirements mention this column?
- which solver assertions depend on it?
- which owners must approve a changed derivation?
- which oracles lost coverage?

HueRaki can ingest vendor-specific lineage formats later because the internal
model is vendor-neutral: typed nodes and directed relations.

## Current Executable Scope

The repository currently implements:

- core domain invariants;
- ReqSpec parser and examples;
- Huemul-style anchor store and materialized owner inbox;
- finite-domain solver with conflicts and unsat cores;
- lineage graph with ETL/ELT derives-from edges;
- drift detection for sources, claims, and oracle coverage;
- CLI gates for `init`, `check`, `conflicts`, `lineage`, `drift`, and
  `owner-inbox`.

<!-- doc-verified: commit=598a6ef1 date=2026-06-22 anchors-checked=6 raki-ingest-exit=0 raki-backlog-findings=0 -->
