---
name: spec-plan
description: "Turn the claims of a ReqSpec (.reqspec) file into an ordered implementation plan: markdown, one task per claim, each with its claim id and an acceptance check. Use when the user wants a plan, a task list or (on explicit request) GitHub issues from a spec. Routes to the read-only raki MCP tools check, conflicts and rank."
---

# spec-plan — an implementation plan from a ReqSpec

## Routing

Use the tools of the `raki` MCP server (`raki mcp`, registered by this
plugin): `check` for the claims, `conflicts` for the claims that
stand against each other (its `summary` has the solver status and the unsat
core; on the command line `conflicts --explain` prints them), `rank` for the
order. The plan is the `rank` items
in `rank` order, one task per claim with its claim id and an acceptance
check; the claims named by `conflicts` are listed apart. `backlog` answers
"what is left over the repo?". Without the MCP server, run the same commands
with `--format json`. GitHub issues, one per task, are created only when the
person asks for them.

## Tone

A short markdown plan, one line of why per task, claim ids verbatim. No
estimates the JSON does not support.
