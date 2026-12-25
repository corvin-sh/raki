# Architecture decision records

Each file `NNNN-title.md` in this directory records one decision. An ADR with
`status: accepted` is not edited in place; a later ADR amends or replaces it.

## Records that replace a sentence of an earlier one

- [ADR-0036](0036-term-extension-and-term-owner-approval.md), term
  extension and term-owner approval: a `term` line that a later text repeats
  with `attr` lines adds them to the term, where
  [ADR-0029](0029-term-and-enum-declarations-in-reqspec.md) section 3 and
  [ADR-0020](0020-overlay-spec-layering.md) sections 1 and 2 said collision;
  a proposal with a `term` line is approved by the owner of that term only,
  where [ADR-0022](0022-approval-alias-and-attested-line.md) section 3 gave a
  warning; `approve` gets two refusals more than
  [ADR-0015](0015-propose-approve-apply.md) section 5 lists, and the
  candidate text of its section 6 is defined for an extension.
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
