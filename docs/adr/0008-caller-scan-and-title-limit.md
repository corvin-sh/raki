---
id: "0008"
title: "Caller scan in check --coverage (--callers) and the invariant title limit"
status: proposed
created: 2026-12-06
updated: 2026-12-06
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0008: Caller scan in check --coverage (--callers) and the invariant title limit

## Context

`raki check --closure --strict` (ADR-0004) proves, per claim, that an
implemented invariant exists and that every lineage span still holds the code
that was attached. It does not prove that anything uses that code.

Issue #103, from the second requirements-first product on raki: 21 of 21
claims were implemented and strict closure was green, but reviewers found that
the approval rules (the author may not approve, no signature without a new
login) were pure check functions that no caller used. The plain signing path
still let the author sign. Each rule had code, a span and a test, so closure
passed.

The same issue reports invariant titles of 189 to 192 characters in a store.
Nothing limited the length of `--title`.

## Decision

### 1. `--callers <dir>`: a textual caller scan, opt-in

`raki check --closure` gets a repeatable flag `--callers <dir>`. With it,
every lineage span gets exactly one **caller state**:

| Caller state | When |
|---|---|
| `not-checked` | The span has no `symbol` (or a blank one, or one with no identifier character to search for, such as `::` or `+`), or its file is a test file. |
| `unreferenced` | The identifier of the symbol occurs as a whole word in no non-test source text under the `--callers` directories, other than on the span's own lines. |
| `referenced` | Otherwise. |

- **Identifier.** The last non-empty segment of the symbol after splitting on
  `::`, `.`, `#` and `/`, reduced to its first run of identifier characters
  (letters, digits, `_`). `crate::approval::may_approve`, `Approval.may_approve`
  and `Approval#may_approve()` all give `may_approve`.
  A symbol may be written as a signature: before the split the content of
  every `<...>` group is dropped, and a `(...)` group that is not followed by
  a separator is taken as an argument list and dropped with everything after
  it, so `approval::may_approve(std::string::String)` gives `may_approve` and
  not `String`. A `(...)` group that is followed by a separator is a path
  segment and only the group is dropped, so `(*Gate).may_approve` and
  `Gate::(anonymous namespace)::may_approve` give `may_approve` too. A symbol that leaves no identifier (`::`, `+`) cannot be searched
  for and is `not-checked`.
- **Whole word.** The occurrence is not directly preceded or followed by an
  identifier character. `may_approve_all` is not a reference to `may_approve`.
- **Own lines.** Lines `line_start..=line_end` of the span's own file are not
  counted. So the definition, and a recursive call inside the span, are not
  references. A line of the same file outside the span is counted.
- **Source text.** Regular files under the `--callers` directories whose
  extension is one of `rs`, `py`, `ts`, `tsx`, `mts`, `cts`, `js`, `jsx`,
  `mjs`, `cjs`, `go`, `java`, `kt`, `kts`, `swift`, `c`, `h`, `cc`, `cpp`,
  `hpp`, `cs`, `rb`, `php`, `scala`, `vue`, `svelte`. A mention in a document,
  a manifest or a lock file is not a reference.

### 2. One rule for test code

One function (`non_test_text` in `crates/hueraki-cli/src/main.rs`) decides
what is test code. A reference found only in test code does not make a symbol
`referenced`, and a span in a test file is `not-checked`.

- A path component `tests`, `test` or `__tests__`: the whole file.
- A file name that contains `_test.`, `.test.` or `.spec.`, or starts with
  `test_`: the whole file.
- In a `.rs` file: every line from the first line that starts with
  `#[cfg(test)]` to the end of the file (the inline `mod tests` block).

The path the rule sees is relative to the parent of the `--callers` directory,
so the name of the directory itself counts (`--callers tests` is test code)
and a directory above it does not.

### 3. Warning by default, failure under `--strict`

- Without `--strict`, an `unreferenced` span changes neither `status`, nor
  `failures`, nor the exit code, nor the table-mode stdout. One summary line
  goes to stderr:
  `closure: <n> linked symbol(s) have no non-test reference under --callers; --verbose lists them, --strict fails on them`.
  With `--verbose` there is one line per span:
  `unreferenced-symbol: <invariant> <file>:<a>-<b> — symbol `<symbol>` has no non-test reference under --callers`.
- With `--strict`, an invariant row that would otherwise be `ok` and has at
  least one `unreferenced` span gets the status `unreferenced-symbol`. It
  counts in `failures` and the command exits 1. With `--spec`, claim coverage
  reads the row as not `ok`, so the claim goes from `implemented` to `open`
  and `--claim <id>` and `--all-claims` fail on it. A row that is already
  `stale-lineage` (or fails for another reason) keeps that status.
- `unreferenced-symbol` is a CLI-side status string like `stale-lineage`.
  `hueraki_oracles::closure_check` and `ClosureStatus` do not change: the
  oracle reads no file.

### 4. Closure JSON

Only with `--callers`: every element of `spans` gets a string key `callers`
after `state`, and the object gets a numeric key `unreferenced_symbols` at the
end. No existing key moves or changes value. Without `--callers` neither key
is present and the output is byte-identical to that of ADR-0004.

### 5. Errors and the trust boundary

- `--callers` without a value exits 2. A path that does not exist or is not a
  directory exits 66 and names the path on stderr. Both come before the store
  is opened, so nothing is printed on stdout.
- The `--callers` directories are operator input and trusted. The scan opens
  only files it finds by walking them. It does not follow symlinks, skips the
  directories `should_descend` skips (`.git`, `target`, `node_modules`,
  `dist`, `build`, `.hueraki`, other hidden directories), requires every
  entry to resolve inside the directory, reads regular files only, and skips
  a file larger than `MAX_TARGET_BYTES` (8 MiB) instead of reading it. One
  file is in memory at a time.
- A span's `file` is store content and untrusted. The scan canonicalizes it
  to compare it with the paths the walk found, and never opens it. A span
  file outside the `--callers` directories and the closure roots is therefore
  never read by the scan.

### 6. Title limit: 120 characters

`raki invariant add --title`, `raki invariant defer --title` and
`raki lineage attach --title` refuse a title longer than 120 characters,
counted as `char`s after trimming: exit 2, a stderr line
`--title is too long: <n> characters, the limit is 120`, and no change to the
store (the check runs before the store is opened). Exactly 120 is accepted.
The limit is one constant, `MAX_TITLE_CHARS`.

It is a rule for new input. The store parser does not apply it: a store that
already holds a longer title still opens, passes `check --closure` as before,
and is written back with that title unchanged by commands that set no title.

## Stated limits

The caller scan is a text match, not a call graph.

- An import, a re-export, a type annotation, a comment or a string that names
  the identifier counts as a reference.
- An unrelated identifier with the same name anywhere under `--callers`
  counts as a reference. Short or common names (`check`, `validate`) are
  therefore almost always `referenced`.
- `referenced` does not mean "reachable from an entry point". The scan can
  show that a caller is missing. It cannot show that the rule is enforced on a
  real path: a helper that is called only by another unused helper is
  `referenced`.
- A symbol used only through a name the scan cannot see (reflection, a string
  key, generated code under a skipped directory) is `unreferenced`.
- Code in a language whose extension is not in the list above is not read.
- `#[cfg(test)]` is recognized only in `.rs` files and only as "from here to
  the end of the file". Non-test code after an inline test module is treated
  as test code.

## Alternatives considered

- **Reachability from a declared entry point** (the issue's first idea, an
  `enforced-by` link). It needs a call graph per language. ADR-0001 rules out
  `syn`, `tree-sitter` and every other parser dependency, and a hand-written
  call graph for several languages is out of proportion. Left for a
  follow-up: an `enforced-by` field in the store and declared entry points.
- **Always on.** It would change the output of every existing run and need a
  directory to scan. The flag keeps runs without it byte-identical.
- **A new `ClosureStatus` variant.** The oracle is a pure function over the
  store; the scan reads files. Same reasoning as `stale-lineage` in ADR-0004.
- **Reject long titles when a store is parsed.** It would make existing
  stores unreadable. A warning for long titles already in a store is left for
  a follow-up.

## Consequences

- A product can add `--callers src` to its strict closure gate and gets a
  failure for a rule that only its test calls.
- The check has false negatives by design (see the limits). It is a cheap
  first signal, not a proof of enforcement.
- The closure JSON has two more keys, only with the flag.
- New titles are at most 120 characters.

## References

- Issue #103.
- ADR-0001 (zero external dependencies), ADR-0004 (strict closure, span
  states, claim coverage).
- `docs/reference/cli.md`, section "`check --closure` flags";
  `docs/drift-format.md`, section "Closure JSON output".
