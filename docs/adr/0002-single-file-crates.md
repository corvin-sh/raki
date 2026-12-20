---
id: "0002"
title: "Single-file crate convention"
status: accepted
created: 2026-06-22
updated: 2026-06-22
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0002: Single-file crate convention

## Context

The HueRaki workspace contains 10 crates. Every library crate is a **single
source file** (`src/lib.rs`); the CLI crate is a single source file
(`src/main.rs`). Splitting any crate into multiple files is treated as a
stylistic deviation that requires explicit review approval.

Verified file layout (confirmed via Cargo.toml `path =` declarations and
`wc -l`):

| Crate | Source file | Lines |
|---|---|---|
| hueraki-core | `crates/hueraki-core/src/lib.rs` (`crates/hueraki-core/Cargo.toml#L9-L10`) | 3 931 |
| hueraki-spec | `crates/hueraki-spec/src/lib.rs` (`crates/hueraki-spec/Cargo.toml#L12-L13`) | 7 296 |
| hueraki-store | `crates/hueraki-store/src/lib.rs` (`crates/hueraki-store/Cargo.toml#L12-L13`) | — |
| hueraki-solver | `crates/hueraki-solver/src/lib.rs` (`crates/hueraki-solver/Cargo.toml#L12-L13`) | — |
| hueraki-lineage | `crates/hueraki-lineage/src/lib.rs` (`crates/hueraki-lineage/Cargo.toml#L12`) | — |
| hueraki-oracles | `crates/hueraki-oracles/src/lib.rs` (`crates/hueraki-oracles/Cargo.toml#L18`) | — |
| hueraki-extract | `crates/hueraki-extract/src/lib.rs` (`crates/hueraki-extract/Cargo.toml#L15`) | 2 223 |
| hueraki-ingest | `crates/hueraki-ingest/src/lib.rs` (`crates/hueraki-ingest/Cargo.toml#L10-L11`) | 11 315 |
| hueraki-tui | `crates/hueraki-tui/src/lib.rs` (`crates/hueraki-tui/Cargo.toml#L10-L11`) | 657 |
| hueraki-cli | `crates/hueraki-cli/src/main.rs` (`crates/hueraki-cli/Cargo.toml#L21-L23`) | 12 195 |

The two largest files — `hueraki-ingest` at 11 315 lines and `hueraki-cli`
at 12 195 lines — demonstrate that the convention is applied even at scale.

The intent is documented in `CLAUDE.md` ("Architectural invariants" section):
"Each library crate is **single-file** (`src/lib.rs`); `hueraki-cli` is
single-file (`src/main.rs`). Splitting a crate into multiple files is a
stylistic break — flag for review."

## Considered Options

### Option A — Single-file per crate (chosen)

All logic for a crate lives in one `src/lib.rs` (or `src/main.rs` for the
binary). Internal structure is achieved with inline `mod` blocks if needed.

**Pros:**
- **Grep-friendly**: `grep -n 'fn foo' crates/*/src/lib.rs` finds every
  function in the workspace in one shot. No need to navigate a module tree.
- **Review locality**: a pull-request diff for a crate touches one file;
  reviewers see the complete changeset without hunting across subdirectories.
- **Boundary clarity**: crate boundaries ARE the module boundaries. The
  `pub`/`pub(crate)` visibility model is simple when there is only one file.
- **Low cognitive overhead**: `cargo doc --open` and IDE jump-to-definition
  always land in the same file.

**Cons:**
- Large files (e.g. 12 k LOC for the CLI) are harder to scroll and can
  exceed some editors' performance thresholds.
- Inline tests (`#[cfg(test)] mod tests`) accumulate at the bottom and may
  make the file long.
- Name collisions within a single file are possible in ways that multi-file
  modules avoid through namespace isolation.

### Option B — Conventional multi-module layout

Split each crate into `src/lib.rs` + `src/parser.rs`, `src/walker.rs`,
`src/resolver.rs`, etc. — or further into sub-crates.

**Pros:**
- Individual files stay small and focused.
- `mod` privacy boundaries can limit inter-module coupling more explicitly.
- Standard Rust project layout familiar to ecosystem contributors.

**Cons:**
- Grep requires `--include='*.rs'` and results are spread across many paths.
- PR diffs touch multiple files for changes that are logically within one
  crate, increasing review surface.
- Module tree navigation adds a layer of indirection: understanding
  "where is `parse_reqspec` called from?" requires tracing across files.
- Without discipline, sub-module proliferation can obscure crate-level
  purpose.

## Decision Outcome

**Chosen: Option A — single-file per crate.**

The workspace has a small number of crates with clearly separated concerns.
Within each crate, the single-file convention keeps all reviewable code in one
place and makes the codebase fully searchable with basic tools. The tradeoff
— accepting large individual files — is considered worth the locality and
greppability benefits.

Deviations (splitting any crate into multiple files) require explicit review
approval so that the convention erodes only by deliberate decision, not by
convenience.

## Consequences

**Easier:**
- `grep`, `rg`, and editor symbol search work across the entire workspace
  without module-path qualification.
- Code reviews for any single crate are contained to one file diff.
- New contributors can read a crate end-to-end by opening one file.

**Harder:**
- Very large files (`hueraki-ingest` at 11 315 lines,
  `hueraki-cli` at 12 195 lines) require scrolling or editor folding to
  navigate.
- Refactors that split a crate require explicit approval and ADR amendment.

**Follow-up:**
- If any crate grows past ~15 000 lines, a review should assess whether
  splitting into sub-crates (not sub-modules within the same crate) would
  be appropriate — sub-crates preserve the single-file-per-crate property
  while reducing individual file size.

<!-- doc-verified: commit=598a6ef1 date=2026-06-22 anchors-checked=10 raki-ingest-exit=0 raki-backlog-findings=0 -->
