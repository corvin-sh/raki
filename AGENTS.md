# AGENTS.md

Notes for coding agents (and humans) working in this repository.

## What this is

HueRaki is a requirements reasoning engine: it parses ReqSpec files, checks
claims for conflicts and coverage, and tracks lineage and drift. Its CLI is
`raki`. The code is a Rust workspace of small crates under `crates/`.

## Commands

| Command | What it does |
|---|---|
| `make build` | Build the `raki` CLI in release mode. |
| `make test` | Run the workspace test suite (nextest, then doctests). |
| `make lint` | rustfmt check, clippy with warnings denied, help-text and doc lints. |
| `make verify` | The full gate: lint, tests, plugin smoke tests, strict claim coverage, conflicts, unclaimed-code check and the public-export self-test. |

Run `make verify` before proposing a change; it must exit 0.

## Architectural invariants

- **Zero external dependencies.** No crates.io dependency in any crate;
  crates depend only on other workspace crates, with `hueraki-core` as the
  shared foundation.
- **Single-file crates.** Each library crate is one `src/lib.rs`; the CLI
  crate `hueraki-cli` is one `src/main.rs`. Do not split a crate into modules
  across files.
- **Inline tests.** Tests live in a `#[cfg(test)] mod tests` block at the
  bottom of each source file. The only `tests/` directory is the CLI's, for
  process-spawn integration tests.

## Requirements

The repository specifies itself in `raki.reqspec`. A change that adds or
alters behaviour should add or amend the matching claim there, with a test
that covers it; `make verify` checks the coverage.

## Contributing

Read `CONTRIBUTING.md` before opening a change, and report vulnerabilities as
described in `SECURITY.md`, not in public issues. The code is
source-available under the licence in `LICENSE`.
