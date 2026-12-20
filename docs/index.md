---
id: index
title: "HueRaki Documentation Index"
status: stable
updated: 2026-11-01
tags: [index, navigation, manifest]
---

# HueRaki Documentation Index

Navigation manifest for all docs in `docs/`. Every entry resolves to a real file.
Grouped by Diátaxis type: tutorial / reference / concept / adr / report.

## Tutorial

| id | file | type | status | description |
|---|---|---|---|---|
| getting-started | [docs/tutorials/getting-started.md](tutorials/getting-started.md) | tutorial | draft | Getting Started: Run Your First raki Check |

## Reference

| id | file | type | status | description |
|---|---|---|---|---|
| cli-reference | [docs/reference/cli.md](reference/cli.md) | reference | active | raki CLI reference — subcommands, flags, exit codes |
| drift-format | [docs/drift-format.md](drift-format.md) | reference | stable | Drift Format — `.hueraki/port/drift.json` on-disk contract |
| reqspec | [docs/reqspec.md](reqspec.md) | reference | stable | ReqSpec — the monolithic requirements language |
| reqspec-projection | [docs/reqspec-projection.md](reqspec-projection.md) | reference | stable | ReqSpec projection — raki ingest --emit-reqspec wire shape and stability tiers |
| reqspec-coverage | [docs/reqspec-coverage.md](reqspec-coverage.md) | reference | stable | ReqSpec coverage of the ADRs — where the self-spec claims live, and a pointer to the historical ADR map |

## Concept

| id | file | type | status | description |
|---|---|---|---|---|
| architecture | [docs/architecture.md](architecture.md) | concept | stable | HueRaki Architecture — 10-crate workspace, data path from source to solver |
| store | [docs/store.md](store.md) | concept | stable | Store Model — append-only anchor/attribute/tie store |
| lineage-and-drift | [docs/lineage-and-drift.md](lineage-and-drift.md) | concept | stable | Lineage And Drift — traceability graph, drift detection |
| product-spec | [docs/product-spec.md](product-spec.md) | concept | stable | Product Spec — requirements compiler, consistency solver, lineage graph, conflict workbench |
| solver | [docs/solver.md](solver.md) | concept | stable | Solver Contract — finite-domain solver, Sat/Unsat/Unknown exit codes |

## ADR

| id | file | type | status | description |
|---|---|---|---|---|
| 0001 | [docs/adr/0001-zero-external-dependencies.md](adr/0001-zero-external-dependencies.md) | adr | accepted | ADR-0001: Zero external Rust dependencies |
| 0002 | [docs/adr/0002-single-file-crates.md](adr/0002-single-file-crates.md) | adr | accepted | ADR-0002: Single-file crate convention |
| 0003 | [docs/adr/0003-cli-tests-directory-exception.md](adr/0003-cli-tests-directory-exception.md) | adr | accepted | ADR-0003: hueraki-cli tests/ directory exception |
| 0004 | [docs/adr/0004-strict-closure-and-claim-coverage.md](adr/0004-strict-closure-and-claim-coverage.md) | adr | proposed | ADR-0004: Strict closure, span states and claim coverage in `raki check --coverage` |
| 0005 | [docs/adr/0005-claim-status-and-modality-in-the-solver.md](adr/0005-claim-status-and-modality-in-the-solver.md) | adr | proposed | ADR-0005: Claim status and assertion modality in the solver commands |

