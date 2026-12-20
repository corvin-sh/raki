---
id: "0012"
title: "Store write lock, content versions, --expect-hash and atomic supersede"
status: proposed
created: 2026-12-06
updated: 2026-12-06
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0012: Store write lock, content versions, `--expect-hash` and atomic supersede

## Context

DEC-RAKI-003 D6 fixes how the spec store is persisted: load, change in
memory, render, write a temp sibling, rename. Its last clause says that
concurrent multi-writer use is out of scope. That clause was safe while one
person ran `raki` in one terminal. It is not safe for the MCP track (issue
#121, RES-TT-028), where several agent sessions write one store:

- **Lost update.** Two sessions open the store, each adds a record, each
  saves. The second rename replaces the first file. Both commands exit 0 and
  one record is gone.
- **Stale decision.** An agent reads the store, decides, and writes minutes
  later. Nothing tells it that the store changed in between.
- **Torn supersede.** `raki supersede` renames several documents one after
  the other. A rename that fails after the first one leaves the corpus half
  edited, and the command says so on stderr and exits 73.

This ADR supersedes the clause "concurrent multi-writer is out of scope" of
DEC-RAKI-003 D6. Everything else of D6 stays: the deterministic order, the
temp sibling, the single rename, and the combined `store.txt` of
DEC-RAKI-004 D2. DEC-RAKI-003 lives in the requirements repository and is
not edited by this change; it needs a follow-up there that points at this
ADR.

## Decision

### 1. Every store write holds an exclusive lock

The nine save sites of the CLI take a lock before they open the store and
release it after `Store::save` returned: `port`, `promote`, `invariant add`,
`invariant defer`, `invariant remove`, `invariant rename`, `lineage attach`
and both save paths of `lineage detach`. The read commands take no lock: the
single rename of D6 already gives a reader either the old file or the new
one.

The lock is the file `store.lock` in the store directory. It is created with
create-new semantics (`OpenOptions::create_new`), so of two processes that
try at the same time exactly one succeeds. It holds three lines:

```
pid: <process id of the holder>
started: <seconds since the Unix epoch>
holder: <command, for example "raki lineage attach">
```

A store directory that does not exist yet is created for the lock, and is
removed again with it when the command wrote no store into it.

A write command that finds the lock held by a live process does not wait
and does not retry. It exits 75, prints one stderr line that names the lock
path and the holder (pid and command), and writes nothing: `store.txt` keeps
its bytes. With `--format json` the one envelope has the
status `locked`. The caller decides when to try again.

The lock is released on every way out of the command: after the save, on a
refusal, on a usage error that is found after the lock was taken, on a
version mismatch, and on an IO or parse error. The paths that end the
process (`std::process::exit`) release it first; none leaves the file
behind. A process that is killed leaves it, and section 2 removes it.

### 2. A stale lock is recovered

A lock file is stale when one of these holds:

1. its `pid` is the pid of no running process. This is checked where
   `/proc/self` exists (Linux): the lock is stale when `/proc/<pid>` does
   not. Elsewhere a pid cannot be checked without a dependency and this rule
   is skipped;
2. its `pid` is the pid of the process that is trying to take the lock,
   which does not hold it: the number was reused;
3. its `started` time is more than 600 seconds in the past, whatever its
   pid. A store write takes milliseconds;
4. it has no readable `pid` line and the file is older than 10 seconds. A
   younger one counts as held, since its holder may be between creating the
   file and writing the three lines.

The next write command removes a stale lock, takes its own, goes on and
succeeds. It reports the recovery in one stderr line that names the path and
the reason. The removal is guarded by a second create-new file,
`store.lock.recover`, under which the lock is read again and removed only if
it still holds the stale content, so two commands that find the same stale
lock do not remove each other's new lock. A recover file older than 10
seconds is itself removed.

### 3. A version is a content hash

The store version is the FNV-1a 64-bit hash of the bytes of `store.txt`,
written as 16 lowercase hex digits. It is the hash function the store
already uses for candidate ids and evidence digests; no dependency is added.

- Equal bytes give equal versions. A save that changes a byte gives another
  version, up to hash collision; a save that changes nothing gives the same.
- A store directory that does not exist, one without `store.txt`, and an
  empty `store.txt` have the version of zero bytes, `cbf29ce484222325`.
- A legacy store (`invariants.txt` and `lineage.txt`, no `store.txt`) has
  the version of the `store.txt` its first save would write.

The version is not a counter and carries no order. FNV-1a is not a
cryptographic hash: the version detects a change, it does not authenticate
the store.

The spec version of a ReqSpec or fixture file is the same hash over the
bytes of that file.

### 4. JSON reads print the version

With `--format json` the version is a string field of the
envelope `summary`. No text output changes.

| JSON read | Version field |
|---|---|
| `check`, `solve`, `conflicts`, `resolve`, `propose`, `owner-inbox`, `lineage SPEC NODE`, `rank`, `axes` (envelope) | `summary.spec_hash`: the spec (or `--fixture`) file the command read |
| `drift-snapshot` (envelope) | `summary.spec_hash` for the current file and `summary.previous_spec_hash` for the previous one |
| `invariants list`, `lineage --invariant`, `lineage --file` (envelope) | `summary.store_hash`: the store the command read |
| `port`, `promote`, `lineage attach`, `lineage detach` (envelope, status `ok`) | `summary.store_hash`: the store after the command, which is the store it saved |
| `candidates list` (envelope) | none: it reads port drafts, not the store |
| `supersede --format json` | `version`, section 7 |
| `check --closure`, `drift`, `ingest`, `backlog`, `diff`, `check-drift`, `inbox dump`, `raki code` | none: ADR-0011 section 6 keeps their bytes |
| any of the above in text mode | none |

The field is the last key of `summary` (for `drift-snapshot` the last two,
`previous_spec_hash` first). An envelope with an error status keeps its
empty `summary` and has no version. `lineage SPEC NODE --store DIR` prints
`spec_hash` only.

`invariant add`, `invariant defer`, `invariant remove` and
`invariant rename` have no JSON output (ADR-0011 section 5) and print no
version; `invariants list --format json` gives the version after them.

### 5. `--expect-hash V` on every store write

The eight store write commands of section 1 accept `--expect-hash V`.
With the lock held and the store opened, and before
anything is changed, the command compares `V` with the store version. When
they are equal the command does what it does without the flag. When they
differ it writes nothing, prints one stderr line that names the expected and
the actual version, and exits 76. `store.txt` keeps its bytes and no temp or
lock file stays. With `--format json` the envelope has the
status `hash_mismatch`.

A `--expect-hash` without a value, and one given twice, is a usage
error: exit 64 (ADR-0011
section 2). Without the flag a write command checks no version; the lock
alone then keeps two writers from losing an update.

Read, decide, write is then: read the version from a JSON read, pass it to
the write. A 76 means "read again".

### 6. Exit codes and statuses

Two exit codes are new.

| Code | sysexits name | Meaning |
|---|---|---|
| 75 | EX_TEMPFAIL | The store (or the supersede root) is locked by a running command. Nothing was written. Try again. |
| 76 | EX_PROTOCOL | `--expect-hash` named another version than the current one. Nothing was written. Read again. |

The closed status set of the store-command envelope (ADR-0011 section 5)
grows from eight to ten:

| `status` | Exit code | Meaning |
|---|---|---|
| `locked` | 75 | Another command holds the store lock. |
| `hash_mismatch` | 76 | `--expect-hash` did not match. |

For both, `summary` is `{}` and `items` is `[]`, as for every status but
`ok`. Neither outcome exits 0 or 1, so ADR-0011 section 4 still holds: a
store the command could not use is never in the presence band.

A lock file that cannot be created because of an IO error (a read-only
store directory) is a store IO error, as a failed save is: exit 73
(ADR-0011 section 4).

### 7. `raki supersede` is all-or-nothing

`raki supersede` edits several documents. It now does so under a lock and
with a journal.

**Lock.** A run that is not `--dry-run` holds `<root>/.raki-supersede.lock`
from before the corpus is read until the last file is in place. The file,
the fail-fast exit 75 and the stale rule are those of sections 1 and 2. A
`--dry-run` takes no lock and writes nothing, unless it finds the journal of
an interrupted run, which it handles as a real run does.

**Journal.** Before the first document is replaced, the run writes for
every file `<stem>.md` of the plan the new text to `<stem>.raki-supersede.tmp`
and the current bytes to `<stem>.raki-supersede.bak`, syncs them, and
then creates `<root>/.raki-supersede.journal`:

```
raki-supersede-journal v1
state: applying
file: <path of an edited file, relative to the root>
...
```

Then it renames each temp file over its document. After the last rename it
rewrites the journal with `state: committed`, removes the backups and
removes the journal.

**Failure.** When a write or a rename fails, every file of the plan is put
back from its backup, byte for byte, and the temp files, the backups and
the journal are removed. The command exits 73 and its stderr says that
nothing was changed. It no longer reports a partially edited corpus.

**Interrupted run.** A run that was killed leaves the journal. The next
`raki supersede` on that root, under the lock and before it reads the
corpus, finishes it: a journal in state `applying` is rolled back (every
backup is renamed over its document, the temp files are removed), a journal
in state `committed` is completed (the backups are removed). It says so on
stderr and then goes on with its own arguments. A reader of the corpus is
not guarded by the lock; the journal is what bounds the time a mixed set
can be seen to the rename loop of one run or to the next `raki supersede`.

**Version.** The JSON output of `supersede` gains a last key, `version`:
the FNV-1a 64-bit hash (16 hex digits) over the files the plan would edit,
taken in plan order as path relative to the root, a zero byte, the current
bytes of the file, a zero byte. This amends ADR-0011 section 6 for
`supersede` only: its JSON has one more key.
`--expect-hash V` compares `V` with that version after the plan is
computed and before anything is written. When they differ the run edits
nothing and exits 76.

### 8. What does not change

- Text stdout and stderr of every command that succeeds, apart from
  the `version` key of `supersede --format json` and the text of
  `raki help`, which gains an entry for `--expect-hash` and the exit
  codes 75 and 76 of `supersede`. The usage lines the commands print on a
  usage error are unchanged.
- The JSON shapes ADR-0011 section 6 keeps, apart from that key.
- `store.txt`: no field is added, and a store written before this ADR opens
  as it did. The version is computed, not stored.
- The temp file of a save stays `.store.txt.tmp.<pid>`: two live writers
  have different pids, and the lock lets only one of them save.

## Alternatives considered

### `flock` or `fcntl` locks

Rejected. `std` has no stable advisory lock for the pinned toolchain, and
ADR-0001 forbids `libc`. A create-new file needs `std` only and can be seen
and removed by an operator.

### Wait for the lock

Rejected. A waiting command hides contention from the agent that caused it
and can hang a session. Exit 75 is cheap to retry and the caller knows its
own deadline.

### A version counter in `store.txt`

Rejected. It changes the store format, it changes on a save that changes
nothing, and two branches that are merged by git would both carry "version
7". A content hash needs no field and is equal exactly when the bytes are.

### Copy the corpus and swap the directory in `supersede`

Rejected. The corpus is a git working tree with many files the plan does not
touch; a directory swap would rewrite all of them.

## Consequences

- Two agent sessions cannot lose a store write: one of them exits 75, or,
  with `--expect-hash`, 76.
- A killed command leaves `store.lock`. The next write removes it when the
  holder is gone; an operator may delete it by hand.
- `store.lock`, `store.lock.recover`, `.raki-supersede.lock` and
  `.raki-supersede.journal` are run-time files and are ignored by git.
- `hueraki-spec` gains `StoreLock`, `content_version`, `Store::version`,
  `Store::open_with_version` and the `StoreError` variants `Locked` and
  `VersionMismatch`.
- `raki.reqspec` gains four claims: `claim_store_write_refused_while_locked`,
  `claim_expect_hash_mismatch_refuses_write`,
  `claim_json_read_reports_version` and `claim_supersede_all_or_nothing`.
- A library user of `Store::open` and `Store::save` is not locked by the
  library: it takes a `StoreLock` itself, as the CLI does.

## Related

- DEC-RAKI-003 D6, DEC-RAKI-004 D2 (requirements repository).
- ADR-0001 (no external crates), ADR-0011 (the CLI contract, the envelope and
  its status set).
- Issue #121; RES-TT-028 (raki MCP distribution).
