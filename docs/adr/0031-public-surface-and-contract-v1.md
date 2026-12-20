---
id: "0031"
title: "Public surface and contract v1: 19 commands, exit codes 0 / 1 / 2, raki.<report>.v1"
status: accepted
created: 2026-12-15
updated: 2026-12-16
deciders: ["HueRaki core team"]
supersedes: "ADR-0011"
---

# ADR-0031: Public surface and contract v1

## Context

`raki` is about to be published. At commit 58ccb5f it has 39 top-level
commands, a help text of 823 lines, thirteen exit codes and a JSON schema id
that says `v2` although no `v1` exists next to it. A review of every command
(epic #329) found that most of the commands added in the last weeks have no
user outside this repository, that three pairs of commands do one job under
two names, and that no outside tool reads a schema id or tells the
sysexits-style codes apart.

It is cheapest to fix this before the first public release, while nothing
outside depends on the old names. The work is a serial chain of small
changes (issues #302 to #328). Each of them needs one text to cite for what
the surface and the machine contract are when the chain is done. This ADR is
that text.

This ADR states the target. Each part takes effect when the issue that
implements it merges; until then `docs/reference/cli.md` describes what the
binary does. The ADR stayed `proposed` until the closing issue (#328), which accepted it on 2026-12-16.

## Decision

### 1. The public surface

Every command is public. There is no hidden tier, no experimental tier and
no `raki x` entry point. There are no aliases: a renamed command or flag is
gone under its old name from the commit that renames it, and the old name is
an unknown command or flag (exit 2). Callers inside this repository change in
the same pull request; other repositories get an issue.

| Outcome | Commands |
|---|---|
| Kept unchanged | `init`, `propose` (3 forms), `approve`, `apply`, `check <spec>`, `conflicts`, `lineage`, `lineage attach`, `invariant add\|defer\|remove\|rename`, `drift`, `port`, `ingest`, `backlog`, `supersede`, `extract-version`, `mcp`, `source repin`, `help`, `rank` |
| Renamed (no alias) | `check --closure` → `check --coverage`; `invariants list` → `invariant list`; `candidates list` → `invariant list --candidates`; `promote` → `invariant promote`; `lineage detach` → `lineage attach --remove`; `inbox dump` and `owner-inbox` → `inbox`; `drift-snapshot`, `diff`, `check-drift` → `drift` flags; `source-hash` → `source hash`; `source relocate` → `source repin`; `--expect-version` → `--expect-hash` |
| New | `conflicts --explain` |
| Cut | `solve`, `resolve`, `why`, `axes`, `vocab`, `watch`, `dashboard` (plus the `hueraki-tui` crate), `code` ×5, `task` ×3, `snap` ×5, `intent pr-view` |

`rank` is kept unchanged under its own name. It is not renamed to
`check --list-claims`.

`approve` and `apply` stay two commands.

The result is 19 top-level command names: `init`, `propose`, `approve`,
`apply`, `check`, `conflicts`, `rank`, `lineage`, `invariant`, `drift`,
`source`, `inbox`, `port`, `ingest`, `backlog`, `supersede`,
`extract-version`, `mcp`, `help`. (The epic says 18; that count was taken
before `rank` was kept.)

The MCP tool list follows the commands: a tool whose command is cut is cut,
and a tool whose command is renamed takes the new name.

### 2. Exit codes

There are exactly three exit codes, in every command:

| Code | Name | Meaning |
|---|---|---|
| 0 | ok | The command ran and found nothing that fails it. |
| 1 | findings | The command ran and the report is not clean: a conflict, a coverage failure, drift, a flagged source, a spec that does not parse, a failed gate. Also: the solver could not decide. JSON `status` says which (for the solver: `unknown`). |
| 2 | raki error | The command did not produce a report, or declined to do what was asked. Nothing was written. The detail is in `status` and `diagnostics` (section 3). |

No other result code is promised. There is no separate code for "the solver
could not decide" and no sysexits-style code. A gate reads the exit code for
the band and the JSON `status` for the reason.

A process that is killed because the reader closed its stdout ends the way
the shell reports a closed pipe. That is not a result of the command and is
not part of this table.

The codes that no longer exist, and where each one goes:

| Old code | Old meaning | v1 exit | v1 `status` |
|---|---|---|---|
| 3 | solver status unknown | 1 | `unknown` |
| 2 | refused | 2 | `refused` |
| 64 | usage error | 2 | `usage_error` |
| 65 | malformed input | 2 | `malformed_input` |
| 66 | missing input | 2 | `missing_input` |
| 73, 74 | read or write error | 2 | `io_error` |
| 75 | store locked | 2 | `busy` |
| 76 | expected hash did not match | 2 | `hash_mismatch` |
| 77 | not permitted | 2 | `not_permitted` |

### 3. Error detail on exit 2

Exit 2 alone does not say what went wrong. The detail is carried like this:

- **With `--format json`**, stdout is exactly one line: the envelope of
  section 4, with an error `status` from the closed list below, `summary`
  `{}`, `items` `[]`, and at least one entry in `diagnostics` whose `kind` is
  the kind of that status. This holds for every command that accepts
  `--format json`, also for the commands whose successful output is not the
  envelope (`check --coverage`, `drift --upstream`, `ingest`, `backlog`,
  `supersede`).
- **In text mode**, stdout is empty and stderr has one line:
  `raki <command>: <message>`. The same line is written to stderr in JSON
  mode.
- When `--format` itself is missing its value, repeated or not a known
  value, the text rule applies: one line on stderr, nothing on stdout.

The error statuses and their diagnostic kinds are closed lists. A run that
exits 2 has one of these eight statuses, and a run with one of these
statuses exits 2:

| Error `status` | `diagnostics[].kind` | When |
|---|---|---|
| `usage_error` | `usage` | The arguments are wrong: an unknown command, subcommand or flag, a flag without its value or given twice, a missing or extra argument, an invalid value, flags that exclude each other. Nothing was read. |
| `malformed_input` | `parse` | An input that raki must read to do the work does not parse: the store, a proposal file, a fixture, a drift input, an overlay record. Also an unknown format marker (section 8). `file` and `line` name the place when it is known. |
| `missing_input` | `not_found` | A file, directory, store, proposal or claim id that the call names is not there or cannot be opened. |
| `io_error` | `io` | A read or a write failed for another reason. |
| `busy` | `busy` | The store is locked by a running command. Try again. |
| `hash_mismatch` | `hash_mismatch` | `--expect-hash` named another hash than the current one, or the spec changed since the proposal was checked. Read again. |
| `not_permitted` | `not_permitted` | `approve` or `apply` was understood and the state of the proposal does not permit it. |
| `refused` | `refused` | The arguments parsed and the command declined: a coverage check over a store with no invariant or a spec with no claim, an upstream that is not a codebase, a `supersede` whose documents do not match. |

`status` is the class of the run. `kind` is the class of one diagnostic
line; a run can carry further diagnostics (section 4). What exactly was
wrong is in `message`, which is text for people and is not frozen.

A status has one exit code. Two of today's statuses are printed in both
bands: `refused` (exit 1 or 2 in the store commands) and `unreadable` (exit
1 for a candidate draft). In v1 both are errors and exit 2, as `refused` and
`missing_input`. A spec that does not parse stays a finding (`parse_error`,
exit 1): reporting it is what `check` is for, and the other spec commands
report it the same way.

### 4. Schema ids, the envelope and the frozen enums

**Schema ids.** Every schema id has the form `raki.<report>.v1`. The prefix
is `raki`, the name people type. No id carries another version number.

| Id | What it names |
|---|---|
| `raki.spec-report.v1` | The JSON envelope of the commands (below). |
| `raki.proposal.v1` | A stored proposal of `propose --record`, `approve`, `apply`. |
| `raki.idempotency.v1` | A stored idempotency record of a write through MCP. |
| `raki.mcp-result.v1` | The result object of an MCP tool call. |

Versioning rule: **adding a key does not bump the version.** Removing a
key, renaming it or changing what it means bumps `vN`. A reader must ignore
keys it does not know. Proposal files already written under an older id in
this repository are rewritten once by the issue that renames the ids; there
is no reader for the old ids.

**The envelope.** `raki.spec-report.v1` is one JSON object on one line with
six top-level keys, always all present:

| Key | Type | Meaning |
|---|---|---|
| `schema` | string | `raki.spec-report.v1` |
| `command` | string | The command that ran, as section 1 names it (`check`, `conflicts`, `drift`, `inbox`, ...). |
| `status` | string | One value of the report status list below. |
| `summary` | object | Scalars and lists for the whole run. `{}` for an error status. |
| `items` | array | The rows of the report. `[]` for an error status. |
| `diagnostics` | array | Objects with the keys below. |

Each entry of `diagnostics` has five keys: `kind`, `file`, `line`,
`severity`, `message`. `file` and `line` are `null` when the diagnostic has
no place in a file.

Frozen: the six envelope keys, the five diagnostic keys, the schema ids and
the closed enums below. Everything else (the fields inside `summary` and
`items` per command, the JSON of commands that print another shape on
success, the fields inside a proposal or MCP result) is described in
`docs/reference/cli.md` and can gain fields.

JSON keys and enum values of the envelope are snake_case, as they are
today. Text output is for people and is not a parsing surface.

**Closed enums.**

Report `status`:

| Exit | Values |
|---|---|
| 0 | `ok`, `approved`, `applied` |
| 1 | `conflicts`, `unknown`, `drift`, `parse_error`, `not_found`, `invalid_input`, `priority_above_cap`, `source_error`, `name_warnings` |
| 2 | `usage_error`, `malformed_input`, `missing_input`, `io_error`, `busy`, `hash_mismatch`, `not_permitted`, `refused` |

Solver status: `sat`, `unsat`, `unknown`. `unknown` is never success: a
command whose solver status is `unknown` exits 1 with report status
`unknown`.

Diagnostic `severity`: `error`, `warning`, `info`.

Diagnostic `kind` on exit 2: `usage`, `parse`, `not_found`, `io`, `busy`,
`hash_mismatch`, `not_permitted`, `refused` (section 3). The kinds a clean
or failing report carries on exit 0 or 1 are listed per command in
`docs/reference/cli.md`; one of them is fixed here, `private_in_public`
(section 6).

Drift event kind (`drift --from A --to B` over two spec files):
`source_content_changed`, `claim_assertions_changed`, `claim_removed`,
`claim_added`, `oracle_coverage_lost`.

Source state: `current`, `edited`, `unchecked`, `replaced` (section 6).

Adding a value to a closed enum is a change of meaning for a reader that
matches on it, so it bumps the version.

### 5. Merged grammars: `drift` and `inbox`

**`drift`.** One command replaces `drift`, `drift-snapshot`, `diff` and
`check-drift`. The flags select what is compared:

```text
raki drift --upstream DIR --target DIR [--store DIR] [--format json|table]
raki drift --from A --to B [--source-root DIR] [--require-pinned] [--format json|text]
raki drift --from A --to B [--format json|table]
raki drift --from A --to B --gate [--threshold strict|relaxed] [--format json|table]
```

| Form | Replaces | What it does |
|---|---|---|
| `--upstream DIR --target DIR` | `drift` (unchanged) | Compare the code of a target with the upstream it was ported from. |
| `--from A --to B`, two spec files | `drift-snapshot A B` | Compare two versions of a spec and read the pinned sources of `B`. Prints the envelope with `command` `drift`. |
| `--from A --to B`, two outputs of `ingest --format json` | `diff A B` | Print what was added, removed and changed between the two. |
| `--from A --to B --gate` | `check-drift A B` | The same comparison as a gate: fail only on a regression. `--threshold` picks the rule. |

Rules:

- `--from` and `--to` come together, and not with `--upstream` or
  `--target`. Anything else is a usage error.
- `A` and `B` are the same kind of file. raki reads the kind from the
  content, not from the name: a file whose first character that is not
  white space is `{` is an `ingest --format json` output, any other file is
  a spec. Two files of different kinds are a usage error.
- `--gate` and `--threshold` need two `ingest` outputs; `--threshold` needs
  `--gate`. `--source-root` and `--require-pinned` need two spec files.
- Exit 0: no drift, or with `--gate` no regression. Exit 1: drift, or with
  `--gate` a regression. Exit 2: section 3.
- There is no `--baseline` flag and `drift` writes no file. `drift-snapshot`
  never wrote one either: it compared two files that the caller kept.

**`inbox`.** One command replaces `owner-inbox` and `inbox dump`:

```text
raki inbox SPEC OWNER-EMAIL [--format json|text]
raki inbox --root DIR --to OUT-DIR [--format md|json]
```

| Form | Replaces | What it does |
|---|---|---|
| `inbox SPEC OWNER-EMAIL` | `owner-inbox SPEC OWNER-EMAIL` | Print the open items of one owner in a spec. With `--format json` it prints the envelope with `command` `inbox`. |
| `inbox --root DIR --to OUT-DIR` | `inbox dump --root DIR --to OUT-DIR` | Read a requirements root and write one file per owner, plus an index, into `OUT-DIR`. |

`inbox` has no subcommand: `inbox dump` is a usage error. `--root` and
`--to` come together and take no positional argument. The MCP tool is named
`inbox`.

### 6. Source states

`raki check` reports one of exactly four states for a quoted source:

| State | Meaning | Counts as evidence | Exit |
|---|---|---|---|
| `current` | The stored words still give the quote hash of the spec. | yes | 0 |
| `edited` | The words changed or are gone at their origin. | no | 1 |
| `unchecked` | There is nothing to compare against. | no | 0 |
| `replaced` | Another source of the spec replaces this one. | no | 0 |

The seven states of ADR-0018 map onto the four like this. The order in
which the rules of ADR-0018 section 3 are tried does not change, and no
exit code of a state changes:

| ADR-0018 state | v1 state |
|---|---|
| `verified` | `current` |
| `drift` | `edited` |
| `tampered` | `edited` |
| `intent-lost` (deleted at source) | `edited` |
| `intent-lost` (purged) | `unchecked` |
| `link-only` | `unchecked` |
| `unverifiable` | `unchecked` |
| `superseded` | `replaced` |

`intent-lost` is split by its reason so that the exit code follows from the
state: every `edited` source fails the check, and no other state does. The
reason stays in the state line, in parentheses, as today.

Only `current` is evidence for a claim.

`private-in-public` is not a state. It becomes a diagnostic: under
`check --public` a private source declared in the public file is one entry
in `diagnostics` with kind `private_in_public` and severity `error`, the
status is `source_error` and the exit code is 1, as today.

The name `current` was chosen over `ok` so that it cannot be confused with
exit code 0. A source state describes a quote against its origin; the word
`stale` describes a code link after the code moved (see the glossary).

### 7. Glossary

Help text and public documentation use these 26 words, each with this one
meaning.

1. **claim**: one requirement or policy statement in a reqspec file, with an id, an owner and a status.
2. **requirement**: a kind of claim that says what the system must, must not or may do.
3. **policy**: a kind of claim that constrains behaviour across the whole system, not one feature.
4. **reqspec**: the plain-text file format raki reads (`*.reqspec`).
5. **modality**: the strength of a claim: `must`, `must not` or `may`.
6. **subject**: the thing a claim is about, for example `checkout.payment`.
7. **status**: where a claim stands: proposed, accepted, rejected, superseded or waived.
8. **owner**: the person or team responsible for a claim. `raki inbox` shows their open items.
9. **conflict**: claims that cannot all hold at once. `raki conflicts` finds them.
10. **source**: a quoted line from a document or a URL that justifies a claim.
11. **quote hash**: a hash of the quoted words of a source. When the words change, the source shows as `edited`. `raki source repin` records the hash again after the words moved or were edited on purpose.
12. **intent**: the link between a claim and the source that says why it exists.
13. **approved**: confirmed by a named approver. Said of a source line and of a proposal.
14. **overlay**: a second reqspec file layered on a base file. It can add claims and cannot change the ones that exist.
15. **vocabulary**: the declared `term`s and `enum`s that the words of a claim name come from.
16. **span**: a file plus a line range or a symbol that implements a claim. You attach it with `raki lineage attach`.
17. **lineage**: the traceability graph from sources through claims to code spans.
18. **coverage**: the check that every claim is linked to code and that every link still points at the code it names (`raki check --coverage`).
19. **invariant**: a code-level rule linked to a claim, with a status (implemented, deferred).
20. **drift**: a difference between two versions of a spec, or between code and what was recorded about it. `raki drift` reports it.
21. **stale**: said of a span whose code changed after it was attached. A source can be `edited` while no span is stale, and the other way round.
22. **seam**: a module boundary of a given kind (wire, storage, model, resource, auth, concurrency).
23. **profile**: the context a claim applies in (UI, API, data lineage, security, accessibility).
24. **store**: the `.hueraki/store` directory where raki keeps spans, invariants and approvals. It is append-only.
25. **expect-hash**: a hash passed with `--expect-hash` on a write, so that a change made in between is refused, not overwritten.
26. **backlog**: the alignment check of requirements documents against claims (`raki backlog`).

Never public (not in help, not in public documentation, not in this
glossary): assertion, anchor, tie, oracle, closure, vacuous, fragment,
attested, snap, snapshot, teleological, huemul, Wave, v2. Internal ids (ADR,
REQ and issue numbers) stay in ADRs and in commit history.

### 8. Format markers

A reqspec file may start with the line `reqspec 1`. The store carries
`format: raki.store.v1` and `seams.yaml` carries `format: raki.seams.v1`.
A file without a marker is format 1. A marker with an unknown version is an
error: exit 2, status `malformed_input`.

### 9. What this ADR supersedes

- **ADR-0011 as a whole.** Its status is now `superseded`. Its one-contract
  rule stands and is restated here; its schema id, its exit-code table and
  its status list are replaced by sections 2 to 4.
- **The `raki snap` command of ADR-0017, by reference only.** The command,
  its subcommands and their exit codes (ADR-0017 sections 1, 4, 5 and 6) are
  cut by section 1. What the overlay directory holds, the quote hash and the
  way `check` reads the overlay stay as ADR-0017 describes them. ADR-0017 is
  accepted and its file is not edited.
- **The intent states of ADR-0018, by reference only.** The seven state
  names (ADR-0018 section 3, and where sections 2, 4 and 8 print them) are
  replaced by the four of section 6. The rest of ADR-0018 stands. ADR-0018
  is accepted and its file is not edited.

Proposed ADRs that describe a cut command (0014, 0024, 0025) are marked
withdrawn by the issue that cuts the command.

### 10. Not decided here

The spelling of the record keys inside the store files is not changed by
this ADR. Section 4 fixes the casing of JSON only.

## Removed surface and how to restore

Every issue that removes or renames a command or flag appends one row to
this table in the same pull request. A row is added only when the removal
has merged; the table starts empty.

Columns:

- **Removed**: the commands, flags or MCP tools that are gone, and what
  replaces them if anything does.
- **Issue**: the issue that removed them.
- **Pre-cut tag**: the annotated git tag on the last commit that still has
  them (`pre-cut/<what>`). The tag message repeats the commit message.
- **Restore**: the steps to bring them back: `git revert <sha>` or
  `git checkout <tag> -- <paths>`, then the claims and the ratchet baseline
  to put back, then `make verify`.

| Removed | Issue | Pre-cut tag | Restore |
|---|---|---|---|
| `solve` (command and MCP tool), the envelope status `unsat` and exit 3 of `solve`. Replaced by `conflicts` (JSON `summary.solver_status`, `summary.unsat_core`, `summary.solver_diagnostics`) and `conflicts --explain` (the `status=`, `unsat_core=` and `diagnostic=` text lines); an undecided run is `unknown` / exit 1 there. | #305 | `pre-cut/solve` | `git revert <sha of the cut(solve) commit>`, or `git checkout pre-cut/solve -- crates/hueraki-cli raki.reqspec .hueraki docs Makefile tools plugin`. Claims to put back: `solve_exits_3_on_unknown` (with `source adr0005_l209_209`), `solve_unknown_not_success` on `raki.SolveReport` (now `conflicts_unknown_not_success`), the `"solve"` lines of `spec_report_envelope_schema` and `status_filter_covers_all_solver_commands`, the two `soft_only_solve_*` lines of `soft_only_conflict_is_a_failing_result`, and `mcp_tool_count == 14`. Ratchet baseline back to 582 (583 implemented invariants). Then `make verify`. |
| `why`, `axes` and `resolve` (commands; none was an MCP tool). Not replaced: `rank` keeps the teleo fixture format and the weighted desirability, `conflicts` lists the conflicts and `propose` / `approve --resolve` keep the precedence outcome of a conflict; the library `hueraki_core::resolve_conflict_weighted` and `ConflictKind` stay (#314). | #306 | `pre-cut/why-axes-resolve` | `git revert <sha of the cut(why-axes-resolve) commit>`, or `git checkout pre-cut/why-axes-resolve -- crates/hueraki-cli raki.reqspec .hueraki docs README.md tools plugin`; the unclaimed-code allow-list (now `tools/unclaimed-allow.txt`, at another path at that tag) is not in this command: put its lines of that tag back by hand. Claims to put back: `why_prints_score_verdict_and_active_contributions` and `why_usage_and_fixture_errors` (with `source clidoc_l39_39`), `resolve_prints_resolution_lines_and_summary` and `resolve_input_errors` (with `source clidoc_l44_44`), `resolve_json_envelope_lists_outcomes` (with `source clidoc_l238_249`), the `"resolve"` and `"axes"` lines of `spec_report_envelope_schema`, the `"resolve"` line of `status_filter_covers_all_solver_commands`, `soft_only_resolve_exit_code` of `soft_only_conflict_is_a_failing_result`, and the `resolve` words of `spec_command_refuses_trailing_argument` and `overlay_spec_variable_read_by_listed_commands_only`; the fixtures `resolve-escalation-tie.reqspec`, `teleo-regulatory.reqspec` and `resolve-priority-winner.reqspec` (now `conflict-priority-winner.reqspec`); the `ConflictKind` allow-list line back to `claim_resolve_prints_resolution_lines_and_summary`. Ratchet baseline back to 581 (582 implemented invariants). Then `make verify`. |
| `vocab` and `watch` (commands; neither was an MCP tool). Not replaced: the name check of `propose` (and `--strict-names`) still reads the spec vocabulary (`SpecVocabulary` stays); `dashboard`, `ingest`, `backlog` and `check --closure` run as before, and a shell loop over them stands in for `watch`. | #307 | `pre-cut/vocab-watch` | `git revert <sha of the cut(vocab-watch) commit>`, or `git checkout pre-cut/vocab-watch -- crates/hueraki-cli raki.reqspec .hueraki docs README.md`. Claims to put back: `vocab_lists_entities_and_attributes` (with `source vocab_adr`), `watch_once_runs_one_cycle_and_exits_0`, `watch_usage_errors_exit_64` and `watch_reruns_only_when_the_snapshot_changes` (with `source projdoc_l893_931`), and the `"vocab"` line of `spec_report_envelope_schema`; the `raki watch` section of `docs/reqspec-projection.md`. Ratchet baseline back to 576 (577 implemented invariants). Then `make verify`. |
| `intent pr-view` (command and the `intent` command group; never an MCP tool). Not replaced: `check --require-attested` keeps the attestation verdicts (`attest_url_sources`, `trusted_signers`) that the report was built on; ADR-0024 is `withdrawn`. | #308 | `pre-cut/intent-pr-view` | `git revert <sha of the cut(intent-pr-view) commit>`, or `git checkout pre-cut/intent-pr-view -- crates/hueraki-cli raki.reqspec raki-proposals.reqspec .hueraki docs`. Claims to put back: `pr_view_flags_unattested_source` (with `source pr_view_attested_reference`), `intent_command_grammar` and the fourteen `pr_view_*` claims from `pr_view_reads_the_working_tree` to `pr_view_is_read_only_and_offline` (with their `source adr0024_l*` lines), the four `pr_view_*` proposals of `raki-proposals.reqspec`, and the `pr_view` word of `overlay_spec_variable_read_by_listed_commands_only`; ADR-0024 back to `proposed`. Ratchet baseline back to 572 (573 implemented invariants). Then `make verify`. |
| `task start`, `task finish`, `task verify` (commands) and the MCP tools `task_start`, `task_finish`, `task_verify`. Not replaced as one command: the done decision is `check --closure --strict --spec S --claim C` plus `drift-snapshot <snapshot> <spec>` (the route of the `spec-implement` skill); the idempotency keys stay on `propose --record`, `approve` and `apply`; the MCP server lists ten tools. ADR-0014 is `withdrawn`. | #309 | `pre-cut/task` | `git revert <sha of the cut(task) commit>`, or `git checkout pre-cut/task -- crates/hueraki-cli raki.reqspec raki-proposals.reqspec .hueraki docs README.md plugin`. Claims to put back: the 23 `task_*` claims from `task_done_needs_closure_and_no_drift` to `task_exit_codes` (with `source task_done_adr`, `task_verify_adr`, `task_next_adr`, `task_order_adr` and the `adr0014_l*` sources), the six `task_*` proposals of `raki-proposals.reqspec`, `mcp_tool_count == 13`, the `task_finish` lines of `mcp_next_uses_tool_names` and `claim_gate_and_task_finish_hygiene` of `strict_all_claims_flags_orphans_and_untagged_test_spans`; the tests `tests/task_flow.rs`, `tests/task_declared.rs` and the task cases of `mcp_server.rs`, `mcp_declared.rs`, `stderr_full.rs`, `strict_hygiene.rs`, `store_lock.rs`, `proposal_flow.rs`; ADR-0014 back to `proposed`. Ratchet baseline back to 556 (557 implemented invariants). Then `make verify`. |
| `snap add`, `snap hash`, `snap refresh`, `snap purge`, `snap rotate` (command `snap`) and the MCP tool `snap_add`. Not replaced: `check` still reads a hand-written quote overlay (`snap/ID.txt|meta`, `refetch/`, `tombstones/`, `salts/KID`, legacy `salt`) and verifies quote hashes through `hueraki_core::intent`; `propose` still refuses words held there; the MCP server lists nine tools. ADR-0025 is `withdrawn`. | #310 | `pre-cut/snap` | `git revert <sha of the cut(snap) commit>`, or `git checkout pre-cut/snap -- crates/hueraki-cli raki.reqspec raki-proposals.reqspec .hueraki docs README.md plugin`. Claims to put back: the 21 claims `snap_retire_current_salt_refused`, `snap_new_salt_mode_0600`, `snap_purge_leaves_no_words`, `mcp_snap_add_writes_only_overlay`, `snapshot_is_looked_up_before_tombstone`, the seven `snap_add_tool_*` / `snap_add_*` MCP claims, `snap_never_fetches`, `snap_writes_only_under_the_overlay`, `snapshot_id_is_random`, `snap_rotate_rehashes_and_keeps_old_salts`, `snap_purge_spawns_no_git`, `snap_exit_codes`, `snap_add_accepts_format`, `snap_add_json_never_holds_the_quote_text`, `snap_add_that_stores_nothing_prints_nothing` (with their `snap_*_reference`, `mcp_snap_add_adr`, `adr0025_l*` and `adr0017_l*` sources), five `snap_*` proposals of `raki-proposals.reqspec`, `mcp_tool_count == 10`, the old bodies of `overlay_layout`, `overlay_modes_are_owner_only` and `no_command_writes_the_bare_legacy_hash`; the tests `tests/snap.rs`, `tests/snap_declared.rs` and the snap cases of `mcp_server.rs` and `mcp_declared.rs`; ADR-0025 back to `proposed`. Ratchet baseline back to 533 (534 implemented invariants). Then `make verify`. |
| `code check`, `code prove`, `code accept`, `code replay`, `code authorize` (command `code`; never an MCP tool). Not replaced. This cut left the library code-profile stack in place; #312 (next row) removed it, all but the SHA-256 functions of `hueraki_core::code`. `docs/code-profile.md` and `docs/code-evals.md` are deleted, the text of the first is kept unchanged as `docs/history/code-profile-pre-cut.md` because library claims cite its lines; `examples/code-profile/` and the `make examples-code-profile` target are deleted (the addition contract that `hueraki-spec` parses in a test is now inline). | #311 | `pre-cut/z3-code` | `git revert <sha of the cut(z3-code) commit>`, or `git checkout pre-cut/z3-code -- crates/hueraki-cli crates/hueraki-spec raki.reqspec .hueraki docs examples Makefile README.md`. Claims to put back: `raki_code_keeps_its_own_contract` (with `source adr0011_l48_49`), `code_help_prints_the_code_usage`, `code_usage_failure_exits_2`, `code_failure_report_follows_the_format` and `code_contract_input_and_check_exits` (with `source clidoc_l4406_4452`); the code cases of `tests/code_watch_dashboard_help.rs`, `tests/contract.rs`, `tests/help_flag.rs` and `tests/broken_pipe.rs`; the `raki code` section of `docs/reference/cli.md`. Ratchet baseline back to 512 (513 implemented invariants). Then `make verify`. |
| No command and no MCP tool: the library code-profile stack that the `code` cut (#311) left with no caller. `hueraki_core::code` keeps only `sha256`, `sha256_reader`, `sha256_parts` and the crate-private `sha256_concat` (the CLI digests and `hueraki_core::intent` call them); its constants, code IR types, `Diagnostic`, `example_value`, `Verdict`, `aggregate`, `ProofRun`, `Identity`, `Evidence`, `RunBinding`, `ConductContext`, `Decision` and `Admission` are gone. Also gone: `hueraki_spec::parse_code` and `code_example_values` (module `code_parser`), `hueraki_extract::extract_code` (module `code_frontend`), `hueraki_solver::prove_code`, `check_code_observation`, `CodeSolverOptions` and the Z3 backend (module `code_backend`, the `HUERAKI_Z3` test variable), `hueraki_oracles::admit_code` and `code_action_allowed`; the three `code` lines the top-level help still printed and the `code authorize` row of `docs/reference/cli.md`. Not replaced. | #312 | `pre-cut/z3-code-library` | `git revert <sha of the cut(z3-code-library) commit>`, or `git checkout pre-cut/z3-code-library -- crates raki.reqspec .hueraki docs README.md`; the unclaimed-code allow-list (now `tools/unclaimed-allow.txt`, at another path at that tag) is not in this command: put its lines of that tag back by hand. Claims to put back (11): `extract_code_returns_a_program_or_one_diagnostic` (with `source codeprofile_l126_126`), `core_code_verdict_and_decision_names`, `core_code_verdict_aggregation`, `core_code_identity_and_run_fingerprints`, `core_code_profile_constants_and_limits` and `core_code_example_value_and_signed_bounds` (with `source b1_codeprofile_l102_112`), `oracles_admit_code_requires_exact_identity` and `oracles_admit_code_conduct_binding` (with `source b1_codeprofile_l157_167`), `oracles_code_action_allowed_is_an_exact_grant_query` (with `source b1_codeprofile_l52_58`), `spec_parse_code_and_example_values` and `solver_code_backend_prove_and_observe`; their invariants REQ-INV-522, 546, 547, 549, 550, 551, 555, 556, 557, 572 and 579 with their spans; the code-IR, `Diagnostic` and `CodeSolverOptions` lines of the allow-list. `core_code_sha256_functions` (REQ-INV-548) was kept. Ratchet baseline back to 507 (508 implemented invariants). Then `make verify`. |
| `dashboard` (command; never an MCP tool) and the `hueraki-tui` crate (`render_frame`, `DashboardData` and the pane types). Not replaced: `ingest --format json`, `backlog` and `inbox dump` give the same data; the workspace has 9 crates. `docs/dashboard.md` and the `raki dashboard` section of `docs/reqspec-projection.md` are deleted. | #313 | `pre-cut/dashboard-tui` | `git revert <sha of the cut(dashboard-tui) commit>`, or `git checkout pre-cut/dashboard-tui -- Cargo.toml Cargo.lock crates raki.reqspec raki-proposals.reqspec .hueraki docs README.md CLAUDE.md`. Claims to put back (3): `dashboard_once_renders_one_frame`, `dashboard_frame_breadcrumb_on_stderr` and `dashboard_error_exits` (with `source dashdoc_l15_39`); their invariants REQ-INV-498, 499 and 500 with their spans; the dashboard cases of `tests/code_watch_dashboard_help.rs`, `tests/broken_pipe.rs` and `tests/contract.rs`. Ratchet baseline back to 496 (497 implemented invariants). Then `make verify`. |
| No command and no MCP tool: the unreachable part of the teleology layer (audit of #314). Removed library items: `hueraki-lineage` objective drift (`ObjectiveDriftKind`, `ObjectiveDrift`, `objective_fingerprint`, `detect_objective_drift`, `claims_affected_by_objective_drift`); `hueraki-store` `HuemulStore::put_objective`, `put_contribution`, `objectives`, `contributions`, the anchor kinds `Objective` and `Contribution` and the tie kinds `ContributesTo`, `ContributionTargetsObjective` and `ObjectiveParent`; `hueraki-solver` `resolve_report`, `solve_and_resolve` and `resolution_summary`; `hueraki-core` `Reversibility`, `derive_reversibility` and the unweighted `desirability`. Kept, because `rank` and `propose` reach them: the `objective` and `contribution` ReqSpec grammar, the core teleology types, `desirability_weighted`, `rank_claims`, `resolve_conflict_weighted`, `explain` and `ConflictResolution`. The objective drift section of `docs/lineage-and-drift.md` and the objective and contribution paragraphs of `docs/huemul-storage.md` are deleted. | #314 | `pre-cut/teleology` | `git revert <sha of the cut(teleology) commit>`, or `git checkout pre-cut/teleology -- crates raki.reqspec .hueraki docs`; the unclaimed-code allow-list (now `tools/unclaimed-allow.txt`, at another path at that tag) is not in this command: put its lines of that tag back by hand. Claims to put back (6): `store_teleo_objectives_and_contributions_round_trip`, `objective_fingerprint_is_fnv1a64_hex`, `objective_drift_events_are_ordered`, `objective_drift_affected_claims_are_sorted`, `solver_resolve_report_and_solve_and_resolve` and `core_teleology_reversibility_and_guards` (with `source huemul_l48_67` and `source lineagedoc_l94_135`); their invariants REQ-INV-508, 515, 516, 517, 576 and 543 with their spans; drop `core_guard_and_contribution_activity` (REQ-INV-583), which carries the guard half of the last one. Ratchet baseline back to 493 (494 implemented invariants). Then `make verify`. |
| `owner-inbox` and the `inbox dump` subcommand, merged into one `inbox` command (issue #315): `inbox SPEC EMAIL [--format json\|text]` prints the owner view (JSON envelope `"command":"inbox"`, text mode escapes control characters of spec ids and titles, absorbing #168) and `inbox --root DIR --to OUT-DIR [--format md\|json]` writes the per-owner files with the same exit codes; the MCP tool `owner_inbox` is renamed `inbox`; `HuemulStore::owner_inbox` is renamed `HuemulStore::inbox`. | Tag `pre-cut/owner-inbox`. `git revert <sha>`, or `git checkout pre-cut/owner-inbox -- crates raki.reqspec raki-proposals.reqspec .hueraki docs README.md CLAUDE.md plugin tools`; the unclaimed-code allow-list (now `tools/unclaimed-allow.txt`, at another path at that tag) is not in this command: put its lines of that tag back by hand. Claims to rename back: `inbox_root_writes_bucket_files_and_index` -> `inbox_dump_writes_bucket_files_and_index` and `inbox_root_exit_codes` -> `inbox_dump_exit_codes`; their invariants REQ-INV-584 and 585 go back to REQ-INV-489 and 490 with their spans (retire plus add through `raki lineage detach`, `invariant remove`, `invariant add`, `lineage attach`). Ratchet baseline stays 488 (489 implemented invariants). Then `make verify`. |
| `promote`, `candidates list` and `invariants list` as top-level commands (none was an MCP tool). Renamed into the `invariant` family with no aliases: `invariant promote`, `invariant list --candidates` and `invariant list`; the old spellings exit 64 as unknown commands, and `invariant list` no longer prints the wrong-noun nudge. `make raki-gate` now counts `summary.invariants` of `invariant list --status implemented --format json` (#179). | #316 | `pre-cut/invariants-candidates-promote` | `git revert <sha of the cut(invariants-candidates-promote) commit>`, or `git checkout pre-cut/invariants-candidates-promote -- crates/hueraki-cli crates/hueraki-spec crates/hueraki-extract raki.reqspec .hueraki docs Makefile tools plugin`. No claim was retired: put back the wording of `promote_checks_the_candidate_id_before_any_read`, `candidates_list_rows_from_port_drafts`, `invariants_list_rows_and_status_filter` (drop the `*_command` lines) and `invariants_list_error_exits` (`invariants_list_old_plural_command_exit_code` back to `invariants_list_mutation_subcommand_exit_code`). Ratchet baseline unchanged (488, 489 implemented invariants). Then `make verify`. |
| `lineage detach`, the top-level `source-hash` and `source relocate` (commands; no MCP tool was removed). Renamed with no aliases: `lineage attach --remove` (same flags, output and exit codes; with `--replace` it is exit 64; the JSON `command` value stays `lineage-detach`), `source hash` and the bulk form of `source repin` (`source repin SPEC [--source-root DIR] [--write [--store DIR]]`; `--spec` selects the single-alias form). The MCP `lineage` tool guard refuses only `spec` = `attach`. ADR-0021 has an amendment. | #317 | `pre-cut/detach-source-hash-relocate` | `git revert <sha of the cut(detach-source-hash-relocate) commit>`, or `git checkout pre-cut/detach-source-hash-relocate -- crates raki.reqspec .hueraki docs plugin`. Claims renamed back: `lineage_attach_remove_symbol_needs_value` to `lineage_detach_symbol_needs_value` (with `source lineage_detach_reference`) and `source_repin_needs_approved_proposal` to `source_relocate_needs_approved_proposal`; the other `relocate_*` and `source_hash_*` claims were only reworded. Ratchet baseline unchanged (488). Then `make verify`. |
| `drift-snapshot`, `diff` and `check-drift` (commands; none was an MCP tool). Folded into `drift` with no aliases (section 5): `drift --from A --to B [--source-root DIR] [--require-pinned] [--format json\|text]` over two spec files (was `drift-snapshot A B`; the JSON `command` value and the stderr prefix are `drift`), `drift --from A --to B [--format json\|table]` over two outputs of `ingest --format json` (was `diff A B`; the table starts with `raki drift`) and `drift --from A --to B --gate [--threshold strict\|relaxed] [--format json\|table]` (was `check-drift A B`; the table starts with `raki drift --gate`). The kind of `A` and `B` is read from the content (first non-white-space character `{` = ingest output); every other flag mix is exit 64; the old names are unknown commands. `drift --upstream DIR --target DIR` is unchanged. No `--baseline` flag, no file written. Absorbs #156 (text mode over two spec files prints `sources_verified=N sources_unpinned=M` on every run; ADR-0013 section 6) and #297 (the three-field closure footer in `docs/drift-format.md`). `examples/check_drift_pair.sh` is renamed `examples/drift_gate_pair.sh`. | #318 | `pre-cut/drift-snapshot-diff-check-drift` | `git revert <sha of the cut(drift-snapshot-diff-check-drift) commit>`, or `git checkout pre-cut/drift-snapshot-diff-check-drift -- crates raki.reqspec raki-declared.reqspec .hueraki docs README.md plugin tools examples`. No claim was retired. Claims to rename back (their invariants REQ-INV-287, 465, 466, 475, 476 and 477 keep their ids): `drift_from_to_counts_verified_and_unpinned_sources` to `drift_snapshot_counts_verified_and_unpinned_sources` (with `j.text_output_for_unpinned_specs == unchanged` and the old text of ADR-0013 section 6), `drift_from_to_ingest_presence_exit_and_output` to `diff_presence_exit_and_output`, `drift_from_to_ingest_input_errors` to `diff_input_errors`, `drift_gate_regression_rules` to `check_drift_regression_rules`, `drift_gate_table_or_json_report` to `check_drift_table_or_json_report` and `drift_gate_input_errors` to `check_drift_input_errors`; the line `spec_report.commands contains "drift"` of `spec_report_envelope_schema` back to `"drift-snapshot"`; `drift_from_to_previous_field` of `version_field_per_json_read` and `same_as_drift_from_to` of `source_repair_uses_source_root_and_confinement` back to their `drift_snapshot` spellings. Ratchet baseline unchanged (488, 489 implemented invariants). Then `make verify`. |
| The `check --closure` flag. Renamed `check --coverage` with no alias (same flags, exit codes and JSON); `check --closure` is an unknown flag, exit 64. The text summary line is `coverage: total=N failures=N claim_failures=M` (was `closure: total=...`) and the other stderr diagnostics of the command (orphan invariant, untagged test span, claim coverage, no test span, changed or out-of-range spans, unreferenced symbols, re-run hint) start with `coverage:`. | #319 | `pre-cut/closure-flag` | `git revert <sha of the cut(closure-flag) commit>`, or `git checkout pre-cut/closure-flag -- crates raki.reqspec .hueraki docs/reference README.md Makefile tools plugin .claude`. No claim was retired or renamed (ids keep `closure`); put back the wording `check --closure` in the comment near the batch-1 note and in `status_filter_applies_to contains "check --closure --spec"` of `raki.reqspec`. Ratchet baseline unchanged (488, 489 implemented invariants). Then `make verify`. |
| The `hueraki.*` schema ids. Renamed to `raki.<name>.v1` with no alias: `raki.spec-report.v1` (was `hueraki.spec-report.v2`), `raki.proposal.v1`, `raki.idempotency.v1`, `raki.mcp-result.v1`, `raki.snap.v1`, `raki.snap-refetch.v1` (were `hueraki.<name>.v1`); a record with an old id is refused like any unknown schema. The `.hueraki/store/proposals/*` records were rewritten in one pass. Four claims added: `schema_ids_are_raki_v1`, `adding_json_keys_never_bumps_schema`, `envelope_keys_are_frozen`, `closed_enums_are_frozen` (REQ-INV-586..589). | #320 | `pre-cut/schema-v2` | `git revert <sha of the cut(schema-v2) commit>`, or `git checkout pre-cut/schema-v2 -- crates raki.reqspec raki-declared.reqspec raki-proposals.reqspec .hueraki docs plugin`. No claim was retired. Claims to rename back (invariants REQ-INV-008..011 keep their ids): `contract_usage_error_exits_64`, `contract_report_names_are_stable`, `contract_store_error_is_operational`, `contract_conflict_sides_pair_claim_with_owner` to their `contract_v2_*` spellings; remove the four added claims and REQ-INV-586..589. Ratchet baseline 488 -> 492 (489 -> 493 implemented invariants). Then `make verify`. |
| The sysexits-style exit codes 3, 64, 65, 66, 73, 74, 75, 76 and 77 and the constants `EXIT_LOCKED`, `EXIT_VERSION_MISMATCH`, `EXIT_NOT_PERMITTED` and `EXIT_STDOUT_IO_ERROR`. Every command now ends with 0, 1 or 2 (section 2); 141 for a closed stdout is unchanged. The code of a run is the code of its status (`SpecStatus::exit_code`) and `process_exit` maps every other value to 2. The statuses `unreadable`, `invalid_fixture`, `malformed_store`, `malformed`, `locked`, `version_mismatch` and the proposal-flow names (`open_conflicts`, `already_approved`, `already_applied`, `not_approved`, `wrong_token`, `unknown_proposal`, `malformed_proposal`, `idempotency_key_reused`) are replaced by the eight error statuses of section 3; a store-command `refused` and an unreadable candidate draft no longer exit 1. On exit 2 every command that accepts `--format json` prints the error envelope (the proposal flow adds `proposal` and `next` after the six keys), and every `diagnostics` entry is an object with `kind`, `file`, `line`, `severity`, `message` (it was a string). The solver status `unknown` of the read-only `propose` is exit 1 (was 3). The MCP status comes from the envelope; the exit-code fallback knows only `ok`, `findings`, `refused` and `io_error`. Moots #248. | #321 | `pre-cut/exit-codes` | `git revert <sha of the cut(exit-codes) commit>`, or `git checkout pre-cut/exit-codes -- crates raki.reqspec raki-proposals.reqspec .hueraki docs plugin tools`. Claims to put back (3): `one_exit_code_table_for_every_command` (with `source adr0011_l192_204`, REQ-INV-308), `other_exit_codes_are_unchanged` (with `source adr0011_l206_210`, REQ-INV-309) and `closure_error_is_outside_result_band` (with `source adr0004_l148_148`, REQ-INV-102); remove the two added claims `exit_codes_are_ok_findings_error` and `error_detail_is_in_diagnostics` (REQ-INV-590, 591, with `source adr0031_exit_codes` and `adr0031_error_detail`) and put the old codes and statuses back in the reworded claim bodies (the ten claim ids with a code in their name were not renamed; #322 renames them). Ratchet baseline 492 -> 491 (493 -> 492 implemented invariants). Then `make verify`. Other repositories: corvin-sh/fleet#415 and corvin-sh/fleet#416 track the callers that read the old codes. |
| `--expect-version V` (flag of every store write, `apply` and `supersede`), the MCP argument `expect_version` of `apply`, and the JSON keys `summary.spec_version`, `summary.store_version`, `summary.previous_spec_version`, `old_spec_version` and `new_spec_version`. Renamed with no alias: `--expect-hash V`, MCP `expect_hash`, `summary.spec_hash`, `summary.store_hash`, `summary.previous_spec_hash`, `old_spec_hash` and `new_spec_hash`, with the same values; the refusal status stays `hash_mismatch`. ADR-0012 (proposed) is updated in place. | #323 | `pre-cut/expect-version` | `git revert <sha of the cut(expect-version) commit>`, or `git checkout pre-cut/expect-version -- crates raki.reqspec raki-declared.reqspec raki-proposals.reqspec .hueraki docs`. Claims to rename back: `expect_hash_mismatch_refuses_write`, `mcp_store_and_expect_hash_arguments`, `supersede_json_hash_and_expect_hash`, `store_hash_is_fnv1a_64_of_store_txt`, `spec_hash_is_computed_over_spec_file_bytes`, `expect_hash_flag_errors_are_usage_errors`, `write_without_expect_hash_checks_no_hash` and `store_hash_is_computed_not_stored` to their `*_version` names, and the wording of `version_field_per_json_read`, `version_is_last_summary_key` and `locked_and_version_mismatch_statuses`; their invariants REQ-INV-013, 227, 332, 392, 394, 395, 398, 399 and 402 keep their ids (retire plus add through `raki lineage attach --remove`, `invariant remove`, `invariant add`, `lineage attach`). Ratchet baseline unchanged (491, 492 implemented invariants). Then `make verify`. |
| The seven source-state names of ADR-0018 in `raki check` (`verified`, `drift`, `tampered`, `unverifiable`, `intent-lost`, `superseded`, `link-only`), the `verified` count (`verified=N` of the `intent:` line and the JSON summary key `verified`) and the `source` kind of the `private-in-public` JSON diagnostic. Replaced by the four states of section 6 with no alias: `current` (was `verified`), `edited` (was `drift`, `tampered` and `intent-lost (deleted at source)`), `unchecked` (was `intent-lost (purged)`, `link-only` and `unverifiable`) and `replaced` (was `superseded`; the line reads `replaced by ALIAS`); the count is `current=N` and the summary key `current`; the diagnostic of `check --public` has kind `private_in_public`. The reason in parentheses, the JSON `detail`, the rule order, every exit code, the status `drift`, the counts `flagged` and `lost`, the `--require-intent` error code `intent-lost`, the stderr line `error: private-in-public: ALIAS`, the `superseded-only` report and the `superseded_only` key are unchanged. ADR-0018 is not edited. | #325 | `pre-cut/intent-states` | `git revert <sha of the cut(intent-states) commit>`, or `git checkout pre-cut/intent-states -- crates raki.reqspec raki-proposals.reqspec .hueraki docs/reference docs/reqspec.md`. No claim was added or retired and no invariant id changed. Claims to reword back, each with its old source line: `check_prints_one_state_line_per_url_source` (`adr0018_l49_65`), `intent_state_is_first_applicable_rule` (word count 7, `adr0018_l72_85`), `unflagged_intent_states_exit_0` (`adr0018_l105_106`), `malformed_or_unreadable_overlay_never_verifies` (`adr0018_l120_122`), `require_intent_fails_every_lost_source` (`adr0018_l151_152`), `check_intent_json` (`adr0018_l198_205`), `supersession_is_unconditional_without_require_attested` (`adr0023_l38_44`), `supersedes_is_not_matched_against_tombstones` (`adr0023_l106_119`), `superseded_source_is_neither_evidence_nor_lost` (`adr0023_l137_139`), `check_only_verified_is_evidence`, `supersedes_needs_attested_successor`, `superseded_only_claim_reported`, and the line `public_json_diagnostic_kind` of `public_refuses_private_source`. Ratchet baseline unchanged (493). Then refresh the spans with `raki lineage attach` and run `make verify`. |

## Consequences

- One exit-code table of three rows replaces thirteen codes. A gate that
  needs the reason reads JSON; a gate that only needs pass or fail reads
  the exit code. A caller that told the old codes apart (the Fleet solve
  driver and documenter adapter) has to read `status` instead.
- Hard renames break every caller on the day they merge. That is accepted
  because the callers are known and few: this repository, Fleet and
  standingcopy2.
- `diagnostics` becomes an array of objects. Today it is an array of
  strings, so every reader of it changes once.
- Folding statuses into eight error classes loses the fine-grained status
  names of the proposal flow (`already_approved`, `wrong_token`, ...). The
  message keeps the detail; a consumer can no longer match on it.
- Undo: each change of the chain has its own tag and its own row in the
  restore table. This ADR can be withdrawn while it is `proposed`; ADR-0011
  then goes back to `proposed`.
