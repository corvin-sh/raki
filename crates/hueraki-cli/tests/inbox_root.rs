//! Integration tests for the REQ-RAKI-001 Wave 11 `raki inbox --root`
//! file-dump transport (per-owner Markdown / JSON files).
//!
//! The dump surface is a natural extension of Wave 4's `--inbox`
//! filter + the `is_owner_routed` partition. Where `--inbox <email>`
//! filters a single ingest report to one owner, `inbox --root <path> --to <dir>`
//! runs the same ingest then writes one file per resolved owner into
//! the target directory, plus an `index` listing.
//!
//! What we pin here:
//!
//! 1. **Resolved-owner files exist** — a corpus with @alice-owned and
//!    @ad-owned docs writes `maintainer.md` + `ad.md`. An owner
//!    listed in alignment.toml but carrying zero findings (`@unknown`
//!    style: known person, no homework) is skipped (no empty file).
//! 2. **`index.md` is always emitted** with per-owner totals + the
//!    skipped-owners count, even on empty corpora.
//! 3. **`_operator.md` exists** when there are non-owner-routed
//!    findings (e.g. ConfigReadError on a missing alignment.toml) or
//!    owner-routed findings with unresolved owner. Leading underscore
//!    sorts to top.
//! 4. **`--format json`** emits parseable single-line JSON per file
//!    with the documented key shape.
//! 5. **Empty corpus** → only index.md (no per-owner files).
//!
//! Same conventions as `tests/inbox_unknown_and_dup.rs` (design
//! decision D3): zero external test crates, RAII temp-dir guard,
//! `env!("CARGO_BIN_EXE_raki")`.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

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
        let path = std::env::temp_dir().join(format!("raki-inbox-dump-{tag}-{pid}-{nanos}-{seq}"));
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

fn raki() -> Command {
    raki_env::command()
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str]) -> Run {
    let output = raki().args(args).output().expect("spawn raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

/// Build a root with two known owners (`@alice`, `@ad`) and a
/// third (`@unknown`) declared in alignment.toml but unused. Two REQ
/// docs: one @alice-owned with a missing section (→ owner-routed
/// finding), one @ad-owned likewise. The `@unknown` person owns
/// nothing, so the dump must skip their file entirely (no empty
/// `unknown.md`).
fn build_requirements_root_two_owners(tag: &str) -> TempDirGuard {
    let tmp = TempDirGuard::new(tag);
    let root = tmp.path();
    write_file(
        root,
        "raki/alignment.toml",
        "[owners.alice]\nhandle=\"@alice\"\nemail=\"maintainer@example.invalid\"\n\
         [owners.ad]\nhandle=\"@ad\"\nemail=\"ad@example.invalid\"\n\
         [owners.unknown]\nhandle=\"@unknown\"\nemail=\"nobody@example.com\"\n",
    );
    // @alice-owned REQ, missing the required `## Acceptance criteria`
    // section. Produces a MissingRequiredSection (owner-routed).
    write_file(
        root,
        "raki/requirements/REQ-RAKI-301-alice.md",
        "---\nid: REQ-RAKI-301\ntitle: T\nstatus: draft\nscope: raki\n\
         priority: high\nowner: \"@alice\"\naudience: [a]\noutcome: o\n\
         ---\n\n## Summary\n",
    );
    // @ad-owned REQ, same shape.
    write_file(
        root,
        "raki/requirements/REQ-RAKI-302-ad.md",
        "---\nid: REQ-RAKI-302\ntitle: T\nstatus: draft\nscope: raki\n\
         priority: high\nowner: \"@ad\"\naudience: [a]\noutcome: o\n\
         ---\n\n## Summary\n",
    );
    tmp
}

#[test]
fn inbox_root_writes_per_owner_md_files() {
    // Smoke: dump into a fresh dir → both owner files exist, the
    // skipped owner (@unknown, 0 findings) does NOT have a file,
    // `index.md` exists.
    let tmp = build_requirements_root_two_owners("md-files");
    let root = tmp.path().to_str().unwrap();
    let out_dir = TempDirGuard::new("md-out");
    let out_str = out_dir.path().to_str().unwrap();
    let out = run(&["inbox", "--root", root, "--to", out_str, "--format", "md"]);
    // Owner-routed diagnostics present → presence band 1.
    assert_eq!(
        out.code, 1,
        "stderr: {}\nstdout: {}",
        out.stderr, out.stdout
    );
    let alice = out_dir.path().join("maintainer.md");
    let ad = out_dir.path().join("ad.md");
    let unknown = out_dir.path().join("nobody.md");
    let index = out_dir.path().join("index.md");
    assert!(alice.exists(), "maintainer.md must be written");
    assert!(ad.exists(), "ad.md must be written");
    assert!(
        !unknown.exists(),
        "owner with 0 findings must be skipped (no nobody.md)"
    );
    assert!(index.exists(), "index.md must always be written");
    // Per spec: stdout summary acknowledges the write.
    assert!(
        out.stdout.contains("wrote"),
        "stdout must summarize the write; got: {}",
        out.stdout
    );
}

#[test]
fn inbox_root_md_file_carries_header_and_summary() {
    let tmp = build_requirements_root_two_owners("md-content");
    let root = tmp.path().to_str().unwrap();
    let out_dir = TempDirGuard::new("md-content-out");
    let out_str = out_dir.path().to_str().unwrap();
    let _ = run(&["inbox", "--root", root, "--to", out_str]);
    let alice_body =
        std::fs::read_to_string(out_dir.path().join("maintainer.md")).expect("read maintainer.md");
    // Spec header shape: `# Inbox — <handle> (<email>)`.
    assert!(
        alice_body.contains("# Inbox — @alice (maintainer@example.invalid)"),
        "header must carry handle + email; got body starting with:\n{}",
        alice_body.lines().take(3).collect::<Vec<_>>().join("\n")
    );
    // Summary section structure.
    assert!(alice_body.contains("## Summary"));
    assert!(alice_body.contains("- Total findings: "));
    assert!(alice_body.contains("- By severity: "));
    assert!(alice_body.contains("- By kind: "));
    assert!(alice_body.contains("## Findings"));
}

#[test]
fn inbox_root_index_md_lists_all_written_files() {
    let tmp = build_requirements_root_two_owners("index");
    let root = tmp.path().to_str().unwrap();
    let out_dir = TempDirGuard::new("index-out");
    let out_str = out_dir.path().to_str().unwrap();
    let _ = run(&["inbox", "--root", root, "--to", out_str]);
    let index_body =
        std::fs::read_to_string(out_dir.path().join("index.md")).expect("read index.md");
    // index.md must reference each emitted file by stem.
    assert!(
        index_body.contains("maintainer.md"),
        "index must list alice"
    );
    assert!(index_body.contains("ad.md"), "index must list ad");
    // The skipped-owner count is surfaced (1 skipped: @unknown).
    assert!(
        index_body.contains("skipped: 1"),
        "index must surface skipped-empty count; got:\n{}",
        index_body
    );
    // The skipped owner's slug must NOT appear as a row.
    assert!(
        !index_body.contains("nobody.md"),
        "skipped owner must not appear in the index file list"
    );
}

#[test]
fn inbox_root_operator_bucket_for_non_owner_routed_findings() {
    // Build a corpus with NO alignment.toml — the ingest emits a
    // ConfigReadError (non-owner-routed), which must land in
    // `_operator.md`. Also include one REQ with a frontmatter problem
    // so the bucket isn't empty even if config-read suppresses other
    // findings.
    let tmp = TempDirGuard::new("operator");
    let root = tmp.path();
    // No alignment.toml — triggers ConfigReadError (non-owner-routed)
    // OR the no-alignment branch (defaults). We force the
    // ConfigReadError path by creating a non-readable alignment.toml:
    // simplest cross-platform way is to leave it as a directory entry
    // that exists but cannot be parsed. Instead, the most reliable
    // operator-routed finding source is NoncanonicalSkip — a formal-doc
    // file at the wrong path.
    write_file(
        root,
        "raki/alignment.toml",
        "[owners.alice]\nhandle=\"@alice\"\nemail=\"maintainer@example.invalid\"\n",
    );
    // File matching the formal-doc id pattern but at a noncanonical
    // path — produces a NoncanonicalSkip finding (Info,
    // non-owner-routed).
    write_file(
        root,
        "notes/REQ-RAKI-999-stray.md",
        "---\nid: REQ-RAKI-999\ntitle: T\nstatus: draft\nscope: raki\n\
         priority: high\nowner: \"@alice\"\naudience: [a]\noutcome: o\n\
         ---\n\n## Summary\n",
    );
    let out_dir = TempDirGuard::new("operator-out");
    let out_str = out_dir.path().to_str().unwrap();
    let _ = run(&["inbox", "--root", root.to_str().unwrap(), "--to", out_str]);
    let op_path = out_dir.path().join("_operator.md");
    assert!(
        op_path.exists(),
        "non-owner-routed findings (NoncanonicalSkip) must land in _operator.md; \
         dir contents: {:?}",
        std::fs::read_dir(out_dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect::<Vec<_>>()
    );
    let op_body = std::fs::read_to_string(&op_path).expect("read _operator.md");
    // Synthetic header — no real handle/email.
    assert!(
        op_body.contains("_operator") && op_body.contains("synthetic"),
        "_operator.md must carry the synthetic-bucket header; got:\n{}",
        op_body.lines().take(5).collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn inbox_root_json_format_writes_parseable_json_files() {
    let tmp = build_requirements_root_two_owners("json-files");
    let root = tmp.path().to_str().unwrap();
    let out_dir = TempDirGuard::new("json-out");
    let out_str = out_dir.path().to_str().unwrap();
    let out = run(&["inbox", "--root", root, "--to", out_str, "--format", "json"]);
    assert_eq!(out.code, 1, "stderr: {}", out.stderr);
    // Per-owner JSON files exist with .json extension.
    let alice = out_dir.path().join("maintainer.json");
    let ad = out_dir.path().join("ad.json");
    let index = out_dir.path().join("index.json");
    assert!(alice.exists(), "maintainer.json must be written");
    assert!(ad.exists(), "ad.json must be written");
    assert!(index.exists(), "index.json must always be written");
    // The MD-format files must NOT exist when --format json was set.
    assert!(
        !out_dir.path().join("maintainer.md").exists(),
        "must not emit .md files in --format json mode"
    );
    let alice_body = std::fs::read_to_string(&alice).expect("read maintainer.json");
    // Tier 1 keys per the doc spec.
    assert!(alice_body.contains("\"email\":\"maintainer@example.invalid\""));
    assert!(alice_body.contains("\"handle\":\"@alice\""));
    assert!(alice_body.contains("\"slug\":\"maintainer\""));
    assert!(alice_body.contains("\"total\":"));
    assert!(alice_body.contains("\"by_severity\":{"));
    assert!(alice_body.contains("\"by_kind\":{"));
    assert!(alice_body.contains("\"findings\":["));
    // Single-line envelope (one '\n' terminator) — matches the
    // ingest --format json contract.
    assert_eq!(
        alice_body.matches('\n').count(),
        1,
        "per-owner JSON file must be single-line + newline-terminated; got:\n{}",
        alice_body
    );
    // index.json shape.
    let index_body = std::fs::read_to_string(&index).expect("read index.json");
    assert!(index_body.contains("\"files\":["));
    assert!(index_body.contains("\"slug\":\"maintainer\""));
    assert!(index_body.contains("\"slug\":\"ad\""));
    assert!(
        !index_body.contains("\"slug\":\"nobody\""),
        "index must not list skipped owners"
    );
}

#[test]
fn inbox_root_empty_corpus_emits_only_index() {
    // No formal docs anywhere — ingest finds no diagnostics, no
    // owner-routed findings. Spec: "Empty corpus → only index.md
    // (with no per-owner files)".
    let tmp = TempDirGuard::new("empty");
    let root = tmp.path();
    write_file(
        root,
        "raki/alignment.toml",
        "[owners.alice]\nhandle=\"@alice\"\nemail=\"maintainer@example.invalid\"\n",
    );
    let out_dir = TempDirGuard::new("empty-out");
    let out_str = out_dir.path().to_str().unwrap();
    let out = run(&["inbox", "--root", root.to_str().unwrap(), "--to", out_str]);
    // No diagnostics → presence-band exit 0.
    assert_eq!(
        out.code, 0,
        "stderr: {}\nstdout: {}",
        out.stderr, out.stdout
    );
    // Only index.md was written.
    let entries: Vec<String> = std::fs::read_dir(out_dir.path())
        .expect("read out dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(
        entries,
        vec!["index.md"],
        "empty corpus must produce only index.md; got: {:?}",
        entries
    );
}

#[test]
fn inbox_root_creates_to_dir_if_missing() {
    // Spec: "If `--to <dir>` doesn't exist, create it."
    let tmp = build_requirements_root_two_owners("mkdir");
    let root = tmp.path().to_str().unwrap();
    let parent = TempDirGuard::new("mkdir-parent");
    let nested = parent.path().join("nested").join("deeper");
    let nested_str = nested.to_str().unwrap();
    assert!(!nested.exists(), "precondition: nested dir must not exist");
    let _ = run(&["inbox", "--root", root, "--to", nested_str]);
    assert!(nested.exists(), "--to dir must be created");
    assert!(
        nested.join("index.md").exists(),
        "index.md must be written into the created dir"
    );
}

#[test]
fn inbox_root_rejects_invalid_format() {
    // Sanity: unknown --format value exits 2 with a clean usage error.
    let tmp = TempDirGuard::new("badfmt");
    let out = run(&[
        "inbox",
        "--root",
        tmp.path().to_str().unwrap(),
        "--to",
        "/tmp/never-written",
        "--format",
        "yaml",
    ]);
    assert_eq!(out.code, 2);
    assert!(
        out.stderr.contains("invalid --format"),
        "stderr must explain the invalid format; got: {}",
        out.stderr
    );
}
