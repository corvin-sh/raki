//! Process tests for span kinds (issue #155) and for the two stored shapes
//! that are refused since issue #174: a lineage block without `attributed-by`
//! or `date`, and a `.hueraki/port/drift.json` without `"schema": 1`.
//!
//! These spawn the compiled `raki` binary, same style as
//! `tests/closure_strict.rs`.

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
        let path = std::env::temp_dir().join(format!("raki-spankind-{tag}-{pid}-{nanos}-{seq}"));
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
/// `./.hueraki/store` applies and relative span files resolve.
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

const SOURCE: &str = "//! REQ-X-001 guard\npub fn guard() -> bool { true }\n";

/// Two claims: `claim_a` gets an invariant in [`workspace`], `claim_b` never
/// does.
const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
priority P1 = 1\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n\
requirement b\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n";

/// A workspace `<tmp>/ws` with `src/lib.rs`, `spec/s.reqspec` and a store that
/// holds `REQ-INV-001`, linked to `claim_a`, with no span yet.
fn workspace(tmp: &TempDirGuard) -> PathBuf {
    let ws = tmp.path().join("ws");
    write_file(&ws, "src/lib.rs", SOURCE);
    write_file(&ws, "spec/s.reqspec", SPEC);
    let r = run_in(&ws, &["port", "--upstream", ".", "--target", "."]);
    assert_eq!(r.code, 0, "port failed: {}", r.stderr);
    let r = run_in(&ws, &["invariant", "list", "--candidates"]);
    assert_eq!(r.code, 0, "candidates list failed: {}", r.stderr);
    let candidate = r
        .stdout
        .lines()
        .find(|l| l.contains(" tag "))
        .and_then(|l| l.split(' ').next())
        .unwrap_or_else(|| panic!("no tag candidate in:\n{}", r.stdout))
        .to_owned();
    let r = run_in(
        &ws,
        &[
            "invariant",
            "promote",
            "--candidate",
            &candidate,
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_a",
            "--spec",
            "spec/s.reqspec",
        ],
    );
    assert_eq!(r.code, 0, "promote failed: {}", r.stderr);
    ws
}

fn attach_kind(ws: &Path, lines: &str, kind: Option<&str>) -> Run {
    let mut args = vec![
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        "src/lib.rs",
        "--lines",
        lines,
        "--by",
        "al@example.com",
    ];
    if let Some(kind) = kind {
        args.extend(["--span-kind", kind]);
    }
    run_in(ws, &args)
}

fn read_store(ws: &Path) -> String {
    std::fs::read_to_string(ws.join(".hueraki/store/store.txt")).expect("read store")
}

const REQUIRE_TEST: [&str; 7] = [
    "check",
    "--coverage",
    "--strict",
    "--require-test",
    "--spec",
    "spec/s.reqspec",
    "--format",
];

#[test]
fn attach_stores_the_span_kind_and_lineage_shows_it() {
    let tmp = TempDirGuard::new("attach");
    let ws = workspace(&tmp);
    let r = attach_kind(&ws, "1-1", Some("test"));
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = attach_kind(&ws, "2-2", Some("impl"));
    assert_eq!(r.code, 0, "{}", r.stderr);
    let store = read_store(&ws);
    assert_eq!(store.matches("span-kind: test\n").count(), 1, "{store}");
    assert_eq!(store.matches("span-kind: impl\n").count(), 1, "{store}");

    let r = run_in(
        &ws,
        &["lineage", "--invariant", "REQ-INV-001", "--format", "json"],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout.matches(r#""kind":"test""#).count(),
        1,
        "{}",
        r.stdout
    );
    assert_eq!(
        r.stdout.matches(r#""kind":"impl""#).count(),
        1,
        "{}",
        r.stdout
    );

    let r = run_in(&ws, &["check", "--coverage", "--verbose"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stderr
            .contains("span-kind: REQ-INV-001 src/lib.rs:1-1 kind=test"),
        "{}",
        r.stderr
    );
    assert!(
        r.stderr
            .contains("span-kind: REQ-INV-001 src/lib.rs:2-2 kind=impl"),
        "{}",
        r.stderr
    );
}

#[test]
fn attach_refuses_an_unknown_span_kind_and_writes_nothing() {
    let tmp = TempDirGuard::new("bad-kind");
    let ws = workspace(&tmp);
    let before = read_store(&ws);
    for kind in ["unit", "Test", ""] {
        let r = attach_kind(&ws, "1-2", Some(kind));
        assert_eq!(r.code, 2, "{kind:?}: {} {}", r.stdout, r.stderr);
        assert!(r.stdout.is_empty(), "{kind:?}: {}", r.stdout);
        assert_eq!(read_store(&ws), before, "{kind:?}");
    }
}

#[test]
fn a_block_without_the_kind_line_is_an_impl_span_and_is_saved_back_unchanged() {
    let tmp = TempDirGuard::new("old-block");
    let ws = workspace(&tmp);
    let r = attach_kind(&ws, "1-1", None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let before = read_store(&ws);
    assert!(!before.contains("span-kind:"), "{before}");

    let r = run_in(
        &ws,
        &["lineage", "--invariant", "REQ-INV-001", "--format", "json"],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains(r#""kind":"impl""#), "{}", r.stdout);

    // A later write to the store keeps the old block byte for byte.
    let r = attach_kind(&ws, "2-2", Some("test"));
    assert_eq!(r.code, 0, "{}", r.stderr);
    let after = read_store(&ws);
    let old_block = before
        .split("\n\n")
        .find(|b| b.contains("line-start: 1\n") || b.contains("lines: 1-1"))
        .unwrap_or_else(|| panic!("no span block in:\n{before}"));
    assert!(after.contains(old_block), "{after}");
    assert_eq!(after.matches("span-kind:").count(), 1, "{after}");
}

#[test]
fn claim_require_test_needs_test_span_holds_for_a_named_claim() {
    let tmp = TempDirGuard::new("require-claim");
    let ws = workspace(&tmp);
    let r = attach_kind(&ws, "1-1", Some("impl"));
    assert_eq!(r.code, 0, "{}", r.stderr);

    let mut args = REQUIRE_TEST.to_vec();
    args.extend(["json", "--claim", "claim_a"]);

    // Without the flag the same run passes: an `impl` span satisfies closure.
    let plain: Vec<&str> = args
        .iter()
        .copied()
        .filter(|a| *a != "--require-test")
        .collect();
    let r = run_in(&ws, &plain);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(!r.stdout.contains("claims_without_test"), "{}", r.stdout);

    let r = run_in(&ws, &args);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr
            .contains("coverage: claim claim_a has no test span"),
        "{}",
        r.stderr
    );
    assert!(
        r.stdout.contains(r#""claims_without_test":["claim_a"]"#),
        "{}",
        r.stdout
    );

    let r = attach_kind(&ws, "2-2", Some("test"));
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(&ws, &args);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains(r#""claims_without_test":[]"#),
        "{}",
        r.stdout
    );
}

#[test]
fn claim_require_test_needs_test_span_holds_for_all_claims() {
    let tmp = TempDirGuard::new("require-all");
    let ws = workspace(&tmp);
    let r = attach_kind(&ws, "1-1", Some("test"));
    assert_eq!(r.code, 0, "{}", r.stderr);
    // `claim_b` gets its own invariant, with an `impl` span only.
    let r = run_in(
        &ws,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-002",
            "--claim",
            "claim_b",
            "--title",
            "b holds",
            "--spec",
            "spec/s.reqspec",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let attach_b = |kind: &str, lines: &str| {
        run_in(
            &ws,
            &[
                "lineage",
                "attach",
                "--invariant",
                "REQ-INV-002",
                "--file",
                "src/lib.rs",
                "--lines",
                lines,
                "--by",
                "al@example.com",
                "--span-kind",
                kind,
            ],
        )
    };
    let r = attach_b("impl", "2-2");
    assert_eq!(r.code, 0, "{}", r.stderr);

    let mut args = REQUIRE_TEST.to_vec();
    args.extend(["json", "--all-claims"]);
    let r = run_in(&ws, &args);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains(r#""claims_without_test":["claim_b"]"#),
        "{}",
        r.stdout
    );
    assert!(
        r.stderr
            .contains("coverage: claim claim_b has no test span"),
        "{}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("claim claim_a has no test span"),
        "{}",
        r.stderr
    );

    let r = attach_b("test", "1-2");
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(&ws, &args);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains(r#""claims_without_test":[]"#),
        "{}",
        r.stdout
    );
}

#[test]
fn require_test_needs_a_spec_and_a_claim_selection() {
    let tmp = TempDirGuard::new("require-usage");
    let ws = workspace(&tmp);
    for args in [
        &["check", "--coverage", "--require-test"][..],
        &[
            "check",
            "--coverage",
            "--require-test",
            "--spec",
            "spec/s.reqspec",
        ],
    ] {
        let r = run_in(&ws, args);
        assert_eq!(r.code, 2, "{args:?}: {} {}", r.stdout, r.stderr);
        assert!(r.stdout.is_empty(), "{args:?}: {}", r.stdout);
    }
}

#[test]
fn claim_lineage_block_needs_attach_fields_holds_for_attribution_and_date() {
    let tmp = TempDirGuard::new("block-fields");
    let ws = workspace(&tmp);
    let r = attach_kind(&ws, "1-2", None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let store = read_store(&ws);
    for key in ["attributed-by", "date"] {
        let edited: String = store
            .lines()
            .filter(|l| !l.starts_with(&format!("{key}: ")))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_ne!(edited, store, "{key}");
        std::fs::write(ws.join(".hueraki/store/store.txt"), &edited).expect("edit store");
        for args in [
            &["check", "--coverage"][..],
            &["lineage", "--invariant", "REQ-INV-001"],
        ] {
            let r = run_in(&ws, args);
            assert_eq!(r.code, 2, "{key} {args:?}: {} {}", r.stdout, r.stderr);
            assert!(r.stdout.is_empty(), "{key} {args:?}: {}", r.stdout);
            assert!(r.stderr.contains(key), "{key} {args:?}: {}", r.stderr);
        }
        assert_eq!(read_store(&ws), edited, "{key}");
    }
}

#[test]
fn claim_port_drift_legacy_envelope_refused_holds_for_raki_drift() {
    for (tag, body) in [
        ("empty", "{}"),
        ("no-schema", "{\"invariants\": []}"),
        (
            "schema-0",
            "{\"schema\":0,\"invariants\":[],\"candidates\":[]}",
        ),
    ] {
        let tmp = TempDirGuard::new(tag);
        let up = tmp.path().join("up");
        write_file(&up, "src/lib.rs", "//! placeholder upstream\n");
        let tg = tmp.path().join("tg");
        write_file(&tg, ".hueraki/port/drift.json", body);
        let r = run_in(tmp.path(), &["drift", "--upstream", "up", "--target", "tg"]);
        assert_eq!(r.code, 2, "{tag}: {} {}", r.stdout, r.stderr);
        assert!(r.stdout.is_empty(), "{tag}: {}", r.stdout);
        assert!(r.stderr.contains("schema"), "{tag}: {}", r.stderr);
    }
}

#[test]
fn a_spec_without_a_teleo_block_still_checks() {
    let tmp = TempDirGuard::new("no-teleo");
    let ws = tmp.path().join("ws");
    write_file(&ws, "spec/s.reqspec", SPEC);
    assert!(!SPEC.contains("teleo"));
    let r = run_in(&ws, &["check", "spec/s.reqspec"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    let r = run_in(&ws, &["conflicts", "spec/s.reqspec"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
}

/// Issue #291 (V4-003): in table mode the footer names the claim failures,
/// so a run that exits 1 with zero invariant failures says why on stdout.
#[test]
fn claim_require_test_needs_test_span_shows_claim_failures_in_the_table_footer() {
    let tmp = TempDirGuard::new("require-footer");
    let ws = workspace(&tmp);
    let r = attach_kind(&ws, "1-1", Some("impl"));
    assert_eq!(r.code, 0, "{}", r.stderr);

    let mut args = REQUIRE_TEST.to_vec();
    args.extend(["table", "--claim", "claim_a"]);

    let r = run_in(&ws, &args);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout, "coverage: total=1 failures=0 claim_failures=1\n",
        "{}",
        r.stderr
    );

    let r = attach_kind(&ws, "2-2", Some("test"));
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(&ws, &args);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.trim_end().ends_with("claim_failures=0"),
        "{}",
        r.stdout
    );
    assert_eq!(r.stdout, "coverage: total=1 failures=0 claim_failures=0\n");
}
