# Architecture decision records

Each file `NNNN-title.md` in this directory records one decision. An ADR with
`status: accepted` is not edited in place; a later ADR amends or replaces it.

## Records that replace a sentence of an earlier one

- [ADR-0036](0036-declared-terms-are-known-names.md), declared terms are known
  names: adds the terms of [ADR-0029](0029-term-and-enum-declarations.md) to
  the vocabulary of [ADR-0027](0027-fragment-name-check-and-vocabulary.md)
  section 1 and to the names list of
  [ADR-0033](0033-mcp-show-tool-and-strict-names.md) section 4.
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
