---
id: "0037"
title: "A `subject` line can name its term: `subject <name> : <Term>`"
status: accepted
created: 2026-12-25
updated: 2026-12-25
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0037: a `subject` line can name its term

## Context

A declaration of a `term` and an `enum`
([ADR-0029](0029-term-and-enum-declarations-in-reqspec.md)) is read for a
claim block with `forall v : T` only. The term is found by the last segment
of `T`, and a `subject` line has no type. So under a `subject`:

- a value outside an enum is accepted: `must ui.color == redd` parses, and
  the solver then reports `redd` against `red` as a conflict between two
  owners, when it is a typo of one of them;
- an attribute the term does not have is not reported;
- every property is its own attribute id, as written
  ([ADR-0026](0026-conflict-identity-by-full-attribute-id.md) section 1), so a
  claim under a subject and a claim under `forall` about the same term meet
  only through the alias rule, and two subjects that are spelled differently
  (`accounts.reset_link`, `accounts.resetLink`) are two things.

ADR-0029 rejected binding a term to a subject "for this slice", for one
reason: which term a subject is an instance of is not written anywhere, and
a guess by a segment of its name would check assertions against the wrong
term. ADR-0026 lists "a subject has no type" as a limit left open.

This record changes these places of the two records. Neither file is
edited, and the rest of each holds unchanged.

- ADR-0026 section 1, "In every other case the id is the property as
  written, and it is not `forall`-typed": section 3 below adds one case, the
  block of a bound subject.
- ADR-0026 section 3, "overlapping subjects: equal, or one side has none":
  section 4 below adds one case, two bound subjects of one type.
- ADR-0029 section 4, "A term is bound to a `forall` type, and to nothing
  else", and its list entry "an assertion of a block with a `subject` and no
  `forall`": section 5 below checks the block of a bound subject. A block
  with a `subject` line that names no term stays unchecked.

Constraints:

- A spec with no typed `subject` line parses, checks and solves as before,
  byte for byte, with one addition in the JSON of `raki check` (section 7).
- A subject is bound by what its `subject` line says, never by its name.
- No registry of subject names, no hierarchy of subjects, no change to the
  `where` guard.

## Decision

### 1. Grammar

A `subject` line of a claim block may name a type after a colon:

```text
subject <name> : <Type>
```

- The line is *typed* when a `:` stands on it as a word of its own: with
  whitespace before it and after it, or at the start or the end of what
  follows the keyword `subject`. `subject ui.banner : Button` is typed.
  `subject urn:x` is not: the colon is inside a word, and the line is a
  `subject` line without a type, with the name `urn:x`, as before.
- `<name>` is what stands before that colon: one word, with no whitespace
  and no double quote. It is the name of the subject, as on a line without a
  type.
- `<Type>` is what stands after the colon: one or more words of ASCII
  letters, digits and `_`, each starting with a letter or `_`, joined by
  `.`. `Button` and `design_ui.Button` are types. It is written as the type
  of a `forall` line is written.
- A subject whose line is typed is a *bound subject*. A subject whose line
  has no type is an *unbound subject*.

A typed line with an empty name, an empty type, a name that is not one word
or a type that is not of that form is the error

```text
line N: expected `subject <name> : <Term>`
```

on the line of the `subject`. A block with a typed `subject` line and a
`forall` line is the error

```text
line N: a block with `subject <name> : <Term>` takes no `forall` line
```

on the `forall` line: the block of a bound subject has no variable. Both
errors are fatal, as every parse error is. When a block has more than one
`subject` line, the last one counts, as before, with its type or without.

### 2. Which term the type names

The term is found from the type as it is found from a `forall` type
(ADR-0029 section 4): `<Type>` names the term `<Name>` when it is `<Name>`
or ends with `.<Name>`. `subject ui.banner : Button` and
`subject ui.banner : design_ui.Button` both name the term `Button`.

A type that names no declared term is accepted, as a `forall` type that
names no term is. The block then gets the attribute id of section 3 and the
comparison of section 4, and no check of section 5.

The name of the subject is never read to find a term. `subject shop.Button`
in a spec that declares the term `Button` is an unbound subject.

### 3. Properties and their attribute id

Under a bound subject a property is an attribute of the type, written
without a prefix:

```text
subject ui.banner : Button
must color == red
must border.width <= 2
```

Every property of the block is read that way: there is no variable, and no
property of the block is "written as is". A `pre` and an `always` line has no
property, so it is no attribute of the type, as under `forall`.

The full attribute id of such a property is `<Type>.<property>`, with
`<Type>` as written on the `subject` line. It is a typed id in the sense of
ADR-0026 section 1, and its alias is the id without the last segment of the
type:

| Block | Property | Full attribute id | Alias |
|---|---|---|---|
| `subject ui.banner : Button` | `color` | `Button.color` | `color` |
| `subject checkout.primary_cta : design_ui.Button` | `color` | `design_ui.Button.color` | `design_ui.color` |
| `forall b : design_ui.Button` | `b.color` | `design_ui.Button.color` | `design_ui.color` |
| `subject ui.banner` | `ui.color` | `ui.color` | none |

So the id and the alias of `<property>` under `subject <name> : <Type>` are
those of `v.<property>` under `forall v : <Type>`. One function of the
solver builds both (`AttributeId`), and section 2 of ADR-0026 compares them:
two typed ids are the same attribute only when they are equal, and a typed
id meets an id that is not typed through its alias.

The claim keeps its text: the `property` of the assertion is what is
written (`color`), and the name of the subject is the name before the
colon. The type is kept in two places:

- with the claim: the subject of the parsed claim has the selector `term`
  with the type as written;
- with each assertion of the block: its condition text has the part
  `subject : <Type>`, where the part `forall v : T` stands for a block with
  `forall`. It is the first part of the block's text; the `where` lines of
  the block follow it, joined with ` && `. An assertion with a modality
  other than `must` has `modality=<Name> && subject : <Type>`.

The solver reads the type from the condition text, as it reads a `forall`
line, so the formula of a constraint carries it in `condition=` and nothing
else of the formula changes. The profile of a property under
`subject <name> : <Type>` is that of `v.<property>` under `forall v : <Type>`:
a property that is one bare word is an attribute of the type and names no
profile, so the attribute `security` does not move the assertion to the
security profile. An unbound `security` does, and is not compared with it, as
it is not compared with the `forall` twin. A property whose alias starts with
the prefix of a profile (`security.level`, `security(x)`) has that profile, as
section 4 says. A `where` line of the block names no
profile either: `where x.k == api.z` there does not move the assertion. The
name of the subject is not part of the condition text.

### 4. When two blocks are compared

The overlap test of ADR-0026 section 3 keeps its four parts. The part
"overlapping subjects" becomes: the subjects of two assertions overlap when

1. their names are equal, or
2. one side has no subject, or
3. both are bound subjects and their types, as written, are equal.

Rule 3 is new. What follows from the three rules and the attribute rule:

| Left | Right | Compared |
|---|---|---|
| `subject a.x : Button`, `color` | `subject a.y : Button`, `color` | yes: one type (rule 3), one id |
| `subject a.x : Button`, `color` | `forall b : Button`, `b.color` | yes: a `forall` block has no subject (rule 2), one id |
| `subject a.x : Button`, `color` | `subject a.x`, `color` | yes: one name (rule 1), the alias `color` |
| `subject a.x : Button`, `color` | no subject, no `forall`, `color` | yes: rule 2, the alias |
| `subject a.x : Button`, `color` | `subject a.y`, `color` | no: two names, one side unbound |
| `subject a.x : Button`, `color` | `subject a.y : Link`, `color` | no: two types, two ids |
| `subject a.x : Button`, `color` | `subject a.x : Link`, `color` | no: two typed ids that differ |
| `subject a.x : Button`, `color` | `forall b : shop.Button`, `b.color` | no: `Button.color` is not `shop.Button.color` |

The last row is the rule ADR-0026 has for two `forall` blocks: the type is
compared as written, and `Button` and `shop.Button` are two types, though
both name the term `Button` for the checks of section 5. A spec writes one
type the same way on every line that means it.

Two bound subjects of one type are compared whatever their names. That is
what makes `accounts.reset_link` and `accounts.resetLink` one thing when
both lines say `: ResetLink`. The cost: two real instances of one type that
are meant to differ (a red banner and a blue banner, both `: Button`) are
reported as a conflict on the attribute. A spec that has two such instances
leaves them unbound, or gives each its own type, until subject names can be
declared.

The profiles of a pair with a bound subject are read from the attributes and
the kinds of the two claims only, not from the `where` lines of either side
and not from the name of a `forall` variable: `forall api : Button` is compared
as `forall b : Button` is. A typed attribute whose alias starts with a profile
prefix (`security.level`, or `color` of `design_ui.Button`) has that profile in
a claim of every kind, as the unbound property has. So `subject a.x : Button` with `where x.k == api.z` meets
the `forall b : Button` block and the unbound `subject a.x` block both with
the guard `where b.k == api.z` or `where x.k == api.z` and without it. In a pair
with no bound subject both choose the profile as before.

The `requires` exemption (ADR-0026 section 4) and the guard rule stay. A
`where` line in the block of a bound subject is what it is in the block of
any subject: it has no `forall`, it does not limit the rule, and it gives
the rule warning `where_without_forall`. The text ` && forall v : T` inside it
binds nothing.

### 5. The checks a bound subject turns on

**The enum value check** (ADR-0029 section 4) reads the block of a bound
subject whose type names a declared term. An assertion of the block with
`==` or `!=` whose property is an attribute of the term with an enum type
must name a value of that enum. The error, its line and its hint are those
of ADR-0029:

```text
line 21: value "redd" of attribute "Button.color" is not in enum "Color"; did you mean "red"?
line 21: value "#FF0000" of attribute "Button.color" is not in enum "Color" (allowed: red, green, blue)
```

As there, the declarations are read after the whole text is parsed, so the
term and the enum may stand after the claim, and under `--overlay-spec` and
for a `propose` fragment they may stand in the other text.

**The name check of `raki propose`**
([ADR-0027](0027-fragment-name-check-and-vocabulary.md) section 2) reads
the block of a bound subject as it reads a block with `forall`:

- an attribute that the declared term of the type does not declare, and
  that reaches no claim of the spec, gives `unknown_attribute` with the text
  `attribute "<attr>" is not declared on term "<Term>"; declared: <list>`
  and the JSON keys `term` and `declared_attributes`; with `--strict-names`
  the status is `name_warnings`;
- a declared attribute is a known name;
- the type is checked as a `forall` type is: a type that names no declared
  term or enum and is the type of no claim of the spec gives
  `unknown_entity` with the text
  ``type `<Type>` of subject `<name>` is the type of no claim of the spec``;
- the name of a bound subject is not checked: it gives no `unknown_entity`,
  since the block is compared through its type;
- `not_under_subject` uses the overlap of section 4, and is not given for a
  declared attribute;
- a `pre` or `always` line has no property and gets no `unknown_attribute`,
  `not_under_subject` or `no_subject` warning, as in every other block
  (ADR-0027 section 2).

`raki show --names` lists the type of a bound subject with the `forall`
types and its attributes by their full id. A `pre` or `always` line of the
block adds no attribute to the list.

An unbound subject gets none of this, as before.

### 6. Unbound subjects stay as they are

A `subject` line without a type gives the same claim, the same attribute
ids, the same formula and the same solver result as before this record. The
five claims of `raki.reqspec` that use `subject` are not changed.

### 7. `raki check` counts the unbound subjects

`raki check --format json` reports the number of claims whose block has a
`subject` line without a type as the number `summary.subjects_unbound`,
after `claims` (and after `terms` and `enums` when the spec has a
declaration). The key is absent when the number is 0. Claims of every
status are counted. The text output of `raki check` does not change, and
the schema id of the report does not change: the key is an addition.

### 8. Backward compatibility

- A `subject` line with no colon that stands as a word of its own is read
  as before. Every output of `check` in text mode, `conflicts`, `solve`,
  `rank`, `show` and `propose` for a spec with no typed line is what it
  was.
- The JSON of `raki check` for a spec with an unbound subject gains
  `summary.subjects_unbound`.
- Until this record `subject a : b` was a subject with the name `a : b`,
  spaces included. It is now the subject `a` bound to the type `b`. No spec
  of this repository has such a line.
- The parsed claim gains no field: the type is a selector of its subject
  and a part of the condition text of its assertions.

## Alternatives considered

- **Bind by a segment of the subject name.** Rejected, for the reason of
  ADR-0029: `shop.Button` may be the name of a page, and the assertions
  would be checked against the wrong term.
- **Keep the namespaced property (`must ui.color == red`) under a bound
  subject and take its last segment as the attribute.** Rejected: that is
  the last-segment rule ADR-0026 removed, and `border.color` could not be
  told from `color`.
- **Compare two bound subjects only when their names are equal.** Rejected:
  it leaves the two spellings of one subject as two things, which is the
  case this record is for. The cost is in section 4.
- **Compare a type by the term it names, so `Button` meets `shop.Button`.**
  Rejected here: two `forall` blocks are compared by the type as written,
  and a subject that followed another rule would meet a `forall` block that
  its own `forall` twin does not meet.
- **A new field for the type on the claim and on the assertion.** Rejected:
  the solver reads a constraint back from its formula, which holds the
  condition text; the `forall` type is there for that reason.
- **Count unbound subjects in the text of `raki check`.** Rejected: the
  `ok:` line of a spec without a typed line must not change.

## Consequences

- `raki.reqspec` gains
  `claim_bound_subject_is_checked_and_compared_as_its_term`.
- A typo of an enum value under a bound subject is a parse error, and no
  longer a conflict between two owners.
- A claim under a bound subject and a claim under `forall` of the same type
  are compared on the same attribute id.
- The ReqSpec language has one more form of the `subject` line.

### Limits left open

- **No registry of subject names.** Two bound subjects of one type are one
  thing for the comparison (section 4).
- **No hierarchy of subjects.** `checkout.cta.label` is not reached by a
  claim under `checkout.cta`.
- **The type is compared as written.** `Button` and `shop.Button` name one
  term for the checks and are two types for the comparison.
- **No `where` guard under a subject.**
- **Allowed values and value kinds are not checked**, as under `forall`.

## Related

- ADR-0026: the full attribute id and the overlap test. ADR-0027: the name
  check. ADR-0029: `term`, `attr` and `enum`. ADR-0020: `--overlay-spec`.
