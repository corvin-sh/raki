---
id: architecture
title: "HueRaki Architecture"
status: stable
updated: 2026-06-22
tags: [concept, architecture, crates, data-path]
---

# HueRaki Architecture

HueRaki is a requirements compiler and conflict workbench.

The core data path is:

```text
SourceArtifact
  -> SourceSegment
  -> Claim (status proposed)
  -> Claim Graph (status proposed or accepted)
  -> SolverBundle
  -> SolverResult / Conflict / DriftEvent
```

Documents are never solver input directly. Solver backends receive only typed,
versioned, source-labeled formulas produced from the active claims: proposed
and accepted (superseded, rejected and other inactive statuses are left out).

## Storage Direction

Long-lived truth should use the store:

- anchor-modeled entities;
- append-only assertion semantics;
- temporal history through `valid_from`;
- mandatory provenance;
- semantic marts for product views such as `current_claims`, `open_conflicts`,
  `owner_inbox`, `oracle_coverage`, and `drift_events`.

Human-readable source and review artifacts can also be exported into a
Zettel-style vault.

The executable storage crate models this directly as anchors, append-only
attributes, append-only ties, and materialized views. See
[Store](store.md).

## Monolithic Language, Multiple Backends

HueRaki should provide one monolithic specification language, ReqSpec, but not
one monolithic solver.

One language means:

- one parser and AST;
- one type checker;
- one owner, priority, provenance, lifecycle, and scope model;
- one diagnostics and conflict model;
- one lineage model;
- one compiler pipeline.

Multiple backends are required because UI rules, API schemas, data lineage,
code contracts, and temporal workflows do not share one mathematical theory.

The first executable backend is the finite-domain solver for equality,
inequality, numeric bounds, and generic-vs-specific overlap. See
[Solver Contract](solver.md).

Lineage and drift detection are graph-backed. Requirement provenance, ETL/ELT
column lineage, conflict routes, source changes, assertion changes, and oracle
coverage loss all become typed graph or drift records. See
[Lineage And Drift](lineage-and-drift.md).

<!-- doc-verified: commit=598a6ef1 date=2026-06-22 anchors-checked=1 raki-ingest-exit=0 raki-backlog-findings=0 -->
