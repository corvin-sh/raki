---
id: solver
title: "Solver Contract"
status: stable
updated: 2026-12-26
tags: [concept, solver, constraints, finite-domain]
---

# Solver Contract

HueRaki separates one ReqSpec language from multiple solver/oracle backends.
The built-in backend is a deterministic finite-domain solver for constraints
that can be decided without an external SMT engine.

Conflicts (equality, inequality, and numeric-bound contradictions) come from
`FiniteDomainSolver::solve_claims`, which runs the conflict passes. The
`SolverBackend::solve` impl only decodes formulas and reports `Sat` when they
all decode; it does not run conflict passes and does not decide contradictions.

## Compilation

The assertions of the claims handed to the solver compile to
`LabeledConstraint` records:

```text
label = <claim_id>::<assertion_id>
source_claim = <claim_id>
source_assertion = <assertion_id>
formula = profile=<p>;subject=<s|*>;property=<p>;tail=<t>;operator=<op>;value=<v>;priority=<rank>;hard=<bool>;condition=<c|*>
```

The formula holds the operator as written and, for a non-`must` assertion,
the condition text `modality=<Name>`. The modality rules below change how two
atoms are compared, not the formula, the label or the conflict id.

A field ends at the next `;`. Inside the text of a field (profile, subject,
property, tail, value, condition) a `;` is written `\;` and a `\` is written
`\\`; any other text is written as it is, so a formula whose fields hold no
`;` and no `\` is not changed by this. A formula is read back to the same
field texts it was written from, whatever characters they hold: a condition
with the quoted guard value `"a;priority=x"` is written `"a\;priority=x"` and
read back as `"a;priority=x"`. A `\` before any other character is not a
formula the solver writes, and such a formula does not decode.

Every generated conflict carries the same labels as its unsat core, so the UI
can route a decision back to exact source-backed assertions.

## Which Claims Are Solved

The status of a claim decides whether it takes part in conflict search
(ADR-0005):

| Status | Solved |
|---|---|
| `proposed`, `accepted` | yes |
| `rejected`, `superseded`, `waived` | no |

The filter is applied by the CLI, in the one function through which
`conflicts`, `resolve`, `propose`, `owner-inbox` and `lineage` run the solver.
An inactive claim is left out whole: its assertions are not compiled and
cannot conflict. `hueraki_solver::solve_claims` itself solves whatever claims it is given.

The filter is not applied to `raki check` (every claim is validated and
counted), to the lineage graph (an inactive claim keeps its node), or to
`raki ingest --solve`.

With `--format json`, the `summary` of `conflicts`, `resolve`,
`propose`, `owner-inbox` and `lineage` has the key `inactive_claims` (array of
the ids left out, in document order) **only when at least one claim is
inactive**; the key is absent otherwise. In text mode the same ids are named in one stderr line.

To close a conflict the owners decided, retire the losing claim with
`raki propose --supersede` and `raki approve --retire`; `raki apply` sets
`status superseded` in its header
([Retiring a claim](reference/cli.md#retiring-a-claim-propose---supersede)).
To waive a claim, set `status waived` in its header by hand. The claim stays
in the spec and is no longer solved.

## Built-In Logic

The finite-domain backend currently decides:

- equality conflicts: `x == red` and `x == green`;
- equality/inequality conflicts: `x == red` and `x != red`;
- numeric bound conflicts: `timeout > 5000` and `timeout <= 5000`;
- membership conflicts: `must x.fields contains "amount"` and
  `must_not x.fields contains "amount"` (see [Membership](#membership));
- generic-vs-specific overlap: a policy over all buttons can conflict with a
  concrete checkout CTA requirement.

Unsupported operators (`derives_from`, `matches`, `always`) are not silently
accepted. If no contradiction is found but some assertions are unchecked, the
result is `Unknown`.

Two assertions are compared when they have the same profile, the same
attribute and overlapping subjects: see [Attribute identity](#attribute-identity).

For an attribute with declared values the backend also decides closed-domain
conflicts: rules that between them remove every declared value, such as
`must_not a.side == left` and `must_not a.side == right` with
`enum Hand = left, right` (see [Closed domains](#closed-domains)).

### Modality

The solver reads the modality of an assertion (ADR-0005; ADR-0028 for `may`):

| Modality | Rule |
|---|---|
| `must` | Compared with its operator. |
| `must_not` | Compared with the negated operator: `==` as `!=`, `!=` as `==`, `>` as `<=`, `>=` as `<`, `<` as `>=`, `<=` as `>`. |
| `may` | A permission. Compared with its operator, against `must` and `must_not` assertions only; never against a `may` or a `should`. A conflict with a `may` side has kind `hard_contradiction`. See [Permissions](#permissions-may). |
| `should` | Compared with its operator, against `must`, `must_not` and `should` assertions. A conflict with a `should` assertion on either side has kind `soft_policy_conflict`. |

Examples, two claims under the same subject:

| Assertions | Result |
|---|---|
| `must x.y == 30`, `must_not x.y == 30` | conflict, `hard_contradiction` |
| `must x.y == 30`, `must_not x.y == 7` | no conflict |
| `must x.y > 10`, `must_not x.y > 5` | conflict (`x > 10` against `x <= 5`) |
| `must x.y == 30`, `may x.y == 7` | conflict, `hard_contradiction` (more rows in [Permissions](#permissions-may)) |
| `must x.y == 30`, `should x.y == 7` | conflict, `soft_policy_conflict` |

`must_not` with an operator that has no negation here (`derives_from`) is
not negated and takes no part in conflict search. (A spec file cannot write
`must_not` with `matches` or `always`: the parser builds those operators only
from `pre` and `always` lines, which carry no modality.) The
backend does not decide those operators under any modality, so the assertion
appears as `unsupported operator …` in the solver diagnostics and the result
is `Unknown` when no conflict is found. `contains` has no negated operator
either, but it is decided: see [Membership](#membership).

### Membership

`contains` is set membership. The property is read as a set: `contains V`
says the value `V` is in it. The operator alone never makes the result
`Unknown`.

| Modality | Rule |
|---|---|
| `must`, `should` | `V` is in the set (positive membership). |
| `must_not` | `V` is not in the set (negative membership). |
| `may` | `V` is permitted in the set: a positive membership, compared against `must_not` only. See [Permissions](#permissions-may). |

Two `contains` assertions are compared under the same rule as all others
(same profile, same attribute, overlapping subjects, guards not disjoint).
They conflict only when one is positive and the other negative for the same
value. The conflict id starts with `conflict_membership_`. The kind is
`hard_contradiction`, or `soft_policy_conflict` when either side is a
`should`.

| Assertions | Result |
|---|---|
| `must x.y contains "a"` alone | Sat |
| `must_not x.y contains "a"` alone | Sat |
| `may x.y contains "a"`, alone or next to a `must`, `should` or `may` `contains` | Sat |
| `must x.y contains "a"`, `must x.y contains "b"` | Sat |
| `must x.y contains "a"`, `must_not x.y contains "b"` | Sat |
| `must_not x.y contains "a"`, `must_not x.y contains "b"` | Sat |
| `must x.y contains "a"`, `must_not x.y contains "a"` | conflict, `hard_contradiction` |
| `should x.y contains "a"`, `must_not x.y contains "a"` | conflict, `soft_policy_conflict` |

A `contains` assertion is never in an equality or numeric-bound conflict. Membership against a
scalar constraint is not decided: when a `contains` assertion that is not a `may` overlaps an
`==`, `!=` or bound assertion that is not a `may` on the same property, the solver adds the
diagnostic `undecided contains for <label>: overlaps <Op> assertion <label> on <tail>`,
and the result is `Unknown` when no conflict is found. So
`must x.y == "a"` with `must_not x.y contains "a"` is `Unknown`, not Sat and
not a conflict. `raki conflicts` names the two claims of each such pair; see
[an undecided `contains` pair](#an-undecided-contains-pair).

`requires` is a property name, not an operator (`x.requires == "…"`), so the
`==` rule applies: `must_not x.requires == "A"` conflicts with
`must x.requires == "A"` only, with kind `hard_contradiction`.
`divergent_requirement` stays the kind of two `requires` assertions that are
both compared as `==` and disagree.

The parser stores the modality at the start of the condition slot and appends
the `forall` / `where` text of the block after it
(`modality=MustNot && forall b : design_ui.Button`). A non-`must` assertion is
therefore in the same profile as its `must` twin under the same `forall`:
`must b.color == 1` with `must_not b.color == 1` is a conflict there too. Only
the names the parser writes (`MustNot`, `Should`, `May`) are read; any other
text after `modality=` means `must`.

### Guards

A `where` line under a `forall` is the guard of the block: its assertions
hold only for the entities the guard selects. Two assertions whose guards
cannot hold for the same entity do not overlap, so they are never compared
and never conflict.

A `where` line in a block without a `forall` line guards nothing. The parser
warns about it (see
[rule warnings](reqspec.md#rule-warnings-a-line-that-does-not-say-what-it-seems-to-say)).

The rule is narrow. Two guards are disjoint only when each guard has an `==`
test of the same attribute of the same `forall` variable against a different
value (`where c.mode == fast` and `where c.mode == safe`). In two blocks with
one `forall` line each, the variable is the same when both lines have the same
type, and the attribute is then the path after the variable, so
`b.role` and `btn.role` are the same attribute. A guard is the `and` of its
tests; one disjoint attribute is enough. A double-quoted guard value is the same
value as the bare one: `c.mode == "v1"` and `c.mode == v1` are equal.

Two bare numbers of equal numeric value are one guard value
([ADR-0041](adr/0041-a-value-is-read-one-way-in-guard-in-list-and-rule.md)):
`where c.k == 1` and `where c.k == 1.0` are not disjoint, and neither are
`0` and `-0.0` or `1` and `1e0`. A number is an integer literal or a float
literal, as a rule value is read; two integer literals inside the range of a
64-bit integer are compared exactly. This holds with and without an `attr`
line for the attribute. Every other pair of values is compared by its text
without the quotes: `"1"` and `"1.0"` are two values, and so are `"1.0"`
and the bare `1`.

A block can have several `forall` lines. A test is then a test of the variable
its path starts with, and two rules hold:

- identical guards are never disjoint: two blocks with the same `forall` lines
  and the same `==` tests are compared, whatever the tests say;
- tests of different `forall` variables never make two guards disjoint: under
  `forall p : Panel` and `forall b : Button`, `p.color == red` and
  `b.color == green` are tests of two things, and both can hold.

When one of the two blocks has several `forall` lines, two tests are of the
same variable only when their variables have the same `forall` type and either
the same name, or that type is bound by exactly one `forall` line in each
block. A test whose path starts with no `forall` variable of its block never
makes its guard disjoint, and neither does a test of a variable name that two
`forall` lines of the block bind.

Everything else overlaps, and a different asserted value is then a conflict
as before: equal guard values, guards that test different attributes only,
a block with no guard next to a guarded one, a guard with a test other than
`==` on the shared attribute, and a guard that contains `or`. Two blocks
whose `forall` types differ are never called disjoint by their guards; they
are not compared on `v.attr` for another reason, the attribute is not the
same (next section).

A double-quoted value is one value, the text between the quotes as written:
spaces are kept (`"a  b"` with two spaces is not `"a b"`), and `and`, `or`,
`&&` and `==` inside the quotes are plain text. It is compared by that text,
so a quoted value equals its bare spelling, `"a b"` and `"a c"` are disjoint,
and `where c.n == "p and c.k == q"` has no test of `c.k`. There are no escapes
(see [reqspec.md](reqspec.md#quoted-values-in-a-where-guard)).

Only the value of a test may be quoted. A `"` in the middle of a value word is
dropped like the quotes around it: the value is the word without its `"`
characters, so `v"1"` equals `v1` and `"a b"c` is `a bc`. A test with a `"`
anywhere in its path (`"c.mode" == a`, `c."mode" == a`, `"p c.mode" == a`) or
with a quoted `==` (`c.mode "==" a`, `c.mode ="=" a`) is no `==` test: it adds
no test to the guard and never makes it disjoint from another. The other tests
of the guard are read as before.

Parentheses around a test, a value or a group of tests do not change the
guard: `where (c.mode == a)`, `where c.mode == (a)` and
`where (c.mode == a) and (c.kind == x)` are the guards without them. A
parenthesis inside a double-quoted value is part of the value. A guard with a
parenthesis the reader cannot pair around a test, a value or a group of tests
(`where (c.mode == a`, `where c.mode == a(b`) is never disjoint from another.
The same holds for a parenthesis or the bare word `or` after a bare `&&` on
the `where` line (a quoted `or` there is a value) and for nesting deeper than 32.

A guard that joins tests with `or` or `||` is never disjoint from another.
The word `or` counts in any letter case (`or`, `OR`, `Or`), and `||` counts
wherever it stands outside double quotes, also inside a longer word
(`p||c.mode`). Both count in the `where` part and after a bare `&&` on the
`where` line: `where c.mode == a and c.n == p || c.mode == b` and
`where c.mode == a && c.n == p OR c.mode == b` are compared with
`where c.mode == b`. A quoted `"||"`, `"OR"`, `"a || b"` or `"p OR q"` is a
value, and a longer bare word that only holds the letters (`order`, `c.or`)
is no `or`.

A `forall` line after the `where` line is a binding of the block like the
ones before it, and it does not make the guard unreadable; only an `or`, a
`||` or a parenthesis outside quotes in it does, as anywhere after the
`where` line. The text of a `forall` line before the `where` line is not
scanned for `or`, `||` or parentheses: a variable named `or` or a type
written with a parenthesis there leaves the guard as it is.

A `&&` outside double quotes on the `where` line is the bare `&&` wherever
it stands, also with no space on one or both sides
([ADR-0041](adr/0041-a-value-is-read-one-way-in-guard-in-list-and-rule.md)):
`where c.mode == a&&c.n == p` is `where c.mode == a && c.n == p`, so it is
disjoint from `where c.mode == b&&c.n == p`. Inside double quotes a `&&` is
text: `where c.s == "a&&b"` has the one test with the value `a&&b`. A
`forall` line is not cut at a `&&` without spaces.

| Left guard | Right guard | Compared |
|---|---|---|
| `where c.mode == a` | `where c.mode == b` | no: disjoint |
| `forall p : Panel`, `forall b : Button`, `where p.color == a` | the same `forall` lines, `where b.color == b` | yes: two variables |
| `where c.mode == a` | `where c.mode == a` | yes |
| `where c.mode == a` | `where c.kind == b` | yes |
| `where c.mode == a` | none | yes |
| `where c.mode == a and c.kind == x` | `where c.mode == b and c.kind == x` | no: disjoint on `mode` |
| `where c.k == 1` | `where c.k == 1.0` | yes: one number |
| `where c.k == "1"` | `where c.k == "1.0"` | no: two texts |
| `where c.mode == a&&c.n == p` | `where c.mode == b&&c.n == p` | no: disjoint on `mode` |

### Attribute identity

Two assertions are compared only when they are about the same attribute
(ADR-0026). The attribute is the **full attribute id**, not the last segment
of the property path:

- under `forall v : T`, a property that starts with `v.` has the id `T.`
  plus the rest: `b.color` under `forall b : design_ui.Button` is
  `design_ui.Button.color`. The name of the variable is not part of it;
- under a bound subject, `subject <name> : T` (ADR-0037), every property
  has the id `T.` plus the property: `color` under
  `subject checkout.primary_cta : design_ui.Button` is
  `design_ui.Button.color`, the id of `b.color` under
  `forall b : design_ui.Button`. The name of the subject is not part of it;
- every other property is its own id, as written: `design_ui.color`,
  `border.color`.

An id that comes from a `forall` or from a bound subject is *typed*. Two ids
are the same attribute when they are equal, or when exactly one of them is
typed and that one, without the last segment of its type, equals the other:
`design_ui.Button.color` without `Button` is `design_ui.color`. An unbound
subject has no type, so an id written under it is read as the attribute of
some entity of that namespace. Two typed ids must be equal: two `forall`
blocks are compared on `v.attr` only when both variables have the same type,
and a bound subject meets a `forall` block only when both name the type the
same way (`Button` is not `shop.Button`).

The full overlap test is: same profile, same attribute, overlapping
subjects, guards not disjoint. It is the test of the equality,
numeric-bound and membership passes. Two subjects overlap when their names
are equal, when one side has none, or when both are bound subjects of the
same type as written. So two bound subjects of one type are compared
whatever their names: `accounts.reset_link` and `accounts.resetLink`, both
`: ResetLink`, are one thing. Two instances of one type that are meant to
differ are reported as a conflict; leave them unbound or give each a type.
The type of a bound subject is part of the formula: the condition text of
its assertions starts with `subject : T`.

| Left | Right | Compared |
|---|---|---|
| `subject s`, `retention.days == 30` | `subject s`, `retention.days == 7` | yes: conflict |
| `subject s`, `retention.days == 30` | no subject, `retention.days == 7` | yes: conflict |
| `subject s`, `retention.days == 30` | `subject s`, `erasure.days == 7` | no: `retention.days` is not `erasure.days` |
| `subject checkout.primary_cta`, `border.color == blue` | same subject, `text.color == white` | no |
| `forall a : x.A`, `a.state == on` | `forall b : x.A`, `b.state == off` | yes: both are `x.A.state` |
| `forall a : x.A`, `a.state == on` | `forall b : x.B`, `b.state == off` | no: `x.A.state` is not `x.B.state` |
| `forall b : design_ui.Button`, `b.color == green` | `subject checkout.primary_cta`, `design_ui.color == red` | yes: conflict (the demo of `docs/examples/checkout.reqspec`) |
| `forall b : design_ui.Button`, `b.color == green` | `subject checkout.primary_cta`, `design_ui.border.color == red` | no |
| `subject s`, `ac1.requires == "A"` | `subject s`, `ac2.requires == "B"` | yes: the `requires` exemption |
| `subject a.x : Button`, `color == red` | `subject a.y : Button`, `color == blue` | yes: one type, both are `Button.color` |
| `subject a.x : Button`, `color == red` | `forall b : Button`, `b.color == blue` | yes: both are `Button.color` |
| `subject a.x : Button`, `color == red` | `subject a.x`, `color == blue` | yes: one name, and `Button.color` without `Button` is `color` |
| `subject a.x : Button`, `color == red` | `subject a.y`, `color == blue` | no: two names, one side unbound |
| `subject a.x : Button`, `color == red` | `subject a.y : Link`, `color == blue` | no: `Button.color` is not `Link.color` |
| `subject a.x : Button`, `color == red` | `forall b : shop.Button`, `b.color == blue` | no: `Button.color` is not `shop.Button.color` |

The `requires` exemption: two assertions whose properties both end in
`requires` are compared by that last segment, whatever the rest of the path
and whatever their profiles. A disagreement has kind `divergent_requirement`.

The rule only narrows the earlier one (same last segment): no pair is
compared now that was not compared before, and the ids and kinds of the
conflicts that stay are the same. A spec with no bound subject is compared
as it was before bound subjects existed.

Limits left open:

- **No relation between different attributes (P-07).** "Keep receipts for
  seven years" against "erase personal data in 30 days" is two attributes
  (`retention.years`, `erasure.days`), so the solver reports no conflict.
  Saying that one attribute constrains another needs new grammar and its
  own ADR.
- **Subject matching is exact (F-24).** A claim under the subject
  `checkout.cta.label` is not reached by a claim under `checkout.cta`: no
  prefix and no hierarchy.
- **An unbound subject has no type.** A policy over
  `forall b : design_ui.Button` meets every unbound subject that writes
  `design_ui.color`, whether or not that subject is a button. A bound
  subject says what it is (`subject checkout.primary_cta : design_ui.Button`).
- **No registry of subject names.** Two bound subjects of one type are one
  thing for the comparison.

### Permissions (`may`)

`may x.y == V` says that a state in which `x.y` is `V` is allowed. An
obligation (`must`, `must_not`) on the same attribute that rules out every
such state contradicts it: the author of the `may` line believes something
is allowed that the other claim does not allow. Until issue #215 the solver
did not compare a `may` assertion at all, and "primary buttons may be blue"
passed next to "the colour of a primary button must be `brand_green_600`".

The rule (ADR-0028):

- A `may` assertion is compared with its written operator, against `must`
  and `must_not` assertions only. The `must_not` side is read with its
  negated operator, as everywhere.
- A `may` against a `may` or a `should` is not compared, in any pass and
  whatever the operators and values. Two permissions do not rule one
  another out, and a preference admits the other states.
- The overlap test is the one of [Attribute identity](#attribute-identity). A `may` under a `where` guard that is
  disjoint from the guard of the other side is not compared; neither is a
  `may` on another attribute or under another subject.

| Assertions | Result |
|---|---|
| `must x.y == 30`, `may x.y == 7` | conflict (permits 7, requires 30) |
| `must_not x.y == 30`, `may x.y == 30` | conflict (permits 30, forbids 30) |
| `must x.y == 30`, `may x.y < 7` | conflict (numeric bound) |
| `must x.y == 30`, `may x.y == 30` | no conflict |
| `must x.y == 30`, `may x.y != 7` | no conflict |
| `must x.y == 30`, `may x.y > 7` | no conflict |
| `must_not x.y == 30`, `may x.y == 7` | no conflict |
| `may x.y == 30`, `may x.y == 7` | no conflict: not compared |
| `should x.y == 30`, `may x.y == 7` | no conflict: not compared |
| `must_not x.y contains "a"`, `may x.y contains "a"` | conflict (`conflict_membership_`) |
| `must_not x.y contains "b"`, `may x.y contains "a"` | no conflict |
| `must x.y contains "a"`, `may x.y contains "a"` or `"b"` | no conflict |
| `must x.y == "a"`, `may x.y contains "a"` | Sat: not compared, no `undecided contains` diagnostic |
| `may x.y == "a"`, `must_not x.y contains "a"` | Sat: not compared, no `undecided contains` diagnostic |

#### A `may` conflict is hard

The decision: a conflict with a `may` side has kind `hard_contradiction`.
It is never `soft_policy_conflict` and never `divergent_requirement`. It
keeps the id prefix of its pass (`conflict_equality_`, `conflict_numeric_`,
`conflict_membership_`), and `raki propose` resolves it by
priority or escalate it to the owners, as they do for two `must`
assertions.

The reason: the obligation side is hard. If the permission were used, the
obligation would be broken, so the two texts cannot both stand. A soft kind
would say the pair can be left as it is, which is the silent pass the rule
removes. An author who means a weaker statement writes `should`.

The explanation of an equality or membership conflict says `permits` for
the `may` side:

```text
claim_a::assertion_a requires x.y Equals 30, while claim_b::assertion_b permits x.y Equals 7
```

There is no flag that turns the rule off. A spec without a `may` line gives
the same result and the same conflict ids as before. To find the claims of
a spec that the rule affects, list its `may` lines
(`grep -nE '^[[:space:]]*may[[:space:]]' <spec>`) and run `raki conflicts`.

### Closed domains

A declared attribute can have a **closed domain**
([ADR-0040](adr/0040-declared-values-are-enforced.md)): the values of the
`in` list of its `attr` line, else the values of its enum type. An attribute
with neither has none, and neither has an attribute that no `term` declares
or a property that is not typed by a `forall` line or a bound subject
([reqspec.md](reqspec.md#closed-domains)).

The passes above compare assertions two by two. Two rules that each forbid
one of the two values of an enum do not contradict each other as a pair,
and together they leave no value. The domain pass finds this:

| Assertion | Removes from the domain |
|---|---|
| `must x == V` | every value but `V` |
| `must x != V` | `V` |
| `must_not x == V` | `V` |
| `should`, `may`, `must_not x != V`, `contains`, a bound | nothing |

Assertions are taken together when they have the same full attribute id and
overlap two by two under the overlap test of the other passes: the same
`forall` type or overlapping subjects (two bound subjects of one type are
one), and guards that are not disjoint. A group is every largest such set.
A rule without a guard is in a group with each guarded rule, and two rules
with disjoint guards are never in one group.

A group is a conflict when the values its `must !=` and `must_not ==`
assertions remove are the whole domain. The conflict id starts with
`conflict_domain_`, the kind is `hard_contradiction`, and the assertions of
the conflict, which are its part of the unsat core, are every assertion of
the group that removes a value and no other. Its claims and owners are
those of these assertions.

| Rules on `side`, with `enum Hand = left, right` | Result |
|---|---|
| `must_not a.side == left`, `must_not a.side == right` | conflict (`conflict_domain_`) |
| `must a.side != left`, `must a.side != right` | conflict (`conflict_domain_`) |
| the same with `enum Hand = left, right, both` | no conflict |
| `where a.kind == x` + `must_not a.side == left`, `where a.kind == y` + `must_not a.side == right` | no conflict: disjoint guards |
| `must a.side == left`, `must a.side == right` | conflict (`conflict_equality_`), reported once |

A group that is left without a value through a `must ==` holds a pair the
equality pass reports: two `must ==` with different values, or a `must ==`
against an assertion that removes its value. It is not reported a second
time. A domain conflict whose assertions are those of a conflict that is
reported already is dropped as well.

The equality pass compares the text of two values, and on a declared `Float`
one value can have two texts: `0` and `-0.0`, or two integer literals that
round to one float. A `must ==` with one text against a `must !=` or a
`must_not ==` with the other is not seen by the equality pass, so the domain
pass reports it, once: a `conflict_domain_` conflict of kind
`hard_contradiction` with the two assertions of the pair. It is left out
when a domain conflict of a group holds both assertions already.

| Rules on `f`, with `attr f : Float in 0, 1` | Result |
|---|---|
| `must g.f == 0`, `must_not g.f == -0.0` | conflict (`conflict_domain_`), reported once |
| `must g.f == -0.0`, `must_not g.f == 0` | conflict (`conflict_domain_`), reported once |
| `must g.f == 0`, `must_not g.f == 0` | conflict (`conflict_equality_`), as before |
| `must g.f == 0`, `must g.f == -0.0` | conflict (`conflict_equality_`), as without declarations |

Groups that cannot remove every value are not searched. The search of one
attribute takes at most 10 000 steps. When a step it still had to take is
cut, the conflicts found until then are reported, the diagnostic
`undecided closed domain of <attribute>: ...` is added, and the result is
`Unknown` when no conflict is found, never Sat. A search that ends by
itself, also on its last allowed step, adds no diagnostic. A read-only
`raki propose` whose candidate has this diagnostic is never `ok`
(`docs/reference/cli.md`, "Undecided closed domain").

The value of a rule is matched to a declared value as the parser matches it
to the `in` list, so every rule that `raki check` accepts takes part. The
match is exact for a declared `Integer`, `String` or `Bool`
(`9007199254740992` and `9007199254740993` are two values) and numeric for
a declared `Float`: an integer literal is its float, also above 2^53, and
`-0.0` is `0`. An infinite `Float` (`inf`, `1e999`) is a number like any
other here: it equals itself and its sign matters, so `-inf` and `inf` are
two values, and `must_not g.f == 1` with `must_not g.f == 1e999` on
`Float in 1, 1e999` is a domain conflict. The numeric-bound pass does not
read an infinite value, as before.

A value that is not in the domain takes no part; the parser refuses it
where it is written ([reqspec.md](reqspec.md#the-value-checks)). A spec
without `term` and `enum` lines has no domain: its result and its conflict
ids are what they were.

### Profile

An assertion with an explicit profile keeps it. For the others the solver
looks for a profile prefix (`design_ui.`, `api.`, `lineage.`, `security.`,
`accessibility.`) in the **property and the condition only**. The value is
not read: `must retention.mode == api.Mode.keep` and
`must retention.mode == other.Mode.drop` are in the same profile and
conflict. Two assertions on a `requires` property are compared whatever their
profiles are. A property under a bound subject has the profile of its `forall` twin: the attribute `security` of a type names no profile. Of the condition of its block only the type is searched, not the `where` lines, which limit nothing there. When one side of a pair is a bound subject, the `where` lines of the other side and the name of its `forall` variable choose no profile for that pair either, and a profile prefix at the start of the alias of a typed attribute (`security.level`) counts before the kind of the claim, as it does for an unbound property.

In a pair without a bound subject the condition is searched as written, and double quotes mean nothing to the
search: a prefix inside a quoted guard value chooses the same profile as in
the bare value, wherever it stands. So `where x.n == "api.z"` and
`where x.n == api.z` are both in the `api.` profile, and neither is compared
with a block that names no prefix.

### One Contradiction, One Conflict

`x == 30` against `x == 7` is both an equality and a numeric contradiction of
the same two assertions. It is reported once: a `numeric` conflict whose
sorted assertion labels equal those of an equality conflict is dropped, and
the `conflict_equality_…` item stays.

## Defeasible Resolution

Detection produces a `Conflict`; it does not decide who wins. Adjudication is
a separate, post-detection step in `hueraki-core`: `resolve_conflict` (and
`resolve_conflict_weighted`, which `raki propose` calls for each conflict a
candidate introduces) decides one detected conflict defeasibly, turning a
symptom into an outcome. The solver crate only carries the result type,
`ConflictResolution { conflict_id, kind, resolution }`, one per conflict.

The adjudication is a strict, narrowing precedence — each tier prunes the
candidate set the next tier sees:

1. **Regulatory** — a lone regulatory claim defeats non-regulatory ones
   regardless of priority.
2. **HarderClaim** — among survivors, a unique `Hard` claim defeats `Soft`
   ones. A high-priority Soft claim can never defeat a Hard claim: it is
   eliminated before priority is consulted.
3. **HigherPriority** — among survivors, the unique numerically-lowest
   `PriorityRank` wins.
4. Otherwise **escalate**.

Auto-resolved conflicts (`Resolution::Resolved`) carry an automatic `Defeat`
and **no longer require human routing**. Genuine ties yield
`Resolution::Escalate(owners)`, and those owners are exactly the humans who
populate the conflict's `decision_required_from` routing.

`GreaterContribution` and `ExplicitOverride` are **deferred**:
`GreaterContribution` needs objective axis weights (increment 49) and
`ExplicitOverride` is human-set, so neither is derived automatically here.

Resolution is a pure computation over the conflict and the claim set — it
performs no I/O and mutates nothing. In particular it does **not** transition
the loser to `ClaimStatus::Superseded`; persisting that loser→`Superseded`
transition is store-crew work for a later increment.

## Exit Semantics

`raki conflicts <path>` uses these solver statuses (`--explain` prints the
status line, the unsat core and the diagnostics in text mode):

- `Sat`: exit 0;
- `Unsat`: exit 1 and print conflicts, owners, and unsat core;
- `Unknown`: exit 1 and print diagnostics.

Unknown is therefore not success.

A soft conflict counts like any other conflict; only its kind differs. For a
spec whose only conflict is a `soft_policy_conflict`:

| Command | Status | Exit code |
|---|---|---|
| `raki conflicts` | `conflicts` | 1 |
| `raki propose`, when the fragment introduces it | `conflicts` | 1 |

A caller that lets soft conflicts pass reads `items[].kind`. `conflicts` and
`propose` have no `--strict` flag. For `conflicts`, a solver status of
`unknown` without a conflict is `unknown` / exit 1, and `summary.solver_status`
says so. A read-only `propose` is never `ok` on a base (the spec without the
fragment) whose solver status is `unknown`: a fragment that shows no conflict
and no claim above the priority cap is `unknown` / exit 1, and the report
names the base status and the solver diagnostic (`base_status`,
`base_solver_diagnostics`; see `docs/reference/cli.md`).

### An undecided `contains` pair

For each `undecided contains` diagnostic the text output of `raki conflicts`
prints, after the line `solver could not decide: ...`, one line that names
the two claims and the attribute:

```
undecided: claim_job_tags (contains) and claim_doc_tags (==) both constrain tags
```

The two assertions can be in blocks whose `forall` types differ, with the
attribute written without the `forall` variable (`must tags == "public"`
under `forall d : Document` and `must tags contains "nightly"` under
`forall j : Job`). An attribute written that way is not typed by the block,
so the two are one attribute. A hint line then says how to keep them apart:

```
hint: the two blocks are about different types (Job and Document); write j.tags and d.tags to keep the attributes apart
```

Written `j.tags` and `d.tags` the two attributes have different full ids and
the spec is decided. The hint is not printed when a block has no `forall`
line, or when both blocks have the same type. It is printed only when the
two spellings it gives are kept apart: the solver builds the full id of each
spelling in its own block, and prints no hint when the conflict search takes
the two ids for one attribute. With `--explain` the
`diagnostic=` lines name the pair, and the hint is printed after the line
`solver could not decide: N unsupported rule(s)`. The JSON output and the
exit code do not change.

The claim ids, the attribute, the types and the properties of both lines come
from the spec. A control character in them (ESC, DEL) and a Unicode format
character (category Cf: the bidirectional controls U+202A to U+202E and
U+2066 to U+2069, the zero-width characters U+200B to U+200F, U+FEFF and the
rest of a fixed table) are printed escaped, as `\u{1b}` and `\u{202e}`, so
they cannot act on a terminal or reorder the line. Other text, accented and
Cyrillic letters included, is printed as written.

The hint writes the whole property: for `meta.tags` it says `j.meta.tags`
and `d.meta.tags`, and a side already written with its variable stays as
written. The variable stands in place of the type of its block, or of the
namespace of that type, when the property starts with one: for
`shop.Item.state` and for `shop.state` under `forall i : shop.Item` it says
`i.state`, which names the same attribute (`i.Item.state` and `i.shop.state`
would be other ones). It is
not printed for an attribute that ends in `requires`: two such attributes
are compared whatever their types are (ADR-0026 section 4), so the variable
does not keep them apart. It is not printed when one `forall` type is a
prefix of the other and both blocks write the full property
(`shop.Item.state` under `forall a : shop` and under `forall i : shop.Item`):
`a.Item.state` and `i.state` both have the full id `shop.Item.state`. It is
also not printed when a property is written
with the variable of a later `forall` line of its block: only the first
`forall` line types a property.

<!-- doc-verified: commit=598a6ef1 date=2026-06-22 anchors-checked=2 raki-ingest-exit=0 raki-backlog-findings=0 -->
