---
name: spec-author
description: "Turn a feature discussion into ReqSpec for a .reqspec file. Use when the user wants a requirement, policy or decision from the conversation added to a spec. Routes the change through the raki MCP tools propose, approve and apply; raki decides what is written."
---

# spec-author — add to a ReqSpec through raki

## Routing

Use the tools of the `raki` MCP server (`raki mcp`, registered by this
plugin). Draft the fragment from the conversation and pass it to `propose`
(it records a proposal and reports what the fragment would introduce). Put
what `propose` reports to the person in plain words; their decision goes to
`approve` (with `resolve` entries naming the claim they chose, and `by` their
address), and `apply` writes the spec. Follow the `next` array of each result
for what may come after it; raki refuses what is not allowed and says why.
When the person decides that an existing claim gives way, put its id in the
`supersede` argument of `propose`, with the fragment that holds the claims
that take its place (an empty fragment when none does). Before you call
`approve`, tell the person which claims the proposal retires and who owns
each one (`superseded_claims` in the `propose` result), and any
`changed_outcomes`. Pass in `retire` only the ids the person agreed to;
`approve` is refused while one is missing. When a retired claim is listed in
`priority_above_cap`, the `approve` tool cannot lift the cap: the person runs
`raki approve` with `--retire` and `--allow-priority` on the command line.
`supersede` sets the status
`superseded` and no other: when the person wants to waive a claim, say that
this is an edit of the spec that they make themselves. Use `check` and
`conflicts` to show the result.
Never edit a `.reqspec` file or `.hueraki/` directly: the plugin's hook
refuses it. Without the MCP server, run `raki propose --record`,
`raki approve` and `raki apply` with `--format json`.

Give each claim header exactly one `source` line. raki refuses the whole spec
or fragment when a header has a second one. When a claim rests on two sources,
name the one that is the authority for it; if the conversation does not settle
which, ask the person.

## Writing rules

Put the unit in the attribute name: `minimum_notice_minutes`, not
`minimum_notice`.

A fixed set of value words is an `enum`: declare it, and give the attribute
that enum as its type. raki checks the words only in a `forall` block or
under a subject bound to a term.

```reqspec
module booking

person dana {
  email = "dana@example.com"
}

priority P1 = 1

source policy = markdown("docs/booking.md") lines 1..3

enum CancellationPolicy = flexible, moderate, strict

term Booking owner dana "A reserved appointment slot."
  attr cancellation : CancellationPolicy
  attr minimum_notice_minutes : Integer

requirement booking_notice
  owner dana
  priority P1
  source policy
{
  forall b : booking.Booking
  must b.cancellation == flexible
  must b.minimum_notice_minutes >= 120
}
```

## Tone

Talk about the feature, not the syntax. Ask one plain question per thing
raki reports, name the claim ids and owners involved, and show no ReqSpec
unless asked.
