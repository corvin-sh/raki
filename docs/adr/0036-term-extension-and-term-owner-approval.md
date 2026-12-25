---
id: "0036"
title: "A later text adds `attr` lines to a term, and the term owner approves a proposal that declares or extends a term"
status: accepted
created: 2026-12-25
updated: 2026-12-25
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0036: a later text adds `attr` lines to a term, and the term owner approves

## Context

A term grows. A second rule about `ResetLink` needs an attribute that the
first rule did not need. [ADR-0029](0029-term-and-enum-declarations-in-reqspec.md)
lets a new term go through `propose`, `approve` and `apply` together with
its first claim, but a term that the spec declares already could not get one
more `attr` line that way: a fragment that repeats the `term` line was
refused as `duplicate term`, and no proposal was stored. The attribute was
added by an edit of the spec file, with no proposal, no approver and no
record.

ADR-0029 names an owner for every term. `approve` did not read it:
[ADR-0022](0022-approval-alias-and-attested-line.md) section 3 records any
`--by`, and a value that names nobody is a warning. So a person who does not
own a term could approve a change of its vocabulary.

This record changes these places of earlier records. None of those files is
edited, and the rest of each holds unchanged.

- ADR-0029 section 3, "a term or enum that two of the texts declare is an
  `overlay-collision`": sections 1 and 2 below say when a repeated `term`
  line is an extension and not a collision. Inside one file the sentence
  holds as it is.
- [ADR-0020](0020-overlay-spec-layering.md) section 1, "It never redefines
  one", and section 2: an extension redefines nothing, and section 8 below
  says what the overlay file may hold. Every other collision stays.
- ADR-0022 section 3, "An undeclared `--by` is a warning, not a refusal":
  this holds for a proposal whose fragment has no `term` line. Section 5
  below is the rule for one that has.
- [ADR-0015](0015-propose-approve-apply.md) section 5, when `approve` is
  refused: sections 5 and 6 below add two refusals. Section 6, "The file is,
  byte for byte, the candidate text the checker evaluated at `propose`":
  this still holds, and section 7 below says what the candidate text of an
  extension is.

## Decision

### 1. A later text may repeat the header of a term

A spec is read as one text or as several texts in a fixed order:

- one file: one text;
- `--overlay-spec`: the public file, then the overlay file;
- `raki propose`: these, then the fragment.

A `term` line in a later text that names a term of an earlier text is an
**extension** of that term when its name, its owner alias and its definition
text are the same as written in the first declaration, and one or more `attr`
lines follow it. The attributes are added to the term, after the ones it has,
in the order written. The term keeps its one name, owner and definition. An
`attr` line of an extension is checked as an `attr` line of a declaration is:
an unknown type and a wrong allowed value have the diagnostics of ADR-0029
section 5.

The definition is compared as text, byte for byte, between the quotes. The
owner is compared as the alias written.

Only attributes are added. A value of an `enum`, a changed or removed
attribute, a renamed term and a term moved to another owner are not part of
this record.

### 2. What is refused

Each of these is a parse error on the line named, as every other error of
ADR-0029:

| Message | When |
|---|---|
| `duplicate term "<Name>" (first at line N)` | a second `term` line of that name in the same text, also when the two lines are equal. This is the rule of ADR-0029 section 3, unchanged: a spec file never holds two blocks of one term, and neither does an overlay file or a fragment |
| `duplicate term "<Name>" (first at line N): the owner differs` | a `term` line in a later text with another owner alias |
| `duplicate term "<Name>" (first at line N): the definition differs` | a `term` line in a later text with another definition text |
| `duplicate term "<Name>" (first at line N): the owner and the definition differ` | both |
| ``duplicate term "<Name>" (first at line N): the header is repeated without an `attr` line`` | a `term` line in a later text that is equal to the declaration and has no `attr` line after it: it adds nothing |
| `duplicate attribute "<attr>" of term "<Name>" (first at line N)` | an `attr` line of an extension whose name the term has already: in its declaration, in an earlier extension, or earlier in the same extension |
| `` `attr` line outside a term `` | an `attr` line that is the first statement of a text. The `attr` lines of a term end where its text ends: a fragment that starts with `attr` is never read as part of the last `term` block of the spec or of the overlay file |

A term whose header is refused adds no attribute. Its `attr` lines are read
and give no further error, as in ADR-0029 section 5.

### 3. The lines of both declarations

The messages above are those of a text parsed alone. When the two lines are
in two texts, raki names both, each with the line number in its own text.

For `raki propose SPEC --claims CLAIMS` without an overlay spec, under the
heading `invalid ReqSpec claims file: CLAIMS`:

```text
line M: duplicate term "<Name>" (first at line N of SPEC, repeated at line M of CLAIMS): the owner differs
line M: duplicate attribute "<attr>" of term "<Name>" (first at line N of SPEC)
```

The part after the closing bracket is the one of section 2. An attribute
that the fragment itself has twice names the first line in the fragment:
`(first at line N)`.

With an overlay spec the forms of ADR-0020 section 2 are kept, and the same
part follows them:

```text
overlay-collision: term "<Name>" (public line N, overlay line M): the definition differs
overlay-collision: term "<Name>" (public line N, claims line M): the owner differs
duplicate term "<Name>" (first at line N of the overlay spec): the owner differs
duplicate attribute "<attr>" of term "<Name>" (first at line N of the public spec)
duplicate attribute "<attr>" of term "<Name>" (first at line N of the overlay spec)
```

`propose` exits 1 with the status `parse_error`, and no proposal is stored.

### 4. One proposal, one term owner

A fragment whose `term` lines, new terms and extensions together, name more
than one owner is refused by `propose` (exit 1, `parse_error`, nothing
stored), on the line of the first header with another owner:

```text
line M: the claims file declares or extends terms of more than one owner (term "<A>" of `<alias>`, term "<B>" of `<alias>`): a proposal has one approver, propose them apart
```

A proposal has one approval record with one `approved-by`. A proposal that
nobody could approve is not stored.

### 5. The term owner approves

A proposal whose fragment has a `term` line, for a new term or for an
extension, is approved by the owner of that term only: the `person` whose
alias the `term` line names. `approve --by WHO` succeeds when `WHO` is that
alias or the declared email of that person. Any other value is refused: the
alias or the email of another declared person, and a value that names nobody.

```text
raki approve: proposal prop-<id> declares or extends term "<Name>" of owner `<alias>`: only that person approves it, and --by `<WHO>` does not name that person; nothing was written
```

The status is `not_permitted`, the exit code is 2, no token is printed and no
file of the store is written or changed. `next` is `approve`.

The people are those of the candidate: the people of the spec the proposal
was checked against (ADR-0022 section 1), and the people that the fragment
itself declares. So a fragment that declares a `person` and a term of that
person can be approved by that person. The approval record holds the alias,
as in ADR-0022 section 2.

A proposal whose fragment has no `term` line is approved as before: ADR-0022
section 3 holds for it, and an undeclared `--by` is a warning with exit 0. A
source repair (ADR-0021) and a citation proposal (ADR-0023) hold edits and
no ReqSpec text, and are approved as before.

`--by` is not a proof of who calls (ADR-0022 section 4). This rule stops a
call that names another person. Whether the named person made the call is
what the attested line of ADR-0019 answers.

### 6. `approve` checks the stored fragment first

The owner is read from the fragment file of the proposal. `approve` compares
the bytes of that file with `fragment-sha256` of the proposal record before
it reads anything from it, for every proposal. A file that differs, or that
cannot be read, is refused:

```text
raki approve: <store>/proposals/prop-<id>.fragment does not have the digest the proposal recorded; nothing was written
```

The status is `malformed_input`, the exit code is 2, and nothing is written.
`apply` made this comparison already; without it at `approve`, a fragment
file swapped for the time of the call would hide its `term` line.

### 7. What `apply` writes

The candidate text of a proposal is the text `apply` writes, and
`candidate-sha256` is its digest (ADR-0015 section 6, ADR-0035 section 1).
For an extension it is built from the file the proposal writes and the
fragment:

- When that file holds a block of the term, its declaration or, in an overlay
  file, an earlier extension, the lines of the fragment that follow the
  repeated `term` line, up to its last `attr` line, are put after the last
  line of that block. Comment lines and blank lines between them move with
  them. The repeated `term` line is not written.
- The other lines of the fragment are appended to the end of the file, in
  their order, as before.

So after `apply` the file holds one block of the term, with the new `attr`
lines after the ones it had. A new term is written as before: its block is
appended with the rest of the fragment.

`propose` parses the text built this way and solves it; the conflicts it
reports have the ids they have in the written file. `apply` builds the text
again from the same bytes and refuses when the digest differs, as before.

### 8. The overlay spec

The rule of section 1 holds for the overlay file as a later text: the overlay
file may repeat the header of a term that the public file declares and add
`attr` lines. `raki check --overlay-spec` then lists the attributes under the
one term.

A fragment that `propose` routes to the overlay spec (`--into overlay`,
ADR-0020 section 7) and that extends a term of the public file is written to
the overlay file only: with no block of that term there, the fragment is
appended as it is, with its `term` line. The public file keeps its bytes.
Section 5 holds: the owner of the term approves.

Every other id that both files declare stays a collision (ADR-0020 sections 2
and 3), and so does a `term` line that differs in owner or definition
(section 3 above).

A fragment for the public spec cannot extend a term that only the overlay
file declares: the public file must parse alone (ADR-0020 section 7), and it
would then declare the term a second time. It is refused as before, with
`duplicate term "<Name>" (first at line N of the overlay spec)`.

### 9. What does not change

- A spec with no `term` line parses, checks and solves as before. No output
  of `check`, `solve`, `conflicts` or `propose` changes for it.
- A file parsed alone refuses a second `term` line of one name, as before.
- `propose` without `--record` reports an extension as `ok` and writes
  nothing.
- No status value, no key of a JSON response and no exit code is added. The
  refusals use `parse_error`, `not_permitted` and `malformed_input`.
- The proposal record and the approval record have the lines they had.
- The MCP tools `propose`, `approve` and `apply` take the same arguments;
  they run the same commands and report the same refusals.

## Alternatives considered

- **A new keyword, `extend term <Name>`.** Rejected: the header says which
  term, whose it is and what it means, so the reader of a fragment and the
  approver see what is extended without opening the spec. A fragment written
  against an older definition is refused, which a bare name would not do.
- **`attr <Term>.<name> : <type>` as a top-level line.** Rejected for the
  same reason, and because it does not carry the owner that section 5 needs.
- **Let a fragment that starts with `attr` extend the last term of the
  spec.** Rejected: it names no term and no owner, depends on what happens to
  stand last in the file, and would pass the owner rule.
- **Append the repeated block to the spec file.** Rejected for the file the
  proposal writes: one file would hold two blocks of one term, which a file
  parsed alone refuses. The overlay file is the exception of section 8,
  because it must not change the public file.
- **Refuse a fragment of two owners at `approve` only.** Rejected: the
  proposal would be stored with `next=approve` and could never be approved.
- **Ask every owner to approve.** Left open: it needs more than one approval
  record per proposal.
- **Warn instead of refuse when `--by` is not the owner.** Rejected: a
  warning is what ADR-0022 gives now, and the record would still name a
  person who does not own the term.

## Consequences

- An attribute is added to a term with a check, an approver and a record.
- `raki.reqspec` gains `claim_fragment_term_header_repeat_extends_term` and
  `claim_declaration_proposal_approved_by_term_owner_only`.
  `claim_spec_duplicate_declaration_id_refused` holds inside one text, and
  `claim_undeclared_by_is_a_warning_not_a_refusal` holds for a proposal
  without a `term` line.
- A pending proposal that was stored before this record and declares a term
  is approved by the owner of that term only.
- A stored approval is not judged again: records written before this record
  stay as they are.

### Limits left open

- **The owner of an `enum` is not written anywhere**, so a fragment that
  declares an enum is approved as before.
- **A claim is not tied to the term owner.** A fragment that only adds a
  claim about a term, with no `term` line, is approved as before.
- **A term of two owners in one change** needs two proposals.
- **The definition is compared as text.** A changed comma is a collision.

## Related

- ADR-0029: `term`, `attr` and `enum`. ADR-0020: the overlay spec and its
  collisions. ADR-0015 and ADR-0035: propose, approve, apply and the
  candidate text. ADR-0022: `--by` and the approval record. ADR-0019: the
  attested line.
