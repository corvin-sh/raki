---
id: reqspec
title: "ReqSpec"
status: stable
updated: 2026-12-25
tags: [reference, reqspec, format, language, parser]
---

# ReqSpec

ReqSpec is the monolithic requirements language for HueRaki. It is monolithic
at the semantic layer, not at the solver layer: UI, API, code-contract, lineage,
temporal, security, and policy statements share one ownership/provenance/scope
model and then compile into profile-specific solver/oracle backends.

The common semantic kernel is:

```text
under condition C,
subject S
must / should / may / must_not
satisfy predicate P
with value/object V,
inside scope K,
because source E said so,
owned by person O,
with priority rank R,
in lifecycle state L.
```

## Core Rules

- Priority is stored as numeric rank `0..3` and rendered as `P0..P3`.
- Owner must resolve to a declared contactable person or email.
- Accepted hard claims must have source provenance.
- Every accepted hard claim must contain at least one assertion, except a
  code-contract claim (`ClaimKind::CodeContract`), whose source span is its
  assertion.
- Unknown solver status is not success.
- Claim additions are append-only. Supersession, waivers, and rejection are
  lifecycle states, not destructive edits.

## Parser-Supported Declarations

```text
module <name>

person <alias> {
  email = "person@example.com"
  display_name = "Optional Name"
  team = "optional.team"
}

priority P0 = 0
priority P1 = 1
priority P2 = 2
priority P3 = 3

source <alias> = markdown("path.md") lines 1..10
source <alias> = markdown("path.md") lines 1..10 hash "0123456789abcdef"
source <alias> = pdf("brandbook.pdf") page 14
source <alias> = openapi("openapi.yaml")
source <alias> = url("https://host/path") [<attribute> <value>]...

hosts <host>[, <host>...]
signers "<path>"

requirement <name>
policy <name>
api requirement <name>
lineage requirement <name>
code_contract requirement <name>
temporal requirement <name>
```

Claim headers require `owner`, `priority`, and `source`. A header may also
carry one `status` line: `status proposed`, `accepted`, `rejected`,
`superseded` or `waived`. A claim with status `rejected`, `superseded` or
`waived` stays in the file and is still checked by `raki check`, but
`conflicts`, `resolve` and `propose` do not solve it (see
[solver.md](solver.md), "Which Claims Are Solved"). Claim bodies accept
`subject` (with or without a term, see
[A subject bound to a term](#a-subject-bound-to-a-term-subject-name--term)),
`forall`, `where`, and assertion lines beginning with `must`,
`should`, `may`, `must_not`, `pre`, `post`, or `always`.

### A claim header field appears at most once

Each of `owner`, `priority`, `source` and `status` may appear at most once in
the header of one claim. A second line of the same field in that header is a
parse error on the line of the repeat:

```text
duplicate <field> in claim header (first at line N)
```

`<field>` is `owner`, `priority`, `source` or `status`, and `N` is the 1-based
line of the first such line in that claim. The repeat is refused whatever the
two values are: neither replaces the other, and a claim cites exactly one
source (a list of sources per claim is not part of the grammar). The rule is
per claim: every claim of a spec carries its own header lines. Commands report
it as they report any spec that does not parse: plain `raki check <spec>`
prints `line M: duplicate <field> in claim header (first at line N)` on stderr
and exits 1 with status `parse_error`; `raki check --coverage --spec <spec>`
prints the same line and exits 2 (`malformed_input`).

### Declaration ids are unique per kind

A `source` alias, a `person` alias, a `priority` label, a `term` name and an
`enum` name may each be declared once in a spec. A second declaration of the
same id of the same kind is a parse error on the line of that second
declaration (for a person, its `person <alias> {` line), the first is kept:

```text
duplicate <kind> "<id>" (first at line N)
```

`<kind>` is `source`, `person`, `priority`, `term` or `enum`, and `N` is the
1-based line of the first declaration. The rule is per kind: one identifier
may be a person alias and a source alias, or a term and an enum. Commands
report it as any spec that does not parse: plain `raki check <spec>` prints
`line M: duplicate <kind> "<id>" (first at line N)` on stderr and exits 1
with status `parse_error`; `raki check --coverage --spec <spec>` prints the
same line and exits 2.

One `term` line is no second declaration: the one that a later text, the
claims file of `raki propose` or an overlay spec, repeats to add `attr` lines
to the term. See [Adding attributes to a term](#adding-attributes-to-a-term).
Inside one file a second `term` line of one name is always the error above.

A claim name is different. The same `requirement <name>` (or `policy <name>`)
declared twice inside ONE file is legal: it means two owners of one claim.
Both declarations are kept, they share the claim id `claim_<name>`, and a
conflict names each side by its claim and its owner. The contract test
[`claim_contract_conflict_sides_pair_claim_with_owner_holds_for_a_claim_name_declared_twice`](../crates/hueraki-cli/tests/contract.rs)
relies on it.

### Quoted values in a `where` guard

A value in a `where` guard may stand in double quotes. It is then the text
between the quotes as written: it may contain spaces, and the words `and`,
`or`, `&&` and `==` inside it are plain text, never guard syntax.

```text
where c.title == "terms and conditions" and c.mode == fast
```

There are no escapes: a quoted value cannot contain `"`, and a backslash is an
ordinary character. How the solver compares quoted values is in
[solver.md](solver.md#guards).

Only the value of a test may be quoted. A test with a `"` in its path
(`"c.mode" == fast`) or a quoted `==` (`c.mode "==" fast`) is no `==` test: it
adds nothing to the guard and never makes it disjoint from another.

A quote ends on the line it starts on. A `where` or `forall` line with an odd
number of `"` characters is a parse error on that line:

```text
unterminated double quote in a `where` line
unterminated double quote in a `forall` line
```

`raki check` prints it as `line N: <message>` on stderr and exits 1 with status
`parse_error`; `raki conflicts` reports the same error and no solver result.

### Rule warnings: a line that does not say what it seems to say

Two kinds of body line parse, and then do nothing of what the writer meant.
The parser keeps the rule as it reads it and adds a warning with the claim,
the line and what to write instead:

| Kind | The line | How it is read | Write instead |
|---|---|---|---|
| `where_without_forall` | a `where` line in a block with no `forall <name> : <Type>` line, most often a block that starts with `subject` | the `where` does not limit the rule: it counts in every case | `forall x : <Term>` in place of `subject`, and `x.<attribute>` in the `where` |
| `not_in_name` | `must not a.b == c`, in two words; also `may not`, `should not` and `post not` | `must` on an attribute named `not a.b`: the line forbids nothing | `must_not a.b == c` (there is no `should_not`) |

```text
line 15: rule warning: claim=claim_no_card_data kind=not_in_name: `must not` is read as `must` on an attribute named `not cart.stores_card`, so this line forbids nothing; write `must_not cart.stores_card == true`
```

A rule warning is a parse advisory. It changes neither the exit code nor how
the rule is solved. Every command that prints the parse advisories of a spec
prints it: `raki check` for the spec, `raki propose` for the claims file, with
its own line numbers. It is on stderr, and with `--format json` it is an entry of
`diagnostics` with kind `parse` and severity `warning`. A claim with status
`rejected`, `superseded` or `waived` is not solved and gets no rule warning.
The free text after `pre` and `always` is not checked.

### The `hash` clause of a markdown source

A `markdown(...)` source may end with `hash "<digest>"`, after the `lines`
range and separated from it by one space. The digest is exactly 16 lowercase
hex digits: the evidence digest of the cited lines (FNV-1a 64 over the raw
bytes of lines `a..b`, 1-based and inclusive, line terminators included).
`raki source-hash <file> --lines <a>..<b>` prints it.

- With the clause the source is **pinned**: the content hash of its artifact
  is the digest, and `raki drift --from A --to B` reads the cited lines and reports
  a difference as drift (see `docs/reference/cli.md`, "Pinned sources").
- Without the clause nothing changes: the content hash is `decl:` plus a hash
  of the declaration line, and no command opens the cited file. A spec
  written before the clause existed parses to the same artifacts.
- Any other text after `hash` is a parse error that names the alias: a digest
  that is not 16 characters, has an uppercase or non-hex character, is not in
  double quotes, or is followed by more text.

```text
source policy = markdown("docs/policy.md") lines 12..18 hash "34ee3688bd67ae6c"
```

`pdf`, `openapi` and `code` sources take no such clause (a `code` source has
its own `hash`, which names a version of the code and is not read back).

The parser infers profiles from namespaces such as `design_ui`, `api`,
`lineage`, `security`, and `accessibility`. Unknown namespaces are retained as
text-intent or the claim's default profile, so a source never disappears merely
because the compiler does not yet know how to solve it.

### `url(...)` sources, `hosts` and `signers`

A `url(...)` source cites a statement that lives outside the repository by a
selector: the URL of the page and a hash of the quoted words, never the words
themselves. The parser reads these lines without fetching or verifying: it
opens no URL, reads no `signers` file (`raki check --require-approved` does),
computes no hash and does not compare a URL with the `hosts` list.

```text
source ask = url("https://example.com/issues/7") quote_hash "sha256:<64 hex>" date 2026-12-11 role intent visibility public stated_by alice
source bare = url("https://example.com/issues/8")
```

The URL must start with `https://` and name a non-empty host. The source is
one artifact (its `uri` is the URL) and one whole-artifact segment, so a claim
cites the alias with `source <alias>` like any other source. After the call
come zero or more attributes, separated by whitespace, in any order, each at
most once:

| Attribute | Value |
|---|---|
| `quote_hash "<hash>"` | a quote hash in double quotes (forms below) |
| `date <YYYY-MM-DD>` | four-digit year, month `01..12`, day `01..31` |
| `role <word>` | `intent`, `rationale`, `evidence` or `constraint` |
| `visibility <word>` | `public` or `private` |
| `stated_by <handle>` | one word with no whitespace |
| `supersedes "<hash>"` | a quote hash in double quotes; parse-only |

A quote hash has exactly one of three forms, hex digits lowercase:

- `sha256:` plus 64 hex digits;
- `hmac:` plus 8 hex digits, `:`, plus 64 hex digits;
- `hmac:` plus 64 hex digits (legacy).

`supersedes` is parse-only: its value is checked against the quote-hash forms
and stored. The parser does not look for a source with that hash, detects no
cycle and gives no source a state.

A bad value is a parse error on the line of the source, and the message
starts with ``source `<alias>`:``. That covers: a call that is not
`url("https://<host>[/...]")`; a `quote_hash` or `supersedes` value that is
not one of the three forms in double quotes (the message quotes the value); a
`date` that is not a plausible `YYYY-MM-DD`; a `role` or `visibility` outside
its words; an attribute with no value; an attribute given twice; and an
unknown word after the call. `raki check <spec>` prints `line M: ...` on
stderr and exits 1 with status `parse_error`, as for any spec that does not
parse.

Two top-level declarations go with these sources:

```text
hosts example.com, issues.example.org
signers "keys/allowed_signers"
```

- `hosts` is the allowlist of hosts. Entries are separated by commas; several
  `hosts` lines add up. An empty list, an empty entry or an entry that
  contains whitespace is a parse error on that line.
- `signers` names the file of allowed signers, in double quotes, at most once.
  A missing, unquoted or empty path is a parse error; a second `signers` line
  is `duplicate signers (first at line N)` on the later line.

A spec with no `url(...)` source and no `hosts` or `signers` line parses as it
did before these existed.

### Quote hashes

A `quote_hash` names the quoted words without storing them. The parser only
checks the form of the value; the hashing and the verdicts below are the
library functions of `hueraki_core::intent`, which every command that writes
or verifies a quote hash uses.

What is hashed: hash the raw markdown body of the quote, as it is written in
the source page, not a rendered form of it. Before hashing, the body is
normalized, so that an edit of line endings or of spacing alone does not
change the hash:

1. CRLF and a lone CR become LF.
2. Each line is trimmed at both ends.
3. Every run of whitespace inside a line becomes one space.
4. Blank lines at the start and at the end are dropped; a blank line between
   two lines of text stays.

The hash is taken over the UTF-8 bytes of the result. A changed word, letter
case or punctuation mark gives another hash.

The form depends on the visibility of the quote:

- a public quote is written as `sha256:<hex>`: SHA-256 of the normalized
  quote;
- a private quote is written as `hmac:<kid>:<hex>`: HMAC-SHA256 (RFC 2104) of
  the normalized quote with a secret salt as the key, so the words cannot be
  guessed from the hash. `<kid>` is the id of the salt, `salt_kid`: the first
  8 hex digits of SHA-256 over the bytes `raki-salt-id` followed directly by
  the salt bytes. A new salt has a new kid, so a hash says which salt made it.

Verifying a recorded quote hash against the quote gives one of three verdicts:

| Verdict | Exit code | When |
|---|---|---|
| `verified` | 0 | the hash of the quote equals the recorded one |
| `tampered` | 2 | `sha256:<hex>`, or `hmac:<kid>:<hex>` with the salt of that kid on hand, and the hash of the quote differs |
| `unverifiable (...)` | 0 | the quote cannot be checked with the salts on hand; the reason is in the parentheses |

A recorded `hmac:<kid>:<hex>` whose salt is absent reads
`unverifiable (salt <kid> not present)`, with exit code 0. It is never
`tampered`, whatever the quote is and whatever other salts are present: after
a salt rotation the old hashes are not checkable, which is not evidence of a
changed quote.

The legacy form `hmac:<hex>` carries no kid. It is read and never written:
no function produces it. It reads `verified` when a legacy salt is given and
the HMAC of the quote under that salt equals it. With no legacy salt, or with
a mismatch, it reads `unverifiable (...)` with exit code 0 and never
`tampered`, because a wrong salt and a changed quote cannot be told apart
without a kid.

A recorded value outside the three forms is an error, not a verdict, and is
never `verified`.

### `supersedes` in `raki check`

The parser stores `supersedes` and nothing more, as said above. `raki check`
gives it its meaning (ADR-0023): the `url(...)` source whose `quote_hash`
is the `supersedes` value of another source reads `replaced by <alias>`
and is no longer `edited`. Under `--require-approved` the `source` line of the
successor must be attested for that. A `supersedes` value that is the
`quote_hash` of no `url(...)` source of the checked spec is the error
`supersedes-unknown`, a loop of `supersedes` values is `supersedes-cycle`,
and both make `raki check` exit 1. A claim whose every cited source is
superseded is reported as `evidence: superseded-only`, and
`raki propose <spec> --cite-successors` offers the edit that points it at
the successor. See
[Supersession](reference/cli.md#supersession-supersedes).

### `extends`

A spec file can add to the module of another file instead of declaring one.
Its first statement is then

```text
extends "checkout"
```

in place of a `module` line; the quoted name is the module it adds to. Such
a file holds what must stay out of the public tree, for example the
`visibility private` sources. `raki check public.reqspec --overlay-spec
overlay.reqspec` checks the two files as one spec, the public file first,
and requires the name to be the module of the public file; see
[Intent states](reference/cli.md#intent-states-raki-check). Checked alone,
the file parses as a spec of the module it names.

Each of these is a parse error on the line of the statement: `extends` after
another statement, a second `extends`, a `module` line in a file that starts
with `extends`, and a name that is missing, empty or not in double quotes. A
spec without `extends` parses as it did before the statement existed.

### The `intent` statement

A spec that starts with `extends` can add a source to a claim that another
file declares, without restating the claim (ADR-0020, issue #186):

```text
intent <claim-name> source <alias>
```

`intent <claim-name> source <alias>` is a top-level statement. It adds the
source `<alias>` to the sources of the claim `<claim-name>`; nothing else of
the claim changes. The claim and the source may be declared before or after
the statement. The usual place is the overlay file of
`raki check public.reqspec --overlay-spec overlay.reqspec`: the claim is in
the public file and the `visibility private` source is in the overlay file,
see [Two spec files](reference/cli.md#two-spec-files---overlay-spec).

Each of these is a parse error on the line of the statement:

- the spec does not start with `extends`:
  `` `intent` is allowed only in a spec that starts with `extends` ``;
- missing or extra words:
  ``expected `intent <claim> source <alias>`, got: ...``;
- a claim name that the parsed text does not declare:
  `intent: unknown claim "<claim-name>"`;
- a source alias that the parsed text does not declare:
  `intent: unknown source alias "<alias>"`;
- the same claim and alias a second time:
  `duplicate intent "<claim-name>" source "<alias>" (first at line N)`;
- a source that the claim already cites in its header:
  `intent: claim "<claim-name>" already cites source "<alias>"`.

A spec with no `intent` statement parses as it did before the statement
existed.

### Modality: `must`, `must_not`, `should`, `may`

The first word of an assertion line is its modality:

| Modality | Meaning | In the solver |
|---|---|---|
| `must` | An obligation: the predicate holds. | Compared with every `must`, `must_not` and `should` on the same attribute; a conflict is hard. |
| `must_not` | An obligation: the predicate does not hold. | Compared as the negated predicate. |
| `should` | A preference. | Compared like `must`; a conflict with a `should` side is soft (`soft_policy_conflict`). |
| `may` | A permission: a state in which the predicate holds is allowed. | Compared against `must` and `must_not` on the same attribute only; a conflict is hard (`hard_contradiction`). |

A `may` line is not a comment. It says something is permitted, and the
solver checks that no obligation on the same attribute forbids it (ADR-0028,
issue #215). A conflict:

```text
policy brand_primary_cta_color … {
  forall b : design_ui.Button
  must b.color == design_ui.Color.brand_green_600
}

requirement blue_buttons … {
  subject website.primary_button
  may design_ui.color == design_ui.Color.blue_600
}
```

The second claim permits blue, the first requires green: `raki conflicts`
reports one `hard_contradiction` ("… requires b.color Equals
design_ui.Color.brand_green_600, while … permits design_ui.color Equals
design_ui.Color.blue_600") and exits 1. The precedence rules give it to the claim
with the higher priority, or escalate it to the two owners.

No conflict:

```text
requirement green_buttons … {
  subject website.primary_button
  may design_ui.color == design_ui.Color.brand_green_600
}

requirement round_corners … {
  subject website.primary_button
  may design_ui.corner == design_ui.Corner.round
}

requirement square_corners … {
  subject website.primary_button
  may design_ui.corner == design_ui.Corner.square
}
```

`green_buttons` permits the value the policy requires. `round_corners`
against `square_corners` is a `may` against a `may`: two permissions are
never compared. A `may` against a `should` is not compared either. To say
"blue is the wish, but the brand rule wins", write `should`. The full rules,
with bounds, `contains` and `where` guards, are in
[solver.md](solver.md#modality).

### Terms and enums: `term`, `attr`, `enum`

A spec can declare its words (ADR-0029, issue #217). A `term` gives a word
a one-sentence definition, an owner and typed attributes; an `enum` is a
closed list of values that an attribute can have as its type.

```text
term <Name> owner <person-alias> "<definition>"
  attr <attr-name> : <type>
  attr <attr-name> : <type> in <value>[, <value>...]

enum <Name> = <value>[, <value>...]
```

- `<Name>` is a word of letters, digits and `_` that starts with a letter.
- `owner` names a `person` of the spec; the definition is in double quotes
  on the `term` line and is not empty.
- The `attr` lines of a term are the `attr` lines that follow its `term`
  line, up to the first other line; a term may have none. There is no
  brace, and indentation has no meaning. An `<attr-name>` is a word, or
  words joined by `.` (`shipping.country`).
- `<type>` is `Bool`, `Integer`, `Float`, `String`, `List` or `Map`, or the
  name of an `enum` of the spec.
- `in` gives the allowed values of the attribute, written as in an
  assertion. Each has the type of the attribute; for an enum type each is a
  value of the enum. `List` and `Map` take none. A rule or a `where` test
  that compares the attribute with `==` or `!=` must name one of them (see
  [The value checks](#the-value-checks)), and they are the closed domain of
  the attribute for the solver ([Closed domains](#closed-domains)).
- A value of an `enum` is a bare word (letters, digits, `_`, `-`, `.`,
  starting with a letter or `_`) that is not a number, `true` or `false`.
  An enum has at least one value and no value twice.

`term` and `enum` stand anywhere at top level. The person a term names, the
enum an attribute names, and the declarations an assertion is checked
against may all be written after their use. A term name and an enum name
are each unique (see "Declaration ids are unique per kind").

```sh
cat > shop.reqspec <<'EOF'
module shop

person omar {
  email = "omar@example.com"
}

priority P1 = 1

source note = markdown("docs/shop.md") lines 1..3

enum OrderState = placed, paid, shipped, delivered, cancelled

term Order owner omar "A customer's request to buy the items of one cart."
  attr state : OrderState
  attr total_cents : Integer
  attr currency : String in "EUR", "USD"

requirement shipped_orders
  owner omar
  priority P1
  source note
{
  forall o : shop.Order
  must o.state == shipped
}
EOF
raki check shop.reqspec   # exit 0
```

```text
ok: module=shop people=1 sources=1 segments=1 claims=1 terms=1 enums=1
```

`raki check` prints `terms=<n> enums=<n>` only for a spec that declares a
term or an enum, and `raki check --format json` then lists them in
`summary.term_declarations` and `summary.enum_declarations`; see
[Terms and enums in `raki check`](reference/cli.md#terms-and-enums-in-raki-check).

#### The enum value check

A term is bound to a `forall` type: `forall v : T` names the term whose name
is `T` or the last segment of `T` (`shop.Order` names `Order`). Under it, an
assertion `v.<attr-name> == <value>` or `v.<attr-name> != <value>` on an
attribute whose type is an enum must name a value of that enum, bare or
quoted. Any other value is a parse error on the line of the assertion, for
every modality, with a hint: the nearest enum value when one is close,
otherwise the list of values.

```sh
cat > typo.reqspec <<'EOF'
module shop
person omar {
  email = "omar@example.com"
}
priority P1 = 1
source note = markdown("docs/shop.md") lines 1..3
enum OrderState = placed, paid, shipped, delivered, cancelled
term Order owner omar "A customer's request to buy the items of one cart."
  attr state : OrderState
requirement shipped_orders
  owner omar
  priority P1
  source note
{
  forall o : shop.Order
  must o.state == shiped
  must_not o.state == refunded
}
EOF
raki check typo.reqspec   # exit 1
# stderr: line 16: value "shiped" of attribute "Order.state" is not in enum "OrderState"; did you mean "shipped"?
# stderr: line 17: value "refunded" of attribute "Order.state" is not in enum "OrderState" (allowed: placed, paid, shipped, delivered, cancelled)
```

A spec with such a line does not parse: `raki check` exits 1 with status
`parse_error`, and `conflicts`, `resolve` and `propose` report the parse
error and no solver result.

Not checked, and without any diagnostic or warning: an attribute no term
declares; a `forall` type that names no term; a block with a `subject` line
that names no term and no `forall` (see
[A subject bound to a term](#a-subject-bound-to-a-term-subject-name--term));
operators other than
`==` and `!=`, save for the kind of the value of a bound (next section).
Unknown names are reported by `raki propose` only
([Name check](reference/cli.md#name-check-of-propose)). A
declaration adds no claim and no assertion, and the conflict identity does
not read it. The solver reads the closed domains of the declared attributes
([Closed domains](#closed-domains)) and nothing else of a declaration.

#### The value checks

A declared type and a declared `in` list are enforced
([ADR-0040](adr/0040-declared-values-are-enforced.md)). A rule with `==` or
`!=` on a declared attribute, and a `==` or `!=` test of a `where` line on
one, is checked in this order; the first check that fails is the error.

1. **Enum.** On an attribute whose type is an enum the value is a value of
   the enum (the section above).
2. **Kind.** On a `Bool` attribute the value is `true` or `false`; on an
   `Integer` attribute it is an integer literal. Both are written bare.
3. **Allowed values.** On an attribute with an `in` list the value is one
   of the list.

A rule with a bound (`<`, `<=`, `>`, `>=`) on a `Bool` or an `Integer`
attribute gets check 2 only. A value on a `Float`, `String`, `List` or `Map`
attribute without an `in` list is not checked.

A value is read the same way on an `attr ... in` line, in a rule and in a
`where` test. A double-quoted value is a `String` whatever it holds: `"true"`
is no `Bool` and `"3"` is no `Integer`. An integer literal is a `Float`
value (`1` is `1.0`), and an infinite `Float` (`inf`, `1e999`) is accepted.
An error names a number as it is written: `007` and `3.50`, not `7` and
`3.5`.

An integer literal is an optional sign and digits. On an `Integer` attribute
it is a value of the type whatever its size
([ADR-0041](adr/0041-a-value-is-read-one-way-in-guard-in-list-and-rule.md)):
with `attr f : Integer in 18446744073709551615` the rule
`must g.f == 18446744073709551615` and the test
`where g.f == 18446744073709551615` are accepted, and
`9223372036854775808` is refused as not an allowed value. A whole number
outside the range of a 64-bit integer is matched by its number as a float,
so two of them that are one float are one value, and an error shows such an
allowed value as the `attr` line wrote it.

**Tests of a `where` line.** A test is three words: a path, `==` or `!=`,
and a value. Parentheses around a test, a value or a group of tests are not
part of a word, and `and`, `or`, `&&` and `||` join tests, so every one of
these lines has the test `b.color == redd`: `where b.color == redd`,
`where b.color == "redd"`, `where (b.color == redd)`,
`where b.color == redd and b.size == 1`,
`where b.color == red or b.color == redd`. Under `forall` lines the path is
`v.<attr-name>`, and the test is checked when exactly one `forall` line of
the block binds `v`; under a bound subject the whole path is the attribute
name. The error is on the line of the `where`. Not read: a test written
without spaces (`b.color==redd`), a test whose value has a parenthesis of
its own (`rgb(1)`), and a value that is a path of a `forall` variable of the
block (`where b.size == b.ttl`).

A `&&` or a `||` outside double quotes is a word of its own wherever it
stands, also with no space beside it: `where g.k == 1&&g.j == 5` has the
tests `g.k == 1` and `g.j == 5`, as `where g.k == 1 && g.j == 5` has. Inside
double quotes it is text: `where g.s == "a&&b"` has one test, with the value
`a&&b`. The solver reads the `&&` the same way
([solver.md](solver.md#guards)). As it is a word, a `||` or a `&&` is no
path and no value: the words on its two sides are no test, so
`where g.k == || x` has no test, as `where g.k == && x` and
`where g.k == or x` have none, while `where g.k == x || g.j == 5` has the
tests `g.k == x` and `g.j == 5`. The word `or` is read as a joint in any
letter case (`OR`, `Or`), as the solver reads it, so `where g.k == OR x`
has no test either; `and` is a joint in lower case only.

```sh
cat > values.reqspec <<'EOF'
module ui
person sam {
  email = "sam@example.com"
}
priority P1 = 1
source note = markdown("docs/ui.md") lines 1..3
enum Color = red, green, blue
term Button owner sam "A button of the interface."
  attr color : Color
  attr on : Bool
  attr size : Integer
  attr r : Integer in 0, 255
requirement red_buttons
  owner sam
  priority P1
  source note
{
  forall b : ui.Button
  where b.color == redd
  where b.on == "yes"
  must b.size == "3"
  must b.r == 300
  must b.size <= 1.5
}
EOF
raki check values.reqspec   # exit 1
# stderr: line 19: value "redd" of attribute "Button.color" is not in enum "Color"; did you mean "red"?
# stderr: line 20: value "yes" of attribute "Button.on" is not of type Bool (expected true or false)
# stderr: line 21: value "3" of attribute "Button.size" is not of type Integer (a quoted value is a String; write 3)
# stderr: line 22: value "300" of attribute "Button.r" is not an allowed value (allowed: 0, 255)
# stderr: line 23: value "1.5" of attribute "Button.size" is not of type Integer (expected a whole number)
```

Each of these lines is a parse error, as a value outside an enum is. A spec
that declares a type or an `in` list and passed `raki check` before these
checks existed can be refused now: correct the value, or add it to the
`enum` or to the `in` list.

#### Closed domains

An attribute with an `in` list, or with an enum type, has a **closed
domain**: the values of the list, else the values of the enum. Rules that
between them remove every value of the domain cannot all hold, and
`raki conflicts` reports them as one conflict whose id starts with
`conflict_domain_`:

```sh
cat > hand.reqspec <<'EOF'
module body
person sam {
  email = "sam@example.com"
}
person rita {
  email = "rita@example.com"
}
priority P1 = 1
source note = markdown("docs/body.md") lines 1..3
enum Hand = left, right
term Arm owner sam "An arm of a body."
  attr side : Hand
requirement not_left
  owner sam
  priority P1
  source note
{
  forall a : body.Arm
  must_not a.side == left
}
requirement not_right
  owner rita
  priority P1
  source note
{
  forall a : body.Arm
  must a.side != right
}
EOF
raki conflicts hand.reqspec   # exit 1
# stdout: conflict=conflict_domain_
# stdout: kind=hard_contradiction owners=rita@example.com,sam@example.com assertions=claim_not_left::assertion_line_19,claim_not_right::assertion_line_27
# stdout: no declared value of body.Arm.side is left (declared: left, right)
```

With `enum Hand = left, right, both` the same two rules leave `both` and
there is no conflict. Which rules remove a value and which rules are taken
together is in [solver.md](solver.md#closed-domains).

#### Adding attributes to a term

A term is declared once. A text that is read after the one that declares it
may repeat the `term` line, with the same name, owner alias and definition
text, and add `attr` lines
([ADR-0036](adr/0036-term-extension-and-term-owner-approval.md)). The
attributes are added to the term, after the ones it has. There are two such
later texts:

- the claims file of `raki propose`, read after the spec. `apply` then puts
  the new `attr` lines into the `term` block of the spec, and does not write
  the repeated `term` line: the spec keeps one block of the term. The
  proposal is approved like any other one; see
  [Adding attributes to a term](reference/cli.md#adding-attributes-to-a-term-propose-approve-and-apply).
- an overlay spec (`--overlay-spec`), read after the public file. The
  overlay file holds the repeated `term` line and the new `attr` lines.

```text
term Order owner omar "A customer's request to buy the items of one cart."
  attr paid_at : String
```

After the spec of the example above, this claims file adds `paid_at` to
`Order`. It is refused when:

- the owner alias or the definition text differs from the declaration. The
  definition is compared as text, byte for byte;
- no `attr` line follows the repeated `term` line;
- an `attr` line names an attribute the term has already;
- the same text holds two `term` lines of one name. Inside one file that is
  always the `duplicate term` error, also when the two lines are equal.

The `attr` lines of a term end where its text ends. A claims file that starts
with an `attr` line is the error `` `attr` line outside a term ``, also when
the spec ends with a `term` block.

Only attributes are added this way. A value of an `enum`, a changed or
removed attribute, a renamed term and a term with a new owner are edits of
the declaration.

#### Errors of `term`, `attr` and `enum`

Each is a parse error on the line named (`line M: <message>`).

| Line | Message |
|---|---|
| `term` | ``expected `term <Name> owner <person-alias> "<definition>"` `` |
| `term` | `term "<Name>" has no quoted definition` |
| `term` | `term "<Name>" has an empty definition` |
| `term` | `duplicate term "<Name>" (first at line N)` |
| `term` | `duplicate term "<Name>" (first at line N): the owner differs` (a later text) |
| `term` | `duplicate term "<Name>" (first at line N): the definition differs` (a later text) |
| `term` | `duplicate term "<Name>" (first at line N): the owner and the definition differ` (a later text) |
| `term` | ``duplicate term "<Name>" (first at line N): the header is repeated without an `attr` line`` (a later text) |
| `term` | `unknown owner alias "<alias>" of term "<Name>"` |
| `attr` | ``expected `attr <name> : <type>` or `attr <name> : <type> in <value>[, <value>...]` `` |
| `attr` | `` `attr` line outside a term `` |
| `attr` | `duplicate attr "<name>" in term "<Term>" (first at line N)` |
| `attr` | `duplicate attribute "<name>" of term "<Term>" (first at line N)` (a later text that adds to the term) |
| `attr` | `unknown type "<type>" of attr "<name>" in term "<Term>" (expected Bool, Integer, Float, String, List, Map or a declared enum)` |
| `attr` | `attr "<name>" in term "<Term>": empty allowed value` |
| `attr` | `attr "<name>" in term "<Term>": duplicate allowed value "<value>"` |
| `attr` | `attr "<name>" in term "<Term>": allowed value "<value>" is not of type <Type>` |
| `attr` | `attr "<name>" in term "<Term>": allowed value "<value>" is not in enum "<Enum>"` |
| `attr` | `attr "<name>" in term "<Term>": type <Type> takes no allowed values` |
| `enum` | ``expected `enum <Name> = <value>[, <value>...]` `` |
| `enum` | `enum "<Name>" has no value` |
| `enum` | `empty value in enum "<Name>"` |
| `enum` | `duplicate value "<value>" in enum "<Name>"` |
| `enum` | `invalid value "<value>" in enum "<Name>" (a value is a word that starts with a letter or "_" and is not a number, true or false)` |
| `enum` | `enum name "<Name>" is the name of a value kind` |
| `enum` | `duplicate enum "<Name>" (first at line N)` |
| assertion | `value "<value>" of attribute "<Term>.<attr>" is not in enum "<Enum>"; did you mean "<near>"?` |
| assertion | `value "<value>" of attribute "<Term>.<attr>" is not in enum "<Enum>" (allowed: <values>)` |
| assertion | `value "<value>" of attribute "<Term>.<attr>" is not of type Bool (expected true or false)` |
| assertion | `value "<value>" of attribute "<Term>.<attr>" is not of type Integer (expected a whole number)` |
| assertion | `value "<value>" of attribute "<Term>.<attr>" is not of type <Type> (a quoted value is a String; write <value>)` |
| assertion | `value "<value>" of attribute "<Term>.<attr>" is not an allowed value (allowed: <values>)` |

The six `assertion` messages are given for a rule on its line and for a
test of a `where` line on the line of the `where`.

When the two lines of a `duplicate term` or `duplicate attribute` message
are in two texts, `raki propose` and `raki check --overlay-spec` name the
file of each; the forms are listed in
[Adding attributes to a term](reference/cli.md#adding-attributes-to-a-term-propose-approve-and-apply).

A spec with no `term` and no `enum` parses, checks and solves as it did
before these declarations existed.

### A subject bound to a term: `subject <name> : <Term>`

A `subject` line may name the term the subject is an instance of (ADR-0037):

```text
subject <name> : <Type>
```

The line is typed when a `:` stands on it as a word of its own, with
whitespace around it. `<name>` is one word, the name of the subject.
`<Type>` is written as the type of a `forall` line: words of letters, digits
and `_` joined by `.`, as in `Button` or `design_ui.Button`. It names the
term whose name is `<Type>` or its last segment. A subject with a type is a
*bound subject*; `subject urn:x` and `subject checkout.primary_cta` have no
type and are *unbound subjects*, read as before.

A subject is bound by its `subject` line only. The name is never read:
`subject shop.Button` in a spec that declares the term `Button` is an
unbound subject.

Under a bound subject a property is an attribute of the type, written
without a prefix: `must color == red`, not `must ui.color == red`. Every
property of the block is read that way; a `pre` or `always` line has no property. The block takes no `forall` line. A
`where` line in it does not limit the rule, as under any subject (see
[Rule warnings](#rule-warnings-a-line-that-does-not-say-what-it-seems-to-say)).

What a bound subject turns on:

- **The enum value check.** An assertion with `==` or `!=` on an attribute
  of the term whose type is an enum must name a value of the enum, as under
  `forall`. The declarations may stand after the claim, in the
  `--overlay-spec` file or, for `raki propose`, in the candidate.
- **The other value checks and the closed domain.** The kind of a value on
  a `Bool` or an `Integer` attribute, the `in` list of an attribute and the
  closed domain of an attribute hold under a bound subject as under
  `forall`; see [The value checks](#the-value-checks) and
  [Closed domains](#closed-domains).
- **The name check of `raki propose`.** An attribute the term does not
  declare gives the warning `unknown_attribute` with the term and its
  declared attributes; see
  [Name check](reference/cli.md#name-check-of-propose).
- **The comparison.** The attribute id is `<Type>.<property>`, the id of
  `v.<property>` under `forall v : <Type>`. So a claim under a bound subject
  and a claim under `forall` of the same type are compared on one attribute,
  and so are two bound subjects of the same type, whatever their names; see
  [solver.md](solver.md#attribute-identity).

```sh
cat > banner.reqspec <<'EOF'
module ui
person sam {
  email = "sam@example.com"
}
priority P1 = 1
source note = markdown("docs/ui.md") lines 1..3
enum Color = red, green, blue
term Button owner sam "A button of the interface."
  attr color : Color
requirement banner_is_red
  owner sam
  priority P1
  source note
{
  subject ui.banner : Button
  must color == redd
}
EOF
raki check banner.reqspec   # exit 1
# stderr: line 16: value "redd" of attribute "Button.color" is not in enum "Color"; did you mean "red"?
```

Without ` : Button` on line 15 the same file passes `raki check`: nothing
says what `ui.banner` is.

| Line | Message |
|---|---|
| `subject` | ``expected `subject <name> : <Term>` `` (a typed line with an empty name, an empty type, a name of more than one word or a type that is not words joined by `.`) |
| `forall` | `` a block with `subject <name> : <Term>` takes no `forall` line `` |

`raki check --format json` counts the claims whose `subject` line has no
type in `summary.subjects_unbound`. The key is absent when there is none,
and the text output of `raki check` does not change.

Limits: two bound subjects of one type are compared as one thing, so two
instances that are meant to differ stay unbound or get a type each; the type
is compared as written, so `Button` and `shop.Button` are two types for the
comparison though both name the term `Button` for the checks.

## Example

An excerpt of `docs/examples/checkout.reqspec` (one person, one source and
one claim of the file):

```text
module checkout

person alice {
  email = "alice@example.com"
  team = "product.checkout"
}

priority P0 = 0
priority P1 = 1
priority P2 = 2
priority P3 = 3

source product_note = markdown("docs/checkout.md") lines 42..49

requirement checkout_red_center_cta
  owner alice
  priority P1
  source product_note
{
  subject checkout.primary_cta
  must design_ui.color == design_ui.Color.red_600
  must design_ui.position == design_ui.Position.center
}
```

Run the parser and invariant checks on the full file, from the repository
root. The full file declares two persons, four sources and six claims:

```sh
raki check docs/examples/checkout.reqspec   # exit 0
```

```text
ok: module=checkout people=2 sources=4 segments=4 claims=6
```

Without an installed binary, `cargo run -q -p hueraki-cli -- check
docs/examples/checkout.reqspec` does the same.

`check` only parses. The file is valid ReqSpec, but two of its claims
contradict each other on the colour of the primary button, so
`raki conflicts docs/examples/checkout.reqspec` exits 1; see the
[CLI reference](reference/cli.md#worked-example).

## For agents: claim ids, lineage nodes and fragments

An agent reads and writes ReqSpec through `raki` with `--format json`. This
section gives the names it needs. The JSON envelope, every field table and
the exact contract of each command are in the
[CLI reference](reference/cli.md); they are not repeated here.

### Ids

- **Claim id.** Every claim declaration named `<name>` gets the claim id
  `claim_<name>`. This holds for `requirement <name>` and `policy <name>` and
  for the prefixed forms (`api requirement <name>`,
  `lineage requirement <name>`, `code_contract requirement <name>`,
  `temporal requirement <name>`). `requirement checkout_red_center_cta` is
  the claim `claim_checkout_red_center_cta`.
- **`--claim` value.** The claim id, as it is, is the value of `--claim` on
  `raki invariant promote` and `raki lineage attach`:
  `--claim claim_checkout_red_center_cta`.
- **Lineage node id.** The claim id with the prefix `claim:` is the node id
  for `raki lineage <spec> <node>`:
  `raki lineage docs/examples/checkout.reqspec claim:claim_checkout_red_center_cta`.
- **Assertion label.** Each assertion line of a claim has the label
  `claim_<name>::assertion_line_<N>`, where `<N>` is the 1-based line number
  of that assertion in the ReqSpec file. In `docs/examples/checkout.reqspec`
  the line `must design_ui.color == design_ui.Color.red_600` is line 41, so
  its label is `claim_checkout_red_center_cta::assertion_line_41`. Conflicts
  name the assertions they involve by these labels.

A claim name may be declared twice in one file (two owners of one claim, see
"Declaration ids are unique per kind"); both declarations then have the same
claim id. Because labels carry line numbers, they change when lines are
inserted above a claim; claim ids do not.

### Propose fragments

`raki propose <spec> --claims <file|->` evaluates a candidate change before
anything is written. The fragment is ReqSpec text with these rules:

- It has **no `module` line**. It belongs to the module of the spec.
- It may use the persons, priorities and sources the spec declares (here
  `alice`, `P2`, `product_note`), and may declare more of its own.
- It may **not** redeclare an existing claim id: a claim whose id the spec
  (or an earlier claim of the fragment) already declares is a parse error.
- It may **not** redeclare a person, priority or source id of the spec: that
  is the parse error `duplicate <kind> "<id>" (first at line N)`, reported
  with status `parse_error` and exit 1, where `N` is the line of the
  declaration in the spec file.
- It may repeat the `term` line of a term of the spec, unchanged, to add
  `attr` lines to it
  ([Adding attributes to a term](#adding-attributes-to-a-term)). Such a
  proposal is approved like any other.

A fragment that the example spec accepts, given on standard input:

```sh
raki propose docs/examples/checkout.reqspec --claims - --format json <<'EOF'   # exit 0
requirement checkout_cta_label
  owner alice
  priority P2
  source product_note
{
  subject checkout.primary_cta
  must design_ui.label == "Pay now"
}
EOF
```

```json
{"schema":"raki.spec-report.v1","command":"propose","status":"ok","summary":{"module":"checkout","proposed_claims":["claim_checkout_cta_label"],"conflicts":0,"resolved":0,"escalated":0,"existing_conflicts":1,"name_warnings":[{"claim":"claim_checkout_cta_label","kind":"unknown_attribute","name":"design_ui.label","message":"attribute `design_ui.label` is used by no claim of the spec"}],"spec_hash":"8212e4133fea8c36"},"items":[],"diagnostics":[{"kind":"name","file":null,"line":null,"severity":"warning","message":"name warning: claim=claim_checkout_cta_label kind=unknown_attribute name=design_ui.label: attribute `design_ui.label` is used by no claim of the spec"}]}
```

Status `ok` and exit code 0 mean the fragment parses and introduces no
conflict; `proposed_claims` holds the claim id the fragment would add.
`existing_conflicts` counts the one conflict the example spec already has; it
does not affect the result. A fragment that introduces a conflict exits 1
with status `conflicts`, and each item says which existing claim it collides
with and how the precedence rules adjudicate it. `propose` never writes: to
apply an accepted fragment, append its text to the spec file.

`name_warnings` and the `diagnostics` line are the name check (ADR-0027):
`design_ui.label` is an attribute no claim of the example spec uses, so the
fragment was compared with nothing. That is expected for a new attribute and
does not change the status. For a fragment that is meant to restate or
change an existing rule it means the names are wrong, and
`propose --strict-names` makes a name warning a failing status. See
[Name check](reference/cli.md#name-check-of-propose).

Where to read on:

- [JSON envelope](reference/cli.md#spec-report-json-envelope-rakispec-reportv1):
  the seven fields, the status values and their exit codes, and the commands
  that take `--format json`.
- [`propose`](reference/cli.md#summary-and-items-per-command): `summary` and
  `items` fields, diagnostics and text mode.
- [Claim link](reference/cli.md#claim-link): `--claim` on `promote` and
  `lineage attach`, and `raki lineage <spec> claim:<id>`.

## Format marker: `reqspec 1`

A reqspec file may start with the line `reqspec 1` (ADR-0031 section 8). It
names the format version of the file and says nothing else.

```reqspec
reqspec 1
module checkout
```

- The marker is optional. A file without it is format 1 and parses exactly
  as before; no existing file has to gain the line.
- It is the first statement of the file: blank lines and `#` comments may
  come before it, nothing else. The statement after it is `module` (or
  `extends` in an overlay spec file). A `reqspec` line anywhere else is a
  parse error on its line.
- A file with the marker parses to the same document as the same file
  without the line. That includes the ids of assertions
  (`assertion_line_<n>`), which count the lines of the file without its
  marker line, so adding the marker to a file changes no id. Diagnostics and
  the line ranges of `raki show` name the lines of the file as it is.
- A marker with any other version (`reqspec 2`, `reqspec 1.0`, a bare
  `reqspec`) is an unknown format: every command that reads the file exits 2
  with status `malformed_input`, and the diagnostic names the file, the line
  of the marker and the version. This is not the finding `parse_error`
  (exit 1) of a spec that does not parse.

```text
$ raki check v2.reqspec
raki check: v2.reqspec: line 1: unknown format marker `reqspec 2`: unknown version `2` (this raki reads `reqspec 1`)
```

The store and `seams.yaml` carry a marker too, see
[Format markers](reference/cli.md#format-markers).

<!-- doc-verified: commit=598a6ef1 date=2026-06-22 anchors-checked=7 raki-ingest-exit=0 raki-backlog-findings=0 -->
