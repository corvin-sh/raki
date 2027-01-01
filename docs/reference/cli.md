---
id: cli-reference
title: "raki CLI reference"
status: active
created: 2026-06-22
updated: 2026-12-25
owner: "@hueraki-core-team"
tags: [reference, cli, raki]
---

# raki CLI reference

`raki` is the single command-line entry point to the HueRaki requirements
reasoning engine. This page is the authoritative lookup for every subcommand,
its arguments, and its exit-code contract; each claim is anchored to a source
line in `crates/hueraki-cli/src/main.rs`. It is reference material — for a
guided first run, see the [getting-started tutorial](../tutorials/getting-started.md).

## Surface

- Binary name: `raki`
- Entry point: `crates/hueraki-cli/src/main.rs#L557-L561` — `fn main()` calls `fn run()` (L563-L1106), which collects `std::env::args().skip(1)`
  and dispatches on `args.next().as_deref()` via a `match` expression (L565-L1105).
- Source file: `crates/hueraki-cli/src/main.rs` (single-file per [ADR-0002](../adr/0002-single-file-crates.md)).
- All argument parsing is handrolled (no `clap`); see [ADR-0001](../adr/0001-zero-external-dependencies.md).

## Subcommand table

Extracted from the dispatch `match` of `fn run` at `crates/hueraki-cli/src/main.rs#L565-L1105`.

| Subcommand | Purpose |
|---|---|
| `init [PATH]` | Initialise a `.hueraki/` store directory (L575-L594) |
| `check REQSPEC-PATH [--format json\|text] [--strict-sources] [--public] [--require-intent] [--overlay DIR] [--overlay-spec FILE] [--require-approved --trust-rev REV]` | Parse and validate a `.reqspec` file and print the state of every `url(...)` source (`current`, `edited`, `unchecked` or `replaced`), read offline from the overlay; exit 0 on success, 1 on parse error, on an `edited` source and on an error of one of the three flags; with `--require-approved --trust-rev REV` also on a source line or an approval that no allowed signer vouches for (`unattested`, `tampered`) and on a changed signers file (`signers-tampered`); see [Intent states](#intent-states-raki-check) |
| `check --coverage [--verbose] [--store DIR] [--format json\|table] [--strict] [--require-nonempty] [--spec REQSPEC-PATH [--claim ID]... [--all-claims] [--require-test]] [--upstream PATH] [--callers DIR]...` | coverage-check oracle over `.hueraki/store/` (L19-L20); flags in [`check --coverage` flags](#check---coverage-flags) |
| `rank REQSPEC-PATH [--format json\|text]` or `rank --fixture FIXTURE-PATH [--format json\|text]` | Partition claims across the constraint wall; print `constraints:` + `optimized:` sections (L33-L44) |
| `show REQSPEC-PATH [--claim CLAIM-ID] [--subject NAME] [--limit N] [--after N] [--format json\|text]` or `show REQSPEC-PATH --names [--limit N] [--after N] [--format json\|text]` | Print the fields and the source text of every claim, or of the claims with one id or on one subject; with `--names` the names the claims use; exit 0 on success, 1 on parse error, 2 for an unknown `--claim` (`missing_input`); see [Claim fields and text](#claim-fields-and-text-raki-show) |
| `conflicts REQSPEC-PATH [--format json\|text] [--explain] [--overlay-spec FILE]` | Do any claims contradict each other? Report all solver conflicts (L57): exit 0 for none, exit 1 for at least one conflict or when the solver could not decide (status `unknown`; the text is then `solver could not decide: N unsupported rule(s); run 'raki conflicts --explain'`, never `no conflicts`; after it, for each `contains` rule that is undecided against an `==`, `!=` or bound rule on the same attribute, a line `undecided: CLAIM-ID (contains) and CLAIM-ID (OPERATOR) both constrain ATTRIBUTE`, and a `hint:` line that says how to keep the two attributes apart when the two blocks have `forall` lines of different types and the two spellings it gives are kept apart (so not for an attribute that ends in `requires`, and not when one `forall` type is a prefix of the other and both blocks write the full property), see [An undecided `contains` pair](../solver.md#an-undecided-contains-pair)). `--explain`, in any position, adds to the text output the `status=`, `unsat_core=` and `diagnostic=` lines: the solver status (`Sat`, `Unsat` or `Unknown`), the conflicting rules (the unsat core, not guaranteed minimal) and each rule the solver could not model, and keeps the `hint:` line; it changes neither the exit code nor the JSON output, which always has these in `summary`. With an overlay spec (`--overlay-spec FILE`, else `$RAKI_OVERLAY_SPEC`) the claims of both files are solved as one spec; see [Two spec files](#two-spec-files---overlay-spec) |
| `propose REQSPEC-PATH --claims FILE\|- [--max-priority LABEL] [--supersede CLAIM-ID]... [--overlay-spec FILE] [--into public\|overlay] [--strict-names] [--format json\|text]` | Try before write (with an overlay spec, see [`propose` with an overlay spec](#propose-with-an-overlay-spec)): evaluate a candidate candidate (`-` = stdin) against the spec without writing anything; report candidate parse errors, introduced conflicts and their precedence outcome, and every candidate claim whose priority ranks above the cap; exit 0 clean, 1 parse error, introduced conflict or claim above the cap, 1 (`unknown`) when the spec without the candidate has solver status `Unknown` and the candidate could not be judged, 1 (`name_warnings`) with `--strict-names` when a candidate name reaches no claim of the spec (without the flag such a name is a stderr warning, see [Name check](#name-check-of-propose)), 2 (`refused`) when the candidate contains words held in the overlay, see [The quote overlay](#the-quote-overlay); `propose REQSPEC-PATH --cite-successors [--record]` offers the citation edits of `superseded-only` claims instead, see [Supersession](#supersession-supersedes) |
| `propose REQSPEC-PATH --claims FILE\|- --record [--max-priority LABEL] [--supersede CLAIM-ID]... [--overlay-spec FILE] [--into public\|overlay] [--store DIR] [--idempotency-key KEY] [--format json\|text]`, `approve --proposal PROPOSAL-ID --by WHO [--resolve CONFLICT-ID=CLAIM-ID]... [--retire CLAIM-ID]... [--allow-priority LABEL] [--store DIR] [--format json\|text]`, `apply --proposal PROPOSAL-ID (--token TOKEN \| --token-stdin) [--expect-hash V] [--store DIR] [--format json\|text]` | a spec write that goes through raki: store the checked candidate as a pending proposal, record who approved it (refused while an introduced conflict is open or a retired claim is not confirmed) and write the spec, only for an approved proposal with its single-use token and only while the spec has the version that was checked; `--token-stdin` reads the token from stdin so it is not in the process arguments; every JSON response names the allowed next commands in `next`; see [Proposals](#proposals) |
| `mcp` | MCP server over stdio: JSON-RPC 2.0, one message per line; twelve stateless tools over the spec commands and the proposal flow, write tools with an `idempotency_key`; see [MCP server](#mcp-server) |
| `lineage REQSPEC-PATH NODE-ID [--format json\|text]` | Graph-lineage query for the claim graph (L714-L754) |
| `lineage REQSPEC-PATH claim:CLAIM-ID [--store DIR] [--format json\|text]` | Same query for a claim node, plus the invariants and code spans linked to that claim with `--claim`, read from the spec store at `--store DIR` (default `./.hueraki/store`); see [Claim link](#claim-link) |
| `lineage --invariant STORE-ID` | Forward query: invariant id → enforcing code spans (L714-L754) |
| `lineage --file FILE-PATH` | Reverse query: file path → invariants depending on it (L714-L754) |
| `lineage attach --invariant STORE-ID --file FILE-PATH (--lines A-B [--symbol SYM] [--replace] \| --symbol SYM) --by EMAIL [--evidence TEXT] [--span-kind test\|impl] [--date YYYY-MM-DD] [--store DIR] [--claim CLAIM-ID [--spec REQSPEC-PATH]] [--title TEXT] [--expect-hash V] [--idempotency-key KEY]` | attach a code span to a tracked invariant (L714-L754) and move a `proposed` or `deferred` invariant to `implemented` (a `deferred` one loses its `defer-trigger` and `defer-by` lines, [ADR-0007](../adr/0007-invariant-defer-and-attach-from-deferred.md)); an `invalid` invariant or an unknown id exits 1 (for an unknown id, add the invariant with `invariant add` first, or with `invariant promote` when it comes from a port candidate); with `--idempotency-key` a retry of the same call writes nothing, see [Keys of `invariant add` and `lineage attach`](#keys-of-invariant-add-and-lineage-attach); without `--lines` the span is anchored on the definition of `SYM` and stays fresh when lines above it change, see [Symbol-anchored spans](#symbol-anchored-spans); `--replace` (with `--lines`) stores the span in place of the one line-range span the invariant has in the file, appends when it has none and exits 1 when it has two or more, see [Moving a span](#moving-a-span-attach---replace); an attach with a new range without `--replace` appends, see [Multi-span invariants](#multi-span-invariants); `--title` replaces the title of a `deferred` invariant as it becomes `implemented` and exits 1 on any other status, see [Planned work](#planned-work-invariant-defer); `--title` is at most 120 characters, see [Title limit](#title-limit); `--claim` records the claim the span implements, see [Claim link](#claim-link); `--date` defaults to the current UTC calendar date, see [Dates are UTC](#dates-are-utc) |
| `lineage attach --remove --invariant STORE-ID --file FILE-PATH (--lines A-B [--symbol SYM] \| --symbol SYM) [--store DIR] [--expect-hash V]` | remove a lineage span (L714-L754); removing the last span of an `implemented` invariant demotes it to `proposed`; `--symbol` is optional when file and lines pick one span of the invariant; without `--lines`, `--symbol` removes the symbol-anchored span; `--symbol` with no value exits 2; see [`raki lineage attach --remove`](#raki-lineage-attach---remove) |
| `drift --upstream UPSTREAM-PATH --target TARGET-PATH [--store DIR] [--format json\|table]` | drift report; exit 0 = no drift, 1 = drift present (L755-L761); exit 2 when `--upstream` is not the directory the last `raki port` recorded for the target ([ADR-0006](../adr/0006-invariants-for-new-code.md), see `docs/drift-format.md`) |
| `drift --from PREVIOUS-PATH --to CURRENT-PATH [--source-root DIR] [--require-pinned] [--format json\|text]` | Two spec files: the baseline-comparison drift detector (L762-L775); also reads the cited lines of every pinned markdown source of `CURRENT-PATH`, see [Pinned sources](#pinned-sources). The kind of the two files is read from their content, see [The four forms of `raki drift`](#the-four-forms-of-raki-drift) |
| `source hash FILE --lines A..B`, `source repin REQSPEC-PATH [--source-root DIR] [--write [--store DIR]]`, `source repin ALIAS --spec REQSPEC-PATH [--source-root DIR] [--store DIR]` | `source hash`: print the digest of lines `A..B` of `FILE`: the value of the `hash` clause that pins a markdown source, see [Pinned sources](#pinned-sources). `source repin` (bulk, without `--spec`, or one `ALIAS` with `--spec`): repair a pinned markdown source whose file moved or whose cited lines were edited, through a stored proposal; see [Source repair](#source-repair-raki-source-repin) |
| `extract-version CODE-ROOT [OUT-PATH]` | Scan a code tree for requirement IDs and emit a ReqSpec slice (L805) |
| `inbox REQSPEC-PATH OWNER-EMAIL [--format json\|text]` | Spec form of `inbox`: filter the ReqSpec document to claims owned by a given email and the conflicts that involve them (L89-L91); text mode escapes control characters of spec-controlled ids and titles. The two forms of `inbox` are chosen by flags: `--root`/`--to` selects the dump form below, mixing the forms or giving a subcommand word is a usage error (exit 2); see `raki help inbox` |
| `port --upstream UPSTREAM-PATH --target TARGET-PATH [--expect-hash V]` | Level 1 candidate ingestion; writes `.hueraki/port/` (L92-L95) |
| `invariant promote --candidate CAND-ID [--from DIR] [--store DIR] [--id REQ-INV-NNN] [--claim CLAIM-ID [--spec REQSPEC-PATH]] [--expect-hash V]` | promote a port candidate into the living spec store (L96-L102); `--claim` records the claim the invariant implements, see [Claim link](#claim-link) |
| `invariant list --candidates [--from DIR]` | list `INV-CAND-*` port candidates (L103-L121) |
| `invariant list [--store DIR] [--status STATUS]` | list tracked store invariants (read-only) (L123-L150) |
| `invariant add --id INV-ID --claim CLAIM-ID --title TEXT [--spec REQSPEC-PATH] [--store DIR] [--seam SEAM] [--kind KIND] [--expect-hash V]` | declare an invariant for new code without a port candidate: `status: proposed`, `detection: manual`, the claim link, no promotion provenance. Create-only (an existing id is refused, exit 2); `--claim` is required and validated like `invariant promote --claim`, see [Claim link](#claim-link); `--title` is at most 120 characters, see [Title limit](#title-limit); usage errors exit 2 |
| `invariant defer --id INV-ID --trigger TEXT [--claim CLAIM-ID [--spec REQSPEC-PATH]] [--title TEXT] --by EMAIL [--store DIR] [--expect-hash V]` | mark an invariant's work as planned: `status: deferred` with `defer-trigger: TEXT` (for example `issue #14`) and `defer-by: EMAIL`, which `check --coverage` counts as covered. Moves a `proposed` invariant, replaces the trigger of a `deferred` one, or creates the invariant when the id is new and `--claim` is given; see [Planned work](#planned-work-invariant-defer). Exit 0 = deferred; 1 = unknown claim, spec does not parse; 2 = refused (`implemented` or `invalid` invariant, new id without `--claim`, `--claim` other than the stored claim link), usage error (missing, empty or value-less `--id`, `--trigger`, `--by`; control character; unknown flag; `--spec` without `--claim`; no spec for `--claim`; a `--title` longer than 120 characters, see [Title limit](#title-limit)), the spec for `--claim` cannot be read, store IO error |
| `invariant remove --id INV-ID [--store DIR] [--expect-hash V]` | remove a tracked invariant (L152-L187) |
| `invariant rename --from OLD-ID --to NEW-ID [--store DIR] [--expect-hash V]` | rename a tracked invariant (L160) |
| `ingest --root ROOT-PATH [--format json\|table] [...]` | walk a requirements repo; discover, resolve owners, emit diagnostics (L189-L200) |
| `drift --from LEFT-JSON --to RIGHT-JSON [--format json\|table]` | Two outputs of `raki ingest --format json`: the delta between the two (L201-L219); see [The four forms of `raki drift`](#the-four-forms-of-raki-drift) |
| `drift --from LEFT-JSON --to RIGHT-JSON --gate [--threshold strict\|relaxed] [--format json\|table]` | The same comparison of two `raki ingest --format json` outputs as a gate: exits 1 only on a regression (L220-L253); see [The four forms of `raki drift`](#the-four-forms-of-raki-drift) |
| `backlog [--root ROOT-PATH] [--stale-days N] [--severity error\|warning\|info\|all] [--format json\|table]` | Wave 30 — alignment-check + backlog-hygiene surface; runs eight checks (L973-L993) |
| `supersede OLD-ID NEW-ID [--root ROOT-PATH] [--dry-run] [--format json\|table] [--expect-hash V]` | Wave 29 — mechanical doc-supersession refactor (L275-L299); all-or-nothing under a lock, see [Store lock and versions](#store-lock-and-versions) |
| `inbox --root ROOT-PATH --to OUT-DIR [--format md\|json]` | Dump form of `inbox`, write one file per resolved owner to a directory (L326-L351); exit 2 usage error or fatal root or write failure, 1 with diagnostics, 0 otherwise |
| `help [TOPIC]` | Print top-level help or a topic-specific page (e.g. `raki help inbox`) (L1073-L1090) |

## Spec-report JSON envelope (`raki.spec-report.v1`)

The eight ReqSpec commands — `check`, `conflicts`,
`propose`, `inbox`, `lineage REQSPEC-PATH NODE-ID`, `drift --from A --to B`
(two spec files), `rank` and `show` — accept `--format json|text`. Text is the default.
With `--format json` the command prints **exactly one JSON object on one
line** to stdout (newline-terminated) and nothing else. Everything text mode
writes to stderr (parse advisories, error messages)
is still written to stderr, unchanged. The exit code is the same as in text
mode for the same input.

Implementation: `render_spec_envelope`, `SpecStatus`, `SpecFormat`,
`split_spec_format` and `spec_fail` in `crates/hueraki-cli/src/main.rs`;
strings are escaped with the existing `json_escape_into`. Process tests:
`crates/hueraki-cli/tests/format_json.rs`,
`crates/hueraki-cli/tests/propose.rs` for `propose` and `crates/hueraki-cli/tests/show.rs` for `show`.

The eight store commands print the same envelope; see
[Store commands with `--format json`](#store-commands-with---format-json).
It is separate from the older JSON shapes of the other commands that accept
`--format`, listed under
[Other commands with `--format json`](#other-commands-with---format-json).

### Schema ids and what is frozen (contract v1)

Every schema id raki writes has the form `raki.<name>.v1`:
`raki.spec-report.v1`, `raki.proposal.v1`, `raki.idempotency.v1`,
`raki.mcp-result.v1`, `raki.snap.v1` and `raki.snap-refetch.v1`. No
`hueraki.*` id is written or accepted.

- Adding a key to a JSON object never changes the schema id. A reader
  ignores keys it does not know.
- The six top-level keys of the envelope (`schema`, `command`, `status`,
  `summary`, `items`, `diagnostics`, in this order) are frozen.
- Closed enums are frozen: the `status` set of the envelope and of the store
  reports. Removing, renaming or reordering a top-level key, or changing a
  closed enum, is a new schema version.

### Other commands with `--format json`

These commands also accept `--format json`, but they do **not** print the
`raki.spec-report.v1` envelope. Each keeps its own shape and its own
accepted values; a bad `--format` value is a usage error (exit 2) as
everywhere else. The default is `table` for all of them except `inbox --root` (`md`).

| Command | `--format` values | JSON printed with `--format json` |
|---|---|---|
| `check --coverage` | `json\|table` | One object: `total`, `failures` (numbers), `entries` (array of `{"id", "status", "reason", "spans"}`; `status` is `ok` (with `reason` `covered`) or a kebab-case failure token such as `missing-lineage`, or `stale-lineage` under `--strict`, or `unreferenced-symbol` under `--strict --callers`; `spans` is an array of `{"file", "line_start", "line_end", "state"}`), `span_states` (count per span state), `strict` (boolean), and with `--spec` also `claims` and `claim_failures`. With `--callers` also a string key `callers` (`referenced`, `unreferenced` or `not-checked`) after `state` in every element of `spans`, and a numeric key `unreferenced_symbols` at the end of the object; without `--callers` neither key is present. See `docs/drift-format.md`. |
| `drift --upstream ... --target ...` | `json\|table` | One array of drift-delta objects (`[]` when there is no drift); see `docs/drift-format.md`. |
| `ingest --root ...` | `json\|table` | One object: `fatal`, `discovery`, `owners`, `priorities`, `diagnostics`; then, only when set, `cache` (absent with `--no-cache`), `solver` (`--solve`), `inbox` (`--inbox`), `owner_aggregates` (`--per-owner-aggregate`) and `readme_seeds` (`--include-readmes`). |
| `backlog` | `json\|table` | The `ingest` object without `cache`, plus a `backlog` key: `{"stale_cutoff_days", "checks", "summary"}`; `checks` maps each of the eight check names to an array of the ids of the docs that check flagged, `summary` holds `total`, `error`, `warning`, `info`. |
| `drift --from LEFT-JSON --to RIGHT-JSON` | `json\|table` | One object: `left`, `right` (the two paths), `discovery` (`added`, `removed`, `changed`, `unchanged`), `diagnostics` (`added`, `removed`, `summary`). |
| `drift --from LEFT-JSON --to RIGHT-JSON --gate` | `table\|json` | One object: `left`, `right`, `threshold` (`strict` or `relaxed`), `regression` (boolean), `new_error_findings`, `removed_locked_docs` (arrays). |
| `supersede OLD-ID NEW-ID` | `json\|table` | One object: `old`, `new` (ids), `dry_run` (boolean), `edits` (array of `{"file", "line_edits": [{"line", "key", "summary"}]}`), `body_refs` (array of `{"file", "line"}`), `version` (string: the version of the plan, see [Store lock and versions](#store-lock-and-versions)). |
| `inbox --root ... --to DIR` | `md\|json` | Nothing on stdout but a status line. `json` selects the format of the files written to `DIR`: one `<owner>.json` per owner and an `index.json` (`generated`, `root`, `skipped_empty`, `files`) instead of the Markdown files. |

`docs/reqspec-projection.md` holds the field-by-field description of the
`ingest`, `backlog`, `drift --from A --to B [--gate]` and `inbox --root` shapes.

### The `--format` option

This section is about the eight spec-report commands.


- `--format json` selects the envelope; `--format text` is the same as giving
  no `--format`.
- The option may stand before, between or after the positional arguments
  (`raki conflicts spec.reqspec --format json`). Given more than once it is a
  usage error (exit **2**).
- Any other value (`--format yaml`, `--format table`) or a missing value exits
  **2** with a message on stderr and an empty stdout. There is no fall back to
  text.
- The value is a separate argument: `--format=json` exits **2**, with an empty stdout.
- A `raki check` or `raki lineage` invocation that starts with a flag is a
  spec command only when `--format` is its sole flag
  (`raki check --format json spec.reqspec`). With any other flag it is not:
  `raki check` with `--coverage`, `--store`, ... is the coverage oracle and keeps
  its own `--format json|table`, and `raki lineage` starting with `attach`
  (also `attach --remove`), or carrying `--invariant` or `--file`, is a store command with
  its own `command` value
  ([Store commands with `--format json`](#store-commands-with---format-json)).

### Top-level fields

Key order is fixed as listed. All six fields are always present. The process
exit code is not a field: read the exit code of the process.

| Field | JSON type | Meaning |
|---|---|---|
| `schema` | string | Always `"raki.spec-report.v1"`. |
| `command` | string | The subcommand name: `check`, `conflicts`, `propose`, `inbox`, `lineage`, `drift`, `rank` or `show`. |
| `status` | string | One value of the closed set below. |
| `summary` | object | Command-level scalars and lists; shape per command below, and as its last field the version of what the command read: `spec_hash` (see [Store lock and versions](#store-lock-and-versions)). `{}` for every error status. |
| `items` | array of objects | The command's rows; shape per command below. `[]` for every error status. |
| `diagnostics` | array of objects | Each entry has the five keys `kind`, `file`, `line`, `severity`, `message`; see [Diagnostics](#diagnostics). For `ok`/`unknown`/`conflicts`/`drift`: the non-fatal parse advisories of the ReqSpec (usually empty). For an error status: at least one entry whose `kind` is the kind of the status. For `parse_error`: one entry per parse diagnostic (`kind` `parse`, `line` N, `message` `line N: message`). For `propose` see its section below: advisories and candidate parse diagnostics carry lines of the candidate. |

Numbers are plain JSON numbers. A score or weight that is not finite would be
emitted as `null`, never as `NaN` or `inf`. Fields documented as
"string or null" are `null` when they do not apply. Multi-valued fields are
JSON arrays, never comma-joined strings.

### `status` values and exit codes

| `status` | Exit code | Commands | Meaning |
|---|---|---|---|
| `ok` | 0 | all | The command ran and found nothing that fails it. `rank`, `show` and `inbox` always report `ok` on a successful computation; `check` does unless a source is flagged or a source flag reports an error. For `propose`: the candidate parses and introduces no conflict, and the solver status of the base is not `Unknown`. |
| `unknown` | 1 | `propose`, `conflicts` | Solver status `Unknown`: the solver could not decide. For `conflicts`: no conflict is listed. For `propose` (read-only form): the base, the spec without the candidate, has solver status `Unknown`, and the candidate introduces no conflict and no claim above the cap; see `propose` below. |
| `conflicts` | 1 | `conflicts`, `propose` | At least one conflict. For `propose`: at least one conflict introduced by the candidate. |
| `drift` | 1 | `drift --from A --to B`, `check` | At least one drift event. For `check`: a `url(...)` source is `edited` (its words changed or are gone at their origin). |
| `not_found` | 1 | `lineage` | The node id is not in the lineage graph. |
| `parse_error` | 1 | all | The ReqSpec has fatal parse diagnostics. For `propose`: the spec or the candidate has. |
| `missing_input` | 2 | all | A file, directory, store, proposal or claim id that the call names is not there or cannot be opened: the ReqSpec, `--fixture` or `--claims` file, or for `show` the `--claim` id. For `propose`, `approve` and `apply` also: a spec or claims file is not a regular file, or the claims text is over its cap (see [Input files](#input-files-of-propose-approve-and-apply)). For `drift --from A --to B` also: a pinned source could not be verified, or `--source-root` is not a directory. |
| `malformed_input` | 2 | all | An input that raki must read to do the work does not parse: the `--fixture` file, the store, a proposal file, a drift input. For `check`: a record of the overlay does not parse. |
| `usage_error` | 2 | all | The arguments are wrong: a required argument is missing, an argument is unknown, a flag has no value or is given twice. Printed only when `--format json` itself was valid. |
| `io_error` | 2 | all | A read or a write failed for another reason. |
| `busy` | 2 | all | The store is locked by a running command. Nothing was written; try again. |
| `hash_mismatch` | 2 | all | `--expect-hash` named another version than the current one, or the spec changed since the proposal was checked. Nothing was written; read again. |
| `not_permitted` | 2 | `approve`, `apply` | The call was understood and the state of the proposal does not permit it. |
| `refused` | 2 | all | The arguments parsed and the command declined. For `drift --from A --to B`: `--require-pinned` and the current spec has a markdown source without a `hash` clause. |
| `priority_above_cap` | 1 | `propose` | The candidate introduces no conflict and at least one of its claims, or a claim that `--supersede` retires, has a priority above the cap; see `propose` below. |
| `source_error` | 1 | `check` | No source is flagged and `--strict-sources`, `--public`, `--require-intent` or `--require-approved` reports an error, or a `supersedes` attribute is `supersedes-unknown` or `supersedes-cycle` ([Supersession](#supersession-supersedes)); `summary` and `items` are filled; see [Intent states](#intent-states-raki-check). |
| `name_warnings` | 1 | `propose` | Read-only form with `--strict-names`: the candidate introduces no conflict and no claim above the cap, and at least one name of a candidate claim reaches no claim of the spec; `summary` and `items` are filled; see [Name check](#name-check-of-propose). |

The eight rows from `missing_input` to `refused` are the error statuses. A
run that exits 2 has one of them, and a run with one of them exits 2:
`summary` is `{}`, `items` is `[]` and `diagnostics` holds at least one
entry of the kind of the status, with the message that text mode prints on
stderr. `parse_error` is a finding (exit 1) with the same empty `summary`
and `items`: its `diagnostics` hold one entry per parse diagnostic.

### Diagnostics

Every entry of `diagnostics`, in every status and every command that prints
the envelope, is an object with five keys in this order:

| Key | JSON type | Meaning |
|---|---|---|
| `kind` | string | The class of this diagnostic. For an error status it is the kind paired with the status (below). Others: `parse` (a parse diagnostic or advisory of a spec or candidate), `source` (a source that `check` flags), `name` (a name warning of `propose`), `not_found` and `invalid_input` (the finding of a store command), `note` (any other line). |
| `file` | string or null | The file the diagnostic is about, when it is known. |
| `line` | number or null | The line in that file, when it is known. |
| `severity` | string | `error`, `warning` or `info`. |
| `message` | string | Text for people. It is not frozen. |

| Error `status` | `diagnostics[].kind` |
|---|---|
| `usage_error` | `usage` |
| `malformed_input` | `parse` |
| `missing_input` | `not_found` |
| `io_error` | `io` |
| `busy` | `busy` |
| `hash_mismatch` | `hash_mismatch` |
| `not_permitted` | `not_permitted` |
| `refused` | `refused` |

On exit 2 the error envelope is printed by every command that accepts
`--format json`, also by the commands whose successful output is another
shape (`check --coverage`, `drift --upstream`, `ingest`, `backlog`,
`supersede`, `drift --from LEFT-JSON --to RIGHT-JSON`). In text mode an
error prints nothing on stdout and a `raki <command>: <message>` line on
stderr; the same line is written to stderr in JSON mode. When `--format`
itself is missing its value, is repeated or has an unknown value, the text
rule applies.

### `summary` and `items` per command

**`check`** — `summary`: `module` (string), `people`, `sources`, `segments`, `claims` (numbers; the counts of the text `ok:` line), `terms`, `enums` (numbers) with `term_declarations` and `enum_declarations` (arrays) only when the spec declares a `term` or an `enum` (see [Terms and enums](#terms-and-enums-in-raki-check)), `subjects_unbound` (number; the claims whose `subject` line names no term, see [reqspec.md](../reqspec.md#a-subject-bound-to-a-term-subject-name--term)) only when there is such a claim, and `url_sources`, `current`, `flagged`, `lost` (numbers; the counts of the text `intent:` line) when the spec has a `url(...)` source or a source flag is given. `superseded_only` (array of `{"claim", "sources", "evidence"}` objects, the claims whose every cited source is replaced) when at least one source is in state `replaced`; see [Supersession](#supersession-supersedes).
`items`: one object per `url(...)` source, `[]` when the spec has none; see [Intent states](#intent-states-raki-check).

**`conflicts`** — `summary`, always and in this order: `solver_status` (string: `sat`, `unsat` or `unknown`), `constraints` (number), `conflicts` (number), `unsat_core` (array of strings; the conflicting rules, not guaranteed minimal), `solver_diagnostics` (array of strings; the rules the solver could not model, the `diagnostic=` lines of `conflicts --explain`),
and `inactive_claims` (array of strings) **only when at least one claim is inactive** — see [Inactive claims and soft conflicts](#inactive-claims-and-soft-conflicts). Status: `conflicts` (exit 1) when `items` is not empty, whatever the solver status is;
else `unknown` (exit 1) when `solver_status` is `unknown`, the solver could not decide; else `ok` (exit 0). `--explain` changes neither the JSON output nor the exit code.
`items`: one conflict object per conflict:

| Field | Type | Meaning |
|---|---|---|
| `id` | string | Conflict id. |
| `kind` | string | Stable snake_case conflict kind: `hard_contradiction`, `divergent_requirement`, or `soft_policy_conflict` when one side is a `should` assertion. |
| `sides` | array of objects | One `{"claim", "owner"}` pair per claim in conflict; see [Claim and owner pairs](#claim-and-owner-pairs-sides). |
| `assertions` | array of strings | Assertion labels. |
| `explanation` | string | Human-readable explanation. |

#### Inactive claims and soft conflicts

A claim with status `rejected`, `superseded` or `waived` is inactive:
`conflicts`, `propose`, `inbox` and `lineage` do not solve
it (`proposed` and `accepted` claims are solved), so it cannot be in a
conflict. `check` and the lineage graph still see every claim. See `docs/solver.md` and [ADR-0005](../adr/0005-claim-status-and-modality-in-the-solver.md).

- `summary.inactive_claims` of `conflicts`, `inbox`,
  `lineage` and `propose` lists the ids of the claims left out, in document
  order (for `inbox`: every inactive claim of the spec, whoever owns it); for `propose`, those of the spec and of the candidate. The key is
  **absent** when no claim is inactive, so read a missing key as an empty list.
- `summary.constraints` of `conflicts` counts the assertions of the active claims.
- In text mode the ids are named in one stderr line,
  `raki <command>: <n> inactive claim(s) not solved (status rejected, superseded or waived): <id>,...`;
  stdout is unchanged.

A conflict in which one side is a `should` assertion has the kind
`soft_policy_conflict`. It is counted and reported like any other conflict:
a result with only soft conflicts is still `conflicts` / exit 1 for
`conflicts` and `propose`. A `may` assertion conflicts with `must` and
`must_not` only, as a `hard_contradiction`; `must_not` is compared
with the negated operator. `conflicts` and `propose` have no `--strict` flag.

**`propose`** — `raki propose REQSPEC-PATH --claims FILE|-` is the agent
"try before write": it evaluates a candidate candidate in the context of the
spec and reports what writing it would do. `propose` uses the statuses `ok`,
`conflicts`, `priority_above_cap`, `name_warnings`, `unknown`,
`parse_error`, `missing_input` and `usage_error`.

- `--claims FILE` reads the candidate from a file, `--claims -` from
  standard input; both give the same stdout and exit code for the same text.
  The option may stand before or after the spec path. `--claims` given
  twice is a usage error (exit 2, `--claims given more than once`): the
  second one does not replace the first, and no candidate is read. The same
  holds with `--record`.
- The command writes nothing. The spec is only read, the candidate document
  (the spec text followed by the candidate text) exists only in memory, and no
  `.hueraki/` store or temporary file is created.
- **Priority cap.** The precedence rules
  are priority-first, so a candidate claim at the highest priority would win
  every conflict it introduces. `propose` therefore lists every candidate
  claim whose priority ranks above the cap, and every such claim that
  `--supersede` retires. The cap is the second-highest
  priority the spec declares (`P1` for a spec that declares `P0`..`P3`), and
  the highest one when the spec declares only one. `--max-priority LABEL`
  names another cap for the call; a label the spec does not declare is a
  usage error (exit 2). No line of the spec or of the candidate changes the
  cap. In text each listed claim is one stdout line,
  `priority_above_cap: claim=ID priority=LABEL cap=LABEL`. In JSON `summary`
  gains `priority_cap` (the label) and `priority_above_cap`, an array of
  `{"claim":ID,"priority":LABEL}` objects: the candidate claims in document order,
  then the retired claims in the order of the spec; both keys are
  **absent** when no claim is above the cap. A listed claim makes the exit
  code 1: the status is `conflicts` when the candidate also introduces a
  conflict, else `priority_above_cap`.
- The candidate is ReqSpec text without a `module` line. It may use every
  person, priority and source alias the spec declares, and may declare more
  of its own. A `module` line in the candidate is a parse error
  (`duplicate module declaration`).
- A candidate that declares a person, priority or source id the spec already
  declares is a parse error (exit 1, status `parse_error`): the diagnostic
  is `line N: duplicate <kind> "<id>" (first at line M)`, with `N` a line of
  the candidate and `M` the line of the spec that declares the id first. So a
  candidate never shadows an alias of the spec. The rule also holds with
  `--record`: nothing is stored.
- A candidate claim whose id is already declared — by a claim of the spec or
  by an earlier claim of the candidate — is a parse error
  (``claim id `claim_x` is already declared in the spec``), so a proposal
  never silently shadows an existing claim.
- A spec that ends inside a block with no closing `}` is rejected as a
  `parse_error` of the spec (exit 1, one diagnostic carrying the spec's last
  non-blank line), even though `check` and `conflicts` accept it: appended
  text would continue that block, so the candidate would be absorbed into a
  declaration of the spec instead of being evaluated on its own.
- An introduced conflict is a solver conflict of the candidate document that
  the spec does not have without the candidate, also one between two claims of
  the spec that a declaration of the candidate makes. A conflict the spec has
  on its own does not change the exit code: see `existing_conflicts`.
- Each introduced conflict carries its precedence outcome, computed by
  `hueraki_core::resolve_conflict_weighted` over the candidate document.
- Conflict ids and assertion labels are those the spec would have with the
  candidate appended at its end (assertion labels embed the line number in
  that appended document).
- **Unknown base.** `propose` also solves the base on its own,
  without the candidate: the spec, or with an overlay spec the spec joined
  with the overlay spec. A base whose solver status is `Unknown` was not
  fully judged, so "no conflict" says nothing about the candidate.
  A read-only `propose` run whose base solver status is `Unknown` never has
  the status `ok`. When the candidate introduces no conflict and no claim
  above the cap, the status is `unknown` and the exit code is 1, the same
  in text and with `--format json`.
  A conflict the solver can see is still reported: the status is then
  `conflicts` (or `priority_above_cap` for a claim above the cap) and the
  exit code is 1, as for any other base. In all three cases the report names
  the base status. In text, stdout gains one line before the closing line,
  `base: status=Unknown diagnostic=<text>`, where `<text>` is the first
  solver diagnostic of the base, verbatim (for example
  `unsupported operator DerivesFrom for claim_a::assertion_line_12`; `-`
  when the solver gave none). In JSON `summary` gains `base_status` (the
  string `"unknown"`) and `base_solver_diagnostics` (array of strings: every
  solver diagnostic of the base, as `solver_diagnostics` of `conflicts`). Both
  keys and the text line are **absent** when the base is `Sat` or `Unsat`:
  the output and the exit code are then what they were before. The envelope
  has no `exit_code` key. `propose --record` (and so the MCP `propose` tool)
  is not changed by this rule: it stores the proposal with the verdict `ok`
  or `conflicts` and has no `base_status` key.
- **Undecided closed domain.** When the domain search of the candidate (the
  base with the fragment) stopped at its step limit
  ([Closed domains](../solver.md#closed-domains)), "no conflict" says
  nothing about the fragment either. A read-only `propose` is then never
  `ok`, whether the base is `Sat`, `Unsat` or `Unknown`: with no introduced
  conflict and no claim above the cap the status is `unknown` and the exit
  code is 1. In text, stdout gains one line before the closing line for each
  such diagnostic, `candidate: diagnostic=undecided closed domain of
  <attribute>: ...`, after the `base:` line when there is one. In JSON
  `summary` gains `candidate_solver_diagnostics` (array of strings). The
  line and the key are absent when the search of the candidate was not
  stopped. `propose --record` is not changed by this rule.
- **Name check.** A candidate name that reaches no
  claim of the spec is reported as a name warning, on stderr and in
  `diagnostics`; `summary` gains `name_warnings`. The status and the exit
  code change only with `--strict-names`. See
  [Name check](#name-check-of-propose).

`summary`: `module` (string; the spec's module), `proposed_claims` (array of
strings: ids of the claims the candidate declares), `conflicts` (number of
introduced conflicts; equals the length of `items`), `resolved`, `escalated`
(numbers; the precedence outcomes of the introduced conflicts),
`existing_conflicts` (number of conflicts the spec has without the candidate),
and `inactive_claims` (array of strings) only when at least one claim of the
spec or of the candidate is inactive (see
[Inactive claims and soft conflicts](#inactive-claims-and-soft-conflicts)).
`superseded_claims` (array of `{"claim","owner"}`) is present only with
`--supersede`, and `changed_outcomes` (array of
`{"conflict","claims","winner_before","winner_after"}`) only when such a
proposal changes the winner between two claims that stay; see
[Retiring a claim](#retiring-a-claim-propose---supersede).
`base_status` and `base_solver_diagnostics` are present only when the base
has solver status `Unknown` (see "Unknown base" above).
`candidate_solver_diagnostics` is present only when the domain search of the
candidate stopped (see "Undecided closed domain" above).
`name_warnings` (array of objects) is present only when the candidate has a
name warning; see [Name check](#name-check-of-propose).
`items`: one object per introduced conflict, in solver order:

| Field | Type | Meaning |
|---|---|---|
| `id` | string | Conflict id. |
| `kind` | string | Stable snake_case conflict kind, e.g. `hard_contradiction`; `soft_policy_conflict` when one side is a `should` assertion. |
| `proposed_claims` | array of strings | Ids of the candidate claim(s) in the conflict. |
| `other_claims` | array of objects | Every other claim in the conflict: `{"id": string, "owner": string}`; `owner` is the email of that claim's owner. `[]` when the candidate contradicts itself. |
| `assertions` | array of strings | Assertion labels. |
| `explanation` | string | Human-readable explanation. |
| `outcome` | string | `resolved` or `escalate`. |
| `winner` | string or null | Winning claim id; `null` for `escalate`. |
| `losers` | array of strings | Every claim the winner defeated, in the order of the conflict's claims; `[]` for `escalate`. There is no `loser` key. |
| `basis` | string or null | Stable basis name (`regulatory`, `harder_claim`, `higher_priority`, `greater_contribution`, `explicit_override`); `null` for `escalate`. |
| `sides` | array of objects | One `{"claim", "owner"}` pair per claim of the conflict, for both outcomes; for `escalate` the owners of the sides are the owners the tie is escalated to. |

`diagnostics`: for `ok`, `unknown` and `conflicts`, the non-fatal parse advisories of the
candidate (the spec's own advisories go to stderr only), the
[rule warnings](../reqspec.md#rule-warnings-a-line-that-does-not-say-what-it-seems-to-say)
of the candidate among them. For a candidate
`parse_error`, one `line N: message` string per diagnostic, where `N` is the
1-based line of the **candidate text** — never a line of the spec or of the
spec-plus-candidate concatenation. A document-level check that has no line of
its own is reported on line 1. When the spec itself fails to parse, the
diagnostics are the spec's, with spec lines, as for `check`.

Text mode (the default) prints the same facts on stdout: a
`proposed: module=<module> claims=<id>,...` line (`claims=-` when the
candidate declares no claim), one line per introduced conflict —
`conflict <id> [<kind>] proposed=<id>,... others=<id>(owner=<email>),... `
followed by `RESOLVED winner=<id> losers=<id> basis=<basis>` or
`ESCALATE owners=<email>,...` — and a closing
`<status>: introduced=<n> resolved=<n> escalated=<n> existing=<n>` line with
`<status>` `ok`, `conflicts`, `priority_above_cap` or `unknown`; for a base
with solver status `Unknown` the `base: status=Unknown diagnostic=<text>`
line stands before it. Candidate parse errors go to stderr as
`invalid ReqSpec claims file: <file or <stdin>>` followed by the
`line N: message` lines; stdout stays empty.

**`inbox`** — `summary`: `owner` (string; the email), `claims`,
`conflicts` (numbers), and `inactive_claims` (array of strings) only when at least one claim of the spec is inactive (whoever owns it); an inactive claim stays listed in `items`. `items`: claim objects first, then conflict objects,
told apart by `type`:

| `type` | Other fields |
|---|---|
| `claim` | `id` (string), `priority` (string, e.g. `P0`), `title` (string) |
| `conflict` | `id` (string), `kind` (string, stable snake_case), `assertions` (array of strings) |

**`lineage`** — `summary`: `node` (object: `id`, `kind`, `label`, all
strings; `kind` is the snake_case node kind, e.g. `claim`,
`source_artifact`, `owner`; see [Enum names](#enum-names)), `upstream` (array of node-id strings),
`downstream` (array of node-id strings), and `inactive_claims` (array of strings) only when at least one claim of the spec is inactive (see [Inactive claims and soft conflicts](#inactive-claims-and-soft-conflicts)): last key, after `spans` for a claim node. `items`: one object per edge touching
the node: `from` (string), `to` (string), `relation` (string, e.g. `Owns`,
`Provenance`, `ConflictsWith`).

When the node is a claim (`claim:<id>`), `summary` has two more keys, read
from the spec store (see [Claim link](#claim-link)); `items` still holds only
the edges. Both arrays are `[]` when the store is missing or empty or links
nothing to the claim. For any other node kind the two keys are absent.

| `summary` key | Element fields |
|---|---|
| `invariants` | `id` (string: the store invariant id), `status` (string: `proposed`, `implemented`, `deferred`, ...); sorted by `id` |
| `spans` | `invariant` (string: the store invariant id), `file` (string), `line_start` (number), `line_end` (number), `symbol` (string or null); sorted by invariant, file, lines |

**`drift --from A --to B`** (two spec files) — `summary`: `drift_events` (number),
`sources_verified` (number: the pinned markdown sources of the current spec
whose cited lines were read and compared with their pin) and
`sources_unpinned` (number: its markdown sources without a `hash` clause);
see [Pinned sources](#pinned-sources). A status `ok` with `sources_verified`
0 read no cited file. `items`: one object per drift event:

| Field | Type | Meaning |
|---|---|---|
| `id` | string | Drift event id. |
| `kind` | string | `SourceContentChanged`, `ClaimAssertionsChanged`, `ClaimRemoved`, `ClaimAdded` or `OracleCoverageLost`. |
| `sides` | array of objects | One `{"claim", "owner"}` pair per impacted claim: the owners the event routes to. |
| `impacts` | array of objects | Each `{"kind": string, "id": string}`; `kind` is `source_artifact`, `claim`, `assertion` or `oracle`. |
| `explanation` | string | Human-readable explanation. For `claim_assertions_changed` it ends with the parts of the rule that changed; see [What counts as a changed rule](#what-counts-as-a-changed-rule). |

`diagnostics` holds the advisories of the previous file, then of the current
file.

**`rank`** — `summary`: `constraints`, `optimized` (numbers; the size of each
tier). `items`: constraint objects first, then optimized objects in rank
order, told apart by `tier`:

| `tier` | Other fields |
|---|---|
| `constraint` | `id` (string), `hardness` (string or null: `hard`, `soft`), `kind` (string or null: the claim kind label, e.g. `requirement`, `regulatory`) |
| `optimized` | `id` (string), `rank` (number, 1-based), `score` (number or null; the weighted desirability) |

**`show`** — `summary`: `claims` (number of items; `names` with `--names`). `items`: one object per
claim or name; see [Claim fields and text](#claim-fields-and-text-raki-show).

### Examples

Each example is one command run from the repository root. The trailing
`# exit N` comment is the exit code, and the block after the command is the
complete stdout: one line, byte for byte. Nothing below is shortened.
`crates/hueraki-cli/tests/doc_examples.rs` reads this page, runs every
example and compares stdout and exit code, so the examples cannot drift from
the binary.

`docs/examples/checkout.reqspec` declares six claims. Two of them contradict
each other (`claim_brand_primary_cta_color` wants the primary button
`brand_green_600`, `claim_checkout_red_center_cta` wants it `red_600`), so the
file parses (`check` exits 0) but does not solve (`conflicts`
exits 1).

**`check`**

```sh
raki check docs/examples/checkout.reqspec --format json   # exit 0
```

```json
{"schema":"raki.spec-report.v1","command":"check","status":"ok","summary":{"module":"checkout","people":2,"sources":4,"segments":4,"claims":6,"subjects_unbound":5,"spec_hash":"8212e4133fea8c36"},"items":[],"diagnostics":[]}
```

A file that cannot be read (the same message also goes to stderr):

```sh
raki check /no/such/file.reqspec --format json   # exit 2
```

```json
{"schema":"raki.spec-report.v1","command":"check","status":"missing_input","summary":{},"items":[],"diagnostics":[{"kind":"not_found","file":null,"line":null,"severity":"error","message":"failed to read /no/such/file.reqspec: No such file or directory (os error 2)"}]}
```

**`conflicts`**

```sh
raki conflicts docs/examples/checkout.reqspec --format json   # exit 1
```

```json
{"schema":"raki.spec-report.v1","command":"conflicts","status":"conflicts","summary":{"solver_status":"unsat","constraints":8,"conflicts":1,"unsat_core":["claim_brand_primary_cta_color::assertion_line_32","claim_checkout_red_center_cta::assertion_line_41"],"solver_diagnostics":["unsupported operator DerivesFrom for claim_current_claims_owner_lineage::assertion_line_61","unsupported operator Always for claim_conflict_has_owner_route::assertion_line_79"],"spec_hash":"8212e4133fea8c36"},"items":[{"id":"conflict_equality_532b7ebf1d34e6bb","kind":"hard_contradiction","sides":[{"claim":"claim_brand_primary_cta_color","owner":"bruna@example.com"},{"claim":"claim_checkout_red_center_cta","owner":"alice@example.com"}],"assertions":["claim_brand_primary_cta_color::assertion_line_32","claim_checkout_red_center_cta::assertion_line_41"],"explanation":"claim_brand_primary_cta_color::assertion_line_32 requires b.color Equals design_ui.Color.brand_green_600, while claim_checkout_red_center_cta::assertion_line_41 requires design_ui.color Equals design_ui.Color.red_600"}],"diagnostics":[]}
```

**`inbox`**

```sh
raki inbox docs/examples/checkout.reqspec alice@example.com --format json   # exit 0
```

```json
{"schema":"raki.spec-report.v1","command":"inbox","status":"ok","summary":{"owner":"alice@example.com","claims":5,"conflicts":1,"spec_hash":"8212e4133fea8c36"},"items":[{"type":"claim","id":"claim_conflict_has_owner_route","priority":"P0","title":"conflict_has_owner_route"},{"type":"claim","id":"claim_solver_unknown_not_success","priority":"P0","title":"solver_unknown_not_success"},{"type":"claim","id":"claim_checkout_api_contract","priority":"P1","title":"checkout_api_contract"},{"type":"claim","id":"claim_checkout_red_center_cta","priority":"P1","title":"checkout_red_center_cta"},{"type":"claim","id":"claim_current_claims_owner_lineage","priority":"P2","title":"current_claims_owner_lineage"},{"type":"conflict","id":"conflict_equality_532b7ebf1d34e6bb","kind":"hard_contradiction","sides":[{"claim":"claim_brand_primary_cta_color","owner":"bruna@example.com"},{"claim":"claim_checkout_red_center_cta","owner":"alice@example.com"}],"assertions":["claim_brand_primary_cta_color::assertion_line_32","claim_checkout_red_center_cta::assertion_line_41"]}],"diagnostics":[]}
```

**`lineage`**

The repository root has no `.hueraki/store`, so `invariants` and `spans` are
empty here; the [Claim link](#claim-link) walkthrough shows them filled.

```sh
raki lineage docs/examples/checkout.reqspec claim:claim_checkout_red_center_cta --format json   # exit 0
```

```json
{"schema":"raki.spec-report.v1","command":"lineage","status":"ok","summary":{"node":{"id":"claim:claim_checkout_red_center_cta","kind":"claim","label":"checkout_red_center_cta"},"upstream":["claim:claim_brand_primary_cta_color","conflict:conflict_equality_532b7ebf1d34e6bb","owner:alice@example.com","owner:bruna@example.com","source_artifact:artifact_brandbook","source_artifact:artifact_product_note","source_segment:segment_brandbook","source_segment:segment_product_note"],"downstream":["assertion:claim_brand_primary_cta_color::assertion_line_32","assertion:claim_checkout_api_contract::assertion_line_51","assertion:claim_checkout_api_contract::assertion_line_52","assertion:claim_checkout_red_center_cta::assertion_line_41","assertion:claim_checkout_red_center_cta::assertion_line_42","assertion:claim_conflict_has_owner_route::assertion_line_79","assertion:claim_current_claims_owner_lineage::assertion_line_61","assertion:claim_solver_unknown_not_success::assertion_line_70","claim:claim_brand_primary_cta_color","claim:claim_checkout_api_contract","claim:claim_conflict_has_owner_route","claim:claim_current_claims_owner_lineage","claim:claim_solver_unknown_not_success","conflict:conflict_equality_532b7ebf1d34e6bb","owner:alice@example.com","owner:bruna@example.com"],"invariants":[],"spans":[],"spec_hash":"8212e4133fea8c36"},"items":[{"from":"owner:alice@example.com","to":"claim:claim_checkout_red_center_cta","relation":"owns"},{"from":"source_artifact:artifact_product_note","to":"claim:claim_checkout_red_center_cta","relation":"provenance"},{"from":"source_segment:segment_product_note","to":"claim:claim_checkout_red_center_cta","relation":"provenance"},{"from":"claim:claim_checkout_red_center_cta","to":"assertion:claim_checkout_red_center_cta::assertion_line_41","relation":"contains"},{"from":"claim:claim_checkout_red_center_cta","to":"assertion:claim_checkout_red_center_cta::assertion_line_42","relation":"contains"},{"from":"claim:claim_checkout_red_center_cta","to":"conflict:conflict_equality_532b7ebf1d34e6bb","relation":"conflicts_with"}],"diagnostics":[]}
```

**`drift --from A --to B`** (two spec files)

`docs/examples/checkout-next.reqspec` differs from `checkout.reqspec` in one
assertion of `claim_checkout_red_center_cta`.

```sh
raki drift --from docs/examples/checkout.reqspec --to docs/examples/checkout-next.reqspec --format json   # exit 1
```

```json
{"schema":"raki.spec-report.v1","command":"drift","status":"drift","summary":{"drift_events":1,"sources_verified":0,"sources_unpinned":2,"previous_spec_hash":"8212e4133fea8c36","spec_hash":"68f1855a9478d4d4"},"items":[{"id":"drift_4c116e4c41af7c16","kind":"claim_assertions_changed","sides":[{"claim":"claim_checkout_red_center_cta","owner":"alice@example.com"}],"impacts":[{"kind":"claim","id":"claim_checkout_red_center_cta"},{"kind":"assertion","id":"claim_checkout_red_center_cta::assertion_line_41"},{"kind":"assertion","id":"claim_checkout_red_center_cta::assertion_line_42"}],"explanation":"claim claim_checkout_red_center_cta changed without explicit resolution: assertions"}],"diagnostics":[]}
```

**`rank`**

The example spec declares no objectives, so every claim is a constraint and
the optimized tier is empty.

```sh
raki rank docs/examples/checkout.reqspec --format json   # exit 0
```

```json
{"schema":"raki.spec-report.v1","command":"rank","status":"ok","summary":{"constraints":6,"optimized":0,"spec_hash":"8212e4133fea8c36"},"items":[{"tier":"constraint","id":"claim_brand_primary_cta_color","hardness":"hard","kind":"policy"},{"tier":"constraint","id":"claim_checkout_red_center_cta","hardness":"hard","kind":"requirement"},{"tier":"constraint","id":"claim_checkout_api_contract","hardness":"hard","kind":"api-contract"},{"tier":"constraint","id":"claim_current_claims_owner_lineage","hardness":"hard","kind":"data-lineage"},{"tier":"constraint","id":"claim_solver_unknown_not_success","hardness":"hard","kind":"code-contract"},{"tier":"constraint","id":"claim_conflict_has_owner_route","hardness":"hard","kind":"temporal-workflow"}],"diagnostics":[]}
```

**`propose`**

The candidate on standard input (`--claims -`). It asks for a blue primary
button, which contradicts both colour claims of the spec:

```sh
raki propose docs/examples/checkout.reqspec --claims - --format json <<'EOF'   # exit 1
requirement checkout_blue_cta
  owner alice
  priority P2
  source product_note
{
  subject checkout.primary_cta
  must design_ui.color == design_ui.Color.blue_500
}
EOF
```

```json
{"schema":"raki.spec-report.v1","command":"propose","status":"conflicts","summary":{"module":"checkout","proposed_claims":["claim_checkout_blue_cta"],"conflicts":2,"resolved":2,"escalated":0,"existing_conflicts":1,"spec_hash":"8212e4133fea8c36"},"items":[{"id":"conflict_equality_7ec53a5bd4b16df6","kind":"hard_contradiction","proposed_claims":["claim_checkout_blue_cta"],"other_claims":[{"id":"claim_brand_primary_cta_color","owner":"bruna@example.com"}],"assertions":["claim_brand_primary_cta_color::assertion_line_32","claim_checkout_blue_cta::assertion_line_87"],"explanation":"claim_brand_primary_cta_color::assertion_line_32 requires b.color Equals design_ui.Color.brand_green_600, while claim_checkout_blue_cta::assertion_line_87 requires design_ui.color Equals design_ui.Color.blue_500","outcome":"resolved","winner":"claim_brand_primary_cta_color","losers":["claim_checkout_blue_cta"],"basis":"higher_priority","sides":[{"claim":"claim_brand_primary_cta_color","owner":"bruna@example.com"},{"claim":"claim_checkout_blue_cta","owner":"alice@example.com"}]},{"id":"conflict_equality_4c14186f6a54d17a","kind":"hard_contradiction","proposed_claims":["claim_checkout_blue_cta"],"other_claims":[{"id":"claim_checkout_red_center_cta","owner":"alice@example.com"}],"assertions":["claim_checkout_blue_cta::assertion_line_87","claim_checkout_red_center_cta::assertion_line_41"],"explanation":"claim_checkout_red_center_cta::assertion_line_41 requires design_ui.color Equals design_ui.Color.red_600, while claim_checkout_blue_cta::assertion_line_87 requires design_ui.color Equals design_ui.Color.blue_500","outcome":"resolved","winner":"claim_checkout_red_center_cta","losers":["claim_checkout_blue_cta"],"basis":"higher_priority","sides":[{"claim":"claim_checkout_blue_cta","owner":"alice@example.com"},{"claim":"claim_checkout_red_center_cta","owner":"alice@example.com"}]}],"diagnostics":[]}
```

The same candidate from a file (`--claims FILE`) gives the same stdout and
the same exit code:

```sh
cat > blue-cta.reqspec <<'EOF'
requirement checkout_blue_cta
  owner alice
  priority P2
  source product_note
{
  subject checkout.primary_cta
  must design_ui.color == design_ui.Color.blue_500
}
EOF
raki propose docs/examples/checkout.reqspec --claims blue-cta.reqspec --format json   # exit 1
# same stdout as above
```

`existing_conflicts` is 1 because the spec already holds one conflict without
the candidate; it is not in `items` and is not the reason for the exit code.

## Claim link

`--claim <claim-id>` ties a ReqSpec claim to the invariants and code that
implement it, so "implement claim X" can be checked with
`raki check --coverage`.

- `raki invariant promote --candidate <id> --claim <claim-id>` stores the claim id on
  the promoted invariant record.
- `raki lineage attach ... --claim <claim-id>` stores the claim id on the
  attached lineage (code span) record.

`<claim-id>` is the bare id of a claim as `raki` prints it: `claim_<name>`
for a claim declared as `requirement <name>` or `policy <name>` (e.g.
`claim_checkout_red_center_cta`), without the `claim:` node prefix. The rules
below are the same for `invariant promote` and for `lineage attach`. The id is
validated before the store is touched:

- The spec is `--spec <path>`. Without `--spec` it is the
  `requirements = "<path>"` key of `./.hueraki/hueraki.toml` (the file
  `raki init` writes); a relative path there is resolved against the directory
  that holds `.hueraki`.
- If the claim id is not declared in that spec the command prints
  ``unknown claim `<claim-id>` `` on stderr (after the `raki invariant promote:` or
  `raki lineage attach:` prefix) and exits 1. A spec that does not
  parse also exits 1; a spec that cannot be read exits 2; no spec at all
  (neither `--spec` nor the config key), a flag without a value, or `--spec`
  without `--claim` is a usage error (exit 2). In every one of these cases
  nothing is written: no invariant is promoted, no span attached, no status
  changed.
- Without `--claim` both commands behave as before; no spec or config is read.
- Re-attaching a span that is already attached (same invariant, file, lines
  and symbol) without `--claim` refreshes the record in place and keeps the
  claim link it already carries. Re-attaching it with `--claim` replaces the
  link.
- Re-running `invariant promote` for an already promoted candidate is a no-op that
  leaves the stored record as it is, also when `--claim` is given: it does not
  add or change the claim of an existing invariant.

In the store the link is one optional `claim: <claim-id>` line on the
`type: invariant` or `type: lineage` block. Records written before the field
existed have no such line, load as "no claim", and are re-saved unchanged.

### `raki lineage <spec> claim:<id>`

`raki lineage <spec> claim:<claim-id> [--store <dir>] [--format json|text]`
answers the usual lineage query for the claim node and also lists what is
linked to the claim. The node id is the claim id with the `claim:` prefix
(`claim:claim_checkout_red_center_cta`).

`--store <dir>` is the spec store to read (default `./.hueraki/store`); a
missing or empty store lists nothing and still exits 0. A store named with
`--store` that cannot be loaded fails the command (exit 2, status
`missing_input`); a default store that cannot be loaded is reported on stderr
and in `diagnostics`, and nothing is listed. A node id the spec does not have
exits 1 (status `not_found`, stderr `unknown lineage node: <node-id>`).

- An invariant is listed when its own record carries the claim id, or one of
  its lineage records does.
- The spans listed are the lineage records that carry the claim id, plus
  every lineage record of an invariant whose own record carries it.

Text mode adds these lines after the `edge=` lines, one
`invariant=<id> status=<status>` line per invariant, then one
`span=<invariant-id> <file>:<a>-<b>` line per span, with ` symbol=<sym>`
appended when the span has a symbol:

```text
invariant=REQ-INV-001 status=implemented
span=REQ-INV-001 src/checkout.rs:10-24
span=REQ-INV-001 src/checkout.rs:40-41 symbol=render_cta
```

`--format json` reports the same in two `summary` keys of the envelope:

| `summary` key | Element fields |
|---|---|
| `invariants` | `id` (string), `status` (string) |
| `spans` | `invariant` (string), `file` (string), `line_start` (number), `line_end` (number), `symbol` (string or null) |

Both are `[]` for a missing or empty store (exit 0). For a node that is not a
claim (`owner:...`, `source_artifact:...`) the two keys are absent and the
store is not opened. See the `lineage` entry under
[`summary` and `items` per command](#summary-and-items-per-command) for the
rest of the envelope.

### Walkthrough: checking a claim end to end

The commands below run as written in a fresh, empty directory. `RAKI_REPO` is
the path of a checkout of this repository, so
`$RAKI_REPO/docs/examples/checkout.reqspec` is the example spec; it declares
`claim_checkout_red_center_cta`. The trailing `# exit N` comment is the exit
code of each command, and a `# stdout:` line quotes a part of what the
command before it prints. `crates/hueraki-cli/tests/doc_examples.rs` runs
this block in a temporary directory and checks every one of them.

`raki port` scans the upstream tree and writes the candidates to
`./.hueraki/port`; `raki invariant list --candidates` prints one candidate per line with
its `INV-CAND-...` id first. The ids are hashes of the scanned code, so take
them from that output.

<!-- doc-test: fresh-dir -->
```sh
mkdir -p upstream/src src
cat > upstream/src/lib.rs <<'EOF'
//! REQ-AUTH-001 - tokens must be validated before use
pub fn validate_token(_t: &str) -> bool { true }
EOF
cp upstream/src/lib.rs src/lib.rs

raki port --upstream upstream --target .   # exit 0
raki invariant list --candidates   # exit 0
# stdout: INV-CAND-
CAND=$(raki invariant list --candidates | head -n 1 | cut -d' ' -f1)

raki invariant promote --candidate "$CAND" --id REQ-INV-001 \
  --claim claim_checkout_red_center_cta \
  --spec "$RAKI_REPO/docs/examples/checkout.reqspec"   # exit 0
raki lineage attach --invariant REQ-INV-001 --file src/lib.rs \
  --lines 1-2 --by dev@example.com   # exit 0

raki lineage "$RAKI_REPO/docs/examples/checkout.reqspec" \
  claim:claim_checkout_red_center_cta   # exit 0
# stdout: invariant=REQ-INV-001 status=implemented
# stdout: span=REQ-INV-001 src/lib.rs:1-2
raki lineage "$RAKI_REPO/docs/examples/checkout.reqspec" \
  claim:claim_checkout_red_center_cta --format json   # exit 0
# stdout: "invariants":[{"id":"REQ-INV-001","status":"implemented"}],"spans":[{"invariant":"REQ-INV-001","file":"src/lib.rs","line_start":1,"line_end":2,"symbol":null}]
raki check --coverage --format json   # exit 0
# stdout: {"total":1,"failures":0,"entries":[{"id":"REQ-INV-001","status":"ok","reason":"covered","spans":[{"file":"src/lib.rs","line_start":1,"line_end":2,"state":"ok"}]}],"span_states":{"ok":1,"changed":0,"out-of-range":0,"broken":0},"strict":false}
raki check --coverage --strict --require-nonempty \
  --spec "$RAKI_REPO/docs/examples/checkout.reqspec" \
  --claim claim_checkout_red_center_cta --format json   # exit 0
# stdout: "strict":true,"claims":[
# stdout: {"id":"claim_checkout_red_center_cta","status":"accepted","coverage":"implemented","invariants":["REQ-INV-001"]}
# stdout: "claim_failures":0}
raki check --coverage --spec "$RAKI_REPO/docs/examples/checkout.reqspec" \
  --claim claim_brand_primary_cta_color   # exit 1
# stdout: coverage: total=1 failures=0 claim_failures=1
# stderr: coverage: claim claim_brand_primary_cta_color has coverage `none`
```

`invariant promote` stores the invariant with status `proposed` and the line
`claim: claim_checkout_red_center_cta`; `lineage attach` adds the span and
moves the invariant to `implemented`. The span needs no `--claim` of its own:
it is listed because its invariant carries the claim.

The claim is implemented when `summary.invariants` lists at least one
invariant and every invariant id in it has `"status":"ok"` in the `entries`
of `check --coverage --format json`. The coverage report itself is unchanged by
the claim link.

`check --coverage --strict --spec SPEC --claim ID` makes that check in one
command and also reads the spans: it exits 0 only when the claim has an
implemented invariant and every span of every invariant still holds the code
that was attached. In table mode stdout is the footer `coverage: total=N failures=N claim_failures=M`: `total` counts invariants, `failures` failing invariants, and `claim_failures` selected claims that fail coverage or, with `--require-test`, lack a test span (0 without `--spec`); exit 1 means `failures` or `claim_failures` is above 0.

#### `check --coverage` flags

| Flag | Effect |
|---|---|
| `--verbose` | Table mode: list the failing invariants on stdout. Any format: print the `semantic-drift:`, `broken-target:` and `unverified-span:` lines, one `span-kind:` line per span and, with `--callers`, one `unreferenced-symbol:` line per unreferenced span on stderr. |
| `--store DIR` | Store to read (default `./.hueraki/store`). Without a value: exit 2. A store directory that does not exist, the default one included, or that is a regular file, is exit 2, and a store without an invariant is exit 2; see [Exit codes](#exit-codes). |
| `--format json\|table` | Output format (default `table`). |
| `--strict` | An invariant that would be `ok` and has a span whose state is not `ok` is reported as `stale-lineage` and counts in `failures`. |
| `--require-nonempty` | Accepted; names the refusal of a store that holds no invariant. That refusal (exit 2) is the rule with and without the flag, which only adds its name to the message. Gates that pass it keep working. |
| `--spec REQSPEC-PATH` | Add `claims` and `claim_failures` to the JSON: the coverage of every claim of that spec. Fails nothing by itself. Unreadable: exit 2. Does not parse: exit 2. |
| `--claim ID` | Needs `--spec`. Exit 1 unless the coverage of that claim is `implemented`. May be repeated. An id that is not in the spec: exit 2. |
| `--all-claims` | Needs `--spec`. Exit 1 when a claim with status `accepted` or `proposed` has coverage `open` or `none`. Exit 2 when the spec declares no claim. |
| `--require-test` | Needs `--spec` and `--claim` or `--all-claims` (else exit 2). Exit 1 when a selected claim with coverage `implemented` has no span of kind `test`; see [Span kind and `--require-test`](#span-kind-and---require-test). |
| `--upstream PATH` | Allowed root for reading span files, instead of the workspace root derived from the store path. |
| `--callers DIR` | Caller scan: report every span whose linked symbol has no non-test reference under `DIR`. May be repeated. A warning on stderr; with `--strict` the invariant is reported as `unreferenced-symbol` and counts in `failures`. Without a value: exit 2. `DIR` does not exist or is not a directory: exit 2. See [Caller scan](#caller-scan---callers). |

Span states (`ok`, `changed`, `out-of-range`, `broken`) and claim coverage
(`implemented`, `deferred`, `open`, `none`) are defined in
`docs/drift-format.md`, section "Coverage JSON output". A relative span file is
read relative to the working directory, so run the command from the directory
the spans were attached from (the repository root).

**Store hygiene under `--strict --all-claims`.** When `--strict`,
`--all-claims` and `--spec` are all given, two more problems count in
`failures` (exit 1, one stderr line each, also counted in the table footer):

- an orphan invariant, whose `claim:` id is not declared in the `--spec` file:
  ``coverage: orphan invariant INV-ID has claim `CLAIM`, not declared in the spec``;
- an untagged test span, a span whose path has a `tests` directory component
  and no `span-kind:` line:
  `coverage: untagged test span PATH:A-B (invariant INV-ID) has no span-kind`.
  The check never sets the kind; tag it with `lineage attach --span-kind`.
  Spans outside a `tests/` directory (inline `#[cfg(test)]` regions) are not
  checked.

Neither check runs without `--strict` or with `--strict --claim ID` alone, so
one unrelated record never fails a per-claim gate.

Without `--strict`, `--claim`, `--all-claims` and `--require-nonempty` the
exit code and the table-mode stdout are what they were before these flags
existed. When a span is not `ok`, one summary line is written to stderr:

```text
coverage: 1 span(s) point at changed code, 0 out of range, 0 broken target(s); --verbose lists them, --strict fails on them
```

#### Caller scan (`--callers`)

A span with a `--symbol` shows that the code exists. It does not show that
anything calls it: a rule that only its own test calls passes
`check --coverage --strict`. `--callers DIR` adds a textual check for that.
With the flag every span gets one caller state:

| Caller state | When |
|---|---|
| `not-checked` | The span has no symbol (or one with no identifier character to search for, such as `::` or `+`), or its file is a test file. |
| `unreferenced` | The last identifier segment of the symbol (split on `::`, `.`, `#`, `/`, after dropping an argument list `(...)` and type parameters `<...>`) occurs as a whole word in no non-test source file under the `--callers` directories, other than on the span's own lines. |
| `referenced` | Otherwise. |

Test code is: a file with a path component `tests`, `test` or `__tests__`; a
file whose name contains `_test.`, `.test.` or `.spec.` or starts with
`test_`; and in a `.rs` file every line from the first `#[cfg(test)]` line to
the end of the file. A reference found only there does not count. The scan
does not follow symlinks, skips `.git`, `target`, `node_modules`, `dist`, `build`, `.hueraki` and hidden
directories other than `.github` (which it walks), reads source files only, and skips a file larger than 8 MiB.

Without `--strict` an `unreferenced` span changes neither `failures`, nor the
exit code, nor the table-mode stdout. One summary line is written to stderr,
and `--verbose` adds one line per span:

```text
unreferenced-symbol: REQ-INV-001 src/approval.rs:1-3 — symbol `may_approve` has no non-test reference under --callers
coverage: 1 linked symbol(s) have no non-test reference under --callers; --verbose lists them, --strict fails on them
```

With `--strict` an invariant that would be `ok` and has an `unreferenced`
span is reported as `unreferenced-symbol`, counts in `failures`, and the
command exits 1. With `--spec` its claim goes from coverage `implemented` to
`open`, so `--claim ID` and `--all-claims` fail on it. An invariant that is
already `stale-lineage` keeps that status.

The scan is a text match, not a call graph: an import, a re-export or another
identifier with the same name counts as a reference. It shows that a caller is
missing; it does not show that the symbol is reachable from an entry point.
See `docs/adr/0008-caller-scan-and-title-limit.md`.

The error cases, run in the same directory after the walkthrough. None of
them changes `.hueraki/store/store.txt` (the test compares the file before
and after):

<!-- doc-test: same-dir store-unchanged -->
```sh
raki invariant promote --candidate "$CAND" --claim claim_nope \
  --spec "$RAKI_REPO/docs/examples/checkout.reqspec"   # exit 1
# stderr: raki invariant promote: unknown claim `claim_nope`
raki invariant promote --candidate "$CAND" --claim claim_checkout_red_center_cta \
  --spec /no/such/file.reqspec   # exit 2
raki invariant promote --candidate "$CAND" --claim claim_checkout_red_center_cta   # exit 2
raki invariant promote --candidate "$CAND" --claim   # exit 2
raki invariant promote --candidate "$CAND" \
  --spec "$RAKI_REPO/docs/examples/checkout.reqspec"   # exit 2

raki lineage attach --invariant REQ-INV-001 --file src/lib.rs --lines 1-2 \
  --by dev@example.com --claim claim_nope \
  --spec "$RAKI_REPO/docs/examples/checkout.reqspec"   # exit 1
# stderr: raki lineage attach: unknown claim `claim_nope`
raki lineage attach --invariant REQ-INV-001 --file src/lib.rs --lines 1-2 \
  --by dev@example.com --claim claim_checkout_red_center_cta \
  --spec /no/such/file.reqspec   # exit 2
raki lineage attach --invariant REQ-INV-001 --file src/lib.rs --lines 1-2 \
  --by dev@example.com --claim claim_checkout_red_center_cta   # exit 2
raki lineage attach --invariant REQ-INV-001 --file src/lib.rs --lines 1-2 \
  --by dev@example.com --claim   # exit 2
raki lineage attach --invariant REQ-INV-001 --file src/lib.rs --lines 1-2 \
  --by dev@example.com \
  --spec "$RAKI_REPO/docs/examples/checkout.reqspec"   # exit 2

raki lineage "$RAKI_REPO/docs/examples/checkout.reqspec" \
  claim:claim_nope --format json   # exit 1
# stdout: "status":"not_found"
```

The two "exit 2 without `--spec`" lines hold because this directory has no
`./.hueraki/hueraki.toml` with a `requirements` key; with that key set, the
same commands validate against the spec it names.

## Planned work: `invariant defer`

`raki check --coverage` accepts two states of an invariant: `implemented`
with complete lineage, and `deferred` with a trigger. `--all-claims` reports
a claim whose invariants are all `deferred` at coverage `deferred` and does
not fail on it. `raki invariant defer` writes that state, so a plan can be
recorded in the store: one deferred invariant per planned claim, with the
issue as the trigger. A claim that `--all-claims` then reports as `none` is a
claim nobody planned.

```
raki invariant defer --id <id> --trigger <text>
     [--claim <claim-id> [--spec <path>]] [--title <text>] --by <email>
     [--store <dir>]
```

What it does depends on the id:

| The id is | Result |
|---|---|
| in the store, `proposed` | The block gets `status: deferred`, `defer-trigger: <text>` and `defer-by: <email>`. Nothing else in the store changes. |
| in the store, `deferred` | The trigger and `defer-by` are replaced. The same trigger and `--by` again leave `store.txt` byte-identical. |
| in the store, `implemented` or `invalid` | Exit 2 (refused), nothing written. An implemented invariant has code attached; `raki lineage attach --remove` demotes it first. |
| not in the store, with `--claim` | One invariant is created as `raki invariant add` would create it (`detection: manual`, `upstream-ref: claim:<claim-id>`, the claim link, seam `model`, kind `validation`), but with `status: deferred`, the trigger and `defer-by`. The title is `--title`, else `Planned work for <claim-id>`. |
| not in the store, without `--claim` | Exit 2 (refused), nothing written: `--claim` is needed to create the invariant. |

- `--id`, `--trigger` and `--by` are required. Each value is stored trimmed
  and must not be empty or hold a control character. A missing or empty
  value, a flag directly followed by another flag, or an unknown flag prints
  the usage line and exits 2.
- `--claim` is validated like `raki invariant promote --claim` (see
  [Claim link](#claim-link)) before the store is opened, with the same
  messages and exit codes. On an invariant that is already in the store it
  must be the claim the invariant is linked to (another claim is refused, exit 2); on an
  invariant with no claim link it sets the link.
- `--title` is only used when the invariant is created. The title of an
  existing invariant is kept.
- `raki lineage attach` is the way back: on a `deferred` invariant it prints
  `deferred → implemented`, sets `status: implemented` and removes the
  `defer-trigger` and `defer-by` lines.
- `raki lineage attach ... --title <text>` also replaces the title in that
  same step, so the placeholder `Planned work for <claim-id>` gets the real
  title when the work lands, without a hand edit of `store.txt`. Nothing
  else in the block changes. `--title` is allowed only on a `deferred`
  invariant: on a `proposed` or an `implemented` one (so also on a second
  attach) the command exits 2 (`refused`), names `--title` on stderr and writes nothing,
  not even the span. An `invalid` invariant (exit 2, `refused`) and an unknown id
  (exit 1, `not_found`) are answered as without `--title`. The value is checked like `raki invariant add --title` before
  the store is opened: it is stored trimmed, and a missing, empty or
  whitespace-only value or a control character prints the usage line and
  exits 2. Without `--title` the stored title is kept.

#### Title limit

`raki invariant add --title`, `raki invariant defer --title` and
`raki lineage attach --title` accept a title of at most 120 characters,
counted as characters (not bytes) after trimming. A longer title
exits 2 before the store is opened, so nothing is written:

```text
raki invariant add: --title is too long: 121 characters, the limit is 120
```

The limit applies to new input only. A store that already holds a longer
title still opens, and commands that set no title write it back unchanged.

<!-- doc-test: fresh-dir -->
```sh
mkdir -p src
cat > src/lib.rs <<'EOF'
//! the checkout call to action
pub fn cta_is_red_and_centered() -> bool { true }
EOF

raki invariant defer --id REQ-INV-010 --trigger "issue #14" \
  --claim claim_checkout_red_center_cta \
  --spec "$RAKI_REPO/docs/examples/checkout.reqspec" \
  --by dev@example.com   # exit 0
# stdout: raki invariant defer: added REQ-INV-010 (status: deferred, trigger: issue #14, claim: claim_checkout_red_center_cta) in .hueraki/store
raki check --coverage   # exit 0
raki check --coverage --spec "$RAKI_REPO/docs/examples/checkout.reqspec" \
  --format json   # exit 0
# stdout: {"id":"claim_checkout_red_center_cta","status":"accepted","coverage":"deferred","invariants":["REQ-INV-010"]}

raki invariant defer --id REQ-INV-010 --trigger "issue #15" \
  --by dev@example.com   # exit 0
# stdout: raki invariant defer: REQ-INV-010: deferred → deferred (trigger: issue #15) in .hueraki/store
raki invariant defer --id REQ-INV-011 --trigger "issue #16" \
  --by dev@example.com   # exit 2
# stderr: --claim <claim-id> is needed to create the invariant
raki invariant defer --id REQ-INV-010 --by dev@example.com   # exit 2
# stderr: raki invariant defer: --trigger is required

raki lineage attach --invariant REQ-INV-010 --file src/lib.rs \
  --lines 1-2 --by dev@example.com \
  --title "Checkout CTA is red and centered"   # exit 0
# stdout: raki lineage attach: REQ-INV-010: deferred → implemented
raki check --coverage --spec "$RAKI_REPO/docs/examples/checkout.reqspec" \
  --claim claim_checkout_red_center_cta   # exit 0
raki lineage attach --invariant REQ-INV-010 --file src/lib.rs \
  --lines 1-2 --by dev@example.com --title "Another title"   # exit 2
# stderr: --title is only allowed when the invariant moves from deferred to implemented
raki invariant defer --id REQ-INV-010 --trigger "issue #17" \
  --by dev@example.com   # exit 2
# stderr: raki invariant defer: cannot defer `implemented` invariant `REQ-INV-010`
```

## Symbol-anchored spans

A span attached with `--lines A-B` is a position in a file. A line added near
the top of the file moves every definition below it, and every line-range
span below it is then reported `changed`. A span attached **without
`--lines`** is anchored on a symbol instead:

```
raki lineage attach --invariant STORE-ID --file FILE-PATH --symbol SYM --by EMAIL
```

The span is the definition of `SYM` in the file. The store block gets the line
`anchor: symbol` next to `file` and `symbol`; `line-start` and `line-end` hold
the range found at attach time and `evidence-digest` the digest of those
lines. Every command that reads the span looks the definition up again and
uses the range it finds, not the stored numbers.

| What happened to the file since the attach | Span state | `check --coverage --strict` | `raki lineage`, `raki drift` |
|---|---|---|---|
| Lines added or removed above the definition; other functions edited | `ok` | passes | nothing printed |
| Text changed inside the definition (from the line of its name to its last line) | `changed` | `stale-lineage`, exit 1 | `semantic-drift:` advisory on stderr |
| Symbol renamed or deleted (no definition found) | `broken` | `stale-lineage`, exit 1; the reason names the symbol | `raki lineage` marks the entry `(stale: broken target)` |
| A second definition of the symbol in the file | `broken` | as above | as above |
| The lookup exceeds its scan limit (a file of definitions that never close, see [Scan limit](#scan-limit)) | `broken` | as above; the reason says `the scan limit was exceeded` | as above |
| File missing, outside the allowed roots, not a regular file, or larger than 8 MiB | `broken` | as above | as above |
| Hand-edited store: unknown `anchor` value, or `anchor: symbol` without `symbol` | none: the store does not parse | every command that reads the store exits 2 | the block is never read as a span |

In the coverage JSON and in `summary.spans` of `raki lineage SPEC claim:ID`,
`line_start` and `line_end` of a symbol-anchored span are the range found now
(the stored range when the symbol cannot be resolved). The keys and the four
state tokens are those of a line-range span. The `--callers` scan excludes the
lines the definition is on now.

After a deliberate change to the definition, run the same `lineage attach`
again: it refreshes the one span in place (new range, new digest) and prints
`refreshed span in place`. `raki lineage attach --remove --invariant STORE-ID --file
FILE-PATH --symbol SYM` (no `--lines`) removes the span, wherever the symbol
is now.

**Nothing is attached** (exit 1, status `not_found`, stderr names the symbol
and the file) when the symbol does not have exactly one definition in the
file, the lookup exceeds its [scan limit](#scan-limit), or the file is
missing, not a regular file or cannot be read. Pass `--lines` to attach a line
range instead.

**With `--lines`, nothing changes.** `--lines A-B --symbol SYM` stores a
line-range span with no `anchor` line; `SYM` is a label, and the span is
checked on lines `A-B`. Spans already in a store are line-range spans.

### What counts as a definition

The lookup is a text scan, not a parser. The identifier it looks for is the
last segment of `SYM` (`crate::approval::may_approve` gives `may_approve`).
Comments and string literals are skipped. In JS/TS files regular-expression
literals (`/}/g`) are skipped like comments and strings, so a brace or a quote
in one does not end or hide a definition. An occurrence is a definition when
one of these keywords leads it:

| Files | Definition forms |
|---|---|
| `.rs` | `fn`, `struct`, `enum`, `union`, `trait`, `mod`, `type`, `const`, `static`. An `impl` block is not a definition of its type. |
| `.ts`, `.tsx`, `.mts`, `.cts`, `.js`, `.jsx`, `.mjs`, `.cjs` | `function`, `class`, `interface`, `enum`, `namespace`, `type`, `const`, `let`, `var`, and a class method `name(...) {` |
| `.go` | `func` (also with a receiver), `type`, `const`, `var` |
| `.py`, `.pyi` | `def`, `class` |
| other files | a brace-bodied `class`, `interface`, `enum`, `struct`, `trait`, `namespace`, `record`, `object`, `protocol`, `fn`, `func`, `fun`, `function` |

- A call, an import, a type annotation and a mention in a comment or a string
  are not definitions.
- In other files a C or C++ declaration that names the type is not a
  definition of it: `struct Gate g;`, `struct Gate *make(void) {`. Three rules
  cover qualifiers and attributes around the name:
  - A qualifier (`const`, `volatile`) after the name, then a variable name, a
    `*` or a `&`, is a declaration: `struct Gate const g = { 0 };`. No other
    word is read as a qualifier.
  - `__attribute__((...))` and `__declspec(...)` groups between `struct`,
    `class` or `enum` and the name are skipped:
    `struct __attribute__((packed)) Gate {` defines `Gate`, and
    `struct __attribute__((packed)) Gate g;` does not.
  - After the name, an attribute followed by `{` (or the `:` of a base list)
    is a definition: `struct Gate __attribute__((packed)) {`. A word after
    the attribute is the name of a function or of a variable, even when it is
    a modifier word such as `final`:
    `struct Gate __attribute__((unused)) final(void) {` does not define
    `Gate`.
- The range runs from the line of the name to the line of the closing brace
  (nested braces are counted), of the `;`, or of the last line of the indented
  block in Python. Doc comments, attributes and decorators above the name are
  not in the range.
- When the name is defined more than once, write the symbol with its scope:
  `Gate::check` or `Gate.check` keeps only a definition inside `impl Gate` /
  `class Gate`. If more than one is still left, the symbol is ambiguous.
- A `/` is read as a division after an identifier, a number, a string, `)`,
  `]` or `}`, and as the start of a regular expression elsewhere (after an
  operator, an opening bracket, `return`, ...). A regex right after `)` or
  `}`, as in `if (x) /}/.test(s)`, is therefore read as a division: the
  symbol can be reported as not found, or get a wrong end line. Use `--lines`
  for such a definition.
- Forms the scan does not see (object-literal methods, arrow-function class
  properties, C or Java functions, macro-generated items) need `--lines`.
  [ADR-0009](../adr/0009-symbol-anchored-lineage-spans.md) lists the limits.

### Scan limit

The lookup does work in proportion to the size of the file, whatever the file
holds. Finding where each definition ends is charged to one
allowance per file: 16 scan steps per byte of the file, plus 65536. A source
file stays far below it: each definition is scanned once, and only
definitions of the same name nested in each other are scanned again.

A file in which definitions of the symbol are opened again and again and
never closed (`fn a(){` repeated a hundred thousand times) would need a scan
to the end of the file for each of them. The lookup stops when the allowance
is used up, and no range is taken from it:

```text
cannot resolve symbol `a` in `src/f.rs`: the scan limit was exceeded: the lookup stops after 16 scan steps per byte of the file, and definitions of it that do not close use more
```

`lineage attach` exits 1 and writes nothing; a stored span on that file is
`broken`. This reason is not the `no definition of it was found` one: a few
unclosed definitions are within the allowance and are reported as not found.

When the symbol has more than ten definitions, the reason lists the lines of
the first ten and counts the rest: `25 definitions of it were found (lines 1,
3, 5, 7, 9, 11, 13, 15, 17, 19 and 15 more); it must have exactly one`.

<!-- doc-test: fresh-dir -->
```sh
mkdir -p src
cat > src/approval.rs <<'EOF'
fn helper() -> u32 { 1 }

pub fn may_approve(author: &str, approver: &str) -> bool {
    author != approver && helper() == 1
}
EOF
raki invariant add --id REQ-INV-001 \
  --claim claim_checkout_red_center_cta --title "Author may not approve" \
  --spec "$RAKI_REPO/docs/examples/checkout.reqspec"   # exit 0
raki lineage attach --invariant REQ-INV-001 --file src/approval.rs \
  --symbol may_approve --by dev@example.com   # exit 0
# stdout: appended span src/approval.rs:3-5 (anchored on symbol `may_approve`)
raki check --coverage --strict   # exit 0

cat > src/approval.rs <<'EOF'
//! Approval rules.

fn helper() -> u32 {
    1
}

pub fn another_rule() -> bool { true }

pub fn may_approve(author: &str, approver: &str) -> bool {
    author != approver && helper() == 1
}
EOF
raki check --coverage --strict --format json   # exit 0
# stdout: "spans":[{"file":"src/approval.rs","line_start":9,"line_end":11,"state":"ok"}]
raki lineage --invariant REQ-INV-001   # exit 0
# stdout: REQ-INV-001 src/approval.rs:9-11 symbol=may_approve evidence=-

cat > src/approval.rs <<'EOF'
pub fn may_approve(author: &str, approver: &str) -> bool {
    author != approver
}
EOF
raki check --coverage --strict --format json   # exit 1
# stdout: "status":"stale-lineage","reason":"1 span(s) changed, 0 out of range, 0 broken"
raki lineage attach --invariant REQ-INV-001 --file src/approval.rs \
  --symbol may_approve --by dev@example.com   # exit 0
# stdout: refreshed span in place src/approval.rs:1-3 (anchored on symbol `may_approve`)
raki check --coverage --strict   # exit 0

cat > src/approval.rs <<'EOF'
pub fn can_approve(author: &str, approver: &str) -> bool {
    author != approver
}
EOF
raki check --coverage --strict --format json   # exit 1
# stdout: "state":"broken"
# stdout: cannot resolve symbol `may_approve` in `src/approval.rs`
raki lineage --invariant REQ-INV-001   # exit 0
# stdout: (stale: broken target)
raki lineage attach --invariant REQ-INV-001 --file src/approval.rs \
  --symbol may_approve --by dev@example.com   # exit 1
# stderr: cannot resolve symbol `may_approve` in `src/approval.rs`: no definition of it was found
raki lineage attach --remove --invariant REQ-INV-001 --file src/approval.rs \
  --symbol may_approve   # exit 0
# stdout: REQ-INV-001: implemented → proposed (last span removed)
```

See `docs/adr/0009-symbol-anchored-lineage-spans.md`.

## Moving a span: `attach --replace`

A span attached with `--lines A-B` stays where it was attached. After the
code has moved, an attach with the new range **appends** a second span and
the old one stays, stale, until it is detached. `--replace` does both steps
in one command and one write of the store:

```
raki lineage attach --invariant STORE-ID --file FILE-PATH --lines C-D --replace --by EMAIL
```

`--replace` is a flag without a value and is only valid together with
`--lines`. It looks at the **line-range spans of `--invariant` in `--file`**
and at nothing else:

| Line-range spans of the invariant in the file | What happens | Exit | stdout |
|---|---|---|---|
| none | The span is appended, exactly as without `--replace`; a `proposed` or `deferred` invariant becomes `implemented`. | 0 | `raki lineage attach: ID — appended span FILE:C-D` |
| one, with the same lines and symbol | The span is refreshed in place, exactly as without `--replace`. | 0 | `raki lineage attach: ID — refreshed span in place FILE:C-D` |
| one, with other lines (or another symbol) | The stored span is removed and the new one stored in its place. The invariant has the same number of spans and stays `implemented`. | 0 | `raki lineage attach: ID — replaced span FILE:A-B with FILE:C-D` |
| two or more | Nothing is written. stderr names each stored span (file, lines, and the symbol if it has one) and says to remove the stale one with `raki lineage attach --remove` or to attach without `--replace`. This is also the answer when `C-D` is the range of one of them. | 1 | (none) |

What `--replace` never removes and never counts:

- a span of another invariant, also in the same file;
- a span of the same invariant in another file;
- a [symbol-anchored span](#symbol-anchored-spans) of the same invariant in
  the same file. It follows its symbol and is refreshed by attaching it
  again, so `--replace` without `--lines` is a usage error: exit 2, a stderr
  line that names `--replace`, nothing written.

The replaced span hands over one thing, its [claim link](#claim-link): when
`--claim` is not given the new span keeps the `claim:` of the span it
replaces, and when `--claim` is given it takes the new claim. Evidence,
`--by`, the date, the `--symbol` label and the evidence digest are those of
the new attach.

Every other check that stops `lineage attach` comes before the replacement and
keeps its exit code: an unknown invariant (`not_found`) or an unknown `--claim` (exit 1),
an `invalid` invariant or `--title` on an invariant that is not `deferred`
(exit 2).
The store is then unchanged; in particular the old span is still there.

<!-- doc-test: fresh-dir -->
```sh
mkdir -p src
cat > src/approval.rs <<'EOF'
pub fn may_approve(author: &str, approver: &str) -> bool {
    author != approver
}
EOF
raki invariant add --id REQ-INV-001 \
  --claim claim_checkout_red_center_cta --title "Author may not approve" \
  --spec "$RAKI_REPO/docs/examples/checkout.reqspec"   # exit 0
raki lineage attach --invariant REQ-INV-001 --file src/approval.rs \
  --lines 1-3 --replace --by dev@example.com   # exit 0
# stdout: raki lineage attach: REQ-INV-001 — appended span src/approval.rs:1-3
# stdout: raki lineage attach: REQ-INV-001: proposed → implemented

cat > src/approval.rs <<'EOF'
//! Approval rules.

pub fn may_approve(author: &str, approver: &str) -> bool {
    author != approver
}
EOF
raki check --coverage --strict --format json   # exit 1
# stdout: "status":"stale-lineage","reason":"1 span(s) changed, 0 out of range, 0 broken"
raki lineage attach --invariant REQ-INV-001 --file src/approval.rs \
  --lines 3-5 --replace --by dev@example.com   # exit 0
# stdout: raki lineage attach: REQ-INV-001 — replaced span src/approval.rs:1-3 with src/approval.rs:3-5
raki lineage --invariant REQ-INV-001   # exit 0
# stdout: invariant=REQ-INV-001 matches=1
# stdout: REQ-INV-001 src/approval.rs:3-5 symbol=- evidence=-
raki check --coverage --strict   # exit 0

raki lineage attach --invariant REQ-INV-001 --file src/approval.rs \
  --lines 1-1 --by dev@example.com   # exit 0
# stdout: raki lineage attach: REQ-INV-001 — appended span src/approval.rs:1-1
raki lineage attach --invariant REQ-INV-001 --file src/approval.rs \
  --lines 4-4 --replace --by dev@example.com   # exit 2
# stderr: raki lineage attach: --replace is ambiguous: `REQ-INV-001` has 2 line-range spans in `src/approval.rs` (nothing was attached):
# stderr: src/approval.rs:1-1
# stderr: src/approval.rs:3-5
# stderr: raki lineage attach --remove
raki lineage attach --invariant REQ-INV-001 --file src/approval.rs \
  --symbol may_approve --replace --by dev@example.com   # exit 2
# stderr: raki lineage attach: --replace needs --lines
```

See `docs/adr/0010-attach-replace-and-multi-span.md`.

## Multi-span invariants

One invariant may carry several spans, in one file or in several. This is
how a rule whose code is not contiguous is covered: a check in one function
and a guard in another, or a validator and the table it reads. There is no
separate command for it:

- Each `raki lineage attach` with a file, lines or symbol the invariant does
  not have yet **appends** a span. Only the first one moves the invariant to
  `implemented`; the later ones print `appended span FILE:A-B` and leave the
  status as it is. (The same file, lines and symbol again refresh that one
  span in place; `--replace` is the form that swaps a span, see
  [Moving a span](#moving-a-span-attach---replace).)
- Line-range spans and symbol-anchored spans may be mixed on one invariant.
- One claim may carry several spans in the same way. A span is listed under
  a claim because its invariant carries the claim (see
  [Claim link](#claim-link)); each span may also carry the same `--claim`
  itself. Several invariants may link to one claim, each with its own spans.

How the spans are read:

- `raki lineage --invariant ID` prints `invariant=ID matches=N` and one line
  per span, `ID FILE:A-B symbol=... evidence=...`. `raki lineage --file
  FILE-PATH` lists the spans of every invariant in that file.
  `raki lineage SPEC claim:ID` prints one `span=ID FILE:A-B` line per span of
  each linked invariant. `raki invariant list` shows the count as
  `lineage=N`.
- `raki check --coverage` judges **each span on its own**: every span gets its
  own state (`ok`, `changed`, `out-of-range`, `broken`) in the `spans` array
  of its invariant, and `span_states` counts them over the store. With
  `--strict` the invariant is `ok` only when **every** one of its spans is
  `ok`; one stale span makes it `stale-lineage`, with the counts in the
  reason (`1 span(s) changed, 0 out of range, 0 broken`). There is no "at
  least one fresh span" rule. Without `--strict` the stale spans are a
  summary line on stderr.
- `raki lineage attach --remove` removes one span; the invariant stays `implemented`
  until its last span is removed.

<!-- doc-test: fresh-dir -->
```sh
mkdir -p src
cat > src/approval.rs <<'EOF'
pub fn may_approve(author: &str, approver: &str) -> bool {
    author != approver
}

pub fn other_rule() -> bool { true }

pub fn approval_is_final(state: &str) -> bool {
    state == "approved"
}
EOF
cat > src/audit.rs <<'EOF'
pub fn record_approval(author: &str, approver: &str) -> String {
    format!("{author} approved by {approver}")
}
EOF
raki invariant add --id REQ-INV-001 \
  --claim claim_checkout_red_center_cta --title "Author may not approve" \
  --spec "$RAKI_REPO/docs/examples/checkout.reqspec"   # exit 0
raki lineage attach --invariant REQ-INV-001 --file src/approval.rs \
  --lines 1-3 --by dev@example.com \
  --claim claim_checkout_red_center_cta \
  --spec "$RAKI_REPO/docs/examples/checkout.reqspec"   # exit 0
# stdout: raki lineage attach: REQ-INV-001 — appended span src/approval.rs:1-3
# stdout: raki lineage attach: REQ-INV-001: proposed → implemented
raki lineage attach --invariant REQ-INV-001 --file src/approval.rs \
  --lines 7-9 --by dev@example.com \
  --claim claim_checkout_red_center_cta \
  --spec "$RAKI_REPO/docs/examples/checkout.reqspec"   # exit 0
# stdout: raki lineage attach: REQ-INV-001 — appended span src/approval.rs:7-9
raki lineage attach --invariant REQ-INV-001 --file src/audit.rs \
  --lines 1-3 --by dev@example.com \
  --claim claim_checkout_red_center_cta \
  --spec "$RAKI_REPO/docs/examples/checkout.reqspec"   # exit 0
# stdout: raki lineage attach: REQ-INV-001 — appended span src/audit.rs:1-3

raki lineage --invariant REQ-INV-001   # exit 0
# stdout: invariant=REQ-INV-001 matches=3
# stdout: REQ-INV-001 src/approval.rs:1-3 symbol=- evidence=-
# stdout: REQ-INV-001 src/approval.rs:7-9 symbol=- evidence=-
# stdout: REQ-INV-001 src/audit.rs:1-3 symbol=- evidence=-
raki lineage "$RAKI_REPO/docs/examples/checkout.reqspec" \
  claim:claim_checkout_red_center_cta   # exit 0
# stdout: span=REQ-INV-001 src/approval.rs:1-3
# stdout: span=REQ-INV-001 src/approval.rs:7-9
# stdout: span=REQ-INV-001 src/audit.rs:1-3
raki check --coverage --strict --format json   # exit 0
# stdout: "span_states":{"ok":3,"changed":0,"out-of-range":0,"broken":0}

cat > src/audit.rs <<'EOF'
pub fn record_approval(author: &str, approver: &str) -> String {
    format!("{author} was approved by {approver}")
}
EOF
raki check --coverage --strict --format json   # exit 1
# stdout: "status":"stale-lineage","reason":"1 span(s) changed, 0 out of range, 0 broken"
# stdout: {"file":"src/approval.rs","line_start":7,"line_end":9,"state":"ok"},{"file":"src/audit.rs","line_start":1,"line_end":3,"state":"changed"}
```

## Span kind and `--require-test`

A lineage span is either the code that implements an invariant or a test of
it. The store keeps that in one optional line of the lineage
block, `span-kind: test` or `span-kind: impl`. It is not the `evidence`
line, which is free text.

- `raki lineage attach --span-kind test|impl` writes the line. Any other
  value, and the flag without a value or given twice, is a usage error
  (exit 2) and nothing is written. Without the flag no line is written.
- A block without the line reads as `impl`, and a store that is read and
  saved keeps such a block byte for byte.
- `attach --replace` keeps the kind of the span it replaces unless the call
  names one.
- `raki invariant add` records no span and has no such flag.
- `raki lineage --invariant ID --format json` and `--file PATH` print the
  kind of every span as `kind` (`"test"` or `"impl"`); the text rows end
  with ` kind=test` for a test span and are unchanged for an `impl` span.
- `raki check --coverage --verbose` prints one stderr line per span,
  `span-kind: ID FILE:A-B kind=test|impl`.

`raki check --coverage --require-test` makes the test a rule of the gate:

```text
raki check --coverage --strict --require-test --spec REQSPEC-PATH (--claim ID... | --all-claims)
```

Every selected claim whose coverage is `implemented` must have at least one
span of kind `test` among the spans of its implemented invariants. A claim
that has none is named on stderr
(`coverage: claim ID has no test span (invariants: ...)`), counts in
`claim_failures` (also the text footer's `claim_failures=M`), and the exit code is 1. Once a `test` span is attached
the same call exits 0. `--claim ID` selects that claim; `--all-claims`
selects every claim with status `accepted` or `proposed`. A selected claim
that is not `implemented` fails or passes by its coverage, as without the
flag. `--require-test` without `--spec` and a claim selector is a usage
error (exit 2). The JSON output gains the array `claims_without_test`
(claim ids, document order) as its last key. A run without the flag is
unchanged.

<!-- doc-test: fresh-dir -->
```sh
mkdir -p src tests .hueraki/store
cat > src/approval.rs <<'EOF'
fn approve() {}
EOF
cat > tests/approval.rs <<'EOF'
#[test]
fn approve_needs_two_owners() {}
EOF
cat > spec.reqspec <<'EOF'
module shop

person alice {
  email = "alice@example.com"
  display_name = "Alice"
  team = "owners"
}

priority P1 = 1

source note = markdown("note.md") lines 1..2

requirement two_owner_approval
  owner alice
  priority P1
  source note
{
  subject shop.approval
  must approval.owners == 2
}
EOF
raki invariant add --id REQ-INV-001 --claim claim_two_owner_approval --title "Approval needs two owners" --spec spec.reqspec   # exit 0
raki lineage attach --invariant REQ-INV-001 --file src/approval.rs --lines 1-1 --by alice@example.com   # exit 0
raki check --coverage --strict --require-test --spec spec.reqspec --claim claim_two_owner_approval   # exit 1
# stderr: coverage: claim claim_two_owner_approval has no test span (invariants: REQ-INV-001)
raki lineage attach --invariant REQ-INV-001 --file tests/approval.rs --lines 1-2 --by alice@example.com --span-kind test   # exit 0
raki check --coverage --strict --require-test --spec spec.reqspec --claim claim_two_owner_approval   # exit 0
raki check --coverage --require-test   # exit 2
raki lineage attach --invariant REQ-INV-001 --file src/approval.rs --lines 1-1 --by alice@example.com --span-kind docs   # exit 2
```

## Stored lineage blocks

`raki lineage attach` writes a lineage block with these lines, and the
store reader requires what attach always writes:

| Line | Required | Written by attach |
|---|---|---|
| `invariant-id`, `file`, `line-start`, `line-end` | yes | always |
| `attributed-by`, `date` | yes | always (`--by`, `--date` or today in UTC) |
| `symbol` | when the block has `anchor: symbol` | with `--symbol` |
| `anchor` | no; the only value is `symbol` | for a symbol-anchored span |
| `evidence` | no | with `--evidence` |
| `evidence-digest` | no | when the span could be read |
| `claim` | no | with `--claim` |
| `span-kind` | no; `test` or `impl` | with `--span-kind` |

A block that lacks a required line, has an `anchor` or `span-kind` value
that is not listed, or has `anchor: symbol` without `symbol`, makes the
store malformed: every command that opens the store exits 2 and names the
block's first problem on stderr. Nothing rewrites such a block; correct the
line in `store.txt`, or detach the span and attach it again.

## `raki lineage attach --remove`

```
raki lineage attach --remove --invariant STORE-ID --file FILE-PATH --lines A-B
                    [--symbol SYM] [--store DIR]
raki lineage attach --remove --invariant STORE-ID --file FILE-PATH --symbol SYM
                    [--store DIR]
```

| Flag | Meaning |
|---|---|
| `--invariant STORE-ID` | Required. The invariant the span belongs to. Spans of other invariants are never removed and never counted. |
| `--file FILE-PATH` | Required. Repo-relative path, normalized the same way as in `lineage attach`. |
| `--lines A-B` | `A-B` or a single `A`, with `1 <= A <= B`. Required for a line-range span. Without it, `--symbol` is required and the symbol-anchored span is removed (see below). |
| `--symbol SYM` | Optional with `--lines`. Picks the span whose stored symbol is exactly `SYM`. The flag needs a value: a `--symbol` that is the last argument is a usage error, exit 2, raised before the store is opened, so nothing is removed. |
| `--store DIR` | Optional. The spec store, default `./.hueraki/store`. |

Which span is removed:

- With `--symbol SYM`: the span of the invariant with that file, those lines
  and the stored symbol `SYM`.
- Without `--symbol`: the symbol is optional when file and lines pick one
  span. If the invariant has a span with that file and lines stored without a
  symbol, that span is removed. Otherwise, if exactly one span of the
  invariant has that file and lines, it is removed whatever its symbol, and
  the success line names the symbol:
  ``raki lineage attach --remove: — removed span src/lib.rs:18-121 (symbol `publishPendingVersion`)``.

Removing the last span of an `implemented` invariant demotes it to
`proposed` and prints a second line ending in `(last span removed)`.

When the flags do not pick one span, the command exits 1, writes nothing to
the store and says on stderr what is stored:

| Case | stderr |
|---|---|
| No span of the invariant has that file and lines | ``no lineage entry for `ID` matching FILE:A-B`` |
| `--symbol SYM` given, no span has `SYM`, another span has that file and lines | ``no lineage entry for `ID` matching FILE:A-B with symbol `SYM`; a span with that file and lines exists with symbol `OTHER` `` (or `with no symbol`; several spans are listed, separated by commas) |
| No `--symbol`, two or more spans with different symbols and none without one | ``` `ID` has 2 spans at FILE:A-B with symbols `S1`, `S2`; pass --symbol <sym> to pick one ``` |

Detach removes a span; it does not move one. After code has moved, use
`raki lineage attach --replace` with the new range: it stores the new span in
place of the stale one in one step, see
[Moving a span](#moving-a-span-attach---replace). Detach is for a span that
has no successor, and for picking the one to keep when `--replace` finds two
or more.

**Without `--lines`**: `--symbol SYM` removes the
[symbol-anchored span](#symbol-anchored-spans) of the invariant for that file
and symbol, whatever range it stores and also when the symbol no longer
resolves. The success line is
``raki lineage attach --remove: — removed span src/approval.rs (anchored on symbol `may_approve`)``,
followed by the `(last span removed)` line when it was the last span. The two
forms do not cross: `--lines` never removes a symbol-anchored span, and the
form without `--lines` never removes a line-range span. When there is no such
span the command exits 1, writes nothing and prints
``no symbol-anchored lineage entry for `ID` matching FILE with symbol `SYM` ``
(and, when a line-range span with that symbol exists, at which lines, with a
hint to pass `--lines`). With neither `--lines` nor `--symbol` it exits 2.

## Dates are UTC

When `raki lineage attach` is run without `--date`, the lineage entry is
stamped with the current UTC calendar date. This can differ from the local
date: at 03:00 local time in a UTC+4 zone the entry carries the previous day's
date. Pass `--date YYYY-MM-DD` to record another date. The same UTC date is
the "today" of the `raki backlog` staleness cutoff and the generation date in
`raki inbox --root`.

## CLI contract

`raki` has one contract and no flag that selects another: a
global flag that names a contract version is a usage error, exit 2, as any
unknown flag is.

Implementation: `usage_code`, `render_envelope`, `sides_json`,
`store_error_code` and `take_store_format` in
`crates/hueraki-cli/src/main.rs`. Process tests:
`crates/hueraki-cli/tests/contract.rs`.

```sh
raki check docs/examples/checkout.reqspec --format json   # exit 0
```

```json
{"schema":"raki.spec-report.v1","command":"check","status":"ok","summary":{"module":"checkout","people":2,"sources":4,"segments":4,"claims":6,"subjects_unbound":5,"spec_hash":"8212e4133fea8c36"},"items":[],"diagnostics":[]}
```

```sh
raki --bogus check docs/examples/checkout.reqspec   # exit 2
# stderr: raki: unknown flag `--bogus`
raki --help   # exit 0
# stdout: raki - HueRaki command-line interface
```

### The envelope

The eight spec commands print the envelope
`raki.spec-report.v1`, and so do the eight store commands listed under
[Store commands with `--format json`](#store-commands-with---format-json).
Key order is fixed as listed. All six fields are always present.

| Field | JSON type | Meaning |
|---|---|---|
| `schema` | string | Always `"raki.spec-report.v1"`. |
| `command` | string | The command: one of the eight spec command names, or one of the eight store command values. |
| `status` | string | One value of the command's closed set. For a spec command the set and its exit codes are those of [`status` values and exit codes](#status-values-and-exit-codes). |
| `summary` | object | Per command, and as its last field the version of what the command read: `spec_hash` (see [Store lock and versions](#store-lock-and-versions)). `{}` for every error status. |
| `items` | array of objects | Per command. `[]` for every error status. |
| `diagnostics` | array of objects | See [Diagnostics](#diagnostics). |

There is no top-level exit-code field: read the exit code of the process.
For the spec commands `summary` and `items` are described under
[`summary` and `items` per command](#summary-and-items-per-command); the
four enums below are printed by their snake_case names, claims and owners
are paired in `sides`
([Claim and owner pairs](#claim-and-owner-pairs-sides)), and the version
fields end `summary`
([Store lock and versions](#store-lock-and-versions)).

### Enum names

JSON prints a snake_case name for four enums, never the Rust `Debug` name.
Text output prints the `Debug` name (second column).

`lineage` `summary.node.kind` (`LineageNodeKind`):

| JSON | Text |
|---|---|
| `source_artifact` | `SourceArtifact` |
| `source_segment` | `SourceSegment` |
| `claim` | `Claim` |
| `assertion` | `Assertion` |
| `owner` | `Owner` |
| `conflict` | `Conflict` |
| `dataset` | `Dataset` |
| `column` | `Column` |
| `job` | `Job` |
| `oracle` | `Oracle` |

`lineage` `items[].relation` (`LineageRelation`):

| JSON | Text |
|---|---|
| `contains` | `Contains` |
| `provenance` | `Provenance` |
| `owns` | `Owns` |
| `derives_from` | `DerivesFrom` |
| `depends_on` | `DependsOn` |
| `consumes` | `Consumes` |
| `produces` | `Produces` |
| `conflicts_with` | `ConflictsWith` |
| `requires_decision` | `RequiresDecision` |

`drift --from A --to B` `items[].kind` (`DriftKind`):

| JSON | Text |
|---|---|
| `source_content_changed` | `SourceContentChanged` |
| `claim_assertions_changed` | `ClaimAssertionsChanged` |
| `claim_removed` | `ClaimRemoved` |
| `claim_added` | `ClaimAdded` |
| `oracle_coverage_lost` | `OracleCoverageLost` |

`drift --from A --to B` `items[].impacts[].kind` (`DriftImpactKind`):

| JSON | Text |
|---|---|
| `source_artifact` | `SourceArtifact` |
| `claim` | `Claim` |
| `assertion` | `Assertion` |
| `oracle` | `Oracle` |

```sh
raki lineage docs/examples/checkout.reqspec claim:claim_checkout_red_center_cta --format json   # exit 0
```

```json
{"schema":"raki.spec-report.v1","command":"lineage","status":"ok","summary":{"node":{"id":"claim:claim_checkout_red_center_cta","kind":"claim","label":"checkout_red_center_cta"},"upstream":["claim:claim_brand_primary_cta_color","conflict:conflict_equality_532b7ebf1d34e6bb","owner:alice@example.com","owner:bruna@example.com","source_artifact:artifact_brandbook","source_artifact:artifact_product_note","source_segment:segment_brandbook","source_segment:segment_product_note"],"downstream":["assertion:claim_brand_primary_cta_color::assertion_line_32","assertion:claim_checkout_api_contract::assertion_line_51","assertion:claim_checkout_api_contract::assertion_line_52","assertion:claim_checkout_red_center_cta::assertion_line_41","assertion:claim_checkout_red_center_cta::assertion_line_42","assertion:claim_conflict_has_owner_route::assertion_line_79","assertion:claim_current_claims_owner_lineage::assertion_line_61","assertion:claim_solver_unknown_not_success::assertion_line_70","claim:claim_brand_primary_cta_color","claim:claim_checkout_api_contract","claim:claim_conflict_has_owner_route","claim:claim_current_claims_owner_lineage","claim:claim_solver_unknown_not_success","conflict:conflict_equality_532b7ebf1d34e6bb","owner:alice@example.com","owner:bruna@example.com"],"invariants":[],"spans":[],"spec_hash":"8212e4133fea8c36"},"items":[{"from":"owner:alice@example.com","to":"claim:claim_checkout_red_center_cta","relation":"owns"},{"from":"source_artifact:artifact_product_note","to":"claim:claim_checkout_red_center_cta","relation":"provenance"},{"from":"source_segment:segment_product_note","to":"claim:claim_checkout_red_center_cta","relation":"provenance"},{"from":"claim:claim_checkout_red_center_cta","to":"assertion:claim_checkout_red_center_cta::assertion_line_41","relation":"contains"},{"from":"claim:claim_checkout_red_center_cta","to":"assertion:claim_checkout_red_center_cta::assertion_line_42","relation":"contains"},{"from":"claim:claim_checkout_red_center_cta","to":"conflict:conflict_equality_532b7ebf1d34e6bb","relation":"conflicts_with"}],"diagnostics":[]}
```

```sh
raki drift --from docs/examples/checkout.reqspec --to docs/examples/checkout-next.reqspec --format json   # exit 1
```

```json
{"schema":"raki.spec-report.v1","command":"drift","status":"drift","summary":{"drift_events":1,"sources_verified":0,"sources_unpinned":2,"previous_spec_hash":"8212e4133fea8c36","spec_hash":"68f1855a9478d4d4"},"items":[{"id":"drift_4c116e4c41af7c16","kind":"claim_assertions_changed","sides":[{"claim":"claim_checkout_red_center_cta","owner":"alice@example.com"}],"impacts":[{"kind":"claim","id":"claim_checkout_red_center_cta"},{"kind":"assertion","id":"claim_checkout_red_center_cta::assertion_line_41"},{"kind":"assertion","id":"claim_checkout_red_center_cta::assertion_line_42"}],"explanation":"claim claim_checkout_red_center_cta changed without explicit resolution: assertions"}],"diagnostics":[]}
```

### Claim and owner pairs: `sides`

Every item that relates claims to owners carries them as one array,
`sides`, and no item of a spec command has an `owners` key. A claim and its
owner are one object, so index `i` of one array never has to be matched with
index `i` of another:

| Field | JSON type | Meaning |
|---|---|---|
| `sides` | array of objects | One object per claim, sorted by claim id, then by owner email. A claim id is in one side, unless the spec declares that claim name twice with two owners: then it is in one side per owner. |
| `sides[].claim` | string | The claim id. |
| `sides[].owner` | string | Email of the owner the spec declares for that claim. |

The keys of a side are always `claim`, then `owner`. An owner of two claims
is in two sides. For `drift --from A --to B`, a claim both baselines declare has the owner of the current one.

| Command | Item |
|---|---|
| `conflicts` | One side per claim of the conflict. Keys: `id`, `kind`, `sides`, `assertions`, `explanation`. |
| `propose` | `sides` is the last key, for both outcomes: one side per claim of the conflict, the candidate's claims included. |
| `inbox` | `sides` after `kind` in the `type: conflict` items: one side per claim of the conflict. |
| `drift --from A --to B` | One side per impacted claim (`impacts[].kind` = `claim`) whose owner the current baseline declares, or else the previous one (a removed claim). |

`check`, `lineage` and `rank` have no such item. An item of `show` is one claim, and its `owner` is the email of that claim's owner.
Text output has no `sides`. For an
escalated conflict the owners a decision is required from are the owners of
its sides.

```sh
raki conflicts docs/examples/checkout.reqspec --format json   # exit 1
```

```json
{"schema":"raki.spec-report.v1","command":"conflicts","status":"conflicts","summary":{"solver_status":"unsat","constraints":8,"conflicts":1,"unsat_core":["claim_brand_primary_cta_color::assertion_line_32","claim_checkout_red_center_cta::assertion_line_41"],"solver_diagnostics":["unsupported operator DerivesFrom for claim_current_claims_owner_lineage::assertion_line_61","unsupported operator Always for claim_conflict_has_owner_route::assertion_line_79"],"spec_hash":"8212e4133fea8c36"},"items":[{"id":"conflict_equality_532b7ebf1d34e6bb","kind":"hard_contradiction","sides":[{"claim":"claim_brand_primary_cta_color","owner":"bruna@example.com"},{"claim":"claim_checkout_red_center_cta","owner":"alice@example.com"}],"assertions":["claim_brand_primary_cta_color::assertion_line_32","claim_checkout_red_center_cta::assertion_line_41"],"explanation":"claim_brand_primary_cta_color::assertion_line_32 requires b.color Equals design_ui.Color.brand_green_600, while claim_checkout_red_center_cta::assertion_line_41 requires design_ui.color Equals design_ui.Color.red_600"}],"diagnostics":[]}
```

```sh
raki inbox docs/examples/checkout.reqspec alice@example.com --format json   # exit 0
# stdout: {"type":"conflict","id":"conflict_equality_532b7ebf1d34e6bb","kind":"hard_contradiction","sides":[{"claim":"claim_brand_primary_cta_color","owner":"bruna@example.com"},{"claim":"claim_checkout_red_center_cta","owner":"alice@example.com"}],"assertions":[
raki drift --from docs/examples/checkout.reqspec --to docs/examples/checkout-next.reqspec --format json   # exit 1
# stdout: "kind":"claim_assertions_changed","sides":[{"claim":"claim_checkout_red_center_cta","owner":"alice@example.com"}],"impacts":[
```

`propose`, with the candidate of [Examples](#examples) on standard input:

```sh
raki propose docs/examples/checkout.reqspec --claims - --format json <<'EOF'   # exit 1
requirement checkout_blue_cta
  owner alice
  priority P2
  source product_note
{
  subject checkout.primary_cta
  must design_ui.color == design_ui.Color.blue_500
}
EOF
# stdout: "basis":"higher_priority","sides":[{"claim":"claim_brand_primary_cta_color","owner":"bruna@example.com"},{"claim":"claim_checkout_blue_cta","owner":"alice@example.com"}]}
# stdout: "basis":"higher_priority","sides":[{"claim":"claim_checkout_blue_cta","owner":"alice@example.com"},{"claim":"claim_checkout_red_center_cta","owner":"alice@example.com"}]}
```

Implementation: `sides_json` in `crates/hueraki-cli/src/main.rs`. Process
test: `claim_contract_conflict_sides_pair_claim_with_owner_*` in
`crates/hueraki-cli/tests/contract.rs`.

### Exit codes

| Code | Meaning |
|---|---|
| `0` | **ok**: the command ran and found nothing that fails it. |
| `1` | **findings**: the command ran and the report is not clean: a conflict, a coverage failure, drift, a flagged source, a spec that does not parse, a failed gate, a node that is not there. Also: the solver could not decide (`status` `unknown`, in `conflicts` and in the read-only `propose`). The JSON `status` says which. |
| `2` | **raki error**: the command did not produce a report, or declined to do what was asked. Nothing was written. The reason is the error `status` and `diagnostics[].kind` ([Diagnostics](#diagnostics)): `usage_error` (an unknown command, subcommand or flag, a flag without its value or given twice, a missing or extra argument, an invalid value, flags that exclude each other, a `--by` that is not an email address), `malformed_input` (the spec store, a `--spec`, a fixture, a proposal or a drift file does not parse), `missing_input` (a file, a directory, an explicit `--store DIR` or `--from DIR`, a proposal or a claim id that the call names is not there; for `check --coverage` also the default `./.hueraki/store`, [ADR-0013](../adr/0013-non-vacuous-closure-and-pinned-sources.md)), `io_error` (another read or write failure, a stdout write error other than a closed pipe included), `busy` (the store is locked by a running command), `hash_mismatch` (`--expect-hash` did not match; see [Store lock and versions](#store-lock-and-versions)), `not_permitted` (`approve` or `apply` in a proposal state that does not permit it) and `refused` (below). |

These three are the only result codes, in every command ([ADR-0031](../adr/0031-public-surface-and-contract-v1.md) section
2). There is no code for "the solver could not decide" and none for a class
of error: a gate reads the exit code for the band and the JSON `status` for
the reason. A process whose stdout was closed by the reader ends with `141`;
that is not a result of the command, see
[Errors / exit codes](#errors--exit-codes).

In text mode an exit 2 prints nothing on stdout and a
`raki <command>: <message>` line on stderr. With a valid `--format json`
stdout is the one error envelope line and stderr has the same line as in
text mode.

`refused` covers: `check --coverage` on a store that holds no invariant, with or without `--require-nonempty`, and `check --coverage --all-claims` on a spec that declares no claim, a `port` or `drift` upstream that is not a codebase, the `drift` upstream mismatch, `drift --require-pinned` over an unpinned source, a store command that declines (an id that is taken; an invariant that is not in the store, for `invariant remove`, `invariant rename` and `invariant defer` without `--claim`; an invariant status that forbids the change; an ambiguous `--replace`) and the `supersede` checks that read the documents (doc-type or scope mismatch). A missing invariant, span or symbol is not `refused` for `lineage attach` and `lineage attach --remove`: they answer it with status `not_found` and exit 1, and write nothing.

Details:

- **A flag given twice.** The single-value flags of `check --coverage`
  (`--store`, `--spec`, `--upstream`, `--format`), `lineage --invariant|--file`,
  `lineage attach`, `lineage attach --remove`, `port`, `invariant promote`, `invariant list --candidates`,
  `invariant list`, `invariant add|defer|remove|rename` and `drift`,
  `--claims` and `--max-priority` of `propose`,
  `--claim` of `show`, and `--format` of the eight spec commands. Stderr reads
  `FLAG given more than once`; nothing is read or written. `--claim` and
  `--callers` of `check --coverage` are repeatable.
- **`--by`.** `lineage attach` and `invariant defer` accept what
  `OwnerRef::new` of hueraki-core accepts: exactly one `@`, a non-empty local
  part, a domain that contains a dot and neither starts nor ends with one,
  and no surrounding whitespace.
- **The default store.** Without `--store` a missing `./.hueraki/store` still
  reads as an empty store in `invariant list`, `lineage --invariant|--file`
  and `invariant list --candidates`, and the commands that write the store still create
  the directory they are given.
- **The coverage gate.** `check --coverage` does not pass on
  nothing: a store directory that does not exist is exit 2 also when it is
  the default one; a store that opens and holds no invariant is exit 2, with
  or without `--require-nonempty` (the flag is accepted and only changes the
  message); `--spec S --all-claims` on a spec that parses
  and declares no claim is exit 2. In all three cases stderr names the store
  or the spec; stdout is empty in table mode and the error envelope in JSON
  mode (`missing_input` for the directory, `refused` for the other two).
- **An unknown command** prints `raki NAME: unknown command` and a pointer to
  `raki help` on stderr; the help text is not printed on stdout.
- **An extra argument.** `check`, `conflicts`
  (one positional argument, the ReqSpec path), `inbox` and
  `lineage REQSPEC-PATH NODE-ID` (two) refuse the first argument after the
  ones they take, as `propose` does: stderr reads
  ``raki COMMAND: unexpected argument `ARG` ``, the exit code is 2 and
  nothing is read. Stdout is empty in text mode; with `--format json` it is
  the envelope with status `usage_error`.
- **Help.** `raki --help` and `raki -h` print the text of `raki help` on
  stdout and exit 0. `raki init --help` (and `-h`) prints the same text,
  exits 0 and creates no file or directory; any other flag of `init` is a
  usage error. `raki intent --help`
  and `raki source --help` (and `-h`) print the text of `raki help` and exit 0.

<!-- doc-test: fresh-dir -->
```sh
raki check --coverage --bogus   # exit 2
# stderr: raki check: unknown flag `--bogus`
raki bogus   # exit 2
# stderr: raki bogus: unknown command
raki check spec.reqspec extra   # exit 2
# stderr: raki check: unexpected argument `extra`
raki lineage attach --invariant X --file F --lines 1-2 --by someone   # exit 2
# stderr: raki lineage attach: --by must be an email address, got `someone`
raki check --coverage --store A --store B   # exit 2
# stderr: raki check: --store given more than once
raki check --coverage --store /nonexistent/raki-store   # exit 2
# stderr: raki check: --store /nonexistent/raki-store: not a directory
raki check --coverage   # exit 2
# stderr: raki check: store .hueraki/store: not a directory
mkdir -p .hueraki/store
raki check --coverage   # exit 2
# stderr: raki check: the store at .hueraki/store holds no invariants (total=0)
raki check --coverage --require-nonempty   # exit 2
```

### JSON shapes outside the envelope

`check --coverage --format json`, `drift --format json`, `ingest`, `backlog`,
`drift --from A --to B [--gate]` over two ingest outputs, `supersede` and `inbox --root` print, for a
successful run, the
shapes of [Other commands with `--format json`](#other-commands-with---format-json),
not the envelope. Their errors follow the table above: on exit 2 they
print the error envelope of [Diagnostics](#diagnostics). None of them prints a version, except `supersede`, whose JSON has the
key `version`.

### Store commands with `--format json`

Eight commands that read or write the spec store accept
`--format json|text`. `text` is the default. `json` prints exactly one line
on stdout, the envelope, and the exit code is the one text mode gives for
the same arguments.

`status` is one of:

| `status` | Exit code | Meaning |
|---|---|---|
| `ok` | 0 | Done. |
| `not_found` | 1 | The invariant, span or symbol the command names is not there. |
| `invalid_input` | 1 | A candidate draft or the spec for `--claim` does not parse, or the spec has no such claim. |
| `usage_error` | 2 | A usage error. Printed only when `--format json` itself was valid: a `--format` that is repeated, has no value or has another value exits 2 with an empty stdout. |
| `malformed_input` | 2 | The spec store does not parse. |
| `missing_input` | 2 | An input is not there or cannot be read: an explicit `--store` or `--from` that is not a directory, a missing candidate draft or `graph.json`, a draft that `invariant list --candidates` cannot read, the spec for `--claim`, an upstream path that does not exist. |
| `io_error` | 2 | A file or the spec store cannot be read or written. |
| `busy` | 2 | Another running command holds the store lock. Nothing was written; try again. |
| `hash_mismatch` | 2 | `--expect-hash` named another version than the store has. Nothing was written; read again. |
| `refused` | 2 | The command checked and declined: an id that is taken, an invariant status that forbids the change, an ambiguous `--replace`, an upstream that is not a codebase. |

`busy` and `hash_mismatch` are those of [Store lock and versions](#store-lock-and-versions)
and occur in the four commands that write the store: `port`, `invariant promote`,
`lineage attach` and `lineage attach --remove`.

For every status but `ok`, `summary` is `{}` and `items` is `[]`.
`diagnostics` holds one object per line the run wrote to stderr, in order
(the line is its `message`; see [Diagnostics](#diagnostics)): the error
message and usage line of a failed run, the warnings and advisories of a
successful one (for example the broken-target warning of `lineage attach`).
Stderr itself is unchanged.

The `command` value, `summary` and `items` per command. A field documented
as "string or null" is `null` where text mode prints `-` or nothing. In every
command but `invariant list --candidates` the last field of `summary` is `store_hash`
(string, 16 hex digits): the version of the store the command read, or, for
the four commands that write it, of the store after the command.

| Command | `command` | `summary` | `items` (one per ...) |
|---|---|---|---|
| `port` | `port` | `candidates`, `files_scanned` (numbers), `upstream`, `port_dir` (strings: the paths of the text line), `store_hash` | candidate, sorted by id: `id`, `seam`, `kind`, `detection` (strings), `confidence` (number), `upstream_ref` (string) |
| `invariant promote` | `promote` | `candidate`, `invariant` (ids), `outcome` (`inserted` or `noop`), `invariant_status` (`proposed`), `claim` (string or null), `store` (path), `source_graph_hash` (string), `store_hash` | `[]` |
| `invariant list --candidates` | `candidates-list` | `from` (path), `candidates` (number) | candidate, as for `port` |
| `invariant list` | `invariants-list` | `store` (path), `status_filter` (string or null), `invariants` (number), `store_hash` | invariant, sorted by id: `id`, `status` (strings), `lineage` (number of spans), `claim` (string or null) |
| `lineage --invariant ID` | `lineage-invariant` | `invariant` (id), `store` (path), `matches` (number), `store_hash` | span: `invariant`, `file` (strings), `line_start`, `line_end` (numbers; for a symbol-anchored span the range its symbol resolves to now), `symbol`, `evidence` (string or null), `anchor` (`lines` or `symbol`), `stale` (boolean: true where text prints `(stale: broken target)`), `kind` (`test` or `impl`) |
| `lineage --file PATH` | `lineage-file` | `file` (path), `store` (path), `matches` (number), `store_hash` | span, as for `lineage --invariant` |
| `lineage attach` | `lineage-attach` | `invariant`, `file` (strings), `line_start`, `line_end` (numbers), `anchor` (`lines` or `symbol`), `symbol` (string or null), `kind` (`test` or `impl`), `action` (`appended`, `refreshed` or `replaced`), `replaced` (`{"line_start", "line_end"}` of the span `--replace` removed, or null), `status_change` (`{"from", "to"}` or null), `store` (path), `store_hash` | `[]` |
| `lineage attach --remove` | `lineage-detach` | `invariant`, `file` (strings), `line_start`, `line_end` (numbers; null for a symbol-anchored span), `anchor` (`lines` or `symbol`), `symbol` (string or null: the stored symbol of the removed span), `status_change` (`{"from", "to"}` or null), `store` (path), `store_hash` | `[]` |
| `invariant add` | `invariant-add` | `invariant` (id), `invariant_status` (`proposed`), `claim` (id), `store` (path), `store_hash` | `[]` |

`invariant add` is a ninth command with `--format json|text`
([ADR-0034](../adr/0034-mcp-link-tools-and-coverage.md)). Its statuses are
those of the table above; `busy` and `hash_mismatch` occur in it too. With
`--idempotency-key`, `invariant add` and `lineage attach` have one more
status, `not_permitted` (exit 2): the key is recorded for another call. See
[Keys of `invariant add` and `lineage attach`](#keys-of-invariant-add-and-lineage-attach).

The walkthrough of [Claim link](#claim-link) with `--format json`. The
`# stdout:` lines are parts of the one JSON line each command prints.

<!-- doc-test: fresh-dir -->
```sh
mkdir -p upstream/src src
cat > upstream/src/lib.rs <<'EOF'
//! REQ-AUTH-001 - tokens must be validated before use
pub fn validate_token(_t: &str) -> bool { true }
EOF
cp upstream/src/lib.rs src/lib.rs

raki port --upstream upstream --target . --format json   # exit 0
# stdout: {"schema":"raki.spec-report.v1","command":"port","status":"ok","summary":{"candidates":3,"files_scanned":1,"upstream":"upstream","port_dir":"./.hueraki/port","store_hash":"
raki invariant list --candidates --format json   # exit 0
# stdout: {"schema":"raki.spec-report.v1","command":"candidates-list","status":"ok","summary":{"from":".hueraki/port","candidates":3},"items":[{"id":"INV-CAND-
# stdout: "seam":"resource","kind":"feature-presence","detection":"tag","confidence":3,"upstream_ref":"src/lib.rs:1"}
CAND=$(raki invariant list --candidates | head -n 1 | cut -d' ' -f1)

raki invariant promote --candidate "$CAND" --id REQ-INV-001 --format json   # exit 0
# stdout: {"schema":"raki.spec-report.v1","command":"promote","status":"ok","summary":{"candidate":"INV-CAND-
# stdout: "invariant":"REQ-INV-001","outcome":"inserted","invariant_status":"proposed","claim":null,"store":".hueraki/store","source_graph_hash":"
# stdout: ,"store_hash":"
raki lineage attach --invariant REQ-INV-001 --file src/lib.rs \
  --lines 1-2 --by dev@example.com --format json   # exit 0
# stdout: {"schema":"raki.spec-report.v1","command":"lineage-attach","status":"ok","summary":{"invariant":"REQ-INV-001","file":"src/lib.rs","line_start":1,"line_end":2,"anchor":"lines","symbol":null,"kind":"impl","action":"appended","replaced":null,"status_change":{"from":"proposed","to":"implemented"},"store":".hueraki/store","store_hash":"
raki lineage --invariant REQ-INV-001 --format json   # exit 0
# stdout: {"schema":"raki.spec-report.v1","command":"lineage-invariant","status":"ok","summary":{"invariant":"REQ-INV-001","store":".hueraki/store","matches":1,"store_hash":"
# stdout: "items":[{"invariant":"REQ-INV-001","file":"src/lib.rs","line_start":1,"line_end":2,"symbol":null,"evidence":null,"anchor":"lines","stale":false,"kind":"impl"}],"diagnostics":[]}
raki lineage --file src/lib.rs --format json   # exit 0
# stdout: {"schema":"raki.spec-report.v1","command":"lineage-file","status":"ok","summary":{"file":"src/lib.rs","store":".hueraki/store","matches":1,"store_hash":"
# stdout: "items":[{"invariant":"REQ-INV-001","file":"src/lib.rs","line_start":1,"line_end":2,"symbol":null,"evidence":null,"anchor":"lines","stale":false,"kind":"impl"}],"diagnostics":[]}
raki invariant list --format json   # exit 0
# stdout: {"schema":"raki.spec-report.v1","command":"invariants-list","status":"ok","summary":{"store":".hueraki/store","status_filter":null,"invariants":1,"store_hash":"
# stdout: "items":[{"id":"REQ-INV-001","status":"implemented","lineage":1,"claim":null}],"diagnostics":[]}
raki check --coverage --format json   # exit 0
# stdout: {"total":1,"failures":0,"entries":[{"id":"REQ-INV-001","status":"ok","reason":"covered","spans":[{"file":"src/lib.rs","line_start":1,"line_end":2,"state":"ok"}]}],"span_states":{"ok":1,"changed":0,"out-of-range":0,"broken":0},"strict":false}

raki lineage attach --invariant REQ-INV-404 --file src/lib.rs \
  --lines 1-2 --by dev@example.com --format json   # exit 1
# stdout: {"schema":"raki.spec-report.v1","command":"lineage-attach","status":"not_found","summary":{},"items":[],"diagnostics":[{"kind":"not_found","file":null,"line":null,"severity":"error","message":"raki lineage attach: unknown invariant `REQ-INV-404`; add it with `raki invariant add` first (or with `raki invariant promote` for a port candidate)"}]}
# stderr: raki lineage attach: unknown invariant `REQ-INV-404`; add it with `raki invariant add` first (or with `raki invariant promote` for a port candidate)
raki invariant list --store no-such-dir --format json   # exit 2
# stdout: {"schema":"raki.spec-report.v1","command":"invariants-list","status":"missing_input","summary":{},"items":[],"diagnostics":[{"kind":"not_found","file":null,"line":null,"severity":"error","message":"raki invariant list: --store no-such-dir: not a directory"}]}
raki lineage attach --remove --invariant REQ-INV-001 --file src/lib.rs \
  --lines 1-2 --format json   # exit 0
# stdout: {"schema":"raki.spec-report.v1","command":"lineage-detach","status":"ok","summary":{"invariant":"REQ-INV-001","file":"src/lib.rs","line_start":1,"line_end":2,"anchor":"lines","symbol":null,"status_change":{"from":"implemented","to":"proposed"},"store":".hueraki/store","store_hash":"
```

## Store lock and versions

[ADR-0012](../adr/0012-store-write-lock-and-expect-version.md). Two `raki` commands that write one spec store at the same time
used to lose one of the two writes. Now a command that writes the store
holds a lock while it does, every JSON read prints a
version, and a write can be made conditional on that version.

### The lock

The eight commands that save the store take the lock before they open it and
release it after the save: `port`, `invariant promote`, `invariant add`,
`invariant defer`, `invariant remove`, `invariant rename`, `lineage attach`
and `lineage attach --remove`. The read commands take no lock.

`propose --record`, `approve` and `apply` take the same lock while they
write proposal files, and `apply` holds it while it writes the spec, see
[Proposals](#proposals).

The lock is the file `store.lock` in the store directory
(`.hueraki/store/store.lock`). It is created only if it does not exist and
holds three lines:

```text
pid: 4242
started: 1796578800
holder: raki lineage attach
```

A command that finds the lock held by a running command does not wait. It
exits **2**, writes nothing, and names the lock file and the holder on
stderr:

```text
raki invariant promote: .hueraki/store/store.lock is held by pid 4242 (raki lineage attach); nothing was written, try again
```

The lock is released on every way out of the command, so no command leaves
`store.lock` behind. A killed command does. Its lock is stale, and the next
write command removes it, reports that on stderr and goes on:

```text
raki invariant rename: recovered the stale lock .hueraki/store/store.lock: holder pid 4242 is not running
```

A lock is stale when its pid is not a running process (checked through
`/proc`, on Linux), when its `started` time is more than 600 seconds ago, or
when it names no pid and the file is older than 10 seconds. `store.lock` is
a run-time file: do not commit it.

A store directory that cannot hold the lock file (a read-only directory) is
a store IO error: exit 2.

### Versions

A version is the FNV-1a 64-bit hash of a file's bytes, as 16 lowercase hex
digits. The store version is the hash of `store.txt`; a missing store and a
0-byte `store.txt` have the version of zero bytes, `cbf29ce484222325`. The
spec version is the hash of the ReqSpec (or `--fixture`) file. Equal bytes
give equal versions; the version says that something changed, not what or when.

With `--format json` the version is the last field of
the envelope `summary`. Text output carries none.

| JSON read | Version |
|---|---|
| `check`, `conflicts`, `propose`, `inbox`, `lineage REQSPEC-PATH NODE-ID`, `rank`, `show` | `summary.spec_hash` |
| `drift --from A --to B` (two spec files) | `summary.previous_spec_hash` and `summary.spec_hash` (the current file) |
| `invariant list`, `lineage --invariant`, `lineage --file` | `summary.store_hash` |
| `port`, `invariant promote`, `invariant add`, `lineage attach`, `lineage attach --remove` (status `ok`) | `summary.store_hash`: the store after the command |
| `invariant list --candidates` | none (it reads port drafts) |
| `supersede --format json` | `version`: the version of the plan |
| `check --coverage`, `drift --upstream`, `ingest`, `backlog`, `drift --from A --to B [--gate]` over two ingest outputs, `inbox --root` | none |

An envelope with an error status has an empty `summary` and no version.
`lineage REQSPEC-PATH NODE-ID --store DIR` prints `spec_hash` only.
`invariant defer|remove|rename` have no JSON output (and `invariant add` prints text without `--format json`); read the version
after them with `invariant list --format json`. `invariant rename` rejects an empty `--to` before it opens the store.

### `--expect-hash V`

The eight write commands accept `--expect-hash V`.
With the lock held and the store opened, and before anything is changed,
the command compares `V` with the store version. If they are equal it does
what it does without the flag. If they differ it exits **2**, writes
nothing and names both versions on stderr. `--expect-hash` without a
value, or given twice, is a usage error (exit 2).

`apply` accepts `--expect-hash V` too. There `V` is compared with the
version of the spec file that `apply` is about to write, see
[Proposals](#proposals).

<!-- doc-test: fresh-dir -->
```sh
raki invariant list --format json   # exit 0
# stdout: "summary":{"store":".hueraki/store","status_filter":null,"invariants":0,"store_hash":"cbf29ce484222325"}
raki invariant remove --id REQ-INV-001 --expect-hash 0000000000000000   # exit 2
# stderr: raki invariant remove: --expect-hash 0000000000000000 does not match the store version cbf29ce484222325; nothing was written, read again
raki invariant remove --id REQ-INV-001 --expect-hash cbf29ce484222325   # exit 2
# stderr: raki invariant remove: unknown invariant REQ-INV-001
raki invariant remove --id REQ-INV-001 --expect-hash   # exit 2
# stderr: raki invariant remove: --expect-hash requires a value
raki lineage attach --remove --invariant X --file F --lines 1-2 --expect-hash 00 --format json   # exit 2
# stdout: {"schema":"raki.spec-report.v1","command":"lineage-detach","status":"hash_mismatch","summary":{},"items":[],"diagnostics":[{"kind":"hash_mismatch","file":null,"line":null,"severity":"error","message":"raki lineage attach --remove: --expect-hash 00 does not match the store version cbf29ce484222325; nothing was written, read again"}]}
```

Under `--format json` the two refusals are the statuses
`busy` and `hash_mismatch` of
[Store commands with `--format json`](#store-commands-with---format-json).
Both exit 2: a store that a command could not write is never reported
as a result (0 or 1).

### `raki supersede`

`supersede` edits several documents, and does so all-or-nothing.

- **Lock.** A run that is not `--dry-run` holds `ROOT/.raki-supersede.lock`
  from before it reads the corpus until the last document is in place, with
  the rules of the store lock: exit 2 at once when a running `supersede`
  holds it, and a stale lock is recovered.
- **Journal.** Before the first document is replaced, the new text of every
  document `NAME.md` of the plan is written to `NAME.raki-supersede.tmp` and
  its current bytes to `NAME.raki-supersede.bak`, and
  `ROOT/.raki-supersede.journal` lists the documents. When a write or a
  rename fails, every document is put back from its backup, the temp files,
  backups and journal are removed, and the command exits 2 with
  `nothing was changed` on stderr.
- **Interrupted run.** A run that was killed leaves the journal. The next
  `raki supersede` on that root (a `--dry-run` too) first restores the
  documents from their backups, or removes the backups when every document
  was already in place, says so on stderr, and then goes on.
- **Version.** `--format json` has a last key `version`: the hash over the
  documents the plan would edit (path and current bytes of each).
  `--expect-hash V` exits 2 and edits nothing when the plan has another
  version, so `--dry-run --format json`, review, then
  `--expect-hash V` applies exactly the plan that was reviewed.

Exit codes of `supersede`: 0 = rewritten (or a dry-run plan with edits),
1 = nothing to do, 2 = an error: a validation error (`refused`), a usage
error, an id that is not in the corpus (`missing_input`), an IO failure
(every document is as it was), a locked root (`busy`) or an
`--expect-hash` that did not match (`hash_mismatch`).

Implementation: `StoreLock`, `content_version` and `Store::open_with_version`
in `crates/hueraki-spec/src/lib.rs`; `open_store_for_write`, `process_exit`
and `supersede_apply_plan_with` in `crates/hueraki-cli/src/main.rs`. Process
tests: inline in `crates/hueraki-cli/src/main.rs` (for example
`supersede_holds_a_root_lock_and_fails_fast_when_it_is_held`).

## Pinned sources

A `markdown(...)` source names a file and a line range. Without anything
else `raki` never opens that file: the content hash of the source is a hash
of its declaration line, and an edit of the cited document changes nothing
`raki` reports. A `hash` clause pins the source to the content it cites
:

```text
source NAME = markdown("PATH") lines A..B hash "DIGEST"
```

`DIGEST` is 16 lowercase hex digits: FNV-1a 64 over the raw bytes of lines
`A..B` (1-based, inclusive, line terminators included). It is the evidence
digest of a lineage span. `raki source hash` prints it:

```
raki source hash FILE --lines A..B
```

| Exit | When |
|---|---|
| 0 | The digest and a newline are on stdout. |
| 2 | A usage error: no file, no `--lines`, an unknown flag, or a range that is not `A..B` with `1 <= A <= B`. Malformed input: the range is not in the file (`B` is past its last line). Missing input: the file is missing, not a regular file or cannot be read. |

On every error stdout is empty and stderr has one `raki source hash:` line.
`FILE` is read where it is, relative to the working directory.

### What `drift --from A --to B` does with a pin

`raki drift --from PREVIOUS-PATH --to CURRENT-PATH` reads, for every pinned
markdown source of `CURRENT-PATH`, the cited lines of the cited file and
compares their digest with the pin.

| Pinned source of the current spec | Result |
|---|---|
| The cited lines hash to the pin | Nothing reported; counted in `sources_verified`. |
| The cited lines hash to something else | A drift event of kind `SourceContentChanged` whose `impacts` hold the source artifact and every claim that cites it, routed to the owners of those claims; `explanation` names the alias, the path, the lines and both digests. Status `drift`, exit 1, also when the two spec files are the same. Counted in `sources_verified`. |
| The file is missing, is not a regular file, lies outside the source root, cannot be read, or the line range is not in it | No drift report. One line per such source on stderr, `raki drift: source NAME: REASON`. Status `missing_input`, exit 2. A file outside the source root is not opened. |

Unpinned sources are compared as before, by their declaration, and no file
is looked for. A spec without a `hash` clause, run without the two flags
below, also prints the line of the two counts; in JSON mode the
two counts are in `summary`. `pdf`, `openapi` and `code` sources are
neither read nor counted.

Moving a pin is a change of the declaration: against a previous spec with
the old pin it is reported as `SourceContentChanged`, like any other change
of a source declaration.

| Flag | Effect |
|---|---|
| `--source-root DIR` | The source root. Not a directory: exit 2. Without a value, given twice, or as `--source-root=DIR`: exit 2. |
| `--require-pinned` | Exit 2 (status `refused`) when the current spec has a markdown source without a `hash` clause; stderr names each one. No file is read. |

**The source root.** A relative `PATH` resolves against the source root: the
directory given with `--source-root`; else the nearest ancestor of the
directory of the `CURRENT-PATH` file (that directory included) that contains
`.hueraki/`; else the working directory. Every file read must lie under the
source root after symbolic links are resolved, an absolute `PATH` too. With
a `.hueraki/` directory at the repository root the result is the same from
every working directory.

**A verified `ok`.** `summary.sources_verified` is the number of pinned
sources that were read and compared, `summary.sources_unpinned` the number
of markdown sources without a pin. A consumer that needs every source
checked passes `--require-pinned`, or reads `sources_unpinned` as 0 and
`sources_verified` as greater than 0. Text mode prints
`sources_verified=N sources_unpinned=M` as its second line on every run,
also for a spec with no pinned source and no flag.

<!-- doc-test: fresh-dir -->
```sh
mkdir -p .hueraki docs
cat > docs/checkout.md <<'EOF'
# Checkout

The primary action is red.
It sits in the centre.
EOF
cat > spec.reqspec <<'EOF'
module shop
person alice {
  email = "alice@example.com"
}
priority P0 = 0
source note = markdown("docs/checkout.md") lines 3..4 hash "34ee3688bd67ae6c"
requirement red_cta
  owner alice
  priority P0
  source note
{
  subject checkout.cta
  must design_ui.color == red
}
EOF

raki source hash docs/checkout.md --lines 3..4   # exit 0
# stdout: 34ee3688bd67ae6c
raki drift --from spec.reqspec --to spec.reqspec   # exit 0
# stdout: sources_verified=1 sources_unpinned=0
raki drift --from spec.reqspec --to spec.reqspec --require-pinned   # exit 0

cat > docs/checkout.md <<'EOF'
# Checkout

The primary action is blue.
It sits in the centre.
EOF
raki drift --from spec.reqspec --to spec.reqspec   # exit 1
# stdout: source note (docs/checkout.md lines 3..4) no longer matches its pin: the cited lines hash to 092b7ff3cc82eaa1, the spec pins 34ee3688bd67ae6c
raki source hash docs/checkout.md --lines 3..9   # exit 2
raki drift --from spec.reqspec --to spec.reqspec --source-root docs   # exit 2
# stderr: raki drift: source note: docs/checkout.md is missing under the source root
raki drift --from "$RAKI_REPO/docs/examples/checkout.reqspec" \
  --to "$RAKI_REPO/docs/examples/checkout.reqspec" --require-pinned   # exit 2
# stderr: raki drift: --require-pinned: source product_note (docs/checkout.md lines 42..49) has no hash clause
```

## Proposals

`raki propose --record`, `raki approve` and `raki apply` are the write path
of a spec that raki owns. A candidate is checked and
stored as a pending proposal, a separate step records who approved it, and
only then is the spec written: by raki, under the store lock, and only while
the spec still has the version that was checked.

```
raki propose REQSPEC-PATH --claims FILE|- --record [--max-priority LABEL] [--supersede CLAIM-ID]... [--overlay-spec FILE] [--into public|overlay] [--store DIR] [--idempotency-key KEY] [--format json|text]
raki approve --proposal PROPOSAL-ID --by WHO [--resolve CONFLICT-ID=CLAIM-ID]... [--retire CLAIM-ID]... [--allow-priority LABEL] [--store DIR] [--idempotency-key KEY] [--format json|text]
raki apply   --proposal PROPOSAL-ID (--token TOKEN | --token-stdin) [--expect-hash V] [--store DIR] [--idempotency-key KEY] [--format json|text]
```

| Flag | Meaning |
|---|---|
| `--record` | `propose`: store the result as a pending proposal. Without it `propose` is the read-only command and writes nothing; its stdout, stderr and exit code are unchanged, and `--store` is an unknown argument. |
| `--claims FILE\|-` | `propose`: the candidate, `-` for stdin: a regular file, at most 8 MiB, see [Input files](#input-files-of-propose-approve-and-apply). |
| `--proposal PROPOSAL-ID` | `approve`, `apply`: the proposal. Required. |
| `--by WHO` | `approve`: who approves. Required: the alias of a `person` of the spec, or an email address. For a declared person the record holds the alias; a value that names no declared person is recorded as given, with a `warning:` line. See [Approver identity](#approver-identity---by-the-alias-and-verified). |
| `--resolve CONFLICT-ID=CLAIM-ID` | `approve`: for an open conflict of the proposal, the claim of that conflict that the approver lets win. Repeatable, once per conflict. |
| `--max-priority LABEL` | `propose`: the priority cap of this call, a priority the spec declares. Default: the second-highest declared priority. See the priority cap under [`propose`](#summary-and-items-per-command). |
| `--supersede CLAIM-ID` | `propose`: retire this claim of the spec, see [Retiring a claim](#retiring-a-claim-propose---supersede). Repeatable. |
| `--retire CLAIM-ID` | `approve`: confirm that this claim is retired, see [Retiring a claim](#retiring-a-claim-propose---supersede). Repeatable. Required once for each claim that the proposal retires. |
| `--allow-priority LABEL` | `approve`: let the claims above the priority cap through, when none of them ranks above `LABEL` (`P0`..`P3`). Without it a proposal with such a claim is refused. |
| `--token TOKEN` | `apply`: the approval token that `approve` printed. Required, or `--token-stdin` instead. The token is then in the arguments of the process, which every local user can read (`ps`); prefer `--token-stdin` whenever another user has a shell on the host. |
| `--token-stdin` | `apply`: read the token from stdin instead of `--token`: one line, at most **4096 bytes** read with a length cap, surrounding whitespace trimmed. A usage error (exit 2, status `usage_error`), with nothing written, when stdin is empty or whitespace-only, longer than 4096 bytes, not UTF-8, holds a NUL byte, or holds more than one line. From a terminal, end the line and press Ctrl-D. |
| `--expect-hash V` | `apply`: write only if the spec has this version now, see [Store lock and versions](#store-lock-and-versions). |
| `--idempotency-key KEY` | All three: see [Idempotency keys](#idempotency-keys). A key recorded for another call is exit 2, status `not_permitted`. |
| `--store DIR` | The spec store, default `./.hueraki/store`. |
| `--format json\|text` | Text is the default. |

A proposal id is `prop-` and 32 lowercase hex digits; an approval token is
`appr-` and 64 lowercase hex digits. Both are read from `/dev/urandom` and
from nothing else; when it cannot be read the command fails and writes
nothing. A `--proposal` value of any other form (with `/`, `\` or `..`, an
upper-case digit, another length) is a usage error, raised before a file is
opened for it.

`propose --record` canonicalizes the spec path before recording it, so
`approve` and `apply` work from any working directory; legacy proposal
records that hold a relative path still resolve against the working directory.

### Proposal files

Proposal state is in `proposals/` of the store directory. `store.txt` is
not written by any of the three commands, so the store version does not
change, and every command that opens the store reads it as before.

| File | Written by | Content |
|---|---|---|
| `proposals/PROPOSAL-ID.proposal` | `propose --record`, once | The proposal record: the spec path, the spec version and SHA-256 at that moment, the SHA-256 of the candidate and of the candidate text, the verdict (`ok` or `conflicts`), the UTC date, one `conflict` line per introduced conflict with its `resolve` outcome (`resolved` or `escalate`) and its claims, one `priority-above-cap: CLAIM LABEL` line per candidate or superseded claim above the priority cap, and one `superseded-claim: CLAIM OWNER` line per claim that the proposal retires. |
| `proposals/PROPOSAL-ID.fragment` | `propose --record`, once | The bytes of the candidate. |
| `proposals/PROPOSAL-ID.approval` | `approve`, once | The approval record: who approved (`approved-by`: the alias of the person, see [Approver identity](#approver-identity---by-the-alias-and-verified)), the UTC date, the channel (`tty` when the standard input of `approve` is a terminal, else `pipe`), the spec version, the SHA-256 of the token, one `resolution` line per `--resolve`, one `priority-raised: CLAIM LABEL` line per claim above the cap that `--allow-priority` let through, and one `retire-confirmed: CLAIM OWNER` line per `--retire`. |
| `proposals/PROPOSAL-ID.applied` | `apply`, once | The applied record: the UTC date, the old and the new spec version. |

A proposal is pending until it has an approval record, approved until it
has an applied record, and applied after that. No file is ever
overwritten: a later `propose` draws a new id. The approval record holds
the SHA-256 of the token and never the token, which exists only in the
output of `approve`; the files under the store directory do not let a
reader build an `apply` call. All three commands hold `store.lock` while
they write, and `apply` holds it from before it reads the spec until after
the spec is renamed; a lock held by a running command is exit 2 with the
spec and the store directory unchanged.

### `propose --record`

Reads and buffers the candidate (file or `-`) before taking `store.lock`,
runs the candidate checker of the read-only form in process, and stores
what it found (`ok`, exit 0; `conflicts` or `priority_above_cap`, exit 1).
A candidate or spec that does not parse, a file that cannot be read, or a usage
error stores nothing and returns no proposal id; exit codes match the
read-only form. A candidate may repeat the `term` line of a term of the spec
to add `attr` lines to it
([Adding attributes to a term](#adding-attributes-to-a-term-propose-approve-and-apply)). The claims above the priority cap are stored with the
proposal; the verdict of the record stays `ok` or `conflicts`.
The name warnings of the candidate are in `diagnostics` of the response and
do not change the verdict. `--strict-names` together with `--record` is a
usage error (exit 2) and nothing is written; see
[Name check](#name-check-of-propose).

### Retiring a claim: `propose --supersede`

[ADR-0035](../adr/0035-propose-supersede.md). A claim is never deleted and
its id is never used again. To replace a rule, propose the new claim and name
the old one:

```sh
raki propose spec.reqspec --claims new.frag --supersede claim_old_limit --record
```

- The candidate is judged against the spec **as it would be after the
  change**: a claim named with `--supersede` no longer counts in the conflict
  check. Its names are still known names for the name check.
- `apply` writes both in one step: the head of each named claim gets the
  status `superseded` (a new `status superseded` line after its last field,
  or the new word in the `status` line it has), and the candidate goes to the
  end of the spec. Every other byte stays as it was.
- The report names every such claim and the alias of its owner: in text one
  `superseded_claim: claim=ID owner=ALIAS` line each, in JSON the array
  `summary.superseded_claims` of `{"claim","owner"}` objects. The proposal
  record keeps the list. All are absent when no claim is retired.
- `approve` needs `--retire CLAIM-ID` for each of these claims. Without it the
  call is refused with exit 2, status `not_permitted`, and nothing is written;
  the message and the JSON key `unconfirmed_claims` name the missing claims
  and their owners. A successful `approve` prints the `superseded_claim` lines
  again (JSON key `superseded_claims`).
- When the change gives another winner to a conflict between two claims that
  stay, `propose` says so: one `outcome changed: conflict=ID claims=A,B
  winner_before=A winner_after=-` line on stderr and in `diagnostics` (`-`: no
  winner, the owners decide), and in JSON `summary.changed_outcomes`, an array
  of `{"conflict","claims","winner_before","winner_after"}`. This happens
  when a `contribution` has a guard that names the retired claim, or when the
  candidate itself has a `contribution`; the line does not say which. It is
  looked for only with `--supersede`. The conflict id is the one that
  `raki conflicts` gives for the spec before the change; a retired claim that
  gets a new `status` line moves the lines below it, and an id depends on
  them. The status and the exit code do not change.
- A superseded claim above the priority cap is listed as `priority_above_cap`
  like a new one: `approve` then needs `--allow-priority`.
- To retire a claim and put nothing in its place, give an empty candidate:
  `--claims - < /dev/null`.

These are usage errors (exit 2), with nothing stored: an id that the spec does
not declare or declares more than once, a claim with status `superseded`,
`rejected` or `waived`, and one id twice. With an overlay spec one proposal
writes one file, so a claim of the other file is refused too; `--into`
chooses the file. A candidate that declares the id of the retired claim again
is refused as before: the new claim needs its own id.

The new status does not undo itself: there is no flag that puts a superseded
claim back in force. The invariants and spans linked to the claim stay in the
store.

### `approve`

`approve` is the human step: a person runs it and names themselves. It is
refused, with nothing written, for an unknown, approved or applied
proposal, when the spec no longer has the version recorded at `propose`,
while an introduced conflict is open, and while a claim that the proposal
retires is not confirmed with `--retire`. It is also refused when the stored
candidate does not have the digest of the proposal record.

When a call has more than one reason to be refused, `approve` reports the
one it decides first. The order is: a usage error of the flags; the store
and its lock; the proposal state (`missing_input` for an unknown proposal,
`not_permitted` for an approved or applied one); the spec, and the overlay
spec of a proposal routed to it, against the version recorded at `propose`
(`hash_mismatch`); the digest of the stored claims file
(`malformed_input`); and only then `--by`, `--resolve`, `--retire` and the
priority cap.

A proposal with a `term` line is approved like any other; see
[Adding attributes to a term](#adding-attributes-to-a-term-propose-approve-and-apply).

An introduced conflict whose outcome at `propose` was `resolved` is
resolved. One whose outcome was `escalate` is open: `approve` names the
open conflicts and exits 2, unless the call carries `--resolve
CONFLICT-ID=CLAIM-ID` for each of them. The resolutions are stored with the
approver. They record the decision; `apply` writes the candidate as it was
checked, and `raki conflicts` on the applied spec reports the conflict
until the spec text settles it.

A proposal with a claim above the priority cap is refused the same way:
exit 2, status `not_permitted`, the claims in the JSON key
`priority_above_cap`, nothing written, the proposal still pending. The
approver lifts the cap with `--allow-priority LABEL`; the call is accepted
when no listed claim ranks above `LABEL`. The approval record then names
each raised claim (`priority-raised: CLAIM LABEL`) next to `approved-by`,
the JSON response has `allowed_priority` and `raised_priorities` (both
absent when nothing was raised), and the text output has one
`priority_raised: claim=ID priority=LABEL allowed_by=WHO` line per claim.

The approval record says who (by alias), when and through which channel. It
does not authenticate anyone: an agent that has a shell can run `approve` with
any `--by` value, and the output says `verified: no` (see [Approver
identity](#approver-identity---by-the-alias-and-verified)). What this stage gives is an explicit, recorded, single-use approval.

### `apply`

`apply` writes the spec only for a proposal that is approved and not
applied, with the token of its approval, while the spec bytes hash to the
version recorded at `propose` (and to `--expect-hash`, if given). The
claims that the approval confirms as retired must be exactly the ones that
the proposal retires; otherwise `apply` is refused with `malformed_input`. The
spec is written by temp file and rename, so a failed write leaves the old
spec. The temp file is created with `create_new` (never following a
symlink at the temp name, retrying with a fresh suffix on collision),
synced before rename, and preserves the spec's permissions. When the spec
path is a symlink whose target stays within the directory of the recorded
spec path, `apply` resolves it to its target and performs the atomic write
and rename in the target's directory so the symlink stays intact and its
target holds the new bytes; a dangling symlink or a symlink pointing outside
the directory of the recorded spec path is refused with exit 2 (`io_error`)
before reading or writing the target. The result is, byte for byte, the text
the checker evaluated: the spec (with the claims of `--supersede` retired)
followed by the candidate. The `attr` lines that a candidate adds to a term
of the spec are written into the block of that term instead
([Adding attributes to a term](#adding-attributes-to-a-term-propose-approve-and-apply)).
Every refusal
leaves the spec and the proposal files as they were. A spec that changed
since `propose` does not consume the proposal, but the proposal can only be
applied to the text it was checked against.

The token reaches `apply` by `--token` or by `--token-stdin`. Both give
the same token check; a token from stdin that is not the token of the
approval is refused (`not_permitted`) as any other. The two flags are alternatives:
giving both, neither, or `--token-stdin` twice is a usage error.
`raki mcp` always uses `--token-stdin`.

### JSON responses and `next` of a proposal

With `--format json` every response, refusals and errors included, is one
JSON object on one stdout line with no `exit_code` key and snake_case
names. A response of exit 0 or 1 has the schema `raki.proposal.v1`. A
response of exit 2 is the error envelope of [Diagnostics](#diagnostics)
(`raki.spec-report.v1`, `summary` `{}`, `items` `[]`) with the keys
`proposal`, the keys of the refusal (`open_conflicts`,
`unconfirmed_claims`, `priority_above_cap`) and `next` after its six:

```
{"schema":"raki.proposal.v1","command":"propose","status":"ok","proposal":"PROPOSAL-ID","verdict":"ok","spec":"PATH","spec_hash":"V","summary":{...},"items":[...],"next":["approve"],"diagnostics":[]}
{"schema":"raki.proposal.v1","command":"approve","status":"approved","proposal":"PROPOSAL-ID","approved_by":"WHO","approved_on":"YYYY-MM-DD","via":"pipe","spec_hash":"V","resolutions":[{"conflict":"CONFLICT-ID","winner":"CLAIM-ID"}],"verified":false,"verified_detail":"sign the commit that applies this proposal (allowed signer required)","token":"TOKEN","next":["apply"],"diagnostics":[]}
{"schema":"raki.proposal.v1","command":"apply","status":"applied","proposal":"PROPOSAL-ID","spec":"PATH","old_spec_hash":"V","new_spec_hash":"V","next":[],"diagnostics":[]}
```

The two refusals below are exit 2, an `approve` with an open conflict and
an `apply` before the approval:

- `{"schema":"raki.spec-report.v1","command":"approve","status":"not_permitted","summary":{},"items":[],"diagnostics":[{"kind":"not_permitted","file":null,"line":null,"severity":"error","message":"..."}],"proposal":"PROPOSAL-ID","open_conflicts":["CONFLICT-ID"],"next":["approve","propose"]}`
- `{"schema":"raki.spec-report.v1","command":"apply","status":"not_permitted","summary":{},"items":[],"diagnostics":[{"kind":"not_permitted","file":null,"line":null,"severity":"error","message":"..."}],"proposal":"PROPOSAL-ID","next":["approve"]}`

| Key | Value |
|---|---|
| `command` | `propose`, `approve` or `apply`. |
| `status` | See the exit-code table below. |
| `proposal` | The proposal id; `null` in a refusal that knows none. |
| `verdict` | `propose`: `ok` or `conflicts`. |
| `spec`, `spec_hash` | The spec path as recorded: relative to the repository root of the store (an absolute path in a legacy record), and the version of the spec that was checked. |
| `summary`, `items` | `propose`: the `summary` fields and the conflict items of the read-only form, see [`summary` and `items` per command](#summary-and-items-per-command). |
| `approved_by`, `approved_on`, `via` | `approve`: who (the alias of a declared person, else the `--by` value as given), the UTC date, the channel (`tty` or `pipe`). |
| `resolutions` | `approve`: `[{"conflict","winner"}]`, one per `--resolve`. |
| `verified`, `verified_detail`, `token` | `approve`: `false` and what would attest the approval (see [Approver identity](#approver-identity---by-the-alias-and-verified)); the approval token. The token is printed here and stored nowhere. |
| `open_conflicts` | `approve`, status `not_permitted`: the ids of the open conflicts, when that is why the call is refused. |
| `unconfirmed_claims` | `approve`, status `not_permitted`: `[{"claim","owner"}]`, the claims that the proposal retires and the call does not confirm. |
| `superseded_claims` | `approve`: `[{"claim","owner"}]`, the claims that the approval retires; absent when there are none. |
| `old_spec_hash`, `new_spec_hash` | `apply`: the spec version before and after the write. |
| `next` | The commands the state of the proposal allows, from `propose`, `approve`, `apply`. |
| `diagnostics` | The diagnostics of the checker, then the stderr lines of the command, each as an object of [Diagnostics](#diagnostics). |

| State after the call | `next` |
|---|---|
| A proposal was stored and has no open conflict | `["approve"]` |
| A proposal was stored and has an open conflict; an approve was refused for open conflicts or an unconfirmed retired claim | `["approve","propose"]` |
| The proposal was approved; an approve was refused because it is approved; an apply had a wrong token, an `--expect-hash` of another version, a held lock or an IO error before the spec was written | `["apply"]` |
| An apply wrote the spec and then could not write the applied record (`io_error`, exit 2) | `[]` |
| The proposal was applied; an approve or apply was refused because it is applied | `[]` |
| An apply was refused because the proposal is pending; an approve hit a held lock or an IO error | `["approve"]` |
| The store holds no such proposal; the spec changed since propose; a proposal file is malformed; the spec cannot be read; a propose failed | `["propose"]` |
| Usage error | The command itself |

In text mode `propose --record` prints the lines of the read-only form,
then `proposal=PROPOSAL-ID` and `spec_hash=V`; `approve` prints the
token as its first stdout line, then `proposal=PROPOSAL-ID approved_by=WHO
approved_on=DATE via=CHANNEL` and the line `approved: no -- ...`; `apply`
prints `applied proposal=PROPOSAL-ID spec=PATH` and `old_spec_hash=V
new_spec_hash=V`; the last stdout line is `next=...`. A refusal prints
nothing on stdout and ends stderr with a `next:` line.

### Exit codes of `propose --record`, `approve`, `apply`

| Exit | `status` | When |
|---|---|---|
| 0 | `ok`, `approved`, `applied` | A proposal without conflicts was stored; the approval was recorded; the spec was written. |
| 1 | `conflicts`, `priority_above_cap`, `parse_error` | `propose --record`: a proposal with conflicts, or with a claim above the priority cap, was stored; the spec or the candidate does not parse (nothing stored). |
| 2 | `usage_error` | `propose --record`: a usage error. `approve`, `apply`: a missing or unknown flag, a flag without its value or given twice, a malformed proposal id, a `--resolve` that does not name an open conflict of the proposal and a claim of it, a `--retire` of a claim that the proposal does not retire. `apply`: neither `--token` nor `--token-stdin`, both, or a stdin for `--token-stdin` that is empty, too long, not UTF-8 or more than one line. |
| 2 | `not_permitted` | The call was understood and the state of the proposal does not permit it. `approve`: an introduced conflict is open; a retired claim is not confirmed; a claim is above the priority cap; the proposal is approved or applied. `apply`: the proposal is pending or applied; the token is not the token of its approval. Any of the three: the idempotency key is recorded for another call. The message says which. |
| 2 | `missing_input` | The store holds no proposal with that id. The spec or the candidate cannot be read or is not a regular file, or the candidate is over 8 MiB; see [Input files](#input-files-of-propose-approve-and-apply). |
| 2 | `malformed_input` | A proposal file is malformed or does not have its recorded digest. `apply`: the approval confirms other claims than the proposal retires. |
| 2 | `hash_mismatch` | `approve`, `apply`: the spec changed since `propose`. `apply`: `--expect-hash` names another version. The proposal is not consumed. |
| 2 | `busy` | `store.lock` is held by a running command. |
| 2 | `io_error` | Proposal file, spec write, unresolvable or escaping spec symlink, or random source IO error. |
| 2 | `refused` | `propose --record`: the candidate contains words held in the overlay (nothing stored); see [The quote overlay](#the-quote-overlay). |

A refusal of `approve` or `apply` never exits 0 or 1 and never writes the
spec.

<!-- doc-test: fresh-dir -->
```sh
cat > spec.reqspec <<'EOF'
module shop
person alice {
  email = "alice@example.com"
}
priority P0 = 0
source note = markdown("docs/checkout.md") lines 3..4
requirement red_cta
  owner alice
  priority P0
  source note
{
  subject checkout.cta
  must design_ui.color == red
}
EOF
cat > badge.frag <<'EOF'
requirement small_badge
  owner alice
  priority P0
  source note
{
  subject checkout.badge
  must design_ui.radius == small
}
EOF
cat > blue.frag <<'EOF'
requirement blue_cta
  owner alice
  priority P0
  source note
{
  subject checkout.cta
  must design_ui.color == blue
}
EOF

raki propose spec.reqspec --claims badge.frag --record   # exit 0
# stdout: ok: introduced=0 resolved=0 escalated=0 existing=0
# stdout: proposal=prop-
# stdout: next=approve
raki apply --proposal prop-0123456789abcdef0123456789abcdef --token appr-0   # exit 2
# stderr: raki apply: no proposal prop-0123456789abcdef0123456789abcdef in .hueraki/store
raki apply --proposal ../other --token appr-0 --format json   # exit 2
# stdout: {"schema":"raki.spec-report.v1","command":"apply","status":"usage_error","summary":{},"items":[],"diagnostics":[{"kind":"usage","file":null,"line":null,"severity":"error","message":"
# stdout: ,"proposal":null,"next":["apply"]}

raki propose spec.reqspec --claims blue.frag --record   # exit 1
# stdout: conflicts: introduced=1 resolved=0 escalated=1 existing=0
# stdout: next=approve,propose
raki check spec.reqspec   # exit 0
# stdout: ok: module=shop people=1 sources=1 segments=1 claims=1
```

## MCP server

`raki mcp` serves the Model Context Protocol over the standard streams
. A host starts it as a child process and reaches the
spec commands, the proposal flow and the two commands that link code to a
claim as twelve tools.

```
raki mcp
```

It takes no argument; anything after `mcp` is a usage error (exit 2). End of input ends the process with exit 0, and so does a failed write of a response to stdout (a closed stdout included): `raki mcp` does not exit 141 or 2 for it.

A client configuration (the `mcpServers` form most hosts read):

```json
{"mcpServers":{"raki":{"command":"raki","args":["mcp"]}}}
```

The server runs every command in its own working directory, so start it in
the repository whose `.hueraki/store` and spec paths the calls name.

### Transport

- JSON-RPC 2.0, one message per line of UTF-8, at most 1,048,576 bytes.
- One response line per request on stdout, each a JSON object with
  `"jsonrpc":"2.0"` and the `id` of the request. Nothing else is written to
  stdout: logs and the stderr of the commands go to the stderr of the
  server.
- A notification (no `id`) gets no response. A blank line is skipped.
- The reader is strict and bounded: invalid UTF-8, a key given twice in one
  object, an unpaired surrogate escape, a number that is not finite
  (`1e999`), a raw control character in a string and nesting deeper than 32
  levels are parse errors. After any error the next line is answered.

| Method | Result |
|---|---|
| `initialize` | `protocolVersion` (the one asked for when it is `2024-11-05`, `2025-03-26`, `2025-06-18` or `2025-11-25`, else `2025-11-25`), `capabilities` `{"tools":{"listChanged":false}}`, `serverInfo` `{"name":"raki","version":"<crate version>"}` |
| `ping` | `{}` |
| `tools/list` | `{"tools":[{"name","description","inputSchema"}]}` |
| `tools/call` | a tool result, below |

`tools/list` and `tools/call` are answered with or without a preceding
`initialize`.

| JSON-RPC error | When | `id` |
|---|---|---|
| -32700 | the line is not JSON the reader accepts | `null` |
| -32600 | not a request object: an array, `jsonrpc` not `"2.0"`, `method` not a string, `id` neither a string nor an integer | `null` |
| -32601 | unknown method | the request's |
| -32602 | `tools/call` with an unknown tool, or arguments that do not fit the `inputSchema`, or a `lineage` call whose `spec` is `attach`, or a `check` call with a coverage argument and without `coverage` true, or a `lineage_attach` call with neither `lines` nor `symbol`; no command runs | the request's |

### Tools

| Tool | Command | Arguments (`*` required) | Write |
|---|---|---|---|
| `check` | `check SPEC`; with `coverage` `check --coverage --spec SPEC [--claim ID] [--strict] [--require-test] [--store DIR]` | `spec`*, `coverage`, `strict`, `require_test` (booleans), `claim`, `store` | no |
| `conflicts` | `conflicts SPEC` | `spec`* | no |
| `rank` | `rank SPEC` | `spec`* | no |
| `backlog` | `backlog --root ROOT [--severity S]` | `root`*, `severity` | no |
| `inbox` | `inbox SPEC EMAIL` | `spec`*, `email`* | no |
| `lineage` | `lineage SPEC NODE [--store DIR]` | `spec`*, `node`*, `store` | no |
| `propose` | `propose SPEC --claims - --record`; with `strict_names` `propose SPEC --claims - --strict-names`; `[--supersede CLAIM]...` in both | `spec`*, `fragment`* (the candidate text, not a path), `store`, `idempotency_key`*, `strict_names` (boolean), `supersede` (array of claim ids) | yes; no with `strict_names` |
| `approve` | `approve --proposal P --by WHO [--resolve C=CLAIM]... [--retire CLAIM]...` | `proposal`*, `by`*, `resolve` (array), `retire` (array of claim ids), `store`, `idempotency_key`* | yes |
| `apply` | `apply --proposal P --token-stdin` (the token on stdin) | `proposal`*, `token`*, `expect_hash`, `store`, `idempotency_key`* | yes |
| `show` | `show SPEC --limit N [--claim ID] [--subject NAME] [--after N] [--names]` | `spec`*, `claim`, `subject`, `names` (boolean), `limit` (integer, 1 to 200, default 50), `after` (integer) | no |
| `invariant_add` | `invariant add --id ID --claim CLAIM --title TEXT --spec SPEC [--store DIR] [--expect-hash V]` | `id`*, `claim`*, `title`*, `spec`*, `store`, `expect_hash`, `idempotency_key`* | yes |
| `lineage_attach` | `lineage attach --invariant ID --file PATH [--lines A-B] [--symbol NAME] [--span-kind KIND] --by EMAIL [--store DIR] [--expect-hash V]` | `invariant`*, `file`*, `by`*, `lines`, `symbol`, `kind` (`impl` or `test`), `store`, `expect_hash`, `idempotency_key`* | yes |

Every `inputSchema` is an object schema with `additionalProperties: false`;
every argument is a string, except `resolve`, `retire` and `supersede`
(arrays of strings), `names`, `strict_names`, `coverage`, `strict` and `require_test` (booleans, `false` is
the same as no argument) and `limit` and `after` (integers in plain digits).
`kind` of `lineage_attach` is one of the strings `impl` and `test`. A value of
another type or out of range is a -32602.
Beyond the schema, a string argument (and an array item) must not be empty,
hold a NUL character or begin with `-`; `fragment` and `text` are exempt: they are text for the
standard input of the command. `store` defaults to `.hueraki/store` of the working directory of the server.

A call runs `raki <command> ... --format json` as a child
process of the running binary. Every argument is one argv item; there is no
shell. The server keeps nothing between two calls: the spec path, the store
directory, the proposal id and the token are
arguments of each call, and the server holds no lock and no open file.
The `token` of `apply` is never an argument of the child: the server
runs `apply --token-stdin` and writes the token to the stdin of the
child, because the arguments of a process can be read by every local
user.

#### `show`: read claims and names

`show` returns claims with their fields and text, or with `names` the names
the spec uses; see [Claim fields and text](#claim-fields-and-text-raki-show).
A call returns at most `limit` items, 50 without the argument. When
`summary.truncated` is `true`, repeat the call with `after` set to
`summary.next_after`; when it is `false` nothing is left. An unknown `claim`
is a tool error with status `missing_input` that names the id. The names are
those of the one spec file, also when the server has `$RAKI_OVERLAY_SPEC`.

#### `check` with `coverage`

With `"coverage": true` the tool runs the coverage form of `raki check`
(see [Span kind and `--require-test`](#span-kind-and---require-test)) over
the claims of `spec` and the store: `claim` selects one claim, `strict` also
fails a span whose code changed since it was attached, `require_test` also
fails a claim without a span of kind `test`, and `store` names the store.
Each of the four needs `coverage` true; without it the call is a -32602.
Without `coverage` the tool runs `raki check SPEC` as before.

The coverage form prints an object of its own, without a `status`:
`result` holds it unchanged, and `status` is `ok` for exit 0 and `findings`
for exit 1. A claim that is not covered is a finding, so `isError` is
false. An unknown `claim` is a tool error with status `missing_input`, and
a store without any invariant is one with status `refused`.

#### `invariant_add` and `lineage_attach`: link code and tests to a claim

`invariant_add` adds an invariant with the status `proposed` for a claim
the spec declares; `lineage_attach` then links a span of a file to that
invariant, which becomes `implemented`
([ADR-0034](../adr/0034-mcp-link-tools-and-coverage.md)). `kind` says
whether the span is code (`impl`, the default) or a test (`test`). A span is
named by `lines` (`A-B`) or by `symbol` alone, which anchors it on the one
definition of that symbol in the file, see
[Symbol-anchored spans](#symbol-anchored-spans); a call with neither is a
-32602. `file` is read from the working directory of the server.

Both tools write the store under `store.lock`, accept `expect_hash` (the
`summary.store_hash` of the last result) and require `idempotency_key`:
see [Keys of `invariant add` and `lineage attach`](#keys-of-invariant-add-and-lineage-attach).
The result holds the envelope of the command: `summary.invariant` and
`summary.claim` for `invariant_add`; `summary.kind`, `summary.anchor`
(`lines` or `symbol`), `summary.line_start` and `summary.line_end` for
`lineage_attach`.

These two commands either write or refuse, so for these two tools
`isError` is true for every exit code other than 0, exit 1 included: a
claim the spec does not declare (`invalid_input`), an id that is in the
store (`refused`), an invariant that is not in the store or a symbol
without exactly one definition (`not_found`). Nothing is written then.

The tools have no argument for `--seam`, `--kind`, `--replace`, `--title`,
`--evidence`, `--date` or the claim link of a span, and no tool removes a
span or runs `invariant defer`, `remove`, `rename` or `promote`: use the
command line for those.

The path of an agent from a claim to its coverage, all through tools:
`show` (read), `propose`, `approve`, `apply` (a new claim), `invariant_add`,
`lineage_attach` with `kind` `impl`, `lineage_attach` with `kind` `test`,
then `check` with `coverage`, `strict`, `require_test` and the claim.

#### `propose` with `strict_names`

With `"strict_names": true` the call only checks and stores no proposal. A
name that reaches no claim of the spec gives the status `name_warnings`
(`isError` is false) and is listed in `summary.name_warnings` and
`diagnostics`; `conflicts` and `priority_above_cap` come first, see
[Name check](#name-check-of-propose). `idempotency_key` is still required but
is not used up, and `store` is not read. To record the proposal, repeat the
call without `strict_names`; the same key is fine.

### Tool result

```
{"content":[{"type":"text","text":"<one JSON object on one line>"}],"isError":<bool>}
```

The text is

```
{"schema":"raki.mcp-result.v1","tool":"<tool>","status":"<status>","next":[...],"result":<envelope or null>}
```

| Key | Value |
|---|---|
| `status` | The `status` of the envelope the command printed: on exit 2 every tool command prints the error envelope, so the error status (`usage_error`, `missing_input`, `busy`, ...) is read from it. Only when the command printed no JSON object with a `status` (the successful JSON of `backlog`, or no line at all) is it derived from the band of the exit code: `ok` (0), `findings` (1), `refused` (any other code), `io_error` (the command could not be started). |
| `next` | Tool names that the state allows next. For the proposal tools: the `next` of the envelope. For the others: `check` with exit 0 gives `["conflicts"]`, `conflicts` with exit 1 `["propose"]`, everything else `[]`. |
| `result` | The JSON object the command printed under `--format json`, byte for byte; `null` when it printed none. |

There is no `exit_code` key. `isError` is true exactly when the command
ended with an exit code other than 0 and 1: a usage error, a missing or
malformed input, a held lock (`busy`), a hash mismatch, a refused
`approve` or `apply`, an unknown proposal, a reused key. Exit 1 is a
finding (conflicts, a `conflicts` run the solver could not decide): `isError` is false and `status` is what the command
reported, never `ok`. The exception is the two tools that write the store,
`invariant_add` and `lineage_attach`: their exit 1 means that nothing was written, and
`isError` is true.

### Idempotency keys

`propose --record`, `approve` and `apply` accept `--idempotency-key KEY`,
and so do `invariant add` and `lineage attach`
(see [Keys of `invariant add` and `lineage attach`](#keys-of-invariant-add-and-lineage-attach));
the five write tools require
`idempotency_key`. Without the flag a command behaves as before.

- A key is 8 to 128 ASCII letters, digits, `-` or `_`, the first a letter or
  a digit. Anything else is a usage error (a -32602 of the tool).
- A call records its key when it made a write that happens once: a proposal
  stored, an approval recorded, a spec applied. A refusal and an error
  record nothing.
- The record is `idempotency/<SHA-256 of the key>.key` of the store
  directory, written while `store.lock` is held. `store.txt` is not
  touched. The key itself is never part of a path.
- `propose --record` draws a new id, so it writes the record before the
  proposal: a *pending* record (one more
  line, `state: pending`) that holds the drawn id and the whole response,
  status, exit code and `next` of the call. After the write the record is
  finalised (the `state` line goes). When the pending record cannot be
  written the command exits 2 and creates no proposal or
  candidate file. When finalising fails after the write, the command exits
  2 (`io_error`), says that the write was made and does not undo it.
- A retry of `propose --record` that finds a pending
  record of the same call whose proposal exists is a replay,
  answered from the record alone: the spec is not read, the checker does
  not run, no id is drawn and exactly one proposal exists for the
  key. A pending record whose proposal does not exist counts as
  absent: the call runs as a first call.
- `approve` and `apply` record the key after their write,
  as before. The same call after a key record that failed is refused as
  out of order (`not_permitted`: approved or applied already)
  and writes nothing.
- The same command with the same arguments and the same key is a replay
  (for `apply` over MCP the token is part of that: its digest is in the
  record, the token is not):
  nothing is written and the recorded response is printed again, with the
  recorded exit code, so the proposal id is the one of the first
  call. In text mode a replay prints `replayed=true status=S handle=ID` and
  the `next=` line.
- In JSON mode a replay is the recorded response with `"replayed":true`
  added as its last key and nothing else changed. The marker is there
  because the recorded `next` is the one of the first call and may be
  stale: a replayed `propose` still names `approve` after the proposal
  was applied. A first response has no `replayed` key, and the record is
  not rewritten.
- The same key with another command or other arguments is refused: status
  `not_permitted`, exit 2, nothing written.
- The recorded response of `approve` has `"token":null`. The token is
  printed once and stored nowhere; a replayed `approve` hands out no second
  one.

### `approve` through MCP

The `propose` tool has the default priority cap and no argument for
another one, and the `approve` tool has no argument that lifts the cap: a
proposal with a claim above the cap is approved on the command line of
`raki approve --allow-priority`, not through MCP.

A proposal that retires claims needs `retire` with the id of each. The refusal
without it names the claims and their owners: put them before the person, and
pass the ids the person agreed to.

The `approve` tool runs `raki approve` without a terminal: the approval
record says `via: pipe`. `by` is required: the alias of a declared person, recorded as the alias (see [Approver identity](#approver-identity---by-the-alias-and-verified)). This tool
lets the calling agent perform the human step: the record shows what the
call claimed, not that a person agreed. A host that wants a person in the
loop gates the `approve` tool itself; an approval the agent cannot reach
(elicitation, a signed token) is a later stage.

### Example

<!-- doc-test: fresh-dir -->
```sh
cat > spec.reqspec <<'EOF'
module shop
person alice {
  email = "alice@example.com"
}
priority P0 = 0
source note = markdown("docs/checkout.md") lines 3..4
requirement red_cta
  owner alice
  priority P0
  source note
{
  subject checkout.cta
  must design_ui.color == red
}
EOF

raki mcp <<'EOF'   # exit 0
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"check","arguments":{"spec":"spec.reqspec"}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"check","arguments":{"spec":"--coverage"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":3,"method":"ping"}
EOF
# stdout: {"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{\"schema\":\"raki.mcp-result.v1\",\"tool\":\"check\",\"status\":\"ok\",\"next\":[\"conflicts\"],\"result\":{\"schema\":\"raki.spec-report.v1\",\"command\":\"check\",\"status\":\"ok\",
# stdout: }],"isError":false}}
# stdout: {"jsonrpc":"2.0","id":2,"error":{"code":-32602,"message":"Invalid params: `spec` is empty, begins with `-` or holds a NUL character"}}
# stdout: {"jsonrpc":"2.0","id":3,"result":{}}
raki mcp extra   # exit 2
# stderr: raki mcp: unexpected argument `extra`
```

## Errors / exit codes

There are three result codes, in every command: `0` (ok), `1` (findings)
and `2` (raki error). The one table is under [Exit codes](#exit-codes); the
reason of an exit 2 is the error `status` and `diagnostics[].kind` of
[Diagnostics](#diagnostics). In `crates/hueraki-cli/src/main.rs` the code of
a run is the code of its status (`SpecStatus::exit_code`), and
`process_exit` lets no other code through: `0`, `1` and `141` pass, every
other value is `2`.

`141` is not a result of a command and is not in that table: it is how a
process ends whose stdout was closed by the reader, see below. A write to
stdout that fails for another reason (for example a full disk) is an
`io_error`: exit `2`, with the error on stderr (`fn stdout_emit`).

**Closed stdout (broken pipe).** When the reader of stdout closes it before
raki has finished writing, as in `raki lineage ... | head -1`, any command ends
at once and quietly with exit code `141` (128 + SIGPIPE): nothing is written to
stderr and there is no panic message. This holds for every command but `raki mcp` (which exits 0, see [MCP server](#mcp-server)) and takes
precedence over the exit code the command would have returned with stdout
open. Output that was already written stays written, so check the exit code
of raki itself (not only of the pipeline) when it matters.

A command that changes files makes those changes before it writes its report
to stdout, so a closed stdout does not lose them: `extract-version` saves its
`.hueraki/sources/` sidecar, `supersede` rewrites the documents and
`ingest --emit-reqspec` writes the projection file before anything is
printed, and the store-editing commands (`invariant add|defer|remove|rename`,
`invariant promote`, `lineage attach [--remove]`), `port` and `inbox --root` print only after
their files are saved. The one exception is `raki init`: it prints a
`created` / `exists` line after each file, so a closed stdout can stop it
with only some of the workspace files written. Run it again; it keeps the
files that already exist.

**Unwritable stderr.** Writing to stderr never panics and never produces exit
code `101`. When stderr cannot be written (for example `2>/dev/full` or a
closed pipe), the write failure is ignored: the command keeps its normal exit
code, stdout output, and file or store effects, and releases any lock file it
held (`store.lock` or `.raki-supersede.lock`) before exiting. Under
`--format json`, store commands still record each diagnostic line
in the envelope's `diagnostics` array even when stderr rejects the write.

### Notable per-command exit code contracts

**`raki check REQSPEC-PATH`** (`crates/hueraki-cli/src/main.rs#L379-L397`):
- 0 = valid ReqSpec
- 1 = parse diagnostics
- 2 = missing path argument (`usage_error`); the file cannot be read (`missing_input`)

**`raki check --coverage`** (documented in `print_help`, `crates/hueraki-cli/src/main.rs#L16682-L17501`):
- 0 = coverage satisfied
- 1 = coverage NOT satisfied (≥1 failing invariant; with `--strict` also an invariant with a span that is not `ok` or, with `--callers`, with an unreferenced symbol; with `--claim` / `--all-claims` also a claim that is not covered)
- 2, `refused` = gate refusal: a store with no invariant, with or without `--require-nonempty`, `--all-claims` on a spec that declares no claim
- 2, `usage_error` = unknown flag, flag without its value or given twice, `--claim` / `--all-claims` without `--spec`
- 2, `malformed_input` = malformed spec store, or the `--spec` file does not parse
- 2, `missing_input` = the `--spec` file (or `--upstream` path) cannot be read, an unknown `--claim` id, or a `--callers` path does not exist or is not a directory; the store directory, explicit or default, does not exist or is a regular file
- 2, `io_error` = store IO error

**`raki drift --from A --to B`**, two spec files (see [Pinned sources](#pinned-sources)):
- 0 = no drift event; every pinned source of the current spec was read and matches its pin. Changed `term` and `enum` lines are not compared
- 1 = at least one drift event (a changed, added or removed rule, a changed source declaration, also a pinned source whose cited lines changed), or a spec that does not parse
- 2, `refused` = `--require-pinned` and the current spec has an unpinned markdown source
- 2, `usage_error` = `--from` without `--to` or the reverse, a flag of another form, or `--source-root` without a value or given twice
- 2, `missing_input` = a spec file cannot be read, a pinned source cannot be verified, or `--source-root` is not a directory

**`raki source hash`**:
- 0 = the digest is on stdout
- 2 = a missing or malformed argument (usage error); the line range is not in the file (malformed input); the file is missing, not a regular file or cannot be read (missing input)

**`raki invariant defer`** (`fn invariant_defer` in `crates/hueraki-cli/src/main.rs`):
- 0 = the invariant is `deferred` with the given trigger (moved from
  `proposed`, trigger replaced, or created with `--claim`)
- 1 = unknown claim; the spec does not parse (nothing written)
- 2 = refused, nothing written: the invariant is `implemented` or `invalid`;
  the id is not in the store and `--claim` was not given; `--claim` differs
  from the stored claim link
- 2 = usage error: `--id`, `--trigger` or `--by` missing, empty or without a
  value; a control character in a value; an unknown flag; `--spec` without
  `--claim`; no spec to validate `--claim` against; a `--title` longer than
  120 characters
- 2 = the spec for `--claim` cannot be read; store IO error

**`raki lineage attach`** (`fn lineage_attach` in `crates/hueraki-cli/src/main.rs`):
- 0 = span attached, refreshed or (with `--replace`) replaced; a `proposed`
  or `deferred` invariant is now `implemented`
- 1 = nothing is written: unknown invariant (`not_found`); unknown claim, or
  the spec for `--claim` does not parse (`invalid_input`); without `--lines`:
  the symbol does not have exactly one definition in the file, or the file
  is missing, not a regular file or cannot be read (`not_found`)
- 2, `refused` = nothing is written: `invalid` invariant; `--title` on an
  invariant that is not `deferred`; with `--replace`: the invariant has two
  or more line-range spans in the file
- 2, `usage_error` = usage error, including a missing, empty or control-character `--title`,
  a `--title` longer than 120 characters, neither `--lines` nor `--symbol`,
  and `--replace` without `--lines`
- 2, `missing_input` = the spec for `--claim` cannot be read
- 2, `io_error` = store IO error

**`raki lineage attach --remove`** (`fn lineage_attach_remove` in `crates/hueraki-cli/src/main.rs`):
- 0 = span removed; an `implemented` invariant that lost its last span is now
  `proposed`
- 1, `not_found` = unknown invariant, no span with that file and lines,
  `--symbol` that no span at that file and lines has, without `--lines` no
  symbol-anchored span with that file and symbol (nothing is written)
- 2, `refused` = several spans at that file and lines that only `--symbol`
  can tell apart (nothing is written)
- 2, `usage_error` = usage error, including neither `--lines` nor `--symbol`, and a
  `--symbol` with no value (the last argument); checked before the store is
  opened
- 2, `io_error` = store IO error

**`raki propose REQSPEC-PATH --claims FILE|-`** (`fn propose` in `crates/hueraki-cli/src/main.rs`):
- 0 = the candidate parses and introduces no conflict (status `ok`)
- 1 = the candidate or the spec fails to parse (status `parse_error`), or the
  candidate introduces at least one conflict (status `conflicts`), or
  `--strict-names` is given and a candidate name reaches no claim of the
  spec (status `name_warnings`)
- 1 = also: the base has solver status `Unknown` and the candidate shows no
  conflict and no claim above the cap (status `unknown`)
- 2 = missing spec path, missing `--claims`, missing `--claims` value,
  `--claims` given twice,
  unknown or extra argument (status `usage_error`); also an invalid
  `--format` value or `--format=json`, which prints nothing on stdout
- 2 = the spec or the candidate file could not be read or is not a regular file, or the candidate is over 8 MiB (status `missing_input`)

**`raki show REQSPEC-PATH`** (`fn show` in `crates/hueraki-cli/src/main.rs`):
- 0 = the claims are on stdout
- 1 = the spec does not parse (`parse_error`)
- 2 = missing path, an extra argument, an unknown flag, a flag without its value or given twice, a `--limit` outside 1 to 200, an `--after` that is not a number, `--names` with `--claim` or `--subject` (`usage_error`); the spec cannot be read, or no claim has the `--claim` id (`missing_input`)

**`raki ingest`** (`crates/hueraki-cli/src/main.rs#L1695-L1712` in `print_help`):
- 0 = no diagnostics
- 1 = diagnostics present
- 2 = usage error (`usage_error`); operational error (root missing / not-a-dir / IO: `io_error`); also a failed write of the `--emit-reqspec` file (`io_error`), which prints no report: stdout is empty, or under `--format json` the one-line error envelope, and stderr has the line ``raki ingest: --emit-reqspec write to `<path>` failed: <error>``

**`raki backlog`** (`fn backlog_impl`; dispatch at `crates/hueraki-cli/src/main.rs#L973-L993`):
- 0 = no backlog findings at or above `--severity`
- 1 = ≥1 backlog finding
- 2 = usage error (`usage_error`); operational error (`io_error`)

**`raki read_reqspec_path` helper** (`crates/hueraki-cli/src/main.rs#L1555-L1568`):
- 2 = missing path argument (`usage_error`; used by `check`, `conflicts`, `lineage`); file I/O failure (`missing_input`)

## The quote overlay

A `url(...)` source cites a statement by a hash of its words ([ADR-0017](../adr/0017-raki-snap-overlay-and-public-quote-hash.md),
). The words, the salts that key a private hash and the record of
a purge live in the overlay directory, outside git: `--overlay DIR`, else
`$RAKI_OVERLAY` when set and not empty, else `.raki/overlay` under the
working directory. raki never fetches and never writes the overlay: the
command that wrote it was cut by (tag `pre-cut/snap`). `raki
check` reads it (see [Intent states](#intent-states-raki-check)) and `raki
propose` refuses words held there.

- **`propose` refuses words held in the overlay.** `raki propose`, with or
  without `--record`, exits 2 with status `refused` and stores no proposal
  when the candidate contains the text of a stored quote, or one line of it
  of at least 24 characters. The message names the baseline and never the
  words.

| Path under the overlay | Content |
|---|---|
| `snap/ID.txt` | The text of one quote. `ID` is 32 lowercase hex digits. |
| `snap/ID.meta` | The record of the baseline: `schema: raki.snap.v1`, `url`, `alias`, `quote-hash`, `visibility`, the attributes (`date`, `role`, `stated-by`) and `snapped-on`. |
| `refetch/ID.N.meta` | One re-fetch of the URL of baseline `ID`: `schema: raki.snap-refetch.v1`, `url`, `fetched-on` and `state` (`fetched` or `deleted`). `N` counts from 1. |
| `refetch/ID.N.txt` | The text of that re-fetch; absent for `deleted`. |
| `tombstones/ID` | A purged baseline: `purged YYYY-MM-DD by SIGNER`, then `url`, `alias` and `visibility`. No words and no hash. |
| `salts/KID` | One salt. `KID` is the salt id of its bytes (`salt_kid`, see [Quote hashes](../reqspec.md#quote-hashes)). |
| `salt` | A legacy salt, indexed by its kid; it also verifies the bare legacy `hmac:HEX`. |

The hash of a public quote is `sha256:HEX`, of a private one
`hmac:KID:HEX` keyed with the salt `KID`. A salt file whose mode is not
0600 gives the warning `raki: warning: salt-mode: PATH has mode MODE,
expected 0600` on stderr; stdout and the exit code do not change.

## Intent states: `raki check`

`raki check` reports, for every `url(...)` source of the spec, whether the
quoted words are still what the spec cites ([ADR-0018](../adr/0018-intent-states-in-raki-check.md); the four
state names are those of [ADR-0031](../adr/0031-public-surface-and-contract-v1.md) section 6). It reads
the baselines stored in the [quote overlay](#the-quote-overlay) and compares
hashes. It
never fetches, and it writes no file.

```
raki check REQSPEC-PATH [--format json|text] [--strict-sources] [--public] [--require-intent]
                        [--overlay DIR] [--overlay-spec FILE] [--require-approved --trust-rev REV]
```

Six rules hold for every call:

- **A flagged source fails the check.** A source whose state is `edited`
  (its words changed, were deleted at their origin, or the stored text does
  not give the hash) makes `raki check` exit 1, and no other state does.
  Its state line is on stdout, the `ok:` line is not printed and the JSON
  status is `drift`. A changed or deleted statement is never silent.
- **Only `current` is evidence.** `current=N` of the `intent:` line counts
  the sources in state `current` and no other, and `evidence` of a JSON item
  is `true` for that state only. An `unchecked` (a purged one included) or
  `replaced` source is reported, keeps exit 0 and is never counted.
- **`--strict-sources` refuses an unsafe source.** Each `unknown-host`,
  `no-visibility`, `private-unsalted`, `out-of-tree` and `overlay-tracked`
  condition is one `error:` line on stderr and the exit code is 1. Without
  the flag none of them is reported.
- **`--public` refuses a private source.** Under `--public` every source that
  the public spec file declares with `visibility private` is
  `error: private-in-public: ALIAS` on stderr and the exit code is 1. It
  is a diagnostic and not a state: with `--format json` it is one entry of
  `diagnostics` with kind `private_in_public` and severity `error`. A
  private source declared in the `--overlay-spec` file is exempt.
- **`--require-approved` refuses what nobody vouched for.** Under
  `--require-approved` a `url(...)` source line or an `.approval` file that
  is not approved is one `error: unverified: ...` line on stderr and the
  exit code is 1. Such a line reads `verified=no (REASON)` and never
  `verified=yes`: a commit without a signature, a signature by a key that is
  not allowed, and a commit authored under the name of the owner all fail.
- **`--trust-rev REV` is the trust root.** The allowed signers are read from
  the `signers` file as it is at revision `REV`, never from the working
  tree. A `signers` file that differs from its content at `REV`, in the
  working tree or at `HEAD`, is `error: signers-tampered: ...` on stderr and
  the exit code is 1, even when every commit is signed by a key that the
  changed file lists.

| Flag | Meaning |
|---|---|
| `--overlay DIR` | The overlay directory. Default: `$RAKI_OVERLAY` when set and not empty, else `.raki/overlay` under the working directory. |
| `--overlay-spec FILE` | A second spec file that starts with `extends "MODULE"`; both files are checked as one spec. Default: `$RAKI_OVERLAY_SPEC` when set and not empty. See [Two spec files](#two-spec-files---overlay-spec). |
| `--strict-sources` | Report the five conditions of the table below as errors. |
| `--public` | Report a private source of the public file as `private-in-public` (JSON diagnostic kind `private_in_public`). |
| `--require-intent` | Report every source whose statement is gone (reason `deleted at source` or `purged`) as `error: intent-lost: ALIAS (REASON)`. |
| `--require-approved` | Check the git signature behind every `url(...)` source line and every `.approval` file. Needs `--trust-rev`. See [Attestation](#attestation---require-approved-and---trust-rev). |
| `--trust-rev REV` | The git revision at which the `signers` file is read. Needs `--require-approved`. |

The flags stand before or after the spec path. A flag given twice, a value
flag without its value, an unknown flag and a second path are usage errors:
exit 2. So is `--require-approved` without `--trust-rev`, and `--trust-rev`
without `--require-approved`. An invocation that starts with a flag and
holds none of these seven (and is not `--format` alone) is
`check --coverage`, as before.

### State lines

For each `url(...)` source, in the order of the spec, stdout has one line,
then one `intent:` line, then the `ok:` line when the exit code is 0:

```text
source ALIAS: STATE[ REASON][ stated_by=HANDLE (FORM)]
intent: sources=N current=N flagged=N lost=N
```

`flagged` counts the `edited` sources, the ones that make the exit code 1;
`lost` the ones whose reason is `deleted at source` or `purged`. A spec with no `url(...)` source, checked without
`--strict-sources`, `--public` or `--require-intent`, prints the `ok:` line
alone, as it did before. There are four states: `current`, `edited`,
`unchecked` and `replaced`; the reason in parentheses says which rule
applied. The first row that applies gives the state:

| State line | When | Exit code |
|---|---|---|
| `unchecked (no quote_hash)` | The source has no `quote_hash`. | 0 |
| `replaced by ALIAS` | Another `url(...)` source of the spec has `supersedes` with the hash of this one; under `--require-approved` that source line must be approved. See [Supersession](#supersession-supersedes). | 0 |
| `unchecked (snapshot has no text)` | A baseline records the hash and its text file is gone. | 0 |
| `unchecked (salt KID not present)` | The salt that keys the hash is not in the overlay (also `legacy salt not present`, `legacy hash does not match the legacy salt`). | 0 |
| `edited (snapshot text does not match the hash)` | The text of the baseline does not give the hash of the spec. | 1 |
| `edited (deleted at source)` | The latest re-fetch record of the baseline has `state: deleted`. | 1 |
| `edited (quote changed at source)` | The text of the latest re-fetch does not give the hash. A change of spacing or line endings is not an edit. | 1 |
| `unchecked (re-fetch has no text)` | The latest re-fetch record of the baseline has `state: fetched` and its text file is gone. | 0 |
| `current` | The baseline gives the hash, and so does its latest re-fetch if there is one. | 0 |
| `unchecked (purged)` | No baseline records the hash and a tombstone names the URL and the alias. | 0 |
| `unchecked (no snapshot)` | No baseline records the hash. | 0 |

`stated_by` is shown when the source has the attribute. `(self, unverified)`
means the handle is the alias or the email of a `person` of the spec;
`(forge handle; unvouched)` is any other handle. Without
`--require-approved` raki checks no signature and prints these two forms.
On a line that is approved (see
[Attestation](#attestation---require-approved-and---trust-rev)) the forms
are `(self, verified)` and `(forge handle; vouched by PRINCIPAL)`. A forge
handle is shown and never counted as approved.

### Errors of the three flags

| Code | Flag | Condition |
|---|---|---|
| `unknown-host` | `--strict-sources` | The host of a `url(...)` source is not in the `hosts` list. |
| `no-visibility` | `--strict-sources` | A `url(...)` source has no `visibility` attribute. |
| `private-unsalted` | `--strict-sources` | `visibility private` with a `sha256:` hash. Use an `hmac:KID:HEX` hash keyed with a salt of the overlay. |
| `out-of-tree` | `--strict-sources` | A `markdown(...)` source whose path is absolute or leaves the source root through `..`. |
| `overlay-tracked` | `--strict-sources` | The overlay directory exists and `git ls-files` lists files under it: `error: overlay-tracked: N overlay file(s)`. Only here does `check` start a program (`git`). No git, no repository or an ignored overlay is no error. |
| `private-in-public` | `--public` | The public file declares a source with `visibility private`. In JSON the diagnostic has kind `private_in_public`; every other code of this table has kind `source`. |
| `intent-lost` | `--require-intent` | The statement of a source is gone: its state line reads `edited (deleted at source)` or `unchecked (purged)`. |

Each is `error: CODE: ALIAS ...` on stderr and exit 1.

### Attestation: `--require-approved` and `--trust-rev`

A hash proves that the quoted words did not change. It does not prove who
vouched for the claim. `raki check SPEC --require-approved --trust-rev REV`
checks that with git signatures. raki holds no key
and signs nothing: **key custody stays with the operator**, and raki can
only check a signature and say what it found. Without `--require-approved`
`raki check` starts no `git` process for this and prints what it printed
before.

**The trust root.** The spec names the file of allowed signers with
`signers "PATH"` (see [`signers`](../reqspec.md#url-sources-hosts-and-signers)),
relative to the directory of the spec file that holds the line. The file
has the format of `gpg.ssh.allowedSignersFile` of git: one
`PRINCIPAL KEYTYPE KEY` line per signer. raki reads it with
`git show REV:PATH` in the repository of that spec file and hands this
content, and no other, to the signature check of git. The copy in the
working tree is never the trust root. **`REV` must be a revision the agent
cannot push to**: a protected branch of the remote, a signed tag, or a
commit id that a person wrote down. A `REV` that the agent can move gives
no protection.

One `error:` line and exit 1, with no line reading `verified=yes`, when:

| Error | When |
|---|---|
| `attestation: the spec has no signers line` | The spec has no `signers "PATH"` declaration. |
| `attestation: cannot resolve --trust-rev REV ...` | `REV` names no commit of the repository, the spec is in no git repository, or `git` cannot be started. |
| `attestation: cannot read signers PATH at REV` | The file is not there at `REV`. |
| `signers-tampered: PATH ...` | The `signers` file in the working tree, or at `HEAD`, differs from its content at `REV` or is missing. Lines are still judged by the signers at `REV`. |

**A source line.** A `url(...)` source line is approved when the commit that
`git blame` names as the last to touch that line has a good ssh signature
under the signers at `REV`, and the principal of the signature is the email
of a `person` of the spec. Only ssh signatures are checked. The state line
then ends with the commit, the principal and `verified=yes`:

```text
source ALIAS: STATE[ REASON][ stated_by=HANDLE (FORM)] commit=SHORT signer=PRINCIPAL verified=yes
source ALIAS: STATE[ REASON][ stated_by=HANDLE (FORM)] verified=no (REASON)
```

A line that is not approved adds `error: unverified: ALIAS (REASON)` on
stderr, when the signers were read; when the trust root cannot be read the
lines read `verified=no (no trusted signers)` and stderr has only the one
`attestation:` error, no `unattested` error per line or approval. The reasons:

| Reason | When |
|---|---|
| `unsigned commit SHORT` | The commit has no signature that git can check. The author name of a commit proves nothing. |
| `signer not in allowed signers, commit SHORT` | The signature is good, and its key is not in the signers at `REV`. |
| `bad signature, commit SHORT` | The signature does not match the commit. |
| `signature not good (git status X), commit SHORT` | git reports another signature status `X` that is not good. |
| `signature could not be checked, commit SHORT` | git could not check the signature. |
| `principal PRINCIPAL is not a declared person, commit SHORT` | The key is allowed, and no `person` of the spec has that email. |
| `line is not committed` | The line is new or changed in the working tree. |
| `no commit for the line` | `git blame` failed: no repository, a file git does not track, or no `git`. |
| `no trusted signers` | The trust root could not be read (first three rows of the table above). |

A line of the `--overlay-spec` file, or of a spec that starts with
`extends`, is blamed and checked by running git in the directory of that
file. A public spec and an overlay spec that live in two git repositories
are each judged by the commits of their own repository, against the same
signers.

**An approval.** Every `*.approval` file in `proposals/` of the store
(`.hueraki/store` under the working directory) is checked. It is approved
when the commit that added the file has a good signature under the signers
at `REV` and the principal is the email of the person whose alias is
`approved-by` ([Approver identity](#approver-identity---by-the-alias-and-verified)). stdout has one line per file (`approval PROPOSAL-ID: unverified (legacy)` for a record that holds an email):

```text
approval PROPOSAL-ID: commit=SHORT signer=PRINCIPAL verified=yes
approval PROPOSAL-ID: verified=no (REASON)
approval PROPOSAL-ID: tampered (REASON)
```

| Error on stderr | When |
|---|---|
| `unverified: PROPOSAL-ID (REASON)` | The file is not committed (`approval is not committed`), the commit that added it fails as in the table of reasons above, the principal is not the email of the approver (`signed by PRINCIPAL, not by approved-by WHO, commit SHORT`), `approved-by` is an alias of no declared person (`approved-by WHO is not a declared person`), or it is an email address (`legacy: approved-by is an email address, not a person alias`), or the file has no `approved-by` line (`not an approval record with approved-by`). |
| `tampered: PROPOSAL-ID (modified by commit SHORT)` | A later commit changed the file, whoever signed it. An approval record is written once. |
| `tampered: PROPOSAL-ID (modified in the working tree)` | The file differs from its committed content. |

Every error is exit 1. When no source is flagged the JSON status is
`source_error` and the lines are in `diagnostics`; a flagged source still
gives `drift`. In JSON each item gains `verified` (boolean) with
`verified_commit` and `verified_by` when it is `true`, or `verified_detail`
(the reason) when it is `false`; `summary` gains `verified`, `approvals` and
`approvals_verified`. None of these fields is there without
`--require-approved`.

What this does not cover: raki trusts the `git` and `ssh-keygen` programs it
finds, and it trusts `REV`. It overrides `gpg.ssh.allowedSignersFile` and
the signature programs of the git configuration for its own calls, so a
repository configuration cannot name another signers file or another
verifier. It writes the signers content of `REV` to a private temporary
file for git and removes it; it writes nothing else.

### Two spec files: `--overlay-spec`

Three rules hold for every call with an overlay spec:

- **An id declared in both files is refused.** A `source`, `person` or
  `priority` id, or a claim name, that the public file declares and the
  overlay file declares again makes `raki check` exit 1 with empty stdout.
  Stderr reads
  `overlay-collision: KIND "ID" (public line N, overlay line M)` and the
  JSON status is `parse_error`. The redeclared id is never bound: there is
  no precedence between the two files and no "last wins".
- **A private source never goes into the public spec.** `raki propose`
  never writes a candidate that declares or cites a `visibility private`
  source to the public spec. Such a candidate is routed to the overlay spec;
  `--into public` for it is a usage error, exit 2, with no report on
  stdout, no stored proposal and no changed spec file.
- **A solver command solves both files as one spec.**
  `raki conflicts` with an overlay spec solves the claims
  of the public file and of the overlay file as one spec, parsed once. It
  never report a result of the public file alone: a claim of the overlay
  file that contradicts a claim of the public file is a conflict.

`raki check public.reqspec --overlay-spec overlay.reqspec` checks both files
as one spec, the public file first. The overlay file starts with
`extends "MODULE"` (see [`extends`](../reqspec.md#extends)), where `MODULE`
is the module of the public file, and may cite its people, priorities and
sources. The counts of the `ok:` line cover both files. A diagnostic of an
overlay line is printed under `invalid ReqSpec: OVERLAY-FILE` with the line
number in that file. An overlay file that does not start with `extends`, or
that extends another module, is exit 1 with a message that names both files;
one that cannot be read is exit 2. A file that starts with `extends` can
also be checked alone, `raki check overlay.reqspec`, when it cites nothing
of the public file.

**`check` parses, the solver commands solve.** `raki check` with an overlay
spec parses the two files and does not solve them: it says `ok` for an
overlay claim that contradicts a public claim. It prints one note on stderr
that says so, once the two files parse as one spec, in text and in JSON
mode; stdout and the exit code are what they were:

```
raki check: note: --overlay-spec OVERLAY-FILE is parsed with PUBLIC-FILE, not solved; run `raki conflicts PUBLIC-FILE --overlay-spec OVERLAY-FILE` to find conflicts between the two files
```

`raki conflicts` takes the same
`--overlay-spec FILE`, before or after the path. It joins and parse the two
texts as `check` does and solve the result once, so the output is the one of
a single spec with the claims of both files: the conflict and exit 1 from
`conflicts` (`status=Unsat` with `--explain`), for a pair of files that
contradict each other. An `overlay-collision`, an overlay file that does not
start with `extends` or that extends another module (exit 1) and one that
cannot be read (exit 2) have the wording and the exit codes of `check`, and
nothing is solved. `--overlay-spec` without a value or given twice is a
usage error, exit 2. Without an overlay spec the command prints what
it printed. `rank`, `show`, `lineage REQSPEC-PATH NODE-ID`, `inbox`
and `drift --from A --to B` read one spec file: they refuse `--overlay-spec` with
exit 2 and do not read the variable. The line number in an assertion label
(`claim_x::assertion_line_N`) of an overlay claim counts the lines of the
joined text: the lines of the public file plus the line in the overlay file.

**Where the overlay spec comes from.** `--overlay-spec FILE`, else the
environment variable `RAKI_OVERLAY_SPEC` when it is set and not empty. The
flag wins over the variable; an unset or empty variable changes nothing. A
run with only the variable prints the same stdout and stderr and has the
same exit code as the same run with the flag. The variable is read by the
spec form of `check`, by `propose` and by
`conflicts`, and by no other command. The MCP server passes
its environment to the commands it runs, so with the variable set its
`check`, `propose` and `conflicts` tools read the overlay spec too.

**Add-only.** The overlay file adds declarations and never redefines one.
The two texts are joined and parsed once. In the `overlay-collision` line,
`KIND` is `source`, `person` or `priority`, or for a claim the keyword
before the name in the overlay header (`requirement`, `policy` or
`regulatory`); `N` and `M` are line numbers in each file's own numbering.
The line stands under `invalid ReqSpec: OVERLAY-FILE` without a `line M:`
prefix, and in JSON it is one string of `diagnostics`, as printed. An id
repeated inside one file is still
`duplicate KIND "ID" (first at line N)` with the line numbers of that file,
and a claim name repeated inside one file stays legal.

**Sources of the overlay file** have origin `overlay`: `origin` of the JSON
item says so in every run. Under `--require-approved` they are blamed by git
in the directory of the overlay file, so the overlay spec can live in
another repository, and their state line carries `origin=overlay` before
the commit. Without `--require-approved` the state line is the one of a
public source. Under `--public` they are not reported as
`private-in-public` (no `private_in_public` diagnostic).

**`intent CLAIM source ALIAS`** in the overlay file adds a source of the
overlay to a claim of the public file without restating the claim; see
[The `intent` statement](../reqspec.md#the-intent-statement). The same
overlay file checked alone reports the unknown claim on the line of the
statement.

### `propose` with an overlay spec

```
raki propose REQSPEC-PATH --claims FILE|- [--overlay-spec FILE] [--into public|overlay] [--record ...]
```

`propose` reads the overlay spec from `--overlay-spec FILE`, else from
`$RAKI_OVERLAY_SPEC`. The candidate is then the public text, the overlay
text and the candidate, joined and parsed once, with the collision rules
above between the two files. `--into public|overlay` names the file the
candidate is for.

A candidate is **private** when it declares a `url(...)` source with
`visibility private`, or when one of its claims or `intent` lines cites a
source that the candidate, the public file or the overlay file declares
private.

| Candidate | `--into` | Overlay spec | Result |
|---|---|---|---|
| private | `public` | any | exit 2 |
| private | none or `overlay` | none | exit 2, the message contains `private source needs --overlay-spec` |
| private | none or `overlay` | given | target `overlay` |
| not private | `overlay` | none | exit 2 |
| not private | `overlay` | given | target `overlay` |
| not private | none or `public` | any | target `public` |

A candidate with an `intent` statement goes to the overlay like a private
one. `--into` twice, without a value or with another value is exit 2. In
every exit 2 case stdout carries no report (with `--format json`, the
`usage_error` envelope), `--record` stores no proposal and no spec file
changes.

When an overlay spec is configured or `--into` is given, the report names
the target: the text line `target: public` or `target: overlay` after the
`fragment:` line, and `"target"` in the JSON `summary`. Without both, the
output is what it was. A candidate for the public spec must also parse with
the public file alone. A candidate id that the public file declares is
`overlay-collision: KIND "ID" (public line N, claims line F)` when an
overlay spec is configured; one that the overlay file declares is
`duplicate KIND "ID" (first at line M of the overlay spec)`.

With `--record`, a proposal routed to the overlay ends its proposal record
with the lines `target: overlay`, `overlay-spec: PATH`, `overlay-version: V`
and `overlay-sha256: H`; `spec`, `spec-version` and `spec-sha256` are those
of the public file. The response of `propose --record` gains `target`,
`overlay_spec` and `overlay_version` (text: the line
`overlay_spec=PATH overlay_version=V` before `next=`). `raki approve` and
`raki apply` exit 2 with both files
unchanged when either file changed after `propose`. `raki apply` appends the
candidate to the overlay file only and leaves the public file byte-identical;
its response gains `target`, `overlay_spec`, `old_overlay_version` and
`new_overlay_version` (text: one more line with these four). A proposal for
the public spec has the record and the `apply` behaviour it had.

<!-- doc-test: fresh-dir -->
```sh
cat > public.reqspec <<'EOF'
module shop
person al {
  email = "al@example.com"
}
priority P0 = 0
source ask = url("https://example.com/issues/7") visibility public
requirement red_cta
  owner al
  priority P0
  source ask
{
  subject checkout.cta
  must design_ui.color == red
}
EOF
cat > overlay.reqspec <<'EOF'
extends "shop"
source note = url("https://example.com/private/1") visibility private
intent red_cta source note
EOF
cat > collide.reqspec <<'EOF'
extends "shop"
source ask = url("https://example.com/private/2") visibility private
EOF
cat > private.frag <<'EOF'
source memo = url("https://example.com/private/3") visibility private
EOF
raki check public.reqspec --public   # exit 0
raki check public.reqspec --public --overlay-spec overlay.reqspec   # exit 0
# stdout: source note: unchecked (no quote_hash)
# stdout: ok: module=shop people=1 sources=2 segments=2 claims=1
raki check overlay.reqspec   # exit 1
# stderr: line 3: intent: unknown claim "red_cta"
raki check public.reqspec --overlay-spec collide.reqspec   # exit 1
# stderr: overlay-collision: source "ask" (public line 6, overlay line 2)
raki check public.reqspec --overlay-spec collide.reqspec --format json   # exit 1
# stdout: "status":"parse_error"
# stdout: "diagnostics":[{"kind":"parse","file":null,"line":null,"severity":"error","message":"overlay-collision: source \"ask\" (public line 6, overlay line 2)"}]
raki conflicts public.reqspec --overlay-spec collide.reqspec   # exit 1
# stderr: overlay-collision: source "ask" (public line 6, overlay line 2)
raki conflicts public.reqspec --overlay-spec collide.reqspec --format json   # exit 1
# stdout: "status":"parse_error"
raki conflicts public.reqspec --overlay-spec overlay.reqspec --explain   # exit 0
# stdout: status=Sat
raki conflicts public.reqspec --overlay-spec   # exit 2
raki propose public.reqspec --claims private.frag   # exit 2
# stderr: private source needs --overlay-spec
raki propose public.reqspec --claims private.frag --overlay-spec overlay.reqspec --into public   # exit 2
raki propose public.reqspec --claims private.frag --overlay-spec overlay.reqspec   # exit 0
# stdout: target: overlay
raki propose public.reqspec --claims private.frag --into overlay   # exit 2
```

### JSON

`items` holds one object per `url(...)` source, in the order of the spec:

| Field | Type | Meaning |
|---|---|---|
| `alias` | string | The source alias. |
| `url` | string | The URL of the source. |
| `state` | string | `current`, `edited`, `unchecked` or `replaced`. Never the reason. |
| `origin` | string | `overlay` for a source declared in the `--overlay-spec` file or in a spec that starts with `extends`; else `public`. |
| `evidence` | boolean | `true` exactly when `state` is `current`. |
| `detail` | string | Only when there is a reason: the text in parentheses of the state line, or `by ALIAS` for `replaced`. |
| `stated_by`, `stated_by_kind` | strings | Only when the source has `stated_by`: the handle, and `self` or `forge_handle`. |

`status` is `ok` for exit 0, `drift` when a source is flagged, and
`source_error` when no source is flagged and a flag reports an error
(`--require-approved` included). The
error lines are in `diagnostics` without the `error: ` prefix; the kind is
`private_in_public` for a `private-in-public` line and `source` for every
other one. A record of
the overlay that does not parse is `malformed_input`, exit 2; an overlay
file that cannot be read is `missing_input`, exit 2. Neither ever yields
`current`.

The schema is `raki.spec-report.v1`. `summary` carries the counts of the
`intent:` line under the keys `url_sources`, `current`, `flagged` and
`lost`, and `evidence` of an item is `true` exactly for state `current`.

<!-- doc-test: fresh-dir -->
```sh
cat > quote.txt <<'EOF'
The checkout button must stay red.
EOF
cat > spec.reqspec <<'EOF'
module shop
hosts example.com
person al {
  email = "al@example.com"
}
priority P0 = 0
source ask = url("https://example.com/issues/7") quote_hash "sha256:29983331a52333fb45c0d2aa59ba579a04009257fd0a8746433d8b197e8641fa" role intent visibility public stated_by al
source link = url("https://example.com/issues/8")
requirement red_cta
  owner al
  priority P0
  source ask
{
  subject checkout.cta
  must design_ui.color == red
}
EOF
raki check spec.reqspec --overlay overlay   # exit 0
# stdout: source ask: unchecked (no snapshot) stated_by=al (self, unverified)
mkdir -p overlay/snap overlay/refetch
cp quote.txt overlay/snap/0123456789abcdef0123456789abcdef.txt
cat > overlay/snap/0123456789abcdef0123456789abcdef.meta <<'EOF'
schema: raki.snap.v1
url: https://example.com/issues/7
alias: ask
quote-hash: sha256:29983331a52333fb45c0d2aa59ba579a04009257fd0a8746433d8b197e8641fa
visibility: public
snapped-on: 2026-12-11
EOF
raki check spec.reqspec --overlay overlay   # exit 0
# stdout: source ask: current stated_by=al (self, unverified)
# stdout: source link: unchecked (no quote_hash)
# stdout: intent: sources=2 current=1 flagged=0 lost=0
# stdout: ok: module=shop people=1 sources=2 segments=2 claims=1
raki check spec.reqspec --overlay overlay --strict-sources   # exit 1
# stderr: error: no-visibility: link
raki check spec.reqspec --overlay overlay --strict-sources --format json   # exit 1
# stdout: "status":"source_error"
# stdout: {"alias":"ask","url":"https://example.com/issues/7","state":"current","origin":"public","evidence":true,"stated_by":"al","stated_by_kind":"self"}
cat > overlay/refetch/0123456789abcdef0123456789abcdef.1.meta <<'EOF'
schema: raki.snap-refetch.v1
url: https://example.com/issues/7
fetched-on: 2026-12-12
state: deleted
EOF
raki check spec.reqspec --overlay overlay   # exit 1
# stdout: source ask: edited (deleted at source) stated_by=al (self, unverified)
# stdout: intent: sources=2 current=0 flagged=1 lost=1
raki check spec.reqspec --overlay overlay --format json   # exit 1
# stdout: "status":"drift"
raki check spec.reqspec --public --public   # exit 2
raki check spec.reqspec --overlay   # exit 2
raki check spec.reqspec --require-approved   # exit 2
raki check spec.reqspec --trust-rev main   # exit 2
raki check spec.reqspec --overlay overlay --require-approved --trust-rev main   # exit 1
# stderr: error: attestation: the spec has no signers line
# stdout: source ask: edited (deleted at source) stated_by=al (self, unverified) verified=no (no trusted signers)
raki check spec.reqspec --overlay-spec missing.reqspec   # exit 2
```

## Source repair: `raki source repin`

A pinned markdown source (`hash` clause, see [Pinned sources](#pinned-sources))
breaks in two ways: its file is moved or renamed, and `drift --from A --to B` exits
2 with `is missing under the source root`; or its cited lines are edited,
and `drift --from A --to B` exits 1. `raki source repin` repairs the first and
`raki source repin` the second. Both only read the
spec file.

One rule holds for both commands:

- **A source repair never writes the spec.** A `source repin` or
  `source repin` call leaves the spec file byte for byte unchanged, with or
  without `--write`. The most a call does is store one pending proposal
  under `proposals/` of the store directory. Only `raki apply` of that
  proposal, after `raki approve`, writes the spec, and it keeps every gate
  of [Proposals](#proposals): the approval token, exit 2 for a spec that
  changed since the proposal was stored, and one `apply` per proposal.

### `source repin` without `--spec` (bulk)

```
raki source repin REQSPEC-PATH [--source-root DIR] [--write [--store DIR]]
```

The command looks at the markdown sources of `REQSPEC-PATH` that have a
`hash` clause and whose path is missing under the source root. The source
root is the one of `drift --from A --to B`: `--source-root DIR`, else the nearest
ancestor of the spec file with `.hueraki/`, else the working directory. A
source without a `hash` clause, and a source whose file is there, is not
looked at.

For each such source it reads the files that `git ls-files` lists under the
source root, and keeps the ones whose lines `A..B` (the line range of the
source) have the pinned digest, the digest `raki source hash` prints. A file
that git does not track is never a candidate.

- Exactly one file matches: the source is relocatable. Stdout has one line,
  `source ALIAS: OLD-PATH -> NEW-PATH`, with `NEW-PATH` relative to the
  source root.
- No file matches, or more than one: stderr names the alias, and for several
  matches every candidate path. No candidate is chosen. The exit code is 2
  and with `--write` no proposal is stored for the call, also not for the
  other sources of the spec.

Without `--write` the command creates and changes no file. With `--write`
it takes `store.lock`, stores one pending proposal and prints
`proposal=PROPOSAL-ID`, `spec_hash=V` and `next=approve` after the source
lines. The candidate text of the proposal is the spec with the path string
of each relocated `source` line replaced, and no other byte changed: alias,
`lines A..B` and the `hash` value stay. A spec with no missing pinned source
is exit 0 with empty stdout and no proposal.

### `source repin ALIAS --spec` (single alias)

```
raki source repin ALIAS --spec REQSPEC-PATH [--source-root DIR] [--store DIR]
```

The command reads lines `A..B` of the file of the pinned markdown source
`ALIAS`, under the same source root and with the same confinement as
`drift --from A --to B`, and compares their digest with the pin.

- The digests differ: stdout has
  `source ALIAS: PATH lines A..B hash OLD-DIGEST -> NEW-DIGEST`, then
  `proposal=PROPOSAL-ID`, `spec_hash=V` and `next=approve`. One pending
  proposal is stored under `store.lock`. Its candidate text is the spec with
  the 16 hex digits of the `hash` clause of that source replaced, and no
  other byte changed.
- The digests are equal: stdout has
  `source ALIAS: PATH lines A..B hash OLD-DIGEST unchanged`, the exit code is
  0 and no proposal is stored.

A refusal is one stderr line that names the alias, with no proposal stored.

### Proposal files of a source repair

A source repair is stored as a proposal of [Proposals](#proposals) with one
more line at the end of the proposal record, `rewrite: source-lines`. For
such a proposal `proposals/PROPOSAL-ID.fragment` holds the edits, one per
line: `path ALIAS NEW-PATH` or `hash ALIAS NEW-DIGEST` (for the citation edits of [Supersession](#supersession-supersedes), `cite CLAIM OLD-ALIAS NEW-ALIAS`). `fragment-sha256`
is the digest of that file and `candidate-sha256` the digest of the
rewritten spec. `raki apply` builds the candidate again from the spec and
the edits and writes it only when it has the recorded digest. A proposal
record without the `rewrite` line is read as before: its candidate is the
spec followed by the candidate.

### Exit codes of `raki source`

| Exit | Meaning |
|---|---|
| 0 | bulk `repin`: every missing pinned source has exactly one match (or none is missing). `repin`: a proposal was stored, or the pin is current. `--help`. |
| 2 | An error; stdout is empty. Usage error: no or an unknown subcommand, a missing `REQSPEC-PATH`, `ALIAS` or `--spec`, an unknown flag, a flag given twice, a flag without its value, `--store` without `--write` (bulk `repin`), a trailing argument. Malformed input: the spec does not parse. `repin`: `ALIAS` is not declared, is not a markdown source with a `hash` clause, or its line range is not in the file. Missing input: the spec or the source root cannot be read, or the tracked files cannot be listed. bulk `repin`: a missing pinned source has no match or several, or its one match is a path that cannot be written between the quotes of `markdown("...")` (empty, surrounding whitespace, a control character or `"`). `repin`: the file is missing, outside the source root, not a regular file or unreadable. IO error: the proposal files cannot be written. Busy: `store.lock` is held by a running process; nothing was written. |

```sh
raki source   # exit 2
raki source repin   # exit 2
raki source repin some_alias --spec   # exit 2
raki source repin --help   # exit 0
```

## Approver identity: `--by`, the alias and `verified:`

`raki approve --by WHO` names the approver, and the approval record that it
writes is a file of a tree that may become public.
One rule holds for every `approve` call:

- **An approval record holds the alias, never the email.** When `--by` is
  the alias or the email address of a `person` of the spec the proposal is
  for, the `approved-by` line of the `.approval` file that `approve` writes
  is the alias of that person. The file holds no email address of a
  declared person, whichever of the two forms the caller gave.

`WHO` is the alias of a person (`--by alice` for `person alice { ... }`) or
an email address. Any other value, `Alice Product` for one, is a usage
error: exit 2 and nothing written. The people are those of the spec the
proposal was checked against; for a proposal that `propose` routed to an
overlay spec, a person declared in the public file or in the overlay file
counts.

- `--by` is the alias or the email of a declared person: the alias is what
  the record, `approved_by` of the JSON response, `approved_by=` of the text
  line and `allowed_by=` of a `priority_raised:` line hold.
- `--by` names nobody the spec declares: the approval is still recorded,
  with the value as given, exit 0, and stderr has one line
  ``warning: --by `WHO` is not a declared person of SPEC; ...``. In JSON
  mode the line is in `diagnostics`. This guards against a typo. It proves
  nothing about who ran the command, and no check of raki counts a record
  whose `approved-by` is an email address as approved.
- The proposal declares or extends a `term`: it is approved like any
  other proposal, and the two cases above hold for it as they are. The owner
  that the `term` line names is not asked
  ([Adding attributes to a term](#adding-attributes-to-a-term-propose-approve-and-apply)).

**`verified:`.** A record that was just written is in no commit, so no
signature vouches for it. A successful `approve` says so: between the
`approved_by=` line (and its `priority_raised:` lines) and `next=apply`,
the text output has the line

```text
verified: no -- sign the commit that applies this proposal (allowed signer required)
```

and the JSON response has `"verified":false` and `"verified_detail":"sign
the commit that applies this proposal (allowed signer required)"`, both
before `token`. The response recorded for an `--idempotency-key` carries
both fields too; a response recorded by an older raki replays as it was
recorded. The approval becomes approved when the commit that adds
the `.approval` file is signed by an allowed signer whose principal is the
email of the approver; `raki check --require-approved --trust-rev REV` is
what reads that (see
[Attestation](#attestation---require-approved-and---trust-rev)).

**Under `--require-approved`.** `approved-by` of a record is read as a
person alias. The record is approved when the commit that added the file
has a good signature under the signers at `REV` and the principal of the
signature equals the email of the declared person with that alias. An
alias that no `person` of the spec has reads `verified=no (approved-by WHO
is not a declared person)`.

A record whose `approved-by` is an email address was written before this
rule. It is reported, and it is never rewritten:

```text
approval PROPOSAL-ID: unverified (legacy)
```

with `error: unverified: PROPOSAL-ID (legacy: approved-by is an email
address, not a person alias)` on stderr and exit 1. It never reads
`verified=yes`, also when the commit that added it is signed by an allowed
signer whose principal is that email. In JSON `approvals_verified` of
`summary` does not count it. `apply` still accepts a proposal whose
approval record holds an email. No command of raki changes an existing
`.approval` file.

```sh
raki approve --proposal prop-0123456789abcdef0123456789abcdef --by "Alice Product"   # exit 2
# stderr: raki approve: --by `Alice Product` is neither an email address nor a person alias
raki approve --proposal prop-0123456789abcdef0123456789abcdef --by alice --store no-such-store   # exit 2
# stderr: raki approve: no proposal prop-0123456789abcdef0123456789abcdef in no-such-store
```

## Supersession: `supersedes`

A statement that legitimately changed gets a new `url(...)` source line with
`supersedes "QUOTE-HASH"`, the `quote_hash` of the source it replaces
. The older source then reads `replaced by ALIAS`
instead of `edited`. Four rules hold:

- **Under `--require-approved` only an approved successor supersedes.**
  When the `source` line of the successor is not `verified=yes`, the older
  source never reads `replaced`: it gets the state it would have with no
  successor, stderr has `warning: successor ALIAS unverified (REASON) for
  OLDER-ALIAS; not superseded`, and the exit code is 1.
- **A `supersedes` that cannot be resolved fails the check.** A
  `supersedes` value that is the `quote_hash` of no `url(...)` source of the
  checked spec is `error: supersedes-unknown: ALIAS ...` on stderr, a loop
  of `supersedes` values is `error: supersedes-cycle: ALIAS -> ALIAS...`,
  and the exit code is 1, with or without flags. A cycle is one line that
  names each member once, never one line per member.
- **A claim that cites only replaced sources is reported.** When every
  source a claim cites is in state `replaced`, `raki check` prints
  `claim NAME: evidence: superseded-only` on stdout. The line is a report:
  it never changes the status or the exit code.
- **A successor citation is written only by `apply`.** A
  `raki propose --cite-successors` call leaves every spec file byte for
  byte unchanged, with or without `--record`. The most a call does is store
  one pending proposal; only `raki apply` of that proposal, after
  `raki approve`, replaces the cited alias, with every gate of
  [Proposals](#proposals).

### Which source supersedes

Without `--require-approved` a source whose `quote_hash` is the
`supersedes` value of another `url(...)` source of the checked spec reads
`replaced by ALIAS`, whatever the overlay holds; `check` starts no
program for it. Under `--require-approved --trust-rev REV` the successor
must also be approved (see
[Attestation](#attestation---require-approved-and---trust-rev)). The
warning of an not approved successor is in JSON `diagnostics` too, with its
`warning: ` prefix, and the `error: unverified: ALIAS (REASON)` line of the
successor stays. When several sources supersede one hash, the first by
alias that may supersede is named.

A replaced source is neither flagged nor lost and is not evidence: it is
counted in none of `current`, `flagged` and `lost`, its JSON item has
`"evidence":false` and `--require-intent` reports nothing for it. It stays
`replaced` after a `deleted` re-fetch and after a purge of the old
baseline, because the old `source` line still carries the
hash. A tombstone holds no hash and is never matched.

| Case | Older source | Exit code |
|---|---|---|
| Edited at source, no successor | `edited (quote changed at source)` | 1 |
| Successor, no `--require-approved` | `replaced by ALIAS` | 0 |
| Approved successor under `--require-approved` | `replaced by ALIAS` | 0 |
| Not approved successor under `--require-approved` | as with no successor | 1 |
| `supersedes-unknown` or `supersedes-cycle` | as with no successor | 1 |

### The two errors

| Code | Condition | Stderr line |
|---|---|---|
| `supersedes-unknown` | The `supersedes` value of `ALIAS` is the `quote_hash` of no `url(...)` source of the checked spec (with `--overlay-spec`: of both files). | `error: supersedes-unknown: ALIAS (supersedes names the quote_hash of no url source of the spec)` |
| `supersedes-cycle` | Sources supersede each other in a loop, or a source names its own hash. | `error: supersedes-cycle: A -> B -> C` |

Each arrow of the cycle line reads "supersedes"; the line starts with the
member that comes first in the spec, and a source that names its own hash
reads `A -> A`. No member of a cycle reads `replaced`. Both errors are in
JSON `diagnostics` without `error: `; the status is `source_error`, or
`drift` when a source is also flagged. Neither needs a flag.

### `superseded-only` claims

The cited sources of a claim are the `source` line of its header and the
`intent CLAIM source ALIAS` statements of the overlay spec. A claim that
cites at least one source, all of them `url(...)` sources in state
`replaced`, gets one line after the `source` lines and before the
`intent:` line:

```text
source old_ask: replaced by new_ask
source new_ask: current
claim checkout_copy: evidence: superseded-only
intent: sources=2 current=1 flagged=0 lost=0
```

A claim that also cites a source in another state, or a `markdown(...)`
source, gets no line. With `--format json` the `summary` has the key
`superseded_only` whenever at least one source is replaced: an array of
objects with `claim` (the claim name), `sources` (the cited aliases) and
`evidence` (always `superseded-only`).

### `propose --cite-successors`

```text
raki propose REQSPEC-PATH --cite-successors [--overlay-spec FILE] [--into public|overlay] [--record [--store DIR]]
```

This form takes no `--claims`. For every citation of a `superseded-only`
claim stdout has

```text
claim NAME: source OLD-ALIAS -> SUCCESSOR-ALIAS
```

where the successor is the last source of the supersession chain that is
not itself replaced. Supersession is judged without attestation. A spec
with no such claim gives empty stdout and exit 0.

With `--record` the edits are stored as one pending proposal and stdout
ends with `proposal=ID`, `spec_hash=V` and `next=approve` (for the
overlay spec, `overlay_spec=PATH overlay_version=V` before `next=`). The
proposal is a rewrite proposal (see
[Proposal files of a source repair](#proposal-files-of-a-source-repair)):
its candidate file holds one line `cite CLAIM OLD-ALIAS SUCCESSOR-ALIAS`
per edit. `raki apply` replaces the alias word of the `source OLD-ALIAS`
line of the claim header, and of `intent CLAIM source OLD-ALIAS` lines,
and copies every other byte.

One proposal writes one file. `--into public|overlay` selects the edits of
one file; `--record` without `--into` is exit 2 when the public file and
the overlay spec both have edits. Once the citations of one file point at
their successors the claim cites a source that is not replaced, is no
longer `superseded-only`, and its other citations are no longer offered.

| Exit | Meaning |
|---|---|
| 0 | The offer was printed, a proposal was stored, or there is nothing to offer. |
| 1 | The spec does not parse. |
| 2 | An error. Usage error: `--claims` with `--cite-successors`, a flag given twice, an unknown flag, `--store` without `--record`, a missing path; `--record` with edits in both files and no `--into`; an edit that would write the alias of a `visibility private` successor into the public spec file. Stdout is empty and nothing is stored. Malformed input: the spec with the edits does not parse, or differs in more than the cited aliases; nothing is stored. Missing input: a spec file cannot be read. IO error or busy: the proposal files cannot be written; `store.lock` is held. |

## MCP `approve` and attestation

The description of the MCP `approve` tool ends with the sentence "An
approval given through MCP is not approved.": the record says `via: pipe`,
the `by` value is a claim of the caller, and the applied line counts as
approved only when an allowed signer signs the commit that applies it (see
[Approver identity](#approver-identity---by-the-alias-and-verified)).

## Input files of `propose`, `approve` and `apply`

A spec, overlay spec or claims file that is not a regular file is not read:
`raki propose` (with or without `--record`), `raki approve` and `raki apply`
exit 2 with status `missing_input` and a message that says `not a regular
file`. Claims text longer than 8 MiB (8388608 bytes), from a file or from
standard input, is exit 2 with status `missing_input`, and is never cut short
and used.

The check follows symlinks: a symlink to a regular file is read, and a
FIFO, a device, a directory or a symlink to one is refused before it is
opened. So a command that holds `store.lock` does not wait for a writer that
never comes. A shell process substitution (`--claims <(...)`) is a FIFO too:
pipe the text to `--claims -` instead. `--claims -` reads standard input of
any kind, up to the same cap; the message names the cap.

A refused `propose` stores no proposal. A refused `approve` writes no
approval record and prints no token, and a refused `apply` does not consume
the proposal. The files under `proposals/` that `approve` and `apply` read
must be regular files as well; one that is not gives the status of a
proposal file that cannot be read: `io_error` for the proposal record and
the approval record, `malformed_input` for the stored candidate.

The same holds for the other files these commands read while they hold
`store.lock`. A key record (see [Idempotency keys](#idempotency-keys)) that is
not a regular file is `malformed_input`. A text of the overlay that is not a
regular file cannot be checked, so `propose` is `refused`
(see [The quote overlay](#the-quote-overlay)).

## Name check of `propose`

[ADR-0027](../adr/0027-fragment-name-check-and-vocabulary.md). The solver compares two assertions only when they are
the same attribute under overlapping subjects
([ADR-0026](../adr/0026-conflict-identity-by-full-attribute-id.md)). A
candidate written in names the spec does not use is compared with nothing,
and "no conflict" then says nothing. `raki propose` reports such names.

### The vocabulary

The vocabulary is read from the claims of the spec, whatever their status:

- an **entity** is the name after `subject` of a claim, or the type of the
  `forall` line of a claim that has at least one assertion;
- an **attribute** is the full attribute id of an assertion ([ADR-0026](../adr/0026-conflict-identity-by-full-attribute-id.md)
  section 1: `b.color` under `forall b : design_ui.Button` is
  `design_ui.Button.color`), with the entities of its block.

One rule does not read every claim: the rule of
[A term under a new full type](#a-term-under-a-new-full-type) reads only the
claims in force, those whose status is not `rejected`, `superseded` or
`waived`. The names of a claim that is not in force stay known names; such a
claim only does not make its full type a type in use.

The vocabulary also holds the declarations of the spec
([ReqSpec: Terms and enums](../reqspec.md#terms-and-enums-term-attr-enum)),
whether a claim uses them or not:

- a declared **term** is a known `forall` type: a `forall` type names the
  term whose name is its last segment (`accounts.ResetLink` and `ResetLink`
  both name the term `ResetLink`). This holds only while no claim in force
  uses the term under another full type, see
  [A term under a new full type](#a-term-under-a-new-full-type);
- an `attr` of a declared term is a known attribute of every `forall` block
  whose type names that term;
- a declared **enum** name is a known `forall` type by the same rule.

The declarations are read from the spec, from the `--overlay-spec` file and
from the candidate itself. A declared term, enum or `attr` gives no
`unknown_entity` or `unknown_attribute` for that name, save for the rule of
[A term under a new full type](#a-term-under-a-new-full-type), which holds
for a term of the spec and for one the candidate declares: when claims in
force of the base use that term name only under other full types, a block of
the candidate under a new full type still gets `unknown_entity`. A declared
name can still get `not_under_subject` or `no_subject`
([Name warnings](#name-warnings)). The vocabulary is a union: an attribute
that the term does not declare and that a claim of the spec already uses
under the same `forall` type is a known name too.

Values are not part of the vocabulary. A value outside the enum of an
enum-typed attribute of a declared term is a parse error of the candidate
with its did-you-mean (exit 1, see
[Terms and enums in `raki check`](#terms-and-enums-in-raki-check)); the
value a `where` guard compares with is checked the same way.

### Name warnings

`raki propose` runs the name check on every candidate claim (a claim whose
id the base does not have). The base is the spec, and with an overlay spec
the spec joined with the overlay spec; its claims count whatever their
status, except in the rule of
[A term under a new full type](#a-term-under-a-new-full-type), which reads
only the claims in force (status not `rejected`, `superseded` or `waived`).
A name that only another claim of the same candidate uses is not a known
name. A base with no claim gives no name warning for a name that is
not under a declared term; the rule of a declared term below holds for such
a base too.

| Kind | When | `name` |
|---|---|---|
| `unknown_entity` | The `subject` of the candidate claim is the subject of no base claim, or its `forall` type is the `forall` type of no base claim and names no declared term or enum, or the type of its block names a declared term that claims in force use only under other full types. | The subject or the type. |
| `unknown_attribute` | The full attribute id of a candidate assertion is the same attribute as no base assertion, the declared term of its `forall` type, if there is one, does not declare it, and, in a block with no `forall` line and no bound subject, it is the same attribute as no declared or guard attribute on the list of [`raki show --names`](#the-names-of-a-spec---names). | The full attribute id. |
| `not_under_subject` | The attribute is the same attribute as base assertions, and none of them has a subject that overlaps the subject of the candidate assertion. The warning names the candidate subject and the subjects the spec uses the attribute under. | The full attribute id. |
| `no_subject` | The candidate assertion has neither a subject nor a `forall`, and every base assertion of the same attribute has a subject. The claim is then compared with claims under every subject, and the warning says so and names those subjects. | The full attribute id. |

A `pre` line and an `always` line hold a predicate and no property, so they
name no attribute: such a line of the candidate gets no `unknown_attribute`,
`not_under_subject` or `no_subject` warning, in every block (under a bound
subject, under `forall`, under a `subject` line without a type, and with no
subject) and whether or not a claim of the spec has such a line. The solver
compares these lines with no other line. The subject and the type of the
block are still checked and can get `unknown_entity`. A property that is
named `pre` or `always` on a `must`, `must_not`, `should`, `may` or `post` line is
an attribute and is checked as one. A `pre` or `always` line of the spec is
not on the list of [`raki show --names`](#the-names-of-a-spec---names) and
makes no such property a known name.

"The same attribute" as a base assertion is the rule of [ADR-0026](../adr/0026-conflict-identity-by-full-attribute-id.md) section 2 with the `requires`
exemption of its section 4, and "overlaps" is the subject rule of the
solver: equal, or one side has none. The check calls the functions of
`hueraki-solver` that the conflict search calls (`AttributeId`,
`subjects_overlap`). Profiles and guards are not part of the check, except
for the guard attributes of a declared term below. One warning is given per
candidate claim, kind and name: two claims of one candidate that use the
same unknown name get one warning each.

The `requires` exemption holds where a candidate attribute is compared with
the base assertions, and nowhere else. A candidate attribute whose id ends
in the segment `requires` is the same attribute as every base assertion
whose id ends in `requires`, whatever the rest of the two ids is, so it
gives no `unknown_attribute` once the base has such an assertion, also under
a declared term that does not declare it. The declared and guard attributes
of the names list are matched by equal id or by alias only: an `attr
requires` line or a guard that reads `requires`, without a base assertion
that ends in `requires`, makes no other `requires` attribute a known name.

### How a name warning is reported

Without `--strict-names` a name warning does not change the status or the
exit code, and the text output on stdout is what it is without the check;
with the flag see [`--strict-names`](#--strict-names). The first two points
below hold with and without the flag; the third holds without it only:

- In text each warning is one stderr line:
  `raki propose: name warning: claim=<id> kind=<kind> name=<name>: <text>`.
- With `--format json` each warning is also one object of `diagnostics`
  ([Diagnostics](#diagnostics)): its `kind` is `name`, its `severity` is
  `warning`, its `message` is the stderr line without the `raki propose: `
  prefix, and `file` and `line` are `null`. `summary` gains `name_warnings`:
  an array of objects with `claim`, `kind`, `name` and `message` (strings;
  this `message` is the text after `name=<name>: `). A `not_under_subject`
  object also has `subject` (string) and `spec_subjects` (array of strings);
  a `no_subject` object has `spec_subjects`. An `unknown_attribute` object
  under a declared term also has `term` (string: the name of the term) and
  `declared_attributes` (array of strings: the attribute names in the order
  written, `[]` for a term without an `attr` line); no other object has
  these two keys. The key `name_warnings` is **absent** when there is no
  warning, so the report of a candidate with known names is what it was.
- `propose --record` (and so the MCP `propose` tool) has the same objects
  in `diagnostics` and stores the proposal with the same verdict as before;
  its `summary` has no `name_warnings` key. `--record` together with
  `--strict-names` is a usage error (exit 2) and nothing is stored.

```console
$ raki propose spec.reqspec --claims title.frag
raki propose: name warning: claim=claim_title_limit kind=unknown_entity name=raki.InvariantTitle: forall type `raki.InvariantTitle` is the forall type of no claim of the spec
raki propose: name warning: claim=claim_title_limit kind=unknown_attribute name=raki.InvariantTitle.max_chars: attribute `raki.InvariantTitle.max_chars` is used by no claim of the spec
proposed: module=raki claims=claim_title_limit
ok: introduced=0 resolved=0 escalated=0 existing=0
```

### Special cases of the name check

**Under a declared term.** When the `forall` type of a block names a
declared term, an attribute the block reads through the `forall` variable
and that no base assertion uses is known when the term declares it or a
guard of the base reads it. Any other attribute gives `unknown_attribute`
with a text that names the term and lists the attributes it declares, in the
order written; this text replaces `is used by no claim of the spec` for that
case, and the list stands in for a did-you-mean. A term without an `attr`
line gives `declared: (none)`.

```console
$ raki propose flow.reqspec --claims f2.txt
raki propose: name warning: claim=claim_link_lives_a_day kind=unknown_attribute name=accounts.ResetLink.valid_hours: attribute "valid_hours" is not declared on term "ResetLink"; declared: valid_minutes
proposed: module=accounts claims=claim_link_lives_a_day
ok: introduced=0 resolved=0 escalated=0 existing=0
```

The same rule holds for an attribute that the `where` guard of the block
reads through the `forall` variable (`where l.knd == reset` under
`forall l : accounts.ResetLink`). A guard under a `forall` type that names
no declared term is not checked. A `subject` line without a type is not
bound to a term: the name after `subject` is checked against the subjects of
the base claims only.

**Without a `forall`.** A block with no `forall` line and no bound subject
can name an attribute of a declared term by its full id or by its alias
(`must accounts.ResetLink.valid_minutes <= 30` or
`must accounts.valid_minutes <= 30`). Every attribute that
[`raki show --names`](#the-names-of-a-spec---names) lists is known to the
name check there by its `name` and by its `alias`, also when no claim
asserts it: an `attr` line of a declared term as `<module>.<Term>.<attr>`
and `<module>.<attr>`, and an attribute that only a `where` guard under a
declared term reads. An attribute that is not on the list still gives
`unknown_attribute` with the text `is used by no claim of the spec`. A
`pre` or `always` line of the spec is not on the list: it names no attribute.

**Under a bound subject.** A block with `subject <name> : <Type>`
([ReqSpec: A subject bound to a term](../reqspec.md#a-subject-bound-to-a-term-subject-name--term),
[ADR-0037](../adr/0037-subject-bound-to-a-term.md)) is checked as a block
with `forall v : <Type>` is, with every property of the block read as an
attribute of the type:

- the type is checked as a `forall` type: a type that names no declared term
  or enum and is the type of no base claim gives `unknown_entity` with the
  text ``type `<Type>` of subject `<name>` is the type of no claim of the spec``;
- an attribute that the declared term of the type does not declare, and that
  no base assertion uses, gives `unknown_attribute` with the term and its
  declared attributes, as above (`attribute "colour" is not declared on term
  "Button"; declared: color, r`);
- the name of a bound subject is not checked, since the block is compared
  through its type;
- for `not_under_subject`, two bound subjects of the same type overlap
  whatever their names, as in the solver (`bound_subjects_overlap`); an attribute the term declares never gives it.

#### A term under a new full type

A declared term is a known `forall` type by its last segment only while no
claim in force uses it under another full type. A claim in force is a claim
whose status is not `rejected`, `superseded` or `waived`. The full type is
the type of the block: of its `forall` line or of its bound subject.

When claims in force use the term only under other full types, a block under
a new full type is compared with none of them, so a mistyped or assumed
module prefix would pass as `ok`. The type then gives `unknown_entity`, and
the text names the term and the full types in use, sorted and without
repeats:

```console
$ raki propose shop.reqspec --claims order.frag
raki propose: name warning: claim=claim_order_limit_9 kind=unknown_entity name=billing.Order: forall type `billing.Order` is the forall type of no claim in force of the spec; the spec uses term `Order` as `shop.Order`
proposed: module=shop claims=claim_order_limit_9
ok: introduced=0 resolved=0 escalated=0 existing=0
```

Under a bound subject the text starts with ``type `billing.Order` of subject
`<name>` is the type of no claim in force of the spec``.

- A full type that a claim in force already uses gives no such warning, and
  the block is compared with the claims under it.
- The term of a type is the text after its last dot: `shop.api.Order` is a
  full type of the term `Order`, and is named as such in the warning.
- The claims in force are those of the base: with `--overlay-spec` a claim
  of the overlay spec makes its full type a type in use.
- The rule also holds for a term that the candidate itself declares: when
  claims in force of the base use the name `Order` only as `shop.Order`, a
  candidate that brings `term Order` and a block under `billing.Order` gets
  the warning.
- A term that no claim in force uses gives no such warning under any full
  type.
- A claim that the same proposal retires with `--supersede` still counts as
  in use: the name check reads the claims as they are before the change, so
  a replacement cannot move to another full type unseen.
- A type whose last segment is only a declared enum is a known type, as
  before.
- Two modules that each have a term of the same name stay possible. This is
  a warning like the others: it changes the status only with
  `--strict-names`, and `propose --record` stores the proposal.

### `--strict-names`

`raki propose ... --strict-names` (read-only form) makes a name warning of
any of the four kinds ([Name warnings](#name-warnings)) fail. With the flag a run that has at least one name warning, introduces no
conflict and has no claim above the priority cap reports the status
`name_warnings` and exits **1**; the closing text line starts with
`name_warnings:`.

- `conflicts` and `priority_above_cap` take precedence over `name_warnings`.
- `name_warnings` takes precedence over `unknown` (exit 1 too) of a base with
  solver status `Unknown`.
- With no name warning the flag changes nothing.
- The flag has no value. Given twice it is a usage error (exit 2).
- `--strict-names` together with `--record` is a usage error (exit 2) and
  nothing is written: a stored proposal has the verdict `ok` or `conflicts`
  only.

`name_warnings` is not an error status: `summary` and `items` are filled.
The envelope has no `exit_code` key.

A candidate that introduces the first claim about a new subject, or about
a `forall` type that no term declares, gets `unknown_entity`, and fails with
`--strict-names`. The flag is for a change that must stay inside the known
names. A declared term, enum or `attr`, of the spec or of the candidate,
gives no `unknown_entity` or `unknown_attribute` for that name, save for a
block under a new full type of a term that claims in force of the base use
only under other full types: it gets the `unknown_entity` warning of
[A term under a new full type](#a-term-under-a-new-full-type). A declared
name can still get `not_under_subject` or `no_subject`
([Name warnings](#name-warnings)): when the base asserts a declared
attribute only under subjects, a block with no `subject` and no `forall`
that uses it gets `no_subject`, and a block under another subject of the
base gets `not_under_subject`. The run then exits 1 with the flag, as it
does on the `unknown_entity` warning above. An attribute that
a declared term does not have fails the run with the warning that lists the
declared attributes:

```console
$ raki propose flow.reqspec --claims f2.txt --strict-names
raki propose: name warning: claim=claim_link_lives_a_day kind=unknown_attribute name=accounts.ResetLink.valid_hours: attribute "valid_hours" is not declared on term "ResetLink"; declared: valid_minutes
proposed: module=accounts claims=claim_link_lives_a_day
name_warnings: introduced=0 resolved=0 escalated=0 existing=0
```

## Terms and enums in `raki check`

[ADR-0029](../adr/0029-term-and-enum-declarations-in-reqspec.md). A spec can declare terms and enums
([ReqSpec: Terms and enums](../reqspec.md#terms-and-enums-term-attr-enum)).
`raki check` reports them **only for a spec that declares at least one term
or enum**. For every other spec the text and the JSON output are what they
were: no `terms` or `enums` key, no new item.

- Text: the `ok:` line ends with ` terms=<n> enums=<n>`, after `claims=<n>`.
- `--format json`: `summary` has four more keys. `terms` and `enums`
  (numbers) follow `claims`. `term_declarations` and `enum_declarations`
  (arrays, in the order the spec writes the declarations) are the last keys
  before `spec_hash`. `items` is not changed: it holds the `url(...)`
  sources only.

| Object | Field | Type | Meaning |
|---|---|---|---|
| term | `name` | string | The term name. |
| term | `owner` | string | The person alias after `owner`, as written. |
| term | `definition` | string | The text between the quotes. |
| term | `attributes` | array of objects | One object per `attr` line, in the order written; `[]` for a term with none. |
| attribute | `name` | string | The attribute name. |
| attribute | `type` | string | The type name as written: `Bool`, `Integer`, `Float`, `String`, `List`, `Map` or the name of an enum. |
| attribute | `allowed` | array | The allowed values after `in` as JSON strings, numbers or booleans; `[]` when the line has no `in`. |
| enum | `name` | string | The enum name. |
| enum | `values` | array of strings | The values, in the order written. |

```sh
cat > shop.reqspec <<'EOF'
module shop

person omar {
  email = "omar@example.com"
}

priority P1 = 1

source note = markdown("docs/shop.md") lines 1..3

enum OrderState = placed, paid, shipped

term Order owner omar "A customer's request to buy the items of one cart."
  attr state : OrderState
  attr currency : String in "EUR", "USD"

requirement shipped_orders
  owner omar
  priority P1
  source note
{
  forall o : shop.Order
  must o.state == shipped
}
EOF
raki check shop.reqspec --format json   # exit 0
```

```json
{"schema":"raki.spec-report.v1","command":"check","status":"ok","summary":{"module":"shop","people":1,"sources":1,"segments":1,"claims":1,"terms":1,"enums":1,"term_declarations":[{"name":"Order","owner":"omar","definition":"A customer's request to buy the items of one cart.","attributes":[{"name":"state","type":"OrderState","allowed":[]},{"name":"currency","type":"String","allowed":["EUR","USD"]}]}],"enum_declarations":[{"name":"OrderState","values":["placed","paid","shipped"]}],"spec_hash":"8c5d5fda52ab2e73"},"items":[],"diagnostics":[]}
```

A declaration error, and a rule or a `where` test that fails a value check ([The value checks](../reqspec.md#the-value-checks): a value outside the enum, of the wrong kind or outside the `in` list of its attribute),
are parse errors like any other: `check`,
`conflicts`, `rank`, `show` and `propose` print
`line M: <message>` on stderr and exit 1 with the status `parse_error`
(an empty `summary`, the lines in `diagnostics`), and
`raki check --coverage --spec` exits 2. The value error carries a
did-you-mean hint:

```text
line 16: value "shiped" of attribute "Order.state" is not in enum "OrderState"; did you mean "shipped"?
```

The messages are listed in
[ReqSpec: Errors of `term`, `attr` and `enum`](../reqspec.md#errors-of-term-attr-and-enum).
A repeated `term` or `enum` name is the `duplicate <kind> "<id>"` diagnostic
of the other declared ids; under `--overlay-spec` and for a `propose`
candidate a name that two of the texts declare is an `overlay-collision`.
The exception is a `term` line that the later text repeats unchanged to add
`attr` lines; see the next section.

The solver commands read the closed domains of the declarations ([Closed domains](../solver.md#closed-domains)) and nothing else of them. The name check of
`propose` ([Name check of `propose`](#name-check-of-propose)) and
`raki show --names` ([The names of a spec: `--names`](#the-names-of-a-spec---names))
read the declarations too.

## Adding attributes to a term: `propose`, `approve` and `apply`

[ADR-0036](../adr/0036-term-extension-and-term-owner-approval.md). A claims
file may repeat the `term` line of a term that the spec declares, with the
same name, owner alias and definition text, followed by one or more `attr`
lines ([ReqSpec: Adding attributes to a term](../reqspec.md#adding-attributes-to-a-term)).
The attributes are added to the term.

```sh
cat > more.txt <<'EOF'
term ResetLink owner sam "A link sent by email that lets a user set a new password."
  attr valid_hours : Integer
EOF
raki propose flow.reqspec --claims more.txt --record   # prints proposal=prop-<id>
raki approve --proposal prop-<id> --by sam             # as for any other proposal
raki apply --proposal prop-<id> --token-stdin
```

**`propose`.** Without `--record` the claims file is reported `ok` and
nothing is written. With `--record` the proposal is stored. A claims file
that cannot be an extension is a parse error of the claims file: exit 1,
status `parse_error`, and with `--record` the line
`raki propose: no proposal was stored`. Under
`invalid ReqSpec claims file: CLAIMS` the line says which, with the line `M`
in the claims file and the line `N` in the spec file `SPEC`:

```text
line M: duplicate term "<Name>" (first at line N of SPEC, repeated at line M of CLAIMS): the owner differs
line M: duplicate term "<Name>" (first at line N of SPEC, repeated at line M of CLAIMS): the definition differs
line M: duplicate term "<Name>" (first at line N of SPEC, repeated at line M of CLAIMS): the owner and the definition differ
line M: duplicate term "<Name>" (first at line N of SPEC, repeated at line M of CLAIMS): the header is repeated without an `attr` line
line M: duplicate attribute "<attr>" of term "<Name>" (first at line N of SPEC)
line M: duplicate attribute "<attr>" of term "<Name>" (first at line N)
line M: duplicate term "<Name>" (first at line N)
line M: `attr` line outside a term
```

The first three are a collision: the claims file names another owner or
another definition than the spec. The sixth and the seventh are a repeat
inside the claims file, with `N` a line of that file. The last is a claims
file that starts with an `attr` line: it is never read as part of the last
`term` block of the spec. An `attr` line with an unknown type has the message
of every `attr` line.

A claims file may hold `term` lines, for new terms and for extensions, that
name different owners. It is stored as one proposal, one approval is enough
for it, and `apply` writes all of it:

```sh
raki propose flow.reqspec --claims terms-of-sam-and-of-rita.txt --record
```

**`approve`.** A proposal whose claims file has a `term` line, for a new term
or for an extension, is approved like any other proposal
([ADR-0038](../adr/0038-a-proposal-with-a-term-line-is-approved-like-any-other.md)).
`--by` is the alias or the declared email of a person of the spec the
proposal was checked against, and the record holds the alias. That person
need not be the one the `term` line names. A person that only the claims
file declares is not yet a person of the spec.

```sh
raki approve --proposal prop-<id> --by rita   # declared; `sam` owns the term
# or, in place of the line above (a proposal is approved once):
raki approve --proposal prop-<id> --by stranger   # not declared: a warning
```

A `--by` that names nobody the spec declares is recorded as given, with exit
0 and the warning on stderr
([Approver identity](#approver-identity---by-the-alias-and-verified)).
raki has no rule for who may approve a change of a term that has an owner,
and `--by` does not prove who runs the command.

For every proposal, `approve` compares the stored claims file with the
digest `fragment-sha256` of the proposal record. A file that differs or
cannot be read is exit 2 with status `malformed_input`, and nothing is
written. Two refusals are decided before this one and are reported in its
place: a proposal that is not pending (`not_permitted` for an approved or
applied one, `missing_input` for an unknown one), and a spec or overlay spec
that changed since `propose` (`hash_mismatch`). The digest is checked before
`--by`, `--resolve`, `--retire` and the priority cap are judged, so a
changed claims file gives this message, and no warning for an undeclared
`--by`, whatever else the call would be refused for:

```text
raki approve: <store>/proposals/prop-<id>.fragment does not have the digest the proposal recorded; nothing was written
```

**`apply`.** The new `attr` lines, with the comment and blank lines between
them, are written after the last line of the `term` block of the spec. The
repeated `term` line is not written, so the spec holds one block of the term.
Every other line of the claims file is appended to the spec, as before. That
text is the candidate whose digest `propose` recorded. A new term is written
as before: its block is appended with the rest of the claims file.
`raki check --format json` then lists the attribute under the term in
`summary.term_declarations`.

**With an overlay spec.** A claims file routed to the overlay spec
(`--into overlay`) may extend a term that the public file declares. The
proposal is approved like any other. `apply` writes the overlay file only: it
gets the repeated `term` line and the `attr` lines, or, when it holds a block of
that term already, the `attr` lines in that block. The public file keeps its
bytes, and `raki check SPEC --overlay-spec FILE` lists the attributes under
the one term. An overlay file may hold such a block when it is written by
hand, too. The diagnostics name the line in each file:

```text
overlay-collision: term "<Name>" (public line N, overlay line M): the definition differs
overlay-collision: term "<Name>" (public line N, claims line M): the owner differs
duplicate term "<Name>" (first at line N of the overlay spec): the owner differs
duplicate attribute "<attr>" of term "<Name>" (first at line N of the public spec)
duplicate attribute "<attr>" of term "<Name>" (first at line N of the overlay spec)
```

Every other id that two of the texts declare stays an `overlay-collision`. A
claims file for the public spec cannot extend a term that only the overlay
file declares: `duplicate term "<Name>" (first at line N of the overlay spec)`.

Not part of this: a value added to an `enum`, a changed or removed attribute,
a renamed term, and a term moved to another owner.

## Worked example

Validate a ReqSpec file, then look for conflicts in it. Each command is run from the
repository root; the block after it is its complete stdout
(`crates/hueraki-cli/tests/doc_examples.rs` checks both).

```sh
raki check docs/examples/checkout.reqspec   # exit 0
```

```text
ok: module=checkout people=2 sources=4 segments=4 claims=6
```

```sh
raki conflicts docs/examples/checkout.reqspec --explain   # exit 1
```

```text
status=Unsat constraints=8 conflicts=1
unsat_core=claim_brand_primary_cta_color::assertion_line_32,claim_checkout_red_center_cta::assertion_line_41
diagnostic=unsupported operator DerivesFrom for claim_current_claims_owner_lineage::assertion_line_61
diagnostic=unsupported operator Always for claim_conflict_has_owner_route::assertion_line_79
conflict=conflict_equality_532b7ebf1d34e6bb kind=hard_contradiction owners=alice@example.com,bruna@example.com assertions=claim_brand_primary_cta_color::assertion_line_32,claim_checkout_red_center_cta::assertion_line_41 explanation=claim_brand_primary_cta_color::assertion_line_32 requires b.color Equals design_ui.Color.brand_green_600, while claim_checkout_red_center_cta::assertion_line_41 requires design_ui.color Equals design_ui.Color.red_600
```

`conflicts` exits 1 here because the example spec is Unsat: it holds one
`hard_contradiction` between `claim_brand_primary_cta_color` and
`claim_checkout_red_center_cta`. In general `conflicts` exits 0 when no
conflict is found and the solver could decide, and 1 otherwise. The two `diagnostic=` lines name assertions the
finite-domain solver does not model; they do not change the exit code.

```sh
raki ingest --root ./requirements --format table
```
Expected: a diagnostics table; exit 0 if clean, 1 if diagnostics present, 2 on an error (IO error: `io_error`).

The `check` path is parse-only and does not invoke `hueraki-solver` or
`hueraki-store`. Those crates are engaged by `conflicts` and
`propose` — see `fn check` and `fn conflicts` in
`crates/hueraki-cli/src/main.rs`.

<!-- doc-verified: commit=598a6ef1 date=2026-06-22 anchors-checked=40 raki-ingest-exit=0 raki-backlog-findings=0 -->

## The four forms of `raki drift`

One command compares two things and reports what differs ([ADR-0031](../adr/0031-public-surface-and-contract-v1.md) §5,
). The flags select what is compared:

```
raki drift --upstream DIR --target DIR [--store DIR] [--format json|table]
raki drift --from A --to B [--source-root DIR] [--require-pinned] [--format json|text]
raki drift --from A --to B [--format json|table]
raki drift --from A --to B --gate [--threshold strict|relaxed] [--format json|table]
```

| Form | What it does |
|---|---|
| `--upstream DIR --target DIR` | Compare the code of a target with the upstream it was ported from; see `docs/drift-format.md`. |
| `--from A --to B`, two spec files | Compare two versions of a spec and read the pinned sources of `B`; see [What counts as a changed rule](#what-counts-as-a-changed-rule) and [Pinned sources](#pinned-sources). With `--format json` it prints the spec-report envelope with `command` `drift`. Text mode prints `drift_events=N`, then `sources_verified=N sources_unpinned=M` on every run, then one line per event. |
| `--from A --to B`, two outputs of `raki ingest --format json` | Print what was added, removed and changed between the two: the table starts with the line `raki drift`, the JSON object has the keys `left`, `right`, `discovery`, `diagnostics`; see `docs/reqspec-projection.md`. |
| `--from A --to B --gate`, two outputs of `raki ingest --format json` | The same comparison as a gate: exit 1 only on a regression. `--threshold strict` (the default) trips on a new finding of severity `error` or on a removed doc whose status in `A` was `approved` or `done`; `--threshold relaxed` only on the first. The table starts with the line `raki drift --gate`. |

Rules:

- `--from` and `--to` come together, and not with `--upstream`, `--target`
  or `--store`.
- `A` and `B` are the same kind of file. The kind is read from the content,
  not from the name: a file whose first character that is not white space is
  `{` is an output of `raki ingest --format json`, any other file is a spec.
  A file that cannot be read takes the kind of the other one, and the form
  that reads it reports the error.
- `--gate` and `--threshold` need two `ingest` outputs; `--threshold` needs
  `--gate`. `--source-root` and `--require-pinned` need two spec files.
- `--format` is `json|text` over two spec files and `json|table` otherwise.
- There is no `--baseline` flag, and no form of `drift` writes a file.

Every other mix of flags is a usage error: exit 2, a `raki drift:` line on
stderr and empty stdout. With a valid `--format json` stdout is the
`usage_error` envelope instead.

| Exit | Two spec files | Two `ingest` outputs | Two `ingest` outputs, `--gate` |
|---|---|---|---|
| 0 | no drift event | no delta | no regression |
| 1 | a drift event, or a spec that does not parse | a delta | a regression |
| 2 | a usage error; `--require-pinned` and an unpinned markdown source (`refused`); a spec, a pinned source or the source root cannot be read (`missing_input`) | a usage error; an input is not JSON of `ingest` (`malformed_input`); an input file is missing (`missing_input`); another read error (`io_error`) | as for two `ingest` outputs |

### What counts as a changed rule

`drift --from A --to B` over two spec files compares the claims by their
content. A claim that is in both files gives one `claim_assertions_changed`
event when its condition (`forall`, `where`), modality, owner, priority, cited
source alias, kind, status, hardness (`soft`), subject or assertions changed.
The `explanation` ends with the names of the changed parts: `kind`, `status`,
`hardness`, `modality`, `priority`, `owner`, `source`, `subject`, `condition`,
`assertions`, `number of declarations` (a claim name declared more or less often).

A moved line is not a change: blank lines, comments, indentation and the order
of the claims give no event, and neither does another order of the assertion
lines of a claim or of the tests that `and` joins on one `where` line. The
`impacts` still name assertions by `assertion_line_N`, the line in `B` (in `A`
for a removed claim).

Changed `term` and `enum` declarations are not compared: they give no event.
[Lineage And Drift](../lineage-and-drift.md#what-counts-as-a-changed-rule) has
the full rules.

<!-- doc-test: fresh-dir -->
```sh
cat > a.reqspec <<'EOF'
module shop
person dana {
  email = "dana@example.com"
}
priority P1 = 1
source note = markdown("note.md") lines 1..3

requirement door_locked
  owner dana
  priority P1
  source note
{
  forall a : Attempt
  where a.who == customer and a.late == true
  must a.door == locked
}
EOF
cat > b.reqspec <<'EOF'
module shop
person dana {
  email = "dana@example.com"
}
priority P1 = 1
source note = markdown("note.md") lines 1..3

requirement door_locked
  owner dana
  priority P1
  source note
{
  forall a : Attempt
  where a.who == courier and a.late == true
  should a.door == locked
}
EOF
cat > c.reqspec <<'EOF'
module shop

# A comment, a blank line, and the two tests in another order.
person dana {
  email = "dana@example.com"
}
priority P1 = 1
source note = markdown("note.md") lines 1..3

requirement door_locked
  owner dana
  priority P1
  source note
{
  forall a : Attempt
  where a.late == true and a.who == customer
  must a.door == locked
}
EOF
raki drift --from a.reqspec --to b.reqspec   # exit 1
# stdout: explanation=claim claim_door_locked changed without explicit resolution: modality, condition
raki drift --from a.reqspec --to c.reqspec   # exit 0
# stdout: drift_events=0
```

The commands `drift` replaced are gone and have no alias: each of the three
old names is an unknown command (exit 2). [ADR-0031](../adr/0031-public-surface-and-contract-v1.md), "Removed surface and
how to restore", names them and the tag that still has them.

<!-- doc-test: fresh-dir -->
```sh
cat > a.json <<'EOF'
{"fatal":null,"discovery":{"total":0,"req":0,"dec":0,"res":0,"des":0,"files_visited":0,"noncanonical_skipped":0,"docs":[],"doc_statuses":{}},"owners":{"directory":{},"unresolved":[]},"priorities":{"map":{"high":"P1","low":"P3","medium":"P2"},"rows":[]},"diagnostics":[],"cache":{"hits":0,"misses":0,"deletes":0,"version":1}}
EOF
raki drift --from a.json --to a.json   # exit 0
raki drift --from a.json --to a.json --gate --threshold relaxed   # exit 0
raki drift --from a.json --to a.json --threshold relaxed   # exit 2
raki drift --from a.json --to "$RAKI_REPO/docs/examples/checkout.reqspec"   # exit 2
raki drift --from "$RAKI_REPO/docs/examples/checkout.reqspec" --to "$RAKI_REPO/docs/examples/checkout.reqspec" --gate   # exit 2
raki drift --from a.json   # exit 2
```

## Format markers

The files raki reads and writes name their format.

| File | Marker | Where |
|---|---|---|
| a reqspec file | `reqspec 1` | optional; the first statement of the file ([ReqSpec](../reqspec.md#format-marker-reqspec-1)) |
| `store.txt` | `format: raki.store.v1` | the first line, written by every save |
| `seams.yaml` | `format: raki.seams.v1` | a top-level line before `seams:`, written by `raki port` |

**An absent marker means format 1.** A reqspec file without `reqspec 1`
parses as before. A `store.txt` without a `format:` line (one that an
earlier raki wrote, the two legacy files `invariants.txt` and `lineage.txt`,
or a 0-byte file) loads with the same invariants, lineage and
`port-upstream-root`; the next command that writes the store saves it with
the marker. The marker is one line followed by an empty line; the records
after it and their keys (`upstream-ref`, `port-upstream-root`, `defer-by`,
...) are unchanged. A store that holds no record is saved as the marker line
alone. Two saves of the same store are byte-identical.

The marker is part of the bytes of `store.txt`, so it is part of the store
version: the first write to a store without a marker changes
`summary.store_hash` as any write does.

**An unknown marker is an error.** A reqspec file whose marker names another
version than `1` (`reqspec 2`), or a `store.txt` whose marker names another
format or version than `raki.store.v1` (`format: raki.store.v2`), is not
read: the command exits 2 with status `malformed_input` and a `parse`
diagnostic, and nothing is written. For a reqspec file the diagnostic names
the file, the line of the marker and the version. This is an error of raki
(exit 2) and not the finding `parse_error` (exit 1) of a spec that does not
parse: a file of another format version is not a format-1 file with a
mistake in it.

```text
$ raki check v2.reqspec
raki check: v2.reqspec: line 1: unknown format marker `reqspec 2`: unknown version `2` (this raki reads `reqspec 1`)
$ raki invariant list --store s
raki invariant list: failed to open store at s: store parse error: invariant parse error: unknown format marker `format: raki.store.v2` in store.txt (this raki reads `format: raki.store.v1`)
```

raki writes `seams.yaml` and does not read it; a reader of that file (for
example an external hook) checks its marker by the same rule.

## Claim fields and text: `raki show`

`raki show REQSPEC-PATH [--claim CLAIM-ID] [--subject NAME] [--limit N] [--after N] [--format json|text]` prints the
claims of a spec with their fields and their source text, so that a tool does
not have to scan the `.reqspec` file. The command is recorded in
[ADR-0032](../adr/0032-show-prints-claim-fields-and-text.md), the subject filter,
the bound and the names list in
[ADR-0033](../adr/0033-mcp-show-tool-and-strict-names.md).

- Without `--claim` every claim is printed, in document order. Claims that are
  `rejected`, `superseded` or `waived` are included: read `status`.
- `--claim CLAIM-ID` keeps the claims with exactly that id, the
  `claim_<name>` id that `rank` prints. The parser accepts one name under two
  kinds (`requirement x` and `api requirement x`); then two items have the
  same id, each with its own fields and `span`.
- An id that no claim has is exit 2, status `missing_input`, with a
  `not_found` diagnostic that names the id.
- `--subject NAME` keeps the claims with exactly that subject: the name on the
  `subject` line of the claim. A subject no claim uses prints no claim and is
  exit 0.
- `--limit N` prints at most N items, 1 to 200; without it nothing is cut off.
  `--after N` leaves out everything up to place N. See
  [Reading in parts](#reading-in-parts).
- The command reads one spec file and refuses `--overlay-spec`.

Text mode prints for each claim a line `CLAIM-ID FILE:FIRST-LAST` and then the
text of the claim, with an empty line between two claims, and `(none)` for a
spec without claims:

```sh
raki show docs/examples/checkout.reqspec --claim claim_checkout_red_center_cta   # exit 0
```

```text
claim_checkout_red_center_cta docs/examples/checkout.reqspec:35-43
requirement checkout_red_center_cta
  owner alice
  priority P1
  source product_note
{
  subject checkout.primary_cta
  must design_ui.color == design_ui.Color.red_600
  must design_ui.position == design_ui.Position.center
}
```

With `--format json`, `summary` has `claims` (number of items) and
`spec_hash`. Each item has these keys, in this order:

| Field | Type | Meaning |
|---|---|---|
| `id` | string | The claim id, `claim_<name>`. |
| `kind` | string | The claim kind label, as in `rank`: `requirement`, `policy`, `regulatory`, `api-contract`, `data-lineage`, `code-contract` or `temporal-workflow`. |
| `status` | string | `proposed`, `accepted`, `rejected`, `superseded` or `waived`. |
| `owner` | string | Email of the owner. |
| `priority` | string | `P0`, `P1`, `P2` or `P3`. |
| `sources` | array of objects | The sources the claim cites, `[]` when it cites none. |
| `sources[].alias` | string | The name of the `source` declaration. |
| `sources[].path` | string | The path or URI as declared. |
| `sources[].line_start`, `sources[].line_end` | number or null | The declared line range; `null` for a source without one (`pdf`, `openapi`, `url`, `code`). |
| `assertions` | array of objects | One object per `must`, `must_not`, `should`, `may`, `post`, `pre` or `always` line, in document order. |
| `assertions[].modality` | string | `must`, `must_not`, `should` or `may`. A `post`, `pre` or `always` line is `must`. |
| `assertions[].subject` | string | The property the line is about, such as `design_ui.color`. For a `pre` or `always` line it is the word `pre` or `always`. |
| `assertions[].operator` | string | `equals`, `not_equals`, `greater_than`, `greater_than_or_equal`, `less_than`, `less_than_or_equal`, `contains`, `derives_from`, `matches` (a `pre` line) or `always`. |
| `assertions[].value` | number, boolean or string | The value with its type. For a `pre` or `always` line it is the rest of the line. `inf` and `nan`, which JSON cannot write as numbers, are the strings `"inf"` and `"NaN"`. |
| `assertions[].condition` | string or null | The `forall` and `where` lines that limit the assertion, joined with ` && `; `null` when the claim has none. |
| `span.file` | string | The spec path as given. |
| `span.line_start`, `span.line_end` | number | 1-based and inclusive: the claim header line and its closing `}`. |
| `span.text` | string | The exact source lines of that range, without the last line break. A comment before the header is not part of it. |

The `subject` line of a claim is not a field of its own; it is in `span.text`.

```sh
raki show docs/examples/checkout.reqspec --claim claim_checkout_red_center_cta --format json   # exit 0
```

```json
{"schema":"raki.spec-report.v1","command":"show","status":"ok","summary":{"claims":1,"spec_hash":"8212e4133fea8c36"},"items":[{"id":"claim_checkout_red_center_cta","kind":"requirement","status":"accepted","owner":"alice@example.com","priority":"P1","sources":[{"alias":"product_note","path":"docs/checkout.md","line_start":42,"line_end":49}],"assertions":[{"modality":"must","subject":"design_ui.color","operator":"equals","value":"design_ui.Color.red_600","condition":null},{"modality":"must","subject":"design_ui.position","operator":"equals","value":"design_ui.Position.center","condition":null}],"span":{"file":"docs/examples/checkout.reqspec","line_start":35,"line_end":43,"text":"requirement checkout_red_center_cta\n  owner alice\n  priority P1\n  source product_note\n{\n  subject checkout.primary_cta\n  must design_ui.color == design_ui.Color.red_600\n  must design_ui.position == design_ui.Position.center\n}"}}],"diagnostics":[]}
```

### Reading in parts

A run with `--subject`, `--names`, `--limit` or `--after` has three more keys in
`summary`:

| Field | Type | Meaning |
|---|---|---|
| `matched` | number | How many items match in total, printed or not. |
| `truncated` | boolean | `true` when matching items are left after the last one printed. |
| `next_after` | number or null | The `--after` value of the next part; `null` when nothing is left. |

Repeat the run with `--after` set to `next_after` until it is `null`: every
matching item is then printed once, in order. The place of a claim is its
position among all claims of the file, not its id, because two claims can share
an id. If `spec_hash` changes between two parts, the spec changed: start again.
Text mode prints the next place on stderr.

```sh
raki show docs/examples/checkout.reqspec --subject mart.current_claims.owner_email   # exit 0
```

```text
claim_current_claims_owner_lineage docs/examples/checkout.reqspec:55-62
lineage requirement current_claims_owner_lineage
  owner alice
  priority P2
  source lineage_note
{
  subject mart.current_claims.owner_email
  must lineage.column("mart.current_claims.owner_email") derives_from lineage.column("attr_Person_email.value")
}
```

### The names of a spec: `--names`

`raki show REQSPEC-PATH --names` prints the names the claims use, whatever their
status, instead of the claims: every subject, then every `forall` type, then
every full attribute id, each group sorted. These are the names the
[name check of `propose`](#name-check-of-propose) knows. `--names` cannot be
used with `--claim` or `--subject`; `--limit` and `--after` count places in this
list. `summary` has `names` (number of items) in place of `claims`.

A declared term is on the list also when no claim uses it: the term as the
`forall` type `<module>.<Term>` and each of its `attr` lines as the
attribute `<module>.<Term>.<attr>`. For a spec with `module m` and a term
`Button` with `attr color : Color` and no claim on it, the text form prints
`forall m.Button` and `attribute m.Button.color alias=m.color`. An attribute
that only a `where` guard under a declared term reads is listed too. Each name
is listed once. A spec without declarations prints what it printed before.

While claims in force use a term only under other full types, for example
`billing.Order` in a spec with `module shop`, the type `<module>.<Term>` is
not on the list: the name check of `propose` warns about it.

An attribute on the list is known to the name check of `propose` by its
`name` and by its `alias`, also in a claim without `forall`: the list and
the check are built by the same code. A `pre` or `always` line of a claim
holds a predicate and no property, so it adds no attribute to the list; the
subject and the type of its block are listed. A property that is named `pre`
or `always` on a `must`, `must_not`, `should`, `may` or `post` line is listed
as any attribute.

A declared `enum` and its values are not on the list: no line is printed
for them and the kinds stay `subject`, `forall` and `attribute`. The name
check of `propose` still takes a `forall` type whose last segment is a
declared enum name as known. It also takes a declared term that no claim in
force uses under any module prefix; the list has it as `<module>.<Term>` only.

| Field | Type | Meaning |
|---|---|---|
| `kind` | string | `subject`, `forall` or `attribute`. |
| `name` | string | The subject, the type or the full attribute id. |
| `alias` | string or null | Attributes only. For an attribute of a `forall` type, the id by which a claim without that `forall` names the same attribute. |
| `subjects` | array of strings | Attributes only. The subjects of the claims that assert the attribute; `[]` when no claim with a subject asserts it. A `where` guard adds no subject. |

```sh
raki show docs/examples/checkout.reqspec --names --limit 3 --format json   # exit 0
```

```json
{"schema":"raki.spec-report.v1","command":"show","status":"ok","summary":{"names":3,"matched":13,"truncated":true,"next_after":3,"spec_hash":"8212e4133fea8c36"},"items":[{"kind":"subject","name":"api.POST(\"/checkout\")"},{"kind":"subject","name":"checkout.primary_cta"},{"kind":"subject","name":"conflict.lifecycle"}],"diagnostics":[]}
```

## Keys of `invariant add` and `lineage attach`

[ADR-0034](../adr/0034-mcp-link-tools-and-coverage.md). The two commands
that link code to a claim have the flags a caller needs to send a write
again without writing twice.

| Command | Flag | Meaning |
|---|---|---|
| `invariant add` | `--format json\|text` | `json` prints one `raki.spec-report.v1` envelope with the command `invariant-add`; `text` is the default and prints what the command printed before. |
| `invariant add`, `lineage attach` | `--idempotency-key KEY` | A key of 8 to 128 ASCII letters, digits, `-` or `_`, the first a letter or a digit; any other value is a usage error (exit 2). Optional: without it each command behaves as before. `lineage attach --remove` does not accept it. |
| `invariant add`, `lineage attach` | `--expect-hash V` | As before: the write is made only when the store has the version `V`, see [`--expect-hash V`](#--expect-hash-v). |

- A call with a key that saved the store records the key: the file
  `idempotency/<SHA-256 of the key>.key` of the store directory, schema
  `raki.idempotency.v1`, written after `store.txt` is saved and while
  `store.lock` is still held. It holds the command (`invariant-add` or
  `lineage-attach`), a digest of the arguments, the invariant id as
  `handle` and the JSON envelope of the call.
- A refusal, a usage error and a failed call record nothing: the same key
  can be sent again, and the call runs again.
- The same command with the same key and the same arguments is a replay:
  no invariant, no span and no file is written, and the exit code is 0. In
  JSON mode the first envelope is printed again with `"replayed":true` as
  its last key; in text mode the lines are
  `replayed=true status=ok handle=INV-ID` and `next=`.
- The key is looked up after the lock is taken and before `--expect-hash`
  is compared and before the spec or the file of the span is read. A retry
  that carries the `--expect-hash` of the first call is therefore a replay
  and not a `hash_mismatch`, and a retried `invariant add` is not refused
  as an id that exists.
- The same key with another command or other arguments is refused: status
  `not_permitted`, exit 2, nothing written. `--expect-hash` and its value
  are arguments of the call; `--format` and the key are not.
- When the store was saved and the key record cannot be written, the
  command exits 2 (`io_error`) and says that the store was written. The
  same call is then no replay: `invariant add` is refused because the id
  exists, and `lineage attach` refreshes the same span in place.

<!-- doc-test: fresh-dir -->
```sh
mkdir -p src
cat > spec.reqspec <<'EOF'
module shop
person alice {
  email = "alice@example.com"
}
priority P0 = 0
source note = markdown("docs/checkout.md") lines 3..4
requirement red_cta
  owner alice
  priority P0
  source note
{
  subject checkout.cta
  must design_ui.color == red
}
EOF
cat > src/cta.rs <<'EOF'
pub fn cta_color() -> &'static str {
    "red"
}
EOF

raki invariant add --id INV-CTA --claim claim_red_cta --title "The CTA is red" \
  --spec spec.reqspec --idempotency-key add-cta-0001 --format json   # exit 0
# stdout: {"schema":"raki.spec-report.v1","command":"invariant-add","status":"ok","summary":{"invariant":"INV-CTA","invariant_status":"proposed","claim":"claim_red_cta","store":".hueraki/store","store_hash":"
raki invariant add --id INV-CTA --claim claim_red_cta --title "The CTA is red" \
  --spec spec.reqspec --idempotency-key add-cta-0001 --format json   # exit 0
# stdout: "items":[],"diagnostics":[],"replayed":true}
raki invariant add --id INV-CTA --claim claim_red_cta --title "The CTA is red" \
  --spec spec.reqspec   # exit 2
# stderr: raki invariant add: invariant `INV-CTA` already exists in .hueraki/store; nothing was written
raki lineage attach --invariant INV-CTA --file src/cta.rs --symbol cta_color \
  --span-kind impl --by alice@example.com --idempotency-key attach-cta-0001   # exit 0
# stdout: raki lineage attach: INV-CTA: proposed → implemented
raki lineage attach --invariant INV-CTA --file src/cta.rs --symbol cta_color \
  --span-kind impl --by alice@example.com --idempotency-key attach-cta-0001   # exit 0
# stdout: replayed=true status=ok handle=INV-CTA
raki lineage attach --invariant INV-CTA --file src/cta.rs --lines 1-3 \
  --by alice@example.com --idempotency-key attach-cta-0001   # exit 2
# stderr: nothing was written, use a new key
raki check --coverage --strict --spec spec.reqspec --claim claim_red_cta --require-test   # exit 1
# stderr: coverage: claim claim_red_cta has no test span (invariants: INV-CTA)
```
