# hueraki-cli changelog

## Unreleased

- **New ReqSpec grammar: `term`, `attr` and `enum` declarations (#217, ADR-0029).** A spec can declare a term
  (`term <Name> owner <person-alias> "<definition>"` with `attr <name> : <type>[ in <values>]` lines) and an
  enum (`enum <Name> = a, b, c`), usable as an attribute type. Under `forall v : T`, where the last segment of
  `T` is a term name, `v.<attr> == <value>` or `!= <value>` on an enum-typed attribute with a value outside the
  enum is a parse error with a did-you-mean hint (`shiped` suggests `shipped`).
  - `raki check` prints ` terms=<n> enums=<n>` at the end of the `ok:` line, and `--format json` has
    `summary.terms`, `summary.enums`, `summary.term_declarations` and `summary.enum_declarations`, only for a
    spec that declares a term or an enum.
  - A spec with no `term` and no `enum` parses, checks and solves as before. The solver, `raki vocab`, the
    name check of `propose` and the MCP tools do not read the declarations.
  - A repeated `term` or `enum` name is `duplicate <kind> "<Name>" (first at line N)`.
- **Changed solver results: a `may` assertion now conflicts with `must` and `must_not` (#215, ADR-0028).**
  Before, a `may` line took no part in conflict search, so `may x.y == 7` next to `must x.y == 30` on the
  same attribute passed `raki solve`, `conflicts`, `resolve` and `propose`. Now that pair is a conflict of kind
  `hard_contradiction` (explanation: "… requires x.y Equals 30, while … permits x.y Equals 7"), and so is
  `may x.y == 30` next to `must_not x.y == 30`, a `may` bound that an obligation rules out, and
  `may x.y contains V` next to `must_not x.y contains V`. The commands exit 1 where they exited 0, and
  `resolve` adjudicates the pair by priority or escalates it. A `may` against a `may` or a `should` is still
  never a conflict, and the `where` guard and attribute rules are unchanged.
  - There is no opt-out flag and no opt-in period: the rule is on for every spec.
  - A spec without a `may` line gives the same results and the same conflict ids as before.
  - To find affected claims: `grep -nE '^[[:space:]]*may[[:space:]]' <spec>` lists the `may` lines, then
    `raki conflicts <spec>` (or `--format json`) shows each new conflict; its explanation has the word
    `permits`. To keep a line as a wish that yields to the obligation, write `should` (a soft conflict); to
    drop it from solving, set `status waived` on the claim or remove the line.
- **Existing specs can become invalid: a repeated claim header line is now a parse error (#219).** A second
  `owner`, `priority`, `source` or `status` line in the header of one claim is refused, whatever the two values
  are. Before, the later line silently replaced the first. A spec that has such repeated lines is invalid as a
  whole, so every command that parses it fails until they are removed.
  - To find them: `raki check <spec>` prints every repeated line as
    `line M: duplicate <field> in claim header (first at line N)`.
  - To repair them: keep one line per field in each header. For `source`, keep the one that is the authority for
    the claim. The value in effect before was that of the last line.
- `raki --version` / `raki -V` now prints `raki <semver> [(<git-sha>)]` and exits 0 (#32).
- Fixed `cargo:rerun-if-changed` in `build.rs` to use `git rev-parse --git-path` for worktree-safe HEAD resolution and to also rerun on the resolved branch ref (#34).
- Refactored the `--version` / `-V` handler to a pure `format_version()` helper with inline `#[cfg(test)] mod version_tests` covering the tarball (empty-sha) branch (#34).
