---
id: getting-started
title: "Getting Started: Run Your First raki Check"
status: draft
created: 2026-06-22
updated: 2026-06-22
tags: [tutorial, raki, check, reqspec, getting-started]
---

# Getting Started: Run Your First raki Check

In this tutorial you will build the `raki` CLI from source and run a parse
check against the bundled example requirement spec. By the end you will have
confirmed that your build toolchain is working and have seen `raki check`
report a successful parse summary.

**What you need before you start:**

- Rust toolchain (edition 2021, Rust 1.80 or later). Install from
  [rustup.rs](https://rustup.rs) if you do not have it.
- GNU Make.
- Git (to clone the repository).

---

## Step 1 — Clone the repository

```sh
git clone https://github.com/corvin-sh/raki.git
cd raki
```

---

## Step 2 — Build the raki binary

The `Makefile` wraps the Cargo build:

```sh
make build
```

This runs `cargo build --release -p hueraki-cli --locked` and places the
binary at `target/release/raki`. The first build downloads no crates from
crates.io — HueRaki has zero external runtime dependencies, so Cargo only
compiles the nine workspace crates.

When the build finishes you should see output ending in something like:

```
Compiling hueraki-cli ...
Finished `release` profile
```

Verify the binary is present:

```sh
./target/release/raki --version
```

It prints the version and the commit it was built from, for example:

```
raki 0.4.0 (7e98d10)
```

---

## Step 3 — Run your first check

The repository ships an example requirement spec at
`docs/examples/checkout.reqspec`. Run the parse check against it:

```sh
make run ARGS="check docs/examples/checkout.reqspec"
```

Or call the binary directly:

```sh
./target/release/raki check docs/examples/checkout.reqspec
```

**What to expect:** `raki check` parses the `.reqspec` file and prints a
one-line summary when parsing succeeds. The summary reports the module name
and the number of people, sources, source segments and claims found in the
file:

```
ok: module=checkout people=2 sources=4 segments=4 claims=6
```

Exit code `0` means the spec parsed cleanly with no fatal diagnostics. Exit
code `1` means findings were reported; they are printed with line references.
Exit code `2` means raki could not run the check (for example, the file is
missing).

> **Note:** `raki check` is a parse-only gate. It does not invoke the solver
> or store. To list the claims that cannot all hold at once, use
> `raki conflicts`; to split claims into constraints and ranked soft claims,
> use `raki rank`.

---

## Step 4 — Run the full example suite (optional)

To verify all implemented CLI gates against the bundled examples in one pass:

```sh
make examples
```

This builds the binary (if not already built) and runs `check`,
`conflicts`, `lineage`, `inbox`, `drift --from <A> --to <B>`, and
`extract-version` against the example specs, then replays this tutorial with
`tools/check-tutorial.sh`. Some commands exit non-zero by
design (the checkout example has intentional conflicts); `make examples`
accounts for that and exits `0` on a healthy build.

---

## Next steps

- Read [docs/reqspec.md](../reqspec.md) to understand the `.reqspec` language
  and how to write your own requirement specs.
- See [docs/architecture.md](../architecture.md) for the overall crate
  structure and design.
- Browse [docs/index.md](../index.md) for the full documentation index.
- Run `./target/release/raki --help` (or `make run ARGS="--help"`) to see
  all available subcommands.

<!-- doc-verified: commit=598a6ef1 date=2026-06-22 anchors-checked=16 raki-ingest-exit=0 raki-backlog-findings=0 -->
