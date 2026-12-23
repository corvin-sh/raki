---
id: "0034"
title: "MCP tools `invariant_add` and `lineage_attach`, and coverage through `check`"
status: proposed
created: 2026-12-23
updated: 2026-12-23
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0034: MCP tools `invariant_add` and `lineage_attach`, and coverage through `check`

## Context

An agent that reaches raki only through `raki mcp` can read a claim and
propose one, but it cannot say which code and which test implement the
claim, and it cannot see whether the claim is covered. `raki invariant add`
and `raki lineage attach` have no tool, the `lineage` tool reads only, and
the `check` tool takes a spec file and nothing else.

`raki lineage attach` also gave wrong advice. For an invariant that is not
in the store it said: run `raki invariant promote` first. That command
takes a port candidate. New code has none, and its invariant is made with
`raki invariant add` ([ADR-0006](0006-invariants-for-new-code.md)).

This record replaces or adds to four sentences of earlier records. None of
those files is edited, and the rest of each holds unchanged.

- [ADR-0033](0033-mcp-show-tool-and-strict-names.md) section 1: "The MCP
  server has ten tools: `check`, `conflicts`, `rank`, `backlog`, `inbox`,
  `lineage`, `propose`, `approve`, `apply` and `show`, in this order."
  Replaced by section 1 below.
- [ADR-0016](0016-raki-mcp-stdio-server.md) section 7: "A write command
  accepts `--idempotency-key K`", followed by the list of those commands.
  Section 5 below adds `invariant add` and `lineage attach` to the list.
- ADR-0016 section 5: "`isError` is true exactly when the command ended
  outside the presence band". Section 4 below adds one case for the two new
  tools.
- [ADR-0012](0012-store-write-lock-and-expect-version.md) section 4:
  "`invariant add`, `invariant defer`, `invariant remove` and `invariant
  rename` have no JSON output". Section 2 below replaces it for `invariant
  add`.

## Decision

### 1. Twelve tools

The MCP server has twelve tools: `check`, `conflicts`, `rank`, `backlog`,
`inbox`, `lineage`, `propose`, `approve`, `apply`, `show`, `invariant_add`
and `lineage_attach`, in this order. A tool still has the name of its
command, with `-` and a space written as `_`, and no prefix. The ten tools
of ADR-0033 keep their names and their places.

`invariant_add` and `lineage_attach` write the store. Each requires
`idempotency_key`, as every write tool does. The `lineage` tool still reads
only: it refuses `attach` as its `spec` argument with -32602 and runs no
command.

### 2. `invariant_add`

The tool runs `raki invariant add --id ID --claim CLAIM --title TEXT --spec
SPEC [--store DIR] [--expect-hash V] --idempotency-key K --format json`.

| Argument (`*` required) | Passed as |
|---|---|
| `id`* | `--id ID` |
| `claim`* | `--claim CLAIM` |
| `title`* | `--title TEXT` |
| `spec`* | `--spec SPEC` |
| `store` | `--store DIR` |
| `expect_hash` | `--expect-hash V` |
| `idempotency_key`* | `--idempotency-key K` |

`spec` is required because the server has no configuration of its own to
find a spec with. The rules of the command hold unchanged: the claim must
be declared in the spec, and an id that is in the store is refused
(ADR-0006). Nothing is written for either refusal.

`raki invariant add` gets `--format json|text`. With `json` it prints one
`raki.spec-report.v1` envelope with the command `invariant-add`. The
`summary` of an added invariant has `invariant`, `invariant_status`
(`proposed`), `claim`, `store` and `store_hash`. Without `--format` the
command prints and exits as before.
`invariant defer`, `remove` and `rename` stay without a JSON output.

`--seam` and `--kind` are not arguments of the tool. An invariant added
through MCP gets the defaults of the command.

### 3. `lineage_attach`

The tool runs `raki lineage attach --invariant ID --file PATH [--lines A-B]
[--symbol NAME] [--span-kind KIND] --by EMAIL [--store DIR] [--expect-hash
V] --idempotency-key K --format json`.

| Argument (`*` required) | Passed as |
|---|---|
| `invariant`* | `--invariant ID` |
| `file`* | `--file PATH` |
| `by`* | `--by EMAIL` |
| `lines` | `--lines A-B` |
| `symbol` | `--symbol NAME` |
| `kind` | `--span-kind KIND`; `impl` or `test` |
| `store` | `--store DIR` |
| `expect_hash` | `--expect-hash V` |
| `idempotency_key`* | `--idempotency-key K` |

A call needs `lines` or `symbol`. With `lines` the span is a line range and
`symbol` is a label. With `symbol` alone the span is anchored on the one
definition of the symbol in the file
([ADR-0009](0009-symbol-anchored-lineage-spans.md)). A call with neither,
and a `kind` other than `impl` or `test`, is -32602 before any command
runs. `file` is read from the working directory of the server.

The envelope of the command names the span: `summary.kind` is the span
kind and `summary.anchor` is `lines` or `symbol`. An invariant that is not
in the store gives the status `not_found`, and nothing is written.

`--replace`, `--remove`, `--title`, `--evidence`, `--date`, `--claim` and
`--spec` are not arguments of the tool. No tool removes a span, and no
tool runs `invariant defer`, `remove`, `rename` or `promote`.

### 4. A refused write is a tool error

ADR-0016 section 5 says that exit 1 of a command is a finding and that
`isError` is then false. That holds for a command that reads. `invariant
add` and `lineage attach` either save the store or refuse, and some of
their refusals end with exit 1: a claim the spec does not declare
(`invalid_input`), an invariant that is not in the store and a symbol
without exactly one definition (`not_found`). For the tools
`invariant_add` and `lineage_attach`, `isError` is therefore true for
every exit code other than 0. The status stays the one the command gave,
and the exit codes of the two commands do not change.

### 5. Idempotency keys of the two commands

`raki invariant add` and `raki lineage attach` accept `--idempotency-key
K`, in the format of ADR-0016 section 7. The flag is optional on the
command line, and without it each command behaves as before this record.
`raki lineage attach --remove` does not accept it.

The key record is the file `idempotency/<sha256 of K>.key` of the store
directory, with the schema `raki.idempotency.v1` and the lines of ADR-0016
section 7. `command` is `invariant-add` or `lineage-attach`, `handle` is
the invariant id, `status` is `ok`, `exit` is 0, `next` is empty and
`response` is the JSON envelope of the call on one line, in text mode too.
`request-sha256` covers the command and every argument other than
`--idempotency-key` and `--format` with their values. `--expect-hash` and
its value are covered.

The record is written after `store.txt` is saved and before `store.lock`
is released. Only a call that saved the store records its key. A refusal,
a usage error and a failed call record nothing, so the same key can be
sent again and the call runs again.

A command with a key takes the lock and looks the key up before it
compares `--expect-hash` with the store and before it reads the spec or
the file of the span. When the key is recorded for the same command and
the same `request-sha256`, the call is a replay. A replay writes nothing:
no invariant, no span, no key record. It prints the stored response with
`"replayed":true` added as its last key and exits 0. In text mode it
prints `replayed=true status=ok handle=<invariant id>` and a `next=` line.
A replay of `invariant add` is therefore not refused as an id that exists,
and a replay that carries the `--expect-hash` the first call made stale is
not a `hash_mismatch`.

A key that is recorded for another command or for other arguments is
refused with the status `not_permitted`, exit 2, and nothing is written.

When the store was saved and the key record cannot be written, the command
ends with `io_error` and says that the store was written. The same call
is then no replay: `invariant add` is refused because the id exists, and
`lineage attach` refreshes the same span in place and records the key.

### 6. Coverage through `check`

The `check` tool gets five optional arguments.

| Argument | Type | Passed as |
|---|---|---|
| `coverage` | boolean | selects the coverage form when `true` |
| `strict` | boolean | `--strict` when `true` |
| `require_test` | boolean | `--require-test` when `true` |
| `claim` | string | `--claim ID` |
| `store` | string | `--store DIR` |

With `coverage` true the tool runs `raki check --coverage --spec SPEC
[--claim ID] [--strict] [--require-test] [--store DIR] --format json`.
Without it the tool runs `raki check SPEC`, as before. `strict`,
`require_test`, `claim` or `store` without `coverage` true is -32602
before any command runs. `false` is the same as no argument. `check` reads
only and has no `idempotency_key`.

The coverage form prints a JSON object of its own, without a `status` key.
`result` holds that object unchanged, and the status of the tool result is
derived from the exit code, as ADR-0016 section 5 says for a result
without one: `ok` for exit 0 and `findings` for exit 1. A claim that is
not covered is a finding and not a tool error. An unknown claim and a
store that cannot be read are tool errors.

### 7. The unknown-invariant message of `lineage attach`

For an invariant that is not in the store, `raki lineage attach` says: add
it with `raki invariant add` first, or with `raki invariant promote` when
it comes from a port candidate. The usage text of the command says the
same. No message or usage text of `lineage attach` names `invariant
promote` as the way to an invariant for new code.

## Alternatives considered

- **A tool for coverage.** Rejected: a tool is named after its command, and
  coverage is a form of `raki check`.
- **Let the `lineage` tool attach.** Rejected: one tool would then read or
  write depending on an argument value, and a read tool has no key.
- **No key for `lineage attach`, because a second attach of the same span
  refreshes it in place.** Rejected: every write tool requires a key
  (ADR-0016 section 7), and a retry that carries a stale `expect_hash`
  would be refused though its write was made.
- **Span removal and the other `invariant` commands as tools.** Left out:
  the agent path is to add and to link. Corrections stay on the command
  line.

## Consequences

- `tools/list` has two more entries and `check` five more optional
  arguments. No status, exit code or envelope key is removed or renamed.
- `invariant add` has a JSON form. Two more commands write key records.
- An agent can read a claim, propose one, link code and a test to it and
  see that the claim is covered, all without opening the spec or the store.
