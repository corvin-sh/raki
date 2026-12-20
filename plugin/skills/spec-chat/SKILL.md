---
name: spec-chat
description: "Answer plain-language questions about a ReqSpec (.reqspec) file: what is required for a topic, who owns a claim, which conflicts are open and how they resolve. Use when the user asks about the content of a spec and wants an answer, not an edit. Routes the ask to the read-only raki MCP tools and cites claim ids."
---

# spec-chat — answer questions about a ReqSpec

## Routing

Use the tools of the `raki` MCP server (`raki mcp`, registered by this
plugin). "What do we require for X?" → `check`, then `conflicts` (on the
command line `conflicts --explain` for the solver status and the unsat
core; the JSON has them in `summary`). "Which
conflicts are open, and who wins?" → `conflicts`. "Who owns this, what does
this person have to decide?" → `inbox`. "Where is this claim
implemented, what does it touch?" → `lineage`. "What comes first?" → `rank`.
Read each result's `status`, `summary`, `items` and `next`; a result marked
as a tool error is reported as a failure, never as an answer. When the MCP
server is not available, run the same command as `raki <command> ...
--format json`.

## Tone

Plain language, short. Cite the claim ids every statement rests on. Say "the
solver could not decide" when it reports `unknown`; never turn that into "no
conflicts". Show no ReqSpec text unless asked.
