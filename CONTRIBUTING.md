# Contributing to HueRaki

Thank you for your interest. This page states the project rules.

## How to take part

Issues and security reports are welcome. Open bugs and ideas as GitHub
issues; report security problems privately, as described in
[SECURITY.md](SECURITY.md).

Pull requests are accepted only from invited collaborators for now. The
reason: the contributor terms (how a contribution is licensed to the
project) are not chosen yet, so outside contributions cannot be taken in.

## Local gates, no CI

The project has no CI service. Every check runs locally:

```sh
make test     # the workspace tests
make lint     # rustfmt --check and clippy -D warnings
make verify   # the full gate: tests, lint, the raki self-check and the export guard
```

Run `make verify` before you open a pull request; a change that does not pass
it is not merged.

## AI-assisted changes

A commit made with help from an AI tool carries an `Assisted-by:` trailer
naming the tool. It never includes a link to an AI session or transcript. A
human signs off on the commit and takes responsibility for it.

## Single-file crates

Each library crate is one file, `src/lib.rs`. The CLI crate `hueraki-cli` is
one file, `src/main.rs`, and is the only crate with a `tests/` directory for
process-spawn tests. Unit tests live inline in a `#[cfg(test)] mod tests` block
at the bottom of the file. See
[ADR 0002](docs/adr/0002-single-file-crates.md) and
[ADR 0003](docs/adr/0003-cli-tests-directory-exception.md).

## Zero external dependencies

The workspace uses no crates.io dependencies; crates depend on workspace
crates only. Do not add one. See
[ADR 0001](docs/adr/0001-zero-external-dependencies.md).

## Architecture decisions (ADRs)

A new design decision gets a new ADR under `docs/adr/`, numbered after the
last one. An ADR with `status: accepted` is never edited in place: to change a
decision, write a new ADR that supersedes it. The list is in
[docs/adr/README.md](docs/adr/README.md).

## Requirements

HueRaki keeps a spec of itself in `raki.reqspec`. A new or changed claim is
written to the spec first, then implemented, and `make verify` checks the
spec against the store in `.hueraki/store/`.

## Licence

HueRaki is source-available, licensed under `FSL-1.1-ALv2` (see
[LICENSE](LICENSE)). The terms under which outside contributions would be
accepted are not chosen yet; until they are, only invited collaborators
contribute code.

## Reporting

See "How to take part" above for issues and security reports. Everyone
taking part follows the
[Code of Conduct](CODE_OF_CONDUCT.md).
