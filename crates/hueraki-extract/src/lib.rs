//! Code-tree extractor — REQ-RAKI-002 W3.
//!
//! Single public pure function [`extract`] consumes an in-memory
//! [`ExtractInput`] (files + optional manifest/CODEOWNERS/alignment + an
//! injected `git blame` callback) and returns a `.reqspec` slice that
//! parses through [`hueraki_spec::parse_reqspec`].
//!
//! Pure-function contract: no disk I/O, no `std::env`, no `Command::new`,
//! no panics on adversarial input. The W4 CLI shim is responsible for
//! filesystem walking, file reads, and the `git blame` shell-out.
//!
//! Emission policy (design decision #3, restored in W3-2 / DEFER-RAKI-W3-2):
//! claims NAMED by the `requirements.lock` manifest are AUTHORITATIVE and emit
//! `status accepted`; scanner-found claims (code comments, manifest-file
//! descriptions) emit `status proposed`. The accepted code claims survive
//! `hueraki_core::Claim::validate()` because the core validator now treats
//! explicit `assertions` as optional for [`hueraki_core::ClaimKind::CodeContract`]
//! claims (code-as-source) — `source code_root` still supplies the mandatory
//! provenance + scope, so every emitted slice round-trips through
//! [`hueraki_spec::parse_reqspec`].

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hueraki_core::{ArtifactId, SourceArtifact};

/// Injectable `git blame` lookup: `(path, line_no) -> Option<email>`. CLI
/// shim wires this to a closure that shells out; tests inject deterministic
/// stubs. See [`ExtractInput::git_blame`].
pub type GitBlameFn = dyn Fn(&Path, usize) -> Option<String>;

/// Pure input to [`extract`]. All disk I/O happens in the W4 CLI shim before
/// constructing this struct.
pub struct ExtractInput<'a> {
    /// Code-root path as user provided (used verbatim in emitted `code("...")`).
    pub code_root: &'a Path,
    /// Pre-computed content hash over `files` — see W4 for the hash recipe.
    pub content_hash: String,
    /// `(relative path, full text)` of every file the CLI walker collected.
    pub files: Vec<(PathBuf, String)>,
    /// Contents of `<code_root>/requirements.lock` if present, else `None`.
    pub manifest: Option<&'a str>,
    /// Prior `SourceArtifact` for version chaining (from
    /// `.hueraki/sources/<slug>.txt`).
    pub prior_artifact: Option<&'a SourceArtifact>,
    /// Contents of `<code_root>/.github/CODEOWNERS` or `CODEOWNERS` if present.
    pub codeowners: Option<&'a str>,
    /// Contents of `<code_root>/.hueraki/alignment.toml` if present.
    ///
    /// When absent, scanner-emitted owners fall back to `<handle>@local` (no
    /// v1 dependency on the sibling `requirements/` repo).
    pub alignment_toml: Option<&'a str>,
    /// Callback to resolve `git blame -L<n>,<n> -- <path>` to an email string.
    ///
    /// CLI shim sets this to a closure that shells out (cap 64 KB; use
    /// `Command::new("git").arg(...)`-style args, never shell-pipe; precheck
    /// `.git` exists; treat non-zero exit as miss; `String::from_utf8_lossy`).
    /// Tests inject deterministic stubs. `None` skips layer-3 entirely
    /// (e.g. non-git code-root).
    pub git_blame: Option<&'a GitBlameFn>,
}

/// Extract a `.reqspec` slice from an in-memory code-tree snapshot.
///
/// Returns `(reqspec, warnings)`:
/// - `reqspec` is the emitted `.reqspec` slice (idempotency contract: same
///   `ExtractInput` → byte-identical output `String`).
/// - `warnings` is the full set of manifest-parse diagnostics surfaced by
///   [`parse_manifest`] — per-line malformed `key = value`, stray keys outside
///   any section, malformed `[section]` headers, and a no-recognized-section
///   notice. Empty when no manifest is supplied or the manifest is clean. The
///   CLI surfaces these on stderr (DEFER-RAKI-W4-1: full warning parity,
///   replacing the prior coarse shim-side `sanity_check_manifest`).
///
/// Warnings carry no path/IO context (the function is pure); the caller owns
/// prefixing them with the manifest filename.
pub fn extract(input: ExtractInput<'_>) -> (String, Vec<String>) {
    let ExtractInput {
        code_root,
        content_hash,
        files,
        manifest,
        prior_artifact,
        codeowners,
        alignment_toml,
        git_blame,
    } = input;

    // Stage 1 — scan files for REQ-IDs in comments + Cargo.toml descriptions.
    let mut claims = scan_files(&files);

    // Stage 2 — infer subjects for scanner-found claims.
    infer_subjects(&mut claims, &files);

    // Stage 3 — parse manifest (optional) + merge. Manifest-parse diagnostics
    // are threaded out to the caller (DEFER-RAKI-W4-1) rather than discarded.
    let mut manifest_owners: Vec<(String, String)> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    if let Some(text) = manifest {
        let (manifest_claims, owners, manifest_warnings) = parse_manifest(text);
        claims = merge_claims(claims, manifest_claims);
        manifest_owners = owners;
        warnings = manifest_warnings;
    }

    // Stage 4 — resolve owners via 4-layer fallback stack.
    let alignment = alignment_toml.map(parse_alignment).unwrap_or_default();
    resolve_owners(
        &mut claims,
        &manifest_owners,
        codeowners,
        &alignment,
        git_blame,
    );

    // Stage 5 — sort claims deterministically (lex by id).
    claims.sort_by(|a, b| a.id.cmp(&b.id));

    // Stage 6 — compute version chain. The predecessor id is tracked inside the
    // version computation for the prior-artifact lookup, but the emitter does
    // not render a `previous_version` clause, so we only consume the number.
    let (version, _previous_version) = compute_version(prior_artifact, &content_hash);

    // Stage 7 — emit the reqspec slice.
    let reqspec = emit(&claims, code_root, &content_hash, version);
    (reqspec, warnings)
}

// ----- internal types -----

#[derive(Debug, Clone)]
struct ClaimMatch {
    id: String,
    locations: Vec<Span>,
    subject: Option<String>,
    priority: Option<String>,
    owner: Option<OwnerOut>,
    /// True when the `requirements.lock` manifest names this claim — i.e. it is
    /// AUTHORITATIVE (design decision #3), not merely a prose/comment mention.
    /// Drives the emitted `status accepted` vs `status proposed` (W3-2 /
    /// DEFER-RAKI-W3-2, re-activating the dead `source` field of W3-7). Scanner-
    /// found claims (code comments, Cargo.toml descriptions) are `false`.
    from_manifest: bool,
}

#[derive(Debug, Clone)]
struct Span {
    file: PathBuf,
    line: usize,
}

/// Resolved owner ready for emission: `(handle, email)`.
#[derive(Debug, Clone)]
struct OwnerOut {
    handle: String,
    email: String,
}

// ----- stage 1: scanner -----

/// Allowlist of code-file extensions. Markdown/text intentionally excluded.
const CODE_EXTS: &[&str] = &[
    "rs", "py", "ts", "tsx", "js", "jsx", "go", "java", "kt", "swift", "c", "cpp", "cc", "h",
    "hpp", "toml", "sh", "lua", "sql",
];

const MANIFEST_BASENAMES: &[&str] = &["Cargo.toml", "pyproject.toml", "package.json"];

fn scan_files(files: &[(PathBuf, String)]) -> Vec<ClaimMatch> {
    let mut by_id: BTreeMap<String, ClaimMatch> = BTreeMap::new();
    for (path, content) in files {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let basename = path.file_name().and_then(|s| s.to_str()).unwrap_or("");

        let is_manifest = MANIFEST_BASENAMES.contains(&basename);
        let is_code = CODE_EXTS.contains(&ext.as_str());

        // Markdown and prose explicitly skipped (research §"Honest uncertainties" #6).
        // .md .txt .rst .adoc fall through here (not in allowlist).
        if !is_code && !is_manifest {
            continue;
        }

        if is_manifest {
            scan_manifest_description(path, content, &mut by_id);
            // Manifest files also scanned for comment-prefixed REQ-IDs (TOML
            // uses `#` comments which the comment-prefix scanner handles).
        }

        if is_code {
            scan_comments(path, content, &mut by_id);
        }
    }
    by_id.into_values().collect()
}

/// Scan a code file for REQ-IDs inside comment regions (see [`comment_region`]).
fn scan_comments(path: &Path, content: &str, by_id: &mut BTreeMap<String, ClaimMatch>) {
    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let Some(region) = comment_region(raw_line) else {
            continue;
        };
        for req_id in find_req_ids(region) {
            push_match(
                by_id,
                req_id,
                Span {
                    file: path.to_path_buf(),
                    line: line_no,
                },
            );
        }
    }
}

/// Scan Cargo.toml / pyproject.toml / package.json `description` values
/// (`description = "..."`, or `"description": "..."` for package.json).
fn scan_manifest_description(path: &Path, content: &str, by_id: &mut BTreeMap<String, ClaimMatch>) {
    let basename = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let pkg_name = parse_package_name(content, basename);
    let key_pat = if basename == "package.json" {
        "\"description\""
    } else {
        "description"
    };
    let sep = if basename == "package.json" { ':' } else { '=' };

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim_start();
        if !trimmed.starts_with(key_pat) {
            continue;
        }
        // Bare "description" must be the full key — guard against
        // `description_long` etc.
        let after_key = trimmed[key_pat.len()..].trim_start();
        let Some(value_part) = after_key.strip_prefix(sep) else {
            continue;
        };
        let Some(value) = extract_quoted(value_part) else {
            continue;
        };
        for req_id in find_req_ids(value) {
            let cm = push_match(
                by_id,
                req_id,
                Span {
                    file: path.to_path_buf(),
                    line: line_no,
                },
            );
            if cm.subject.is_none() {
                if let Some(name) = &pkg_name {
                    cm.subject = Some(sanitize_subject(name));
                }
            }
        }
    }
}

/// Parse the package name from Cargo.toml / pyproject.toml (`name = "..."`)
/// or package.json (`"name": "..."`). Returns the first hit.
fn parse_package_name(content: &str, basename: &str) -> Option<String> {
    let (key, sep) = if basename == "package.json" {
        ("\"name\"", ':')
    } else {
        ("name", '=')
    };
    for line in content.lines() {
        let t = line.trim_start();
        let Some(rest) = t.strip_prefix(key) else {
            continue;
        };
        let Some(after) = rest.trim_start().strip_prefix(sep) else {
            continue;
        };
        if let Some(v) = extract_quoted(after) {
            return Some(v.to_owned());
        }
    }
    None
}

/// First double-quoted substring out of `text` (leading WS tolerated).
fn extract_quoted(text: &str) -> Option<&str> {
    let text = text.trim_start();
    let rest = text.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(&rest[..end])
}

/// Add a span to claim `req_id`; create the entry if absent.
fn push_match(
    by_id: &mut BTreeMap<String, ClaimMatch>,
    req_id: String,
    span: Span,
) -> &mut ClaimMatch {
    by_id
        .entry(req_id.clone())
        .and_modify(|cm| cm.locations.push(span.clone()))
        .or_insert_with(|| ClaimMatch {
            id: req_id,
            locations: vec![span],
            subject: None,
            priority: None,
            owner: None,
            // Scanner-found (comments / manifest-file descriptions): non-authoritative.
            from_manifest: false,
        })
}

/// Comment region of a line: text after the first comment marker that is
/// either at line-start (after leading whitespace) or preceded by whitespace.
/// `None` if no qualifying marker is found.
///
/// Markers: `<!--`, `//!`, `//`, `/*`, `*` (block-doc only, line-start), `#`,
/// `--`. The whitespace-or-line-start precondition rejects `"//..."` inside
/// string literals and `https://...` (`/` preceded by `:`).
fn comment_region(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let n = bytes.len();
    let leading_ws_end = bytes
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t'))
        .unwrap_or(n);
    const MARKERS: &[&[u8]] = &[b"<!--", b"//!", b"//", b"/*", b"--", b"#", b"*"];
    let mut i = leading_ws_end;
    while i < n {
        for m in MARKERS {
            if i + m.len() <= n && &bytes[i..i + m.len()] == *m {
                let at_start = i == leading_ws_end;
                let preceded_by_ws = i > 0 && matches!(bytes[i - 1], b' ' | b'\t');
                if at_start || preceded_by_ws {
                    // `*` only valid at line-start (block-doc continuation).
                    if *m == b"*" && !at_start {
                        continue;
                    }
                    return Some(line[i + m.len()..].trim_start());
                }
            }
        }
        i += 1;
    }
    None
}

/// State-machine match of `REQ-[A-Z]{1,12}-[0-9]{1,9}` substrings. End
/// boundary must not be `[A-Za-z0-9_]` so `REQ-FOO-001A` does NOT match.
fn find_req_ids(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out: Vec<String> = Vec::new();
    let n = bytes.len();
    let mut i = 0usize;
    while i + 4 < n {
        if &bytes[i..i + 4] != b"REQ-" {
            i += 1;
            continue;
        }
        // URL-prefix guard: a `REQ-...` token immediately preceded by `/` is a
        // URL path segment (e.g. `https://tracker/REQ-AUTH-001`), not a code
        // reference to a requirement. Skip it so links don't fabricate claims.
        if i > 0 && bytes[i - 1] == b'/' {
            i += 1;
            continue;
        }
        let mut j = i + 4;
        let prod_start = j;
        while j < n && bytes[j].is_ascii_uppercase() {
            j += 1;
        }
        if !(1..=12).contains(&(j - prod_start)) || j >= n || bytes[j] != b'-' {
            i += 1;
            continue;
        }
        j += 1;
        let num_start = j;
        while j < n && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if !(1..=9).contains(&(j - num_start)) {
            i += 1;
            continue;
        }
        let boundary_ok = j >= n || !(bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_');
        if boundary_ok {
            if let Ok(id) = std::str::from_utf8(&bytes[i..j]) {
                out.push(id.to_owned());
            }
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

// ----- stage 2: subject inference -----

fn infer_subjects(claims: &mut [ClaimMatch], files: &[(PathBuf, String)]) {
    let mut content_by_path: BTreeMap<PathBuf, &str> = BTreeMap::new();
    for (p, c) in files {
        content_by_path.insert(p.clone(), c.as_str());
    }
    for cm in claims.iter_mut() {
        if cm.subject.is_some() {
            continue;
        }
        let Some(loc) = cm.locations.first() else {
            continue;
        };
        let Some(content) = content_by_path.get(&loc.file) else {
            cm.subject = file_stem_subject(&loc.file);
            continue;
        };
        cm.subject = infer_subject_at(content, loc.line, &loc.file);
    }
}

fn infer_subject_at(content: &str, line_no: usize, file: &Path) -> Option<String> {
    // 1. Walk up to 3 lines for a function declaration.
    let lines: Vec<&str> = content.lines().collect();
    if line_no == 0 || line_no > lines.len() {
        return file_stem_subject(file);
    }
    let crate_or_stem = crate_or_file_stem(file);
    let scan_start = line_no.saturating_sub(3).max(1);
    for back in (scan_start..=line_no).rev() {
        let raw = lines.get(back - 1)?;
        let t = raw.trim_start();
        if let Some(name) = parse_fn_name(t) {
            return Some(format!("{}.{}", sanitize_subject(&crate_or_stem), name));
        }
    }
    // 2. Crate-level doc detection: was this line itself a `//!` comment?
    if let Some(raw) = lines.get(line_no - 1) {
        if raw.trim_start().starts_with("//!") {
            return Some(sanitize_subject(&crate_or_stem));
        }
    }
    // 3. Fallback: file stem.
    file_stem_subject(file)
}

fn parse_fn_name(line: &str) -> Option<String> {
    const KEYWORDS: &[&str] = &[
        "pub async fn ",
        "async fn ",
        "pub fn ",
        "fn ",
        "def ",
        "function ",
        "func ",
    ];
    for kw in KEYWORDS {
        let Some(rest) = line.strip_prefix(kw) else {
            continue;
        };
        let end = rest
            .char_indices()
            .find(|(_, c)| *c == '(' || *c == '<' || c.is_whitespace())
            .map(|(i, _)| i)
            .unwrap_or(0);
        if end > 0 {
            return Some(rest[..end].to_owned());
        }
    }
    None
}

fn file_stem_subject(file: &Path) -> Option<String> {
    file.file_stem()
        .and_then(|s| s.to_str())
        .map(sanitize_subject)
}

/// Crate stem for `crates/<crate>/...` paths, else file stem.
fn crate_or_file_stem(file: &Path) -> String {
    let parts: Vec<&str> = file
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    for (i, p) in parts.iter().enumerate() {
        if *p == "crates" && i + 1 < parts.len() {
            return parts[i + 1].to_owned();
        }
    }
    file.file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_owned)
        .unwrap_or_else(|| "code".to_owned())
}

/// Make a string acceptable as a reqspec identifier: `-` → `_`.
fn sanitize_subject(s: &str) -> String {
    s.replace('-', "_")
}

// ----- stage 3: manifest parser -----

/// Returns `(manifest claims, owners globs, warnings)`.
fn parse_manifest(text: &str) -> (Vec<ClaimMatch>, Vec<(String, String)>, Vec<String>) {
    let mut claims: Vec<ClaimMatch> = Vec::new();
    let mut owners: Vec<(String, String)> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    enum Section {
        None,
        Claim,
        Owners,
    }
    let mut section = Section::None;
    // Track whether any recognized section header appeared, so we can surface
    // the same "no [[claim]]/[owners]" notice the coarse shim used to emit
    // (DEFER-RAKI-W4-1 parity).
    let mut saw_known_section = false;

    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[[claim]]" {
            claims.push(ClaimMatch {
                id: String::new(),
                locations: Vec::new(),
                subject: None,
                priority: None,
                owner: None,
                // Declared in requirements.lock ⇒ authoritative.
                from_manifest: true,
            });
            section = Section::Claim;
            saw_known_section = true;
            continue;
        }
        if line == "[owners]" {
            section = Section::Owners;
            saw_known_section = true;
            continue;
        }
        // Other `[section]` headers we don't recognise → reset and warn.
        if line.starts_with('[') {
            if !line.ends_with(']') || line.starts_with("[[") {
                warnings.push(format!(
                    "line {line_no}: malformed section header — skipped"
                ));
            }
            section = Section::None;
            continue;
        }

        let Some((key, val)) = parse_kv_line(line) else {
            warnings.push(format!("line {line_no}: malformed key=value — skipped"));
            continue;
        };

        match section {
            Section::None => {
                // top-level keys (schema, code_root) tolerated as no-ops.
                // anything else → warn.
                if !matches!(key, "schema" | "code_root") {
                    warnings.push(format!(
                        "line {line_no}: stray key {key:?} outside any section — ignored"
                    ));
                }
            }
            Section::Claim => {
                let Some(cm) = claims.last_mut() else {
                    warnings.push(format!("line {line_no}: claim key without section"));
                    continue;
                };
                match key {
                    "id" => cm.id = val.to_owned(),
                    "subject" => cm.subject = Some(sanitize_subject(val)),
                    "priority" => cm.priority = Some(val.to_owned()),
                    "owner" => {
                        cm.owner = Some(OwnerOut {
                            handle: val.to_owned(),
                            email: String::new(),
                        })
                    }
                    "locations" => {
                        for entry in parse_string_list(val) {
                            if let Some((p, l)) = entry.rsplit_once(':') {
                                if let Ok(line) = l.parse::<usize>() {
                                    cm.locations.push(Span {
                                        file: PathBuf::from(p),
                                        line,
                                    });
                                }
                            }
                        }
                    }
                    _ => { /* forward-compat: silently ignore unknown keys */ }
                }
            }
            Section::Owners => {
                owners.push((key.to_owned(), val.to_owned()));
            }
        }
    }

    // Drop manifest claims with empty id (malformed-recovery contract).
    claims.retain(|c| !c.id.is_empty());

    // Coarse parity notice: a manifest with no recognized section is almost
    // always a user error (wrong file, or `[[claim]]` mistyped).
    if !saw_known_section {
        warnings.push("contains no recognized [[claim]] or [owners] sections".to_owned());
    }

    (claims, owners, warnings)
}

/// Parse `key = "value"` / `key = value` / `"key" = "value"` (used by both
/// the manifest body and the `[owners]` section). Returns trimmed key + unquoted value.
fn parse_kv_line(line: &str) -> Option<(&str, &str)> {
    let (k, v) = line.split_once('=')?;
    let key = k.trim().trim_matches('"');
    let v = v.trim();
    let val = if let Some(rest) = v.strip_prefix('"') {
        &rest[..rest.find('"')?]
    } else {
        v.split_whitespace().next().unwrap_or("")
    };
    Some((key, val))
}

/// Parse `["a", "b", "c"]` into a Vec of unquoted strings (best-effort).
fn parse_string_list(text: &str) -> Vec<String> {
    let t = text.trim();
    let inner = t
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(t);
    let mut out: Vec<String> = Vec::new();
    let mut chars = inner.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() || c == ',' {
            chars.next();
            continue;
        }
        if c == '"' {
            chars.next();
            let mut buf = String::new();
            for ch in chars.by_ref() {
                if ch == '"' {
                    break;
                }
                buf.push(ch);
            }
            if !buf.is_empty() {
                out.push(buf);
            }
        } else {
            // Skip unrecognised tokens to next delimiter.
            while let Some(&ch) = chars.peek() {
                if ch == ',' || ch.is_whitespace() {
                    break;
                }
                chars.next();
            }
        }
    }
    out
}

// ----- merge -----

/// Manifest entries win on subject/priority/owner; scanner spans merge additively.
fn merge_claims(scanner: Vec<ClaimMatch>, manifest: Vec<ClaimMatch>) -> Vec<ClaimMatch> {
    let mut by_id: BTreeMap<String, ClaimMatch> = BTreeMap::new();
    for cm in scanner {
        by_id.insert(cm.id.clone(), cm);
    }
    for mc in manifest {
        match by_id.remove(&mc.id) {
            Some(mut existing) => {
                if mc.subject.is_some() {
                    existing.subject = mc.subject;
                }
                if mc.priority.is_some() {
                    existing.priority = mc.priority;
                }
                if mc.owner.is_some() {
                    existing.owner = mc.owner;
                }
                existing.locations.extend(mc.locations);
                // The manifest names this claim ⇒ promote it to authoritative
                // even though the scanner found it first (W3-2).
                existing.from_manifest = true;
                by_id.insert(existing.id.clone(), existing);
            }
            None => {
                by_id.insert(mc.id.clone(), mc);
            }
        }
    }
    by_id.into_values().collect()
}

// ----- stage 4: owner inference (4-layer stack) -----

fn resolve_owners(
    claims: &mut [ClaimMatch],
    manifest_owners: &[(String, String)],
    codeowners: Option<&str>,
    alignment: &BTreeMap<String, String>,
    git_blame: Option<&GitBlameFn>,
) {
    let codeowner_globs: Vec<(String, String)> =
        codeowners.map(parse_codeowners).unwrap_or_default();
    for cm in claims.iter_mut() {
        // Manifest-declared owner: just resolve email.
        if let Some(o) = cm.owner.as_mut() {
            o.email = resolve_email(&o.handle, alignment);
            continue;
        }
        // Layer 1: manifest [owners] glob. Layer 2: CODEOWNERS.
        let layered = match_glob_list(manifest_owners, &cm.locations)
            .or_else(|| match_glob_list(&codeowner_globs, &cm.locations));
        if let Some(handle) = layered {
            let email = resolve_email(&handle, alignment);
            cm.owner = Some(OwnerOut { handle, email });
            continue;
        }
        // Layer 3: git blame callback.
        if let Some(cb) = git_blame {
            if let Some(email) = best_blame_email(cb, &cm.locations) {
                let handle = email.split('@').next().unwrap_or("anonymous").to_owned();
                cm.owner = Some(OwnerOut { handle, email });
                continue;
            }
        }
        // Layer 4: anonymous sentinel.
        cm.owner = Some(OwnerOut {
            handle: "anonymous".to_owned(),
            email: "unknown@code-extracted.local".to_owned(),
        });
    }
}

fn resolve_email(handle: &str, alignment: &BTreeMap<String, String>) -> String {
    if let Some(email) = alignment.get(handle) {
        return email.clone();
    }
    let bare = handle.strip_prefix('@').unwrap_or(handle);
    format!("{bare}@local")
}

fn match_glob_list(globs: &[(String, String)], locations: &[Span]) -> Option<String> {
    // CODEOWNERS semantics: when several patterns match a path, the LAST one in
    // file order wins (later rules override earlier ones). `globs` is in file
    // order, so we scan it in REVERSE and return the first match found — which
    // is the last matching pattern in the file.
    let mut default_handle: Option<String> = None;
    for (pat, handle) in globs.iter().rev() {
        if pat == "_default" {
            // The synthetic catch-all fallback, used only if nothing else
            // matched. `get_or_insert_with` over the reversed sequence keeps the
            // last-declared `_default` (the override-most one), consistent with
            // last-match-wins.
            default_handle.get_or_insert_with(|| handle.clone());
            continue;
        }
        for loc in locations {
            if glob_match(pat, &loc.file.to_string_lossy()) {
                return Some(handle.clone());
            }
        }
    }
    default_handle
}

/// `**` = any chars incl. `/`; `*` = any chars except `/`; others literal.
fn glob_match(pat: &str, text: &str) -> bool {
    glob_match_bytes(pat.as_bytes(), text.as_bytes())
}

fn glob_match_bytes(pat: &[u8], text: &[u8]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;
    let mut double_star = false;
    while ti < text.len() {
        if pi < pat.len() {
            if pat[pi] == b'*' && pi + 1 < pat.len() && pat[pi + 1] == b'*' {
                star_pi = Some(pi);
                star_ti = ti;
                double_star = true;
                pi += 2;
                if pi < pat.len() && pat[pi] == b'/' {
                    pi += 1;
                }
                continue;
            }
            if pat[pi] == b'*' {
                star_pi = Some(pi);
                star_ti = ti;
                double_star = false;
                pi += 1;
                continue;
            }
            if pat[pi] == text[ti] {
                pi += 1;
                ti += 1;
                continue;
            }
        }
        let Some(spi) = star_pi else { return false };
        if double_star {
            star_ti += 1;
            ti = star_ti;
            pi = spi + 2;
            if pi < pat.len() && pat[pi] == b'/' {
                pi += 1;
            }
        } else {
            if text[star_ti] == b'/' {
                return false;
            }
            star_ti += 1;
            ti = star_ti;
            pi = spi + 1;
        }
    }
    while pi < pat.len() && pat[pi] == b'*' {
        pi += 1;
    }
    pi == pat.len()
}

fn parse_codeowners(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(pat) = parts.next() else { continue };
        let Some(handle) = parts.next() else { continue };
        // Canonicalise bare `*` to `**` (CODEOWNERS-style global match).
        let canon = if pat == "*" {
            "**".to_owned()
        } else {
            pat.to_owned()
        };
        out.push((canon, handle.to_owned()));
    }
    out
}

/// Most-attributed blame email across `locations`. Lex-ASC tie-break.
fn best_blame_email(cb: &GitBlameFn, locations: &[Span]) -> Option<String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for loc in locations {
        if let Some(email) = cb(&loc.file, loc.line) {
            *counts.entry(email).or_insert(0) += 1;
        }
    }
    counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|(e, _)| e)
}

/// Minimal `alignment.toml` parser: `[<handle>]` opens a block, then any
/// `email = "..."` line in that block populates the map.
fn parse_alignment(text: &str) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    let mut current: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            current = Some(rest.trim().to_owned());
            continue;
        }
        if let (Some(handle), Some((k, v))) = (current.as_ref(), parse_kv_line(line)) {
            if k == "email" {
                out.insert(handle.clone(), v.to_owned());
            }
        }
    }
    out
}

// ----- stage 6: version chain -----

fn compute_version(prior: Option<&SourceArtifact>, new_hash: &str) -> (u64, Option<ArtifactId>) {
    match prior {
        None => (1, None),
        Some(p) if p.content_hash == new_hash => (p.version, p.previous_version.clone()),
        Some(p) => (p.version + 1, Some(p.id.clone())),
    }
}

// ----- stage 7: reqspec emitter -----

fn emit(claims: &[ClaimMatch], code_root: &Path, content_hash: &str, version: u64) -> String {
    use std::fmt::Write as _;
    let module_name = derive_module_name(code_root);
    let code_root_str = code_root.to_string_lossy();
    let mut people: BTreeMap<String, String> = BTreeMap::new();
    for cm in claims {
        if let Some(o) = &cm.owner {
            people.entry(o.handle.clone()).or_insert(o.email.clone());
        }
    }
    let mut out = String::new();
    let _ = writeln!(out, "module {module_name}\n");
    for (handle, email) in &people {
        let _ = writeln!(out, "person {handle} {{\n  email = \"{email}\"\n}}\n");
    }
    out.push_str("priority P0 = 0\npriority P1 = 1\npriority P2 = 2\npriority P3 = 3\n\n");
    let _ = writeln!(
        out,
        "source code_root = code(\"{code_root_str}\") hash \"{content_hash}\" version {version}\n"
    );
    for cm in claims {
        let id_san = sanitize_id(&cm.id);
        let owner = cm
            .owner
            .as_ref()
            .map(|o| o.handle.as_str())
            .unwrap_or("anonymous");
        let priority = cm.priority.as_deref().unwrap_or("P3");
        let _ = writeln!(out, "code_contract requirement {id_san}");
        let _ = writeln!(out, "  owner {owner}");
        let _ = writeln!(out, "  priority {priority}");
        // design decision #3 (W3-2): manifest-authored claims are AUTHORITATIVE
        // and emit `status accepted`; scanner-found claims stay `proposed`. The
        // accepted code_contract claims survive `Claim::validate` because the
        // core validator now treats assertions as optional for CodeContract
        // claims (DEFER-RAKI-W3-2). `source code_root` supplies the mandatory
        // provenance + scope, so the round-trip parses clean.
        let status = if cm.from_manifest {
            "accepted"
        } else {
            "proposed"
        };
        let _ = writeln!(out, "  status {status}");
        out.push_str("  source code_root\n{\n");
        if let Some(subject) = &cm.subject {
            let _ = writeln!(out, "  subject {subject}");
        }
        out.push_str("}\n\n");
    }
    out
}

fn sanitize_id(req_id: &str) -> String {
    req_id.replace('-', "_")
}

/// `<basename>_code_extraction`; falls back to `code_extraction` when
/// basename is empty/`.`/`..`.
fn derive_module_name(code_root: &Path) -> String {
    let raw = code_root.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let cleaned = sanitize_subject(raw);
    let cleaned = cleaned.trim_matches('.');
    if cleaned.is_empty() {
        "code_extraction".to_owned()
    } else {
        format!("{cleaned}_code_extraction")
    }
}

// ===========================================================================
// DEC-RAKI-002 Level 1 — candidate-grade invariant detection (W1).
//
// `detect_invariant_candidates` walks an in-memory source snapshot and emits
// candidate `Invariant` nodes. It is *separate* from `extract()` — it reuses
// the same private scanning helpers (`comment_region`, `find_req_ids`,
// `parse_fn_name`, `CODE_EXTS`) but never mutates the REQ-RAKI-002 reqspec
// flow.
//
// Three detection paths, graded by confidence (DEC-RAKI-002 §Decision item 2):
//   - tag       (confidence 3): explicit `REQ-*` markers in comments.
//   - signature (confidence 2): exported Rust surface (`pub fn` / `pub async fn`).
//   - heuristic (confidence 1): language-agnostic keyword/path → seam/kind.
//
// Every candidate is `status: proposed` (item 4 — never asserted as proven),
// has a deterministic FNV-1a-derived id (item 5 — re-runs are idempotent), and
// records provenance in `upstream_ref` as `<relative-path>:<line>` (item 3 —
// no separate provenance field). Output is sorted by id; empty input yields an
// empty Vec.
// ===========================================================================

use hueraki_spec::{
    AdversarialCoverage, Enforcement, EnforcementMechanism, Invariant, InvariantDetection,
    InvariantKind, InvariantSeam, InvariantStatus,
};

/// Confidence assigned to each detection path. Tag is strongest; heuristic is
/// weakest (DEC-RAKI-002: confidence 0..=3).
const CONFIDENCE_TAG: u8 = 3;
const CONFIDENCE_SIGNATURE: u8 = 2;
/// Content-keyword heuristic hit: the file body contains a signal keyword.
/// Stronger than a path-only hit because it reflects actual code evidence.
const CONFIDENCE_HEURISTIC: u8 = 1;
/// Path-only heuristic hit: only the file-path name contained a keyword; no
/// content-keyword scan confirmed it. The weakest possible signal
/// (DEC-RAKI-002 DEFER-INV-L1-3).
const CONFIDENCE_HEURISTIC_PATH_ONLY: u8 = 0;

/// Detect candidate invariants from an in-memory walked source tree.
///
/// `files` is `(relative path, full text)` — the same shape the CLI walker
/// produces and that [`extract`] consumes. The function is pure: no disk I/O,
/// no `std::env`, no panics on adversarial input.
///
/// Returns candidate [`Invariant`] nodes (DEC-RAKI-002 Level 1):
/// - All carry `status = InvariantStatus::Proposed` (never `Implemented`).
/// - `id` is a deterministic `INV-CAND-<16-hex>` FNV-1a hash of
///   `upstream_ref + seam + kind + normalized-signal`, so re-running over the
///   same input produces byte-identical ids (idempotent / incremental upsert).
/// - `upstream_ref` is `<relative-path>:<line>` provenance.
/// - Output is sorted ascending by `id`. Empty input ⇒ empty `Vec`.
///
/// Detection is honest about reach: an untagged non-Rust upstream yields only
/// the weak heuristic path (few, low-confidence candidates), exactly as
/// DEC-RAKI-002 specifies. Zero candidates is valid success-with-warning.
pub fn detect_invariant_candidates(files: &[(PathBuf, String)]) -> Vec<Invariant> {
    let mut out: Vec<Invariant> = Vec::new();

    for (path, content) in files {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_code = CODE_EXTS.contains(&ext.as_str());
        let is_rust = ext == "rs";

        // --- tag path: REQ-* markers inside comment regions (any code file).
        if is_code {
            for (idx, raw_line) in content.lines().enumerate() {
                let line_no = idx + 1;
                let Some(region) = comment_region(raw_line) else {
                    continue;
                };
                for tag in find_req_ids(region) {
                    out.push(build_candidate(
                        path,
                        line_no,
                        InvariantDetection::Tag,
                        CONFIDENCE_TAG,
                        &tag,
                        &tag,
                    ));
                }
            }
        }

        // --- signature path: exported Rust surface (`pub fn` / `pub async fn`).
        if is_rust {
            for (idx, raw_line) in content.lines().enumerate() {
                let line_no = idx + 1;
                let trimmed = raw_line.trim_start();
                if let Some(name) = parse_pub_fn_name(trimmed) {
                    out.push(build_candidate(
                        path,
                        line_no,
                        InvariantDetection::Signature,
                        CONFIDENCE_SIGNATURE,
                        &name,
                        &name,
                    ));
                }
            }
        }

        // --- heuristic path: one conservative candidate per recognized file.
        // Strongest signal wins (path keyword > content keyword). Skips files
        // with no signal at all (zero candidates is valid).
        if is_code {
            if let Some(hint) = heuristic_hint(path, content) {
                out.push(build_heuristic_candidate(path, hint));
            }
        }
    }

    // Deterministic order + dedup by id (a tag and heuristic could collide on
    // id only if every hashed field matched, which the path-distinct signals
    // prevent; dedup is a belt-and-braces idempotency guard for re-runs).
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out.dedup_by(|a, b| a.id == b.id);
    out
}

/// `pub fn NAME` / `pub async fn NAME` / `pub(crate) fn NAME` → `NAME`.
/// Reuses the same name-slicing rule as [`parse_fn_name`] but gated on the
/// `pub` visibility marker (signature detection is exported-surface only).
fn parse_pub_fn_name(line: &str) -> Option<String> {
    if !line.starts_with("pub") {
        return None;
    }
    // Strip `pub` and optional `(...)` visibility scope, then defer to the
    // shared fn-name parser for `fn` / `async fn`.
    let after_pub = line.strip_prefix("pub")?;
    let after_scope = if let Some(rest) = after_pub.trim_start().strip_prefix('(') {
        // `pub(crate)` / `pub(super)` / `pub(in path)` — skip to matching `)`.
        rest.find(')').map(|i| &rest[i + 1..]).unwrap_or(rest)
    } else {
        after_pub
    };
    parse_fn_name(after_scope.trim_start())
}

/// A heuristic detection hint: the inferred `(seam, kind)` plus the matched
/// signal token (used for the deterministic id and the derived title).
struct HeuristicHint {
    seam: InvariantSeam,
    kind: InvariantKind,
    signal: String,
    line: usize,
    /// `true` when the match came from the file-path only (no content keyword
    /// scan confirmed the signal). Used to assign [`CONFIDENCE_HEURISTIC_PATH_ONLY`]
    /// vs [`CONFIDENCE_HEURISTIC`].
    path_only: bool,
}

/// Conservative language-agnostic mapping (DEC-RAKI-002 §Decision item 2).
/// Returns at most one hint per file, derived from the strongest signal:
/// path keywords are checked before content keywords. `None` when no keyword
/// matches — the DEC mandates zero candidates over fabricated nodes.
fn heuristic_hint(path: &Path, content: &str) -> Option<HeuristicHint> {
    let path_str = path.to_string_lossy().to_ascii_lowercase();

    // Kind keywords, checked in priority order. The first hit wins.
    const KIND_KEYWORDS: &[(&str, InvariantKind)] = &[
        ("validate", InvariantKind::Validation),
        ("sanitize", InvariantKind::Validation),
        ("check", InvariantKind::Validation),
        ("limit", InvariantKind::Bound),
        ("max", InvariantKind::Bound),
        ("bound", InvariantKind::Bound),
        ("cap", InvariantKind::Bound),
        ("charset", InvariantKind::Charset),
        ("utf8", InvariantKind::Charset),
        ("encoding", InvariantKind::Charset),
        ("ascii", InvariantKind::Charset),
        ("redact", InvariantKind::Redaction),
        ("secret", InvariantKind::Redaction),
        ("mask", InvariantKind::Redaction),
        ("log", InvariantKind::Observability),
        ("metric", InvariantKind::Observability),
        ("trace", InvariantKind::Observability),
        ("observ", InvariantKind::Observability),
    ];

    // Seam keywords by path (item 2 mapping). Auth tokens may also appear in
    // content; auth seam is checked against both path and content.
    const AUTH_KEYWORDS: &[&str] = &["auth", "token", "permission"];
    const SEAM_PATH_KEYWORDS: &[(&str, InvariantSeam)] = &[
        ("store", InvariantSeam::Storage),
        ("db", InvariantSeam::Storage),
        ("wire", InvariantSeam::Wire),
        ("proto", InvariantSeam::Wire),
        ("http", InvariantSeam::Wire),
        ("api", InvariantSeam::Wire),
        ("concurren", InvariantSeam::Concurrency),
        ("lock", InvariantSeam::Concurrency),
        ("mutex", InvariantSeam::Concurrency),
        ("async", InvariantSeam::Concurrency),
        ("model", InvariantSeam::Model),
        ("schema", InvariantSeam::Model),
        ("type", InvariantSeam::Model),
    ];

    // Find a matched signal token. Prefer a path-keyword hit over content.
    // Track whether the winning hit came from the path only so the caller can
    // assign the correct confidence tier (DEFER-INV-L1-3).
    let (signal, line, path_only): (String, usize, bool) = {
        // 1. Path keyword hit (line 1 — provenance points at the file).
        let path_hit = KIND_KEYWORDS
            .iter()
            .map(|(kw, _)| *kw)
            .chain(AUTH_KEYWORDS.iter().copied())
            .chain(SEAM_PATH_KEYWORDS.iter().map(|(kw, _)| *kw))
            .find(|kw| path_str.contains(*kw));
        match path_hit {
            Some(kw) => (kw.to_string(), 1, true),
            None => {
                // 2. Content keyword hit (first matching line).
                let mut found: Option<(String, usize)> = None;
                'outer: for (idx, raw) in content.lines().enumerate() {
                    let lower = raw.to_ascii_lowercase();
                    for (kw, _) in KIND_KEYWORDS {
                        if lower.contains(kw) {
                            found = Some(((*kw).to_string(), idx + 1));
                            break 'outer;
                        }
                    }
                    for kw in AUTH_KEYWORDS {
                        if lower.contains(kw) {
                            found = Some(((*kw).to_string(), idx + 1));
                            break 'outer;
                        }
                    }
                }
                let (s, l) = found?;
                (s, l, false)
            }
        }
    };

    // Resolve kind: keyword → kind mapping, default FeaturePresence.
    let kind = KIND_KEYWORDS
        .iter()
        .find(|(kw, _)| path_str.contains(*kw) || signal == *kw)
        .map(|(_, k)| *k)
        .unwrap_or(InvariantKind::FeaturePresence);

    // Resolve seam: auth keyword (path or signal) → Auth; else path seam map;
    // else Resource default (DEC-RAKI-002 suggested mapping).
    let seam = if AUTH_KEYWORDS
        .iter()
        .any(|kw| path_str.contains(kw) || signal == *kw)
    {
        InvariantSeam::Auth
    } else {
        SEAM_PATH_KEYWORDS
            .iter()
            .find(|(kw, _)| path_str.contains(*kw))
            .map(|(_, s)| *s)
            .unwrap_or(InvariantSeam::Resource)
    };

    Some(HeuristicHint {
        seam,
        kind,
        signal,
        line,
        path_only,
    })
}

/// Build a tag/signature candidate. `seam`/`kind` are inferred from the same
/// keyword machinery as the heuristic path so the typed graph is consistent;
/// `normalized_signal` feeds the deterministic id.
fn build_candidate(
    path: &Path,
    line: usize,
    detection: InvariantDetection,
    confidence: u8,
    title_signal: &str,
    normalized_signal: &str,
) -> Invariant {
    // Tag/signature candidates infer seam+kind heuristically from the path so
    // the typed node is populated; absent any keyword they default to
    // Resource / FeaturePresence.
    let path_str = path.to_string_lossy().to_ascii_lowercase();
    let (seam, kind) = infer_seam_kind_from_path(&path_str);
    let upstream_ref = format!("{}:{}", path.to_string_lossy(), line);
    let id = candidate_id(&upstream_ref, seam, kind, normalized_signal);
    let label = match detection {
        InvariantDetection::Tag => format!("tag {title_signal}"),
        InvariantDetection::Signature => format!("signature {title_signal}"),
        InvariantDetection::Heuristic => format!("heuristic {title_signal}"),
        InvariantDetection::Manual => format!("manual {title_signal}"),
    };
    Invariant {
        id,
        title: sanitize_title(&label),
        seam,
        kind,
        detection,
        confidence,
        upstream_ref,
        enforcement: Enforcement {
            // Placeholder: candidate ingestion proposes; a human attaches the
            // real enforcement mechanism + location during curation.
            mechanism: EnforcementMechanism::RuntimeCheck,
            location: None,
        },
        status: InvariantStatus::Proposed,
        adversarial_coverage: AdversarialCoverage::NotApplicable,
        defer_trigger: None,
        defer_by: None,
        // DEC-RAKI-003 D2: detected candidates carry NO promotion provenance;
        // it is captured only at `raki invariant promote` time.
        source_candidate_id: None,
        source_graph_hash: None,
        claim: None,
    }
}

/// Build a heuristic candidate from a resolved [`HeuristicHint`].
fn build_heuristic_candidate(path: &Path, hint: HeuristicHint) -> Invariant {
    let upstream_ref = format!("{}:{}", path.to_string_lossy(), hint.line);
    // normalized-signal for heuristic = "seam|kind" (stable across runs even
    // if title generation later changes — DEC-RAKI-002 item 5).
    let normalized = format!("{}|{}", hint.seam.as_str(), hint.kind.as_str());
    let id = candidate_id(&upstream_ref, hint.seam, hint.kind, &normalized);
    let label = format!(
        "heuristic {} {} ({})",
        hint.seam.as_str(),
        hint.kind.as_str(),
        hint.signal
    );
    Invariant {
        id,
        title: sanitize_title(&label),
        seam: hint.seam,
        kind: hint.kind,
        detection: InvariantDetection::Heuristic,
        confidence: if hint.path_only {
            CONFIDENCE_HEURISTIC_PATH_ONLY
        } else {
            CONFIDENCE_HEURISTIC
        },
        upstream_ref,
        enforcement: Enforcement {
            mechanism: EnforcementMechanism::RuntimeCheck,
            location: None,
        },
        status: InvariantStatus::Proposed,
        adversarial_coverage: AdversarialCoverage::NotApplicable,
        defer_trigger: None,
        defer_by: None,
        // DEC-RAKI-003 D2: detected candidates carry NO promotion provenance.
        source_candidate_id: None,
        source_graph_hash: None,
        claim: None,
    }
}

/// Path-only seam+kind inference shared by the tag/signature candidate
/// builder. Mirrors [`heuristic_hint`]'s mapping but without content scanning.
fn infer_seam_kind_from_path(path_str: &str) -> (InvariantSeam, InvariantKind) {
    let auth = ["auth", "token", "permission"]
        .iter()
        .any(|kw| path_str.contains(kw));
    let seam = if auth {
        InvariantSeam::Auth
    } else if ["store", "db"].iter().any(|kw| path_str.contains(kw)) {
        InvariantSeam::Storage
    } else if ["wire", "proto", "http", "api"]
        .iter()
        .any(|kw| path_str.contains(kw))
    {
        InvariantSeam::Wire
    } else if ["concurren", "lock", "mutex", "async"]
        .iter()
        .any(|kw| path_str.contains(kw))
    {
        InvariantSeam::Concurrency
    } else if ["model", "schema", "type"]
        .iter()
        .any(|kw| path_str.contains(kw))
    {
        InvariantSeam::Model
    } else {
        InvariantSeam::Resource
    };
    let kind = if ["validate", "sanitize", "check"]
        .iter()
        .any(|kw| path_str.contains(kw))
    {
        InvariantKind::Validation
    } else if ["limit", "max", "bound", "cap"]
        .iter()
        .any(|kw| path_str.contains(kw))
    {
        InvariantKind::Bound
    } else if ["charset", "utf8", "encoding", "ascii"]
        .iter()
        .any(|kw| path_str.contains(kw))
    {
        InvariantKind::Charset
    } else if ["redact", "secret", "mask"]
        .iter()
        .any(|kw| path_str.contains(kw))
    {
        InvariantKind::Redaction
    } else if ["log", "metric", "trace", "observ"]
        .iter()
        .any(|kw| path_str.contains(kw))
    {
        InvariantKind::Observability
    } else {
        InvariantKind::FeaturePresence
    };
    (seam, kind)
}

/// Deterministic candidate id (DEC-RAKI-002 item 5): a 64-bit FNV-1a hash of
/// `upstream_ref + seam + kind + normalized-signal`, formatted as
/// `INV-CAND-<16-hex>`. Same input ⇒ same id across runs (zero deps).
fn candidate_id(
    upstream_ref: &str,
    seam: InvariantSeam,
    kind: InvariantKind,
    normalized_signal: &str,
) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(PRIME);
        }
    };
    feed(upstream_ref.as_bytes());
    feed(b"\x1f"); // field separator — avoids ambiguity across concatenation.
    feed(seam.as_str().as_bytes());
    feed(b"\x1f");
    feed(kind.as_str().as_bytes());
    feed(b"\x1f");
    feed(normalized_signal.as_bytes());
    format!("INV-CAND-{h:016x}")
}

/// Make a derived label safe as a single-line title (no control chars, no
/// stray colons that would confuse the `key: value` block format).
fn sanitize_title(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' => ' ',
            ':' => '-',
            c if (c as u32) < 0x20 => ' ',
            c => c,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Serialize candidate invariants to a hand-rolled JSON document for
/// `graph.json` (DEC-RAKI-002 item 1). Zero deps — no serde.
///
/// Shape (deterministic key order; one object per [`Invariant`]):
/// ```json
/// {
///   "schema": 1,
///   "candidates": [
///     {
///       "id": "INV-CAND-<hex>",
///       "title": "...",
///       "seam": "wire",
///       "kind": "charset",
///       "detection": "tag",
///       "confidence": 3,
///       "upstream_ref": "path/to/file.rs:42",
///       "enforcement_mechanism": "runtime-check",
///       "enforcement_location": null,
///       "status": "proposed",
///       "adversarial_coverage": "not-applicable",
///       "defer_trigger": null
///     }
///   ]
/// }
/// ```
///
/// `enforcement_location` and `defer_trigger` are JSON `null` when absent.
/// String values are JSON-escaped. Empty input ⇒ `{"schema":1,"candidates":[]}`.
/// Candidates are emitted in the order given (the detector already sorts by
/// id, so callers get a stable document).
pub fn serialize_candidate_graph(candidates: &[Invariant]) -> String {
    let mut out = String::from("{\"schema\":1,\"candidates\":[");
    for (i, inv) in candidates.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('{');
        out.push_str(&json_kv_str("id", &inv.id));
        out.push(',');
        out.push_str(&json_kv_str("title", &inv.title));
        out.push(',');
        out.push_str(&json_kv_str("seam", inv.seam.as_str()));
        out.push(',');
        out.push_str(&json_kv_str("kind", inv.kind.as_str()));
        out.push(',');
        out.push_str(&json_kv_str("detection", inv.detection.as_str()));
        out.push(',');
        out.push_str(&format!("\"confidence\":{}", inv.confidence));
        out.push(',');
        out.push_str(&json_kv_str("upstream_ref", &inv.upstream_ref));
        out.push(',');
        out.push_str(&json_kv_str(
            "enforcement_mechanism",
            inv.enforcement.mechanism.as_str(),
        ));
        out.push(',');
        match &inv.enforcement.location {
            Some(loc) => out.push_str(&json_kv_str("enforcement_location", loc)),
            None => out.push_str("\"enforcement_location\":null"),
        }
        out.push(',');
        out.push_str(&json_kv_str("status", inv.status.as_str()));
        out.push(',');
        out.push_str(&json_kv_str(
            "adversarial_coverage",
            inv.adversarial_coverage.as_str(),
        ));
        out.push(',');
        match &inv.defer_trigger {
            Some(t) => out.push_str(&json_kv_str("defer_trigger", t)),
            None => out.push_str("\"defer_trigger\":null"),
        }
        out.push('}');
    }
    out.push_str("]}");
    out
}

/// `"key":"<escaped value>"`.
fn json_kv_str(key: &str, value: &str) -> String {
    format!("\"{}\":\"{}\"", json_escape(key), json_escape(value))
}

/// Escape a string for embedding inside JSON double quotes.
fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

// ============================================================================
// DEC-RAKI-008 ADR-1 — first-cut 3-way disposition classifier (walking skeleton)
//
// ⚠️  FIRST-CUT / LOW-TRUST. This is PLUMBING, not a trusted classifier. The
// guarded-rejection-edge separator (research heuristic C4a) is UNVALIDATED
// (C4b): the `?` operator, `TryFrom`, and `debug_assert` all defeat or
// over-trigger it, and there is NO labelled corpus yet (RISK-2 / RISK-7). Treat
// every emitted `disposition` + `disposition_confidence` as a provisional hint
// pending a labelled-corpus evaluation. Do NOT gate promotion / closure on it.
//
// ADDITIVE-ONLY. This classifier is a NEW, parallel emission path. The existing
// `detect_invariant_candidates` + `serialize_candidate_graph` are left
// byte-for-byte unchanged so `raki invariant promote` / `raki check --coverage` stay
// byte-identical. The disposition rides ALONGSIDE the candidate record (a
// `ClassifiedCandidate` wrapper), never inside `Invariant` — which the store
// serializes verbatim and must not gain fields.
// ============================================================================

/// First-cut 3-way disposition of a candidate invariant (DEC-RAKI-008 ADR-1),
/// on the two axes `implements_requirement` ⊥ `is_enforcement_span`:
/// - [`Disposition::Enforce`] — a fail-closed guard: the enclosing span
///   structurally holds the invariant via a rejecting control-flow edge over
///   the subject.
/// - [`Disposition::Implements`] — realizes a requirement but is NOT the guard
///   (constructor / getter / mapper / wiring).
/// - [`Disposition::Noise`] — test / fixture / config / generated / off-subject.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    Enforce,
    Implements,
    Noise,
}

impl Disposition {
    /// Stable kebab-case label used in the serialized `graph.json` form.
    pub fn as_str(self) -> &'static str {
        match self {
            Disposition::Enforce => "enforce",
            Disposition::Implements => "implements",
            Disposition::Noise => "noise",
        }
    }

    /// Inverse of [`Disposition::as_str`].
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "enforce" => Some(Disposition::Enforce),
            "implements" => Some(Disposition::Implements),
            "noise" => Some(Disposition::Noise),
            _ => None,
        }
    }
}

/// A candidate invariant plus its first-cut disposition (DEC-RAKI-008 ADR-1).
///
/// `invariant` is byte-for-byte the same record [`detect_invariant_candidates`]
/// emits; `disposition` + `disposition_confidence` are the ONLY additions. Not
/// `Eq` because `disposition_confidence` is `f32`.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedCandidate {
    pub invariant: Invariant,
    pub disposition: Disposition,
    /// Graded confidence in the disposition, `0.0..=1.0`. LOW-TRUST — see the
    /// module header. Higher when a rejecting edge dominates the enclosing span.
    pub disposition_confidence: f32,
}

/// First-cut disposition of a single candidate (DEC-RAKI-008 ADR-1). LOW-TRUST
/// walking-skeleton — see the module header. Evaluation order is
/// noise (cheap, path-first) → enforce (guarded-rejection-edge, C4a) →
/// implements (residual).
///
/// `line` is the 1-based line the candidate's `upstream_ref` points at; the
/// enclosing span is recovered AST-lite from `content`.
pub fn classify_disposition(path: &Path, content: &str, line: usize) -> (Disposition, f32) {
    let path_lower = path.to_string_lossy().to_ascii_lowercase();

    // 1. NOISE — path-based first (v2): non-Rust source / config / doc / data
    //    extensions and `*_test.rs` files, HARD-EXCLUDED before any reject scan.
    if is_noise_path(&path_lower) {
        return (Disposition::Noise, 0.90);
    }

    // v3 span-localization (adjacency fix): if the TAGGED line is not itself a
    // classifiable code line (doc-comment / attribute / type|struct|enum|trait|
    // impl|use declaration), do NOT classify that line — resolve to the nearest
    // fn body (a guard may live many lines below the doc comment that names it).
    let span = resolve_classification_span(content, line);

    // 2. NOISE — test span (v2): `#[test]` / `#[cfg(test)]` outside `tests/`.
    if is_test_span(&span) {
        return (Disposition::Noise, 0.85);
    }

    // 3. NOISE — doc/attribute-only span (no executable code).
    if is_doc_or_attr_only(&span) {
        return (Disposition::Noise, 0.60);
    }

    // 4. ENFORCE — v3: an explicit fail-CLOSED `Err`-reject over the subject that
    //    SURVIVES the over-fire filters (fail-open fallback, pure router/dispatch,
    //    read-only accessor/mapper, trivial shape-check constructor). v2 counted
    //    any `return Err/None/=>Err/=>None/bail!/ensure!` and hit 30% precision —
    //    a clean 3-judge corpus found 66% of those were really `implements`. See
    //    `is_enforcement_span`.
    let span_lower = span.to_ascii_lowercase();
    if is_enforcement_span(&span_lower, &path_lower) {
        // Confidence rises slightly with multiple independent Err-rejects, capped
        // LOW — subject-relevance is still only approximated (C4b).
        let edges = err_reject_edges(&span_lower).max(1);
        let conf = (0.65 + 0.05 * (edges.min(3) as f32)).min(0.80);
        return (Disposition::Enforce, conf);
    }

    // 5. IMPLEMENTS — residual: constructors, getters/mappers, routers, wiring,
    //    fail-open fallbacks, and type-level / match-exhaustiveness guarantees
    //    with no textual reject edge — all correctly stay HITL rather than being
    //    forced to enforce.
    (Disposition::Implements, 0.40)
}

/// DEC-RAKI-008 ADR-1 walking skeleton: run the existing candidate detector,
/// then attach a first-cut [`Disposition`] + graded confidence to each
/// candidate via the guarded-rejection-edge heuristic. ADDITIVE — the
/// underlying [`Invariant`] records are IDENTICAL to
/// [`detect_invariant_candidates`]; only the disposition rides alongside.
/// LOW-TRUST: the disposition is a provisional hint, not a gate.
pub fn detect_invariant_candidates_classified(
    files: &[(PathBuf, String)],
) -> Vec<ClassifiedCandidate> {
    let candidates = detect_invariant_candidates(files);
    let mut out = Vec::with_capacity(candidates.len());
    for inv in candidates {
        // Recover the enclosing span from the candidate's `upstream_ref` line —
        // the detector discards content, so re-find the originating file.
        let (path, line) = split_upstream_ref(&inv.upstream_ref);
        let content = files
            .iter()
            .find(|(p, _)| p.to_string_lossy() == path)
            .map(|(_, c)| c.as_str())
            .unwrap_or("");
        let (disposition, disposition_confidence) =
            classify_disposition(Path::new(&path), content, line);
        out.push(ClassifiedCandidate {
            invariant: inv,
            disposition,
            disposition_confidence,
        });
    }
    out
}

/// Serialize classified candidates to `graph.json` with the disposition
/// additions (DEC-RAKI-008 ADR-1). Every existing field is emitted BYTE-FOR-BYTE
/// as [`serialize_candidate_graph`] would (the legacy per-candidate object is
/// reused verbatim and the two new fields are spliced in before its closing
/// brace), then `disposition` + `disposition_confidence` are appended. Empty
/// input ⇒ `{"schema":1,"candidates":[]}` (identical to the legacy serializer).
pub fn serialize_candidate_graph_classified(candidates: &[ClassifiedCandidate]) -> String {
    let mut out = String::from("{\"schema\":1,\"candidates\":[");
    for (i, c) in candidates.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        // Reuse the legacy per-candidate object VERBATIM so every existing field
        // stays byte-identical (additive-only). Take the single-candidate legacy
        // document and splice the two new fields in before its closing brace.
        let legacy = serialize_candidate_graph(std::slice::from_ref(&c.invariant));
        let obj = legacy
            .strip_prefix("{\"schema\":1,\"candidates\":[")
            .and_then(|s| s.strip_suffix("]}"))
            .expect("legacy candidate-graph shape is stable");
        // `obj` == `{...}`; drop the trailing `}` and append the new fields.
        let inner = &obj[..obj.len() - 1];
        out.push_str(inner);
        out.push(',');
        out.push_str(&json_kv_str("disposition", c.disposition.as_str()));
        out.push_str(&format!(
            ",\"disposition_confidence\":{}",
            fmt_confidence(c.disposition_confidence)
        ));
        out.push('}');
    }
    out.push_str("]}");
    out
}

/// Path markers that make a candidate NON-load-bearing (test / fixture / config
/// / generated / non-Rust source). Segment-equality (not substring) avoids
/// false hits like `attestations/` or `myexamples`. `path_lower` must already
/// be lowercased.
///
/// v2 precision fix: hard-exclude non-Rust source, config, doc, and data
/// extensions BEFORE any reject-edge scan. The corpus run produced 212
/// frontend-TS false-positives (e.g. a `.ts` `if (!x) throw` read as a guard);
/// raki's enforcement model is Rust-only for now, so everything else is noise.
fn is_noise_path(path_lower: &str) -> bool {
    // Non-Rust source / config / doc / data extensions. `.d.ts` and `Cargo.toml`
    // are subsumed by `.ts` and `.toml` respectively.
    const NOISE_EXTS: &[&str] = &[
        ".ts", ".tsx", ".js", ".jsx", ".json", ".toml", ".md", ".yaml", ".yml",
    ];
    if NOISE_EXTS.iter().any(|e| path_lower.ends_with(e)) {
        return true;
    }
    // `*_test.rs` unit-test files (stricter test exclusion, v2).
    if path_lower.ends_with("_test.rs") {
        return true;
    }
    // Test / fixture / config / generated directory segments.
    const NOISE_SEGMENTS: &[&str] = &["tests", "benches", "examples", "generated"];
    path_lower
        .split('/')
        .any(|seg| NOISE_SEGMENTS.contains(&seg))
}

/// `true` when the enclosing span is test scaffolding — it carries a `#[test]`,
/// `#[cfg(test)]`, or `#[tokio::test]` attribute (stricter test exclusion, v2).
/// Relies on [`enclosing_span_text`] capturing the fn's leading attribute block.
fn is_test_span(span: &str) -> bool {
    span.contains("#[test]") || span.contains("#[cfg(test)]") || span.contains("#[tokio::test]")
}

/// `true` when every non-blank line of `span` is a comment / doc-comment /
/// attribute / bare brace — i.e. the span carries no executable code (so a
/// candidate anchored there is documentation/attribute noise, not a guard).
fn is_doc_or_attr_only(span: &str) -> bool {
    let mut saw_content = false;
    for raw in span.lines() {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        saw_content = true;
        let is_comment = t.starts_with("//"); // covers `//`, `///`, `//!`
        let is_attr = t.starts_with("#[") || t.starts_with("#!");
        let is_brace = t == "{" || t == "}" || t == "};";
        if !(is_comment || is_attr || is_brace) {
            return false;
        }
    }
    saw_content
}

/// Count EXPLICIT fail-CLOSED `Err`-reject edges in a LOWERCASED span
/// (DEC-RAKI-008 ADR-1 v3). Only an `Err`-style rejection counts: `return Err(`
/// / `=> Err(` (match-arm reject) / `bail!` / `ensure!` (domain-guard macros
/// that expand to a rejecting return; `anyhow::bail!` is caught by the `bail!`
/// substring). An `if <cond> { return Err(..) }` guard is caught by its
/// `return err(` body — no separate rule needed.
///
/// v3 DROPS `return None` / `=> None` (which v2 counted): a `None` early-return
/// is a fail-OPEN fallback / lookup-miss — execution is NOT blocked — so it is
/// not enforcement (largest v2 over-fire class; see [`is_enforcement_span`]).
///
/// DELIBERATELY EXCLUDED (v2 precision fix, retained): the `?` operator
/// (incidental propagation), `panic!` / `assert!` / `assert_eq!` / `assert_ne!`
/// / `debug_assert!` / `unreachable!` / `todo!` / `unimplemented!` (aborts /
/// scaffolding), `.unwrap()` / `.expect()` (unchecked access), and
/// `deny`/`reject`/`refuse`/`forbid` wording (lexical noise).
fn err_reject_edges(span_lower: &str) -> usize {
    const ERR_REJECTS: &[&str] = &["return err(", "=> err(", "bail!", "ensure!"];
    ERR_REJECTS
        .iter()
        .filter(|m| span_lower.contains(**m))
        .count()
}

/// Decide whether a span is a genuine fail-closed enforcement guard
/// (DEC-RAKI-008 ADR-1 v3). Requires an explicit `Err`-reject AND survival of
/// the over-fire filters a clean 3-judge corpus showed account for ~66% of v2's
/// `enforce` calls (true precision 30%):
///
/// 1. FAIL-OPEN — a "best-effort" / "never blocked" span whose error path does
///    not actually block execution → implements. (The `None`/`Ok` fallback case
///    is already excluded by requiring an `Err`-reject; comment markers catch
///    the rest.)
/// 2. READ-ONLY ACCESSOR / MAPPER — `to_*`/`as_*`/`into_*`/`get_*`, `&self -> &T`
///    getters, `from(` conversions → a value transform is not a guard.
/// 3. PURE ROUTER / DISPATCHER — a `dispatch`/`route`/`handle` fn whose `Err` is
///    an unknown-variant catch-all with no rejecting predicate over the subject
///    → the guard lives in the callee.
/// 4. TRIVIAL SHAPE-CHECK CONSTRUCTOR — `if s.is_empty() { return Err }` /
///    length-only checks in a `new`/`try_new`/`from_*` → implements. KEPT as
///    enforce: a validator over a SECURITY/DOMAIN-critical value (symbol/path/
///    span mentions validate|verify|sanitize|auth|permit|canonical|escape|sql|
///    shell|traversal|capability|…) even in a constructor, OR a guard predicate
///    that delegates to a real validator call.
///
/// Non-constructor / non-router fns with an explicit `Err`-reject stay enforce —
/// only the constructor/router classes require the domain/nontrivial gate.
///
/// STILL FIRST-CUT / LOW-TRUST: subject-relevance is approximated by span-local
/// text; a reject edge over an unrelated value in the same fn can still misfire.
fn is_enforcement_span(span_lower: &str, path_lower: &str) -> bool {
    if err_reject_edges(span_lower) == 0 {
        return false;
    }
    if is_fail_open_span(span_lower) {
        return false;
    }
    if is_accessor_span(span_lower) {
        return false;
    }
    // Constructor / router classes need a domain hint or a non-trivial validator
    // predicate to count as enforcement; otherwise they are plumbing.
    let gated = is_constructor_span(span_lower) || is_router_span(span_lower);
    !gated || is_domain_guard(span_lower, path_lower) || has_validator_predicate(span_lower)
}

/// FAIL-OPEN markers: comments stating the span deliberately does NOT block
/// execution on the error path (best-effort / warn-and-continue). Such a span is
/// not enforcement even if it constructs an `Err` somewhere.
fn is_fail_open_span(span_lower: &str) -> bool {
    const MARKERS: &[&str] = &[
        "never blocked",
        "never block",
        "best-effort",
        "best effort",
        "fail open",
        "fail-open",
        "warn and continue",
        "warn-and-continue",
        "do not block",
        "don't block",
        "non-blocking",
        "so dispatch is never",
    ];
    MARKERS.iter().any(|m| span_lower.contains(m))
}

/// Read-only accessor / mapper enclosing fn — a value transform, not a guard.
/// `try_from` / `try_into` are intentionally NOT accessors (they can validate).
///
/// Only the fn-name prefixes are checked: a pure `(&self) -> &T` getter returning
/// a borrowed field cannot carry an `Err`-reject, so it never reaches this
/// function (the `err_reject_edges == 0` short-circuit in [`is_enforcement_span`]
/// returns `implements` via the residual path first). A `get_`/`as_`/… accessor
/// that DOES build an `Err` (e.g. bounds-checked `get_slot(&self) -> Result<&T>`)
/// is what this filter demotes.
fn is_accessor_span(span_lower: &str) -> bool {
    const ACCESSOR_FN_PREFIXES: &[&str] = &["fn to_", "fn as_", "fn into_", "fn get_", "fn from("];
    ACCESSOR_FN_PREFIXES.iter().any(|p| span_lower.contains(p))
}

/// Constructor enclosing fn — `new`/`try_new`/`with_*`/`from_*`/`build`/
/// `default`, or a signature returning `Self` / `Result<Self`.
fn is_constructor_span(span_lower: &str) -> bool {
    const CTOR_FN: &[&str] = &[
        "fn new(",
        "fn try_new(",
        "fn with_",
        "fn from_",
        "fn build(",
        "fn default(",
    ];
    if CTOR_FN.iter().any(|p| span_lower.contains(p)) {
        return true;
    }
    span_lower.contains("-> self") || span_lower.contains("-> result<self")
}

/// Pure router / dispatcher enclosing fn — the `Err` is an unknown-variant
/// catch-all, not a rejecting predicate over the subject.
fn is_router_span(span_lower: &str) -> bool {
    const ROUTER_FN: &[&str] = &["fn dispatch", "fn route", "fn router", "fn handle"];
    ROUTER_FN.iter().any(|p| span_lower.contains(p))
}

/// Security / domain-critical guard: symbol/path/span mentions a value whose
/// validation is a real enforcement point (SQL/shell/path-traversal/auth/
/// capability/canonicalization/escaping/permission). Per DEC-RAKI-008 ADR-1 v3
/// point 4, such a validator stays `enforce` even with a trivial-looking
/// predicate or inside a constructor.
fn is_domain_guard(span_lower: &str, path_lower: &str) -> bool {
    const DOMAIN_KEYWORDS: &[&str] = &[
        "valid",
        "verify",
        "sanitize",
        "canonical",
        "escape",
        "traversal",
        "permit",
        "permission",
        "auth",
        "capability",
        "sql",
        "shell",
        "injection",
        "forbid",
        "denylist",
        "allowlist",
    ];
    DOMAIN_KEYWORDS
        .iter()
        .any(|k| span_lower.contains(k) || path_lower.contains(k))
}

/// The span's guard predicate delegates to a REAL validator (not a mere
/// shape/emptiness/length check) — e.g. `is_valid_*`, `verify`, `sanitize`,
/// `allowed`, `permitted`, `matches`, `regex`, `canonical`, `is_safe`,
/// `well_formed`. Used to keep constructor/router guards that call out to a
/// validator as `enforce`.
fn has_validator_predicate(span_lower: &str) -> bool {
    const VALIDATOR_TOKENS: &[&str] = &[
        "valid",
        "verify",
        "sanitize",
        "allowed",
        "permitted",
        "matches",
        "regex",
        "canonical",
        "is_safe",
        "well_formed",
    ];
    VALIDATOR_TOKENS.iter().any(|t| span_lower.contains(t))
}

/// v3 span-localization (adjacency fix). If the TAGGED line is not itself a
/// classifiable code line — a doc-comment (`///`/`//!`), an attribute, or a
/// `type`/`enum`/`struct`/`trait`/`impl`/`use`/`mod` declaration — do NOT
/// classify that line. Walk to the nearest fn: prefer the next fn signature
/// BELOW within a bounded window (the doc comment that NAMES a guard sits above
/// the fn that CONTAINS it), else fall back to the enclosing (upward) span.
/// A classifiable tagged line (fn signature or fn body) uses the plain
/// enclosing span unchanged.
fn resolve_classification_span(content: &str, line: usize) -> String {
    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() {
        return String::new();
    }
    let idx = line.saturating_sub(1).min(lines.len() - 1);
    let tagged = lines[idx].trim_start();

    if is_nonclassifiable_line(tagged) {
        const DOWN_LIMIT: usize = 40;
        let hi = (idx + DOWN_LIMIT).min(lines.len() - 1);
        for (j, l) in lines.iter().enumerate().take(hi + 1).skip(idx + 1) {
            if is_fn_signature(l.trim_start()) {
                return enclosing_span_text(content, j + 1); // 1-based
            }
        }
    }
    enclosing_span_text(content, line)
}

/// A line that should not itself be classified (doc / attribute / declaration):
/// the enforcement decision belongs to the fn it annotates, not the annotation.
/// A `fn` signature is always classifiable (returns `false`) even when prefixed
/// by visibility qualifiers.
fn is_nonclassifiable_line(trimmed: &str) -> bool {
    if is_fn_signature(trimmed) {
        return false;
    }
    if trimmed.is_empty() {
        return true;
    }
    // `//`, `///`, `//!` comments and `#[..]` / `#![..]` attributes.
    if trimmed.starts_with("//") || trimmed.starts_with("#[") || trimmed.starts_with("#!") {
        return true;
    }
    const DECL_PREFIXES: &[&str] = &[
        "type ",
        "enum ",
        "struct ",
        "trait ",
        "impl ",
        "impl<",
        "use ",
        "mod ",
        "pub type ",
        "pub enum ",
        "pub struct ",
        "pub trait ",
        "pub use ",
        "pub mod ",
    ];
    DECL_PREFIXES.iter().any(|p| trimmed.starts_with(p))
}

/// Extract the text of the code span enclosing `line` (1-based). Walking-skeleton
/// AST-lite: find the nearest `fn` signature at or above `line`, then take its
/// brace-balanced body; if none is found, fall back to a bounded ±WINDOW slice.
fn enclosing_span_text(content: &str, line: usize) -> String {
    const WINDOW: usize = 10;
    const UP_SCAN_LIMIT: usize = 60;
    const BODY_SCAN_LIMIT: usize = 400;

    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() {
        return String::new();
    }
    let idx = line.saturating_sub(1).min(lines.len() - 1);

    // 1. Walk up to the nearest `fn` signature line (bounded).
    let mut fn_start: Option<usize> = None;
    for i in (0..=idx).rev() {
        if is_fn_signature(lines[i].trim_start()) {
            fn_start = Some(i);
            break;
        }
        if idx - i > UP_SCAN_LIMIT {
            break;
        }
    }

    match fn_start {
        Some(start) => {
            // Include the fn's leading attribute block (e.g. `#[test]`,
            // `#[cfg(test)]`) so span-level test-attribute detection can see it.
            let mut real_start = start;
            while real_start > 0 {
                let prev = lines[real_start - 1].trim_start();
                if prev.starts_with("#[") || prev.starts_with("#!") {
                    real_start -= 1;
                } else {
                    break;
                }
            }
            // 2. Scan forward from the fn signature tracking brace depth to the
            //    matching close.
            let mut depth: i32 = 0;
            let mut seen_open = false;
            let mut end = start;
            for (j, l) in lines.iter().enumerate().skip(start) {
                for ch in l.chars() {
                    match ch {
                        '{' => {
                            depth += 1;
                            seen_open = true;
                        }
                        '}' => depth -= 1,
                        _ => {}
                    }
                }
                end = j;
                if seen_open && depth <= 0 {
                    break;
                }
                if j - start > BODY_SCAN_LIMIT {
                    break;
                }
            }
            lines[real_start..=end.min(lines.len() - 1)].join("\n")
        }
        None => {
            let lo = idx.saturating_sub(WINDOW);
            let hi = (idx + WINDOW).min(lines.len() - 1);
            lines[lo..=hi].join("\n")
        }
    }
}

/// `true` when `trimmed` looks like a Rust `fn` signature, tolerating leading
/// `pub` / `pub(crate)` / `async` / `const` / `unsafe` / `extern` qualifiers in
/// any order. Walking-skeleton — deliberately shallow.
fn is_fn_signature(trimmed: &str) -> bool {
    let mut rest = strip_fn_qualifiers(trimmed);
    // `pub(crate)` / `pub(super)` / `pub(in path)` visibility scope.
    if let Some(after) = rest.strip_prefix("pub(") {
        if let Some(i) = after.find(')') {
            rest = strip_fn_qualifiers(after[i + 1..].trim_start());
        }
    }
    rest.starts_with("fn ")
}

/// Strip leading `pub` / `async` / `const` / `unsafe` / `extern` word
/// qualifiers (in any order) from a signature line.
fn strip_fn_qualifiers(mut r: &str) -> &str {
    loop {
        let next = r
            .strip_prefix("pub ")
            .or_else(|| r.strip_prefix("async "))
            .or_else(|| r.strip_prefix("const "))
            .or_else(|| r.strip_prefix("unsafe "))
            .or_else(|| r.strip_prefix("extern "));
        match next {
            Some(s) => r = s.trim_start(),
            None => return r,
        }
    }
}

/// Split an `upstream_ref` of the form `path:line` into `(path, line)`. Falls
/// back to `(whole, 1)` when the tail is not a line number.
fn split_upstream_ref(upstream_ref: &str) -> (String, usize) {
    match upstream_ref.rsplit_once(':') {
        Some((p, l)) => match l.parse::<usize>() {
            Ok(n) => (p.to_string(), n),
            Err(_) => (upstream_ref.to_string(), 1),
        },
        None => (upstream_ref.to_string(), 1),
    }
}

/// Format a `0.0..=1.0` confidence as a stable 2-decimal JSON number (zero-dep,
/// deterministic across runs — no locale/precision drift).
fn fmt_confidence(c: f32) -> String {
    format!("{:.2}", c.clamp(0.0, 1.0))
}

// ----- tests -----

#[cfg(test)]
mod tests {
    use super::*;

    fn input_with(files: Vec<(PathBuf, String)>) -> ExtractInput<'static> {
        ExtractInput {
            code_root: Path::new("repo"),
            content_hash: "h0".into(),
            files,
            manifest: None,
            prior_artifact: None,
            codeowners: None,
            alignment_toml: None,
            git_blame: None,
        }
    }

    fn input_with_manifest(
        files: Vec<(PathBuf, String)>,
        manifest: &'static str,
    ) -> ExtractInput<'static> {
        ExtractInput {
            code_root: Path::new("repo"),
            content_hash: "h0".into(),
            files,
            manifest: Some(manifest),
            prior_artifact: None,
            codeowners: None,
            alignment_toml: None,
            git_blame: None,
        }
    }

    // ----- DEFER-RAKI-W4-1: manifest-warning parity -----
    //
    // `extract` returns `(String, Vec<String>)`; the warnings vector is the FULL
    // set of `parse_manifest` diagnostics, no longer silently discarded
    // (DEFER-RAKI-W3-1). The CLI surfaces them on stderr. These tests pin the
    // parity contract end-to-end through `extract`.

    #[test]
    fn extract_threads_no_warnings_when_manifest_absent() {
        let (_out, warnings) = extract(input_with(vec![(
            PathBuf::from("src/lib.rs"),
            "// REQ-FOO-001\n".to_owned(),
        )]));
        assert!(
            warnings.is_empty(),
            "no manifest ⇒ no warnings: {warnings:?}"
        );
    }

    #[test]
    fn extract_clean_manifest_emits_no_warnings() {
        let manifest = "[[claim]]\nid = \"REQ-X-001\"\n";
        let (_out, warnings) = extract(input_with_manifest(Vec::new(), manifest));
        assert!(
            warnings.is_empty(),
            "clean manifest ⇒ no warnings: {warnings:?}"
        );
    }

    #[test]
    fn extract_surfaces_malformed_kv_warning() {
        // A line with no `=` inside a manifest is a malformed key=value — the
        // diagnostic must reach the caller (previously discarded).
        let manifest = "garbage_no_equals_here\n[[claim]]\nid = \"REQ-Y-001\"\n";
        let (_out, warnings) = extract(input_with_manifest(Vec::new(), manifest));
        assert!(
            warnings.iter().any(|w| w.contains("malformed key=value")),
            "expected malformed-kv warning; got {warnings:?}"
        );
    }

    #[test]
    fn extract_surfaces_no_recognized_section_warning() {
        // A manifest with only top-level keys and no [[claim]]/[owners] section
        // gets the coarse no-section notice (parity with the old shim).
        let manifest = "schema = 1\ncode_root = \".\"\n";
        let (_out, warnings) = extract(input_with_manifest(Vec::new(), manifest));
        assert!(
            warnings.iter().any(|w| w.contains("no recognized")),
            "expected no-section warning; got {warnings:?}"
        );
    }

    #[test]
    fn parse_manifest_warning_classes_are_all_surfaced() {
        // Full parity audit: every warning branch parse_manifest can emit is
        // observable — malformed header, malformed key=value, stray key.
        let manifest = "[unclosed\n\
                        loose_key without equals\n\
                        stray = \"x\"\n\
                        [[claim]]\n\
                        id = \"REQ-Z-001\"\n";
        let (_claims, _owners, warnings) = parse_manifest(manifest);
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("malformed section header")),
            "missing malformed-header warning: {warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.contains("malformed key=value")),
            "missing malformed-kv warning: {warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.contains("stray key")),
            "missing stray-key warning: {warnings:?}"
        );
        // A claim section IS present here, so the no-section notice must NOT fire.
        assert!(
            !warnings.iter().any(|w| w.contains("no recognized")),
            "false no-section warning: {warnings:?}"
        );
    }

    // ----- W3-2 / DEFER-RAKI-W3-2: authoritative manifest claims -----

    #[test]
    fn manifest_claim_emits_status_accepted() {
        // A claim NAMED in requirements.lock is authoritative ⇒ `status accepted`.
        let manifest = "[[claim]]\nid = \"REQ-M-001\"\n";
        let (out, _warnings) = extract(input_with_manifest(Vec::new(), manifest));
        assert!(
            out.contains("code_contract requirement REQ_M_001"),
            "manifest claim missing: {out}"
        );
        assert!(
            out.contains("status accepted"),
            "manifest claim must be accepted: {out}"
        );
        assert!(
            !out.contains("status proposed"),
            "no scanner claim here, so nothing should be proposed: {out}"
        );
    }

    #[test]
    fn scanner_only_claim_stays_proposed() {
        // A claim found ONLY by the comment scanner is non-authoritative.
        let files = vec![(
            PathBuf::from("src/lib.rs"),
            "// REQ-S-001 — scanner only\n".to_owned(),
        )];
        let (out, _warnings) = extract(input_with(files));
        assert!(out.contains("code_contract requirement REQ_S_001"), "{out}");
        assert!(out.contains("status proposed"), "scanner ⇒ proposed: {out}");
        assert!(
            !out.contains("status accepted"),
            "scanner must not accept: {out}"
        );
    }

    #[test]
    fn manifest_promotes_scanner_found_claim_to_accepted() {
        // The scanner finds REQ-P-001 in a comment; the manifest ALSO names it.
        // The manifest is authoritative, so the merged claim emits `accepted`.
        let files = vec![(
            PathBuf::from("src/lib.rs"),
            "// REQ-P-001 — also in manifest\n".to_owned(),
        )];
        let manifest = "[[claim]]\nid = \"REQ-P-001\"\n";
        let (out, _warnings) = extract(input_with_manifest(files, manifest));
        assert!(out.contains("code_contract requirement REQ_P_001"), "{out}");
        assert!(
            out.contains("status accepted"),
            "manifest must promote the scanner claim to accepted: {out}"
        );
    }

    // ----- scanner -----

    #[test]
    fn scan_finds_req_id_in_doc_comment() {
        let files = vec![(
            PathBuf::from("crates/apex-detect/src/lib.rs"),
            "//! REQ-APEX-001 — walking skeleton\nfn x() {}\n".to_owned(),
        )];
        let (out, _warnings) = extract(input_with(files));
        assert!(
            out.contains("code_contract requirement REQ_APEX_001"),
            "out: {out}"
        );
    }

    #[test]
    fn scan_finds_req_id_in_inline_comment() {
        let files = vec![(
            PathBuf::from("src/lib.rs"),
            "let y = 1; // see REQ-FOO-002\n".to_owned(),
        )];
        let (out, _warnings) = extract(input_with(files));
        assert!(out.contains("REQ_FOO_002"), "out: {out}");
    }

    #[test]
    fn scan_finds_req_id_in_cargo_toml_description() {
        let files = vec![(
            PathBuf::from("Cargo.toml"),
            "[package]\nname = \"acme-detect\"\ndescription = \"thing (REQ-ACME-009)\"\n"
                .to_owned(),
        )];
        let (out, _warnings) = extract(input_with(files));
        assert!(out.contains("REQ_ACME_009"), "out: {out}");
        // subject inferred from package name (- → _).
        assert!(out.contains("subject acme_detect"), "out: {out}");
    }

    #[test]
    fn scan_skips_markdown_files() {
        let files = vec![(
            PathBuf::from("README.md"),
            "Refers to REQ-FOO-001 in prose\n".to_owned(),
        )];
        let (out, _warnings) = extract(input_with(files));
        assert!(!out.contains("REQ_FOO_001"), "out: {out}");
    }

    #[test]
    fn scan_ignores_req_id_in_string_literal_outside_comment() {
        let files = vec![(
            PathBuf::from("src/lib.rs"),
            "let x = \"REQ-FOO-001\";\n".to_owned(),
        )];
        let (out, _warnings) = extract(input_with(files));
        assert!(!out.contains("REQ_FOO_001"), "out: {out}");
    }

    #[test]
    fn scan_ignores_req_id_in_url() {
        // A REQ-id that is a URL path segment (immediately preceded by `/`,
        // e.g. `https://tracker/REQ-AUTH-001`) is a hyperlink, not a code
        // reference — it must not fabricate a claim.
        assert!(find_req_ids("https://tracker/REQ-AUTH-001").is_empty());
        // The same id NOT preceded by `/` is still a genuine reference.
        assert_eq!(
            find_req_ids("see REQ-AUTH-001"),
            vec!["REQ-AUTH-001".to_owned()]
        );
        // End-to-end: a URL in a comment yields no claim in the emitted spec.
        let files = vec![(
            PathBuf::from("src/lib.rs"),
            "// https://tracker/REQ-AUTH-001\n".to_owned(),
        )];
        let (out, _warnings) = extract(input_with(files));
        assert!(!out.contains("REQ_AUTH_001"), "out: {out}");
    }

    #[test]
    fn match_glob_list_last_pattern_wins() {
        // CODEOWNERS last-match-wins: a later, more specific rule overrides an
        // earlier catch-all.
        let globs = vec![
            ("**".to_owned(), "@all".to_owned()),
            ("src/**".to_owned(), "@core".to_owned()),
        ];
        let loc = vec![Span {
            file: PathBuf::from("src/lib.rs"),
            line: 1,
        }];
        assert_eq!(match_glob_list(&globs, &loc), Some("@core".to_owned()));
    }

    #[test]
    fn match_glob_list_later_catch_all_overrides_earlier_specific() {
        // Order matters: the LAST declared matching pattern wins even when it is
        // the broader one.
        let globs = vec![
            ("src/**".to_owned(), "@core".to_owned()),
            ("**".to_owned(), "@all".to_owned()),
        ];
        let loc = vec![Span {
            file: PathBuf::from("src/lib.rs"),
            line: 1,
        }];
        assert_eq!(match_glob_list(&globs, &loc), Some("@all".to_owned()));
    }

    #[test]
    fn scan_rejects_req_id_with_trailing_alnum() {
        // End-boundary check: REQ-FOO-001A must not match as REQ-FOO-001.
        let files = vec![(PathBuf::from("src/lib.rs"), "// REQ-FOO-001A\n".to_owned())];
        let (out, _warnings) = extract(input_with(files));
        assert!(!out.contains("REQ_FOO_001"), "out: {out}");
    }

    #[test]
    fn scan_multiple_refs_same_file_roundtrips() {
        let files = vec![(
            PathBuf::from("src/lib.rs"),
            "// REQ-A-1\n// REQ-B-2\n// REQ-C-3\n".to_owned(),
        )];
        let (out, _warnings) = extract(input_with(files));
        for id in ["REQ_A_1", "REQ_B_2", "REQ_C_3"] {
            assert!(out.contains(id), "missing {id} in:\n{out}");
        }
        let parsed = hueraki_spec::parse_reqspec(&out);
        assert!(parsed.is_ok(), "round-trip failed: {:?}", parsed.err());
    }

    #[test]
    fn scan_comment_prefix_normalisation_across_kinds() {
        // Same REQ-ID under //, #, -- prefixes → 1 claim, 3 source-spans.
        let files = vec![
            (PathBuf::from("a.rs"), "// REQ-X-1\n".to_owned()),
            (PathBuf::from("b.py"), "# REQ-X-1\n".to_owned()),
            (PathBuf::from("c.sql"), "-- REQ-X-1\n".to_owned()),
        ];
        let (out, _warnings) = extract(input_with(files));
        let occurrences = out.matches("REQ_X_1").count();
        // Once in the emitted code_contract header, plus any subject references.
        assert!(occurrences >= 1, "out: {out}");
        assert!(out.contains("code_contract requirement REQ_X_1"));
    }

    // ----- manifest -----

    #[test]
    fn manifest_parses_minimal_claim() {
        let manifest = r#"
[[claim]]
id = "REQ-X-001"
"#;
        let files: Vec<(PathBuf, String)> = vec![];
        let input = ExtractInput {
            code_root: Path::new("."),
            content_hash: "h".into(),
            files,
            manifest: Some(manifest),
            prior_artifact: None,
            codeowners: None,
            alignment_toml: None,
            git_blame: None,
        };
        let (out, _warnings) = extract(input);
        assert!(out.contains("REQ_X_001"), "out: {out}");
    }

    #[test]
    fn manifest_parses_owners_section() {
        let manifest = r#"
[[claim]]
id = "REQ-X-001"
locations = ["crates/apex-detect/src/lib.rs:42"]

[owners]
"crates/apex-detect/**" = "@alice"
"#;
        let input = ExtractInput {
            code_root: Path::new("."),
            content_hash: "h".into(),
            files: vec![],
            manifest: Some(manifest),
            prior_artifact: None,
            codeowners: None,
            alignment_toml: None,
            git_blame: None,
        };
        let (out, _warnings) = extract(input);
        assert!(out.contains("owner @alice"), "out: {out}");
        assert!(out.contains("person @alice"), "out: {out}");
    }

    #[test]
    fn manifest_warns_on_malformed_section_no_panic() {
        // Unterminated `[[claim` (no closing `]]`) — should not panic.
        let manifest = "[[claim\nid = \"REQ-X-001\"\n";
        let input = ExtractInput {
            code_root: Path::new("."),
            content_hash: "h".into(),
            files: vec![],
            manifest: Some(manifest),
            prior_artifact: None,
            codeowners: None,
            alignment_toml: None,
            git_blame: None,
        };
        let (out, _warnings) = extract(input);
        // The malformed line should NOT have produced a claim.
        assert!(!out.contains("REQ_X_001"), "out: {out}");
    }

    #[test]
    fn manifest_overrides_scanner_subject() {
        let files = vec![(
            PathBuf::from("src/lib.rs"),
            "// REQ-X-001 mentioned\nfn foo() {}\n".to_owned(),
        )];
        let manifest = r#"
[[claim]]
id = "REQ-X-001"
subject = "manifest_subject_wins"
"#;
        let input = ExtractInput {
            code_root: Path::new("."),
            content_hash: "h".into(),
            files,
            manifest: Some(manifest),
            prior_artifact: None,
            codeowners: None,
            alignment_toml: None,
            git_blame: None,
        };
        let (out, _warnings) = extract(input);
        assert!(out.contains("subject manifest_subject_wins"), "out: {out}");
    }

    // ----- owner stack -----

    #[test]
    fn owner_resolves_via_manifest_first() {
        // Manifest [owners] hits AND CODEOWNERS hits — manifest must win.
        let files = vec![(
            PathBuf::from("crates/apex-detect/src/lib.rs"),
            "// REQ-X-001\n".to_owned(),
        )];
        let manifest = r#"
[owners]
"crates/apex-detect/**" = "@manifest_owner"
"#;
        let codeowners = "crates/apex-detect/** @codeowners_owner\n";
        let input = ExtractInput {
            code_root: Path::new("."),
            content_hash: "h".into(),
            files,
            manifest: Some(manifest),
            prior_artifact: None,
            codeowners: Some(codeowners),
            alignment_toml: None,
            git_blame: None,
        };
        let (out, _warnings) = extract(input);
        assert!(
            out.contains("@manifest_owner"),
            "expected manifest owner; got:\n{out}"
        );
        assert!(
            !out.contains("@codeowners_owner"),
            "codeowners must not win; got:\n{out}"
        );
    }

    #[test]
    fn owner_resolves_via_codeowners_when_manifest_absent() {
        let files = vec![(
            PathBuf::from("crates/apex-detect/src/lib.rs"),
            "// REQ-X-002\n".to_owned(),
        )];
        let codeowners = "crates/apex-detect/** @just_codeowners\n";
        let input = ExtractInput {
            code_root: Path::new("."),
            content_hash: "h".into(),
            files,
            manifest: None,
            prior_artifact: None,
            codeowners: Some(codeowners),
            alignment_toml: None,
            git_blame: None,
        };
        let (out, _warnings) = extract(input);
        assert!(out.contains("@just_codeowners"), "out: {out}");
    }

    #[test]
    fn owner_resolves_via_git_blame_when_both_absent() {
        let files = vec![(PathBuf::from("src/lib.rs"), "// REQ-X-003\n".to_owned())];
        let stub = |_: &Path, _: usize| Some("blameauthor@example.com".to_owned());
        let cb: &dyn Fn(&Path, usize) -> Option<String> = &stub;
        let input = ExtractInput {
            code_root: Path::new("."),
            content_hash: "h".into(),
            files,
            manifest: None,
            prior_artifact: None,
            codeowners: None,
            alignment_toml: None,
            git_blame: Some(cb),
        };
        let (out, _warnings) = extract(input);
        assert!(
            out.contains("email = \"blameauthor@example.com\""),
            "out: {out}"
        );
        assert!(out.contains("owner blameauthor"), "out: {out}");
    }

    #[test]
    fn owner_falls_back_to_anonymous_when_all_absent() {
        let files = vec![(PathBuf::from("src/lib.rs"), "// REQ-X-004\n".to_owned())];
        let input = ExtractInput {
            code_root: Path::new("."),
            content_hash: "h".into(),
            files,
            manifest: None,
            prior_artifact: None,
            codeowners: None,
            alignment_toml: None,
            git_blame: None,
        };
        let (out, _warnings) = extract(input);
        assert!(out.contains("owner anonymous"), "out: {out}");
        assert!(
            out.contains("email = \"unknown@code-extracted.local\""),
            "out: {out}"
        );
    }

    #[test]
    fn owner_aggregates_git_blame_by_max_lines() {
        // 3 spans across files; blame returns A twice, B once → A wins.
        let files = vec![
            (PathBuf::from("a.rs"), "// REQ-AGG-1\n".to_owned()),
            (PathBuf::from("b.rs"), "// REQ-AGG-1\n".to_owned()),
            (PathBuf::from("c.rs"), "// REQ-AGG-1\n".to_owned()),
        ];
        let stub = |path: &Path, _: usize| {
            let name = path.to_string_lossy();
            if name.starts_with('c') {
                Some("solo@example.com".to_owned())
            } else {
                Some("majority@example.com".to_owned())
            }
        };
        let cb: &dyn Fn(&Path, usize) -> Option<String> = &stub;
        let input = ExtractInput {
            code_root: Path::new("."),
            content_hash: "h".into(),
            files,
            manifest: None,
            prior_artifact: None,
            codeowners: None,
            alignment_toml: None,
            git_blame: Some(cb),
        };
        let (out, _warnings) = extract(input);
        assert!(out.contains("majority@example.com"), "out: {out}");
        assert!(!out.contains("solo@example.com"), "out: {out}");
    }

    // ----- alignment.toml fallback -----

    #[test]
    fn owner_email_resolved_via_alignment_toml() {
        let files = vec![(
            PathBuf::from("crates/x/src/lib.rs"),
            "// REQ-AL-1\n".to_owned(),
        )];
        let codeowners = "crates/x/** @alice\n";
        let alignment = "[@alice]\nemail = \"alice@example.invalid\"\n";
        let input = ExtractInput {
            code_root: Path::new("."),
            content_hash: "h".into(),
            files,
            manifest: None,
            prior_artifact: None,
            codeowners: Some(codeowners),
            alignment_toml: Some(alignment),
            git_blame: None,
        };
        let (out, _warnings) = extract(input);
        assert!(
            out.contains("email = \"alice@example.invalid\""),
            "out: {out}"
        );
    }

    // ----- idempotency / versioning -----

    #[test]
    fn idempotent_same_input_byte_equal() {
        let files = vec![(PathBuf::from("src/lib.rs"), "// REQ-IDEM-1\n".to_owned())];
        let make = || ExtractInput {
            code_root: Path::new("repo"),
            content_hash: "samehash".into(),
            files: files.clone(),
            manifest: None,
            prior_artifact: None,
            codeowners: None,
            alignment_toml: None,
            git_blame: None,
        };
        let (a, _warnings) = extract(make());
        let (b, _warnings) = extract(make());
        assert_eq!(a, b, "extract must be deterministic");
        assert!(a.contains("version 1"), "first run should be v1; got:\n{a}");
    }

    #[test]
    fn version_bumps_when_prior_hash_differs() {
        let prior = SourceArtifact::new(
            ArtifactId::new("artifact_root_v2").unwrap(),
            hueraki_core::SourceOriginKind::Code,
            "repo",
            "oldhash",
        )
        .unwrap();
        let mut prior_v2 = prior;
        prior_v2.version = 2;
        let files = vec![(PathBuf::from("src/lib.rs"), "// REQ-VBUMP-1\n".to_owned())];
        let input = ExtractInput {
            code_root: Path::new("repo"),
            content_hash: "newhash".into(),
            files,
            manifest: None,
            prior_artifact: Some(&prior_v2),
            codeowners: None,
            alignment_toml: None,
            git_blame: None,
        };
        let (out, _warnings) = extract(input);
        assert!(out.contains("version 3"), "expected v3 bump; out:\n{out}");
    }

    // ----- emitter validity & round-trip -----

    #[test]
    fn empty_input_emits_valid_parseable_frame() {
        let input = ExtractInput {
            code_root: Path::new("repo"),
            content_hash: "h".into(),
            files: vec![],
            manifest: None,
            prior_artifact: None,
            codeowners: None,
            alignment_toml: None,
            git_blame: None,
        };
        let (out, _warnings) = extract(input);
        // Has the structural backbone.
        assert!(out.starts_with("module "), "out: {out}");
        assert!(out.contains("priority P0 = 0"));
        assert!(out.contains("source code_root = code(\"repo\")"));
        // No code_contracts.
        assert!(!out.contains("code_contract"));
        // Round-trip parses.
        let parsed = hueraki_spec::parse_reqspec(&out);
        assert!(
            parsed.is_ok(),
            "empty-frame round-trip failed: {:?}",
            parsed.err()
        );
    }

    #[test]
    fn manifest_override_roundtrips_through_parse_reqspec() {
        let files = vec![(
            PathBuf::from("src/lib.rs"),
            "// REQ-RT-1\nfn foo() {}\n".to_owned(),
        )];
        let manifest = r#"
[[claim]]
id = "REQ-RT-1"
subject = "manifest_override_subject"
"#;
        let input = ExtractInput {
            code_root: Path::new("repo"),
            content_hash: "h".into(),
            files,
            manifest: Some(manifest),
            prior_artifact: None,
            codeowners: None,
            alignment_toml: None,
            git_blame: None,
        };
        let (out, _warnings) = extract(input);
        let parsed = hueraki_spec::parse_reqspec(&out);
        assert!(
            parsed.is_ok(),
            "round-trip failed: {:?}\nspec:\n{out}",
            parsed.err()
        );
    }

    // ----- self-extraction smoke test -----

    #[test]
    fn self_extraction_emits_at_least_one_claim() {
        // Bootstrap test: extract from this crate's own Cargo.toml. The
        // description field contains "REQ-RAKI-002" (design decision #4).
        let cargo_toml = include_str!("../Cargo.toml");
        let input = ExtractInput {
            code_root: Path::new("hueraki-extract"),
            content_hash: "self".into(),
            files: vec![(PathBuf::from("Cargo.toml"), cargo_toml.to_owned())],
            manifest: None,
            prior_artifact: None,
            codeowners: None,
            alignment_toml: None,
            git_blame: None,
        };
        let (out, _warnings) = extract(input);
        assert!(
            out.contains("code_contract requirement REQ_RAKI_002"),
            "self-extraction missed REQ_RAKI_002; out:\n{out}"
        );
        let parsed = hueraki_spec::parse_reqspec(&out);
        assert!(
            parsed.is_ok(),
            "self-extraction output failed to parse: {:?}\nspec:\n{out}",
            parsed.err()
        );
    }

    // -----------------------------------------------------------------------
    // DEC-RAKI-002 Level 1 — candidate detection tests.
    // -----------------------------------------------------------------------

    #[test]
    fn detect_tag_candidate_from_req_inv_marker() {
        let files = vec![(
            PathBuf::from("src/auth/token.rs"),
            "// REQ-INV-001 token charset guard\nfn x() {}\n".to_owned(),
        )];
        let cands = detect_invariant_candidates(&files);
        let tag = cands
            .iter()
            .find(|c| c.detection == InvariantDetection::Tag)
            .expect("a tag candidate");
        assert_eq!(tag.confidence, 3);
        assert_eq!(tag.status, InvariantStatus::Proposed);
        assert_eq!(tag.upstream_ref, "src/auth/token.rs:1");
        assert!(tag.id.starts_with("INV-CAND-"), "id: {}", tag.id);
        // path contains "auth"/"token" → Auth seam.
        assert_eq!(tag.seam, InvariantSeam::Auth);
    }

    #[test]
    fn detect_tag_also_matches_bare_req_marker() {
        let files = vec![(
            PathBuf::from("pkg/handler.go"),
            "// implements REQ-FGA-042\n".to_owned(),
        )];
        let cands = detect_invariant_candidates(&files);
        assert!(
            cands.iter().any(|c| c.detection == InvariantDetection::Tag),
            "expected a tag candidate from REQ-FGA-042"
        );
    }

    #[test]
    fn detect_signature_candidate_from_pub_fn() {
        let files = vec![(
            PathBuf::from("src/lib.rs"),
            "pub fn validate_charset(s: &str) -> bool { true }\n".to_owned(),
        )];
        let cands = detect_invariant_candidates(&files);
        let sig = cands
            .iter()
            .find(|c| c.detection == InvariantDetection::Signature)
            .expect("a signature candidate");
        assert_eq!(sig.confidence, 2);
        assert_eq!(sig.status, InvariantStatus::Proposed);
        assert!(
            sig.title.contains("validate_charset"),
            "title: {}",
            sig.title
        );
    }

    #[test]
    fn detect_signature_handles_pub_crate_visibility() {
        let files = vec![(
            PathBuf::from("src/lib.rs"),
            "pub(crate) fn helper() {}\n".to_owned(),
        )];
        let cands = detect_invariant_candidates(&files);
        assert!(
            cands
                .iter()
                .any(|c| c.detection == InvariantDetection::Signature
                    && c.title.contains("helper")),
            "expected pub(crate) fn to be detected"
        );
    }

    #[test]
    fn detect_heuristic_candidate_from_path_keyword() {
        // No tags, no pub fn, not even Rust — only the weak heuristic path
        // fires, as DEC-RAKI-002 describes for an untagged upstream.
        // Path-only hit → confidence 0 (DEFER-INV-L1-3: "barely-a-signal" tier).
        let files = vec![(
            PathBuf::from("internal/store/db.go"),
            "func save() {}\n".to_owned(),
        )];
        let cands = detect_invariant_candidates(&files);
        assert_eq!(cands.len(), 1, "exactly one heuristic candidate");
        let h = &cands[0];
        assert_eq!(h.detection, InvariantDetection::Heuristic);
        assert_eq!(
            h.confidence, 0,
            "path-only heuristic hit must have confidence 0"
        );
        assert_eq!(h.status, InvariantStatus::Proposed);
        // path contains "store"/"db" → Storage seam.
        assert_eq!(h.seam, InvariantSeam::Storage);
    }

    #[test]
    fn heuristic_path_only_hit_confidence_is_zero() {
        // Explicit tier-0 test (DEFER-INV-L1-3): a file whose path carries a
        // keyword but whose content has no recognizable keyword yields
        // confidence 0. Distinct from confidence 1 (content hit).
        let files = vec![(
            PathBuf::from("auth/handler.go"),
            "package main\nfunc doStuff() {}\n".to_owned(),
        )];
        let cands = detect_invariant_candidates(&files);
        let h = cands
            .iter()
            .find(|c| c.detection == InvariantDetection::Heuristic)
            .expect("one heuristic candidate from path keyword 'auth'");
        assert_eq!(h.confidence, 0, "path-only → confidence 0");
        assert_eq!(h.seam, InvariantSeam::Auth);
    }

    #[test]
    fn heuristic_content_keyword_hit_confidence_is_one() {
        // Tier-1 preservation test (DEFER-INV-L1-3): a file with no path
        // keyword but a content keyword match yields confidence 1 (the
        // existing heuristic tier) — stronger than a path-only hit.
        let files = vec![(
            PathBuf::from("internal/handler.go"),
            "// validates user input\nfunc handler() {}\n".to_owned(),
        )];
        let cands = detect_invariant_candidates(&files);
        let h = cands
            .iter()
            .find(|c| c.detection == InvariantDetection::Heuristic)
            .expect("one heuristic candidate from content keyword 'validat'");
        assert_eq!(
            h.confidence, 1,
            "content-keyword heuristic hit must keep confidence 1"
        );
    }

    #[test]
    fn detect_heuristic_one_candidate_per_file_max() {
        // Many keywords in one file still yields a single heuristic node
        // (conservative; strongest signal only).
        let files = vec![(
            PathBuf::from("validate/limits.go"),
            "max\nlimit\nvalidate\ncheck\n".to_owned(),
        )];
        let cands = detect_invariant_candidates(&files);
        let heuristics = cands
            .iter()
            .filter(|c| c.detection == InvariantDetection::Heuristic)
            .count();
        assert_eq!(heuristics, 1, "at most one heuristic per file");
    }

    #[test]
    fn detect_no_signal_yields_empty() {
        // A recognized source file with nothing detectable ⇒ zero candidates
        // (success-with-warning, never fabricated nodes — DEC-RAKI-002 item 1).
        let files = vec![(
            PathBuf::from("src/foo.go"),
            "package foo\nfunc doThing() {}\n".to_owned(),
        )];
        let cands = detect_invariant_candidates(&files);
        assert!(cands.is_empty(), "no signal ⇒ no candidates; got {cands:?}");
    }

    #[test]
    fn detect_skips_markdown() {
        let files = vec![(
            PathBuf::from("README.md"),
            "// REQ-FOO-001 in markdown\nvalidate token\n".to_owned(),
        )];
        let cands = detect_invariant_candidates(&files);
        assert!(cands.is_empty(), "markdown is not scanned; got {cands:?}");
    }

    #[test]
    fn detect_ids_are_deterministic_across_runs() {
        let files = vec![
            (
                PathBuf::from("src/auth/token.rs"),
                "// REQ-INV-001\npub fn check_token() -> bool { true }\n".to_owned(),
            ),
            (
                PathBuf::from("internal/wire/proto.go"),
                "func encode() {}\n".to_owned(),
            ),
        ];
        let a = detect_invariant_candidates(&files);
        let b = detect_invariant_candidates(&files);
        assert_eq!(a.len(), b.len());
        let ids_a: Vec<&str> = a.iter().map(|c| c.id.as_str()).collect();
        let ids_b: Vec<&str> = b.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids_a, ids_b, "same input ⇒ identical ids");
        // And the full structs are byte-equal (idempotent re-run).
        assert_eq!(a, b);
    }

    #[test]
    fn detect_output_sorted_by_id() {
        let files = vec![(
            PathBuf::from("src/auth/token.rs"),
            "// REQ-INV-001\n// REQ-INV-002\npub fn validate() {}\n".to_owned(),
        )];
        let cands = detect_invariant_candidates(&files);
        let mut sorted = cands.clone();
        sorted.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(cands, sorted, "output must be sorted by id");
    }

    #[test]
    fn detect_candidate_block_round_trips_through_spec() {
        // Each emitted candidate must survive Invariant::to_block / parse.
        let files = vec![(
            PathBuf::from("src/auth/token.rs"),
            "// REQ-INV-009\npub fn limit_attempts() {}\n".to_owned(),
        )];
        let cands = detect_invariant_candidates(&files);
        assert!(!cands.is_empty());
        for c in &cands {
            let block = c.to_block();
            let parsed = hueraki_spec::Invariant::parse(&block)
                .unwrap_or_else(|e| panic!("round-trip failed for {}: {e}\n{block}", c.id));
            assert_eq!(&parsed, c);
        }
    }

    // -----------------------------------------------------------------------
    // DEC-RAKI-002 Level 1 — graph serializer tests.
    // -----------------------------------------------------------------------

    #[test]
    fn graph_empty_input_is_empty_candidates() {
        let json = serialize_candidate_graph(&[]);
        assert_eq!(json, "{\"schema\":1,\"candidates\":[]}");
    }

    #[test]
    fn graph_emits_all_fields() {
        let files = vec![(
            PathBuf::from("src/auth/token.rs"),
            "// REQ-INV-001\n".to_owned(),
        )];
        let cands = detect_invariant_candidates(&files);
        let json = serialize_candidate_graph(&cands);
        assert!(json.starts_with("{\"schema\":1,\"candidates\":["));
        assert!(json.contains("\"detection\":\"tag\""), "json: {json}");
        assert!(json.contains("\"confidence\":3"), "json: {json}");
        assert!(json.contains("\"status\":\"proposed\""), "json: {json}");
        assert!(json.contains("\"seam\":\"auth\""), "json: {json}");
        assert!(
            json.contains("\"enforcement_location\":null"),
            "json: {json}"
        );
        assert!(json.contains("\"defer_trigger\":null"), "json: {json}");
        assert!(
            json.contains("\"upstream_ref\":\"src/auth/token.rs:1\""),
            "json: {json}"
        );
    }

    #[test]
    fn graph_escapes_json_strings() {
        // Title carrying quote, backslash, newline, tab, control char must be
        // escaped — the serializer never produces broken JSON.
        let inv = Invariant {
            id: "INV-CAND-deadbeefdeadbeef".to_string(),
            title: "weird \"quote\" \\slash\n\ttab \u{0001}".to_string(),
            seam: InvariantSeam::Wire,
            kind: InvariantKind::Charset,
            detection: InvariantDetection::Heuristic,
            confidence: 1,
            upstream_ref: "a/b.rs:1".to_string(),
            enforcement: Enforcement {
                mechanism: EnforcementMechanism::RuntimeCheck,
                location: None,
            },
            status: InvariantStatus::Proposed,
            adversarial_coverage: AdversarialCoverage::NotApplicable,
            defer_trigger: None,
            defer_by: None,
            source_candidate_id: None,
            source_graph_hash: None,
            claim: None,
        };
        let json = serialize_candidate_graph(&[inv]);
        assert!(json.contains("\\\"quote\\\""), "json: {json}");
        assert!(json.contains("\\\\slash"), "json: {json}");
        assert!(json.contains("\\n\\ttab"), "json: {json}");
        assert!(json.contains("\\u0001"), "json: {json}");
        // No raw control chars leaked into the document.
        assert!(!json.contains('\n'), "no raw newline in json");
        assert!(!json.contains('\t'), "no raw tab in json");
    }

    #[test]
    fn detect_empty_input_yields_empty_vec() {
        let cands = detect_invariant_candidates(&[]);
        assert!(cands.is_empty());
        assert_eq!(
            serialize_candidate_graph(&cands),
            "{\"schema\":1,\"candidates\":[]}"
        );
    }

    // ----- DEC-RAKI-008 ADR-1: first-cut disposition classifier -----

    #[test]
    fn disposition_reject_edge_span_is_enforce() {
        // A fn whose span holds a rejecting control-flow edge over the subject.
        let content = "\
pub fn validate_token(tok: &str) -> Result<(), Error> {
    if tok.is_empty() {
        return Err(Error::Empty);
    }
    Ok(())
}
";
        // Line 3 is the `return Err(` guard; classify its enclosing fn span.
        let (disp, conf) = classify_disposition(Path::new("src/auth/token.rs"), content, 3);
        assert_eq!(disp, Disposition::Enforce, "content:\n{content}");
        assert!(
            (0.6..=0.8).contains(&conf),
            "enforce confidence should be high-but-capped, got {conf}"
        );
    }

    #[test]
    fn disposition_constructor_is_implements() {
        // A plain constructor: realizes a requirement but is NOT the guard.
        let content = "\
pub struct User { name: String }

impl User {
    pub fn new(name: String) -> Self {
        Self { name }
    }
}
";
        // Line 4 is `pub fn new(...) -> Self`.
        let (disp, conf) = classify_disposition(Path::new("src/model/user.rs"), content, 4);
        assert_eq!(disp, Disposition::Implements, "content:\n{content}");
        assert!(
            conf > 0.0 && conf <= 0.5,
            "implements is the low-confidence residual bucket, got {conf}"
        );
    }

    #[test]
    fn disposition_tests_path_is_noise() {
        // Even though the span contains `assert!` (a reject marker), the
        // `tests/` PATH dominates → noise (path-first ordering).
        let content = "\
#[test]
fn it_rejects_empty() {
    assert!(validate(\"\").is_err());
}
";
        let (disp, conf) =
            classify_disposition(Path::new("crates/foo/tests/token_test.rs"), content, 2);
        assert_eq!(disp, Disposition::Noise, "content:\n{content}");
        assert!(conf >= 0.8, "path-noise is high-confidence, got {conf}");
    }

    #[test]
    fn disposition_labels_roundtrip() {
        for d in [
            Disposition::Enforce,
            Disposition::Implements,
            Disposition::Noise,
        ] {
            assert_eq!(Disposition::parse(d.as_str()), Some(d));
        }
        assert_eq!(Disposition::parse("bogus"), None);
    }

    #[test]
    fn classified_serializer_splices_legacy_object_verbatim() {
        // A single candidate: prove the legacy per-candidate object is embedded
        // BYTE-FOR-BYTE and only `disposition` + `disposition_confidence` are
        // appended (additive-only guarantee).
        let files = vec![(
            PathBuf::from("src/auth/token.rs"),
            "pub fn issue() -> Token { Token::default() }\n".to_string(),
        )];
        let classified = detect_invariant_candidates_classified(&files);
        assert!(!classified.is_empty(), "expected at least one candidate");
        let one = classified[0].clone();

        // Legacy single-candidate object body (the `{...}` between the wrapper).
        let legacy = serialize_candidate_graph(std::slice::from_ref(&one.invariant));
        let legacy_obj = legacy
            .strip_prefix("{\"schema\":1,\"candidates\":[")
            .unwrap()
            .strip_suffix("]}")
            .unwrap();
        let obj_no_close = &legacy_obj[..legacy_obj.len() - 1];

        let classified_json = serialize_candidate_graph_classified(std::slice::from_ref(&one));
        assert!(
            classified_json.contains(obj_no_close),
            "legacy object must be spliced verbatim\nlegacy_obj: {legacy_obj}\nclassified: {classified_json}"
        );
        assert!(
            classified_json.contains("\"disposition\":\""),
            "json: {classified_json}"
        );
        assert!(
            classified_json.contains("\"disposition_confidence\":0."),
            "json: {classified_json}"
        );
        assert!(classified_json.ends_with("}]}"), "json: {classified_json}");
    }

    #[test]
    fn classified_pipeline_preserves_existing_fields_and_order() {
        // Round-trip: the classified detector produces the SAME underlying
        // Invariant records (same order) as the legacy detector, and the
        // classified graph.json carries every legacy field unchanged.
        let files = vec![(
            PathBuf::from("src/auth/token.rs"),
            "// REQ-AUTH-1 token guard\n\
             pub fn validate(tok: &str) -> Result<(), Error> {\n\
             if tok.is_empty() { return Err(Error::Empty); }\n\
             Ok(())\n\
             }\n"
            .to_string(),
        )];
        let legacy = detect_invariant_candidates(&files);
        let classified = detect_invariant_candidates_classified(&files);

        assert_eq!(legacy.len(), classified.len(), "candidate count unchanged");
        for (l, c) in legacy.iter().zip(classified.iter()) {
            assert_eq!(*l, c.invariant, "underlying Invariant must be unchanged");
        }

        let classified_json = serialize_candidate_graph_classified(&classified);
        for inv in &legacy {
            assert!(
                classified_json.contains(&format!("\"id\":\"{}\"", inv.id)),
                "id preserved: {classified_json}"
            );
            assert!(
                classified_json.contains(&format!("\"detection\":\"{}\"", inv.detection.as_str())),
                "detection preserved: {classified_json}"
            );
            assert!(
                classified_json.contains(&format!("\"seam\":\"{}\"", inv.seam.as_str())),
                "seam preserved: {classified_json}"
            );
            assert!(
                classified_json.contains(&format!("\"confidence\":{}", inv.confidence)),
                "confidence preserved: {classified_json}"
            );
        }
        assert!(
            classified_json.contains("\"disposition\":"),
            "json: {classified_json}"
        );
        assert!(
            classified_json.contains("\"disposition_confidence\":"),
            "json: {classified_json}"
        );

        // Empty-input parity with the legacy serializer.
        assert_eq!(
            serialize_candidate_graph_classified(&[]),
            "{\"schema\":1,\"candidates\":[]}"
        );
    }

    #[test]
    fn classified_output_is_deterministic_across_runs() {
        // Idempotency: same input ⇒ byte-identical classified graph.json (the
        // `raki port` byte-stability invariant, extended to the new fields).
        let files = vec![
            (
                PathBuf::from("src/store/db.rs"),
                "pub fn write(v: &[u8]) -> Result<(), E> { flush()?; Ok(()) }\n".to_string(),
            ),
            (
                PathBuf::from("src/model/user.rs"),
                "pub fn name(&self) -> &str { &self.name }\n".to_string(),
            ),
        ];
        let a =
            serialize_candidate_graph_classified(&detect_invariant_candidates_classified(&files));
        let b =
            serialize_candidate_graph_classified(&detect_invariant_candidates_classified(&files));
        assert_eq!(
            a, b,
            "classified graph.json must be byte-stable across reruns"
        );
    }

    #[test]
    fn disposition_question_mark_only_is_implements() {
        // v2 precision fix: a bare `?` error-propagation is incidental plumbing,
        // NOT a fail-closed guard → implements (was wrongly Enforce@0.50 in v1;
        // a major corpus false-positive source).
        let content = "\
pub fn load(path: &str) -> Result<Config, Error> {
    let raw = read_to_string(path)?;
    Ok(parse(&raw))
}
";
        let (disp, _c) = classify_disposition(Path::new("src/config/load.rs"), content, 2);
        assert_eq!(disp, Disposition::Implements, "content:\n{content}");
    }

    #[test]
    fn disposition_panic_and_assert_only_is_implements() {
        // v2: panic!/assert!/debug_assert! are invariant-aborts / test
        // scaffolding, NOT domain rejection over the subject → implements
        // (the single largest v1 false-positive class).
        let content = "\
pub fn dimensions(&self) -> (u32, u32) {
    assert!(self.w > 0);
    debug_assert!(self.h > 0);
    if self.w == 0 { panic!(\"zero width\"); }
    (self.w, self.h)
}
";
        let (disp, _c) = classify_disposition(Path::new("src/model/img.rs"), content, 1);
        assert_eq!(disp, Disposition::Implements, "content:\n{content}");
    }

    #[test]
    fn disposition_unwrap_expect_only_is_implements() {
        // v2: .unwrap()/.expect() are unchecked access, not a domain guard →
        // implements.
        let content = "\
pub fn first_key(map: &Map) -> String {
    map.keys().next().expect(\"non-empty\").clone()
}
";
        let (disp, _c) = classify_disposition(Path::new("src/store/keys.rs"), content, 1);
        assert_eq!(disp, Disposition::Implements, "content:\n{content}");
    }

    #[test]
    fn disposition_if_guard_return_err_over_subject_is_enforce() {
        // A REAL fail-closed guard: reject the subject via an explicit return.
        // This is the enforce signal v2 keeps (`if <cond> { return Err }`).
        let content = "\
pub fn charge(amount: i64) -> Result<Receipt, Error> {
    if amount <= 0 {
        return Err(Error::NonPositiveAmount);
    }
    Ok(Receipt::new(amount))
}
";
        let (disp, conf) = classify_disposition(Path::new("src/wire/pay.rs"), content, 3);
        assert_eq!(disp, Disposition::Enforce, "content:\n{content}");
        assert!(
            conf >= 0.6,
            "explicit reject-return is high-confidence, got {conf}"
        );
    }

    #[test]
    fn disposition_err_reject_forms_in_plain_fn_are_enforce() {
        // Lock the v3 Err-reject whitelist for NON-constructor/NON-router fns:
        // `=> Err(` (match-arm reject), `bail!`, `ensure!`. Dropping any entry
        // from ERR_REJECTS fails this (mutation resistance).
        let cases: &[(&str, &str, usize)] = &[
            (
                "arm-err",
                "pub fn parse(k: u8) -> Result<Kind, Error> {\n\
                 match k {\n\
                 1 => Ok(Kind::A),\n\
                 _ => Err(Error::Unknown),\n\
                 }\n\
                 }\n",
                4,
            ),
            (
                "bail",
                "pub fn charge_or_bail(amount: i64) -> Result<(), Error> {\n\
                 if amount < 0 { bail!(\"negative\"); }\n\
                 Ok(())\n\
                 }\n",
                2,
            ),
            (
                "ensure",
                "pub fn enforce_ceiling(n: usize) -> Result<(), Error> {\n\
                 ensure!(n < 1000, \"over ceiling\");\n\
                 Ok(())\n\
                 }\n",
                2,
            ),
        ];
        for (label, content, line) in cases {
            let (disp, _c) = classify_disposition(Path::new("src/wire/x.rs"), content, *line);
            assert_eq!(
                disp,
                Disposition::Enforce,
                "{label} should enforce:\n{content}"
            );
        }
    }

    // ----- v3 over-fire reclassification (enforce -> implements) locks -----

    #[test]
    fn disposition_fail_open_none_fallback_is_implements() {
        // v3 rule 1: a reject path that returns `None` as a FALLBACK is
        // fail-OPEN — execution is never blocked → NOT enforce (was Enforce in
        // v2; the single largest over-fire class).
        let content = "\
pub fn find(id: u32) -> Option<Row> {
    if id == 0 {
        return None;
    }
    Some(Row::load(id))
}
";
        let (disp, _c) = classify_disposition(Path::new("src/store/find.rs"), content, 3);
        assert_eq!(disp, Disposition::Implements, "content:\n{content}");
    }

    #[test]
    fn disposition_fail_open_comment_is_implements() {
        // v3 rule 1: an explicit best-effort / "never blocked" comment marks the
        // span fail-open even when it constructs an Err → implements.
        let content = "\
pub fn maybe_check(u: &User) -> Result<(), Error> {
    // best-effort: warn and continue so dispatch is never blocked
    if !u.ok { return Err(Error::Soft); }
    Ok(())
}
";
        let (disp, _c) = classify_disposition(Path::new("src/wire/soft.rs"), content, 3);
        assert_eq!(disp, Disposition::Implements, "content:\n{content}");
    }

    #[test]
    fn disposition_router_dispatch_arm_is_implements() {
        // v3 rule 2: a pure router/dispatcher whose only Err is an unknown-variant
        // catch-all (guard lives in the callee) → implements, even though tokens
        // like "delete"/"gate" appear in the arms.
        let content = "\
pub fn dispatch(cmd: Cmd, body: Body) -> Result<Resp, Error> {
    match cmd {
        Cmd::Delete => handle_delete(body),
        Cmd::Gate => handle_gate(body),
        _ => Err(Error::UnknownCmd),
    }
}
";
        let (disp, _c) = classify_disposition(Path::new("src/wire/router.rs"), content, 3);
        assert_eq!(disp, Disposition::Implements, "content:\n{content}");
    }

    #[test]
    fn disposition_accessor_with_err_is_implements() {
        // v3 rule 3 (mutation-resistant): a `get_` accessor that DOES build an
        // Err (bounds check) is still a read path, not a guard → implements.
        // Removing is_accessor_span's prefix list flips this to enforce, so this
        // pins the accessor demotion (unlike a no-Err getter, which would reach
        // implements via the residual path without touching is_accessor_span).
        let content = "\
impl Slots {
    pub fn get_slot(&self, i: usize) -> Result<&Slot, Error> {
        if i >= self.slots.len() {
            return Err(Error::Oob);
        }
        Ok(&self.slots[i])
    }
}
";
        let (disp, _c) = classify_disposition(Path::new("src/model/slots.rs"), content, 3);
        assert_eq!(disp, Disposition::Implements, "content:\n{content}");
    }

    #[test]
    fn disposition_getter_without_reject_is_implements() {
        // A plain `&self -> &T` getter has no Err-reject → implements via the
        // residual path (documents the common getter case).
        let content = "\
impl User {
    pub fn name(&self) -> &str {
        &self.name
    }
}
";
        let (disp, _c) = classify_disposition(Path::new("src/model/user.rs"), content, 2);
        assert_eq!(disp, Disposition::Implements, "content:\n{content}");
    }

    #[test]
    fn disposition_struct_decl_line_resolves_to_guarded_fn_below() {
        // v3 rule 5 (DECL_PREFIXES branch): a tagged `struct` declaration line
        // resolves DOWN to the nearest fn body. The guard sits > WINDOW (10)
        // lines below the decl, so ONLY the decl-prefix down-walk (not the
        // ±window fallback) can reach it — removing DECL_PREFIXES flips this to
        // implements (mutation resistance).
        let mut content = String::from("pub struct PathGuard;\n");
        content.push_str("impl PathGuard {\n");
        for _ in 0..14 {
            content.push_str("    // doc filler line\n");
        }
        content.push_str("    pub fn verify(p: &str) -> Result<(), Error> {\n");
        content.push_str("        if p.contains(\"..\") { return Err(Error::Traversal); }\n");
        content.push_str("        Ok(())\n");
        content.push_str("    }\n");
        content.push_str("}\n");
        // Tag line 1 — `pub struct PathGuard;` (a decl, not a fn).
        let (disp, _c) = classify_disposition(Path::new("src/wire/pg.rs"), &content, 1);
        assert_eq!(disp, Disposition::Enforce, "content:\n{content}");
    }

    #[test]
    fn disposition_domain_path_constructor_is_enforce_without_validator_token() {
        // Isolates is_domain_guard: a trivial `is_empty` shape check in a
        // constructor, BUT the path carries `sql` → domain guard keeps enforce
        // even with no validator token. Removing is_domain_guard flips it to
        // implements.
        let content = "\
impl Ident {
    pub fn new(s: String) -> Result<Self, Error> {
        if s.is_empty() {
            return Err(Error::Empty);
        }
        Ok(Ident(s))
    }
}
";
        let (disp, _c) = classify_disposition(Path::new("src/store/sql/ident.rs"), content, 3);
        assert_eq!(disp, Disposition::Enforce, "content:\n{content}");
    }

    #[test]
    fn disposition_validator_predicate_constructor_is_enforce_without_domain_token() {
        // Isolates has_validator_predicate: the guard delegates to `well_formed`
        // (a VALIDATOR token that is NOT a DOMAIN keyword) with a neutral
        // path/subject → enforce. Removing has_validator_predicate flips it to
        // implements.
        let content = "\
impl Code {
    pub fn new(s: String) -> Result<Self, Error> {
        if !well_formed(&s) {
            return Err(Error::Bad);
        }
        Ok(Code(s))
    }
}
";
        let (disp, _c) = classify_disposition(Path::new("src/model/code.rs"), content, 3);
        assert_eq!(disp, Disposition::Enforce, "content:\n{content}");
    }

    #[test]
    fn disposition_match_arm_none_is_implements() {
        // v3: `=> None` (like `return None`) is a fail-open lookup-miss, not a
        // reject edge → implements. `fn resolve` is neither accessor nor router,
        // so re-adding `=> none` to ERR_REJECTS would flip this to enforce.
        let content = "\
pub fn resolve(&self, k: &str) -> Option<&V> {
    match self.map.get(k) {
        Some(v) => Some(v),
        _ => None,
    }
}
";
        let (disp, _c) = classify_disposition(Path::new("src/store/m.rs"), content, 4);
        assert_eq!(disp, Disposition::Implements, "content:\n{content}");
    }

    #[test]
    fn disposition_mapper_with_err_is_implements() {
        // v3 rule 3: a `to_*` value transform that happens to build an Err is a
        // mapper, not a guard → implements (accessor filter fires before the
        // Err-reject check).
        let content = "\
pub fn to_dto(&self) -> Result<Dto, Error> {
    Ok(Dto { id: self.id, name: self.name.clone() })
}
";
        // Force an Err token in the span to prove the accessor filter dominates.
        let content2 = "\
pub fn to_wire(&self) -> Result<Wire, Error> {
    if self.raw.is_empty() { return Err(Error::Empty); }
    Ok(Wire::from(self))
}
";
        for c in [content, content2] {
            let (disp, _c) = classify_disposition(Path::new("src/model/map.rs"), c, 1);
            assert_eq!(
                disp,
                Disposition::Implements,
                "mapper should be implements:\n{c}"
            );
        }
    }

    #[test]
    fn disposition_trivial_shape_check_constructor_is_implements() {
        // v3 rule 4: a length/emptiness shape check in a constructor is plumbing,
        // not enforcement (no security/domain subject) → implements.
        let content = "\
impl Name {
    pub fn new(s: String) -> Result<Self, Error> {
        if s.is_empty() {
            return Err(Error::Empty);
        }
        Ok(Name(s))
    }
}
";
        let (disp, _c) = classify_disposition(Path::new("src/model/name.rs"), content, 3);
        assert_eq!(disp, Disposition::Implements, "content:\n{content}");
    }

    #[test]
    fn disposition_security_validator_constructor_is_enforce() {
        // v3 rule 4 (KEEP): a validator over a SECURITY-critical value (an
        // identifier that flows into SQL) stays enforce even inside a constructor
        // and even though the outer `if` looks like a simple negation — because
        // the predicate delegates to a real validator and the subject is domain.
        let content = "\
impl TableName {
    pub fn try_new(id: String) -> Result<Self, Error> {
        if !is_valid_identifier(&id) {
            return Err(Error::SqlInjection);
        }
        Ok(TableName(id))
    }
}
";
        let (disp, conf) = classify_disposition(Path::new("src/store/sql.rs"), content, 3);
        assert_eq!(disp, Disposition::Enforce, "content:\n{content}");
        assert!(conf >= 0.6, "domain validator is a real guard, got {conf}");
    }

    #[test]
    fn disposition_doc_comment_resolves_to_guarded_fn_below() {
        // v3 rule 5 (span-localization): the tagged line is a doc comment; its
        // documented fn holds a guard many lines below. Classification must
        // resolve DOWN to the fn body and read the guard there.
        let mut content = String::from("/// Validates the incoming request path.\n");
        content.push_str("/// Ensures no traversal escapes the root.\n");
        for _ in 0..8 {
            content.push_str("// filler line\n");
        }
        content.push_str("pub fn check_path(p: &str) -> Result<(), Error> {\n");
        content.push_str("    if p.contains(\"..\") {\n");
        content.push_str("        return Err(Error::Traversal);\n");
        content.push_str("    }\n");
        content.push_str("    Ok(())\n");
        content.push_str("}\n");
        // Classify line 1 — the doc comment, NOT the fn.
        let (disp, _c) = classify_disposition(Path::new("src/wire/path.rs"), &content, 1);
        assert_eq!(disp, Disposition::Enforce, "content:\n{content}");
    }

    #[test]
    fn disposition_bare_question_mark_delegation_is_implements() {
        // v3 rule 5: when the only "reject" is delegated to a callee via a bare
        // `?`, this span is not the enforcement point → implements.
        let content = "\
pub fn store(&self, row: Row) -> Result<(), Error> {
    self.db.insert(row)?;
    Ok(())
}
";
        let (disp, _c) = classify_disposition(Path::new("src/store/db.rs"), content, 2);
        assert_eq!(disp, Disposition::Implements, "content:\n{content}");
    }

    #[test]
    fn disposition_multiple_reject_edges_scale_confidence() {
        // Two DISTINCT reject-return markers → confidence above the single-edge
        // floor (0.70) and at/under the 0.80 cap. Locks the scaling arithmetic.
        let content = "\
pub fn validate(x: i64) -> Result<(), Error> {
    if x < 0 { return Err(Error::NegX); }
    ensure!(x < 100, \"too big\");
    Ok(())
}
";
        let (disp, conf) = classify_disposition(Path::new("src/wire/v.rs"), content, 2);
        assert_eq!(disp, Disposition::Enforce, "content:\n{content}");
        assert!(
            conf > 0.70 && conf <= 0.80,
            "two reject edges scale above floor and stay capped, got {conf}"
        );
    }

    #[test]
    fn disposition_underscore_test_rs_outside_tests_dir_is_noise() {
        // The `*_test.rs` path-suffix rule must fire INDEPENDENTLY of a `tests/`
        // dir segment (regression guard: removing the suffix branch must fail).
        let content = "pub fn helper() -> u8 { 1 }\n";
        let (disp, conf) = classify_disposition(Path::new("src/wire/handler_test.rs"), content, 1);
        assert_eq!(disp, Disposition::Noise, "content:\n{content}");
        assert!(conf >= 0.8, "path-noise is high-confidence, got {conf}");
    }

    #[test]
    fn disposition_empty_and_out_of_range_line_is_implements() {
        // Degenerate inputs must not panic and fall to the implements residual:
        // empty content, and a line index past EOF.
        let (d_empty, _) = classify_disposition(Path::new("src/model/x.rs"), "", 1);
        assert_eq!(d_empty, Disposition::Implements);
        let (d_oob, _) = classify_disposition(Path::new("src/model/x.rs"), "pub fn f() {}\n", 9999);
        assert_eq!(d_oob, Disposition::Implements);
    }

    #[test]
    fn disposition_non_rust_path_is_noise_before_reject_scan() {
        // v2: non-Rust source is HARD-EXCLUDED before the reject scan, even when
        // the span looks guard-like (corpus: 212 frontend-TS false-positives).
        let content = "export function validate(x: string) { if (!x) throw new Error('empty'); }\n";
        let (disp, conf) = classify_disposition(Path::new("web/src/validate.ts"), content, 1);
        assert_eq!(disp, Disposition::Noise, "content:\n{content}");
        assert!(conf >= 0.8, "path-noise is high-confidence, got {conf}");
    }

    #[test]
    fn disposition_test_attr_span_outside_tests_dir_is_noise() {
        // v2 stricter test exclusion: a `#[test]` fn in a normal `src/` file
        // (not under tests/) is still scaffolding → noise via span-attribute
        // detection, even though its body holds an `assert!`.
        let content = "\
#[test]
fn rejects_bad_input() {
    assert!(validate(\"\").is_err());
}
";
        let (disp, _c) = classify_disposition(Path::new("src/wire/handler.rs"), content, 2);
        assert_eq!(disp, Disposition::Noise, "content:\n{content}");
    }

    #[test]
    fn disposition_doc_only_span_without_fn_is_noise() {
        // A REQ-tagged comment block with NO enclosing `fn` → drives BOTH the
        // no-fn fallback window of enclosing_span_text AND the doc/attribute-only
        // noise branch (0.60). Path is NOT under a noise dir, so path-noise does
        // not short-circuit — the span-only noise path is what fires.
        let content = "\
//! Auth module overview.
// REQ-AUTH-9 is documented here but enforced elsewhere.
// See docs/reqspec.md for the contract.
";
        let (disp, conf) = classify_disposition(Path::new("src/auth/notes.rs"), content, 2);
        assert_eq!(disp, Disposition::Noise, "content:\n{content}");
        assert!(
            (conf - 0.60).abs() < 1e-6,
            "doc/attr-only noise confidence, got {conf}"
        );
    }

    #[test]
    fn disposition_no_fn_span_falls_to_implements() {
        // No enclosing `fn` at the candidate line and no explicit reject-return
        // in the ±window slice → implements (registration/wiring list).
        // Exercises the None-arm window fallback of enclosing_span_text.
        let content = "\
pub static ROUTES: &[&str] = &[
    \"/health\",
    \"/status\",
];
";
        let (disp, _c) = classify_disposition(Path::new("src/wire/routes.rs"), content, 2);
        assert_eq!(disp, Disposition::Implements, "content:\n{content}");
    }

    // ----- Issue #258 (self-reversal step 7, batch 7): claims of today's
    // behaviour of the public API of this crate. -----

    #[test]
    fn extract_is_pure_and_git_blame_none_skips_the_blame_layer() {
        use std::cell::Cell;
        let files = vec![
            (PathBuf::from("src/a.rs"), "// REQ-PURE-1\n".to_owned()),
            (PathBuf::from("src/b.rs"), "x\n// REQ-PURE-1\n".to_owned()),
        ];
        let manifest = "stray = \"key\"\n";
        let make = |blame: Option<&'static GitBlameFn>| ExtractInput {
            code_root: Path::new("repo"),
            content_hash: "h7".into(),
            files: files.clone(),
            manifest: Some(manifest),
            prior_artifact: None,
            codeowners: None,
            alignment_toml: None,
            git_blame: blame,
        };
        // Same input, byte-identical reqspec and the same warnings.
        let (a, wa) = extract(make(None));
        let (b, wb) = extract(make(None));
        assert_eq!(a, b);
        assert_eq!(wa, wb);
        assert!(!wa.is_empty(), "the stray manifest key warns: {wa:?}");
        // git_blame None: no blame layer, the anonymous sentinel owner.
        assert!(a.contains("owner anonymous"), "out: {a}");
        assert!(a.contains("email = \"unknown@code-extracted.local\""));

        // git_blame Some: called once per location of the claim; the email
        // with the most locations is the owner, its local part the handle.
        thread_local!(static CALLS: Cell<usize> = const { Cell::new(0) });
        fn stub(path: &Path, _line: usize) -> Option<String> {
            CALLS.with(|c| c.set(c.get() + 1));
            if path == Path::new("src/a.rs") {
                Some("zed@example.com".to_owned())
            } else {
                None
            }
        }
        static STUB: fn(&Path, usize) -> Option<String> = stub;
        let (c, _) = extract(make(Some(&STUB)));
        assert_eq!(CALLS.with(Cell::get), 2, "one call per location");
        assert!(c.contains("owner zed"), "out: {c}");
        assert!(c.contains("email = \"zed@example.com\""), "out: {c}");

        // A CODEOWNERS match comes first: the blame callback is not called.
        CALLS.with(|c| c.set(0));
        let mut with_codeowners = make(Some(&STUB));
        with_codeowners.codeowners = Some("* @team\n");
        let (d, _) = extract(with_codeowners);
        assert_eq!(CALLS.with(Cell::get), 0);
        assert!(d.contains("owner @team"), "out: {d}");
        assert!(d.contains("email = \"team@local\""), "out: {d}");
    }

    fn graph_invariant(
        id: &str,
        location: Option<&str>,
        defer_trigger: Option<&str>,
        title: &str,
    ) -> Invariant {
        Invariant {
            id: id.to_string(),
            title: title.to_string(),
            seam: InvariantSeam::Wire,
            kind: InvariantKind::Charset,
            detection: InvariantDetection::Tag,
            confidence: 3,
            upstream_ref: "src/x.rs:9".to_string(),
            enforcement: Enforcement {
                mechanism: EnforcementMechanism::RuntimeCheck,
                location: location.map(str::to_string),
            },
            status: InvariantStatus::Proposed,
            adversarial_coverage: AdversarialCoverage::NotApplicable,
            defer_trigger: defer_trigger.map(str::to_string),
            defer_by: None,
            source_candidate_id: None,
            source_graph_hash: None,
            claim: None,
        }
    }

    #[test]
    fn graph_serializer_writes_the_fixed_key_order_nulls_and_escapes() {
        let with_nulls = graph_invariant("INV-CAND-1", None, None, "plain");
        let with_values = graph_invariant(
            "INV-CAND-2",
            Some("src/guard.rs:4"),
            Some("after \"v2\"\u{8}\u{c}\u{2}"),
            "t",
        );
        let json = serialize_candidate_graph(&[with_nulls, with_values]);
        let expected = concat!(
            "{\"schema\":1,\"candidates\":[",
            "{\"id\":\"INV-CAND-1\",\"title\":\"plain\",\"seam\":\"wire\",",
            "\"kind\":\"charset\",\"detection\":\"tag\",\"confidence\":3,",
            "\"upstream_ref\":\"src/x.rs:9\",\"enforcement_mechanism\":\"runtime-check\",",
            "\"enforcement_location\":null,\"status\":\"proposed\",",
            "\"adversarial_coverage\":\"not-applicable\",\"defer_trigger\":null},",
            "{\"id\":\"INV-CAND-2\",\"title\":\"t\",\"seam\":\"wire\",",
            "\"kind\":\"charset\",\"detection\":\"tag\",\"confidence\":3,",
            "\"upstream_ref\":\"src/x.rs:9\",\"enforcement_mechanism\":\"runtime-check\",",
            "\"enforcement_location\":\"src/guard.rs:4\",\"status\":\"proposed\",",
            "\"adversarial_coverage\":\"not-applicable\",",
            "\"defer_trigger\":\"after \\\"v2\\\"\\b\\f\\u0002\"}",
            "]}"
        );
        assert_eq!(json, expected);
        // Candidates are written in the order given, not re-sorted.
        let reversed = serialize_candidate_graph(&[
            graph_invariant("INV-CAND-2", None, None, "t"),
            graph_invariant("INV-CAND-1", None, None, "t"),
        ]);
        assert!(reversed.find("INV-CAND-2").unwrap() < reversed.find("INV-CAND-1").unwrap());
    }

    #[test]
    fn disposition_rules_give_their_fixed_confidences() {
        // Labels: exactly three, kebab-case, parse is the inverse.
        assert_eq!(Disposition::Enforce.as_str(), "enforce");
        assert_eq!(Disposition::Implements.as_str(), "implements");
        assert_eq!(Disposition::Noise.as_str(), "noise");
        assert_eq!(Disposition::parse("Enforce"), None);
        assert_eq!(Disposition::parse(""), None);

        let body = "pub fn f(x: i64) -> Result<(), E> {\n    if x < 0 { return Err(E::A); }\n    Ok(())\n}\n";
        // Noise path (non-Rust extension, `*_test.rs`, tests/benches/examples/generated).
        for p in [
            "web/a.ts",
            "conf/a.toml",
            "src/x_test.rs",
            "benches/a.rs",
            "examples/a.rs",
            "src/generated/a.rs",
        ] {
            assert_eq!(
                classify_disposition(Path::new(p), body, 2),
                (Disposition::Noise, 0.90),
                "{p}"
            );
        }
        // Test span outside a tests/ dir.
        let test_span = "#[test]\nfn t() {\n    assert!(true);\n}\n";
        assert_eq!(
            classify_disposition(Path::new("src/a.rs"), test_span, 2),
            (Disposition::Noise, 0.85)
        );
        // Doc- or attribute-only span: no executable code.
        let doc_only = "/// only docs\n/// more docs\n";
        assert_eq!(
            classify_disposition(Path::new("src/a.rs"), doc_only, 1),
            (Disposition::Noise, 0.60)
        );
        // Enforce: 0.65 + 0.05 per distinct Err-reject marker (`return Err(`,
        // `=> Err(`, `bail!`, `ensure!`), at least one, capped at 0.80.
        let (d1, c1) = classify_disposition(Path::new("src/a.rs"), body, 2);
        assert_eq!(d1, Disposition::Enforce);
        assert!((c1 - 0.70).abs() < 1e-6, "one edge: {c1}");
        let same_kind = "pub fn f(x: i64) -> Result<(), E> {\n    if x < 0 { return Err(E::A); }\n    if x < 1 { return Err(E::B); }\n    Ok(())\n}\n";
        let (ds, cs) = classify_disposition(Path::new("src/a.rs"), same_kind, 2);
        assert_eq!(ds, Disposition::Enforce);
        assert!((cs - 0.70).abs() < 1e-6, "one marker kind twice: {cs}");
        let four = "pub fn f(x: i64) -> Result<(), E> {\n    if x < 0 { return Err(E::A); }\n    match x { 1 => Err(E::B), _ => Ok(()) }?;\n    ensure!(x < 9, \"big\");\n    bail!(\"no\");\n}\n";
        let (d4, c4) = classify_disposition(Path::new("src/a.rs"), four, 2);
        assert_eq!(d4, Disposition::Enforce);
        assert!((c4 - 0.80).abs() < 1e-6, "capped: {c4}");
        // Otherwise implements at 0.40.
        let plain = "pub fn g() -> u8 {\n    1\n}\n";
        assert_eq!(
            classify_disposition(Path::new("src/a.rs"), plain, 1),
            (Disposition::Implements, 0.40)
        );
    }

    #[test]
    fn classified_serializer_appends_exactly_two_fields_to_the_legacy_object() {
        let inv = graph_invariant("INV-CAND-9", None, None, "t");
        let legacy = serialize_candidate_graph(std::slice::from_ref(&inv));
        let classified = serialize_candidate_graph_classified(&[ClassifiedCandidate {
            invariant: inv,
            disposition: Disposition::Enforce,
            disposition_confidence: 0.7,
        }]);
        let expected = format!(
            "{},\"disposition\":\"enforce\",\"disposition_confidence\":0.70}}]}}",
            legacy.strip_suffix("}]}").unwrap()
        );
        assert_eq!(classified, expected);

        // The classified detector wraps each legacy record unchanged.
        let files = vec![(
            PathBuf::from("src/auth/token.rs"),
            "// REQ-INV-001\n".to_owned(),
        )];
        let legacy_records = detect_invariant_candidates(&files);
        let wrapped = detect_invariant_candidates_classified(&files);
        assert_eq!(legacy_records.len(), wrapped.len());
        for (l, w) in legacy_records.iter().zip(&wrapped) {
            assert_eq!(*l, w.invariant);
        }
        assert!(detect_invariant_candidates_classified(&[]).is_empty());
    }
}
