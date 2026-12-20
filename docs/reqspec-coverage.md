---
id: reqspec-coverage
title: "ReqSpec coverage of the ADRs"
status: stable
updated: 2026-12-18
tags: [reference, reqspec, adr, coverage]
---

# ReqSpec coverage of the ADRs

HueRaki keeps its claims about itself in [`raki.reqspec`](../raki.reqspec).
Each claim there has an invariant, a lineage span and a test, and the strict
coverage gate checks them:

```sh
raki check --coverage --strict --spec raki.reqspec --all-claims
```

`raki-proposals.reqspec` holds proposed claims that are not yet closed.

An earlier page mapped the ADRs `docs/adr/0001` to `0025` to a second file of
declared claims, `raki-declared.reqspec`. That file was deleted, and the page
named commands, flags and exit codes that were cut or renamed since, so it is
no longer published.

## Exit codes

Every `raki` command exits `0` (ok), `1` (findings) or `2` (raki error: a
usage error, or input that is malformed or cannot be read). `raki help
<command>` gives the meaning of each code for that command.
