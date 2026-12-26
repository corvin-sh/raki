---
id: "0041"
title: "A value is read one way in a `where` guard, an `in` list and a rule"
status: accepted
created: 2026-12-26
updated: 2026-12-26
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0041: a value is read one way in a guard, an `in` list and a rule

## Context

[ADR-0040](0040-declared-values-are-enforced.md) has the constraint "One
reading of a value: what an `attr ... in` line accepts as a `Bool` or an
`Integer` is what a rule and a `where` test accept". Three cases do not keep
it:

- **A whole number outside the range of a 64-bit integer.** With
  `attr f : Integer`, the rule `must g.f == 18446744073709551615` is
  accepted as a whole number, by a special case of the rule check. The line
  `attr f : Integer in 18446744073709551615` is refused with `is not of type
  Integer`, because the `in` list does not go through that special case. A
  number that a rule may name cannot be declared as allowed.
- **Two spellings of one number in two guards.** `where g.k == 1` and
  `where g.k == 1.0` are compared as text, so the solver calls the two
  guards disjoint and a conflict between their blocks is hidden. On an
  `attr k : Float` the parser reads `1` and `1.0` as one value.
- **A `&&` without spaces.** `where g.k == 1&&g.j == 5` is one test with the
  value `1&&g.j` for the parser, which refuses it on a declared `Integer`,
  and an unread guard for the solver, while ` && ` with spaces joins two
  tests for the parser and ends the `where` part for the solver. A `||`
  without spaces is read already.

Constraints:

- `hueraki-solver` depends on `hueraki-core` only; a value of
  `hueraki-core` is an `Integer` of 64 bits or a `Float`, and this record
  does not change it.
- ADR-0040 is accepted and is not edited. This record replaces the
  sentences of it named in each section below; the rest of it holds.
- A guard that is read today is read as before, and no conflict id of a
  spec without the three cases changes.

## Decision

### 1. A whole number outside the 64-bit range is an `Integer`

An **integer literal** is an optional sign (`-` or `+`) and digits, written
bare. On an attribute of type `Integer` every integer literal is a value of
the type, whatever its size. One function reads it so, and the `in` list of
an `attr` line, a rule and a `where` test all call it:

```text
term G owner a "g"
  attr f : Integer in 18446744073709551615

  must g.f == 18446744073709551615     # accepted
  where g.f == 18446744073709551615    # accepted
  must g.f == 9223372036854775808      # refused: not an allowed value
```

The rule check has no case of its own for such a number.

- A literal inside the 64-bit range is held as an `Integer` value and is
  matched exactly, as ADR-0040 section 3 says.
- A literal outside the range is held as its `Float`, the value an assertion
  has for it already, and is matched by its number. Two such literals that
  are one float (`18446744073709551615` and `18446744073709551616`) are one
  value: the second one in an `in` list is a `duplicate allowed value`.
- `1.5`, `1e30`, `inf` and a quoted `"3"` are no integer literals and are
  refused on an `Integer` attribute as before.

A message shows such an allowed value as the `attr` line wrote it:

```text
value "9223372036854775808" of attribute "G.f" is not an allowed value (allowed: 18446744073709551615)
```

The solver matches a rule value to a declared value by the same equality
(ADR-0040 section 3), so `must g.f != 18446744073709551615` on the
attribute above removes the one value and is a `conflict_domain_` conflict.

This replaces, in the table "The reading of a value" of ADR-0040 section 5,
the row `Integer`: "a bare integer literal (`3`, `-1`)" is an integer
literal of any size.

### 2. Two bare numbers of equal numeric value are one guard value

The values of two `==` tests of `where` guards are compared so:

- when both are written bare and both are numbers, by their number: `1`,
  `1.0`, `+1` and `1e0` are one value, and so are `0` and `-0.0`. Two
  integer literals inside the 64-bit range are compared exactly;
- in every other case by their text without the double quotes, as before:
  `red` and `"red"` are one value, `"1"` and `"1.0"` are two, and `"1.0"`
  and the bare `1` are two.

A number is what a rule value is read as a number from: an integer literal
or a float literal (`2.5`, `1e3`, `inf`). The rule does not read the
declarations: it holds with `attr k : Float`, with another type and with no
`term` line.

Two guards are disjoint only through two values that differ under this
comparison. So two blocks with `where g.k == 1` and `where g.k == 1.0` are
compared, and `must g.c == red` against `must g.c == blue` in them is a
`conflict_equality_` conflict. `where g.k == 1` and `where g.k == 2` stay
disjoint.

This adds to the guard rule of
[ADR-0026](0026-conflict-identity-by-full-attribute-id.md) section 3 and to
"Which assertions are intersected" of ADR-0040 section 3, which use it.

### 3. A `&&` outside double quotes joins two tests, with or without spaces

On a `where` line a `&&` outside double quotes is the word `&&` wherever it
stands, also with no space on one or both sides. The parser and the solver
read it so:

- **The parser** cuts the words of a `where` line at whitespace and at every
  `&&` and `||` outside double quotes. `where g.k == 1&&g.j == 5` has the
  tests `g.k == 1` and `g.j == 5`, and each is checked by ADR-0040 section
  5: with `attr k : Integer in 1, 2`, `where g.k == 3&&g.j == 5` is refused
  with `value "3" of attribute "G.k" is not an allowed value`.
- **The solver** ends the `where` part of a guard at every `&&` outside
  double quotes on the `where` line, as it does at ` && ` with spaces. So
  `where g.k == 1&&g.j == 5` and `where g.k == 2&&g.j == 5` are disjoint on
  `k`, as the same lines with ` && ` are. What the solver reads after the
  `&&` does not change: it adds no test, and a bare `or`, a `||` or a
  parenthesis outside quotes in it makes the guard never disjoint.
- **Inside double quotes** a `&&` is text: `where g.s == "a&&b"` has one
  test with the value `a&&b`.

Only the `where` line is read this way. The text of a `forall` line is not
cut at a `&&` without spaces.

This replaces, in ADR-0040 section 4, "Words are cut at whitespace outside
double quotes". A test whose operator has no spaces (`b.color==redd`) is
still no test.

### 4. Backward compatibility

- A `where` line without a `&&` that has no space beside it, and without
  two spellings of one number, is read as before, with the same conflict
  ids.
- Two guards that were called disjoint only because one number was written
  in two ways are now compared: a spec with `no conflicts` can report a
  conflict.
- A `where` line with a `&&` without spaces that was refused, or that was
  never disjoint, can now pass `raki check` and be disjoint from another.
- An `attr ... : Integer in` line with a whole number outside the 64-bit
  range that was refused is now accepted.

## Alternatives considered

- **Refuse a whole number outside the 64-bit range everywhere.** Rejected:
  a rule with such a number is accepted today, and a spec that passes would
  be refused.
- **Hold such a number exactly.** Rejected for now: it needs a new kind of
  value in the core crate, which every crate reads. Left open below.
- **Compare guard values by number only on a declared `Float` attribute.**
  Rejected: the solver does not read the declarations, and without a
  `term` line `1` and `1.0` name the same number all the same. Calling two
  guards disjoint hides a conflict; comparing them hides none.
- **Have the parser write the guard with spaces around a `&&`.** Rejected:
  the text of a condition is part of what the conflict ids and the stored
  claims are made from.

## Consequences

- `raki.reqspec` gains
  `claim_value_is_read_one_way_in_guard_in_list_and_rule`.
- docs/reqspec.md and docs/solver.md state the three rules.

### Limits left open

- **Whole numbers outside the 64-bit range are matched as floats.** Two of
  them that are one float are one value, in an `in` list and in the domain
  pass. The equality pass reads them as one float too:
  `must f == 18446744073709551615` against `must f == 18446744073709551616`
  is no conflict, and against `must f != 18446744073709551616` it is one.
  To hold such a number exactly needs a new kind of value in the core
  crate.
- **The solver shows such a number as its float.** The explanation of a
  conflict prints `18446744073709552000` for `18446744073709551615`; only
  the messages of `raki check` show it as written.
- **A quoted number is a text in a guard.** `"1"` and `"1.0"` are two guard
  values.

## Related

- ADR-0040: the value checks, the tests of a `where` line and the closed
  domain. ADR-0026: the overlap test and the guards.
  [ADR-0029](0029-term-and-enum-declarations-in-reqspec.md): `term`, `attr`
  and `enum`.
