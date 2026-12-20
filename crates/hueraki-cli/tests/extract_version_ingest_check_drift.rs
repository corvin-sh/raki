//! Process tests of current `raki extract-version`, `raki ingest` and
//! `raki drift --gate` behaviour that the claims of self-reversal step 7,
//! batch 3 (issue #254) state and no other process test showed. No product
//! code was changed for them: each test pins what the binary already does.
//!
//! * `extract-version`: with OUT-PATH the spec goes to the file and stdout
//!   stays empty; a code root that is a file exits 2 and an OUT-PATH that
//!   cannot be written exits 2;
//! * `ingest`: exit 0 without and 1 with diagnostics, the table title, the
//!   single-line JSON object, the usage errors (64), a fatal root (73), the
//!   `--emit-reqspec` projection and the `--per-owner-aggregate` section;
//! * `drift --gate`: the table and JSON output, a removed doc without a
//!   status under both thresholds, and the usage and read errors.
//!
//! Same style as `tests/why_rank_resolve_drift_diff.rs`: zero external test
//! crates, RAII temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

#![forbid(unsafe_code)]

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
        let path = std::env::temp_dir().join(format!("raki-step7b3-{tag}-{pid}-{nanos}-{seq}"));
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

/// A requirements root with one REQ doc under `foo/requirements/`. `status`
/// is the frontmatter status line, or `None` for a doc without one.
fn write_requirements_root(root: &Path, id: &str, status: Option<&str>) {
    let status_line = status.map(|s| format!("status: {s}\n")).unwrap_or_default();
    write_file(
        root,
        &format!("foo/requirements/{id}-x.md"),
        &format!(
            "---\nid: {id}\ntitle: T\n{status_line}scope: foo\npriority: high\n\
             owner: \"@ad\"\naudience: [x]\noutcome: o\n---\n\n## Summary\n"
        ),
    );
}

/// `raki ingest --root <root> --format json --no-cache` run in `dir`,
/// written to `dir/<name>`.
fn snapshot(dir: &Path, root: &str, name: &str) {
    let run = run_in(
        dir,
        &["ingest", "--root", root, "--format", "json", "--no-cache"],
    );
    assert!(run.code == 0 || run.code == 1, "stderr: {}", run.stderr);
    write_file(dir, name, &run.stdout);
}

// ---------------------------------------------------------------------------
// extract-version
// ---------------------------------------------------------------------------

#[test]
fn extract_version_out_path_gets_the_spec_and_stdout_stays_empty() {
    let tmp = TempDirGuard::new("ev-out");
    let dir = tmp.path();
    write_file(dir, "code/lib.rs", "//! REQ-RAKI-001 — x\nfn x() {}\n");

    let printed = run_in(dir, &["extract-version", "code"]);
    assert_eq!(printed.code, 0, "stderr: {}", printed.stderr);
    assert!(printed.stdout.starts_with("module "), "{}", printed.stdout);
    assert!(printed.stderr.contains("extracting from code..."));
    assert!(printed.stderr.contains("found 1 claims across 1 files"));

    let written = run_in(dir, &["extract-version", "code", "out.reqspec"]);
    assert_eq!(written.code, 0, "stderr: {}", written.stderr);
    assert_eq!(written.stdout, "", "stdout must be empty with OUT-PATH");
    assert!(written.stderr.contains("found 1 claims across 1 files"));
    let file = std::fs::read_to_string(dir.join("out.reqspec")).expect("OUT-PATH written");
    assert_eq!(file, printed.stdout);
}

#[test]
fn extract_version_file_root_exits_66_and_unwritable_out_path_exits_73() {
    let tmp = TempDirGuard::new("ev-err");
    let dir = tmp.path();
    write_file(dir, "code/lib.rs", "//! REQ-RAKI-001 — x\nfn x() {}\n");
    std::fs::create_dir_all(dir.join("taken")).expect("mkdir");

    let file_root = run_in(dir, &["extract-version", "code/lib.rs"]);
    assert_eq!(file_root.code, 2, "stderr: {}", file_root.stderr);
    assert!(file_root.stderr.contains("is not a readable directory"));
    assert_eq!(file_root.stdout, "");

    let unwritable = run_in(dir, &["extract-version", "code", "taken"]);
    assert_eq!(unwritable.code, 2, "stderr: {}", unwritable.stderr);
    assert!(
        unwritable
            .stderr
            .contains("raki extract-version: cannot write taken"),
        "stderr: {}",
        unwritable.stderr
    );
    assert_eq!(unwritable.stdout, "");
}

// ---------------------------------------------------------------------------
// ingest
// ---------------------------------------------------------------------------

#[test]
fn ingest_exits_0_without_and_1_with_diagnostics() {
    let tmp = TempDirGuard::new("in-band");
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("empty")).expect("mkdir");
    write_requirements_root(&dir.join("docs"), "REQ-FOO-001", Some("approved"));

    let clean = run_in(dir, &["ingest", "--root", "empty", "--format", "json"]);
    assert_eq!(clean.code, 0, "stderr: {}", clean.stderr);
    assert!(
        clean.stdout.contains("\"diagnostics\":[]"),
        "{}",
        clean.stdout
    );

    let findings = run_in(dir, &["ingest", "--root", "docs"]);
    assert_eq!(findings.code, 1, "stderr: {}", findings.stderr);
    assert!(
        findings
            .stdout
            .contains("[missing-required-section] REQ missing required section"),
        "{}",
        findings.stdout
    );
}

#[test]
fn ingest_table_title_and_single_line_json_object() {
    let tmp = TempDirGuard::new("in-out");
    let dir = tmp.path();
    write_requirements_root(&dir.join("docs"), "REQ-FOO-001", Some("approved"));

    let table = run_in(dir, &["ingest", "--root", "docs"]);
    assert_eq!(table.code, 1, "stderr: {}", table.stderr);
    assert_eq!(
        table.stdout.lines().next(),
        Some("raki ingest — REQ-RAKI-001 Wave 1")
    );

    let json = run_in(dir, &["ingest", "--root", "docs", "--format", "json"]);
    assert_eq!(json.code, 1, "stderr: {}", json.stderr);
    assert_eq!(json.stdout.lines().count(), 1, "{}", json.stdout);
    assert!(json.stdout.ends_with("}\n"), "{}", json.stdout);
    assert!(
        json.stdout.starts_with("{\"fatal\":null,\"discovery\":{"),
        "{}",
        json.stdout
    );
    let owners = json.stdout.find("\"owners\":").expect("owners key");
    let priorities = json.stdout.find("\"priorities\":").expect("priorities key");
    let diagnostics = json
        .stdout
        .find("\"diagnostics\":")
        .expect("diagnostics key");
    assert!(owners < priorities && priorities < diagnostics);
}

#[test]
fn ingest_usage_errors_exit_2_with_empty_stdout() {
    let tmp = TempDirGuard::new("in-usage");
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("empty")).expect("mkdir");
    let cases: &[&[&str]] = &[
        &["ingest"],
        &["ingest", "--bogus"],
        &["ingest", "--root"],
        &["ingest", "--root", "empty", "extra"],
        &["ingest", "--root", "empty", "--format", "xml"],
        &["ingest", "--root", "empty", "--format"],
        &["ingest", "--root", "empty", "--emit-reqspec"],
        &["ingest", "--root", "empty", "--inbox"],
    ];
    for args in cases {
        let run = run_in(dir, args);
        assert_eq!(run.code, 2, "{args:?}: stderr: {}", run.stderr);
        assert_eq!(run.stdout, "", "{args:?}");
        assert!(
            run.stderr.starts_with("raki ingest: "),
            "{args:?}: {}",
            run.stderr
        );
    }
}

#[path = "support/envelope.rs"]
mod envelope;

#[test]
fn ingest_fatal_root_exits_73_with_empty_stdout() {
    let tmp = TempDirGuard::new("in-fatal");
    let dir = tmp.path();
    write_file(dir, "plain.txt", "not a directory\n");
    for root in ["missing", "plain.txt"] {
        for format in ["table", "json"] {
            let run = run_in(dir, &["ingest", "--root", root, "--format", format]);
            assert_eq!(run.code, 2, "{root} {format}: stderr: {}", run.stderr);
            if format == "json" {
                // ADR-0031 section 3: the error envelope, not the ingest JSON.
                envelope::assert_error_envelope(&run.stdout, "ingest", "io_error", "io");
            } else {
                assert_eq!(run.stdout, "", "{root} {format}");
            }
            assert!(run.stderr.starts_with("raki ingest: "), "{}", run.stderr);
        }
    }
}

#[test]
fn ingest_emit_reqspec_writes_a_projection_that_parses() {
    let tmp = TempDirGuard::new("in-emit");
    let dir = tmp.path();
    write_requirements_root(&dir.join("docs"), "REQ-FOO-001", Some("approved"));
    let plain = run_in(dir, &["ingest", "--root", "docs", "--no-cache"]);
    let emit = run_in(
        dir,
        &[
            "ingest",
            "--root",
            "docs",
            "--no-cache",
            "--emit-reqspec",
            "projection.reqspec",
        ],
    );
    assert_eq!(emit.code, plain.code, "stderr: {}", emit.stderr);
    assert_eq!(emit.stdout, plain.stdout);
    let text = std::fs::read_to_string(dir.join("projection.reqspec")).expect("projection");
    let doc = hueraki_spec::parse_reqspec(&text).expect("projection parses");
    assert!(!doc.claims.is_empty(), "{text}");
}

#[test]
fn ingest_per_owner_aggregate_adds_the_owner_aggregates_section() {
    let tmp = TempDirGuard::new("in-agg");
    let dir = tmp.path();
    write_file(
        dir,
        "root/raki/alignment.toml",
        "[owners.alice]\nhandle=\"@alice\"\nemail=\"maintainer@example.invalid\"\n",
    );
    write_file(
        dir,
        "root/raki/requirements/REQ-RAKI-201-alice.md",
        "---\nid: REQ-RAKI-201\ntitle: T\nstatus: draft\nscope: raki\n\
         priority: high\nowner: \"@alice\"\naudience: [a]\noutcome: o\n\
         ---\n\n## Summary\n",
    );

    let without = run_in(dir, &["ingest", "--root", "root", "--format", "json"]);
    assert!(!without.stdout.contains("\"owner_aggregates\""));

    let json = run_in(
        dir,
        &[
            "ingest",
            "--root",
            "root",
            "--per-owner-aggregate",
            "--format",
            "json",
        ],
    );
    assert_eq!(json.code, 1, "stderr: {}", json.stderr);
    assert!(
        json.stdout
            .contains("\"owner_aggregates\":{\"maintainer@example.invalid\":{\"total\":"),
        "{}",
        json.stdout
    );

    let table = run_in(dir, &["ingest", "--root", "root", "--per-owner-aggregate"]);
    assert_eq!(table.code, 1, "stderr: {}", table.stderr);
    assert!(table
        .stdout
        .contains("Owner aggregates:\n  maintainer@example.invalid: "));
}

// ---------------------------------------------------------------------------
// drift --gate
// ---------------------------------------------------------------------------

#[test]
fn check_drift_table_and_json_name_the_paths_threshold_and_evidence() {
    let tmp = TempDirGuard::new("cd-out");
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("empty")).expect("mkdir");
    write_requirements_root(&dir.join("docs"), "REQ-FOO-001", Some("approved"));
    snapshot(dir, "empty", "em.json");
    snapshot(dir, "docs", "ap.json");

    let clean = run_in(
        dir,
        &["drift", "--gate", "--from", "em.json", "--to", "em.json"],
    );
    assert_eq!(clean.code, 0, "stderr: {}", clean.stderr);
    assert_eq!(
        clean.stdout,
        "raki drift --gate\n  left:      em.json\n  right:     em.json\n  \
         threshold: strict\n\nno drift regression detected\n"
    );

    let clean_json = run_in(
        dir,
        &[
            "drift", "--gate", "--from", "em.json", "--to", "em.json", "--format", "json",
        ],
    );
    assert_eq!(clean_json.code, 0, "stderr: {}", clean_json.stderr);
    assert_eq!(
        clean_json.stdout,
        "{\"left\":\"em.json\",\"right\":\"em.json\",\"threshold\":\"strict\",\
         \"regression\":false,\"new_error_findings\":[],\"removed_locked_docs\":[]}\n"
    );

    let removed = run_in(
        dir,
        &["drift", "--gate", "--from", "ap.json", "--to", "em.json"],
    );
    assert_eq!(removed.code, 1, "stderr: {}", removed.stderr);
    assert!(
        removed.stdout.contains(
            "DRIFT REGRESSION DETECTED\n\nRemoved approved/done docs (1):\n  \
             - REQ-FOO-001 (was status=approved)\n"
        ),
        "{}",
        removed.stdout
    );

    let removed_json = run_in(
        dir,
        &[
            "drift", "--gate", "--from", "ap.json", "--to", "em.json", "--format", "json",
        ],
    );
    assert_eq!(removed_json.code, 1, "stderr: {}", removed_json.stderr);
    assert!(
        removed_json.stdout.contains(
            "\"regression\":true,\"new_error_findings\":[],\
             \"removed_locked_docs\":[{\"id\":\"REQ-FOO-001\",\"status\":\"approved\"}]}"
        ),
        "{}",
        removed_json.stdout
    );
}

#[test]
fn check_drift_removed_doc_without_status_never_trips() {
    let tmp = TempDirGuard::new("cd-unknown");
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("empty")).expect("mkdir");
    write_requirements_root(&dir.join("docs"), "REQ-FOO-003", None);
    snapshot(dir, "empty", "em.json");
    snapshot(dir, "docs", "ns.json");
    let ns = std::fs::read_to_string(dir.join("ns.json")).expect("snapshot");
    assert!(ns.contains("\"doc_statuses\":{\"REQ-FOO-003\":\"unknown\"}"));

    for threshold in ["strict", "relaxed"] {
        let run = run_in(
            dir,
            &[
                "drift",
                "--gate",
                "--from",
                "ns.json",
                "--to",
                "em.json",
                "--threshold",
                threshold,
            ],
        );
        assert_eq!(run.code, 0, "{threshold}: {}", run.stdout);
        assert!(run.stdout.contains("no drift regression detected"));
    }

    // The other way round the doc's missing `status` is a new error
    // finding, which trips both thresholds.
    for threshold in ["strict", "relaxed"] {
        let run = run_in(
            dir,
            &[
                "drift",
                "--gate",
                "--from",
                "em.json",
                "--to",
                "ns.json",
                "--threshold",
                threshold,
            ],
        );
        assert_eq!(run.code, 1, "{threshold}: {}", run.stdout);
        assert!(
            run.stdout.contains("New error findings (1):"),
            "{}",
            run.stdout
        );
    }
}

#[test]
fn check_drift_usage_and_read_errors_exit_2() {
    let tmp = TempDirGuard::new("cd-err");
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("empty")).expect("mkdir");
    std::fs::create_dir_all(dir.join("adir")).expect("mkdir");
    snapshot(dir, "empty", "a.json");
    write_file(dir, "bad.json", "{x");

    let cases: &[(&[&str], i32)] = &[
        (&["drift", "--gate"], 2),
        (&["drift", "--gate", "--from", "a.json"], 2),
        (&["drift", "--gate", "--to", "a.json"], 2),
        (
            &[
                "drift", "--gate", "--from", "a.json", "--to", "a.json", "a.json",
            ],
            2,
        ),
        (
            &[
                "drift", "--gate", "--from", "a.json", "--to", "a.json", "--bogus",
            ],
            2,
        ),
        (
            &[
                "drift",
                "--gate",
                "--from",
                "a.json",
                "--to",
                "a.json",
                "--threshold",
            ],
            2,
        ),
        (
            &[
                "drift",
                "--gate",
                "--from",
                "a.json",
                "--to",
                "a.json",
                "--threshold",
                "wild",
            ],
            2,
        ),
        (
            &[
                "drift", "--gate", "--from", "a.json", "--to", "a.json", "--format",
            ],
            2,
        ),
        (
            &[
                "drift", "--gate", "--from", "a.json", "--to", "a.json", "--format", "xml",
            ],
            2,
        ),
        (
            &["drift", "--gate", "--from", "bad.json", "--to", "a.json"],
            2,
        ),
        (
            &["drift", "--gate", "--from", "a.json", "--to", "bad.json"],
            2,
        ),
        (
            &["drift", "--gate", "--from", "nope.json", "--to", "a.json"],
            2,
        ),
        (
            &["drift", "--gate", "--from", "a.json", "--to", "nope.json"],
            2,
        ),
        (&["drift", "--gate", "--from", "adir", "--to", "a.json"], 2),
        (&["drift", "--gate", "--from", "a.json", "--to", "adir"], 2),
    ];
    for (args, code) in cases {
        let run = run_in(dir, args);
        assert_eq!(run.code, *code, "{args:?}: stderr: {}", run.stderr);
        assert_eq!(run.stdout, "", "{args:?}");
        assert!(
            run.stderr.starts_with("raki drift: "),
            "{args:?}: {}",
            run.stderr
        );
    }
}
