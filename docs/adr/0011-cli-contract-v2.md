---
id: "0011"
title: "The CLI contract: one contract, usage code 64, stable enum names, JSON for store commands"
status: superseded
created: 2026-12-06
updated: 2026-12-15
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0011: The CLI contract

## Context

The agent-native review of `raki` (issue #80) listed nine defects of the
command line that could not be fixed without changing bytes or exit codes a
consumer might read:

| Id | Defect |
|---|---|
| P-15 | The spec-report JSON carried Rust `{:?}` names: lineage `summary.node.kind` and `items[].relation`, drift-snapshot `items[].kind` and `items[].impacts[].kind`. |
| P-16 / #37 | Usage errors of the flag commands exited 2, of the spec commands 64. |
| P-17 | A mistyped `--store` read as an empty store: `check --closure --store /nonexistent` printed `total=0 failures=0` and exited 0. |
| P-18 | `raki lineage SPEC NODE --store DIR` read `DIR` only for a `claim:` node and ignored the flag for every other node kind. |
| P-19 | `port`, `promote`, `candidates list`, `invariants list`, `lineage --invariant`, `lineage --file`, `lineage attach` and `lineage detach` had no JSON output. |
| P-39 | The envelope repeated the process exit code in an `exit_code` key. |
| N-14 | A single-value flag given twice was last-wins (`--store a --store b`). |
| N-17 | `promote` (and the other store writers) exited 1 on a store IO error, the code that otherwise means "refused". |
| non-email `--by` | `lineage attach` and `invariant defer` stored any text as the attributing contact. |

The first form of this ADR fixed them behind an opt-in global flag and kept
the old behaviour as the default. Two contracts in one binary doubled every
test, every documented example and every branch of the dispatcher, and the
consumers in this repository (the plugin skills and the MCP server of
ADR-0016) read the new one. Issue #143 removes the old contract. This ADR now
describes the one contract `raki` has.

## Decision

### 1. One contract, no flag

`raki` has one command-line contract, the one this ADR describes.
No flag, environment variable or config key selects another one.
The global flag that selected a contract in earlier builds is not a flag:
a call that passes it exits 64 with a message on stderr and nothing on stdout.
It is refused in every position and with every value, like any unknown flag.

`raki code ...` is not changed by this ADR: it keeps its own
`hueraki.code-report.v1` contract and its own exit codes.

### 2. Usage errors exit 64

An argument error that is decided before a file or the store is read exits 64
in every command except `raki code`: an unknown command, subcommand or flag,
a flag without its value, a missing required flag or positional argument,
an unexpected extra argument, an invalid flag value, and flags that exclude
each other. The message is on stderr and stdout is empty; a command that was
given a valid `--format json` for the envelope prints the envelope with
status `usage_error` instead (sections 3 and 5).

Three more things are usage errors, each with exit 64:

- a single-value flag given twice (N-14), in `check --closure`,
  `lineage --invariant|--file`, `lineage attach`, `lineage detach`, `port`,
  `promote`, `candidates list`, `invariants list`,
  `invariant add|defer|remove|rename` and `drift`, and `--format` in the ten
  spec commands. stderr names the flag and nothing is written. `--claim` and
  `--callers` of `check --closure` stay repeatable;
- a `--by` value that is not an email address, in `lineage attach` and
  `invariant defer`. The rule is `validate_email` of hueraki-core, the one
  `OwnerRef::new` applies: one `@`, a non-empty local part, a domain with a
  dot that neither starts nor ends with one, no surrounding whitespace;
- an unknown command, or `inbox` subcommand, prints no help text on stdout.

Exit 2 has one meaning, "refused": the arguments parsed, and the command
declined to do what they ask. These are the refusals: `check --closure` over
a store that holds no invariant (with or without `--require-nonempty`),
`check --closure --all-claims` over a spec that declares no claim, an unknown
`--claim` id, `port` and `drift` with an `--upstream` that does not exist or
is not a recognized codebase, the `drift` upstream mismatch,
`drift-snapshot --require-pinned` over an unpinned markdown source, a
`task start` that names an undeclared claim, a `task finish` on a task that
is done, and the validation failures of `supersede` after its arguments
parsed (doc-type or scope mismatch, ids that do not resolve).

### 3. The spec report

The envelope of the ten spec commands (`check`, `solve`, `conflicts`,
`resolve`, `propose`, `owner-inbox`, `lineage SPEC NODE`, `drift-snapshot`,
`rank`, `axes`) has the schema `hueraki.spec-report.v2` and six top-level
keys in this order: `schema`, `command`, `status`, `summary`, `items`,
`diagnostics`. There is no `exit_code` key (P-39): the process exit code is
the exit code, and `status` maps to it as `docs/reference/cli.md` lists.
No value is a Rust `{:?}` rendering (P-15), and a claim is always printed
next to its owner (the `sides` pairs below). Four enums are printed in
snake_case in JSON:

| Field | JSON name |
|---|---|
| lineage `summary.node.kind` | `claim`, `source_artifact`, ... (`Display` of `LineageNodeKind`) |
| lineage `items[].relation` | `owns`, `conflicts_with`, ... (`Display` of `LineageRelation`) |
| drift-snapshot `items[].kind` | `claim_assertions_changed`, ... (`DriftKind::stable_name`) |
| drift-snapshot `items[].impacts[].kind` | `source_artifact`, `claim`, ... (`DriftImpactKind::stable_name`) |

`docs/reference/cli.md` lists every variant. Text output prints the same
enums in CamelCase (`Owns`, `ClaimAssertionsChanged`); text is for people and
is not a parsing surface.

**Claim and owner pairs (issue #120).** Every item that relates claims to
owners has one array, `sides`, of `{"claim":<claim id>,"owner":<email>}`
objects sorted by claim id, where `owner` is the owner the spec declares for
that claim. No item of a spec command has an `owners` key, and a conflict
item has no `claims` array. `sides` is in the items of `solve`, `conflicts`,
`resolve`, `propose` and `drift-snapshot`, and in the `type: conflict` items
of `owner-inbox`. For a conflict it has one pair per claim of the conflict,
for a drift event one pair per impacted claim whose owner a snapshot
declares (the current one first). The shape is part of
`hueraki.spec-report.v2`; there is no further schema string.

### 4. A store that cannot be used is an operational error

The presence band (0 = clean, 1 = open or refused) is never used for a store
the command could not use:

- **Explicit store that is not there, exit 66 (P-17, P-18).** `--store DIR`
  (for `candidates list`: `--from DIR`) that is not an existing directory
  exits 66 with a message that names the path, in the read commands
  `check --closure`, `invariants list`, `lineage --invariant`,
  `lineage --file`, `candidates list` and `lineage SPEC NODE` for every node
  kind. A regular file given as `--store` is not a directory and exits 66
  too. The commands that write the store may still create it.
- **Store IO error, exit 73 (N-17).** A store that cannot be read or saved
  because of an IO error exits 73 in `promote`, `port`,
  `invariant add|defer|remove|rename`, `lineage attach`, `lineage detach`,
  `lineage --invariant|--file` and `invariants list`.
- **Malformed store, exit 65.** A store whose records do not parse exits 65
  in the same commands.

The store is never written on any of these paths.

### 5. JSON for the store commands

These eight commands accept `--format json|text`. Text is the default.
`json` prints exactly one line, the envelope of section 3, and the exit code
is the one text mode gives.

| Command | `command` value |
|---|---|
| `port` | `port` |
| `promote` | `promote` |
| `candidates list` | `candidates-list` |
| `invariants list` | `invariants-list` |
| `lineage --invariant ID` | `lineage-invariant` |
| `lineage --file PATH` | `lineage-file` |
| `lineage attach` | `lineage-attach` |
| `lineage detach` | `lineage-detach` |

`status` is one of a closed set of eight:

| `status` | Exit code | Meaning |
|---|---|---|
| `ok` | 0 | Done. |
| `not_found` | 1 | The invariant, span or symbol the command names is not there. |
| `invalid_input` | 1 | A candidate draft or the spec for `--claim` does not parse, or names no such claim. |
| `refused` | 1 or 2 | The command checked and declined: an id conflict, a status that forbids the change, an ambiguous span, an upstream that is not a codebase. |
| `usage_error` | 64 | An argument error of section 2. |
| `malformed_store` | 65 | The store does not parse. |
| `unreadable` | 66 (1 for a draft of `candidates list`) | An input file or directory cannot be read. |
| `io_error` | 73 | A file or the store cannot be read or written. |

Every datum text mode prints is a typed field of `summary` or `items`:
arrays and not joined strings, numbers and booleans as such, `null` where
text prints `-` or nothing. For every status but `ok`, `summary` is `{}` and
`items` is `[]`. `diagnostics` holds every line the run wrote to stderr, in
order: the error message of a failed run, the warnings and advisories of a
successful one. `docs/reference/cli.md` lists the fields per command.

Once `--format json` itself was read, the one line is always printed, for a
usage error too. A `--format` that is repeated, has no value or has a value
other than `json` or `text` exits 64 with an empty stdout, as in the spec
commands.

### 6. JSON shapes outside the envelope

`check --closure --format json`, `drift --format json`, `ingest`, `backlog`,
`diff`, `check-drift`, `supersede`, `inbox dump` and `raki code` keep their
own JSON shape for a successful run. DEC-RAKI-006 freezes their top-level
keys (its option D keeps one shape per command), and a second schema for
them would double the surface without a consumer asking for it. Their usage
errors follow section 2 and their store errors section 4.

### 7. Exit codes

One table holds for every command except `raki code`:

| Code | Meaning |
|---|---|
| 0 | The command ran and the report is clean. |
| 1 | The command ran and the report is not clean: a conflict, drift, a failed gate, a not-found or refused item of a store command. |
| 2 | Refused: the arguments parsed and the command declined (the list of section 2). |
| 64 | Usage error (section 2). |
| 65 | Malformed input: a spec, a store, a drift file, a proposal or a task record that does not parse. |
| 66 | An input that cannot be read or is not there, an explicit `--store` that is not a directory included. |
| 73 | Store IO error (section 4). |

This ADR does not change the other codes `raki` emits: 3 (`solve` with
solver status `Unknown`), 74 (stdout write error), 75 and 76 (store lock and
`--expect-version`, ADR-0012), 77 (refused by recorded state, ADR-0014 and
ADR-0015) and 141 (stdout closed by the reader). `docs/reference/cli.md`
§"Exit codes" is the reference and names the commands for each code.

### 8. Disposition of the review items

| Id | Disposition |
|---|---|
| P-15 | Fixed (section 3). |
| P-16 / #37 | Fixed (section 2): one usage code, 64. |
| P-17 | Fixed (section 4, and ADR-0013 for the empty store). |
| P-18 | Fixed: the `--store` of `lineage SPEC NODE` is checked for every node kind (section 4). It is still only read for a `claim:` node. |
| P-19 | Fixed for the eight store commands (section 5). `check --closure --format json` keeps its own shape (section 6). |
| P-39 | `exit_code` is not in the envelope (section 3). |
| N-14 | Fixed (section 2). Trailing positional arguments of the spec commands are refused too (#76). |
| N-17 | Fixed (section 4). |
| non-email `--by` | Fixed (section 2). |

### 9. Where the contract departs from DEC-RAKI-005 and DEC-RAKI-006

- **DEC-RAKI-005** gives `check --closure` the usage code 2 and states that
  the closure path emits neither 64 nor 66. Its usage code is 64, and an
  explicit `--store` that is not a directory exits 66. Its presence model
  (0, 1), 65 and 73 are unchanged, and so is the refusal code 2 of an empty
  store and of an unknown `--claim`.
- **DEC-RAKI-006** puts usage at 2 in the exit band of every subcommand and
  lists 66 as not emitted. Usage is 64 and 66 is emitted for a missing
  explicit store. Its Tier 1 JSON shapes (closure, drift, ingest) are not
  touched (section 6). The enum names of section 3 are in the spec-report
  envelope, which DEC-RAKI-006 does not list.

Both files live in the requirements repository
(its `decisions/` directory). This repository does not change them.
They need a follow-up there: an amendment or a superseding DEC that records
usage code 64, the 66 for an explicit store, and the envelope as a Tier 1
surface.

## Alternatives considered

### Keep two contracts behind a flag

This was the first form of this ADR. Rejected by issue #143: every command
had two behaviours, every test ran twice, and a consumer that forgot the
flag read the old shapes without a warning.

### An environment variable that selects a contract

Rejected. A variable set in one shell changes what a script reads, with
nothing in the command line to show it.

### The envelope for `check --closure` too

Rejected for now (section 6): its shape is a Tier 1 surface of DEC-RAKI-006
and the strict gate of every consumer parses it.

## Consequences

- An agent gets one usage code, typed JSON from every store command, and a
  non-zero exit for a store it mistyped, without passing a flag.
- A script written for the old default breaks where it read exit 2 for a
  usage error, the `exit_code` key, the `owners` or `claims` arrays of a
  conflict item, or a CamelCase enum name in JSON. There is no compatibility
  mode; the fix is to read the fields this ADR names.
- An unknown command prints a pointer to `raki help` on stderr instead of
  the help text on stdout, and `invariant rename` rejects an empty `--to`
  before it opens the store.
- `diagnostics` of a store-command report is filled by the one stderr sink
  of the binary (`stderr_emit`), so a new message needs no second code path.
- `crates/hueraki-cli/tests/contract.rs` is the process test of this ADR:
  one test per exit code of section 7 and one per claim below.
- `raki.reqspec` holds the claims of this ADR:
  `claim_contract_flag_is_refused`,
  `claim_contract_v2_usage_error_exits_64`,
  `claim_contract_v2_report_names_are_stable`,
  `claim_contract_v2_store_error_is_operational`,
  `claim_contract_v2_conflict_sides_pair_claim_with_owner` and
  `claim_spec_report_envelope_schema`. The `v2` in four claim ids and in the
  schema string is a name, kept so that stored lineage and readers of the
  schema string do not break; it does not mean a second contract exists.

## Related

- ADR-0004 (strict closure, `--require-nonempty`), ADR-0006, ADR-0007,
  ADR-0009, ADR-0010: the commands whose usage and store errors this ADR
  defines.
- ADR-0012 (store lock and versions), ADR-0013 (non-vacuous closure),
  ADR-0014, ADR-0015, ADR-0016: codes 75, 76, 77 and the refusals of the
  closure gate.
- DEC-RAKI-005, DEC-RAKI-006 (requirements repository): section 9.
- Issues #37, #39, #63, #75, #76, #80, #120, #143.
