---
id: "0020"
title: "Overlay spec layering: add-only, overlay-collision, RAKI_OVERLAY_SPEC, propose routing and the intent statement"
status: proposed
created: 2026-12-11
updated: 2026-12-13
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0020: overlay spec layering

## Context

A public spec must be publishable on its own. Private sources, and the
claims that cite them, must live in a private repository. ADR-0018 section 6
added the form: a second file that starts with `extends "MODULE"`, given to
`raki check` with `--overlay-spec`, read after the public file as one text.

Four things were open after ADR-0018 (issue #186):

- An id that both files declare was reported by the rule of one file,
  `duplicate <kind> "<id>" (first at line N)`, with the line number of the
  joined text. A claim name that both files declare was accepted: one name
  with two owners in two repositories, and no message.
- The overlay file could be named on the command line only.
- `raki propose` and `raki apply` knew one spec file. A fragment that cites
  a private source could only be written to the public spec.
- A private source could support a public claim only by restating the claim
  in the overlay file, which is a second declaration of the claim.

This ADR extends ADR-0018 section 6 and ADR-0015. It changes neither: the
texts of both stay as they are.

## Decision

### 1. Layering is add-only

The overlay file adds `person`, `priority`, `source`, `hosts`, `objective`,
`contribution` and claim declarations, and `intent` statements (section 6).
It may cite every id of the public file. It never redefines one: there is no
precedence and no "last wins". The public file cites nothing of the overlay
file, and it must parse on its own, as before.

The two texts are joined, the public file first, and the joined text is
parsed once by `hueraki_spec::parse_reqspec`. There is no second parser and
no merge of two parsed documents. The joined text is a spec that starts with
`extends "MODULE"`: its first line is that statement, the `module` line of
the public file and the `extends` line of the overlay file are left empty,
and every other line keeps its place. raki maps a line of the joined text
back to the file it came from and to the line number in that file. A public
file that itself starts with `extends` is joined as it is.

### 2. `overlay-collision`

A `source`, `person` or `priority` id that the public file declares and the
overlay file declares again is

```text
overlay-collision: <kind> "<id>" (public line N, overlay line M)
```

`N` and `M` are line numbers in each file's own numbering. `raki check`
exits 1 with empty stdout. The line is printed on stderr under
`invalid ReqSpec: OVERLAY-FILE`, without a `line M:` prefix. In JSON the
status is `parse_error` and the same text is one string of `diagnostics`. No
state line is printed and the redeclared id is never bound: the first
declaration stays, as for a duplicate inside one file (issue #180). The
generic `duplicate ...` text is not printed for such a pair.

A collision is a parse failure and not a flag error. It does not depend on
`--public` or `--strict-sources`, because a spec with two meanings for one
id has no state worth reporting.

An id repeated inside one file keeps the diagnostic of issue #180,
`duplicate <kind> "<id>" (first at line N)`, with `N` in the numbering of
that file, also for the overlay file.

### 3. Claim names across the two files

A claim name that both files declare is the same error. The kind is the
keyword that stands before the name in the overlay header: `requirement`
(also for `api requirement`, `lineage requirement`, `code_contract
requirement` and `temporal requirement`), `policy` or `regulatory`:

```text
overlay-collision: requirement "one_cli_contract" (public line N, overlay line M)
```

`N` is the first header of that name in the public file. Inside one file a
repeated claim name stays legal (two owners of one claim, issue #180), in
the public file and in the overlay file alike. To add private intent to a
public claim, the overlay file uses the `intent` statement of section 6 and
does not restate the claim.

### 4. Where the overlay spec comes from

`--overlay-spec FILE`, else `$RAKI_OVERLAY_SPEC` when it is set and not
empty. The flag wins over the variable. An unset or empty variable changes
nothing. A run with only the variable prints the same stdout and stderr and
has the same exit code as the same run with the flag, in text and in JSON;
messages name the file as `--overlay-spec FILE` in both cases.

Only the spec form of `raki check`, `raki propose`, `raki intent pr-view`
and the solver commands `conflicts` and `resolve` (issue #216) read
it. `rank`, `lineage` and the other commands read one spec file, as before.
There is no discovery inside the tree, so a fork never picks up a stray file.

### 4a. Origin of an overlay source

A source that the overlay file declares has `"origin":"overlay"` in its JSON
item, in every run (ADR-0018). Under `--require-attested` it is blamed by
git run in the directory of the overlay file, and its state line carries
`origin=overlay` before `commit=`. It is not reported as `private-in-public`
under `--public`.

Without `--require-attested` the text state line of an overlay source stays
the line of ADR-0018, with no origin word. Issue #186 asks for the tag; the
tests of issue #184 pin the whole stdout of a two-file run, and the issue
asks to keep them unchanged, so the word is printed only where the line
already grew with ADR-0019.

### 5. The two header errors keep their wording

An overlay file that does not start with `extends` (a `module` line first
is one case) is

```text
--overlay-spec FILE must start with `extends "MODULE"`, the module of PUBLIC-FILE
```

and one that extends another module is

```text
--overlay-spec FILE extends "OTHER", but PUBLIC-FILE is module "MODULE"
```

Both are exit 1 with empty stdout, as ADR-0018 shipped them. Issue #186
quotes a shorter text of the prototype, `overlay spec must start with
extends "<module>"`. The shipped wording is kept because it names both files
and because the tests of issue #184 pin it.

### 6. The `intent` statement

```text
intent <claim-name> source <alias>
```

is a top-level statement of a spec that starts with `extends`. It adds the
source `<alias>` to the sources of the claim `<claim-name>` and restates
nothing of the claim. The claim and the source may be declared anywhere in
the parsed text, before or after the statement; when a name is declared more
than once in a file, each of those claims gets the source.

Each of these is a diagnostic on the line of the statement: a spec that does
not start with `extends`; a claim name that the parsed text does not
declare; an unknown source alias; missing or extra words; the same claim and
alias a second time; a source that the claim already cites. A spec with no
`intent` statement parses to the same document as before.

Checked alone, an overlay file whose `intent` line names a claim of the
public file reports the unknown claim: the statement needs the public file.
The public file is unaffected and passes `--public` alone. The display
`intent: public-only` for an annotated claim that is checked without its
overlay is not built: without the overlay file raki does not know that an
annotation exists.

### 7. `propose` routes a fragment

`raki propose` takes `--overlay-spec FILE` (else `$RAKI_OVERLAY_SPEC`) and
`--into public|overlay`. With an overlay spec the candidate is the public
text, the overlay text and the fragment, joined as in section 1 and parsed
once, with the collision rules of sections 2 and 3 between the two files.

A fragment is **private** when it declares a `url(...)` source with
`visibility private`, or when one of its claims or `intent` lines cites a
source that the fragment, the public file or the overlay file declares
private.

| Fragment | `--into` | Overlay spec | Result |
|---|---|---|---|
| private | `public` | any | exit 64 |
| private | none or `overlay` | none | exit 64, `private source needs --overlay-spec` |
| private | none or `overlay` | given | target `overlay` |
| not private | `overlay` | none | exit 64 |
| not private | `overlay` | given | target `overlay` |
| not private | none or `public` | any | target `public` |

A fragment with an `intent` statement goes to the overlay like a private
one, because the statement is legal only there: `--into public` for it is
exit 64. `--into` twice, without a value or with another value is exit 64.
In every exit 64 case stdout carries no report (in JSON, the `usage_error`
envelope), `--record` stores no proposal and no spec file changes.

A private fragment is **never written to the public spec**: there is no flag
that overrides this.

The report names the target when an overlay spec is configured or `--into`
is given: the text line `target: public|overlay` after the `fragment:` line,
and `"target"` in the JSON `summary`. Without both, the output is byte for
byte what it was.

A fragment for the public spec must also parse with the public file alone,
because the public file stands on its own. A fragment id that a file already
declares is a parse error of the fragment: `overlay-collision: <kind> "<id>"
(public line N, fragment line F)` for an id of the public file when an
overlay spec is configured, and `duplicate <kind> "<id>" (first at line M of
the overlay spec)` for an id of the overlay file.

### 8. `--record`, `approve` and `apply` for the overlay

A proposal routed to the overlay is recorded with four more lines at the end
of the proposal record:

```text
target: overlay
overlay-spec: ../private/overlay.reqspec
overlay-version: V
overlay-sha256: H
```

`spec` and `overlay-spec` are relative to the repository root of the store, never absolute (an overlay outside that root is recorded with `..` steps); `spec`, `spec-version` and `spec-sha256` are those of the public file, and
`candidate-sha256` is the digest of the overlay text followed by the
fragment: the text that `apply` writes. `approve` and `apply` require both
files to have the recorded versions and exit 76 with both files unchanged
when either changed. `apply` writes the overlay file only, with the same
replace-by-rename and symlink rule as for the public spec (ADR-0015 section
6), and leaves the public file byte-identical. The applied record and the
response of `apply` name the target and the old and new overlay versions.

A proposal for the public spec has the record text and the `apply`
behaviour it had, also when an overlay spec was configured at `propose`: the
overlay then took part in the check only and is not guarded.

### 9. What is not changed

- The MCP `propose` tool has no new argument. The child process inherits
  `$RAKI_OVERLAY_SPEC` from the server.
- `raki check` of one file with no overlay spec prints what it printed.
- ADR-0018 keeps its text; this ADR extends its section 6.

## Consequences

- The public spec passes `--public --strict-sources --require-attested` on
  its own, and with the overlay the private sources verify and are blamed in
  the repository of the overlay file.
- A redefinition across the two files is an error with both line numbers,
  never a silent choice.
- A private source cannot reach the public spec through `propose`.
- A fragment that goes to the overlay is guarded against a change of either
  file between `propose` and `apply`.

## Alternatives considered

- **Merge two parsed documents.** Rejected: two parses see different
  declarations, and a merge needs a precedence rule. One joined text has
  none.
- **Last declaration wins.** Rejected: it is the silent behaviour that issue
  #180 removed inside one file.
- **Report a collision as a flag error under `--public`.** Rejected: the
  collision is a property of the two texts, not of a flag.
- **Restate the public claim in the overlay to attach a private source.**
  Rejected: that is a second declaration of the claim. The `intent`
  statement adds the source and nothing else.
- **Discover the overlay spec in the tree.** Rejected: a fork would pick up
  a stray file. The path comes from the flag or the variable.
