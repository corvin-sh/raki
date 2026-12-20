//! Process tests for strict closure and claim coverage (issue #74, ADR-0004):
//! `raki check --coverage --strict`, `--spec <spec> --claim <id>`,
//! `--all-claims`, `--require-nonempty`, and the span states in the closure
//! JSON.
//!
//! These spawn the compiled `raki` binary (stdout/stderr split, exit codes,
//! working directory), which cannot live as an inline `#[cfg(test)]` block in
//! `main.rs`. Same style as `tests/claim_link.rs`: zero external test crates,
//! RAII temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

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
        let path = std::env::temp_dir().join(format!("raki-strict-{tag}-{pid}-{nanos}-{seq}"));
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
const EDITED: &str = "//! REQ-X-001 guard\npub fn guard() -> bool { false }\n";

/// Two claims: `claim_a` gets an invariant in [`workspace`], `claim_b` never
/// does.
const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
priority P1 = 1\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n\
requirement b\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n";

const CLOSURE_JSON: [&str; 4] = ["check", "--coverage", "--format", "json"];

/// A workspace `<tmp>/ws` with `src/lib.rs`, `spec/s.reqspec` and a store that
/// holds `REQ-INV-001`, linked to `claim_a`, with one span `src/lib.rs:1-2`.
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
    attach(&ws);
    ws
}

fn attach(ws: &Path) {
    let r = run_in(
        ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/lib.rs",
            "--lines",
            "1-2",
            "--by",
            "al@example.com",
        ],
    );
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);
}

fn with<'a>(base: &[&'a str], extra: &[&'a str]) -> Vec<&'a str> {
    base.iter().chain(extra.iter()).copied().collect()
}

const ALL_OK: &str = r#"{"total":1,"failures":0,"entries":[{"id":"REQ-INV-001","status":"ok","reason":"covered","spans":[{"file":"src/lib.rs","line_start":1,"line_end":2,"state":"ok"}]}],"span_states":{"ok":1,"changed":0,"out-of-range":0,"broken":0},"strict":false}"#;

#[test]
fn all_ok_store_keeps_old_keys_and_adds_spans_span_states_and_strict() {
    let tmp = TempDirGuard::new("ok");
    let ws = workspace(&tmp);

    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout.trim_end(), ALL_OK);
    assert_eq!(r.stderr, "", "an all-ok store prints nothing on stderr");

    // `--strict` on the same store: only the `strict` echo differs.
    let r = run_in(&ws, &with(&CLOSURE_JSON, &["--strict"]));
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout.trim_end(),
        ALL_OK.replace(r#""strict":false"#, r#""strict":true"#)
    );

    // Table mode is the historical footer, with and without `--strict`.
    for args in [
        &["check", "--coverage"][..],
        &["check", "--coverage", "--strict"][..],
    ] {
        let r = run_in(&ws, args);
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert_eq!(r.stdout, "coverage: total=1 failures=0 claim_failures=0\n");
        assert_eq!(r.stderr, "");
    }
}

#[test]
fn edit_after_attach_fails_strict_and_passes_default() {
    let tmp = TempDirGuard::new("edit");
    let ws = workspace(&tmp);
    write_file(&ws, "src/lib.rs", EDITED);

    // Default: still `ok`, exit 0; only the span state and stderr show it.
    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout.trim_end(),
        r#"{"total":1,"failures":0,"entries":[{"id":"REQ-INV-001","status":"ok","reason":"covered","spans":[{"file":"src/lib.rs","line_start":1,"line_end":2,"state":"changed"}]}],"span_states":{"ok":0,"changed":1,"out-of-range":0,"broken":0},"strict":false}"#
    );
    let r = run_in(&ws, &["check", "--coverage"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "coverage: total=1 failures=0 claim_failures=0\n");
    assert_eq!(
        r.stderr,
        "coverage: 1 span(s) point at changed code, 0 out of range, 0 broken target(s); \
         --verbose lists them, --strict fails on them\n"
    );
    assert!(!r.stderr.contains("semantic-drift:"));

    // Strict: the entry is `stale-lineage`, one failure, exit 1.
    let r = run_in(&ws, &with(&CLOSURE_JSON, &["--strict"]));
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert_eq!(
        r.stdout.trim_end(),
        r#"{"total":1,"failures":1,"entries":[{"id":"REQ-INV-001","status":"stale-lineage","reason":"1 span(s) changed, 0 out of range, 0 broken","spans":[{"file":"src/lib.rs","line_start":1,"line_end":2,"state":"changed"}]}],"span_states":{"ok":0,"changed":1,"out-of-range":0,"broken":0},"strict":true}"#
    );
    let r = run_in(&ws, &["check", "--coverage", "--strict", "--verbose"]);
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert_eq!(
        r.stdout,
        "coverage: total=1 failures=1 claim_failures=0\n  REQ-INV-001 — stale-lineage\n"
    );
    assert!(r.stderr.contains("semantic-drift:"), "{}", r.stderr);

    // Detach + re-attach the current content: strict passes again.
    let r = run_in(
        &ws,
        &[
            "lineage",
            "attach",
            "--remove",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/lib.rs",
            "--lines",
            "1-2",
        ],
    );
    assert_eq!(r.code, 0, "detach failed: {}", r.stderr);
    attach(&ws);
    let r = run_in(&ws, &with(&CLOSURE_JSON, &["--strict"]));
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.contains(r#""state":"ok""#), "{}", r.stdout);
}

#[test]
fn deleted_target_is_broken_and_only_strict_fails() {
    let tmp = TempDirGuard::new("deleted");
    let ws = workspace(&tmp);
    std::fs::remove_file(ws.join("src/lib.rs")).expect("delete target");

    let r = run_in(&ws, &["check", "--coverage"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "coverage: total=1 failures=0 claim_failures=0\n");
    assert!(
        r.stderr.contains("1 broken target(s)"),
        "stderr names the broken target count: {}",
        r.stderr
    );
    assert!(!r.stderr.contains("broken-target:"), "{}", r.stderr);

    let r = run_in(&ws, &["check", "--coverage", "--verbose"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stderr
            .contains("broken-target: REQ-INV-001 src/lib.rs:1-2 — target is missing"),
        "{}",
        r.stderr
    );

    let r = run_in(&ws, &with(&CLOSURE_JSON, &["--strict"]));
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stdout.contains(
            r#""status":"stale-lineage","reason":"0 span(s) changed, 0 out of range, 1 broken","spans":[{"file":"src/lib.rs","line_start":1,"line_end":2,"state":"broken"}]"#
        ),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout.contains(r#""failures":1"#) && r.stdout.contains(r#""broken":1"#),
        "{}",
        r.stdout
    );
}

#[test]
fn truncated_target_is_out_of_range() {
    let tmp = TempDirGuard::new("range");
    let ws = workspace(&tmp);
    write_file(&ws, "src/lib.rs", "//! REQ-X-001 guard\n");

    let r = run_in(&ws, &with(&CLOSURE_JSON, &["--strict", "--verbose"]));
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stdout.contains(r#""state":"out-of-range""#)
            && r.stdout.contains(r#""out-of-range":1"#)
            && r.stdout.contains(r#""status":"stale-lineage""#),
        "{}",
        r.stdout
    );
    assert!(
        r.stderr
            .contains("broken-target: REQ-INV-001 src/lib.rs:1-2 — span 1-2 is past the last line"),
        "{}",
        r.stderr
    );
    let r = run_in(&ws, &["check", "--coverage"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stderr.contains("1 out of range"), "{}", r.stderr);
}

#[test]
fn span_outside_the_allowed_roots_is_broken() {
    // `--upstream` narrows the allowed roots to a directory that does not
    // hold the span's file: the span is `broken` although the file is there
    // and unchanged.
    let tmp = TempDirGuard::new("root");
    let ws = workspace(&tmp);
    std::fs::create_dir_all(ws.join("other")).expect("mkdir other");
    let r = run_in(&ws, &with(&CLOSURE_JSON, &["--upstream", "other"]));
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains(r#""state":"broken""#), "{}", r.stdout);
    let r = run_in(
        &ws,
        &with(&CLOSURE_JSON, &["--upstream", "other", "--strict"]),
    );
    assert_eq!(r.code, 1, "{}", r.stderr);
}

#[test]
fn claim_gate_passes_with_an_invariant_and_fails_without() {
    let tmp = TempDirGuard::new("claim");
    let ws = workspace(&tmp);
    let spec = ["--spec", "spec/s.reqspec"];

    // `--spec` alone lists coverage and never fails.
    let r = run_in(&ws, &with(&CLOSURE_JSON, &spec));
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout.trim_end(),
        format!(
            "{},{}",
            ALL_OK.trim_end_matches('}'),
            r#""claims":[{"id":"claim_a","status":"accepted","coverage":"implemented","invariants":["REQ-INV-001"]},{"id":"claim_b","status":"accepted","coverage":"none","invariants":[]}],"claim_failures":0}"#
        )
    );

    // A claim with an implemented invariant passes the gate.
    let r = run_in(
        &ws,
        &with(
            &CLOSURE_JSON,
            &["--strict", "--spec", "spec/s.reqspec", "--claim", "claim_a"],
        ),
    );
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains(r#""strict":true"#) && r.stdout.ends_with("\"claim_failures\":0}\n"),
        "{}",
        r.stdout
    );

    // A claim with no invariant fails it: exit 1, `failures` stays 0.
    let r = run_in(
        &ws,
        &with(
            &CLOSURE_JSON,
            &["--spec", "spec/s.reqspec", "--claim", "claim_b"],
        ),
    );
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stdout.starts_with(r#"{"total":1,"failures":0,"#)
            && r.stdout.ends_with("\"claim_failures\":1}\n"),
        "{}",
        r.stdout
    );
    assert!(
        r.stderr
            .contains("coverage: claim claim_b has coverage `none`"),
        "{}",
        r.stderr
    );
    // Table stdout names the failing claim in the footer (issue #291).
    let r = run_in(
        &ws,
        &[
            "check",
            "--coverage",
            "--spec",
            "spec/s.reqspec",
            "--claim",
            "claim_b",
        ],
    );
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert_eq!(r.stdout, "coverage: total=1 failures=0 claim_failures=1\n");

    // Under `--strict` a stale span takes the claim back to `open`.
    write_file(&ws, "src/lib.rs", EDITED);
    let r = run_in(
        &ws,
        &with(
            &CLOSURE_JSON,
            &["--strict", "--spec", "spec/s.reqspec", "--claim", "claim_a"],
        ),
    );
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stdout.contains(
            r#"{"id":"claim_a","status":"accepted","coverage":"open","invariants":["REQ-INV-001"]}"#
        ) && r.stdout.ends_with("\"claim_failures\":1}\n"),
        "{}",
        r.stdout
    );
    // Without `--strict` the same store still calls it implemented.
    let r = run_in(
        &ws,
        &with(
            &CLOSURE_JSON,
            &["--spec", "spec/s.reqspec", "--claim", "claim_a"],
        ),
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
}

#[test]
fn all_claims_fails_on_an_active_uncovered_claim_only() {
    let tmp = TempDirGuard::new("all");
    let ws = workspace(&tmp);

    let all = with(&CLOSURE_JSON, &["--spec", "spec/s.reqspec", "--all-claims"]);
    let r = run_in(&ws, &all);
    assert_eq!(r.code, 1, "claim_b has no invariant: {}", r.stderr);
    assert!(
        r.stdout.ends_with("\"claim_failures\":1}\n"),
        "{}",
        r.stdout
    );

    // `--claim` and `--all-claims` on the same claim count it once.
    let r = run_in(&ws, &with(&all, &["--claim", "claim_b"]));
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stdout.ends_with("\"claim_failures\":1}\n"),
        "{}",
        r.stdout
    );

    // An inactive claim (here: waived) is not required to be covered.
    write_file(
        &ws,
        "spec/s.reqspec",
        &SPEC.replace(
            "  priority P1\n  source pol\n{",
            "  priority P1\n  source pol\n  status waived\n{",
        ),
    );
    let r = run_in(&ws, &all);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout
            .contains(r#"{"id":"claim_b","status":"waived","coverage":"none","invariants":[]}"#)
            && r.stdout.ends_with("\"claim_failures\":0}\n"),
        "{}",
        r.stdout
    );
    // ... but naming it with `--claim` still needs `implemented`.
    let r = run_in(&ws, &with(&all, &["--claim", "claim_b"]));
    assert_eq!(r.code, 1, "{}", r.stderr);
}

#[test]
fn deferred_invariant_with_trigger_covers_all_claims_but_not_claim() {
    let tmp = TempDirGuard::new("deferred");
    let ws = workspace(&tmp);
    // Only `claim_a` in the spec, and its invariant deferred with a trigger.
    let one_claim = SPEC.split("requirement b").next().expect("claim a");
    write_file(&ws, "spec/s.reqspec", one_claim);
    let store = ws.join(".hueraki/store/store.txt");
    let text = std::fs::read_to_string(&store).expect("read store");
    assert!(text.contains("status: implemented\n"), "{text}");
    std::fs::write(
        &store,
        text.replace(
            "status: implemented\n",
            "status: deferred\ndefer-trigger: after the next audit\n",
        ),
    )
    .expect("write store");

    let base = with(&CLOSURE_JSON, &["--spec", "spec/s.reqspec"]);
    let r = run_in(&ws, &with(&base, &["--all-claims"]));
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains(r#""coverage":"deferred""#),
        "{}",
        r.stdout
    );
    let r = run_in(&ws, &with(&base, &["--claim", "claim_a"]));
    assert_eq!(r.code, 1, "--claim needs `implemented`: {}", r.stdout);
}

#[test]
fn usage_and_input_errors_never_exit_0_or_1() {
    let tmp = TempDirGuard::new("usage");
    let ws = workspace(&tmp);
    write_file(&ws, "spec/bad.reqspec", "this is not a reqspec\n");

    // Every one is exit 2; the JSON `status` and the diagnostic kind say
    // which error it is (ADR-0031 section 3).
    let cases: [(&[&str], (&str, &str), &str); 9] = [
        // Unknown claim id.
        (
            &["--spec", "spec/s.reqspec", "--claim", "claim_nope"],
            ("missing_input", "not_found"),
            "unknown claim `claim_nope`",
        ),
        // Selectors without `--spec`.
        (
            &["--claim", "claim_a"],
            ("usage_error", "usage"),
            "need --spec",
        ),
        (&["--all-claims"], ("usage_error", "usage"), "need --spec"),
        // Flags without their value.
        (&["--store"], ("usage_error", "usage"), "--store requires"),
        (&["--spec"], ("usage_error", "usage"), "--spec requires"),
        (
            &["--spec", "spec/s.reqspec", "--claim"],
            ("usage_error", "usage"),
            "--claim requires",
        ),
        // Spec file errors are operational, not usage and not "closure failed".
        (
            &["--spec", "spec/missing.reqspec"],
            ("missing_input", "not_found"),
            "failed to read",
        ),
        (
            &["--spec", "spec/bad.reqspec"],
            ("malformed_input", "parse"),
            "invalid ReqSpec",
        ),
        (
            &["--spec", "spec/bad.reqspec", "--all-claims"],
            ("malformed_input", "parse"),
            "invalid ReqSpec",
        ),
    ];
    for (extra, (status, kind), message) in cases {
        for format in [&["check", "--coverage"][..], &CLOSURE_JSON[..]] {
            let r = run_in(&ws, &with(format, extra));
            assert_eq!(r.code, 2, "{extra:?}: {} {}", r.stdout, r.stderr);
            assert!(r.stderr.contains(message), "{extra:?}: {}", r.stderr);
            if format.contains(&"json") {
                // An error prints no report: only the error envelope.
                envelope::assert_error_envelope(&r.stdout, "check", status, kind);
            } else {
                assert_eq!(r.stdout, "", "{extra:?}: an error prints no report");
            }
        }
    }
}

#[path = "support/envelope.rs"]
mod envelope;

#[test]
fn require_nonempty_refuses_an_empty_and_a_missing_store() {
    let tmp = TempDirGuard::new("nonempty");
    let empty = tmp.path().join("empty");
    std::fs::create_dir_all(&empty).expect("mkdir");

    // A store directory that holds no invariant is refused (exit 2), with
    // and without the flag.
    std::fs::create_dir_all(empty.join(".hueraki/store")).expect("mkdir store");
    let r = run_in(&empty, &["check", "--coverage"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(r.stdout, "");
    let r = run_in(&empty, &["check", "--coverage", "--require-nonempty"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("--require-nonempty"), "{}", r.stderr);
    assert_eq!(r.stdout, "");

    // Missing store named with `--store`: unreadable input, exit 2, with
    // and without the flag.
    let missing = ["--store", "/nonexistent/raki-store"];
    let r = run_in(&empty, &with(&CLOSURE_JSON, &missing));
    assert_eq!(r.code, 2, "{}", r.stderr);
    envelope::assert_error_envelope(&r.stdout, "check", "missing_input", "not_found");
    let r = run_in(
        &empty,
        &with(&with(&CLOSURE_JSON, &missing), &["--require-nonempty"]),
    );
    assert_eq!(r.code, 2, "{}", r.stderr);
    envelope::assert_error_envelope(&r.stdout, "check", "missing_input", "not_found");

    // A store with an invariant passes the guard.
    let ws = workspace(&tmp);
    let r = run_in(&ws, &["check", "--coverage", "--require-nonempty"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "coverage: total=1 failures=0 claim_failures=0\n");
}

#[test]
fn store_without_a_value_is_a_usage_error() {
    let tmp = TempDirGuard::new("store-value");
    let ws = workspace(&tmp);
    let r = run_in(&ws, &["check", "--coverage", "--store"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("--store requires"), "{}", r.stderr);
    assert_eq!(r.stdout, "");
}

/// `lineage attach` with an explicit file and line range.
fn attach_span(ws: &Path, file: &str, lines: &str) {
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
            "--by",
            "al@example.com",
        ],
    );
    assert_eq!(r.code, 0, "attach {file} failed: {}", r.stderr);
}

#[test]
fn unchanged_span_past_the_read_cap_is_ok_under_strict() {
    // A file over 8 MiB with the span on its last line: the span is found and
    // its digest verified, not judged against the first 8 MiB only.
    let tmp = TempDirGuard::new("big");
    let ws = workspace(&tmp);
    let mut big =
        "// pad pad pad pad pad pad pad pad pad pad pad pad pad pad pad pad\n".repeat(150_000);
    assert!(big.len() > 8 * 1024 * 1024);
    big.push_str("pub fn guard() -> bool { true }\n");
    write_file(&ws, "src/big.rs", &big);
    attach_span(&ws, "src/big.rs", "150001-150001");

    let r = run_in(&ws, &with(&CLOSURE_JSON, &["--strict"]));
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains(
            "{\"file\":\"src/big.rs\",\"line_start\":150001,\"line_end\":150001,\"state\":\"ok\"}"
        ),
        "{}",
        r.stdout
    );
    assert_eq!(r.stderr, "");

    // An edit past the cap is still seen.
    let edited = big.replace("{ true }", "{ false }");
    write_file(&ws, "src/big.rs", &edited);
    let r = run_in(&ws, &with(&CLOSURE_JSON, &["--strict"]));
    assert_eq!(r.code, 1, "{}", r.stdout);
    assert!(
        r.stdout
            .contains("\"line_end\":150001,\"state\":\"changed\"}"),
        "{}",
        r.stdout
    );
}

#[test]
fn verbose_names_a_changed_span_that_has_no_stored_digest() {
    // Attached before the file existed: no digest is stored, so the span is
    // `changed` and has no `semantic-drift:` line. `--verbose` must still
    // name it, as the summary line promises.
    let tmp = TempDirGuard::new("nodigest");
    let ws = workspace(&tmp);
    attach_span(&ws, "src/later.rs", "1-1");
    write_file(&ws, "src/later.rs", "fn x() {}\n");

    let r = run_in(&ws, &["check", "--coverage"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stderr.contains("1 span(s) point at changed code"),
        "{}",
        r.stderr
    );
    assert!(!r.stderr.contains("unverified-span:"), "{}", r.stderr);

    let r = run_in(&ws, &["check", "--coverage", "--verbose"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "coverage: total=1 failures=0 claim_failures=0\n");
    assert!(
        r.stderr.contains(
            "unverified-span: REQ-INV-001 src/later.rs:1-1 — no stored evidence digest; \
             re-attach to record one"
        ),
        "{}",
        r.stderr
    );
    assert!(!r.stderr.contains("broken-target:"), "{}", r.stderr);
}

// ----- issue #84: targets that are not valid UTF-8 -----

/// Line 1 holds the byte 0xE9 (Latin-1 `é`), an invalid UTF-8 sequence.
const RAW_SOURCE: &[u8] = b"// caf\xe9\npub fn guard() -> bool { true }\n";
const RAW_EDITED: &[u8] = b"// caf\xe9\npub fn guard() -> bool { false }\n";
const RAW_TRUNCATED: &[u8] = b"// caf\xe9\n";

fn write_raw(root: &Path, rel: &str, bytes: &[u8]) {
    assert!(
        std::str::from_utf8(bytes).is_err(),
        "the fixture must not be valid UTF-8"
    );
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir for write_raw");
    }
    std::fs::write(&path, bytes).expect("write_raw");
}

/// [`workspace`] plus a second span `src/bin.rs:2-2` attached while the file
/// holds [`RAW_SOURCE`].
fn non_utf8_workspace(tmp: &TempDirGuard) -> PathBuf {
    let ws = workspace(tmp);
    write_raw(&ws, "src/bin.rs", RAW_SOURCE);
    let r = run_in(
        &ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/bin.rs",
            "--lines",
            "2-2",
            "--by",
            "al@example.com",
        ],
    );
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);
    assert!(
        !r.stderr.contains("warning"),
        "a readable non-UTF-8 target is not a broken target: {}",
        r.stderr
    );
    ws
}

fn bin_span(state: &str) -> String {
    format!(r#"{{"file":"src/bin.rs","line_start":2,"line_end":2,"state":"{state}"}}"#)
}

fn count_lines(stderr: &str, prefix: &str) -> usize {
    stderr.lines().filter(|l| l.starts_with(prefix)).count()
}

#[test]
fn non_utf8_changed_span_gets_one_semantic_drift_line_under_verbose() {
    let tmp = TempDirGuard::new("raw-changed");
    let ws = non_utf8_workspace(&tmp);
    write_raw(&ws, "src/bin.rs", RAW_EDITED);

    let verbose = run_in(&ws, &with(&CLOSURE_JSON, &["--verbose"]));
    assert_eq!(verbose.code, 0, "{}", verbose.stderr);
    assert!(
        verbose.stdout.contains(&bin_span("changed")),
        "{}",
        verbose.stdout
    );
    assert!(
        verbose.stdout.contains(r#""changed":1"#),
        "{}",
        verbose.stdout
    );
    assert_eq!(
        count_lines(&verbose.stderr, "semantic-drift:"),
        1,
        "{}",
        verbose.stderr
    );
    assert!(
        verbose
            .stderr
            .contains("semantic-drift: lineage for REQ-INV-001 at src/bin.rs:2-2 points at changed code since attach"),
        "{}",
        verbose.stderr
    );
    assert!(
        !verbose.stderr.contains("broken-target:") && !verbose.stderr.contains("unverified-span:"),
        "{}",
        verbose.stderr
    );

    // Without `--verbose`: the summary line only, the same stdout.
    let quiet = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(quiet.code, 0, "{}", quiet.stderr);
    assert_eq!(quiet.stdout, verbose.stdout);
    assert_eq!(
        quiet.stderr,
        "coverage: 1 span(s) point at changed code, 0 out of range, 0 broken target(s); \
         --verbose lists them, --strict fails on them\n"
    );

    // `--strict` fails on it, with and without `--verbose`.
    let strict = run_in(&ws, &with(&CLOSURE_JSON, &["--strict"]));
    assert_eq!(strict.code, 1, "{}", strict.stderr);
    assert!(
        strict.stdout.contains(&bin_span("changed")),
        "{}",
        strict.stdout
    );
    assert!(
        !strict.stderr.contains("semantic-drift:"),
        "{}",
        strict.stderr
    );
    let strict_verbose = run_in(&ws, &with(&CLOSURE_JSON, &["--strict", "--verbose"]));
    assert_eq!(strict_verbose.code, 1, "{}", strict_verbose.stderr);
    assert_eq!(strict_verbose.stdout, strict.stdout);
    assert_eq!(
        count_lines(&strict_verbose.stderr, "semantic-drift:"),
        1,
        "{}",
        strict_verbose.stderr
    );
}

#[test]
fn non_utf8_unchanged_span_is_ok_and_silent() {
    let tmp = TempDirGuard::new("raw-ok");
    let ws = non_utf8_workspace(&tmp);

    for args in [
        with(&CLOSURE_JSON, &["--verbose"]),
        with(&CLOSURE_JSON, &["--strict", "--verbose"]),
        with(&CLOSURE_JSON, &[]),
    ] {
        let r = run_in(&ws, &args);
        assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
        assert!(r.stdout.contains(&bin_span("ok")), "{}", r.stdout);
        assert!(
            r.stdout
                .contains(r#""span_states":{"ok":2,"changed":0,"out-of-range":0,"broken":0}"#),
            "{}",
            r.stdout
        );
        for marker in [
            "semantic-drift:",
            "broken-target:",
            "unverified-span:",
            "closure:",
        ] {
            assert!(!r.stderr.contains(marker), "{marker} in: {}", r.stderr);
        }
        // Only the `span-kind:` lines of `--verbose` (issue #155), if any.
        assert!(
            r.stderr.lines().all(|line| line.starts_with("span-kind: ")),
            "{}",
            r.stderr
        );
    }
}

#[test]
fn non_utf8_truncated_span_is_out_of_range_with_a_broken_target_line() {
    let tmp = TempDirGuard::new("raw-range");
    let ws = non_utf8_workspace(&tmp);
    write_raw(&ws, "src/bin.rs", RAW_TRUNCATED);

    let verbose = run_in(&ws, &with(&CLOSURE_JSON, &["--verbose"]));
    assert_eq!(verbose.code, 0, "{}", verbose.stderr);
    assert!(
        verbose.stdout.contains(&bin_span("out-of-range")),
        "{}",
        verbose.stdout
    );
    assert_eq!(
        count_lines(&verbose.stderr, "broken-target:"),
        1,
        "{}",
        verbose.stderr
    );
    assert!(
        verbose
            .stderr
            .contains("broken-target: REQ-INV-001 src/bin.rs:2-2 — span 2-2 is past the last line"),
        "{}",
        verbose.stderr
    );
    assert!(
        !verbose.stderr.contains("semantic-drift:") && !verbose.stderr.contains("unverified-span:"),
        "{}",
        verbose.stderr
    );

    let quiet = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(quiet.code, 0, "{}", quiet.stderr);
    assert_eq!(quiet.stdout, verbose.stdout);
    assert!(quiet.stderr.contains("1 out of range"), "{}", quiet.stderr);
    assert!(!quiet.stderr.contains("broken-target:"), "{}", quiet.stderr);

    let strict = run_in(&ws, &with(&CLOSURE_JSON, &["--strict"]));
    assert_eq!(strict.code, 1, "{}", strict.stderr);
}

#[test]
fn non_utf8_deleted_target_is_broken_with_a_broken_target_line() {
    let tmp = TempDirGuard::new("raw-broken");
    let ws = non_utf8_workspace(&tmp);
    std::fs::remove_file(ws.join("src/bin.rs")).expect("delete target");

    let r = run_in(&ws, &with(&CLOSURE_JSON, &["--verbose"]));
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains(&bin_span("broken")), "{}", r.stdout);
    assert_eq!(count_lines(&r.stderr, "broken-target:"), 1, "{}", r.stderr);
    assert!(
        r.stderr
            .contains("broken-target: REQ-INV-001 src/bin.rs:2-2 — "),
        "{}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("semantic-drift:") && !r.stderr.contains("unverified-span:"),
        "{}",
        r.stderr
    );
}

#[test]
fn non_utf8_changed_span_without_a_digest_gets_one_unverified_span_line() {
    // Attached before the file existed: no stored digest.
    let tmp = TempDirGuard::new("raw-nodigest");
    let ws = workspace(&tmp);
    attach_span(&ws, "src/bin.rs", "2-2");
    write_raw(&ws, "src/bin.rs", RAW_SOURCE);

    let r = run_in(&ws, &with(&CLOSURE_JSON, &["--verbose"]));
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains(&bin_span("changed")), "{}", r.stdout);
    assert_eq!(
        count_lines(&r.stderr, "unverified-span:"),
        1,
        "{}",
        r.stderr
    );
    assert!(
        r.stderr
            .contains("unverified-span: REQ-INV-001 src/bin.rs:2-2 — "),
        "{}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("semantic-drift:") && !r.stderr.contains("broken-target:"),
        "{}",
        r.stderr
    );
}

#[test]
fn non_utf8_lineage_query_never_pairs_stale_with_semantic_drift() {
    let tmp = TempDirGuard::new("raw-lineage");
    let ws = non_utf8_workspace(&tmp);
    let query = ["lineage", "--file", "src/bin.rs"];
    let row = |stdout: &str| {
        stdout
            .lines()
            .find(|l| l.contains("src/bin.rs:2-2"))
            .unwrap_or_else(|| panic!("no src/bin.rs row in:\n{stdout}"))
            .to_owned()
    };

    // Unchanged: intact, silent.
    let r = run_in(&ws, &query);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(!row(&r.stdout).contains("stale"), "{}", r.stdout);
    assert!(!r.stderr.contains("semantic-drift:"), "{}", r.stderr);

    // Edited in range: the drift line, and the target is not called broken.
    write_raw(&ws, "src/bin.rs", RAW_EDITED);
    let r = run_in(&ws, &query);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(!row(&r.stdout).contains("stale"), "{}", r.stdout);
    assert_eq!(count_lines(&r.stderr, "semantic-drift:"), 1, "{}", r.stderr);

    // Truncated: a broken target, and no drift line.
    write_raw(&ws, "src/bin.rs", RAW_TRUNCATED);
    let r = run_in(&ws, &query);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        row(&r.stdout).contains("(stale: broken target)"),
        "{}",
        r.stdout
    );
    assert!(!r.stderr.contains("semantic-drift:"), "{}", r.stderr);
}
