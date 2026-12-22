//! One test per claim of `raki.reqspec`, the spec HueRaki keeps about itself
//! (issue #118).
//!
//! | Claim | Test |
//! |---|---|
//! | `claim_spec_report_envelope_schema` | [`claim_spec_report_envelope_schema_holds_for_every_spec_command`] |
//! | `claim_conflicts_unknown_not_success` | [`claim_conflicts_unknown_not_success_holds_in_text_and_json`] |
//! | `claim_strict_closure_fails_on_stale_span` | [`claim_strict_closure_fails_on_stale_span_holds_for_a_symbol_span`] |
//! | `claim_zero_external_crates` | [`claim_zero_external_crates_holds_for_every_manifest`] |
//! | `claim_one_source_file_per_library_crate` | [`claim_one_source_file_per_library_crate_holds_for_the_workspace`] |
//!
//! `claim_lineage_attach_remove_symbol_needs_value` (issue #104) has its two tests
//! in `tests/lineage_attach_remove.rs`, next to the other detach tests.
//!
//! The first three spawn the compiled `raki` binary; the last two read the
//! repository tree. `.hueraki/store` links each claim to its test function by
//! symbol, so `raki check --coverage --strict` reports an edit of a test here
//! as a changed span until the span is attached again.
//!
//! Same style as the sibling process tests: zero external test crates, RAII
//! temp-dir guard, `env!("CARGO_BIN_EXE_raki")`, inputs located via
//! `env!("CARGO_MANIFEST_DIR")`.

#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("raki-self-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&path).expect("temp dir create");
        TempDirGuard(path)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir for write_file");
    }
    std::fs::write(&path, content).expect("write_file");
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Run `raki <args>` with `cwd` as the working directory, so the default
/// `./.hueraki/store` applies and relative paths resolve there.
fn run_in(cwd: &Path, args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

/// The value of the first `"key":"value"` pair in `json`. Enough for the
/// envelope scalars read here, whose values hold no escaped character.
fn json_string_field<'a>(json: &'a str, key: &str) -> &'a str {
    let marker = format!("\"{key}\":\"");
    let start = json
        .find(&marker)
        .unwrap_or_else(|| panic!("no string field `{key}` in: {json}"))
        + marker.len();
    let len = json[start..]
        .find('"')
        .unwrap_or_else(|| panic!("unterminated string field `{key}` in: {json}"));
    &json[start..start + len]
}

/// A spec with two claims that do not conflict: `claim_a` and `claim_b`.
const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
priority P1 = 1\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n\
requirement b\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n";

// ---------------------------------------------------------------------------
// claim_spec_report_envelope_schema
// ---------------------------------------------------------------------------

/// The schema name `docs/reference/cli.md` documents for the spec-report
/// envelope.
const SPEC_REPORT_SCHEMA: &str = "raki.spec-report.v1";

/// The ReqSpec commands `docs/reference/cli.md` lists as printing the
/// envelope, each with the arguments that follow the spec path.
const SPEC_REPORT_COMMANDS: [(&str, &[&str]); 8] = [
    ("check", &[]),
    ("conflicts", &[]),
    ("propose", &["--claims", "fragment.reqspec"]),
    ("inbox", &["al@example.com"]),
    ("lineage", &["claim:claim_a"]),
    ("drift", &["--to", "s.reqspec"]),
    ("rank", &[]),
    ("show", &[]),
];

/// The quoted value that ends a `raki.reqspec` assertion line starting with
/// `prefix`, for every such line.
fn spec_values(spec: &str, prefix: &str) -> Vec<String> {
    spec.lines()
        .filter_map(|line| line.trim().strip_prefix(prefix))
        .map(|rest| rest.trim().trim_matches('"').to_owned())
        .collect()
}

/// `claim_spec_report_envelope_schema`: every ReqSpec command that
/// `docs/reference/cli.md` lists under the spec-report envelope prints, with
/// `--format json`, one object whose `schema` is `raki.spec-report.v1`,
/// on success and on an error status alike.
#[test]
fn claim_spec_report_envelope_schema_holds_for_every_spec_command() {
    // The claim and this test name the same schema and the same commands.
    let spec = read(&repo_root().join("raki.reqspec"));
    assert_eq!(
        spec_values(&spec, "must spec_report.schema =="),
        [SPEC_REPORT_SCHEMA]
    );
    let claimed: BTreeSet<String> = spec_values(&spec, "must spec_report.commands contains")
        .into_iter()
        .collect();
    let tested: BTreeSet<String> = SPEC_REPORT_COMMANDS
        .iter()
        .map(|(command, _)| (*command).to_owned())
        .collect();
    assert_eq!(claimed, tested, "raki.reqspec and this test must agree");

    let tmp = TempDirGuard::new("envelope");
    write_file(tmp.path(), "s.reqspec", SPEC);
    write_file(
        tmp.path(),
        "fragment.reqspec",
        "requirement c\n  owner al\n  priority P1\n  source pol\n{\n  subject s.v\n  must x.w == 1\n}\n",
    );

    for (command, trailing) in SPEC_REPORT_COMMANDS {
        let prefix = format!(r#"{{"schema":"{SPEC_REPORT_SCHEMA}","command":"{command}","#);
        for (spec_path, expect_ok) in [("s.reqspec", true), ("missing.reqspec", false)] {
            // Issue #318: `drift` names its two spec files with `--from`
            // and `--to`; every other command takes the path first.
            let mut args = vec![command];
            if command == "drift" {
                args.push("--from");
            }
            args.push(spec_path);
            args.extend(trailing.iter().copied());
            args.extend(["--format", "json"]);
            let r = run_in(tmp.path(), &args);
            assert!(
                r.stdout.starts_with(&prefix),
                "`raki {}` must print the {SPEC_REPORT_SCHEMA} envelope, got: {:?} (stderr: {})",
                args.join(" "),
                r.stdout,
                r.stderr
            );
            assert_eq!(
                r.stdout.trim_end_matches('\n').lines().count(),
                1,
                "`raki {}` must print exactly one line",
                args.join(" ")
            );
            // Both paths are really taken: the report and the error envelope.
            let status = json_string_field(&r.stdout, "status");
            assert_eq!(
                status == "ok",
                expect_ok,
                "`raki {}` reported status `{status}`",
                args.join(" ")
            );
        }
    }
}

// ---------------------------------------------------------------------------
// claim_conflicts_unknown_not_success
// ---------------------------------------------------------------------------

/// One claim whose only assertion uses `always`, an operator the built-in
/// solver does not decide: no conflict is found and the status is `Unknown`.
const UNDECIDED_SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
temporal requirement routed\n  owner al\n  priority P0\n  source pol\n{\n  subject conflict.lifecycle\n  always open_conflict implies inbox_contains(decision_required_from)\n}\n";

/// `claim_conflicts_unknown_not_success`: `raki conflicts` on a spec the
/// solver cannot decide does not report success, in JSON mode (the envelope
/// `status` is not `ok`) and in text mode, with and without `--explain`, and
/// the process does not exit 0.
#[test]
fn claim_conflicts_unknown_not_success_holds_in_text_and_json() {
    let tmp = TempDirGuard::new("unknown");
    write_file(tmp.path(), "u.reqspec", UNDECIDED_SPEC);

    let json = run_in(tmp.path(), &["conflicts", "u.reqspec", "--format", "json"]);
    // The fixture really is undecided, and the spec itself is fine.
    assert_eq!(
        json_string_field(&json.stdout, "solver_status"),
        "unknown",
        "{}",
        json.stdout
    );
    assert_ne!(
        json_string_field(&json.stdout, "status"),
        "ok",
        "{}",
        json.stdout
    );
    assert_eq!(json_string_field(&json.stdout, "status"), "unknown");
    assert_ne!(json.code, 0, "JSON mode must not exit 0: {}", json.stdout);

    let plain = run_in(tmp.path(), &["conflicts", "u.reqspec"]);
    assert!(
        plain.stdout.starts_with("solver could not decide: "),
        "text mode must say the solver could not decide, got: {:?}",
        plain.stdout
    );
    assert!(!plain.stdout.contains("no conflicts"), "{}", plain.stdout);
    assert_ne!(plain.code, 0, "text mode must not exit 0: {}", plain.stdout);
    assert_eq!(plain.code, json.code, "both modes exit with the same code");

    let text = run_in(tmp.path(), &["conflicts", "u.reqspec", "--explain"]);
    let first = text.stdout.lines().next().unwrap_or("");
    assert!(
        first.starts_with("status=Unknown "),
        "--explain must name the Unknown status, got: {:?}",
        text.stdout
    );
    assert!(!text.stdout.contains("status=Sat"), "{}", text.stdout);
    assert!(!text.stdout.contains("no conflicts"), "{}", text.stdout);
    assert_ne!(text.code, 0, "--explain must not exit 0: {}", text.stdout);
    assert_eq!(text.code, json.code, "both modes exit with the same code");
}

// ---------------------------------------------------------------------------
// claim_strict_closure_fails_on_stale_span
// ---------------------------------------------------------------------------

const CLOSURE_JSON: [&str; 4] = ["check", "--coverage", "--format", "json"];
const STRICT_JSON: [&str; 5] = ["check", "--coverage", "--strict", "--format", "json"];

/// `claim_strict_closure_fails_on_stale_span`: once the definition a
/// symbol-anchored span points at is edited, or can no longer be found,
/// `raki check --coverage --strict` fails, while the same check without
/// `--strict` still passes.
#[test]
fn claim_strict_closure_fails_on_stale_span_holds_for_a_symbol_span() {
    let tmp = TempDirGuard::new("strict");
    let ws = tmp.path();
    write_file(ws, "src/lib.rs", "pub fn guard() -> bool {\n    true\n}\n");
    write_file(ws, "spec/s.reqspec", SPEC);
    let r = run_in(
        ws,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_a",
            "--title",
            "guard holds",
            "--spec",
            "spec/s.reqspec",
        ],
    );
    assert_eq!(r.code, 0, "invariant add failed: {}", r.stderr);
    let r = run_in(
        ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/lib.rs",
            "--symbol",
            "guard",
            "--by",
            "al@example.com",
        ],
    );
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);

    // Fresh span: the strict check passes, and it really ran strict.
    let r = run_in(ws, &STRICT_JSON);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert!(r.stdout.contains(r#""failures":0"#), "{}", r.stdout);
    assert!(r.stdout.contains(r#""state":"ok""#), "{}", r.stdout);
    assert!(r.stdout.contains(r#""strict":true"#), "{}", r.stdout);

    // Lines added above the definition move it; the span stays `ok`.
    write_file(
        ws,
        "src/lib.rs",
        "//! A guard.\n\npub fn guard() -> bool {\n    true\n}\n",
    );
    let r = run_in(ws, &STRICT_JSON);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);

    // The definition is edited (`changed`), then renamed away (`broken`).
    for (source, state) in [
        (
            "//! A guard.\n\npub fn guard() -> bool {\n    false\n}\n",
            "changed",
        ),
        (
            "//! A guard.\n\npub fn sentry() -> bool {\n    true\n}\n",
            "broken",
        ),
    ] {
        write_file(ws, "src/lib.rs", source);
        let state_json = format!(r#""state":"{state}""#);

        let lax = run_in(ws, &CLOSURE_JSON);
        assert_eq!(lax.code, 0, "{state}: {}{}", lax.stdout, lax.stderr);
        assert!(lax.stdout.contains(&state_json), "{}", lax.stdout);
        assert!(lax.stdout.contains(r#""failures":0"#), "{}", lax.stdout);
        assert_eq!(run_in(ws, &["check", "--coverage"]).code, 0, "{state}");

        let strict = run_in(ws, &STRICT_JSON);
        assert_ne!(
            strict.code, 0,
            "{state}: strict must fail: {}",
            strict.stdout
        );
        assert!(strict.stdout.contains(&state_json), "{}", strict.stdout);
        assert!(
            strict.stdout.contains(r#""failures":1"#)
                && strict.stdout.contains(r#""status":"stale-lineage""#),
            "{state}: {}",
            strict.stdout
        );
        let strict_text = run_in(ws, &["check", "--coverage", "--strict"]);
        assert_ne!(strict_text.code, 0, "{state}: {}", strict_text.stdout);
    }
}

// ---------------------------------------------------------------------------
// claim_zero_external_crates
// ---------------------------------------------------------------------------

const DEPENDENCY_TABLES: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];

/// Cut a `#` comment off a TOML line; a `#` inside a quoted string stays.
fn strip_toml_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    for (i, c) in line.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' => return &line[..i],
            None => {}
        }
    }
    line
}

/// Split on `sep` outside quoted strings; every part is trimmed.
fn split_outside_quotes(text: &str, sep: char) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut quote: Option<char> = None;
    for c in text.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == sep => {
                parts.push(String::new());
                continue;
            }
            None => {}
        }
        parts.last_mut().expect("never empty").push(c);
    }
    parts.iter().map(|p| p.trim().to_owned()).collect()
}

fn unquote(text: &str) -> &str {
    let text = text.trim();
    text.strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .or_else(|| text.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')))
        .unwrap_or(text)
}

/// `key = value` of one TOML line, or `None` when the line has no `=`.
fn key_value(line: &str) -> Option<(String, String)> {
    let (key, value) = line.split_once('=')?;
    Some((unquote(key).to_owned(), value.trim().to_owned()))
}

/// Resolve `rel` against `base` without touching the file system.
fn lexical_join(base: &Path, rel: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    for component in Path::new(rel).components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Why the dependency `name`, declared with `fields` in the manifest in
/// `manifest_dir`, is not a path dependency on a workspace crate; `None`
/// when it is one. `manifest_dir` is relative to the workspace root.
fn dependency_violation(
    name: &str,
    fields: &[(String, String)],
    manifest_dir: &Path,
    members: &[String],
) -> Option<String> {
    for forbidden in ["git", "registry", "registry-index", "workspace"] {
        if fields.iter().any(|(key, _)| key == forbidden) {
            return Some(format!("`{name}` has a `{forbidden}` key"));
        }
    }
    let Some((_, path)) = fields.iter().find(|(key, _)| key == "path") else {
        return Some(format!("`{name}` is not a path dependency"));
    };
    let target = lexical_join(manifest_dir, unquote(path));
    let is_member = members
        .iter()
        .any(|member| target == Path::new("crates").join(member));
    if is_member {
        None
    } else {
        Some(format!(
            "`{name}` has path {path}, which is not a workspace crate"
        ))
    }
}

/// Every entry of a dependency table of `manifest` (`dependencies`,
/// `dev-dependencies`, `build-dependencies`, under `[workspace]` or
/// `[target.*]` too) that is not a path dependency on a workspace crate.
/// A form this scanner does not read is reported, never skipped.
fn external_dependencies(manifest: &str, manifest_dir: &Path, members: &[String]) -> Vec<String> {
    enum Section {
        Other,
        /// `[dependencies]`: one entry per line.
        Table(String),
        /// `[dependencies.<name>]`: the fields of one entry, one per line.
        Entry(String, Vec<(String, String)>),
    }
    let mut violations = Vec::new();
    let mut section = Section::Other;
    let close = |section: &mut Section, violations: &mut Vec<String>| {
        if let Section::Entry(name, fields) = std::mem::replace(section, Section::Other) {
            violations.extend(dependency_violation(&name, &fields, manifest_dir, members));
        }
    };
    for raw in manifest.lines() {
        let line = strip_toml_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            close(&mut section, &mut violations);
            let header = line.trim_matches(|c| c == '[' || c == ']');
            let segments: Vec<String> = split_outside_quotes(header, '.')
                .iter()
                .map(|s| unquote(s).to_owned())
                .collect();
            let position = segments
                .iter()
                .position(|s| DEPENDENCY_TABLES.contains(&s.as_str()));
            section = match position {
                None => Section::Other,
                Some(p) if p + 1 == segments.len() => Section::Table(header.to_owned()),
                Some(p) if p + 2 == segments.len() => {
                    Section::Entry(segments[p + 1].clone(), Vec::new())
                }
                Some(_) => {
                    violations.push(format!("[{header}]: unsupported dependency table"));
                    Section::Other
                }
            };
            continue;
        }
        match &mut section {
            Section::Other => {
                // `dependencies.x = ...` or `dependencies = { ... }` written
                // as a key of another table.
                if let Some((key, _)) = key_value(line) {
                    let first = split_outside_quotes(&key, '.').remove(0);
                    if DEPENDENCY_TABLES.contains(&unquote(&first)) {
                        violations.push(format!("`{line}`: unsupported dependency form"));
                    }
                }
            }
            Section::Table(header) => {
                let entry = key_value(line).and_then(|(name, value)| {
                    let inner = value.strip_prefix('{')?.strip_suffix('}')?;
                    let fields: Vec<(String, String)> = split_outside_quotes(inner, ',')
                        .iter()
                        .filter_map(|field| key_value(field))
                        .collect();
                    Some((name, fields))
                });
                match entry {
                    Some((name, _)) if name.contains('.') => {
                        violations.push(format!("[{header}] `{line}`: dotted dependency key"));
                    }
                    Some((name, fields)) => {
                        violations.extend(dependency_violation(
                            &name,
                            &fields,
                            manifest_dir,
                            members,
                        ));
                    }
                    None => violations.push(format!(
                        "[{header}] `{line}`: not a `name = {{ path = ... }}` entry"
                    )),
                }
            }
            Section::Entry(_, fields) => fields.extend(key_value(line)),
        }
    }
    close(&mut section, &mut violations);
    violations
}

/// The crate names of the `members` array of the root manifest; each member
/// must be `crates/<name>`.
fn workspace_members(root_manifest: &str) -> Vec<String> {
    let start = root_manifest
        .find("members = [")
        .expect("root Cargo.toml has a `members = [` array");
    let rest = &root_manifest[start + "members = [".len()..];
    let body = &rest[..rest.find(']').expect("members array is closed")];
    let members: Vec<String> = split_outside_quotes(body, ',')
        .iter()
        .map(|entry| unquote(strip_toml_comment(entry)).to_owned())
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            entry
                .strip_prefix("crates/")
                .filter(|name| !name.contains('/'))
                .unwrap_or_else(|| panic!("workspace member `{entry}` is not crates/<name>"))
                .to_owned()
        })
        .collect();
    assert!(!members.is_empty(), "the workspace has members");
    members
}

/// The workspace crate names, read from the root manifest and checked
/// against the directories under `crates/`: no crate hides outside the
/// workspace.
fn workspace_crates(root: &Path) -> Vec<String> {
    let members = workspace_members(&read(&root.join("Cargo.toml")));
    let declared: BTreeSet<String> = members.iter().cloned().collect();
    let on_disk: BTreeSet<String> = std::fs::read_dir(root.join("crates"))
        .expect("read crates/")
        .map(|entry| entry.expect("crates/ entry"))
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        declared, on_disk,
        "workspace members and crates/ directories differ"
    );
    members
}

/// `claim_zero_external_crates`: no `Cargo.toml` of the workspace (the root
/// and every `crates/*`) declares a dependency that is not a path dependency
/// on a workspace crate, in any dependency table, and `Cargo.lock` holds no
/// package from a registry or a git source.
#[test]
fn claim_zero_external_crates_holds_for_every_manifest() {
    // The scanner sees each way an external crate can be declared.
    let members = vec!["hueraki-core".to_owned(), "hueraki-spec".to_owned()];
    let crate_dir = Path::new("crates/hueraki-spec");
    let clean = "[package]\nname = \"hueraki-spec\" # serde = \"1\"\n\n[dependencies]\n\
                 hueraki-core = { path = \"../hueraki-core\" }\n\n[lib]\npath = \"src/lib.rs\"\n";
    assert_eq!(
        external_dependencies(clean, crate_dir, &members),
        Vec::<String>::new()
    );
    for external in [
        "[dependencies]\nserde = \"1\"\n",
        "[dependencies]\nserde = { version = \"1\", features = [\"derive\"] }\n",
        "[dev-dependencies]\ntempfile = \"3\"\n",
        "[build-dependencies]\ncc = \"1\"\n",
        "[target.'cfg(unix)'.dependencies]\nlibc = \"0.2\"\n",
        "[target.x86_64-unknown-linux-gnu.dev-dependencies]\nlibc = \"0.2\"\n",
        "[workspace.dependencies]\nserde = \"1\"\n",
        "[dependencies.serde]\nversion = \"1\"\n",
        "[dependencies.serde]\nversion = \"1\"\n\n[lib]\npath = \"src/lib.rs\"\n",
        "[dependencies]\nserde.workspace = true\n",
        "[dependencies]\nserde = { workspace = true }\n",
        "[dependencies]\nserde = { git = \"https://example.com/serde\" }\n",
        "[dependencies]\nhueraki-core = { path = \"../hueraki-core\", registry = \"x\" }\n",
        "[dependencies]\nvendored = { path = \"../../vendor/serde\" }\n",
        "[dependencies]\nelsewhere = { path = \"../hueraki-nope\" }\n",
        "[package]\nname = \"x\"\ndependencies.serde = \"1\"\n",
        "[target.'cfg(unix)']\ndependencies = { libc = \"0.2\" }\n",
    ] {
        assert_eq!(
            external_dependencies(external, crate_dir, &members).len(),
            1,
            "one violation expected in:\n{external}"
        );
    }

    let root = repo_root();
    let members = workspace_crates(&root);
    let mut manifests = vec![PathBuf::new()];
    manifests.extend(members.iter().map(|name| Path::new("crates").join(name)));
    let mut violations = Vec::new();
    for dir in &manifests {
        let manifest = read(&root.join(dir).join("Cargo.toml"));
        for violation in external_dependencies(&manifest, dir, &members) {
            violations.push(format!("{}: {violation}", dir.join("Cargo.toml").display()));
        }
    }
    assert!(
        violations.is_empty(),
        "external dependencies (ADR-0001):\n{}",
        violations.join("\n")
    );

    // The lock file agrees: workspace packages only, none with a source.
    let lock = read(&root.join("Cargo.lock"));
    let sourced: Vec<&str> = lock
        .lines()
        .filter(|line| line.starts_with("source =") || line.starts_with("checksum ="))
        .collect();
    assert!(
        sourced.is_empty(),
        "Cargo.lock lists non-workspace packages: {sourced:?}"
    );
    let mut locked: Vec<String> = lock
        .lines()
        .filter_map(|line| line.strip_prefix("name = "))
        .map(|name| unquote(name).to_owned())
        .collect();
    locked.sort();
    let mut expected = members.clone();
    expected.sort();
    assert_eq!(locked, expected, "Cargo.lock packages are the workspace");
}

// ---------------------------------------------------------------------------
// claim_one_source_file_per_library_crate
// ---------------------------------------------------------------------------

/// The one binary crate: `src/main.rs` only, and it may have `tests/`
/// (ADR-0003). Every other workspace crate is a library crate.
const BINARY_CRATE: &str = "hueraki-cli";

/// Every departure from the layout under `<root>/crates`: a library crate's
/// `src/` holds exactly `lib.rs` and the crate has no `tests/`; the binary
/// crate's `src/` holds exactly `main.rs`.
fn layout_violations(root: &Path, members: &[String]) -> Vec<String> {
    let mut violations = Vec::new();
    for name in members {
        let dir = root.join("crates").join(name);
        let only = if name == BINARY_CRATE {
            "main.rs"
        } else {
            "lib.rs"
        };
        let mut found: Vec<String> = match std::fs::read_dir(dir.join("src")) {
            Ok(entries) => entries
                .map(|entry| entry.expect("src/ entry").file_name())
                .map(|file| file.to_string_lossy().into_owned())
                .collect(),
            Err(err) => {
                violations.push(format!("{name}: cannot read src/: {err}"));
                continue;
            }
        };
        found.sort();
        if found != [only] {
            violations.push(format!(
                "{name}: src/ must hold only {only}, found {found:?}"
            ));
        } else if !dir.join("src").join(only).is_file() {
            violations.push(format!("{name}: src/{only} is not a file"));
        }
        if name != BINARY_CRATE && dir.join("tests").exists() {
            violations.push(format!("{name}: a library crate must not have tests/"));
        }
    }
    violations
}

/// `claim_one_source_file_per_library_crate`: every library crate of the
/// workspace has `src/lib.rs` as its only source file and no `tests/`
/// directory; `hueraki-cli` has `src/main.rs` only and may have `tests/`.
#[test]
fn claim_one_source_file_per_library_crate_holds_for_the_workspace() {
    // The check sees each departure, in a throw-away tree.
    let tmp = TempDirGuard::new("layout");
    let tree = tmp.path();
    let names = [
        "good",
        "second-file",
        "sub-module",
        "with-tests",
        "no-lib",
        BINARY_CRATE,
    ];
    let members: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
    for name in ["good", "second-file", "sub-module", "with-tests"] {
        write_file(tree, &format!("crates/{name}/src/lib.rs"), "");
    }
    write_file(tree, "crates/second-file/src/util.rs", "");
    write_file(tree, "crates/sub-module/src/util/mod.rs", "");
    write_file(tree, "crates/with-tests/tests/it.rs", "");
    write_file(tree, "crates/no-lib/src/main.rs", "");
    write_file(tree, &format!("crates/{BINARY_CRATE}/src/main.rs"), "");
    write_file(tree, &format!("crates/{BINARY_CRATE}/tests/it.rs"), "");
    let violations = layout_violations(tree, &members);
    let flagged: Vec<&str> = violations
        .iter()
        .filter_map(|violation| violation.split(':').next())
        .collect();
    assert_eq!(
        flagged,
        ["second-file", "sub-module", "with-tests", "no-lib"],
        "{violations:?}"
    );
    write_file(tree, &format!("crates/{BINARY_CRATE}/src/extra.rs"), "");
    assert_eq!(layout_violations(tree, &members).len(), 5);

    let root = repo_root();
    let members = workspace_crates(&root);
    assert!(
        members.iter().any(|name| name == BINARY_CRATE),
        "{BINARY_CRATE} is a workspace member"
    );
    assert!(members.len() > 1, "the workspace has library crates");
    let violations = layout_violations(&root, &members);
    assert!(
        violations.is_empty(),
        "crate layout (ADR-0002, ADR-0003):\n{}",
        violations.join("\n")
    );
}
