//! Process tests of `raki check --coverage` for behaviour the code already
//! had and no test showed (issue #233, the self-reversal of the declared
//! claims of ADR-0004 and ADR-0008): the exit codes of a store that cannot
//! be read or parsed and of an `--upstream` that is not there, the order of
//! the `--callers` path check, the reason of a span outside the allowed
//! roots, the 8 MiB cap of a span's own lines, and four rules of the caller
//! scan.
//!
//! These spawn the compiled `raki` binary. Same style as
//! `tests/closure_callers.rs`: zero external test crates, RAII temp-dir
//! guard, `env!("CARGO_BIN_EXE_raki")`.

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
        let path = std::env::temp_dir().join(format!("raki-declared-{tag}-{pid}-{nanos}-{seq}"));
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

const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n";

/// The rule under test: lines 1-3 are the span, symbol `may_approve`.
const APPROVAL: &str =
    "pub fn may_approve(author: &str, approver: &str) -> bool {\n    author != approver\n}\n";

/// A non-test caller of the rule.
const SIGN: &str = "pub fn sign_approval(author: &str, approver: &str) -> bool {\n    crate::approval::may_approve(author, approver)\n}\n";

#[path = "support/envelope.rs"]
mod envelope;

/// An error prints no report (ADR-0031 section 3): nothing on stdout in
/// table mode, and under `--format json` the one error envelope with
/// `status` and a diagnostic of `kind`.
fn no_report(args: &[&str], stdout: &str, status: &str, kind: &str) {
    if args.windows(2).any(|pair| pair == ["--format", "json"]) {
        envelope::assert_error_envelope(stdout, "check", status, kind);
    } else {
        assert_eq!(stdout, "", "{args:?}");
    }
}

const CLOSURE_FORMATS: [&[&str]; 2] = [
    &["check", "--coverage"],
    &["check", "--coverage", "--format", "json"],
];

fn with<'a>(base: &[&'a str], extra: &[&'a str]) -> Vec<&'a str> {
    base.iter().chain(extra.iter()).copied().collect()
}

fn attach(ws: &Path, file: &str, lines: &str, symbol: &str) {
    let r = run_in(
        ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            file,
            "--lines",
            lines,
            "--symbol",
            symbol,
            "--by",
            "al@example.com",
        ],
    );
    assert_eq!(r.code, 0, "attach {file} failed: {}", r.stderr);
}

/// A workspace `<parent>/ws`: `src/approval.rs` holds `may_approve`, and the
/// store holds the implemented invariant `REQ-INV-001` with the span
/// `src/approval.rs:1-3`, symbol `may_approve`. Nothing calls the rule.
fn workspace_in(parent: &Path) -> PathBuf {
    let ws = parent.join("ws");
    write_file(&ws, "src/approval.rs", APPROVAL);
    write_file(&ws, "spec/s.reqspec", SPEC);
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
            "Author may not approve",
            "--spec",
            "spec/s.reqspec",
        ],
    );
    assert_eq!(r.code, 0, "invariant add failed: {}", r.stderr);
    attach(&ws, "src/approval.rs", "1-3", "may_approve");
    ws
}

fn workspace(tmp: &TempDirGuard) -> PathBuf {
    workspace_in(tmp.path())
}

/// Point the only span of the store at `file` (store content, as an editor
/// or another tool could leave it).
fn point_span_at(ws: &Path, file: &str) {
    let store = ws.join(".hueraki/store/store.txt");
    let text = std::fs::read_to_string(&store).expect("read store");
    assert!(text.contains("file: src/approval.rs\n"), "{text}");
    std::fs::write(
        &store,
        text.replace("file: src/approval.rs\n", &format!("file: {file}\n")),
    )
    .expect("write store");
}

/// The `callers` value of the span on `file`, from the closure JSON of
/// `raki check --coverage --format json --callers <dir>...`.
fn caller_state_of(ws: &Path, dirs: &[&str], file: &str) -> String {
    let mut args = vec!["check", "--coverage", "--format", "json"];
    for dir in dirs {
        args.extend(["--callers", dir]);
    }
    let r = run_in(ws, &args);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let marker = format!(r#"{{"file":"{file}","#);
    let (_, span) = r
        .stdout
        .split_once(&marker)
        .unwrap_or_else(|| panic!("no span on {file} in {}", r.stdout));
    let (_, rest) = span
        .split_once(r#""callers":""#)
        .unwrap_or_else(|| panic!("no callers key in {}", r.stdout));
    rest.split('"').next().expect("value").to_owned()
}

// ---------------------------------------------------------------------------
// Exit codes of an input that cannot be used (ADR-0004 §6)
// ---------------------------------------------------------------------------

/// A store that does not parse is exit 2, and no report reaches stdout.
#[test]
fn a_malformed_store_is_an_error_and_prints_no_report() {
    let tmp = TempDirGuard::new("malformed_input");
    let ws = workspace(&tmp);
    write_file(&ws, "nodisc/store.txt", "this is not a store\n");
    write_file(&ws, "nofield/store.txt", "type: invariant\nid: X\n");
    for store in ["nodisc", "nofield"] {
        for format in CLOSURE_FORMATS {
            for strict in [&[][..], &["--strict"]] {
                let args = with(&with(format, &["--store", store]), strict);
                let r = run_in(&ws, &args);
                assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
                no_report(&args, &r.stdout, "malformed_input", "parse");
                assert!(
                    r.stderr
                        .starts_with(&format!("raki check: malformed store at {store}: ")),
                    "{args:?}: {}",
                    r.stderr
                );
            }
        }
    }
}

/// A store file that cannot be read is exit 2, and no report reaches
/// stdout. Here `store.txt` is a directory: the open fails with an IO error
/// for every user, root included.
#[test]
fn a_store_io_error_is_an_error_and_prints_no_report() {
    let tmp = TempDirGuard::new("io");
    let ws = workspace(&tmp);
    std::fs::create_dir_all(ws.join("io/store.txt")).expect("mkdir io/store.txt");
    for format in CLOSURE_FORMATS {
        for strict in [&[][..], &["--strict"]] {
            let args = with(&with(format, &["--store", "io"]), strict);
            let r = run_in(&ws, &args);
            assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
            no_report(&args, &r.stdout, "io_error", "io");
            assert!(
                r.stderr
                    .starts_with("raki check: failed to open store at io: store io error: "),
                "{args:?}: {}",
                r.stderr
            );
        }
    }
}

/// An `--upstream` path that cannot be resolved is exit 2, named on stderr,
/// and no report reaches stdout.
#[test]
fn an_upstream_that_is_not_there_exits_66_and_prints_no_report() {
    let tmp = TempDirGuard::new("upstream");
    let ws = workspace(&tmp);
    for format in CLOSURE_FORMATS {
        let args = with(format, &["--upstream", "no/such/dir"]);
        let r = run_in(&ws, &args);
        assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
        no_report(&args, &r.stdout, "missing_input", "not_found");
        assert!(
            r.stderr.starts_with("raki check: --upstream no/such/dir: "),
            "{args:?}: {}",
            r.stderr
        );
    }
    // The same store with an upstream that is there is checked.
    let r = run_in(&ws, &["check", "--coverage", "--upstream", "."]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "coverage: total=1 failures=0 claim_failures=0\n");
}

/// A `--callers` path that is not a directory is refused before the store is
/// opened: the exit code is 2 whatever state the store is in, and the store
/// error (exit 2) shows only once the path is a directory.
#[test]
fn a_bad_callers_path_is_refused_before_the_store_is_opened() {
    let tmp = TempDirGuard::new("order");
    let ws = workspace(&tmp);
    write_file(&ws, "malformed/store.txt", "this is not a store\n");
    std::fs::create_dir_all(ws.join("io/store.txt")).expect("mkdir io/store.txt");
    std::fs::create_dir_all(ws.join("empty")).expect("mkdir empty");
    for (store, store_code) in [("malformed", 2), ("io", 2), ("empty", 2)] {
        for format in CLOSURE_FORMATS {
            let base = with(format, &["--store", store]);
            for bad in ["no/such/dir", "src/approval.rs"] {
                let args = with(&base, &["--callers", bad]);
                let r = run_in(&ws, &args);
                assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
                no_report(&args, &r.stdout, "missing_input", "not_found");
                assert!(
                    r.stderr
                        .starts_with(&format!("raki check: --callers {bad}: ")),
                    "{args:?}: {}",
                    r.stderr
                );
                assert!(!r.stderr.contains("store"), "{args:?}: {}", r.stderr);
            }
            let args = with(&base, &["--callers", "src"]);
            let r = run_in(&ws, &args);
            assert_eq!(r.code, store_code, "{args:?}: {}", r.stderr);
            let (status, kind) = match store {
                "malformed" => ("malformed_input", "parse"),
                "io" => ("io_error", "io"),
                _ => ("refused", "refused"),
            };
            no_report(&args, &r.stdout, status, kind);
        }
    }
}

// ---------------------------------------------------------------------------
// Reading a span (ADR-0004 §1)
// ---------------------------------------------------------------------------

/// The `broken-target:` reason of the only span, under `--strict --verbose`.
fn broken_reason(ws: &Path, file: &str) -> String {
    let r = run_in(ws, &["check", "--coverage", "--strict", "--verbose"]);
    assert_eq!(r.code, 1, "{file}: {}", r.stderr);
    assert_eq!(
        r.stdout, "coverage: total=1 failures=1 claim_failures=0\n  REQ-INV-001 — stale-lineage\n",
        "{file}"
    );
    let prefix = format!("broken-target: REQ-INV-001 {file}:1-3 — ");
    let lines: Vec<&str> = r
        .stderr
        .lines()
        .filter_map(|l| l.strip_prefix(&prefix))
        .collect();
    assert_eq!(lines.len(), 1, "{file}: {}", r.stderr);
    lines[0].to_owned()
}

/// A span file outside the allowed roots is `broken` with one reason,
/// whatever is at that path: the unchanged file, a directory, or nothing.
/// Inside the roots the same directory is told apart from a missing file, so
/// the one reason shows that nothing about the outside path is looked at.
#[test]
fn a_span_outside_the_roots_gets_one_reason_whatever_is_at_the_path() {
    let tmp = TempDirGuard::new("outside");
    let ws = workspace(&tmp);
    let elsewhere = TempDirGuard::new("elsewhere");
    write_file(elsewhere.path(), "same.rs", APPROVAL);
    std::fs::create_dir_all(elsewhere.path().join("dir")).expect("mkdir dir");
    std::fs::create_dir_all(ws.join("src/dir")).expect("mkdir src/dir");
    let store = ws.join(".hueraki/store/store.txt");
    let attached = std::fs::read_to_string(&store).expect("read store");

    let mut reasons = Vec::new();
    for name in ["same.rs", "dir", "nope.rs"] {
        let outside = elsewhere.path().join(name);
        let outside = outside.to_string_lossy();
        point_span_at(&ws, &outside);
        reasons.push(broken_reason(&ws, &outside));
        std::fs::write(&store, &attached).expect("restore store");
    }
    assert_eq!(
        reasons, ["target is missing or outside the allowed roots"; 3],
        "the unchanged file, a directory and a missing path read the same"
    );

    // Inside the roots a directory and a missing file have their own reasons.
    point_span_at(&ws, "src/dir");
    assert_eq!(
        broken_reason(&ws, "src/dir"),
        "target is not a regular file"
    );
    std::fs::write(&store, &attached).expect("restore store");
    point_span_at(&ws, "src/nope.rs");
    assert_ne!(
        broken_reason(&ws, "src/nope.rs"),
        "target is not a regular file"
    );
}

/// The lines of a span are held up to 8 MiB: a span whose own lines are
/// larger is `broken` and names the cap, one just below it is read and
/// compared (`changed`).
#[test]
fn a_span_larger_than_8_mib_is_broken_and_one_just_below_is_read() {
    const CAP: usize = 8 * 1024 * 1024;
    let tmp = TempDirGuard::new("cap");
    let ws = workspace(&tmp);
    let strict_json = [
        "check",
        "--coverage",
        "--strict",
        "--verbose",
        "--format",
        "json",
    ];

    // Line 1 alone is over the cap.
    let over = format!("//{}\nline two\nline three\n", "x".repeat(CAP));
    write_file(&ws, "src/approval.rs", &over);
    let r = run_in(&ws, &strict_json);
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stdout.contains(
            r#""spans":[{"file":"src/approval.rs","line_start":1,"line_end":3,"state":"broken"}]"#
        ),
        "{}",
        r.stdout
    );
    assert!(
        r.stderr.contains(
            "broken-target: REQ-INV-001 src/approval.rs:1-3 — span 1-3 is larger than the \
             8388608-byte read cap"
        ),
        "{}",
        r.stderr
    );
    assert!(!r.stderr.contains("semantic-drift:"), "{}", r.stderr);

    // The three lines together are below the cap: read, and seen as changed.
    let under = format!("//{}\nline two\nline three\n", "x".repeat(CAP - 100));
    assert!(under.len() < CAP);
    write_file(&ws, "src/approval.rs", &under);
    let r = run_in(&ws, &strict_json);
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stdout.contains(
            r#""spans":[{"file":"src/approval.rs","line_start":1,"line_end":3,"state":"changed"}]"#
        ),
        "{}",
        r.stdout
    );
    assert!(!r.stderr.contains("broken-target:"), "{}", r.stderr);
}

// ---------------------------------------------------------------------------
// The caller scan (ADR-0008)
// ---------------------------------------------------------------------------

/// The path the test-code rule sees starts at the name of the `--callers`
/// directory: that name counts, a directory above it does not.
#[test]
fn the_test_rule_path_starts_at_the_name_of_the_callers_directory() {
    let tmp = TempDirGuard::new("parent");
    // The workspace lies in a directory called `tests`.
    let ws = workspace_in(&tmp.path().join("tests"));
    write_file(&ws, "src/sign.rs", SIGN);

    // `tests` is above `src` and above `.`: the caller in `src/sign.rs` is
    // not test code.
    assert_eq!(
        caller_state_of(&ws, &["src"], "src/approval.rs"),
        "referenced"
    );
    assert_eq!(
        caller_state_of(&ws, &["."], "src/approval.rs"),
        "referenced"
    );
    // Scanned from `tests` itself the path of every file starts with
    // `tests/`: all of it is test code, the span's own file included.
    assert_eq!(
        caller_state_of(&ws, &[".."], "src/approval.rs"),
        "not-checked"
    );

    // A scanned directory that is itself called `tests` is test code.
    std::fs::create_dir_all(ws.join("tests")).expect("mkdir tests");
    std::fs::rename(ws.join("src/sign.rs"), ws.join("tests/sign.rs")).expect("move sign.rs");
    assert_eq!(
        caller_state_of(&ws, &["tests"], "src/approval.rs"),
        "unreferenced"
    );
    // The same file in a directory with another name is a reference.
    std::fs::rename(ws.join("tests"), ws.join("lib")).expect("rename tests");
    assert_eq!(
        caller_state_of(&ws, &["lib"], "src/approval.rs"),
        "referenced"
    );
}

/// A mention in a manifest, a lock file or a document is not a reference;
/// the same text in a source file is.
#[test]
fn a_mention_in_a_manifest_a_lock_file_or_a_document_is_not_a_reference() {
    let tmp = TempDirGuard::new("nonsource");
    let ws = workspace(&tmp);
    let mention = "may_approve\n";
    for file in [
        "src/Cargo.toml",
        "src/Cargo.lock",
        "src/package.json",
        "src/go.mod",
        "src/config.yaml",
        "src/notes.md",
        "src/notes.txt",
        "src/Makefile",
    ] {
        write_file(&ws, file, mention);
        assert_eq!(
            caller_state_of(&ws, &["src"], "src/approval.rs"),
            "unreferenced",
            "{file}"
        );
    }
    write_file(&ws, "src/notes.rs", mention);
    assert_eq!(
        caller_state_of(&ws, &["src"], "src/approval.rs"),
        "referenced"
    );
}

/// The text of a span file named by the store is not what the scan reads: a
/// call on another line of that file is a reference only when a `--callers`
/// directory holds the file.
#[test]
fn a_span_file_the_walk_does_not_find_gives_no_reference() {
    let tmp = TempDirGuard::new("unwalked");
    let ws = workspace(&tmp);
    // Outside the workspace: the rule on lines 1-3 and a caller on line 5.
    let elsewhere = TempDirGuard::new("unwalked-elsewhere");
    let with_caller =
        format!("{APPROVAL}pub fn sign() -> bool {{\n    may_approve(\"al\", \"bo\")\n}}\n");
    write_file(elsewhere.path(), "secret.rs", &with_caller);
    let outside = elsewhere.path().join("secret.rs");
    let outside = outside.to_string_lossy();
    point_span_at(&ws, &outside);
    std::fs::remove_file(ws.join("src/approval.rs")).expect("remove");
    write_file(&ws, "src/other.rs", "pub fn other() {}\n");

    // Line 5 of the span's file would be a reference (a line of the own
    // file outside the span). The scan of `src` does not see it.
    assert_eq!(caller_state_of(&ws, &["src"], &outside), "unreferenced");
    // Walked as a `--callers` directory, the same line is found.
    let dir = elsewhere.path().to_string_lossy();
    assert_eq!(caller_state_of(&ws, &["src", &dir], &outside), "referenced");
}

/// One rule says what test code is, for both uses: a file that is test code
/// gives no reference, and a span in that same file is `not-checked`.
#[test]
fn a_file_that_gives_no_reference_is_a_file_whose_spans_are_not_checked() {
    for (tag, file, is_test) in [
        ("tests-dir", "src/tests/helper.rs", true),
        ("test-dir", "src/test/helper.py", true),
        ("dunder", "src/__tests__/helper.ts", true),
        ("under-test", "src/helper_test.go", true),
        ("dot-test", "src/helper.test.ts", true),
        ("dot-spec", "src/helper.spec.ts", true),
        ("test-prefix", "src/test_helper.py", true),
        ("plain", "src/helper.rs", false),
        ("testing-dir", "src/testing/helper.rs", false),
        ("contest", "src/contest.ts", false),
    ] {
        let tmp = TempDirGuard::new(tag);
        let ws = workspace(&tmp);
        // Line 1 of `file` is a second rule, line 2 calls `may_approve`.
        write_file(&ws, file, "other_rule\nmay_approve\n");
        attach(&ws, file, "1-1", "other_rule");
        // A non-test file calls the second rule.
        write_file(
            &ws,
            "src/use.rs",
            "pub fn use_it() {\n    other_rule();\n}\n",
        );

        let reference = caller_state_of(&ws, &["src"], "src/approval.rs");
        let span = caller_state_of(&ws, &["src"], file);
        if is_test {
            assert_eq!(reference, "unreferenced", "{file}");
            assert_eq!(span, "not-checked", "{file}");
        } else {
            assert_eq!(reference, "referenced", "{file}");
            assert_eq!(span, "referenced", "{file}");
        }
    }
}
