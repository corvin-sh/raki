---
id: "0029"
title: "Term and enum declarations in ReqSpec: `term`, `attr` and `enum`"
status: proposed
created: 2026-12-13
updated: 2026-12-25
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0029: term and enum declarations in ReqSpec

## Context

The words of a spec are attribute names and `forall` types, and nothing
else is written down about them: not what a word means, not who owns it,
not its type, not its allowed values. `raki show --names` (ADR-0033) lists
the names a spec uses, and the name check of `propose` warns on a name the
spec does not use. Neither can see a wrong value: `must o.state == shiped` is
accepted, and the solver then compares `shiped` with `shipped` as two
different values of one attribute, or with nothing at all.

Issue #217, item G1 of the shared-glossary design, asks for the smallest
place to write the vocabulary down: a term with a definition, an owner and
typed attributes, and an enum that an attribute can have as its type.
Issues #150 (unknown names), #78 (conflict identity) and #151 (a shared
vocabulary for the self-specs) build on it.

Constraints:

- A spec with no `term` and no `enum` parses, checks and solves as before,
  byte for byte.
- A declaration changes no claim: the assertions, their ids and the solver
  formulas of a spec are the same with and without declarations.
- No state machine, transition, guard, journey, alias, unit, context,
  `uses ... pin` or code binding. Those are slice 2.

## Decision

### 1. Grammar

Two top-level statements, `term` and `enum`, and one line that belongs to a
term, `attr`:

```text
term <Name> owner <person-alias> "<definition>"
  attr <attr-name> : <type>
  attr <attr-name> : <type> in <value>[, <value>...]

enum <Name> = <value>[, <value>...]
```

- `<Name>` is a word of ASCII letters, digits and `_` that starts with a
  letter. It has no dot.
- `<person-alias>` is the alias of a `person` of the spec, as in the
  `owner` line of a claim.
- `"<definition>"` is one sentence in double quotes on the `term` line. It
  is not empty, and nothing follows the closing quote.
- The `attr` lines of a term are the `attr` lines that follow its `term`
  line, up to the first line that is not an `attr` line. A term has zero or
  more of them. There is no brace: blank lines and `#` comment lines are
  dropped before parsing, as everywhere in ReqSpec, and indentation has no
  meaning.
- `<attr-name>` is one or more words (letters, digits, `_`, starting with a
  letter or `_`) joined by `.`: `state`, `shipping.country`.
- `<type>` is the name of a value kind or the name of an `enum` of the
  spec. The value kinds are those of an assertion value
  (`hueraki_core::Value`), spelled `Bool`, `Integer`, `Float`, `String`,
  `List` and `Map`. `Null` is not a type.
- `in <value>, ...` is the optional list of allowed values of the
  attribute, at least one, each written once. A value is written as in an
  assertion: a number, `true` or `false`, a quoted string or a bare word. A
  comma inside a quoted string does not split. Each value has the type of
  the attribute (an integer is accepted for `Float`); for an enum type each
  is a value of that enum. `List` and `Map` take no allowed values.
- A value of an `enum` is a bare word of letters, digits, `_`, `-` and `.`
  that starts with a letter or `_` and that an assertion reads as a string:
  not a number, not `true` or `false`. An enum has at least one value, and
  no value twice. The order written is kept.

Example:

```text
enum OrderState = placed, paid, shipped, delivered, cancelled

term Order owner omar "A customer's request to buy the items of one cart."
  attr state : OrderState
  attr total_cents : Integer
  attr currency : String in "EUR", "USD"
```

The parser gains exactly the top-level keywords `term` and `enum` and the
`attr` line.

### 2. Order

`term` and `enum` stand anywhere at top level: before or after the people,
the sources and the claims. Every reference is resolved after the whole
text is read, so each of these may be declared after its use:

- the `person` a term names as owner;
- the `enum` an `attr` names as type;
- the `term` and the `enum` an assertion is checked against (section 4).

An `attr` line anywhere else than after a `term` line or another `attr`
line is an error.

### 3. Names are unique per kind

A term name and an enum name may each be declared once. The rule and the
diagnostic are those of `source`, `person` and `priority`
(`claim_spec_duplicate_declaration_id_refused`): the second declaration is
the error `duplicate term "<Name>" (first at line N)` or
`duplicate enum "<Name>" (first at line N)` on its own line, and the first
declaration is kept. The rule is per kind: a term and an enum may have the
same name, since a `forall` type is looked up among the terms only and an
attribute type among the enums only. An enum may not have the name of a
value kind.

Under `--overlay-spec` and for a `propose` fragment the cross-file form of
that diagnostic applies unchanged (ADR-0020): a term or enum that two of
the texts declare is an `overlay-collision`.

### 4. The enum value check

A term is bound to a `forall` type, and to nothing else:

- The block of a claim has `forall v : T`. `T` names the term `<Name>` when
  `T` is `<Name>` or ends with `.<Name>`: the last segment of the type is
  the term name. `forall o : shop.Order` and `forall o : Order` both name
  the term `Order`.
- An assertion of that block whose property is `v.<attr-name>`, with
  `<attr-name>` an attribute of the term, is an assertion on that
  attribute. This is the `forall`-typed full attribute id of ADR-0026
  section 1.

An assertion with the operator `==` or `!=` on an attribute whose type is
an enum must name a value of that enum. The value is compared as text, bare
or quoted. Any other value, also a number or a boolean, is a parse error on
the line of the assertion, whatever the modality of the line (`must`,
`should`, `may`, `must_not`) and whatever the status of the claim. A spec
with such a line does not parse: `raki check` exits 1 with the status
`parse_error`, and `conflicts`, `rank` and `propose` report the same parse
error and no solver result.

The diagnostic carries a hint. When an enum value is close to the written
value, it is suggested; otherwise the enum values are listed:

```text
line 14: value "shiped" of attribute "Order.state" is not in enum "OrderState"; did you mean "shipped"?
line 15: value "refunded" of attribute "Order.state" is not in enum "OrderState" (allowed: placed, paid, shipped, delivered, cancelled)
```

Close means: the edit distance (insert, delete or replace one character,
compared without case) is at most a third of the length of the longer of
the two words, where 1 is always allowed, and smaller than the length of
the shorter word. The nearest value is suggested, the first written one on
a tie.

Nothing else is checked, and nothing else gives a diagnostic or a warning:

- an assertion on an attribute no term declares, also under a `forall` type
  that names a term;
- an assertion under a `forall` type that names no term, and every
  assertion of a spec with no term;
- an assertion of a block with a `subject` and no `forall`. A `subject`
  names one thing, not a type, and no term is bound to it (the limit of
  ADR-0026 section 1: such an id is not `forall`-typed);
- the operators other than `==` and `!=` (`contains`, the bounds,
  `derives_from`), and `pre`, `post` conditions and `always` lines that are
  not such a comparison;
- the `where` guard of a block, which is text to the parser;
- the value of an attribute of a value-kind type, and the allowed values of
  an attribute: they are parsed, validated as a declaration and stored.

Unknown-name warnings stay with `propose` (ADR-0027) and are not given
here.

### 5. Error messages

Every error is fatal: the spec does not parse. Each is on the line named.

On the `term` line:

| Message | When |
|---|---|
| ``expected `term <Name> owner <person-alias> "<definition>"` `` | the name is missing or not a name, `owner` or the alias is missing, or text follows the closing quote |
| `term "<Name>" has no quoted definition` | nothing, or text that is not in double quotes, follows the alias |
| `term "<Name>" has an empty definition` | the quotes hold nothing but spaces |
| `duplicate term "<Name>" (first at line N)` | the name is declared earlier |
| `unknown owner alias "<alias>" of term "<Name>"` | no `person <alias>` is declared anywhere in the spec |

On the `attr` line:

| Message | When |
|---|---|
| ``expected `attr <name> : <type>` or `attr <name> : <type> in <value>[, <value>...]` `` | any other shape |
| `` `attr` line outside a term `` | the line follows neither a `term` line nor an `attr` line |
| `duplicate attr "<name>" in term "<Term>" (first at line N)` | the term has an attribute of that name already |
| `unknown type "<type>" of attr "<name>" in term "<Term>" (expected Bool, Integer, Float, String, List, Map or a declared enum)` | the type is no value kind and no enum of the spec |
| `attr "<name>" in term "<Term>": empty allowed value` | `in` with nothing after it, or nothing between two commas |
| `attr "<name>" in term "<Term>": duplicate allowed value "<value>"` | a value is written twice |
| `attr "<name>" in term "<Term>": allowed value "<value>" is not of type <Type>` | a value of another kind |
| `attr "<name>" in term "<Term>": allowed value "<value>" is not in enum "<Enum>"` | the type is an enum and the value is not one of its values |
| `attr "<name>" in term "<Term>": type <Type> takes no allowed values` | `in` on a `List` or `Map` attribute |

On the `enum` line:

| Message | When |
|---|---|
| ``expected `enum <Name> = <value>[, <value>...]` `` | the name is missing or not a name, or there is no `=` |
| `enum "<Name>" has no value` | nothing follows the `=` |
| `empty value in enum "<Name>"` | nothing between two commas, or after the last comma |
| `duplicate value "<value>" in enum "<Name>"` | a value is written twice |
| `invalid value "<value>" in enum "<Name>" (a value is a word that starts with a letter or "_" and is not a number, true or false)` | any other text |
| `enum name "<Name>" is the name of a value kind` | the name is `Bool`, `Integer`, `Float`, `String`, `List` or `Map` |
| `duplicate enum "<Name>" (first at line N)` | the name is declared earlier |

On the line of an assertion: the two messages of section 4.

One line gives at most one of these errors. The `attr` lines of a term
whose `term` line is in error are read and not reported as
`outside a term`. An attribute whose enum type is itself in error is not
reported as an unknown type.

### 6. The parsed document, `raki check`

`ReqSpecDocument` gains `terms` and `enums`, in the order written:

- a term has its name, the owner alias as written, the definition, and its
  attributes; an attribute has its name, its type and its allowed values
  (empty when none is written);
- an enum has its name and its values.

Both are empty for a spec that declares none.

`raki check` reports them only for a spec that declares at least one term
or enum:

- text: the `ok:` line ends with ` terms=<n> enums=<n>` after `claims=<n>`;
- `--format json`: `summary` has the numbers `terms` and `enums` after
  `claims`, and the arrays `term_declarations` and `enum_declarations`. A
  term object has `name`, `owner`, `definition` and `attributes`; an
  attribute object has `name`, `type` (the type name as written) and
  `allowed` (an array of JSON values). An enum object has `name` and
  `values`.

For a spec with no term and no enum the output of `raki check` has none of
these keys and is what it was. The schema id of the envelope does not
change: it is `raki.spec-report.v1` (ADR-0031).

### 7. Backward compatibility

- Until this ADR a top-level line that starts with `term `, `enum ` or
  `attr ` was the error `unexpected top-level statement`. No spec that
  parsed has one, so no spec that parsed changes.
- Inside a claim block nothing changes: a body line is read as before.
- A spec with no `term` and no `enum` gives the same document, the same
  `raki check` output and the same solver results.
- A declaration adds no claim, no assertion and no source. The solver and
  the conflict identity (ADR-0026) do not read the declarations, so adding
  declarations that the values of a spec satisfy changes no `conflicts` or
  `rank` output, and no conflict that `propose` reports.
- `raki.reqspec`, `raki-declared.reqspec` and the two `docs/examples`
  specs gain no declaration with this ADR (issue #151).

## Alternatives considered

- **A braced block, `term Order { ... }`, as `person` has.** Rejected: the
  owner and the definition belong on the line that names the term, where a
  reader and `grep` find them, and the block form would need a field
  grammar for three kinds of line.
- **Bind a term to a `subject` too.** Rejected for this slice: a subject is
  an instance name (`checkout.primary_cta`), and which term it is an
  instance of is not written anywhere. Guessing by a name segment would
  check assertions against the wrong term.
- **Check values in the solver.** Rejected: a typo is an error of the text,
  known without solving, and the solver formulas must not change.
- **A warning instead of an error.** Rejected: the author declared the
  enum; a value outside it is never meant.
- **Enforce the allowed values and the value kinds in assertions now.**
  Left open: the smallest slice stores them, and the rule for bounds and
  `contains` needs its own decision.

## Consequences

- `raki.reqspec` gains `claim_enum_value_outside_enum_refused` and
  `claim_term_owner_must_be_declared_person`, and
  `claim_spec_duplicate_declaration_id_refused` covers `term` and `enum`.
- The names list (`raki show --names`) and the name check (issue #150) can
  read the declared terms from the document.
- The ReqSpec language has two more top-level keywords.

### Limits left open

- **No check under `subject`**, of a `where` guard, of allowed values or of
  value kinds (section 4).
- **A term is found by the last segment of the `forall` type only.** Two
  modules that each have an `Order` share the one term of the spec. The name
  check of `propose` warns when a block uses a declared term under a full
  type that no claim in force uses while claims in force use the term under
  other full types
  ([ADR-0027](0027-fragment-name-check-and-vocabulary.md) sections 1 and 2,
  "A term under a new full type").
- **No did-you-mean for names.** An unknown attribute or type name in a
  claim is not reported by the parser. The name check of `propose` reads
  the declarations and names the declared attributes of the term
  ([ADR-0027](0027-fragment-name-check-and-vocabulary.md) sections 1 and 2).
- **The MCP tools are not changed by this ADR.**

## Related

- ADR-0026: the full attribute id. ADR-0027: the vocabulary and the name
  check. ADR-0020: overlay collisions of declared ids.
- Issue #217; issues #150, #78, #151 (shared-glossary slice 1).
