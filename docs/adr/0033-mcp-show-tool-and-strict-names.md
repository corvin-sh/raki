---
id: "0033"
title: "MCP tool `show`, bounded `raki show`, and `strict_names` of `propose`"
status: proposed
created: 2026-12-23
updated: 2026-12-23
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0033: MCP tool `show`, bounded `raki show`, and `strict_names` of `propose`

## Context

An agent that reaches raki only through `raki mcp` could not read a claim:
`check` gives counts and `rank` gives ids. It had to open the whole spec
file. It also had no list of the names a spec uses, so it could write a
contradiction under a new name, which the solver compares with nothing, and
`propose` answered `ok` with a warning that is easy to miss.

[ADR-0032](0032-show-prints-claim-fields-and-text.md) added `raki show` and
said: "The MCP server keeps its nine tools. `show` is not one of them." This
record replaces that sentence. It also adds to the tool table of
[ADR-0016](0016-raki-mcp-stdio-server.md) section 4. The rest of both
records holds unchanged, and neither file is edited.

## Decision

### 1. Ten tools

The MCP server has ten tools: `check`, `conflicts`, `rank`, `backlog`,
`inbox`, `lineage`, `propose`, `approve`, `apply` and `show`, in this order.
A tool still has the name of its command and no prefix. `show` reads only
and has no `idempotency_key`.

| Argument of `show` | Type | Passed as |
|---|---|---|
| `spec` (required) | string | the spec path |
| `claim` | string | `--claim ID` |
| `subject` | string | `--subject NAME` |
| `names` | boolean | `--names` when `true`; `false` is the same as no argument |
| `limit` | integer, 1 to 200 | `--limit N`; 50 when the call has none |
| `after` | integer, 0 or more | `--after N` |

The server filters and cuts nothing. Selection, bound, continuation and
names list are options of `raki show`, and the tool result holds the
envelope that command prints. Two argument types are new in the
`inputSchema`: a boolean, and an integer written in plain digits. A value of
another type or out of range is -32602, before any command runs.

### 2. The bound and how to continue

`raki show --limit N` prints at most N items. N is 1 to 200; anything else
is a usage error with no partial result. The MCP server always passes a
bound, 50 unless the call names one, so every `show` result over MCP is
bounded. On the command line there is no bound without `--limit`.

`--after N` leaves out everything up to place N. The place of a claim is its
position in the document, counted from 1 over all claims of the spec, and
not its id, because two claims can share an id. The place of a name is its
position in the names list.

A run with `--subject`, `--names`, `--limit` or `--after` has three more
keys in `summary`:

- `matched`: how many items match in total, whatever `--limit` and `--after`
  leave out;
- `truncated`: `true` when matching items are left after the last one
  printed, else `false`;
- `next_after`: the value of `--after` (`after` over MCP) that gives the next
  part, or `null` when `truncated` is `false`.

A reader repeats the call with `next_after` until it is `null` and has then
seen every matching item once, in order. The server keeps no cursor. When
`spec_hash` differs between two parts, the spec changed and the reader
starts again. A run without these four options prints what it printed before.

### 3. Subject filter

`--subject NAME` keeps the claims that have exactly that subject: the name
after the `subject` line of the claim, or the subject the solver compares
one of its assertions under. A subject no claim uses gives status `ok` with
no item: it is an answer, not an error. `--claim` and `--subject` together
keep the claims that meet both. An unknown `--claim` id stays
`missing_input`.

### 4. Names list

`raki show SPEC --names` prints the names the claims of the spec use instead
of the claims: first every subject, then every `forall` type, then every
full attribute id, each group sorted. It reads the same vocabulary as the
name check of `propose` ([ADR-0027](0027-fragment-name-check-and-vocabulary.md)
section 1), so a name on the list is a name that check knows.

The declared terms are on the list also when no claim uses them: a term is
the `forall` type `<module>.<Term>`, and each of its `attr` lines is the
attribute `<module>.<Term>.<attr>` with no subject. So is an attribute only
a `where` guard under a declared term reads. Each name is listed once.
The type `<module>.<Term>` is left out while claims in force use the term
only under other full types (ADR-0027 section 1).

An item has `kind` (`subject`, `forall` or `attribute`) and `name`. An
attribute also has `subjects`, the subjects it is used under (empty when it
is used only in claims without a subject), and `alias`: for an attribute of
a `forall` type the id by which a claim without that `forall` names the same
attribute, else `null`. In this mode `summary` has `names`, the number of
items, in place of `claims`. `--names` with `--claim` or `--subject` is a
usage error.

The list is of one spec file. Names that only an overlay spec uses are not
on it.

### 5. `strict_names` of `propose`

`propose` gets the optional boolean `strict_names`. With `true` the server
runs the read-only `raki propose SPEC --claims - --strict-names`, without
`--record`. The call checks and stores nothing: no proposal, no idempotency
record, no change of `store.txt`. A name warning then gives the status
`name_warnings`, with the names in `summary.name_warnings` and
`diagnostics`; `conflicts` and `priority_above_cap` still come first
(ADR-0027 section 4). It is a finding, so `isError` is false.

`idempotency_key` stays required by the schema and is still checked for its
format, but on such a call neither it nor `store` is passed to the command:
the read-only form takes neither. The key therefore stays free, and a later
call with the same key and without `strict_names` records the proposal and
is not a replay. `false` is the same as no argument, and without
`strict_names` the tool does what it did before.

## Alternatives considered

- **Cut the result in the server.** Rejected: the server would then rewrite
  the output of a command, and the command line could not do the same.
- **A separate tool for the names.** Rejected: a tool is named after its
  command, and a second command would repeat the options of `show`.
- **A claim id as the position.** Rejected: an id can occur twice.
- **Strict names that also record.** Rejected: `--strict-names` with
  `--record` is a usage error (ADR-0027 section 4), because a stored
  proposal has the verdict `ok` or `conflicts` only.

## Consequences

- `tools/list` has one more entry and `propose` one more optional argument.
  No status, exit code or envelope key is removed or renamed.
- An agent can read one claim, page through a spec and look up its names
  without opening the file.
