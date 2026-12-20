---
id: "0006"
title: "Invariants for new code: invariant add and a relative port root"
status: proposed
created: 2026-12-06
updated: 2026-12-06
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0006: Invariants for new code: `invariant add` and a relative port root

## Context

DEC-RAKI-003 D2 makes `raki promote` the only way to create an invariant in
the spec store: an invariant is a port candidate (`INV-CAND-<hex>`) that a
person promoted. That rule was written for porting an existing codebase. An
agent that implements a claim in **new** code hit three problems with it
(issue #79; findings P-04, P-05 and P-40 of the agent-native digs against
`raki 0.4.0`):

- **No candidate to promote.** New code was never ported. `raki port` over a
  fresh file yields at best one generic `heuristic` candidate per file, which
  says nothing about the claim. The only working path was to write a
  `REQ-…` tag comment on the enforcing line, run `raki port` over the whole
  tree, find the `tag` candidate and promote it: three commands and a source
  comment to create one record whose content the agent already knew.
- **An absolute path in a committed file.** `raki port` wrote the canonical
  absolute path of the scanned directory to `port-upstream-root` in
  `.hueraki/store/store.txt`. The store is committed, so the line differed
  between machines and checkouts, showed up as a change after every port on
  another machine, and leaked a home directory name into the repository.
- **`raki drift` reported another scan.** `raki drift --upstream <x>
  --target <t>` only checks that `<x>` exists; the report comes from
  `<t>/.hueraki/port/drift.json`, whatever directory the last port scanned.
  Asking for the drift of `<x>` after a port of `<y>` returned the result for
  `<y>` under the name of `<x>`.

What must not move: `raki promote` stays create-only with its provenance
fields; `port-upstream-root` stays out of read confinement (a store that says
`port-upstream-root: /` must not widen what `check --closure`, `lineage` or
the `drift` advisory scan may read); a store written by an older raki still
opens.

## Decision

### 1. `raki invariant add` is a second create path

```
raki invariant add --id <id> --claim <claim-id> --title <text>
     [--spec <path>] [--store <dir>] [--seam <seam>] [--kind <kind>]
```

It saves one new invariant to the store without `raki port`, `.hueraki/port`
or a candidate. This stands **beside** the promote-only rule of
DEC-RAKI-003 D2 and does not replace it: `promote` remains the path for
ported code and the only path that records candidate provenance.

Why a second path is acceptable where D2 wanted one:

- D2 protects against invariants nobody can trace. A hand-added invariant is
  traceable in another way: `--claim` is **required** and is validated against
  the spec with the rules, messages and exit codes of `raki promote --claim`
  (explicit `--spec`, else the `requirements` key of `.hueraki/hueraki.toml`).
  Its origin is the claim, not a scan.
- It is create-only, like `promote`. An id that is already in the store, added
  by hand or promoted, is an error (exit 1) and nothing is written. The store
  routes it through the same insert rule as `promote`
  (`Store::promote_invariant`): an incoming record without a source candidate
  conflicts with any existing id, so there is no silent merge and no silent
  no-op. `raki promote --id <id>` onto a hand-added id fails with the existing
  id-conflict error for the same reason.
- It does not prove anything. The record lands as `status: proposed`; only
  `raki lineage attach` moves it to `implemented` (DEC-RAKI-003 D3,
  unchanged), and `raki check --closure` counts it as a failure until then.

The saved record:

| Field | Value |
|---|---|
| `id`, `title` | from `--id`, `--title` (trimmed; a control character is a usage error) |
| `status` | `proposed` |
| `claim` | the validated `--claim` id |
| `detection` | `manual` |
| `confidence` | `3` (a person or agent stated it; nothing was guessed) |
| `upstream-ref` | `claim:<claim-id>` (there is no upstream line; the claim is the origin) |
| `seam`, `kind` | `--seam` (default `model`), `--kind` (default `validation`) |
| `enforcement-mechanism` | `runtime-check` |
| `adversarial-coverage` | `optional` |
| `source-candidate-id`, `source-graph-hash` | absent |

Usage errors (missing, empty or value-less `--id`, `--claim`, `--title`; an
unknown flag; an unknown `--seam` or `--kind`) exit 2 with the usage line and
write nothing.

### 2. `detection: manual` marks a hand-added invariant

`InvariantDetection` gets a fourth value, `manual`, next to `tag`,
`signature` and `heuristic`. Those three say how a scan found a candidate;
none of them is true for a record no scan produced, and reusing `tag` would
make a hand-added invariant indistinguishable from a detected one. `raki port`
never emits `manual`.

### 3. `port-upstream-root` is relative to the target

`raki port --upstream <u> --target <t>` canonicalizes both directories and
saves the upstream **relative to the target directory** (the directory that
holds `.hueraki/`):

- `/` separators;
- `.` when both are the same directory;
- the path below the target when the upstream is inside it (`crates/core`);
- leading `..` segments when the upstream lies outside (`../upstream`).
- a leading `./` when the value would otherwise start with a letter and a
  colon (a directory named `c:up` is written `./c:up`), so that it cannot be
  taken for a drive path written by an older raki.

The value is computed from the canonical paths, so it does not depend on how
the directories were spelled or on the current directory, and a second port
of the same directories leaves the store byte-identical. `raki port` never
writes an absolute path: when no relative path exists (another drive, a
segment that is not UTF-8 or would not survive the line format) the
`store_meta` block is left out.

A store that holds an absolute value from an older raki still opens in every
command. Commands other than `port` keep such a value as it is; the next
`raki port` replaces it by the relative form.

The value stays **audit data**. The read-confinement roots of
`raki check --closure`, `raki lineage` and the `raki drift` advisory scan
come only from command-line flags or the store path, as before.

### 4. `raki drift` refuses an upstream it did not scan

When the store at `<target>/.hueraki/store` records a relative
`port-upstream-root`, `raki drift --upstream <x> --target <t>` resolves it
against the canonical target and compares it with the canonical `<x>`. If
they are different directories it exits **2** before anything is printed to
stdout; stderr names both directories and the `raki port` command to run.

Nothing changes when `<x>` is the recorded directory in any spelling, when
the store has no `port-upstream-root`, when the store cannot be read, or when
the recorded value is an absolute path from an older raki (it cannot be
trusted across machines, so it is ignored, not compared). The recorded value
is only compared; it is not read from and not used as a confinement root.

## Alternatives considered

- **Keep promote-only and improve the port heuristic** (more candidates per
  file). It makes the detour shorter but keeps a scan in front of a fact the
  author already knows, and candidate ids still move with the scan root.
- **`raki promote` without `--candidate`.** It overloads one command with two
  provenance models and makes `source-candidate-id` optional on the path
  whose point is to record it.
- **Reuse `detection: tag` for hand-added records.** No format change, but the
  store could no longer tell a detected invariant from a declared one.
- **Drop `port-upstream-root`.** The drift mismatch check needs to know what
  was scanned, and the line is useful when reading a store.
- **A warning instead of exit 2 in `raki drift`.** A CI gate reads the exit
  code; a wrong report with exit 0 is the failure this record removes.

## Consequences

- The agent path for new code is `invariant add`, then `lineage attach`. No
  tag comment and no port run are needed for it.
- The store format gains the value `detection: manual`. A raki older than this
  record does not parse a store that holds such a block; a store without one
  is unchanged.
- The first `raki port` after the upgrade changes the `port-upstream-root`
  line of an existing store once, from the absolute to the relative form.
  After that the line is the same on every machine.
- A script that ran `raki drift` with an `--upstream` other than the ported
  directory now gets exit 2 where it got a report. With a legacy absolute
  value or no recorded value it behaves as before until the next port.
- `DEC-RAKI-003` lives in the requirements repository and is not edited by
  this change; D2 there should get a pointer to this record.

### Known limits

- The mismatch check reads the store under the target only. A store passed
  with `--store <dir>` is used for the advisory scan, as before, and is not
  consulted for the recorded root.
- The relative path is lexical between two canonical paths. Moving the target
  or the upstream afterwards makes the recorded value name another (or no)
  directory; `raki drift` then refuses until the next port.
- Out of scope: moving the `spec-implement` skill from the tag path to
  `invariant add`, candidate ids that change with the scan root, and more than
  one candidate per file from the port heuristic.

## References

- Issue #79; findings P-04, P-05, P-40 of the agent-native digs.
- DEC-RAKI-003 D2 (promote-only create), D3 (attach transitions);
  DEC-RAKI-004 D1 (drift exit codes).
- ADR-0004 (claim coverage in `check --closure`).
- `docs/reference/cli.md`, `docs/drift-format.md`.
- `crates/hueraki-cli/tests/new_code_invariants.rs` and the inline tests
  `relative_port_root_is_lexical_and_never_absolute`,
  `recorded_port_root_resolves_only_the_relative_form`,
  `port_records_upstream_root_in_store_for_roundtrip`.
