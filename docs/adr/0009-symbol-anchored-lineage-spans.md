---
id: "0009"
title: "Symbol-anchored lineage spans"
status: proposed
created: 2026-12-06
updated: 2026-12-06
deciders: ["HueRaki core team"]
supersedes: null
---

# ADR-0009: Symbol-anchored lineage spans

## Context

A lineage span is a file and a line range, `file:a-b`, with a digest of those
lines taken at attach time (DEC-RAKI-003 D3, DEC-RAKI-004 D3).
`raki check --closure --strict` (ADR-0004) fails an invariant when the digest
of the lines `a-b` is no longer the stored one.

A line range is a position, not a piece of code. Adding one line near the top
of a file moves every definition below it, so every span below it now covers
other text and is reported `changed`, although no linked code was edited.

Issue #101, from the second requirements-first product on raki: to keep
earlier spans fresh, every new rule was put in a new wrapper module instead of
the file it belongs in (six issues in a row did this). The tool was shaping
the code.

## Decision

### 1. A span can be anchored on a symbol

`raki lineage attach --invariant <id> --file <path> --symbol <sym> --by <email>`
**without `--lines`** stores a symbol-anchored span. Its lineage block carries
one more line, next to `file` and `symbol`:

```text
type: lineage
invariant-id: REQ-INV-001
file: src/approval.rs
line-start: 6
line-end: 11
symbol: may_approve
anchor: symbol
attributed-by: dev@example.com
date: 2026-12-06
evidence-digest: 0123456789abcdef
```

- The span is the **definition** of the symbol in the file. Its line range is
  looked up again every time the span is read. `line-start` and `line-end` in
  the block are the range found at attach time; they are a hint for a reader
  of the store and are not used by any check.
- `evidence-digest` is the digest of the lines of the definition at attach
  time, computed as for a line-range span.
- The attach is refused (exit 1, nothing written) when the symbol does not
  resolve to exactly one definition in the file, or the file is missing, not
  a regular file, unreadable or larger than 8 MiB. A line-range attach to a
  missing file is still allowed (DEC-RAKI-003 D5); a symbol-anchored one would
  have no range and no digest to check later.

### 2. Back-compat: no marker means a line range

- An attach with `--lines` (with or without `--symbol`) stores a line-range
  span exactly as before, with no `anchor` line, and is checked on its stored
  range. With `--lines`, `--symbol` stays a label (and the name the caller
  scan of ADR-0008 searches for).
- A block without an `anchor` line parses as a line-range span and is written
  back byte-identically. No existing store changes meaning or content.
- An `anchor` value other than `symbol` (a hand-edited store, or a store
  written by a later version) is kept as read and written back, with the same
  control-character stripping as every other field. The store still opens.
  Such a span is never `ok`: see the table below.

### 3. One rule for every reader

Every reader of a span's range first asks for the span's *effective* range
(`effective_span` in `crates/hueraki-cli/src/main.rs`): the stored range of a
line-range span, the resolved range of a symbol-anchored one. This covers the
span state of `raki check --closure [--strict]`, the `semantic-drift:`
advisory of `raki lineage`, `raki drift` and `raki check --closure --verbose`,
the `(stale: broken target)` annotation of `raki lineage`, the own-lines
exclusion of the `--callers` scan, and the `summary.spans` listing of
`raki lineage <spec> claim:<id>`.

| What happened to the file | State of a symbol-anchored span |
|---|---|
| Lines added or removed above the definition, other definitions edited | `ok`. The range moves, its text is the same. |
| The text of the definition changed (any line from the line of its name to its last line) | `changed`, and the `semantic-drift:` advisory is printed. |
| The symbol was renamed or deleted: no definition is found | `broken` |
| A second definition of the symbol appeared | `broken` |
| The lookup exceeds its scan limit (definitions that never close, repeated; see the work bound below) | `broken` |
| The file is missing, outside the allowed roots, not a regular file, larger than 8 MiB | `broken` |
| The block has `anchor: symbol` and no `symbol`, or an unknown `anchor` value | `broken` |

The four span state tokens of ADR-0004 are unchanged; no state is added.
Under `--strict` a `broken` span makes the invariant `stale-lineage` as
before, and for a span that is broken because of its anchor the reason says
why and names the symbol:
``0 span(s) changed, 0 out of range, 1 broken; cannot resolve symbol `may_approve` in `src/approval.rs`: no definition of it was found (...)``.
A `broken` span gives no `semantic-drift:` line (there is no range to
compare); `raki lineage` marks it `(stale: broken target)`.

In the closure JSON and in `summary.spans`, `line_start` and `line_end` of a
symbol-anchored span are the resolved range, and the stored range when the
symbol cannot be resolved. No key is added, removed or renamed.

### 4. Identity: file and symbol

- A symbol-anchored span is identified by invariant, file and symbol. Running
  the same attach again refreshes the one span in place: new range, new
  digest, attribution and date. That is how a `changed` span is confirmed
  after a deliberate edit. It never appends a second span.
- `raki lineage detach --invariant <id> --file <path> --symbol <sym>` without
  `--lines` removes the symbol-anchored span, wherever the symbol is now and
  also when it no longer resolves. Removing the last span demotes the
  invariant to `proposed`, as for a line-range detach.
- A symbol-anchored span and a line-range span are different spans even with
  the same file, lines and symbol. `detach --lines` never removes a
  symbol-anchored span, and `detach` without `--lines` never removes a
  line-range span.
- Without `--lines` and without `--symbol`, attach and detach exit 2 with the
  usage line, as before.

### 5. What a definition is

The lookup is a scanner in `hueraki-cli` (`resolve_symbol_range`), not a
parser: ADR-0001 rules out `syn` and `tree-sitter`.

1. The identifier searched for is the last segment of the symbol, by the rule
   of ADR-0008 (`crate::approval::may_approve` gives `may_approve`).
2. Comments and string literals are masked first, so a mention in them is
   never a definition.
3. An occurrence of the identifier as a whole word is a definition only when
   a definition keyword leads it. The language is picked by file extension:

   | Files | Definition forms |
   |---|---|
   | `.rs` | `fn`, `struct`, `enum`, `union`, `trait`, `mod`, `type`, `const`, `static` (also `static mut`). Not `impl`: a type has one `struct` and any number of `impl` blocks. |
   | `.ts`, `.tsx`, `.mts`, `.cts`, `.js`, `.jsx`, `.mjs`, `.cjs` | `function` (also `function*`), `class`, `interface`, `enum`, `namespace`, `type`, `const`, `let`, `var`, and a class method written `name(...) {` with only modifiers (`public`, `static`, `async`, ...) before the name. |
   | `.go` | `func` (also with a receiver), `type`, `const`, `var` |
   | `.py`, `.pyi` | `def`, `class` |
   | any other file | a brace-bodied `class`, `interface`, `enum`, `struct`, `trait`, `namespace`, `record`, `object`, `protocol`, `fn`, `func`, `fun`, `function` |

   A call, a `use` or `import`, a type position, a struct literal and a
   property access are not definitions.
4. The range starts at the line of the name. Attributes, decorators and doc
   comments above it are not part of the range. It ends at the line of the
   closing brace of the body, of the terminating `;`, or (Python) of the last
   line of the indented block. Braces, brackets and parentheses are counted
   on code only, so a body with nested blocks, or with a `}` in a string or a
   comment, ends where it ends. A `const`/`let`/`type` without `;` (TypeScript,
   JavaScript, Go) ends with the line that leaves no bracket and no operator
   open, unless the next line starts with an operator or `.`.
5. Exactly one definition must remain. When there are several and the symbol
   is written with a scope (`Gate::check`, `Gate.check`), only definitions
   inside a block whose header names that scope (`impl Gate`, `class Gate`)
   are kept, if there are any. Two or more left is "ambiguous", none is "not
   found"; both are refused at attach and `broken` at check.

The file is read whole for the lookup, at most 8 MiB (`MAX_TARGET_BYTES`), and
only after the confinement to the allowed roots that the other readers of a
stored `file` apply (RT-HUERAKI-1). It need not be valid UTF-8.

**Work bound (issue #108).** The lookup does O(file size) work for any
content. The mask (step 2), the search for the identifier, the scope filter
of step 5 (one pass for all definitions, each scope header looked at once)
and the line numbers of the result are single passes. Steps 3 and 4 start a
scan at each occurrence of the identifier, and a scan can run far: to the
closing brace, or to the end of the file when there is none. Every byte such
a scan looks at is charged to one allowance for the whole lookup
(`ScanWork`): 16 steps per byte of the file plus 65536. The mask reads text
twice in one case only, a JS/TS `/` in a regex position with no closing `/`
on its line; those reads are charged to the same allowance. When the allowance is used up the
lookup ends as "scan limit exceeded", a fourth outcome next to found, not
found and ambiguous. It is refused at attach with its own reason (`the scan
limit was exceeded: ...`) and is `broken` at check; no partial range is ever
used. Before the bound, a 1 MiB file of `fn a(){` lines made each of about
130000 scans run to the end of the file: `lineage attach` did not finish
within 20 seconds on it, and the readers of a stored span (`check --closure`,
`lineage`, `drift`) do the same lookup.

The allowance is counted, not timed: no thread and no clock is involved, so
the same file gives the same outcome on every machine. A source file scans
each definition once; only definitions of the same name nested inside each
other are scanned again, and 16 levels of that are within the allowance.

## Stated limits

- The scanner knows keywords, not grammar. Definitions it does not see:
  object-literal methods and class properties holding arrow functions,
  destructuring declarations, grouped Go declarations (`const ( ... )`),
  Python module-level assignments, C, C++ and Java functions (no leading
  keyword), macro-generated items. For those, attach with `--lines`.
- TypeScript overloads, a trait method and its implementations, and
  `#[cfg]`-alternative functions are several definitions of one name. Give a
  scope when one exists; otherwise attach with `--lines`.
- Regular-expression literals are masked in JS/TS files (`/}/g`: the opening
  `/` through the flags), like comments and strings, so a bracket, a quote, a
  backtick or a `;` in one is not read as code. Inside the literal a
  backslash escapes the next byte and a `/` in a character class `[...]` does
  not close it; a literal never runs past the end of its line. There is no
  parser to tell a regex from a division, so the previous code token decides:
  after an identifier, a number, a string, `)`, `]`, `}` or a postfix `++` /
  `--` the `/` is a division; after `<` it is a JSX closing tag; after
  anything else (the start of the file, an operator, an opening bracket, `,`,
  `;`, or a keyword such as `return`, `typeof`, `case`, `in`, `of`, `delete`,
  `void`, `throw`, `new`, `else`, `do`, `await`, `yield`) it opens a regex.
  The remaining limit is where that heuristic misjudges. A regex right after
  `)` or `}` (`if (x) /}/.test(s)`, a statement that starts with a regex
  after a block) is read as a division and its content as code. A division
  after a TypeScript non-null `!`, or one in JSX text after `>`, is read as a
  regex opener when another `/` follows on the same line. Either way the
  lookup can then find no definition, or a wrong end line, and a later edit
  outside a wrongly short range would go unseen. `--lines` avoids it.
  A span attached before regex literals were masked (issue #107) may hold
  the digest of a too-short range; it is reported `changed` once the full
  range resolves, and attaching it again refreshes it.
- An object type with braces in a `class ... extends Base<{...}>` clause or in
  a return type is handled for the common forms (followed by `>`, `|`, `&`,
  `[` or the body); other positions can end the range early.
- A definition whose braces do not balance in the file is not found. A file
  with so many of them that the scans exceed the work bound is reported as
  "scan limit exceeded" instead; a hand-written file that nests definitions
  of one name more than 16 deep could be refused the same way. `--lines`
  attaches such a file.
- The "ambiguous" reason lists the lines of the first ten definitions and
  counts the rest.
- The range does not include doc comments or attributes. A change to them
  alone is not reported.
- A symbol that is moved to another file is `broken`, not followed.
- Line-range spans keep the behaviour issue #101 describes. Existing spans
  are not converted; detach and attach by symbol to convert one.

## Consequences

- New code can go in the file it belongs in. Adding it does not stale the
  symbol-anchored spans already in that file.
- `check --closure` reads each symbol-anchored target twice (the lookup, then
  the digest of the range). Both reads are bounded.
- `hueraki-spec` gets `LineageAnchor`, the `anchor` field of `LineageEntry`
  and `Store::detach_symbol_anchored_lineage`. `hueraki-oracles` is unchanged:
  the oracle reads no file.
- Tests: `crates/hueraki-cli/tests/lineage_symbol_anchor.rs` and
  `crates/hueraki-cli/tests/lineage_symbol_regex.rs` (process tests), the
  `source_mask_*` unit tests,
  the `resolve_symbol_range_*` and `effective_span_*` unit tests in
  `hueraki-cli`, the `lineage_anchor_*` unit tests in `hueraki-spec`.

## Alternatives considered

- **A parser per language** (`syn`, `tree-sitter`). Exact, and ruled out by
  ADR-0001.
- **Follow the stored text** (search the file for the attached lines).
  Language-free, but it cannot tell a moved definition from a copy, and a
  real edit looks the same as a deletion.
- **Rewrite the stored line range on every check.** The checks would write to
  the store; `raki check` is read-only today.
- **Make every span with `--symbol` symbol-anchored.** It would change the
  meaning of spans already in stores, where `--symbol` is a free label next to
  a hand-picked range.
