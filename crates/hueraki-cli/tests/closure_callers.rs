//! Process tests for the caller scan (issue #103, ADR-0008):
//! `raki check --coverage --callers <dir>`, the `callers` span key and
//! `unreferenced_symbols` in the closure JSON, the stderr lines, and the
//! `--strict` rule that turns an unreferenced symbol into a failure.
//!
//! These spawn the compiled `raki` binary (stdout/stderr split, exit codes,
//! working directory). Same style as `tests/closure_strict.rs`: zero external
//! test crates, RAII temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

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
        let path = std::env::temp_dir().join(format!("raki-callers-{tag}-{pid}-{nanos}-{seq}"));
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

/// Two claims, `claim_a` and `claim_b`.
const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
priority P1 = 1\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n\
requirement b\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n";

/// The rule under test: lines 1-3 are the span, symbol `may_approve`.
const APPROVAL: &str =
    "pub fn may_approve(author: &str, approver: &str) -> bool {\n    author != approver\n}\n";

/// Only a test file calls the rule.
const APPROVAL_TEST: &str =
    "#[test]\nfn author_may_not_approve() {\n    assert!(!may_approve(\"al\", \"al\"));\n}\n";

/// A non-test caller of the rule.
const SIGN: &str = "pub fn sign_approval(author: &str, approver: &str) -> bool {\n    crate::approval::may_approve(author, approver)\n}\n";

const CLOSURE_JSON: [&str; 4] = ["check", "--coverage", "--format", "json"];
const CALLERS_JSON: [&str; 6] = [
    "check",
    "--coverage",
    "--format",
    "json",
    "--callers",
    "src",
];

fn with<'a>(base: &[&'a str], extra: &[&'a str]) -> Vec<&'a str> {
    base.iter().chain(extra.iter()).copied().collect()
}

fn add_invariant(ws: &Path, id: &str, claim: &str) {
    let r = run_in(
        ws,
        &[
            "invariant",
            "add",
            "--id",
            id,
            "--claim",
            claim,
            "--title",
            "Author may not approve",
            "--spec",
            "spec/s.reqspec",
        ],
    );
    assert_eq!(r.code, 0, "invariant add failed: {}", r.stderr);
}

fn attach(ws: &Path, id: &str, file: &str, lines: &str, symbol: Option<&str>) {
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
        "al@example.com",
    ];
    if let Some(symbol) = symbol {
        args.extend(["--symbol", symbol]);
    }
    let r = run_in(ws, &args);
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);
}

/// A workspace `<tmp>/ws`: `src/approval.rs` holds `may_approve`, which only
/// `tests/approval.rs` calls, and the store holds the implemented invariant
/// `REQ-INV-001` (claim `claim_a`) with the span `src/approval.rs:1-3`,
/// `--symbol may_approve`.
fn workspace(tmp: &TempDirGuard) -> PathBuf {
    let ws = tmp.path().join("ws");
    write_file(&ws, "src/approval.rs", APPROVAL);
    write_file(&ws, "tests/approval.rs", APPROVAL_TEST);
    write_file(&ws, "spec/s.reqspec", SPEC);
    add_invariant(&ws, "REQ-INV-001", "claim_a");
    attach(
        &ws,
        "REQ-INV-001",
        "src/approval.rs",
        "1-3",
        Some("may_approve"),
    );
    ws
}

/// The closure JSON of [`workspace`] with `--callers`, the span in `state`.
fn expected(status: &str, reason: &str, failures: u32, callers: &str, strict: bool) -> String {
    let unreferenced = u32::from(callers == "unreferenced");
    format!(
        r#"{{"total":1,"failures":{failures},"entries":[{{"id":"REQ-INV-001","status":"{status}","reason":"{reason}","spans":[{{"file":"src/approval.rs","line_start":1,"line_end":3,"state":"ok","callers":"{callers}"}}]}}],"span_states":{{"ok":1,"changed":0,"out-of-range":0,"broken":0}},"strict":{strict},"unreferenced_symbols":{unreferenced}}}"#
    )
}

const WITHOUT_CALLERS: &str = r#"{"total":1,"failures":0,"entries":[{"id":"REQ-INV-001","status":"ok","reason":"covered","spans":[{"file":"src/approval.rs","line_start":1,"line_end":3,"state":"ok"}]}],"span_states":{"ok":1,"changed":0,"out-of-range":0,"broken":0},"strict":false}"#;

const SUMMARY: &str = "coverage: 1 linked symbol(s) have no non-test reference under --callers; \
                       --verbose lists them, --strict fails on them\n";

const UNREFERENCED_REASON: &str = "1 linked symbol(s) have no non-test reference under --callers";

/// The `callers` value of the only span of the store, from the closure JSON.
fn caller_state(ws: &Path, dirs: &[&str]) -> String {
    let mut args = CLOSURE_JSON.to_vec();
    for dir in dirs {
        args.extend(["--callers", dir]);
    }
    let r = run_in(ws, &args);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let (_, rest) = r
        .stdout
        .split_once(r#""callers":""#)
        .unwrap_or_else(|| panic!("no callers key in {}", r.stdout));
    rest.split('"').next().expect("value").to_owned()
}

#[test]
fn symbol_only_a_test_calls_is_unreferenced_until_a_non_test_file_calls_it() {
    let tmp = TempDirGuard::new("main");
    let ws = workspace(&tmp);

    // Only `tests/approval.rs` calls `may_approve`: unreferenced. Without
    // `--strict` that is a warning: `ok`, no failure, exit 0.
    let r = run_in(&ws, &CALLERS_JSON);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout.trim_end(),
        expected("ok", "covered", 0, "unreferenced", false)
    );
    assert_eq!(r.stderr, SUMMARY);

    // The test directory itself is test code, also when it is scanned.
    assert_eq!(caller_state(&ws, &["src", "tests"]), "unreferenced");
    assert_eq!(caller_state(&ws, &["."]), "unreferenced");

    // A non-test file under `src` calls it: referenced, and stderr is silent.
    write_file(&ws, "src/sign.rs", SIGN);
    let r = run_in(&ws, &CALLERS_JSON);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout.trim_end(),
        expected("ok", "covered", 0, "referenced", false)
    );
    assert_eq!(r.stderr, "");
    let r = run_in(&ws, &with(&CALLERS_JSON, &["--strict"]));
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout.trim_end(),
        expected("ok", "covered", 0, "referenced", true)
    );
}

#[test]
fn without_callers_every_output_is_what_it_was() {
    let tmp = TempDirGuard::new("absent");
    let ws = workspace(&tmp);

    for (extra, strict) in [(&[][..], false), (&["--strict"][..], true)] {
        let r = run_in(&ws, &with(&CLOSURE_JSON, extra));
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert_eq!(
            r.stdout.trim_end(),
            WITHOUT_CALLERS.replace(r#""strict":false"#, &format!(r#""strict":{strict}"#))
        );
        assert!(!r.stdout.contains("callers"), "{}", r.stdout);
        assert!(!r.stdout.contains("unreferenced_symbols"), "{}", r.stdout);
        assert_eq!(r.stderr, "");
    }
    for args in [
        &["check", "--coverage"][..],
        &["check", "--coverage", "--strict"][..],
        &["check", "--coverage", "--verbose"][..],
        &["check", "--coverage", "--strict", "--verbose"][..],
    ] {
        let r = run_in(&ws, args);
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert_eq!(r.stdout, "coverage: total=1 failures=0 claim_failures=0\n");
        // `--verbose` names the kind of every span (issue #155), nothing else.
        let expected = if args.contains(&"--verbose") {
            "span-kind: REQ-INV-001 src/approval.rs:1-3 kind=impl\n"
        } else {
            ""
        };
        assert_eq!(r.stderr, expected);
    }

    // With `--callers` the JSON is the same bytes plus the two new keys.
    let r = run_in(&ws, &CALLERS_JSON);
    let stripped = r
        .stdout
        .trim_end()
        .replace(r#","callers":"unreferenced""#, "")
        .replace(r#","unreferenced_symbols":1"#, "");
    assert_eq!(stripped, WITHOUT_CALLERS);
}

#[test]
fn unreferenced_symbol_is_a_warning_without_strict() {
    let tmp = TempDirGuard::new("warn");
    let ws = workspace(&tmp);

    // Table stdout and the exit code are those of a run without `--callers`.
    let r = run_in(&ws, &["check", "--coverage", "--callers", "src"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "coverage: total=1 failures=0 claim_failures=0\n");
    assert_eq!(r.stderr, SUMMARY);
    assert!(!r.stderr.contains("unreferenced-symbol:"), "{}", r.stderr);

    // `--verbose` names the span: invariant id, file:start-end, symbol.
    let r = run_in(
        &ws,
        &["check", "--coverage", "--callers", "src", "--verbose"],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "coverage: total=1 failures=0 claim_failures=0\n");
    let lines: Vec<&str> = r
        .stderr
        .lines()
        .filter(|l| l.starts_with("unreferenced-symbol: "))
        .collect();
    assert_eq!(
        lines,
        [
            "unreferenced-symbol: REQ-INV-001 src/approval.rs:1-3 — symbol `may_approve` \
          has no non-test reference under --callers"
        ],
        "{}",
        r.stderr
    );
    assert!(r.stderr.ends_with(SUMMARY), "{}", r.stderr);
}

#[test]
fn strict_turns_an_unreferenced_symbol_into_a_failure_and_opens_its_claim() {
    let tmp = TempDirGuard::new("strict");
    let ws = workspace(&tmp);

    let r = run_in(&ws, &with(&CALLERS_JSON, &["--strict"]));
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert_eq!(
        r.stdout.trim_end(),
        expected(
            "unreferenced-symbol",
            UNREFERENCED_REASON,
            1,
            "unreferenced",
            true
        )
    );
    let r = run_in(
        &ws,
        &[
            "check",
            "--coverage",
            "--strict",
            "--verbose",
            "--callers",
            "src",
        ],
    );
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert_eq!(
        r.stdout,
        "coverage: total=1 failures=1 claim_failures=0\n  REQ-INV-001 — unreferenced-symbol\n"
    );

    // Claim coverage follows the row: `implemented` without `--strict`,
    // `open` with it, so `--claim` and `--all-claims` fail on the claim.
    let spec = ["--spec", "spec/s.reqspec"];
    let r = run_in(
        &ws,
        &with(&with(&CALLERS_JSON, &spec), &["--claim", "claim_a"]),
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout.contains(r#"{"id":"claim_a","status":"accepted","coverage":"implemented","invariants":["REQ-INV-001"]}"#),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout
            .contains(r#""claim_failures":0,"unreferenced_symbols":1}"#),
        "{}",
        r.stdout
    );

    let strict = with(&with(&CALLERS_JSON, &spec), &["--strict"]);
    let r = run_in(&ws, &with(&strict, &["--claim", "claim_a"]));
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stdout.contains(
            r#"{"id":"claim_a","status":"accepted","coverage":"open","invariants":["REQ-INV-001"]}"#
        ),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout
            .contains(r#""claim_failures":1,"unreferenced_symbols":1}"#),
        "{}",
        r.stdout
    );
    assert!(
        r.stderr
            .contains("coverage: claim claim_a has coverage `open`"),
        "{}",
        r.stderr
    );
    let r = run_in(&ws, &with(&strict, &["--all-claims"]));
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stderr
            .contains("coverage: claim claim_a has coverage `open`"),
        "{}",
        r.stderr
    );

    // The same strict commands pass once a non-test file calls the symbol.
    write_file(&ws, "src/sign.rs", SIGN);
    let r = run_in(&ws, &with(&strict, &["--claim", "claim_a"]));
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
}

#[test]
fn a_stale_span_keeps_stale_lineage_under_strict() {
    let tmp = TempDirGuard::new("stale");
    let ws = workspace(&tmp);
    // Same line count, other content: the span is `changed` and unreferenced.
    write_file(&ws, "src/approval.rs", &APPROVAL.replace("!=", "=="));

    let r = run_in(&ws, &with(&CALLERS_JSON, &["--strict"]));
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stdout.contains(r#""status":"stale-lineage""#),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout
            .contains(r#""state":"changed","callers":"unreferenced""#),
        "{}",
        r.stdout
    );
    assert!(r.stdout.contains(r#""failures":1"#), "{}", r.stdout);
}

#[test]
fn own_lines_and_longer_identifiers_are_not_references() {
    let tmp = TempDirGuard::new("own");
    let ws = tmp.path().join("ws");
    // Lines 1-3: a definition with a recursive call. Nothing else names it.
    write_file(
        &ws,
        "src/approval.rs",
        "pub fn may_approve(depth: u32) -> bool {\n    depth == 0 || may_approve(depth - 1)\n}\n",
    );
    write_file(&ws, "spec/s.reqspec", SPEC);
    add_invariant(&ws, "REQ-INV-001", "claim_a");
    attach(
        &ws,
        "REQ-INV-001",
        "src/approval.rs",
        "1-3",
        Some("approval::may_approve"),
    );
    assert_eq!(caller_state(&ws, &["src"]), "unreferenced");

    // `may_approve_all` contains the symbol but is another identifier.
    write_file(
        &ws,
        "src/bulk.rs",
        "pub fn may_approve_all() -> bool {\n    true\n}\npub fn run() -> bool {\n    may_approve_all()\n}\n",
    );
    assert_eq!(caller_state(&ws, &["src"]), "unreferenced");

    // A whole-word mention in another file is a reference.
    write_file(&ws, "src/sign.rs", SIGN);
    assert_eq!(caller_state(&ws, &["src"]), "referenced");
    std::fs::remove_file(ws.join("src/sign.rs")).expect("remove sign.rs");
    assert_eq!(caller_state(&ws, &["src"]), "unreferenced");

    // So is a line of the span's own file outside the span.
    let r = run_in(
        &ws,
        &[
            "lineage",
            "attach",
            "--remove",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/approval.rs",
            "--lines",
            "1-3",
        ],
    );
    assert_eq!(r.code, 0, "detach failed: {}", r.stderr);
    write_file(
        &ws,
        "src/approval.rs",
        "pub fn may_approve(depth: u32) -> bool {\n    depth == 0 || may_approve(depth - 1)\n}\npub fn sign() -> bool {\n    may_approve(3)\n}\n",
    );
    attach(
        &ws,
        "REQ-INV-001",
        "src/approval.rs",
        "1-3",
        Some("approval::may_approve"),
    );
    assert_eq!(caller_state(&ws, &["src"]), "referenced");
}

#[test]
fn a_reference_in_test_code_does_not_count() {
    let tmp = TempDirGuard::new("testcode");
    let ws = workspace(&tmp);
    let call = "export const ok = may_approve('al', 'bo');\n";
    for test_file in [
        "src/tests/helper.rs",
        "src/test/helper.py",
        "src/__tests__/approval.ts",
        "src/approval_test.go",
        "src/approval.test.ts",
        "src/approval.spec.ts",
        "src/test_approval.py",
    ] {
        write_file(&ws, test_file, call);
        assert_eq!(caller_state(&ws, &["src"]), "unreferenced", "{test_file}");
    }
    // `.rs`: everything from the first `#[cfg(test)]` line on is test code.
    write_file(
        &ws,
        "src/sign.rs",
        "pub fn sign() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        assert!(crate::approval::may_approve(\"a\", \"b\"));\n    }\n}\n",
    );
    assert_eq!(caller_state(&ws, &["src"]), "unreferenced");
    // The same call above that line is a reference.
    write_file(
        &ws,
        "src/sign.rs",
        "pub fn sign() -> bool {\n    crate::approval::may_approve(\"a\", \"b\")\n}\n\n#[cfg(test)]\nmod tests {}\n",
    );
    assert_eq!(caller_state(&ws, &["src"]), "referenced");
}

#[test]
fn spans_without_symbol_or_in_a_test_file_are_not_checked() {
    let tmp = TempDirGuard::new("notchecked");
    let ws = tmp.path().join("ws");
    write_file(&ws, "src/approval.rs", APPROVAL);
    write_file(&ws, "tests/approval.rs", APPROVAL_TEST);
    write_file(&ws, "spec/s.reqspec", SPEC);
    add_invariant(&ws, "REQ-INV-001", "claim_a");
    // No `--symbol`.
    attach(&ws, "REQ-INV-001", "src/approval.rs", "1-3", None);
    // A span in a test file, with a symbol nothing else names.
    attach(
        &ws,
        "REQ-INV-001",
        "tests/approval.rs",
        "1-4",
        Some("author_may_not_approve"),
    );

    let r = run_in(
        &ws,
        &with(&CALLERS_JSON, &["--strict", "--callers", "tests"]),
    );
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout.matches(r#""callers":"not-checked""#).count(),
        2,
        "{}",
        r.stdout
    );
    assert!(
        r.stdout.contains(r#""unreferenced_symbols":0"#),
        "{}",
        r.stdout
    );
    assert!(r.stdout.contains(r#""status":"ok""#), "{}", r.stdout);
    assert_eq!(r.stderr, "");
}

/// A workspace like [`workspace`], but the only span carries `symbol`.
fn workspace_with_symbol(tmp: &TempDirGuard, symbol: &str) -> PathBuf {
    let ws = tmp.path().join("ws");
    write_file(&ws, "src/approval.rs", APPROVAL);
    write_file(&ws, "spec/s.reqspec", SPEC);
    add_invariant(&ws, "REQ-INV-001", "claim_a");
    attach(&ws, "REQ-INV-001", "src/approval.rs", "1-3", Some(symbol));
    ws
}

#[test]
fn a_symbol_with_no_identifier_character_is_not_checked() {
    // Nothing can be searched for, so the span must not fail `--strict`.
    for (tag, symbol) in [
        ("noident-path", "::"),
        ("noident-op", "+"),
        ("noident-call", "()"),
    ] {
        let tmp = TempDirGuard::new(tag);
        let ws = workspace_with_symbol(&tmp, symbol);
        // `+` and `::` both occur in non-test source; neither is a reference.
        write_file(
            &ws,
            "src/other.rs",
            "pub fn two() -> u8 {\n    u8::MIN + 2\n}\n",
        );
        let r = run_in(&ws, &with(&CALLERS_JSON, &["--strict"]));
        assert_eq!(r.code, 0, "{symbol}: {} {}", r.stdout, r.stderr);
        assert_eq!(
            r.stdout,
            expected("ok", "covered", 0, "not-checked", true) + "\n",
            "{symbol}"
        );
        assert_eq!(r.stderr, "", "{symbol}");
    }
}

#[test]
fn a_signature_symbol_is_searched_by_its_name_not_its_arguments() {
    let tmp = TempDirGuard::new("signature");
    let ws = workspace_with_symbol(&tmp, "approval::may_approve(std::string::String)");
    // `String` is used, `may_approve` is not called: still unreferenced.
    write_file(
        &ws,
        "src/other.rs",
        "pub fn label() -> String {\n    String::new()\n}\n",
    );
    assert_eq!(caller_state(&ws, &["src"]), "unreferenced");
    // A real call makes it referenced.
    write_file(&ws, "src/sign.rs", SIGN);
    assert_eq!(caller_state(&ws, &["src"]), "referenced");
}

#[test]
fn a_parenthesised_path_segment_does_not_hide_the_symbol_name() {
    // `(*Gate).may_approve` (a Go method value) and an anonymous-namespace
    // path hold a `(...)` group before the name: the name is still what is
    // searched, not the segment before the group and not nothing.
    for (tag, symbol) in [
        ("paren-recv", "(*Gate).may_approve"),
        ("paren-anon", "(anonymous namespace)::may_approve"),
        ("paren-mid", "Gate::(anonymous namespace)::may_approve"),
    ] {
        let tmp = TempDirGuard::new(tag);
        let ws = workspace_with_symbol(&tmp, symbol);
        // `Gate` is used, `may_approve` is not called: still unreferenced.
        write_file(
            &ws,
            "src/other.rs",
            "pub struct Gate;\npub fn mk() -> Gate {\n    Gate\n}\n",
        );
        assert_eq!(caller_state(&ws, &["src"]), "unreferenced", "{symbol}");
        // A real call makes it referenced.
        write_file(&ws, "src/sign.rs", SIGN);
        assert_eq!(caller_state(&ws, &["src"]), "referenced", "{symbol}");
    }
}

#[path = "support/envelope.rs"]
mod envelope;

#[test]
fn callers_usage_errors_print_nothing_on_stdout() {
    let tmp = TempDirGuard::new("usage");
    let ws = workspace(&tmp);

    // No value: usage error.
    let r = run_in(&ws, &["check", "--coverage", "--callers"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(r.stdout, "");
    assert!(
        r.stderr.contains("--callers requires a directory"),
        "{}",
        r.stderr
    );

    // A path that does not exist, and one that is a file: exit 2, the path
    // on stderr, in both formats.
    for path in ["no/such/dir", "src/approval.rs"] {
        for format in ["table", "json"] {
            let r = run_in(
                &ws,
                &[
                    "check",
                    "--coverage",
                    "--format",
                    format,
                    "--callers",
                    "src",
                    "--callers",
                    path,
                ],
            );
            assert_eq!(r.code, 2, "{path}: {}", r.stderr);
            if format == "json" {
                envelope::assert_error_envelope(&r.stdout, "check", "missing_input", "not_found");
            } else {
                assert_eq!(r.stdout, "", "{path}");
            }
            assert!(
                r.stderr
                    .starts_with(&format!("raki check: --callers {path}: ")),
                "{path}: {}",
                r.stderr
            );
        }
    }

    // The usage text of an unknown flag and the help text list the flag.
    let r = run_in(&ws, &["check", "--coverage", "--bogus"]);
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("[--callers <dir>]..."), "{}", r.stderr);
    let r = run_in(&ws, &["help", "check"]);
    assert!(r.stdout.contains("[--callers <dir>]..."), "{}", r.stdout);
}

#[test]
fn callers_is_repeatable() {
    let tmp = TempDirGuard::new("repeat");
    let ws = workspace(&tmp);
    write_file(
        &ws,
        "lib/sign.ts",
        "export const ok = may_approve('al', 'bo');\n",
    );

    assert_eq!(caller_state(&ws, &["src"]), "unreferenced");
    assert_eq!(caller_state(&ws, &["src", "lib"]), "referenced");
    assert_eq!(caller_state(&ws, &["lib", "src"]), "referenced");
    // The span's file need not be under a `--callers` directory.
    assert_eq!(caller_state(&ws, &["lib"]), "referenced");
}

#[test]
fn scan_skips_non_source_skipped_directories_and_oversize_files() {
    let tmp = TempDirGuard::new("skip");
    let ws = workspace(&tmp);
    let call = "export const ok = may_approve('al', 'bo');\n";

    // The directories `should_descend` skips, and a file that is not source.
    for skipped in [
        "src/target/gen.rs",
        "src/node_modules/pkg/index.js",
        "src/.cache/gen.ts",
        "src/.git/hook.py",
        "src/notes.md",
        "src/README",
    ] {
        write_file(&ws, skipped, call);
    }
    assert_eq!(caller_state(&ws, &["src"]), "unreferenced");

    // A file over the 8 MiB read cap is skipped, not read.
    let mut big = String::from(call);
    let pad = "// padding padding padding padding padding padding padding padding\n";
    while big.len() <= 8 * 1024 * 1024 {
        big.push_str(pad);
    }
    write_file(&ws, "src/big.ts", &big);
    assert_eq!(caller_state(&ws, &["src"]), "unreferenced");

    // The same call in a small source file is found.
    write_file(&ws, "src/small.ts", call);
    assert_eq!(caller_state(&ws, &["src"]), "referenced");
}

#[cfg(unix)]
#[test]
fn scan_does_not_follow_symlinks() {
    let tmp = TempDirGuard::new("symlink");
    let ws = workspace(&tmp);
    let call = "export const ok = may_approve('al', 'bo');\n";
    // A caller outside the `--callers` directory, reachable only by symlink.
    write_file(tmp.path(), "outside/caller.ts", call);
    std::os::unix::fs::symlink(tmp.path().join("outside"), ws.join("src/linked"))
        .expect("symlink dir");
    std::os::unix::fs::symlink(
        tmp.path().join("outside/caller.ts"),
        ws.join("src/linked.ts"),
    )
    .expect("symlink file");

    assert_eq!(caller_state(&ws, &["src"]), "unreferenced");
    // Scanned directly, the same file is a reference.
    let outside = tmp.path().join("outside");
    assert_eq!(
        caller_state(&ws, &["src", &outside.to_string_lossy()]),
        "referenced"
    );
}

#[test]
fn a_span_file_outside_every_root_is_never_read() {
    let tmp = TempDirGuard::new("outside");
    let ws = workspace(&tmp);
    // Point the stored span at a file outside the workspace root (the parent
    // of `ws`) and outside `--callers`: a path the scan must not open.
    let elsewhere = TempDirGuard::new("elsewhere");
    write_file(elsewhere.path(), "secret.rs", APPROVAL);
    let outside = elsewhere.path().join("secret.rs");
    let store = ws.join(".hueraki/store/store.txt");
    let text = std::fs::read_to_string(&store).expect("read store");
    assert!(text.contains("file: src/approval.rs"), "{text}");
    std::fs::write(
        &store,
        text.replace(
            "file: src/approval.rs",
            &format!("file: {}", outside.to_string_lossy()),
        ),
    )
    .expect("write store");

    // The span is `broken` (outside the roots), and the caller state comes
    // from the `--callers` text alone: the definition in `src/approval.rs` is
    // now a mention outside the span's own file.
    let r = run_in(&ws, &CALLERS_JSON);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout
            .contains(r#""state":"broken","callers":"referenced""#),
        "{}",
        r.stdout
    );
    std::fs::remove_file(ws.join("src/approval.rs")).expect("remove");
    let r = run_in(&ws, &CALLERS_JSON);
    assert!(
        r.stdout
            .contains(r#""state":"broken","callers":"unreferenced""#),
        "{}",
        r.stdout
    );
}
