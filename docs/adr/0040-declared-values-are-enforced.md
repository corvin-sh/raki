---
id: "0040"
title: "Declared values are enforced: closed domains, `where` words, value kinds"
status: accepted
created: 2026-12-25
updated: 2026-12-26
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0040: declared values are enforced

## Context

A spec can declare an `enum`, an `attr` with a type and an `attr` with
allowed values ([ADR-0029](0029-term-and-enum-declarations-in-reqspec.md)).
Three things about these declarations are not checked:

- **The closed domain.** With `enum Hand = left, right`, a claim that
  forbids `left` and a claim that forbids `right` leave no value. The
  solver compares assertions two by two and never reads the declared
  values, so it reports `no conflicts`.
- **The `where` guard.** A word outside an enum is refused in a rule
  (`must b.color == redd`) and accepted in a guard (`where b.color == redd`).
  The guard is then disjoint from the guard with the right word, and a
  conflict is hidden.
- **The value kind.** `"yes"` or `1` on a `Bool` attribute, `"1 hour"` or
  `1.5` on an `Integer` attribute and `300` on an attribute declared
  `in 0, 255` all pass `raki check`.

ADR-0029 left this open on purpose. Its section 4 lists "the `where` guard
of a block, which is text to the parser" and "the value of an attribute of a
value-kind type, and the allowed values of an attribute: they are parsed,
validated as a declaration and stored" under "Nothing else is checked". Its
alternatives leave "Enforce the allowed values and the value kinds in
assertions now" open, because "the smallest slice stores them". The code
said of the allowed values "Stored only: no assertion is checked against
them". [ADR-0037](0037-subject-bound-to-a-term.md) lists "Allowed values and
value kinds are not checked" as a limit left open.

This record replaces that **Stored only** rule of ADR-0029: the two entries
of its section 4 quoted above, and the alternative it left open. Neither
file is edited, and the rest of each holds unchanged.

Constraints:

- A spec without a `term` and without an `enum` parses, checks and solves as
  before, byte for byte, with the same conflict ids.
- `hueraki-solver` depends on `hueraki-core` only: it cannot read a parsed
  spec.
- One reading of a value: what an `attr ... in` line accepts as a `Bool` or
  an `Integer` is what a rule and a `where` test accept.

## Decision

### 1. Summary of the three rules

1. **Closed domain.** An attribute whose `attr` line has an `in` list, or
   whose type is an `enum`, has a closed domain. When the `must !=` and
   `must_not ==` assertions that can hold together remove every value of it,
   that is one conflict with the id prefix `conflict_domain_` and the kind
   `hard_contradiction`.
2. **Words in a `where` guard.** A `==` or `!=` test of a `where` line is
   checked against the declarations as a rule is: an enum word outside the
   enum is a parse error on the `where` line, with the same did-you-mean.
3. **Value kind and allowed values.** A value that is not a `Bool` on a
   declared `Bool` attribute, or not an `Integer` on a declared `Integer`
   attribute, is a parse error on its line, in a rule and in a `where` test.
   So is a value outside the `in` list of its attribute. A double-quoted
   value is a `String`: `"true"` is no `Bool` and `"3"` is no `Integer`.

A spec with declarations that passes `raki check` today can now be refused,
and a spec with declarations that has `no conflicts` today can now report a
`conflict_domain_` conflict.

### 2. Which assertion is an assertion on a declared attribute

As in ADR-0029 section 4 and ADR-0037 section 5: the block has
`forall v : T` and the property is `v.<attr-name>`, or the block has
`subject <name> : T` and the property is `<attr-name>`; `T` names the term
`<Name>` when it is `<Name>` or ends with `.<Name>`; and `<attr-name>` is an
attribute of that term. Every other assertion is not checked and has no
domain.

### 3. The closed domain

The **domain** of a declared attribute is

- the values of its `in` list, when its `attr` line has one;
- else the values of its enum, when its type is an enum;
- else nothing: the attribute has no closed domain. A `Bool` without an `in`
  list has none.

Which assertions remove values, and which values:

| Assertion | Removes |
|---|---|
| `must <attr> == V` | every value but `V` |
| `must <attr> != V` | `V` |
| `must_not <attr> == V` | `V` |
| every other assertion (`should`, `may`, `must_not !=`, `contains`, a bound, `requires`) | nothing |

An assertion whose value is not in the domain takes no part: section 5
refuses it when the spec is parsed.

**How a rule value is matched to a declared value.** With the equality
section 5 uses for the `in` list, so every assertion that `raki check`
accepts takes part. The match is exact when the declared value is an
`Integer`, a `String` or a `Bool`: `9007199254740992` and `9007199254740993`
are two values. It is numeric when the declared value is a `Float`: an
integer literal is its float and `-0.0` is `0`, so on `attr f : Float in 0,
1` the rule `must_not f == -0.0` removes `0`. No value is left out because
its text differs from the text of the declared value. An infinite `Float`
(`inf`, `1e999`) is accepted as before and is matched as a number like any
other: an infinity equals itself, and its sign matters, so `-inf` and `inf`
are two values. On `attr f : Float in 1, 1e999` the rules
`must_not f == 1` and `must_not f == 1e999` remove both values.

**Which assertions are intersected.** Assertions with the same full
attribute id ([ADR-0026](0026-conflict-identity-by-full-attribute-id.md)
section 1) that overlap two by two under the overlap test of ADR-0026
section 3 and ADR-0037 section 4: the same `forall` type or overlapping
subjects (two bound subjects of one type are one), and `where` guards that
are not disjoint. Two assertions with disjoint guards are never in one
group, so `where a.kind == x` with `must_not a.side == left` and
`where a.kind == y` with `must_not a.side == right` are no conflict. An
assertion without a guard is in a group with each of them.

**When a group is a conflict.** When the values its `must !=` and
`must_not ==` assertions remove are the whole domain. The other way a group
can be left without a value is a pair: two `must ==` with different values,
or a `must ==` against an assertion that removes its value. That pair is the
equality conflict the solver reports already, and it is not reported a
second time as a domain conflict.

**A pair the equality pass cannot see.** The equality pass compares the
text of two values. On a `Float` attribute one declared value can be written
with two texts: `0` and `-0.0`, or two integer literals that round to one
float (`9007199254740992` and `9007199254740993`). A `must ==` with one text
against a `must !=` or a `must_not ==` with the other leaves no value, and
the equality pass does not report it. The domain pass reports this pair
itself, exactly once: one conflict with the id prefix `conflict_domain_` and
the kind `hard_contradiction`, whose assertions are the two of the pair. It
is not reported when a domain conflict of a group holds both assertions
already. The same pair written with one text stays the `conflict_equality_`
conflict it was, with its id. Two `must ==` of one number written with two
texts (`must f == 0`, `must f == -0.0`) stay the `conflict_equality_`
conflict the equality pass gives with and without declarations.

**The conflict.** One conflict for the group:

- id `conflict_domain_<16 hex digits>`, the digits computed from the sorted
  assertion labels as for every other conflict id;
- kind `hard_contradiction`;
- assertion labels, and so the unsat core: every assertion of the group that
  removes a value (the first three rows of the table), and no other;
- claims and owners: those of these assertions;
- the explanation names the attribute, its declared values and what each
  assertion removes.

A domain conflict whose labels are those of a conflict that is reported
already is dropped. No id of another conflict changes.

**The step limit of the search.** The groups of one attribute are searched
for at most 10 000 steps. A search that stops there is never silent: the
solver adds the diagnostic `undecided closed domain of <attribute>: ...`
and reports the conflicts found until then. The result is then Unsat when a
conflict was found and Unknown when none was, never Sat, and
`raki conflicts` exits 1 without `no conflicts`. A search that ends by
itself adds no diagnostic, also when it ends on its last allowed step.

The read-only `raki propose` is never `ok` when the solve of the candidate
has this diagnostic, whatever the solver status of the base: with no other
finding its status is `unknown` and its exit code 1, and the report shows
the diagnostic (a `candidate: diagnostic=...` line, and
`candidate_solver_diagnostics` in the JSON summary).

**How the solver gets the domains.** The solver has a type
`DeclaredDomains`: for a term name and an attribute name, the values of the
domain. `solve_claims_with_domains(claims, domains, run_id)` solves with
them; `solve_claims(claims, run_id)` is that call with no domain and gives
what it gave. The CLI fills the type from the terms and enums of the parsed
spec, joined with the overlay spec and the candidate where there is one, so
`conflicts`, `propose`, `inbox` and `lineage` solve with the same
declarations.

### 4. Words in a `where` guard

A **test** of a `where` line is three words: a path, `==` or `!=`, and a
value. Words are cut at whitespace outside double quotes. Parentheses
outside quotes around a test, a value or a group of tests are not part of a
word, and the words `and`, `or` and `&&` join tests. So all of these have
the test `b.color == redd`:

```text
where b.color == redd
where b.color == "redd"
where (b.color == redd)
where b.color == redd and b.size == 1
where b.color == red or b.color == redd
```

and `where b.color != redd` has the test `b.color != redd`.

- Under `forall` lines, a test is on a declared attribute when its path is
  `v.<attr-name>` and exactly one `forall` line of the block binds `v`; the
  type of that line names the term. This is how the solver finds the
  variable of a test.
- Under `subject <name> : T` the whole path is the attribute name, as the
  property of a rule is.

Such a test is checked by section 5, as a rule with `==` or `!=` is. The
error is on the line of the `where`. A test whose value still has a
parenthesis outside quotes (`rgb(1)`) is not read, as the solver does not
read it. A test written without spaces (`b.color==redd`) is not a test for
the solver and is not checked. A bare value that is a path of a `forall`
variable of the block (`where b.size == b.ttl`) names another attribute, not
a value, and is not checked either.

### 5. The value checks

A rule with `==` or `!=`, and a test of section 4, on a declared attribute
is checked in this order. The first check that fails gives the error.

1. **Enum.** The type is an enum: the value must be a value of the enum,
   bare or quoted. The message is the one of ADR-0029 section 4.
2. **Kind.** The type is `Bool`: the value must be `true` or `false`,
   written bare. The type is `Integer`: the value must be an integer
   literal, written bare.
3. **Allowed values.** The `attr` line has an `in` list: the value must be
   one of its values.

A rule with a bound (`<`, `<=`, `>`, `>=`) on a declared `Bool` or `Integer`
attribute gets check 2 only.

**The reading of a value.** One function reads a value as a value of a
type, for the `in` list of an `attr` line, for a rule and for a `where`
test:

| Type | Accepted |
|---|---|
| `Bool` | bare `true`, `false` |
| `Integer` | a bare integer literal (`3`, `-1`) |
| `Float` | a bare number; an integer literal is the same value as its float (`1` is `1.0`); an infinite one (`inf`, `1e999`) is accepted |
| `String` | a quoted text, or a bare word that is not a number, `true` or `false` |
| an enum | a value of the enum, bare or quoted |

A double-quoted value is a `String` whatever it holds. `"true"` is not a
`Bool`, `"3"` is not an `Integer`, and both are refused on such an
attribute, as `attr on : Bool in "true"` is refused today.

The kind check is made for `Bool` and `Integer` only. A value on a `Float`,
`String`, `List` or `Map` attribute without an `in` list is not checked.

Messages, each as `line N: <message>` on the line of the rule or of the
`where`:

```text
value "yes" of attribute "Button.on" is not of type Bool (expected true or false)
value "1 hour" of attribute "Button.ttl" is not of type Integer (expected a whole number)
value "3" of attribute "Button.size" is not of type Integer (a quoted value is a String; write 3)
value "300" of attribute "Button.r" is not an allowed value (allowed: 0, 255)
```

The third form is given when the text between the quotes would be a value
of the type. A number is shown as it is written: `007` and `3.50`, not `7`
and `3.5`. Every one of these errors is fatal, as every parse error is:
`raki check` exits 1, and `conflicts` and `propose` report the
parse error and no solver result. They hold for every modality of the line
and every status of the claim, as the enum value check does.

### 6. Backward compatibility

- A spec without a `term` and without an `enum` is not read by any of the
  three rules. Its `check` and `conflicts` output and its conflict ids are
  unchanged.
- A spec with declarations that passes today can now be refused (sections 4
  and 5) or report a new conflict (section 3). There is no flag that turns
  a rule off: a declaration that is not meant is removed, and a value that
  is meant is added to the `enum` or to the `in` list.
- The messages of ADR-0029 do not change.

## Alternatives considered

- **Report an empty domain from every set of assertions, also when a pair
  explains it.** Rejected: `must == left` against `must == right` would be
  an equality conflict and a domain conflict, two reports of one
  contradiction.
- **Give `Bool` a domain of `true` and `false` without an `in` list.**
  Rejected here: the request is for declared lists. It can be added without
  a change to this record's rules.
- **Read a quoted `"true"` as the `Bool`.** Rejected: an `attr ... in` line
  refuses it today, and the same text would be two kinds of value on two
  lines.
- **Check the kind of `Float` and `String` too.** Rejected for now: a bare
  word on a `String` attribute and an integer on a `Float` attribute are
  common and right, and the wrong cases the request names are on `Bool` and
  `Integer`.
- **Let the solver read the declarations of the spec.** Rejected: the
  solver crate depends on the core crate only.
- **Move the guard reader of the solver to the core crate and call it from
  the parser.** Rejected: the solver reader answers "are two guards
  disjoint" and gives up on a guard with `or`; the check has to read every
  test, with `or` too.

## Consequences

- `raki.reqspec` gains `claim_closed_domain_without_a_value_is_a_conflict`,
  `claim_guard_enum_word_outside_enum_refused` and
  `claim_value_of_wrong_kind_or_outside_allowed_refused`.
- A typo in a guard is a parse error, and no longer a guard that hides a
  conflict.
- Two values that mean the same in different words (`true` and `"yes"`)
  cannot both be written on a declared `Bool` attribute: the second is
  refused, and is not a candidate for a synonym rule.
- Claims that exclude every value of an enum between them are a conflict
  for their owners.

### Limits left open

- **Derived attributes.** `side == left` against `is_right == true` is not
  compared: nothing declares how one attribute follows from another.
- **`contains` against a scalar** stays undecided, and removes no value.
- **Bounds remove no value.** `must r > 255` with `in 0, 255` is no domain
  conflict.
- **`Bool` without an `in` list has no domain.**
- **The type is compared as written** (ADR-0037): `Button.color` and
  `shop.Button.color` are two attribute ids and are not intersected.

## Related

- ADR-0029: `term`, `attr` and `enum`, and the **Stored only** rule this
  record replaces. ADR-0037: the bound subject. ADR-0026: the full
  attribute id, the overlap test and the guards.
  [ADR-0028](0028-may-is-compared-against-must-and-must-not.md): `may`,
  which removes no value.
