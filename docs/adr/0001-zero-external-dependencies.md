---
id: "0001"
title: "Zero external Rust dependencies"
status: accepted
created: 2026-06-22
updated: 2026-06-22
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0001: Zero external Rust dependencies

## Context

The HueRaki workspace enforces a strict policy: **no crates.io runtime dependencies**.
Every library that could plausibly be pulled from the ecosystem — argument parsing,
serialization, text parsing, email validation, pattern matching — is instead
handrolled using the Rust standard library only.

Evidence from Cargo.toml files:

- `crates/hueraki-core/Cargo.toml#L1-L11`: no `[dependencies]` section at all.
  The file terminates after the `[lib]` stanza.
- `crates/hueraki-spec/Cargo.toml#L9-L10`: `[dependencies]` contains exactly one
  entry — `hueraki-core = { path = "../hueraki-core" }` — a workspace sibling,
  not a crates.io package.
- `crates/hueraki-cli/Cargo.toml#L10-L19`: nine sibling crates listed under
  `[dependencies]`; zero crates.io entries.
- `crates/hueraki-ingest/Cargo.toml#L10-L21`: no `[dependencies]` block at all;
  `[dev-dependencies]` contains only workspace siblings used in round-trip tests.
- `crates/hueraki-tui/Cargo.toml#L19-L20`: `[dependencies]` block is present but
  empty — "pure-std crate" per the inline comment.

What the codebase handrolls rather than importing:

- **Argument parser**: `crates/hueraki-cli/src/main.rs#L9-L24` — `std::env::args().skip(1)` +
  `args.next().as_deref()` match arms. No `clap`.
- **Text parser**: `crates/hueraki-spec/src/lib.rs#L156-L176` — `Parser` struct with a
  `Vec<(usize, &str)>` line buffer and cursor. `crates/hueraki-spec/src/lib.rs#L178-L226`
  — `Parser::parse` drives a string-prefix dispatch while-loop. No `nom`, `pest`,
  or `lalrpop`.
- **Email validator**: `crates/hueraki-core/src/lib.rs#L208-L222` — `split('@')`,
  length checks, dot-position checks. No `lettre` or `validator` crate.
- **Semantic fingerprint / serialization**: `crates/hueraki-core/src/lib.rs#L855-L871`
  (`Claim::semantic_fingerprint`) — BTreeSet-sorted assertion lines, hand-escaped
  with `escape_fingerprint_field`. No `serde`.

One justified exception is documented: `hueraki-oracles` depends on `hueraki-spec`
in addition to `hueraki-core` because the REQ-INV-005 closure-check oracle needs
`Invariant`/`InvariantStatus`/`AdversarialCoverage` types that live in the spec
crate. The justification is recorded inline at
`crates/hueraki-oracles/Cargo.toml#L11-L16`.

## Considered Options

### Option A — Handroll everything (chosen)

Keep the `[dependencies]` block empty (or workspace-siblings-only) for every
crate. Implement argument parsing, serialization, parsing, and validation
with `std` primitives.

**Pros:**
- Zero supply-chain exposure: no transitive crates.io graph to audit.
- Minimal compile-time: `cargo build --release` touches only the workspace itself.
- Binary size stays small: no embedded fmt/clap/serde machinery.
- Complete auditability: every byte of behaviour lives in the repository.
- No version pinning churn or MSRV constraint propagation from upstream crates.

**Cons:**
- Higher initial dev cost: argument parsing, serialization, etc. must be written
  from scratch.
- Handrolled parsers may lag feature-richness (e.g. no auto-generated `--help`
  layout).
- Bugs in handrolled utilities are not fixed by upstream patch releases.

### Option B — Adopt serde + clap + regex

Take the standard crates.io ecosystem approach: `clap` for CLI argument parsing,
`serde` / `serde_json` for serialization, `regex` for pattern matching inside
the parser, and `nom` or `pest` for the ReqSpec grammar.

**Pros:**
- High dev velocity for standard concerns (arg parsing, JSON output).
- Well-tested upstream implementations with large user bases.
- Automatic `--help` generation, shell completions, etc. from `clap`.

**Cons:**
- Every dependency expands the supply-chain audit surface (serde alone brings
  `serde_derive` + `proc-macro2` + `quote` + `syn`).
- Compile time increases significantly (`syn` is notorious for long build times).
- Binary size grows — embedded clap/serde machinery is non-trivial.
- MSRV policy must track upstream crates' own minimum supported Rust versions.
- proc-macro dependencies execute arbitrary code at compile time.

## Decision Outcome

**Chosen: Option A — handroll everything.**

The HueRaki domain vocabulary is small and stable. The ReqSpec grammar is a
custom line-oriented DSL; the JSON output shapes are narrow and fixed. The
incremental cost of handrolling these surfaces is low relative to the persistent
supply-chain audit cost of a crates.io dependency graph. The workspace compiles
in seconds; the binary is small and fully auditable.

The `hueraki-oracles` / `hueraki-spec` edge is the one documented exception,
justified by the necessity of shared types for the closure-check oracle
(`crates/hueraki-oracles/Cargo.toml#L11-L16`). This exception does not introduce
any crates.io dependency.

## Consequences

**Easier:**
- Security audits cover a bounded, repo-local code surface.
- `cargo build --release` stays fast — no heavy proc-macro crates.
- No dependency version conflicts or yanked-crate incidents.

**Harder:**
- New contributors must implement utilities (e.g. JSON escaping, arg parsing) by
  hand rather than reaching for a familiar crate.
- Feature requests that map naturally onto an ecosystem crate (e.g. async I/O via
  `tokio`, rich arg parsing via `clap`) require an explicit policy exception with
  review.

**Follow-up:**
- Any future exception must be discussed and documented as a new ADR that
  supersedes or amends this one.
- The `[dependencies]` invariant should be enforced by CI (e.g. a `cargo metadata`
  check that rejects non-workspace deps).

<!-- doc-verified: commit=598a6ef1 date=2026-06-22 anchors-checked=10 raki-ingest-exit=0 raki-backlog-findings=0 -->
