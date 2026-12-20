---
name: spec-implement
description: "Implement one claim/task of a ReqSpec (.reqspec) file in code. Use when the user wants one claim, or one task of a spec-plan plan, built. Snapshots the spec, ties the code to the claim with raki lineage attach --claim, and lets raki check --coverage and raki drift --from <snapshot> --to <spec> decide whether it is done."
---

# spec-implement — build one claim

## Routing

Copy the spec to `.hueraki/snapshots/<task-id>.reqspec` first (the task id
is the claim id, or the id of the spec-plan task); write the code and its
tests; tie them to the claim with `raki lineage attach --invariant <id>
--file <path> --symbol <sym> --by <email> --claim <claim-id> --spec <spec>`.
Report what raki reports: the task is done only when `raki check --coverage
--strict --spec <spec> --claim <claim-id>` passes and `raki drift --from
<snapshot> --to <spec>` shows no drift; their findings are passed on as
unresolved. `lineage` (the `raki` MCP tool, or `raki lineage`) shows what the
claim already touches. Run the commands with `--format json`. The spec file
and `.hueraki/` are never edited directly.

## Tone

One claim per run. Say what was built, which claim id it implements and what
raki said about it, in a few lines.
