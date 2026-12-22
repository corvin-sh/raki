---
id: "0032"
title: "raki show: the fields and the text of each claim as JSON"
status: proposed
created: 2026-12-23
updated: 2026-12-23
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0032: `raki show` prints the fields and the text of each claim

## Context

A tool that hands a claim to a person or an agent needs its wording, owner,
priority, status and sources. No command printed them: `raki rank --format
json` gives ids and kinds only. Tools therefore scanned the spec text on
their own and got it wrong. A scan that knew only one-word kinds found no
text for `api requirement x`, and a scan by name returned `module x` and
`person x` blocks as the text of a claim.

[ADR-0031](0031-public-surface-and-contract-v1.md) section 1 lists 19
top-level commands. It is accepted and is not edited; this record adds one
command to its list.

## Decision

### 1. One new command

`raki show SPEC [--claim ID] [--format json|text]` is the twentieth
top-level command. The rest of ADR-0031 holds for it unchanged: the exit
codes, the `raki.spec-report.v1` envelope and the closed `status` list,
which gains no value.

### 2. What an item holds

With `--format json` the envelope has `command` `show`, and `items` has one
object per claim of the spec, in document order. Claims that are rejected,
superseded or waived are listed too: `show` reports what the spec says, and
`status` tells the reader which claims count.

Each item has the keys `id`, `kind`, `status`, `owner`, `priority`,
`sources`, `assertions` and `span`. `span` holds the file, the line range
from the claim header to its closing `}`, and `text`, the exact source lines
of that range. The text is there so that a reader never has to open and cut
the file itself.

### 3. An unknown claim id is an error, not a finding

`--claim ID` selects the claims with exactly that id. When the spec has no
such claim the run exits 2 with status `missing_input` and a diagnostic of
kind `not_found` that names the id. ADR-0031 section 3 gives `missing_input`
that meaning: a claim id that the call names is not there. The finding
`not_found` stays with `lineage`.

### 4. The parser owns the line ranges

The line range of a claim is recorded by the parser in `hueraki-spec` while
it reads the claim, by position. It is not looked up by id: the parser
accepts `requirement x` and `api requirement x` in one spec, and both have
the id `claim_x`.

## Consequences

- The spec-report envelope has eight spec commands.
- `show` reads one spec file and refuses `--overlay-spec`, as `rank` does.
- The MCP server keeps its nine tools. `show` is not one of them.
- The internal text the parser stores in `Assertion.condition` for a
  modality is decoded by `hueraki-spec` and appears in no output field.
