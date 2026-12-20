---
id: "0016"
title: "raki mcp: a stateless MCP server over stdio for the task and proposal contract"
status: proposed
created: 2026-12-06
updated: 2026-12-11
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0016: `raki mcp`

## Context

Stages 0 to 2 of the MCP track gave raki a JSON envelope with stable names
(ADR-0011), a store lock and content versions (ADR-0012), a task flow whose
"done" is decided by code (ADR-0014) and a spec write that goes through
`propose`, `approve` and `apply` (ADR-0015). An agent still reaches all of
it through a shell: it builds command lines, and a host cannot list what
raki offers or tell a read from a write (issue #125, RES-TT-028).

This record adds `raki mcp`, a Model Context Protocol server over the
standard streams, and the one thing a retried write needs that the
commands did not have: an idempotency key. It is stage 3 of the MCP track.
Streamable HTTP, a shared remote node, MCP resources, prompts,
subscriptions and elicitation, signed approval, and a host hook that blocks
a raw edit of a `*.reqspec` file are not decided here.

## Decision

### 1. Transport and framing

```
raki mcp
```

`raki mcp` takes no argument. Any further argument is a usage error (exit
64) and nothing is read.

The server reads JSON-RPC 2.0 messages from standard input and writes
responses to standard output. A message is one line of UTF-8 text that
ends with a line feed; a last line without a line feed is read too. A
line of only whitespace is skipped. A line is at most 1,048,576 bytes; a
longer one is discarded up to its line feed and answered as a parse error.

Every line the server writes to standard output is one JSON object with
`"jsonrpc":"2.0"` and the `id` of the request it answers, followed by a
line feed, and nothing else is ever written there. Log lines and the
standard error of a command go to the standard error of the server. A
request gets exactly one response line. A notification (a message without
`id`) gets none, whatever its method. The server sends no request and no
notification of its own.

End of input ends the process with exit 0. So does a standard output that
can no longer be written.

### 2. The JSON reader

Requests are read by a hand-written reader in `hueraki-cli` (no external
crate, ADR-0001). It accepts one JSON value per line and is strict:

- the bytes of the line must be UTF-8;
- arrays and objects nest at most **32** levels deep;
- an object that names a key twice is rejected;
- a `\u` escape of a surrogate must be a high surrogate followed by a
  `\u` escape of a low surrogate; an unpaired one is rejected;
- a number must follow the JSON grammar and must be finite as a 64-bit
  float; `1e999` is rejected;
- a raw control character inside a string is rejected.

A rejected line is a parse error. The reader works on bounded input with a
bounded depth, and takes no index or slice of the request bytes that can
fail: no input ends the process, and after any rejected line the next
line is read and answered as usual.

### 3. Methods and error codes

| Method | Result |
|---|---|
| `initialize` | `protocolVersion`, `capabilities` (`{"tools":{"listChanged":false}}`), `serverInfo` (`name` `raki`, `version` the crate version) |
| `ping` | `{}` |
| `tools/list` | `{"tools":[...]}`, section 4 |
| `tools/call` | a tool result, section 5 |

The protocol versions the server answers are `2024-11-05`, `2025-03-26`,
`2025-06-18` and `2025-11-25`. When `initialize` asks for one of them the
answer names that one; for any other, or none, it names `2025-11-25`.

The server needs no handshake. `tools/list` and `tools/call` are answered
the same way whether or not `initialize` was sent, and nothing a request
carries (a version, a capability, `_meta`) changes how a later request is
answered. A host that follows a revision without the `initialize`
handshake and without protocol sessions can therefore use the server as
it is; a host that still sends `initialize` and
`notifications/initialized` gets the answer above and silence for the
notification.

| Code | When | `id` of the response |
|---|---|---|
| -32700 | the line is not one JSON value by section 2 | `null` |
| -32600 | the value is not a request object: not an object (a batch array included), `jsonrpc` is not `"2.0"`, `method` is not a string, or `id` is present and is neither a string nor an integer | `null` |
| -32601 | a request with a method outside the table | the request's |
| -32602 | `tools/call` whose `params` is not an object, whose `name` is not a tool of section 4, or whose `arguments` do not fit the `inputSchema` of the tool (section 4) | the request's |

A -32602 is raised before any command runs. An object without `method`
that carries `result` or `error` is a response to a request the server
never sent and is ignored.

### 4. Tools

Thirteen tools, with no prefix. The name of a tool is the name of the
command with `-` and the space of `task start` written as `_`.

| Tool | Command it runs | Arguments (`*` required) | Write |
|---|---|---|---|
| `check` | `check SPEC` | `spec`* | no |
| `conflicts` | `conflicts SPEC` | `spec`* | no |
| `rank` | `rank SPEC` | `spec`* | no |
| `backlog` | `backlog --root ROOT` | `root`*, `severity` | no |
| `owner_inbox` | `owner-inbox SPEC EMAIL` | `spec`*, `email`* | no |
| `lineage` | `lineage SPEC NODE [--store D]` | `spec`*, `node`*, `store` | no |
| `task_start` | `task start --claim C... --spec S` | `claims`* (array of strings, at least one), `spec`*, `store`, `idempotency_key`* | yes |
| `task_finish` | `task finish --task T` | `task`*, `store`, `idempotency_key`* | yes |
| `task_verify` | `task verify RECEIPT` | `receipt`*, `store` | no |
| `propose` | `propose SPEC --fragment - --record` | `spec`*, `fragment`* (the fragment text), `store`, `idempotency_key`* | yes |
| `approve` | `approve --proposal P --by WHO` | `proposal`*, `by`*, `resolve` (array of `CONFLICT=CLAIM`), `store`, `idempotency_key`* | yes |
| `apply` | `apply --proposal P --token-stdin` | `proposal`*, `token`*, `expect_version`, `store`, `idempotency_key`* | yes |
| `snap_add` | `snap add --url URL --quote-file -` | `url`*, `text`* (the quote text), `visibility`, `alias`, `role`, `stated_by`, `date`, `overlay` (ADR-0025) | yes, the overlay only; no key |

`tools/list` returns for each tool `name`, `description` and
`inputSchema`. A description is at most 120 characters. An `inputSchema`
is `{"type":"object","properties":{...},"required":[...],
"additionalProperties":false}`; every property is a string, except
`claims` and `resolve`, which are arrays of strings.

Arguments are checked against the schema by the server: an argument the
schema does not name, a missing required one, a value of another type and
an empty `claims` array are -32602. Beyond the schema:

- a string argument, and an item of `claims` or `resolve`, must not be
  empty, must not contain a NUL character and must not begin with `-`.
  The exceptions are `fragment` and the `text` of `snap_add` (ADR-0025):
  text, never an argument of a command line. No argument can therefore be
  read as a flag such as `--store`, `--record` or `--closure`;
- `idempotency_key` must have the format of section 7.

`expect_version` of `apply` is passed as `--expect-version`; `apply` is the
only command of the table that accepts that flag. `store` is passed as
`--store`; without it the command uses `.hueraki/store` of the working
directory of the server. The `token` of `apply` is never an argument of
the command line: it is written to the standard input of the child, and
`--token-stdin` makes `raki apply` read it there (section 5).

### 5. How a tool call runs, and the tool result

A tool call runs the command of the table as a child process: the binary
that is running the server (`std::env::current_exe`), spawned directly,
with the argument vector `<command and its arguments>
--format json`. Each tool argument is one item of that vector. No shell is
involved and no argument is joined into a command line. The fragment of
`propose` (`--fragment -`), the token of `apply` (`--token-stdin`) and the
text of `snap_add` (`--quote-file -`) are written to the standard input of
the child; every other child gets an empty standard input. It inherits the
working directory and the standard error of the server; its standard
output is read by the server and never copied to the server's own. Calls
run one after another, each to its end; there is no timeout.

**The approval token is never on the argument vector of the child.** A
command line is readable by every local user of the host (the process
list, `/proc/<pid>/cmdline`), so an argument would show the token to
other users while the child runs. The server puts `--token-stdin` on the
argument vector of `apply` and `--token` nowhere, writes the token bytes
to the standard input of that child and nothing else, and closes the
pipe. The token is in no environment variable either.

The result of `tools/call` is

```
{"content":[{"type":"text","text":"<one JSON object on one line>"}],"isError":<bool>}
```

and the text is

```
{"schema":"hueraki.mcp-result.v1","tool":"<tool>","status":"<status>","next":[...],"result":<envelope or null>}
```

`result` is, byte for byte, the JSON object the command printed under
`--format json`: the envelope of ADR-0011, ADR-0014 or
ADR-0015, or the report of `backlog`. It is `null` when the command
printed no JSON object. `status` is the `status` of that envelope. When
the envelope has none (`backlog`) or there is no envelope, it is derived
from the exit code: `ok` (0), `findings` (1), `usage_error` (64),
`malformed` (65), `unreadable` (66), `io_error` (73 and a child that
could not be started or was killed), `locked` (75), `version_mismatch`
(76), `refused` (anything else). The text has no `exit_code` key.

`isError` is true exactly when the command ended outside the presence
band, that is with an exit code other than 0 and 1: a usage error, an
unreadable or malformed input, a held lock, a version mismatch, a refused
`approve` or `apply`, an unknown task or proposal, a reused idempotency
key. A result with `isError` true still carries `status` and `next`.

Exit 1 is a finding and is not an error: conflicts, a `conflicts` run
the solver could not decide, a spec that does not parse, a `task_finish` with
`done: false`, a `task_verify` that is not verified. The server never
rewrites a `status`: a finding keeps the status the command gave it and is
never reported as `ok`.

### 6. `next`

`next` of a tool result is an array of tool names, each one a tool of
section 4. For the task and proposal tools it is the `next` of the
envelope with every command name written as its tool name (`task start`
becomes `task_start`, `task finish` `task_finish`, `task verify`
`task_verify`; `propose`, `approve` and `apply` are unchanged), so the
tables of ADR-0014 section 8 and ADR-0015 section 7 hold: after a stored
`propose` without an open conflict it names `approve`, after `approve` it
names `apply`, after an applied `apply` it is empty, after `task_start`
it names `task_finish`, and after a `task_finish` with `done: true` it
names `task_verify` and not `task_finish`.

For the other tools `next` is fixed by the exit code:

| Tool | Exit 0 | Exit 1 | Other |
|---|---|---|---|
| `check` | `["conflicts"]` | `[]` | `[]` |
| `conflicts` | `[]` | `["propose"]` | `[]` |
| `rank`, `backlog`, `owner_inbox`, `lineage` | `[]` | `[]` | `[]` |

The same table is the `next` of a task
or proposal tool, or of `snap_add`, whose command printed no envelope:
`[]` for every exit code, and `[]` for a child that could not be started
or was killed.

### 7. Idempotency keys

A write command accepts `--idempotency-key K`: `task start`, `task
finish`, `propose --record`, `approve` and `apply`. The flag is optional
on the command line, and without it each command behaves exactly as
before this record. The five write tools of section 4 require it; the
read tools do not have it. A key names one intended write, so that a
caller that did not see the answer can send the same call again.

**Format.** A key is 8 to 128 characters, each an ASCII letter, a digit,
`-` or `_`, and the first a letter or a digit. Any other value is a usage
error of the command and a -32602 of the tool, and nothing is written.

**Storage.** A key is recorded in a file of its own,
`idempotency/<digest>.key` of the store directory, where `<digest>` is
the SHA-256 digest of the key as 64 lowercase hexadecimal digits. The key
as given is never part of a path. The record holds `key: value` lines:
`schema: hueraki.idempotency.v1`, `key-sha256`, `command` (`task-start`,
`task-finish`, `propose`, `approve`, `apply`), `request-sha256`, `handle`
(the task id or the proposal id), `status`, `exit`, `next` and `response`
(the JSON response of the call, on one line). `request-sha256` is the
SHA-256 digest of the command name and of every argument of the call
other than `--idempotency-key` and `--format` with their values, each
followed by a NUL byte; for `propose` the digest of the fragment bytes is
one more item; for `apply --token-stdin` the digest of the token bytes is
one more item. A token read from `--token` stays an argument and is
covered as every argument is. The key record therefore binds an `apply`
to its token without holding it: the same key with another token is
another call and is refused, and no file of the store holds the token. A
record is created while `store.lock` of the store directory is held, in
the same locked section as the write it stands for, and a record that
stands for a write that was made is never overwritten. `store.txt` is
never written for a key, so the store version does not change.

**What records a key.** A call records its key only when it created a
record that is created once: `task start` that wrote a task, `propose
--record` that stored a proposal (verdict `ok` or `conflicts`), `approve`
that wrote the approval record, `apply` that wrote the spec, and `task
finish` that wrote the done record. A refusal, an error and a `task
finish` with `done: false` record nothing: the same key can be sent again
and the call runs again.

**A write with a key creates one record.** `task start` and `propose
--record` draw a new id on every run, so they are the two keyed commands
that could write a second task or proposal when a call is sent again.
They create the key record before the write it stands for. Once the id
is drawn, and while `store.lock` is held, the record is created as a
*pending* record: the lines above, with the drawn id as `handle` and the
complete response, status, exit code and `next` of the call, and one
more line, `state: pending`. Only then is the task or the proposal
written. After the write the record is finalised: it is replaced by the
same lines without the `state` line. A `task start` or `propose
--record` that finds a pending record for the same command and the same
`request-sha256`, and whose handle names a task or proposal record that
exists, is answered from the key record alone, as a replay: it reads no
spec, runs no checker, draws no id and writes no file. A retry after a
key record that failed to be finalised therefore creates no second
record: exactly one task or proposal exists for the key. A pending
record whose handle names no task or proposal record stands for a write
that was never made. It counts as absent, whatever its command and
digest: the call runs as a first call and replaces it. When the pending
record cannot be written, the command ends with `io_error` (exit 73)
before any task, snapshot, proposal or fragment file is created. When
the task or proposal write fails, the pending record is removed.

`task finish`, `approve` and `apply` draw no id: they name a task or a
proposal that exists, and the done record, the approval record and the
applied record are each created once. They record the key after the
write, as a record without a `state` line. The same call after a key
record that failed is refused as out of order (`already_done`,
`already_approved`, `already_applied`) and writes nothing.

**Replay.** A command with a key takes the lock and looks the key up
before it looks at the state of the task or the proposal. When the key is
recorded for the same command and the same `request-sha256`, the call is
a replay: nothing is written, no id or token is used, the stored response
is printed again and the exit code is the recorded one. The task id or
proposal id is therefore the one of the first call. In text mode a replay
prints `replayed=true status=<status> handle=<id>` and the `next=` line.
A replay under a lock held by another process is exit 75, as any write.

In JSON mode a replay prints the stored response with one key added as
its last key, `"replayed":true`, and nothing else changed. The marker is
there because the stored `next` is the one of the first call and may be
stale: after a replayed `propose` it still names `approve`, also when the
proposal was approved or applied since. The `response` line of the key
record is not rewritten, a first response has no `replayed` key, and the
`result` of a tool result (section 5) is the marked response.

When the key is recorded for another command or another
`request-sha256`, the call is refused: status `idempotency_key_reused`,
exit 77, nothing written. A record that cannot be read or is not a record
is `malformed_idempotency_record`, exit 65.

**The approval token is not stored.** The response recorded for `approve`
has `"token":null`. The token exists in the output of the first `approve`
and nowhere else, as ADR-0015 section 3 requires, so no file under the
store directory lets a reader build an `apply` call. A replayed `approve`
hands out no second token and reports `token: null`; a caller that lost the
first answer proposes again.

When the write was made and the key record cannot be written or
finalised, the command ends with `io_error` (exit 73) and says that the
write was made; the write is not undone. For `task start` and `propose
--record` the same call with the same key is then a replay of the pending
record; for `task finish`, `approve` and `apply` it is refused as out of
order.

### 8. `approve` through MCP: what it records and what it cannot prove

The `approve` tool runs `raki approve` with a standard input that is not a
terminal, so the approval record says `via: pipe`, never `tty`. `by` is a
required argument and is recorded as given; it must be
an email address.

In plain words: **the `approve` tool lets the calling agent perform the
human step.** The agent that proposed a fragment can call `approve` with
any `by` value and then `apply` with the token it was handed. The record
then says who the call claimed to be and that it did not come from a
terminal; it does not show that a person agreed. Stage 3 keeps the step
explicit, recorded, single-use and visibly not interactive. A host that
wants a person in the loop must withhold or confirm the `approve` tool
itself (a permission prompt per tool call). Closing the gap inside raki is
the later stage of ADR-0015 section 5: an approval the agent has no handle
on, by MCP elicitation, a signed token or an out-of-band channel.

Task ids and proposal ids are checked by the commands as before (ADR-0014
section 2, ADR-0015 section 2) before any path is built; the server adds
no path of its own.

### 9. No state between calls

The server keeps nothing from one call for the next. The spec path, the
store directory, the task id, the proposal id, the approval token and the
receipt path are arguments of each call. A value that a call leaves out is
never filled in from an earlier call: `store` falls back to the fixed
default of the command. The server opens no file of the store and holds
no lock; the lock is taken and released by the child of each call. A flow
whose calls go to different server processes has the result of the same
calls made to one.

## Alternatives considered

### Run the commands in process

Rejected for this stage. Every command ends through `process_exit`, and
several print as they go. A child process per call gives the server the
exact bytes and exit code of the command, keeps a failed call from ending
the server, and makes "no state between calls" true by construction. The
cost is one process start per call.

### Keep idempotency in the server

Rejected. The server would have to hold `store.lock` around the child,
which then could not take it, or record the key outside the lock, where
two server processes could both run the write. Inside the command the key
is checked and recorded in the locked section of the write, under any
transport.

### Store the whole `approve` response for replay

Rejected. It would put the approval token into a file under the store
directory (ADR-0015 section 3).

### `Content-Length` framing

Rejected. The stdio transport of MCP is newline-delimited JSON; headers
are the framing of another protocol.

### Lineage and invariant writes as tools

Deferred. `lineage attach` and `invariant add` write `store.txt` and
already take `--expect-version`; they need their own decision on
idempotency before they are offered to an agent.

## Consequences

- A host lists thirteen raki tools and can tell the five keyed writes from
  the seven reads by `idempotency_key`; `snap_add` has none (ADR-0025).
- A write that is sent twice with one key happens once, also when the
  key record of the first call could not be finalised (issue #140).
- A store directory can hold an `idempotency/` directory. `Store::open`
  does not read it.
- `task` commands gain exit 77 for a reused key.
- `raki.reqspec` gains five claims:
  `claim_mcp_tool_result_carries_envelope_and_next`,
  `claim_mcp_error_outcome_is_tool_error`,
  `claim_mcp_server_keeps_no_call_state`,
  `claim_mcp_write_replay_writes_once` and
  `claim_mcp_stdout_is_jsonrpc_only`.
- `raki.reqspec` gains `claim_mcp_apply_token_not_on_argv` (issue #136).
- `raki.reqspec` gains `claim_write_with_key_creates_one_record`
  (issue #140).

## Related

- ADR-0001 (zero external crates), ADR-0003 (process tests of the CLI),
  ADR-0011 (the CLI contract), ADR-0012 (store lock and versions), ADR-0014
  (task flow), ADR-0015 (propose, approve, apply), ADR-0025 (`snap_add`).
- Issues #121, #123, #124, #125, #136, #140.
