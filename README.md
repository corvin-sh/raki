# HueRaki

HueRaki is a requirements reasoning engine.

It turns user sources such as Markdown specs, design documents, API schemas,
code predicates, and decisions into a typed
requirement graph. The graph is compiled into solver and oracle artifacts for
consistency checks, drift detection, lineage analysis, and owner-mediated
conflict resolution.

`raki` is the command-line interface.

## Name

HueRaki is inspired by Mapudungun `raki` / `rakin`, associated with counting or
calculating, and `-we` / `-hue`, a place-forming element seen in Mapuche
toponyms. The product meaning is: a place where requirements are captured,
counted, reasoned over, checked, and brought into order.

This is a brand name inspired by Mapudungun, not a claim that `HueRaki` is a
canonical Mapudungun compound.

## Workspace

| Crate | Role |
|---|---|
| `crates/hueraki-core` | Universal type kernel, source quote hashing (`quote_hash`, `normalize_quote`) and SHA-256. Foundation — no dependencies. |
| `crates/hueraki-spec` | Handrolled ReqSpec parser (`parse_reqspec`) and the spec store of invariants and lineage spans. |
| `crates/hueraki-store` | Append-only anchor store traits (`ClaimStore`, `SourceStore`, `PersonStore`, `ConflictStore`) and their append-only implementation. |
| `crates/hueraki-solver` | Deterministic finite-domain requirements solver: claim compilation and conflict detection (`solve_claims`). |
| `crates/hueraki-lineage` | Requirement and ETL/ELT lineage graph: `LineageNodeKind`, `RequirementLineageGraph`, directed `LineageRelation` edges. |
| `crates/hueraki-oracles` | Drift detection between baselines and the coverage check over the spec store. |
| `crates/hueraki-cli` | `raki` binary: handrolled subcommand dispatch integrating all eight library crates; owns exit-code contract and command grammar. |
| `crates/hueraki-extract` | Code-tree → ReqSpec slice extraction (`extract-version`), CODEOWNERS parsing and invariant-candidate detection. |
| `crates/hueraki-ingest` | Requirements-repository ingestion: walks directory tree, resolves owners, normalizes priorities, emits `IngestReport`. |

All 9 crates follow the single-file convention (`src/lib.rs`; `src/main.rs` for the CLI) and carry zero external crates.io runtime dependencies.

## Current Status

HueRaki is under active full-product implementation. Each change lands
behind local gates (`make test`, `make lint`, `make examples`, `make raki-gate`).

## Build & Install

A `Makefile` wraps the common Cargo workflows. Run `make help` to list every
target.

```sh
make build           # cargo build --release -p hueraki-cli
make test            # cargo test --workspace
make lint            # rustfmt --check + clippy -D warnings
make examples        # run check / conflicts / drift on docs/examples
make plugin-test     # build raki, then run the plugin smoke scripts (plugin/tests/*.sh)
make run ARGS="check docs/examples/checkout.reqspec"
```

For CLI-only formatting changes, use `cargo fmt -p hueraki-cli`, then
`cargo fmt -p hueraki-cli -- --check`. This scoped check does not replace
the workspace-wide `make lint` and `make test` gates.

Install the `raki` binary for the current user (drops it into `~/.cargo/bin`
via `cargo install`; make sure that directory is on your `$PATH`).
`make install` builds the code of the checkout it runs in, on whatever
branch, and installs it under `PREFIX` (default `.cargo` in your home
directory, `~/.cargo`), so the binary is `$(PREFIX)/bin/raki`. It downloads
nothing. `make uninstall` uninstalls from the same root, `PREFIX`:

```sh
make install         # build this checkout: cargo install --path crates/hueraki-cli --locked --force --root '<PREFIX>'
make install-source  # alias of make install
make install-bin     # download a release binary instead (needs gh and a published release)
make update          # git pull --ff-only && reinstall
make uninstall       # cargo uninstall hueraki-cli --root '<PREFIX>' (default ~/.cargo)
```

`PREFIX` reaches the shell of each of these commands as one single-quoted
word: a quote, a backquote or a space in it stays part of the path and runs
nothing there. make reads the value before the shell does and expands every
`$(...)` in it as a make expression: `$(echo x)` becomes nothing and
`$(shell CMD)` runs `CMD`. Write `$$` for a `$` that is to stay in the path
(`PREFIX='/opt/$$(x)'` is the path `/opt/$(x)`). A `PREFIX` that holds a
newline is refused.

## Claude Code Plugin

`plugin/` is a Claude Code plugin named `raki`. Its `spec-chat` skill answers
plain-language questions about a `.reqspec` file and cites claim ids; it is
read-only. Its `spec-author` skill turns a feature discussion into ReqSpec:
it tries candidate claims with `raki propose`, asks about conflicts in plain words
and writes to the spec only after the person agrees. Its `spec-plan` skill
turns the accepted claims of a spec into an ordered implementation plan, one
task per claim with its claim id and an acceptance check; it is read-only
towards the spec. Its `spec-implement` skill implements one claim/task: it
copies the spec to a per-task baseline file under `.hueraki/` first, writes the
code, attaches lineage with `raki lineage attach --claim`, and reports the
task as done only when `raki check --coverage` passes and
`raki drift --from <baseline> --to <spec>` shows no drift. All four read their
facts from `raki --format json` output only.

```sh
make build
claude --plugin-dir "$PWD/plugin"
make plugin-test     # smoke-test the raki calls the skills use
```

Skills and test scripts run the binary as `"$RAKI"`. Unset, it defaults to the
absolute path of this repository's `target/release/raki`; export `RAKI` to use
another build. Details: [plugin/README.md](plugin/README.md).

## Implemented CLI Gates

```sh
raki --version                                 # or -V; prints `raki <semver>[ (<git-sha>)]`
raki check docs/examples/checkout.reqspec
raki conflicts raki.reqspec                    # exit 1 when the spec has conflicts
raki conflicts raki.reqspec --explain
raki lineage docs/examples/checkout.reqspec claim:claim_checkout_red_center_cta
raki drift --from docs/examples/checkout.reqspec --to docs/examples/checkout.reqspec   # exit 1 on drift
raki inbox docs/examples/checkout.reqspec alice@example.com
```

## HueRaki On raki

HueRaki keeps a spec of itself, [`raki.reqspec`](raki.reqspec);
its claims cover, among others, the `--format json` envelope, the solver status `Unknown`, strict
coverage, the zero-dependency rule and the one-file-per-crate rule. The store
in `.hueraki/store/` links each claim, by symbol, to the code that enforces it
and to its test in `crates/hueraki-cli/tests/self_spec.rs`. Run from the
repository root:

```sh
raki check raki.reqspec
raki conflicts raki.reqspec
raki check --coverage --strict --require-nonempty --spec raki.reqspec --all-claims
```

The strict check fails when a linked definition was edited. After a
deliberate edit, confirm the span by attaching it again:
`raki lineage attach --invariant <id> --file <path> --symbol <sym> --by <email>`.

Check candidate claims against the spec with
`raki propose raki.reqspec --claims <file>`.
`propose` warns when a candidate uses a name word that reaches none of the
entities and attributes a spec uses, and
`propose --strict-names` fails on it
([name check](docs/reference/cli.md#name-check-of-propose)).

The store `.hueraki/store/store.txt` ships with the repository on purpose: it
is the dogfood store. `make verify` runs raki on its own `raki.reqspec` and
checks it against this store, so the claims of HueRaki stay linked to the code
and tests that enforce them.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the project rules and
[SECURITY.md](SECURITY.md) to report a vulnerability. See also the
[Code of Conduct](CODE_OF_CONDUCT.md) and the [Changelog](CHANGELOG.md).

## Design Notes

- [Product Spec](docs/product-spec.md)
- [Architecture](docs/architecture.md)
- [ReqSpec](docs/reqspec.md)
- [Store](docs/store.md)
- [Solver Contract](docs/solver.md)
- [Lineage And Drift](docs/lineage-and-drift.md)
- [Drift Format](docs/drift-format.md)
- [ReqSpec Projection](docs/reqspec-projection.md)
- [All docs — navigation index](docs/index.md)
- [Getting started tutorial](docs/tutorials/getting-started.md)

## Licence

HueRaki is source-available under the Functional Source License, Version 1.1,
with the Apache 2.0 future licence (SPDX id `FSL-1.1-ALv2`). The full text is in
[LICENSE](LICENSE).

