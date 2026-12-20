//! Process tests of current `raki rank`, `raki drift` and `raki drift --from A --to B`
//! behaviour that the claims of self-reversal
//! step 7, batch 2 (issue #253) state and no other process test showed. No
//! product code was changed for them: each test pins what the binary already
//! does.
//!
//! * `rank`: a spec with no claim prints `(none)` under both sections, and an
//!   unknown flag is a usage error;
//! * `drift`: the table rows and footer, the bare JSON array, and the error
//!   code 2;
//! * `drift --from A --to B`: exit 1 on a changed or removed doc, the table summary lines,
//!   and the error code 2.
//!
//! Same style as `tests/drift_declared.rs`: zero external test crates, RAII
//! temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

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
        let path = std::env::temp_dir().join(format!("raki-step7b2-{tag}-{pid}-{nanos}-{seq}"));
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

fn fixture(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
        .to_str()
        .expect("utf8 path")
        .to_owned()
}

/// Assert that every argument list exits with `code`, prints nothing on
/// stdout and says something on stderr.
fn assert_refused(cwd: &Path, lists: &[&[&str]], code: i32) {
    for args in lists {
        let r = run_in(cwd, args);
        assert_eq!(
            r.code,
            code,
            "`raki {}`:\nstdout={}\nstderr={}",
            args.join(" "),
            r.stdout,
            r.stderr
        );
        assert!(
            r.stdout.is_empty(),
            "`raki {}`: {}",
            args.join(" "),
            r.stdout
        );
        assert!(!r.stderr.trim().is_empty(), "`raki {}`", args.join(" "));
    }
}

// ---------------------------------------------------------------------------
// raki rank
// ---------------------------------------------------------------------------

/// A spec with no claim prints both section headers, each followed by
/// `  (none)`, and exits 0.
#[test]
fn rank_spec_without_claims_prints_none_in_both_sections() {
    let tmp = TempDirGuard::new("rank-empty");
    write_file(tmp.path(), "empty.reqspec", "module empty\n");
    let r = run_in(tmp.path(), &["rank", "empty.reqspec"]);
    assert_eq!(r.code, 0, "stderr={}", r.stderr);
    assert_eq!(r.stdout, "constraints:\n  (none)\noptimized:\n  (none)\n");
}

/// In the `--fixture` form an argument other than `--fixture <path>` is a
/// usage error: exit 2, nothing on stdout.
#[test]
fn rank_unknown_flag_is_a_usage_error() {
    let tmp = TempDirGuard::new("rank-usage");
    let fx = fixture("rank-demo.raki");
    assert_refused(
        tmp.path(),
        &[&["rank", "--bogus"], &["rank", "--fixture", &fx, "--bogus"]],
        2,
    );
}

// ---------------------------------------------------------------------------
// raki drift
// ---------------------------------------------------------------------------

const DRIFT_BODY: &str = "{\"schema\":1,\"invariants\":[\
    {\"invariant_id\":\"REQ-INV-001\",\"status\":\"missing\",\"evidence\":\"gone\",\"location\":\"(target)\",\"severity\":\"high\"},\
    {\"invariant_id\":\"REQ-INV-003\",\"status\":\"matched\",\"evidence\":\"ok\",\"location\":\"src/z.rs:3\",\"severity\":\"info\"}\
    ],\"candidates\":[]}";

/// The table form prints one row per `invariants` entry,
/// `<glyph> <id>  <status>   <location>`, then the count footer; the JSON
/// form prints the bare array of the rows, matched ones included, and no
/// footer. Both exit 1 because one row is not `matched`.
#[test]
fn drift_prints_table_rows_with_footer_and_a_bare_json_array() {
    let tmp = TempDirGuard::new("drift-output");
    write_file(tmp.path(), "up/src/lib.rs", "//! up\n");
    write_file(tmp.path(), "tg/.hueraki/port/drift.json", DRIFT_BODY);

    let table = run_in(tmp.path(), &["drift", "--upstream", "up", "--target", "tg"]);
    assert_eq!(table.code, 1, "stderr={}", table.stderr);
    assert_eq!(
        table.stdout,
        "✗ REQ-INV-001  missing   (target)\n\
         ✓ REQ-INV-003  matched   src/z.rs:3\n\
         drift: 1 row(s) with status != matched\n"
    );

    let json = run_in(
        tmp.path(),
        &[
            "drift",
            "--upstream",
            "up",
            "--target",
            "tg",
            "--format",
            "json",
        ],
    );
    assert_eq!(json.code, 1, "stderr={}", json.stderr);
    assert_eq!(
        json.stdout,
        "[{\"invariant_id\":\"REQ-INV-001\",\"status\":\"missing\",\"evidence\":\"gone\",\"location\":\"(target)\",\"severity\":\"high\"},\
         {\"invariant_id\":\"REQ-INV-003\",\"status\":\"matched\",\"evidence\":\"ok\",\"location\":\"src/z.rs:3\",\"severity\":\"info\"}]\n"
    );
}

/// Usage errors exit 2, an `--upstream` that does not exist exits 2 and a
/// `drift.json` that cannot be read (here: a directory) exits 2; each with
/// nothing on stdout.
#[test]
fn drift_usage_upstream_and_read_errors_exit_2() {
    let tmp = TempDirGuard::new("drift-errors");
    write_file(tmp.path(), "up/src/lib.rs", "//! up\n");
    write_file(tmp.path(), "tg/.hueraki/port/drift.json", DRIFT_BODY);
    std::fs::create_dir_all(tmp.path().join("dir/.hueraki/port/drift.json"))
        .expect("mkdir drift.json dir");
    assert_refused(
        tmp.path(),
        &[
            &["drift", "--target", "tg"],
            &["drift", "--upstream", "up"],
            &[
                "drift",
                "--upstream",
                "up",
                "--target",
                "tg",
                "--format",
                "xml",
            ],
            &["drift", "--upstream", "up", "--target", "tg", "--format"],
            &[
                "drift",
                "--upstream",
                "up",
                "--target",
                "tg",
                "--target",
                "tg",
            ],
        ],
        2,
    );
    assert_refused(
        tmp.path(),
        &[&["drift", "--upstream", "no-such-dir", "--target", "tg"]],
        2,
    );
    assert_refused(
        tmp.path(),
        &[&["drift", "--upstream", "up", "--target", "dir"]],
        2,
    );
}

// ---------------------------------------------------------------------------
// raki drift --from A --to B
// ---------------------------------------------------------------------------

/// An ingest snapshot with the given doc ids (comma-separated JSON strings)
/// and diagnostics (comma-separated JSON objects).
fn snapshot(docs: &str, diagnostics: &str) -> String {
    format!(
        "{{\"fatal\":null,\"discovery\":{{\"total\":0,\"req\":0,\"dec\":0,\"res\":0,\"des\":0,\
         \"files_visited\":0,\"noncanonical_skipped\":0,\"docs\":[{docs}]}},\
         \"owners\":{{\"directory\":{{}},\"unresolved\":[]}},\
         \"priorities\":{{\"map\":{{}},\"rows\":[]}},\"diagnostics\":[{diagnostics}]}}"
    )
}

const ONE_FINDING: &str = "{\"file\":\"/r/REQ-RAKI-001-x.md\",\"line\":3,\"severity\":\"error\",\
     \"kind\":\"k\",\"message\":\"m\",\"resolved_owner\":null}";

/// Identical snapshots exit 0; a doc whose findings changed and a removed doc
/// each exit 1. The table form starts with `raki drift --from A --to B` and carries the
/// `Discovery:` and `Diagnostics:` summary lines.
#[test]
fn diff_exits_0_without_delta_and_1_on_a_changed_or_removed_doc() {
    let tmp = TempDirGuard::new("diff-delta");
    write_file(tmp.path(), "a.json", &snapshot("\"REQ-RAKI-001\"", ""));
    write_file(
        tmp.path(),
        "b.json",
        &snapshot("\"REQ-RAKI-001\"", ONE_FINDING),
    );
    write_file(
        tmp.path(),
        "c.json",
        &snapshot("\"REQ-RAKI-001\",\"REQ-RAKI-002\"", ""),
    );

    let same = run_in(tmp.path(), &["drift", "--from", "a.json", "--to", "a.json"]);
    assert_eq!(same.code, 0, "stderr={}", same.stderr);
    assert_eq!(
        same.stdout,
        "raki drift\n  left:  a.json\n  right: a.json\n\n\
         Discovery: +0 added / -0 removed / ~0 changed / =1 unchanged\n\n\
         Diagnostics: +0 added / -0 removed (net +0)\n"
    );

    let changed = run_in(tmp.path(), &["drift", "--from", "a.json", "--to", "b.json"]);
    assert_eq!(changed.code, 1, "stderr={}", changed.stderr);
    assert!(
        changed.stdout.contains(
            "Discovery: +0 added / -0 removed / ~1 changed / =0 unchanged\n  ~ REQ-RAKI-001\n"
        ),
        "{}",
        changed.stdout
    );
    assert!(
        changed
            .stdout
            .contains("Diagnostics: +1 added / -0 removed (net +1)\n"),
        "{}",
        changed.stdout
    );

    let removed = run_in(
        tmp.path(),
        &[
            "drift", "--from", "c.json", "--to", "a.json", "--format", "json",
        ],
    );
    assert_eq!(removed.code, 1, "stderr={}", removed.stderr);
    assert_eq!(
        removed.stdout,
        "{\"left\":\"c.json\",\"right\":\"a.json\",\
         \"discovery\":{\"added\":[],\"removed\":[\"REQ-RAKI-002\"],\"changed\":[],\"unchanged\":1},\
         \"diagnostics\":{\"added\":[],\"removed\":[],\"summary\":{\"added\":0,\"removed\":0,\"net\":0}}}\n"
    );
}

/// Usage errors exit 2, a missing input 2, a malformed input 2 and an
/// input that cannot be read (here: a directory) 2; each with nothing on
/// stdout.
#[test]
fn diff_input_errors_exit_2() {
    let tmp = TempDirGuard::new("diff-errors");
    write_file(tmp.path(), "a.json", &snapshot("", ""));
    write_file(tmp.path(), "bad.json", "{bad");
    std::fs::create_dir_all(tmp.path().join("dir.json")).expect("mkdir dir.json");
    assert_refused(
        tmp.path(),
        &[
            &["drift", "--from"],
            &["drift", "--from", "a.json"],
            &["drift", "--to", "a.json"],
            &["drift", "--from", "a.json", "--to", "a.json", "a.json"],
            &["drift", "--from", "a.json", "--to", "a.json", "--bogus"],
            &["drift", "--from", "a.json", "--to", "a.json", "--format"],
            &[
                "drift", "--from", "a.json", "--to", "a.json", "--format", "xml",
            ],
        ],
        2,
    );
    assert_refused(
        tmp.path(),
        &[
            &["drift", "--from", "a.json", "--to", "missing.json"],
            &["drift", "--from", "missing.json", "--to", "a.json"],
        ],
        2,
    );
    assert_refused(
        tmp.path(),
        &[
            &["drift", "--from", "bad.json", "--to", "a.json"],
            &["drift", "--from", "a.json", "--to", "bad.json"],
        ],
        2,
    );
    assert_refused(
        tmp.path(),
        &[&["drift", "--from", "dir.json", "--to", "a.json"]],
        2,
    );
}
