---
id: "0027"
title: "Name word check: `propose` warns on a name that reaches no claim, and the names of a spec are listed"
status: proposed
created: 2026-12-13
updated: 2026-12-26
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0027: Name word check: `propose` warns on a name that reaches no claim, and the names of a spec are listed

## Context

`raki propose` reports the conflicts a fragment introduces. The solver
compares two assertions only when they are the same attribute under
overlapping subjects (ADR-0026). A fragment written in names the spec never
uses is therefore compared with nothing, and `propose` answered `ok` with
`introduced=0` (issue #150). The answer is true and it misleads: a rule that
contradicts an existing claim, written as `forall t : raki.InvariantTitle` /
`t.max_chars` against a spec that calls the same thing by another name,
passed as if it had been checked.

The same holds for a fragment that uses a known attribute under a subject
the spec never uses it under, and a fragment claim with no subject is
compared with claims under every subject, which its author may not expect.

An author, and above all an agent, also has no command that prints the names
a spec uses.

## Decision

### 1. The vocabulary of a spec

The vocabulary is read from the claims of the spec, whatever their status:

- an **entity** is the name after `subject` of a claim, or the type of a
  `forall` line of a claim that has at least one assertion;
- an **attribute** is the full attribute id of an assertion (ADR-0026
  section 1), with the entities of its block: the subject, the `forall`
  type, or both.

A `pre` or `always` line of a claim holds a predicate and no property: it
adds no attribute to the vocabulary, so `raki show --names` lists none for
it and the name check knows none by it. The subject and the block type of
its claim are entities as for any other line.

One rule does not read every claim: the rule of a term under a new full
type, at the end of this section, reads only the claims in force, those
whose status is not `rejected`, `superseded` or `waived`. The names of a
claim that is not in force stay known names; such a claim only does not make
its full type a type in use.

The vocabulary also holds the declarations of ADR-0029, whether a claim
uses them or not:

- a declared **term** is a known `forall` type: a `forall` type names the
  term whose name is its last segment, or the whole type (the rule of
  ADR-0029 section 4);
- an `attr` of a declared term is a known attribute of every `forall` block
  whose type names that term;
- a declared **enum** name is a known `forall` type by the same rule of the
  last segment.

The vocabulary is a union. A name is known when the claims use it or when a
declaration has it: an attribute that the term does not declare and that a
claim already uses under the same `forall` type stays a known name. An
attribute that neither has, under a `forall` type that names a declared
term, is reported with the term and the attributes it declares (section 2).

A declared term is a known `forall` type by its last segment only while no
claim in force uses the term under another full type. A claim in force is a
claim whose status is not `rejected`, `superseded` or `waived`; it uses a
term under the full type of its block, which is the type of its `forall`
line or of its bound subject (ADR-0037). When claims in force use the term
only under other full types (`shop.Order`), a new full type
(`billing.Order`) is not a known name: a block under it is compared with
none of those claims, so a mistyped or assumed module prefix would pass
unseen. A full type that a claim in force already uses stays a known name,
and so does every full type of a term that no claim in force uses yet.

Values are not part of the vocabulary and the name check does not read
them. A value outside the enum of an enum-typed attribute of a declared term
is a parse error of the fragment with its did-you-mean (ADR-0029 section 4),
so `propose` stops on it before the name check runs. The value of a `where`
guard is not checked.

### 2. The name check of `propose`

`raki propose` runs the name check on every fragment claim, that is, every
claim whose id the base does not have. The base is the spec, and with an
overlay spec the spec joined with the overlay spec. Its claims count
whatever their status, except in the rule of a term under a new full type
below, which reads only the claims in force (status not `rejected`,
`superseded` or `waived`). Names that only another claim of the same
fragment uses are not known names.

The declarations are read from the spec, from the overlay spec and from the
fragment itself. A declared term, enum or `attr` gives no `unknown_entity`
or `unknown_attribute` for that name, save for the rule of a term under a
new full type, below, which holds for a term of the spec and for one the
fragment declares. A declared name can still get `not_under_subject` or
`no_subject`.

A base with no claim gives no name warning for a name that is not under a
declared term: there is nothing such a name could reach. The rule of a
declared term below holds for a base with no claim too.

There are four kinds of name warning:

| Kind | When | `name` |
|---|---|---|
| `unknown_entity` | the `subject` of the fragment claim is the subject of no base claim, or its `forall` type is the `forall` type of no base claim and names no declared term or enum, or its block type names a declared term that claims in force use only under other full types | the subject or the type |
| `unknown_attribute` | the full attribute id of a fragment assertion is the same attribute as no base assertion, the declared term of its `forall` type, if there is one, does not declare it, and, in a block with no `forall` line and no bound subject, it is the same attribute as no declared or guard attribute on the list of `raki show --names` | the full attribute id |
| `not_under_subject` | the attribute is the same attribute as base assertions, and none of them has a subject that overlaps the subject of the fragment assertion | the full attribute id |
| `no_subject` | the fragment assertion has neither a subject nor a `forall`, and every base assertion of the same attribute has a subject | the full attribute id |

"The same attribute" as a base assertion is the rule of ADR-0026 section 2,
with the `requires` exemption of its section 4, and "overlaps" is the
subject rule of its section 3: equal, or one side has none. The check calls
the functions of `hueraki-solver` that the conflict search calls; there is
no second copy of the rule. The profile and the guards of an assertion are
not part of the check, except for the guard attributes of a declared term
below.

The `requires` exemption holds where a fragment attribute is compared with
the base assertions, and nowhere else. A fragment attribute whose id ends in
the segment `requires` is the same attribute as every base assertion whose
id ends in `requires`, whatever the rest of the two ids is, so it gives no
`unknown_attribute` once the base has such an assertion, also under a
declared term that does not declare it. The declared and guard attributes of
the names list are matched by equal id or by alias only.

One warning is given per fragment claim, kind and name: two claims of one
fragment that use the same unknown name get one warning each.

A `not_under_subject` warning names the subject of the fragment and the
subjects the spec uses the attribute under. A `no_subject` warning says that
the claim is compared with claims under every subject, and names those
subjects. A subject-less claim is not unreachable: it overlaps every
subject, so the warning is about reaching more than the author may mean.

**A line without a property.** A `pre` line and an `always` line hold a
predicate and no property, so they name no attribute. Such a line of a
fragment gets no `unknown_attribute`, no `not_under_subject` and no
`no_subject` warning, in every block: under a bound subject, under a
`forall` line, under a `subject` line without a type and with no subject.
This holds whether or not a claim of the spec has such a line. The solver
compares a `pre` or `always` line with no other line, so none of the three
warnings would be true of it. The subject and the type of its block are
checked as for any other line and can get `unknown_entity`. A property that
is named `pre` or `always` and stands on a `must`, `must_not`, `should`,
`may` or `post` line is an attribute and is checked as one. A `pre` or
`always` line of the spec adds no attribute to the vocabulary (section 1),
so it makes no such property a known name.

**Under a declared term.** When the `forall` type of the block names a
declared term and the assertion reads an attribute through the `forall`
variable that reaches no base assertion, the term decides: an attribute the
term declares or a base guard reads is known; any other attribute gives
`unknown_attribute` with a text that names the term and lists the attributes
it declares, in the order written:

```text
attribute "valid_hours" is not declared on term "ResetLink"; declared: valid_minutes
```

This text replaces `attribute ... is used by no claim of the spec` for that
case. The list is the help: no did-you-mean is added. A term without an
`attr` line gives `declared: (none)`. An attribute that is not under a
declared term keeps the text it had.

**Guards.** An attribute that the `where` guard of the block reads through
the `forall` variable follows the same rule under a declared term: declared
by the term or read by a base assertion or guard, it is known; otherwise it
gives the same `unknown_attribute` warning. A guard under a `forall` type that names
no declared term is not checked, as before, and neither is the value a guard
compares with.

A `subject` line without a type is not bound to a term: the name after
`subject` is checked against the subjects of the base claims only. A subject
bound to a term (`subject <name> : <Type>`, ADR-0037 section 5) is checked
as a `forall` block of that type is.

**Without a `forall`.** A block with no `forall` line and no bound subject
can name an attribute of a declared term by its full id or by its alias
(`accounts.ResetLink.valid_minutes` or `accounts.valid_minutes`). Every
attribute that `raki show --names` lists (ADR-0033 section 4) is known to
the name check there by its name and by its alias, also when no claim
asserts it: an `attr` line of a declared term, and an attribute that only a
`where` guard under a declared term reads. An attribute that is not on the
list gives `unknown_attribute` with the text `is used by no claim of the
spec`. A `pre` or `always` line of the spec is not on the list: it names no
attribute (section 1).

**A term under a new full type.** When the type of the block, of its
`forall` line or of its bound subject, names a declared term, and claims in
force of the base use that term only under other full types, the type gives
`unknown_entity` with a text that names the term and those full types,
sorted and without repeats:

```text
forall type `billing.Order` is the forall type of no claim in force of the spec; the spec uses term `Order` as `shop.Order`
```

Under a bound subject the text starts with ``type `billing.Order` of subject
`<name>` is the type of no claim in force of the spec``. The base is read
before the proposal retires anything: a claim that the same proposal retires
with `--supersede` still counts as in use, so its replacement cannot move to
another full type unseen. A term that no claim in force uses gives no such
warning, whatever the full type, and neither does a type whose last segment
is only a declared enum. Two modules that each have a term of the same name
stay possible: this is a warning like the others, and it changes the status
only with `--strict-names` (section 4). No warning kind and no status is
added. The term of a type is the text after its last dot (`shop.api.Order`
is a full type of the term `Order`), and the claims in force of an overlay
spec count as those of the spec do.

### 3. A name warning does not change the status

A fragment name that reaches no spec claim and that no declaration has is
reported, and the default status and exit code of `propose` do not change: a
run without `--strict-names` keeps its text output on stdout and its exit code.

- Text: each warning is one stderr line,
  `raki propose: name warning: claim=<id> kind=<kind> name=<name>: <text>`.
- `--format json`: each name warning is one object of `diagnostics` with
  `kind` `name`, `severity` `warning` and, as `message`, the stderr line
  without the `raki propose: ` prefix (`file` and `line` are `null`), and
  `summary.name_warnings` is an array of objects
  with `claim`, `kind`, `name` and `message`; a `not_under_subject` or
  `no_subject` object also has `spec_subjects`, and a `not_under_subject`
  object has `subject`. An `unknown_attribute` object under a declared term
  also has `term`, the name of the term, and `declared_attributes`, an array
  of the attribute names in the order written; no other object has these
  two keys. The key `name_warnings` is absent when there is no warning.
- `propose --record` and the MCP `propose` tool report the same objects in
  `diagnostics` and store the proposal with the verdict they stored before.

### 4. `--strict-names`

With `--strict-names` a name warning is never status `ok`: the read-only
`propose` reports the status `name_warnings` and exits 1 when there is at
least one name warning, the fragment introduces no conflict and no fragment
claim is above the priority cap.

- `conflicts` and `priority_above_cap` take precedence over `name_warnings`.
- `name_warnings` takes precedence over `unknown` (exit 1 too) of a base with
  solver status `Unknown`: a name that reaches nothing is a finding about
  the fragment, whatever the solver could decide about the base.
- With no name warning the flag changes nothing.
- The flag has no value. Given twice it is a usage error (exit 2).
- `--strict-names` together with `--record` is a usage error (exit 2) and
  nothing is written: a stored proposal has the verdict `ok` or `conflicts`
  only.

`name_warnings` is a status of the `raki.spec-report.v1` envelope with
exit code 1. It is not an error status: `summary` and `items` are filled.

### 5. `raki vocab` (removed)

This ADR first added a command `raki vocab REQSPEC-PATH` that listed the
entities and the attributes of a spec. ADR-0031 removed it. The names of a
spec are listed by `raki show --names` (ADR-0033 section 4), which reads the
same vocabulary as the name check and is also an argument of the MCP `show`
tool. It reads one spec file: names that only an overlay spec uses are not
on its list.

## Alternatives considered

- **Fail by default.** Rejected: a fragment that introduces a new entity is
  legitimate, and every caller of `propose` would break.
- **Check the last segment only.** Rejected: that is the rule ADR-0026
  removed; `erasure.days` would be "known" because `retention.days` is.
- **A copy of the attribute rule in the CLI.** Rejected: it drifts from the
  solver, and then the warning lies about what the solver compares.
- **Did-you-mean suggestions for names.** Not added: under a declared term
  the warning lists every declared attribute, which is the full answer.
- **A name check that reads the claims only.** This was the first form of
  this ADR. Rejected once terms exist: a declared attribute was warned
  about like a typo, and so was a fragment that declares its own term.

## Consequences

- `raki.reqspec` gains `claim_propose_warns_on_unreachable_fragment_name`
  and `claim_strict_names_fails_on_name_warning`, with the declarations
  `claim_propose_name_check_reads_declarations`, and with the rule of a term
  under a new full type `claim_propose_warns_on_term_under_new_full_type`,
  and with the rule of a line without a property
  `claim_propose_name_check_skips_lines_without_property`.
  The claim of `raki vocab` was retired with the command (ADR-0031).
- The envelope has one more status, `name_warnings`.
- An agent can run `raki show --names` before it writes a fragment, and a
  gate can run `propose --strict-names`.

### Limits left open

- **Values are not checked by the name check.** The enum check of ADR-0029
  covers assertion values; a guard value is not checked.
- **A `subject` line without a type is not bound to a term.** ADR-0037 adds
  the bound subject.
- **No names list over two spec files.** `raki show --names` reads one spec
  file.
- **A new entity warns unless it is declared.** A fragment that introduces
  a first claim about a new subject, or about a `forall` type that no term
  declares, gets `unknown_entity`; with `--strict-names` it fails. The flag
  is for changes that must stay inside the known names.

## Related

- ADR-0026: the full attribute id. ADR-0015: `propose --record`.
- Issue #150; issues #78, #215, #216, #217 (shared-glossary slice 1).
