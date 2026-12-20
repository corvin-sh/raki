---
id: "0017"
title: "raki snap: the quote overlay, its salts, and no fourth quote-hash form"
status: accepted
created: 2026-12-11
updated: 2026-12-11
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0017: `raki snap` and the overlay

## Context

A `url(...)` source cites a statement outside the repository by the URL of
its page and a hash of the quoted words (issue #181). `hueraki_core::intent`
computes and verifies that hash in three forms (issue #182): `sha256:<hex>`
for a public quote, `hmac:<kid>:<hex>` for a private one, and the legacy
`hmac:<hex>` that is read and never written.

Nothing stored the words yet. An agent fetches a page and has the text; raki
must keep it where it can be verified offline later, and where it is never
committed: the words of a private statement, the salts that key its hash and
the record that a statement was purged do not belong in git. A pilot kept one
salt in a file `salt`, written with mode 0644, and gave a hash no way to say
which salt made it; both are corrected here.

Issue #183 also leaves one question open: should a public quote be hashed
with a per-project public salt (`hmac:pub:<hex>`), so that a purged
third-party quote leaves no unsalted hash that an archived copy of the page
could confirm?

## Decision

### 1. `raki snap` never fetches

```
raki snap add     --url URL --quote-file FILE|- [--private] [--alias A] [--role R] [--stated-by H] [--date D] [--overlay DIR]
raki snap hash    --quote-file FILE|- [--private] [--overlay DIR]
raki snap refresh --url URL (--quote-file FILE|- | --deleted) [--overlay DIR]
raki snap purge   QUOTE-HASH --by SIGNER [--overlay DIR]
raki snap rotate  [--retire KID] [--overlay DIR]
```

The text of a quote comes from `--quote-file`: a file, or standard input for
`-`. raki opens no network connection and starts no program to fetch a page.
The agent, or a person, fetches; raki stores and hashes.

Every hash is computed by `hueraki_core::intent` (`quote_hash`, `salt_kid`,
`verify_quote`). The CLI holds no hash function, no HMAC and no
normalization of its own.

### 2. The overlay directory

The overlay is `--overlay DIR` when given, else the value of `$RAKI_OVERLAY`
when it is set and not empty, else `.raki/overlay` under the working
directory. The five subcommands create, change and delete files under that
directory and nowhere else. No subcommand edits a spec.

| Path under the overlay | Content |
|---|---|
| `.gitignore` | The single pattern `*`. Written by the first command that writes to the overlay, so the overlay is never committed by accident. |
| `snap/ID.txt` | The text of one quote, byte for byte as it was given. |
| `snap/ID.meta` | The record of that snapshot: URL, alias, quote hash, visibility, the attributes given, the UTC date of the snapshot. |
| `refetch/ID.N.meta` | One re-fetch of the URL of snapshot `ID`: the UTC date and `fetched` or `deleted`. `N` counts from 1. |
| `refetch/ID.N.txt` | The text of that re-fetch. Absent for `deleted`. |
| `tombstones/ID` | What is left of a purged snapshot: the line `purged YYYY-MM-DD by SIGNER`, then its URL, alias and visibility. No hash and no words. |
| `salts/KID` | One salt, 32 bytes. `KID` is `intent::salt_kid` of those bytes. |
| `salts/current` | One line: the kid of the salt that new private hashes use. |
| `salt` | The legacy salt of the pilot. Read, never written. |

`ID` is 32 hex digits read from `/dev/urandom`. It is not derived from the
words, the hash or the URL, so a file name says nothing about a quote and a
tombstone keeps its name without keeping a hash.

The directories `snap`, `refetch`, `tombstones` and `salts` are created with
mode 0700 and the files in them with mode 0600: the words of a private quote
are readable by their owner only, like the salts.

Files are written to a temporary name of the same directory and renamed, or
created with create-new. The overlay has no lock file: two snap commands
that run at once never leave a half-written file, and a hash made under the
salt that was current a moment ago still verifies, because a rotation keeps
the old salt.

### 3. Salts

- A salt is 32 bytes read from `/dev/urandom`, stored at `salts/KID`, where
  `KID` is `intent::salt_kid` of the bytes.
- `salts/current` names the kid in use. The first `--private` use that finds
  no salt at all creates one and points `salts/current` at it.
- The legacy file `salt` is still read. It is indexed by its `salt_kid`, it
  verifies and re-hashes both `hmac:KID:HEX` of that kid and a bare legacy
  `hmac:HEX`, and while no `salts/current` exists it is the salt in use. A
  hash made with it is written as `hmac:KID:HEX`. No command writes the bare
  legacy form.
- A salt file is created with mode 0600: it is opened create-new with that
  mode, never created wider and narrowed afterwards. `add`, `hash` and
  `rotate` are the commands that can create one.
- Whenever a snap command reads a salt file whose mode is not 0600, the
  legacy `salt` included, it prints one warning line on stderr:
  `raki snap: warning: salt-mode: PATH has mode MODE, expected 0600`. The
  warning changes neither stdout nor the exit code. A salt that others can
  read does not key anything: they can guess the words from the hash.

### 4. Rotation

`raki snap rotate` writes a new salt, points `salts/current` at it, and
re-hashes every private snapshot whose recorded hash verifies under a salt on
hand: by its kid, or under the legacy salt for a bare `hmac:HEX`. It prints
one line `rehash OLD-HASH -> NEW-HASH` per such snapshot. The spec is not
edited: the printed lines are what a person puts through `propose`,
`approve` and `apply`. A purged source has no snapshot and gets no line. A
snapshot whose salt is absent, or whose text no longer matches its hash, is
left as it is, with a `skip` line on stderr. Old salts stay.

`raki snap rotate --retire KID` deletes the salt of that kid, the legacy
`salt` too when that is its kid, and writes no new salt. Retiring the salt in
use is refused: exit 64, a message that names the kid and says to rotate
first, nothing on stdout, and no file of the overlay changes. Otherwise the
next private hash would have no salt, or would silently get a new one.

### 5. Purge

`raki snap purge QUOTE-HASH --by SIGNER` deletes the text of every snapshot
with that hash, its record (the only place where the overlay holds the hash)
and its re-fetch records and texts, and leaves a tombstone whose first line
is `purged YYYY-MM-DD by SIGNER`, with the UTC date. The tombstone is keyed
by the snapshot id and names the URL and the alias, not the hash: after a
purge no file of the overlay holds the words or a hash of them.

`raki check` does not read the overlay, so a spec that still cites the
purged source keeps exit 0. raki spawns no git here: the signer is the value
of `--by`.

### 6. Exit codes

The codes are the ones of ADR-0011.

| Code | When |
|---|---|
| 0 | Done. |
| 64 | A usage error: no subcommand, an unknown subcommand or flag, a flag without its value or given twice, a missing required argument, an extra argument, a URL, alias, date, role or handle that the `url(...)` grammar rejects, a value that is not a quote hash or a kid, both or neither of `--quote-file` and `--deleted`, retiring the salt in use. Stdout is empty and nothing is stored. |
| 65 | Malformed input: a quote with no text, a snapshot record of the overlay that does not parse, a `salts/current` that names no salt on hand. |
| 66 | Missing input: a `--quote-file` that cannot be read (or is not UTF-8), a URL or a hash with no snapshot in the overlay, a kid with no salt. Nothing is written. |
| 73 | A file under the overlay cannot be created, written, read or deleted, for example because the overlay path is a regular file; `/dev/urandom` cannot be read. |

### 7. `propose` refuses words held in the overlay

A proposal fragment is stored under the spec store and then written to the
spec, both of which are committed. `raki propose`, with and without
`--record` and so through the MCP `propose` tool as well, therefore reads
the texts held in the overlay (`snap/*.txt` and `refetch/*.txt`) before it
accepts a fragment. The overlay it reads is `$RAKI_OVERLAY`, else
`.raki/overlay`.

The fragment is refused when, with every run of whitespace read as one
space, it contains the normalized text of a stored quote, or one line of it
that is at least 24 characters long. The status is `refused`, the exit code
is 2, the message names the snapshot by its hash and alias and never prints
the words, and no proposal is stored.

With no overlay directory, or with one that holds no text, `propose` does
what it did before. A text of the overlay that cannot be read refuses the
fragment: the check does not pass on what it could not see.

### 8. The open question: no `hmac:pub:<hex>`

Not implemented. A public quote keeps `sha256:<hex>`. `hueraki-spec` and
`hueraki_core::intent` keep exactly three quote-hash forms.

A fourth form is not a change of the CLI. It would change the grammar of
`url(...)` sources, `intent::verify_quote` and its verdicts, the statement
"exactly one of three forms" of `docs/reqspec.md`, and the claims of issues
#181 and #182 that rest on it. It also needs its own decisions: where a
public salt lives when the overlay is not committed, and what a fork that
does not have it can verify.

What `snap purge` does for a public quote is remove the hash from the
overlay together with the words.

Residual: the `sha256:<hex>` of a public quote is in the spec line and in
git history. Whoever holds an archived copy of the page can hash a passage
and confirm that the purged source cited it. A purge of the overlay does not
change that; removing the spec line removes it from the tree only.

Follow-up: a per-project public salt, so that a public quote is cited by a
keyed hash as well, decided together with the grammar and the verifier in an
issue of its own.

## Alternatives considered

### Name snapshot files by the hash

Rejected. For a public quote the name would be an unsalted digest of the
words, and a tombstone that kept the name would keep it after the purge.

### Keep the hash in the tombstone

Rejected for now. A tombstone that holds `sha256:<hex>` is exactly the
record the purge is meant to remove. A later check that must match a
`supersedes` hash against a purged source can match by alias or URL, or a
keyed hash can be added to the tombstone when the public salt exists.

### Read the signer of a purge from git

Rejected. It would make `snap purge` spawn a program and depend on the
working directory being a repository. `--by` is explicit.

### Refuse a fragment by the hash of its lines

Rejected. A quote is seldom pasted line for line; containment of the
normalized text finds a quote that was re-wrapped.

## Consequences

- `raki snap` is a new top-level command with five subcommands.
- A working directory can hold `.raki/overlay/`, with a `.gitignore` of `*`.
- `raki propose` reads the overlay when one exists and has one more reason
  to refuse. A quote of one short word refuses every fragment that contains
  that word: a quote should be a sentence.
- The pilot's `salt` file keeps working and is reported while its mode is
  not 0600; `raki snap rotate` followed by `--retire` of its kid replaces it.
- `raki.reqspec` gains four claims: `claim_snap_retire_current_salt_refused`,
  `claim_snap_new_salt_mode_0600`, `claim_snap_purge_leaves_no_words` and
  `claim_propose_refuses_overlay_words`.

## Related

- ADR-0001 (zero external crates), ADR-0002 (single-file crates), ADR-0003
  (process tests of the CLI), ADR-0011 (the CLI contract), ADR-0015
  (propose, approve, apply), ADR-0016 (`raki mcp`).
- Issues #181, #182, #183.
