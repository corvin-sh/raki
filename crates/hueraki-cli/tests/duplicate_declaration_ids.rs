//! Process tests for issue #180: a `source`, `person` or `priority` id that a
//! spec declares twice is a parse error,
//! `duplicate <kind> "<id>" (first at line N)`.
//!
//! One test per kind. Each runs the compiled `raki` binary
//! (`env!("CARGO_BIN_EXE_raki")`) and checks the two ways `check` reports a
//! spec that does not parse: `raki check --coverage --spec` exits 2, plain
//! `raki check` exits 1 with status `parse_error`. A last test checks the
//! boundary of the rule: a claim name declared twice stays legal.
//!
//! Same style as `tests/closure_strict.rs`: zero external test crates, RAII
//! temp-dir guard.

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
        let path = std::env::temp_dir().join(format!("raki-dup-{tag}-{pid}-{nanos}-{seq}"));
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

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Run `raki <args>` with `cwd` as the working directory.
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

/// A spec with no repeated id and one claim. The declarations are on fixed
/// lines: `person al` on 2, `priority P0` on 5, `priority P1` on 6,
/// `source pol` on 7. The file has 16 lines, so a line appended to it is
/// line 17.
const SPEC: &str = "module m
person al {
  email = \"al@example.com\"
}
priority P0 = 0
priority P1 = 1
source pol = markdown(\"docs/policy.md\") lines 2..3
requirement a
  owner al
  priority P0
  source pol
{
  subject s.t
  must x.y == 1
}
# declarations appended by a test start on the next line
";

/// A workspace with `good.reqspec` ([`SPEC`]), `dup.reqspec` ([`SPEC`]
/// followed by `appended`) and a store in `store/` that is not empty: it
/// holds one invariant, linked to `claim_a` of the good spec.
fn workspace(tmp: &TempDirGuard, appended: &str) -> PathBuf {
    let ws = tmp.path().to_path_buf();
    std::fs::write(ws.join("good.reqspec"), SPEC).expect("write good.reqspec");
    std::fs::write(ws.join("dup.reqspec"), format!("{SPEC}{appended}")).expect("write dup.reqspec");
    let r = run_in(
        &ws,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_a",
            "--title",
            "guard",
            "--spec",
            "good.reqspec",
            "--store",
            "store",
        ],
    );
    assert_eq!(r.code, 0, "invariant add failed: {}", r.stderr);
    let store = std::fs::read_to_string(ws.join("store/store.txt")).expect("store.txt");
    assert!(store.contains("REQ-INV-001"), "the store is not empty");
    ws
}

/// Assert how `check` reports `dup.reqspec`, which is [`SPEC`] plus
/// `appended`: the one diagnostic `line <line>: <message>`.
fn assert_duplicate_is_refused(tag: &str, appended: &str, line: usize, message: &str) {
    let tmp = TempDirGuard::new(tag);
    let ws = workspace(&tmp, appended);
    let diagnostic = format!("line {line}: {message}");
    let stderr = format!("invalid ReqSpec: dup.reqspec\n{diagnostic}\n");

    let escaped = diagnostic.replace('"', "\\\"");
    // `check --coverage --spec`: exit 2 for a `--spec` that does not parse,
    // in text and in JSON mode. An error prints no report: text mode
    // prints nothing, JSON mode the `malformed_input` error envelope.
    for format in [&[][..], &["--format", "json"][..]] {
        let mut args = vec![
            "check",
            "--coverage",
            "--store",
            "store",
            "--spec",
            "dup.reqspec",
        ];
        args.extend_from_slice(format);
        let r = run_in(&ws, &args);
        assert_eq!(r.code, 2, "{args:?}: {} {}", r.stdout, r.stderr);
        assert_eq!(r.stderr, stderr, "{args:?}");
        let expected = if format.is_empty() {
            String::new()
        } else {
            format!(
                "{{\"schema\":\"raki.spec-report.v1\",\"command\":\"check\",\
                 \"status\":\"malformed_input\",\"summary\":{{}},\"items\":[],\
                 \"diagnostics\":[{{\"kind\":\"parse\",\"file\":null,\"line\":null,\
                 \"severity\":\"error\",\"message\":\"invalid ReqSpec: dup.reqspec\"}},\
                 {{\"kind\":\"parse\",\"file\":null,\"line\":{line},\
                 \"severity\":\"error\",\"message\":\"{escaped}\"}}]}}\n"
            )
        };
        assert_eq!(r.stdout, expected, "{args:?}: an error prints no report");
    }

    // Plain `check`: status `parse_error`, exit 1, like every parse error.
    let r = run_in(&ws, &["check", "dup.reqspec"]);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert_eq!(r.stderr, stderr);
    assert_eq!(r.stdout, "");

    let r = run_in(&ws, &["check", "dup.reqspec", "--format", "json"]);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert_eq!(r.stderr, stderr);
    assert_eq!(
        r.stdout,
        format!(
            "{{\"schema\":\"raki.spec-report.v1\",\"command\":\"check\",\
             \"status\":\"parse_error\",\"summary\":{{}},\"items\":[],\
             \"diagnostics\":[{{\"kind\":\"parse\",\"file\":null,\"line\":{line},\
             \"severity\":\"error\",\"message\":\"{escaped}\"}}]}}\n"
        )
    );

    // The spec without the appended declaration parses, so the duplicate is
    // the only reason for the refusal.
    let r = run_in(&ws, &["check", "good.reqspec"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
}

#[test]
fn duplicate_source_id_is_refused_exit_65_under_closure_and_parse_error_under_check() {
    assert_duplicate_is_refused(
        "source",
        "source pol = markdown(\"docs/other.md\") lines 5..6\n",
        17,
        "duplicate source \"pol\" (first at line 7)",
    );
}

#[test]
fn duplicate_person_id_is_refused_exit_65_under_closure_and_parse_error_under_check() {
    // The diagnostic is on the `person al {` line of the second declaration
    // (18: a blank line precedes it), not on a line of its body.
    assert_duplicate_is_refused(
        "person",
        "\nperson al {\n  email = \"someone.else@example.com\"\n}\n",
        18,
        "duplicate person \"al\" (first at line 2)",
    );
}

#[test]
fn duplicate_priority_id_is_refused_exit_65_under_closure_and_parse_error_under_check() {
    assert_duplicate_is_refused(
        "priority",
        "priority P1 = 1\n",
        17,
        "duplicate priority \"P1\" (first at line 6)",
    );
}

/// The boundary of the rule: a claim name declared twice in one file (here
/// with the same owner) is not a duplicate declaration. `check` accepts the
/// file and counts both claims; under `--coverage --spec` the spec parses, so
/// the exit code is not 2.
#[test]
fn claim_name_declared_twice_is_not_refused() {
    let tmp = TempDirGuard::new("claim-twice");
    let ws = workspace(
        &tmp,
        "requirement a\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n",
    );
    let r = run_in(&ws, &["check", "dup.reqspec"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout,
        "ok: module=m people=1 sources=1 segments=1 claims=2\n"
    );
    assert!(!r.stderr.contains("duplicate"), "{}", r.stderr);

    let r = run_in(
        &ws,
        &[
            "check",
            "--coverage",
            "--store",
            "store",
            "--spec",
            "dup.reqspec",
        ],
    );
    assert_ne!(r.code, 2, "{} {}", r.stdout, r.stderr);
    assert!(!r.stderr.contains("invalid ReqSpec"), "{}", r.stderr);
}
