# Architecture decision records

Each file `NNNN-title.md` in this directory records one decision. An ADR with
`status: accepted` is not edited in place; a later ADR amends or replaces it.

## Private names in the ADR history

Some ADRs name private maintainer tooling. ADR 0031 names the maintainers'
private automation, its repository and issues, and a private project as
callers of the contract. These are private to the maintainers. You do not need any of them to build or use
raki, and the links to them do not resolve outside the maintainers' machines.

ADRs 0002, 0003 and 0031 also cite a private maintainer `CLAUDE.md` file for
the architectural invariants. The same invariants are published in
`AGENTS.md`.
