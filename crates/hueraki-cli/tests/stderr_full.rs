//! Integration tests for an unwritable stderr (issue #139).
//!
//! Writing to stderr must never panic (exit 101), even when stderr rejects
//! writes with ENOSPC (`/dev/full`). A failed stderr write is ignored, so each
//! command keeps its normal exit code, stdout output, and store effects, and
//! releases `.hueraki/store/store.lock` before exiting.
//!
//! `/dev/full` exists on Linux only. Zero external test crates; drives the
//! compiled `raki` binary via `env!("CARGO_BIN_EXE_raki")`.

#![forbid(unsafe_code)]
#![cfg(target_os = "linux")]

use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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
        let path = std::env::temp_dir().join(format!("raki-stderr-{tag}-{pid}-{nanos}-{seq}"));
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

const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
priority P1 = 1\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n\
requirement b\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n";

const SPEC_FILE: &str = "s.reqspec";

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn setup_workspace(tag: &str) -> TempDirGuard {
    let dir = TempDirGuard::new(tag);
    std::fs::write(dir.path().join(SPEC_FILE), SPEC).expect("write spec");
    dir
}

fn open_dev_full() -> std::fs::File {
    OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .expect("open /dev/full")
}

fn run_piped(cwd: &Path, args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .current_dir(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

fn run_stderr_full(cwd: &Path, args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .current_dir(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(open_dev_full())
        .output()
        .expect("spawn raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

#[test]
fn duplicate_invariant_add_exits_1_and_releases_lock_on_full_stderr() {
    let ws = setup_workspace("dup-inv-add");
    let dir = ws.path();
    let lock_path = dir.join(".hueraki/store/store.lock");

    let add_args = [
        "invariant",
        "add",
        "--id",
        "REQ-INV-001",
        "--claim",
        "claim_a",
        "--title",
        "first",
        "--spec",
        SPEC_FILE,
    ];

    let first = run_stderr_full(dir, &add_args);
    assert_eq!(first.code, 0, "first invariant add must succeed");
    assert!(!lock_path.exists(), "first add left store.lock");

    // Confirm duplicate-id writes an error line to stderr when writable.
    let open_dup = run_piped(dir, &add_args);
    assert_eq!(open_dup.code, 2, "expected duplicate exit 1");
    assert!(
        !open_dup.stderr.is_empty(),
        "expected duplicate invariant add to write to stderr"
    );
    assert!(!lock_path.exists());

    // Duplicate-id under /dev/full must exit 1 (not 101) and release store.lock.
    let full_dup = run_stderr_full(dir, &add_args);
    assert_eq!(full_dup.code, 2, "expected exit 1, got {}", full_dup.code);
    assert!(
        !lock_path.exists(),
        "store.lock must not remain after duplicate invariant add on /dev/full"
    );

    // Duplicate-id also exits 1 (not 101) and leaves no lock.
    let full_v2_dup = run_stderr_full(
        dir,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_a",
            "--title",
            "first",
            "--spec",
            SPEC_FILE,
        ],
    );
    assert_eq!(
        full_v2_dup.code, 2,
        "expected duplicate exit 1, got {}",
        full_v2_dup.code
    );
    assert!(!lock_path.exists(), "duplicate left store.lock");
}

#[test]
fn store_json_records_diagnostics_on_full_stderr() {
    let ws = setup_workspace("json-diag");
    let dir = ws.path();
    let lock_path = dir.join(".hueraki/store/store.lock");

    let seed = run_piped(
        dir,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_a",
            "--title",
            "seed",
            "--spec",
            SPEC_FILE,
        ],
    );
    assert_eq!(seed.code, 0, "seed failed: {}", seed.stderr);

    // Under --format json, `stderr_emit` must still record the
    // diagnostic line in `STORE_REPORT` even when stderr rejects the write.
    let args = [
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-MISSING",
        "--file",
        SPEC_FILE,
        "--lines",
        "1-1",
        "--by",
        "dev@example.com",
        "--format",
        "json",
    ];
    let open = run_piped(dir, &args);
    assert_eq!(
        open.code, 1,
        "expected open refusal exit 1: {}",
        open.stderr
    );
    assert!(
        !open.stderr.is_empty(),
        "expected lineage attach refusal to write to stderr"
    );

    let full = run_stderr_full(dir, &args);
    assert_eq!(full.code, 1, "expected exit 1, got {}", full.code);
    assert!(!lock_path.exists(), "store.lock left behind");
    assert_eq!(full.stdout, open.stdout);
    assert!(
        full.stdout.contains("\"schema\":\"raki.spec-report.v1\""),
        "stdout: {}",
        full.stdout
    );
    assert!(
        full.stdout.contains("\"status\":\"not_found\""),
        "stdout: {}",
        full.stdout
    );
    assert!(
        full.stdout.contains(
            "\"diagnostics\":[{\"kind\":\"not_found\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\""
        ) && full.stdout.contains("REQ-INV-MISSING"),
        "expected diagnostic recorded in JSON envelope: {}",
        full.stdout
    );
}

#[test]
fn unknown_command_exits_64_on_full_stderr() {
    let ws = setup_workspace("bogus-cmd");
    let dir = ws.path();

    let open = run_piped(dir, &["bogus"]);
    assert_eq!(open.code, 2, "expected usage exit 2: {}", open.stderr);
    assert!(
        !open.stderr.is_empty(),
        "expected unknown command to write to stderr"
    );

    let full = run_stderr_full(dir, &["bogus"]);
    assert_eq!(full.code, 2, "expected exit 2, got {}", full.code);
    assert!(full.stdout.is_empty(), "unexpected stdout: {}", full.stdout);
}

#[test]
fn both_stdout_and_stderr_full_exits_74_without_panic() {
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(open_dev_full())
        .stderr(open_dev_full())
        .output()
        .expect("spawn raki");
    assert_eq!(
        output.status.code(),
        Some(2),
        "expected exit 2 (`io_error`) when both stdout and stderr are /dev/full"
    );
}

#[test]
fn legacy_store_cleanup_warning_does_not_panic_on_full_stderr() {
    let ws = setup_workspace("legacy-warn");
    let dir = ws.path();
    let store_dir = dir.join(".hueraki/store");
    let lock_path = store_dir.join("store.lock");

    // Seed store.txt so Store::open reads it (ignoring legacy filenames).
    let first = run_piped(
        dir,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_a",
            "--title",
            "first",
            "--spec",
            SPEC_FILE,
        ],
    );
    assert_eq!(first.code, 0, "seed add failed: {}", first.stderr);

    // Place a directory at invariants.txt so Store::save's post-commit
    // remove_file hits EISDIR and emits its best-effort stderr warning.
    std::fs::create_dir_all(store_dir.join("invariants.txt")).expect("create blocking dir");

    let open = run_piped(
        dir,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-002",
            "--claim",
            "claim_b",
            "--title",
            "second",
            "--spec",
            SPEC_FILE,
        ],
    );
    assert_eq!(open.code, 0, "open save failed: {}", open.stderr);
    assert!(
        open.stderr.contains("hueraki-spec: warning"),
        "expected legacy unlink warning on stderr, got: {}",
        open.stderr
    );

    let full = run_stderr_full(
        dir,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-003",
            "--claim",
            "claim_b",
            "--title",
            "third",
            "--spec",
            SPEC_FILE,
        ],
    );
    assert_eq!(full.code, 0, "expected exit 0, got {}", full.code);
    assert!(!lock_path.exists(), "store.lock left behind after warning");
    let saved = std::fs::read_to_string(store_dir.join("store.txt")).expect("read store.txt");
    assert!(
        saved.contains("id: REQ-INV-003"),
        "store.txt missing REQ-INV-003"
    );
}
