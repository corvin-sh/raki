---
id: "0003"
title: "hueraki-cli tests/ directory exception"
status: accepted
created: 2026-06-22
updated: 2026-06-22
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0003: hueraki-cli tests/ directory exception

## Context

The workspace convention (see ADR-0002) is that every crate is a **single
source file**. Tests follow from this: library crates keep tests inline as
`#[cfg(test)] mod tests` blocks at the bottom of their `src/lib.rs`.

`hueraki-cli` is the one documented exception. It has a `tests/` directory
containing process-spawn integration tests. The directory currently holds
eight `.rs` test files plus a `fixtures/` subdirectory:

```
crates/hueraki-cli/tests/
  extract_version.rs
  fixtures/           (directory)
  inbox_dump.rs
  inbox_unknown_and_dup.rs
  lineage_followups.rs
  rank_axes.rs
  resolve.rs
  teleo_reqspec.rs
  why_desirability.rs
```

(Verified by directory listing; `why_desirability.rs`, `resolve.rs`, and
`rank_axes.rs` are explicitly named in `CLAUDE.md`.)

The reason for the exception is architectural: integration tests for a binary
crate must spawn the compiled binary as a subprocess using `std::process::Command`
to verify real CLI behaviour — subcommand routing, argument parsing, exit codes,
and stdout/stderr format. These tests cannot live inside `#[cfg(test)] mod tests`
in `src/main.rs` because:

1. `src/main.rs` is compiled as a binary crate, not a library crate; its items
   are not accessible to external test code.
2. Inline tests execute within the same process and cannot exercise the OS-level
   argument dispatch or process exit codes that the integration tests verify.

Cargo's `tests/` directory is the standard location for integration tests that
are compiled as separate crates and linked against (or in this case, that exec)
the binary artifact. The entry point for the dispatch being tested is
`crates/hueraki-cli/src/main.rs#L9-L24`.

The exception is documented in `CLAUDE.md` ("Architectural invariants"): "`hueraki-cli`
is the documented exception: it has a `tests/` directory for process-spawn
integration tests (e.g. `why_desirability.rs`, `resolve.rs`, `rank_axes.rs`).
Adding a `tests/` dir to a *library* crate remains a deviation requiring approval."

## Considered Options

### Option A — Inline-only tests everywhere (chosen for library crates)

Keep all tests in `#[cfg(test)] mod tests` blocks inside each crate's single
source file. Applied uniformly to all nine library crates.

**Pros:**
- Consistent with the single-file crate convention; no exceptions to manage.
- Tests are co-located with the code they test; navigating between production
  code and tests is a single-file scroll.
- No separate Cargo integration-test compilation step for library crates.

**Cons:**
- Cannot exercise a binary from within its own process (cannot re-invoke `main`
  or observe its exit code from inside an inline test).
- Process-level behaviours — argument routing, exit codes, stdout format — are
  untestable.

### Option B — tests/ directory for the CLI binary (chosen for hueraki-cli)

Place process-spawn integration tests in `crates/hueraki-cli/tests/`. Each
`.rs` file in this directory is compiled by Cargo as a separate integration
test crate that can call `std::process::Command::new("raki").arg(...).output()`.

**Pros:**
- Enables end-to-end verification of the CLI contract: exit codes, subcommand
  routing, stdout/stderr formatting.
- Cargo's standard integration-test mechanism; test files are small and focused
  on one command surface each (e.g. `rank_axes.rs` tests `raki rank` and
  `raki axes`; `why_desirability.rs` tests `raki why`).
- Failures report the exact binary invocation and output, making CI failures
  self-explaining.

**Cons:**
- Introduces a second directory under `hueraki-cli/`, bending the single-file
  convention for this one crate.
- Test compilation is a separate step; the integration test binary must be
  built and the `raki` binary must exist in `target/` for tests to run.
- The exception must be documented (this ADR) to prevent ad-hoc proliferation
  to library crates.

## Decision Outcome

**Chosen: Option A for library crates, Option B for hueraki-cli.**

Library crates test inline — they are not binaries and their items are
accessible to `#[cfg(test)]` blocks. The CLI is a binary crate whose
primary user-visible contract is process-level: argument parsing, exit codes,
and output format. That contract can only be verified by spawning the compiled
binary, which requires the `tests/` directory.

The exception is scoped strictly to `hueraki-cli`. Adding a `tests/` directory
to any library crate requires explicit review and should be resolved by
extracting a helper library crate instead.

## Consequences

**Easier:**
- CLI exit codes, subcommand dispatch, and output format are verifiable in CI
  with realistic inputs.
- New subcommands have a clear home for their integration tests without
  modifying the already-large `src/main.rs`.

**Harder:**
- `make test` must build the `raki` binary before running integration tests
  (`cargo test --workspace` handles this, but clean-build ordering matters).
- The exception requires active enforcement: any PR adding a `tests/` directory
  to a library crate should be flagged in review.

**Follow-up:**
- If a library crate ever needs cross-binary or process-spawn tests, the correct
  resolution is a new binary crate or a dedicated test-helper crate — not a
  `tests/` directory on the library crate.

<!-- doc-verified: commit=598a6ef1 date=2026-06-22 anchors-checked=5 raki-ingest-exit=0 raki-backlog-findings=0 -->
