# Changelog

All notable changes to this project are recorded here.

## Unreleased

- A word declared with `term`, in the spec or in the candidate, is a known name
  for `raki propose`: the matching `forall` type and the `attr` names of the
  term give no name warning and pass `--strict-names`. An attribute the term
  does not declare is still reported, and so is a type with another module
  prefix than the one that claims in force use. `raki show --names` lists the declared
  terms after the other names, with the new kind `term`. See ADR-0036.
- `raki propose --supersede CLAIM-ID` (repeatable) retires claims of the spec
  in the same proposal that adds the new ones. The candidate is judged against
  the spec as it would be after the change; when that gives another winner to a
  conflict between two claims that stay, `propose` says so. `approve` is
  refused until the call names each retired claim with the new flag
  `--retire CLAIM-ID`, and the approval record keeps them. `apply` refuses an
  approval that confirms other claims than the proposal retires; it sets the
  status `superseded` in the head of each and changes nothing else in it. A retired claim above the priority cap needs
  `approve --allow-priority`. The MCP tools have the arguments `supersede`
  (`propose`) and `retire` (`approve`). See ADR-0035.
- Two lines that ReqSpec accepts but that do not say what they seem to say now
  give a warning with the claim, the line and what to write instead: a `where`
  in a block without `forall`, and `must not` in two words (also `may not`,
  `should not` and `post not`). `raki check` prints it for the spec and
  `raki propose` for the claims file; the exit code and the solver result do
  not change. `raki check` now also prints the other parse advisories of the
  spec on stderr, with `--format text` and with `--format json`, as the other
  commands do.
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
