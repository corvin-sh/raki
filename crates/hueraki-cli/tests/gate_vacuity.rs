//! Process tests for the gates that must not pass on nothing (issue #122,
//! ADR-0013).
//!
//! | Claim | Test |
//! |---|---|
//! | `claim_closure_gate_needs_invariants` | [`claim_closure_gate_needs_invariants_holds_for_a_missing_and_an_empty_store`] |
//! | `claim_all_claims_gate_needs_claims` | [`claim_all_claims_gate_needs_claims_holds_for_a_claimless_spec`] |
//! | `claim_drift_reads_pinned_source` | [`claim_drift_reads_pinned_source_holds_when_the_cited_file_changes`] |
//!
//! The other tests cover the rest of ADR-0013: `--require-nonempty`, a
//! pinned source that cannot be read is an error, the source root, the
//! counts in the summary, `--require-pinned` and `raki source hash`.
//!
//! `.hueraki/store` links each claim to its test function by symbol, so
//! `raki check --coverage --strict` reports an edit of one of the three tests
//! above as a changed span until the span is attached again.
//!
//! Same style as the sibling process tests: zero external test crates, RAII
//! temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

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
        let path = std::env::temp_dir().join(format!("raki-vacuity-{tag}-{pid}-{nanos}-{seq}"));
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

#[derive(Debug, PartialEq, Eq)]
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

/// The value of the first `"key":"value"` pair in `json`.
fn json_string_field<'a>(json: &'a str, key: &str) -> &'a str {
    let marker = format!("\"{key}\":\"");
    let start = json
        .find(&marker)
        .unwrap_or_else(|| panic!("no string field `{key}` in: {json}"))
        + marker.len();
    let len = json[start..]
        .find('"')
        .unwrap_or_else(|| panic!("unterminated string field `{key}` in: {json}"));
    &json[start..start + len]
}

/// The value of the first `"key":<number>` pair in `json`.
fn json_number_field(json: &str, key: &str) -> u64 {
    let marker = format!("\"{key}\":");
    let start = json
        .find(&marker)
        .unwrap_or_else(|| panic!("no field `{key}` in: {json}"))
        + marker.len();
    let digits: String = json[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits
        .parse()
        .unwrap_or_else(|_| panic!("field `{key}` is not a number in: {json}"))
}

// ---------------------------------------------------------------------------
// Closure fixtures
// ---------------------------------------------------------------------------

/// A spec that parses and declares no claim.
const CLAIMLESS_SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n";

/// A spec with one claim, `claim_a`.
const ONE_CLAIM_SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n";

/// A store with one invariant and no lineage.
const ONE_INVARIANT_STORE: &str = "type: invariant\n\
id: REQ-INV-001\n\
title: t\n\
seam: model\n\
kind: validation\n\
detection: manual\n\
confidence: 3\n\
upstream-ref: claim:claim_a\n\
enforcement-mechanism: runtime-check\n\
status: proposed\n\
adversarial-coverage: optional\n\
claim: claim_a\n";

/// The closure invocations a missing or empty store is tried with: text and
/// JSON, with and without `--strict`.
const CLOSURE_FORMS: [&[&str]; 4] = [
    &["check", "--coverage"],
    &["check", "--coverage", "--strict"],
    &["check", "--coverage", "--format", "json"],
    &["check", "--coverage", "--strict", "--format", "json"],
];

#[path = "support/envelope.rs"]
mod envelope;

/// No closure report reaches stdout: nothing in text mode, and under
/// `--format json` the one error envelope with `status` and a diagnostic
/// of `kind` (ADR-0031 section 3).
fn assert_no_closure_report(run: &Run, shown: &str, status: &str, kind: &str) {
    if shown.contains("--format json") {
        envelope::assert_error_envelope(&run.stdout, "check", status, kind);
    } else {
        assert!(run.stdout.is_empty(), "`{shown}`: stdout {}", run.stdout);
    }
    // No report: the summary line and the `total` key are not printed (the
    // refusal message may name the count).
    assert!(
        !run.stdout.contains("coverage: total=") && !run.stdout.contains("\"total\":0"),
        "`{shown}`: {}",
        run.stdout
    );
}

// ---------------------------------------------------------------------------
// claim_closure_gate_needs_invariants
// ---------------------------------------------------------------------------

/// `claim_closure_gate_needs_invariants`: a closure gate
/// that has no invariant to check never ends in the presence band (0 or 1).
/// A store directory that is not there is 2, the default one included; a
/// store that opens and holds nothing is 2. No report reaches stdout.
#[test]
fn claim_closure_gate_needs_invariants_holds_for_a_missing_and_an_empty_store() {
    // --- the default store is not there: 2 -------------------------------
    let bare = TempDirGuard::new("no-store");
    for args in CLOSURE_FORMS {
        let shown = args.join(" ");
        let r = run_in(bare.path(), args);
        assert_eq!(r.code, 2, "`{shown}`: {}", r.stderr);
        assert_no_closure_report(&r, &shown, "missing_input", "not_found");
        assert!(
            r.stderr.contains(".hueraki/store"),
            "`{shown}`: stderr names the path: {}",
            r.stderr
        );
    }
    assert!(
        !bare.path().join(".hueraki").exists(),
        "the check created the store"
    );
    // `--require-nonempty` does not turn the missing directory into a refusal.
    let r = run_in(bare.path(), &["check", "--coverage", "--require-nonempty"]);
    assert_eq!(r.code, 2, "{}", r.stderr);

    // --- an explicit store that is not there: still 2 (ADR-0011) ---------
    let r = run_in(
        bare.path(),
        &["check", "--coverage", "--store", "no-such-dir"],
    );
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    assert!(r.stderr.contains("no-such-dir"), "{}", r.stderr);

    // --- the store opens and holds no invariant: 2 ------------------------
    let empty = TempDirGuard::new("empty-store");
    std::fs::create_dir_all(empty.path().join(".hueraki/store")).expect("mkdir store");
    std::fs::create_dir_all(empty.path().join("elsewhere")).expect("mkdir store");
    write_file(empty.path(), "blank/store.txt", "");
    for store in [None, Some("elsewhere"), Some("blank")] {
        for form in CLOSURE_FORMS {
            let mut args = form.to_vec();
            if let Some(dir) = store {
                args.extend_from_slice(&["--store", dir]);
            }
            let shown = args.join(" ");
            let r = run_in(empty.path(), &args);
            assert!(
                r.code != 0 && r.code != 1,
                "`{shown}`: exit {} is in the presence band: {}",
                r.code,
                r.stderr
            );
            assert_eq!(r.code, 2, "`{shown}`: {}", r.stderr);
            assert_no_closure_report(&r, &shown, "refused", "refused");
            assert!(
                r.stderr.contains(store.unwrap_or(".hueraki/store")),
                "`{shown}`: stderr names the store: {}",
                r.stderr
            );
            assert!(
                r.stderr.contains("holds no invariants"),
                "`{shown}`: {}",
                r.stderr
            );
        }
    }

    // --- a store with an invariant is checked ------------------------------
    write_file(
        empty.path(),
        ".hueraki/store/store.txt",
        ONE_INVARIANT_STORE,
    );
    for form in CLOSURE_FORMS {
        let checked = run_in(empty.path(), form);
        assert!(checked.stdout.contains("total"), "{}", checked.stdout);
    }
}

/// `--require-nonempty` stays an accepted flag: an empty store is refused
/// with exit 2 with it and without it, a missing one is exit 2, and a store
/// with an invariant is checked.
#[test]
fn require_nonempty_is_accepted_and_changes_no_exit_code() {
    let bare = TempDirGuard::new("flag-no-store");
    let empty = TempDirGuard::new("flag-empty-store");
    std::fs::create_dir_all(empty.path().join(".hueraki/store")).expect("mkdir store");
    for flag in [&[][..], &["--require-nonempty"]] {
        let mut args = vec!["check", "--coverage"];
        args.extend_from_slice(flag);
        let shown = args.join(" ");
        let missing = run_in(bare.path(), &args);
        assert_eq!(missing.code, 2, "`{shown}`: {}", missing.stderr);
        let refused = run_in(empty.path(), &args);
        assert_eq!(refused.code, 2, "`{shown}`: {}", refused.stderr);
        assert!(refused.stdout.is_empty(), "`{shown}`: {}", refused.stdout);
        assert!(
            refused.stderr.contains("holds no invariants"),
            "`{shown}`: {}",
            refused.stderr
        );
    }
    let with_flag = run_in(empty.path(), &["check", "--coverage", "--require-nonempty"]);
    assert!(
        with_flag.stderr.contains("--require-nonempty"),
        "{}",
        with_flag.stderr
    );
    assert!(!bare.path().join(".hueraki").exists());

    write_file(
        empty.path(),
        ".hueraki/store/store.txt",
        ONE_INVARIANT_STORE,
    );
    let plain = run_in(empty.path(), &["check", "--coverage"]);
    let flagged = run_in(empty.path(), &["check", "--coverage", "--require-nonempty"]);
    assert_eq!(flagged, plain, "the flag changes nothing on a filled store");
    assert!(plain.stdout.contains("total=1"), "{}", plain.stdout);
}

// ---------------------------------------------------------------------------
// claim_all_claims_gate_needs_claims
// ---------------------------------------------------------------------------

/// `claim_all_claims_gate_needs_claims`: `--all-claims` on
/// a spec that parses and declares no claim never ends in the presence band:
/// exit 2, the spec on stderr, no closure report. A spec with a claim, and
/// `--spec` without `--all-claims`, are checked.
#[test]
fn claim_all_claims_gate_needs_claims_holds_for_a_claimless_spec() {
    let ws = TempDirGuard::new("claimless");
    write_file(ws.path(), ".hueraki/store/store.txt", ONE_INVARIANT_STORE);
    write_file(ws.path(), "none.reqspec", CLAIMLESS_SPEC);
    write_file(ws.path(), "one.reqspec", ONE_CLAIM_SPEC);

    for format in [&[][..], &["--format", "json"]] {
        let mut args = vec![
            "check",
            "--coverage",
            "--spec",
            "none.reqspec",
            "--all-claims",
        ];
        args.extend_from_slice(format);
        let shown = args.join(" ");
        let r = run_in(ws.path(), &args);
        assert!(
            r.code != 0 && r.code != 1,
            "`{shown}`: exit {} is in the presence band: {}",
            r.code,
            r.stderr
        );
        assert_eq!(r.code, 2, "`{shown}`: {}", r.stderr);
        assert_no_closure_report(&r, &shown, "refused", "refused");
        assert!(r.stderr.contains("none.reqspec"), "`{shown}`: {}", r.stderr);
        assert!(
            r.stderr.contains("declares no claims"),
            "`{shown}`: {}",
            r.stderr
        );
    }

    // A spec with a claim, and `--spec` without `--all-claims`: a report.
    for args in [
        &[
            "check",
            "--coverage",
            "--spec",
            "one.reqspec",
            "--all-claims",
        ][..],
        &[
            "check",
            "--coverage",
            "--spec",
            "one.reqspec",
            "--all-claims",
            "--format",
            "json",
        ],
        &["check", "--coverage", "--spec", "none.reqspec"],
        &[
            "check",
            "--coverage",
            "--spec",
            "none.reqspec",
            "--format",
            "json",
        ],
    ] {
        let shown = args.join(" ");
        let checked = run_in(ws.path(), args);
        assert!(checked.stdout.contains("total"), "`{shown}`");
    }
}

// ---------------------------------------------------------------------------
// Drift fixtures
// ---------------------------------------------------------------------------

const POLICY: &str =
    "# Policy\nReceipts are kept for seven years.\nRefunds need a receipt.\nEnd.\n";
const POLICY_EDITED: &str =
    "# Policy\nReceipts are kept for two years.\nRefunds need a receipt.\nEnd.\n";

/// A spec with one claim on the source `pol`, declared by `pol_line`, and
/// `extra` further declarations before the claim.
fn drift_spec(pol_line: &str, extra: &str) -> String {
    format!(
        "module m\n\
person al {{\n  email = \"al@example.com\"\n}}\n\
priority P0 = 0\n\
{pol_line}\n\
{extra}\
requirement keep\n  owner al\n  priority P0\n  source pol\n{{\n  subject s.t\n  must x.y == 1\n}}\n"
    )
}

/// `raki source hash <file> --lines <lines>` from `cwd`; the digest.
fn source_hash(cwd: &Path, file: &str, lines: &str) -> String {
    let r = run_in(cwd, &["source", "hash", file, "--lines", lines]);
    assert_eq!(r.code, 0, "source hash {file} {lines}: {}", r.stderr);
    let digest = r.stdout.trim_end_matches('\n').to_owned();
    assert_eq!(r.stdout, format!("{digest}\n"));
    assert!(
        digest.len() == 16
            && digest
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "not a 16-hex digest: {digest}"
    );
    digest
}

/// A workspace `ws/` with `.hueraki/`, `docs/policy.md` and
/// `specs/s.reqspec`, whose source `pol` is pinned to lines 2..3 of the
/// policy. Returns the workspace root.
fn pinned_workspace(tmp: &TempDirGuard) -> PathBuf {
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(ws.join(".hueraki")).expect("mkdir .hueraki");
    write_file(&ws, "docs/policy.md", POLICY);
    let pin = source_hash(&ws, "docs/policy.md", "2..3");
    write_file(
        &ws,
        "specs/s.reqspec",
        &drift_spec(
            &format!("source pol = markdown(\"docs/policy.md\") lines 2..3 hash \"{pin}\""),
            "",
        ),
    );
    ws
}

const SNAPSHOT: [&str; 5] = [
    "drift",
    "--from",
    "specs/s.reqspec",
    "--to",
    "specs/s.reqspec",
];
const SNAPSHOT_JSON: [&str; 7] = [
    "drift",
    "--from",
    "specs/s.reqspec",
    "--to",
    "specs/s.reqspec",
    "--format",
    "json",
];

// ---------------------------------------------------------------------------
// claim_drift_reads_pinned_source
// ---------------------------------------------------------------------------

/// `claim_drift_reads_pinned_source`: `drift --from A --to B` reads the lines a
/// pinned source cites. The same two spec files give exit 0 while the cited
/// file is as pinned and exit 1 (status `drift`) once it is edited; the event
/// names the source and the claim that cites it.
#[test]
fn claim_drift_reads_pinned_source_holds_when_the_cited_file_changes() {
    let tmp = TempDirGuard::new("pinned");
    let ws = pinned_workspace(&tmp);

    // Unchanged file: verified, no event.
    let before = run_in(&ws, &SNAPSHOT_JSON);
    assert_eq!(before.code, 0, "{} {}", before.stdout, before.stderr);
    assert_eq!(json_string_field(&before.stdout, "status"), "ok");
    assert_eq!(json_number_field(&before.stdout, "drift_events"), 0);
    assert_eq!(json_number_field(&before.stdout, "sources_verified"), 1);
    let text = run_in(&ws, &SNAPSHOT);
    assert_eq!(text.code, 0, "{}", text.stderr);
    assert_eq!(
        text.stdout,
        "drift_events=0\nsources_verified=1 sources_unpinned=0\n"
    );

    // An edit outside the cited lines is not drift.
    write_file(&ws, "docs/policy.md", &POLICY.replace("End.", "The end."));
    assert_eq!(run_in(&ws, &SNAPSHOT).code, 0);

    // An edit inside them is: the spec files did not change, the result does.
    write_file(&ws, "docs/policy.md", POLICY_EDITED);
    let after = run_in(&ws, &SNAPSHOT_JSON);
    assert_eq!(after.code, 1, "{} {}", after.stdout, after.stderr);
    assert_eq!(json_string_field(&after.stdout, "status"), "drift");
    assert_eq!(json_number_field(&after.stdout, "drift_events"), 1);
    assert_eq!(json_number_field(&after.stdout, "sources_verified"), 1);
    assert_eq!(
        json_string_field(&after.stdout, "kind"),
        "source_content_changed"
    );
    for needle in [
        r#"{"kind":"source_artifact","id":"artifact_pol"}"#,
        r#"{"kind":"claim","id":"claim_keep"}"#,
        r#""sides":[{"claim":"claim_keep","owner":"al@example.com"}]"#,
        "source pol (docs/policy.md lines 2..3)",
    ] {
        assert!(after.stdout.contains(needle), "{needle}: {}", after.stdout);
    }
    let text = run_in(&ws, &SNAPSHOT);
    assert_eq!(text.code, 1, "{}", text.stderr);
    assert!(
        text.stdout.starts_with("drift_events=1\n"),
        "{}",
        text.stdout
    );
    assert_eq!(text.stdout.matches("kind=SourceContentChanged").count(), 1);
    assert!(text.stdout.contains("Claim:claim_keep"), "{}", text.stdout);

    // Moving the pin to the new content makes the source verify again.
    let pin = source_hash(&ws, "docs/policy.md", "2..3");
    write_file(
        &ws,
        "specs/s.reqspec",
        &drift_spec(
            &format!("source pol = markdown(\"docs/policy.md\") lines 2..3 hash \"{pin}\""),
            "",
        ),
    );
    assert_eq!(run_in(&ws, &SNAPSHOT).code, 0);
}

/// A moved pin is a declaration change: against the previous spec it is the
/// `SourceContentChanged` event the declaration comparison always gave.
#[test]
fn moved_pin_is_reported_against_the_previous_spec() {
    let tmp = TempDirGuard::new("moved-pin");
    let ws = pinned_workspace(&tmp);
    std::fs::copy(ws.join("specs/s.reqspec"), ws.join("specs/prev.reqspec")).expect("copy");
    write_file(&ws, "docs/policy.md", POLICY_EDITED);
    let pin = source_hash(&ws, "docs/policy.md", "2..3");
    write_file(
        &ws,
        "specs/s.reqspec",
        &drift_spec(
            &format!("source pol = markdown(\"docs/policy.md\") lines 2..3 hash \"{pin}\""),
            "",
        ),
    );
    let r = run_in(
        &ws,
        &[
            "drift",
            "--from",
            "specs/prev.reqspec",
            "--to",
            "specs/s.reqspec",
            "--format",
            "json",
        ],
    );
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert_eq!(json_number_field(&r.stdout, "drift_events"), 1);
    assert_eq!(json_number_field(&r.stdout, "sources_verified"), 1);
    assert!(r.stdout.contains(&pin), "{}", r.stdout);
}

// ---------------------------------------------------------------------------
// A pinned source that cannot be verified
// ---------------------------------------------------------------------------

fn assert_pin_cannot_be_verified(ws: &Path, reason: &str) {
    for args in [&SNAPSHOT[..], &SNAPSHOT_JSON] {
        let r = run_in(ws, args);
        assert_ne!(r.code, 0, "{reason}: {}", r.stdout);
        assert_eq!(r.code, 2, "{reason}: {}", r.stderr);
        assert!(
            r.stderr.contains("raki drift: source pol: "),
            "{reason}: stderr names the alias: {}",
            r.stderr
        );
        assert!(r.stderr.contains(reason), "{reason}: {}", r.stderr);
        assert!(
            !r.stdout.contains("drift_events"),
            "{reason}: no drift report: {}",
            r.stdout
        );
    }
    let json = run_in(ws, &SNAPSHOT_JSON);
    assert_eq!(json_string_field(&json.stdout, "status"), "missing_input");
    assert!(json.stdout.contains("source pol: "), "{}", json.stdout);
}

#[test]
fn pinned_source_whose_file_is_missing_is_an_error() {
    let tmp = TempDirGuard::new("missing");
    let ws = pinned_workspace(&tmp);
    std::fs::remove_file(ws.join("docs/policy.md")).expect("remove");
    assert_pin_cannot_be_verified(&ws, "is missing");
}

#[test]
fn pinned_source_that_is_not_a_regular_file_is_an_error() {
    let tmp = TempDirGuard::new("not-regular");
    let ws = pinned_workspace(&tmp);
    std::fs::remove_file(ws.join("docs/policy.md")).expect("remove");
    std::fs::create_dir_all(ws.join("docs/policy.md")).expect("mkdir in its place");
    assert_pin_cannot_be_verified(&ws, "is not a regular file");
}

#[test]
fn pinned_source_whose_range_is_past_the_end_of_the_file_is_an_error() {
    let tmp = TempDirGuard::new("past-end");
    let ws = pinned_workspace(&tmp);
    // Lines 2..3 are cited; the file keeps two lines.
    write_file(
        &ws,
        "docs/policy.md",
        "# Policy\nReceipts are kept for seven years.\n",
    );
    assert_pin_cannot_be_verified(&ws, "past the last line");
    write_file(&ws, "docs/policy.md", "");
    assert_pin_cannot_be_verified(&ws, "past the last line");
}

/// A file outside the source root is refused although it exists and its
/// lines hash to the pin: had it been opened, the run would have passed.
#[test]
fn pinned_source_outside_the_source_root_is_not_opened() {
    let tmp = TempDirGuard::new("outside");
    let ws = pinned_workspace(&tmp);
    write_file(tmp.path(), "outside.md", POLICY);
    let pin = source_hash(tmp.path(), "outside.md", "2..3");
    let absolute = tmp.path().join("outside.md");
    let absolute = absolute.to_str().expect("utf8 path");
    for uri in ["../outside.md", "docs/../../outside.md", absolute] {
        write_file(
            &ws,
            "specs/s.reqspec",
            &drift_spec(
                &format!("source pol = markdown(\"{uri}\") lines 2..3 hash \"{pin}\""),
                "",
            ),
        );
        assert_pin_cannot_be_verified(&ws, "outside the source root");
    }
    // The same file is read once the root contains it.
    let root = tmp.path().to_str().expect("utf8 path");
    let r = run_in(
        &ws,
        &[
            "drift",
            "--from",
            "specs/s.reqspec",
            "--to",
            "specs/s.reqspec",
            "--source-root",
            root,
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
}

#[cfg(unix)]
#[test]
fn pinned_source_behind_a_symlink_that_leaves_the_root_is_not_opened() {
    let tmp = TempDirGuard::new("symlink");
    let ws = pinned_workspace(&tmp);
    write_file(tmp.path(), "outside.md", POLICY);
    std::fs::remove_file(ws.join("docs/policy.md")).expect("remove");
    std::os::unix::fs::symlink(tmp.path().join("outside.md"), ws.join("docs/policy.md"))
        .expect("symlink");
    assert_pin_cannot_be_verified(&ws, "outside the source root");
}

// ---------------------------------------------------------------------------
// The source root
// ---------------------------------------------------------------------------

/// The root is found from the spec file, not from the working directory: the
/// run gives the same result from the root, from a subdirectory and from a
/// directory outside the workspace.
#[test]
fn source_root_is_the_ancestor_of_the_spec_that_holds_dot_hueraki() {
    let tmp = TempDirGuard::new("root");
    let ws = pinned_workspace(&tmp);
    let other = tmp.path().join("other");
    std::fs::create_dir_all(&other).expect("mkdir other");
    let spec = ws.join("specs/s.reqspec");
    let spec = spec.to_str().expect("utf8 path");
    let from_root = run_in(&ws, &SNAPSHOT_JSON);
    assert_eq!(from_root.code, 0, "{}", from_root.stderr);
    for cwd in [ws.join("specs"), ws.join("docs"), other.clone()] {
        let r = run_in(
            &cwd,
            &["drift", "--from", spec, "--to", spec, "--format", "json"],
        );
        assert_eq!(r, from_root, "from {}", cwd.display());
    }
    // And the same drift, from each of them, once the file changed.
    write_file(&ws, "docs/policy.md", POLICY_EDITED);
    let from_root = run_in(&ws, &SNAPSHOT_JSON);
    assert_eq!(from_root.code, 1, "{}", from_root.stderr);
    for cwd in [ws.join("specs"), other] {
        let r = run_in(
            &cwd,
            &["drift", "--from", spec, "--to", spec, "--format", "json"],
        );
        assert_eq!(r, from_root, "from {}", cwd.display());
    }
}

/// `--source-root` wins over the `.hueraki/` ancestor; a value that is not a
/// directory is an error, and so is a flag without its value.
#[test]
fn source_root_flag_overrides_the_ancestor_and_is_validated() {
    let tmp = TempDirGuard::new("root-flag");
    let ws = pinned_workspace(&tmp);
    // A second tree whose policy differs inside the cited lines.
    let alt = tmp.path().join("alt");
    write_file(&alt, "docs/policy.md", POLICY_EDITED);
    let alt_arg = alt.to_str().expect("utf8 path");

    let mut args = SNAPSHOT.to_vec();
    args.extend_from_slice(&["--source-root", alt_arg]);
    let r = run_in(&ws, &args);
    assert_eq!(r.code, 1, "the alt tree is read: {} {}", r.stdout, r.stderr);
    // The flag may come before the paths.
    let r = run_in(
        &ws,
        &[
            "drift",
            "--source-root",
            ".",
            "--from",
            "specs/s.reqspec",
            "--to",
            "specs/s.reqspec",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);

    for bad in ["no-such-dir", "docs/policy.md"] {
        for format in [&[][..], &["--format", "json"]] {
            let mut args = SNAPSHOT.to_vec();
            args.extend_from_slice(&["--source-root", bad]);
            args.extend_from_slice(format);
            let r = run_in(&ws, &args);
            assert_eq!(r.code, 2, "{bad}: {}", r.stderr);
            assert!(r.stderr.contains("--source-root"), "{}", r.stderr);
            assert!(r.stderr.contains(bad), "{}", r.stderr);
            assert!(!r.stdout.contains("drift_events"), "{}", r.stdout);
        }
    }
    for args in [
        &[
            "drift",
            "--from",
            "specs/s.reqspec",
            "--to",
            "specs/s.reqspec",
            "--source-root",
        ][..],
        &[
            "drift",
            "--from",
            "specs/s.reqspec",
            "--to",
            "specs/s.reqspec",
            "--source-root",
            ".",
            "--source-root",
            ".",
        ],
        &[
            "drift",
            "--from",
            "specs/s.reqspec",
            "--to",
            "specs/s.reqspec",
            "--source-root=.",
        ],
    ] {
        let r = run_in(&ws, args);
        assert_eq!(r.code, 2, "`{}`: {}", args.join(" "), r.stderr);
        assert!(r.stdout.is_empty(), "{}", r.stdout);
        assert!(r.stderr.contains("--source-root"), "{}", r.stderr);
    }
}

/// Without `--source-root` and without a `.hueraki/` above the spec, the
/// root is the working directory.
#[test]
fn source_root_falls_back_to_the_working_directory() {
    let tmp = TempDirGuard::new("root-cwd");
    if tmp
        .path()
        .ancestors()
        .any(|dir| dir.join(".hueraki").is_dir())
    {
        // The temp directory itself lies under a `.hueraki/` tree; the
        // fallback cannot be reached from here.
        return;
    }
    let ws = pinned_workspace(&tmp);
    std::fs::remove_dir_all(ws.join(".hueraki")).expect("remove .hueraki");
    assert_eq!(run_in(&ws, &SNAPSHOT).code, 0);
    // From another directory the relative path no longer finds the file.
    let spec = ws.join("specs/s.reqspec");
    let spec = spec.to_str().expect("utf8 path");
    let r = run_in(&ws.join("specs"), &["drift", "--from", spec, "--to", spec]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("source pol: "), "{}", r.stderr);
}

// ---------------------------------------------------------------------------
// Counts and --require-pinned
// ---------------------------------------------------------------------------

/// The summary tells a verified `ok` from one where nothing was read, and
/// `--require-pinned` refuses a spec with an unpinned markdown source.
#[test]
fn summary_counts_verified_and_unpinned_sources_and_require_pinned_refuses() {
    let tmp = TempDirGuard::new("counts");
    let ws = pinned_workspace(&tmp);
    let pin = source_hash(&ws, "docs/policy.md", "2..3");
    let pinned = format!("source pol = markdown(\"docs/policy.md\") lines 2..3 hash \"{pin}\"");
    let unpinned_extra = "source note = markdown(\"docs/nowhere.md\") lines 1..2\n\
source api = openapi(\"api.yaml\")\n";

    // All pinned: `--require-pinned` passes.
    let mut args = SNAPSHOT_JSON.to_vec();
    args.push("--require-pinned");
    let r = run_in(&ws, &args);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(json_number_field(&r.stdout, "sources_verified"), 1);
    assert_eq!(json_number_field(&r.stdout, "sources_unpinned"), 0);

    // One pinned, one unpinned markdown source (its file does not exist and
    // is never looked for), one openapi source that is not counted.
    write_file(&ws, "specs/s.reqspec", &drift_spec(&pinned, unpinned_extra));
    let r = run_in(&ws, &SNAPSHOT_JSON);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(json_number_field(&r.stdout, "sources_verified"), 1);
    assert_eq!(json_number_field(&r.stdout, "sources_unpinned"), 1);
    for format in [&[][..], &["--format", "json"]] {
        let mut args = SNAPSHOT.to_vec();
        args.push("--require-pinned");
        args.extend_from_slice(format);
        let r = run_in(&ws, &args);
        assert_ne!(r.code, 0, "{}", r.stdout);
        assert_eq!(r.code, 2, "{}", r.stderr);
        assert!(
            r.stderr.contains("--require-pinned: source note "),
            "{}",
            r.stderr
        );
        assert!(!r.stderr.contains("source pol"), "{}", r.stderr);
        assert!(!r.stdout.contains("drift_events"), "{}", r.stdout);
        if !format.is_empty() {
            assert_eq!(json_string_field(&r.stdout, "status"), "refused");
        }
    }

    // Nothing pinned: `ok`, and the summary says that nothing was read.
    write_file(
        &ws,
        "specs/s.reqspec",
        &drift_spec("source pol = markdown(\"docs/policy.md\") lines 2..3", ""),
    );
    let r = run_in(&ws, &SNAPSHOT_JSON);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(json_string_field(&r.stdout, "status"), "ok");
    assert_eq!(json_number_field(&r.stdout, "sources_verified"), 0);
    assert_eq!(json_number_field(&r.stdout, "sources_unpinned"), 1);
    let mut args = SNAPSHOT.to_vec();
    args.push("--require-pinned");
    assert_eq!(run_in(&ws, &args).code, 2);
}

/// A spec with no pinned source, run without the new flags: the events, the
/// exit code and the text output are those of the declaration comparison,
/// and no cited file is looked for.
#[test]
fn unpinned_specs_keep_the_declaration_comparison() {
    let ws = TempDirGuard::new("unpinned");
    // No `docs/policy.md` anywhere: an unpinned source is never read.
    write_file(
        ws.path(),
        "prev.reqspec",
        &drift_spec("source pol = markdown(\"docs/policy.md\") lines 2..3", ""),
    );
    write_file(
        ws.path(),
        "cur.reqspec",
        &drift_spec("source pol = markdown(\"docs/policy.md\") lines 2..4", ""),
    );
    let same = run_in(
        ws.path(),
        &["drift", "--from", "prev.reqspec", "--to", "prev.reqspec"],
    );
    assert_eq!(same.code, 0, "{}", same.stderr);
    // ADR-0013 §6 (issue #156): the source counts are printed on every run.
    assert_eq!(
        same.stdout,
        "drift_events=0\nsources_verified=0 sources_unpinned=1\n"
    );
    assert!(same.stderr.is_empty(), "{}", same.stderr);

    let changed = run_in(
        ws.path(),
        &["drift", "--from", "prev.reqspec", "--to", "cur.reqspec"],
    );
    assert_eq!(changed.code, 1, "{}", changed.stderr);
    let mut lines = changed.stdout.lines();
    assert_eq!(lines.next(), Some("drift_events=1"));
    // ADR-0013 §6 (issue #156): the source counts are printed on every run.
    assert_eq!(lines.next(), Some("sources_verified=0 sources_unpinned=1"));
    let event = lines.next().expect("one event line");
    assert!(event.contains("kind=SourceContentChanged"), "{event}");
    assert!(
        event.contains("changed hash from decl:") && event.contains(" to decl:"),
        "{event}"
    );
    assert_eq!(lines.next(), None);
}

// ---------------------------------------------------------------------------
// raki source hash
// ---------------------------------------------------------------------------

/// FNV-1a 64 over `bytes`, as 16 lowercase hex digits: what
/// `hueraki_spec::evidence_digest_of` gives for a span with those bytes.
fn fnv1a64_hex(bytes: &[u8]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[test]
fn source_hash_prints_the_evidence_digest_of_the_lines() {
    let tmp = TempDirGuard::new("hash");
    write_file(tmp.path(), "doc.md", "one\ntwo\r\nthree\nlast");
    for (lines, bytes) in [
        ("1..1", &b"one\n"[..]),
        ("2..3", b"two\r\nthree\n"),
        ("4..4", b"last"),
        ("1..4", b"one\ntwo\r\nthree\nlast"),
    ] {
        assert_eq!(
            source_hash(tmp.path(), "doc.md", lines),
            fnv1a64_hex(bytes),
            "lines {lines}"
        );
    }
    // The flag may come first.
    let r = run_in(tmp.path(), &["source", "hash", "--lines", "1..1", "doc.md"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, format!("{}\n", fnv1a64_hex(b"one\n")));
}

#[test]
fn source_hash_fails_with_an_empty_stdout_on_bad_input() {
    let tmp = TempDirGuard::new("hash-bad");
    write_file(tmp.path(), "doc.md", "one\ntwo\n");
    std::fs::create_dir_all(tmp.path().join("dir")).expect("mkdir");
    let cases: [(&[&str], i32); 11] = [
        (&["source", "hash", "missing.md", "--lines", "1..1"], 2),
        (&["source", "hash", "dir", "--lines", "1..1"], 2),
        (&["source", "hash", "doc.md", "--lines", "2..3"], 2),
        (&["source", "hash", "doc.md", "--lines", "3..3"], 2),
        (&["source", "hash", "doc.md", "--lines", "0..1"], 2),
        (&["source", "hash", "doc.md", "--lines", "2..1"], 2),
        (&["source", "hash", "doc.md", "--lines", "1-2"], 2),
        (&["source", "hash", "doc.md", "--lines"], 2),
        (&["source", "hash", "doc.md"], 2),
        (&["source", "hash", "--lines", "1..1"], 2),
        (
            &["source", "hash", "doc.md", "--lines", "1..1", "--bogus"],
            2,
        ),
    ];
    for (args, code) in cases {
        let shown = args.join(" ");
        let r = run_in(tmp.path(), args);
        assert_ne!(r.code, 0, "`{shown}`");
        assert_eq!(r.code, code, "`{shown}`: {}", r.stderr);
        assert!(r.stdout.is_empty(), "`{shown}`: stdout {}", r.stdout);
        assert!(
            r.stderr.starts_with("raki source hash: "),
            "`{shown}`: {}",
            r.stderr
        );
    }
}

/// The digest `source hash` prints, pasted into a `hash` clause, verifies.
#[test]
fn source_hash_value_in_a_hash_clause_verifies_as_unchanged() {
    let tmp = TempDirGuard::new("hash-paste");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(ws.join(".hueraki")).expect("mkdir .hueraki");
    write_file(&ws, "docs/policy.md", "a\r\nb\nc");
    for lines in ["1..1", "2..3", "3..3", "1..3"] {
        let pin = source_hash(&ws, "docs/policy.md", lines);
        write_file(
            &ws,
            "specs/s.reqspec",
            &drift_spec(
                &format!("source pol = markdown(\"docs/policy.md\") lines {lines} hash \"{pin}\""),
                "",
            ),
        );
        let r = run_in(&ws, &SNAPSHOT_JSON);
        assert_eq!(r.code, 0, "lines {lines}: {} {}", r.stdout, r.stderr);
        assert_eq!(json_number_field(&r.stdout, "drift_events"), 0);
        assert_eq!(json_number_field(&r.stdout, "sources_verified"), 1);
    }
    // A wrong digest of the right shape does not.
    write_file(
        &ws,
        "specs/s.reqspec",
        &drift_spec(
            "source pol = markdown(\"docs/policy.md\") lines 1..3 hash \"0000000000000000\"",
            "",
        ),
    );
    assert_eq!(run_in(&ws, &SNAPSHOT).code, 1);
    // And a digest of the wrong shape does not parse.
    write_file(
        &ws,
        "specs/s.reqspec",
        &drift_spec(
            "source pol = markdown(\"docs/policy.md\") lines 1..3 hash \"XYZ\"",
            "",
        ),
    );
    let r = run_in(&ws, &SNAPSHOT);
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(r.stderr.contains("source `pol`"), "{}", r.stderr);
    assert!(!r.stdout.contains("drift_events"), "{}", r.stdout);
}

/// Issue #317: the former top-level hash command is gone, with no alias.
#[test]
fn the_old_top_level_hash_command_is_unknown() {
    let tmp = TempDirGuard::new("hash-old-name");
    write_file(tmp.path(), "doc.md", "one\ntwo\n");
    let old = ["source", "-hash"].concat();
    let r = run_in(tmp.path(), &[&old, "doc.md", "--lines", "1..1"]);
    assert_ne!(r.code, 0, "stdout: {}", r.stdout);
    assert!(r.stdout.is_empty(), "stdout: {}", r.stdout);
}
