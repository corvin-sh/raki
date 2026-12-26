# Architecture decision records

Each file `NNNN-title.md` in this directory records one decision. An ADR with
`status: accepted` is not edited in place; a later ADR amends or replaces it.

## Records that replace a sentence of an earlier one

- [ADR-0041](0041-a-value-is-read-one-way-in-guard-in-list-and-rule.md), a
  value is read one way: replaces, in
  [ADR-0040](0040-declared-values-are-enforced.md), the row `Integer` of
  the table "The reading of a value" of its section 5 (an integer literal
  of any size is a value of an `Integer` attribute, in an `in` list as in a
  rule) and "Words are cut at whitespace outside double quotes" of its
  section 4 (a `&&` outside quotes is a word wherever it stands), and adds
  to the guard rule of
  [ADR-0026](0026-conflict-identity-by-full-attribute-id.md) section 3 that
  two bare numbers of equal numeric value are one guard value.
- [ADR-0040](0040-declared-values-are-enforced.md), declared values are
  enforced: replaces the "Stored only" rule of
  [ADR-0029](0029-term-and-enum-declarations-in-reqspec.md) (in the list
  "Nothing else is checked" of its section 4, the entries on the `where`
  guard and on the value kinds and the allowed values, which "are parsed,
  validated as a declaration and stored") and the limit "Allowed values and
  value kinds are not checked" of
  [ADR-0037](0037-subject-bound-to-a-term.md). A closed
  domain that is left without a value is a `conflict_domain_` conflict, and
  a `where` word outside its enum, a value of the wrong kind and a value
  outside the `in` list are parse errors.
- [ADR-0038](0038-a-proposal-with-a-term-line-is-approved-like-any-other.md),
  approval of a proposal with a `term` line: replaces sections 4 and 5 of
  [ADR-0036](0036-term-extension-and-term-owner-approval.md) and the sentence
  "Section 5 holds: the owner of the term approves" of its section 8. Such a
  proposal is approved like any other, as
  [ADR-0022](0022-approval-alias-and-attested-line.md) section 3 says, and a
  claims file may name terms of more than one owner. The rest of ADR-0036
  holds.
- [ADR-0037](0037-subject-bound-to-a-term.md), `subject <name> : <Term>`:
  adds the block of a bound subject to the typed ids of
  [ADR-0026](0026-conflict-identity-by-full-attribute-id.md) section 1 and to
  the overlapping subjects of its section 3, and to the blocks that the enum
  value check of [ADR-0029](0029-term-and-enum-declarations-in-reqspec.md)
  section 4 and the name check of
  [ADR-0027](0027-fragment-name-check-and-vocabulary.md) section 2 read.
- [ADR-0036](0036-term-extension-and-term-owner-approval.md), term
  extension: a `term` line that a later text repeats with `attr` lines adds
  them to the term, where
  [ADR-0029](0029-term-and-enum-declarations-in-reqspec.md) section 3 and
  [ADR-0020](0020-overlay-spec-layering.md) sections 1 and 2 said collision;
  `approve` refuses a stored claims file that does not have its recorded
  digest, one refusal more than
  [ADR-0015](0015-propose-approve-apply.md) section 5 lists, and the
  candidate text of its section 6 is defined for an extension. Its sections
  4 and 5, on approval by the owner of the term, are replaced by ADR-0038.
- [ADR-0035](0035-propose-supersede.md), `propose --supersede`: replaces what
  `apply` writes in [ADR-0015](0015-propose-approve-apply.md) section 6 for a
  proposal that retires claims, adds lines to the proposal record of ADR-0015
  section 3 and to the priority cap of its section 9, makes `approve` (its
  section 5) ask for `--retire` for each of these claims, and adds an argument
  to the `propose` and `approve` tools of [ADR-0016](0016-raki-mcp-stdio-server.md) section 4.
- [ADR-0034](0034-mcp-link-tools-and-coverage.md), MCP tools `invariant_add`
  and `lineage_attach` and coverage through `check`: replaces the tool count
  and list of [ADR-0033](0033-mcp-show-tool-and-strict-names.md) section 1,
  adds two commands to the keyed commands of
  [ADR-0016](0016-raki-mcp-stdio-server.md) section 7, adds to
  `isError` of ADR-0016 section 5, and gives `invariant add` the JSON output
  that [ADR-0012](0012-store-write-lock-and-expect-version.md) section 4
  said it does not have.

## Private names in the ADR history

Some ADRs name private maintainer tooling. ADR 0031 names the maintainers'
private automation, its repository and issues, and a private project as
callers of the contract. These are private to the maintainers. You do not need any of them to build or use
raki, and the links to them do not resolve outside the maintainers' machines.

ADRs 0002, 0003 and 0031 also cite a private maintainer `CLAUDE.md` file for
the architectural invariants. The same invariants are published in
`AGENTS.md`.
