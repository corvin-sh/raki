#![forbid(unsafe_code)]
//! `hueraki-ingest` — requirements-repo ingestion (REQ-RAKI-001 Wave 1).
//!
//! Implements the walking-skeleton Wave 1 of REQ-RAKI-001, covering AC1 +
//! AC2 + AC3 + AC6 from the spec (`./requirements/requirements/
//! REQ-RAKI-001-requirements-repo-ingestion.md`):
//!
//! * **AC1 — discovery.** Walks the directory tree and finds every formal
//!   `REQ|DEC|RES|DES` document. A "formal document" is one whose filename
//!   matches the canonical id pattern (see [`looks_like_formal_doc`]) AND
//!   lives under an ancestor folder named `requirements/`, `decisions/`,
//!   `research/`, or `design/` (the DES nesting `design/<slug>/DES-NNN.md`
//!   is detected via ancestor-match — flagged by the advisor as the
//!   single most likely under-count bug). Several path skips are applied
//!   (hidden worktrees, `.git`, `node_modules`, drafts marked
//!   `superseded-*`, etc., per the corpus authoring rules).
//!
//! * **AC2 — owner resolution.** Parses `raki/alignment.toml` (the spec
//!   variant: `[owners.<handle>]` sections + `key = "value"` pairs +
//!   a `[priority_map]` table). Builds a directory `@handle ->
//!   email`. Handles seen in document frontmatter that are not in the
//!   directory are reported separately (per spec AC2: "reports
//!   unresolved handles separately").
//!
//! * **AC3 — priority normalization.** Compiles each source priority
//!   string through `[priority_map]` (`high|medium|low ->
//!   P1|P2|P3` by default). The source value is preserved on every
//!   record and surfaced in diagnostics as "source: high → P1" (per
//!   the corpus authoring rule "report both the source priority
//!   and the compiled P-rank").
//!
//! * **AC6 — schema/link diagnostics.** For every formal document
//!   parsed, the crate emits findings for:
//!   - broken Markdown body refs to local `.md` files
//!     (`[text](./does-not-exist.md)` and `[text](../path.md)`);
//!   - missing required-section headings per the document type, per
//!     `requirements/conventions/doc-conventions.md`;
//!   - missing required frontmatter fields per doc type;
//!   - bidirectional-link gaps — e.g. `REQ.decisions: [DEC-X]` but
//!     `DEC-X.affects` does not include `REQ` (per the same
//!     conventions §"Bidirectional links");
//!   - **INDEX drift** (Sub-wave 2a — 5th subcategory): each product's
//!     `INDEX.md` is reconciled against the discovered corpus —
//!     missing entries, stale references, and status-summary count
//!     mismatches surface as `FindingKind::IndexDrift` warnings; a
//!     missing INDEX.md surfaces as one `Severity::Info` finding per
//!     product so the gap is visible.
//!
//! Wave 1 deliberately **does not** implement AC4 (ReqSpec projection),
//! AC5 (solver run), AC7 (owner inbox routing on findings), or AC8
//! (solver-incomplete marking). These are Wave 2 work items.
//! Sub-wave 2a (this commit) closes the AC6 4/5 → 5/5 gap (INDEX
//! drift) and adopts Path A for the drafts policy
//! (`DEFER-RAKI-001-W2-DRAFTS-POLICY`) — `drafts`, `req-candidates`,
//! and `cycles/<id>/drafts/` subtrees are skipped at the walker, not
//! counted as `noncanonical_skipped`.
//!
//! # Public entry point
//!
//! ```no_run
//! use std::path::Path;
//! use hueraki_ingest::ingest_requirements_root;
//!
//! let report = ingest_requirements_root(Path::new("../requirements"));
//! println!("found {} documents", report.discovery.total);
//! ```
//!
//! Operational errors (root does not exist / is not a directory / cannot
//! be read) populate [`IngestReport::fatal`] rather than panicking or
//! returning `Err` — the cli inspects `fatal` and exits ≥2 per the repo's
//! "presence-band" convention. This matches advisor recommendation #5:
//! "add a `fatal: Option<String>` field … (the conservative read)".

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

// ============================================================================
// Public report types
// ============================================================================

/// Top-level ingestion report. Returned by [`ingest_requirements_root`].
///
/// The tables are sorted (BTreeMap / sorted Vec push) so two runs against
/// the same corpus produce byte-identical output — the table/JSON
/// dogfood smoke depends on this stability.
#[derive(Debug, Clone, Default)]
pub struct IngestReport {
    /// Populated on operational error (root missing/not-a-dir/unreadable).
    /// CLI exits ≥2 when this is `Some`. Per advisor #5.
    pub fatal: Option<String>,
    /// Per-type discovery counts.
    pub discovery: DiscoveryCounts,
    /// Owner directory loaded from `alignment.toml` plus
    /// unresolved-handle list (set, sorted on emit).
    pub owners: OwnerTable,
    /// Priority map (`high -> P1`, etc.) plus per-document compiled
    /// rows showing both source value and the compiled P-rank.
    pub priorities: PriorityTable,
    /// All schema/link diagnostics, sorted by `(file, line, severity)`
    /// for deterministic output.
    pub diagnostics: Vec<Finding>,
    /// All discovered formal documents keyed by canonical id (e.g.
    /// `REQ-RAKI-001`). Populated in insertion order during the walk,
    /// then sorted by id via the `BTreeMap`. Exposed for AC4 ReqSpec
    /// projection emission — `render_reqspec_projection` walks this
    /// map to build per-doc claim blocks. JSON/table renderers ignore
    /// this field (the on-disk envelope is unchanged).
    pub docs: BTreeMap<String, ParsedDoc>,
    /// REQ-RAKI-001 Wave 3 AC5: optional solver section. Populated by
    /// the CLI when `raki ingest --solve` is set — `ingest_requirements_root`
    /// itself never sets this field (solver invocation lives in the CLI
    /// to keep the runtime crate zero-deps; see Cargo.toml note). When
    /// `Some`, conflicts are also surfaced as `FindingKind::SolverConflict`
    /// diagnostics so the existing presence-band exit-1 fires.
    /// When `None`, the JSON envelope omits the `solver` key entirely
    /// (Tier 2 additive per DEC-RAKI-006 — consumers tolerate absence).
    pub solver: Option<SolverSection>,
    /// REQ-RAKI-001 Wave 4 AC7: optional inbox-filter envelope.
    /// Populated by the CLI when `raki ingest --inbox <email|handle>` is
    /// set. Carries the resolved owner identity (handle + email) and the
    /// static list of `FindingKind` slugs the inbox filter excluded (from
    /// [`non_owner_routed_kind_slugs`]). When `None`, the JSON envelope
    /// omits the `inbox` key entirely. Tier 2 additive per DEC-RAKI-006.
    ///
    /// When this field is `Some`, [`render_report_json`] and
    /// [`render_report_table`] additionally filter the `diagnostics` and
    /// `owners` sections to the matched owner only — `discovery` and
    /// `priorities` are unchanged (priority labels are corpus-global;
    /// discovery is a pre-filter health count). `solver.total_claims`
    /// stays full-corpus; `solver.conflicts` is filtered to the matched
    /// owner. The filter is applied by the CLI before rendering — the
    /// renderers themselves are dumb.
    pub inbox: Option<InboxSection>,
    /// REQ-RAKI-001 Wave 4 AC7: optional per-owner aggregate buckets.
    /// Populated by the CLI when `raki ingest --per-owner-aggregate` is
    /// set. Counts owner-routed findings per resolved owner email +
    /// per `FindingKind`. When `None`, the JSON envelope omits the
    /// `owner_aggregates` key entirely. Tier 2 additive per DEC-RAKI-006.
    ///
    /// Combinable with `--inbox`: when both are set the CLI restricts
    /// the aggregate to the single matched owner (a row is still
    /// emitted, kind-bucketed; the rest of the corpus is suppressed).
    pub owner_aggregates: Option<OwnerAggregates>,
    /// Wave 30 — `raki backlog` alignment-check envelope.
    ///
    /// Populated by [`compute_backlog`] when the CLI dispatches
    /// `raki backlog --root <path>`. Carries one entry per check-slug
    /// (`approved-no-outcome`, `missing-acceptance-criteria`,
    /// `missing-demo-plan`, `stale-proposed`, `vague-audience`,
    /// `dec-empty-affects`, `xprod-without-products`, `orphan-doc`)
    /// mapping to the sorted list of doc-ids that tripped that check,
    /// plus a [`BacklogSummary`] with per-severity counts. When `None`,
    /// the JSON envelope omits the `backlog` top-level key entirely
    /// (Tier 2 additive per DEC-RAKI-006; consumers tolerate absence).
    ///
    /// Each backlog finding is also pushed into [`Self::diagnostics`]
    /// as a `FindingKind::BacklogAttention` finding so the existing
    /// table renderer surfaces them in the per-severity owner-grouped
    /// view. `BacklogAttention` is **operator-routed** (not
    /// owner-routed): backlog hygiene is a corpus-wide triage signal,
    /// not an author-by-author actionable inbox.
    pub backlog: Option<BacklogSection>,
    /// Wave 12 — per-doc parse-cache stats. Populated by the CLI when
    /// `raki ingest --cached` runs and the new
    /// [`ingest_requirements_root_with_options`] entry point is used with a
    /// cache. When `None`, the JSON envelope omits the `cache` top-level
    /// key entirely (Tier 2 additive per DEC-RAKI-006 — consumers
    /// tolerate absence; pre-Wave-12 envelopes never carried this key).
    ///
    /// `hits` is the number of cache HITs (mtime+len+hash all matched,
    /// `parse_document` was skipped). `misses` is the number of MISSes
    /// (parse ran). `deletes` is the number of stale cache entries
    /// dropped on save (paths the cache held but the current walk did
    /// not find on disk). `version` is the cache file's
    /// [`CACHE_VERSION`] stamp — invalidated on bump (full re-parse).
    pub cache: Option<CacheStats>,
    /// Wave 14 — README-driven discovery extension marker. Set by
    /// [`ingest_requirements_root_with_options`] when [`IngestOptions::include_readmes`]
    /// is true. When `false` (default), the new
    /// `discovery.readmes_visited`, `discovery.readme_seeds`,
    /// `discovery.readme`, and top-level `readme_seeds` JSON keys are
    /// omitted entirely (Tier 2 additive per DEC-RAKI-006 — byte-identical
    /// to pre-Wave-14 envelopes when the flag is off).
    pub include_readmes: bool,
    /// Wave 14 — synthetic claim seeds discovered from product
    /// `<root>/<product>/README.md` files. Keyed by the seed's canonical
    /// id (`README-<PRODUCT>-<HASH8>`); each entry carries a
    /// [`ReadmeSeed`] with the source path, product name, H2 heading
    /// text, and stable 8-hex hash.
    ///
    /// Seeds are stored **separate from `docs`** so the existing
    /// formal-doc passes (priority compile, owner resolve, AC6 schema +
    /// link diagnostics, INDEX drift, backlog hygiene) are untouched —
    /// the seeds are Tier 2 additive and intentionally do not trip any
    /// of the eight backlog checks (per Wave 14 spec).
    ///
    /// Empty when [`Self::include_readmes`] is `false`. Stable iteration
    /// order via `BTreeMap` (sorted by seed id).
    pub readme_seeds: BTreeMap<String, ReadmeSeed>,
}

/// Wave 3 AC5 solver section appended to the ingest report when
/// `raki ingest --solve` runs `hueraki_solver::solve_claims` on the
/// in-memory projection. The shape is operator-readable rather than a
/// blow-by-blow of `hueraki_core::Conflict`: ids are stringified, the
/// kind is rendered as its Debug variant name (matching the existing
/// `raki solve` print format in `crates/hueraki-cli/src/main.rs:271`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SolverSection {
    /// Total claims fed to the solver (i.e. claims in the parsed
    /// projection — REQ + DEC + DES per the Wave 2 per-doc grain;
    /// RES does not contribute a claim).
    pub total_claims: usize,
    /// Detected conflicts. For the Wave 2 per-doc grain projection,
    /// this list is structurally guaranteed empty on a healthy corpus —
    /// see `docs/reqspec-projection.md` "Solver tautology".
    pub conflicts: Vec<SolverConflict>,
}

/// One detected solver conflict, in operator-readable form. The CLI
/// also emits each conflict as a `FindingKind::SolverConflict` Warning
/// finding so the existing presence-band exit-1 mechanism fires on
/// conflict presence (matches the "increment failures count" rule from
/// the AC5 spec).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolverConflict {
    /// Stringified `hueraki_core::ClaimId` of the first claim in the
    /// conflict — Wave 3 convention is "first claim's identity wins"
    /// when a conflict spans N claims (advisor-confirmed: matches the
    /// per-conflict file-mapping rule in the AC5 spec).
    pub claim_id: String,
    /// Debug-rendered `hueraki_core::ConflictKind` variant
    /// (`HardContradiction`, `SoftPolicyConflict`, …). Mirrors the
    /// existing `raki solve` print format.
    pub kind: String,
    /// Human-readable explanation lifted from `Conflict::explanation`.
    pub summary: String,
}

/// REQ-RAKI-001 Wave 4 AC7 — owner inbox envelope.
///
/// Populated by the CLI when `raki ingest --inbox <email|handle>` is set.
/// `handle` is `None` when the operator passed an email that maps to a
/// known person via `OwnerTable::directory` values but couldn't be
/// reverse-resolved back to a handle (shouldn't happen with normal
/// alignment.toml, but defended against). `email` is the canonical
/// owner email used as the diagnostic-filter key. `kinds_filtered` is
/// the static `non_owner_routed_kind_slugs()` list — operator can see
/// at a glance which kinds the inbox view drops by construction.
///
/// Wave 4 review fix-wave (adversary conf 87 + PM conf 86 consensus):
/// `unresolved_token` is `Some(raw-operator-token)` when `--inbox` was
/// passed but the token did not resolve in `alignment.toml`. In that
/// case `handle` is `None`, `email` is the empty string (sentinel: "no
/// canonical email; see unresolved_token"), and the envelope is
/// structurally empty (no diagnostics, no owners). Tier 2 additive per
/// DEC-RAKI-006 — when `None`, the JSON key is omitted entirely so the
/// resolved-shape envelope is byte-identical to the prior wire shape.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InboxSection {
    pub handle: Option<String>,
    pub email: String,
    pub kinds_filtered: Vec<String>,
    pub unresolved_token: Option<String>,
}

/// REQ-RAKI-001 Wave 4 AC7 — per-owner aggregate row.
///
/// `total` is the count of owner-routed findings whose
/// `resolved_owner == Some(email)`. `by_kind` is the same count grouped
/// by `FindingKind::as_str` slug. Stable ordering across runs is
/// guaranteed by the `BTreeMap` keys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerAggregateRow {
    pub total: usize,
    pub by_kind: BTreeMap<String, usize>,
}

/// REQ-RAKI-001 Wave 4 AC7 — per-owner aggregate envelope.
///
/// `rows` is keyed by owner email; each row holds a per-kind bucket.
/// Owners with zero owner-routed findings are omitted to keep the
/// envelope tight (operator can cross-reference the `owners.directory`
/// section to see who has zero homework). Non-owner-routed findings
/// (per [`is_owner_routed`]) are excluded entirely from the aggregate.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerAggregates {
    pub rows: BTreeMap<String, OwnerAggregateRow>,
}

/// Wave 30 — `raki backlog` alignment-check envelope.
///
/// Populated by [`compute_backlog`] when the CLI dispatches
/// `raki backlog`. Carries one entry per check-slug mapping to the
/// sorted list of doc-ids that tripped that check, plus a summary
/// breaking down the total backlog-attention finding count by
/// severity (`error|warning|info`). The eight checks (per Wave 30
/// spec, derived from the "Alignment checks Claude Code can run on
/// demand" list in the corpus authoring rules):
///
/// 1. `approved-no-outcome` (error) — `status: approved | done` doc
///    whose `outcome:` is empty, missing, `null`, or a placeholder
///    sentinel (`TBD`, `unknown`, `n/a`, …).
/// 2. `missing-acceptance-criteria` (warning) — REQ with no
///    `## Acceptance criteria` section or an empty section body.
///    DES is exempt — `DES_REQUIRED_SECTIONS` already emits a
///    `MissingRequiredSection` for absent AC on DES; a backlog
///    check on top would double-report.
/// 3. `missing-demo-plan` (info) — REQ with no `## Demo plan`
///    section. DES is exempt (DES has its own `Artifact` section).
/// 4. `stale-proposed` (warning) — `status: proposed` REQ whose
///    `updated:` (or `created:` fallback) is older than the
///    `stale_cutoff_days` knob the CLI passed in.
/// 5. `vague-audience` (warning) — `audience:` list contains a
///    generic single-word token (`user`, `developer`, `someone`,
///    `team`, `engineer`) with no qualifier or composition.
/// 6. `dec-empty-affects` (warning) — DEC with `affects: []`. Per
///    `requirements/conventions/doc-conventions.md` a DEC that
///    affects nothing should be inlined or deleted.
/// 7. `xprod-without-products` (warning) — `REQ-XPROD-*` doc with
///    an empty (or missing) `products:` list. Cross-product REQs
///    need their product list to be auditable.
/// 8. `orphan-doc` (info) — doc not referenced by any other doc's
///    linking fields AND with all outbound linking fields empty.
///    Genuinely-disconnected nodes the corpus may have lost track
///    of; the operator decides whether to wire them or retire them.
///
/// `BacklogAttention` is operator-routed (`is_owner_routed` returns
/// `false`) — backlog hygiene is a corpus-wide triage signal, not a
/// per-author actionable inbox. The same diagnostic still carries
/// `file:` pointing at the document for jump-to-site UX.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BacklogSection {
    /// One entry per check-slug. Each value is the sorted list of
    /// doc-ids that tripped the check. Entries are emitted even when
    /// empty so the JSON envelope shape is stable across runs
    /// (consumers can drive UI off the presence of every key, not
    /// its omission). Insertion uses the canonical slug list from
    /// [`BACKLOG_CHECK_SLUGS`].
    pub checks: BTreeMap<String, Vec<String>>,
    /// Per-severity counts across every backlog-attention finding
    /// (i.e. the cardinality of the union of all `checks` entries
    /// projected through their per-check severity).
    pub summary: BacklogSummary,
    /// The `stale_cutoff_days` knob the CLI threaded in. Echoed
    /// back so the JSON envelope is self-describing — a consumer
    /// auditing a CI run sees both the threshold and the trip-set.
    pub stale_cutoff_days: i64,
}

/// Per-severity tallies across every backlog-attention finding.
/// `total` equals `error + warning + info`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BacklogSummary {
    pub total: usize,
    pub error: usize,
    pub warning: usize,
    pub info: usize,
}

// ============================================================================
// Wave 12 — `raki ingest --cached` per-doc parse cache
// ============================================================================

/// Cache file format version. Stamped into the on-disk envelope and
/// checked on load — a mismatch silently discards the cache and treats
/// it as empty (full re-parse, fresh cache rewritten on save).
///
/// Bump this constant when the on-disk shape, the
/// [`ParsedDoc`]/[`Frontmatter`] structure, or the
/// [`FNV1A64_OFFSET_BASIS`]/[`FNV1A64_PRIME`] hash recipe changes — every
/// extant cache file is silently invalidated on next ingest, no operator
/// action required. Patch-level binary bumps that change neither
/// [`ParsedDoc`] nor the hash recipe must NOT bump this constant — every
/// cached entry would needlessly re-parse.
pub const CACHE_VERSION: u32 = 1;

/// Wave 12 — per-doc parse-cache stats reported in [`IngestReport::cache`].
///
/// Populated when `ingest_requirements_root_with_options` is called with a
/// non-`None` cache. `hits` counts docs where the cache entry's
/// `(mtime, len, hash)` triple all matched (parse was skipped). `misses`
/// counts docs where any field mismatched (or the path was absent from
/// the cache) — `parse_document` ran and the cache entry was inserted
/// or refreshed. `deletes` counts entries the cache held but the current
/// walk did not find on disk (dropped on save). `version` is the
/// [`CACHE_VERSION`] stamp present on the loaded cache (or the current
/// constant when the cache was discarded due to version mismatch /
/// corruption — in that case `version` reflects the constant we wrote
/// back on save, not the stale value we discarded).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: usize,
    pub misses: usize,
    pub deletes: usize,
    pub version: u32,
}

/// One cache entry per document. Keyed by absolute path string in
/// [`IngestCache::entries`].
///
/// `mtime` is the file's modification time in seconds since the Unix
/// epoch (we store i64 to tolerate pre-epoch clocks rather than panic
/// — pre-epoch would simply round-trip as `mtime: -N` and miss on
/// reload, which is the conservative behavior). `len` is the file
/// length in bytes. `hash` is the FNV-1a 64-bit content hash (lowercase
/// 16-hex string — same recipe as [`fnv1a64_hex`] in
/// `crates/hueraki-cli/src/main.rs`, intentionally byte-identical so
/// future cross-tool dedup can use the same value).
///
/// On HIT (mtime + len + hash all match the current file state),
/// `parsed` is reused directly — the walker skips `parse_document`.
/// On MISS, `parse_document` runs and the entry is written back. The
/// spec deliberately reads + hashes on every candidate even when
/// (mtime, len) match the cache — the hash is a paranoid verifier
/// against same-size in-place edits with preserved mtime (rare but real
/// in editor "save-without-touch" tooling).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEntry {
    pub mtime: i64,
    pub len: u64,
    pub hash: String,
    pub parsed: ParsedDoc,
}

/// Wave 12 — per-doc parse-cache state, threaded into
/// [`ingest_requirements_root_with_options`] via [`IngestOptions::cache`].
///
/// The on-disk shape is a single JSON file at
/// `<root>/.raki/cache/ingest-v1.json` (overridable via the CLI's
/// `--cache-dir <path>`). The default location is the inverse of the
/// existing skip-list rule: `.hueraki` is a hidden directory the walker
/// skips, and `<root>/.raki/` follows the same convention for raki-
/// produced state files (matches the existing `<root>/raki/` *config*
/// directory shape — see the `alignment.toml` lookup — but lives under
/// `.raki/` for the *state* side so an operator gitignoring `.raki/`
/// covers all raki-internal mutable artefacts at once).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IngestCache {
    pub version: u32,
    pub entries: BTreeMap<String, CacheEntry>,
}

/// Wave 12 — options threaded into [`ingest_requirements_root_with_options`].
///
/// The legacy zero-arg [`ingest_requirements_root`] delegates here with an
/// empty `IngestOptions`, preserving behavior for every existing caller
/// (library consumers + the 500 pre-Wave-12 tests). New callers (the
/// CLI) opt in by populating `cache` and reading `stats` after the run.
///
/// `cache` is `Option<IngestCache>`: `None` skips cache logic entirely
/// (legacy behavior — `parse_document` runs for every doc). `Some(_)`
/// activates the per-doc HIT/MISS path; the cache is consumed (the
/// returned [`IngestReport::cache`] carries the resulting stats and the
/// CLI is responsible for saving the cache back to disk — the library
/// crate does no I/O outside `walk_collect`).
///
/// Why pass `&mut Self` instead of consuming + returning? The cache is
/// mutated in place during the walk (HIT entries are touched —
/// `accessed: true` — to drive the `deletes` accounting on save). A
/// mutable borrow keeps the call site clean: the CLI builds an
/// `IngestOptions`, hands it to the walker, then writes `options.cache`
/// back to disk. No clone of the cache is required.
#[derive(Debug, Clone, Default)]
pub struct IngestOptions {
    pub cache: Option<IngestCache>,
    /// Populated by [`ingest_requirements_root_with_options`] after the walk.
    /// CLI reads this to drive the `cache:` JSON/table key (and to
    /// determine the `deletes` count = entries in `cache` not visited
    /// during the walk).
    pub stats: CacheStats,
    /// Wave 14 — opt-in README-driven discovery extension. When `true`,
    /// after the formal-doc walk, [`ingest_requirements_root_with_options`]
    /// scans every top-level directory of `root` (one level deep) that
    /// looks like a product (contains a `requirements/`, `decisions/`,
    /// `research/`, or `design/` subfolder) for a `README.md`. Each
    /// matched README contributes one [`ReadmeSeed`] per H2 (`^## `)
    /// heading to [`IngestReport::readme_seeds`].
    ///
    /// Default `false` preserves the AC1 discovery semantics
    /// byte-for-byte: pre-Wave-14 callers (and explicit `--no-…`
    /// callers) see no envelope change. Tier 2 additive per DEC-RAKI-006.
    pub include_readmes: bool,
}

/// Wave 14 — one synthetic claim seed extracted from a product
/// `README.md` H2 (`^## `) heading. Stored in
/// [`IngestReport::readme_seeds`] keyed by canonical id
/// (`README-<PRODUCT>-<HASH8>`).
///
/// Stable id derivation: `HASH8` is the first 8 lowercase-hex digits of
/// the FNV-1a 64-bit hash of the H2 heading text (post-trim). Two
/// READMEs that share an identical H2 produce the same `HASH8` —
/// deterministic across runs and across products (the product segment
/// keeps them distinct in the seed id).
///
/// **Tier 2 additive** per DEC-RAKI-006. Seeds are deliberately NOT
/// stored in [`IngestReport::docs`] — the formal-doc passes (priority
/// compile, owner resolve, AC6 schema + link diagnostics, INDEX drift,
/// backlog hygiene) operate on `docs` and would have to learn the seed
/// shape otherwise. Use case: portfolio overview / capability map across
/// products, complementing the formal REQ/DEC/RES/DES corpus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadmeSeed {
    /// Absolute path to the source `<root>/<product>/README.md`.
    pub path: PathBuf,
    /// Top-level product directory name (e.g. `"apex"`, `"vibe"`,
    /// `"raki"`). Bare segment, not a path.
    pub product: String,
    /// The H2 heading text, trimmed (leading `## ` already stripped, no
    /// trailing newline). Used as the seed's `title`.
    pub heading: String,
    /// First 8 lowercase-hex digits of the FNV-1a64 hash of `heading`.
    /// Drives the `<HASH8>` segment of the seed id; documented as
    /// "collision-tolerant at this grain" — the 32-bit space is
    /// adequate for portfolio-level overview seeds without paying for a
    /// cryptographic hash.
    pub hash8: String,
}

/// Canonical slugs for the eight Wave 30 backlog checks, in the
/// order they appear in [`BacklogSection`] documentation. The
/// renderer iterates this slice so table output is stable across
/// runs; the JSON envelope uses `BTreeMap` order which sorts
/// alphabetically and is also stable.
pub const BACKLOG_CHECK_SLUGS: &[&str] = &[
    "approved-no-outcome",
    "missing-acceptance-criteria",
    "missing-demo-plan",
    "stale-proposed",
    "vague-audience",
    "dec-empty-affects",
    "xprod-without-products",
    "orphan-doc",
];

/// REQ-RAKI-001 Wave 4 AC7 — owner-identity resolution.
///
/// Resolves a user-provided `--inbox <token>` to the canonical
/// `(handle, email)` pair against an `OwnerTable::directory`. Resolution
/// is symmetric — operator can pass either `@alice` or
/// `maintainer@example.invalid` and receive identical results.
///
/// Resolution rules:
///
/// - If `token` starts with `@`, treat as a handle and look up directly
///   in `directory` (case-insensitive on the handle for human-friendly
///   input). Returns `(Some(handle), email)` on hit.
/// - Otherwise treat as an email and reverse-lookup against
///   `directory` values (case-insensitive). Returns
///   `(Some(handle), email)` on hit using the directory's canonical
///   email casing.
/// - Returns `None` when no match is found. Caller decides whether to
///   warn (`--inbox` does) or proceed silently.
///
/// `None` is a clean "operator typo / unknown person" signal — the CLI
/// emits one stderr warning then proceeds with an empty inbox (per
/// spec: 0 findings, presence-band exit 0).
pub fn resolve_inbox_token(
    token: &str,
    directory: &BTreeMap<String, String>,
) -> Option<(Option<String>, String)> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('@') {
        // Handle path — case-insensitive on the handle key.
        let lower = trimmed.to_ascii_lowercase();
        for (handle, email) in directory {
            if handle.to_ascii_lowercase() == lower {
                return Some((Some(handle.clone()), email.clone()));
            }
        }
        None
    } else {
        // Email path — case-insensitive reverse lookup.
        let lower = trimmed.to_ascii_lowercase();
        for (handle, email) in directory {
            if email.to_ascii_lowercase() == lower {
                return Some((Some(handle.clone()), email.clone()));
            }
        }
        None
    }
}

/// REQ-RAKI-001 Wave 4 AC7 — apply the inbox filter in-place.
///
/// Filters `report.diagnostics` to only `resolved_owner == Some(email)`
/// AND `is_owner_routed(kind)` (the second guard makes the helper safe
/// against callers that accidentally pass a finding pre-populated with
/// a resolved owner on a non-owner-routed kind). Filters
/// `report.owners.directory` and `report.owners.unresolved` to the
/// matched owner only. Filters `report.solver.conflicts` (when
/// populated) to the matched owner using `claim_id_owner` — a closure
/// the CLI builds from the doc-id → owner-email map; `solver.total_claims`
/// stays full-corpus (per spec — corpus-wide structural count).
///
/// `discovery` and `priorities` are intentionally unchanged.
pub fn filter_report_for_inbox(
    report: &mut IngestReport,
    email: &str,
    handle: Option<&str>,
    claim_id_owner: &dyn Fn(&str) -> Option<String>,
) {
    let email_lower = email.to_ascii_lowercase();
    report.diagnostics.retain(|f| {
        is_owner_routed(f.kind)
            && f.resolved_owner
                .as_ref()
                .map(|s| s.to_ascii_lowercase() == email_lower)
                .unwrap_or(false)
    });
    // Owners: keep only the matched (handle, email) pair.
    let mut filtered_dir: BTreeMap<String, String> = BTreeMap::new();
    if let Some(h) = handle {
        if let Some(e) = report.owners.directory.get(h) {
            filtered_dir.insert(h.to_string(), e.clone());
        }
    } else {
        // Reverse-resolve from email (email-only call site).
        for (k, v) in &report.owners.directory {
            if v.to_ascii_lowercase() == email_lower {
                filtered_dir.insert(k.clone(), v.clone());
            }
        }
    }
    report.owners.directory = filtered_dir;
    report.owners.unresolved.clear();
    // Solver conflicts: filter via the claim-id → owner map. The CLI
    // strips the `claim_<...>` prefix to look up by bare doc slug;
    // SolverConflict.claim_id carries the prefixed form
    // (`hueraki_spec::ClaimId::new` adds `claim_`). The closure handles
    // the strip itself so this helper stays slug-shape-agnostic.
    if let Some(section) = &mut report.solver {
        section.conflicts.retain(|c| {
            claim_id_owner(&c.claim_id)
                .map(|owner| owner.to_ascii_lowercase() == email_lower)
                .unwrap_or(false)
        });
    }
    report.inbox = Some(InboxSection {
        handle: handle.map(|s| s.to_string()),
        email: email.to_string(),
        kinds_filtered: non_owner_routed_kind_slugs()
            .into_iter()
            .map(|s| s.to_string())
            .collect(),
        unresolved_token: None,
    });
}

/// REQ-RAKI-001 Wave 4 AC7 — build the per-owner aggregate.
///
/// Walks `report.diagnostics`, filtering on
/// `is_owner_routed(kind) && resolved_owner == Some(email)`, and groups
/// counts by `(email, kind-slug)`. The result is sorted by owner email
/// (BTreeMap), and per-kind buckets are sorted by kind slug.
///
/// Findings whose `resolved_owner` is `None` are silently excluded —
/// they have no per-owner bucket to belong to. The presence-band
/// total / unresolved-owner reporting elsewhere in the table view
/// already covers the "who's homework" question for those.
pub fn build_owner_aggregates(report: &IngestReport) -> OwnerAggregates {
    let mut rows: BTreeMap<String, OwnerAggregateRow> = BTreeMap::new();
    for f in &report.diagnostics {
        if !is_owner_routed(f.kind) {
            continue;
        }
        let Some(email) = &f.resolved_owner else {
            continue;
        };
        let row = rows.entry(email.clone()).or_default();
        row.total += 1;
        *row.by_kind.entry(f.kind.as_str().to_string()).or_insert(0) += 1;
    }
    OwnerAggregates { rows }
}

/// Per-document-type discovery counts.
#[derive(Debug, Clone, Default)]
pub struct DiscoveryCounts {
    pub total: usize,
    pub req: usize,
    pub dec: usize,
    pub res: usize,
    pub des: usize,
    /// Total files visited during walk (regular files only, post-skip).
    pub files_visited: usize,
    /// Product review conf 83: files that match the formal-doc
    /// id pattern (REQ/DEC/RES/DES) AND a doc-type filename pattern but
    /// are rejected because no canonical ancestor folder
    /// (`requirements|decisions|research|design`) was found on the path.
    /// Example: the 4 `REQ-XPROD-INV-*` files under
    /// `xprod/invariants/shared/` in `requirements/`. Surfaced in
    /// the discovery report (table + JSON) and as one Severity::Info
    /// finding listing the affected paths.
    pub noncanonical_skipped: usize,
    /// Wave 14 — number of top-level `<root>/<product>/README.md` files
    /// the `discover_readmes` pass found and successfully opened. Always
    /// `0` when [`IngestReport::include_readmes`] is `false` (the pass
    /// is skipped). Tier 2 additive per DEC-RAKI-006 — JSON envelope
    /// only emits the key when `include_readmes` is on.
    pub readmes_visited: usize,
    /// Wave 14 — total synthetic [`ReadmeSeed`] entries produced (sum of
    /// H2 headings across all visited READMEs). Mirrors
    /// `IngestReport::readme_seeds.len()`. Always `0` when
    /// `include_readmes` is `false`.
    pub readme_seeds: usize,
    /// Wave 14 — count of [`DocType::Readme`] synthetic claim seeds
    /// (parallel to `req`/`dec`/`res`/`des` per-type counts). Equal to
    /// `readme_seeds` — the field is kept distinct so the per-type
    /// counts row in the table / JSON renderer stays uniform. Always
    /// `0` when `include_readmes` is `false`.
    pub readme: usize,
}

/// Owner directory plus unresolved-handle list.
///
/// `directory` is `@handle -> email`. `unresolved` is the set of handles
/// observed in document frontmatter that are NOT in the directory —
/// per spec AC2: "reports unresolved handles separately".
#[derive(Debug, Clone, Default)]
pub struct OwnerTable {
    pub directory: BTreeMap<String, String>,
    pub unresolved: BTreeSet<String>,
}

/// Priority compilation table.
#[derive(Debug, Clone, Default)]
pub struct PriorityTable {
    /// `high -> P1`, `medium -> P2`, `low -> P3` (from `[priority_map]`).
    pub map: BTreeMap<String, String>,
    /// Per-document compiled rows: `(file, source, compiled)`. Sorted
    /// by `file` on emit. Documents without a `priority:` field are
    /// omitted (DEC/RES/DES don't carry one in the schema; only REQ).
    pub rows: Vec<PriorityRow>,
}

#[derive(Debug, Clone)]
pub struct PriorityRow {
    pub file: PathBuf,
    pub source: String,
    pub compiled: String,
}

/// A single schema or link finding. All findings carry the file path and
/// (when known) a line number so an operator can jump straight to the
/// site. `resolved_owner` is populated at finding-creation time per
/// advisor recommendation #7 — NOT a post-pass.
#[derive(Debug, Clone)]
pub struct Finding {
    pub file: PathBuf,
    pub line: Option<usize>,
    pub severity: Severity,
    pub kind: FindingKind,
    pub message: String,
    pub resolved_owner: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingKind {
    MissingFrontmatterField,
    MissingRequiredSection,
    BrokenLocalReference,
    BidirectionalLinkGap,
    UnresolvedOwner,
    InvalidPriority,
    /// alignment.toml could not be read (IO error). Distinct from
    /// MissingFrontmatterField — no frontmatter is involved; this is a
    /// config IO failure. Wave 2 owner inbox routing (AC7) requires the
    /// distinction (config errors should not route to a doc owner).
    ConfigReadError,
    /// Two formal documents share the same canonical id. The first one
    /// seen is kept; the second is dropped from all AC6 checks. Previously
    /// silent last-write-wins data-loss (adversarial review conf 85).
    DuplicateId,
    /// `walk_collect` recursion depth exceeded the hard cap (64). The
    /// rest of that subtree is skipped. Real trees are 6 levels
    /// deep — this is a guard against pathological inputs.
    WalkDepthExceeded,
    /// File matches the formal-doc id pattern (REQ/DEC/RES/DES) but lives
    /// outside the canonical `requirements|decisions|research|design`
    /// ancestor convention, so the walker excluded it from discovery.
    /// Emitted as a single Severity::Info finding listing all such paths
    /// so operators can see what the canonical-ancestor rule skipped.
    NoncanonicalSkip,
    /// Per-product `INDEX.md` is out of sync with the discovered corpus.
    /// The 5th AC6 subcategory (REQ-RAKI-001 Sub-wave 2a). Three concrete
    /// shapes, all emitted with this kind:
    ///
    /// * **Missing INDEX entry** — discovered doc id has no mention in
    ///   its product's INDEX.md body (`Severity::Warning`).
    /// * **Stale INDEX entry** — INDEX.md mentions an id (matches the
    ///   formal-doc id pattern) but no discovered doc carries that id
    ///   (`Severity::Warning`). Reservation text like "DEC-XPROD-022
    ///   is reserved" is correctly flagged — operator can keep,
    ///   remove, or move the reservation to commentary outside the
    ///   scanned blocks.
    /// * **Status-summary count mismatch** — `## Status summary` table
    ///   row claims one count, discovered corpus has another
    ///   (`Severity::Warning`). Per
    ///   `requirements/conventions/doc-conventions.md` INDEX.md is the
    ///   navigation manifest — its status-summary table is supposed to
    ///   be authoritative.
    ///
    /// Also: missing INDEX.md altogether emits one `Severity::Info`
    /// `IndexDrift` finding per product so the operator sees the gap.
    IndexDrift,
    /// REQ-RAKI-001 Wave 3 AC5: a `hueraki_solver::solve_claims`
    /// invocation on the in-memory ReqSpec projection returned a
    /// conflict (HardContradiction / SoftPolicyConflict / etc.).
    /// Emitted as `Severity::Warning` so the existing presence-band
    /// `exit 1` fires. Per the Wave 2 per-doc grain tautology
    /// (`docs/reqspec-projection.md`), this kind is structurally
    /// unreachable on a healthy corpus until
    /// `DEFER-RAKI-001-W13-AC-GRAIN` lifts the projection to per-AC
    /// grain — the CLI nevertheless plumbs the
    /// path so a richer projection wired in front of it produces
    /// operator-visible output without further wiring.
    SolverConflict,
    /// Wave 30 — `raki backlog` alignment-check finding. Severity is
    /// per-check (error for approved-no-outcome; warning for stale,
    /// missing-AC, vague-audience, dec-empty-affects,
    /// xprod-without-products; info for missing-demo-plan, orphan-doc).
    /// Operator-routed (not owner-routed): backlog hygiene is a
    /// corpus-wide triage signal. The finding message carries the
    /// check slug as its first token (e.g. "approved-no-outcome: …")
    /// so an operator can grep for one check across the diagnostics
    /// list without consulting the `backlog` section.
    BacklogAttention,
    /// Wave 14 — opt-in README-driven discovery extension surfaced an
    /// unreadable product `README.md` (invalid UTF-8, permission
    /// denied, etc.). Emitted only when `--include-readmes` is on, so
    /// pre-Wave-14 diagnostic shapes are unaffected. Severity
    /// `Severity::Info` — the seed extension is best-effort and a
    /// skipped README is a soft degrade, not a corpus error.
    /// Operator-routed (mirrors `ConfigReadError` semantically): the
    /// "owner" of a missing README is the product maintainer, not any
    /// individual doc author.
    ReadmeReadError,
}

impl FindingKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FindingKind::MissingFrontmatterField => "missing-frontmatter-field",
            FindingKind::MissingRequiredSection => "missing-required-section",
            FindingKind::BrokenLocalReference => "broken-local-reference",
            FindingKind::BidirectionalLinkGap => "bidirectional-link-gap",
            FindingKind::UnresolvedOwner => "unresolved-owner",
            FindingKind::InvalidPriority => "invalid-priority",
            FindingKind::ConfigReadError => "config-read-error",
            FindingKind::DuplicateId => "duplicate-id",
            FindingKind::WalkDepthExceeded => "walk-depth-exceeded",
            FindingKind::NoncanonicalSkip => "noncanonical-skip",
            FindingKind::IndexDrift => "index-drift",
            FindingKind::SolverConflict => "solver-conflict",
            FindingKind::BacklogAttention => "backlog-attention",
            FindingKind::ReadmeReadError => "readme-read-error",
        }
    }
}

/// REQ-RAKI-001 Wave 4 AC7 — owner inbox routing classifier.
///
/// Returns `true` when a finding of this kind is meaningful in a
/// per-document-owner inbox (i.e. the resolved owner is the responsible
/// party for the underlying issue). Returns `false` when the finding
/// describes an operator/global condition that should not route to any
/// individual doc owner's inbox.
///
/// Per-kind decisions:
///
/// - **`ConfigReadError`** → `false`. The `raki/alignment.toml`
///   could-not-be-read finding is a corpus-wide config IO failure with no
///   per-doc owner; it routes to the operator/maintainer, not to an
///   author. (Wave 1 fix-wave split this out from
///   `MissingFrontmatterField` precisely so the inbox filter could
///   exclude it.)
/// - **`NoncanonicalSkip`** → `false`. The Info-level walker-visibility
///   finding lists files matching the formal-doc id pattern that live
///   outside the canonical ancestor convention. The "file" carried on
///   the finding is the ingest root, not any individual doc; there is no
///   per-doc owner to route to. Surfacing it in an author's inbox would
///   be cry-wolf.
/// - **`WalkDepthExceeded`** → `false`. Defensive guard for pathological
///   directory depth, not a per-doc-author issue.
///
/// All other variants are owner-routed:
///
/// - **`MissingFrontmatterField`**, **`MissingRequiredSection`**,
///   **`BrokenLocalReference`**, **`BidirectionalLinkGap`**,
///   **`InvalidPriority`** — schema/link diagnostics that a doc's owner
///   is the responsible fixer for.
/// - **`UnresolvedOwner`** — the doc lists an `@handle` not in
///   `alignment.toml`; the doc's owner-of-record (or the corpus
///   maintainer when none can be resolved) needs to either update the
///   handle or add it to alignment.toml. Routes to whoever the
///   `resolved_owner` finding-time resolution yields (often `None`).
/// - **`DuplicateId`** — two docs share a canonical id; the second doc's
///   owner needs to act.
/// - **`IndexDrift`** — per-product INDEX.md is out of sync; routes to
///   the product's maintainer (resolved at finding-creation time via
///   the INDEX.md's product folder).
/// - **`SolverConflict`** — a per-doc-grain solver conflict; routes to
///   the doc whose claim drove the conflict (the CLI populates
///   `resolved_owner` for these findings before pushing them, by
///   looking up the doc the conflict's first claim references).
pub fn is_owner_routed(kind: FindingKind) -> bool {
    match kind {
        FindingKind::ConfigReadError
        | FindingKind::NoncanonicalSkip
        | FindingKind::WalkDepthExceeded
        | FindingKind::BacklogAttention
        | FindingKind::ReadmeReadError => false,
        FindingKind::MissingFrontmatterField
        | FindingKind::MissingRequiredSection
        | FindingKind::BrokenLocalReference
        | FindingKind::BidirectionalLinkGap
        | FindingKind::UnresolvedOwner
        | FindingKind::InvalidPriority
        | FindingKind::DuplicateId
        | FindingKind::IndexDrift
        | FindingKind::SolverConflict => true,
    }
}

/// Slug list of all `FindingKind` variants for which
/// [`is_owner_routed`] returns `false`. Used by the `--inbox` envelope's
/// `kinds_filtered` field to document the static exclusion set
/// (operator-routed kinds the filter dropped from the per-owner view).
///
/// Sorted by slug for stable cross-run output.
pub fn non_owner_routed_kind_slugs() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = [
        FindingKind::ConfigReadError,
        FindingKind::NoncanonicalSkip,
        FindingKind::WalkDepthExceeded,
        FindingKind::BacklogAttention,
        FindingKind::ReadmeReadError,
    ]
    .iter()
    .map(|k| k.as_str())
    .collect();
    out.sort();
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocType {
    Req,
    Dec,
    Res,
    Des,
    /// Wave 14 — synthetic doc-type for product `README.md` H2 seeds.
    /// Never written by the formal-doc walker; only attached to entries
    /// in [`IngestReport::readme_seeds`] (a parallel field — Readme
    /// seeds are NOT inserted into [`IngestReport::docs`]). Existing
    /// `match doc.doc_type` sites that iterate `docs` therefore never
    /// see this variant in practice, but the variant exists so callers
    /// inspecting a `ReadmeSeed` carry a single, uniform doc-type axis.
    Readme,
}

impl DocType {
    fn as_str(self) -> &'static str {
        match self {
            DocType::Req => "REQ",
            DocType::Dec => "DEC",
            DocType::Res => "RES",
            DocType::Des => "DES",
            DocType::Readme => "README",
        }
    }
}

// ============================================================================
// Public entry point
// ============================================================================

/// Ingest a requirements root and produce an [`IngestReport`].
///
/// `root` is the path to a requirements-repo checkout (e.g.
/// `../requirements`). Discovery is recursive under `root`.
/// If `root/raki/alignment.toml` exists it is loaded into the owner
/// directory and priority map; otherwise sensible defaults are used
/// (`high|medium|low -> P1|P2|P3`, empty owner directory).
///
/// Operational errors are reported via [`IngestReport::fatal`] — the
/// function never panics on bad input.
pub fn ingest_requirements_root(root: &Path) -> IngestReport {
    // Wave 12 — delegate to the options-bearing entry point with an
    // empty `IngestOptions`. Cache is `None`, so the legacy non-cached
    // walk path runs — `parse_document` is invoked for every doc, no
    // cache state is touched, `report.cache` stays `None`, and the JSON
    // envelope is byte-identical to the pre-Wave-12 shape.
    let mut opts = IngestOptions::default();
    ingest_requirements_root_with_options(root, &mut opts)
}

/// Wave 12 — options-bearing ingest entry point.
///
/// Mirrors [`ingest_requirements_root`] but additionally threads an
/// [`IngestOptions`] through the walk. When `opts.cache` is `Some`, the
/// walker consults the cache for each discovered formal doc:
///
/// 1. Stat the file (cheap — already mid-walk).
/// 2. Read + FNV-1a64 hash the file contents.
/// 3. Look up the path in `opts.cache`:
///    - HIT (mtime + len + hash all match): reuse the cached
///      [`ParsedDoc`]; skip `parse_document`. `opts.stats.hits += 1`.
///    - MISS: run `parse_document`; insert/refresh the cache entry.
///      `opts.stats.misses += 1`.
/// 4. After the walk, count `opts.stats.deletes` = cache entries that
///    were NEVER visited (the corresponding file no longer exists or
///    no longer matches the formal-doc rules). The CLI prunes these
///    on save.
///
/// `IngestReport::cache` is populated with `opts.stats` so the JSON
/// envelope / table view can surface the HIT/MISS/DELETE numbers.
///
/// **No I/O for cache load/save happens here.** The CLI is responsible
/// for reading the cache file from disk before calling and writing it
/// back after — that keeps the library crate's footprint zero-deps and
/// makes the cache file location an operator concern (overridable via
/// `--cache-dir`). On a cache that the CLI loaded with a stale version
/// stamp, the CLI is expected to discard and pass `Some(empty)` — the
/// library does not inspect `cache.version` against [`CACHE_VERSION`]
/// (the CLI already did that on load).
pub fn ingest_requirements_root_with_options(
    root: &Path,
    opts: &mut IngestOptions,
) -> IngestReport {
    let mut report = IngestReport::default();

    // ---- Validate root ----
    let meta = match std::fs::metadata(root) {
        Ok(m) => m,
        Err(err) => {
            report.fatal = Some(format!("cannot stat root `{}`: {err}", root.display()));
            return report;
        }
    };
    if !meta.is_dir() {
        report.fatal = Some(format!("root `{}` is not a directory", root.display()));
        return report;
    }

    // ---- Load alignment.toml (best-effort) ----
    let alignment_path = root.join("raki").join("alignment.toml");
    let mut owners = OwnerTable::default();
    let mut priority_map: BTreeMap<String, String> = BTreeMap::new();
    if alignment_path.is_file() {
        match std::fs::read_to_string(&alignment_path) {
            Ok(text) => {
                let parsed = parse_alignment_toml(&text);
                owners.directory = parsed.owners;
                priority_map = parsed.priority_map;
            }
            Err(err) => {
                // Adversarial review conf 87: previously emitted as
                // MissingFrontmatterField, which is semantically wrong
                // (no frontmatter field involved; this is a config IO
                // error). Wave 2 owner inbox routing depends on the
                // distinction.
                report.diagnostics.push(Finding {
                    file: alignment_path.clone(),
                    line: None,
                    severity: Severity::Warning,
                    kind: FindingKind::ConfigReadError,
                    message: format!(
                        "could not read alignment.toml: {err}; owner / priority \
                         resolution will fall back to defaults"
                    ),
                    resolved_owner: None,
                });
            }
        }
    }
    if priority_map.is_empty() {
        // Defaults per DEC-RAKI-001 / spec AC3.
        priority_map.insert("high".into(), "P1".into());
        priority_map.insert("medium".into(), "P2".into());
        priority_map.insert("low".into(), "P3".into());
    }
    report.priorities.map = priority_map.clone();

    // ---- Walk + parse ----
    let mut docs: BTreeMap<String, ParsedDoc> = BTreeMap::new();
    let mut files_visited = 0_usize;
    let mut noncanonical_paths: Vec<PathBuf> = Vec::new();
    // Wave 12 — initialize the cache-stats counters before the walk.
    // Counters live inside `opts` so the caller can read them after
    // return (the CLI surfaces them in `report.cache`). `visited_paths`
    // is walk-local — used post-walk to compute `deletes` by difference
    // against `opts.cache.entries`.
    opts.stats = CacheStats::default();
    if let Some(cache) = &opts.cache {
        opts.stats.version = cache.version;
    } else {
        opts.stats.version = CACHE_VERSION;
    }
    let mut visited_paths: BTreeSet<String> = BTreeSet::new();
    {
        let mut ctx = WalkContext {
            docs: &mut docs,
            files_visited: &mut files_visited,
            noncanonical_skipped: &mut noncanonical_paths,
            diagnostics: &mut report.diagnostics,
            cache: opts.cache.as_mut(),
            stats: &mut opts.stats,
            visited_paths: &mut visited_paths,
        };
        walk_collect(root, root, 0, &mut ctx);
    }
    // Wave 12 — post-walk `deletes` accounting. Any cache entry whose
    // path was NOT touched during the walk is stale (file moved, was
    // renamed, no longer matches formal-doc rules, or was removed
    // outright) — drop it so the on-disk cache stays bounded. Stats
    // counter is incremented per-drop; the CLI writes the trimmed
    // cache back to disk when --cached is on.
    if let Some(cache) = opts.cache.as_mut() {
        let stale: Vec<String> = cache
            .entries
            .keys()
            .filter(|k| !visited_paths.contains(*k))
            .cloned()
            .collect();
        for k in &stale {
            cache.entries.remove(k);
        }
        opts.stats.deletes = stale.len();
        // Stamp the cache file version to the current constant on save —
        // a cache that survived the walk is structurally current.
        cache.version = CACHE_VERSION;
        opts.stats.version = CACHE_VERSION;
    }
    report.discovery.files_visited = files_visited;
    report.discovery.noncanonical_skipped = noncanonical_paths.len();
    // Product review conf 83: emit one Info finding listing all
    // noncanonical skips so operators see what the canonical-ancestor
    // rule excluded. `file` is the ingest root (matches alignment.toml
    // precedent of "file = thing-causing-the-finding"); affected paths
    // are listed in the message body.
    if !noncanonical_paths.is_empty() {
        let mut sorted = noncanonical_paths.clone();
        sorted.sort();
        let listing = sorted
            .iter()
            .map(|p| format!("`{}`", p.display()))
            .collect::<Vec<_>>()
            .join(", ");
        report.diagnostics.push(Finding {
            file: root.to_path_buf(),
            line: None,
            severity: Severity::Info,
            kind: FindingKind::NoncanonicalSkip,
            message: format!(
                "{} file(s) match the formal-doc id pattern but live outside \
                 the canonical `requirements|decisions|research|design` \
                 ancestor convention and were excluded from discovery: {listing}",
                sorted.len()
            ),
            resolved_owner: None,
        });
    }

    // Counts + priority rows + owner-resolution pass.
    for doc in docs.values() {
        report.discovery.total += 1;
        match doc.doc_type {
            DocType::Req => report.discovery.req += 1,
            DocType::Dec => report.discovery.dec += 1,
            DocType::Res => report.discovery.res += 1,
            DocType::Des => report.discovery.des += 1,
            // Wave 14 — Readme seeds never appear in `docs` (stored in
            // `report.readme_seeds` instead). Unreachable here; explicit
            // no-op for exhaustiveness.
            DocType::Readme => {}
        }
        // Priority compile (REQ-only per schema).
        if doc.doc_type == DocType::Req {
            if let Some(prio) = doc.frontmatter.get_scalar("priority") {
                let key = prio.trim().to_ascii_lowercase();
                let compiled = priority_map
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| "P?".into());
                report.priorities.rows.push(PriorityRow {
                    file: doc.path.clone(),
                    source: prio.clone(),
                    compiled,
                });
                if !priority_map.contains_key(&key) {
                    report.diagnostics.push(Finding {
                        file: doc.path.clone(),
                        line: doc.frontmatter.line_of("priority"),
                        severity: Severity::Warning,
                        kind: FindingKind::InvalidPriority,
                        message: format!(
                            "priority `{prio}` not in [priority_map]; \
                             compiled to `P?` (source: {prio} → P?)"
                        ),
                        resolved_owner: resolve_owner(doc, &owners.directory),
                    });
                }
            }
        }
        // Owner resolution + unresolved-handle tracking (per spec AC2).
        if let Some(handle) = doc.frontmatter.get_scalar("owner") {
            let normalized = strip_quotes(handle).trim().to_string();
            if !normalized.is_empty()
                && normalized.starts_with('@')
                && !owners.directory.contains_key(&normalized)
            {
                owners.unresolved.insert(normalized.clone());
                report.diagnostics.push(Finding {
                    file: doc.path.clone(),
                    line: doc.frontmatter.line_of("owner"),
                    severity: Severity::Warning,
                    kind: FindingKind::UnresolvedOwner,
                    message: format!(
                        "owner handle `{normalized}` not found in \
                         raki/alignment.toml [owners.*]"
                    ),
                    resolved_owner: None,
                });
            }
        }
    }
    report.owners = owners.clone();
    report.priorities.rows.sort_by(|a, b| a.file.cmp(&b.file));

    // ---- AC6: schema + link diagnostics ----
    for doc in docs.values() {
        check_required_frontmatter(doc, &owners.directory, &mut report.diagnostics);
        check_required_sections(doc, &owners.directory, &mut report.diagnostics);
        check_broken_references(doc, &owners.directory, &mut report.diagnostics);
    }
    // Bidirectional link gaps — second pass (advisor #6).
    check_bidirectional_links(&docs, &owners.directory, &mut report.diagnostics);

    // INDEX drift — 5th AC6 subcategory (Sub-wave 2a). Reconciles each
    // product's `INDEX.md` against the discovered corpus. Three shapes:
    // missing-INDEX-entry, stale-INDEX-mention, status-summary mismatch.
    // Missing INDEX.md emits one Severity::Info finding per product.
    check_index_drift(root, &docs, &mut report.diagnostics);

    // Sort diagnostics deterministically.
    report.diagnostics.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then(a.line.unwrap_or(0).cmp(&b.line.unwrap_or(0)))
            .then(a.severity.cmp(&b.severity))
            .then(a.message.cmp(&b.message))
    });

    // Stash the discovered docs on the report so AC4 projection
    // emission can read frontmatter + section structure without
    // re-walking the tree. JSON/table renderers ignore this field.
    report.docs = docs;
    // Wave 12 — surface cache stats in the report ONLY when a cache
    // was supplied. Pre-Wave-12 callers (and Wave-12 callers that pass
    // a default `IngestOptions`) leave `opts.cache = None`, so
    // `report.cache` stays `None` and the JSON envelope omits the
    // top-level `cache` key entirely (Tier 2 additive per DEC-RAKI-006
    // — pre-Wave-12 wire shape is byte-identical for the no-cache
    // path). The CLI populates `opts.cache` only when `--cached`
    // (default ON) is in effect.
    if opts.cache.is_some() {
        report.cache = Some(opts.stats.clone());
    }

    // Wave 14 — opt-in README-driven discovery extension.
    //
    // Runs AFTER the formal-doc walk + sort so the existing presence-
    // band and diagnostic order are unchanged when the flag is off
    // (default). When `opts.include_readmes` is true:
    //
    //   * Scans every top-level directory of `root` for a `README.md`.
    //   * Filters to "product-shaped" dirs (contain a
    //     `requirements|decisions|research|design` subfolder).
    //   * Extracts every H2 (`^## `) heading as a synthetic claim seed.
    //   * Emits one `ReadmeSeed` per H2 into `report.readme_seeds`,
    //     keyed `README-<PRODUCT>-<HASH8>` (FNV-1a64 of heading text).
    //   * Bumps `report.discovery.{readmes_visited,readme_seeds,readme}`.
    //   * On invalid-UTF-8 / unreadable README: emits one
    //     `ReadmeReadError` Info finding and skips that README.
    //
    // README seeds are intentionally NOT inserted into `report.docs`
    // — formal-doc passes (priority, owner resolve, AC6, INDEX drift,
    // backlog hygiene) are blind to them. `report.include_readmes` is
    // set so the JSON renderer can gate its new keys.
    if opts.include_readmes {
        report.include_readmes = true;
        discover_readmes(root, &mut report);
    }
    report
}

// ============================================================================
// Discovery (AC1)
// ============================================================================

/// Path segment names that terminate the walk.
///
/// `drafts` and `req-candidates` were added in Sub-wave 2a per
/// `DEFER-RAKI-001-W2-DRAFTS-POLICY` (Path A — deliberate draft content
/// excluded from BOTH discovery AND `noncanonical_skipped`). Adding the
/// segments here means `cycles/<id>/drafts/` is covered transparently —
/// the walker hits `drafts` as a path segment regardless of where it
/// nests, so no special `cycles/*/drafts` pattern is required.
const SKIP_DIR_NAMES: &[&str] = &[
    ".git",
    ".fleet-worktrees",
    ".claude",
    "node_modules",
    "target",
    ".release-bin",
    ".hueraki",
    "drafts",
    "req-candidates",
];

/// True iff this directory entry name should NOT be descended into.
fn should_skip_dir(name: &str) -> bool {
    // Any hidden `.<tool>-worktrees` directory holds sibling checkouts.
    if name.len() > 1 && name.starts_with('.') && name.ends_with("-worktrees") {
        return true;
    }
    if name.starts_with('.') {
        // Hide-all-dotfiles rule from spec ("starting with `.` at the segment
        // level"). `.git`, `.fleet-worktrees`, etc. already match this.
        return true;
    }
    if name.starts_with("superseded-") {
        // Corpus authoring rule: any folder under a `drafts/` tree
        // whose name starts with `superseded-` is read-only history.
        // Note (Sub-wave 2a): since `drafts` is now a `SKIP_DIR_NAMES`
        // entry, this branch is defense-in-depth — `drafts` itself is
        // skipped before any `superseded-*` child is visited. Keeping
        // the rule cheap so anyone removing `drafts` from skip-list
        // later doesn't accidentally start ingesting deprecated
        // history.
        return true;
    }
    SKIP_DIR_NAMES.contains(&name)
}

/// Meta-directory names — top-level segments whose missing-INDEX.md
/// Info diagnostic in `check_index_drift` is suppressed (Sub-wave 2d,
/// PM review Sub-wave 2a conf 55).
///
/// Distinct from `SKIP_DIR_NAMES`: meta-directories ARE walked for
/// discovery (so `cycles/2026-06/requirements/REQ-CYCLE-001.md` is
/// ingested), but the absence of a top-level `<meta>/INDEX.md` is not
/// surfaced as a navigation-manifest gap because meta-directories
/// (cross-product dashboards, persona pages, etc.) are not formal
/// products and may legitimately lack an INDEX.
///
/// If a meta-directory DOES carry an INDEX.md (the reference tree currently has
/// `cycles/INDEX.md`), it is still parsed and reconciled normally —
/// the suppression only short-circuits the "no INDEX.md" Info case.
const META_DIR_NAMES: &[&str] = &["cycles"];

/// Hard depth cap for `walk_collect` recursion (adversarial review
/// conf 80). Real trees are 6 levels deep; 64 is safe headroom
/// against pathological inputs.
const WALK_DEPTH_CAP: usize = 64;

/// Mutable state threaded through every level of the recursive walk.
///
/// Wave 12 pulled the previous loose-positional state (`docs`,
/// `files_visited`, `noncanonical_skipped`, `diagnostics`) into a single
/// struct so we could add the optional cache + cache-stats threads
/// without tripping clippy's `too_many_arguments` lint (the prior fn
/// already carried `#[allow(clippy::too_many_arguments)]`; piling on
/// two more args would have widened the surface further). The recursive
/// call site now passes a single `&mut WalkContext` plus the immutable
/// `(root, cur, depth)` triple.
///
/// `cache` is `Option<&mut IngestCache>`: when `Some`, each formal-doc
/// candidate triggers a HIT/MISS lookup (mtime + len + content-hash);
/// when `None`, the legacy "parse-always" path runs (no I/O changes
/// from pre-Wave-12). `stats` is mutated in place on every HIT/MISS so
/// the caller sees the cache-effectiveness numbers after the walk.
/// `visited_paths` records every cache lookup key the walk touched
/// (HIT or MISS) so the caller can compute `deletes` post-walk by
/// difference against `cache.entries` (entries on disk but not seen in
/// the walk are stale and should be pruned).
struct WalkContext<'a> {
    docs: &'a mut BTreeMap<String, ParsedDoc>,
    files_visited: &'a mut usize,
    noncanonical_skipped: &'a mut Vec<PathBuf>,
    diagnostics: &'a mut Vec<Finding>,
    cache: Option<&'a mut IngestCache>,
    stats: &'a mut CacheStats,
    visited_paths: &'a mut BTreeSet<String>,
}

/// Recursive walk. `root` is the original ingest root (for relative-path
/// rendering elsewhere); `cur` is the directory being walked now;
/// `depth` is 0 at the root call and increments per descent.
///
/// Wave 12 packs threaded state into a single `WalkContext` borrow —
/// the previous loose-positional shape had outgrown clippy's argument-
/// count limit. See `WalkContext` for the cache/stats wiring.
fn walk_collect(root: &Path, cur: &Path, depth: usize, ctx: &mut WalkContext<'_>) {
    if depth > WALK_DEPTH_CAP {
        // Adversarial review conf 80: hard cap on recursion. Emit one
        // warning per offending subtree and bail before any read_dir.
        ctx.diagnostics.push(Finding {
            file: cur.to_path_buf(),
            line: None,
            severity: Severity::Warning,
            kind: FindingKind::WalkDepthExceeded,
            message: format!(
                "walk depth {depth} exceeds cap {WALK_DEPTH_CAP}; \
                 subtree skipped (pathological input guard)"
            ),
            resolved_owner: None,
        });
        return;
    }
    let entries = match std::fs::read_dir(cur) {
        Ok(it) => it,
        Err(_) => return, // unreadable dir folds into "skip" — failure-closed
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = match path.file_name().and_then(|s| s.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };
        // Stat WITHOUT following symlinks to avoid an infinite-loop cycle
        // via a self-symlink. `symlink_metadata` returns the link itself.
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            // Reject symlinks during the walk — Wave 1 scope.
            continue;
        }
        if ft.is_dir() {
            if should_skip_dir(&name) {
                continue;
            }
            walk_collect(root, &path, depth + 1, ctx);
            continue;
        }
        if !ft.is_file() {
            // FIFO / device / socket. Fold-into-skip (FIFO DoS guard
            // pattern, matches the cli's `is_regular_file`).
            continue;
        }
        *ctx.files_visited += 1;
        if !name.ends_with(".md") {
            continue;
        }
        let stem = &name[..name.len() - 3];
        if !looks_like_formal_doc(stem) {
            continue;
        }
        // Must live under a `requirements|decisions|research|design` ancestor
        // ANYWHERE on the path (not just immediate parent) — advisor #4.
        if !under_formal_ancestor(&path, root) {
            // Product review conf 83: file looks formal but
            // lives outside the canonical ancestor convention. Record
            // it for the noncanonical-skip Info finding emitted after
            // the walk; do NOT add it to `docs` (behavior unchanged).
            ctx.noncanonical_skipped.push(path.clone());
            continue;
        }
        let doc_type = match &stem[..3] {
            "REQ" => DocType::Req,
            "DEC" => DocType::Dec,
            "RES" => DocType::Res,
            "DES" => DocType::Des,
            _ => continue,
        };

        // Wave 12 — per-doc parse cache lookup.
        //
        // Lookup key is the path's lossy string form (the cache file uses
        // `BTreeMap<String, CacheEntry>`; absolute paths are emitted by
        // the walk's `path` and are stable across runs against the same
        // root). `path.display().to_string()` matches the JSON
        // serializer's path-emission rule.
        let path_key = path.display().to_string();
        // Current on-disk metadata for HIT/MISS decision. `mtime` may be
        // pre-epoch on a misconfigured clock — store as i64 to round-
        // trip cleanly through JSON without panicking. `len` is u64
        // straight from the OS.
        let cur_mtime: i64 = meta
            .modified()
            .ok()
            .map(|t| match t.duration_since(std::time::UNIX_EPOCH) {
                Ok(d) => d.as_secs() as i64,
                Err(e) => -(e.duration().as_secs() as i64),
            })
            .unwrap_or(0);
        let cur_len: u64 = meta.len();

        // Read file once. Both the HIT-verification hash and the MISS
        // parse_document() path need the bytes; reading twice would
        // halve the cache's purpose (parse-skip without IO-skip is
        // still a win, but a double-read would erase it).
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(_) => continue,
        };
        let cur_hash = fnv1a64_hex_bytes(text.as_bytes());

        // Mark this path as visited regardless of HIT/MISS so the
        // post-walk delete sweep doesn't drop the entry we're about to
        // write/refresh.
        if ctx.cache.is_some() {
            ctx.visited_paths.insert(path_key.clone());
        }

        let doc = if let Some(cache) = ctx.cache.as_deref_mut() {
            if let Some(entry) = cache.entries.get(&path_key) {
                if entry.mtime == cur_mtime && entry.len == cur_len && entry.hash == cur_hash {
                    // HIT — reuse the cached ParsedDoc. Skip
                    // parse_document entirely. We still re-read +
                    // hashed above (the verification cost is the
                    // spec's deliberate trade — paranoid against
                    // same-size in-place edits with preserved mtime).
                    ctx.stats.hits += 1;
                    entry.parsed.clone()
                } else {
                    // MISS due to mtime/len/hash mismatch — re-parse,
                    // refresh entry.
                    ctx.stats.misses += 1;
                    let parsed = parse_document(path.clone(), doc_type, &text);
                    cache.entries.insert(
                        path_key.clone(),
                        CacheEntry {
                            mtime: cur_mtime,
                            len: cur_len,
                            hash: cur_hash,
                            parsed: parsed.clone(),
                        },
                    );
                    parsed
                }
            } else {
                // MISS due to no prior entry — fresh parse, insert.
                ctx.stats.misses += 1;
                let parsed = parse_document(path.clone(), doc_type, &text);
                cache.entries.insert(
                    path_key.clone(),
                    CacheEntry {
                        mtime: cur_mtime,
                        len: cur_len,
                        hash: cur_hash,
                        parsed: parsed.clone(),
                    },
                );
                parsed
            }
        } else {
            // No cache — legacy parse-always path. Behavior identical
            // to pre-Wave-12: parse_document runs on every visit.
            parse_document(path.clone(), doc_type, &text)
        };

        // Use id from frontmatter if present, else the filename stem prefix
        // (e.g. "REQ-RAKI-001-foo" -> "REQ-RAKI-001").
        let id = doc
            .frontmatter
            .get_scalar("id")
            .map(|s| strip_quotes(s).trim().to_string())
            .unwrap_or_else(|| id_from_stem(stem));
        // Adversarial review conf 85: previously `docs.insert(id, doc)`
        // silently overwrote on collision (last-write-wins, data-loss).
        // Now: keep the first-seen document, emit a Severity::Error
        // finding citing both file paths so the operator can dedupe at
        // source. `read_dir` order is filesystem-dependent — name that
        // in the message so "first" isn't read as deterministic.
        if let Some(existing) = ctx.docs.get(&id) {
            ctx.diagnostics.push(Finding {
                file: path.clone(),
                line: None,
                severity: Severity::Error,
                kind: FindingKind::DuplicateId,
                message: format!(
                    "duplicate id `{id}`: this file (`{}`) collides with \
                     previously-seen `{}`; kept the previously-seen one \
                     (read_dir order is filesystem-dependent — dedupe at source)",
                    path.display(),
                    existing.path.display()
                ),
                resolved_owner: None,
            });
            continue;
        }
        ctx.docs.insert(id, doc);
    }
}

/// FNV-1a 64-bit hash of raw bytes, formatted as 16 lowercase hex
/// digits. Byte-identical to the `fnv1a64_hex` helper in
/// `crates/hueraki-cli/src/main.rs` — same offset basis
/// (`0xcbf29ce484222325`) and prime (`0x100000001b3`). Duplicated here
/// rather than re-exported so `hueraki-ingest` remains a leaf crate
/// with no upward-pointing dependencies (the CLI depends on the
/// library, not vice versa — see Cargo.toml).
fn fnv1a64_hex_bytes(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// True iff `stem` matches the canonical formal-doc id pattern:
/// `^(REQ|DEC|RES|DES)-([A-Z][A-Z0-9]*-)+\d+(-[a-z0-9-]+)?$`.
///
/// The `[A-Z][A-Z0-9]*-)+` chunk admits real corpus shapes that span
/// multiple uppercase segments — `XPROD-INV`, `OPENFGA-RS`,
/// `DRAFT-DF`, `DARKFACTORY`, plain `APEX` — without an enumeration of
/// product codes.
fn looks_like_formal_doc(stem: &str) -> bool {
    // Hand-rolled because regex is a forbidden dependency.
    let bytes = stem.as_bytes();
    // Prefix.
    let prefix_ok = bytes.len() >= 4
        && (stem.starts_with("REQ-")
            || stem.starts_with("DEC-")
            || stem.starts_with("RES-")
            || stem.starts_with("DES-"));
    if !prefix_ok {
        return false;
    }
    let rest = &stem[4..];
    // Walk uppercase chunks: each is `[A-Z][A-Z0-9]*` followed by `-`,
    // and we need ≥1 of them before the digits.
    let mut i = 0usize;
    let rb = rest.as_bytes();
    let mut saw_chunk = false;
    while i < rb.len() {
        if !rb[i].is_ascii_uppercase() {
            break;
        }
        // chunk start; consume [A-Z0-9]+
        let start = i;
        i += 1;
        while i < rb.len() && (rb[i].is_ascii_uppercase() || rb[i].is_ascii_digit()) {
            i += 1;
        }
        if i >= rb.len() || rb[i] != b'-' {
            // chunk must be followed by `-`. If not, bail — unless the
            // chunk is actually the leading-zero NNN we expect (handled
            // below by the digit walk).
            // Reset i to `start` so the digit walker can try.
            i = start;
            break;
        }
        // Was this an all-digit chunk? Then it's actually the NNN, not a
        // product-code chunk. Rewind.
        let chunk = &rest[start..i];
        if chunk.bytes().all(|b| b.is_ascii_digit()) {
            i = start;
            break;
        }
        i += 1; // consume the `-`
        saw_chunk = true;
    }
    if !saw_chunk {
        return false;
    }
    // Now expect digits (NNN).
    let digits_start = i;
    while i < rb.len() && rb[i].is_ascii_digit() {
        i += 1;
    }
    if i == digits_start {
        return false;
    }
    // Optional tail: `-[a-z0-9-]+`
    if i == rb.len() {
        return true;
    }
    if rb[i] != b'-' {
        return false;
    }
    i += 1;
    if i == rb.len() {
        return false;
    }
    while i < rb.len() {
        let c = rb[i];
        if !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-') {
            return false;
        }
        i += 1;
    }
    true
}

/// True iff some ancestor of `path` (within `root`) has a name in
/// `{requirements, decisions, research, design}`.
fn under_formal_ancestor(path: &Path, root: &Path) -> bool {
    let mut cur = path.parent();
    while let Some(p) = cur {
        if p == root {
            return false;
        }
        if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
            if matches!(name, "requirements" | "decisions" | "research" | "design") {
                return true;
            }
        }
        cur = p.parent();
    }
    false
}

/// Extract the canonical formal-doc id from a filesystem path. Returns
/// `Some(id)` when the path's filename stem starts with a recognized
/// document-type prefix (`REQ-` / `DEC-` / `RES-` / `DES-`) followed by
/// the id pattern (`<PRODUCT>-<NNN>` plus optional kebab tail), `None`
/// otherwise.
///
/// REQ-RAKI-001 Wave 10: used by `raki drift --from A --to B` (`main.rs`) to bucket
/// diagnostic findings by doc id when computing the `discovery.changed`
/// set. Public so the CLI doesn't have to replicate the id-extraction
/// logic that already lives next to ingest's discovery walk; replication
/// would be a drift surface (the id-pattern rules have evolved per
/// `looks_like_formal_doc`'s comment block — XPROD-INV, OPENFGA-RS,
/// DARKFACTORY — and the diff command must stay in lockstep).
pub fn doc_id_from_path(path: &std::path::Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    if !(stem.starts_with("REQ-")
        || stem.starts_with("DEC-")
        || stem.starts_with("RES-")
        || stem.starts_with("DES-"))
    {
        return None;
    }
    Some(id_from_stem(stem))
}

/// Extract the canonical id prefix from a filename stem (e.g.
/// `REQ-RAKI-001-foo` -> `REQ-RAKI-001`).
fn id_from_stem(stem: &str) -> String {
    let bytes = stem.as_bytes();
    let mut chunks = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let start = i;
        while i < bytes.len() && bytes[i] != b'-' {
            i += 1;
        }
        chunks += 1;
        // The id ends after the all-digit NNN chunk.
        let chunk = &stem[start..i];
        if chunks >= 3 && chunk.bytes().all(|b| b.is_ascii_digit()) {
            return stem[..i].to_string();
        }
        if i < bytes.len() {
            i += 1;
        }
    }
    stem.to_string()
}

// ============================================================================
// Wave 14 — README-driven discovery extension
// ============================================================================

/// Canonical formal-doc subfolder names. A top-level directory under
/// `root` is treated as a "product" iff it contains at least one of
/// these subfolders (relaxed product-shape rule per Wave 14 spec).
const PRODUCT_SHAPE_SUBFOLDERS: &[&str] = &["requirements", "decisions", "research", "design"];

/// True iff `dir` contains at least one of [`PRODUCT_SHAPE_SUBFOLDERS`]
/// at the immediate-child level. Walks `read_dir(dir)` once; bails on
/// the first match.
fn dir_looks_like_product(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            if let Some(name) = entry.file_name().to_str() {
                if PRODUCT_SHAPE_SUBFOLDERS.contains(&name) {
                    return true;
                }
            }
        }
    }
    false
}

/// Scan `<root>/<product>/README.md` (one level deep only) and emit one
/// synthetic [`ReadmeSeed`] per H2 (`^## `) heading. Per Wave 14 spec:
///
/// * README.md ONLY (not README.rst, not README without extension).
/// * Top-level product directory only — recursive subfolder READMEs are
///   skipped.
/// * Product = top-level dir containing at least one of
///   [`PRODUCT_SHAPE_SUBFOLDERS`] OR (defense-in-depth) is NOT in the
///   walker's [`SKIP_DIR_NAMES`] / `superseded-*` exclusion list.
/// * Invalid UTF-8 → one `ReadmeReadError` Info finding + skip.
///
/// Mutates `report.readme_seeds`, `report.discovery.readmes_visited`,
/// `report.discovery.readme_seeds`, `report.discovery.readme`, and
/// pushes findings into `report.diagnostics` for any read failures.
///
/// Determinism: directory iteration is collected into a sorted `Vec`
/// before processing so two runs against the same corpus produce
/// identical seed insertion order.
fn discover_readmes(root: &Path, report: &mut IngestReport) {
    // Collect + sort top-level product candidates so two runs produce
    // identical diagnostic emission order. `read_dir` order is
    // filesystem-dependent; the deterministic sort eliminates that.
    let mut products: Vec<(String, PathBuf)> = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        let name = match entry.file_name().into_string() {
            Ok(s) => s,
            Err(_) => continue,
        };
        // Reuse the walker's skip rule (drafts, .git, .fleet-worktrees,
        // node_modules, target, .release-bin, .hueraki, dotfiles,
        // `superseded-*`). Same predicate so the README pass cannot
        // pick up a directory the walker excludes from formal-doc
        // discovery — symmetry matters when an operator is reasoning
        // about "what did this run see".
        if should_skip_dir(&name) {
            continue;
        }
        let dir = entry.path();
        if !dir_looks_like_product(&dir) {
            continue;
        }
        products.push((name, dir));
    }
    products.sort_by(|a, b| a.0.cmp(&b.0));

    for (product, dir) in products {
        let readme_path = dir.join("README.md");
        // Stat the path explicitly so a symlinked README is treated
        // identically to a regular-file README; we want operators with
        // workspace-symlinked READMEs (rare but real on monorepos) to
        // see the same behavior. `is_file` follows symlinks.
        if !readme_path.is_file() {
            continue;
        }
        let text = match std::fs::read_to_string(&readme_path) {
            Ok(t) => t,
            Err(err) => {
                // Invalid UTF-8 / permission-denied / IO error: one
                // Severity::Info finding + skip. ReadmeReadError is
                // operator-routed (not owner-routed) — see
                // is_owner_routed match.
                report.diagnostics.push(Finding {
                    file: readme_path.clone(),
                    line: None,
                    severity: Severity::Info,
                    kind: FindingKind::ReadmeReadError,
                    message: format!(
                        "--include-readmes: could not read `{}` (product \
                         `{product}`): {err}; skipped",
                        readme_path.display()
                    ),
                    resolved_owner: None,
                });
                continue;
            }
        };
        report.discovery.readmes_visited += 1;
        for (_line_no, heading) in extract_h2_headings(&text) {
            let hash8 = readme_seed_hash8(&heading);
            let seed_id = format!(
                "README-{}-{}",
                product.to_ascii_uppercase().replace('-', "_"),
                hash8
            );
            let seed = ReadmeSeed {
                path: readme_path.clone(),
                product: product.clone(),
                heading,
                hash8,
            };
            // First-seen wins on duplicate hash collision (same H2 text
            // in the same product). Matches the formal-doc duplicate-id
            // policy — first-write-wins, but for Readme we don't emit a
            // diagnostic (a collision here is structurally an authoring
            // signal, not a hygiene break; the same H2 twice in the
            // same README is rare and benign).
            report.readme_seeds.entry(seed_id).or_insert(seed);
        }
    }
    report.discovery.readme_seeds = report.readme_seeds.len();
    report.discovery.readme = report.readme_seeds.len();
}

/// Extract every H2 (`^## `) heading from a Markdown body. Returns
/// `(line_no, trimmed_heading_text)` tuples in source order. Headings
/// inside fenced code blocks (lines between ```` ``` ```` / ```` ~~~ ````
/// markers) are excluded — a README that pastes an example doc body
/// would otherwise leak code-block lines into the seed set.
///
/// Matches `## ` (level-2 ATX). Does NOT match `###`, `#`, or setext.
/// Setext is rare in modern README.md; ATX is the convention
/// (per `requirements/conventions/doc-conventions.md`).
fn extract_h2_headings(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut in_code_block = false;
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block {
            continue;
        }
        if let Some(rest) = line.strip_prefix("## ") {
            let heading = rest.trim().to_string();
            if !heading.is_empty() {
                out.push((idx + 1, heading));
            }
        }
    }
    out
}

/// First 8 lowercase-hex digits of the FNV-1a 64-bit hash of `heading`.
/// Used as the `<HASH8>` segment of a Readme seed id. Deterministic
/// across runs; collision-tolerant at the portfolio-overview grain.
fn readme_seed_hash8(heading: &str) -> String {
    let full = fnv1a64_hex_bytes(heading.as_bytes());
    full[..8].to_string()
}

// ============================================================================
// Document parsing (frontmatter + body)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDoc {
    pub path: PathBuf,
    pub doc_type: DocType,
    pub frontmatter: Frontmatter,
    /// Section headings as `(level, text, line_number)`. Used for AC6
    /// required-section check.
    pub sections: Vec<(usize, String, usize)>,
    /// Markdown body link targets `(target, line)`. Only local `.md`
    /// targets are stored (used for broken-reference check); external
    /// `http(s)://` and `#anchor` are excluded.
    pub local_links: Vec<(String, usize)>,
}

/// Minimal frontmatter store. Scalar values are unwrapped strings,
/// block scalars (`>` and `|`) are stored as a single concatenated
/// string, lists are stored as `Vec<String>`. Per advisor #2:
/// `>` and `|` MUST be recognized (not just rejected) so subsequent
/// fields parse correctly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frontmatter {
    /// Insertion-ordered for line-of lookup. Keys are case-sensitive.
    entries: Vec<FmEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FmEntry {
    key: String,
    line: usize,
    value: FmValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FmValue {
    /// Plain scalar (possibly quoted in source — quotes stripped).
    Scalar(String),
    /// Block scalar (`>` or `|`) — folded into one string.
    Block(String),
    /// List of strings (flow `[a, b]` or block `- a / - b`).
    List(Vec<String>),
    /// Empty list `[]` or no body (treated as Some-ness signal).
    EmptyList,
    /// YAML `null` — distinguishes "field present but explicitly
    /// null" from "field absent". Used for `superseded_by: null` etc.
    Null,
}

impl Frontmatter {
    pub fn get_scalar(&self, key: &str) -> Option<&String> {
        for e in &self.entries {
            if e.key == key {
                match &e.value {
                    FmValue::Scalar(s) | FmValue::Block(s) => return Some(s),
                    _ => return None,
                }
            }
        }
        None
    }
    pub fn has_field(&self, key: &str) -> bool {
        self.entries.iter().any(|e| e.key == key)
    }
    pub fn line_of(&self, key: &str) -> Option<usize> {
        self.entries.iter().find(|e| e.key == key).map(|e| e.line)
    }
    pub fn get_list(&self, key: &str) -> Vec<String> {
        for e in &self.entries {
            if e.key == key {
                match &e.value {
                    FmValue::List(v) => return v.clone(),
                    FmValue::EmptyList | FmValue::Null => return Vec::new(),
                    FmValue::Scalar(s) | FmValue::Block(s) => {
                        // Tolerate a comma-separated scalar fallback.
                        if s.is_empty() {
                            return Vec::new();
                        }
                        return s
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                    }
                }
            }
        }
        Vec::new()
    }
}

fn parse_document(path: PathBuf, doc_type: DocType, text: &str) -> ParsedDoc {
    let (frontmatter, body_offset_line) = parse_frontmatter(text);
    let (sections, local_links) = parse_body(text, body_offset_line);
    ParsedDoc {
        path,
        doc_type,
        frontmatter,
        sections,
        local_links,
    }
}

/// Splits the leading `---\n…\n---\n` frontmatter (per
/// `doc-conventions.md` §"Frontmatter") and parses it minimally.
/// Returns the frontmatter plus the 1-indexed line number where the
/// body starts (so body parsing can report absolute line numbers).
fn parse_frontmatter(text: &str) -> (Frontmatter, usize) {
    let mut fm = Frontmatter::default();
    let mut lines = text.lines();
    let first = match lines.next() {
        Some(s) => s,
        None => return (fm, 1),
    };
    if first.trim() != "---" {
        // No frontmatter — return empty, body starts at line 1.
        return (fm, 1);
    }
    // Collect frontmatter lines until the closing `---`.
    let mut fm_lines: Vec<(usize, String)> = Vec::new();
    let mut line_no = 1usize; // first was line 1
    let mut closed = false;
    let mut body_start = 1usize;
    for line in lines {
        line_no += 1;
        if line.trim() == "---" {
            closed = true;
            body_start = line_no + 1;
            break;
        }
        fm_lines.push((line_no, line.to_string()));
    }
    if !closed {
        // Malformed frontmatter — bail, body starts at the original first line.
        return (Frontmatter::default(), 1);
    }
    parse_frontmatter_lines(&fm_lines, &mut fm);
    (fm, body_start)
}

/// Tiny YAML-ish parser. Supports:
///   - `key: value`
///   - `key: "quoted"` / `key: 'quoted'`
///   - `key: null`
///   - `key: []`
///   - `key: [a, b, "c, d"]` (commas inside quotes preserved)
///   - `key:` followed by `- item` indented lines
///   - `key: >` / `key: |` followed by indented continuation (folded
///     into a single string; line breaks become spaces for `>`,
///     preserved as newlines for `|`).
///
/// Comments (`# …`) are stripped from unquoted scalar values.
fn parse_frontmatter_lines(lines: &[(usize, String)], out: &mut Frontmatter) {
    let mut i = 0usize;
    while i < lines.len() {
        let (line_no, raw) = &lines[i];
        // Skip blank + comment lines.
        let trimmed = raw.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        // Determine indent of this key line.
        let key_indent = raw.len() - trimmed.len();
        // Only top-level (indent 0) lines start a new key in our model.
        if key_indent > 0 {
            i += 1;
            continue;
        }
        let Some(colon) = trimmed.find(':') else {
            i += 1;
            continue;
        };
        let key = trimmed[..colon].trim().to_string();
        if key.is_empty() {
            i += 1;
            continue;
        }
        let rest = trimmed[colon + 1..].trim();
        i += 1;
        // Block scalar `>` or `|`.
        if rest == ">" || rest == "|" {
            let fold_newlines = rest == "|";
            let mut buf = String::new();
            while i < lines.len() {
                let (_, cont) = &lines[i];
                let cont_trim = cont.trim_start();
                if cont_trim.is_empty() {
                    // Blank line — preserved.
                    if !buf.is_empty() {
                        if fold_newlines {
                            buf.push('\n');
                        } else {
                            buf.push(' ');
                        }
                    }
                    i += 1;
                    continue;
                }
                let indent = cont.len() - cont_trim.len();
                if indent == 0 {
                    break;
                }
                if !buf.is_empty() {
                    if fold_newlines {
                        buf.push('\n');
                    } else {
                        buf.push(' ');
                    }
                }
                buf.push_str(cont_trim);
                i += 1;
            }
            out.entries.push(FmEntry {
                key,
                line: *line_no,
                value: FmValue::Block(buf),
            });
            continue;
        }
        // List (flow `[…]`).
        if rest.starts_with('[') && rest.ends_with(']') {
            let inner = &rest[1..rest.len() - 1];
            if inner.trim().is_empty() {
                out.entries.push(FmEntry {
                    key,
                    line: *line_no,
                    value: FmValue::EmptyList,
                });
                continue;
            }
            let items = split_csv_respecting_quotes(inner);
            out.entries.push(FmEntry {
                key,
                line: *line_no,
                value: FmValue::List(items),
            });
            continue;
        }
        // Empty after colon — could be a block list following.
        if rest.is_empty() {
            // Lookahead: collect `- item` lines (indented).
            let mut items: Vec<String> = Vec::new();
            while i < lines.len() {
                let (_, cont) = &lines[i];
                let cont_trim = cont.trim_start();
                if cont_trim.is_empty() {
                    i += 1;
                    continue;
                }
                let indent = cont.len() - cont_trim.len();
                if indent == 0 {
                    break;
                }
                if let Some(rem) = cont_trim.strip_prefix("- ") {
                    items.push(strip_quotes(rem).trim().to_string());
                    i += 1;
                    continue;
                }
                if cont_trim == "-" {
                    items.push(String::new());
                    i += 1;
                    continue;
                }
                // Indented but not a `-` line — break (covers nested maps,
                // which Wave 1 doesn't model).
                break;
            }
            if items.is_empty() {
                out.entries.push(FmEntry {
                    key,
                    line: *line_no,
                    value: FmValue::Null,
                });
            } else {
                out.entries.push(FmEntry {
                    key,
                    line: *line_no,
                    value: FmValue::List(items),
                });
            }
            continue;
        }
        // Plain scalar — strip inline trailing `# comment` only when not in quotes.
        let scalar_src = strip_trailing_comment(rest);
        let value_str = strip_quotes(scalar_src.trim()).to_string();
        let value = if value_str == "null" || value_str == "~" {
            FmValue::Null
        } else {
            FmValue::Scalar(value_str)
        };
        out.entries.push(FmEntry {
            key,
            line: *line_no,
            value,
        });
    }
}

/// Strip a trailing `# …` comment outside quoted regions.
fn strip_trailing_comment(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    for (i, b) in bytes.iter().enumerate() {
        match *b {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single && !in_double && (i == 0 || bytes[i - 1].is_ascii_whitespace()) => {
                // Comment must be preceded by whitespace to be a comment.
                return s[..i].trim_end();
            }
            _ => {}
        }
    }
    s
}

fn split_csv_respecting_quotes(s: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    for ch in s.chars() {
        match ch {
            '\'' if !in_double => {
                in_single = !in_single;
            }
            '"' if !in_single => {
                in_double = !in_double;
            }
            ',' if !in_single && !in_double => {
                items.push(strip_quotes(cur.trim()).trim().to_string());
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(ch);
    }
    if !cur.trim().is_empty() {
        items.push(strip_quotes(cur.trim()).trim().to_string());
    }
    items.into_iter().filter(|s| !s.is_empty()).collect()
}

fn strip_quotes(s: &str) -> &str {
    let s = s.trim();
    if s.len() >= 2 {
        let bytes = s.as_bytes();
        if (bytes[0] == b'"' && bytes[s.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[s.len() - 1] == b'\'')
        {
            return &s[1..s.len() - 1];
        }
    }
    s
}

/// `(level, title, line_no)` — heading level 1-6, title text, absolute
/// line number in the source file.
type SectionTriple = (usize, String, usize);
/// `(target, line_no)` — a local `.md` link target and the line where
/// it was found.
type LinkRef = (String, usize);

/// Parse body sections + local-link references. `body_offset_line` is
/// the 1-indexed line number of the FIRST body line, used to convert
/// the body-local iterator index into the absolute file line number.
fn parse_body(text: &str, body_offset_line: usize) -> (Vec<SectionTriple>, Vec<LinkRef>) {
    let mut sections = Vec::new();
    let mut links: Vec<(String, usize)> = Vec::new();
    let mut in_fence = false;
    // Skip everything before the body offset.
    let lines: Vec<&str> = text.lines().collect();
    let body_start_idx = body_offset_line.saturating_sub(1);
    for (i, line) in lines.iter().enumerate().skip(body_start_idx) {
        let abs_line = i + 1;
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('#') {
            let mut level = 1usize;
            let mut rem = rest;
            while let Some(r) = rem.strip_prefix('#') {
                level += 1;
                rem = r;
            }
            if level <= 6 && rem.starts_with(' ') {
                let title = rem.trim().to_string();
                sections.push((level, title, abs_line));
                continue;
            }
        }
        // Local-link extraction: `[text](target)` with `target` ending
        // in `.md` and not a URL scheme.
        extract_local_links(line, abs_line, &mut links);
    }
    (sections, links)
}

fn extract_local_links(line: &str, line_no: usize, out: &mut Vec<(String, usize)>) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'[' {
            i += 1;
            continue;
        }
        // Skip `[…]` text.
        let lb = i;
        let mut depth = 1usize;
        i += 1;
        while i < bytes.len() && depth > 0 {
            match bytes[i] {
                b'[' => depth += 1,
                b']' => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        if depth != 0 {
            // Unbalanced — skip from after the original `[`.
            i = lb + 1;
            continue;
        }
        // Expect `(` immediately.
        if i >= bytes.len() || bytes[i] != b'(' {
            continue;
        }
        i += 1;
        let target_start = i;
        let mut p = 1usize;
        while i < bytes.len() && p > 0 {
            match bytes[i] {
                b'(' => p += 1,
                b')' => p -= 1,
                _ => {}
            }
            if p == 0 {
                break;
            }
            i += 1;
        }
        if p != 0 || i <= target_start {
            continue;
        }
        let target = &line[target_start..i];
        i += 1; // consume `)`
                // Filter: only `.md` references that are NOT URL schemes.
        let trimmed = target.trim();
        // Strip optional title `(target "Title")`.
        let target_only = trimmed.split_whitespace().next().unwrap_or(trimmed);
        if target_only.starts_with("http://") || target_only.starts_with("https://") {
            continue;
        }
        if target_only.starts_with('#') {
            continue;
        }
        if target_only.contains("mailto:") {
            continue;
        }
        // Drop fragment (`#anchor`) before existence check.
        let path = target_only.split('#').next().unwrap_or(target_only);
        if !path.ends_with(".md") {
            continue;
        }
        out.push((path.to_string(), line_no));
    }
}

// ============================================================================
// alignment.toml parser (AC2/AC3)
// ============================================================================

struct AlignmentParsed {
    owners: BTreeMap<String, String>,
    priority_map: BTreeMap<String, String>,
}

/// Tiny TOML-ish parser, single-file, hand-rolled. Handles:
///   - `[section.name]` headers (kept as the full dotted string)
///   - `key = "string"` and `key = 'string'`
///   - `# comment` lines
///
/// All inline-table / array-table / nested forms are unsupported and
/// ignored. Per advisor #3: `[owners.alice]` is treated as a flat
/// section name; we iterate sections whose name starts with `owners.`.
fn parse_alignment_toml(text: &str) -> AlignmentParsed {
    let mut owners: BTreeMap<String, String> = BTreeMap::new();
    let mut priority_map: BTreeMap<String, String> = BTreeMap::new();
    let mut cur_section: Option<String> = None;
    let mut owner_handle: Option<String> = None;
    let mut owner_email: Option<String> = None;
    let flush_owner = |owners: &mut BTreeMap<String, String>,
                       handle: &mut Option<String>,
                       email: &mut Option<String>| {
        if let (Some(h), Some(e)) = (handle.clone(), email.clone()) {
            owners.insert(h, e);
        }
        *handle = None;
        *email = None;
    };
    let new_section = |s: String,
                       cur: &mut Option<String>,
                       owners: &mut BTreeMap<String, String>,
                       handle: &mut Option<String>,
                       email: &mut Option<String>| {
        // Section change → flush in-flight owner.
        if cur
            .as_deref()
            .map(|s| s.starts_with("owners."))
            .unwrap_or(false)
        {
            flush_owner(owners, handle, email);
        }
        *cur = Some(s);
    };
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && !line.starts_with("[[") {
            let inside = &line[1..line.len() - 1].trim();
            new_section(
                inside.to_string(),
                &mut cur_section,
                &mut owners,
                &mut owner_handle,
                &mut owner_email,
            );
            continue;
        }
        // key = value
        let Some(eq) = line.find('=') else { continue };
        let key = line[..eq].trim();
        let val_src = line[eq + 1..].trim();
        let val = strip_quotes(strip_trailing_comment(val_src).trim()).to_string();
        match cur_section.as_deref() {
            Some(s) if s.starts_with("owners.") => match key {
                "handle" => owner_handle = Some(val),
                "email" => owner_email = Some(val),
                _ => {}
            },
            Some("priority_map") => {
                priority_map.insert(key.to_ascii_lowercase(), val);
            }
            _ => {}
        }
    }
    // Final flush.
    flush_owner(&mut owners, &mut owner_handle, &mut owner_email);
    AlignmentParsed {
        owners,
        priority_map,
    }
}

// ============================================================================
// AC6 — schema + link diagnostics
// ============================================================================

const REQ_REQUIRED_FRONTMATTER: &[&str] = &[
    "id", "title", "status", "scope", "priority", "owner", "audience", "outcome",
];
const DEC_REQUIRED_FRONTMATTER: &[&str] =
    &["id", "title", "status", "scope", "date", "owner", "affects"];
const RES_REQUIRED_FRONTMATTER: &[&str] = &["id", "title", "status", "scope", "created", "owner"];
const DES_REQUIRED_FRONTMATTER: &[&str] = &[
    "id",
    "title",
    "status",
    "scope",
    "design_type",
    "owner",
    "for_req",
];

const REQ_REQUIRED_SECTIONS: &[&str] = &[
    "Summary",
    "Target audience",
    "Outcome",
    "Problem and evidence",
    "Capability overview",
    "Acceptance criteria",
    "Demo plan",
    "Dependencies",
    "Decisions",
    "Constraints",
    "References",
];
const DEC_REQUIRED_SECTIONS: &[&str] = &["Context", "Decision", "Consequences", "Related"];
const RES_REQUIRED_SECTIONS: &[&str] = &[
    "Summary",
    "Motivation",
    "Findings",
    "Implications for products",
    "References",
];
const DES_REQUIRED_SECTIONS: &[&str] = &[
    "Summary",
    "Objective and scope",
    "Design type and format",
    "Artifact",
    "Acceptance criteria",
    "References",
];

fn required_frontmatter_for(t: DocType) -> &'static [&'static str] {
    match t {
        DocType::Req => REQ_REQUIRED_FRONTMATTER,
        DocType::Dec => DEC_REQUIRED_FRONTMATTER,
        DocType::Res => RES_REQUIRED_FRONTMATTER,
        DocType::Des => DES_REQUIRED_FRONTMATTER,
        // Wave 14 — Readme seeds have no frontmatter schema (synthetic
        // claim seeds from H2 headings; no per-doc YAML envelope).
        DocType::Readme => &[],
    }
}
fn required_sections_for(t: DocType) -> &'static [&'static str] {
    match t {
        DocType::Req => REQ_REQUIRED_SECTIONS,
        DocType::Dec => DEC_REQUIRED_SECTIONS,
        DocType::Res => RES_REQUIRED_SECTIONS,
        DocType::Des => DES_REQUIRED_SECTIONS,
        // Wave 14 — Readme seeds have no required-section schema.
        DocType::Readme => &[],
    }
}

fn check_required_frontmatter(
    doc: &ParsedDoc,
    owners: &BTreeMap<String, String>,
    out: &mut Vec<Finding>,
) {
    let resolved = resolve_owner(doc, owners);
    for required in required_frontmatter_for(doc.doc_type) {
        if !doc.frontmatter.has_field(required) {
            out.push(Finding {
                file: doc.path.clone(),
                line: None,
                severity: Severity::Error,
                kind: FindingKind::MissingFrontmatterField,
                message: format!(
                    "{} missing required frontmatter field `{required}`",
                    doc.doc_type.as_str()
                ),
                resolved_owner: resolved.clone(),
            });
        }
    }
}

fn check_required_sections(
    doc: &ParsedDoc,
    owners: &BTreeMap<String, String>,
    out: &mut Vec<Finding>,
) {
    let resolved = resolve_owner(doc, owners);
    let have: BTreeSet<&str> = doc
        .sections
        .iter()
        .filter(|(lvl, _, _)| *lvl == 2)
        .map(|(_, t, _)| t.as_str())
        .collect();
    for required in required_sections_for(doc.doc_type) {
        if !have.contains(required) {
            out.push(Finding {
                file: doc.path.clone(),
                line: None,
                severity: Severity::Warning,
                kind: FindingKind::MissingRequiredSection,
                message: format!(
                    "{} missing required section `## {required}`",
                    doc.doc_type.as_str()
                ),
                resolved_owner: resolved.clone(),
            });
        }
    }
}

fn check_broken_references(
    doc: &ParsedDoc,
    owners: &BTreeMap<String, String>,
    out: &mut Vec<Finding>,
) {
    let resolved = resolve_owner(doc, owners);
    let doc_dir = doc.path.parent().unwrap_or(Path::new("."));
    for (target, line) in &doc.local_links {
        let resolved_path = doc_dir.join(target);
        // We don't `canonicalize` — the link is broken when the file
        // doesn't exist at the joined path.
        if !resolved_path.exists() {
            out.push(Finding {
                file: doc.path.clone(),
                line: Some(*line),
                severity: Severity::Warning,
                kind: FindingKind::BrokenLocalReference,
                message: format!("broken local reference: `{target}`"),
                resolved_owner: resolved.clone(),
            });
        }
    }
}

/// Bidirectional-link gap second-pass. Per advisor #6: this needs the
/// full id → doc map, hence a second pass.
fn check_bidirectional_links(
    docs: &BTreeMap<String, ParsedDoc>,
    owners: &BTreeMap<String, String>,
    out: &mut Vec<Finding>,
) {
    for (id, doc) in docs.iter() {
        let resolved = resolve_owner(doc, owners);
        match doc.doc_type {
            DocType::Req => {
                // REQ.decisions: [DEC-X] requires DEC-X.affects contains REQ-id.
                for dec_id in doc.frontmatter.get_list("decisions") {
                    if let Some(target) = docs.get(&dec_id) {
                        let affects = target.frontmatter.get_list("affects");
                        if !affects.iter().any(|s| s == id) {
                            out.push(Finding {
                                file: doc.path.clone(),
                                line: doc.frontmatter.line_of("decisions"),
                                severity: Severity::Warning,
                                kind: FindingKind::BidirectionalLinkGap,
                                message: format!(
                                    "{id}.decisions includes {dec_id}, but \
                                     {dec_id}.affects does not list {id}"
                                ),
                                resolved_owner: resolved.clone(),
                            });
                        }
                    }
                }
                // REQ.derives_from / REQ.enables symmetry.
                for upstream in doc.frontmatter.get_list("derives_from") {
                    if let Some(target) = docs.get(&upstream) {
                        let enables = target.frontmatter.get_list("enables");
                        if !enables.iter().any(|s| s == id) {
                            out.push(Finding {
                                file: doc.path.clone(),
                                line: doc.frontmatter.line_of("derives_from"),
                                severity: Severity::Warning,
                                kind: FindingKind::BidirectionalLinkGap,
                                message: format!(
                                    "{id}.derives_from includes {upstream}, \
                                     but {upstream}.enables does not list {id}"
                                ),
                                resolved_owner: resolved.clone(),
                            });
                        }
                    }
                }
                // REQ.design: [DES-X] requires DES-X.for_req contains REQ-id.
                for des_id in doc.frontmatter.get_list("design") {
                    if let Some(target) = docs.get(&des_id) {
                        let for_req = target.frontmatter.get_list("for_req");
                        if !for_req.iter().any(|s| s == id) {
                            out.push(Finding {
                                file: doc.path.clone(),
                                line: doc.frontmatter.line_of("design"),
                                severity: Severity::Warning,
                                kind: FindingKind::BidirectionalLinkGap,
                                message: format!(
                                    "{id}.design includes {des_id}, but \
                                     {des_id}.for_req does not list {id}"
                                ),
                                resolved_owner: resolved.clone(),
                            });
                        }
                    }
                }
            }
            DocType::Dec => {
                // DEC.affects: [REQ-X] requires REQ-X.decisions contains DEC-id.
                for req_id in doc.frontmatter.get_list("affects") {
                    if let Some(target) = docs.get(&req_id) {
                        let decisions = target.frontmatter.get_list("decisions");
                        if !decisions.iter().any(|s| s == id) {
                            out.push(Finding {
                                file: doc.path.clone(),
                                line: doc.frontmatter.line_of("affects"),
                                severity: Severity::Warning,
                                kind: FindingKind::BidirectionalLinkGap,
                                message: format!(
                                    "{id}.affects includes {req_id}, but \
                                     {req_id}.decisions does not list {id}"
                                ),
                                resolved_owner: resolved.clone(),
                            });
                        }
                    }
                }
            }
            DocType::Des => {
                // DES.for_req: [REQ-X] requires REQ-X.design contains DES-id.
                for req_id in doc.frontmatter.get_list("for_req") {
                    if let Some(target) = docs.get(&req_id) {
                        let design = target.frontmatter.get_list("design");
                        if !design.iter().any(|s| s == id) {
                            out.push(Finding {
                                file: doc.path.clone(),
                                line: doc.frontmatter.line_of("for_req"),
                                severity: Severity::Warning,
                                kind: FindingKind::BidirectionalLinkGap,
                                message: format!(
                                    "{id}.for_req includes {req_id}, but \
                                     {req_id}.design does not list {id}"
                                ),
                                resolved_owner: resolved.clone(),
                            });
                        }
                    }
                }
            }
            DocType::Readme => {
                // Wave 14 — Readme seeds are stored in
                // `report.readme_seeds`, not in `docs`; this loop iterates
                // `docs` only, so the arm is unreachable in practice. Keep
                // an explicit no-op for exhaustiveness.
            }
            DocType::Res => {
                // RES.informs_requirements / RES.informs_decisions
                for req_id in doc.frontmatter.get_list("informs_requirements") {
                    if let Some(target) = docs.get(&req_id) {
                        let research = target.frontmatter.get_list("research");
                        if !research.iter().any(|s| s == id) {
                            out.push(Finding {
                                file: doc.path.clone(),
                                line: doc.frontmatter.line_of("informs_requirements"),
                                severity: Severity::Warning,
                                kind: FindingKind::BidirectionalLinkGap,
                                message: format!(
                                    "{id}.informs_requirements includes \
                                     {req_id}, but {req_id}.research does \
                                     not list {id}"
                                ),
                                resolved_owner: resolved.clone(),
                            });
                        }
                    }
                }
                for dec_id in doc.frontmatter.get_list("informs_decisions") {
                    if let Some(target) = docs.get(&dec_id) {
                        let research = target.frontmatter.get_list("research");
                        if !research.iter().any(|s| s == id) {
                            out.push(Finding {
                                file: doc.path.clone(),
                                line: doc.frontmatter.line_of("informs_decisions"),
                                severity: Severity::Warning,
                                kind: FindingKind::BidirectionalLinkGap,
                                message: format!(
                                    "{id}.informs_decisions includes \
                                     {dec_id}, but {dec_id}.research does \
                                     not list {id}"
                                ),
                                resolved_owner: resolved.clone(),
                            });
                        }
                    }
                }
            }
        }
    }
}

fn resolve_owner(doc: &ParsedDoc, owners: &BTreeMap<String, String>) -> Option<String> {
    let raw = doc.frontmatter.get_scalar("owner")?;
    let handle = strip_quotes(raw).trim().to_string();
    owners.get(&handle).cloned()
}

// ============================================================================
// AC6 5th subcategory — INDEX drift (Sub-wave 2a)
// ============================================================================
//
// Reconciles each product's `INDEX.md` against the discovered corpus.
// INDEX.md is the navigation manifest per
// `requirements/conventions/doc-conventions.md`; it should be
// authoritative both for per-doc tables AND the status-summary table at
// the top. Three concrete drift shapes are detected, all emitted as
// `FindingKind::IndexDrift`:
//
//   1. Missing INDEX entry — a discovered formal doc has no row in its
//      product's INDEX.md (search the INDEX file body for the doc id as
//      text).
//   2. Stale INDEX entry — INDEX.md mentions a doc id (matching the
//      formal-doc id pattern) but no discovered doc exists. Could be a
//      stale reference (file removed/renamed) OR a deliberate
//      "reserved for X" entry like xprod/INDEX.md's
//      "DEC-XPROD-022 is reserved for the packet-wrapper-elevation
//      contract". The check cannot tell which — flagged as Warning so
//      the operator decides.
//   3. Status-summary count mismatch — `## Status summary` table claims
//      one count per (type, status); discovered corpus has a different
//      count.
//
// Missing INDEX.md emits one `Severity::Info` `IndexDrift` finding per
// product (not fatal — some products may not have one yet).
//
// Per-product partitioning: products are top-level directory segments
// under `root` (e.g., `raki`, `apex`, `xprod`). The product key for a
// discovered doc is the first segment of its path relative to `root`.

/// Top-level reconcile pass.
///
/// `root` is the ingest root. `docs` is the canonical id → ParsedDoc
/// map. Drifts are appended to `diagnostics`.
fn check_index_drift(
    root: &Path,
    docs: &BTreeMap<String, ParsedDoc>,
    diagnostics: &mut Vec<Finding>,
) {
    // Group discovered docs by product (top-level segment under root).
    // Product key is the first path segment, e.g. `apex/requirements/...`
    // → `apex`. Falls through silently when no product segment can be
    // resolved (doc directly under root — not realistic in the reference
    // shape, but safe).
    let mut by_product: BTreeMap<String, Vec<(&String, &ParsedDoc)>> = BTreeMap::new();
    for (id, doc) in docs.iter() {
        let Some(product) = product_of(doc.path.as_path(), root) else {
            continue;
        };
        by_product.entry(product).or_default().push((id, doc));
    }

    // Discover INDEX.md files at root/<product>/INDEX.md only (top
    // level). Nested INDEXes (e.g. `raki/specs/INDEX.md`) are out of
    // scope for the per-product reconcile.
    for (product, prod_docs) in by_product.iter() {
        let index_path = root.join(product).join("INDEX.md");
        if !index_path.is_file() {
            // Sub-wave 2d, PM review Sub-wave 2a conf 55: suppress the
            // missing-INDEX Info for meta-directories (`cycles/`,
            // future personas, etc.) — they're cross-product
            // dashboards, not formal products. If a meta-dir DOES
            // carry an INDEX.md it's still parsed normally above.
            if META_DIR_NAMES.contains(&product.as_str()) {
                continue;
            }
            // No INDEX.md for this product — surface as one Info
            // IndexDrift finding (operator sees the gap; not fatal).
            diagnostics.push(Finding {
                file: root.join(product),
                line: None,
                severity: Severity::Info,
                kind: FindingKind::IndexDrift,
                message: format!(
                    "product `{product}` has no INDEX.md at `{}` — \
                     navigation manifest is missing per \
                     requirements/conventions/doc-conventions.md \
                     §\"Generated files: INDEX.md and roadmap.md\"",
                    index_path.display()
                ),
                resolved_owner: None,
            });
            continue;
        }
        let text = match std::fs::read_to_string(&index_path) {
            Ok(t) => t,
            Err(_) => continue, // unreadable: fold to silent skip
        };

        // Compute mention set ONCE, shared by (1) and (2). Using the
        // word-boundary scanner (try_consume_id) eliminates the
        // false-negative where `text.contains("REQ-APEX-001")` returns
        // true because of a longer id like `REQ-APEX-0010`.
        // BTreeSet (not HashSet) keeps any incidental iteration
        // deterministic across runs.
        let mentions = extract_index_id_mentions(&text);
        let mentioned_ids: BTreeSet<&str> = mentions.iter().map(|(id, _)| id.as_str()).collect();

        // (1) Missing INDEX entry — discovered doc id not mentioned in
        // INDEX.md body. Uses the word-boundary scanner so
        // `REQ-APEX-001` is NOT masked by `REQ-APEX-0010` /
        // `REQ-APEX-001-v2` / `XREQ-APEX-001`.
        for (id, _doc) in prod_docs.iter() {
            if !mentioned_ids.contains(id.as_str()) {
                diagnostics.push(Finding {
                    file: index_path.clone(),
                    line: None,
                    severity: Severity::Warning,
                    kind: FindingKind::IndexDrift,
                    message: format!(
                        "INDEX.md missing entry for `{id}` (product \
                         `{product}` — discovered doc has no mention \
                         in this file)"
                    ),
                    resolved_owner: None,
                });
            }
        }

        // (2) Stale INDEX entry — INDEX.md mentions an id matching the
        // formal-doc id pattern, but no discovered doc carries it. We
        // compare against the set of discovered ids GLOBALLY (not just
        // per-product — xprod/INDEX.md legitimately mentions
        // a downstream REQ inside DEC-XPROD-019 affects rows).
        //
        // Dedup: collect (id -> [line, …]) so each stale id emits ONE
        // finding (was: one per mention site, causing ~2x noise
        // inflation on the corpus — 264 findings for 131
        // unique ids). First-line wins for `Finding.line`.
        let mut stale_by_id: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (mention_id, line_no) in mentions.iter() {
            if !docs.contains_key(mention_id) {
                stale_by_id
                    .entry(mention_id.as_str())
                    .or_default()
                    .push(*line_no);
            }
        }
        for (mention_id, lines) in stale_by_id.iter() {
            let first_line = lines[0];
            let n = lines.len();
            let message = if n == 1 {
                format!(
                    "INDEX.md mentions `{mention_id}` but no \
                     discovered doc carries that id (could be a \
                     stale reference, a deliberate reservation, \
                     or a typo)"
                )
            } else {
                format!(
                    "INDEX.md mentions `{mention_id}` ({n} times, \
                     first at line {first_line}) but no discovered \
                     doc carries that id (could be a stale reference, \
                     a deliberate reservation, or a typo)"
                )
            };
            diagnostics.push(Finding {
                file: index_path.clone(),
                line: Some(first_line),
                severity: Severity::Warning,
                kind: FindingKind::IndexDrift,
                message,
                resolved_owner: None,
            });
        }

        // (2b) Ordering check (Sub-wave 2d, DEFER-RAKI-001-W2-
        // INDEX-DRIFT-V2): rows under each per-type heading should
        // appear in numeric id order (NNN ascending). Group `mentions`
        // by prefix-stem (canonical id minus trailing `-NNN`):
        //   "REQ-XPROD-001" → stem "REQ-XPROD"
        //   "REQ-XPROD-INV-001" → stem "REQ-XPROD-INV"
        // Mixed-namespace stems compare separately. Within each stem
        // group, walk in source order (mentions already preserves it)
        // and emit one Warning per adjacent inversion (NNN_i > NNN_j
        // where j is the next occurrence). Visibility wins over noise
        // — multiple inversions in one table each surface.
        //
        // Skip silently when fewer than 2 ids of the same stem appear
        // (nothing to order). Kebab-tails are already stripped by
        // `try_consume_id`, so id parsing is straightforward.
        let mut by_stem: BTreeMap<&str, Vec<(usize, usize, &str)>> = BTreeMap::new();
        for (id, line_no) in mentions.iter() {
            if let Some((stem, nnn_str)) = id.rsplit_once('-') {
                if let Ok(nnn) = nnn_str.parse::<usize>() {
                    by_stem
                        .entry(stem)
                        .or_default()
                        .push((nnn, *line_no, id.as_str()));
                }
            }
        }
        for sequence in by_stem.values() {
            if sequence.len() < 2 {
                continue;
            }
            for pair in sequence.windows(2) {
                let (nnn_a, _line_a, id_a) = pair[0];
                let (nnn_b, line_b, id_b) = pair[1];
                if nnn_a > nnn_b {
                    // Ordering drift is Info, not Warning: it's an
                    // authoring-cleanup signal, not a structural data
                    // failure. Triage class is "cleanup sprint", not
                    // "blocker". Per Sub-wave 2d fix-wave (adv conf 83
                    // + PM conf 82): downgrading prevents 130+ ordering
                    // findings from drowning out actionable warnings
                    // like stale-mention or missing-entry on the real
                    // reference corpus.
                    diagnostics.push(Finding {
                        file: index_path.clone(),
                        line: Some(line_b),
                        severity: Severity::Info,
                        kind: FindingKind::IndexDrift,
                        message: format!(
                            "INDEX rows out of numeric order at line \
                             {line_b}: `{id_b}` appears after `{id_a}` \
                             where {nnn_a} > {nnn_b}"
                        ),
                        resolved_owner: None,
                    });
                }
            }
        }

        // (3) Status-summary table — parse `## Status summary` (case-
        // insensitive heading match) plus the following table; compare
        // per-(type, status) counts to discovered docs of the same
        // (type, status) for this product. Mismatches are warnings;
        // `—`/`-` cells skip (NA). Tolerate "Approved" header label
        // even when DEC.status convention says `accepted` (the
        // mismatch surfaces as a real finding — convention drift).
        if let Some(table) = parse_status_summary_table(&text) {
            let StatusSummaryTable {
                heading_line,
                columns,
                rows,
            } = table;
            // (3b) Schema column-presence check (Sub-wave 2d,
            // DEFER-RAKI-001-W2-INDEX-DRIFT-V2): each doc type with
            // ≥1 doc in the corpus should have a corresponding row in
            // the status-summary table. If 6 DES files exist but the
            // table has no `DESs` row, the table understates the
            // product surface. Skipping the whole `if let Some(...)`
            // block (no status-summary table at all) already prevents
            // double-emission with the implicit "table absent" case.
            //
            // `present_types` is a 4-flag array indexed by DocType
            // discriminant order [REQ, DEC, RES, DES] — avoids needing
            // Hash/Ord on the public DocType enum.
            let mut present_types: [bool; 4] = [false; 4];
            // Wave 14 — `dt_idx` returns `Option<usize>` so the
            // synthetic `DocType::Readme` variant maps cleanly to None
            // (Readme seeds never appear in per-product status-summary
            // tables; this branch is unreachable here because callers
            // only feed in formal doc types). Call sites guard with
            // `if let Some(idx) = ...` to preserve the prior semantics.
            let dt_idx = |dt: DocType| -> Option<usize> {
                match dt {
                    DocType::Req => Some(0),
                    DocType::Dec => Some(1),
                    DocType::Res => Some(2),
                    DocType::Des => Some(3),
                    DocType::Readme => None,
                }
            };
            for SummaryRow { type_label, .. } in rows.iter() {
                if let Some(dt) = doc_type_from_summary_label(type_label) {
                    if let Some(idx) = dt_idx(dt) {
                        present_types[idx] = true;
                    }
                }
            }
            for dt in [DocType::Req, DocType::Dec, DocType::Res, DocType::Des] {
                let corpus_count = prod_docs.iter().filter(|(_id, d)| d.doc_type == dt).count();
                let Some(idx) = dt_idx(dt) else { continue };
                if corpus_count >= 1 && !present_types[idx] {
                    diagnostics.push(Finding {
                        file: index_path.clone(),
                        line: Some(heading_line),
                        severity: Severity::Warning,
                        kind: FindingKind::IndexDrift,
                        message: format!(
                            "INDEX status-summary table missing row \
                             for {ty}s; corpus has {corpus_count} \
                             {ty} docs",
                            ty = dt.as_str(),
                        ),
                        resolved_owner: None,
                    });
                }
            }
            for SummaryRow {
                type_label,
                cells,
                line_no,
            } in rows.iter()
            {
                // Map the type label (REQs/REQ/Decisions/etc) → DocType.
                let Some(dt) = doc_type_from_summary_label(type_label) else {
                    continue;
                };
                for (col_idx, cell) in cells.iter().enumerate() {
                    if col_idx >= columns.len() {
                        break;
                    }
                    let col_label = &columns[col_idx];
                    // Skip non-status columns: "Total" is informational,
                    // not a per-status comparison.
                    if col_label.eq_ignore_ascii_case("total")
                        || col_label.eq_ignore_ascii_case("type")
                    {
                        continue;
                    }
                    // `—` / `-` / blank → not applicable; skip.
                    if cell_is_na(cell) {
                        continue;
                    }
                    let Some(claimed) = parse_cell_count(cell) else {
                        // Unparseable cell (e.g. "many") — skip rather than fatal.
                        continue;
                    };
                    let actual = prod_docs
                        .iter()
                        .filter(|(_id, d)| d.doc_type == dt)
                        .filter(|(_id, d)| doc_status_matches(d, col_label))
                        .count();
                    // Non-canonical column label diagnostic: when the
                    // header doesn't match any canonical status for
                    // this doc type (per
                    // requirements/conventions/doc-conventions.md)
                    // AND claimed > 0, the operator's real problem is
                    // the column header itself, not the count gap.
                    // e.g. xprod uses "DECs.Approved=3" but DEC status
                    // convention is `proposed|accepted|superseded` —
                    // emit a column-header message instead of a
                    // misleading count-mismatch.
                    let label_lc = col_label.to_ascii_lowercase();
                    let canonical = canonical_status_labels(dt);
                    let is_canonical = canonical.contains(&label_lc.as_str());
                    if !is_canonical && claimed > 0 {
                        diagnostics.push(Finding {
                            file: index_path.clone(),
                            line: Some(*line_no),
                            severity: Severity::Warning,
                            kind: FindingKind::IndexDrift,
                            message: format!(
                                "INDEX status-summary column \
                                 `{col_label}` is non-canonical for \
                                 {ty} (convention: {allowed}); the \
                                 {claimed} docs may belong under a \
                                 canonical label",
                                ty = dt.as_str(),
                                allowed = canonical.join("|"),
                            ),
                            resolved_owner: None,
                        });
                    } else if claimed != actual {
                        diagnostics.push(Finding {
                            file: index_path.clone(),
                            line: Some(*line_no),
                            severity: Severity::Warning,
                            kind: FindingKind::IndexDrift,
                            message: format!(
                                "INDEX status-summary claims \
                                 {type_label}.{col_label}={claimed}; \
                                 corpus has \
                                 {type_label}.{col_label}={actual}"
                            ),
                            resolved_owner: None,
                        });
                    }
                }
            }
            // Heading line is currently informational; future use:
            // anchor for richer diagnostics. Suppress unused-binding
            // lint by reading the field.
            let _ = heading_line;
        }
    }
}

/// First path segment of `path` relative to `root`, if any.
///
/// `<requirements>/apex/requirements/REQ-APEX-001.md`
/// relative to `<requirements>` → `Some("apex")`.
fn product_of(path: &Path, root: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let first = rel.components().next()?;
    let s = first.as_os_str().to_str()?;
    if s.is_empty() {
        return None;
    }
    Some(s.to_string())
}

/// Scan a chunk of text for formal-doc id mentions. Returns
/// `(canonical-id, line-number)` pairs — duplicates are kept (each
/// mention site is line-attributable, useful for the operator).
///
/// Matches `REQ|DEC|RES|DES` + uppercase-product-chunks + `-NNN`.
/// Trailing kebab-tails are NOT included in the canonical id (the
/// comparison is against canonical doc ids).
///
/// Co-located with `looks_like_formal_doc` semantically; reused by
/// the INDEX-drift check.
fn extract_index_id_mentions(text: &str) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for (line_idx, line) in text.lines().enumerate() {
        let line_no = line_idx + 1;
        let bytes = line.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            // Look for prefix `REQ-`/`DEC-`/`RES-`/`DES-` at a word
            // boundary (non-alphanumeric before). Operates on bytes
            // only; the id pattern is all-ASCII, so multibyte chars in
            // the surrounding prose (e.g. em-dash `—` = 0xE2 0x80 0x94)
            // never satisfy the prefix check.
            if i + 4 > bytes.len() {
                break;
            }
            let prefix_ok = (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
                && bytes[i + 3] == b'-'
                && (matches!(&bytes[i..i + 3], b"REQ" | b"DEC" | b"RES" | b"DES"));
            if !prefix_ok {
                i += 1;
                continue;
            }
            // Attempt to consume an id starting at `i`.
            let (consumed, id) = try_consume_id(bytes, i);
            if let Some(canonical) = id {
                out.push((canonical, line_no));
                i += consumed;
            } else {
                i += 1;
            }
        }
    }
    out
}

/// Try to consume a formal-doc id starting at byte position `start` in
/// `bytes`. Returns `(bytes_consumed, Some(canonical_id))` when the
/// prefix + product-chunks + NNN are all valid, else `(1, None)`.
///
/// Operates on bytes only (the id pattern is all-ASCII; we never index
/// into a `&str` mid-char).
///
/// Canonical id excludes any trailing kebab-tail
/// (`REQ-RAKI-001-foo-bar` → `REQ-RAKI-001`).
fn try_consume_id(bytes: &[u8], start: usize) -> (usize, Option<String>) {
    let rb = &bytes[start..];
    if rb.len() < 4 {
        return (1, None);
    }
    // Consume the 3-char prefix + `-`.
    let mut i = 4usize;
    let mut saw_chunk = false;
    loop {
        if i >= rb.len() {
            return (1, None);
        }
        if !rb[i].is_ascii_uppercase() {
            break;
        }
        let chunk_start = i;
        i += 1;
        while i < rb.len() && (rb[i].is_ascii_uppercase() || rb[i].is_ascii_digit()) {
            i += 1;
        }
        // All-digit chunk? Then this is the NNN, not a product code chunk.
        let chunk = &rb[chunk_start..i];
        if chunk.iter().all(|b| b.is_ascii_digit()) {
            i = chunk_start;
            break;
        }
        if i >= rb.len() || rb[i] != b'-' {
            return (1, None);
        }
        i += 1;
        saw_chunk = true;
    }
    if !saw_chunk {
        return (1, None);
    }
    let digits_start = i;
    while i < rb.len() && rb[i].is_ascii_digit() {
        i += 1;
    }
    if i == digits_start {
        return (1, None);
    }
    // `i` is now past the canonical id (prefix-PROD-…-NNN). The
    // canonical mention is `rb[..i]`. Any trailing `-kebab-tail`
    // belongs to a richer reference (e.g. a filename) — we do NOT
    // include it in the canonical comparison key. The bytes are
    // guaranteed ASCII (we only accepted ASCII bytes into the chunks),
    // so the UTF-8 reconstruction is safe.
    let canonical = std::str::from_utf8(&rb[..i])
        .expect("id bytes are ASCII by construction")
        .to_string();
    // Now consume any optional kebab-tail in the input so subsequent
    // mentions don't re-fire inside the tail. Tail = `-[a-z0-9-]+`.
    if i < rb.len() && rb[i] == b'-' {
        let mut j = i + 1;
        while j < rb.len() {
            let c = rb[j];
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' {
                j += 1;
            } else {
                break;
            }
        }
        i = j;
    }
    (i, Some(canonical))
}

/// `## Status summary` (case-insensitive) parsed into a typed view.
struct StatusSummaryTable {
    /// 1-indexed line number where the `##` heading was found.
    heading_line: usize,
    /// Column labels (e.g. `["Type", "Draft", "Proposed", …, "Total"]`).
    columns: Vec<String>,
    /// Body rows (REQs, DECs, …) with the row's first cell as the
    /// `type_label` and remaining cells in `cells`.
    rows: Vec<SummaryRow>,
}

struct SummaryRow {
    type_label: String,
    cells: Vec<String>,
    /// 1-indexed line number of this body row.
    line_no: usize,
}

/// Locate the `## Status summary` / `## Status Summary` heading and
/// parse the following pipe-delimited Markdown table. Returns `None`
/// when the heading or table is absent.
fn parse_status_summary_table(text: &str) -> Option<StatusSummaryTable> {
    let lines: Vec<&str> = text.lines().collect();
    let heading_line = lines.iter().position(|l| {
        let t = l.trim();
        if let Some(rest) = t.strip_prefix("## ") {
            return rest.trim().eq_ignore_ascii_case("status summary");
        }
        false
    })?;
    // Find the first `|` row after the heading.
    let mut idx = heading_line + 1;
    while idx < lines.len() && !lines[idx].trim_start().starts_with('|') {
        idx += 1;
    }
    if idx >= lines.len() {
        return None;
    }
    let header_row = lines[idx];
    let columns = split_md_row(header_row);
    if columns.is_empty() {
        return None;
    }
    idx += 1;
    // Skip the separator row (`|----|----|`).
    if idx < lines.len() && lines[idx].trim_start().starts_with('|') {
        let sep = lines[idx].trim();
        let bytes = sep.as_bytes();
        let all_sep_chars = bytes
            .iter()
            .all(|b| matches!(*b, b'|' | b'-' | b':' | b' '));
        if all_sep_chars {
            idx += 1;
        }
    }
    let mut rows: Vec<SummaryRow> = Vec::new();
    while idx < lines.len() {
        let line = lines[idx];
        if !line.trim_start().starts_with('|') {
            break;
        }
        let cells = split_md_row(line);
        if cells.is_empty() {
            break;
        }
        let type_label = cells[0].clone();
        let rest_cells = cells[1..].to_vec();
        rows.push(SummaryRow {
            type_label,
            cells: rest_cells,
            line_no: idx + 1,
        });
        idx += 1;
    }
    Some(StatusSummaryTable {
        heading_line: heading_line + 1,
        columns: columns[1..].to_vec(), // drop leading "Type"
        rows,
    })
}

/// Split a Markdown table row `| a | b | c |` into cells `[a, b, c]`,
/// trimming each. Empty rows (no `|`) produce `[]`. Empty cells are
/// preserved (alignment matters for column→cell mapping).
fn split_md_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    if !trimmed.starts_with('|') {
        return Vec::new();
    }
    let stripped = trimmed.trim_start_matches('|').trim_end_matches('|');
    stripped.split('|').map(|c| c.trim().to_string()).collect()
}

/// True iff the cell value is the not-applicable marker (`—` em-dash or
/// `-` hyphen) or empty after trim.
fn cell_is_na(cell: &str) -> bool {
    let t = cell.trim();
    t.is_empty() || t == "—" || t == "-"
}

/// Parse a Markdown table cell as a non-negative integer. Returns
/// `None` for non-integer cells (so we skip rather than fatal).
fn parse_cell_count(cell: &str) -> Option<usize> {
    cell.trim().parse::<usize>().ok()
}

/// Map a status-summary type label (`REQs`/`REQ`/`Decisions`/…) to a
/// `DocType`. Case-insensitive. Singular and plural both accepted.
///
/// We deliberately strip at most one trailing `s` (the plural form) —
/// `trim_end_matches` would over-strip "RESs" → "re" / "DESs" → "de".
fn doc_type_from_summary_label(label: &str) -> Option<DocType> {
    let trimmed = label.trim().to_ascii_lowercase();
    let singular: &str = if let Some(stripped) = trimmed.strip_suffix('s') {
        stripped
    } else {
        trimmed.as_str()
    };
    match singular {
        "req" | "requirement" => Some(DocType::Req),
        "dec" | "decision" => Some(DocType::Dec),
        "res" | "research" => Some(DocType::Res),
        "des" | "design" => Some(DocType::Des),
        _ => None,
    }
}

/// True iff `doc`'s `status:` frontmatter value matches `col_label`
/// case-insensitively. Strips surrounding whitespace and quotes.
fn doc_status_matches(doc: &ParsedDoc, col_label: &str) -> bool {
    let raw = match doc.frontmatter.get_scalar("status") {
        Some(s) => s,
        None => return false,
    };
    let s = strip_quotes(raw).trim();
    s.eq_ignore_ascii_case(col_label.trim())
}

/// Canonical status labels per doc type, per
/// `requirements/conventions/doc-conventions.md`. Returned lowercase
/// so the caller compares against `col_label.to_ascii_lowercase()`.
/// Used to flag non-canonical status-summary column headers (e.g.
/// xprod/INDEX.md "DECs.Approved" when the DEC convention is
/// `proposed|accepted|superseded`).
fn canonical_status_labels(dt: DocType) -> &'static [&'static str] {
    match dt {
        DocType::Req => &[
            "draft",
            "proposed",
            "approved",
            "done",
            "deprecated",
            "superseded",
        ],
        DocType::Dec => &["proposed", "accepted", "superseded"],
        DocType::Res => &["active", "paused", "completed", "superseded"],
        DocType::Des => &["draft", "proposed", "approved", "implemented", "deprecated"],
        // Wave 14 — Readme seeds have no status convention.
        DocType::Readme => &[],
    }
}

// ============================================================================
// JSON envelope (--format json)
// ============================================================================

/// RFC 8259 string escape, matching the cli's `closure_json_escape`
/// pattern (specific `\`, `"`, `\n`, `\r`, `\t` escapes plus a
/// `\u00XX` catch-all for the rest of U+0000-U+001F). U+2028/2029
/// pass through (not control chars per RFC 8259).
pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(&mut out, "\\u{:04x}", c as u32);
            }
            other => out.push(other),
        }
    }
    out
}

/// Render the report as a single-line JSON envelope.
///
/// Top-level key order is fixed `fatal`, `discovery`, `owners`,
/// `priorities`, `diagnostics`. Stable across runs against the same
/// corpus, matching the cli's `render_closure_json` discipline.
pub fn render_report_json(report: &IngestReport) -> String {
    let mut out = String::new();
    out.push('{');
    out.push_str("\"fatal\":");
    match &report.fatal {
        Some(s) => {
            out.push('"');
            out.push_str(&json_escape(s));
            out.push('"');
        }
        None => out.push_str("null"),
    }
    // discovery
    out.push_str(",\"discovery\":{");
    out.push_str(&format!("\"total\":{}", report.discovery.total));
    out.push_str(&format!(",\"req\":{}", report.discovery.req));
    out.push_str(&format!(",\"dec\":{}", report.discovery.dec));
    out.push_str(&format!(",\"res\":{}", report.discovery.res));
    out.push_str(&format!(",\"des\":{}", report.discovery.des));
    out.push_str(&format!(
        ",\"files_visited\":{}",
        report.discovery.files_visited
    ));
    out.push_str(&format!(
        ",\"noncanonical_skipped\":{}",
        report.discovery.noncanonical_skipped
    ));
    // Wave 14 — README-driven discovery extension. The three new keys
    // are emitted ONLY when `report.include_readmes` is true (operator
    // passed `--include-readmes`). When off, the envelope is
    // byte-identical to the pre-Wave-14 shape (Tier 2 additive per
    // DEC-RAKI-006 — consumers tolerate absence on both axes).
    if report.include_readmes {
        out.push_str(&format!(
            ",\"readmes_visited\":{}",
            report.discovery.readmes_visited
        ));
        out.push_str(&format!(
            ",\"readme_seeds\":{}",
            report.discovery.readme_seeds
        ));
        out.push_str(&format!(",\"readme\":{}", report.discovery.readme));
    }
    // REQ-RAKI-001 Wave 10 — `discovery.docs`: alphabetized doc-id list.
    // Tier 2 additive per DEC-RAKI-006 — consumers tolerate absence. The
    // field is REQUIRED to support `raki drift --from <left.json> --to <right.json>`
    // (Wave 10) which computes per-doc added/removed/changed sets; before
    // this addition, the counts-only `discovery` envelope made clean
    // (no-finding) DEC/RES/DES docs invisible to a diff. `report.docs`
    // is a `BTreeMap`; iteration order is alphabetical by id, so the
    // emitted array is deterministic across runs.
    out.push_str(",\"docs\":[");
    let mut first = true;
    for id in report.docs.keys() {
        if !first {
            out.push(',');
        }
        first = false;
        out.push('"');
        out.push_str(&json_escape(id));
        out.push('"');
    }
    out.push(']');
    // REQ-RAKI-001 Wave 16 — `discovery.doc_statuses`: per-doc status
    // map keyed by doc id, value is the lowercased `status:` frontmatter
    // scalar (`approved`/`accepted`/`draft`/`proposed`/`done`/…) or
    // `"unknown"` when the frontmatter is missing or unparseable.
    //
    // Tier 2 additive per DEC-RAKI-006 — consumers tolerate absence on
    // pre-Wave-16 envelopes. Required to support `raki drift --gate`'s
    // strict-threshold semantics: the gate must distinguish a removed
    // approved/done doc (regression) from a removed draft (cleanup).
    // The status of a removed doc only exists in the LEFT snapshot
    // (the doc is gone from RIGHT), so `drift --gate` looks it up there.
    //
    // Iteration order matches `discovery.docs` (BTreeMap key order).
    // Status values are stripped of surrounding quotes and whitespace
    // and lowercased so consumers do case-insensitive comparison
    // without re-implementing the strip-then-fold dance.
    out.push_str(",\"doc_statuses\":{");
    let mut first = true;
    for (id, doc) in &report.docs {
        if !first {
            out.push(',');
        }
        first = false;
        out.push('"');
        out.push_str(&json_escape(id));
        out.push_str("\":\"");
        let status = doc
            .frontmatter
            .get_scalar("status")
            .map(|s| strip_quotes(s).trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown".to_string());
        out.push_str(&json_escape(&status));
        out.push('"');
    }
    out.push('}');
    out.push('}');
    // owners
    out.push_str(",\"owners\":{\"directory\":{");
    let mut first = true;
    for (handle, email) in &report.owners.directory {
        if !first {
            out.push(',');
        }
        first = false;
        out.push('"');
        out.push_str(&json_escape(handle));
        out.push_str("\":\"");
        out.push_str(&json_escape(email));
        out.push('"');
    }
    out.push_str("},\"unresolved\":[");
    let mut first = true;
    for u in &report.owners.unresolved {
        if !first {
            out.push(',');
        }
        first = false;
        out.push('"');
        out.push_str(&json_escape(u));
        out.push('"');
    }
    out.push_str("]}");
    // priorities
    out.push_str(",\"priorities\":{\"map\":{");
    let mut first = true;
    for (k, v) in &report.priorities.map {
        if !first {
            out.push(',');
        }
        first = false;
        out.push('"');
        out.push_str(&json_escape(k));
        out.push_str("\":\"");
        out.push_str(&json_escape(v));
        out.push('"');
    }
    out.push_str("},\"rows\":[");
    let mut first = true;
    for row in &report.priorities.rows {
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str("{\"file\":\"");
        out.push_str(&json_escape(&row.file.to_string_lossy()));
        out.push_str("\",\"source\":\"");
        out.push_str(&json_escape(&row.source));
        out.push_str("\",\"compiled\":\"");
        out.push_str(&json_escape(&row.compiled));
        out.push_str("\"}");
    }
    out.push_str("]}");
    // diagnostics
    out.push_str(",\"diagnostics\":[");
    let mut first = true;
    for f in &report.diagnostics {
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str("{\"file\":\"");
        out.push_str(&json_escape(&f.file.to_string_lossy()));
        out.push_str("\",\"line\":");
        match f.line {
            Some(n) => {
                let _ = write!(&mut out, "{n}");
            }
            None => out.push_str("null"),
        }
        out.push_str(",\"severity\":\"");
        out.push_str(f.severity.as_str());
        out.push_str("\",\"kind\":\"");
        out.push_str(f.kind.as_str());
        out.push_str("\",\"message\":\"");
        out.push_str(&json_escape(&f.message));
        out.push_str("\",\"resolved_owner\":");
        match &f.resolved_owner {
            Some(s) => {
                out.push('"');
                out.push_str(&json_escape(s));
                out.push('"');
            }
            None => out.push_str("null"),
        }
        out.push('}');
    }
    out.push(']');
    // REQ-RAKI-001 Wave 3 AC5: emit `solver` top-level key only when
    // the solver section is populated. Tier 2 additive per DEC-RAKI-006
    // — absence is a valid envelope; consumers tolerate the missing
    // key. Key is placed last (right before the closing brace) to
    // minimize byte-diff with the prior envelope shape for snapshot
    // consumers.
    if let Some(section) = &report.solver {
        out.push_str(",\"solver\":{");
        out.push_str(&format!("\"total_claims\":{}", section.total_claims));
        out.push_str(",\"conflicts\":[");
        let mut first = true;
        for c in &section.conflicts {
            if !first {
                out.push(',');
            }
            first = false;
            out.push_str("{\"claim_id\":\"");
            out.push_str(&json_escape(&c.claim_id));
            out.push_str("\",\"kind\":\"");
            out.push_str(&json_escape(&c.kind));
            out.push_str("\",\"summary\":\"");
            out.push_str(&json_escape(&c.summary));
            out.push_str("\"}");
        }
        out.push_str("]}");
    }
    // REQ-RAKI-001 Wave 4 AC7: emit `inbox` top-level key only when the
    // CLI populated `report.inbox` via `--inbox`. Tier 2 additive per
    // DEC-RAKI-006 — absence is a valid envelope; consumers tolerate
    // the missing key.
    if let Some(inbox) = &report.inbox {
        out.push_str(",\"inbox\":{\"handle\":");
        match &inbox.handle {
            Some(h) => {
                out.push('"');
                out.push_str(&json_escape(h));
                out.push('"');
            }
            None => out.push_str("null"),
        }
        out.push_str(",\"email\":\"");
        out.push_str(&json_escape(&inbox.email));
        out.push_str("\",\"kinds_filtered\":[");
        let mut first = true;
        for slug in &inbox.kinds_filtered {
            if !first {
                out.push(',');
            }
            first = false;
            out.push('"');
            out.push_str(&json_escape(slug));
            out.push('"');
        }
        out.push(']');
        // Wave 4 review fix-wave (adversary conf 87): emit
        // `unresolved_token` only when populated. Omit when None so the
        // resolved-shape envelope stays byte-identical to the pre-
        // fix-wave wire (Tier 2 additive per DEC-RAKI-006). When present,
        // signals "operator asked for this token, it didn't resolve in
        // alignment.toml; the envelope is structurally empty for that
        // reason".
        if let Some(token) = &inbox.unresolved_token {
            out.push_str(",\"unresolved_token\":\"");
            out.push_str(&json_escape(token));
            out.push('"');
        }
        out.push('}');
    }
    // REQ-RAKI-001 Wave 4 AC7: emit `owner_aggregates` top-level key
    // only when populated via `--per-owner-aggregate`. Rows sorted by
    // owner email (BTreeMap iteration); per-row kind buckets sorted by
    // kind slug (BTreeMap iteration).
    if let Some(agg) = &report.owner_aggregates {
        out.push_str(",\"owner_aggregates\":{");
        let mut first = true;
        for (email, row) in &agg.rows {
            if !first {
                out.push(',');
            }
            first = false;
            out.push('"');
            out.push_str(&json_escape(email));
            out.push_str("\":{\"total\":");
            let _ = write!(&mut out, "{}", row.total);
            out.push_str(",\"by_kind\":{");
            let mut first_k = true;
            for (kind, count) in &row.by_kind {
                if !first_k {
                    out.push(',');
                }
                first_k = false;
                out.push('"');
                out.push_str(&json_escape(kind));
                out.push_str("\":");
                let _ = write!(&mut out, "{count}");
            }
            out.push_str("}}");
        }
        out.push('}');
    }
    // Wave 30 — emit `backlog` top-level key only when populated via
    // `compute_backlog` (i.e. when the CLI dispatched `raki backlog`).
    // Tier 2 additive per DEC-RAKI-006 — absence is a valid envelope.
    // Keys inside `backlog`: `stale_cutoff_days`, `checks`, `summary`.
    // `checks` is keyed by check-slug; values are sorted doc-id arrays.
    if let Some(backlog) = &report.backlog {
        out.push_str(",\"backlog\":{");
        out.push_str("\"stale_cutoff_days\":");
        let _ = write!(&mut out, "{}", backlog.stale_cutoff_days);
        out.push_str(",\"checks\":{");
        let mut first = true;
        for (slug, ids) in &backlog.checks {
            if !first {
                out.push(',');
            }
            first = false;
            out.push('"');
            out.push_str(&json_escape(slug));
            out.push_str("\":[");
            let mut first_id = true;
            for id in ids {
                if !first_id {
                    out.push(',');
                }
                first_id = false;
                out.push('"');
                out.push_str(&json_escape(id));
                out.push('"');
            }
            out.push(']');
        }
        out.push_str("},\"summary\":{");
        let _ = write!(&mut out, "\"total\":{}", backlog.summary.total);
        let _ = write!(&mut out, ",\"error\":{}", backlog.summary.error);
        let _ = write!(&mut out, ",\"warning\":{}", backlog.summary.warning);
        let _ = write!(&mut out, ",\"info\":{}", backlog.summary.info);
        out.push_str("}}");
    }
    // Wave 12 — emit `cache` top-level key only when populated via
    // `ingest_requirements_root_with_options` (i.e. the CLI passed `--cached`,
    // default ON). Tier 2 additive per DEC-RAKI-006 — pre-Wave-12
    // envelopes never carried this key; consumers tolerate absence.
    // Keys inside `cache`: `hits`, `misses`, `deletes`, `version`.
    if let Some(cache) = &report.cache {
        out.push_str(",\"cache\":{");
        let _ = write!(&mut out, "\"hits\":{}", cache.hits);
        let _ = write!(&mut out, ",\"misses\":{}", cache.misses);
        let _ = write!(&mut out, ",\"deletes\":{}", cache.deletes);
        let _ = write!(&mut out, ",\"version\":{}", cache.version);
        out.push('}');
    }
    // Wave 14 — `readme_seeds` top-level object, emitted ONLY when
    // `--include-readmes` was passed. Keyed by seed id
    // (`README-<PRODUCT>-<HASH8>`); each value is
    // `{path, product, heading, hash8}`. Tier 2 additive per
    // DEC-RAKI-006 — pre-Wave-14 envelopes never carried this key.
    // `BTreeMap` iteration is alphabetical by seed id, so the emitted
    // object is deterministic across runs.
    if report.include_readmes {
        out.push_str(",\"readme_seeds\":{");
        let mut first = true;
        for (seed_id, seed) in &report.readme_seeds {
            if !first {
                out.push(',');
            }
            first = false;
            out.push('"');
            out.push_str(&json_escape(seed_id));
            out.push_str("\":{\"path\":\"");
            out.push_str(&json_escape(&seed.path.to_string_lossy()));
            out.push_str("\",\"product\":\"");
            out.push_str(&json_escape(&seed.product));
            out.push_str("\",\"heading\":\"");
            out.push_str(&json_escape(&seed.heading));
            out.push_str("\",\"hash8\":\"");
            out.push_str(&json_escape(&seed.hash8));
            out.push_str("\"}");
        }
        out.push('}');
    }
    out.push('}');
    out
}

/// Render a human-readable table view to a string. The CLI prints this
/// directly to stdout for `--format table` (default). Sections:
/// Discovery, Owners, Priorities, Diagnostics. The diagnostics section
/// groups findings by severity then owner (resolved or "unresolved").
pub fn render_report_table(report: &IngestReport) -> String {
    let mut out = String::new();
    if let Some(fatal) = &report.fatal {
        let _ = writeln!(out, "FATAL: {fatal}");
        return out;
    }
    let _ = writeln!(out, "raki ingest — REQ-RAKI-001 Wave 1");
    let _ = writeln!(out, "================================");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "Discovery: {} total ({} REQ, {} DEC, {} RES, {} DES; visited {} files)",
        report.discovery.total,
        report.discovery.req,
        report.discovery.dec,
        report.discovery.res,
        report.discovery.des,
        report.discovery.files_visited,
    );
    let _ = writeln!(
        out,
        "  noncanonical_skipped: {}",
        report.discovery.noncanonical_skipped
    );
    // Wave 14 — README-driven discovery extension counts. Only shown
    // when the operator passed `--include-readmes`. Same gating rule
    // as the JSON envelope: by default the line is omitted so
    // pre-Wave-14 table snapshots stay byte-identical.
    if report.include_readmes {
        let _ = writeln!(
            out,
            "  readmes_visited: {} ({} seed(s); {} README doc-type entries)",
            report.discovery.readmes_visited,
            report.discovery.readme_seeds,
            report.discovery.readme,
        );
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "Owners ({} known):", report.owners.directory.len());
    for (handle, email) in &report.owners.directory {
        let _ = writeln!(out, "  {handle:<10} → {email}");
    }
    if !report.owners.unresolved.is_empty() {
        let _ = writeln!(
            out,
            "Unresolved owner handles ({}):",
            report.owners.unresolved.len()
        );
        for u in &report.owners.unresolved {
            let _ = writeln!(out, "  {u}");
        }
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "Priority compilation:");
    for (k, v) in &report.priorities.map {
        let _ = writeln!(out, "  {k:<8} → {v}");
    }
    let _ = writeln!(
        out,
        "  (compiled {} REQ documents)",
        report.priorities.rows.len()
    );
    let _ = writeln!(out);
    // Diagnostics, grouped by severity → owner.
    let _ = writeln!(out, "Diagnostics: {} total", report.diagnostics.len());
    for sev in [Severity::Error, Severity::Warning, Severity::Info] {
        let group: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| f.severity == sev)
            .collect();
        if group.is_empty() {
            continue;
        }
        let _ = writeln!(out, "  [{}] {} finding(s)", sev.as_str(), group.len());
        let mut by_owner: BTreeMap<String, Vec<&Finding>> = BTreeMap::new();
        for f in group {
            let key = f
                .resolved_owner
                .clone()
                .unwrap_or_else(|| "(unresolved)".into());
            by_owner.entry(key).or_default().push(f);
        }
        for (owner, fs) in by_owner {
            let _ = writeln!(out, "    owner: {owner} ({} finding(s))", fs.len());
            // Show up to 5 per owner in table view.
            for f in fs.iter().take(5) {
                let loc = match f.line {
                    Some(n) => format!("{}:{n}", f.file.display()),
                    None => format!("{}", f.file.display()),
                };
                let _ = writeln!(out, "      {} [{}] {}", loc, f.kind.as_str(), f.message);
            }
            if fs.len() > 5 {
                let _ = writeln!(out, "      … {} more", fs.len() - 5);
            }
        }
    }
    // REQ-RAKI-001 Wave 3 AC5: solver section. Only emitted when the
    // CLI populated `report.solver` via `--solve`. Per the Wave 2
    // per-doc grain tautology (docs/reqspec-projection.md), conflicts
    // is structurally empty on a healthy corpus.
    if let Some(section) = &report.solver {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "solver: total={} conflicts={}",
            section.total_claims,
            section.conflicts.len()
        );
        for c in &section.conflicts {
            let _ = writeln!(
                out,
                "  conflict claim={} kind={} summary={}",
                c.claim_id, c.kind, c.summary
            );
        }
    }
    // REQ-RAKI-001 Wave 4 AC7: inbox section. Only emitted when the CLI
    // populated `report.inbox` via `--inbox`. The diagnostics block
    // above was already filtered in place; this block re-renders the
    // owner-grouped view inline so the operator sees `Inbox for <h>
    // <<email>>` alongside the per-severity buckets the diagnostics
    // section produced.
    if let Some(inbox) = &report.inbox {
        let _ = writeln!(out);
        // Wave 4 review fix-wave (adversary conf 87 + PM conf 86): when
        // the operator's token did not resolve in alignment.toml, show
        // the raw token + `[UNRESOLVED — …]` marker so the in-band table
        // view matches the stderr warning. Skip the per-severity loop
        // entirely (no findings can match an empty owner key).
        if let Some(token) = &inbox.unresolved_token {
            let _ = writeln!(
                out,
                "Inbox for {} [UNRESOLVED — not in alignment.toml; 0 findings]",
                token
            );
        } else {
            let handle = inbox.handle.as_deref().unwrap_or("(no handle)");
            let _ = writeln!(
                out,
                "Inbox for {} <{}> (kinds_filtered: {})",
                handle,
                inbox.email,
                inbox.kinds_filtered.join(", ")
            );
            // Re-group the (already filtered) diagnostics by severity for an
            // operator-friendly view.
            for sev in [Severity::Error, Severity::Warning, Severity::Info] {
                let group: Vec<&Finding> = report
                    .diagnostics
                    .iter()
                    .filter(|f| f.severity == sev)
                    .collect();
                if group.is_empty() {
                    continue;
                }
                let _ = writeln!(out, "  [{}] {} finding(s)", sev.as_str(), group.len());
                // Group by kind for an at-a-glance distribution.
                let mut by_kind: BTreeMap<&str, Vec<&Finding>> = BTreeMap::new();
                for f in group {
                    by_kind.entry(f.kind.as_str()).or_default().push(f);
                }
                for (kind_slug, fs) in by_kind {
                    for f in fs.iter().take(5) {
                        let loc = match f.line {
                            Some(n) => format!("{}:{n}", f.file.display()),
                            None => format!("{}", f.file.display()),
                        };
                        let _ = writeln!(out, "    {loc} [{kind_slug}] {}", f.message);
                    }
                    if fs.len() > 5 {
                        let _ = writeln!(
                            out,
                            "    (… {} more findings of kind {kind_slug})",
                            fs.len() - 5
                        );
                    }
                }
            }
        }
    }
    // REQ-RAKI-001 Wave 4 AC7: owner-aggregates section. Only emitted
    // when the CLI populated `report.owner_aggregates` via
    // `--per-owner-aggregate`. One row per owner email.
    if let Some(agg) = &report.owner_aggregates {
        let _ = writeln!(out);
        let _ = writeln!(out, "Owner aggregates:");
        if agg.rows.is_empty() {
            let _ = writeln!(out, "  (no owner-routed findings)");
        }
        for (email, row) in &agg.rows {
            let by: Vec<String> = row
                .by_kind
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            let _ = writeln!(
                out,
                "  {email}: {} finding(s) ({})",
                row.total,
                by.join(" ")
            );
        }
    }
    // Wave 30 — Backlog section. Only emitted when the CLI populated
    // `report.backlog` via `compute_backlog`. Per-check buckets are
    // printed in the canonical [`BACKLOG_CHECK_SLUGS`] order so the
    // operator's eye lands on the same row across runs even when one
    // check goes empty.
    if let Some(backlog) = &report.backlog {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Backlog (stale_cutoff_days={}): {} total ({} error, {} warning, {} info)",
            backlog.stale_cutoff_days,
            backlog.summary.total,
            backlog.summary.error,
            backlog.summary.warning,
            backlog.summary.info,
        );
        for slug in BACKLOG_CHECK_SLUGS {
            let ids = backlog.checks.get(*slug).map(Vec::as_slice).unwrap_or(&[]);
            let sev_label = backlog_severity_for(slug).as_str();
            let _ = writeln!(out, "  [{sev_label}] {slug}: {} doc(s)", ids.len());
            for id in ids.iter().take(5) {
                let _ = writeln!(out, "      {id}");
            }
            if ids.len() > 5 {
                let _ = writeln!(out, "      … {} more", ids.len() - 5);
            }
        }
    }
    // Wave 12 — Cache section. Only emitted when the CLI populated
    // `report.cache` (i.e. `--cached` was on, default). One line so the
    // dogfood `time raki ingest … | tail -3` capture pattern lands the
    // cache stats in the trailing line.
    if let Some(cache) = &report.cache {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Cache: {} hit, {} miss, {} delete (version {})",
            cache.hits, cache.misses, cache.deletes, cache.version,
        );
    }
    out
}

// ============================================================================
// Wave 30 — `raki backlog` alignment-check computation
//
// `compute_backlog` walks the discovered doc graph (`report.docs`) and
// runs eight independent checks (see [`BacklogSection`] doc-comment
// for the per-check spec). For every trip, it pushes a
// `FindingKind::BacklogAttention` finding into `report.diagnostics`
// AND records the doc id under the corresponding check slug in
// `report.backlog`.
//
// Design discipline:
//
// * **Zero external deps.** Date arithmetic uses Howard Hinnant's
//   `days_from_civil` (the exact inverse of the `civil_from_days`
//   helper already in the CLI). Parsing accepts the canonical
//   `YYYY-MM-DD` shape that the frontmatter schema requires
//   (per `requirements/conventions/doc-conventions.md`); malformed
//   dates fall through to the "not stale" branch silently — the
//   existing `MissingFrontmatterField`/schema diagnostics already
//   surface the format issue.
//
// * **Today is a parameter.** `today_days` is the count of days
//   since 1970-01-01 (Unix epoch). The CLI threads it in from
//   `today_utc()` so unit tests can feed arbitrary dates without
//   involving the wall clock.
//
// * **Operator-routed.** Every emitted finding has
//   `resolved_owner: None` — the backlog is corpus-wide hygiene,
//   not per-author homework. The CLI does not need to do anything
//   special; the existing owner-routed renderers (per-owner
//   aggregate, inbox filter) already exclude `BacklogAttention`
//   via [`is_owner_routed`].
//
// * **Severity is per check.** A central [`backlog_severity_for`]
//   function names the contract; the renderer + summary aggregator
//   both consult it so they cannot disagree.
//
// * **Stable output across runs.** Per-check id lists are
//   `BTreeSet`-collected then drained to a sorted `Vec`. Bulk
//   summary counts come from re-counting findings (not double-
//   counting per-check entries) since one doc can trip multiple
//   checks; the summary describes the diagnostic stream, not the
//   union of check slugs.
//
// * **Orphan check.** Builds one inbound-references map across
//   the corpus (scanning `derives_from`, `enables`, `decisions`,
//   `affects`, `research`, `design`, `informed_by`, `informs`,
//   `superseded_by`, `supersedes`, `products`, `for_req`) then
//   tests each doc against: (a) is the doc id missing from the
//   inbound map? AND (b) are all the doc's outbound linking
//   fields empty? If both are true the doc is an orphan.
// ============================================================================

/// Wave 30 — populate `report.backlog` AND push
/// `FindingKind::BacklogAttention` findings into `report.diagnostics`.
///
/// `stale_cutoff_days` is the threshold for check 4 (`stale-proposed`).
/// `today_days` is the number of days since the Unix epoch
/// (1970-01-01) used as "today" for the stale comparison; the CLI
/// threads in `days_from_civil(<today_utc>)`. Tests pass a fixed value.
///
/// Idempotent only if `report.backlog` is `None`: a second call
/// re-pushes findings and rebuilds the section. The CLI guarantees a
/// single invocation per dispatch.
pub fn compute_backlog(report: &mut IngestReport, stale_cutoff_days: i64, today_days: i64) {
    // 1. Build inbound-reference map (used by orphan check) and a
    //    set of all known doc ids (used to detect orphan candidates
    //    only among real docs — not against typoed references).
    let known_ids: BTreeSet<String> = report.docs.keys().cloned().collect();
    let inbound = build_inbound_references(&report.docs);

    // 2. Initialize checks map with every canonical slug -> empty Vec.
    //    The renderer iterates BACKLOG_CHECK_SLUGS so any slug not
    //    present in the map renders empty; populating eagerly keeps
    //    the JSON envelope shape stable across runs.
    let mut checks: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for slug in BACKLOG_CHECK_SLUGS {
        checks.insert((*slug).to_owned(), Vec::new());
    }

    // 3. Walk every doc and apply the eight checks.
    //
    //    To preserve `report.diagnostics` field-by-field stability and
    //    avoid borrow-checker grief from mutating `report` while
    //    iterating `report.docs`, we collect the new findings into a
    //    local Vec first, then push them into `report.diagnostics` in
    //    one pass at the end.
    let mut new_findings: Vec<Finding> = Vec::new();
    for (id, doc) in &report.docs {
        // ---- Check 1: approved REQ without outcome ----
        if doc.doc_type == DocType::Req && doc_is_approved_or_done(doc) && !doc_has_outcome(doc) {
            checks
                .get_mut("approved-no-outcome")
                .expect("slug pre-inserted")
                .push(id.clone());
            new_findings.push(Finding {
                file: doc.path.clone(),
                line: doc.frontmatter.line_of("outcome"),
                severity: Severity::Error,
                kind: FindingKind::BacklogAttention,
                message: format!(
                    "approved-no-outcome: `{id}` has status: {status} but `outcome:` is empty/placeholder. \
                     Fix: fill in `outcome:` with the measurable success criterion (per \
                     `requirements/conventions/doc-conventions.md` §\"Outcome\").",
                    status = doc.frontmatter.get_scalar("status").map(String::as_str).unwrap_or("?"),
                ),
                resolved_owner: None,
            });
        }
        // ---- Check 2: REQ without acceptance criteria ----
        // REQ-only per Wave 30 spec. DES already gets a
        // `MissingRequiredSection` finding for an absent
        // "Acceptance criteria" via DES_REQUIRED_SECTIONS — adding
        // it to the backlog check too would double-report.
        if doc.doc_type == DocType::Req && !doc_has_nonempty_section(doc, "Acceptance criteria") {
            checks
                .get_mut("missing-acceptance-criteria")
                .expect("slug pre-inserted")
                .push(id.clone());
            new_findings.push(Finding {
                file: doc.path.clone(),
                line: None,
                severity: Severity::Warning,
                kind: FindingKind::BacklogAttention,
                message: format!(
                    "missing-acceptance-criteria: `{id}` has no `## Acceptance criteria` section \
                     (or section body is empty). Fix: add testable, list-shaped criteria so \
                     `raki ingest --solve`'s AC8 classifier can mark it `complete`."
                ),
                resolved_owner: None,
            });
        }
        // ---- Check 3: REQ without demo plan ----
        // DES is exempt — DES has its own `Artifact` section per
        // DES_REQUIRED_SECTIONS; demanding `Demo plan` on top would
        // double-tax design docs.
        if doc.doc_type == DocType::Req && !doc_has_section_heading(doc, "Demo plan") {
            checks
                .get_mut("missing-demo-plan")
                .expect("slug pre-inserted")
                .push(id.clone());
            new_findings.push(Finding {
                file: doc.path.clone(),
                line: None,
                severity: Severity::Info,
                kind: FindingKind::BacklogAttention,
                message: format!(
                    "missing-demo-plan: `{id}` has no `## Demo plan` section. \
                     Fix: add a short demo script that exercises the AC, so the operator \
                     can verify the REQ end-to-end."
                ),
                resolved_owner: None,
            });
        }
        // ---- Check 4: stale proposed REQ ----
        if doc.doc_type == DocType::Req && doc_status_is(doc, "proposed") {
            if let Some(updated_days) = doc_freshness_days(doc) {
                let age = today_days - updated_days;
                if age > stale_cutoff_days {
                    checks
                        .get_mut("stale-proposed")
                        .expect("slug pre-inserted")
                        .push(id.clone());
                    new_findings.push(Finding {
                        file: doc.path.clone(),
                        line: doc.frontmatter.line_of("updated"),
                        severity: Severity::Warning,
                        kind: FindingKind::BacklogAttention,
                        message: format!(
                            "stale-proposed: `{id}` has status: proposed and was last updated \
                             {age} day(s) ago (> {stale_cutoff_days} cutoff). \
                             Fix: re-validate the proposal — promote to `accepted`/`approved`, \
                             archive as `withdrawn`, or refresh `updated:` with a status note."
                        ),
                        resolved_owner: None,
                    });
                }
            }
        }
        // ---- Check 5: vague audience ----
        if doc.doc_type == DocType::Req {
            let audience = doc.frontmatter.get_list("audience");
            let vague_token = audience.iter().find(|token| is_vague_audience_token(token));
            if let Some(token) = vague_token {
                checks
                    .get_mut("vague-audience")
                    .expect("slug pre-inserted")
                    .push(id.clone());
                new_findings.push(Finding {
                    file: doc.path.clone(),
                    line: doc.frontmatter.line_of("audience"),
                    severity: Severity::Warning,
                    kind: FindingKind::BacklogAttention,
                    message: format!(
                        "vague-audience: `{id}` audience: includes generic token `{token}` with no \
                         qualifier. Fix: replace with the specific role this REQ serves (e.g. \
                         `api-consumer`, `requirements-author`, `project-coding-agent`)."
                    ),
                    resolved_owner: None,
                });
            }
        }
        // ---- Check 6: DEC with empty affects ----
        if doc.doc_type == DocType::Dec && doc_list_is_empty(doc, "affects") {
            checks
                .get_mut("dec-empty-affects")
                .expect("slug pre-inserted")
                .push(id.clone());
            new_findings.push(Finding {
                file: doc.path.clone(),
                line: doc.frontmatter.line_of("affects"),
                severity: Severity::Warning,
                kind: FindingKind::BacklogAttention,
                message: format!(
                    "dec-empty-affects: `{id}` has `affects: []`. Per \
                     `requirements/conventions/doc-conventions.md`, a DEC that affects nothing \
                     should be inlined into the doc that needs the decision or deleted."
                ),
                resolved_owner: None,
            });
        }
        // ---- Check 7: REQ-XPROD-* without products list ----
        if doc.doc_type == DocType::Req
            && id.starts_with("REQ-XPROD-")
            && doc_list_is_empty(doc, "products")
        {
            checks
                .get_mut("xprod-without-products")
                .expect("slug pre-inserted")
                .push(id.clone());
            new_findings.push(Finding {
                file: doc.path.clone(),
                line: doc.frontmatter.line_of("products"),
                severity: Severity::Warning,
                kind: FindingKind::BacklogAttention,
                message: format!(
                    "xprod-without-products: `{id}` is a cross-product REQ but `products:` is \
                     empty. Fix: enumerate every affected product so cross-product impact is \
                     auditable from the frontmatter alone."
                ),
                resolved_owner: None,
            });
        }
        // ---- Check 8: orphan doc ----
        if !inbound.contains_key(id)
            && doc_outbound_links_all_empty(doc)
            // Defensive: known_ids is the keyset of report.docs; any
            // doc we're iterating must be present. The clone keeps
            // the inbound-key absence cheap and the assertion local.
            && known_ids.contains(id)
        {
            checks
                .get_mut("orphan-doc")
                .expect("slug pre-inserted")
                .push(id.clone());
            new_findings.push(Finding {
                file: doc.path.clone(),
                line: None,
                severity: Severity::Info,
                kind: FindingKind::BacklogAttention,
                message: format!(
                    "orphan-doc: `{id}` is not referenced by any other doc's linking fields and \
                     has no outbound links. Fix: wire it into the corpus (add `derives_from:` / \
                     `decisions:` / `enables:` / `affects:` as appropriate) or supersede/retire it."
                ),
                resolved_owner: None,
            });
        }
    }

    // 4. Sort per-check id lists for stable output across runs. The
    //    BTreeMap key order is already alphabetical; values were
    //    appended in `report.docs` BTreeMap iteration order so they
    //    should already be sorted, but a belt-and-braces sort here
    //    keeps the invariant local.
    for ids in checks.values_mut() {
        ids.sort();
        ids.dedup();
    }

    // 5. Compute the summary from the freshly-built finding list.
    //    Per-severity tallies treat each finding as one row.
    let mut summary = BacklogSummary::default();
    for f in &new_findings {
        summary.total += 1;
        match f.severity {
            Severity::Error => summary.error += 1,
            Severity::Warning => summary.warning += 1,
            Severity::Info => summary.info += 1,
        }
    }

    // 6. Append findings to the diagnostics stream and stash the
    //    section. Findings are appended to the end of the existing
    //    diagnostics — the existing `render_report_table` groups by
    //    severity so ordering within `diagnostics` is presentation-
    //    irrelevant; consumers that depend on stable ordering should
    //    sort by `(file, line, kind)` themselves.
    report.diagnostics.extend(new_findings);
    report.backlog = Some(BacklogSection {
        checks,
        summary,
        stale_cutoff_days,
    });
}

/// Per-check severity contract. Single source of truth shared by
/// [`compute_backlog`] (for the emitted `Finding.severity`) and
/// [`render_report_table`] (for the `[sev] slug: N doc(s)` label).
pub fn backlog_severity_for(slug: &str) -> Severity {
    match slug {
        "approved-no-outcome" => Severity::Error,
        "missing-acceptance-criteria"
        | "stale-proposed"
        | "vague-audience"
        | "dec-empty-affects"
        | "xprod-without-products" => Severity::Warning,
        "missing-demo-plan" | "orphan-doc" => Severity::Info,
        // Unknown slug — defensive default. Shouldn't fire under the
        // canonical BACKLOG_CHECK_SLUGS list; if a future check is
        // added without updating this function, info is the safer
        // (less noisy) default. Operator-routed kinds never gate CI
        // off severity, so the choice is presentational.
        _ => Severity::Info,
    }
}

// ---------------------------------------------------------------------------
// Backlog check helpers (zero external deps)
// ---------------------------------------------------------------------------

/// `true` when the doc's `status:` frontmatter is `approved` or
/// `done` (case-insensitive, quote-trimmed). Used by Check 1.
fn doc_is_approved_or_done(doc: &ParsedDoc) -> bool {
    let status = match doc.frontmatter.get_scalar("status") {
        Some(s) => s.trim().to_ascii_lowercase(),
        None => return false,
    };
    status == "approved" || status == "done"
}

/// `true` when the doc's `outcome:` frontmatter is present, non-empty,
/// and not a placeholder sentinel. Used by Check 1.
///
/// Placeholders rejected (case-insensitive): `tbd`, `unknown`, `n/a`,
/// `na`, `null`, `todo`, `?`. Anything else (any non-trivial real
/// outcome) passes. This is intentionally strict: the AC is "approved
/// REQ ships with a real outcome description" — a placeholder is
/// substantively the same as no outcome.
fn doc_has_outcome(doc: &ParsedDoc) -> bool {
    let raw = match doc.frontmatter.get_scalar("outcome") {
        Some(s) => s.trim(),
        None => return false,
    };
    if raw.is_empty() {
        return false;
    }
    let lowered = raw.to_ascii_lowercase();
    !matches!(
        lowered.as_str(),
        "tbd" | "unknown" | "n/a" | "na" | "null" | "todo" | "?"
    )
}

/// `true` when the doc has a `## <name>` section heading present
/// at level 2 (matching the existing `required_sections_for`
/// machinery's grain — doc-conventions §"Sections" specifies H2).
/// Used by Check 2 (presence half) and Check 3.
fn doc_has_section_heading(doc: &ParsedDoc, name: &str) -> bool {
    let target = name.trim();
    doc.sections
        .iter()
        .any(|(level, text, _line)| *level == 2 && text.trim().eq_ignore_ascii_case(target))
}

/// `true` when the doc has a `## <name>` section AND that section
/// has at least one non-blank line of body content before the next
/// H2 heading. Used by Check 2 — "section exists but is empty"
/// must trip the check.
fn doc_has_nonempty_section(doc: &ParsedDoc, name: &str) -> bool {
    let target = name.trim().to_ascii_lowercase();
    // Find the (level, text, line) tuple for the target heading and
    // the immediately-following H2 heading (or EOF). We don't have
    // direct access to the source bytes here (the parser only kept
    // sections + local_links), so we use a structural proxy: the
    // section is "non-empty" iff there is a local link OR another
    // heading (any level ≥3) between this heading and the next H2.
    //
    // This is a conservative proxy — a section with only plain prose
    // and no sub-headings/links would be flagged as empty under it.
    // In practice every real Acceptance criteria section in practice
    // carries either a `- [ ]` list (which becomes a level-0 line we
    // don't track) or sub-headings. To avoid false positives, we ALSO
    // re-read the file on-demand and scan its body bytes between the
    // two markers — this stays zero-deps and is bounded by file size.
    let mut start_line: Option<usize> = None;
    let mut end_line: Option<usize> = None;
    for (idx, (level, text, line)) in doc.sections.iter().enumerate() {
        if *level == 2 && text.trim().eq_ignore_ascii_case(target.as_str()) {
            start_line = Some(*line);
            // Walk forward to the next H2 (or EOF) to bound the section.
            for (next_level, _next_text, next_line) in doc.sections.iter().skip(idx + 1) {
                if *next_level <= 2 {
                    end_line = Some(*next_line);
                    break;
                }
            }
            break;
        }
    }
    let Some(start) = start_line else {
        return false;
    };
    // Read file body between (start, end) — start is the heading line
    // itself, so skip it. `end_line` of `None` means scan to EOF.
    let bytes = match std::fs::read_to_string(&doc.path) {
        Ok(b) => b,
        Err(_) => return false,
    };
    let mut has_content = false;
    for (idx, line) in bytes.lines().enumerate() {
        let line_no = idx + 1;
        if line_no <= start {
            continue;
        }
        if let Some(end) = end_line {
            if line_no >= end {
                break;
            }
        }
        if !line.trim().is_empty() {
            has_content = true;
            break;
        }
    }
    has_content
}

/// `true` when the doc's `status:` is exactly the given target
/// (case-insensitive, quote-trimmed). Used by Check 4.
fn doc_status_is(doc: &ParsedDoc, target: &str) -> bool {
    match doc.frontmatter.get_scalar("status") {
        Some(s) => s.trim().eq_ignore_ascii_case(target),
        None => false,
    }
}

/// Parse the freshness date for a doc: prefer `updated:`, fall back
/// to `created:`, then `date:` (DEC docs). Returns days-since-epoch
/// when a YYYY-MM-DD value parses cleanly; `None` for missing or
/// malformed dates (no false stale-trip on a typo).
fn doc_freshness_days(doc: &ParsedDoc) -> Option<i64> {
    for key in ["updated", "created", "date"] {
        if let Some(s) = doc.frontmatter.get_scalar(key) {
            if let Some(days) = parse_iso_date_to_days(s.trim()) {
                return Some(days);
            }
        }
    }
    None
}

/// `true` when the named audience token is a generic single-word
/// stereotype with no qualifier or composition. Used by Check 5.
///
/// Rejected (case-insensitive exact match, after quote/whitespace
/// trim): `user`, `users`, `developer`, `developers`, `someone`,
/// `anyone`, `everyone`, `team`, `teams`, `engineer`, `engineers`.
///
/// A composition (`product-operator`, `api-consumer`, `requirements-
/// author`) does NOT match because the strict-equality test only
/// accepts the bare token — the practice is to compose
/// audience tokens to a specific role, so `someone` standing alone
/// is the bad smell.
fn is_vague_audience_token(token: &str) -> bool {
    let t = token
        .trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .to_ascii_lowercase();
    matches!(
        t.as_str(),
        "user"
            | "users"
            | "developer"
            | "developers"
            | "someone"
            | "anyone"
            | "everyone"
            | "team"
            | "teams"
            | "engineer"
            | "engineers"
    )
}

/// `true` when the named list-shaped frontmatter field is missing
/// or yields an empty list. Used by Checks 6 and 7.
fn doc_list_is_empty(doc: &ParsedDoc, key: &str) -> bool {
    if !doc.frontmatter.has_field(key) {
        return true;
    }
    doc.frontmatter.get_list(key).is_empty()
}

/// `true` when every outbound linking field on the doc is empty
/// (or absent). Used by Check 8.
///
/// Fields scanned (the union of linking-shaped fields across REQ,
/// DEC, RES, DES): `derives_from`, `enables`, `decisions`,
/// `research`, `design`, `affects`, `informed_by`, `informs`,
/// `supersedes`, `superseded_by`, `products`, `for_req`. `for_req`
/// is a single-id scalar on DES; the helper handles both shapes.
fn doc_outbound_links_all_empty(doc: &ParsedDoc) -> bool {
    const LINK_FIELDS: &[&str] = &[
        "derives_from",
        "enables",
        "decisions",
        "research",
        "design",
        "affects",
        "informed_by",
        "informs",
        "supersedes",
        "superseded_by",
        "products",
        "for_req",
    ];
    for key in LINK_FIELDS {
        // Scalar shape (e.g. `for_req: REQ-X-001`, `superseded_by: REQ-Y-002`).
        if let Some(s) = doc.frontmatter.get_scalar(key) {
            let trimmed = s.trim();
            if !trimmed.is_empty() && trimmed != "null" {
                return false;
            }
        }
        // List shape (`derives_from: [A, B]`).
        if !doc.frontmatter.get_list(key).is_empty() {
            return false;
        }
    }
    true
}

/// Build inbound-references map across the whole corpus. Keys are
/// the doc ids that some other doc points to; values are the list of
/// referrer doc-ids (sorted, deduped). Used by Check 8 (orphan).
fn build_inbound_references(
    docs: &BTreeMap<String, ParsedDoc>,
) -> BTreeMap<String, BTreeSet<String>> {
    const LINK_FIELDS_LIST: &[&str] = &[
        "derives_from",
        "enables",
        "decisions",
        "research",
        "design",
        "affects",
        "informed_by",
        "informs",
        "supersedes",
        "products",
    ];
    const LINK_FIELDS_SCALAR: &[&str] = &["superseded_by", "for_req"];
    let mut inbound: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (src_id, doc) in docs {
        for key in LINK_FIELDS_LIST {
            for target in doc.frontmatter.get_list(key) {
                let trimmed = target.trim();
                if trimmed.is_empty() || trimmed == "null" {
                    continue;
                }
                inbound
                    .entry(trimmed.to_owned())
                    .or_default()
                    .insert(src_id.clone());
            }
        }
        for key in LINK_FIELDS_SCALAR {
            if let Some(s) = doc.frontmatter.get_scalar(key) {
                let trimmed = s.trim();
                if trimmed.is_empty() || trimmed == "null" {
                    continue;
                }
                inbound
                    .entry(trimmed.to_owned())
                    .or_default()
                    .insert(src_id.clone());
            }
        }
    }
    inbound
}

/// Parse `YYYY-MM-DD` into days-since-Unix-epoch (1970-01-01).
/// Returns `None` for malformed input. Used by [`doc_freshness_days`].
///
/// Implementation: Howard Hinnant's `days_from_civil` algorithm —
/// exact for the proleptic Gregorian calendar, zero external deps.
/// Pure function, suitable for unit testing.
pub fn parse_iso_date_to_days(s: &str) -> Option<i64> {
    if s.len() != 10 {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    for (i, &c) in bytes.iter().enumerate() {
        if i == 4 || i == 7 {
            continue;
        }
        if !c.is_ascii_digit() {
            return None;
        }
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: u32 = s[5..7].parse().ok()?;
    let day: u32 = s[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(days_from_civil(year, month, day))
}

/// Howard Hinnant's `days_from_civil`: convert a civil
/// `(year, month, day)` into days-since-Unix-epoch (1970-01-01).
/// Exact for the proleptic Gregorian calendar. The inverse of the
/// `civil_from_days` helper in the CLI. Used by
/// [`parse_iso_date_to_days`].
///
/// See <http://howardhinnant.github.io/date_algorithms.html#days_from_civil>.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64; // [0, 399]
    let m_u = m as u64;
    let d_u = d as u64;
    let doy = (153 * (if m_u > 2 { m_u - 3 } else { m_u + 9 }) + 2) / 5 + d_u - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146_097 + doe as i64 - 719_468
}

// ============================================================================
// AC4 — ReqSpec projection emitter (per-AC grain + per-doc fallback)
// AC8 — solver_readiness binary classifier (per-doc grain — used by
//       fallback claims only after Wave 13)
//
// `render_reqspec_projection` translates the discovered formal-doc graph
// into a ReqSpec source string that `hueraki_spec::parse_reqspec` accepts
// and that `raki check <path>` can validate.
//
// Wave 13 — per-AC grain. For every non-RES doc that carries an
// `## Acceptance criteria` (or `## ACs`) section with one or more
// list-shaped items (GFM task-list bullet `- [ ]` / `- [x]` / `- [X]`,
// plain bullet `- ` / `* `, or numbered marker `<n>. ` / `<n>) `), the
// projection emits ONE claim block per AC item rather than one block
// per doc. Each per-AC block:
//
//   * REQ/DES -> `requirement <doc-slug>-ac<n>` block.
//   * DEC     -> `policy <doc-slug>-ac<n>` block.
//   * subject -> `<doc-slug>-ac<n>` (the AC's stable identifier).
//   * source  -> `<doc-slug>` (the parent doc's source declaration —
//                 source declarations are still per-doc).
//   * must    -> `must requires == "<truncated AC body, 120 chars>"`.
//                The body is escaped per `reqspec_string_escape` so
//                embedded quotes/backslashes survive the parser
//                round-trip; bodies are truncated at a word boundary
//                whenever a clean break exists within the 120-char
//                window.
//
// Per-doc fallback. Docs WITHOUT an AC section (or with an AC section
// containing only prose) preserve the pre-Wave-13 shape: ONE claim
// per doc with `subject doc.<slug>` + `must solver_readiness ==
// "complete"|"incomplete"`. This keeps DEC/DES docs that carry no AC
// list and any REQs that violate the AC8 contract from disappearing
// from the projection.
//
// RES is still source-only — RES informs but does not claim.
//
// Solver consequences. At per-AC grain, two ACs in different REQs
// can claim the SAME subject (e.g. both `req-raki-001-ac3` because of
// a cross-doc xref) with DIFFERENT `requires` object strings, which
// `hueraki_solver::solve_claims` surfaces as
// `ConflictKind::DivergentRequirement` (iter1: exact-mismatch on the
// object string). Per-doc fallback claims still pin a unique
// `doc.<slug>` subject and remain solver-tautological.
//
// Identifier slugs derive from the canonical doc id (`REQ-RAKI-001` ->
// `req-raki-001`) — `validate_identifier_value` only rejects empty /
// whitespace tokens, so the kebab form passes.
//
// AC8 classifier ("ANY testable AC = complete"): scan the doc's
// `## Acceptance criteria` section body for **list-shaped** items
// (GFM task-list bullet `- [ ]`/`- [x]`/`- [X]`, plain bullet `- `/
// `* `, or numbered `<n>. `) containing any of
// `must|MUST|shall|SHALL|exits|returns|<=|>=|<|>|==|!=` OR a numeric
// threshold pattern. Any one match => `complete`; otherwise
// `incomplete`. Prose paragraphs containing `must`/`shall` but NOT
// shaped as a list item are explicitly ignored (PM review fix-wave
// 2026-06-03, conf 81: prevents over-permissive classification on docs
// where AC body explains an idea but does not enumerate testable
// criteria). Docs without an `## Acceptance criteria` section are
// `incomplete`. RES docs are not classified (no claim block emitted).
//
// Owner handling: each unique resolved owner email becomes a single
// `person <slug>` declaration; unresolved handles route to a synthetic
// `person unresolved` with `unresolved@local.invalid` so the projection
// still parses. The advisor caveat (per-doc grain false-positive risk)
// is documented in the change report, not in the emitted file.
//
// Spec deviation (recorded in change report): markdown source decls
// require ` lines N..M`; we emit `lines 1..<file_line_count>` rather
// than `WholeArtifact`-style declarations.
// ============================================================================

/// Render an [`IngestReport`] as a ReqSpec source string.
///
/// `root` is the original ingest root — used to derive relative
/// `markdown(...)` paths. The output ends with a trailing newline.
pub fn render_reqspec_projection(report: &IngestReport, root: &Path) -> String {
    let mut out = String::new();
    // PM review fix-wave 2026-06-03 (conf 85): name the projection
    // out-loud as Wave 2 walking-skeleton. Uses `#` (the ReqSpec
    // comment syntax — `Parser::new` in hueraki-spec strips lines
    // starting with `#` before tokenization), so the line is opaque
    // to the parser and round-trips cleanly.
    let _ = writeln!(
        out,
        "# raki ingest --emit-reqspec output: Wave 13 per-AC grain (per-AC claim blocks where docs carry list-shaped `## Acceptance criteria`; per-doc fallback otherwise; see docs/reqspec-projection.md § Solver claim grain)."
    );
    let _ = writeln!(out, "module requirements_root_metadata");
    let _ = writeln!(out);

    // ---- People ----
    // Collect resolved owners from the alignment directory (only those
    // actually used by discovered docs would be more frugal, but
    // declaring all of them is cheap and stable across runs).
    let mut emitted_people: BTreeSet<String> = BTreeSet::new();
    for (handle, email) in &report.owners.directory {
        let alias = person_alias_for_handle(handle);
        if emitted_people.insert(alias.clone()) {
            let _ = writeln!(out, "person {alias} {{");
            let _ = writeln!(out, "  email = \"{email}\"");
            let _ = writeln!(out, "  display_name = \"{handle}\"");
            let _ = writeln!(out, "}}");
            let _ = writeln!(out);
        }
    }
    // Synthetic fallback for unresolved owners — emitted whenever the
    // walk found unresolved handles OR any doc lacks an owner field
    // (defensive: simpler to always include than to track usage).
    let needs_unresolved = !report.owners.unresolved.is_empty()
        || report.docs.values().any(|d| owner_handle_of(d).is_none());
    if needs_unresolved && emitted_people.insert("unresolved".to_owned()) {
        let _ = writeln!(out, "person unresolved {{");
        let _ = writeln!(out, "  email = \"unresolved@local.invalid\"");
        let _ = writeln!(out, "  display_name = \"unresolved\"");
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
    }

    // ---- Priorities ----
    let _ = writeln!(out, "priority P0 = 0");
    let _ = writeln!(out, "priority P1 = 1");
    let _ = writeln!(out, "priority P2 = 2");
    let _ = writeln!(out, "priority P3 = 3");
    let _ = writeln!(out);

    // ---- Sources (one per discovered doc) ----
    // Sort by doc id for stable output.
    for (id, doc) in &report.docs {
        let slug = doc_id_slug(id);
        let rel = relative_path(&doc.path, root);
        let line_count = file_line_count(&doc.path).max(1);
        let _ = writeln!(
            out,
            "source {slug} = markdown(\"{rel}\") lines 1..{line_count}"
        );
    }
    let _ = writeln!(out);

    // ---- Claims (one per AC for docs with list-shaped ACs;
    //               one per doc fallback otherwise; RES is source-only) ----
    for (id, doc) in &report.docs {
        let slug = doc_id_slug(id);
        let owner_alias = match owner_handle_of(doc) {
            Some(handle) if report.owners.directory.contains_key(&handle) => {
                person_alias_for_handle(&handle)
            }
            _ => "unresolved".to_owned(),
        };
        let priority = priority_label_for(doc, &report.priorities.map);

        match doc.doc_type {
            DocType::Res => {
                // Source-only; no claim block.
                continue;
            }
            DocType::Readme => {
                // Wave 14 — Readme seeds live in `report.readme_seeds`,
                // not `report.docs`; this iteration cannot reach the
                // arm. Keep an explicit no-op for exhaustiveness —
                // Readme seeds are not yet part of the projection.
                continue;
            }
            DocType::Req | DocType::Dec | DocType::Des => {}
        }

        // Wave 13 — per-AC grain. If the doc carries a list-shaped
        // `## Acceptance criteria` (or `## ACs`) section, emit one
        // claim block per AC item. Otherwise fall back to the
        // pre-Wave-13 per-doc shape with `solver_readiness`.
        let ac_items = extract_ac_items(doc);
        let block_kw = match doc.doc_type {
            DocType::Dec => "policy",
            // REQ + DES both emit `requirement` per pre-Wave-13 shape.
            _ => "requirement",
        };

        if ac_items.is_empty() {
            // ---- Per-doc fallback ----
            let readiness = classify_solver_readiness(doc);
            let readiness_str = match readiness {
                SolverReadiness::Complete => "complete",
                SolverReadiness::Incomplete => "incomplete",
            };
            let _ = writeln!(out, "{block_kw} {slug}");
            let _ = writeln!(out, "  owner {owner_alias}");
            let _ = writeln!(out, "  priority {priority}");
            let _ = writeln!(out, "  source {slug}");
            let _ = writeln!(out, "{{");
            let _ = writeln!(out, "  subject doc.{slug}");
            let _ = writeln!(out, "  must solver_readiness == \"{readiness_str}\"");
            let _ = writeln!(out, "}}");
            let _ = writeln!(out);
        } else {
            // ---- Per-AC grain ----
            for (idx, body) in ac_items.iter().enumerate() {
                let n = idx + 1;
                let ac_slug = format!("{slug}-ac{n}");
                let object = ac_truncate_120(body);
                let object_escaped = reqspec_string_escape(&object);
                let _ = writeln!(out, "{block_kw} {ac_slug}");
                let _ = writeln!(out, "  owner {owner_alias}");
                let _ = writeln!(out, "  priority {priority}");
                let _ = writeln!(out, "  source {slug}");
                let _ = writeln!(out, "{{");
                let _ = writeln!(out, "  subject {ac_slug}");
                let _ = writeln!(out, "  must requires == \"{object_escaped}\"");
                let _ = writeln!(out, "}}");
                let _ = writeln!(out);
            }
        }
    }

    out
}

/// Extract the per-AC item bodies from a doc's `## Acceptance criteria`
/// (or `## ACs`) section. Returns the trimmed body text of each
/// list-shaped item in document order. Items that don't start (after
/// leading whitespace) with one of the recognized list markers (see
/// [`line_has_list_marker_prefix`]) are skipped — they're prose, not
/// ACs. A continuation line (no list marker, non-blank, indented) is
/// appended to the previous AC's body so that wrapped multi-line ACs
/// (the REQ-RAKI-001 source uses this shape) are captured as a
/// single AC.
///
/// Returns an empty `Vec` when:
///   * the doc has no `## Acceptance criteria` / `## ACs` section;
///   * the section is empty;
///   * the section contains only prose (no list markers).
///
/// Per-AC grain consumers fall back to per-doc emission on an empty
/// result (see `render_reqspec_projection`).
pub fn extract_ac_items(doc: &ParsedDoc) -> Vec<String> {
    // Bound the AC section by `(start_line, end_line)`. Mirrors
    // `classify_solver_readiness` so the two helpers agree on what
    // counts as the section body.
    let lower_titles: Vec<_> = doc
        .sections
        .iter()
        .map(|(lvl, title, line)| (*lvl, title.to_ascii_lowercase(), *line))
        .collect();
    let ac_idx = lower_titles.iter().position(|(lvl, title, _)| {
        *lvl == 2 && {
            let t = title.trim();
            t == "acceptance criteria" || t == "acs"
        }
    });
    let Some(ac_idx) = ac_idx else {
        return Vec::new();
    };
    let ac_start_line = lower_titles[ac_idx].2;
    let ac_end_line = lower_titles
        .iter()
        .skip(ac_idx + 1)
        .find(|(lvl, _, _)| *lvl <= 2)
        .map(|(_, _, line)| *line)
        .unwrap_or(usize::MAX);

    let text = match std::fs::read_to_string(&doc.path) {
        Ok(t) => t,
        Err(_) => return Vec::new(),
    };

    let mut items: Vec<String> = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let abs_line = idx + 1;
        if abs_line <= ac_start_line {
            continue;
        }
        if abs_line >= ac_end_line {
            break;
        }
        let trimmed_left = line.trim_start();
        if trimmed_left.is_empty() {
            // Blank line ends the current AC's continuation window.
            // We don't push anything; subsequent prose-only lines
            // before the next bullet are ignored.
            continue;
        }
        if line_has_list_marker_prefix(line) {
            // New AC item. Strip the leading marker (and the
            // checklist `[ ]`/`[x]`/`[X]` if present) plus surrounding
            // whitespace.
            let body = strip_ac_marker(trimmed_left).trim().to_owned();
            items.push(body);
        } else if !items.is_empty() && line.starts_with([' ', '\t']) {
            // Continuation line for the most recent AC. By convention
            // REQ source uses wrapped multi-line bullets with
            // leading-whitespace continuation; preserve that shape
            // by joining with a single space.
            if let Some(last) = items.last_mut() {
                if !last.is_empty() {
                    last.push(' ');
                }
                last.push_str(trimmed_left.trim_end());
            }
        }
        // A non-indented prose line interleaved with ACs ends the
        // continuation window — handled implicitly by the next list
        // marker starting a new item.
    }
    items
}

/// Strip the AC list marker (`- [ ]` / `- [x]` / `- [X]` / `- ` /
/// `* ` / `<n>. ` / `<n>) `) from the leading edge of a left-trimmed
/// line. Returns the body text following the marker. Mirrors the
/// markers recognized by [`line_has_list_marker_prefix`].
fn strip_ac_marker(line: &str) -> &str {
    for marker in &[
        "- [ ] ", "- [x] ", "- [X] ", "- [ ]", "- [x]", "- [X]", "- ", "* ",
    ] {
        if let Some(rest) = line.strip_prefix(marker) {
            return rest;
        }
    }
    // Numbered marker `<digits>.<ws>` or `<digits>)<ws>`.
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > 0 && i < bytes.len() && (bytes[i] == b'.' || bytes[i] == b')') {
        let after_punc = i + 1;
        if after_punc < bytes.len() && bytes[after_punc].is_ascii_whitespace() {
            return line[after_punc..].trim_start();
        }
    }
    line
}

/// Truncate `body` to at most 120 Unicode scalar values. When a
/// truncation is needed, prefer a word-boundary break: if the
/// 120-char prefix ends mid-word and a whitespace exists earlier in
/// the prefix, back up to the last whitespace and trim trailing
/// space. Operates on `chars()`, never byte indices — em-dashes and
/// other multi-byte scalars are safe.
fn ac_truncate_120(body: &str) -> String {
    let mut chars: Vec<char> = body.chars().collect();
    if chars.len() <= 120 {
        return body.trim().to_owned();
    }
    chars.truncate(120);
    // If the original body has more characters and the char *after*
    // the truncation point is non-whitespace AND the last char of
    // the truncated window is non-whitespace, we cut a word in half.
    // Back up to the last whitespace if one exists in the window.
    let next_is_alnum = body
        .chars()
        .nth(120)
        .map(|c| !c.is_whitespace())
        .unwrap_or(false);
    let last_is_alnum = chars.last().map(|c| !c.is_whitespace()).unwrap_or(false);
    if next_is_alnum && last_is_alnum {
        if let Some(pos) = chars.iter().rposition(|c| c.is_whitespace()) {
            chars.truncate(pos);
        }
    }
    let truncated: String = chars.into_iter().collect();
    truncated.trim().to_owned()
}

/// Escape a string for placement inside a ReqSpec `"..."` literal.
/// `hueraki_spec::parse_value` strips the surrounding quotes but
/// does not interpret escape sequences, so the only characters we
/// must avoid emitting raw are `"` (would close the literal early)
/// and `\` (preserved for round-trip parity). Newlines are replaced
/// with spaces — an embedded `\n` in the literal would break the
/// line-oriented parser.
fn reqspec_string_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => {
                out.push('\\');
                out.push('"');
            }
            '\\' => {
                out.push('\\');
                out.push('\\');
            }
            '\n' | '\r' | '\t' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

/// AC8 binary classifier per-doc — see module header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolverReadiness {
    Complete,
    Incomplete,
}

/// Classify a single document's solver readiness using the per-doc
/// grain ("ANY testable AC => complete") described in the module
/// header. RES is always reported as `Incomplete` here; the caller
/// emits no claim block for RES so the value is unused in practice.
pub fn classify_solver_readiness(doc: &ParsedDoc) -> SolverReadiness {
    // Locate the `## Acceptance criteria` section. Sections are
    // recorded as `(level, title, abs_line)` triples in `ParsedDoc`.
    // Match case-insensitively on the title; require level == 2.
    let lower_titles: Vec<_> = doc
        .sections
        .iter()
        .map(|(lvl, title, line)| (*lvl, title.to_ascii_lowercase(), *line))
        .collect();
    let ac_idx = lower_titles
        .iter()
        .position(|(lvl, title, _)| *lvl == 2 && title.trim() == "acceptance criteria");
    let Some(ac_idx) = ac_idx else {
        return SolverReadiness::Incomplete;
    };
    let ac_start_line = lower_titles[ac_idx].2;
    // Next level-2 section bounds the search.
    let ac_end_line = lower_titles
        .iter()
        .skip(ac_idx + 1)
        .find(|(lvl, _, _)| *lvl <= 2)
        .map(|(_, _, line)| *line)
        .unwrap_or(usize::MAX);
    // Re-read the file. We only need a slice between `ac_start_line`
    // and `ac_end_line`. The doc is already on disk; re-reading once
    // per doc is cheap relative to walking the corpus.
    let text = match std::fs::read_to_string(&doc.path) {
        Ok(t) => t,
        Err(_) => return SolverReadiness::Incomplete,
    };
    let mut testable = false;
    for (idx, line) in text.lines().enumerate() {
        let abs_line = idx + 1;
        if abs_line <= ac_start_line {
            continue;
        }
        if abs_line >= ac_end_line {
            break;
        }
        if line_has_testable_assertion(line) {
            testable = true;
            break;
        }
    }
    if testable {
        SolverReadiness::Complete
    } else {
        SolverReadiness::Incomplete
    }
}

/// True iff `line` (with leading whitespace stripped) begins with a
/// markdown list marker — either a GFM task-list bullet
/// (`- [ ]`/`- [x]`/`- [X]`), a plain bullet (`- ` / `* `), or a
/// numbered list marker (`<digits>. `). Bare `1.` without trailing
/// whitespace does NOT qualify (avoids matching version strings or
/// section-numbered headers that happen to appear inside an AC body).
fn line_has_list_marker_prefix(line: &str) -> bool {
    let s = line.trim_start();
    // GFM task-list bullets — match `- [ ]`, `- [x]`, `- [X]` followed
    // by a space or end-of-line.
    for marker in &["- [ ] ", "- [x] ", "- [X] ", "- [ ]", "- [x]", "- [X]"] {
        if s.starts_with(marker) {
            return true;
        }
    }
    // Plain markdown list bullets.
    if s.starts_with("- ") || s.starts_with("* ") {
        return true;
    }
    // Numbered list marker: one-or-more digits, then `.`, then
    // whitespace. Walk the bytes manually — no regex dep.
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > 0 && i < bytes.len() && bytes[i] == b'.' {
        // Require whitespace after the dot. `s[i+1..]` may be empty
        // (e.g. line ends with `1.`) — that does not qualify.
        if let Some(next) = bytes.get(i + 1) {
            if next.is_ascii_whitespace() {
                return true;
            }
        }
    }
    false
}

/// True iff `line` contains an AC8 testable-assertion marker AND is
/// shaped as a checklist/list item. The classifier requires a
/// list-marker prefix (PM review fix-wave 2026-06-03, conf 81): prose
/// containing `must`/`shall`/operators inside an `## Acceptance
/// criteria` body must not classify a doc as `complete`. Only lines
/// starting (after leading whitespace) with one of:
///
///   - `- [ ]` / `- [x]` / `- [X]` — GFM task-list bullet
///   - `- ` / `* ` — plain markdown list bullet
///   - `<n>. ` — numbered list marker (`1. `, `2. `, …)
///
/// are eligible to contribute a `complete` classification. Without
/// such a prefix the line is treated as prose and ignored, even if it
/// contains `must`/`shall`/operators or numeric thresholds.
fn line_has_testable_assertion(line: &str) -> bool {
    // ---- List-marker gate (PM review fix-wave, conf 81) ----
    if !line_has_list_marker_prefix(line) {
        return false;
    }
    // Operator-style markers (substring matches, simple and cheap).
    const OP_MARKERS: &[&str] = &[
        " must ",
        "MUST ",
        " shall ",
        "SHALL ",
        " exits ",
        " returns ",
        " <= ",
        " >= ",
        " == ",
        " != ",
        "≤",
        "≥",
    ];
    for m in OP_MARKERS {
        if line.contains(m) {
            return true;
        }
    }
    // Leading-word forms (the line might START with `MUST …` or be a
    // checklist bullet `- [ ] MUST …`).
    let trimmed = line.trim_start_matches(|c: char| {
        c.is_whitespace() || matches!(c, '-' | '*' | '[' | ']' | 'x' | 'X')
    });
    let trimmed = trimmed.trim_start();
    if trimmed.starts_with("MUST ")
        || trimmed.starts_with("SHALL ")
        || trimmed.starts_with("must ")
        || trimmed.starts_with("shall ")
    {
        return true;
    }
    // Numeric threshold pattern: a digit followed (after optional
    // whitespace) by one of `ms`, `s`, `%`, `MB`, `GB`, `KB`, `B`,
    // `bytes`, `req`, `rps`. Cheap word-boundary scan: walk and
    // when we see a digit, look at the next non-digit non-`.` token.
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        // Skip digits + dots (numbers like 4.5).
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
            i += 1;
        }
        // Optional whitespace.
        while i < bytes.len() && bytes[i] == b' ' {
            i += 1;
        }
        // Examine the unit token.
        let rest = &line[i..];
        const UNITS: &[&str] = &[
            "ms", "µs", "us", "%", "MB", "GB", "KB", "TB", "bytes", "kB", "rps", "qps", "req/s",
            "req",
        ];
        for u in UNITS {
            if let Some(after_str) = rest.strip_prefix(u) {
                // Word-boundary check: next char (if any) must be
                // non-alphanumeric. The macro form
                // `matches!(after, None | Some(c) if …)` doesn't bind
                // `c` reliably across the alternation, so we lift the
                // check into a plain `match`.
                let after = after_str.chars().next();
                let boundary_ok = match after {
                    None => true,
                    Some(c) => {
                        c.is_ascii_whitespace()
                            || c == '.'
                            || c == ','
                            || c == ';'
                            || c == ':'
                            || c == ')'
                            || c == ']'
                            || c == '"'
                            || c == '\''
                    }
                };
                if boundary_ok {
                    return true;
                }
            }
        }
    }
    false
}

/// Convert a doc id (`REQ-RAKI-001`) into a ReqSpec identifier slug
/// (`req-raki-001`). The lowercased kebab form passes
/// `validate_identifier_value` and is the natural cross-link target
/// (same shape as the existing kebab filename slugs).
fn doc_id_slug(id: &str) -> String {
    id.to_ascii_lowercase()
}

/// Convert a `@handle` into a ReqSpec person alias. `@alice` ->
/// `alice`; `@ad-example` -> `ad-example`. Empty handles fall back to
/// `unresolved` (the synthetic fallback person).
fn person_alias_for_handle(handle: &str) -> String {
    let stripped = handle.trim().trim_start_matches('@');
    if stripped.is_empty() {
        "unresolved".to_owned()
    } else {
        stripped.to_ascii_lowercase()
    }
}

/// Get the raw `owner` frontmatter handle, with quotes stripped. None
/// if the field is absent or empty after stripping.
fn owner_handle_of(doc: &ParsedDoc) -> Option<String> {
    let raw = doc.frontmatter.get_scalar("owner")?;
    let cleaned = strip_quotes(raw).trim().to_string();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Map a doc's source priority (REQ only; DEC/RES/DES have none)
/// through the alignment-table priority map. Floor for DEC/DES is
/// `P3` per the AC4 spec note. Unmapped `high|medium|low` sources or
/// unrecognized values also fall to `P3` rather than emitting `P?`,
/// which `parse_priority` would reject.
fn priority_label_for(doc: &ParsedDoc, priority_map: &BTreeMap<String, String>) -> String {
    if let Some(raw) = doc.frontmatter.get_scalar("priority") {
        let key = raw.trim().to_ascii_lowercase();
        if let Some(p) = priority_map.get(&key) {
            return p.clone();
        }
    }
    "P3".to_owned()
}

/// Render `path` relative to `root` (forward slashes for cross-
/// platform stability — `parse_reqspec`'s `markdown("...")` stores the
/// string verbatim and never re-resolves it). Falls back to the
/// path's lossy display when `path` is not under `root`.
fn relative_path(path: &Path, root: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
        Err(_) => path.to_string_lossy().replace('\\', "/"),
    }
}

/// Count the number of lines in a file; returns 1 on IO error (the
/// caller bumps to `lines 1..1` which the parser still accepts).
fn file_line_count(path: &Path) -> u32 {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => return 1,
    };
    // `str::lines` is the canonical line count; a trailing `\n` does
    // not introduce an empty final line, matching what
    // `parse_lines_locator` expects to bound.
    let n = text.lines().count();
    n.max(1).min(u32::MAX as usize) as u32
}

// ============================================================================
// REQ-RAKI-001 Wave 10 — `raki drift --from <left.json> --to <right.json>`
//
// Snapshot delta detection: consume two `raki ingest --format json`
// envelopes and compute the per-doc added/removed/changed sets +
// diagnostic delta + per-owner inbox delta. The parser, the delta
// computer, and the JSON-output renderer live in this crate — the CLI
// (`crates/hueraki-cli/src/main.rs::diff`) becomes a thin shell that
// just loads two files and prints the result.
//
// Why here (not in main.rs):
//   * `render_report_json` already lives here; pairing parse+render in
//     one place keeps the wire contract honest (parse↔render round-trip
//     is testable inline).
//   * `doc_id_from_path` (the bucketer for `discovery.changed`) is in
//     this crate; main.rs would have to either import it (fine) or
//     replicate the id-shape rules (drift surface).
//
// Wire shape governed by DEC-RAKI-006. The diff envelope's top-level
// keys (`left`, `right`, `discovery`, `diagnostics`, `inbox_delta`)
// are Tier 1 frozen for Wave 10.
// ============================================================================

/// One parsed `raki ingest --format json` snapshot. Captures only the
/// fields `raki drift --from A --to B` needs (discovery doc list, diagnostics, owner
/// resolutions). The full envelope carries more (priorities, owners
/// directory, solver, inbox, owner_aggregates); we ignore those — the
/// diff command's contract is per-doc identity + diagnostic set +
/// per-owner finding count.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedSnapshot {
    /// Doc-id list from `discovery.docs` (Wave 10 additive). The order
    /// is preserved from the source envelope (`render_report_json`
    /// emits BTreeMap key order — alphabetical), but the diff treats
    /// it as a set.
    pub discovery_docs: Vec<String>,
    /// Per-doc status map from `discovery.doc_statuses` (Wave 16
    /// additive). Keys are doc ids (same as `discovery_docs`); values
    /// are lowercased status frontmatter strings (`approved`/`done`/
    /// `draft`/`proposed`/…) or `"unknown"` if the frontmatter was
    /// missing/unparseable in the source envelope, or the empty map
    /// when the envelope predates Wave 16. Used by `raki drift --gate`
    /// to decide whether a `discovery.removed` doc was approved/done
    /// (regression under `--threshold strict`) or merely a draft
    /// (allowed under either threshold).
    pub doc_statuses: BTreeMap<String, String>,
    /// All findings from the `diagnostics` array. Tuple identity for
    /// matching is `(kind, file, line, message)` — `resolved_owner` is
    /// carried for the owner inbox delta but NOT part of the
    /// diagnostic-identity tuple (a finding "moves owners" when
    /// alignment.toml changes, which is not what diff is about).
    pub diagnostics: Vec<ParsedDiagnostic>,
}

/// One parsed diagnostic finding from the `diagnostics[]` array of an
/// ingest snapshot. The diff matcher keys on `(kind, file, line,
/// message)`; `severity` and `resolved_owner` are along for the ride
/// (rendered in the diff output, used for inbox delta).
///
/// `line` is `Option<i64>` rather than `Option<usize>` because the
/// JSON envelope can carry `null` — and `null` is distinct from `0`
/// for the match key (per the line-null rule in the diff spec).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ParsedDiagnostic {
    pub file: String,
    pub line: Option<i64>,
    pub severity: String,
    pub kind: String,
    pub message: String,
    pub resolved_owner: Option<String>,
}

/// Error from parsing a `raki ingest --format json` snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotParseError {
    /// Malformed JSON (structural error at byte offset).
    Malformed { offset: usize, message: String },
    /// JSON parsed but is not the expected envelope shape (e.g. top
    /// level is an array instead of object, `discovery` is missing).
    ShapeMismatch(String),
}

impl std::fmt::Display for SnapshotParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SnapshotParseError::Malformed { offset, message } => {
                write!(f, "malformed JSON at offset {offset}: {message}")
            }
            SnapshotParseError::ShapeMismatch(msg) => {
                write!(f, "ingest envelope shape mismatch: {msg}")
            }
        }
    }
}

/// Parse a `raki ingest --format json` snapshot into a [`ParsedSnapshot`].
///
/// Only the fields the diff command needs are extracted (`discovery.docs`,
/// `diagnostics[]`). Other top-level keys (`fatal`, `owners`, `priorities`,
/// `solver`, `inbox`, `owner_aggregates`) are skipped silently — they're
/// part of the ingest contract but not part of the diff contract.
///
/// Tolerates the absence of `discovery.docs` (pre-Wave-10 envelopes) by
/// returning an empty list — but in that case the diff will treat all
/// docs as "removed from left" / "added to right" depending on which
/// snapshot is missing the field. Mixing Wave 9 and Wave 10 snapshots
/// is operator error; we don't try to repair it.
pub fn parse_ingest_snapshot(text: &str) -> Result<ParsedSnapshot, SnapshotParseError> {
    let value = json_parse(text)?;
    let JsonValue::Object(top) = value else {
        return Err(SnapshotParseError::ShapeMismatch(
            "top-level must be a JSON object".into(),
        ));
    };
    let mut snap = ParsedSnapshot::default();
    // discovery.docs (Wave 10 additive; tolerate absence).
    // discovery.doc_statuses (Wave 16 additive; tolerate absence — when
    // the field is missing the map stays empty and `drift --gate`'s strict
    // threshold treats every removed doc as "unknown status" → no regression).
    if let Some(JsonValue::Object(discovery)) = top.get("discovery") {
        if let Some(JsonValue::Array(docs)) = discovery.get("docs") {
            for d in docs {
                if let JsonValue::String(s) = d {
                    snap.discovery_docs.push(s.clone());
                }
            }
        }
        if let Some(JsonValue::Object(statuses)) = discovery.get("doc_statuses") {
            for (k, v) in statuses {
                if let JsonValue::String(s) = v {
                    snap.doc_statuses.insert(k.clone(), s.clone());
                }
            }
        }
    }
    // diagnostics[]
    if let Some(JsonValue::Array(diags)) = top.get("diagnostics") {
        for d in diags {
            let JsonValue::Object(obj) = d else { continue };
            let file = match obj.get("file") {
                Some(JsonValue::String(s)) => s.clone(),
                _ => String::new(),
            };
            let line = match obj.get("line") {
                Some(JsonValue::Number(n)) => Some(*n),
                Some(JsonValue::Null) | None => None,
                _ => None,
            };
            let severity = match obj.get("severity") {
                Some(JsonValue::String(s)) => s.clone(),
                _ => String::new(),
            };
            let kind = match obj.get("kind") {
                Some(JsonValue::String(s)) => s.clone(),
                _ => String::new(),
            };
            let message = match obj.get("message") {
                Some(JsonValue::String(s)) => s.clone(),
                _ => String::new(),
            };
            let resolved_owner = match obj.get("resolved_owner") {
                Some(JsonValue::String(s)) => Some(s.clone()),
                Some(JsonValue::Null) | None => None,
                _ => None,
            };
            snap.diagnostics.push(ParsedDiagnostic {
                file,
                line,
                severity,
                kind,
                message,
                resolved_owner,
            });
        }
    }
    Ok(snap)
}

// ----- Minimal JSON parser (zero deps, supports the shape ingest emits) -----

#[derive(Debug, Clone, PartialEq, Eq)]
enum JsonValue {
    Null,
    String(String),
    Number(i64),
    Array(Vec<JsonValue>),
    Object(BTreeMap<String, JsonValue>),
}

fn json_parse(text: &str) -> Result<JsonValue, SnapshotParseError> {
    let bytes = text.as_bytes();
    let mut pos = 0usize;
    skip_ws(bytes, &mut pos);
    let value = json_parse_value(bytes, &mut pos)?;
    skip_ws(bytes, &mut pos);
    if pos != bytes.len() {
        return Err(SnapshotParseError::Malformed {
            offset: pos,
            message: format!("trailing data after top-level value (byte {pos})"),
        });
    }
    Ok(value)
}

fn json_parse_value(bytes: &[u8], pos: &mut usize) -> Result<JsonValue, SnapshotParseError> {
    skip_ws(bytes, pos);
    if *pos >= bytes.len() {
        return Err(SnapshotParseError::Malformed {
            offset: *pos,
            message: "unexpected end of input".into(),
        });
    }
    match bytes[*pos] {
        b'{' => json_parse_object(bytes, pos),
        b'[' => json_parse_array(bytes, pos),
        b'"' => Ok(JsonValue::String(json_parse_string(bytes, pos)?)),
        b'n' => {
            if bytes.len() >= *pos + 4 && &bytes[*pos..*pos + 4] == b"null" {
                *pos += 4;
                Ok(JsonValue::Null)
            } else {
                Err(SnapshotParseError::Malformed {
                    offset: *pos,
                    message: "expected `null`".into(),
                })
            }
        }
        b't' => {
            // We don't expect booleans in ingest JSON, but tolerate them
            // (skip past, treat as Null — they only appear in extensions).
            if bytes.len() >= *pos + 4 && &bytes[*pos..*pos + 4] == b"true" {
                *pos += 4;
                Ok(JsonValue::Null)
            } else {
                Err(SnapshotParseError::Malformed {
                    offset: *pos,
                    message: "expected `true`".into(),
                })
            }
        }
        b'f' => {
            if bytes.len() >= *pos + 5 && &bytes[*pos..*pos + 5] == b"false" {
                *pos += 5;
                Ok(JsonValue::Null)
            } else {
                Err(SnapshotParseError::Malformed {
                    offset: *pos,
                    message: "expected `false`".into(),
                })
            }
        }
        b'-' | b'0'..=b'9' => Ok(JsonValue::Number(json_parse_number(bytes, pos)?)),
        other => Err(SnapshotParseError::Malformed {
            offset: *pos,
            message: format!("unexpected byte 0x{other:02x}"),
        }),
    }
}

fn json_parse_object(bytes: &[u8], pos: &mut usize) -> Result<JsonValue, SnapshotParseError> {
    debug_assert_eq!(bytes[*pos], b'{');
    *pos += 1;
    let mut map = BTreeMap::new();
    skip_ws(bytes, pos);
    if *pos < bytes.len() && bytes[*pos] == b'}' {
        *pos += 1;
        return Ok(JsonValue::Object(map));
    }
    loop {
        skip_ws(bytes, pos);
        if *pos >= bytes.len() || bytes[*pos] != b'"' {
            return Err(SnapshotParseError::Malformed {
                offset: *pos,
                message: "expected string key in object".into(),
            });
        }
        let key = json_parse_string(bytes, pos)?;
        skip_ws(bytes, pos);
        if *pos >= bytes.len() || bytes[*pos] != b':' {
            return Err(SnapshotParseError::Malformed {
                offset: *pos,
                message: "expected `:` after object key".into(),
            });
        }
        *pos += 1;
        let value = json_parse_value(bytes, pos)?;
        map.insert(key, value);
        skip_ws(bytes, pos);
        if *pos >= bytes.len() {
            return Err(SnapshotParseError::Malformed {
                offset: *pos,
                message: "unexpected end of object".into(),
            });
        }
        match bytes[*pos] {
            b',' => {
                *pos += 1;
                continue;
            }
            b'}' => {
                *pos += 1;
                return Ok(JsonValue::Object(map));
            }
            other => {
                return Err(SnapshotParseError::Malformed {
                    offset: *pos,
                    message: format!("expected `,` or `}}` in object, got 0x{other:02x}"),
                });
            }
        }
    }
}

fn json_parse_array(bytes: &[u8], pos: &mut usize) -> Result<JsonValue, SnapshotParseError> {
    debug_assert_eq!(bytes[*pos], b'[');
    *pos += 1;
    let mut arr = Vec::new();
    skip_ws(bytes, pos);
    if *pos < bytes.len() && bytes[*pos] == b']' {
        *pos += 1;
        return Ok(JsonValue::Array(arr));
    }
    loop {
        let value = json_parse_value(bytes, pos)?;
        arr.push(value);
        skip_ws(bytes, pos);
        if *pos >= bytes.len() {
            return Err(SnapshotParseError::Malformed {
                offset: *pos,
                message: "unexpected end of array".into(),
            });
        }
        match bytes[*pos] {
            b',' => {
                *pos += 1;
                continue;
            }
            b']' => {
                *pos += 1;
                return Ok(JsonValue::Array(arr));
            }
            other => {
                return Err(SnapshotParseError::Malformed {
                    offset: *pos,
                    message: format!("expected `,` or `]` in array, got 0x{other:02x}"),
                });
            }
        }
    }
}

fn json_parse_string(bytes: &[u8], pos: &mut usize) -> Result<String, SnapshotParseError> {
    debug_assert_eq!(bytes[*pos], b'"');
    *pos += 1;
    let mut out = String::new();
    while *pos < bytes.len() {
        let b = bytes[*pos];
        if b == b'"' {
            *pos += 1;
            return Ok(out);
        }
        if b == b'\\' {
            *pos += 1;
            if *pos >= bytes.len() {
                return Err(SnapshotParseError::Malformed {
                    offset: *pos,
                    message: "unterminated escape in string".into(),
                });
            }
            match bytes[*pos] {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'b' => out.push('\u{0008}'),
                b'f' => out.push('\u{000C}'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => {
                    if *pos + 4 >= bytes.len() {
                        return Err(SnapshotParseError::Malformed {
                            offset: *pos,
                            message: "truncated \\u escape".into(),
                        });
                    }
                    let hex = std::str::from_utf8(&bytes[*pos + 1..*pos + 5]).map_err(|_| {
                        SnapshotParseError::Malformed {
                            offset: *pos,
                            message: "invalid hex in \\u escape".into(),
                        }
                    })?;
                    let cp = u32::from_str_radix(hex, 16).map_err(|_| {
                        SnapshotParseError::Malformed {
                            offset: *pos,
                            message: format!("invalid \\u hex `{hex}`"),
                        }
                    })?;
                    // Note: we don't handle surrogate pairs — the ingest
                    // renderer never emits them (only \u00xx for low
                    // controls). If a future field carries non-BMP text
                    // it'll need the surrogate-pair join logic.
                    if let Some(c) = char::from_u32(cp) {
                        out.push(c);
                    } else {
                        return Err(SnapshotParseError::Malformed {
                            offset: *pos,
                            message: format!("\\u{hex} is not a valid scalar"),
                        });
                    }
                    *pos += 4;
                }
                other => {
                    return Err(SnapshotParseError::Malformed {
                        offset: *pos,
                        message: format!("unknown escape \\{}", other as char),
                    });
                }
            }
            *pos += 1;
            continue;
        }
        if b < 0x20 {
            return Err(SnapshotParseError::Malformed {
                offset: *pos,
                message: format!("bare control char 0x{b:02x} in string"),
            });
        }
        // UTF-8 byte (lead or continuation) — just push through.
        out.push(b as char);
        // Multi-byte UTF-8: identify the lead byte length and copy
        // continuation bytes verbatim into the String. We re-encode
        // through char to ensure validity.
        if b >= 0x80 {
            // Undo the naive push; do a proper UTF-8 decode.
            out.pop();
            let lead = b;
            let extra = if lead & 0xE0 == 0xC0 {
                1
            } else if lead & 0xF0 == 0xE0 {
                2
            } else if lead & 0xF8 == 0xF0 {
                3
            } else {
                return Err(SnapshotParseError::Malformed {
                    offset: *pos,
                    message: format!("invalid UTF-8 lead byte 0x{lead:02x}"),
                });
            };
            if *pos + extra >= bytes.len() {
                return Err(SnapshotParseError::Malformed {
                    offset: *pos,
                    message: "truncated UTF-8 sequence".into(),
                });
            }
            let s = std::str::from_utf8(&bytes[*pos..*pos + extra + 1]).map_err(|_| {
                SnapshotParseError::Malformed {
                    offset: *pos,
                    message: "invalid UTF-8 in string".into(),
                }
            })?;
            out.push_str(s);
            *pos += extra;
        }
        *pos += 1;
    }
    Err(SnapshotParseError::Malformed {
        offset: *pos,
        message: "unterminated string".into(),
    })
}

fn json_parse_number(bytes: &[u8], pos: &mut usize) -> Result<i64, SnapshotParseError> {
    let start = *pos;
    if bytes[*pos] == b'-' {
        *pos += 1;
    }
    while *pos < bytes.len() && (bytes[*pos].is_ascii_digit()) {
        *pos += 1;
    }
    // Tolerate (and skip) a decimal — ingest never emits floats but be
    // defensive. We truncate the fractional part.
    if *pos < bytes.len() && bytes[*pos] == b'.' {
        *pos += 1;
        while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
            *pos += 1;
        }
    }
    // Tolerate scientific notation.
    if *pos < bytes.len() && (bytes[*pos] == b'e' || bytes[*pos] == b'E') {
        *pos += 1;
        if *pos < bytes.len() && (bytes[*pos] == b'+' || bytes[*pos] == b'-') {
            *pos += 1;
        }
        while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
            *pos += 1;
        }
    }
    let s =
        std::str::from_utf8(&bytes[start..*pos]).map_err(|_| SnapshotParseError::Malformed {
            offset: start,
            message: "invalid number bytes".into(),
        })?;
    // Parse the integer prefix only (strip anything past the first
    // non-digit-or-sign). For ingest values (line numbers, counts) the
    // integer parse is the right answer.
    let trimmed_end = s
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_digit() || *c == '-')
        .last()
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    let int_str = &s[..trimmed_end];
    int_str
        .parse::<i64>()
        .map_err(|e| SnapshotParseError::Malformed {
            offset: start,
            message: format!("number parse failed: {e} (got `{s}`)"),
        })
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() {
        match bytes[*pos] {
            b' ' | b'\t' | b'\n' | b'\r' => *pos += 1,
            _ => break,
        }
    }
}

// ============================================================================
// Wave 10 delta computation + rendering
// ============================================================================

/// The structured delta between two `ParsedSnapshot`s. Top-level keys
/// (`discovery`, `diagnostics`, `inbox_delta`) match the JSON envelope
/// emitted by [`render_diff_json`]; the `left` / `right` paths are
/// supplied by the caller (CLI) and folded in at render time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotDelta {
    pub discovery: DiscoveryDelta,
    pub diagnostics: DiagnosticsDelta,
    /// `Some` when at least one snapshot has at least one finding with
    /// a non-null `resolved_owner` — otherwise neither snapshot has
    /// owner-routable data and the per-owner partition would be
    /// vacuous. (Spec: "Owner inbox delta (when both snapshots have
    /// owner data)" — we use OR-presence so a partial dataset still
    /// emits the section; documented in the projection doc.)
    pub inbox_delta: Option<InboxDelta>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscoveryDelta {
    /// Doc ids in right but not in left.
    pub added: Vec<String>,
    /// Doc ids in left but not in right.
    pub removed: Vec<String>,
    /// Doc ids in both BUT with different finding sets.
    pub changed: Vec<String>,
    /// Count of doc ids in both with identical finding sets.
    pub unchanged: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiagnosticsDelta {
    /// Findings in right but not in left.
    pub added: Vec<ParsedDiagnostic>,
    /// Findings in left but not in right.
    pub removed: Vec<ParsedDiagnostic>,
}

impl DiagnosticsDelta {
    pub fn summary_added(&self) -> usize {
        self.added.len()
    }
    pub fn summary_removed(&self) -> usize {
        self.removed.len()
    }
    pub fn summary_net(&self) -> i64 {
        self.added.len() as i64 - self.removed.len() as i64
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InboxDelta {
    /// `by_owner["<email>"] = (added, removed, net)`. Sorted by email
    /// (BTreeMap iteration order).
    pub by_owner: BTreeMap<String, OwnerDelta>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerDelta {
    pub added: usize,
    pub removed: usize,
    pub net: i64,
}

/// Compute the structured delta between two parsed snapshots.
///
/// Semantics (spec — Wave 10):
///   * `discovery.added/removed`: set difference on `discovery_docs`.
///   * `discovery.changed`: doc-ids in both, where the per-doc
///     diagnostic SET (matched by `(kind, file, line, message)` tuple)
///     differs. Set-equality, not count-equality.
///   * `discovery.unchanged`: count of in-both docs with identical sets.
///   * `diagnostics.added/removed`: set difference on the full
///     diagnostic tuple `(kind, file, line, message)` across the whole
///     corpus (NOT per-doc; the same finding moving between docs is
///     impossible since `file` is part of the key).
///   * `inbox_delta.by_owner`: per-`resolved_owner` finding counts
///     across `diagnostics.added/removed`. Emitted only when either
///     snapshot has at least one diagnostic with non-null
///     `resolved_owner` (predicate explained on the
///     `SnapshotDelta::inbox_delta` field).
pub fn compute_diff(left: &ParsedSnapshot, right: &ParsedSnapshot) -> SnapshotDelta {
    // ----- discovery -----
    let left_docs: BTreeSet<&str> = left.discovery_docs.iter().map(String::as_str).collect();
    let right_docs: BTreeSet<&str> = right.discovery_docs.iter().map(String::as_str).collect();
    let added: Vec<String> = right_docs
        .difference(&left_docs)
        .map(|s| (*s).to_string())
        .collect();
    let removed: Vec<String> = left_docs
        .difference(&right_docs)
        .map(|s| (*s).to_string())
        .collect();
    // For the `changed` / `unchanged` partition: bucket every finding
    // by its source doc id (derived from `file`), then compare per-doc
    // sets. Findings whose file doesn't map to a formal-doc id are
    // bucketed under `__unattached__` — they participate in the
    // corpus-wide diagnostic delta but NOT in per-doc changed (because
    // they have no doc to attach to).
    let left_by_doc = bucket_findings_by_doc(&left.diagnostics);
    let right_by_doc = bucket_findings_by_doc(&right.diagnostics);
    let mut changed: Vec<String> = Vec::new();
    let mut unchanged: usize = 0;
    let in_both: BTreeSet<&str> = left_docs.intersection(&right_docs).copied().collect();
    for doc in &in_both {
        let lset = left_by_doc.get(*doc);
        let rset = right_by_doc.get(*doc);
        let same = match (lset, rset) {
            (None, None) => true,
            (Some(l), Some(r)) => l == r,
            (Some(l), None) => l.is_empty(),
            (None, Some(r)) => r.is_empty(),
        };
        if same {
            unchanged += 1;
        } else {
            changed.push((*doc).to_string());
        }
    }
    let discovery = DiscoveryDelta {
        added,
        removed,
        changed,
        unchanged,
    };
    // ----- diagnostics -----
    // Set difference on the full tuple; preserve a deterministic order
    // (sort by (file, line, kind, message)) for output stability.
    let left_set: BTreeSet<&ParsedDiagnostic> = left.diagnostics.iter().collect();
    let right_set: BTreeSet<&ParsedDiagnostic> = right.diagnostics.iter().collect();
    let mut diag_added: Vec<ParsedDiagnostic> = right_set
        .difference(&left_set)
        .map(|d| (*d).clone())
        .collect();
    let mut diag_removed: Vec<ParsedDiagnostic> = left_set
        .difference(&right_set)
        .map(|d| (*d).clone())
        .collect();
    diag_added.sort();
    diag_removed.sort();
    let diagnostics = DiagnosticsDelta {
        added: diag_added,
        removed: diag_removed,
    };
    // ----- inbox delta -----
    let any_owner_data = left.diagnostics.iter().any(|d| d.resolved_owner.is_some())
        || right.diagnostics.iter().any(|d| d.resolved_owner.is_some());
    let inbox_delta = if any_owner_data {
        let mut by_owner: BTreeMap<String, OwnerDelta> = BTreeMap::new();
        for d in &diagnostics.added {
            if let Some(email) = &d.resolved_owner {
                let entry = by_owner.entry(email.clone()).or_default();
                entry.added += 1;
                entry.net = entry.added as i64 - entry.removed as i64;
            }
        }
        for d in &diagnostics.removed {
            if let Some(email) = &d.resolved_owner {
                let entry = by_owner.entry(email.clone()).or_default();
                entry.removed += 1;
                entry.net = entry.added as i64 - entry.removed as i64;
            }
        }
        Some(InboxDelta { by_owner })
    } else {
        None
    };
    SnapshotDelta {
        discovery,
        diagnostics,
        inbox_delta,
    }
}

fn bucket_findings_by_doc(
    diagnostics: &[ParsedDiagnostic],
) -> BTreeMap<String, BTreeSet<ParsedDiagnostic>> {
    let mut out: BTreeMap<String, BTreeSet<ParsedDiagnostic>> = BTreeMap::new();
    for d in diagnostics {
        let path = std::path::Path::new(&d.file);
        let bucket = doc_id_from_path(path).unwrap_or_else(|| "__unattached__".to_string());
        out.entry(bucket).or_default().insert(d.clone());
    }
    out
}

/// Render the Wave 10 diff envelope as JSON. Top-level keys (Tier 1
/// per DEC-RAKI-006): `left`, `right`, `discovery`, `diagnostics`,
/// `inbox_delta`. `inbox_delta` is omitted when neither snapshot
/// carries owner data.
pub fn render_diff_json(left_path: &str, right_path: &str, delta: &SnapshotDelta) -> String {
    let mut out = String::new();
    out.push('{');
    out.push_str("\"left\":\"");
    out.push_str(&json_escape(left_path));
    out.push_str("\",\"right\":\"");
    out.push_str(&json_escape(right_path));
    out.push_str("\",\"discovery\":{");
    // added
    out.push_str("\"added\":[");
    let mut first = true;
    for id in &delta.discovery.added {
        if !first {
            out.push(',');
        }
        first = false;
        out.push('"');
        out.push_str(&json_escape(id));
        out.push('"');
    }
    out.push(']');
    // removed
    out.push_str(",\"removed\":[");
    let mut first = true;
    for id in &delta.discovery.removed {
        if !first {
            out.push(',');
        }
        first = false;
        out.push('"');
        out.push_str(&json_escape(id));
        out.push('"');
    }
    out.push(']');
    // changed
    out.push_str(",\"changed\":[");
    let mut first = true;
    for id in &delta.discovery.changed {
        if !first {
            out.push(',');
        }
        first = false;
        out.push('"');
        out.push_str(&json_escape(id));
        out.push('"');
    }
    out.push(']');
    out.push_str(&format!(",\"unchanged\":{}", delta.discovery.unchanged));
    out.push('}');
    // diagnostics
    out.push_str(",\"diagnostics\":{");
    out.push_str("\"added\":[");
    let mut first = true;
    for d in &delta.diagnostics.added {
        if !first {
            out.push(',');
        }
        first = false;
        render_finding_into(&mut out, d);
    }
    out.push(']');
    out.push_str(",\"removed\":[");
    let mut first = true;
    for d in &delta.diagnostics.removed {
        if !first {
            out.push(',');
        }
        first = false;
        render_finding_into(&mut out, d);
    }
    out.push(']');
    let _ = write!(
        out,
        ",\"summary\":{{\"added\":{},\"removed\":{},\"net\":{}}}",
        delta.diagnostics.summary_added(),
        delta.diagnostics.summary_removed(),
        delta.diagnostics.summary_net()
    );
    out.push('}');
    // inbox_delta (optional)
    if let Some(inbox) = &delta.inbox_delta {
        out.push_str(",\"inbox_delta\":{\"by_owner\":{");
        let mut first = true;
        for (email, row) in &inbox.by_owner {
            if !first {
                out.push(',');
            }
            first = false;
            out.push('"');
            out.push_str(&json_escape(email));
            let _ = write!(
                out,
                "\":{{\"added\":{},\"removed\":{},\"net\":{}}}",
                row.added, row.removed, row.net
            );
        }
        out.push_str("}}");
    }
    out.push('}');
    out
}

fn render_finding_into(out: &mut String, d: &ParsedDiagnostic) {
    out.push_str("{\"file\":\"");
    out.push_str(&json_escape(&d.file));
    out.push_str("\",\"line\":");
    match d.line {
        Some(n) => {
            let _ = write!(out, "{n}");
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"severity\":\"");
    out.push_str(&json_escape(&d.severity));
    out.push_str("\",\"kind\":\"");
    out.push_str(&json_escape(&d.kind));
    out.push_str("\",\"message\":\"");
    out.push_str(&json_escape(&d.message));
    out.push_str("\",\"resolved_owner\":");
    match &d.resolved_owner {
        Some(s) => {
            out.push('"');
            out.push_str(&json_escape(s));
            out.push('"');
        }
        None => out.push_str("null"),
    }
    out.push('}');
}

/// Render the Wave 10 diff as a human-readable table for `--format
/// table` (default). Layout per spec; doc ids and findings appear in
/// the deterministic order computed by [`compute_diff`].
pub fn render_diff_table(left_path: &str, right_path: &str, delta: &SnapshotDelta) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "raki drift");
    let _ = writeln!(out, "  left:  {left_path}");
    let _ = writeln!(out, "  right: {right_path}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "Discovery: +{} added / -{} removed / ~{} changed / ={} unchanged",
        delta.discovery.added.len(),
        delta.discovery.removed.len(),
        delta.discovery.changed.len(),
        delta.discovery.unchanged
    );
    for id in &delta.discovery.added {
        let _ = writeln!(out, "  + {id}");
    }
    for id in &delta.discovery.removed {
        let _ = writeln!(out, "  - {id}");
    }
    for id in &delta.discovery.changed {
        let _ = writeln!(out, "  ~ {id}");
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "Diagnostics: +{} added / -{} removed (net {:+})",
        delta.diagnostics.summary_added(),
        delta.diagnostics.summary_removed(),
        delta.diagnostics.summary_net()
    );
    for d in &delta.diagnostics.added {
        let _ = writeln!(out, "  + {}", format_finding_line(d));
    }
    for d in &delta.diagnostics.removed {
        let _ = writeln!(out, "  - {}", format_finding_line(d));
    }
    if let Some(inbox) = &delta.inbox_delta {
        let _ = writeln!(out);
        let _ = writeln!(out, "Owner inbox delta:");
        for (email, row) in &inbox.by_owner {
            let _ = writeln!(
                out,
                "  {email}: +{} / -{} / net {:+}",
                row.added, row.removed, row.net
            );
        }
    }
    out
}

fn format_finding_line(d: &ParsedDiagnostic) -> String {
    let line_str = match d.line {
        Some(n) => format!(":{n}"),
        None => String::new(),
    };
    format!(
        "[{sev}] {file}{line} {kind} {msg}",
        sev = d.severity,
        file = d.file,
        line = line_str,
        kind = d.kind,
        msg = d.message,
    )
}

// ============================================================================
// Wave 12 — per-doc parse-cache: on-disk JSON serialization
// ============================================================================

/// Default cache file basename, written under the configured
/// `--cache-dir`. The `-v1` infix is informational (the real version
/// gate is [`CACHE_VERSION`] stamped inside the envelope) — it lets an
/// operator who eyeballs the filename see at a glance which cache
/// shape generation they're looking at.
pub const CACHE_FILENAME: &str = "ingest-v1.json";

/// Render an [`IngestCache`] as a single-line JSON envelope.
///
/// Shape (stable across runs against the same input):
///
/// ```json
/// {"version":1,"entries":{"<abs-path>":{"mtime":N,"len":N,"hash":"…","parsed":{…}},…}}
/// ```
///
/// Path keys are emitted in `BTreeMap` order (alphabetical), so two
/// runs produce byte-identical cache files when the inputs are
/// identical. The `parsed` sub-object mirrors [`ParsedDoc`]'s field
/// layout (`path`, `doc_type`, `frontmatter`, `sections`,
/// `local_links`). Hand-rolled JSON because the workspace forbids
/// external crates (the project rule "Zero external Rust
/// dependencies").
pub fn render_cache_json(cache: &IngestCache) -> String {
    let mut out = String::new();
    out.push('{');
    let _ = write!(&mut out, "\"version\":{}", cache.version);
    out.push_str(",\"entries\":{");
    let mut first = true;
    for (path_key, entry) in &cache.entries {
        if !first {
            out.push(',');
        }
        first = false;
        out.push('"');
        out.push_str(&json_escape(path_key));
        out.push_str("\":");
        push_cache_entry_json(&mut out, entry);
    }
    out.push_str("}}");
    out
}

fn push_cache_entry_json(out: &mut String, entry: &CacheEntry) {
    out.push('{');
    let _ = write!(out, "\"mtime\":{}", entry.mtime);
    let _ = write!(out, ",\"len\":{}", entry.len);
    out.push_str(",\"hash\":\"");
    out.push_str(&json_escape(&entry.hash));
    out.push_str("\",\"parsed\":");
    push_parsed_doc_json(out, &entry.parsed);
    out.push('}');
}

fn push_parsed_doc_json(out: &mut String, doc: &ParsedDoc) {
    out.push_str("{\"path\":\"");
    out.push_str(&json_escape(&doc.path.display().to_string()));
    out.push_str("\",\"doc_type\":\"");
    out.push_str(doc.doc_type.as_str());
    out.push_str("\",\"frontmatter\":");
    push_frontmatter_json(out, &doc.frontmatter);
    out.push_str(",\"sections\":[");
    let mut first = true;
    for (level, text, line) in &doc.sections {
        if !first {
            out.push(',');
        }
        first = false;
        let _ = write!(
            out,
            "{{\"level\":{},\"text\":\"{}\",\"line\":{}}}",
            level,
            json_escape(text),
            line
        );
    }
    out.push_str("],\"local_links\":[");
    let mut first = true;
    for (target, line) in &doc.local_links {
        if !first {
            out.push(',');
        }
        first = false;
        let _ = write!(
            out,
            "{{\"target\":\"{}\",\"line\":{}}}",
            json_escape(target),
            line
        );
    }
    out.push(']');
    out.push('}');
}

fn push_frontmatter_json(out: &mut String, fm: &Frontmatter) {
    out.push_str("{\"entries\":[");
    let mut first = true;
    for e in &fm.entries {
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str("{\"key\":\"");
        out.push_str(&json_escape(&e.key));
        out.push_str("\",\"line\":");
        let _ = write!(out, "{}", e.line);
        out.push_str(",\"value\":");
        push_fm_value_json(out, &e.value);
        out.push('}');
    }
    out.push_str("]}");
}

fn push_fm_value_json(out: &mut String, value: &FmValue) {
    // Tag-on-discriminant encoding: `{"t":"<tag>","v":<payload>}`.
    // Five variants: Scalar(s), Block(s), List(items), EmptyList, Null.
    // The discriminant is a tiny string so deserialization is a single
    // string-equality switch.
    match value {
        FmValue::Scalar(s) => {
            out.push_str("{\"t\":\"s\",\"v\":\"");
            out.push_str(&json_escape(s));
            out.push_str("\"}");
        }
        FmValue::Block(s) => {
            out.push_str("{\"t\":\"b\",\"v\":\"");
            out.push_str(&json_escape(s));
            out.push_str("\"}");
        }
        FmValue::List(items) => {
            out.push_str("{\"t\":\"l\",\"v\":[");
            let mut first = true;
            for it in items {
                if !first {
                    out.push(',');
                }
                first = false;
                out.push('"');
                out.push_str(&json_escape(it));
                out.push('"');
            }
            out.push_str("]}");
        }
        FmValue::EmptyList => out.push_str("{\"t\":\"e\"}"),
        FmValue::Null => out.push_str("{\"t\":\"n\"}"),
    }
}

/// Errors returned from [`parse_cache_json`]. Library-internal usage
/// only — the CLI treats every variant the same way (discard the
/// cache, treat as empty, full re-parse, write a fresh cache on save).
/// Exposed for completeness; future callers may want finer error
/// classification (e.g. "version mismatch is a clean upgrade" vs
/// "malformed JSON is operator-corrupted").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheParseError {
    /// Underlying JSON parse failed (corrupt cache file).
    Malformed(String),
    /// Cache file's `version` field does not match [`CACHE_VERSION`].
    /// Recoverable — discard and treat as empty.
    VersionMismatch { found: u32, expected: u32 },
    /// JSON parsed but the shape is wrong (e.g. top-level isn't an
    /// object, `entries` isn't a map). Treated as corrupt.
    ShapeMismatch(String),
}

impl std::fmt::Display for CacheParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CacheParseError::Malformed(s) => write!(f, "malformed cache file: {s}"),
            CacheParseError::VersionMismatch { found, expected } => write!(
                f,
                "cache version mismatch: file has version {found}, current is {expected}"
            ),
            CacheParseError::ShapeMismatch(s) => write!(f, "cache shape mismatch: {s}"),
        }
    }
}

/// Parse a cache file's JSON text back into an [`IngestCache`].
///
/// Strict on version: if the envelope's `version` differs from
/// [`CACHE_VERSION`], returns
/// [`CacheParseError::VersionMismatch`]. Caller is expected to discard
/// and treat as empty (full re-parse). Strict on shape: any malformed
/// entry returns `ShapeMismatch`. The CLI's load path treats every
/// error the same way (graceful fallback to empty cache), but the
/// distinction is preserved for future diagnostics.
pub fn parse_cache_json(text: &str) -> Result<IngestCache, CacheParseError> {
    let value = json_parse(text).map_err(|e| CacheParseError::Malformed(format!("{e}")))?;
    let JsonValue::Object(top) = value else {
        return Err(CacheParseError::ShapeMismatch(
            "top-level must be a JSON object".into(),
        ));
    };
    let version = match top.get("version") {
        Some(JsonValue::Number(n)) if *n >= 0 => *n as u32,
        Some(other) => {
            return Err(CacheParseError::ShapeMismatch(format!(
                "`version` must be a non-negative integer, got {other:?}"
            )));
        }
        None => {
            return Err(CacheParseError::ShapeMismatch(
                "missing `version` field".into(),
            ));
        }
    };
    if version != CACHE_VERSION {
        return Err(CacheParseError::VersionMismatch {
            found: version,
            expected: CACHE_VERSION,
        });
    }
    let mut entries: BTreeMap<String, CacheEntry> = BTreeMap::new();
    if let Some(JsonValue::Object(entry_map)) = top.get("entries") {
        for (path_key, raw) in entry_map {
            let entry = parse_cache_entry(raw)?;
            entries.insert(path_key.clone(), entry);
        }
    } else if top.contains_key("entries") {
        return Err(CacheParseError::ShapeMismatch(
            "`entries` must be a JSON object".into(),
        ));
    }
    Ok(IngestCache { version, entries })
}

fn parse_cache_entry(value: &JsonValue) -> Result<CacheEntry, CacheParseError> {
    let JsonValue::Object(obj) = value else {
        return Err(CacheParseError::ShapeMismatch(
            "cache entry must be an object".into(),
        ));
    };
    let mtime = match obj.get("mtime") {
        Some(JsonValue::Number(n)) => *n,
        _ => {
            return Err(CacheParseError::ShapeMismatch(
                "entry.mtime must be an integer".into(),
            ));
        }
    };
    let len = match obj.get("len") {
        Some(JsonValue::Number(n)) if *n >= 0 => *n as u64,
        _ => {
            return Err(CacheParseError::ShapeMismatch(
                "entry.len must be a non-negative integer".into(),
            ));
        }
    };
    let hash = match obj.get("hash") {
        Some(JsonValue::String(s)) => s.clone(),
        _ => {
            return Err(CacheParseError::ShapeMismatch(
                "entry.hash must be a string".into(),
            ));
        }
    };
    let parsed = match obj.get("parsed") {
        Some(v) => parse_parsed_doc(v)?,
        None => {
            return Err(CacheParseError::ShapeMismatch(
                "entry.parsed missing".into(),
            ));
        }
    };
    Ok(CacheEntry {
        mtime,
        len,
        hash,
        parsed,
    })
}

fn parse_parsed_doc(value: &JsonValue) -> Result<ParsedDoc, CacheParseError> {
    let JsonValue::Object(obj) = value else {
        return Err(CacheParseError::ShapeMismatch(
            "parsed must be an object".into(),
        ));
    };
    let path = match obj.get("path") {
        Some(JsonValue::String(s)) => PathBuf::from(s),
        _ => {
            return Err(CacheParseError::ShapeMismatch(
                "parsed.path must be a string".into(),
            ));
        }
    };
    let doc_type = match obj.get("doc_type") {
        Some(JsonValue::String(s)) => match s.as_str() {
            "REQ" => DocType::Req,
            "DEC" => DocType::Dec,
            "RES" => DocType::Res,
            "DES" => DocType::Des,
            other => {
                return Err(CacheParseError::ShapeMismatch(format!(
                    "unknown doc_type `{other}`"
                )));
            }
        },
        _ => {
            return Err(CacheParseError::ShapeMismatch(
                "parsed.doc_type must be a string".into(),
            ));
        }
    };
    let frontmatter = match obj.get("frontmatter") {
        Some(v) => parse_frontmatter_json(v)?,
        None => Frontmatter::default(),
    };
    let mut sections: Vec<(usize, String, usize)> = Vec::new();
    if let Some(JsonValue::Array(arr)) = obj.get("sections") {
        for item in arr {
            let JsonValue::Object(o) = item else {
                return Err(CacheParseError::ShapeMismatch(
                    "section must be an object".into(),
                ));
            };
            let level = match o.get("level") {
                Some(JsonValue::Number(n)) if *n >= 0 => *n as usize,
                _ => {
                    return Err(CacheParseError::ShapeMismatch(
                        "section.level must be a non-negative integer".into(),
                    ));
                }
            };
            let text = match o.get("text") {
                Some(JsonValue::String(s)) => s.clone(),
                _ => {
                    return Err(CacheParseError::ShapeMismatch(
                        "section.text must be a string".into(),
                    ));
                }
            };
            let line = match o.get("line") {
                Some(JsonValue::Number(n)) if *n >= 0 => *n as usize,
                _ => {
                    return Err(CacheParseError::ShapeMismatch(
                        "section.line must be a non-negative integer".into(),
                    ));
                }
            };
            sections.push((level, text, line));
        }
    }
    let mut local_links: Vec<(String, usize)> = Vec::new();
    if let Some(JsonValue::Array(arr)) = obj.get("local_links") {
        for item in arr {
            let JsonValue::Object(o) = item else {
                return Err(CacheParseError::ShapeMismatch(
                    "local_link must be an object".into(),
                ));
            };
            let target = match o.get("target") {
                Some(JsonValue::String(s)) => s.clone(),
                _ => {
                    return Err(CacheParseError::ShapeMismatch(
                        "local_link.target must be a string".into(),
                    ));
                }
            };
            let line = match o.get("line") {
                Some(JsonValue::Number(n)) if *n >= 0 => *n as usize,
                _ => {
                    return Err(CacheParseError::ShapeMismatch(
                        "local_link.line must be a non-negative integer".into(),
                    ));
                }
            };
            local_links.push((target, line));
        }
    }
    Ok(ParsedDoc {
        path,
        doc_type,
        frontmatter,
        sections,
        local_links,
    })
}

fn parse_frontmatter_json(value: &JsonValue) -> Result<Frontmatter, CacheParseError> {
    let JsonValue::Object(obj) = value else {
        return Err(CacheParseError::ShapeMismatch(
            "frontmatter must be an object".into(),
        ));
    };
    let mut fm = Frontmatter::default();
    let Some(JsonValue::Array(arr)) = obj.get("entries") else {
        // Empty/missing entries → empty Frontmatter is valid.
        return Ok(fm);
    };
    for item in arr {
        let JsonValue::Object(o) = item else {
            return Err(CacheParseError::ShapeMismatch(
                "frontmatter entry must be an object".into(),
            ));
        };
        let key = match o.get("key") {
            Some(JsonValue::String(s)) => s.clone(),
            _ => {
                return Err(CacheParseError::ShapeMismatch(
                    "fm.entry.key must be a string".into(),
                ));
            }
        };
        let line = match o.get("line") {
            Some(JsonValue::Number(n)) if *n >= 0 => *n as usize,
            _ => {
                return Err(CacheParseError::ShapeMismatch(
                    "fm.entry.line must be a non-negative integer".into(),
                ));
            }
        };
        let value = match o.get("value") {
            Some(v) => parse_fm_value(v)?,
            None => {
                return Err(CacheParseError::ShapeMismatch(
                    "fm.entry.value missing".into(),
                ));
            }
        };
        fm.entries.push(FmEntry { key, line, value });
    }
    Ok(fm)
}

fn parse_fm_value(value: &JsonValue) -> Result<FmValue, CacheParseError> {
    let JsonValue::Object(obj) = value else {
        return Err(CacheParseError::ShapeMismatch(
            "fm value must be a tagged object".into(),
        ));
    };
    let tag = match obj.get("t") {
        Some(JsonValue::String(s)) => s.as_str(),
        _ => {
            return Err(CacheParseError::ShapeMismatch(
                "fm value missing `t` discriminant".into(),
            ));
        }
    };
    match tag {
        "s" => {
            let v = match obj.get("v") {
                Some(JsonValue::String(s)) => s.clone(),
                _ => {
                    return Err(CacheParseError::ShapeMismatch(
                        "fm Scalar value must be a string".into(),
                    ));
                }
            };
            Ok(FmValue::Scalar(v))
        }
        "b" => {
            let v = match obj.get("v") {
                Some(JsonValue::String(s)) => s.clone(),
                _ => {
                    return Err(CacheParseError::ShapeMismatch(
                        "fm Block value must be a string".into(),
                    ));
                }
            };
            Ok(FmValue::Block(v))
        }
        "l" => {
            let items = match obj.get("v") {
                Some(JsonValue::Array(arr)) => {
                    let mut out = Vec::with_capacity(arr.len());
                    for it in arr {
                        match it {
                            JsonValue::String(s) => out.push(s.clone()),
                            _ => {
                                return Err(CacheParseError::ShapeMismatch(
                                    "fm List items must be strings".into(),
                                ));
                            }
                        }
                    }
                    out
                }
                _ => {
                    return Err(CacheParseError::ShapeMismatch(
                        "fm List value must be an array".into(),
                    ));
                }
            };
            Ok(FmValue::List(items))
        }
        "e" => Ok(FmValue::EmptyList),
        "n" => Ok(FmValue::Null),
        other => Err(CacheParseError::ShapeMismatch(format!(
            "unknown fm-value tag `{other}`"
        ))),
    }
}

/// Default cache directory under `<root>`. Matches the spec's
/// `<root>/.raki/cache/` layout: a hidden state directory (mirroring
/// the `<root>/.hueraki/` skip-list precedent) holding generated
/// artefacts that an operator can blow away to force a full re-parse.
///
/// The CLI overrides this via `--cache-dir <path>` for CI use cases
/// where the workspace is ephemeral and cache should live elsewhere
/// (e.g. a build-server-shared mount).
pub fn default_cache_dir(root: &Path) -> PathBuf {
    root.join(".raki").join("cache")
}

/// Default cache file path under `<root>` (i.e.
/// `<root>/.raki/cache/ingest-v1.json`).
pub fn default_cache_path(root: &Path) -> PathBuf {
    default_cache_dir(root).join(CACHE_FILENAME)
}

/// Load a cache from `path`. Returns an empty cache (stamped with
/// [`CACHE_VERSION`]) when:
///
/// - the file does not exist;
/// - the file exists but is unreadable;
/// - the file's JSON is malformed;
/// - the file's `version` does not match [`CACHE_VERSION`];
/// - the file's shape is otherwise wrong.
///
/// In every failure case, the CLI silently falls back to "fresh
/// parse, write new cache on save" — the cache is a performance
/// optimization, never a source of truth. Returning `IngestCache`
/// directly (not `Result`) makes call sites trivial.
pub fn load_cache(path: &Path) -> IngestCache {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => {
            return IngestCache {
                version: CACHE_VERSION,
                entries: BTreeMap::new(),
            };
        }
    };
    match parse_cache_json(&text) {
        Ok(c) => c,
        Err(_) => IngestCache {
            version: CACHE_VERSION,
            entries: BTreeMap::new(),
        },
    }
}

/// Write a cache to `path`. Creates the parent directory if missing.
/// Returns the underlying `io::Error` on failure so the CLI can decide
/// whether to surface it (today: write-failure is a soft warning, not
/// an exit-code change).
pub fn save_cache(cache: &IngestCache, path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, render_cache_json(cache))?;
    Ok(())
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("hueraki-ingest-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn looks_like_formal_doc_accepts_real_corpus_shapes() {
        assert!(looks_like_formal_doc("REQ-RAKI-001-foo-bar"));
        assert!(looks_like_formal_doc("REQ-RAKI-001"));
        assert!(looks_like_formal_doc("DEC-APEX-003"));
        assert!(looks_like_formal_doc("RES-XPROD-007-ecosystem-scan"));
        assert!(looks_like_formal_doc("DES-VIBE-003-sidebar-badge"));
        // Multi-segment product codes seen in `<requirements>`.
        assert!(looks_like_formal_doc("REQ-XPROD-INV-003-no-secrets"));
        assert!(looks_like_formal_doc("REQ-OPENFGA-RS-001-zanzibar"));
        assert!(looks_like_formal_doc("REQ-DRAFT-DF-078-ci-cd"));
        assert!(looks_like_formal_doc("DES-DARKFACTORY-001-landing"));
    }

    #[test]
    fn looks_like_formal_doc_rejects_garbage() {
        assert!(!looks_like_formal_doc("README"));
        assert!(!looks_like_formal_doc("REQ-RAKI")); // no number
        assert!(!looks_like_formal_doc("REQ-raki-001")); // lowercase product
        assert!(!looks_like_formal_doc("XXX-RAKI-001")); // bad prefix
        assert!(!looks_like_formal_doc("REQ-RAKI-001-XX")); // uppercase tail
    }

    #[test]
    fn id_from_stem_strips_kebab_tail() {
        assert_eq!(id_from_stem("REQ-RAKI-001-foo-bar"), "REQ-RAKI-001");
        assert_eq!(id_from_stem("REQ-RAKI-001"), "REQ-RAKI-001");
        assert_eq!(
            id_from_stem("REQ-XPROD-INV-003-no-secrets"),
            "REQ-XPROD-INV-003"
        );
    }

    #[test]
    fn alignment_toml_parses_dotted_owner_sections_and_priority_map() {
        let src = r#"
[owners.alice]
handle = "@alice"
email = "maintainer@example.invalid"
source = "git-history"

[owners.ad]
handle = "@ad"
email = "ad@example.invalid"

[priority_map]
high = "P1"
medium = "P2"
low = "P3"
"#;
        let parsed = parse_alignment_toml(src);
        assert_eq!(
            parsed.owners.get("@alice").map(String::as_str),
            Some("maintainer@example.invalid")
        );
        assert_eq!(
            parsed.owners.get("@ad").map(String::as_str),
            Some("ad@example.invalid")
        );
        assert_eq!(
            parsed.priority_map.get("high").map(String::as_str),
            Some("P1")
        );
        assert_eq!(
            parsed.priority_map.get("medium").map(String::as_str),
            Some("P2")
        );
        assert_eq!(
            parsed.priority_map.get("low").map(String::as_str),
            Some("P3")
        );
    }

    #[test]
    fn frontmatter_handles_block_scalars_and_lists() {
        let src = r#"---
id: REQ-RAKI-001
title: Some title
status: proposed
scope: raki
priority: high
owner: "@ad"
audience:
  - product-operator
  - requirements-author
outcome: >
  This is a folded multi-line
  block scalar that should not
  consume the next field.
derives_from: []
decisions: [DEC-RAKI-001]
superseded_by: null
---

## Summary
Body."#;
        let (fm, body_start) = parse_frontmatter(src);
        assert_eq!(
            fm.get_scalar("id").map(String::as_str),
            Some("REQ-RAKI-001")
        );
        assert_eq!(fm.get_scalar("priority").map(String::as_str), Some("high"));
        assert_eq!(fm.get_scalar("owner").map(String::as_str), Some("@ad"));
        // List parsing
        let audience = fm.get_list("audience");
        assert_eq!(audience, vec!["product-operator", "requirements-author"]);
        let decisions = fm.get_list("decisions");
        assert_eq!(decisions, vec!["DEC-RAKI-001"]);
        // Block scalar folded
        let outcome = fm.get_scalar("outcome").unwrap();
        assert!(
            outcome.contains("folded multi-line"),
            "outcome = {outcome:?}"
        );
        assert!(outcome.contains("next field"));
        // `derives_from: []` is empty
        assert!(fm.get_list("derives_from").is_empty());
        // body_start should be the line after the closing ---
        assert!(body_start > 1);
    }

    #[test]
    fn priority_mapping_includes_source_and_compiled() {
        // Build a tiny fixture root and ingest it.
        let root = tmpdir("priority");
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        std::fs::write(
            root.join("raki/alignment.toml"),
            "[owners.ad]\nhandle=\"@ad\"\nemail=\"a@b.c\"\n[priority_map]\nhigh=\"P1\"\nlow=\"P3\"\n",
        ).unwrap();
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-009-foo.md"),
            "---\nid: REQ-RAKI-009\ntitle: T\nstatus: proposed\nscope: raki\npriority: high\nowner: \"@ad\"\naudience: [x]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        assert_eq!(report.discovery.req, 1);
        assert_eq!(report.priorities.rows.len(), 1);
        let row = &report.priorities.rows[0];
        assert_eq!(row.source, "high");
        assert_eq!(row.compiled, "P1");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_required_section_is_a_finding() {
        let root = tmpdir("sections");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001-test.md"),
            // Has Summary but missing many others.
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\nbody\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        let missing: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| f.kind == FindingKind::MissingRequiredSection)
            .collect();
        // REQ requires 11 sections; we provided 1, so 10 should be missing.
        assert!(
            missing.len() >= 5,
            "expected ≥5 missing-section findings, got {}",
            missing.len()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bidirectional_link_gap_detected() {
        let root = tmpdir("bidir");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::create_dir_all(root.join("apex/decisions")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-100-foo.md"),
            "---\nid: REQ-APEX-100\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\ndecisions: [DEC-APEX-200]\n---\n\n## Summary\n",
        ).unwrap();
        std::fs::write(
            root.join("apex/decisions/DEC-APEX-200-bar.md"),
            // affects: [] — gap! REQ-APEX-100 should be listed.
            "---\nid: DEC-APEX-200\ntitle: T\nstatus: accepted\nscope: apex\ndate: 2026-05-31\nowner: \"@ad\"\naffects: []\n---\n\n## Context\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        let gaps: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| f.kind == FindingKind::BidirectionalLinkGap)
            .collect();
        assert_eq!(gaps.len(), 1, "expected 1 gap, got {:?}", gaps);
        assert!(gaps[0].message.contains("REQ-APEX-100"));
        assert!(gaps[0].message.contains("DEC-APEX-200"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fatal_set_when_root_missing() {
        let report = ingest_requirements_root(Path::new("/nonexistent-hueraki-ingest-test-path"));
        assert!(report.fatal.is_some());
    }

    #[test]
    fn fatal_set_when_root_is_a_file() {
        let root = tmpdir("notdir");
        let file = root.join("a-file.txt");
        std::fs::write(&file, "x").unwrap();
        let report = ingest_requirements_root(&file);
        assert!(report.fatal.is_some(), "expected fatal for file-as-root");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn skip_dirs_obey_dotprefix_and_superseded() {
        assert!(should_skip_dir(".git"));
        assert!(should_skip_dir(".fleet-worktrees"));
        assert!(should_skip_dir(".claude"));
        assert!(should_skip_dir("node_modules"));
        assert!(should_skip_dir("superseded-dark-factory"));
        assert!(!should_skip_dir("requirements"));
        assert!(!should_skip_dir("decisions"));
    }

    #[test]
    fn discovery_skips_hidden_and_superseded() {
        let root = tmpdir("skip");
        // Real doc under requirements/
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001.md"),
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        // Superseded draft — should be skipped.
        std::fs::create_dir_all(root.join("apex/drafts/superseded-old/requirements")).unwrap();
        std::fs::write(
            root.join("apex/drafts/superseded-old/requirements/REQ-APEX-999.md"),
            "---\nid: REQ-APEX-999\ntitle: T\nstatus: draft\nscope: apex\n---\n",
        )
        .unwrap();
        // Hidden worktree — should be skipped.
        std::fs::create_dir_all(root.join(".fleet-worktrees/apex/requirements")).unwrap();
        std::fs::write(
            root.join(".fleet-worktrees/apex/requirements/REQ-APEX-998.md"),
            "---\nid: REQ-APEX-998\ntitle: T\nstatus: draft\nscope: apex\n---\n",
        )
        .unwrap();
        let report = ingest_requirements_root(&root);
        assert_eq!(
            report.discovery.req, 1,
            "expected exactly 1 REQ, got {:?}",
            report.discovery
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn des_under_nested_subfolder_is_discovered() {
        // Advisor #4: DES lives in `design/<slug>/DES-NNN.md`. The
        // ancestor-match check must accept that nested layout.
        let root = tmpdir("des");
        std::fs::create_dir_all(root.join("vibe/design/DES-VIBE-003-sidebar-badge")).unwrap();
        std::fs::write(
            root.join("vibe/design/DES-VIBE-003-sidebar-badge/DES-VIBE-003.md"),
            "---\nid: DES-VIBE-003\ntitle: T\nstatus: draft\nscope: vibe\ndesign_type: spec\nowner: \"@ad\"\nfor_req: [REQ-VIBE-006]\n---\n\n## Summary\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        assert_eq!(
            report.discovery.des, 1,
            "expected 1 DES discovered, got {:?}",
            report.discovery
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unresolved_owner_handle_recorded() {
        let root = tmpdir("unowner");
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        std::fs::write(
            root.join("raki/alignment.toml"),
            "[owners.ad]\nhandle=\"@ad\"\nemail=\"a@b.c\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-050-foo.md"),
            "---\nid: REQ-RAKI-050\ntitle: T\nstatus: draft\nscope: raki\npriority: high\nowner: \"@ghost\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        assert!(
            report.owners.unresolved.contains("@ghost"),
            "expected @ghost in unresolved set, got {:?}",
            report.owners.unresolved
        );
        // And a diagnostic.
        assert!(report
            .diagnostics
            .iter()
            .any(|f| f.kind == FindingKind::UnresolvedOwner));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn broken_local_reference_detected() {
        let root = tmpdir("broken");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-300.md"),
            "---\nid: REQ-APEX-300\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\nSee [other](./does-not-exist.md) for context.\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        let broken: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| f.kind == FindingKind::BrokenLocalReference)
            .collect();
        assert_eq!(
            broken.len(),
            1,
            "expected 1 broken-ref finding, got {:?}",
            broken
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn json_envelope_round_trips_minimal() {
        let mut report = IngestReport::default();
        report.discovery.total = 3;
        report.discovery.req = 2;
        report.discovery.dec = 1;
        report.owners.directory.insert("@ad".into(), "a@b.c".into());
        report.priorities.map.insert("high".into(), "P1".into());
        let s = render_report_json(&report);
        // It must parse as JSON via json -> parse roundtrip — but we can't
        // depend on a JSON parser here, so we sanity-check structural
        // properties.
        assert!(s.starts_with('{') && s.ends_with('}'));
        assert!(s.contains("\"discovery\":{"));
        assert!(s.contains("\"total\":3"));
        assert!(s.contains("\"@ad\":\"a@b.c\""));
        assert!(s.contains("\"high\":\"P1\""));
        // Wave 10: discovery.docs is always emitted (Tier 2 additive,
        // empty array on default report).
        assert!(s.contains("\"docs\":["));
        // No bare control characters.
        assert!(!s.chars().any(|c| (c as u32) < 0x20));
    }

    #[test]
    fn render_report_json_emits_discovery_docs_alphabetized() {
        // REQ-RAKI-001 Wave 10: `discovery.docs` lists every discovered
        // formal doc id, alphabetized (BTreeMap iteration order). The
        // array is required for `raki drift --from A --to B` to compute the per-doc
        // added/removed sets — counts-only `discovery` would make clean
        // (no-finding) DEC/RES/DES docs invisible to a diff.
        let mut report = IngestReport::default();
        report.docs.insert(
            "REQ-RAKI-001".into(),
            ParsedDoc {
                path: PathBuf::from("dummy"),
                doc_type: DocType::Req,
                frontmatter: Frontmatter::default(),
                sections: Vec::new(),
                local_links: Vec::new(),
            },
        );
        report.docs.insert(
            "DEC-XPROD-003".into(),
            ParsedDoc {
                path: PathBuf::from("dummy"),
                doc_type: DocType::Dec,
                frontmatter: Frontmatter::default(),
                sections: Vec::new(),
                local_links: Vec::new(),
            },
        );
        report.docs.insert(
            "RES-TOOL-002".into(),
            ParsedDoc {
                path: PathBuf::from("dummy"),
                doc_type: DocType::Res,
                frontmatter: Frontmatter::default(),
                sections: Vec::new(),
                local_links: Vec::new(),
            },
        );
        let json = render_report_json(&report);
        // BTreeMap key order: DEC-XPROD-003 < REQ-RAKI-001 < RES-TOOL-002
        // (lex by codepoint — D < R, and the second R wins over the
        // first because R == R but RAKI < RES on the second segment? No:
        // "REQ-RAKI" < "RES-TOOL" alphabetically (REQ < RES — Q < S at
        // index 2). Verified by the assertion below.)
        let docs_idx = json.find("\"docs\":[").expect("docs array present");
        let after = &json[docs_idx..];
        let dec_at = after.find("\"DEC-XPROD-003\"").expect("DEC present");
        let req_at = after.find("\"REQ-RAKI-001\"").expect("REQ present");
        let res_at = after.find("\"RES-TOOL-002\"").expect("RES present");
        assert!(
            dec_at < req_at && req_at < res_at,
            "docs must be alphabetized; got order DEC@{dec_at} REQ@{req_at} RES@{res_at} in: {json}"
        );
    }

    #[test]
    fn render_report_json_emits_doc_statuses_lowercased() {
        // REQ-RAKI-001 Wave 16: `discovery.doc_statuses` is a
        // doc-id → lowercased-status map keyed by the same ids as
        // `discovery.docs`. Required to make `raki drift --gate`
        // strict-threshold semantics work (status of a removed doc
        // is only knowable from the LEFT snapshot). Missing-status
        // docs land as `"unknown"` (not "" — empty-string is a valid
        // status spelling we'd misclassify on).
        let mut report = IngestReport::default();
        // REQ with explicit `Approved` (proves lowercase normalization).
        let req_text = "---\nid: REQ-RAKI-016\ntitle: T\nstatus: Approved\nscope: raki\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n";
        let (req_fm, _) = parse_frontmatter(req_text);
        report.docs.insert(
            "REQ-RAKI-016".into(),
            ParsedDoc {
                path: PathBuf::from("dummy"),
                doc_type: DocType::Req,
                frontmatter: req_fm,
                sections: Vec::new(),
                local_links: Vec::new(),
            },
        );
        // DEC with no status frontmatter → "unknown".
        report.docs.insert(
            "DEC-RAKI-099".into(),
            ParsedDoc {
                path: PathBuf::from("dummy"),
                doc_type: DocType::Dec,
                frontmatter: Frontmatter::default(),
                sections: Vec::new(),
                local_links: Vec::new(),
            },
        );
        let json = render_report_json(&report);
        assert!(
            json.contains(
                "\"doc_statuses\":{\"DEC-RAKI-099\":\"unknown\",\"REQ-RAKI-016\":\"approved\"}"
            ),
            "doc_statuses must include both ids alphabetized + lowercased; got: {json}"
        );
        // Round-trip via parse_ingest_snapshot must populate the map.
        let snap = parse_ingest_snapshot(&json).expect("parse must succeed");
        assert_eq!(
            snap.doc_statuses.get("REQ-RAKI-016").map(String::as_str),
            Some("approved"),
            "doc_statuses[REQ-RAKI-016] must round-trip lowercased"
        );
        assert_eq!(
            snap.doc_statuses.get("DEC-RAKI-099").map(String::as_str),
            Some("unknown"),
            "doc_statuses must emit `unknown` for missing frontmatter (not absent key)"
        );
    }

    #[test]
    fn parse_ingest_snapshot_tolerates_missing_doc_statuses() {
        // Wave 16 contract: pre-Wave-16 envelopes (no `doc_statuses`
        // key) parse cleanly; the map is empty, and `raki drift --gate`
        // strict-threshold treats every removed doc as "unknown
        // status" → no regression triggered. This is the graceful-
        // degrade rule that keeps the gate from false-positive-
        // blocking a PR whose base ref pre-dates Wave 16.
        let envelope = r#"{"fatal":null,"discovery":{"total":1,"req":1,"dec":0,"res":0,"des":0,"files_visited":1,"noncanonical_skipped":0,"docs":["REQ-OLD-001"]},"owners":{"directory":{},"unresolved":[]},"priorities":{"map":{},"rows":[]},"diagnostics":[]}"#;
        let snap = parse_ingest_snapshot(envelope).expect("parse must succeed");
        assert_eq!(snap.discovery_docs, vec!["REQ-OLD-001"]);
        assert!(
            snap.doc_statuses.is_empty(),
            "pre-Wave-16 envelope must produce empty doc_statuses, got {:?}",
            snap.doc_statuses
        );
    }

    #[test]
    fn json_escape_handles_controls_and_quotes() {
        assert_eq!(json_escape("plain"), "plain");
        assert_eq!(json_escape("a\"b"), "a\\\"b");
        assert_eq!(json_escape("a\\b"), "a\\\\b");
        assert_eq!(json_escape("a\nb"), "a\\nb");
        assert_eq!(json_escape("a\rb"), "a\\rb");
        assert_eq!(json_escape("a\tb"), "a\\tb");
        assert_eq!(json_escape("\x01\x07\x1f"), "\\u0001\\u0007\\u001f");
    }

    #[test]
    fn strip_trailing_comment_respects_quotes() {
        assert_eq!(strip_trailing_comment("hello # world"), "hello");
        assert_eq!(strip_trailing_comment("\"a # b\" tail"), "\"a # b\" tail");
        assert_eq!(strip_trailing_comment("plain"), "plain");
    }

    // ----- Review fix-wave tests (≥80-confidence findings) -----

    #[test]
    fn duplicate_id_collision_emits_error_finding() {
        // Adversarial review conf 85. Two files sharing the same canonical
        // id must NOT silently overwrite — the first wins, the second
        // is reported as Severity::Error / FindingKind::DuplicateId.
        let root = tmpdir("dup-id");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::create_dir_all(root.join("vibe/requirements")).unwrap();
        // Two distinct files, same `id:` in frontmatter.
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-777-first.md"),
            "---\nid: REQ-APEX-777\ntitle: First\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        std::fs::write(
            root.join("vibe/requirements/REQ-APEX-777-second.md"),
            "---\nid: REQ-APEX-777\ntitle: Second\nstatus: draft\nscope: vibe\npriority: low\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        // Exactly one of the two files survives (first-seen wins) — REQ count is 1.
        assert_eq!(
            report.discovery.req, 1,
            "expected exactly 1 REQ after collision dedupe, got {:?}",
            report.discovery
        );
        let dups: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| f.kind == FindingKind::DuplicateId)
            .collect();
        assert_eq!(
            dups.len(),
            1,
            "expected 1 duplicate-id finding, got {:?}",
            dups
        );
        assert_eq!(dups[0].severity, Severity::Error);
        // Message must mention the duplicated id and both file paths.
        assert!(dups[0].message.contains("REQ-APEX-777"));
        assert!(dups[0].message.contains("first.md") || dups[0].message.contains("second.md"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn walk_depth_cap_emits_warning_and_stops_descent() {
        // Adversarial review conf 80. A directory chain deeper than
        // WALK_DEPTH_CAP must emit a WalkDepthExceeded warning and not
        // overflow the stack.
        let root = tmpdir("depth-cap");
        // Build a chain `root/d/d/d/.../d` with depth > WALK_DEPTH_CAP.
        // The root call is depth=0; each "d/" descent adds 1. We need to
        // exceed the cap, so make WALK_DEPTH_CAP + 5 = 69 nested dirs.
        let mut deep = root.clone();
        for _ in 0..(WALK_DEPTH_CAP + 5) {
            deep.push("d");
        }
        std::fs::create_dir_all(&deep).unwrap();
        let report = ingest_requirements_root(&root);
        let depth_warnings: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| f.kind == FindingKind::WalkDepthExceeded)
            .collect();
        assert!(
            !depth_warnings.is_empty(),
            "expected ≥1 WalkDepthExceeded finding for fixture deeper than \
             WALK_DEPTH_CAP={WALK_DEPTH_CAP}, got {:?}",
            depth_warnings
        );
        assert_eq!(depth_warnings[0].severity, Severity::Warning);
        let _ = std::fs::remove_dir_all(&root);
    }

    // ----- Sub-wave 2a tests: DRAFTS-POLICY (Path A) -----

    #[test]
    fn drafts_subtree_fully_skipped_not_counted_as_noncanonical() {
        // Sub-wave 2a DRAFTS-POLICY Path A. A `drafts/` subtree
        // containing a file matching the formal-doc id pattern must
        // be skipped at the walker — neither discovered nor included
        // in `noncanonical_skipped`. Drafts are deliberate
        // work-in-progress, not corpus-incomplete.
        let root = tmpdir("drafts-skip");
        // Canonical doc — should be included.
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001.md"),
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        // Draft REQ — should be skipped (under `drafts/` subtree).
        std::fs::create_dir_all(root.join("apex/drafts/sub")).unwrap();
        std::fs::write(
            root.join("apex/drafts/sub/REQ-FIX-001-future-feature.md"),
            "---\nid: REQ-FIX-001\ntitle: T\nstatus: draft\nscope: apex\n---\n",
        )
        .unwrap();
        let report = ingest_requirements_root(&root);
        assert_eq!(
            report.discovery.req, 1,
            "draft REQ must be excluded from discovery — expected 1, got {:?}",
            report.discovery
        );
        assert_eq!(
            report.discovery.noncanonical_skipped, 0,
            "draft REQ must NOT inflate noncanonical_skipped (Path A: \
             skip-at-walker means excluded from both discovery AND \
             noncanonical_skipped) — got {}",
            report.discovery.noncanonical_skipped
        );
        // And no NoncanonicalSkip Info finding (the count would have
        // been 0 → no finding emitted at all).
        let infos: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| f.kind == FindingKind::NoncanonicalSkip)
            .collect();
        assert!(
            infos.is_empty(),
            "no NoncanonicalSkip finding expected when drafts are \
             walker-skipped, got {:?}",
            infos
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn req_candidates_subtree_fully_skipped() {
        // Sub-wave 2a DRAFTS-POLICY: `req-candidates/` shares the
        // drafts-style semantics — candidate REQs not yet promoted.
        let root = tmpdir("req-candidates-skip");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001.md"),
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        std::fs::create_dir_all(root.join("apex/req-candidates")).unwrap();
        std::fs::write(
            root.join("apex/req-candidates/REQ-APEX-999-candidate.md"),
            "---\nid: REQ-APEX-999\ntitle: T\nstatus: draft\nscope: apex\n---\n",
        )
        .unwrap();
        let report = ingest_requirements_root(&root);
        assert_eq!(
            report.discovery.req, 1,
            "candidate REQ under req-candidates/ must be excluded; got {:?}",
            report.discovery
        );
        assert_eq!(
            report.discovery.noncanonical_skipped, 0,
            "req-candidates/ must NOT inflate noncanonical_skipped; got {}",
            report.discovery.noncanonical_skipped
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cycles_drafts_subtree_fully_skipped() {
        // Sub-wave 2a DRAFTS-POLICY: `cycles/<id>/drafts/` is covered
        // transparently because `drafts` is a `SKIP_DIR_NAMES` segment
        // — the walker hits it as a path segment regardless of
        // ancestor. No special `cycles/*/drafts` pattern needed.
        let root = tmpdir("cycles-drafts-skip");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001.md"),
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        std::fs::create_dir_all(root.join("cycles/2026-05-31-foo/drafts")).unwrap();
        std::fs::write(
            root.join("cycles/2026-05-31-foo/drafts/REQ-APEX-998-cycle-draft.md"),
            "---\nid: REQ-APEX-998\ntitle: T\nstatus: draft\nscope: apex\n---\n",
        )
        .unwrap();
        let report = ingest_requirements_root(&root);
        assert_eq!(
            report.discovery.req, 1,
            "cycles/.../drafts/ REQ must be excluded; got {:?}",
            report.discovery
        );
        assert_eq!(
            report.discovery.noncanonical_skipped, 0,
            "cycles/.../drafts/ must NOT inflate noncanonical_skipped; got {}",
            report.discovery.noncanonical_skipped
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // ----- Sub-wave 2a tests: INDEX-drift detection (5th AC6 subcategory) -----

    #[test]
    fn index_drift_doc_missing_from_index_emits_warning() {
        // INDEX.md exists but doesn't mention a discovered doc id.
        // Expect: one IndexDrift Warning naming the missing id.
        let root = tmpdir("idx-missing-entry");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001.md"),
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        // INDEX.md mentions a DIFFERENT id, not REQ-APEX-001.
        std::fs::write(
            root.join("apex/INDEX.md"),
            "# Apex Index\n\n## Status summary\n\n| Type | Draft | Total |\n|------|-------|-------|\n| REQs | 0 | 0 |\n\n## Requirements\n\nNone.\n",
        )
        .unwrap();
        let report = ingest_requirements_root(&root);
        let drifts: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| f.kind == FindingKind::IndexDrift)
            .collect();
        // Must include exactly the missing-entry warning (and possibly
        // the status-summary mismatch — see separate test below).
        assert!(
            drifts.iter().any(|f| f.severity == Severity::Warning
                && f.message.contains("REQ-APEX-001")
                && f.message.contains("missing entry")),
            "expected missing-entry IndexDrift warning naming REQ-APEX-001, got {:?}",
            drifts
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn index_drift_stale_id_mention_emits_warning() {
        // INDEX.md mentions an id that has no discovered doc on disk.
        // Could be a stale reference or a deliberate "reserved" entry.
        // Either way: flagged as Warning so the operator can decide.
        let root = tmpdir("idx-stale-mention");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001.md"),
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        // INDEX.md mentions both REQ-APEX-001 (real) and REQ-APEX-999
        // (no such file).
        std::fs::write(
            root.join("apex/INDEX.md"),
            "# Apex Index\n\n## Status summary\n\n| Type | Draft | Total |\n|------|-------|-------|\n| REQs | 1 | 1 |\n\n## Requirements\n\n| ID | Title |\n|---|---|\n| REQ-APEX-001 | A |\n| REQ-APEX-999 | Reserved for future use |\n",
        )
        .unwrap();
        let report = ingest_requirements_root(&root);
        let stale: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| {
                f.kind == FindingKind::IndexDrift
                    && f.message.contains("REQ-APEX-999")
                    && f.message.contains("no discovered doc")
            })
            .collect();
        assert_eq!(
            stale.len(),
            1,
            "expected exactly 1 stale-mention IndexDrift warning for \
             REQ-APEX-999, got {:?}",
            stale
        );
        assert_eq!(stale[0].severity, Severity::Warning);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn index_drift_status_summary_count_mismatch_emits_warning() {
        // INDEX claims REQs.draft=3, corpus has REQs.draft=1.
        let root = tmpdir("idx-status-mismatch");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001.md"),
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        std::fs::write(
            root.join("apex/INDEX.md"),
            "# Apex Index\n\n## Status summary\n\n| Type | Draft | Proposed | Total |\n|------|-------|----------|-------|\n| REQs | 3 | 0 | 3 |\n\n## Requirements\n\n| ID | Title |\n|---|---|\n| REQ-APEX-001 | A |\n",
        )
        .unwrap();
        let report = ingest_requirements_root(&root);
        let mism: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| {
                f.kind == FindingKind::IndexDrift
                    && f.message.contains("Draft")
                    && f.message.contains("REQs")
                    && f.message.contains("=3")
                    && f.message.contains("=1")
            })
            .collect();
        assert_eq!(
            mism.len(),
            1,
            "expected 1 status-summary mismatch IndexDrift for \
             REQs.Draft (claimed=3, actual=1); got {:?}",
            report
                .diagnostics
                .iter()
                .filter(|f| f.kind == FindingKind::IndexDrift)
                .collect::<Vec<_>>()
        );
        assert_eq!(mism[0].severity, Severity::Warning);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn index_drift_missing_index_md_emits_info() {
        // Product has discovered docs but no INDEX.md → one Info
        // IndexDrift finding so the operator sees the gap.
        let root = tmpdir("idx-missing-file");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001.md"),
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        // NO INDEX.md.
        let report = ingest_requirements_root(&root);
        let infos: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| f.kind == FindingKind::IndexDrift && f.severity == Severity::Info)
            .collect();
        assert_eq!(
            infos.len(),
            1,
            "expected 1 Info IndexDrift for missing apex/INDEX.md, got {:?}",
            infos
        );
        assert!(infos[0].message.contains("apex"));
        assert!(infos[0].message.contains("INDEX.md"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn index_drift_aligned_corpus_emits_no_findings() {
        // Discovered docs exactly match INDEX.md mentions and status-
        // summary counts. Expect: NO IndexDrift findings.
        let root = tmpdir("idx-aligned");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001.md"),
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        std::fs::write(
            root.join("apex/INDEX.md"),
            "# Apex Index\n\n## Status summary\n\n| Type | Draft | Total |\n|------|-------|-------|\n| REQs | 1 | 1 |\n\n## Requirements\n\n| ID | Title |\n|---|---|\n| REQ-APEX-001 | A |\n",
        )
        .unwrap();
        let report = ingest_requirements_root(&root);
        let drifts: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| f.kind == FindingKind::IndexDrift)
            .collect();
        assert!(
            drifts.is_empty(),
            "aligned corpus must emit 0 IndexDrift findings, got {:?}",
            drifts
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // ----- Sub-wave 2a review fix-wave tests (3 fixes, conf >=80) -----

    #[test]
    fn index_drift_missing_entry_uses_word_boundary_not_substring() {
        // adversary conf 90: plain text.contains(id) masked REQ-APEX-001
        // behind a longer mention like REQ-APEX-0010. After the fix,
        // the missing-entry check shares the word-boundary scanner
        // (try_consume_id) with stale-mention detection, so the inner
        // id no longer gets suppressed by a longer enclosing string.
        let root = tmpdir("idx-missing-substring-mask");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001.md"),
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        // INDEX.md mentions REQ-APEX-0010 (NOT REQ-APEX-001). Under
        // the old plain-substring code, `text.contains("REQ-APEX-001")`
        // returned true because the longer id contains the shorter as
        // a substring, suppressing the missing-entry warning. Under
        // the word-boundary scanner, the mention set is
        // `{"REQ-APEX-0010"}`, so the lookup of `"REQ-APEX-001"` fails
        // and the warning fires correctly.
        std::fs::write(
            root.join("apex/INDEX.md"),
            "# Apex Index\n\n## Status summary\n\n| Type | Draft | Total |\n|------|-------|-------|\n| REQs | 1 | 1 |\n\n## Requirements\n\n| ID | Title |\n|---|---|\n| REQ-APEX-0010 | longer id |\n",
        )
        .unwrap();
        let report = ingest_requirements_root(&root);
        let missing: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| {
                f.kind == FindingKind::IndexDrift
                    && f.severity == Severity::Warning
                    && f.message.contains("missing entry")
                    && f.message.contains("REQ-APEX-001")
                    // Guard: must be the EXACT inner id, not the
                    // longer one. The longer id IS discovered-absent
                    // (so wouldn't appear in missing-entry anyway —
                    // it's the INDEX-side id). We only want the
                    // REQ-APEX-001 warning here.
                    && !f.message.contains("REQ-APEX-0010")
            })
            .collect();
        assert_eq!(
            missing.len(),
            1,
            "expected exactly 1 missing-entry IndexDrift for the inner \
             id REQ-APEX-001 (must not be masked by REQ-APEX-0010); \
             got {:?}",
            report
                .diagnostics
                .iter()
                .filter(|f| f.kind == FindingKind::IndexDrift)
                .collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn index_drift_noncanonical_status_column_label_emits_distinct_message() {
        // adversary conf 85: when INDEX uses a non-canonical column
        // header (e.g. "Approved" for DECs, where the convention is
        // proposed|accepted|superseded) AND the cell count is > 0,
        // the old code emitted a count-mismatch message that implied
        // the operator should fix the count. The real problem is the
        // column header itself. After the fix, the diagnostic names
        // the convention violation explicitly.
        let root = tmpdir("idx-noncanonical-column");
        std::fs::create_dir_all(root.join("xprod/decisions")).unwrap();
        // 3 DECs with status: accepted (the canonical DEC value).
        for n in 1..=3 {
            std::fs::write(
                root.join(format!("xprod/decisions/DEC-XPROD-{n:03}.md")),
                format!(
                    "---\nid: DEC-XPROD-{n:03}\ntitle: T\nstatus: accepted\nscope: xprod\ndate: 2026-05-31\nowner: \"@ad\"\n---\n\n## Context\n\n## Decision\n\n## Consequences\n"
                ),
            ).unwrap();
        }
        // INDEX uses "Approved" (non-canonical for DEC) with count=3.
        std::fs::write(
            root.join("xprod/INDEX.md"),
            "# xprod Index\n\n## Status summary\n\n| Type | Approved | Total |\n|------|----------|-------|\n| DECs | 3 | 3 |\n\n## Decisions\n\n| ID | Title |\n|---|---|\n| DEC-XPROD-001 | a |\n| DEC-XPROD-002 | b |\n| DEC-XPROD-003 | c |\n",
        )
        .unwrap();
        let report = ingest_requirements_root(&root);
        let noncanon: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| {
                f.kind == FindingKind::IndexDrift
                    && f.message.contains("non-canonical for DEC")
                    && f.message.contains("Approved")
                    && f.message.contains("proposed|accepted|superseded")
            })
            .collect();
        assert_eq!(
            noncanon.len(),
            1,
            "expected exactly 1 non-canonical column-label IndexDrift \
             for DECs.Approved; got {:?}",
            report
                .diagnostics
                .iter()
                .filter(|f| f.kind == FindingKind::IndexDrift)
                .collect::<Vec<_>>()
        );
        assert_eq!(noncanon[0].severity, Severity::Warning);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn index_drift_stale_mention_dedupes_by_id() {
        // adversary conf 82: stale-mention was emitted per mention
        // site, producing ~2x noise inflation on real corpora (264
        // findings for 131 unique ids). After the fix, the loop
        // collects (id -> [lines]) and emits ONE finding per stale
        // id, with first-line + total-count in the message.
        let root = tmpdir("idx-stale-dedup");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001.md"),
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        // INDEX mentions a nonexistent id on 3 different lines (5, 12,
        // 20). Lines 1-4 padding, mention on line 5, padding to line
        // 11, mention on line 12, padding to line 19, mention on
        // line 20.
        let mut idx = String::new();
        idx.push_str("# Apex Index\n"); // 1
        idx.push('\n'); // 2
        idx.push_str("## Status summary\n"); // 3
        idx.push('\n'); // 4
        idx.push_str("First mention: REQ-APEX-999\n"); // 5
        for _ in 6..=11 {
            idx.push_str("filler\n");
        }
        idx.push_str("Second mention: REQ-APEX-999\n"); // 12
        for _ in 13..=19 {
            idx.push_str("filler\n");
        }
        idx.push_str("Third mention: REQ-APEX-999\n"); // 20
        idx.push_str("REQ-APEX-001 is real\n");
        std::fs::write(root.join("apex/INDEX.md"), idx).unwrap();
        let report = ingest_requirements_root(&root);
        let stale: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| {
                f.kind == FindingKind::IndexDrift
                    && f.message.contains("REQ-APEX-999")
                    && f.message.contains("no discovered doc")
            })
            .collect();
        assert_eq!(
            stale.len(),
            1,
            "expected exactly 1 deduped stale-mention IndexDrift for \
             REQ-APEX-999 (3 mention sites collapsed to 1 finding); \
             got {:?}",
            stale
        );
        // Message must include count "3 times" and first-line 5.
        assert!(
            stale[0].message.contains("3 times"),
            "expected `3 times` in message, got `{}`",
            stale[0].message
        );
        assert!(
            stale[0].message.contains("first at line 5"),
            "expected `first at line 5` in message, got `{}`",
            stale[0].message
        );
        // Finding.line attribution must be the first occurrence.
        assert_eq!(stale[0].line, Some(5));
        let _ = std::fs::remove_dir_all(&root);
    }

    // ----- Sub-wave 2d tests: INDEX-DRIFT-V2 + meta-dir + multibyte ----

    // Item 1 — ordering check.

    #[test]
    fn index_drift_ordering_two_ids_in_order_emits_no_finding() {
        // Same prefix-stem, ascending NNN — no ordering finding.
        let root = tmpdir("idx-order-asc");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        for n in [1usize, 2] {
            std::fs::write(
                root.join(format!("apex/requirements/REQ-APEX-{n:03}.md")),
                format!(
                    "---\nid: REQ-APEX-{n:03}\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n"
                ),
            ).unwrap();
        }
        std::fs::write(
            root.join("apex/INDEX.md"),
            "# Apex\n\n## Status summary\n\n| Type | Draft | Total |\n|---|---|---|\n| REQs | 2 | 2 |\n\n## Requirements\n\n| ID | Title |\n|---|---|\n| REQ-APEX-001 | a |\n| REQ-APEX-002 | b |\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        let ord: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| {
                f.kind == FindingKind::IndexDrift && f.message.contains("out of numeric order")
            })
            .collect();
        assert!(
            ord.is_empty(),
            "ascending REQ-APEX-001, REQ-APEX-002 must not flag ordering, got {:?}",
            ord
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn index_drift_ordering_reverse_pair_emits_one_finding() {
        // Same prefix-stem, descending pair — one ordering finding
        // naming both ids.
        let root = tmpdir("idx-order-reverse");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        for n in [1usize, 2] {
            std::fs::write(
                root.join(format!("apex/requirements/REQ-APEX-{n:03}.md")),
                format!(
                    "---\nid: REQ-APEX-{n:03}\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n"
                ),
            ).unwrap();
        }
        // INDEX lists 002 BEFORE 001 — out of order.
        std::fs::write(
            root.join("apex/INDEX.md"),
            "# Apex\n\n## Status summary\n\n| Type | Draft | Total |\n|---|---|---|\n| REQs | 2 | 2 |\n\n## Requirements\n\n| ID | Title |\n|---|---|\n| REQ-APEX-002 | b |\n| REQ-APEX-001 | a |\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        let ord: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| {
                f.kind == FindingKind::IndexDrift && f.message.contains("out of numeric order")
            })
            .collect();
        assert_eq!(
            ord.len(),
            1,
            "expected exactly 1 ordering finding for the 002→001 inversion, got {:?}",
            ord
        );
        assert!(
            ord[0].message.contains("REQ-APEX-001") && ord[0].message.contains("REQ-APEX-002"),
            "ordering message must name both ids, got `{}`",
            ord[0].message
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn index_drift_ordering_001_003_002_004_flags_only_middle_inversion() {
        // Sequence 001, 003, 002, 004 → only the 003→002 transition
        // is out of order. Other adjacents (001→003 and 002→004) are
        // ascending.
        let root = tmpdir("idx-order-middle");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        for n in [1usize, 2, 3, 4] {
            std::fs::write(
                root.join(format!("apex/requirements/REQ-APEX-{n:03}.md")),
                format!(
                    "---\nid: REQ-APEX-{n:03}\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n"
                ),
            ).unwrap();
        }
        std::fs::write(
            root.join("apex/INDEX.md"),
            "# Apex\n\n## Status summary\n\n| Type | Draft | Total |\n|---|---|---|\n| REQs | 4 | 4 |\n\n## Requirements\n\n| ID | Title |\n|---|---|\n| REQ-APEX-001 | a |\n| REQ-APEX-003 | c |\n| REQ-APEX-002 | b |\n| REQ-APEX-004 | d |\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        let ord: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| {
                f.kind == FindingKind::IndexDrift && f.message.contains("out of numeric order")
            })
            .collect();
        assert_eq!(
            ord.len(),
            1,
            "expected exactly 1 ordering finding for the 003→002 inversion, got {:?}",
            ord
        );
        assert!(
            ord[0].message.contains("REQ-APEX-002") && ord[0].message.contains("REQ-APEX-003"),
            "ordering message must name the inverted pair (002 after 003), got `{}`",
            ord[0].message
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn index_drift_ordering_mixed_xprod_namespaces_no_finding() {
        // REQ-XPROD-001, REQ-XPROD-INV-001, REQ-XPROD-002 — different
        // prefix-stems ("REQ-XPROD" vs "REQ-XPROD-INV") so the
        // interleaving is NOT an ordering violation. Within
        // REQ-XPROD: 001, 002 ascending. Within REQ-XPROD-INV: only
        // one id (skipped). The INV-001 between the two XPROD entries
        // must not crash or cross-contaminate.
        let root = tmpdir("idx-order-mixed-ns");
        std::fs::create_dir_all(root.join("xprod/requirements")).unwrap();
        for n in [1usize, 2] {
            std::fs::write(
                root.join(format!("xprod/requirements/REQ-XPROD-{n:03}.md")),
                format!(
                    "---\nid: REQ-XPROD-{n:03}\ntitle: T\nstatus: draft\nscope: xprod\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n"
                ),
            ).unwrap();
        }
        // Noncanonical REQ-XPROD-INV-001 mention only — not on disk
        // (would be stale-mention, but we don't filter for that here;
        // we check that ordering does NOT fire).
        std::fs::write(
            root.join("xprod/INDEX.md"),
            "# xprod\n\n## Status summary\n\n| Type | Draft | Total |\n|---|---|---|\n| REQs | 2 | 2 |\n\n## Requirements\n\n| ID | Title |\n|---|---|\n| REQ-XPROD-001 | a |\n| REQ-XPROD-INV-001 | inv |\n| REQ-XPROD-002 | b |\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        let ord: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| {
                f.kind == FindingKind::IndexDrift && f.message.contains("out of numeric order")
            })
            .collect();
        assert!(
            ord.is_empty(),
            "mixed-namespace REQ-XPROD / REQ-XPROD-INV must not flag ordering, got {:?}",
            ord
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // Item 2 — schema column-presence check.

    #[test]
    fn index_drift_schema_columns_all_present_no_finding() {
        // Status table lists REQs/DECs/RESs/DESs matching corpus →
        // no schema-column-presence finding.
        let root = tmpdir("idx-schema-present");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::create_dir_all(root.join("apex/decisions")).unwrap();
        std::fs::create_dir_all(root.join("apex/research")).unwrap();
        std::fs::create_dir_all(root.join("apex/design")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001.md"),
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        std::fs::write(
            root.join("apex/decisions/DEC-APEX-001.md"),
            "---\nid: DEC-APEX-001\ntitle: T\nstatus: accepted\nscope: apex\ndate: 2026-06-02\nowner: \"@ad\"\n---\n\n## Context\n## Decision\n## Consequences\n",
        ).unwrap();
        std::fs::write(
            root.join("apex/research/RES-APEX-001.md"),
            "---\nid: RES-APEX-001\ntitle: T\nstatus: active\nscope: apex\nowner: \"@ad\"\n---\n\n## Summary\n",
        ).unwrap();
        std::fs::write(
            root.join("apex/design/DES-APEX-001.md"),
            "---\nid: DES-APEX-001\ntitle: T\nstatus: draft\nscope: apex\nowner: \"@ad\"\n---\n\n## Summary\n",
        ).unwrap();
        std::fs::write(
            root.join("apex/INDEX.md"),
            "# Apex\n\n## Status summary\n\n| Type | Draft | Total |\n|---|---|---|\n| REQs | 1 | 1 |\n| DECs | — | 1 |\n| RESs | — | 1 |\n| DESs | 1 | 1 |\n\n## Requirements\n\n| ID | Title |\n|---|---|\n| REQ-APEX-001 | a |\n\n## Decisions\n\n| ID | Title |\n|---|---|\n| DEC-APEX-001 | b |\n\n## Research\n\n| ID | Title |\n|---|---|\n| RES-APEX-001 | c |\n\n## Design\n\n| ID | Title |\n|---|---|\n| DES-APEX-001 | d |\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        let missing_rows: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| {
                f.kind == FindingKind::IndexDrift
                    && f.message.contains("status-summary table missing row")
            })
            .collect();
        assert!(
            missing_rows.is_empty(),
            "all four doc-type rows present — must emit 0 schema-column \
             findings, got {:?}",
            missing_rows
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn index_drift_schema_columns_missing_des_row_emits_one_finding() {
        // Status table lists REQs/DECs/RESs but corpus has 1 DES →
        // one finding for DESs.
        let root = tmpdir("idx-schema-missing-des");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::create_dir_all(root.join("apex/design")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001.md"),
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        std::fs::write(
            root.join("apex/design/DES-APEX-001.md"),
            "---\nid: DES-APEX-001\ntitle: T\nstatus: draft\nscope: apex\nowner: \"@ad\"\n---\n\n## Summary\n",
        ).unwrap();
        // Status table omits DESs row.
        std::fs::write(
            root.join("apex/INDEX.md"),
            "# Apex\n\n## Status summary\n\n| Type | Draft | Total |\n|---|---|---|\n| REQs | 1 | 1 |\n\n## Requirements\n\n| ID | Title |\n|---|---|\n| REQ-APEX-001 | a |\n\n## Design\n\n| ID | Title |\n|---|---|\n| DES-APEX-001 | d |\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        let missing_rows: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| {
                f.kind == FindingKind::IndexDrift
                    && f.message.contains("status-summary table missing row")
            })
            .collect();
        assert_eq!(
            missing_rows.len(),
            1,
            "expected exactly 1 missing-row finding for DESs, got {:?}",
            missing_rows
        );
        assert!(
            missing_rows[0].message.contains("DESs"),
            "missing-row message must mention DESs, got `{}`",
            missing_rows[0].message
        );
        assert!(
            missing_rows[0].message.contains("corpus has 1"),
            "missing-row message must include corpus count, got `{}`",
            missing_rows[0].message
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn index_drift_schema_columns_missing_des_and_res_rows_emits_two_findings() {
        // Status table lists REQs only; corpus has REQs + RESs + DESs.
        // Expect 2 findings (one each for RESs and DESs).
        let root = tmpdir("idx-schema-missing-two");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::create_dir_all(root.join("apex/research")).unwrap();
        std::fs::create_dir_all(root.join("apex/design")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001.md"),
            "---\nid: REQ-APEX-001\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        std::fs::write(
            root.join("apex/research/RES-APEX-001.md"),
            "---\nid: RES-APEX-001\ntitle: T\nstatus: active\nscope: apex\nowner: \"@ad\"\n---\n\n## Summary\n",
        ).unwrap();
        std::fs::write(
            root.join("apex/design/DES-APEX-001.md"),
            "---\nid: DES-APEX-001\ntitle: T\nstatus: draft\nscope: apex\nowner: \"@ad\"\n---\n\n## Summary\n",
        ).unwrap();
        std::fs::write(
            root.join("apex/INDEX.md"),
            "# Apex\n\n## Status summary\n\n| Type | Draft | Total |\n|---|---|---|\n| REQs | 1 | 1 |\n\n## Requirements\n\n| ID | Title |\n|---|---|\n| REQ-APEX-001 | a |\n\n## Research\n\n| ID | Title |\n|---|---|\n| RES-APEX-001 | c |\n\n## Design\n\n| ID | Title |\n|---|---|\n| DES-APEX-001 | d |\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        let missing_rows: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| {
                f.kind == FindingKind::IndexDrift
                    && f.message.contains("status-summary table missing row")
            })
            .collect();
        assert_eq!(
            missing_rows.len(),
            2,
            "expected 2 missing-row findings (RESs + DESs), got {:?}",
            missing_rows
        );
        let mentions_res = missing_rows.iter().any(|f| f.message.contains("RESs"));
        let mentions_des = missing_rows.iter().any(|f| f.message.contains("DESs"));
        assert!(
            mentions_res && mentions_des,
            "expected one finding each for RESs and DESs, got {:?}",
            missing_rows
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // Item 3 — meta-directory exclusion (cycles/).

    #[test]
    fn meta_dir_cycles_no_index_md_no_info_finding() {
        // cycles/ with discovered docs but no top-level INDEX.md must
        // NOT produce the missing-INDEX Info finding (meta-directory
        // exclusion per Sub-wave 2d).
        let root = tmpdir("meta-cycles-no-index");
        std::fs::create_dir_all(root.join("cycles/requirements")).unwrap();
        // A discovered doc under cycles/ forces by_product to include
        // "cycles" so the missing-INDEX branch is reached.
        std::fs::write(
            root.join("cycles/requirements/REQ-CYCLE-001.md"),
            "---\nid: REQ-CYCLE-001\ntitle: T\nstatus: draft\nscope: cycles\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        let infos: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| {
                f.kind == FindingKind::IndexDrift
                    && f.severity == Severity::Info
                    && f.message.contains("no INDEX.md")
            })
            .collect();
        assert!(
            infos.is_empty(),
            "cycles/ meta-directory without INDEX.md must not emit Info \
             finding, got {:?}",
            infos
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn regular_product_no_index_md_still_emits_info_finding() {
        // Negative control: a regular (non-meta) product without
        // INDEX.md must still trigger the Info finding. Distinguishes
        // META_DIR_NAMES exclusion from a blanket "no Info ever" bug.
        let root = tmpdir("regular-no-index");
        std::fs::create_dir_all(root.join("myprod/requirements")).unwrap();
        std::fs::write(
            root.join("myprod/requirements/REQ-MYPROD-001.md"),
            "---\nid: REQ-MYPROD-001\ntitle: T\nstatus: draft\nscope: myprod\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        let report = ingest_requirements_root(&root);
        let infos: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| {
                f.kind == FindingKind::IndexDrift
                    && f.severity == Severity::Info
                    && f.message.contains("no INDEX.md")
                    && f.message.contains("myprod")
            })
            .collect();
        assert_eq!(
            infos.len(),
            1,
            "myprod/ (non-meta) without INDEX.md must emit 1 Info finding, \
             got {:?}",
            infos
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // Item 4 — multibyte-adjacency coverage for extract_index_id_mentions.
    //
    // Adversary Sub-wave 2a conf 70: em-dash bug class escaped Wave 1
    // + Sub-wave 2a tests and required dogfood to surface. These
    // tests pin the byte-context-free scanner behavior so future
    // refactors can't regress on multibyte boundaries.
    //
    // Design note: the scanner is intentionally context-free. It does
    // NOT skip HTML comments or code fences — id mentions inside
    // `<!-- … -->` or ``` … ``` ARE returned. Suppressing them would
    // require markdown parsing, which is out of scope for the
    // single-file zero-dep crate (see the HTML-comment test below).

    #[test]
    fn extract_index_id_mentions_em_dash_prefix() {
        // CJK + em-dash + id + em-dash separator + text. Em-dash bytes
        // (0xE2 0x80 0x94) precede the prefix; word-boundary check is
        // satisfied (non-alphanumeric byte before 'R').
        let mentions = extract_index_id_mentions("任意—REQ-FOO-001 — text");
        let ids: Vec<&str> = mentions.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["REQ-FOO-001"],
            "expected one mention REQ-FOO-001, got {:?}",
            mentions
        );
    }

    #[test]
    fn extract_index_id_mentions_apex_em_dash_index_header_no_match() {
        // Real INDEX line that triggered the original em-dash
        // bug class. "APEX" alone is not a formal-doc id (no -NNN), so
        // the scanner must return nothing.
        let mentions = extract_index_id_mentions("# APEX — Index");
        assert!(
            mentions.is_empty(),
            "`# APEX — Index` must not yield any id mentions, got {:?}",
            mentions
        );
    }

    #[test]
    fn extract_index_id_mentions_em_dash_separator_after_id() {
        // Real INDEX row pattern: leading whitespace + id + em-dash
        // separator + title. Em-dash separator must not gobble or
        // mask the id.
        let mentions = extract_index_id_mentions("  REQ-BAR-007 — title");
        let ids: Vec<&str> = mentions.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["REQ-BAR-007"],
            "expected one mention REQ-BAR-007, got {:?}",
            mentions
        );
    }

    #[test]
    fn extract_index_id_mentions_em_dash_between_two_ids() {
        // Two ids separated by em-dash, no spaces. Scanner consumes
        // the first id (and its non-existent kebab-tail), then resumes
        // at the next byte — must find the second id.
        let mentions = extract_index_id_mentions("REQ-FOO-001—REQ-FOO-002");
        let ids: Vec<&str> = mentions.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["REQ-FOO-001", "REQ-FOO-002"],
            "expected both ids, got {:?}",
            mentions
        );
    }

    #[test]
    fn extract_index_id_mentions_en_dash_inside_id_is_not_match() {
        // En-dash bytes (0xE2 0x80 0x93) are not ASCII '-'. The
        // prefix check `bytes[i+3] == b'-'` fails at i=0 (byte 3 is
        // 0xE2, not 0x2D). No id is found anywhere in the string.
        let mentions = extract_index_id_mentions("REQ–FOO-001");
        assert!(
            mentions.is_empty(),
            "en-dash in id position must not match, got {:?}",
            mentions
        );
    }

    #[test]
    fn extract_index_id_mentions_cjk_adjacent_id() {
        // CJK bytes flanking the id. The id is a pure ASCII run; the
        // multibyte flanks neither satisfy the prefix at the leading
        // boundary (non-alphanumeric byte → word-boundary OK) nor
        // pollute the tail (non-ASCII byte breaks the kebab-tail
        // consumer).
        let mentions = extract_index_id_mentions("中文REQ-FOO-001中文");
        let ids: Vec<&str> = mentions.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["REQ-FOO-001"],
            "expected REQ-FOO-001 between CJK chars, got {:?}",
            mentions
        );
    }

    #[test]
    fn extract_index_id_mentions_html_comment_is_not_suppressed() {
        // Adversary Sub-wave 2a conf 75: ids inside HTML comments
        // ARE returned. The byte scanner is context-free; comment
        // suppression would require markdown parsing which is out of
        // scope. Document the design choice via this test — if a
        // future refactor adds markdown-aware suppression, this test
        // must be revisited and the doc note in `extract_index_id_mentions`
        // updated.
        let mentions = extract_index_id_mentions("<!-- REQ-FOO-001 -->");
        let ids: Vec<&str> = mentions.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["REQ-FOO-001"],
            "scanner is context-free; HTML comments do NOT suppress, \
             got {:?}",
            mentions
        );
    }

    #[test]
    fn noncanonical_skip_counted_and_reported() {
        // Product review conf 83. A file that matches the formal
        // doc-id pattern but does NOT live under a canonical ancestor
        // (`requirements|decisions|research|design`) must be excluded
        // from discovery (existing behaviour) AND counted in the
        // `noncanonical_skipped` field AND surfaced as a single Info
        // finding listing the affected paths (new behaviour).
        let root = tmpdir("noncanon");
        // Canonical doc — included.
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-500.md"),
            "---\nid: REQ-APEX-500\ntitle: T\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n",
        ).unwrap();
        // Noncanonical doc — matches the id pattern but lives under
        // `xprod/invariants/shared/` (no canonical ancestor folder).
        // Mirrors the real `REQ-XPROD-INV-*` files in
        // `<requirements>/xprod/invariants/shared/`.
        std::fs::create_dir_all(root.join("xprod/invariants/shared")).unwrap();
        std::fs::write(
            root.join("xprod/invariants/shared/REQ-XPROD-INV-001-foo.md"),
            "---\nid: REQ-XPROD-INV-001\ntitle: T\n---\n",
        )
        .unwrap();
        std::fs::write(
            root.join("xprod/invariants/shared/REQ-XPROD-INV-002-bar.md"),
            "---\nid: REQ-XPROD-INV-002\ntitle: T\n---\n",
        )
        .unwrap();
        let report = ingest_requirements_root(&root);
        assert_eq!(
            report.discovery.req, 1,
            "canonical REQ included, noncanonical excluded — expected 1, got {:?}",
            report.discovery
        );
        assert_eq!(
            report.discovery.noncanonical_skipped, 2,
            "expected 2 noncanonical skips, got {}",
            report.discovery.noncanonical_skipped
        );
        let infos: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| f.kind == FindingKind::NoncanonicalSkip)
            .collect();
        assert_eq!(
            infos.len(),
            1,
            "expected exactly 1 NoncanonicalSkip Info finding, got {:?}",
            infos
        );
        assert_eq!(infos[0].severity, Severity::Info);
        assert!(infos[0].message.contains("REQ-XPROD-INV-001"));
        assert!(infos[0].message.contains("REQ-XPROD-INV-002"));
        let _ = std::fs::remove_dir_all(&root);
    }

    // ========================================================================
    // AC4 / AC8 — ReqSpec projection + solver_readiness classifier
    // ========================================================================

    /// Build a 1×REQ + 1×DEC + 1×RES + 1×DES fixture corpus, run
    /// ingest, project to ReqSpec, parse-validate the projection via
    /// `hueraki_spec::parse_reqspec`, and return the parsed document.
    /// Round-trip is the primary AC4 contract.
    fn project_and_parse_fixture(root: &Path) -> hueraki_spec::ReqSpecDocument {
        // alignment.toml maps @ad to a real email so the projection
        // emits a real `person` decl.
        std::fs::create_dir_all(root.join("raki")).unwrap();
        std::fs::write(
            root.join("raki/alignment.toml"),
            "[owners.ad]\nhandle = \"@ad\"\nemail = \"ad@example.invalid\"\n\n[priority_map]\nhigh = \"P1\"\nmedium = \"P2\"\nlow = \"P3\"\n",
        )
        .unwrap();
        // REQ with testable AC (=> complete).
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-100-fixture-req.md"),
            "---\nid: REQ-RAKI-100\ntitle: Fixture REQ\nstatus: proposed\nscope: raki\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n\nx\n\n## Acceptance criteria\n\n- [ ] The system MUST exit with code 0 on success.\n- [ ] P95 latency under 200 ms on the 1000-item fixture.\n",
        )
        .unwrap();
        // DEC with prose AC (=> incomplete).
        std::fs::create_dir_all(root.join("raki/decisions")).unwrap();
        std::fs::write(
            root.join("raki/decisions/DEC-RAKI-100-fixture-dec.md"),
            "---\nid: DEC-RAKI-100\ntitle: Fixture DEC\nstatus: accepted\nscope: raki\ndate: 2026-05-31\nowner: \"@ad\"\naffects: [REQ-RAKI-100]\n---\n\n## Context\n\nctx.\n\n## Decision\n\nWe will choose option A.\n\n## Consequences\n\nFollow-on work.\n",
        )
        .unwrap();
        // RES — projected as `source` only.
        std::fs::create_dir_all(root.join("raki/research")).unwrap();
        std::fs::write(
            root.join("raki/research/RES-RAKI-100-fixture-res.md"),
            "---\nid: RES-RAKI-100\ntitle: Fixture RES\nstatus: active\nscope: raki\nowner: \"@ad\"\n---\n\n## Summary\n\nresearch.\n",
        )
        .unwrap();
        // DES — projected as `requirement` block.
        std::fs::create_dir_all(root.join("raki/design")).unwrap();
        std::fs::write(
            root.join("raki/design/DES-RAKI-100-fixture-des.md"),
            "---\nid: DES-RAKI-100\ntitle: Fixture DES\nstatus: draft\nscope: raki\ndesign_type: spec\nowner: \"@ad\"\nfor_req: [REQ-RAKI-100]\n---\n\n## Summary\n\ndesign.\n",
        )
        .unwrap();
        let report = ingest_requirements_root(root);
        let projection = render_reqspec_projection(&report, root);
        match hueraki_spec::parse_reqspec(&projection) {
            Ok(doc) => doc,
            Err(diags) => panic!(
                "projection failed to parse: {} diagnostic(s):\n{}\n--- projection ---\n{projection}",
                diags.len(),
                diags
                    .iter()
                    .map(|d| format!("line {}: {}", d.line, d.message))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
        }
    }

    #[test]
    fn projection_round_trip_parses_cleanly() {
        let root = tmpdir("projection-round-trip");
        let doc = project_and_parse_fixture(&root);
        assert_eq!(doc.module, "requirements_root_metadata");
        // Wave 13 per-AC grain:
        //   REQ-RAKI-100 has 2 ACs => 2 per-AC claim blocks.
        //   DEC-RAKI-100 has no `## Acceptance criteria` => 1 per-doc
        //     fallback claim.
        //   DES-RAKI-100 has no `## Acceptance criteria` => 1 per-doc
        //     fallback claim.
        //   RES-RAKI-100 is source-only (no claim).
        // Total: 4 claims. Pre-Wave-13 grain produced 3 (one per
        // non-RES doc); the test contract evolved with the per-AC
        // emit rewrite (DEFER-RAKI-001-W13-AC-GRAIN; spec explicitly
        // flagged the per-doc grain as not-stable in
        // `docs/reqspec-projection.md` § Not stable).
        assert_eq!(
            doc.claims.len(),
            4,
            "expected 4 claims (REQ-AC1 + REQ-AC2 + DEC fallback + DES fallback), got {} — {:?}",
            doc.claims.len(),
            doc.claims.iter().map(|c| &c.title).collect::<Vec<_>>()
        );
        // 4 sources (one per discovered doc — sources stay per-doc).
        assert_eq!(doc.artifacts.len(), 4);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn projection_marks_testable_ac_as_complete() {
        // Wave 13 per-AC grain: the REQ now emits per-AC `requires`
        // claims rather than a single per-doc `solver_readiness`
        // claim. The DEC (which has no AC section) still emits a
        // per-doc fallback `solver_readiness` claim — assert against
        // the fallback path so the AC8 classifier contract continues
        // to be exercised here.
        let root = tmpdir("projection-complete");
        let doc = project_and_parse_fixture(&root);
        // REQ-RAKI-100 emits per-AC `requires` claims (no
        // `solver_readiness` assertion under per-AC grain).
        let req_ac1 = doc
            .claims
            .iter()
            .find(|c| c.title == "req-raki-100-ac1")
            .expect("REQ AC1 claim present");
        let requires = req_ac1
            .assertions
            .iter()
            .find(|a| a.property == "requires")
            .expect("requires assertion present on REQ AC1");
        // Body is the AC text truncated/escaped — exact-mismatch
        // detection in the solver runs against this value.
        if let hueraki_core::Value::String(s) = &requires.value {
            assert!(
                s.contains("MUST exit with code 0"),
                "AC1 object must carry the AC body verbatim; got {s:?}"
            );
        } else {
            panic!("requires value must be String, got {:?}", requires.value);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn projection_marks_prose_ac_as_incomplete() {
        let root = tmpdir("projection-incomplete");
        let doc = project_and_parse_fixture(&root);
        // DEC-RAKI-100 has no `## Acceptance criteria` => incomplete.
        let dec = doc
            .claims
            .iter()
            .find(|c| c.title == "dec-raki-100")
            .expect("DEC claim present");
        let readiness = dec
            .assertions
            .iter()
            .find(|a| a.property == "solver_readiness")
            .expect("solver_readiness assertion present on DEC");
        assert!(matches!(
            &readiness.value,
            hueraki_core::Value::String(s) if s == "incomplete"
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn projection_emits_source_only_for_res() {
        let root = tmpdir("projection-res");
        let doc = project_and_parse_fixture(&root);
        let res_slug = "res-raki-100";
        // RES contributes a source artifact (alias prefixed `artifact_`).
        let has_artifact = doc
            .artifacts
            .iter()
            .any(|a| a.id.as_str() == format!("artifact_{res_slug}"));
        assert!(has_artifact, "RES source artifact missing");
        // ...but NO claim block.
        let has_claim = doc.claims.iter().any(|c| c.title == res_slug);
        assert!(!has_claim, "RES should not emit a claim block");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn projection_priority_floor_for_dec_des() {
        let root = tmpdir("projection-priority-floor");
        let doc = project_and_parse_fixture(&root);
        // Wave 13 per-AC grain: DEC/DES fixtures have no AC section,
        // so they still emit per-doc fallback claims with
        // `c.title == "<doc-slug>"`. REQ has 2 ACs and emits per-AC
        // claims with `c.title == "<doc-slug>-ac<n>"`; priority is
        // copied onto each per-AC claim from the parent doc.
        let dec = doc
            .claims
            .iter()
            .find(|c| c.title == "dec-raki-100")
            .expect("DEC fallback claim present");
        // DEC has no source priority — floors to P3.
        assert_eq!(dec.priority.label(), "P3");
        let des = doc
            .claims
            .iter()
            .find(|c| c.title == "des-raki-100")
            .expect("DES fallback claim present");
        assert_eq!(des.priority.label(), "P3");
        // REQ-RAKI-100 ACs each carry the parent's `high` => P1.
        for n in 1..=2 {
            let want = format!("req-raki-100-ac{n}");
            let req_ac = doc
                .claims
                .iter()
                .find(|c| c.title == want)
                .unwrap_or_else(|| panic!("REQ AC{n} claim present"));
            assert_eq!(req_ac.priority.label(), "P1");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn projection_routes_unresolved_owner_to_synthetic_person() {
        let root = tmpdir("projection-unresolved");
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        // alignment.toml empty — @ghost will be unresolved.
        std::fs::create_dir_all(root.join("raki")).unwrap();
        std::fs::write(
            root.join("raki/alignment.toml"),
            "[priority_map]\nhigh = \"P1\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-200-unresolved.md"),
            "---\nid: REQ-RAKI-200\ntitle: T\nstatus: proposed\nscope: raki\npriority: high\nowner: \"@ghost\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n\nx\n\n## Acceptance criteria\n\n- [ ] MUST work.\n",
        )
        .unwrap();
        let report = ingest_requirements_root(root.as_path());
        let projection = render_reqspec_projection(&report, root.as_path());
        let doc = hueraki_spec::parse_reqspec(&projection).expect("projection parses");
        // Wave 13 per-AC grain: REQ-RAKI-200 has 1 AC ("MUST work."),
        // so the projection emits `req-raki-200-ac1` rather than the
        // pre-Wave-13 per-doc `req-raki-200` shape. Owner alias is
        // copied from the parent doc onto every per-AC claim, so the
        // unresolved-owner contract is asserted against the AC1
        // block.
        let req_ac1 = doc
            .claims
            .iter()
            .find(|c| c.title == "req-raki-200-ac1")
            .expect("REQ AC1 present under per-AC grain");
        assert_eq!(req_ac1.owner.email, "unresolved@local.invalid");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn solver_readiness_classifier_recognizes_numeric_threshold() {
        // Smoke test the keyword/threshold scanner directly using a
        // synthetic ParsedDoc built from the fixture-REQ shape.
        let tmp = tmpdir("readiness-classifier");
        let path = tmp.join("REQ-RAKI-300.md");
        std::fs::write(
            &path,
            "---\nid: REQ-RAKI-300\ntitle: t\n---\n\n## Acceptance criteria\n\n- [ ] P95 latency under 200 ms on the corpus.\n",
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let doc = parse_document(path.clone(), DocType::Req, &text);
        assert_eq!(classify_solver_readiness(&doc), SolverReadiness::Complete);
        // Replace with prose-only AC.
        std::fs::write(
            &path,
            "---\nid: REQ-RAKI-300\ntitle: t\n---\n\n## Acceptance criteria\n\n- [ ] The system feels responsive.\n",
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let doc = parse_document(path, DocType::Req, &text);
        assert_eq!(classify_solver_readiness(&doc), SolverReadiness::Incomplete);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn solver_readiness_classifier_ignores_must_in_prose_paragraph() {
        // PM review fix-wave 2026-06-03 (conf 81): a doc whose
        // `## Acceptance criteria` section contains only prose
        // paragraphs (no list markers) must classify as Incomplete,
        // even when those paragraphs mention `must`/`shall`.
        let tmp = tmpdir("readiness-prose-paragraph");
        let path = tmp.join("REQ-RAKI-400.md");
        std::fs::write(
            &path,
            "---\nid: REQ-RAKI-400\ntitle: t\n---\n\n## Acceptance criteria\n\nThe system must not fail silently and shall exit cleanly on shutdown. P95 latency under 200 ms is a stretch goal.\n\nThis paragraph also has must and shall words but no list markers.\n",
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let doc = parse_document(path, DocType::Req, &text);
        assert_eq!(
            classify_solver_readiness(&doc),
            SolverReadiness::Incomplete,
            "prose-only AC body must not classify as complete"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn solver_readiness_classifier_accepts_checklist_bullet() {
        // PM review fix-wave 2026-06-03 (conf 81): a doc whose
        // `## Acceptance criteria` section contains a checklist
        // bullet with a testable assertion must classify as Complete.
        // Pairs with the prose-paragraph negative case above.
        let tmp = tmpdir("readiness-checklist-bullet");
        let path = tmp.join("REQ-RAKI-401.md");
        std::fs::write(
            &path,
            "---\nid: REQ-RAKI-401\ntitle: t\n---\n\n## Acceptance criteria\n\nThe paragraph above gives prose context.\n\n- [ ] must X happen on shutdown.\n",
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let doc = parse_document(path, DocType::Req, &text);
        assert_eq!(
            classify_solver_readiness(&doc),
            SolverReadiness::Complete,
            "AC with `- [ ] must X` checklist bullet must classify as complete"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    // ========================================================================
    // REQ-RAKI-001 Wave 13: per-AC claim grain.
    //
    // The Wave 2 walking-skeleton projection emitted exactly one claim per
    // doc-with-AC-section, with a synthetic `doc.<slug>` subject — making
    // cross-doc conflict detection structurally impossible. Wave 13 lifts
    // each AC checklist item into its own claim block keyed on
    // `<doc-slug>-ac<n>`, so the solver can see disagreements when two ACs
    // share a subject. Docs without an AC section preserve the per-doc
    // shape (per-doc fallback path).
    // ========================================================================

    /// AC1 — 8-AC fixture mirroring the REQ-RAKI-001 shape
    /// produces exactly 8 per-AC claim blocks with the documented
    /// `req-raki-001-ac<n>` subject sequence.
    #[test]
    fn per_ac_grain_emits_one_claim_per_ac_for_8_ac_fixture() {
        let root = tmpdir("per-ac-8-ac-req");
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        std::fs::create_dir_all(root.join("raki")).unwrap();
        std::fs::write(
            root.join("raki/alignment.toml"),
            "[owners.ad]\nhandle = \"@ad\"\nemail = \"ad@example.invalid\"\n\n[priority_map]\nhigh = \"P1\"\n",
        )
        .unwrap();
        // 8 AC checklist items — mirrors the REQ-RAKI-001
        // shape. Wrapped continuation lines exist on items 1, 2, 3,
        // 6, 7 to exercise the multi-line bullet path.
        let req_body = "---\nid: REQ-RAKI-001\ntitle: Fixture\nstatus: proposed\nscope: raki\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n\nx\n\n## Acceptance criteria\n\n- [ ] Raki discovers all formal REQ/DEC/RES/DES documents outside hidden\n      worktrees and backup directories.\n- [ ] Raki resolves `@alice` and `@ad` through `raki/alignment.toml` and reports\n      unresolved handles separately.\n- [ ] Raki compiles `high -> P1`, `medium -> P2`, and `low -> P3` while\n      preserving the source priority string in diagnostics.\n- [ ] A metadata-level ReqSpec projection of the repository passes `raki check`.\n- [ ] The metadata-level projection produces no solver contradictions unless\n      source metadata itself conflicts.\n- [ ] Raki reports broken references, missing required sections, missing\n      frontmatter fields, INDEX drift, and bidirectional link gaps with file\n      paths.\n- [ ] Raki marks documents without assertion-level acceptance criteria\n      normalization as solver-incomplete rather than solver-successful.\n- [ ] Owner inbox output routes findings to resolved contact routes while\n      displaying the original handle.\n";
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-001-fixture.md"),
            req_body,
        )
        .unwrap();
        let report = ingest_requirements_root(root.as_path());
        let projection = render_reqspec_projection(&report, root.as_path());
        let doc =
            hueraki_spec::parse_reqspec(&projection).expect("per-AC projection parses cleanly");
        // 8 per-AC claims, no per-doc fallback.
        let req_claims: Vec<_> = doc
            .claims
            .iter()
            .filter(|c| c.title.starts_with("req-raki-001"))
            .collect();
        assert_eq!(
            req_claims.len(),
            8,
            "expected 8 per-AC claims for REQ-RAKI-001, got {} — {:?}",
            req_claims.len(),
            req_claims.iter().map(|c| &c.title).collect::<Vec<_>>()
        );
        // Per-AC subjects are `req-raki-001-ac1` .. `req-raki-001-ac8`.
        for n in 1..=8 {
            let want = format!("req-raki-001-ac{n}");
            let claim = req_claims
                .iter()
                .find(|c| c.title == want)
                .unwrap_or_else(|| panic!("expected per-AC claim {want}; got {req_claims:?}"));
            // Each claim carries a `requires` assertion (no
            // `solver_readiness` on per-AC blocks).
            let requires = claim
                .assertions
                .iter()
                .find(|a| a.property == "requires")
                .unwrap_or_else(|| panic!("expected requires assertion on {want}"));
            assert!(
                claim
                    .assertions
                    .iter()
                    .all(|a| a.property != "solver_readiness"),
                "per-AC claim {want} must NOT carry solver_readiness"
            );
            assert!(matches!(&requires.value, hueraki_core::Value::String(_)));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// AC2 — `raki ingest` with no `--emit-reqspec` / `--solve` flags
    /// produces a byte-identical envelope before and after the
    /// Wave 13 emit rewrite. `render_report_json` does not touch the
    /// projection at all on the default path; the per-AC rewrite
    /// must not leak any new field. This regression test guards the
    /// envelope against a future refactor that accidentally pulls the
    /// projection through the default emit path.
    #[test]
    fn per_ac_default_off_envelope_byte_identical_to_pre_wave_13() {
        let root = tmpdir("per-ac-default-off-envelope");
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        std::fs::create_dir_all(root.join("raki")).unwrap();
        std::fs::write(
            root.join("raki/alignment.toml"),
            "[owners.ad]\nhandle = \"@ad\"\nemail = \"ad@example.invalid\"\n\n[priority_map]\nhigh = \"P1\"\n",
        )
        .unwrap();
        // Doc with 3 ACs — Wave 13 would emit 3 per-AC claims if the
        // projection ran, so any leak of per-AC grain into the
        // default envelope would surface as a diff.
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-500-default-off.md"),
            "---\nid: REQ-RAKI-500\ntitle: T\nstatus: proposed\nscope: raki\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n\nx\n\n## Acceptance criteria\n\n- [ ] The system MUST exit 0.\n- [ ] P95 latency under 50 ms.\n- [ ] The component MUST emit a `done` event.\n",
        )
        .unwrap();
        // Run the default ingest path (no --emit-reqspec, no --solve)
        // and emit JSON. report.solver remains None; report.cache
        // and report.readme_seeds stay at their defaults. The
        // resulting envelope must NOT mention the projection at all.
        let report = ingest_requirements_root(root.as_path());
        let envelope = render_report_json(&report);
        // No projection-introduced field should appear under the
        // default emit path.
        for forbidden in &[
            "\"solver\":",
            "\"projection\":",
            "\"per_ac\":",
            "\"requires\":",
        ] {
            assert!(
                !envelope.contains(forbidden),
                "default-off envelope MUST NOT mention {forbidden}; got: {envelope}"
            );
        }
        // The envelope still carries the per-doc shape every
        // operator was reading pre-Wave-13: discovery, docs, and
        // diagnostics — assert that these load-bearing keys are
        // present so we know we ran the real default path (and
        // didn't trivially satisfy the "no projection leak" check
        // by emitting an empty envelope).
        assert!(envelope.contains("\"discovery\""));
        assert!(envelope.contains("\"diagnostics\""));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// AC3 — Per-doc fallback path: a doc WITHOUT an
    /// `## Acceptance criteria` section emits exactly one claim
    /// block with `subject doc.<slug>` and the pre-Wave-13
    /// `solver_readiness` assertion.
    #[test]
    fn per_ac_fallback_to_per_doc_when_no_ac_section() {
        let root = tmpdir("per-ac-fallback-no-ac-section");
        std::fs::create_dir_all(root.join("raki/decisions")).unwrap();
        std::fs::create_dir_all(root.join("raki")).unwrap();
        std::fs::write(
            root.join("raki/alignment.toml"),
            "[owners.ad]\nhandle = \"@ad\"\nemail = \"ad@example.invalid\"\n",
        )
        .unwrap();
        // DEC has no `## Acceptance criteria` section, so the
        // fallback path is exercised — a single per-doc claim with
        // the pre-Wave-13 shape.
        std::fs::write(
            root.join("raki/decisions/DEC-RAKI-500-fallback.md"),
            "---\nid: DEC-RAKI-500\ntitle: Fallback\nstatus: accepted\nscope: raki\ndate: 2026-06-03\nowner: \"@ad\"\naffects: [REQ-RAKI-001]\n---\n\n## Context\n\nctx.\n\n## Decision\n\nopt A.\n\n## Consequences\n\nx.\n",
        )
        .unwrap();
        let report = ingest_requirements_root(root.as_path());
        let projection = render_reqspec_projection(&report, root.as_path());
        let doc =
            hueraki_spec::parse_reqspec(&projection).expect("fallback projection parses cleanly");
        // Exactly one claim, titled `dec-raki-500` (per-doc shape),
        // carrying a `solver_readiness` assertion.
        let dec_claims: Vec<_> = doc
            .claims
            .iter()
            .filter(|c| c.title.starts_with("dec-raki-500"))
            .collect();
        assert_eq!(
            dec_claims.len(),
            1,
            "per-doc fallback expects exactly 1 claim; got {} — {:?}",
            dec_claims.len(),
            dec_claims.iter().map(|c| &c.title).collect::<Vec<_>>()
        );
        let dec = dec_claims[0];
        assert_eq!(dec.title, "dec-raki-500");
        let readiness = dec
            .assertions
            .iter()
            .find(|a| a.property == "solver_readiness")
            .expect("fallback claim carries solver_readiness assertion");
        assert!(matches!(
            &readiness.value,
            hueraki_core::Value::String(s) if s == "incomplete"
        ));
        // Subject is the synthetic `doc.<slug>` (per-doc shape) —
        // distinct from per-AC's `<slug>-ac<n>`.
        let subject_text = dec.subject.as_ref().expect("claim has subject");
        assert_eq!(subject_text.entity_type, "doc.dec-raki-500");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// AC7 — AC marker variants. Per-AC extraction accepts all
    /// idioms from the `line_has_list_marker_prefix` family:
    /// `- [ ]`, `- [x]`, `- [X]`, plain `- `/`* `, and numeric
    /// `<n>. ` / `<n>) `. A mixed-marker AC section yields one
    /// claim per item regardless of the marker form used.
    #[test]
    fn per_ac_grain_accepts_all_marker_variants() {
        let root = tmpdir("per-ac-marker-variants");
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        std::fs::create_dir_all(root.join("raki")).unwrap();
        std::fs::write(
            root.join("raki/alignment.toml"),
            "[owners.ad]\nhandle = \"@ad\"\nemail = \"ad@example.invalid\"\n\n[priority_map]\nhigh = \"P1\"\n",
        )
        .unwrap();
        // 6 ACs covering every accepted marker variant.
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-600-markers.md"),
            "---\nid: REQ-RAKI-600\ntitle: T\nstatus: proposed\nscope: raki\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n\nx\n\n## Acceptance criteria\n\n- [ ] GFM unchecked task — MUST exit 0.\n- [x] GFM checked task — done.\n- [X] GFM checked uppercase — done too.\n- Plain dash bullet item.\n* Plain star bullet item.\n1. Numbered with dot.\n",
        )
        .unwrap();
        let report = ingest_requirements_root(root.as_path());
        let projection = render_reqspec_projection(&report, root.as_path());
        let doc =
            hueraki_spec::parse_reqspec(&projection).expect("marker-variant projection parses");
        let req_claims: Vec<_> = doc
            .claims
            .iter()
            .filter(|c| c.title.starts_with("req-raki-600"))
            .collect();
        assert_eq!(
            req_claims.len(),
            6,
            "expected 6 per-AC claims (one per marker variant), got {} — {:?}",
            req_claims.len(),
            req_claims.iter().map(|c| &c.title).collect::<Vec<_>>()
        );
        // Verify that each AC's object string carries its
        // distinguishing body text (the `requires` value) so the
        // marker-strip path didn't accidentally drop content.
        let titles_and_bodies: Vec<(String, String)> = req_claims
            .iter()
            .map(|c| {
                let requires = c
                    .assertions
                    .iter()
                    .find(|a| a.property == "requires")
                    .expect("requires assertion present");
                let body = match &requires.value {
                    hueraki_core::Value::String(s) => s.clone(),
                    other => panic!("requires value must be String, got {other:?}"),
                };
                (c.title.clone(), body)
            })
            .collect();
        // Spot-check each marker variant landed in the right ACn.
        let join_titles = titles_and_bodies
            .iter()
            .map(|(t, b)| format!("{t}=>{b}"))
            .collect::<Vec<_>>()
            .join(" | ");
        let expectations = [
            ("req-raki-600-ac1", "GFM unchecked"),
            ("req-raki-600-ac2", "GFM checked"),
            ("req-raki-600-ac3", "GFM checked uppercase"),
            ("req-raki-600-ac4", "Plain dash"),
            ("req-raki-600-ac5", "Plain star"),
            ("req-raki-600-ac6", "Numbered with dot"),
        ];
        for (want_title, want_body_substr) in expectations {
            let (_, body) = titles_and_bodies
                .iter()
                .find(|(t, _)| t == want_title)
                .unwrap_or_else(|| panic!("claim {want_title} missing; got: {join_titles}"));
            assert!(
                body.contains(want_body_substr),
                "claim {want_title} body must contain {want_body_substr:?}; got {body:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// AC4 — Solver fires `DivergentRequirement` when two
    /// per-AC claims share a subject (cross-doc xref) but carry
    /// non-matching `requires` object strings. Uses a hand-built
    /// ReqSpec source so the test exercises the solver path
    /// without depending on the projection emitter (the projection
    /// today doesn't synthesize cross-doc shared subjects from
    /// xref tags — that's a follow-on; see DEFER tracker).
    #[test]
    fn per_ac_solver_fires_divergent_requirement_on_shared_subject() {
        let projection = r#"module requirements_root_metadata

person ad {
  email = "ad@example.invalid"
  display_name = "ad"
}

priority P0 = 0
priority P1 = 1
priority P2 = 2
priority P3 = 3

source req_a = markdown("REQ-RAKI-A.md") lines 1..10
source req_b = markdown("REQ-RAKI-B.md") lines 1..10

requirement req-shared-ac1-from-a
  owner ad
  priority P1
  source req_a
{
  subject shared-target-ac3
  must requires == "object string from req A"
}

requirement req-shared-ac1-from-b
  owner ad
  priority P1
  source req_b
{
  subject shared-target-ac3
  must requires == "object string from req B (DIFFERENT)"
}
"#;
        let document = hueraki_spec::parse_reqspec(projection)
            .expect("hand-built per-AC projection parses cleanly");
        let run_id = hueraki_core::SolverRunId::new("solver_run_ac4").unwrap();
        let report = hueraki_solver::solve_claims(&document.claims, run_id);
        // ≥1 conflict, all of which are DivergentRequirement (the
        // `requires` property path triggers the per-AC tag).
        assert!(
            !report.conflicts.is_empty(),
            "expected ≥1 conflict; got {} — diagnostics: {:?}",
            report.conflicts.len(),
            report.result.diagnostics
        );
        let divergent_count = report
            .conflicts
            .iter()
            .filter(|c| matches!(c.kind, hueraki_core::ConflictKind::DivergentRequirement))
            .count();
        assert!(
            divergent_count >= 1,
            "expected ≥1 DivergentRequirement conflict; got kinds: {:?}",
            report.conflicts.iter().map(|c| &c.kind).collect::<Vec<_>>()
        );
        assert_eq!(report.result.status, hueraki_solver::SolverStatus::Unsat);
        // ConflictId carries the `divergent_requirement` prefix (so
        // a downstream consumer can grep without parsing the Debug
        // variant string).
        assert!(report
            .conflicts
            .iter()
            .any(|c| c.id.as_str().starts_with("conflict_divergent_requirement_")));
    }

    /// AC4 (profile-collision regression) — When one per-AC body
    /// contains a profile-tagging substring (`api.`, `design_ui.`,
    /// `lineage.`, `security.`, `accessibility.`) and the other
    /// does not, the `semantic_profile` helper on `TextIntent` would
    /// otherwise pick different solver profiles for each atom,
    /// making `domains_overlap` return false and SILENTLY MISSING
    /// the divergence. This is the exact case `DivergentRequirement`
    /// must catch — divergent bodies are precisely those that
    /// differ at the abstraction level.
    ///
    /// The contract: per-AC `requires` assertions on the same
    /// subject MUST surface a `DivergentRequirement` regardless of
    /// haystack-tagging substrings in the body.
    #[test]
    fn per_ac_solver_fires_divergent_requirement_across_haystack_profiles() {
        let projection = r#"module requirements_root_metadata

person ad {
  email = "ad@example.invalid"
  display_name = "ad"
}

priority P0 = 0
priority P1 = 1
priority P2 = 2
priority P3 = 3

source req_a = markdown("REQ-RAKI-A.md") lines 1..10
source req_b = markdown("REQ-RAKI-B.md") lines 1..10

requirement req-haystack-ac1-from-a
  owner ad
  priority P1
  source req_a
{
  subject shared-haystack-ac3
  must requires == "the api.checkout endpoint returns 200 on success"
}

requirement req-haystack-ac1-from-b
  owner ad
  priority P1
  source req_b
{
  subject shared-haystack-ac3
  must requires == "the system returns success on checkout"
}
"#;
        let document = hueraki_spec::parse_reqspec(projection)
            .expect("hand-built per-AC haystack projection parses cleanly");
        let run_id = hueraki_core::SolverRunId::new("solver_run_haystack").unwrap();
        let report = hueraki_solver::solve_claims(&document.claims, run_id);
        let divergent_count = report
            .conflicts
            .iter()
            .filter(|c| matches!(c.kind, hueraki_core::ConflictKind::DivergentRequirement))
            .count();
        assert!(
            divergent_count >= 1,
            "expected ≥1 DivergentRequirement conflict even when one body contains the `api.` haystack tag; got kinds: {:?}, diagnostics: {:?}",
            report.conflicts.iter().map(|c| &c.kind).collect::<Vec<_>>(),
            report.result.diagnostics
        );
    }

    /// AC7 (extra) — Per-doc fallback ALSO triggers for a doc whose
    /// AC section contains only prose (no list markers). This is
    /// the "AC section exists but no list-shaped items" boundary
    /// — `extract_ac_items` returns empty, so the per-doc shape
    /// is preserved rather than the doc disappearing from the
    /// projection.
    #[test]
    fn per_ac_fallback_when_ac_section_is_prose_only() {
        let root = tmpdir("per-ac-fallback-prose-only");
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        std::fs::create_dir_all(root.join("raki")).unwrap();
        std::fs::write(
            root.join("raki/alignment.toml"),
            "[owners.ad]\nhandle = \"@ad\"\nemail = \"ad@example.invalid\"\n\n[priority_map]\nhigh = \"P1\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-700-prose-only.md"),
            "---\nid: REQ-RAKI-700\ntitle: T\nstatus: proposed\nscope: raki\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\n\nx\n\n## Acceptance criteria\n\nThe system must not fail silently. It shall exit cleanly on shutdown.\nThis is a paragraph, not a checklist — no bullets, no numbers.\n",
        )
        .unwrap();
        let report = ingest_requirements_root(root.as_path());
        let projection = render_reqspec_projection(&report, root.as_path());
        let doc =
            hueraki_spec::parse_reqspec(&projection).expect("prose-only fallback parses cleanly");
        let req_claims: Vec<_> = doc
            .claims
            .iter()
            .filter(|c| c.title.starts_with("req-raki-700"))
            .collect();
        assert_eq!(
            req_claims.len(),
            1,
            "per-doc fallback expects 1 claim when AC section is prose-only; got {} — {:?}",
            req_claims.len(),
            req_claims.iter().map(|c| &c.title).collect::<Vec<_>>()
        );
        assert_eq!(req_claims[0].title, "req-raki-700");
        let _ = std::fs::remove_dir_all(&root);
    }

    // ========================================================================
    // REQ-RAKI-001 Wave 3 AC5: solver run on metadata-level projection.
    //
    // Per docs/reqspec-projection.md "Solver tautology": the Wave 2 per-doc
    // grain projection is solver-tautological by construction — every claim
    // pins a unique `doc.<slug>` subject and asserts only on a single
    // `solver_readiness` literal. AC5 therefore tests:
    //   1. The wiring: projection → parse → solver → 0 conflicts on a clean
    //      corpus (positive shape).
    //   2. The conflict path: hand-crafted ReqSpec string with two claims on
    //      the same subject and contradictory `must X == "a"` / `must X
    //      == "b"` assertions surfaces 1 conflict from the solver. The
    //      synthetic fixture bypasses `render_reqspec_projection` (which by
    //      construction cannot produce this shape at per-doc grain) — this
    //      is the test the AC5 spec explicitly authorizes.
    //   3. The default report has no solver section (`None`).
    //   4. Round-trip through `render_report_json` emits `solver` key when
    //      populated and omits it when None.
    // ========================================================================

    #[test]
    fn solver_section_default_is_none() {
        // The runtime `ingest_requirements_root` never sets `solver` — that
        // field is populated in the CLI only when `--solve` is set.
        let report = IngestReport::default();
        assert!(report.solver.is_none());
    }

    #[test]
    fn projection_solver_run_yields_zero_conflicts_on_clean_corpus() {
        // Positive wiring: build a tiny corpus, project, parse, solve;
        // the per-doc grain tautology guarantees Sat / 0 conflicts.
        let root = tmpdir("projection-solver-clean");
        let doc = project_and_parse_fixture(&root);
        let run_id =
            hueraki_core::SolverRunId::new(format!("test_run_{}", doc.module)).expect("run id");
        let report = hueraki_solver::solve_claims(&doc.claims, run_id);
        assert_eq!(
            report.conflicts.len(),
            0,
            "per-doc grain projection must be solver-tautological (Wave 2 design); \
             got {} conflicts: {:?}",
            report.conflicts.len(),
            report
                .conflicts
                .iter()
                .map(|c| &c.explanation)
                .collect::<Vec<_>>()
        );
        // And the bundle has one constraint per claim assertion.
        assert!(
            report.bundle.constraints.len() >= doc.claims.len(),
            "solver bundle must have at least one constraint per claim"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn synthetic_contradictory_claims_surface_one_solver_conflict() {
        // Synthetic fixture: two claims on the same `doc.foo` subject
        // assert mutually exclusive `must status == "a"` and
        // `must status == "b"`. The per-doc grain projection emitter
        // cannot produce this by construction (unique subject per doc),
        // so we hand-write the ReqSpec source. The fixture mirrors the
        // people/priorities/sources scaffolding from
        // `render_reqspec_projection` so the parser cleanly accepts it.
        let source = r#"# test fixture — synthetic conflict on doc.foo
module requirements_root_metadata

person ad {
  email = "ad@example.invalid"
  display_name = "@ad"
}

priority P0 = 0
priority P1 = 1
priority P2 = 2
priority P3 = 3

source req_foo = markdown("req-foo.md") lines 1..10
source req_bar = markdown("req-bar.md") lines 1..10

requirement req_foo
  owner ad
  priority P1
  source req_foo
{
  subject doc.foo
  must status == "a"
}

requirement req_bar
  owner ad
  priority P1
  source req_bar
{
  subject doc.foo
  must status == "b"
}
"#;
        let document = hueraki_spec::parse_reqspec(source)
            .expect("hand-crafted synthetic fixture must parse cleanly");
        assert_eq!(document.claims.len(), 2, "two claims expected");
        let run_id = hueraki_core::SolverRunId::new("test_run_synthetic").expect("run id");
        let solver_report = hueraki_solver::solve_claims(&document.claims, run_id);
        assert_eq!(
            solver_report.conflicts.len(),
            1,
            "two claims with contradictory status assertions on same subject \
             must surface exactly one solver conflict; got {} ({:?})",
            solver_report.conflicts.len(),
            solver_report
                .conflicts
                .iter()
                .map(|c| &c.explanation)
                .collect::<Vec<_>>()
        );
        let c = &solver_report.conflicts[0];
        assert_eq!(c.kind, hueraki_core::ConflictKind::HardContradiction);
        assert_eq!(c.claims.len(), 2);
        // Build the `SolverSection` shape that the CLI would assemble
        // from this report and assert it carries one conflict entry.
        let section = SolverSection {
            total_claims: document.claims.len(),
            conflicts: solver_report
                .conflicts
                .iter()
                .map(|conflict| SolverConflict {
                    claim_id: conflict
                        .claims
                        .first()
                        .map(|c| c.to_string())
                        .unwrap_or_default(),
                    kind: format!("{:?}", conflict.kind),
                    summary: conflict.explanation.clone(),
                })
                .collect(),
        };
        assert_eq!(section.total_claims, 2);
        assert_eq!(section.conflicts.len(), 1);
        assert_eq!(section.conflicts[0].kind, "HardContradiction");
        assert!(
            !section.conflicts[0].claim_id.is_empty(),
            "claim_id must be populated"
        );
    }

    #[test]
    fn render_report_json_omits_solver_key_when_section_absent() {
        // Tier 2 additive contract: when --solve is not set, the JSON
        // envelope is byte-identical to the pre-Wave-3 shape (no
        // `solver` key emitted).
        let report = IngestReport::default();
        let json = render_report_json(&report);
        assert!(
            !json.contains("\"solver\""),
            "default report must NOT emit `solver` key; got: {json}"
        );
    }

    #[test]
    fn render_report_json_emits_solver_key_when_section_present() {
        // Tier 2 additive contract: when --solve runs and populates
        // `report.solver`, the envelope includes a `solver` top-level
        // key. We hand-build the section here (CLI-equivalent shape)
        // and assert the JSON carries the expected sub-fields.
        let report = IngestReport {
            solver: Some(SolverSection {
                total_claims: 3,
                conflicts: vec![SolverConflict {
                    claim_id: "claim_foo".into(),
                    kind: "HardContradiction".into(),
                    summary: "claim_foo::a vs claim_bar::a on status".into(),
                }],
            }),
            ..Default::default()
        };
        let json = render_report_json(&report);
        assert!(
            json.contains("\"solver\":{"),
            "solver key must appear when section is populated; got: {json}"
        );
        assert!(
            json.contains("\"total_claims\":3"),
            "total_claims must be emitted; got: {json}"
        );
        assert!(
            json.contains("\"conflicts\":["),
            "conflicts array must be emitted; got: {json}"
        );
        assert!(
            json.contains("\"claim_id\":\"claim_foo\""),
            "conflict claim_id must be emitted; got: {json}"
        );
        assert!(
            json.contains("\"kind\":\"HardContradiction\""),
            "conflict kind must be emitted; got: {json}"
        );
        // The envelope must still parse as a single JSON object — a
        // trailing brace check is a cheap structural smoke (no JSON
        // dep, matches the existing `render_report_json` style).
        assert!(json.starts_with('{') && json.ends_with('}'));
    }

    #[test]
    fn render_report_table_emits_solver_section_when_present() {
        // Table view shows "solver: total=N conflicts=M" after the
        // diagnostics block when section is populated, and is unchanged
        // when section is None.
        let report_none = IngestReport::default();
        let table_none = render_report_table(&report_none);
        assert!(
            !table_none.contains("solver:"),
            "default table must not show solver section; got: {table_none}"
        );
        let report_some = IngestReport {
            solver: Some(SolverSection {
                total_claims: 5,
                conflicts: Vec::new(),
            }),
            ..Default::default()
        };
        let table_some = render_report_table(&report_some);
        assert!(
            table_some.contains("solver: total=5 conflicts=0"),
            "solver section must render with totals; got: {table_some}"
        );
    }

    #[test]
    fn finding_kind_solver_conflict_serializes_stable_string() {
        // The kind string ships in the JSON envelope; pin it so a
        // future rename of the enum variant lights up.
        assert_eq!(FindingKind::SolverConflict.as_str(), "solver-conflict");
    }

    // ----- REQ-RAKI-001 Wave 4 AC7 — owner inbox routing -----

    #[test]
    fn is_owner_routed_partition_matches_spec() {
        // The 3 non-owner-routed kinds:
        assert!(!is_owner_routed(FindingKind::ConfigReadError));
        assert!(!is_owner_routed(FindingKind::NoncanonicalSkip));
        assert!(!is_owner_routed(FindingKind::WalkDepthExceeded));
        // All other kinds route to per-doc owners:
        assert!(is_owner_routed(FindingKind::MissingFrontmatterField));
        assert!(is_owner_routed(FindingKind::MissingRequiredSection));
        assert!(is_owner_routed(FindingKind::BrokenLocalReference));
        assert!(is_owner_routed(FindingKind::BidirectionalLinkGap));
        assert!(is_owner_routed(FindingKind::UnresolvedOwner));
        assert!(is_owner_routed(FindingKind::InvalidPriority));
        assert!(is_owner_routed(FindingKind::DuplicateId));
        assert!(is_owner_routed(FindingKind::IndexDrift));
        assert!(is_owner_routed(FindingKind::SolverConflict));
    }

    #[test]
    fn non_owner_routed_kind_slugs_is_sorted_stable() {
        let slugs = non_owner_routed_kind_slugs();
        // Wave 30: `backlog-attention` joined the non-owner-routed
        // list (backlog hygiene is corpus-wide, not per-author).
        // Wave 14: `readme-read-error` joined the non-owner-routed
        // list (README-driven discovery extension is opt-in and the
        // "owner" of a missing README is the product maintainer, not
        // any individual doc author — same routing as config-read-error
        // and noncanonical-skip).
        // Expect 5 excluded kinds, alphabetically sorted.
        assert_eq!(
            slugs,
            vec![
                "backlog-attention",
                "config-read-error",
                "noncanonical-skip",
                "readme-read-error",
                "walk-depth-exceeded"
            ]
        );
    }

    /// Two-owner corpus fixture: one REQ owned by @alice (with a missing
    /// section to trigger a finding) and one REQ owned by @ad (with a
    /// broken link to trigger a finding). Returns the report.
    /// `tag` must be unique per-test — tests run in parallel and
    /// `tmpdir` is keyed on `(name, pid)` only.
    fn two_owner_fixture(tag: &str) -> (PathBuf, IngestReport) {
        let root = tmpdir(&format!("inbox-2owner-{tag}"));
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        std::fs::write(
            root.join("raki/alignment.toml"),
            "[owners.alice]\nhandle=\"@alice\"\nemail=\"maintainer@example.invalid\"\n\
             [owners.ad]\nhandle=\"@ad\"\nemail=\"ad@example.invalid\"\n",
        )
        .unwrap();
        // REQ owned by @alice — missing the `Decisions` required section
        // (and several others), so we get owner-routed
        // MissingRequiredSection findings.
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-201-alice.md"),
            "---\nid: REQ-RAKI-201\ntitle: T\nstatus: draft\nscope: raki\n\
             priority: high\nowner: \"@alice\"\naudience: [a]\noutcome: o\n\
             ---\n\n## Summary\n",
        )
        .unwrap();
        // REQ owned by @ad — broken local reference.
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-202-ad.md"),
            "---\nid: REQ-RAKI-202\ntitle: T\nstatus: draft\nscope: raki\n\
             priority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n\
             ---\n\n## Summary\nSee [other](./does-not-exist.md).\n",
        )
        .unwrap();
        let report = ingest_requirements_root(&root);
        (root, report)
    }

    #[test]
    fn resolve_inbox_token_handle_and_email_are_symmetric() {
        let mut directory = BTreeMap::new();
        directory.insert(
            "@alice".to_string(),
            "maintainer@example.invalid".to_string(),
        );
        directory.insert("@ad".to_string(), "ad@example.invalid".to_string());
        // Handle path.
        let by_handle = resolve_inbox_token("@alice", &directory).unwrap();
        // Email path.
        let by_email = resolve_inbox_token("maintainer@example.invalid", &directory).unwrap();
        assert_eq!(by_handle, by_email);
        assert_eq!(by_handle.0, Some("@alice".to_string()));
        assert_eq!(by_handle.1, "maintainer@example.invalid".to_string());
        // Case-insensitive on both.
        let by_email_upper = resolve_inbox_token("MAINTAINER@example.invalid", &directory).unwrap();
        assert_eq!(by_email_upper, by_handle);
        let by_handle_upper = resolve_inbox_token("@ALICE", &directory).unwrap();
        assert_eq!(by_handle_upper, by_handle);
        // Unknown → None.
        assert!(resolve_inbox_token("@nobody", &directory).is_none());
        assert!(resolve_inbox_token("ghost@nowhere.example", &directory).is_none());
    }

    #[test]
    fn filter_report_for_inbox_at_handle_keeps_only_owner_findings() {
        let (root, report) = two_owner_fixture("handle");
        let total_before = report.diagnostics.len();
        assert!(total_before > 0, "fixture must seed diagnostics");
        // Both owners must have at least one resolved finding.
        let alice_count = report
            .diagnostics
            .iter()
            .filter(|f| f.resolved_owner.as_deref() == Some("maintainer@example.invalid"))
            .count();
        let ad_count = report
            .diagnostics
            .iter()
            .filter(|f| f.resolved_owner.as_deref() == Some("ad@example.invalid"))
            .count();
        assert!(
            alice_count > 0,
            "expected ≥1 @alice finding, got {alice_count}"
        );
        assert!(ad_count > 0, "expected ≥1 @ad finding, got {ad_count}");
        // Apply --inbox @alice.
        let mut filtered = report.clone();
        let directory = filtered.owners.directory.clone();
        let (handle, email) = resolve_inbox_token("@alice", &directory).unwrap();
        let no_solver = |_: &str| -> Option<String> { None };
        filter_report_for_inbox(&mut filtered, &email, handle.as_deref(), &no_solver);
        // All retained findings must belong to @alice AND be owner-routed.
        assert_eq!(filtered.diagnostics.len(), alice_count);
        assert!(filtered.diagnostics.iter().all(|f| is_owner_routed(f.kind)
            && f.resolved_owner.as_deref() == Some("maintainer@example.invalid")));
        // Owners directory filtered to @alice only.
        assert_eq!(filtered.owners.directory.len(), 1);
        assert!(filtered.owners.directory.contains_key("@alice"));
        // Inbox envelope populated.
        let inbox = filtered.inbox.as_ref().unwrap();
        assert_eq!(inbox.handle.as_deref(), Some("@alice"));
        assert_eq!(inbox.email, "maintainer@example.invalid");
        // Wave 14: `readme-read-error` joined the static non-owner-
        // routed exclusion list (see `non_owner_routed_kind_slugs`).
        assert_eq!(
            inbox.kinds_filtered,
            vec![
                "backlog-attention",
                "config-read-error",
                "noncanonical-skip",
                "readme-read-error",
                "walk-depth-exceeded"
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn filter_report_for_inbox_email_token_produces_same_result_as_handle() {
        let (root, report) = two_owner_fixture("symmetric");
        // By handle.
        let mut by_handle = report.clone();
        let dir1 = by_handle.owners.directory.clone();
        let (h1, e1) = resolve_inbox_token("@alice", &dir1).unwrap();
        let no_solver = |_: &str| -> Option<String> { None };
        filter_report_for_inbox(&mut by_handle, &e1, h1.as_deref(), &no_solver);
        // By email.
        let mut by_email = report.clone();
        let dir2 = by_email.owners.directory.clone();
        let (h2, e2) = resolve_inbox_token("maintainer@example.invalid", &dir2).unwrap();
        filter_report_for_inbox(&mut by_email, &e2, h2.as_deref(), &no_solver);
        // The filtered diagnostics should match 1:1 (same set, same
        // sort order).
        assert_eq!(by_handle.diagnostics.len(), by_email.diagnostics.len());
        assert_eq!(by_handle.inbox, by_email.inbox);
        for (a, b) in by_handle
            .diagnostics
            .iter()
            .zip(by_email.diagnostics.iter())
        {
            assert_eq!(a.message, b.message);
            assert_eq!(a.kind, b.kind);
            assert_eq!(a.file, b.file);
            assert_eq!(a.resolved_owner, b.resolved_owner);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn build_owner_aggregates_buckets_by_email_and_kind() {
        let (root, report) = two_owner_fixture("agg");
        let agg = build_owner_aggregates(&report);
        // Both owners must appear with ≥1 finding.
        let alice = agg
            .rows
            .get("maintainer@example.invalid")
            .expect("expected @alice aggregate row");
        let ad = agg
            .rows
            .get("ad@example.invalid")
            .expect("expected @ad aggregate row");
        assert!(alice.total > 0);
        assert!(ad.total > 0);
        // by_kind sums equal `total` per owner.
        let sum_d: usize = alice.by_kind.values().sum();
        let sum_a: usize = ad.by_kind.values().sum();
        assert_eq!(sum_d, alice.total);
        assert_eq!(sum_a, ad.total);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn build_owner_aggregates_excludes_non_owner_routed_kinds() {
        // Synthesize a report with one ConfigReadError finding (carrying
        // a synthetic resolved_owner that should NEVER be reachable in
        // practice but defends against the aggregate helper accidentally
        // double-counting it).
        let mut report = IngestReport::default();
        report.diagnostics.push(Finding {
            file: PathBuf::from("alignment.toml"),
            line: None,
            severity: Severity::Warning,
            kind: FindingKind::ConfigReadError,
            message: "cannot read alignment.toml".into(),
            resolved_owner: Some("a@b.c".into()),
        });
        report.diagnostics.push(Finding {
            file: PathBuf::from("REQ-X.md"),
            line: None,
            severity: Severity::Error,
            kind: FindingKind::MissingRequiredSection,
            message: "missing Summary".into(),
            resolved_owner: Some("a@b.c".into()),
        });
        let agg = build_owner_aggregates(&report);
        let row = agg.rows.get("a@b.c").expect("expected a@b.c row");
        assert_eq!(row.total, 1);
        assert_eq!(
            row.by_kind.get("missing-required-section").copied(),
            Some(1)
        );
        assert!(!row.by_kind.contains_key("config-read-error"));
    }

    #[test]
    fn render_report_json_emits_inbox_key_only_when_section_populated() {
        let mut report = IngestReport::default();
        let no_inbox = render_report_json(&report);
        assert!(
            !no_inbox.contains("\"inbox\":"),
            "default envelope must not contain inbox key; got: {no_inbox}"
        );
        report.inbox = Some(InboxSection {
            handle: Some("@alice".into()),
            email: "maintainer@example.invalid".into(),
            kinds_filtered: vec![
                "config-read-error".into(),
                "noncanonical-skip".into(),
                "walk-depth-exceeded".into(),
            ],
            unresolved_token: None,
        });
        let with_inbox = render_report_json(&report);
        assert!(
            with_inbox.contains("\"inbox\":{"),
            "inbox section must be present; got: {with_inbox}"
        );
        assert!(with_inbox.contains("\"handle\":\"@alice\""));
        assert!(with_inbox.contains("\"email\":\"maintainer@example.invalid\""));
        assert!(with_inbox.contains("\"kinds_filtered\":["));
        assert!(with_inbox.contains("\"config-read-error\""));
        assert!(with_inbox.starts_with('{') && with_inbox.ends_with('}'));
    }

    #[test]
    fn render_report_json_emits_owner_aggregates_key_only_when_populated() {
        let mut report = IngestReport::default();
        let no_agg = render_report_json(&report);
        assert!(
            !no_agg.contains("\"owner_aggregates\":"),
            "default envelope must not contain owner_aggregates key; got: {no_agg}"
        );
        let mut rows: BTreeMap<String, OwnerAggregateRow> = BTreeMap::new();
        let mut by_kind = BTreeMap::new();
        by_kind.insert("missing-required-section".to_string(), 2_usize);
        rows.insert("a@b.c".to_string(), OwnerAggregateRow { total: 2, by_kind });
        report.owner_aggregates = Some(OwnerAggregates { rows });
        let with = render_report_json(&report);
        assert!(with.contains("\"owner_aggregates\":{"));
        assert!(with.contains("\"a@b.c\":{\"total\":2"));
        assert!(with.contains("\"by_kind\":{"));
        assert!(with.contains("\"missing-required-section\":2"));
        assert!(with.starts_with('{') && with.ends_with('}'));
    }

    #[test]
    fn render_report_table_emits_inbox_section_when_present() {
        let mut report = IngestReport::default();
        report.diagnostics.push(Finding {
            file: PathBuf::from("REQ-X.md"),
            line: Some(7),
            severity: Severity::Error,
            kind: FindingKind::MissingRequiredSection,
            message: "missing Summary".into(),
            resolved_owner: Some("maintainer@example.invalid".into()),
        });
        report.inbox = Some(InboxSection {
            handle: Some("@alice".into()),
            email: "maintainer@example.invalid".into(),
            kinds_filtered: non_owner_routed_kind_slugs()
                .into_iter()
                .map(|s| s.to_string())
                .collect(),
            unresolved_token: None,
        });
        let table = render_report_table(&report);
        assert!(
            table.contains("Inbox for @alice <maintainer@example.invalid>"),
            "inbox header line missing; got: {table}"
        );
        assert!(table.contains("kinds_filtered:"));
        assert!(table.contains("missing-required-section"));
    }

    #[test]
    fn render_report_table_emits_owner_aggregates_section_when_present() {
        let mut report = IngestReport::default();
        let mut rows = BTreeMap::new();
        let mut bk = BTreeMap::new();
        bk.insert("missing-required-section".to_string(), 3_usize);
        bk.insert("broken-local-reference".to_string(), 1_usize);
        rows.insert(
            "a@b.c".to_string(),
            OwnerAggregateRow {
                total: 4,
                by_kind: bk,
            },
        );
        report.owner_aggregates = Some(OwnerAggregates { rows });
        let table = render_report_table(&report);
        assert!(table.contains("Owner aggregates:"));
        assert!(
            table.contains("a@b.c: 4 finding(s)"),
            "expected aggregate row; got: {table}"
        );
        assert!(table.contains("missing-required-section=3"));
        assert!(table.contains("broken-local-reference=1"));
    }

    #[test]
    fn resolve_inbox_token_unknown_handle_returns_none() {
        // The CLI consumes None by emitting a stderr warning + an empty
        // inbox envelope; this test pins the helper contract.
        let mut directory = BTreeMap::new();
        directory.insert(
            "@alice".to_string(),
            "maintainer@example.invalid".to_string(),
        );
        assert!(resolve_inbox_token("@unknown", &directory).is_none());
        assert!(resolve_inbox_token("nobody@nowhere.example", &directory).is_none());
        // Empty / whitespace token → None.
        assert!(resolve_inbox_token("", &directory).is_none());
        assert!(resolve_inbox_token("   ", &directory).is_none());
    }

    #[test]
    fn filter_report_for_inbox_filters_solver_conflicts_via_claim_owner_map() {
        // Synthesize a report whose solver section carries two
        // conflicts: one whose first claim maps to @alice, one to @ad.
        // Filter to @alice and verify the @ad conflict is dropped.
        let mut report = IngestReport::default();
        report.owners.directory.insert(
            "@alice".to_string(),
            "maintainer@example.invalid".to_string(),
        );
        report
            .owners
            .directory
            .insert("@ad".to_string(), "ad@example.invalid".to_string());
        report.solver = Some(SolverSection {
            total_claims: 5,
            conflicts: vec![
                SolverConflict {
                    claim_id: "claim_req-raki-001".into(),
                    kind: "HardContradiction".into(),
                    summary: "...".into(),
                },
                SolverConflict {
                    claim_id: "claim_req-raki-002".into(),
                    kind: "HardContradiction".into(),
                    summary: "...".into(),
                },
            ],
        });
        // Two SolverConflict diagnostics, one per owner.
        report.diagnostics.push(Finding {
            file: PathBuf::from("REQ-RAKI-001.md"),
            line: None,
            severity: Severity::Warning,
            kind: FindingKind::SolverConflict,
            message: "solver conflict on claim `claim_req-raki-001`".into(),
            resolved_owner: Some("maintainer@example.invalid".into()),
        });
        report.diagnostics.push(Finding {
            file: PathBuf::from("REQ-RAKI-002.md"),
            line: None,
            severity: Severity::Warning,
            kind: FindingKind::SolverConflict,
            message: "solver conflict on claim `claim_req-raki-002`".into(),
            resolved_owner: Some("ad@example.invalid".into()),
        });
        // claim_id_owner closure matching the CLI shape.
        let claim_owner = |cid: &str| -> Option<String> {
            let lower = cid.to_ascii_lowercase();
            let bare = lower.strip_prefix("claim_").unwrap_or(&lower);
            match bare {
                "req-raki-001" => Some("maintainer@example.invalid".to_string()),
                "req-raki-002" => Some("ad@example.invalid".to_string()),
                _ => None,
            }
        };
        filter_report_for_inbox(
            &mut report,
            "maintainer@example.invalid",
            Some("@alice"),
            &claim_owner,
        );
        let section = report.solver.as_ref().unwrap();
        assert_eq!(
            section.total_claims, 5,
            "total_claims is corpus-global, must stay unchanged"
        );
        assert_eq!(section.conflicts.len(), 1);
        assert_eq!(section.conflicts[0].claim_id, "claim_req-raki-001");
        // Diagnostics also filtered to @alice.
        assert_eq!(report.diagnostics.len(), 1);
        assert_eq!(
            report.diagnostics[0].resolved_owner.as_deref(),
            Some("maintainer@example.invalid")
        );
    }

    // ----- REQ-RAKI-001 Wave 10 — `raki drift --from A --to B` -----

    fn make_diag(file: &str, line: Option<i64>, kind: &str, msg: &str) -> ParsedDiagnostic {
        ParsedDiagnostic {
            file: file.into(),
            line,
            severity: "error".into(),
            kind: kind.into(),
            message: msg.into(),
            resolved_owner: None,
        }
    }

    fn make_diag_owned(
        file: &str,
        line: Option<i64>,
        kind: &str,
        msg: &str,
        owner: &str,
    ) -> ParsedDiagnostic {
        let mut d = make_diag(file, line, kind, msg);
        d.resolved_owner = Some(owner.into());
        d
    }

    #[test]
    fn json_parse_minimal_envelope_round_trip() {
        // Build a minimal ingest envelope, render → parse → assert key
        // fields survive. This is the bedrock contract for diff: if
        // parse↔render don't agree, every diff result is wrong.
        let mut report = IngestReport::default();
        report.discovery.total = 1;
        report.docs.insert(
            "REQ-RAKI-001".into(),
            ParsedDoc {
                path: PathBuf::from("/r/REQ-RAKI-001-foo.md"),
                doc_type: DocType::Req,
                frontmatter: Frontmatter::default(),
                sections: Vec::new(),
                local_links: Vec::new(),
            },
        );
        report.diagnostics.push(Finding {
            file: PathBuf::from("/r/REQ-RAKI-001-foo.md"),
            line: Some(42),
            severity: Severity::Error,
            kind: FindingKind::MissingFrontmatterField,
            message: "missing id".into(),
            resolved_owner: Some("alice@example.com".into()),
        });
        let rendered = render_report_json(&report);
        let snap = parse_ingest_snapshot(&rendered).expect("parse must succeed");
        assert_eq!(snap.discovery_docs, vec!["REQ-RAKI-001"]);
        assert_eq!(snap.diagnostics.len(), 1);
        let d = &snap.diagnostics[0];
        assert_eq!(d.file, "/r/REQ-RAKI-001-foo.md");
        assert_eq!(d.line, Some(42));
        assert_eq!(d.severity, "error");
        assert_eq!(d.kind, "missing-frontmatter-field");
        assert_eq!(d.message, "missing id");
        assert_eq!(d.resolved_owner.as_deref(), Some("alice@example.com"));
    }

    #[test]
    fn json_parse_distinguishes_null_line_from_zero() {
        // The diff matcher's `(kind, file, line, message)` tuple treats
        // `null` line as a distinct value from `0`. JSON nulls must
        // round-trip cleanly.
        let envelope = r#"{"fatal":null,"discovery":{"total":0,"req":0,"dec":0,"res":0,"des":0,"files_visited":0,"noncanonical_skipped":0,"docs":[]},"owners":{"directory":{},"unresolved":[]},"priorities":{"map":{},"rows":[]},"diagnostics":[{"file":"a.md","line":null,"severity":"info","kind":"k","message":"m","resolved_owner":null},{"file":"a.md","line":0,"severity":"info","kind":"k","message":"m","resolved_owner":null}]}"#;
        let snap = parse_ingest_snapshot(envelope).expect("parse must succeed");
        assert_eq!(snap.diagnostics.len(), 2);
        assert_eq!(snap.diagnostics[0].line, None);
        assert_eq!(snap.diagnostics[1].line, Some(0));
        // The two findings must be NOT-EQUAL — otherwise the diff
        // matcher would collapse them.
        assert_ne!(snap.diagnostics[0], snap.diagnostics[1]);
    }

    #[test]
    fn json_parse_rejects_malformed_input() {
        let err = parse_ingest_snapshot("{not json").expect_err("must fail");
        match err {
            SnapshotParseError::Malformed { .. } => {}
            other => panic!("expected Malformed, got {other:?}"),
        }
    }

    #[test]
    fn json_parse_rejects_top_level_array() {
        let err = parse_ingest_snapshot("[]").expect_err("must fail");
        match err {
            SnapshotParseError::ShapeMismatch(_) => {}
            other => panic!("expected ShapeMismatch, got {other:?}"),
        }
    }

    #[test]
    fn compute_diff_identical_snapshots_yields_empty_delta() {
        let mut snap = ParsedSnapshot::default();
        snap.discovery_docs.push("REQ-RAKI-001".into());
        snap.diagnostics
            .push(make_diag("/r/REQ-RAKI-001-foo.md", Some(10), "x", "m"));
        let delta = compute_diff(&snap, &snap);
        assert!(delta.discovery.added.is_empty());
        assert!(delta.discovery.removed.is_empty());
        assert!(delta.discovery.changed.is_empty());
        assert_eq!(delta.discovery.unchanged, 1);
        assert!(delta.diagnostics.added.is_empty());
        assert!(delta.diagnostics.removed.is_empty());
        assert!(delta.inbox_delta.is_none(), "no owners → no inbox delta");
    }

    #[test]
    fn compute_diff_right_has_extra_docs() {
        let mut left = ParsedSnapshot::default();
        left.discovery_docs.push("REQ-RAKI-001".into());
        let mut right = ParsedSnapshot::default();
        right.discovery_docs.push("REQ-RAKI-001".into());
        right.discovery_docs.push("REQ-RAKI-002".into());
        right.discovery_docs.push("DEC-XPROD-005".into());
        let delta = compute_diff(&left, &right);
        // BTreeSet difference order: alphabetical
        assert_eq!(
            delta.discovery.added,
            vec!["DEC-XPROD-005".to_string(), "REQ-RAKI-002".to_string()]
        );
        assert!(delta.discovery.removed.is_empty());
        assert_eq!(delta.discovery.unchanged, 1);
    }

    #[test]
    fn compute_diff_left_has_extra_diagnostic() {
        let mut left = ParsedSnapshot::default();
        left.discovery_docs.push("REQ-RAKI-001".into());
        left.diagnostics
            .push(make_diag("/r/REQ-RAKI-001-x.md", Some(5), "missing", "m"));
        let mut right = ParsedSnapshot::default();
        right.discovery_docs.push("REQ-RAKI-001".into());
        let delta = compute_diff(&left, &right);
        assert_eq!(delta.diagnostics.added.len(), 0);
        assert_eq!(delta.diagnostics.removed.len(), 1);
        // The doc REQ-RAKI-001 had a finding in left but none in right,
        // so it MUST appear in `changed`, NOT `unchanged`.
        assert_eq!(delta.discovery.changed, vec!["REQ-RAKI-001".to_string()]);
        assert_eq!(delta.discovery.unchanged, 0);
    }

    #[test]
    fn compute_diff_changed_uses_set_equality_not_count_equality() {
        // Two findings, same count, different identity → must be
        // classified `changed`, not `unchanged`. This is the load-bearing
        // test for the spec's "different finding set" semantics.
        let mut left = ParsedSnapshot::default();
        left.discovery_docs.push("REQ-RAKI-001".into());
        left.diagnostics.push(make_diag(
            "/r/REQ-RAKI-001-x.md",
            Some(10),
            "kind-A",
            "msg-A",
        ));
        let mut right = ParsedSnapshot::default();
        right.discovery_docs.push("REQ-RAKI-001".into());
        right.diagnostics.push(make_diag(
            "/r/REQ-RAKI-001-x.md",
            Some(20),
            "kind-B",
            "msg-B",
        ));
        let delta = compute_diff(&left, &right);
        assert_eq!(delta.discovery.changed, vec!["REQ-RAKI-001".to_string()]);
        assert_eq!(delta.discovery.unchanged, 0);
        assert_eq!(delta.diagnostics.added.len(), 1);
        assert_eq!(delta.diagnostics.removed.len(), 1);
    }

    #[test]
    fn compute_diff_swap_is_symmetric() {
        // Swap left/right → added↔removed swap; net inverts; the
        // discovery.changed set is identity-symmetric. This is the
        // Wave 16 drift-on-PR property test.
        let mut left = ParsedSnapshot::default();
        left.discovery_docs.push("REQ-RAKI-001".into());
        left.discovery_docs.push("REQ-RAKI-002".into());
        left.diagnostics.push(make_diag_owned(
            "/r/REQ-RAKI-001-x.md",
            Some(1),
            "k",
            "m1",
            "a@x",
        ));
        let mut right = ParsedSnapshot::default();
        right.discovery_docs.push("REQ-RAKI-001".into());
        right.discovery_docs.push("REQ-RAKI-003".into());
        right.diagnostics.push(make_diag_owned(
            "/r/REQ-RAKI-003-y.md",
            Some(2),
            "k",
            "m2",
            "b@x",
        ));
        let lr = compute_diff(&left, &right);
        let rl = compute_diff(&right, &left);
        // discovery.added in lr == discovery.removed in rl, and vice versa.
        assert_eq!(lr.discovery.added, rl.discovery.removed);
        assert_eq!(lr.discovery.removed, rl.discovery.added);
        assert_eq!(lr.discovery.changed, rl.discovery.changed);
        assert_eq!(lr.discovery.unchanged, rl.discovery.unchanged);
        assert_eq!(lr.diagnostics.added, rl.diagnostics.removed);
        assert_eq!(lr.diagnostics.removed, rl.diagnostics.added);
        // Owner net flips sign.
        let lr_inbox = lr.inbox_delta.as_ref().unwrap();
        let rl_inbox = rl.inbox_delta.as_ref().unwrap();
        assert_eq!(lr_inbox.by_owner["a@x"].net, -rl_inbox.by_owner["a@x"].net);
        assert_eq!(lr_inbox.by_owner["b@x"].net, -rl_inbox.by_owner["b@x"].net);
    }

    #[test]
    fn compute_diff_inbox_delta_omitted_when_no_owner_data() {
        let mut left = ParsedSnapshot::default();
        left.discovery_docs.push("REQ-RAKI-001".into());
        left.diagnostics
            .push(make_diag("/r/REQ-RAKI-001-x.md", None, "k", "m"));
        let right = ParsedSnapshot::default();
        let delta = compute_diff(&left, &right);
        assert!(delta.inbox_delta.is_none());
    }

    #[test]
    fn compute_diff_inbox_delta_emitted_when_either_side_has_owners() {
        let mut left = ParsedSnapshot::default();
        left.discovery_docs.push("REQ-RAKI-001".into());
        left.diagnostics.push(make_diag_owned(
            "/r/REQ-RAKI-001-x.md",
            None,
            "k",
            "m",
            "alice@example.com",
        ));
        let right = ParsedSnapshot::default();
        let delta = compute_diff(&left, &right);
        let inbox = delta.inbox_delta.expect("must emit inbox_delta");
        let row = &inbox.by_owner["alice@example.com"];
        assert_eq!(row.added, 0);
        assert_eq!(row.removed, 1);
        assert_eq!(row.net, -1);
    }

    #[test]
    fn render_diff_json_envelope_has_frozen_top_keys() {
        // DEC-RAKI-006 Tier 1: top-level keys `left`, `right`,
        // `discovery`, `diagnostics` are required; `inbox_delta`
        // appears when owner data is present.
        let left = ParsedSnapshot::default();
        let right = ParsedSnapshot::default();
        let delta = compute_diff(&left, &right);
        let json = render_diff_json("/tmp/l.json", "/tmp/r.json", &delta);
        assert!(json.starts_with('{') && json.ends_with('}'));
        assert!(json.contains("\"left\":\"/tmp/l.json\""));
        assert!(json.contains("\"right\":\"/tmp/r.json\""));
        assert!(json.contains("\"discovery\":{"));
        assert!(json.contains("\"diagnostics\":{"));
        assert!(json.contains("\"summary\":{"));
        assert!(!json.contains("\"inbox_delta\""));
    }

    #[test]
    fn render_diff_table_has_required_sections() {
        let mut left = ParsedSnapshot::default();
        left.discovery_docs.push("REQ-RAKI-001".into());
        let mut right = ParsedSnapshot::default();
        right.discovery_docs.push("REQ-RAKI-001".into());
        right.discovery_docs.push("REQ-RAKI-002".into());
        right
            .diagnostics
            .push(make_diag("/r/REQ-RAKI-002-y.md", Some(7), "k", "m"));
        let delta = compute_diff(&left, &right);
        let table = render_diff_table("L", "R", &delta);
        assert!(table.starts_with("raki drift"));
        assert!(table.contains("left:  L"));
        assert!(table.contains("right: R"));
        assert!(table.contains("Discovery:"));
        assert!(table.contains("+ REQ-RAKI-002"));
        assert!(table.contains("Diagnostics:"));
        assert!(table.contains("+ [error] /r/REQ-RAKI-002-y.md:7 k m"));
    }

    // ========================================================================
    // Wave 30 — `raki backlog` alignment-check tests.
    //
    // Each test builds a small fixture corpus, runs `ingest_requirements_root`,
    // calls `compute_backlog` with a fixed `today_days`, and asserts on
    // the resulting `report.backlog` section + emitted diagnostics. The
    // fixture writer `backlog_fixture` builds a self-consistent minimal
    // reference tree so per-check assertions can focus on one check
    // without false positives from the other seven.
    // ========================================================================

    /// Days-since-epoch for 2026-06-03 (the "today" we feed into
    /// `compute_backlog` for stale-proposed tests).
    const BACKLOG_TODAY_DAYS: i64 = 20_607; // 2026-06-03

    /// Minimal valid REQ frontmatter block (only the bits the backlog
    /// checks consult). Caller appends `## Summary\n…`. 8 inputs is
    /// intentional — every input is a distinct frontmatter axis that
    /// the eight backlog checks consult; bundling into a struct hides
    /// per-call intent. Test-only helper.
    #[allow(clippy::too_many_arguments)]
    fn req_fm(
        id: &str,
        status: &str,
        priority: &str,
        owner: &str,
        audience: &str,
        outcome: &str,
        updated: &str,
        extra: &str,
    ) -> String {
        format!(
            "---\n\
             id: {id}\n\
             title: T\n\
             status: {status}\n\
             scope: raki\n\
             priority: {priority}\n\
             size: M\n\
             created: 2026-01-01\n\
             updated: {updated}\n\
             owner: {owner}\n\
             audience: [{audience}]\n\
             outcome: {outcome}\n\
             derives_from: []\n\
             enables: []\n\
             decisions: []\n\
             research: []\n\
             design: []\n\
             superseded_by: null\n\
             tags: [t]\n\
             {extra}---\n\n\
             ## Summary\nbody\n",
        )
    }

    /// Minimal valid DEC frontmatter — caller appends a body.
    fn dec_fm(id: &str, status: &str, affects: &str) -> String {
        format!(
            "---\n\
             id: {id}\n\
             title: T\n\
             status: {status}\n\
             scope: raki\n\
             date: 2026-01-01\n\
             owner: \"@ad\"\n\
             affects: {affects}\n\
             ---\n\n\
             ## Context\nx\n",
        )
    }

    #[test]
    fn backlog_check_approved_no_outcome_fires() {
        let root = tmpdir("backlog-approved-no-outcome");
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-001-foo.md"),
            req_fm(
                "REQ-RAKI-001",
                "approved",
                "high",
                "\"@ad\"",
                "product-operator",
                // outcome is the placeholder "TBD" — Check 1 must fire.
                "TBD",
                "2026-05-01",
                "",
            ),
        )
        .unwrap();
        let mut report = ingest_requirements_root(&root);
        compute_backlog(&mut report, 90, BACKLOG_TODAY_DAYS);
        let backlog = report.backlog.as_ref().unwrap();
        let hits = backlog.checks.get("approved-no-outcome").unwrap();
        assert_eq!(hits, &vec!["REQ-RAKI-001".to_string()]);
        assert!(
            report
                .diagnostics
                .iter()
                .any(|f| f.kind == FindingKind::BacklogAttention
                    && f.severity == Severity::Error
                    && f.message.contains("approved-no-outcome")),
            "expected error finding for approved-no-outcome"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backlog_check_missing_acceptance_criteria_fires() {
        let root = tmpdir("backlog-missing-ac");
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        // REQ with no `## Acceptance criteria` section.
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-002-foo.md"),
            req_fm(
                "REQ-RAKI-002",
                "draft",
                "high",
                "\"@ad\"",
                "api-consumer",
                "Real outcome here",
                "2026-05-01",
                "",
            ),
        )
        .unwrap();
        let mut report = ingest_requirements_root(&root);
        compute_backlog(&mut report, 90, BACKLOG_TODAY_DAYS);
        let backlog = report.backlog.as_ref().unwrap();
        let hits = backlog.checks.get("missing-acceptance-criteria").unwrap();
        assert!(
            hits.contains(&"REQ-RAKI-002".to_string()),
            "expected REQ-RAKI-002 in missing-acceptance-criteria hits, got {hits:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backlog_check_missing_demo_plan_fires() {
        let root = tmpdir("backlog-missing-demo");
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        // REQ with AC section but no Demo plan.
        let body = format!(
            "{}\n## Acceptance criteria\n\n- [ ] MUST exit 0 on success.\n",
            req_fm(
                "REQ-RAKI-003",
                "draft",
                "high",
                "\"@ad\"",
                "api-consumer",
                "Real outcome here",
                "2026-05-01",
                "",
            )
        );
        std::fs::write(root.join("raki/requirements/REQ-RAKI-003-foo.md"), body).unwrap();
        let mut report = ingest_requirements_root(&root);
        compute_backlog(&mut report, 90, BACKLOG_TODAY_DAYS);
        let backlog = report.backlog.as_ref().unwrap();
        let hits = backlog.checks.get("missing-demo-plan").unwrap();
        assert!(
            hits.contains(&"REQ-RAKI-003".to_string()),
            "expected REQ-RAKI-003 in missing-demo-plan hits, got {hits:?}"
        );
        // Severity is Info.
        assert!(report
            .diagnostics
            .iter()
            .any(|f| f.kind == FindingKind::BacklogAttention
                && f.severity == Severity::Info
                && f.message.contains("missing-demo-plan")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backlog_check_stale_proposed_threshold_semantics() {
        let root = tmpdir("backlog-stale");
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        // Updated 100 days before today (2026-06-03 → 2026-02-23).
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-004-old.md"),
            req_fm(
                "REQ-RAKI-004",
                "proposed",
                "high",
                "\"@ad\"",
                "api-consumer",
                "real outcome",
                "2026-02-23",
                "",
            ),
        )
        .unwrap();
        // With cutoff=90, age=100 > 90 → fires.
        let mut report = ingest_requirements_root(&root);
        compute_backlog(&mut report, 90, BACKLOG_TODAY_DAYS);
        assert!(report
            .backlog
            .as_ref()
            .unwrap()
            .checks
            .get("stale-proposed")
            .unwrap()
            .contains(&"REQ-RAKI-004".to_string()));
        // With cutoff=120, age=100 < 120 → no fire.
        let mut report2 = ingest_requirements_root(&root);
        compute_backlog(&mut report2, 120, BACKLOG_TODAY_DAYS);
        assert!(report2
            .backlog
            .as_ref()
            .unwrap()
            .checks
            .get("stale-proposed")
            .unwrap()
            .is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backlog_check_vague_audience_fires_only_on_bare_token() {
        let root = tmpdir("backlog-audience");
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        // REQ-A: audience: [user] — bare vague token, MUST fire.
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-005-vague.md"),
            req_fm(
                "REQ-RAKI-005",
                "draft",
                "high",
                "\"@ad\"",
                "user",
                "real outcome",
                "2026-05-01",
                "",
            ),
        )
        .unwrap();
        // REQ-B: audience: [api-consumer] — composed token, MUST NOT fire.
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-006-specific.md"),
            req_fm(
                "REQ-RAKI-006",
                "draft",
                "high",
                "\"@ad\"",
                "api-consumer",
                "real outcome",
                "2026-05-01",
                "",
            ),
        )
        .unwrap();
        let mut report = ingest_requirements_root(&root);
        compute_backlog(&mut report, 90, BACKLOG_TODAY_DAYS);
        let hits = report
            .backlog
            .as_ref()
            .unwrap()
            .checks
            .get("vague-audience")
            .unwrap();
        assert_eq!(hits, &vec!["REQ-RAKI-005".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backlog_check_dec_empty_affects_fires() {
        let root = tmpdir("backlog-dec-affects");
        std::fs::create_dir_all(root.join("raki/decisions")).unwrap();
        std::fs::write(
            root.join("raki/decisions/DEC-RAKI-001-foo.md"),
            dec_fm("DEC-RAKI-001", "accepted", "[]"),
        )
        .unwrap();
        let mut report = ingest_requirements_root(&root);
        compute_backlog(&mut report, 90, BACKLOG_TODAY_DAYS);
        let hits = report
            .backlog
            .as_ref()
            .unwrap()
            .checks
            .get("dec-empty-affects")
            .unwrap();
        assert_eq!(hits, &vec!["DEC-RAKI-001".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backlog_check_xprod_without_products_fires() {
        let root = tmpdir("backlog-xprod");
        std::fs::create_dir_all(root.join("xprod/requirements")).unwrap();
        // REQ-XPROD with `products: []` MUST fire.
        std::fs::write(
            root.join("xprod/requirements/REQ-XPROD-007-foo.md"),
            req_fm(
                "REQ-XPROD-007",
                "draft",
                "high",
                "\"@ad\"",
                "api-consumer",
                "real outcome",
                "2026-05-01",
                "products: []\n",
            ),
        )
        .unwrap();
        let mut report = ingest_requirements_root(&root);
        compute_backlog(&mut report, 90, BACKLOG_TODAY_DAYS);
        let hits = report
            .backlog
            .as_ref()
            .unwrap()
            .checks
            .get("xprod-without-products")
            .unwrap();
        assert_eq!(hits, &vec!["REQ-XPROD-007".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backlog_check_orphan_doc_fires() {
        let root = tmpdir("backlog-orphan");
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        std::fs::create_dir_all(root.join("raki/decisions")).unwrap();
        // REQ that links to a DEC — NOT orphaned.
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-008-foo.md"),
            // Use `decisions: [DEC-RAKI-008]` in extras so it links out.
            req_fm(
                "REQ-RAKI-008",
                "draft",
                "high",
                "\"@ad\"",
                "api-consumer",
                "real outcome",
                "2026-05-01",
                "",
            )
            .replace("decisions: []\n", "decisions: [DEC-RAKI-008]\n"),
        )
        .unwrap();
        // DEC that REQ-RAKI-008 references AND that itself has
        // affects: [REQ-RAKI-008] — also not orphan.
        std::fs::write(
            root.join("raki/decisions/DEC-RAKI-008-foo.md"),
            dec_fm("DEC-RAKI-008", "accepted", "[REQ-RAKI-008]"),
        )
        .unwrap();
        // Orphan REQ — no inbound refs and no outbound links.
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-009-orphan.md"),
            req_fm(
                "REQ-RAKI-009",
                "draft",
                "high",
                "\"@ad\"",
                "api-consumer",
                "real outcome",
                "2026-05-01",
                "",
            ),
        )
        .unwrap();
        let mut report = ingest_requirements_root(&root);
        compute_backlog(&mut report, 90, BACKLOG_TODAY_DAYS);
        let hits = report
            .backlog
            .as_ref()
            .unwrap()
            .checks
            .get("orphan-doc")
            .unwrap();
        assert!(
            hits.contains(&"REQ-RAKI-009".to_string()),
            "expected REQ-RAKI-009 in orphan-doc hits, got {hits:?}"
        );
        assert!(
            !hits.contains(&"REQ-RAKI-008".to_string()),
            "REQ-RAKI-008 has decisions: [DEC-RAKI-008] — must NOT be flagged orphan"
        );
        assert!(
            !hits.contains(&"DEC-RAKI-008".to_string()),
            "DEC-RAKI-008 is referenced by REQ-RAKI-008 — must NOT be flagged orphan"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backlog_summary_aggregates_per_severity_counts() {
        let root = tmpdir("backlog-summary");
        std::fs::create_dir_all(root.join("raki/requirements")).unwrap();
        std::fs::create_dir_all(root.join("raki/decisions")).unwrap();
        // approved-no-outcome (error)
        std::fs::write(
            root.join("raki/requirements/REQ-RAKI-010-x.md"),
            req_fm(
                "REQ-RAKI-010",
                "approved",
                "high",
                "\"@ad\"",
                "api-consumer",
                "TBD",
                "2026-05-01",
                "",
            ),
        )
        .unwrap();
        // dec-empty-affects (warning) + orphan-doc (info) on one DEC
        std::fs::write(
            root.join("raki/decisions/DEC-RAKI-010-y.md"),
            dec_fm("DEC-RAKI-010", "accepted", "[]"),
        )
        .unwrap();
        let mut report = ingest_requirements_root(&root);
        compute_backlog(&mut report, 90, BACKLOG_TODAY_DAYS);
        let summary = &report.backlog.as_ref().unwrap().summary;
        // At least 1 error (approved-no-outcome) and 1 warning
        // (dec-empty-affects); REQ-RAKI-010 also trips warnings (no AC,
        // potentially) — assert lower bounds.
        assert!(summary.error >= 1, "summary {summary:?}");
        assert!(summary.warning >= 1, "summary {summary:?}");
        assert_eq!(
            summary.total,
            summary.error + summary.warning + summary.info,
            "summary parts sum to total: {summary:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backlog_json_envelope_emits_key_when_section_populated() {
        // Verify `render_report_json` correctly emits the `backlog`
        // top-level key when `report.backlog` is populated, and omits
        // it when None (Tier 2 additive per DEC-RAKI-006).
        let mut report = IngestReport::default();
        let none_json = render_report_json(&report);
        assert!(
            !none_json.contains("\"backlog\""),
            "Without compute_backlog(), JSON envelope must NOT carry `backlog` key. Got: {none_json}"
        );
        let mut checks: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for slug in BACKLOG_CHECK_SLUGS {
            checks.insert((*slug).to_owned(), Vec::new());
        }
        checks
            .get_mut("approved-no-outcome")
            .unwrap()
            .push("REQ-RAKI-001".to_owned());
        report.backlog = Some(BacklogSection {
            checks,
            summary: BacklogSummary {
                total: 1,
                error: 1,
                warning: 0,
                info: 0,
            },
            stale_cutoff_days: 90,
        });
        let some_json = render_report_json(&report);
        assert!(some_json.contains("\"backlog\":{"));
        assert!(some_json.contains("\"stale_cutoff_days\":90"));
        assert!(some_json.contains("\"approved-no-outcome\":[\"REQ-RAKI-001\"]"));
        assert!(some_json.contains("\"total\":1"));
    }

    #[test]
    fn parse_iso_date_to_days_handles_canonical_and_rejects_malformed() {
        // Unix epoch → 0.
        assert_eq!(parse_iso_date_to_days("1970-01-01"), Some(0));
        // 2026-06-03 — fixture "today".
        assert_eq!(
            parse_iso_date_to_days("2026-06-03"),
            Some(BACKLOG_TODAY_DAYS)
        );
        // Roundtrip: parse a known date, age=100 → date 100 days prior.
        let then = parse_iso_date_to_days("2026-02-23").unwrap();
        assert_eq!(BACKLOG_TODAY_DAYS - then, 100);
        // Malformed inputs return None.
        assert_eq!(parse_iso_date_to_days(""), None);
        assert_eq!(parse_iso_date_to_days("2026-13-01"), None);
        assert_eq!(parse_iso_date_to_days("not-a-date"), None);
        assert_eq!(parse_iso_date_to_days("2026/06/03"), None);
    }

    // ------------------------------------------------------------------
    // Wave 12 — per-doc parse cache (`IngestOptions::cache`,
    // `ingest_requirements_root_with_options`, `load_cache`/`save_cache`).
    //
    // Goal of these tests: prove that the cache is observably
    // populated, observably reused, observably invalidated, and that
    // legacy callers are byte-identical to pre-Wave-12 behavior.
    // ------------------------------------------------------------------

    /// Build a tiny two-doc REQ fixture used by the cache tests.
    /// Returns the root path; caller is responsible for cleanup. The
    /// docs are deliberately minimal but pass `looks_like_formal_doc`
    /// so they round-trip through `parse_document`.
    fn build_cache_fixture(name: &str) -> PathBuf {
        let root = tmpdir(name);
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001-alpha.md"),
            "---\nid: REQ-APEX-001\ntitle: Alpha\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\nalpha body\n",
        ).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-002-beta.md"),
            "---\nid: REQ-APEX-002\ntitle: Beta\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\nbeta body\n",
        ).unwrap();
        root
    }

    #[test]
    fn cache_first_run_misses_then_save_populates_file() {
        let root = build_cache_fixture("cache-first-run");
        let cache_path = default_cache_path(&root);
        // Pre-condition: cache file does not exist yet.
        assert!(!cache_path.exists(), "cache should not exist pre-walk");
        let loaded = load_cache(&cache_path);
        assert_eq!(loaded.entries.len(), 0);
        let mut opts = IngestOptions {
            cache: Some(loaded),
            ..Default::default()
        };
        let report = ingest_requirements_root_with_options(&root, &mut opts);
        assert!(report.fatal.is_none(), "fixture must ingest cleanly");
        // Two formal docs → two MISSes, zero HITs.
        assert_eq!(
            opts.stats.misses, 2,
            "expected 2 misses, got {:?}",
            opts.stats
        );
        assert_eq!(opts.stats.hits, 0);
        assert_eq!(opts.stats.deletes, 0);
        assert_eq!(opts.stats.version, CACHE_VERSION);
        // Report carries the stats so the CLI renderer can surface them.
        assert_eq!(report.cache.as_ref().map(|s| s.misses), Some(2));
        // Save and verify the on-disk file exists with two entries.
        let cache = opts.cache.as_ref().expect("cache present after walk");
        assert_eq!(cache.entries.len(), 2);
        save_cache(cache, &cache_path).unwrap();
        assert!(cache_path.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_second_run_on_unchanged_fixture_is_all_hits() {
        let root = build_cache_fixture("cache-second-run");
        let cache_path = default_cache_path(&root);
        // First run — populates the cache.
        let mut opts = IngestOptions {
            cache: Some(load_cache(&cache_path)),
            ..Default::default()
        };
        let _ = ingest_requirements_root_with_options(&root, &mut opts);
        save_cache(opts.cache.as_ref().unwrap(), &cache_path).unwrap();
        // Second run — same files, same mtimes, all hits.
        let mut opts2 = IngestOptions {
            cache: Some(load_cache(&cache_path)),
            ..Default::default()
        };
        let report2 = ingest_requirements_root_with_options(&root, &mut opts2);
        assert!(report2.fatal.is_none());
        assert_eq!(
            opts2.stats.hits, 2,
            "expected 2 hits, got {:?}",
            opts2.stats
        );
        assert_eq!(opts2.stats.misses, 0);
        assert_eq!(opts2.stats.deletes, 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_touched_file_is_a_miss_others_hit() {
        let root = build_cache_fixture("cache-touched-file");
        let cache_path = default_cache_path(&root);
        // Seed the cache via a first run.
        let mut opts = IngestOptions {
            cache: Some(load_cache(&cache_path)),
            ..Default::default()
        };
        let _ = ingest_requirements_root_with_options(&root, &mut opts);
        save_cache(opts.cache.as_ref().unwrap(), &cache_path).unwrap();
        // Modify ALPHA — same byte count won't help; we change content
        // so the FNV-1a hash differs even if the OS preserves mtime.
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001-alpha.md"),
            "---\nid: REQ-APEX-001\ntitle: AlphaV2\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\nalpha body changed\n",
        ).unwrap();
        // Second run — alpha misses, beta hits.
        let mut opts2 = IngestOptions {
            cache: Some(load_cache(&cache_path)),
            ..Default::default()
        };
        let _ = ingest_requirements_root_with_options(&root, &mut opts2);
        assert_eq!(
            opts2.stats.hits, 1,
            "expected 1 hit (beta), got {:?}",
            opts2.stats
        );
        assert_eq!(opts2.stats.misses, 1, "expected 1 miss (alpha)");
        assert_eq!(opts2.stats.deletes, 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_deleted_fixture_drops_stale_entry_on_save() {
        let root = build_cache_fixture("cache-deleted-file");
        let cache_path = default_cache_path(&root);
        // Seed the cache via a first run.
        let mut opts = IngestOptions {
            cache: Some(load_cache(&cache_path)),
            ..Default::default()
        };
        let _ = ingest_requirements_root_with_options(&root, &mut opts);
        save_cache(opts.cache.as_ref().unwrap(), &cache_path).unwrap();
        // Delete BETA.
        std::fs::remove_file(root.join("apex/requirements/REQ-APEX-002-beta.md")).unwrap();
        // Second run — alpha hits, beta absent → one delete.
        let mut opts2 = IngestOptions {
            cache: Some(load_cache(&cache_path)),
            ..Default::default()
        };
        let _ = ingest_requirements_root_with_options(&root, &mut opts2);
        assert_eq!(
            opts2.stats.hits, 1,
            "expected 1 hit (alpha), got {:?}",
            opts2.stats
        );
        assert_eq!(opts2.stats.misses, 0);
        assert_eq!(
            opts2.stats.deletes, 1,
            "expected beta dropped, got {:?}",
            opts2.stats
        );
        // After-save cache holds only alpha.
        let cache_after = opts2.cache.as_ref().unwrap();
        assert_eq!(cache_after.entries.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_corrupt_file_loads_as_empty() {
        let root = build_cache_fixture("cache-corrupt");
        let cache_path = default_cache_path(&root);
        std::fs::create_dir_all(default_cache_dir(&root)).unwrap();
        // Write garbage where a valid cache should live.
        std::fs::write(&cache_path, "not json at all { { { {").unwrap();
        // load_cache silently returns an empty current-version cache.
        let loaded = load_cache(&cache_path);
        assert_eq!(loaded.version, CACHE_VERSION);
        assert!(loaded.entries.is_empty());
        // A walk against the empty cache produces all misses (no panic).
        let mut opts = IngestOptions {
            cache: Some(loaded),
            ..Default::default()
        };
        let report = ingest_requirements_root_with_options(&root, &mut opts);
        assert!(report.fatal.is_none());
        assert_eq!(opts.stats.misses, 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_version_mismatch_is_discarded_on_load() {
        let root = build_cache_fixture("cache-version-mismatch");
        let cache_path = default_cache_path(&root);
        std::fs::create_dir_all(default_cache_dir(&root)).unwrap();
        // Hand-write a structurally valid envelope with a future version.
        let bumped = CACHE_VERSION + 99;
        std::fs::write(
            &cache_path,
            format!("{{\"version\":{bumped},\"entries\":{{}}}}"),
        )
        .unwrap();
        // parse_cache_json surfaces the mismatch explicitly.
        let parsed = parse_cache_json(&std::fs::read_to_string(&cache_path).unwrap());
        match parsed {
            Err(CacheParseError::VersionMismatch { found, expected }) => {
                assert_eq!(found, bumped);
                assert_eq!(expected, CACHE_VERSION);
            }
            other => panic!("expected VersionMismatch, got {other:?}"),
        }
        // load_cache swallows the mismatch and returns an empty cache.
        let loaded = load_cache(&cache_path);
        assert_eq!(loaded.version, CACHE_VERSION);
        assert!(loaded.entries.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_entry_point_matches_options_none_default() {
        let root = build_cache_fixture("cache-legacy-parity");
        // Pre-Wave-12 callers go through `ingest_requirements_root`.
        let legacy_report = ingest_requirements_root(&root);
        // New callers can construct a default `IngestOptions` (cache =
        // None) and get the same report shape — `report.cache` is None
        // on both, the JSON envelope omits the key, and the discovery
        // counts are identical. This is the contract that protects the
        // 500 pre-Wave-12 tests.
        let mut opts = IngestOptions::default();
        let options_report = ingest_requirements_root_with_options(&root, &mut opts);
        assert!(legacy_report.cache.is_none());
        assert!(options_report.cache.is_none());
        assert_eq!(legacy_report.discovery.req, options_report.discovery.req);
        assert_eq!(
            legacy_report.discovery.files_visited,
            options_report.discovery.files_visited
        );
        // JSON envelopes are byte-identical (the `cache` key is
        // suppressed when `report.cache` is None — additive-only
        // change to the schema).
        assert_eq!(
            render_report_json(&legacy_report),
            render_report_json(&options_report),
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_roundtrip_preserves_entry_shape() {
        let root = build_cache_fixture("cache-roundtrip");
        // Populate a cache via a real walk so the entries carry a real
        // ParsedDoc (not a hand-rolled stub that might miss a field).
        let mut opts = IngestOptions {
            cache: Some(IngestCache::default()),
            ..Default::default()
        };
        let _ = ingest_requirements_root_with_options(&root, &mut opts);
        let original = opts.cache.expect("cache populated by walk");
        assert!(original.entries.len() >= 2);
        // render -> parse round trip is the identity.
        let text = render_cache_json(&original);
        let parsed = parse_cache_json(&text).expect("rendered cache must round-trip parse");
        assert_eq!(parsed, original);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_save_creates_parent_dir_when_missing() {
        let root = build_cache_fixture("cache-save-mkdir");
        // Explicitly do NOT create the cache dir — save_cache must
        // mkdir -p the parent path on first write. The CLI relies on
        // this: the first run creates `<root>/.raki/cache/`.
        let cache_path = default_cache_path(&root);
        assert!(!default_cache_dir(&root).exists());
        let mut opts = IngestOptions {
            cache: Some(IngestCache::default()),
            ..Default::default()
        };
        let _ = ingest_requirements_root_with_options(&root, &mut opts);
        save_cache(opts.cache.as_ref().unwrap(), &cache_path).unwrap();
        assert!(cache_path.is_file());
        assert!(default_cache_dir(&root).is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    // ------------------------------------------------------------------
    // Wave 14 — README-driven discovery extension
    // (`IngestOptions::include_readmes`, `discover_readmes`,
    // `extract_h2_headings`, `IngestReport::readme_seeds`,
    // `DiscoveryCounts::{readmes_visited, readme_seeds, readme}`).
    //
    // Goals: prove (1) default-OFF byte-identical envelope for
    // pre-Wave-14 callers; (2) opt-in correctly walks
    // `<root>/<product>/README.md`, extracts H2 headings, emits stable
    // hash-based seeds; (3) non-product directories are skipped;
    // (4) UTF-8 errors fold to one Info finding without crashing.
    // ------------------------------------------------------------------

    /// Build a fixture: one product `apex/` with a `requirements/`
    /// subfolder (so `dir_looks_like_product` returns true) and a
    /// top-level `apex/README.md` carrying `n_h2` H2 headings. Returns
    /// the corpus root.
    fn build_readme_fixture(name: &str, n_h2: usize) -> PathBuf {
        let root = tmpdir(name);
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        // One formal REQ so `discovery.total` is non-zero (lets us
        // verify discovery.total stays unchanged when --include-readmes
        // toggles).
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001-alpha.md"),
            "---\nid: REQ-APEX-001\ntitle: Alpha\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\nalpha body\n",
        ).unwrap();
        // README with `n_h2` H2 headings.
        let mut body = String::from("# apex product overview\n\nIntro paragraph.\n\n");
        for i in 0..n_h2 {
            body.push_str(&format!("## Section {}\nbody {}\n\n", i + 1, i + 1));
        }
        std::fs::write(root.join("apex/README.md"), body).unwrap();
        root
    }

    #[test]
    fn readme_default_off_envelope_byte_identical_to_pre_wave_14() {
        // Wave 14 spec hard-rule: "Default OFF (preserves existing AC1
        // discovery semantics)". Concrete contract: the JSON envelope
        // produced with `include_readmes = false` is byte-identical to
        // the legacy `ingest_requirements_root` (zero-opts) envelope on the
        // same fixture — even when the fixture has a top-level
        // README.md the new pass WOULD ingest if opted in.
        let root = build_readme_fixture("readme-default-off-parity", 3);
        let legacy_json = render_report_json(&ingest_requirements_root(&root));
        let mut opts = IngestOptions::default();
        let new_default_json =
            render_report_json(&ingest_requirements_root_with_options(&root, &mut opts));
        assert_eq!(
            legacy_json, new_default_json,
            "default-off envelope must be byte-identical to pre-Wave-14 legacy"
        );
        // And: no `readme_seeds` / `readmes_visited` / `readme_seeds` /
        // `readme` keys leak into the envelope.
        assert!(!new_default_json.contains("readme_seeds"));
        assert!(!new_default_json.contains("readmes_visited"));
        assert!(!new_default_json.contains("\"readme\":"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn readme_include_emits_seeds_and_keeps_discovery_total_unchanged() {
        // Wave 14 spec: discovery.total stays unchanged (formal-doc
        // count only); new keys land inside discovery + new top-level
        // readme_seeds. Three H2 headings → three seeds.
        let root = build_readme_fixture("readme-on-3-seeds", 3);
        let off_report = ingest_requirements_root(&root);
        let mut opts = IngestOptions {
            include_readmes: true,
            ..Default::default()
        };
        let on_report = ingest_requirements_root_with_options(&root, &mut opts);
        // Discovery.total (formal-doc count) MUST be unchanged.
        assert_eq!(off_report.discovery.total, on_report.discovery.total);
        // Per-type formal counts unchanged.
        assert_eq!(off_report.discovery.req, on_report.discovery.req);
        // Wave 14 new counts populated.
        assert_eq!(on_report.discovery.readmes_visited, 1);
        assert_eq!(on_report.discovery.readme_seeds, 3);
        assert_eq!(on_report.discovery.readme, 3);
        // Three seeds in the top-level map; all carry product="apex".
        assert_eq!(on_report.readme_seeds.len(), 3);
        for (id, seed) in &on_report.readme_seeds {
            assert!(
                id.starts_with("README-APEX-"),
                "seed id `{id}` should start with `README-APEX-`"
            );
            assert_eq!(id.len(), "README-APEX-".len() + 8);
            assert_eq!(seed.product, "apex");
            assert_eq!(seed.hash8.len(), 8);
            assert!(seed.hash8.chars().all(|c| c.is_ascii_hexdigit()));
        }
        assert!(on_report.include_readmes);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn readme_seed_ids_deterministic_across_runs() {
        // Wave 14 spec test: "Same README twice → same seed IDs
        // (deterministic hash)". Two runs against the same fixture
        // produce identical seed id sets. Hash is FNV-1a64 of heading
        // text — pure function, no time / pid / nonce.
        let root = build_readme_fixture("readme-deterministic", 4);
        let mut opts_a = IngestOptions {
            include_readmes: true,
            ..Default::default()
        };
        let mut opts_b = IngestOptions {
            include_readmes: true,
            ..Default::default()
        };
        let a = ingest_requirements_root_with_options(&root, &mut opts_a);
        let b = ingest_requirements_root_with_options(&root, &mut opts_b);
        let ids_a: Vec<&String> = a.readme_seeds.keys().collect();
        let ids_b: Vec<&String> = b.readme_seeds.keys().collect();
        assert_eq!(ids_a, ids_b);
        // And: byte-identical JSON envelopes on `include_readmes`-on
        // back-to-back runs (the dogfood stability invariant).
        assert_eq!(render_report_json(&a), render_report_json(&b));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn readme_with_no_h2_visited_but_zero_seeds() {
        // Wave 14 spec test: "README with no H2 → 1 readme visited, 0
        // seeds". The README is opened, its body is parsed, but the
        // 0-heading body produces 0 seeds.
        let root = build_readme_fixture("readme-no-h2", 0);
        // Overwrite README with non-H2 content (h1 + h3 + prose only).
        std::fs::write(
            root.join("apex/README.md"),
            "# apex\n\nIntro.\n\n### Some h3\nnested.\n\nMore prose.\n",
        )
        .unwrap();
        let mut opts = IngestOptions {
            include_readmes: true,
            ..Default::default()
        };
        let report = ingest_requirements_root_with_options(&root, &mut opts);
        assert_eq!(report.discovery.readmes_visited, 1);
        assert_eq!(report.discovery.readme_seeds, 0);
        assert_eq!(report.discovery.readme, 0);
        assert!(report.readme_seeds.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn readme_non_product_directory_skipped() {
        // Wave 14 spec test: "Non-product directory (no requirements/
        // decisions/research/design subfolder) → README skipped".
        let root = tmpdir("readme-non-product");
        // Directory with a README but NO formal-doc subfolder.
        std::fs::create_dir_all(root.join("nonproduct")).unwrap();
        std::fs::write(
            root.join("nonproduct/README.md"),
            "# nonproduct\n\n## Section A\nbody.\n\n## Section B\nbody.\n",
        )
        .unwrap();
        let mut opts = IngestOptions {
            include_readmes: true,
            ..Default::default()
        };
        let report = ingest_requirements_root_with_options(&root, &mut opts);
        // README ignored — no product shape.
        assert_eq!(report.discovery.readmes_visited, 0);
        assert_eq!(report.discovery.readme_seeds, 0);
        assert!(report.readme_seeds.is_empty());
        // No spurious read-error finding either (the path was never
        // attempted — product filter ran first).
        assert!(
            !report
                .diagnostics
                .iter()
                .any(|f| f.kind == FindingKind::ReadmeReadError),
            "non-product README must not emit a read-error finding"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn readme_invalid_utf8_graceful_skip_with_diagnostic() {
        // Wave 14 spec test: "Invalid UTF-8 README → graceful skip +
        // diagnostic, doesn't crash". Write a README with a stray
        // continuation byte (0xff) — `read_to_string` returns an
        // `Err(InvalidData)` which the pass should fold into one Info
        // finding with kind `ReadmeReadError`.
        let root = tmpdir("readme-invalid-utf8");
        std::fs::create_dir_all(root.join("apex/requirements")).unwrap();
        std::fs::write(
            root.join("apex/requirements/REQ-APEX-001-alpha.md"),
            "---\nid: REQ-APEX-001\ntitle: Alpha\nstatus: draft\nscope: apex\npriority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n---\n\n## Summary\nbody\n",
        ).unwrap();
        // 0xfe / 0xff are not valid UTF-8 first bytes.
        std::fs::write(
            root.join("apex/README.md"),
            b"# apex\n\n\xff invalid \xfe bytes\n",
        )
        .unwrap();
        let mut opts = IngestOptions {
            include_readmes: true,
            ..Default::default()
        };
        // Must not panic.
        let report = ingest_requirements_root_with_options(&root, &mut opts);
        // No seeds; readmes_visited stays 0 (we count only successful
        // opens).
        assert_eq!(report.discovery.readmes_visited, 0);
        assert_eq!(report.discovery.readme_seeds, 0);
        // Exactly one ReadmeReadError finding, Severity::Info.
        let read_errors: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| f.kind == FindingKind::ReadmeReadError)
            .collect();
        assert_eq!(read_errors.len(), 1);
        assert_eq!(read_errors[0].severity, Severity::Info);
        assert!(read_errors[0].message.contains("--include-readmes"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn readme_extract_h2_skips_code_blocks() {
        // Defense-in-depth for the seed extractor: H2-looking lines
        // inside ``` fenced code blocks must NOT become seeds. A
        // README that pastes an example doc body would otherwise leak
        // the embedded doc's H2 into the portfolio overview seed set.
        let text = "# Title\n\n## Real Section\nbody\n\n```\n## Fake Inside Code\nbody\n```\n\n## Another Real\nmore\n";
        let h2s = extract_h2_headings(text);
        let titles: Vec<&str> = h2s.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(titles, vec!["Real Section", "Another Real"]);
    }

    #[test]
    fn readme_seeds_do_not_trip_backlog_or_index_diagnostics() {
        // Wave 14 spec: "Synthetic seeds participate in projection as
        // Tier 2 — they're separate from formal REQ/DEC/RES/DES and
        // don't trip backlog checks". Toggling --include-readmes
        // against an identical fixture must NOT change the formal
        // diagnostic surface (kind-by-kind count).
        let root = build_readme_fixture("readme-no-diag-leak", 3);
        let off = ingest_requirements_root(&root);
        let mut opts = IngestOptions {
            include_readmes: true,
            ..Default::default()
        };
        let on = ingest_requirements_root_with_options(&root, &mut opts);
        // Build per-kind counts excluding the new ReadmeReadError kind
        // (which by definition is opt-in-gated).
        let bucket = |r: &IngestReport| -> BTreeMap<&'static str, usize> {
            let mut out: BTreeMap<&'static str, usize> = BTreeMap::new();
            for f in &r.diagnostics {
                if f.kind == FindingKind::ReadmeReadError {
                    continue;
                }
                *out.entry(f.kind.as_str()).or_insert(0) += 1;
            }
            out
        };
        assert_eq!(
            bucket(&off),
            bucket(&on),
            "formal diagnostic kinds must not change on --include-readmes"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // ------------------------------------------------------------------
    // Issue #258 (self-reversal step 7, batch 7): claims of today's
    // behaviour of the public API of this crate.
    // ------------------------------------------------------------------

    #[test]
    fn severity_and_finding_kind_slugs_are_fixed_kebab_case() {
        let severities: Vec<&str> = [Severity::Error, Severity::Warning, Severity::Info]
            .iter()
            .map(|s| s.as_str())
            .collect();
        assert_eq!(severities, vec!["error", "warning", "info"]);
        assert!(Severity::Error < Severity::Warning && Severity::Warning < Severity::Info);
        let kinds: Vec<&str> = [
            FindingKind::MissingFrontmatterField,
            FindingKind::MissingRequiredSection,
            FindingKind::BrokenLocalReference,
            FindingKind::BidirectionalLinkGap,
            FindingKind::UnresolvedOwner,
            FindingKind::InvalidPriority,
            FindingKind::ConfigReadError,
            FindingKind::DuplicateId,
            FindingKind::WalkDepthExceeded,
            FindingKind::NoncanonicalSkip,
            FindingKind::IndexDrift,
            FindingKind::SolverConflict,
            FindingKind::BacklogAttention,
            FindingKind::ReadmeReadError,
        ]
        .iter()
        .map(|k| k.as_str())
        .collect();
        assert_eq!(
            kinds,
            vec![
                "missing-frontmatter-field",
                "missing-required-section",
                "broken-local-reference",
                "bidirectional-link-gap",
                "unresolved-owner",
                "invalid-priority",
                "config-read-error",
                "duplicate-id",
                "walk-depth-exceeded",
                "noncanonical-skip",
                "index-drift",
                "solver-conflict",
                "backlog-attention",
                "readme-read-error",
            ]
        );
        // A finding is written with these slugs in the report JSON.
        let report = IngestReport {
            diagnostics: vec![Finding {
                file: PathBuf::from("a.md"),
                line: Some(3),
                severity: Severity::Warning,
                kind: FindingKind::InvalidPriority,
                message: "m".into(),
                resolved_owner: None,
            }],
            ..Default::default()
        };
        let json = render_report_json(&report);
        assert!(
            json.contains("\"severity\":\"warning\",\"kind\":\"invalid-priority\""),
            "json: {json}"
        );
    }

    #[test]
    fn frontmatter_readers_give_scalars_lists_lines_and_presence() {
        let src = "---\nid: REQ-X-001\ntags: a, b ,,c\nempty:\nnone: null\nlist: [x, \"y, z\"]\nnolist: []\nnote: |\n  one\n  two\n---\nbody\n";
        let (fm, body_start) = parse_frontmatter(src);
        assert_eq!(body_start, 12);
        // get_scalar: plain and block scalars; None for a list, null or absent key.
        assert_eq!(fm.get_scalar("id").map(String::as_str), Some("REQ-X-001"));
        assert!(fm.get_scalar("note").unwrap().contains("one"));
        assert_eq!(fm.get_scalar("list"), None);
        assert_eq!(fm.get_scalar("none"), None);
        assert_eq!(fm.get_scalar("nolist"), None);
        assert_eq!(fm.get_scalar("absent"), None);
        // has_field: any present key, whatever its value.
        assert!(fm.has_field("none") && fm.has_field("nolist") && fm.has_field("empty"));
        assert!(!fm.has_field("absent") && !fm.has_field("ID"));
        // line_of: the 1-based file line of the key (the opening `---` is line 1).
        assert_eq!(fm.line_of("id"), Some(2));
        assert_eq!(fm.line_of("list"), Some(6));
        assert_eq!(fm.line_of("absent"), None);
        // get_list: a list as is; a comma scalar split, trimmed, empties dropped;
        // empty for `[]`, null or an absent key.
        assert_eq!(fm.get_list("list"), vec!["x", "y, z"]);
        assert_eq!(fm.get_list("tags"), vec!["a", "b", "c"]);
        assert!(fm.get_list("nolist").is_empty());
        assert!(fm.get_list("none").is_empty());
        assert!(fm.get_list("absent").is_empty());
        // No frontmatter or an unclosed one: an empty Frontmatter, body at line 1.
        assert_eq!(parse_frontmatter("no fm\n"), (Frontmatter::default(), 1));
        assert_eq!(
            parse_frontmatter("---\nid: x\n"),
            (Frontmatter::default(), 1)
        );
    }

    #[test]
    fn json_escape_uses_u00xx_for_other_controls_and_passes_the_rest() {
        assert_eq!(json_escape("\u{8}\u{c}\u{0}"), "\\u0008\\u000c\\u0000");
        assert_eq!(json_escape("\u{7f}\u{2028}é/"), "\u{7f}\u{2028}é/");
        assert_eq!(json_escape(""), "");
    }

    #[test]
    fn extract_ac_items_and_solver_readiness_read_the_ac_section() {
        let tmp = tmpdir("ac-items-258");
        let doc_at = |name: &str, text: &str| {
            let path = tmp.join(name);
            std::fs::write(&path, text).unwrap();
            parse_document(path, DocType::Req, text)
        };
        let fm = "---\nid: REQ-X-001\ntitle: t\n---\n\n";
        // List items in order, markers stripped, an indented line continues
        // the item, a blank line or an unindented prose line is skipped, the
        // section ends at the next level-2 heading.
        let doc = doc_at(
            "a.md",
            &format!(
                "{fm}## Acceptance criteria\n\nprose first\n- [ ] one must hold\n  wrapped tail\n* two\n\n3. three\n- [x] four\nunindented prose\n## Next\n- not an ac\n"
            ),
        );
        assert_eq!(
            extract_ac_items(&doc),
            vec!["one must hold wrapped tail", "two", "three", "four"]
        );
        assert_eq!(classify_solver_readiness(&doc), SolverReadiness::Complete);
        // `## ACs` is read by extract_ac_items; the readiness classifier only
        // reads `## Acceptance criteria`.
        let acs = doc_at("b.md", &format!("{fm}## ACs\n- must x\n"));
        assert_eq!(extract_ac_items(&acs), vec!["must x"]);
        assert_eq!(classify_solver_readiness(&acs), SolverReadiness::Incomplete);
        // A `1) ` line is not a list item.
        let paren = doc_at(
            "c.md",
            &format!("{fm}## Acceptance criteria\n1) it must hold\n"),
        );
        assert!(extract_ac_items(&paren).is_empty());
        assert_eq!(
            classify_solver_readiness(&paren),
            SolverReadiness::Incomplete
        );
        // `must` at the end of the item is no marker: ` must ` needs a
        // space on both sides.
        let tail = doc_at(
            "e.md",
            &format!("{fm}## Acceptance criteria\n- [ ] the cache must\n"),
        );
        assert_eq!(extract_ac_items(&tail), vec!["the cache must"]);
        assert_eq!(
            classify_solver_readiness(&tail),
            SolverReadiness::Incomplete
        );
        // No AC section, or a file that cannot be read: empty, incomplete.
        let none = doc_at("d.md", &format!("{fm}## Summary\n- must x\n"));
        assert!(extract_ac_items(&none).is_empty());
        assert_eq!(
            classify_solver_readiness(&none),
            SolverReadiness::Incomplete
        );
        std::fs::remove_file(tmp.join("a.md")).unwrap();
        assert!(extract_ac_items(&doc).is_empty());
        assert_eq!(classify_solver_readiness(&doc), SolverReadiness::Incomplete);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn diagnostics_delta_summaries_and_snapshot_error_texts() {
        let d = |m: &str| make_diag("a.md", Some(1), "k", m);
        let delta = DiagnosticsDelta {
            added: vec![d("x")],
            removed: vec![d("y"), d("z"), d("w")],
        };
        assert_eq!(delta.summary_added(), 1);
        assert_eq!(delta.summary_removed(), 3);
        assert_eq!(delta.summary_net(), -2);
        let empty = DiagnosticsDelta::default();
        assert_eq!(
            (
                empty.summary_added(),
                empty.summary_removed(),
                empty.summary_net()
            ),
            (0, 0, 0)
        );
        // compute_diff fills the summaries of SnapshotDelta and OwnerDelta.
        let left = ParsedSnapshot {
            discovery_docs: vec!["REQ-A-001".into()],
            diagnostics: vec![make_diag_owned("a.md", Some(1), "k", "old", "o@x")],
            ..Default::default()
        };
        let right = ParsedSnapshot {
            discovery_docs: vec!["REQ-A-001".into()],
            diagnostics: vec![
                make_diag_owned("a.md", Some(1), "k", "new1", "o@x"),
                make_diag_owned("a.md", Some(2), "k", "new2", "o@x"),
            ],
            ..Default::default()
        };
        let delta = compute_diff(&left, &right);
        assert_eq!(delta.diagnostics.summary_net(), 1);
        let owner = &delta.inbox_delta.as_ref().unwrap().by_owner["o@x"];
        assert_eq!((owner.added, owner.removed, owner.net), (2, 1, 1));
        // SnapshotParseError texts.
        assert_eq!(
            SnapshotParseError::Malformed {
                offset: 4,
                message: "bad".into()
            }
            .to_string(),
            "malformed JSON at offset 4: bad"
        );
        assert_eq!(
            SnapshotParseError::ShapeMismatch("m".into()).to_string(),
            "ingest envelope shape mismatch: m"
        );
        assert!(matches!(
            parse_ingest_snapshot("[1]"),
            Err(SnapshotParseError::ShapeMismatch(_))
        ));
        assert!(matches!(
            parse_ingest_snapshot("{"),
            Err(SnapshotParseError::Malformed { .. })
        ));
    }

    #[test]
    fn cache_paths_render_shape_and_parse_errors() {
        assert_eq!(CACHE_VERSION, 1);
        assert_eq!(CACHE_FILENAME, "ingest-v1.json");
        let root = Path::new("/r");
        assert_eq!(default_cache_dir(root), PathBuf::from("/r/.raki/cache"));
        assert_eq!(
            default_cache_path(root),
            PathBuf::from("/r/.raki/cache/ingest-v1.json")
        );
        // Empty cache renders to one line.
        let empty = IngestCache {
            version: CACHE_VERSION,
            entries: BTreeMap::new(),
        };
        assert_eq!(render_cache_json(&empty), "{\"version\":1,\"entries\":{}}");
        // One entry: mtime, len, hash, parsed{path, doc_type, frontmatter,
        // sections, local_links}; frontmatter values are tagged s/b/l/e/n.
        let text = "---\nid: REQ-X-001\nl: [a]\ne: []\nn: null\n---\n## Sum\n[x](./y.md)\n";
        let parsed = parse_document(PathBuf::from("/r/REQ-X-001.md"), DocType::Req, text);
        let mut entries = BTreeMap::new();
        entries.insert(
            "/r/REQ-X-001.md".to_string(),
            CacheEntry {
                mtime: -5,
                len: 7,
                hash: "00ff".into(),
                parsed,
            },
        );
        let cache = IngestCache {
            version: CACHE_VERSION,
            entries,
        };
        let rendered = render_cache_json(&cache);
        assert_eq!(
            rendered,
            concat!(
                "{\"version\":1,\"entries\":{\"/r/REQ-X-001.md\":{\"mtime\":-5,\"len\":7,",
                "\"hash\":\"00ff\",\"parsed\":{\"path\":\"/r/REQ-X-001.md\",\"doc_type\":\"REQ\",",
                "\"frontmatter\":{\"entries\":[",
                "{\"key\":\"id\",\"line\":2,\"value\":{\"t\":\"s\",\"v\":\"REQ-X-001\"}},",
                "{\"key\":\"l\",\"line\":3,\"value\":{\"t\":\"l\",\"v\":[\"a\"]}},",
                "{\"key\":\"e\",\"line\":4,\"value\":{\"t\":\"e\"}},",
                "{\"key\":\"n\",\"line\":5,\"value\":{\"t\":\"n\"}}]},",
                "\"sections\":[{\"level\":2,\"text\":\"Sum\",\"line\":7}],",
                "\"local_links\":[{\"target\":\"./y.md\",\"line\":8}]}}}}"
            )
        );
        assert_eq!(parse_cache_json(&rendered), Ok(cache.clone()));
        // Parse errors and their texts.
        assert!(matches!(
            parse_cache_json("nope"),
            Err(CacheParseError::Malformed(_))
        ));
        assert_eq!(
            parse_cache_json("[]"),
            Err(CacheParseError::ShapeMismatch(
                "top-level must be a JSON object".into()
            ))
        );
        assert_eq!(
            parse_cache_json("{}"),
            Err(CacheParseError::ShapeMismatch(
                "missing `version` field".into()
            ))
        );
        assert_eq!(
            parse_cache_json("{\"version\":1,\"entries\":[]}"),
            Err(CacheParseError::ShapeMismatch(
                "`entries` must be a JSON object".into()
            ))
        );
        // A missing `entries` key is an empty cache.
        assert_eq!(parse_cache_json("{\"version\":1}"), Ok(empty.clone()));
        assert_eq!(
            CacheParseError::VersionMismatch {
                found: 2,
                expected: 1
            }
            .to_string(),
            "cache version mismatch: file has version 2, current is 1"
        );
        assert!(CacheParseError::Malformed("m".into())
            .to_string()
            .starts_with("malformed cache file: "));
        assert_eq!(
            CacheParseError::ShapeMismatch("s".into()).to_string(),
            "cache shape mismatch: s"
        );
        // load_cache on a path that does not exist: an empty current cache.
        let tmp = tmpdir("cache-api-258");
        assert_eq!(load_cache(&tmp.join("absent/ingest-v1.json")), empty);
        // save_cache creates the parent directories and writes render_cache_json.
        let deep = tmp.join("a/b/c.json");
        save_cache(&cache, &deep).unwrap();
        assert_eq!(std::fs::read_to_string(&deep).unwrap(), rendered);
        assert_eq!(load_cache(&deep), cache);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cache_stats_reach_the_report_json_and_table() {
        let root = build_cache_fixture("cache-stats-render-258");
        let mut opts = IngestOptions {
            cache: Some(IngestCache::default()),
            ..Default::default()
        };
        let report = ingest_requirements_root_with_options(&root, &mut opts);
        let stats = report.cache.clone().expect("stats with a cache");
        assert_eq!(stats, opts.stats);
        assert_eq!(
            stats,
            CacheStats {
                hits: 0,
                misses: 2,
                deletes: 0,
                version: CACHE_VERSION
            }
        );
        let json = render_report_json(&report);
        assert!(
            json.contains(",\"cache\":{\"hits\":0,\"misses\":2,\"deletes\":0,\"version\":1}"),
            "json: {json}"
        );
        let table = render_report_table(&report);
        assert!(
            table.contains("Cache: 0 hit, 2 miss, 0 delete (version 1)"),
            "table: {table}"
        );
        // Without a cache: no stats, no cache key, no Cache line.
        let plain = ingest_requirements_root(&root);
        assert!(plain.cache.is_none());
        assert!(!render_report_json(&plain).contains("\"cache\""));
        assert!(!render_report_table(&plain).contains("Cache:"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn readme_seed_id_is_upper_product_with_underscores_and_fnv_hash8() {
        let root = tmpdir("readme-seed-id-258");
        std::fs::create_dir_all(root.join("my-app/design")).unwrap();
        std::fs::write(
            root.join("my-app/README.md"),
            "# t\n## Install  \n## Install\n### Deep\n",
        )
        .unwrap();
        let mut opts = IngestOptions {
            include_readmes: true,
            ..Default::default()
        };
        let report = ingest_requirements_root_with_options(&root, &mut opts);
        let hash8 = fnv1a64_hex_bytes(b"Install")[..8].to_string();
        let id = format!("README-MY_APP-{hash8}");
        // The two `## Install` headings give one seed (first seen wins).
        assert_eq!(report.readme_seeds.len(), 1);
        let seed = &report.readme_seeds[&id];
        assert_eq!(seed.product, "my-app");
        assert_eq!(seed.heading, "Install");
        assert_eq!(seed.hash8, hash8);
        assert_eq!(seed.path, root.join("my-app/README.md"));
        assert_eq!(
            (
                report.discovery.readmes_visited,
                report.discovery.readme_seeds,
                report.discovery.readme,
                report.discovery.total
            ),
            (1, 1, 1, 0)
        );
        let json = render_report_json(&report);
        assert!(
            json.contains(&format!(
                "\"{id}\":{{\"path\":\"{}\",\"product\":\"my-app\",\"heading\":\"Install\",\"hash8\":\"{hash8}\"}}",
                json_escape(&seed.path.to_string_lossy())
            )),
            "json: {json}"
        );
        assert!(json.contains(",\"readmes_visited\":1,\"readme_seeds\":1,\"readme\":1"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn solver_key_follows_diagnostics_and_precedes_inbox() {
        let report = IngestReport {
            solver: Some(SolverSection {
                total_claims: 2,
                conflicts: vec![SolverConflict {
                    claim_id: "claim_a".into(),
                    kind: "HardContradiction".into(),
                    summary: "s \"q\"".into(),
                }],
            }),
            inbox: Some(InboxSection {
                handle: Some("@a".into()),
                email: "a@x".into(),
                kinds_filtered: Vec::new(),
                unresolved_token: None,
            }),
            ..Default::default()
        };
        let json = render_report_json(&report);
        assert!(
            json.contains(
                "\"diagnostics\":[],\"solver\":{\"total_claims\":2,\"conflicts\":[{\"claim_id\":\"claim_a\",\"kind\":\"HardContradiction\",\"summary\":\"s \\\"q\\\"\"}]},\"inbox\":"
            ),
            "json: {json}"
        );
    }

    #[test]
    fn priority_map_defaults_rows_and_unresolved_owner_handles() {
        let root = tmpdir("prio-owners-258");
        std::fs::create_dir_all(root.join("p/requirements")).unwrap();
        std::fs::create_dir_all(root.join("p/decisions")).unwrap();
        let req = |id: &str, prio: &str, owner: &str| {
            format!(
                "---\nid: {id}\ntitle: T\nstatus: draft\nscope: p\npriority: {prio}\nowner: {owner}\naudience: [a]\noutcome: o\n---\n\n## Summary\n"
            )
        };
        std::fs::write(
            root.join("p/requirements/REQ-P-002-b.md"),
            req("REQ-P-002", "Medium ", "\"@ghost\""),
        )
        .unwrap();
        std::fs::write(
            root.join("p/requirements/REQ-P-001-a.md"),
            req("REQ-P-001", "urgent", "plain"),
        )
        .unwrap();
        std::fs::write(
            root.join("p/decisions/DEC-P-001-c.md"),
            "---\nid: DEC-P-001\npriority: high\n---\n",
        )
        .unwrap();
        // No alignment.toml: the default map, an empty owner directory.
        let report = ingest_requirements_root(&root);
        let map: Vec<(&str, &str)> = report
            .priorities
            .map
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(map, vec![("high", "P1"), ("low", "P3"), ("medium", "P2")]);
        assert!(report.owners.directory.is_empty());
        // One row per REQ with a priority, sorted by file; the source value
        // kept, the compiled rank looked up trimmed and lowercased, `P?` when
        // unmapped. The DEC has no row.
        let rows: Vec<(String, &str, &str)> = report
            .priorities
            .rows
            .iter()
            .map(|r| {
                (
                    r.file.file_name().unwrap().to_string_lossy().into_owned(),
                    r.source.as_str(),
                    r.compiled.as_str(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                ("REQ-P-001-a.md".to_string(), "urgent", "P?"),
                ("REQ-P-002-b.md".to_string(), "Medium", "P2"),
            ]
        );
        let invalid: Vec<&Finding> = report
            .diagnostics
            .iter()
            .filter(|f| f.kind == FindingKind::InvalidPriority)
            .collect();
        assert_eq!(invalid.len(), 1);
        assert_eq!(invalid[0].severity, Severity::Warning);
        // An `@handle` not in the directory is unresolved, with a warning; an
        // owner without `@` is not.
        let unresolved: Vec<&str> = report
            .owners
            .unresolved
            .iter()
            .map(String::as_str)
            .collect();
        assert_eq!(unresolved, vec!["@ghost"]);
        assert_eq!(
            report
                .diagnostics
                .iter()
                .filter(|f| f.kind == FindingKind::UnresolvedOwner)
                .count(),
            1
        );
        // A [priority_map] in alignment.toml replaces the defaults entirely.
        std::fs::create_dir_all(root.join("raki")).unwrap();
        std::fs::write(
            root.join("raki/alignment.toml"),
            "[owners.g]\nhandle = \"@ghost\"\nemail = \"g@x\"\n[priority_map]\nmedium = \"P0\"\n",
        )
        .unwrap();
        let report = ingest_requirements_root(&root);
        assert_eq!(report.priorities.map.len(), 1);
        assert_eq!(report.priorities.rows[1].compiled, "P0");
        assert_eq!(
            report.owners.directory.get("@ghost").map(String::as_str),
            Some("g@x")
        );
        assert!(report.owners.unresolved.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn skip_dir_matches_any_hidden_worktrees_dir() {
        assert!(should_skip_dir(".foo-worktrees"));
        assert!(should_skip_dir(".fleet-worktrees"));
        assert!(!should_skip_dir("requirements"));
        assert!(!should_skip_dir("foo-worktrees"));
    }
}
