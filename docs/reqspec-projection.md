---
id: reqspec-projection
title: "ReqSpec projection — raki ingest --emit-reqspec"
status: stable
updated: 2026-06-22
tags: [reference, reqspec, ingest, projection, cli]
---

# ReqSpec projection — `raki ingest --emit-reqspec`

The `raki ingest --emit-reqspec <path>` command compiles the ingest report (the formal-doc graph discovered under a requirements root) into a single ReqSpec source file. This document describes the projection's wire shape, its current walking-skeleton limitations, the stability tier for each emitted field, and how `raki check` / `raki conflicts` interact with it.

The compiler lives in `crates/hueraki-ingest/src/lib.rs::render_reqspec_projection`. The output is consumed by `hueraki_spec::parse_reqspec`.

## Wire shape

The projection is one ReqSpec module whose name is fixed:

```
module requirements_root_metadata
```

It then emits, in this order:

1. **People** — one `person <alias> { email = "..."; display_name = "..." }` block per resolved alignment-table owner; plus a synthetic `person unresolved { email = "unresolved@local.invalid"; ... }` fallback whenever any discovered doc has an unresolved or missing owner. Aliases are derived from the `@handle` form (lowercased, `@` stripped).
2. **Priorities** — four fixed priority declarations: `P0 = 0`, `P1 = 1`, `P2 = 2`, `P3 = 3`.
3. **Sources** — one `source <slug> = markdown("<rel-path>") lines 1..<line-count>` declaration per discovered doc (REQ / DEC / DES / RES). The path is rendered relative to the ingest root with forward-slash normalization. The line range spans the whole file.
4. **Claims** — one block per non-RES doc:
   - REQ → `requirement <slug>` block, `priority` mapped from the doc's source `priority: high|medium|low` field through the alignment-table `[priority_map]`, defaulting to `P3` when unmapped or missing.
   - DEC → `policy <slug>` block, `priority` defaults to `P3` (DECs have no source priority).
   - DES → `requirement <slug>` block, `priority` defaults to `P3` (DES has no source priority).
   - RES → **no claim block** — RES contributes only a source declaration.
   Each claim block carries a single `must solver_readiness == "complete"|"incomplete"` assertion on a `doc.<slug>` subject. The readiness value comes from the `solver_readiness` classifier (see "AC8 classifier" below).

The first line of the projection is a ReqSpec comment naming the projection as Wave 2 walking-skeleton:

```
# raki ingest --emit-reqspec output: Wave 2 walking-skeleton (per-doc grain, solver-tautological by construction; see docs/reqspec-projection.md).
```

Lines starting with `#` are stripped by `hueraki_spec::parse_reqspec` before tokenization, so the comment round-trips cleanly through parse-validate.

## Walking-skeleton limitations (Wave 2 grain)

The Wave 2 projection is a walking skeleton: it makes the end-to-end pipeline (ingest → projection → parse-validate → solver) run, but it intentionally trades richness for shipability. Operators reading the projection or downstream solver output must understand these limits.

### Claim grain (Wave 13: per-AC + per-doc fallback)

Wave 13 lifted the projection from Wave-2 per-doc grain to per-AC grain for docs that carry list-shaped acceptance criteria. The full grain rules, Tier classification, and solver semantics live in `## Solver claim grain` below. The short summary: docs with `## Acceptance criteria` (or `## ACs`) emit one claim per AC item with `subject <doc-slug>-ac<n>` and `must requires == "<body>"`; docs without an AC section preserve the pre-Wave-13 per-doc shape (`subject doc.<slug>` + `must solver_readiness == ...`).

### Solver behavior (per-grain)

The Wave 2 solver-tautology rule ("`raki conflicts <projection>` always returns Sat") now holds ONLY for the per-doc fallback band. Per-AC blocks can disagree on a shared subject under cross-doc xref, in which case `hueraki_solver::solve_claims` emits `ConflictKind::DivergentRequirement` and `raki conflicts` exits 1. See `## Solver claim grain` § Solver semantics below for the iter1 exact-mismatch rule and the iter2 fuzzy-distance follow-on.

Operators **MUST NOT** interpret `Sat` against a fallback-only corpus as "the underlying corpus has no logical conflicts" — fallback claims cannot structurally disagree. Real cross-doc consistency surfacing requires per-AC blocks with shared subjects (the per-AC grain default for any doc with list-shaped ACs).

### DEC and DES priority floor

The REQ schema is the only formal-doc type that carries a `priority` frontmatter field. DEC and DES docs have no source priority, so the projection floors them to `P3`. Unmapped or unrecognized REQ priorities (anything outside the alignment-table `[priority_map]`) also fall to `P3` rather than emitting `P?`, which the spec parser would reject.

### Synthetic `person unresolved`

When a doc's owner handle does not resolve in the alignment-table `[owners.*]` directory — or is missing entirely — the projection routes the claim's owner to a synthetic `person unresolved { email = "unresolved@local.invalid" }` block. This keeps the projection self-consistent and parse-clean. A real production pipeline should be alerted by the presence of `unresolved` owners; the projection does not error on them.

### AC8 classifier (solver_readiness)

`solver_readiness` is set to `"complete"` for a doc iff its `## Acceptance criteria` section body contains at least one **list-shaped** line (GFM task-list bullet, plain bullet, or numbered marker) containing at least one of the testable-assertion markers:

- Operator keywords: `must`, `shall`, `exits`, `returns` with a space on both sides (or `must ` / `shall ` as the first word after the list marker), `MUST ` and `SHALL ` followed by a space; a keyword at the end of the item does not count
- Comparison operators: `<=`, `>=`, `==`, `!=` with a space on both sides; `≤`, `≥` anywhere
- Numeric thresholds: a number followed by one of `ms`, `µs`, `us`, `%`, `MB`, `GB`, `KB`, `TB`, `kB`, `bytes`, `rps`, `qps`, `req/s`, `req`

Otherwise `solver_readiness` is `"incomplete"`. Docs without an `## Acceptance criteria` section are `"incomplete"`. RES docs are not classified (no claim is emitted).

The list-shape gate (PM review fix-wave 2026-06-03, conf 81) requires the line to start — after leading whitespace — with one of `- [ ]`, `- [x]`, `- [X]`, `- `, `* `, or `<n>. `. Prose paragraphs that happen to contain `must` or `shall` no longer classify a doc as `complete`.

## Stability tiers

This projection's wire shape is governed by **DEC-RAKI-006** (the ReqSpec-projection compatibility decision). Fields are graded into tiers; Tier 1 fields are immutable across Wave 2 and may only change via a new DEC.

**Tier 1 (stable — operators may parse / regex against):**

- Module name: `requirements_root_metadata`
- Doc-id slug shape: lowercased doc id (`REQ-RAKI-001` → `req-raki-001`)
- Requirement / policy / source block keywords: `requirement`, `policy`, `source`, `person`, `priority`, `module`
- Owner alias / priority / source / subject / must field order inside a claim block (`owner`, `priority`, `source`, then `{ subject ...; must ... }`)
- Priority labels: `P0`, `P1`, `P2`, `P3` and their integer values
- Synthetic-owner alias: `unresolved`, email `unresolved@local.invalid`
- The `solver_readiness` property name and the two string values `"complete"` / `"incomplete"`

**Tier 2 (best-effort stable — may shift between waves with a changelog entry):**

- Section ordering (people → priorities → sources → claims). Within each section, ordering is the natural iteration order of the underlying `BTreeMap` (sorted by id).
- The leading walking-skeleton comment line wording.
- `markdown("<rel-path>") lines 1..<N>` source-declaration shape (per-doc line range bounded by file length).

**Not stable:**

- Internal slug aliases for `artifact_*` synthesized by `parse_reqspec` for source bindings.

## Solver claim grain

Wave 13 lifted the projection from per-doc grain to per-AC grain (resolving the deferred item `DEFER-RAKI-001-W13-AC-GRAIN`). The current shape mixes two grains, and operators / downstream consumers MUST treat each one according to its rules.

### Per-AC grain (default for docs carrying an `## Acceptance criteria` / `## ACs` section)

For every non-RES doc that carries at least one **list-shaped** item under its `## Acceptance criteria` (or `## ACs`) H2, the projection emits ONE claim block per AC item. The item's body — after stripping the list marker (`- [ ]` / `- [x]` / `- [X]` / `- ` / `* ` / `<n>. `; a `<n>) ` line is not an AC item) and any wrapped continuation lines — is folded into a single-line object string for the solver. Wrapped multi-line bullets are joined with a single space.

| Per-AC field | Wave 13 shape | Example |
|---|---|---|
| Block keyword | `requirement` for REQ/DES; `policy` for DEC | `requirement req-raki-001-ac4` |
| Claim slug / title | `<doc-slug>-ac<n>` (1-indexed) | `req-raki-001-ac4` |
| `subject` | `<doc-slug>-ac<n>` (same identifier, NOT prefixed with `doc.`) | `subject req-raki-001-ac4` |
| `source` | `<doc-slug>` (the parent doc's source — source declarations stay per-doc) | `source req-raki-001` |
| `must` line | `must requires == "<body>"` where `<body>` is the truncated, escaped AC text (≤ 120 Unicode scalar values, word-boundary smart-cut) | `must requires == "A metadata-level ReqSpec projection of the repository passes \`raki check\`."` |
| `owner` / `priority` | Copied from the parent doc onto every per-AC claim | `owner ad`, `priority P1` |

The `requires` value is escaped for the ReqSpec string literal: embedded `"` and `\` are backslash-escaped; embedded newlines / tabs / carriage returns are replaced with a space (the parser is line-oriented and a literal newline would break the assertion line).

### Per-doc fallback (docs without a list-shaped AC section)

When a doc has no `## Acceptance criteria` H2, OR its AC section contains only prose (no list markers), the projection preserves the pre-Wave-13 per-doc shape: ONE claim per doc with `subject doc.<slug>` and a single `must solver_readiness == "complete"|"incomplete"` assertion. The fallback path keeps DEC/DES docs without ACs — and any REQ that violates the AC8 list-shape contract — visible in the projection rather than silently dropping them.

| Per-doc fallback field | Shape |
|---|---|
| Block keyword | `requirement` for REQ/DES; `policy` for DEC |
| Claim slug / title | `<doc-slug>` |
| `subject` | `doc.<doc-slug>` (note the `doc.` prefix — distinct from the per-AC subject shape) |
| `source` | `<doc-slug>` |
| `must` line | `must solver_readiness == "complete"|"incomplete"` |

RES docs continue to be source-only — they emit a `source <slug>` declaration but no claim, regardless of whether they carry an AC section.

### Solver semantics under per-AC grain

The per-AC `subject <doc-slug>-ac<n>` identifier is stable: if two ACs across different REQs claim the SAME subject (e.g. cross-doc xref reuse of `req-raki-001-ac3` by REQ-RAKI-007) and their `requires` object strings disagree under exact-match, `hueraki_solver::solve_claims` emits a `ConflictKind::DivergentRequirement`. This is the structural conflict-detection path the per-doc grain made impossible. iter1 is strict (exact mismatch on the escaped object string); iter2 may switch to a fuzzy distance gate (e.g. Levenshtein > 30%) once the projection accumulates real cross-doc subject collisions and the false-positive rate on near-paraphrase reuse becomes measurable.

The solver's `domains_overlap` check intentionally **skips the profile gate** for `requires` assertions (both sides). Without this carve-out, the `semantic_profile` helper — which inspects a `TextIntent` assertion's property + value + condition haystack for substring tags like `api.` / `design_ui.` / `lineage.` / `security.` / `accessibility.` — would land two divergent-body claims on different profiles and silently mask the conflict. Subject + property identity is the load-bearing overlap rule for per-AC blocks; the haystack-tagging behavior remains intact for non-`requires` assertion profiles (Tier 2 stability — the carve-out is `requires`-property-scoped only).

Per-doc fallback claims remain solver-tautological: each pins a unique `doc.<slug>` subject and asserts only on `solver_readiness`, so two fallback claims structurally cannot disagree. The corpus-wide `--solve` exit-code path therefore reports conflicts ONLY when the per-AC blocks disagree on a shared subject — the fallback band is always satisfiable. (The Wave 2 "always Sat" statement above is now grain-conditional: it holds for fallback-only corpora; per-AC corpora may surface conflicts.)

### Tier classification (DEC-RAKI-006)

The per-AC and fallback grains evolve the Wave 2 stability tiers. Downstream consumers (a downstream port-checklist tool, a CI gate, owner-inbox routers, raki drift --gate) MUST treat each per-grain element according to the tier below.

**Tier 1** (load-bearing — consumers MAY rely on byte stability):

- Per-AC claim slug shape: `<doc-slug>-ac<n>` with 1-indexed integer `<n>`.
- Per-AC `subject` identifier matches the claim slug (bare; NO `doc.` prefix).
- Per-AC `must` property name: `requires`.
- Per-doc fallback claim slug shape: `<doc-slug>`.
- Per-doc fallback `subject` identifier shape: `doc.<doc-slug>` (with the `doc.` prefix).
- Per-doc fallback `must` property name: `solver_readiness` and its two literal values `"complete"` / `"incomplete"` (Wave 2 freeze unchanged).
- RES is source-only (no claim block) regardless of grain.

**Tier 2** (best-effort stable — may shift with a changelog entry):

- Per-AC truncation policy: 120-Unicode-scalar cap with word-boundary smart-cut. The cap value MAY rise to 200 in a future wave if cross-doc consumers demand more body context; consumers MUST NOT assume an exact-byte truncation length.
- Per-AC `requires` value escape rules: `\"` for `"`, `\\` for `\`, whitespace folding for newlines/tabs/CR. The escape set is additive — future characters may be escaped without a wire break.
- AC marker variant set recognized by per-AC extraction (`- [ ]` / `- [x]` / `- [X]` / `- ` / `* ` / `<n>. `; a `<n>) ` line is not an AC item). Adding a new marker form (e.g. `+` bullet) is Tier 2 additive.
- Per-AC ordering inside a doc is 1-indexed in the order ACs appear in the source body. ACs are NOT alphabetized.

**Tier 3** (operator-readable prose — no stability):

- The leading `# raki ingest --emit-reqspec output: Wave 13 per-AC grain ...` comment line wording.
- The `requires` value's truncated AC body itself — the underlying AC text is operator-authored and may be rewritten between cycles.

### Migration note for pre-Wave-13 consumers

Consumers that hardcoded `c.title == "<doc-slug>"` against REQ docs with AC sections will see those claims renamed to `<doc-slug>-ac1`..`<doc-slug>-acN`. The doc-aggregate query becomes `c.title.starts_with("<doc-slug>")` (plus a hyphen guard if the consumer needs to distinguish `req-raki-100` from `req-raki-1000-acN`). The per-doc fallback path preserves the old slug shape for docs without ACs — consumers that operate on DEC/DES-without-ACs continue to find their claims at `<doc-slug>` unchanged.

## What `raki check` and `raki conflicts` validate

- `raki check <projection>` runs `parse_reqspec` only. It exercises the syntactic / schema contract: module declared, every alias resolves, every priority defined, every source bound, every claim well-formed. It does NOT invoke the solver. A failing `check` means the projection is malformed (an ingest-side bug); a passing `check` means the projection is shape-correct.
- `raki conflicts <projection>` invokes the SAT/SMT backend on the parsed claim graph. For the Wave 2 walking-skeleton projection, the solver will return `Sat` deterministically (see "Solver tautology" above). This is structurally correct for the wave grain; do not treat it as evidence of corpus consistency.

A passing pipeline therefore proves only that the ingest compiler emits a valid ReqSpec module from the discovered corpus. Drift between the corpus and downstream consumers is detected by other gates (`raki drift`, `raki conflicts`, the dedicated lineage and owner-inbox commands), not by `raki conflicts` over this projection.

## What `raki ingest --solve` does (REQ-RAKI-001 Wave 3 AC5)

`raki ingest --root <path> --solve` runs the same `hueraki_solver::solve_claims` over the projection produced for `--emit-reqspec`, but does it **in-memory** — no intermediate file is needed. The projection is built once and shared between `--solve` (parse + solver run) and `--emit-reqspec` (sink to disk) when both flags are set.

The CLI populates a new top-level `solver` section on the `IngestReport`:

- `total_claims` — the number of parsed claims fed to the solver (= REQ + DEC + DES per the per-doc grain; RES contributes only a source declaration).
- `conflicts` — operator-readable projections of `hueraki_core::Conflict`. Each entry carries `claim_id` (the first claim in the conflict, lowercased to match the projection slug shape), `kind` (Debug-rendered `ConflictKind` variant such as `HardContradiction`), and `summary` (the solver's `explanation` string).

Each detected conflict is **also** appended to the existing diagnostics vector as a `FindingKind::SolverConflict` `Severity::Warning` finding with the source doc's path (looked up via lowercased id). This means the existing presence-band exit code path is reused — `raki ingest --solve` exits 1 when any conflict is detected, the same way it exits 1 when any schema/link diagnostic is present.

### Per the documented Wave 2 tautology, `--solve` returns 0 conflicts on a healthy corpus

The per-doc grain projection is solver-tautological by construction (see "Solver tautology" above). On a requirements corpus, `raki ingest --root ./requirements --solve --format table` reports a `solver: total=<n> conflicts=0` line. **AC5 is satisfied by the wiring** — operator can invoke the solver via the ingest CLI and receives a structured `solver` section in both table and JSON output — **not by the projection producing contradictions**. Genuine cross-doc conflict detection lands when `DEFER-RAKI-001-W13-AC-GRAIN` lifts the projection to per-AC grain (multiple claims sharing subjects tied to real entities those ACs constrain).

### JSON envelope contract

When `--solve` is set, the JSON envelope gains a top-level `solver` key, placed right after `diagnostics`; it is the last key only when none of the later optional keys `inbox`, `owner_aggregates`, `backlog`, `cache` or `readme_seeds` is set. When `--solve` is absent, the `solver` key is omitted entirely — the envelope is byte-identical to the pre-Wave-3 shape. This is Tier 2 additive per DEC-RAKI-006: consumers tolerate absence of the new key; the rest of the envelope is unchanged.

#### `solver` section field stability tiers

The `solver` section fields are governed by DEC-RAKI-006's tier vocabulary. Consumers — JSON envelope readers, owner-inbox routers, downstream port-checklist / CI-gate pipelines — MUST treat each field according to its tier:

- **`solver.total_claims`** — **Tier 1** (stable). Integer count of parsed claims fed to the solver. The field name and its presence (when `--solve` is set) are frozen across Wave 2+. Consumers may parse, sum, or threshold on this value.
- **`solver.conflicts[].claim_id`** — **Tier 1** (stable). Stringified identifier of the first claim in the conflict, matching the projection's claim slug shape (`claim_<lowercased-doc-id>` from `hueraki_spec::ClaimId::new`). Field name and slug shape are frozen; consumers may use this to grep back to the source doc once the `claim_` prefix is stripped.
- **`solver.conflicts[].kind`** — **Tier 2** (best-effort stable). Debug-rendered string of `hueraki_solver::ConflictKind` (e.g. `HardContradiction`, `SoftPolicyConflict`, `PriorityInversion`). The variant set may grow between waves with a changelog entry; consumers SHOULD treat unknown variants as "some conflict kind" rather than failing closed, and SHOULD NOT hardcode the full variant set without referencing the current DEC-RAKI-006 changelog.
- **`solver.conflicts[].summary`** — **Tier 3** (display-only). Human-readable explanation lifted from `Conflict::explanation`. Wording, punctuation, and content may change between releases without notice. Consumers MUST NOT parse this field for logic (no regex extraction, no substring matching for control flow); it exists solely to render in an operator UI / log line.

## What `raki ingest --inbox` does (REQ-RAKI-001 Wave 4 AC7)

`raki ingest --root <path> --inbox <email-or-handle>` filters the report to the findings whose `resolved_owner` matches the named owner. The flag is the operator-facing surface for the AC7 "owner inbox" contract: build the per-owner view of the corpus so each author sees their own homework without scanning the global report.

### Handle ↔ email symmetry

The `<email-or-handle>` token resolves via `<root>/raki/alignment.toml` `[owners.*]` directory in both directions, case-insensitively:

- Passing a `@handle` token (e.g. `--inbox @alice`) looks the handle up in the directory and yields the canonical email.
- Passing an email (e.g. `--inbox maintainer@example.invalid`) reverse-looks-up the directory values and yields the canonical handle.

`--inbox @alice` and `--inbox maintainer@example.invalid` produce byte-identical filtered output (same diagnostics, same `inbox` envelope). The resolver lives at `hueraki_ingest::resolve_inbox_token`.

When the token resolves to **no** known owner (operator typo, handle not in alignment.toml, unknown email), the CLI emits one stderr warning — `raki ingest: --inbox `<token>` not found in alignment.toml (no handle / email match); filtered diagnostics will be empty` — and proceeds with an empty inbox envelope. Presence-band exit code is then `0` (no diagnostics survived the filter). This is intentional — the operator asked for a person who isn't in the corpus; surfacing zero findings is the truthful answer, not an error condition.

### `is_owner_routed(FindingKind)` exclusion set

Not every finding belongs in a per-doc-owner inbox. `is_owner_routed(kind)` (in `hueraki_ingest::is_owner_routed`) is the single source of truth for which `FindingKind` values are owner-routed vs. operator/global-routed. The exclusion set (kinds that return `false`):

- **`ConfigReadError`** — `raki/alignment.toml` could-not-be-read. Routes to the operator/maintainer (the corpus-wide config IO failure has no per-doc author).
- **`NoncanonicalSkip`** — Info-only walker visibility for files matching the formal-doc id pattern but living outside the canonical ancestor convention. The finding's `file` is the ingest root, not any individual doc.
- **`WalkDepthExceeded`** — defensive guard for pathological directory depth, not a per-doc-author issue.
- **`BacklogAttention`** — a backlog item that needs attention; operator-routed, surfaced in the operator view rather than a per-doc owner's inbox.
- **`ReadmeReadError`** — a README that could not be read; operator-routed.

All other variants are owner-routed: `MissingFrontmatterField`, `MissingRequiredSection`, `BrokenLocalReference`, `BidirectionalLinkGap`, `UnresolvedOwner`, `InvalidPriority`, `DuplicateId`, `IndexDrift`, `SolverConflict`. SolverConflict findings are tagged with `resolved_owner` at finding-creation time (Wave 4 wires the CLI's doc-id → owner lookup into the conflict-emission loop, filling in the Wave 1 contract that Wave 3 left as `None`).

The exclusion set's slug list (`["backlog-attention", "config-read-error", "noncanonical-skip", "readme-read-error", "walk-depth-exceeded"]`, sorted) is surfaced in the inbox envelope's `kinds_filtered` field so operators can see at a glance which kinds the inbox view drops by construction.

### `--per-owner-aggregate` semantics

`--per-owner-aggregate` is the operator-facing "who has the most homework" view. It emits one row per resolved owner email, counting the owner-routed findings whose `resolved_owner` matches that email and grouping by `FindingKind::as_str` slug. The aggregate excludes non-owner-routed kinds (same `is_owner_routed` partition as `--inbox`) and silently skips findings whose `resolved_owner` is `None` (no per-owner bucket to put them in — the diagnostics block's owner-grouped view already shows "(unresolved)" findings).

Combinable with `--inbox`: when both flags are set, the filter applies first, so the aggregate is restricted to the matched owner's single row. This is useful for `raki ingest --inbox @alice --per-owner-aggregate` "what does my homework look like by kind".

### What stays unchanged under `--inbox`

The filter is asymmetric on purpose — some sections carry corpus-wide signal that the operator still wants to see in the per-owner view:

| Section | Filtered under `--inbox`? | Why |
|---|---|---|
| `fatal` | no | operational error is corpus-global |
| `discovery` | no | corpus-wide health count (operator wants to see total) |
| `owners.directory` | **yes** | shows only the matched owner row |
| `owners.unresolved` | **yes** | cleared — the inbox view is owner-specific |
| `priorities.map` | no | priority labels are corpus-global |
| `priorities.rows` | no | corpus-wide rendering (priority is a property of the corpus, not the inbox) |
| `diagnostics` | **yes** | only owner-routed findings whose `resolved_owner` matches |
| `solver.total_claims` | no | corpus-wide structural count |
| `solver.conflicts` | **yes** | only conflicts whose first claim maps to a doc owned by the matched person |

### `inbox` JSON envelope (Tier 2 additive per DEC-RAKI-006)

When `--inbox` is set, the JSON envelope gains a top-level `inbox` key:

```json
"inbox": {
  "handle": "@alice",          // null when token was an email that couldn't reverse-resolve
  "email": "maintainer@example.invalid",
  "kinds_filtered": ["config-read-error", "noncanonical-skip", "walk-depth-exceeded"]
}
```

When `--inbox` is absent, the `inbox` key is omitted entirely — the envelope is byte-identical to the pre-Wave-4 shape. Tier 2 additive per DEC-RAKI-006: consumers tolerate absence of the new key. Field stability:

- **`inbox.handle`** — Tier 2. May be `null` if the operator passed an email that reverse-resolved to a known person whose handle is absent from the directory (defensive — shouldn't happen on normal alignment.toml, but the field is nullable so downstream consumers can rely on the type). Also `null` in the unresolved-token soft-miss shape (see `unresolved_token` below).
- **`inbox.email`** — Tier 1. The canonical email key used to filter `diagnostics` (case-insensitively against `resolved_owner`). In the unresolved-token soft-miss shape (see `unresolved_token` below) this field is the empty string `""` — the sentinel meaning "no canonical email; see `unresolved_token`". Consumers MUST treat empty string as "no email" and SHOULD pivot on `unresolved_token` for the diagnostic reason.
- **`inbox.kinds_filtered`** — Tier 2. The static slug list of kinds the `is_owner_routed` partition excludes. If a new `FindingKind` variant lands and is added to the exclusion set, this list will grow; consumers SHOULD treat it as informational.
- **`inbox.unresolved_token`** — Tier 2 (best-effort). Present (and only present) when the operator passed `--inbox <token>` but `<token>` did not resolve in `alignment.toml`. Carries the raw operator-provided token (e.g. `"@unknown"`). In this shape `handle == null`, `email == ""`, `diagnostics == []`, `owners.directory == {}`, `solver.conflicts == []`; consumers parse this field to distinguish "operator typo / unknown person" from "resolved owner with zero homework". Wave 4 review fix-wave (adversary conf 87 + PM conf 86 consensus): added because the prior shape emitted the raw token in `inbox.email`, violating the Tier 1 canonical-email contract.

Soft-miss example shape (`--inbox @unknown`):

```json
"inbox": {
  "handle": null,
  "email": "",
  "kinds_filtered": ["config-read-error", "noncanonical-skip", "walk-depth-exceeded"],
  "unresolved_token": "@unknown"
}
```

### `owner_aggregates` JSON envelope (Tier 2 additive)

When `--per-owner-aggregate` is set, the JSON envelope gains a top-level `owner_aggregates` key:

```json
"owner_aggregates": {
  "ad@example.invalid": {
    "total": 61,
    "by_kind": {
      "bidirectional-link-gap": 13,
      "broken-local-reference": 5,
      "missing-required-section": 43
    }
  },
  "maintainer@example.invalid": { "total": 184, "by_kind": { ... } }
}
```

Stability:

- **`owner_aggregates.<email>.total`** — Tier 1. Sum of owner-routed findings whose `resolved_owner == <email>`.
- **`owner_aggregates.<email>.by_kind.<slug>`** — Tier 1. Per-kind count. Slug shape matches `FindingKind::as_str`.

### Table-mode rendering

In `--format table` mode (default):

- `--inbox` appends an `Inbox for <handle> <<email>> (kinds_filtered: …)` block after the diagnostics section, re-rendering the filtered findings grouped by severity and kind with at-most-5 entries per kind plus a `(… N more findings of kind <kind>)` summary line. In the unresolved-token soft-miss shape (operator passed a token not in `alignment.toml`), the block instead shows `Inbox for <token> [UNRESOLVED — not in alignment.toml; 0 findings]` and the per-severity loop is skipped (Wave 4 review fix-wave, adversary conf 87 + PM conf 86 consensus).
- `--per-owner-aggregate` appends an `Owner aggregates:` block with one `<email>: N finding(s) (kind1=A kind2=B …)` row per owner.

Both blocks are emitted after the existing solver block; the existing report layout is unchanged.

## raki inbox dump — file-dump transport for AC7 owner routing

REQ-RAKI-001 Wave 11 adds `raki inbox dump --root <path> --to <dir> [--format md|json]`: a per-owner file-dump transport built on top of the Wave 4 `--inbox` filter and the `is_owner_routed` partition. Where `--inbox <email>` filters a single ingest report to one owner in the same invocation, `inbox dump --to <dir>` performs the same ingest then writes one Markdown (or JSON) file per resolved owner into the target directory — suitable for direct hand-off (file dump, no email/Slack transport; those are deferred per DEC-RAKI-007).

### CLI shape

```
raki inbox dump --root <path> --to <dir> [--format md|json]
```

- `--root <path>` (required) — same shape as `raki ingest --root`; a requirements-repo root.
- `--to <dir>` (required) — the destination directory. Created with `create_dir_all` if missing. If it exists, files are written into it; pre-existing same-named files are overwritten, but unrelated files survive untouched (so an operator may keep notes alongside).
- `--format md` (default) — one Markdown file per resolved owner.
- `--format json` — one single-line JSON file per resolved owner (newline-terminated, RFC-8259 escape via `hueraki_ingest::json_escape`).

Exit codes follow the same presence band as `raki ingest`:
- `0` — no diagnostics (only `index.md`/`index.json` emitted).
- `1` — diagnostics present (≥1 per-owner or `_operator` file emitted).
- `2` — `usage_error`: usage error (missing `--root` or `--to`, unknown flag, bad `--format` value).
- `2` — `io_error`: operational error (root missing/not-a-dir, IO failure creating or writing under `<to>`).

The command writes ONLY into `<dir>`; nothing outside is touched.

### Output directory layout

For a root with three resolved owners (two with findings, one with zero) and any non-owner-routed findings:

```
<dir>/
  index.md            always emitted (even on empty corpora)
  _operator.md        synthetic bucket — see below
  ad.md         resolved-owner bucket, slug = email local-part
  maintainer.md        resolved-owner bucket
```

Filenames are slugged from each owner's **email local-part** (the part before `@`), lowercased and kebab-cased to `[a-z0-9-]+`. This preserves the Wave 4 handle↔email symmetry: two operators who alias the same person via different handles still land in the same file (the email is the canonical key).

Owners listed in `alignment.toml` but carrying zero owner-routed findings are skipped — no empty file is created. The `index.md`/`index.json` header surfaces the skipped count so an operator sees who had zero homework without having to cross-reference the alignment file.

### The synthetic `_operator` bucket

Per the Wave 11 spec, two classes of findings would otherwise be silently dropped from a per-owner dump. Both are routed to a single synthetic `_operator.md` / `_operator.json` file (leading underscore sorts to the top of any normal `ls`):

- **Non-owner-routed findings** — `is_owner_routed(kind) == false`, i.e. `ConfigReadError`, `NoncanonicalSkip`, `WalkDepthExceeded`. These describe operator/maintainer-level corpus issues with no per-doc author. (Same partition the Wave 4 `--inbox` filter uses to suppress them from a per-owner view.)
- **Owner-routed findings whose `resolved_owner` is `None`** — e.g. an `UnresolvedOwner` finding for a doc whose `owner:` frontmatter handle doesn't appear in `alignment.toml`, or an `IndexDrift` finding for a product whose INDEX.md couldn't be resolved to a per-product maintainer. Without a routing target, dropping these would be silent data-loss; surfacing them in `_operator` makes the gap visible.

The `_operator` bucket's Markdown header reads `# Inbox — _operator (synthetic — non-owner-routed + unresolved findings)` so a human reader doesn't mistakenly look for a real person. The JSON variant carries `"email": ""` (sentinel — same convention as the Wave 4 inbox `unresolved_token` shape) and `"handle": null`.

### File format

#### Markdown variant (`--format md`)

Per-file structure:

```markdown
# Inbox — <handle> (<email>)

Generated: <YYYY-MM-DD>
Root: <root path>

## Summary

- Total findings: N
- By severity: error=A warning=B info=C
- By kind: <slug>=N <slug>=N …

## Findings

### error
- `<file>:<line>` — <kind> — <message>
- …

### warning
- …

### info
- …
```

Severity sections that are empty for a given owner are omitted (no `### error` heading if there are zero error-severity findings).

#### JSON variant (`--format json`)

One single-line newline-terminated envelope per file, matching the `raki ingest --format json` convention. Key order is fixed for byte-stability:

```json
{"email":"<email>","handle":"<handle>","slug":"<slug>","total":N,"by_severity":{"error":A,"warning":B,"info":C},"by_kind":{"<slug>":N,…},"generated":"<YYYY-MM-DD>","root":"<root>","findings":[{"file":"…","line":N,"severity":"…","kind":"…","message":"…"},…]}
```

#### Index file

The index file (`index.md` or `index.json`) is always emitted, even on an empty corpus. It lists every per-owner file with totals and surfaces the skipped-owner count.

Markdown variant: a table with `File | Owner | Email | Findings` columns plus a `Files: N (owners with 0 findings skipped: M)` header line.

JSON variant: `{"generated":"…","root":"…","skipped_empty":M,"files":[{"file":"…","slug":"…","handle":"…","email":"…","total":N},…]}`.

### Stability tiers per DEC-RAKI-006

Per the DEC-RAKI-006 wire-stability tiering:

**Tier 1** (load-bearing wire contracts — consumers MAY rely on byte stability):
- `<dir>/<slug>.<ext>` file naming rule (slug = email local-part, kebab-cased; extension matches `--format`).
- `<dir>/_operator.<ext>` synthetic bucket for the two drop-classes documented above.
- `<dir>/index.<ext>` always emitted, even on empty corpora.
- JSON keys: `email`, `handle`, `slug`, `total`, `by_severity`, `by_kind`, `findings[].file`, `findings[].line`, `findings[].kind`, `findings[].severity`, `findings[].message`. `index.<ext>` keys: `generated`, `root`, `skipped_empty`, `files[].file`, `files[].slug`.
- Markdown header line shape `# Inbox — <handle> (<email>)` and the `## Summary` / `## Findings` section anchors.
- Presence-band exit codes (`0`/`1`), `2` for an error.

**Tier 2** (additive — consumers MAY rely on field PRESENCE but not on absence of future fields):
- JSON `generated` / `root` fields (informational; date stamp granularity, not timestamp).
- Markdown `Generated:` / `Root:` header lines.
- Synthetic-bucket label suffix `(synthetic — non-owner-routed + unresolved findings)`.
- Index `skipped_empty` count.

**Tier 3** (operator-readable prose — no stability guarantee):
- The summary block's `By severity: error=A warning=B info=C` and `By kind: <list>` rendering.
- The Markdown findings-list bullet shape `` - `<file>:<line>` — <kind> — <message>``.

Adding a new owner-routed `FindingKind` automatically participates without a wire change (the slug appears in `by_kind` and in the per-finding `kind` field). Adding a new finding bucket (e.g. a future `_deferred` synthetic bucket) is a Tier 1 wire change and would require a DEC-RAKI bump.

### Future transports (deferred per DEC-RAKI-007)

`inbox dump --to <dir>` covers the file-dump transport. Other AC7 transport variants — Slack channel routing, email digest, GitHub issue creation — are captured per DEC-RAKI-007 strategic doc and are explicitly **out of scope** for Wave 11. The `inbox` subcommand tree (`raki help inbox`) is the extension point: future transports will land as additional `inbox <transport>` subcommands sharing the per-owner bucketing helper introduced here.

## `raki drift --from A --to B` — delta between two ingest outputs

REQ-RAKI-001 Wave 10 adds `raki drift --from <left.json> --to <right.json> [--format json|table]`: a structured delta detector consuming two `raki ingest --format json` snapshots. Where `raki ingest` produces a point-in-time view of a requirements root, `raki drift --from A --to B` computes per-doc added/removed/changed sets + diagnostic delta + per-owner inbox delta between two such snapshots. The output is the canonical surface for Wave 16's drift-on-PR CI gate and any regression-tracking workflow that wants to gate on "did this change introduce new findings".

### CLI shape

```
raki drift --from <left.json> --to <right.json> [--format json|table]
```

- `--from <left.json>` (required) — path to a `raki ingest --format json` snapshot.
- `--to <right.json>` (required) — path to a second `raki ingest --format json` snapshot.
- `--format table` (default) — human-readable summary with per-doc adds/removes/changes and per-owner inbox delta.
- `--format json` — single-line newline-terminated JSON envelope per the wire shape below.

Exit-band:
- `0` — no delta (snapshots identical).
- `1` — delta present (at least one doc added, removed, or changed; or at least one finding added or removed).
- `2` — `usage_error`: usage error (`--from` without `--to` or the reverse, an extra argument, unknown flag, bad `--format` value).
- `2` — `malformed_input`: jSON parse error in either input.
- `2` — `missing_input`: input file not found (`std::io::ErrorKind::NotFound` on either path).
- `2` — `io_error`: either input cannot be read for any other reason (an IO error other than not found).

The command is read-only — it does not write or mutate either snapshot file, nor any other path under the project. Wave 16 will wire it into a CI gate by comparing the snapshot of `origin/main` against the head of a PR branch.

### Discovery delta semantics

The `discovery` block carries the per-doc identity delta. The four fields:

- `discovery.added: ["<doc-id>", …]` — doc ids in right but not in left.
- `discovery.removed: ["<doc-id>", …]` — doc ids in left but not in right.
- `discovery.changed: ["<doc-id>", …]` — doc ids in **both** snapshots, where the per-doc diagnostic **set** differs. Set equality, not count equality: two findings with the same count but different identity are classified `changed`, not `unchanged`.
- `discovery.unchanged: N` — integer count of doc ids in both snapshots with identical diagnostic sets.

Doc identity is the `discovery.docs` array of the ingest envelope (Wave 10 additive — see "Ingest envelope Wave-10 addition" below). The per-doc bucketing for `changed` derives a doc id from each diagnostic's `file` path via `hueraki_ingest::doc_id_from_path` — findings whose path doesn't map to a formal-doc id (e.g. `ConfigReadError` on a missing `alignment.toml`) bucket under `__unattached__` and participate in the corpus-wide diagnostic delta only.

### Diagnostic delta semantics

The `diagnostics` block carries the corpus-wide finding delta, matched by the **tuple** `(kind, file, line, message)`:

- `diagnostics.added: [<finding>, …]` — findings in right not in left.
- `diagnostics.removed: [<finding>, …]` — findings in left not in right.
- `diagnostics.summary: {"added": N, "removed": M, "net": N-M}` — the scalar counts and the signed net change.

`severity` and `resolved_owner` are carried on each finding object but are **not** part of the match key — a finding that "moves owners" (alignment.toml change) without changing kind/file/line/message is identical for diff purposes. The match also distinguishes `line: null` from `line: 0` (per the JSON null-vs-zero rule documented in the ingest envelope contract).

### Owner inbox delta semantics

The optional `inbox_delta` block carries per-`resolved_owner` finding counts derived from `diagnostics.added` + `diagnostics.removed`:

- `inbox_delta.by_owner["<email>"] = {"added": N, "removed": M, "net": N-M}` — keys sorted by email (BTreeMap iteration).

`inbox_delta` is emitted when **either** snapshot carries at least one diagnostic with non-null `resolved_owner`. The OR-presence predicate (rather than AND) means a partial-resolution snapshot pair (e.g. left has owners, right doesn't) still gets a delta block — the alternative would silently suppress the most operator-relevant case (a fix-wave that resolved a previously-unrouted owner).

### JSON envelope (DEC-RAKI-006 Tier classification)

Single-line newline-terminated envelope. Top-level keys (frozen — Tier 1):

```json
{"left":"<left-path>","right":"<right-path>","discovery":{"added":[…],"removed":[…],"changed":[…],"unchanged":N},"diagnostics":{"added":[…],"removed":[…],"summary":{"added":N,"removed":M,"net":N-M}},"inbox_delta":{"by_owner":{"<email>":{"added":N,"removed":M,"net":N-M}}}}
```

Tier classification per DEC-RAKI-006:

- **Tier 1** (frozen — consumers MAY rely on byte stability):
  - Top-level keys `left`, `right`, `discovery`, `diagnostics`.
  - `discovery.added`/`removed`/`changed` array shape (lists of doc-id strings).
  - `discovery.unchanged` integer.
  - `diagnostics.added`/`removed` array shape (per-finding objects with `file`, `line`, `severity`, `kind`, `message`, `resolved_owner` — same per-finding shape as the ingest `diagnostics[]` envelope, inheriting its Tier 1 freezing per DEC-RAKI-006).
  - `diagnostics.summary` field name + integer + signed-integer types.
  - Exit-band `0`/`1`/`2`.

- **Tier 2** (additive — consumers tolerate absence + future fields):
  - `inbox_delta` top-level key + `inbox_delta.by_owner` shape (omitted entirely when no snapshot carries owner data; consumers MUST treat absence as "no owner info to report" rather than as a failure).
  - `left` / `right` are Tier 2 in their content (path strings — not load-bearing, informational only); the keys themselves are Tier 1.

- **Tier 3** (operator-readable prose — no stability):
  - The `--format table` rendering: the `raki drift\n  left:  …\n  right: …\n\nDiscovery: …\n  + …\n  - …\n  ~ …\n\nDiagnostics: …\n  + […]:…\n  - […]:…` shape is human-facing only; consumers MUST parse `--format json` and NOT screen-scrape the table.

### Ingest envelope Wave-10 addition

`raki drift --from A --to B` requires the ingest envelope to carry per-doc identity for clean docs (DEC/RES/DES docs with no findings would otherwise be invisible to a diff — the pre-Wave-10 envelope had only counts in `discovery` and per-finding file paths in `diagnostics`). Wave 10 adds one new field:

- `discovery.docs: ["<doc-id>", …]` — alphabetized (BTreeMap key order) list of every discovered formal-doc id (`REQ-*`, `DEC-*`, `RES-*`, `DES-*`).

Per DEC-RAKI-006 this is **Tier 2 additive**: the field is always emitted (even on an empty corpus, as `"docs":[]`), but consumers tolerate its absence on pre-Wave-10 snapshots. Mixing a pre-Wave-10 snapshot with a Wave-10 snapshot is operator error — the diff will treat all docs as added or removed in whichever direction is missing the field; we do not try to repair the mismatch.

### Symmetry property

For any two snapshots `L` and `R`, the diff is **symmetric** in the sense that `raki drift --from L --to R` and `raki drift --from R --to L` produce mirrored outputs:

- `discovery.added(L,R) == discovery.removed(R,L)` and vice versa.
- `discovery.changed(L,R) == discovery.changed(R,L)` (the changed set is identity-symmetric).
- `discovery.unchanged(L,R) == discovery.unchanged(R,L)`.
- `diagnostics.added(L,R) == diagnostics.removed(R,L)` and vice versa.
- `diagnostics.summary.net(L,R) == -diagnostics.summary.net(R,L)`.
- `inbox_delta.by_owner[email].net(L,R) == -inbox_delta.by_owner[email].net(R,L)`.

The symmetry property is load-bearing for Wave 16's drift-on-PR gate: an operator who wires `raki drift --from main.json --to pr.json` and `raki drift --from pr.json --to main.json` MUST see consistent verdicts (the deltas invert; the exit code stays `1` either way when there's any delta).

### Use cases

- **Regression tracking.** Snapshot ingest after each release; diff successive snapshots to track which docs gained/lost which findings. Useful for spotting "fixed in code, didn't re-snapshot" stale-DEFER patterns.
- **Drift-on-PR CI gate (Wave 16).** Snapshot `origin/main`'s requirements root, snapshot the PR-branch's requirements root, diff. Fail the PR if `diagnostics.summary.added > threshold` or if any `discovery.removed` doc id was previously approved. Surface `inbox_delta.by_owner` in the PR comment so the right person gets a ping.
- **Cycle-end audit.** After a discovery-cycle drops new REQs into a product directory, diff "before cycle" vs "after cycle" snapshots to enumerate every emergent doc + every new finding for the cycle writeback.

### What `raki drift --from A --to B` does NOT compare

The diff is scoped to the per-doc identity + per-finding identity. It explicitly does NOT compare:

- `owners.directory` content (an alignment.toml edit is corpus-wide metadata; the per-finding `resolved_owner` delta covers what the operator needs).
- `priorities.rows` content (priorities are a Wave 1 health view, not a regression-tracking surface).
- `solver.conflicts` content (solver runs are gated by `--solve`; comparing solver runs across snapshots is a Wave 17+ concern).
- `inbox` / `owner_aggregates` content (these are CLI-set sections, not part of the structural ingest).

If a downstream consumer needs delta on any of those surfaces, the right path is a new subcommand (e.g. `raki priorities-diff`) rather than extending `raki drift --from A --to B` past its frozen Tier 1 keys.

## `raki drift --from A --to B --gate` — CI gate for drift regression

REQ-RAKI-001 Wave 16 adds `raki drift --from <left.json> --to <right.json> --gate [--threshold strict|relaxed] [--format table|json]`: a thin policy layer over `raki drift --from A --to B`'s delta that turns a structured comparison into a gate-style pass/fail verdict. Where `raki drift --from A --to B` answers "what changed?", `raki drift --gate` answers "is this PR a regression?" — the second question CI workflows need to enforce. The command is the canonical surface for the Wave 16 drift-on-PR workflow at [`.github/workflows/raki-drift.yml.example`](../.github/workflows/raki-drift.yml.example).

### Use case (drift-on-PR)

The Wave 16 motivating use case is the GitHub Actions gate template shipped at `.github/workflows/raki-drift.yml.example` (intentionally `.example` so adopters opt in by renaming). On every PR targeting `main`:

1. Resolve the `git merge-base` between `origin/main` and the PR head (NOT `origin/main` itself — outdated PRs would diff against a moving target).
2. Build `raki` from the PR-head source tree.
3. Snapshot the merge-base requirements root → `/tmp/base.json`.
4. Snapshot the PR head requirements root → `/tmp/head.json`.
5. `raki drift --from /tmp/base.json --to /tmp/head.json --gate` — exit 0 passes the gate, exit 1 fails it.

The template is suitable for **any repo that has a `requirements/` directory ingestible by `raki`** — a requirements repo is the obvious adopter, but any sibling code repo that ingests an attached requirements tree can wire the same workflow with `REQUIREMENTS_ROOT` pointing at the right path. Its own repos can opt in by renaming `.yml.example` → `.yml` and tuning the `REQUIREMENTS_ROOT` env var to match the in-repo layout.

### CLI shape

```
raki drift --from <left.json> --to <right.json> --gate [--threshold strict|relaxed] [--format table|json]
```

- `--from <left.json>` (required) — path to a `raki ingest --format json` snapshot of the base ref. Status is sourced from this side.
- `--to <right.json>` (required) — path to a second snapshot (the PR head).
- `--threshold strict` (default) — fails on any new `severity=error` finding OR any removed doc whose `left.discovery.doc_statuses[id]` is `approved` or `done`.
- `--threshold relaxed` — fails on any new `severity=error` finding only. Allows removal of any-status docs.
- `--format table` (default) — human-readable summary listing triggering evidence (new error findings + locked-doc removals).
- `--format json` — single-line JSON envelope (machine-readable; consumed by the PR-comment bot in the Wave 16 workflow template).

Exit-band:

- `0` — clean (no drift regression detected).
- `1` — regression detected (at least one of the threshold rules tripped).
- `2` — `usage_error`: usage error (`--from` without `--to` or the reverse, an extra argument, unknown flag, bad `--threshold` or `--format` value, `--threshold` without `--gate`).
- `2` — `malformed_input`: jSON parse error in either input snapshot.
- `2` — `missing_input`: input file not found.
- `2` — `io_error`: either input snapshot cannot be read for any other reason (an IO error other than not found).

The `malformed_input` / `missing_input` classes match `raki drift --from A --to B` byte-for-byte so adopters can reuse one shell error matrix for both commands.

### Threshold semantics

`strict` is the default because it's the conservative choice for any repo whose `requirements/` tree contains a meaningful number of `approved` or `done` docs — silently dropping an approved REQ from a PR is almost certainly a bug, not a deliberate cleanup. `relaxed` exists for early-stage repos whose doc statuses are still churning (every REQ is `draft` or `proposed`); operators can opt in via `--threshold relaxed` once they've measured the false-positive rate of strict and decided to trade signal for cycle-time.

| Rule | strict | relaxed |
| --- | --- | --- |
| `diagnostics.added` has any `severity == "error"` | trips | trips |
| `discovery.removed` includes a doc whose left status was `approved` | trips | allowed |
| `discovery.removed` includes a doc whose left status was `done` | trips | allowed |
| `discovery.removed` includes a doc whose left status was `draft`/`proposed`/`accepted`/… | allowed | allowed |
| `discovery.removed` includes a doc whose status is `unknown` (graceful degrade) | allowed | allowed |
| `diagnostics.added` has only `severity == "warning"` or `info` | allowed | allowed |
| `discovery.added` (new docs introduced) | allowed | allowed |
| `discovery.changed` (per-doc diagnostic set changed) | allowed | allowed |

The asymmetry — strict treats `approved`/`done` as locked, every other status as fluid — comes from the convention in `requirements/conventions/doc-conventions.md`: `approved` and `done` are the two "this is a deliverable contract" states; everything else is in-flight. Adopters whose doc-status vocabulary differs (`accepted` for DECs is intentionally distinct in convention, and `accepted` is treated as fluid by `drift --gate` because a DEC can move from `accepted` back to `superseded`) can either align with the convention or build a custom gate by parsing the `--format json` output and applying their own policy.

### Status-aware logic: how `discovery.removed` items map to source documents

The status check is sourced from the LEFT snapshot's `discovery.doc_statuses` field (the doc is gone from the right snapshot — its status only exists on the left side). The map is Wave 16 additive on the ingest envelope; the field's wire shape is:

```json
"doc_statuses": {"REQ-RAKI-001": "approved", "DEC-RAKI-005": "accepted", "DES-RAKI-002": "draft"}
```

- **Keys** match `discovery.docs` exactly (every emitted doc has a status entry).
- **Values** are lowercased frontmatter `status:` scalars, or `"unknown"` when the frontmatter was missing/unparseable on the source side.
- **Pre-Wave-16 snapshots** lack the `doc_statuses` field entirely; `parse_ingest_snapshot` tolerates absence (the map stays empty) and `drift --gate`'s strict threshold treats every removed doc as having `"unknown"` status. This is the **graceful-degrade rule**: the gate refuses to false-positive-block a PR whose base ref pre-dates Wave 16, since it cannot verify the status of removed docs from a no-statuses envelope. Operators who care about catching approved-doc removal against a pre-Wave-16 base ref must re-snapshot the base ref with a current `raki` binary before running the gate.

The status comparison is case-insensitive on the lowercased values (matching the wire contract). `render_report_json` normalizes to lowercase on emission so consumers don't have to.

### Example workflow

The shipped template at [`.github/workflows/raki-drift.yml.example`](../.github/workflows/raki-drift.yml.example) is the canonical example. Adoption steps:

1. Rename the file to drop `.example` — `mv .github/workflows/raki-drift.yml.example .github/workflows/raki-drift.yml`.
2. Set `REQUIREMENTS_ROOT` in the workflow env to match your repo's layout (`.` for the requirements repo itself; the relative path for sibling code repos).
3. Set `THRESHOLD` to `relaxed` if you're in an early-stage repo where doc statuses are still churning.
4. Wire the deferred "Post drift comment" step to your PR-comment bot of choice (the workflow leaves the `--format json` envelope at `/tmp/drift.json`).

The workflow guards itself with a `paths:` filter (only triggers on PRs that touch `requirements/**` or `**.md`) so code-only PRs don't consume CI minutes on a no-op gate.

### DEC-RAKI-006 Tier classification of `drift --gate` output

- **Tier 1** (frozen — consumers MAY rely on byte stability):
  - Top-level JSON keys `left`, `right`, `threshold`, `regression`.
  - `new_error_findings` array shape (per-finding objects with `file`, `line`, `severity`, `kind`, `message`, `resolved_owner` — same per-finding shape as the ingest `diagnostics[]` envelope).
  - `removed_locked_docs` array shape (objects with `id` and `status`).
  - Exit-band `0`/`1`/`2`.
  - `--threshold strict` as the default semantic (changing the default to `relaxed` would silently weaken every adopting CI gate).

- **Tier 2** (additive — consumers tolerate absence + future fields):
  - The `discovery.doc_statuses` ingest-envelope field that `drift --gate` depends on (always emitted by Wave 16+ ingest, tolerated as absent on pre-Wave-16 snapshots per the graceful-degrade rule above).
  - Future per-finding fields beyond the current shape (e.g. a per-finding `confidence` if the ingest envelope ever grows one).
  - `--format table` rendering (rendered for operators; consumers MUST parse `--format json` and not screen-scrape the table).

- **Tier 3** (operator-readable prose — no stability):
  - The exact phrasing of the table-mode header (`raki drift --gate\n  left:  …\n  right: …\n  threshold: …`) and the body lines (`DRIFT REGRESSION DETECTED`, `New error findings (N):`, `Removed approved/done docs (N):`). Adopters MUST NOT regex-match these strings — they may be reworded for clarity without breaking the Tier 1 JSON contract.
  - Error-message phrasing on stderr (`raki drift: …`).

The Tier classification ensures the Wave 16 CI gate can be wired into adopter automation today without locking the prose-side surfaces.

## `raki supersede` — mechanical doc-type-preserving refactor

Wave 29 lands `raki supersede <old-id> <new-id> [--root <path>] [--dry-run] [--format json|table] [--expect-hash <V>]` — the automation of the `requirements/conventions/doc-conventions.md` §"Document type changes" pattern. The command marks the old doc `status: superseded` + `superseded_by: <new-id>`, then forwards every bidirectional frontmatter link that referenced `<old-id>` over to `<new-id>` in a single all-or-nothing pass across the corpus.

### CLI shape

```sh
raki supersede <old-id> <new-id> \
    [--root <path>] \
    [--dry-run] \
    [--format json|table]
```

| Flag         | Default | Meaning                                                                       |
|--------------|---------|-------------------------------------------------------------------------------|
| `--root`     | `.`     | Corpus root to walk (same semantics as `raki ingest --root`).                 |
| `--dry-run`  | (off)   | Compute and print the edit plan; do NOT write.                                |
| `--format`   | `table` | `table` for an operator-readable summary, `json` for a stable envelope.       |

### What gets edited automatically (frontmatter forwarding)

Only the old doc and every doc whose frontmatter directly references the old id are rewritten. The exact set depends on the old doc's type:

- **Always**, on the old doc itself: `status: superseded` and `superseded_by: <new-id>`.
- **Old doc is REQ:**
  - REQs' `derives_from`, `enables` list entries pointing at the old id.
  - DECs' `affects` list entries pointing at the old id.
  - RESs' `informs_requirements` list entries pointing at the old id.
  - DESs' `for_req` list entries pointing at the old id.
- **Old doc is DEC:**
  - REQs' `decisions` list entries pointing at the old id.
  - RESs' `informs_decisions` list entries pointing at the old id.
  - Other DECs' scalar `supersedes: <old-id>` field (scalar, not list).
- **Old doc is RES:**
  - REQs' `research` list entries pointing at the old id.
- **Old doc is DES:**
  - REQs' `design` list entries pointing at the old id.

The mutation is performed on the **raw file text** (line-targeted via the ingest frontmatter parser, but never round-tripped through it) so unrelated fields, comments, ordering, indentation, and trailing-newline shape are byte-stable.

### What gets reported but NOT edited (body references)

Every doc in the corpus is scanned for the literal substring `[<old-id>](` in its Markdown body (after the closing `---`). Each occurrence is emitted in the plan as a "Body references requiring manual review" entry, but the file is **not** mutated.

This follows `requirements/conventions/doc-conventions.md` §"Slug changes": when a doc's id moves, body prose that links to the old slug may legitimately need to either (a) update to the new doc, OR (b) be replaced by a different sentence about the supersession itself, OR (c) be left alone (historical context). The decision is the author's, not the tool's. `raki supersede` surfaces the candidates and stops.

### `--dry-run` usage

Operators MUST review the plan before applying a supersession to a populated corpus:

```sh
raki supersede REQ-FOO-001 REQ-FOO-002 --root requirements --dry-run
# Inspect the printed edit list + body-ref list.
raki supersede REQ-FOO-001 REQ-FOO-002 --root requirements
# Apply.
```

The `--dry-run` output is byte-identical (modulo the leading `raki supersede (dry-run)` banner vs. `raki supersede`) to the apply-mode output, so the same diff can be eyeball-confirmed before commit.

### Compatibility validation

Before any IO, `raki supersede` enforces:

1. **Doc-type-prefix match.** `REQ-X-N → REQ-X-M` is legal; `REQ-X-N → DEC-X-M` exits 2 with a doc-type-mismatch error. Supersession preserves the kind of node in the requirement graph; cross-type promotions are a separate edit operation outside this command's scope.
2. **Scope match.** `REQ-APEX-N → REQ-APEX-M` is legal; `REQ-APEX-N → REQ-VIBE-M` exits 2 with a scope-mismatch error. Cross-product moves require human review of every consumer; this command refuses to automate them.

### Atomicity

`raki supersede` is all-or-nothing (ADR-0012, issue #121). A run that is not `--dry-run` holds the lock file `<root>/.raki-supersede.lock` from before it reads the corpus; a second run on the same root exits 2 (`busy`) at once.

1. **Phase A — in-memory plan.** All new file texts are computed without touching disk. Validation errors here exit 2. `--expect-hash <V>` is compared with the version of the plan; another version exits 2 (`hash_mismatch`).
2. **Phase B — temp files, backups, journal.** For every document `<name>.md` of the plan the new text is written to `<name>.raki-supersede.tmp` and the current bytes to `<name>.raki-supersede.bak`; then `<root>/.raki-supersede.journal` lists the documents. The original files are not touched in this phase.
3. **Phase C — rename `.tmp → final`.** Each temp file is renamed over its document, the journal is marked `committed`, and the backups and the journal are removed.

When a write or a rename fails, every document is put back from its backup, byte for byte, the temp files, backups and journal are removed, and the command exits 2 (`io_error`); stderr says that nothing was changed. A run that was killed leaves the journal: the next `raki supersede` on that root restores the documents from the backups (or, if every document was already in place, removes the backups) before it does anything else. See `docs/reference/cli.md` §"Store lock and versions".

### Exit codes

| Code | Meaning                                                                                          |
|------|--------------------------------------------------------------------------------------------------|
| 0    | Success — at least one file rewritten (or, in `--dry-run`, at least one edit candidate emitted). |
| 1    | Nothing to do — old doc is already `status: superseded` pointing at the right new id AND no forwarding candidates remain. Re-runs against a fully-applied supersession are idempotent. |
| 2    | Usage error, validation failure (id format, doc-type or scope mismatch, id not resolving in the corpus). |
| 2    | `io_error`: iO failure. Every document is as it was before the command.                                      |
| 2    | `busy`: the root is locked by a running `raki supersede`. Nothing was changed.                           |
| 2    | `hash_mismatch`: `--expect-hash` named another version than the plan has. Nothing was changed.                 |

### JSON envelope

`--format json` emits a single-line JSON envelope on stdout. Tier 1 fields (stable byte shape):

```json
{
  "old": "REQ-FOO-001",
  "new": "REQ-FOO-002",
  "dry_run": true,
  "edits": [
    {
      "file": "/abs/path/to/REQ-FOO-001-old.md",
      "line_edits": [
        {"line": 4, "key": "status", "summary": "status: approved -> superseded"},
        {"line": 2, "key": "superseded_by", "summary": "superseded_by: (inserted) -> REQ-FOO-002"}
      ]
    }
  ],
  "body_refs": [
    {"file": "/abs/path/to/DEC-FOO-001.md", "line": 18}
  ],
  "version": "5be0864a07ad03d3"
}
```

Adopters MAY rely on the top-level keys `old`, `new`, `dry_run`, `edits`, `body_refs`, `version` (ADR-0012: the content hash over the files the plan edits, for `--expect-hash`); per-entry fields `file`, `line`, `key`, `summary`. The `summary` text itself is Tier 3 (operator-readable, may be reworded).

### What `raki supersede` does NOT do

- It does NOT edit Markdown body links (per doc-conventions §Slug changes — see above).
- It does NOT rename files. The old doc keeps its `*.md` filename; only the frontmatter changes.
- It does NOT verify that the new doc is "ready" to absorb the old's consumers — `raki ingest` is the next step, and any remaining gaps surface as ordinary bidirectional-link diagnostics.
- It does NOT push or commit. The corpus is left in a clean working-tree state for the operator to review with `git diff`.

## `raki backlog` — alignment checks

Wave 30 adds `raki backlog [--root <path>] [--stale-days <N>] [--severity error|warning|info|all] [--format json|table]` — a backlog-hygiene + alignment-check subcommand surfacing the requirements that need attention. The eight checks implement the "Alignment checks Claude Code can run on demand" list from the maintainers' corpus authoring rules as a single tool-callable surface.

### CLI shape

```
raki backlog [--root <path>] [--stale-days <N>] [--severity error|warning|info|all] [--format json|table]
```

- `--root <path>` — corpus root (default `.`)
- `--stale-days <N>` — staleness cutoff for Check 4 (default `90`)
- `--severity error|warning|info|all` — minimum severity to include in the rendered output AND the exit-code gate (default `all`)
- `--format json|table` — output format (default `table`)

Exit codes (presence band on backlog findings only):

| Code | Meaning |
|------|---------|
| `0` | No backlog findings at or above `--severity` |
| `1` | ≥1 backlog finding at or above `--severity` |
| `2` | Usage error (`usage_error`) |
| `2` | `io_error`: operational error (root missing / not-a-dir / IO) |

Pre-existing `raki ingest` diagnostics (broken refs, missing sections, etc.) do NOT influence the `raki backlog` exit code — the command is a backlog-specific surface and the gate is scoped to backlog hygiene only.

### The eight checks

| # | Slug | Severity | What it fires on | Fix guidance |
|---|------|----------|------------------|--------------|
| 1 | `approved-no-outcome` | error | REQ with `status: approved` or `done` whose `outcome:` is empty, missing, `null`, or a placeholder (`TBD`/`unknown`/`n/a`/`na`/`null`/`todo`/`?`). | Fill in `outcome:` with the measurable success criterion. |
| 2 | `missing-acceptance-criteria` | warning | REQ with no `## Acceptance criteria` section, or the section body is structurally empty (no non-blank content lines between the heading and the next H2). DES is exempt — `DES_REQUIRED_SECTIONS` already emits a `MissingRequiredSection` finding, so a DES backlog check would double-report. | Add testable list-shaped criteria so `raki ingest --solve`'s AC8 classifier marks the doc `complete`. |
| 3 | `missing-demo-plan` | info | REQ with no `## Demo plan` section. DES is exempt (it carries an `Artifact` section instead). | Add a short demo script that exercises the AC so the operator can verify end-to-end. |
| 4 | `stale-proposed` | warning | REQ with `status: proposed` whose `updated:` (or `created:`/`date:` fallback) is older than `--stale-days`. | Re-validate the proposal — promote to `accepted`/`approved`, archive as `withdrawn`, or refresh `updated:` with a status note. |
| 5 | `vague-audience` | warning | REQ whose `audience:` list contains a bare generic token (`user`, `users`, `developer`, `developers`, `someone`, `anyone`, `everyone`, `team`, `teams`, `engineer`, `engineers`) with no qualifier. A composed token (`api-consumer`, `requirements-author`, `project-coding-agent`) does NOT trip the check. | Replace with the specific role the REQ serves. |
| 6 | `dec-empty-affects` | warning | DEC with `affects: []`. | Per `conventions/doc-conventions.md`, a DEC that affects nothing should be inlined into the doc that needs the decision or deleted. |
| 7 | `xprod-without-products` | warning | `REQ-XPROD-*` doc with an empty or missing `products:` list. | Enumerate every affected product so cross-product impact is auditable from the frontmatter. |
| 8 | `orphan-doc` | info | Doc that is not referenced by any other doc's linking fields (`derives_from`, `enables`, `decisions`, `affects`, `research`, `design`, `informed_by`, `informs`, `supersedes`, `products`, `superseded_by`, `for_req`) AND whose own outbound linking fields are all empty. | Wire it into the corpus (add `derives_from:` / `decisions:` / `enables:` / `affects:` as appropriate) or supersede/retire it. |

Each finding lands in two places:

1. **`report.diagnostics`** as a `FindingKind::BacklogAttention` finding (severity matches the table above). Backlog findings are **operator-routed** (`is_owner_routed` returns `false`) — backlog hygiene is corpus-wide triage, not per-author actionable inbox, so `raki ingest --inbox @ad` will not surface them. The synthetic `_operator.md` bucket from `raki inbox dump` does pick them up.
2. **`report.backlog.checks`** keyed by the check slug, value is the sorted, deduplicated list of doc-ids that tripped the check. Empty buckets are emitted for every canonical slug so the JSON envelope shape is stable across runs.

### `--stale-days` semantics

The stale check parses the doc's freshness date by trying `updated:`, then `created:`, then `date:` (DEC docs). Days are computed from `YYYY-MM-DD` via Howard Hinnant's `days_from_civil` — exact, zero external deps. A doc trips Check 4 iff `(today_days - doc_freshness_days) > stale_cutoff_days`. Docs whose date fails to parse silently fall through to the "not stale" branch — the existing `MissingFrontmatterField`/schema diagnostics surface the format issue separately, so backlog does not double-report.

### Backlog envelope (DEC-RAKI-006 Tier 2 additive)

`raki backlog` re-uses the `raki ingest` JSON envelope and adds one new top-level key, `backlog`:

```json
{
  "fatal": null,
  "discovery": { … },
  "owners": { … },
  "priorities": { … },
  "diagnostics": [
    {
      "file": "/abs/path/to/REQ-X-001-foo.md",
      "line": null,
      "severity": "warning",
      "kind": "backlog-attention",
      "message": "missing-acceptance-criteria: `REQ-X-001` has no `## Acceptance criteria` section …",
      "resolved_owner": null
    }
  ],
  "backlog": {
    "stale_cutoff_days": 90,
    "checks": {
      "approved-no-outcome": [],
      "dec-empty-affects": [],
      "missing-acceptance-criteria": ["REQ-X-001", "REQ-Y-002"],
      "missing-demo-plan": ["REQ-X-001"],
      "orphan-doc": ["RES-Z-003"],
      "stale-proposed": [],
      "vague-audience": [],
      "xprod-without-products": []
    },
    "summary": {
      "total": 4,
      "error": 0,
      "warning": 3,
      "info": 1
    }
  }
}
```

Per DEC-RAKI-006 Tier 2 additivity: the `backlog` key is omitted from the JSON envelope when the report was not produced through `raki backlog` (e.g. a plain `raki ingest --format json` run). Consumers tolerate absence — there is no Tier 1 contract forcing `backlog` to be present.

Sub-keys:

- `stale_cutoff_days` (Tier 1) — echo of the `--stale-days` argument. Self-describing so an auditor sees both the threshold and the trip-set without parsing args.
- `checks` (Tier 1) — `BTreeMap<check_slug, Vec<doc_id>>`. Every canonical slug is present even when empty so consumer code can drive UI off key-presence. Doc-id lists are sorted alphabetically.
- `summary` (Tier 1) — per-severity tallies. `total == error + warning + info`. The total counts diagnostic findings (one finding per doc-per-check), not unique docs — a doc that trips three checks contributes three to `total`.

The `--severity` filter applies to BOTH the table view and the JSON envelope (`backlog.checks` buckets whose canonical severity falls below the floor are emitted empty; `backlog.summary` is recomputed from the post-filter findings; `diagnostics` entries of kind `backlog-attention` below the floor are dropped — but non-backlog `diagnostics` entries are untouched).

### Use cases

- **Ops triage** — `raki backlog --root . --severity error` in a daily cron. Fails (exit 1) only when an approved REQ ships without a real outcome. Catches the "shipped without sharpening the success bar" pattern.
- **Periodic hygiene** — `raki backlog --root . --stale-days 60 --format json | jq '.backlog.checks'` for a quarterly cleanup pass. Reveals stale-proposed REQs that have drifted out of operator focus.
- **Pre-quarter review** — `raki backlog --root . --severity warning --format table` as a pre-planning checklist. Surfaces the actionable backlog (missing AC, vague audience, empty affects) without info-level noise.

### What `raki backlog` does NOT do

- It does NOT edit any frontmatter. Output is read-only.
- It does NOT block on broken refs or missing sections — those are `raki ingest` diagnostics. A doc with broken links can still pass `raki backlog --severity error`.
- It does NOT route findings to per-author inboxes. Backlog is corpus-wide; `raki inbox dump` lands backlog findings in `_operator.md`.
- It does NOT verify that the eight checks are exhaustive. The list mirrors the maintainers' corpus authoring rules as of Wave 30; new checks ship in additive waves under the same `backlog` envelope shape.

## `raki ingest --cached` — per-doc parse cache

### Why

The Wave 1 ingest walker invokes `parse_document` on every formal doc on every run — frontmatter parse + section detection + per-doc diagnostic computation. On the requirements corpus (~few-hundred docs) this is still sub-second, but it scales linearly with doc count, and repeated runs amplify the cost across an editing session. Wave 12 adds an opt-out per-doc parse cache keyed on the `(mtime, len, FNV-1a64 hash)` triple so a clean `raki ingest` between unrelated edits is HIT-only.

The cache is a **performance optimization, never an authority** — every failure mode (missing file, corrupt JSON, version mismatch, write failure) silently degrades to "fresh parse, write new cache on save". The presence-band exit code (0 clean / 1 diagnostics / ≥2 operational) is unchanged regardless of cache hits, misses, or write outcome.

### Flags

| Flag | Default | Effect |
|---|---|---|
| `--cached` | ON | Per-doc parse cache active. Load before walk, save after. |
| `--no-cache` | — | Disable cache entirely. Calls the legacy `ingest_requirements_root` entry point — pre-Wave-12 byte-identical behavior. |
| `--cache-dir <path>` | `<root>/.raki/cache/` | Override the cache directory. Useful for CI / shared-mount setups where the workspace is ephemeral. The cache filename inside the directory is always `ingest-v1.json`. |

`--cached` and `--no-cache` are mutually overriding — the last one wins (consistent with the existing `--format` last-wins pattern). A single `raki ingest --root <path>` with no cache flag uses the cache by default.

### On-disk shape

The cache lives at `<root>/.raki/cache/ingest-v1.json` (or `<override>/ingest-v1.json` with `--cache-dir`). It's a single JSON envelope:

```json
{
  "version": 1,
  "entries": {
    "/abs/path/to/REQ-FOO-001-bar.md": {
      "mtime": 1717428000,
      "len": 612,
      "hash": "a1b2c3d4e5f60718",
      "parsed": { /* ParsedDoc — path, doc_type, frontmatter, sections, local_links */ }
    }
  }
}
```

- `version` is `CACHE_VERSION` (currently `1`). A bump invalidates every prior cache file via `parse_cache_json`'s `VersionMismatch` branch — the loader silently returns an empty cache and the next save stamps the current version.
- `mtime` is seconds since the Unix epoch as `i64` (tolerates pre-epoch clocks without panic).
- `len` is the file's byte length.
- `hash` is the FNV-1a64 hex string — byte-identical to the existing `fnv1a64_hex` recipe in `crates/hueraki-cli/src/main.rs` so future cross-tool dedup can compare values.

The directory name `.raki/` mirrors the existing `raki/` *config* directory (for `alignment.toml`) but lives under a dotfile prefix for *state* artefacts. The walker's existing skip-list already excludes `.hueraki/`; `.raki/` is now in the same conceptual bucket — an operator can gitignore `.raki/` to keep all raki-internal mutable state out of source control with one rule.

### HIT / MISS / DELETE semantics

For each candidate formal doc visited by the walker (one with a `looks_like_formal_doc` stem):

1. Stat the file. Compute `mtime` (seconds) and `len`.
2. Read the bytes. Compute the FNV-1a64 hash.
3. Look up the absolute path in `cache.entries`:
   - **HIT** — `mtime`, `len`, AND `hash` all match the cached entry. Reuse the cached `ParsedDoc` directly; skip `parse_document`. `stats.hits += 1`.
   - **MISS** — any field differs, or the path is absent. Run `parse_document` on the just-read bytes; insert or refresh the cache entry. `stats.misses += 1`.
4. After the walk, every cache entry whose path was NOT touched during the walk is **stale** (file moved, renamed, removed, or no longer matches formal-doc rules) and is dropped before save. `stats.deletes += N`.

The hash is a paranoid verifier against same-size in-place edits that preserve mtime — rare but real in editor "save-without-touch" tooling (some IDEs touch then revert atomically). Reading the file once and using the bytes for both hash + `parse_document` (on MISS) keeps the I/O cost identical to the non-cached walk; only the parse work is saved.

### Report integration

The ingest report gains an optional `cache` section, populated only when `--cached` is active. The JSON envelope emits:

```json
"cache": {"hits": 412, "misses": 3, "deletes": 1, "version": 1}
```

The table renderer emits:

```
Cache: 412 hit, 3 miss, 1 delete (version 1)
```

When `--no-cache` is set (or the library is invoked via the legacy `ingest_requirements_root`), `report.cache` is `None` and both renderers omit the key/section — additive-only schema change.

### Failure modes (all soft)

| Condition | Behavior |
|---|---|
| Cache file does not exist | Empty cache loaded; all docs miss; cache written on first run. |
| Cache file is unreadable (permission denied, etc.) | Empty cache loaded; same as missing-file path. |
| Cache file is malformed JSON | Empty cache loaded; stderr is silent (the rendered report's `misses` count is the operator's signal). |
| Cache file has a wrong `version` | Empty cache loaded; the next save stamps the current version. |
| `save_cache` write fails | One-line stderr warning; presence-band exit code unchanged. Next run re-parses all docs. |

The library crate (`hueraki-ingest`) performs **no cache I/O**. `ingest_requirements_root_with_options` mutates the in-memory `IngestCache` passed via `IngestOptions::cache`; load + save are CLI concerns (`hueraki_ingest::load_cache` + `hueraki_ingest::save_cache` are pub helpers but they live in the library only for the test-fixture path — the CLI calls them directly).

### Composing with other flags

- `raki ingest --cached --emit-reqspec foo.reqspec` — works as expected; the projection is built from the (HIT or MISS) `ParsedDoc` values without distinction.
- `raki ingest --cached --solve` — same; solver runs against the in-memory projection regardless of cache provenance.
- `raki ingest --cached --inbox @ad` — same; inbox filter runs after the report is assembled, independent of cache state.

## `raki ingest --include-readmes` — README-driven discovery extension

### Why

The Wave 1 discovery pass (AC1) finds every formal `REQ/DEC/RES/DES` document under `<root>/<product>/{requirements,decisions,research,design}/`. That's the corpus side. But each product's `README.md` typically carries a **capability surface** — `## Installation`, `## Usage`, `## API`, `## Architecture` — that the formal-doc corpus does not represent. A portfolio-level overview of "what capabilities does each product expose?" wants those H2 headings as anchors.

Wave 14 adds an opt-in second pass: `--include-readmes` extends the walk to top-level `<root>/<product>/README.md` files and emits each H2 heading as a synthetic claim seed. **Default OFF preserves AC1 byte-identical envelope** — the existing 500+ tests, snapshot consumers, and `raki drift --from A --to B` / `raki drift --gate` baselines see no change unless the operator explicitly opts in.

### Scope (deliberately narrow)

- **README.md ONLY.** Not `README.markdown`, not `README.rst`, not `README` without an extension. The cross-product convention is `README.md`.
- **Top-level product directory ONLY.** `<root>/apex/README.md` ✓; `<root>/apex/requirements/README.md` ✗. The extension is a portfolio overview surface, not a recursive `README` scrape.
- **H2 (`## …`) ONLY.** Not H1 (the product name is uninformative), not H3 (too fine-grained), not list items, not body prose. H2 is the coarse capability anchor most modern READMEs use.
- **Product-shape filter.** A top-level directory is considered a "product" iff it contains at least one of `requirements/`, `decisions/`, `research/`, or `design/` (the same canonical-ancestor folders that AC1 uses). Random top-level directories with READMEs (e.g. `archive/`, `docs/`) are skipped.
- **UTF-8 only.** A README that fails `std::fs::read_to_string` (invalid UTF-8, permission denied, IO error) emits one `Severity::Info` `ReadmeReadError` finding and is skipped. The seed extension never panics.

### Synthetic seed shape

Each matched H2 heading becomes one `ReadmeSeed`:

```rust
pub struct ReadmeSeed {
    pub path: PathBuf,    // absolute path to <root>/<product>/README.md
    pub product: String,  // e.g. "apex", "vibe", "raki"
    pub heading: String,  // H2 text, trimmed (no leading "## ", no trailing newline)
    pub hash8: String,    // 8-hex-char FNV-1a64 of `heading`
}
```

Seeds are stored in `IngestReport::readme_seeds: BTreeMap<String, ReadmeSeed>` keyed by canonical id:

```
README-<PRODUCT_UPPER>-<HASH8>
```

- `<PRODUCT_UPPER>` is the product directory name uppercased; `-` in the product name is replaced with `_` to keep the id-segment regex clean.
- `<HASH8>` is the first 8 lowercase-hex digits of the FNV-1a 64-bit hash of the trimmed H2 text. Two READMEs sharing identical H2 text produce the same `<HASH8>` — the product segment keeps them distinct in the seed id. Same heading + same product → same id, run after run, machine after machine.
- Collision tolerance: 32 bits of hash space is comfortable at the portfolio grain (tens of products × ~10-20 H2 each). The `DocType::Readme` variant exists alongside `Req/Dec/Res/Des` for callers iterating a `ReadmeSeed`'s implied doc-type axis.

### DocType::Readme — Tier 2 additive

`DocType::Readme` is added per **DEC-RAKI-006 Tier 2** (additive enum variant; consumers tolerate the new value via a default arm). The variant exists for the seed shape, but **synthetic seeds are NOT inserted into `report.docs`** — they live in the parallel `report.readme_seeds` field. The formal-doc passes (priority compile, owner resolve, AC6 schema + link diagnostics, INDEX drift, backlog hygiene) iterate `report.docs` and therefore never see the new variant in practice. Sites that exhaustively match on `DocType` carry a `DocType::Readme => no_op` arm; the variant is unreachable in those paths.

### Discovery counts

When `--include-readmes` is active, three new counts appear inside `discovery`:

- `discovery.readmes_visited` — number of `<root>/<product>/README.md` files the pass opened and read successfully. Read errors do NOT count here.
- `discovery.readme_seeds` — total synthetic seeds emitted (sum of H2 headings across all visited READMEs). Mirrors `report.readme_seeds.len()`.
- `discovery.readme` — per-type count (parallel to `discovery.req/dec/res/des`). Equal to `discovery.readme_seeds`.

`discovery.total` stays the formal-doc count — Readme seeds do NOT bump it. This is the core "preserves AC1" contract.

### JSON envelope

When `--include-readmes` is OFF (default), the envelope is byte-identical to the pre-Wave-14 shape. When ON, two additions appear:

```json
{
  "discovery": {
    "total": 12,                  /* formal-doc count — unchanged */
    "req": 8, "dec": 2, "res": 1, "des": 1,
    "files_visited": 14,
    "noncanonical_skipped": 0,
    "readmes_visited": 3,         /* NEW (Wave 14) */
    "readme_seeds": 17,           /* NEW (Wave 14) */
    "readme": 17,                 /* NEW (Wave 14) */
    "docs": ["REQ-…", "DEC-…", …],
    "doc_statuses": {"REQ-…": "approved", …}
  },
  …,
  "readme_seeds": {               /* NEW (Wave 14) top-level key */
    "README-APEX-1a2b3c4d": {
      "path": "/abs/path/to/apex/README.md",
      "product": "apex",
      "heading": "Installation",
      "hash8": "1a2b3c4d"
    },
    …
  }
}
```

Both additions are **Tier 2 additive per DEC-RAKI-006**: pre-Wave-14 consumers tolerate the new keys (or simply ignore them); pre-Wave-14 envelopes never carried them. A consumer that wants forward-compatibility checks for key presence before reading.

### Table envelope

When ON, the discovery row gains a `readmes_visited:` continuation line directly below `noncanonical_skipped:`:

```
Discovery: 12 total (8 REQ, 2 DEC, 1 RES, 1 DES; visited 14 files)
  noncanonical_skipped: 0
  readmes_visited: 3 (17 seed(s); 17 README doc-type entries)
```

### Seeds do NOT trip diagnostics

By design, Readme seeds are **not** subject to:

- AC6 missing-frontmatter / missing-required-section / broken-reference checks (no frontmatter, no schema).
- Bidirectional-link gap checks (no `affects/decisions/derives_from` fields).
- INDEX drift checks (READMEs are not formal docs).
- Backlog hygiene (`approved-no-outcome`, `missing-acceptance-criteria`, `vague-audience`, etc.) — backlog operates on `report.docs`, not `report.readme_seeds`.

The only diagnostic kind a Readme seed can produce is `ReadmeReadError` (Severity::Info), emitted when a README's bytes can't be decoded as UTF-8 or the file is unreadable. `ReadmeReadError` is **operator-routed** (mirrors `ConfigReadError` semantically): the responsible party for a broken README is the product maintainer, not an individual doc author.

### Composing with other flags

- `raki ingest --include-readmes --cached` — fully compatible. The cache (`<root>/.raki/cache/ingest-v1.json`) stores only formal `ParsedDoc` entries; README seeds are re-derived on every run. README parsing is sub-millisecond per file, so re-deriving is cheaper than caching.
- `raki ingest --include-readmes --solve` — solver runs against the formal-doc projection only; Readme seeds do not appear in the ReqSpec projection (`render_reqspec_projection` carries a `DocType::Readme => no_op` arm for future extension).
- `raki ingest --include-readmes --inbox @ad` — inbox filter operates on `diagnostics` only; a `ReadmeReadError` finding never routes to `@ad` (operator-routed by `is_owner_routed`).
- `raki ingest --include-readmes --emit-reqspec out.reqspec` — projection emission is unchanged; Readme seeds are not yet emitted as ReqSpec source/claim blocks. Future extension may surface them as `source readme_<product>_<hash8> = markdown(...)` declarations.

### Use case: portfolio overview / capability map

The principal target: an operator wants a top-down "what capabilities does each product expose?" view across the workspace without authoring per-product capability docs. `raki ingest --root . --include-readmes --format json | jq '.readme_seeds | group_by(.product) | map({product: .[0].product, h2_count: length, headings: map(.heading)})'` produces a per-product H2 inventory in seconds.

Future direction (deferred): wire Readme seeds into `raki drift --from A --to B` so a removed `## API` H2 surfaces as a drift event. Today, `raki drift --from A --to B` compares only formal-doc ids and diagnostics; extending it to compare seed ids is a Tier 2 addition that does not break the existing diff envelope.

<!-- doc-verified: commit=598a6ef1 date=2026-06-22 anchors-checked=139 raki-ingest-exit=0 raki-backlog-findings=0 -->
