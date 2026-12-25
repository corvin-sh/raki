//! Integration tests for the Wave 4 review fix-wave on `raki ingest`'s
//! `--inbox` flag (REQ-RAKI-001).
//!
//! Two regressions are pinned here:
//!
//! 1. **`--inbox @unknown` Tier 1 contract** (adversary conf 87 + PM
//!    conf 86 consensus, Wave 4 review fix-wave). Prior shape emitted
//!    the raw operator token (`"@unknown"`) as `inbox.email`, violating
//!    the Tier 1 "canonical email key" contract documented in
//!    `docs/reqspec-projection.md`. Post-fix shape: `email = ""` (empty
//!    sentinel), `handle = null`, and a new Tier 2
//!    `unresolved_token = "@unknown"` key signals the soft-miss reason
//!    to downstream consumers. Table-mode rendering shows
//!    `Inbox for @unknown [UNRESOLVED — not in alignment.toml; 0 findings]`.
//!
//! 2. **Duplicate `--inbox` warning** (adversary conf 82, Wave 4
//!    review fix-wave). Prior parser silently last-wins on duplicate
//!    `--inbox`. Post-fix, the second occurrence emits an
//!    `--inbox specified more than once; using last value …` warning
//!    to stderr (mirroring the pattern used for `--format` /
//!    `--emit-reqspec`).
//!
//! Same conventions as `tests/extract_version.rs` and
//! `tests/lineage_followups.rs` (design decision D3): zero external test
//! crates, RAII temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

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
        let path = std::env::temp_dir().join(format!("raki-inbox-fix-{tag}-{pid}-{nanos}-{seq}"));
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

/// Build a minimal root with two known handles in alignment.toml
/// and one REQ doc (owned by `@alice`). This is enough surface for both
/// `--inbox @alice` (resolves) and `--inbox @unknown` (no match) flows.
fn build_requirements_root(tag: &str) -> TempDirGuard {
    let tmp = TempDirGuard::new(tag);
    let root = tmp.path();
    write_file(
        root,
        "raki/alignment.toml",
        "[owners.alice]\nhandle=\"@alice\"\nemail=\"maintainer@example.invalid\"\n\
         [owners.ad]\nhandle=\"@ad\"\nemail=\"ad@example.invalid\"\n",
    );
    // REQ owned by @alice, missing required sections → owner-routed
    // MissingRequiredSection findings populate diagnostics for @alice.
    write_file(
        root,
        "raki/requirements/REQ-RAKI-201-alice.md",
        "---\nid: REQ-RAKI-201\ntitle: T\nstatus: draft\nscope: raki\n\
         priority: high\nowner: \"@alice\"\naudience: [a]\noutcome: o\n\
         ---\n\n## Summary\n",
    );
    tmp
}

#[test]
fn inbox_unknown_json_envelope_has_empty_email_and_unresolved_token() {
    // Wave 4 review fix-wave (adversary conf 87 + PM conf 86 consensus):
    // the Tier 1 `inbox.email` contract says "canonical email key".
    // Before the fix, the `--inbox @unknown` None arm called
    // `filter_report_for_inbox(&mut report, token, None, …)` passing
    // the raw operator token as the `email` argument, so the envelope
    // emitted `"email": "@unknown"` — a contract violation.
    //
    // After the fix:
    //   - `inbox.email == ""` (sentinel — see `unresolved_token`)
    //   - `inbox.handle == null`
    //   - `inbox.unresolved_token == "@unknown"` (new Tier 2 additive)
    let tmp = build_requirements_root("unknown-json");
    let root = tmp.path().to_str().unwrap();
    let out = run(&[
        "ingest", "--root", root, "--inbox", "@unknown", "--format", "json",
    ]);
    // Presence band 0 — operator asked for an unknown person; the
    // structured envelope is the soft-miss response (no findings).
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    // Stderr warning still fires.
    assert!(
        out.stderr
            .contains("--inbox `@unknown` not found in alignment.toml"),
        "stderr must carry the unresolved warning; got: {}",
        out.stderr
    );
    // JSON shape:
    //   "email" is the empty string, NOT the raw operator token.
    assert!(
        out.stdout.contains("\"email\":\"\""),
        "inbox.email must be the empty sentinel; got: {}",
        out.stdout
    );
    // Regression witness — the pre-fix bug emitted the raw token here.
    assert!(
        !out.stdout.contains("\"email\":\"@unknown\""),
        "inbox.email must NOT carry the raw operator token (Tier 1 \
         contract violation); got: {}",
        out.stdout
    );
    //   "handle" is null.
    assert!(
        out.stdout.contains("\"handle\":null"),
        "inbox.handle must be null on unresolved; got: {}",
        out.stdout
    );
    //   "unresolved_token" carries the raw token (Tier 2 additive).
    assert!(
        out.stdout.contains("\"unresolved_token\":\"@unknown\""),
        "inbox.unresolved_token must carry the raw operator token; got: {}",
        out.stdout
    );
}

#[test]
fn inbox_unknown_table_shows_unresolved_marker() {
    // The in-band table view must surface the soft-miss reason to the
    // operator so they don't have to cross-reference stderr — Wave 4
    // review fix-wave acceptance line:
    //   "Inbox for @unknown [UNRESOLVED — not in alignment.toml; 0 findings]"
    let tmp = build_requirements_root("unknown-table");
    let root = tmp.path().to_str().unwrap();
    let out = run(&["ingest", "--root", root, "--inbox", "@unknown"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert!(
        out.stdout
            .contains("Inbox for @unknown [UNRESOLVED — not in alignment.toml; 0 findings]"),
        "table view must show the UNRESOLVED in-band marker; got: {}",
        out.stdout
    );
    // The resolved-shape header MUST NOT appear (defensive: pre-fix
    // would have emitted `Inbox for (no handle) <@unknown>` — a
    // confusing mixed shape).
    assert!(
        !out.stdout.contains("<@unknown>"),
        "table view must NOT emit the raw token wrapped as an email; got: {}",
        out.stdout
    );
}

#[test]
fn inbox_resolved_shape_unchanged_by_fix_wave() {
    // Backward-compat pin: the resolved-shape envelope (handle + email
    // both populated, no `unresolved_token` key) is byte-identical to
    // the pre-Wave-4-fix-wave wire. Tier 2 additive means the new key
    // is OMITTED entirely when None.
    let tmp = build_requirements_root("resolved");
    let root = tmp.path().to_str().unwrap();
    let out = run(&[
        "ingest", "--root", root, "--inbox", "@alice", "--format", "json",
    ]);
    assert_eq!(out.code, 1, "stderr: {}", out.stderr); // owner-routed findings present → presence-band 1
    assert!(out.stdout.contains("\"handle\":\"@alice\""));
    assert!(out
        .stdout
        .contains("\"email\":\"maintainer@example.invalid\""));
    // Critical: the resolved shape must NOT carry the new key.
    assert!(
        !out.stdout.contains("\"unresolved_token\""),
        "resolved-shape envelope must omit unresolved_token; got: {}",
        out.stdout
    );
}

#[test]
fn inbox_duplicate_flag_emits_warning_and_uses_last_value() {
    // Wave 4 review fix-wave (adversary conf 82): duplicate `--inbox`
    // used to silently last-wins. CI scripts assembling flags from
    // multiple sources hit silent data-loss. The fix mirrors the
    // pattern used for `--format` / `--emit-reqspec`: warn on
    // overwrite, then proceed with the last value.
    let tmp = build_requirements_root("dup-inbox");
    let root = tmp.path().to_str().unwrap();
    let out = run(&[
        "ingest", "--root", root, "--inbox", "@alice", "--inbox", "@ad", "--format", "json",
    ]);
    // Warning fires regardless of the final value's resolution outcome.
    assert!(
        out.stderr
            .contains("--inbox specified more than once; using last value `@ad`"),
        "duplicate --inbox must emit the last-wins warning; stderr: {}",
        out.stderr
    );
    // Last value wins → the envelope reflects `@ad` (ad@example.invalid),
    // NOT `@alice` (maintainer@example.invalid).
    assert!(
        out.stdout.contains("\"handle\":\"@ad\""),
        "last --inbox value must win (handle); stdout: {}",
        out.stdout
    );
    assert!(
        out.stdout.contains("\"email\":\"ad@example.invalid\""),
        "last --inbox value must win (email); stdout: {}",
        out.stdout
    );
    // Regression witness — the first value's email must NOT appear.
    assert!(
        !out.stdout
            .contains("\"email\":\"maintainer@example.invalid\""),
        "first --inbox value must be discarded; stdout: {}",
        out.stdout
    );
}
