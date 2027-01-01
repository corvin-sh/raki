# Changelog

All notable changes to this project are recorded here.

## Unreleased

- `raki drift --from A --to B` over two spec files compares what a rule says,
  not the lines it stands on. **The number of events and the exit code
  change for the same two files:**
  - A changed condition (`forall`, `where`), modality (`must` to `should`),
    owner, priority, cited source, kind, status, hardness (`soft`) or subject
    is now one `claim_assertions_changed` event and exit 1. It was no event
    and exit 0 when no line moved.
  - A blank line, a comment or a rule added, removed or moved above an
    unchanged rule gives no event for it. Each rule below was reported.
  - Removing one of two equal assertion lines, and a number put in quotes
    (`72` to `"72"`), are changes. With a claim name declared twice, both
    declarations are compared.
  - The `explanation` names the changed parts: `claim claim_x changed
    without explicit resolution: modality, owner`. No event kind is added.
  - Changed `term` and `enum` declarations are still not reported
    ([what counts](docs/lineage-and-drift.md#what-counts-as-a-changed-rule)).
- A value is read one way in a `where` guard, an `in` list and a rule
  ([ADR-0041](docs/adr/0041-a-value-is-read-one-way-in-guard-in-list-and-rule.md)).
  **Two guards that were disjoint only because one number was written in
  two ways (`where g.k == 1`, `where g.k == 1.0`) are now compared, so a
  spec that had `no conflicts` can report a conflict.**
  - A whole number outside the range of a 64-bit integer is accepted in the
    `in` list of an `Integer` attribute, as it is in a rule and in a `where`
    test: `attr f : Integer in 18446744073709551615` was refused. An error
    shows such an allowed value as it was written.
  - Two bare numbers of equal numeric value are one guard value, with and
    without an `attr` line. Quoted values are compared by their text as
    before.
  - A `&&` outside double quotes on a `where` line joins two tests also
    with no space beside it (`where g.k == 1&&g.j == 5`), for `raki check`
    and for the solver.
  - A `||` outside double quotes on a `where` line is a word of its own, no
    path and no value of a test: `where g.k == || x` has no test, as with
    `&&` or `or` in that place, and is no longer refused on an `Integer`
    attribute.
  - The word `or` on a `where` line is a joint in any letter case (`OR`,
    `Or`), as the solver reads it: `where g.k == OR x` now has no test and
    is no longer refused on an `Integer` attribute.
- Declared values are enforced
  ([ADR-0040](docs/adr/0040-declared-values-are-enforced.md)). **A spec with
  `term` or `enum` lines that passed `raki check` can now be refused, and one
  that had `no conflicts` can now report a conflict.** A spec without
  declarations gives the same output and the same conflict ids as before.
  - **Closed domains.** An attribute with an `in` list, or with an enum
    type, has a closed domain. Rules that between them remove every value of
    it (`must_not a.side == left` and `must_not a.side == right` with
    `enum Hand = left, right`) are one conflict whose id starts with
    `conflict_domain_`, of kind `hard_contradiction`. Its assertions are
    every rule that removes a value. Only `must ==`, `must !=` and
    `must_not ==` remove a value; rules with disjoint `where` guards are not
    taken together. `conflicts`, `propose`, `inbox` and `lineage` read the
    declarations of the spec, of the overlay spec and of the candidate.
    A rule value is matched to a declared value as the parser matches it to
    the `in` list: exactly for an `Integer`, a `String` or a `Bool`, by its
    number for a `Float` (an integer literal is its float, `-0.0` is `0`).
    An infinite `Float` (`inf`, `1e999`) is accepted as before and is a
    value like any other number: it equals itself and its sign matters.
    On a `Float` attribute a `must ==` against a `must !=` or a
    `must_not ==` of the same number written with another text (`0` and
    `-0.0`, or two integers that are one float) is one `conflict_domain_`
    conflict of the two rules; written with one text the pair stays the
    `conflict_equality_` conflict it was.
    A domain search that is cut at its step limit adds the diagnostic
    `undecided closed domain of <attribute>`: the result is then never Sat,
    and a read-only `raki propose` whose candidate has it is `unknown`, exit
    1, never `ok`, and shows the diagnostic.
  - **Words in a `where` guard.** A `==` or `!=` test of a `where` line on an
    enum-typed attribute must name a value of the enum, as a rule must. The
    error is on the line of the `where`, with the same did-you-mean, also
    when the value is quoted, the test stands in parentheses or next to
    `and` or `or`. Before, `where b.color == redd` passed and was disjoint
    from the guard with `red`, which hid a conflict.
  - **Value kind and allowed values.** On a declared `Bool` attribute a
    value other than a bare `true` or `false`, and on a declared `Integer`
    attribute a value other than a bare integer, is a parse error on its
    line, in a rule and in a `where` test: `"yes"`, `1`, `"1 hour"`, `1.5`.
    A double-quoted value is a `String`, so `"true"` and `"3"` are refused
    with the hint to write them bare. A value outside the `in` list of its
    attribute (`300` with `in 0, 255`) is refused the same way. The message
    names a number as it is written (`007`, `3.50`). An
    `attr ... in` line, a rule and a `where` test read a value with the same
    code.
- A `where` guard that joins tests with `or` or `||` is never called disjoint
  from another guard, however the join is written. Two spellings were read
  as a guard without the joined test, so `raki conflicts` printed
  `no conflicts` for a pair of blocks that can hold for the same entity:
  - a bare `or` after a bare `&&` on the `where` line
    (`where c.mode == a && c.n == p or c.mode == b` against
    `where c.mode == b`). Such a guard is now never disjoint; a quoted
    `"or"` there is a value;
  - a bare `||`, alone or inside a longer word (`p||c.mode`), and the word
    `or` in another letter case (`OR`, `Or`), in the `where` part or after
    a bare `&&` (`where c.mode == a and c.n == p || c.mode == b`,
    `where c.mode == a && c.n == p OR c.mode == b`). A quoted `"||"`,
    `"OR"`, `"a || b"` or `"p OR q"` is a value, and a longer bare word
    such as `order` is no `or`.

  A spec that relied on such a guard to keep two blocks apart now reports
  a conflict between them, and `raki conflicts` exits 1. The parser accepts
  the line as before. A `forall` line after the `where` line stays a
  binding, and the text of a `forall` line before the `where` line is not
  scanned. The rules are in the
  [Guards section of docs/solver.md](docs/solver.md#guards).
- `make uninstall` uninstalls from `PREFIX`. It ran `cargo uninstall
  hueraki-cli` with no root, so it looked in the root cargo picks itself and
  left an install made with `make install PREFIX=...` in place. It now runs
  `cargo uninstall hueraki-cli --root '<PREFIX>'`, the root `make install`
  installs into; with no `PREFIX` given that is `~/.cargo`, `.cargo` in your
  home directory. `make install` and `make update` do not read `CARGO_HOME`
  or `CARGO_INSTALL_ROOT` for the root, and neither does `make uninstall`:
  the root is `PREFIX` alone.
- A quote in `PREFIX` no longer ends the argument it is passed in. The
  install recipe wrote `--root "$(PREFIX)"`, so a `PREFIX` holding a double
  quote closed the argument and the text after it ran as shell commands, and
  `$(...)` or a backquote in it was run by the shell. `make install`,
  `make install-source`, `make install-bin` and `make uninstall` now pass
  `PREFIX` as one single-quoted word (`cargo install --path
  crates/hueraki-cli --locked --force --root '<PREFIX>'`), with each single
  quote inside it escaped: a double quote, a single quote, a backquote,
  `$(...)` and a space stay part of the path. make still expands a `$(...)`
  in the value before the shell sees it (`$(shell CMD)` runs `CMD`), so a
  `$` that is to stay in the path is written `$$`. A `PREFIX` that holds a
  newline is refused: make would split the recipe there and run the rest as
  a command of its own.
- The docs of `raki approve` state the order of its refusals as the command
  has it. `docs/reference/cli.md` said that `approve` compares the stored
  claims file with the digest of the proposal record first. It does not: a
  proposal that is not pending (`not_permitted`, or `missing_input` for an
  unknown one) and a spec or overlay spec that changed since `propose`
  (`hash_mismatch`) are reported before a changed claims file
  (`malformed_input`), and the claims file is checked before `--by`,
  `--resolve`, `--retire` and the priority cap are judged. The two `approve`
  lines of the term example are marked as alternatives, since a proposal is
  approved once. No message, status or exit code of `approve` or `apply`
  changed; both commands now make the digest check with the same code.
- `make install` builds and installs the code of the checkout it runs in.
  It was an alias of `make install-bin`, which downloads a release binary,
  so it did not install the code in front of you and failed where no
  release is published. It now runs `cargo install --path crates/hueraki-cli
  --locked --force --root '<PREFIX>'`: the binary goes to `$(PREFIX)/bin`,
  and `PREFIX` is still `~/.cargo` by default. `make install-source` is an
  alias of `make install`. `make install-bin` stays as the way to download a
  release binary; no other target calls it. `make update` is unchanged.
- `raki propose` warns when a rule uses a declared term under a new module
  prefix. A `forall` type names a term by its last segment, so
  `forall o : billing.Order` next to rules under `shop.Order` was a known
  name: it passed `--strict-names`, was compared with none of those rules and
  got `ok`, also when it contradicted them. When claims in force (status not
  `rejected`, `superseded` or `waived`) use the term only under other full
  types, a new full type now gives an `unknown_entity` name warning that
  names the types in use: ``the spec uses term `Order` as `shop.Order` ``. The
  type of a bound subject is read the same way. A claim that the same
  proposal retires with `--supersede` still counts as in use. A term that no
  claim in force uses gives no warning under any type. As with every name
  warning, the status and the exit code change only with `--strict-names`
  (`name_warnings`, exit 1), so two modules that each have their own `Order`
  stay possible. No warning kind and no status is new. `raki show --names`
  leaves such a term out as the `forall` type `<module>.<Term>`, so the list
  stays the names that check knows. See "Name check of `propose`" in
  `docs/reference/cli.md` and ADR-0027.
- A `where` guard in a block with several `forall` lines no longer hides a
  conflict. The guard reader dropped the variable of each test, so
  `where p.color == red and b.color == green` was read as two tests of one
  attribute `color` and the guard was taken for disjoint even from itself:
  `raki conflicts` printed `no conflicts` for two rules with that guard and
  different `must` lines. A test is now a test of the `forall` variable its
  path starts with. Identical guards are never disjoint, and tests of
  different `forall` variables never make two guards disjoint. A test of the
  same variable against two values still does (`b.color == red` and
  `b.color == blue`). A spec with several `forall` lines in a block can
  therefore now report a conflict it did not report before. Blocks with one
  `forall` line each are read as before, except that two identical guards
  are never called disjoint. See the Guards section of `docs/solver.md`.
- Parentheses in a `where` guard no longer hide a conflict. `where (b.color ==
  red)` was read as a test against the value `red)`, so it was taken for
  disjoint from `where b.color == red` and `raki conflicts` printed
  `no conflicts` for two rules with the same guard and different `must` lines.
  Parentheses around a test, a value or a group of tests are now read as the
  guard without them: `(b.color == red)`, `( b.color == red )`,
  `b.color == (red)` and `(b.color == red) and (b.size == 1)`. A parenthesis
  inside a double-quoted value stays part of the value. A guard with a
  parenthesis that has no such reading (`(b.color == red`, `b.color == re(d`,
  `b.kind in (a, b)`, a parenthesis after a bare `&&` on the `where` line,
  parentheses nested deeper than 32) is never called disjoint from another, so its rules are
  compared; two rules that relied on such a guard to stay apart are now
  reported as a conflict. See the Guards section of `docs/solver.md`.
- A `subject` line can name its term: `subject ui.banner : Button`. Under
  such a bound subject a property is an attribute of the term, written
  without a prefix (`must color == red`). The enum value check then reads the
  block as it reads a `forall` block, so a typo such as `must color == redd`
  is a parse error with a did-you-mean hint and no longer a conflict between
  two owners. The name check of `raki propose` gives `unknown_attribute` with
  the term and its declared attributes for an attribute the term does not
  have. The attribute id is the id of the same attribute under
  `forall v : <Term>`, so a claim under a bound subject and a claim under
  `forall` of the same type are compared, and so are two bound subjects of
  one type whatever their names (`accounts.reset_link` and
  `accounts.resetLink`). A subject is bound by its `subject` line only, never
  by its name. A `subject` line without a term is read as before, and
  `raki check --format json` counts such claims in the new key
  `summary.subjects_unbound`, which is absent when there is none. A
  `subject` line that has a `:` with whitespace on both sides was a name with
  spaces before and is a typed line now. See ADR-0037.
- A claims file of `raki propose` can add `attr` lines to a term that the spec
  declares: it repeats the `term` line with the same name, owner alias and
  definition text. `apply` writes the new `attr` lines into the `term` block
  of the spec, which keeps one block of the term. An overlay spec can extend a
  term of the public file the same way. `propose` refuses, with the file and
  line of both declarations, a `term` line that differs
  (`duplicate term "<Name>" (first at line N of SPEC, repeated at line M of
  CLAIMS): the owner differs`, `: the definition differs`), an attribute the
  term has (`duplicate attribute "<attr>" of term "<Name>"`), and a repeated
  `term` line with no `attr` line. A claims file that starts with an `attr`
  line is `` `attr` line outside a term `` and is no longer read into a `term`
  block that ends the spec. Inside one file a second `term` line of one name
  is refused as before. One claims file may declare or extend terms of
  different owners. See ADR-0036 and ADR-0038.
- `raki approve` treats a proposal that declares or extends a term like any
  other proposal: `--by` is the alias or the declared email of a person of
  the spec, and a value that names nobody is recorded as given with a warning
  and exit 0. `approve` now refuses, with `malformed_input`, a stored claims
  file that does not have the digest of the proposal record.
- `raki propose --supersede CLAIM-ID` (repeatable) retires claims of the spec
  in the same proposal that adds the new ones. The candidate is judged against
  the spec as it would be after the change; when that gives another winner to a
  conflict between two claims that stay, `propose` says so. `approve` is
  refused until the call names each retired claim with the new flag
  `--retire CLAIM-ID`, and the approval record keeps them. `apply` refuses an
  approval that confirms other claims than the proposal retires; it sets the
  status `superseded` in the head of each and changes nothing else in it. A
  retired claim above the priority cap needs `approve --allow-priority`. The
  MCP tools have the arguments `supersede` (`propose`) and `retire`
  (`approve`). See ADR-0035.
- Two lines that ReqSpec accepts but that do not say what they seem to say now
  give a warning with the claim, the line and what to write instead: a `where`
  in a block without `forall`, and `must not` in two words (also `may not`,
  `should not` and `post not`). `raki check` prints it for the spec and
  `raki propose` for the claims file; the exit code and the solver result do
  not change. `raki check` now also prints the other parse advisories of the
  spec on stderr, with `--format text` and with `--format json`, as the other
  commands do.
- The name check of `raki propose` reads the `term`, `attr` and `enum`
  declarations of the spec, of the `--overlay-spec` file and of the candidate
  itself. A `forall` type that names a declared term or enum, and an attribute
  the term declares, are known names also when no claim uses them yet, so a
  candidate that brings its own `term` has no name warning. An attribute that a
  declared term does not have, in an assertion or in a `where` guard, gives
  `unknown_attribute` with a text that names the term and lists its declared
  attributes (`attribute "valid_hours" is not declared on term "ResetLink";
  declared: valid_minutes`); its JSON object gains `term` and
  `declared_attributes`. With `--strict-names`, and with `strict_names` of the
  MCP `propose` tool, that warning is the status `name_warnings`. A spec
  without declarations gets the warnings it got before.
- `raki show --names` lists a declared term as the `forall` type
  `<module>.<Term>` and each of its attributes as `<module>.<Term>.<attr>`,
  also when no claim uses them, and an attribute that only a `where` guard
  under a declared term reads.
- A double-quoted value in a `where` guard may contain spaces, and `and`, `or`,
  `&&` and `==` inside the quotes are plain text: `x.k == "a b"` and
  `x.k == "a c"` are now disjoint. A `where` or `forall` line with an odd number
  of double quotes is now a parse error on that line.
- Two new MCP tools, the eleventh and twelfth: `invariant_add` (arguments `id`,
  `claim`, `title`, `spec`, `store`, `expect_hash`, `idempotency_key`) adds an
  invariant for a claim, and `lineage_attach` (`invariant`, `file`, `by`,
  `lines` or `symbol`, `kind` `impl` or `test`, `store`, `expect_hash`,
  `idempotency_key`) links a code or test span to it. A write these tools
  refuse is a tool error (`isError` true), also when the command exits 1.
- The MCP tool `check` has the optional arguments `coverage`, `strict`,
  `require_test` (booleans), `claim` and `store`. With `coverage` true it runs
  `raki check --coverage --spec SPEC` with those options; a claim that is not
  covered gives the status `findings`. Without `coverage` it does what it did.
- `raki invariant add` accepts `--format json|text`: `json` prints one
  envelope with the command `invariant-add`. Without the flag the output is
  unchanged.
- `raki invariant add` and `raki lineage attach` accept `--idempotency-key KEY`.
  A second call with the same key and arguments writes nothing and prints the
  first response again (`"replayed":true` in JSON); the same key with other
  arguments is refused with status `not_permitted`. Without the flag both
  commands behave as before.
- For an invariant that is not in the store, `raki lineage attach` now says to
  add it with `raki invariant add` first, or with `raki invariant promote` for a
  port candidate. Before, the message and the usage text named only
  `invariant promote`, which is wrong for new code.
- New MCP tool `show`, the tenth: an agent can read one claim by id, the claims
  on one subject, or with `names` the subjects, `forall` types and attributes a
  spec uses. A result has at most `limit` items (default 50, at most 200) and
  says in `summary.truncated` and `summary.next_after` how to get the rest.
- `raki show` has the options behind it: `--subject NAME`, `--names`,
  `--limit N` and `--after N`. For example
  `raki show docs/examples/checkout.reqspec --names --limit 3`. Without them the
  output is unchanged.
- The MCP tool `propose` has an optional `strict_names`: with `true` a name the
  spec does not use gives the status `name_warnings`, and the call only checks
  and stores no proposal.
- New command `raki show SPEC [--claim ID] [--format json|text]`: the id,
  kind, status, owner, priority, sources, assertions and exact source text of
  each claim of a spec, so that a tool does not have to scan the `.reqspec`
  file. An unknown `--claim` is exit 2, status `missing_input`. The exit codes,
  the envelope keys and its `status` values are unchanged.
- `raki propose`, `raki approve` and `raki apply` refuse a spec, overlay spec
  or claims file that is not a regular file (a FIFO, a device, a directory):
  exit 2, status `missing_input`, without reading it. Before, `approve` and
  `apply` could wait on a FIFO while they held `store.lock`, so other writers
  were `busy`. The same holds for idempotency key records and overlay texts,
  with status `malformed_input` and `refused`. A process substitution (`--claims <(...)`) is refused too; use
  `--claims -`.
- The claims text of `raki propose` is capped at 8 MiB (8388608 bytes), from a
  file or from standard input. A longer text is exit 2, status
  `missing_input`.

## 0.4.0

- First public release: the `raki` CLI, the ReqSpec format, the store, the
  solver, lineage and the stable public surface (contract v1).
- Licensed as source-available under `FSL-1.1-ALv2` (see LICENSE).

Earlier versions (0.1 to 0.3) were internal development releases and are not
listed.
