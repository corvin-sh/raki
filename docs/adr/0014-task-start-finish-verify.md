---
id: "0014"
title: "raki task start, finish and verify: done is decided by code and leaves a receipt"
status: withdrawn
created: 2026-12-06
updated: 2026-12-06
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0014: `raki task start`, `task finish`, `task verify`

## Context

An agent that implements a claim says "done" in prose. Whether the closure
gate and the drift gate were run, against which spec and which store, is
not recorded anywhere, and a later reader cannot check it (issue #123, D6
section 4, gate G5). The two gates exist and are no longer vacuous
(ADR-0004, ADR-0013), and the store has a write lock and content versions
(ADR-0012). What is missing is one command that runs both gates for a
named piece of work, is the only thing that records the work as done, and
leaves a record that can be checked again.

This record fixes that command group. It is stage 2 of the MCP track.
`propose`/`approve`/`apply`, signed tokens, `raki mcp`, and making
`lineage attach` require an open task are later stages and are not decided
here.

## Decision

### 1. Three commands

```
raki task start  --claim C [--claim C2 ...] [--spec S] [--store D] [--format json|text]
raki task finish --task T [--store D] [--format json|text]
raki task verify RECEIPT-FILE [--store D] [--format json|text]
```

`--store D` defaults to `.hueraki/store`. `--spec S` defaults to the
`requirements` key of `./.hueraki/hueraki.toml`, as for `--claim` of
`lineage attach`. `--format json|text` is accepted; text is the
default. `task finish` and `task verify` read the spec at the path that
`task start` recorded; a relative path resolves against the working
directory, so the three commands of one task run from the same directory.

### 2. The task id

A task id is `task-` followed by exactly 16 lowercase hexadecimal digits,
for example `task-9f2c44d1a07be365`. `task start` derives the digits from
the spec version, the store version, the claims, the clock and the process
id (FNV-1a 64), and takes another id when the one it derived is in use.

A `--task` value, and the `task` field of a receipt, is checked against
this format before any path is built from it. A value of any other form
(one with `/`, `\`, `..`, an upper-case digit, another length) is rejected:
a usage error for `--task`, a malformed receipt for `task verify`. No file
is opened for such a value.

### 3. Where task state lives

Task state is in the directory `tasks/` of the store directory, in files
of its own. `store.txt` is never written by a `task` command, so the store
version (ADR-0012 section 3) is the same before and after `task start` and
`task finish`, and `Store::open` reads a store directory with task files
as it did before.

| File | Written by | Content |
|---|---|---|
| `tasks/<id>.task` | `task start`, once | The task record: `key: value` lines `schema: hueraki.task.v1`, `task`, `spec` (the path as given), `spec-version`, `store-version`, `started` (UTC date) and one `claim` line per claim. |
| `tasks/<id>.reqspec` | `task start`, once | The spec snapshot: a byte-for-byte copy of the spec file. |
| `tasks/<id>.receipt.json` | every `task finish` that ran both gates | The receipt of the last finish run, one JSON line. |
| `tasks/<id>.done` | the `task finish` whose result was `done: true`, once | The done record: the bytes of that run's receipt. |

A task is **open** when it has a task record and no done record, and
**done** when it has a done record. The task record, the snapshot and the
done record are created with create-new semantics: an existing one is
never overwritten, by `task start` or by anything else. Every write
happens while `store.lock` of the store directory is held (ADR-0012
section 1); a lock held by a running process is exit 75 with every byte
under the store directory unchanged. `task verify` writes nothing and
takes no lock.

### 4. `task start`

`task start` reads the spec, requires that it parses and that every
`--claim` id is declared in it, takes the lock, opens the store, and
writes the snapshot and then the task record. The spec version and the
store version it records are the content versions of ADR-0012 section 3:
of the spec bytes and of `store.txt`. On any failure nothing is left in
the store directory. It prints the task id.

### 5. `task finish` is the only writer of done

`task finish --task T` runs two gates in process:

- **closure**: the strict closure of `raki check --closure --strict
  --spec S --claim C` for every claim of the task, against the store as it
  is now: every invariant row, the span states, and the coverage of each
  claim. A claim the current spec no longer declares counts as not
  covered.
- **drift**: the comparison of `raki drift-snapshot SNAPSHOT S` between
  the snapshot taken at start and the spec file as it is now, the pinned
  source checks of ADR-0013 section 4 included.

`done` is true only when no invariant row fails, every claim of the task
has coverage `implemented`, and there is no drift event. An empty or
missing `store.txt`, a claim without an invariant, an invariant without a
lineage span and a span whose state is not `ok` each give
`done: false`.

Before the gates run, the snapshot must exist and its bytes must hash to
the spec version of the task record. Otherwise `task finish` is an error
and the task is not marked done.

A run with `done: true` writes the receipt and then the done record. A
run with `done: false` writes the receipt only: the task stays open and
`task finish` can be run again. No other command and no other outcome
writes a done record. `task finish` on a task that is done is refused and
changes neither the done record nor the receipt.

### 6. The receipt

The receipt is one JSON object on one line, with these keys in this order:

```
{"schema":"hueraki.task-receipt.v1","task":"<id>","claims":["<claim id>",...],
 "spec":"<path>","spec_version":"<16 hex>","snapshot_version":"<16 hex>",
 "store_version":"<16 hex>","done":<bool>,
 "closure":{"total":N,"failures":N,"claim_failures":N},
 "drift":{"drift_events":N,"sources_verified":N,"sources_unpinned":N},
 "finished":"<YYYY-MM-DD>","digest":"<16 hex>"}
```

`spec_version` and `store_version` are the versions of the spec file and
of the store that the gates read; `snapshot_version` is the spec version
recorded at start. `digest` is the content version (FNV-1a 64) of the
line without the `digest` key. It detects an edit; it is not a signature
and authenticates nothing (signed tokens are a later stage).

### 7. `task verify`

`task verify RECEIPT-FILE` exits 0 and reports `verified: true` only when
all of these hold:

- the file is read and is a receipt in the exact form of section 6, with
  a digest that matches its fields;
- the receipt says `done: true` with zero closure failures, zero claim
  failures and zero drift events;
- the store holds the task and its done record, and the done record has
  the same bytes as the receipt;
- the claims and the snapshot version of the receipt are those of the
  task record;
- the spec file has the `spec_version` of the receipt and the store has
  its `store_version`;
- strict closure for the claims, and the drift comparison against the
  snapshot, pass when they are run again.

Anything else is not verified. A receipt of a finish run with
`done: false`, a receipt with an edited field, and a spec or store that
changed after the finish exit 1 with `verified: false` and name each
reason. A file that cannot be read exits 66, one that is not a receipt
exits 65.

### 8. JSON responses and `next`

With `--format json` every `task` response, refusals and errors included,
is one JSON object on one stdout line. It has no `exit_code` key, and
every enum value is snake_case. The first keys are always `schema`
(`hueraki.task.v1`), `command` (`task`, `task-start`, `task-finish`,
`task-verify`) and `status`; the last two are always `next` and
`diagnostics` (the stderr lines of the run).

| Command | Keys between `status` and `next` |
|---|---|
| `task-start`, status `started` | `task`, `claims`, `spec`, `spec_version`, `store_version`, `snapshot` (path of the copy) |
| `task-finish`, status `done` or `not_done` | `task`, `done`, `closure`, `drift`, `receipt` (the object of section 6), `receipt_path` |
| `task-verify`, status `verified` or `not_verified` | `task`, `verified`, `reasons` |
| any refusal or error | `task` (the id, or `null` when none is known) |

`closure` is `{"strict":true,"total","failures","claim_failures",
"claims":[{"id","coverage","invariants"}],"failing":[{"id","status",
"reason"}]}` and `drift` is `{"drift_events","sources_verified",
"sources_unpinned","events":[{"id","kind","explanation"}]}`.

`next` is an array of strings. It names the `task` commands the state the
response reports allows, from the closed vocabulary `task start`,
`task finish`, `task verify`:

| State after the call | `next` |
|---|---|
| a task was started; a finish gave `done: false`; a finish hit an error that leaves the task open (lock held, spec or store unreadable) | `["task finish"]` |
| a finish gave `done: true`; a finish was refused because the task is done; a verify gave `verified: true` | `["task verify"]` |
| a verify gave `verified: false` for a task that is open | `["task finish"]` |
| a verify gave `verified: false` for a task that is done | `["task start","task verify"]` |
| the store holds no such task; the snapshot is missing or does not match; a start failed | `["task start"]` |
| usage error of `task start`, `task finish` or `task verify`; a receipt file that cannot be read or is not a receipt; another error of `task verify` | the command itself |
| `task` without a subcommand or with an unknown one | all three |

After `done: true` the list does not name `task finish`. In text mode the
same list is the last stdout line of a success (`next=...`) and a
`next:` line on stderr of a refusal.

### 9. Exit codes

The usage error is the one of ADR-0011 section 2.

| Outcome | Status | Exit |
|---|---|---|
| `task start` wrote the task | `started` | 0 |
| `task finish`, both gates pass | `done` | 0 |
| `task finish`, closure failed or the spec drifted | `not_done` | 1 |
| `task verify`, everything of section 7 holds | `verified` | 0 |
| `task verify`, anything of section 7 does not hold | `not_verified` | 1 |
| missing or unknown subcommand or flag, flag without a value, malformed task id, no `--claim` | `usage_error` | 64 |
| `task start`: a `--claim` id is not declared in the spec | `unknown_claim` | 2 |
| `task finish` on a task that is done | `already_done` | 2 |
| `task finish`, `task verify`: the store holds no task with that id | `unknown_task` | 66 |
| the spec, the snapshot or the receipt file cannot be read; a pinned source cannot be verified | `unreadable` | 66 |
| the spec does not parse | `parse_error` | 65 |
| the store, the task record or the receipt is malformed | `malformed_store`, `malformed_receipt` | 65 |
| the snapshot does not hash to the recorded spec version | `snapshot_mismatch` | 65 |
| store or task file IO error | `io_error` | 73 |
| `store.lock` is held by a running process | `locked` | 75 |

A call out of order is therefore never in the presence band 0/1:
`task finish` or `task verify` for a task the store does not hold is 66,
`task finish` on a done task is 2, a malformed call is the usage error.
Each of them writes nothing and names the reason on stderr. An error never
reports `done: true` or `verified: true`.

## Alternatives considered

### Keep task state in `store.txt`

Rejected. The receipt names the store version, and a finish that rewrote
`store.txt` would change the version it had just recorded. Files of their
own under `tasks/` keep the store version stable and need no change to the
store format or to `hueraki-spec`.

### `.hueraki/tasks/` next to the store

Rejected. The stage-1 lock is `store.lock` of the store directory, and
`--store D` already names where a run's state is. Task files inside the
store directory are covered by the same lock and travel with the store.

### Exit 1 for an unknown task or a second finish

Rejected. Exit 1 of `task finish` means "the gates ran and the work is not
done". A caller that reads 1 fixes code or links and runs finish again;
for an unknown or finished task that loop never ends.

### A signed receipt

Deferred to stage 3 (consent tokens). A digest that anyone can recompute
is enough to catch an edited receipt in CI when the done record in the
store is the reference, which `task verify` compares byte for byte.

## Consequences

- "Done" for a claim is a file in the store that only `task finish` writes,
  and only after both gates passed in the same process.
- CI can run `raki task verify` on a committed receipt: it fails when the
  spec, the store or the linked code changed after the finish.
- A spec edit after `task start`, an added claim included, is drift and
  blocks the finish. A task is started after the claims are written.
- A store directory can hold a `tasks/` directory. Commands that list the
  store directory by hand see it; `Store::open` does not read it.
- `raki.reqspec` gains four claims:
  `claim_task_done_needs_closure_and_no_drift`,
  `claim_task_verify_fails_on_mismatch`, `claim_task_json_carries_next` and
  `claim_task_out_of_order_call_refused`.

## Related

- ADR-0004 (strict closure), ADR-0011 (the CLI contract), ADR-0012 (store lock
  and versions), ADR-0013 (non-vacuous gates, pinned sources).
- Issues #121, #122, #123.
