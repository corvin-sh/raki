---
id: "0025"
title: "MCP snap_add: the caller supplies the text; the approve tool says it is unattested"
status: withdrawn
created: 2026-12-11
updated: 2026-12-11
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0025: the MCP tool `snap_add`, and the wording of `approve`

## Context

`raki snap add` (ADR-0017) stores the words of a quoted statement in the
overlay directory, outside git, and prints the finished `source ... =
url(...)` line for a spec. It never fetches: the text comes from a file or
from standard input.

Agents reach raki through `raki mcp` (ADR-0016), which has thirteen tools
and none for a snapshot. An agent that wants to cite a statement has to
leave the MCP surface and build a `raki snap add` command line itself.
Issue #191 asks for the same safe path as a tool: the caller supplies the
text, the server never fetches.

The issue also asks that the `approve` tool says plainly what ADR-0016
section 8 and ADR-0022 already decide: an approval given through MCP
carries no attestation. The description of a tool is the one text every
host shows the agent, so it is the place to say it.

This ADR adds to ADR-0016 and ADR-0017. Section 4 of ADR-0016 (the tool
table) is updated in place to fourteen tools; ADR-0016 is `proposed`.

## Decision

### 1. The tool `snap_add`

`tools/list` returns fourteen tools: the thirteen of ADR-0016 in their
order, with unchanged names and schemas, then `snap_add`.

| Argument | Required | Becomes |
|---|---|---|
| `url` | yes | `--url URL` |
| `text` | yes | the standard input of the command (`--quote-file -`) |
| `visibility` | no | `private`: `--private`. `public` or absent: nothing |
| `alias` | no | `--alias A` |
| `role` | no | `--role R` |
| `stated_by` | no | `--stated-by H` |
| `date` | no | `--date D` |
| `overlay` | no | `--overlay DIR` |

Every argument is a string, and the schema sets `additionalProperties`
false. The command of a call is

```text
raki snap add --url URL --quote-file - [--private] [--alias A] [--role R] [--stated-by H] [--date D] [--overlay DIR] --format json
```

- `text` is the quote itself. The server writes it to the standard input
  of the child and closes the pipe. It is never an item of the argument
  vector, so the words do not show in the process list. Like `fragment` of
  `propose`, `text` is exempt from the rule on argument values: it may be
  empty, begin with `-` or hold any character. The command judges it: a
  text with no words is exit 65.
- Every other argument is one item of the argument vector and follows the
  rule of ADR-0016 section 4: a value that is empty, begins with `-` or
  holds a NUL character is a -32602, and no command runs.
- A `visibility` other than `public` and `private` is a -32602, and no
  command runs.
- The tool has no `store` argument: a snapshot is not in the store. It has
  no argument that names a file to read: the only source of the text is
  the `text` argument.
- Without `overlay` the command uses `$RAKI_OVERLAY` of the server
  process, else `.raki/overlay` of its working directory, as `raki snap
  add` does (ADR-0017 section 2).

### 2. What a `snap_add` call may write, and that it never fetches

A `snap_add` call creates or changes files under the overlay directory and
nowhere else. The spec file and the store directory (`.hueraki/store`) are
left exactly as they were. The server opens no network connection and reads
no file the caller names: the stored `snap/ID.txt` holds, byte for byte,
the `text` argument, and the `url` is only recorded.

The server adds no code path that writes a snapshot. The write is the one
of `raki snap add`, in the child process; the four rules of ADR-0017
(never fetch, write only under the overlay, check before the first write,
salt files 0600) hold because the same command runs. For the same `url`,
`text`, visibility and options, the tool and the command line give the
same `source` line and the same `quote_hash`: `sha256:` for a public
quote, `hmac:KID:` with the salt in use for a private one.

### 3. No idempotency key

`snap_add` writes, and it has no `idempotency_key`. The other write tools
need a key because a second run would write a second thing (a second task,
a second proposal) or fail on a consumed one. `raki snap add` is safe to
send twice as it is: the same text of the same URL at the same visibility
replaces the record of that snapshot and stores no second one (ADR-0017).
Two equal calls leave one `snap/ID.txt` and one `snap/ID.meta` and return
the same `source` line.

Key records live in the store directory (ADR-0016 section 7). A key for
`snap_add` would make the tool write to the store, which section 2
forbids.

The rule "a write tool is one whose schema has `idempotency_key`" of
ADR-0016 therefore reads: the five writes to the store and the spec have
the key; `snap_add` writes only to the overlay and has none.

### 4. `raki snap add --format json`

The server runs every command with `--format json` (ADR-0016 section 5),
so `snap add` accepts `--format json|text`. `text` is the default and
prints what `snap add` printed before this ADR, byte for byte. No other
`snap` subcommand takes the flag, and their output does not change.

With `--format json` a stored snapshot prints one JSON object on one line:

```text
{"schema":"hueraki.snap.v1","command":"snap-add","status":"ok","source_line":"source ALIAS = url(\"URL\") quote_hash \"HASH\" ... visibility public","quote_hash":"HASH","alias":"ALIAS","visibility":"public","next":["propose"]}
```

`source_line` is the line that text mode prints. `next` names `propose`:
the line goes into a fragment. The object never holds the quote text.

A call that stores nothing prints nothing on stdout in either format: the
reason is on stderr and the exit code is the one of ADR-0017 section 6
(64 usage or grammar, 65 no words, 66 unreadable, 73 overlay IO). A
`--format` value other than `json` and `text` is exit 64.

### 5. The tool result

The result is the one of ADR-0016 section 5 with nothing special for this
tool. On success `result` is, byte for byte, the object of section 4,
`status` is `ok`, `next` is `["propose"]` and `isError` is false. When the
command ends outside exit 0 and 1 (an empty text, a value the `url(...)`
grammar rejects), `result` is `null`, `status` is derived from the exit
code (`malformed`, `usage_error`, ...) and `isError` is true; no file was
written. Neither the result nor any line the server writes to its stdout
holds the quote text.

### 6. The description of `approve` says: unattested

The description of the `approve` tool becomes

```text
Record who approves a pending proposal; returns the apply token. An approval given through MCP is unattested.
```

It contains the word `unattested`, in one plain sentence, and stays within
the 120 characters of ADR-0016 section 4. What the word means is decided
elsewhere and does not change: the record says `via: pipe`, the `by` value
is a claim of the caller (ADR-0016 section 8), and the applied line counts
as attested only when an allowed signer signs the commit that applies it
(ADR-0019, ADR-0022). The behaviour of `approve` does not change.

## Alternatives considered

- **Let the server fetch the URL.** Rejected by the issue and by ADR-0017:
  a fetch from the agent's process is a network call raki cannot audit,
  and the words of a private page would pass through it unasked.
- **A `quote_file` argument.** Rejected: the server would read a file the
  caller names, which is an oracle for any file the server can read. The
  agent already holds the text.
- **An `idempotency_key` argument.** Rejected, section 3.
- **Pass the text as an argument of the command.** Rejected: a command
  line is readable by every local user of the host (ADR-0016 section 5).
- **A `private` boolean.** Rejected: every schema property of the tool
  table is a string or an array of strings; `visibility` uses the words of
  the `source` line.
- **Tools for `snap hash`, `refresh`, `purge` and `rotate`.** Not asked
  for. `purge` and `rotate` are steps of a person.
- **Put the unattested note in the result of `approve`.** The envelope of
  `approve` already prints the attestation state (ADR-0022). The issue
  asks for the description, which the agent reads before it calls.

## Consequences

- A host lists fourteen tools. Six write; five of them carry
  `idempotency_key`.
- `raki snap add` gains `--format json|text`. Scripts that read its text
  output are unaffected.
- `raki.reqspec` gains `claim_mcp_snap_add_writes_only_overlay` and
  `claim_mcp_approve_description_says_unattested`.
- The existing tests that count or enumerate the tools say fourteen.

## Related

- ADR-0016: `raki mcp`. ADR-0017: `raki snap` and the overlay.
- ADR-0019 and ADR-0022: attestation of approvals.
- Issue #191; issue #183 (`raki snap`).
