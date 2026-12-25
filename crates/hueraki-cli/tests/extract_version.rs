//! Integration tests for `raki extract-version`.
//!
//! First file in any `tests/` directory in the workspace — explicit
//! convention deviation approved by design decision D3 (REQ-RAKI-002 W4
//! plan §2). Justification: the integration scenarios exercise the compiled
//! `raki` binary end-to-end (process spawn, stdout/stderr split, exit
//! codes) which cannot live as an inline `#[cfg(test)] mod tests` block
//! inside `main.rs`.
//!
//! Zero external test crates (no `assert_cmd`, no `tempfile`). RAII guard
//! cleans temp dirs, `env!("CARGO_BIN_EXE_raki")` resolves the binary path.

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
        let path = std::env::temp_dir().join(format!("raki-it-{tag}-{pid}-{nanos}-{seq}"));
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

#[test]
fn extract_version_empty_code_root_emits_valid_empty_frame() {
    let tmp = TempDirGuard::new("empty");
    let output = raki()
        .arg("extract-version")
        .arg(tmp.path())
        .output()
        .expect("spawn raki");
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8(output.stdout).expect("stdout utf8");
    let stderr = String::from_utf8(output.stderr).expect("stderr utf8");

    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(
        stdout.starts_with("module "),
        "expected reqspec frame; stdout: {stdout:?}"
    );
    // Round-trips through hueraki-spec parser → zero claims.
    let doc = hueraki_spec::parse_reqspec(&stdout).expect("parse stdout reqspec");
    assert_eq!(doc.claims.len(), 0);
    assert!(stderr.contains("extracting from"));
    assert!(stderr.contains("found 0 claims across 0 files"));
    // stderr/stdout split — warnings/progress never on stdout.
    assert!(
        !stdout.contains("extracting"),
        "stdout polluted with progress line: {stdout:?}"
    );
}

#[test]
fn extract_version_single_req_id_emits_claim() {
    let tmp = TempDirGuard::new("single");
    write_file(
        tmp.path(),
        "src/lib.rs",
        "//! REQ-RAKI-001 — walking skeleton\nfn x() {}\n",
    );
    let output = raki()
        .arg("extract-version")
        .arg(tmp.path())
        .output()
        .expect("spawn raki");
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8(output.stdout).expect("stdout utf8");
    let stderr = String::from_utf8(output.stderr).expect("stderr utf8");

    assert_eq!(code, 0, "stderr: {stderr}");
    let doc = hueraki_spec::parse_reqspec(&stdout).expect("parse stdout reqspec");
    assert!(
        !doc.claims.is_empty(),
        "expected ≥1 claim; stdout: {stdout}"
    );
    assert!(
        stdout.contains("REQ_RAKI_001"),
        "claim id absent; stdout: {stdout}"
    );
    assert!(stderr.contains("found"));
    assert!(stderr.contains("claims across"));
    assert!(!stdout.contains("extracting"));
}

#[test]
fn extract_version_missing_arg_exits_64() {
    let output = raki().arg("extract-version").output().expect("spawn raki");
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8(output.stdout).expect("stdout utf8");
    let stderr = String::from_utf8(output.stderr).expect("stderr utf8");
    assert_eq!(
        code, 2,
        "expected 2 (usage error); got {code}; stderr: {stderr}"
    );
    assert!(stderr.contains("missing"), "stderr: {stderr}");
    assert!(stdout.is_empty(), "stdout should be empty: {stdout:?}");
}

#[test]
fn extract_version_nonexistent_root_exits_66() {
    let output = raki()
        .arg("extract-version")
        .arg("/this/path/does/not/exist/raki-extract-test")
        .output()
        .expect("spawn raki");
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8(output.stdout).expect("stdout utf8");
    let stderr = String::from_utf8(output.stderr).expect("stderr utf8");
    assert_eq!(
        code, 2,
        "expected 2 (no input); got {code}; stderr: {stderr}"
    );
    assert!(
        stderr.contains("is not a readable directory"),
        "stderr: {stderr}"
    );
    assert!(stdout.is_empty(), "stdout should be empty: {stdout:?}");
}

#[test]
fn extract_version_with_manifest_and_codeowners_uses_manifest() {
    let tmp = TempDirGuard::new("manifest");
    let root = tmp.path();
    // Source file with a REQ-ID — picked up by the scanner.
    write_file(root, "src/lib.rs", "// REQ-RAKI-007 — manifest wins\n");
    // Manifest names alice as the owner of REQ-RAKI-007.
    write_file(
        root,
        "requirements.lock",
        "[[claim]]\n\
         id = \"REQ-RAKI-007\"\n\
         owner = \"alice\"\n",
    );
    // Alignment file maps alice → real email (so the emitted reqspec parses).
    write_file(
        root,
        ".hueraki/alignment.toml",
        "[alice]\nemail = \"alice@example.com\"\n[bob]\nemail = \"bob@example.com\"\n",
    );
    // CODEOWNERS would point to bob if used — manifest must win.
    write_file(root, ".github/CODEOWNERS", "*.rs @bob\n");
    let output = raki()
        .arg("extract-version")
        .arg(root)
        .output()
        .expect("spawn raki");
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8(output.stdout).expect("stdout utf8");
    let stderr = String::from_utf8(output.stderr).expect("stderr utf8");
    assert_eq!(code, 0, "stderr: {stderr}");

    let doc = hueraki_spec::parse_reqspec(&stdout).expect("parse stdout reqspec");
    assert!(
        !doc.claims.is_empty(),
        "expected ≥1 claim; stdout: {stdout}"
    );
    // The claim with id REQ_RAKI_007 should have alice as owner — confirm both
    // alice appears as owner of the claim and bob never appears in any owner
    // slot.
    let claim = doc
        .claims
        .iter()
        .find(|c| c.id.as_str() == "claim_REQ_RAKI_007")
        .expect("REQ_RAKI_007 claim emitted");
    assert!(
        claim.owner.email.contains("alice"),
        "expected alice as owner of REQ-RAKI-007; got: {}",
        claim.owner.email
    );
    assert!(
        !claim.owner.email.contains("bob"),
        "bob (CODEOWNERS) should be overridden by manifest: {}",
        claim.owner.email
    );
    assert!(!stdout.contains("extracting"));
}

#[test]
fn extract_version_manifest_claim_round_trips_as_accepted() {
    // W3-2 / DEFER-RAKI-W3-2: a claim authored in requirements.lock is
    // authoritative — the extractor emits `status accepted`, and the emitted
    // slice round-trips through the spec parser (which validates every claim).
    // Before the validator relaxation this would have been rejected as
    // `MissingAssertions`, forcing the prior `status proposed` workaround.
    let tmp = TempDirGuard::new("manifest-accepted");
    let root = tmp.path();
    write_file(root, "src/lib.rs", "// REQ-RAKI-042 — authoritative\n");
    write_file(
        root,
        "requirements.lock",
        "[[claim]]\n\
         id = \"REQ-RAKI-042\"\n\
         owner = \"alice\"\n",
    );
    write_file(
        root,
        ".hueraki/alignment.toml",
        "[alice]\nemail = \"alice@example.com\"\n",
    );
    let output = raki()
        .arg("extract-version")
        .arg(root)
        .output()
        .expect("spawn raki");
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8(output.stdout).expect("stdout utf8");
    let stderr = String::from_utf8(output.stderr).expect("stderr utf8");
    assert_eq!(code, 0, "stderr: {stderr}");

    // The emitted slice MUST carry the accepted status verbatim.
    assert!(
        stdout.contains("status accepted"),
        "manifest claim must emit accepted; stdout: {stdout}"
    );
    // And it MUST parse + validate (parse_reqspec validates every claim).
    let doc = hueraki_spec::parse_reqspec(&stdout).expect("accepted claim must parse + validate");
    let claim = doc
        .claims
        .iter()
        .find(|c| c.id.as_str() == "claim_REQ_RAKI_042")
        .expect("REQ_RAKI_042 emitted");
    assert_eq!(
        claim.status,
        hueraki_core::ClaimStatus::Accepted,
        "round-tripped claim must be Accepted"
    );
    assert_eq!(
        claim.kind,
        hueraki_core::ClaimKind::CodeContract,
        "extracted claims are code contracts"
    );
}

#[test]
fn extract_version_non_utf8_manifest_warns_and_continues() {
    // Regression for adversary cycle 1 🟡 #2 (2026-05-17): plan D4 requires
    // the CLI to emit a stderr diagnostic when `requirements.lock` is not
    // valid UTF-8; the original implementation silently dropped the read
    // error with `.ok()`. The CLI must still succeed (manifest is optional)
    // and the scanner must still pick up REQ-IDs from source files.
    let tmp = TempDirGuard::new("nonutf8");
    let root = tmp.path();
    write_file(root, "src/lib.rs", "// REQ-RAKI-001 — sentinel claim\n");
    // Write a UTF-16 BOM + bytes that are NOT valid UTF-8 (0xff 0xfe is
    // explicitly the UTF-16-LE BOM, which is invalid UTF-8).
    let manifest_path = root.join("requirements.lock");
    std::fs::write(&manifest_path, b"\xff\xfe\x00s\x00c\x00h\x00e\x00m\x00a")
        .expect("write non-utf8 manifest");

    let output = raki()
        .arg("extract-version")
        .arg(root)
        .output()
        .expect("spawn raki");
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8(output.stdout).expect("stdout utf8");
    let stderr = String::from_utf8(output.stderr).expect("stderr utf8");

    // CLI succeeds despite the malformed manifest — manifest is optional.
    assert_eq!(
        code, 0,
        "raki should still succeed with non-UTF-8 manifest; stderr: {stderr}"
    );
    // D4 contract: stderr must carry a diagnostic referencing UTF-8.
    assert!(
        stderr.contains("not valid UTF-8") || stderr.contains("UTF-8"),
        "expected UTF-8 warning in stderr; got: {stderr}"
    );
    // Scanner still works — claim from src/lib.rs is emitted on stdout.
    assert!(
        stdout.contains("REQ_RAKI_001"),
        "scanner should still find claim despite bad manifest; stdout: {stdout}"
    );
    // stdout/stderr split preserved — the warning must NOT pollute stdout.
    assert!(
        !stdout.contains("not valid UTF-8") && !stdout.contains("UTF-8"),
        "UTF-8 warning leaked onto stdout: {stdout}"
    );
}
