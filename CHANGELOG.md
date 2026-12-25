# Changelog

All notable changes to this project are recorded here.

## Unreleased

- A claims file of `raki propose` can add `attr` lines to a term that the spec
  declares: it repeats the `term` line with the same name, owner alias and
  definition text. `apply` writes the new `attr` lines into the `term` block
  of the spec, which keeps one block of the term. An overlay spec can extend a
  term of the public file the same way. `propose` refuses, with the file and
  line of both declarations, a `term` line that differs
  (`duplicate term "<Name>" (first at line N of SPEC, repeated at line M of
  CLAIMS): the owner differs`, `: the definition differs`), an attribute the
  term has (`duplicate attribute "<attr>" of term "<Name>"`), a repeated
  `term` line with no `attr` line, and a claims file whose `term` lines name
  more than one owner. A claims file that starts with an `attr` line is
  `` `attr` line outside a term `` and is no longer read into a `term` block
  that ends the spec. Inside one file a second `term` line of one name is
  refused as before. See ADR-0036.
- `raki approve` on a proposal that declares or extends a term succeeds only
  when `--by` is the owner that the `term` line names, by alias or by declared
  email. Another person and a value that names nobody are refused (exit 2,
  `not_permitted`: ``proposal prop-<id> declares or extends term "<Name>" of
  owner `<alias>`: only that person approves it, and --by `<WHO>` does not
  name that person; nothing was written``). A proposal without a `term` line
  is approved as before. `approve` now also refuses, with `malformed_input`,
  a stored claims file that does not have the digest of the proposal record.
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
