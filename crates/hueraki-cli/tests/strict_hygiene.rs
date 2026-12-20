//! Store-hygiene checks of `raki check --coverage --strict --all-claims`
//! (issue #292, ADR-0030): orphan invariants and untagged `tests/` spans.
//!
//! | Claim | Test |
//! |---|---|
//! | `claim_strict_all_claims_flags_orphans_and_untagged_test_spans` | every test below |
//!
//! Every test spawns the compiled `raki` binary in a scratch workspace. Same
//! style as the sibling process tests: zero external test crates, RAII
//! temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

#![forbid(unsafe_code)]

use std::path::PathBuf;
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
        let path = std::env::temp_dir().join(format!("raki-hygiene-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&path).expect("temp dir create");
        TempDirGuard(path)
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

const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
priority P1 = 1\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n\
requirement b\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n";

const CODE: &str = "pub fn alpha() -> u32 {\n    1\n}\n\npub fn beta() -> u32 {\n    2\n}\n";
const TEST_CODE: &str = "#[test]\nfn t() {\n    assert!(true);\n}\n";
const SPEC_FILE: &str = "s.reqspec";
const OLD_SPEC_FILE: &str = "old.reqspec";
const GHOST: &str =
    "requirement ghost\n  owner al\n  priority P1\n  source pol\n{\n  subject s.v\n  must x.w == 1\n}\n";
const BY: &str = "al@example.com";

/// A scratch project: `s.reqspec` with `claim_a` and `claim_b`,
/// `src/lib.rs` and `tests/t.rs`. `claim_a` and `claim_b` each get an
/// invariant with a span in `src/lib.rs`.
struct Workspace {
    _tmp: TempDirGuard,
    dir: PathBuf,
}

impl Workspace {
    fn new(tag: &str) -> Self {
        let tmp = TempDirGuard::new(tag);
        let dir = tmp.0.join("proj");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let ws = Workspace { _tmp: tmp, dir };
        ws.write(SPEC_FILE, SPEC);
        ws.write("src/lib.rs", CODE);
        ws.write("tests/t.rs", TEST_CODE);
        ws.invariant("REQ-INV-001", "claim_a", true);
        ws.attach("REQ-INV-001", "src/lib.rs", "1-3", Some("claim_a"));
        ws.invariant("REQ-INV-002", "claim_b", true);
        ws.attach("REQ-INV-002", "src/lib.rs", "5-7", Some("claim_b"));
        ws
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("mkdir for write");
        }
        std::fs::write(path, content).expect("write");
    }

    fn run(&self, args: &[&str]) -> Run {
        let output = Command::new(env!("CARGO_BIN_EXE_raki"))
            .args(args)
            .current_dir(&self.dir)
            .output()
            .expect("spawn raki");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
            stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
        }
    }

    fn ok(&self, args: &[&str]) -> Run {
        let r = self.run(args);
        assert_eq!(r.code, 0, "`{}`: {}", args.join(" "), r.stderr);
        r
    }

    /// `invariant add`, the claim id checked against `s.reqspec` or, with
    /// `checked == false`, against `old.reqspec` (a claim since removed).
    fn invariant(&self, id: &str, claim: &str, checked: bool) {
        let mut args = vec![
            "invariant",
            "add",
            "--id",
            id,
            "--claim",
            claim,
            "--title",
            "t",
        ];
        if checked {
            args.extend(["--spec", SPEC_FILE]);
        } else {
            self.write(OLD_SPEC_FILE, &format!("{SPEC}{GHOST}"));
            args.extend(["--spec", OLD_SPEC_FILE]);
        }
        self.ok(&args);
    }

    fn attach(&self, id: &str, file: &str, lines: &str, claim: Option<&str>) {
        let mut args = vec![
            "lineage",
            "attach",
            "--invariant",
            id,
            "--file",
            file,
            "--lines",
            lines,
            "--by",
            BY,
        ];
        if let Some(claim) = claim {
            args.extend(["--claim", claim, "--spec", SPEC_FILE]);
        }
        self.ok(&args);
    }

    /// An invariant whose claim id is not in the spec, with a span.
    fn add_orphan(&self) {
        self.invariant("REQ-INV-009", "claim_ghost", false);
        self.attach("REQ-INV-009", "src/lib.rs", "5-7", None);
    }

    /// A span in `tests/` attached without `--span-kind`.
    fn add_untagged_test_span(&self) {
        self.attach("REQ-INV-002", "tests/t.rs", "1-4", Some("claim_b"));
    }

    fn closure(&self, extra: &[&str]) -> Run {
        let mut args = vec!["check", "--coverage", "--spec", SPEC_FILE];
        args.extend(extra);
        self.run(&args)
    }
}

const ALL_STRICT: &[&str] = &["--strict", "--all-claims"];

#[test]
fn clean_store_passes_strict_all_claims_and_src_spans_are_not_flagged() {
    // Every span here is in `src/` without a span kind (an inline
    // `#[cfg(test)]` region reads the same): not flagged.
    let ws = Workspace::new("clean");
    let r = ws.closure(ALL_STRICT);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert!(!r.stderr.contains("untagged"), "{}", r.stderr);
    assert!(!r.stderr.contains("orphan"), "{}", r.stderr);
}

#[test]
fn strict_all_claims_fails_on_an_orphan_invariant() {
    let ws = Workspace::new("orphan");
    ws.add_orphan();
    let r = ws.closure(ALL_STRICT);
    assert_eq!(r.code, 1, "{}{}", r.stdout, r.stderr);
    assert!(
        r.stderr
            .contains("orphan invariant REQ-INV-009 has claim `claim_ghost`"),
        "{}",
        r.stderr
    );
    assert!(r.stdout.contains("failures=1 "), "{}", r.stdout);
    let r = ws.closure(&["--strict", "--all-claims", "--format", "json"]);
    assert_eq!(r.code, 1, "{}{}", r.stdout, r.stderr);
    assert!(r.stdout.contains(r#""failures":1,"#), "{}", r.stdout);
}

#[test]
fn strict_all_claims_fails_on_an_untagged_tests_span() {
    let ws = Workspace::new("untagged");
    ws.add_untagged_test_span();
    let r = ws.closure(ALL_STRICT);
    assert_eq!(r.code, 1, "{}{}", r.stdout, r.stderr);
    assert!(
        r.stderr
            .contains("untagged test span tests/t.rs:1-4 (invariant REQ-INV-002)"),
        "{}",
        r.stderr
    );
    // A tagged span is not flagged, and the check never set the kind.
    let store = std::fs::read_to_string(ws.dir.join(".hueraki/store/store.txt")).expect("store");
    assert!(store.contains("tests/t.rs"), "{store}");
    assert!(!store.contains("span-kind"), "{store}");
    ws.ok(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-002",
        "--file",
        "tests/t.rs",
        "--lines",
        "1-4",
        "--by",
        BY,
        "--claim",
        "claim_b",
        "--spec",
        SPEC_FILE,
        "--span-kind",
        "test",
    ]);
    let r = ws.closure(ALL_STRICT);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
}

#[test]
fn neither_check_runs_without_strict() {
    let ws = Workspace::new("nonstrict");
    ws.add_orphan();
    ws.add_untagged_test_span();
    let r = ws.closure(&["--all-claims"]);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert!(!r.stderr.contains("orphan"), "{}", r.stderr);
    assert!(!r.stderr.contains("untagged"), "{}", r.stderr);
}

#[test]
fn strict_claim_gate_ignores_an_unrelated_orphan_invariant() {
    let ws = Workspace::new("claim-orphan");
    ws.add_orphan();
    let r = ws.closure(&["--strict", "--claim", "claim_a"]);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert!(!r.stderr.contains("orphan"), "{}", r.stderr);
}

#[test]
fn strict_claim_gate_ignores_an_unrelated_untagged_tests_span() {
    let ws = Workspace::new("claim-untagged");
    ws.add_untagged_test_span();
    let r = ws.closure(&["--strict", "--claim", "claim_a"]);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert!(!r.stderr.contains("untagged"), "{}", r.stderr);
}
