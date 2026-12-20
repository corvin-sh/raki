//! Process tests for symbol-anchored lineage spans (issue #101, ADR-0009):
//! `raki lineage attach` / `detach` without `--lines`, and every reader of a
//! stored span (`raki check --coverage [--strict] [--callers]`, `raki lineage`,
//! `raki drift`) on a file that is edited after the attach.
//!
//! These spawn the compiled `raki` binary (stdout/stderr split, exit codes,
//! working directory), which cannot live as an inline `#[cfg(test)]` block in
//! `main.rs`. Same style as `tests/closure_strict.rs`: zero external test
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
        let path = std::env::temp_dir().join(format!("raki-anchor-{tag}-{pid}-{nanos}-{seq}"));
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

fn read_store(ws: &Path) -> String {
    std::fs::read_to_string(ws.join(".hueraki/store/store.txt")).expect("read store.txt")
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

/// `helper` on lines 1-3, `may_approve` on lines 6-11 (its doc comment on
/// line 5 is not part of the definition), `sign` — a caller — on 13-15.
const SOURCE: &str = "\
fn helper() -> u32 {
    1
}

/// The author of a change may not approve it.
pub fn may_approve(author: &str, approver: &str) -> bool {
    if author == approver {
        return false;
    }
    helper() == 1
}

pub fn sign(author: &str, approver: &str) -> bool {
    may_approve(author, approver)
}
";

const CLOSURE_JSON: [&str; 5] = ["check", "--coverage", "--strict", "--format", "json"];

fn add_invariant(ws: &Path, id: &str) {
    let r = run_in(
        ws,
        &[
            "invariant",
            "add",
            "--id",
            id,
            "--claim",
            "claim_a",
            "--title",
            "Author may not approve",
            "--spec",
            "spec/s.reqspec",
        ],
    );
    assert_eq!(r.code, 0, "invariant add failed: {}", r.stderr);
}

/// `raki lineage attach` without `--lines`: the symbol-anchored form.
fn attach_symbol(ws: &Path, id: &str, file: &str, symbol: &str) -> Run {
    run_in(
        ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            id,
            "--file",
            file,
            "--symbol",
            symbol,
            "--by",
            "al@example.com",
        ],
    )
}

/// A workspace `<tmp>/ws` with `src/approval.rs` ([`SOURCE`]), a spec, the
/// drift baseline of `raki port`, and the store holding `REQ-INV-001` with
/// one symbol-anchored span on `may_approve`.
fn workspace(tmp: &TempDirGuard) -> PathBuf {
    let ws = tmp.path().join("ws");
    write_file(&ws, "src/approval.rs", SOURCE);
    write_file(&ws, "spec/s.reqspec", SPEC);
    let r = run_in(&ws, &["port", "--upstream", ".", "--target", "."]);
    assert_eq!(r.code, 0, "port failed: {}", r.stderr);
    add_invariant(&ws, "REQ-INV-001");
    let r = attach_symbol(&ws, "REQ-INV-001", "src/approval.rs", "may_approve");
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);
    ws
}

/// The value of `key: ` in every lineage block of the store.
fn lineage_fields(store: &str, key: &str) -> Vec<String> {
    let prefix = format!("{key}: ");
    store
        .split("\n\n")
        .filter(|block| block.contains("type: lineage"))
        .filter_map(|block| {
            block
                .lines()
                .find_map(|line| line.strip_prefix(&prefix))
                .map(str::to_owned)
        })
        .collect()
}

fn lineage_block_count(store: &str) -> usize {
    store.matches("type: lineage").count()
}

/// The closure JSON of a store with one invariant and one span on
/// `src/approval.rs`, all `ok` under `--strict`.
fn all_ok(line_start: u32, line_end: u32) -> String {
    format!(
        r#"{{"total":1,"failures":0,"entries":[{{"id":"REQ-INV-001","status":"ok","reason":"covered","spans":[{{"file":"src/approval.rs","line_start":{line_start},"line_end":{line_end},"state":"ok"}}]}}],"span_states":{{"ok":1,"changed":0,"out-of-range":0,"broken":0}},"strict":true}}"#
    )
}

/// Assert the span is fresh for every reader: strict closure passes on
/// `line_start..=line_end`, and neither `raki lineage` nor `raki drift`
/// prints an advisory.
fn assert_fresh(ws: &Path, line_start: u32, line_end: u32) {
    let r = run_in(ws, &CLOSURE_JSON);
    assert_eq!(r.code, 0, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert_eq!(r.stdout.trim_end(), all_ok(line_start, line_end));
    assert!(!r.stdout.contains("stale-lineage"), "{}", r.stdout);
    assert_eq!(r.stderr, "", "a fresh span prints nothing on stderr");

    let r = run_in(ws, &["check", "--coverage", "--strict", "--verbose"]);
    assert_eq!(r.code, 0, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert!(!r.stderr.contains("semantic-drift:"), "{}", r.stderr);
    assert!(!r.stderr.contains("broken-target:"), "{}", r.stderr);

    let r = run_in(ws, &["lineage", "--invariant", "REQ-INV-001"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout,
        format!(
            "invariant=REQ-INV-001 matches=1\n  REQ-INV-001 src/approval.rs:{line_start}-{line_end} \
             symbol=may_approve evidence=-\n"
        )
    );
    assert!(!r.stderr.contains("semantic-drift:"), "{}", r.stderr);

    let r = run_in(ws, &["drift", "--upstream", ".", "--target", "."]);
    assert!(r.code == 0 || r.code == 1, "drift: {}", r.stderr);
    assert!(!r.stderr.contains("semantic-drift:"), "{}", r.stderr);
}

// ---------------------------------------------------------------------------
// attach
// ---------------------------------------------------------------------------

#[test]
fn attach_without_lines_stores_the_marker_the_resolved_range_and_its_digest() {
    let tmp = TempDirGuard::new("attach");
    let ws = workspace(&tmp);

    let store = read_store(&ws);
    assert_eq!(lineage_block_count(&store), 1);
    assert_eq!(lineage_fields(&store, "file"), ["src/approval.rs"]);
    assert_eq!(lineage_fields(&store, "symbol"), ["may_approve"]);
    assert_eq!(lineage_fields(&store, "anchor"), ["symbol"]);
    // The definition, without the doc comment above it.
    assert_eq!(lineage_fields(&store, "line-start"), ["6"]);
    assert_eq!(lineage_fields(&store, "line-end"), ["11"]);
    assert!(store.contains("status: implemented"), "{store}");

    // The digest is the one a line-range attach records for those lines.
    let r = run_in(
        &ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/approval.rs",
            "--lines",
            "6-11",
            "--by",
            "al@example.com",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let store = read_store(&ws);
    let digests = lineage_fields(&store, "evidence-digest");
    assert_eq!(digests.len(), 2, "{store}");
    assert_eq!(digests[0], digests[1], "{store}");
    assert_eq!(digests[0].len(), 16);
    // The line-range span has no marker.
    assert_eq!(lineage_fields(&store, "anchor"), ["symbol"]);
}

#[test]
fn attach_is_refused_when_the_symbol_has_not_exactly_one_definition() {
    let tmp = TempDirGuard::new("refuse");
    let ws = tmp.path().join("ws");
    write_file(&ws, "spec/s.reqspec", SPEC);
    // `may_approve` only in a call, a comment and a string.
    write_file(
        &ws,
        "src/calls.rs",
        "// fn may_approve() is defined elsewhere\npub fn sign() -> bool {\n    let _ = \"fn may_approve() {}\";\n    may_approve(\"a\", \"b\")\n}\n",
    );
    write_file(
        &ws,
        "src/twice.rs",
        "#[cfg(unix)]\nfn may_approve() -> bool {\n    true\n}\n\n#[cfg(not(unix))]\nfn may_approve() -> bool {\n    false\n}\n",
    );
    add_invariant(&ws, "REQ-INV-001");
    let before = read_store(&ws);

    let r = attach_symbol(&ws, "REQ-INV-001", "src/calls.rs", "may_approve");
    assert_eq!(r.code, 1, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("`may_approve`") && r.stderr.contains("`src/calls.rs`"),
        "{}",
        r.stderr
    );
    assert!(r.stderr.contains("no definition"), "{}", r.stderr);

    let r = attach_symbol(&ws, "REQ-INV-001", "src/twice.rs", "may_approve");
    assert_eq!(r.code, 1, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("`may_approve`") && r.stderr.contains("`src/twice.rs`"),
        "{}",
        r.stderr
    );
    assert!(
        r.stderr.contains("2 definitions") && r.stderr.contains("lines 2, 7"),
        "{}",
        r.stderr
    );

    // Missing file, and a directory in place of a file.
    for file in ["src/gone.rs", "src"] {
        let r = attach_symbol(&ws, "REQ-INV-001", file, "may_approve");
        assert_eq!(
            r.code, 1,
            "{file}: stdout: {} stderr: {}",
            r.stdout, r.stderr
        );
        assert!(
            r.stderr.contains("`may_approve`") && r.stderr.contains(&format!("`{file}`")),
            "{}",
            r.stderr
        );
        assert_eq!(r.stdout, "");
    }

    assert_eq!(read_store(&ws), before, "a refused attach writes nothing");
    assert!(before.contains("status: proposed"), "{before}");
}

#[test]
fn attach_and_detach_without_lines_and_symbol_are_usage_errors() {
    let tmp = TempDirGuard::new("usage");
    let ws = workspace(&tmp);
    let before = read_store(&ws);

    let r = run_in(
        &ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/approval.rs",
            "--by",
            "al@example.com",
        ],
    );
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("--lines is required"), "{}", r.stderr);
    assert!(
        r.stderr.contains("usage: raki lineage attach"),
        "{}",
        r.stderr
    );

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
        ],
    );
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("--lines is required"), "{}", r.stderr);
    assert!(
        r.stderr.contains("usage: raki lineage attach --remove"),
        "{}",
        r.stderr
    );

    assert_eq!(read_store(&ws), before);
}

/// `--lines ""` is a flag given with no value, not a flag left out: it is a
/// usage error even when `--symbol` is there, and it never falls through to
/// the symbol-anchored form.
#[test]
fn an_empty_lines_value_is_a_usage_error_not_the_symbol_anchored_form() {
    let tmp = TempDirGuard::new("empty-lines");
    let ws = workspace(&tmp);
    let before = read_store(&ws);
    assert_eq!(lineage_block_count(&before), 1);

    let r = run_in(
        &ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/approval.rs",
            "--lines",
            "",
            "--symbol",
            "sign",
            "--by",
            "al@example.com",
        ],
    );
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("--lines is required"), "{}", r.stderr);
    assert!(
        r.stderr.contains("usage: raki lineage attach"),
        "{}",
        r.stderr
    );
    assert_eq!(read_store(&ws), before, "attach wrote to the store");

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
            "",
            "--symbol",
            "may_approve",
        ],
    );
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("--lines is required"), "{}", r.stderr);
    assert!(
        r.stderr.contains("usage: raki lineage attach --remove"),
        "{}",
        r.stderr
    );
    assert_eq!(read_store(&ws), before, "detach wrote to the store");
}

// ---------------------------------------------------------------------------
// readers
// ---------------------------------------------------------------------------

#[test]
fn lines_inserted_and_removed_above_the_symbol_leave_the_span_fresh() {
    let tmp = TempDirGuard::new("move");
    let ws = workspace(&tmp);
    assert_fresh(&ws, 6, 11);

    // Insert lines above: a new function at the top, and a longer `helper`.
    let grown = SOURCE
        .replace(
            "fn helper() -> u32 {\n    1\n}\n",
            "fn helper() -> u32 {\n    let one = 1;\n    let zero = 0;\n    one + zero\n}\n",
        )
        .replacen(
            "fn helper",
            "pub fn added_rule(x: u32) -> bool {\n    x > 0\n}\n\nfn helper",
            1,
        );
    assert_ne!(grown, SOURCE);
    write_file(&ws, "src/approval.rs", &grown);
    assert_fresh(&ws, 12, 17);

    // Remove lines above: `helper` shrinks to one line, the blank line goes.
    let shrunk = SOURCE.replace(
        "fn helper() -> u32 {\n    1\n}\n\n",
        "fn helper() -> u32 { 1 }\n",
    );
    assert_ne!(shrunk, SOURCE);
    write_file(&ws, "src/approval.rs", &shrunk);
    assert_fresh(&ws, 3, 8);

    // Editing a function below the symbol changes nothing either.
    let below = SOURCE.replace(
        "    may_approve(author, approver)\n",
        "    let allowed = may_approve(author, approver);\n    allowed\n",
    );
    assert_ne!(below, SOURCE);
    write_file(&ws, "src/approval.rs", &below);
    assert_fresh(&ws, 6, 11);

    // The stored range is still the one found at attach time: the readers
    // above did not use it, and did not rewrite the store.
    let store = read_store(&ws);
    assert_eq!(lineage_fields(&store, "line-start"), ["6"]);
    assert_eq!(lineage_fields(&store, "line-end"), ["11"]);
}

#[test]
fn a_change_inside_the_symbol_is_reported_as_changed() {
    let tmp = TempDirGuard::new("body");
    let ws = workspace(&tmp);
    // Lines move (two lines added above) AND the body changes.
    let edited = format!(
        "// moved\n// down\n{}",
        SOURCE.replace("        return false;\n", "        return true;\n")
    );
    write_file(&ws, "src/approval.rs", &edited);

    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 1, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout.trim_end(),
        r#"{"total":1,"failures":1,"entries":[{"id":"REQ-INV-001","status":"stale-lineage","reason":"1 span(s) changed, 0 out of range, 0 broken","spans":[{"file":"src/approval.rs","line_start":8,"line_end":13,"state":"changed"}]}],"span_states":{"ok":0,"changed":1,"out-of-range":0,"broken":0},"strict":true}"#
    );

    // Without `--strict` the row stays ok, the span state still shows it.
    let r = run_in(&ws, &["check", "--coverage", "--format", "json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains(r#""state":"changed""#), "{}", r.stdout);

    let r = run_in(&ws, &["lineage", "--invariant", "REQ-INV-001"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stderr
            .contains("semantic-drift: lineage for REQ-INV-001 at src/approval.rs:8-13"),
        "{}",
        r.stderr
    );
    assert!(!r.stdout.contains("stale"), "{}", r.stdout);

    let r = run_in(&ws, &["drift", "--upstream", ".", "--target", "."]);
    assert!(r.stderr.contains("semantic-drift:"), "{}", r.stderr);
}

#[test]
fn a_renamed_or_deleted_symbol_is_broken_and_named_in_the_reason() {
    let renamed = SOURCE.replace("pub fn may_approve(", "pub fn can_approve(");
    // The call in `sign` is still there: a mention is not a definition.
    assert!(renamed.contains("    may_approve(author, approver)"));
    let deleted = "fn helper() -> u32 {\n    1\n}\n".to_owned();
    for (tag, source) in [("renamed", renamed), ("deleted", deleted)] {
        let tmp = TempDirGuard::new(tag);
        let ws = workspace(&tmp);
        write_file(&ws, "src/approval.rs", &source);

        let r = run_in(&ws, &CLOSURE_JSON);
        assert_eq!(
            r.code, 1,
            "{tag}: stdout: {} stderr: {}",
            r.stdout, r.stderr
        );
        assert!(
            r.stdout.contains(r#""status":"stale-lineage""#),
            "{tag}: {}",
            r.stdout
        );
        assert!(
            r.stdout.contains(
                r#""reason":"0 span(s) changed, 0 out of range, 1 broken; cannot resolve symbol `may_approve` in `src/approval.rs`"#
            ),
            "{tag}: {}",
            r.stdout
        );
        // The stored range is reported when the symbol cannot be resolved.
        assert!(
            r.stdout.contains(
                r#""spans":[{"file":"src/approval.rs","line_start":6,"line_end":11,"state":"broken"}]"#
            ),
            "{tag}: {}",
            r.stdout
        );
        assert!(
            r.stdout
                .contains(r#""span_states":{"ok":0,"changed":0,"out-of-range":0,"broken":1}"#),
            "{tag}: {}",
            r.stdout
        );

        let r = run_in(&ws, &["check", "--coverage", "--strict", "--verbose"]);
        assert_eq!(r.code, 1, "{tag}: {}", r.stderr);
        assert!(
            r.stderr.contains(
                "broken-target: REQ-INV-001 src/approval.rs:6-11 — cannot resolve symbol `may_approve`"
            ),
            "{tag}: {}",
            r.stderr
        );

        // Without `--strict` it does not fail the run.
        let r = run_in(&ws, &["check", "--coverage"]);
        assert_eq!(r.code, 0, "{tag}: {}", r.stderr);

        let r = run_in(&ws, &["lineage", "--invariant", "REQ-INV-001"]);
        assert_eq!(r.code, 0, "{tag}: {}", r.stderr);
        assert_eq!(
            r.stdout,
            "invariant=REQ-INV-001 matches=1\n  REQ-INV-001 src/approval.rs:6-11 \
             symbol=may_approve evidence=- (stale: broken target)\n",
            "{tag}"
        );
        // A span that cannot be found is a broken target, not semantic drift.
        assert!(!r.stderr.contains("semantic-drift:"), "{tag}: {}", r.stderr);
    }
}

#[test]
fn a_second_definition_of_the_symbol_is_ambiguous_and_never_ok() {
    let tmp = TempDirGuard::new("ambiguous");
    let ws = workspace(&tmp);
    let twice = format!("{SOURCE}\n#[cfg(test)]\nfn may_approve() -> bool {{\n    true\n}}\n");
    write_file(&ws, "src/approval.rs", &twice);

    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 1, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert!(r.stdout.contains(r#""state":"broken""#), "{}", r.stdout);
    assert!(
        r.stdout
            .contains("2 definitions of it were found (lines 6, 18)"),
        "{}",
        r.stdout
    );
    let r = run_in(&ws, &["lineage", "--invariant", "REQ-INV-001"]);
    assert!(r.stdout.contains("(stale: broken target)"), "{}", r.stdout);
}

#[test]
fn a_missing_target_file_is_broken() {
    let tmp = TempDirGuard::new("gone");
    let ws = workspace(&tmp);
    std::fs::remove_file(ws.join("src/approval.rs")).expect("remove");

    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 1, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert!(r.stdout.contains(r#""state":"broken""#), "{}", r.stdout);
    assert!(r.stdout.contains("`may_approve`"), "{}", r.stdout);
    let r = run_in(&ws, &["lineage", "--invariant", "REQ-INV-001"]);
    assert!(r.stdout.contains("(stale: broken target)"), "{}", r.stdout);
}

#[test]
fn the_callers_scan_excludes_the_lines_the_symbol_is_on_now() {
    let tmp = TempDirGuard::new("callers");
    let ws = tmp.path().join("ws");
    // A recursive rule nobody else calls: its own lines hold the only
    // mentions.
    let rule =
        "pub fn may_approve(depth: u32) -> bool {\n    depth == 0 || may_approve(depth - 1)\n}\n";
    write_file(&ws, "src/approval.rs", rule);
    write_file(&ws, "spec/s.reqspec", SPEC);
    add_invariant(&ws, "REQ-INV-001");
    let r = attach_symbol(&ws, "REQ-INV-001", "src/approval.rs", "may_approve");
    assert_eq!(r.code, 0, "{}", r.stderr);

    let callers = [
        "check",
        "--coverage",
        "--format",
        "json",
        "--callers",
        "src",
    ];
    let r = run_in(&ws, &callers);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout
            .contains(r#""line_start":1,"line_end":3,"state":"ok","callers":"unreferenced""#),
        "{}",
        r.stdout
    );

    // Move the definition down. On the stored lines 1-3 the scan would now
    // see the definition itself (line 6) as a reference.
    write_file(
        &ws,
        "src/approval.rs",
        &format!("pub fn other() -> u32 {{\n    7\n}}\n\n\n{rule}"),
    );
    let r = run_in(&ws, &callers);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout
            .contains(r#""line_start":6,"line_end":8,"state":"ok","callers":"unreferenced""#),
        "{}",
        r.stdout
    );
}

#[test]
fn the_claim_listing_reports_the_resolved_range() {
    let tmp = TempDirGuard::new("claim");
    let ws = workspace(&tmp);
    write_file(
        &ws,
        "src/approval.rs",
        &format!("// one\n// two\n// three\n{SOURCE}"),
    );
    let r = run_in(
        &ws,
        &[
            "lineage",
            "spec/s.reqspec",
            "claim:claim_a",
            "--format",
            "json",
        ],
    );
    assert_eq!(r.code, 0, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains(
            r#"{"invariant":"REQ-INV-001","file":"src/approval.rs","line_start":9,"line_end":14,"symbol":"may_approve"}"#
        ),
        "{}",
        r.stdout
    );
}

// ---------------------------------------------------------------------------
// re-attach, detach
// ---------------------------------------------------------------------------

#[test]
fn reattach_after_the_symbol_moved_refreshes_the_one_span() {
    let tmp = TempDirGuard::new("reattach");
    let ws = workspace(&tmp);
    let old_digest = lineage_fields(&read_store(&ws), "evidence-digest");

    // The symbol moves down and its body changes: the span is `changed`.
    let edited = format!(
        "// moved\n{}",
        SOURCE.replace("        return false;\n", "        return true;\n")
    );
    write_file(&ws, "src/approval.rs", &edited);
    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 1, "{}", r.stdout);

    let r = attach_symbol(&ws, "REQ-INV-001", "src/approval.rs", "may_approve");
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout
            .contains("refreshed span in place src/approval.rs:7-12"),
        "{}",
        r.stdout
    );

    let store = read_store(&ws);
    assert_eq!(lineage_block_count(&store), 1, "{store}");
    assert_eq!(lineage_fields(&store, "line-start"), ["7"]);
    assert_eq!(lineage_fields(&store, "line-end"), ["12"]);
    assert_eq!(lineage_fields(&store, "anchor"), ["symbol"]);
    let new_digest = lineage_fields(&store, "evidence-digest");
    assert_eq!(new_digest.len(), 1);
    assert_ne!(new_digest, old_digest, "the digest is taken again");
    assert_fresh(&ws, 7, 12);
}

#[test]
fn detach_without_lines_removes_the_span_and_demotes_on_the_last_one() {
    let tmp = TempDirGuard::new("detach");
    let ws = workspace(&tmp);
    // The symbol has moved since the attach: detach does not need its lines.
    write_file(&ws, "src/approval.rs", &format!("// moved\n{SOURCE}"));
    let before = read_store(&ws);

    // The stored line range does not pick a symbol-anchored span.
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
            "6-11",
        ],
    );
    assert_eq!(r.code, 1, "stdout: {} stderr: {}", r.stdout, r.stderr);
    // Nor does another symbol.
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
            "--symbol",
            "helper",
        ],
    );
    assert_eq!(r.code, 1, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("no symbol-anchored lineage entry") && r.stderr.contains("`helper`"),
        "{}",
        r.stderr
    );
    assert_eq!(read_store(&ws), before, "a failed detach writes nothing");

    let r = run_in(
        &ws,
        &[
            "lineage",
            "attach",
            "--remove",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "./src/approval.rs",
            "--symbol",
            "may_approve",
        ],
    );
    assert_eq!(r.code, 0, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert!(
        r.stdout
            .contains("removed span src/approval.rs (anchored on symbol `may_approve`)"),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout
            .contains("implemented → proposed (last span removed)"),
        "{}",
        r.stdout
    );
    let store = read_store(&ws);
    assert_eq!(lineage_block_count(&store), 0, "{store}");
    assert!(store.contains("status: proposed"), "{store}");
}

#[test]
fn detach_without_lines_leaves_a_line_range_span_with_the_same_symbol() {
    let tmp = TempDirGuard::new("detach-both");
    let ws = workspace(&tmp);
    let r = run_in(
        &ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/approval.rs",
            "--lines",
            "6-11",
            "--symbol",
            "may_approve",
            "--by",
            "al@example.com",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("appended span"), "{}", r.stdout);
    assert_eq!(lineage_block_count(&read_store(&ws)), 2);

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
            "--symbol",
            "may_approve",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(!r.stdout.contains("proposed"), "{}", r.stdout);
    let store = read_store(&ws);
    assert_eq!(lineage_block_count(&store), 1, "{store}");
    assert!(lineage_fields(&store, "anchor").is_empty(), "{store}");
    assert!(store.contains("status: implemented"), "{store}");

    // A second symbol-anchored detach finds nothing and points at `--lines`.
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
            "--symbol",
            "may_approve",
        ],
    );
    assert_eq!(r.code, 1, "{}", r.stdout);
    assert!(r.stderr.contains("pass --lines"), "{}", r.stderr);
}

// ---------------------------------------------------------------------------
// back-compat and hand-edited stores
// ---------------------------------------------------------------------------

#[test]
fn an_attach_with_lines_is_a_line_range_span_checked_on_its_stored_range() {
    let tmp = TempDirGuard::new("lines");
    let ws = tmp.path().join("ws");
    write_file(&ws, "src/approval.rs", SOURCE);
    write_file(&ws, "spec/s.reqspec", SPEC);
    add_invariant(&ws, "REQ-INV-001");
    let r = run_in(
        &ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/approval.rs",
            "--lines",
            "6-11",
            "--symbol",
            "may_approve",
            "--by",
            "al@example.com",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout,
        "raki lineage attach: REQ-INV-001 — appended span src/approval.rs:6-11\n\
         raki lineage attach: REQ-INV-001: proposed → implemented\n"
    );
    let store = read_store(&ws);
    assert!(!store.contains("anchor"), "{store}");
    assert_eq!(lineage_fields(&store, "symbol"), ["may_approve"]);

    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 0, "{}", r.stdout);
    assert_eq!(r.stdout.trim_end(), all_ok(6, 11));

    // A line added above: the stored range no longer holds the same text.
    write_file(&ws, "src/approval.rs", &format!("// moved\n{SOURCE}"));
    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 1, "{}", r.stdout);
    assert!(
        r.stdout.contains(
            r#""reason":"1 span(s) changed, 0 out of range, 0 broken","spans":[{"file":"src/approval.rs","line_start":6,"line_end":11,"state":"changed"}]"#
        ),
        "{}",
        r.stdout
    );
}

/// Issue #174: an `anchor` value that is not `symbol`, and a symbol anchor
/// without its `symbol` line, make the store malformed: exit 2 in every
/// command that opens it, and no span is called fresh.
#[test]
fn claim_lineage_block_needs_attach_fields_holds_for_anchor_and_symbol() {
    let tmp = TempDirGuard::new("unknown");
    let ws = workspace(&tmp);
    let store = read_store(&ws);
    assert!(store.contains("anchor: symbol\n"));
    for (edited, message) in [
        (
            store.replace("anchor: symbol\n", "anchor: quantum\n"),
            "unknown `anchor` value `quantum`",
        ),
        (
            store.replace("symbol: may_approve\n", ""),
            "`anchor: symbol` needs a `symbol` line",
        ),
    ] {
        assert_ne!(edited, store);
        std::fs::write(ws.join(".hueraki/store/store.txt"), &edited).expect("edit store");
        for args in [
            &CLOSURE_JSON[..],
            &["lineage", "--invariant", "REQ-INV-001"],
            &["invariant", "list"],
        ] {
            let r = run_in(&ws, args);
            assert_eq!(r.code, 2, "{args:?}: {} {}", r.stdout, r.stderr);
            if args.contains(&"json") {
                // ADR-0031 section 3: the error envelope, no closure report.
                assert_eq!(r.stdout.lines().count(), 1, "{args:?}: {}", r.stdout);
                assert!(
                    r.stdout.starts_with(
                        "{\"schema\":\"raki.spec-report.v1\",\"command\":\"check\",\
                         \"status\":\"malformed_input\",\"summary\":{},\"items\":[],\
                         \"diagnostics\":[{\"kind\":\"parse\","
                    ),
                    "{args:?}: {}",
                    r.stdout
                );
            } else {
                assert!(r.stdout.is_empty(), "{args:?}: {}", r.stdout);
            }
            assert!(r.stderr.contains(message), "{args:?}: {}", r.stderr);
            assert!(!r.stderr.contains("panicked"), "{}", r.stderr);
        }
        // The store is not rewritten by a failed read.
        assert_eq!(read_store(&ws), edited);
    }
}

// ---------------------------------------------------------------------------
// TypeScript
// ---------------------------------------------------------------------------

const TS_SOURCE: &str = "\
import { helper } from './helper';

export const LIMIT = 3;

export function mayApprove(author: string, approver: string): boolean {
  if (author === approver) {
    return false;
  }
  return helper({ author, approver }) < LIMIT;
}

export class Gate {
  check(author: string, approver: string): boolean {
    return mayApprove(author, approver);
  }
}

export const sign = (author: string, approver: string) => {
  return new Gate().check(author, approver);
};
";

#[test]
fn typescript_definitions_resolve_and_stay_fresh_when_lines_move() {
    let tmp = TempDirGuard::new("ts");
    let ws = tmp.path().join("ws");
    write_file(&ws, "src/approval.ts", TS_SOURCE);
    write_file(&ws, "spec/s.reqspec", SPEC);
    let spans = [
        ("REQ-INV-001", "mayApprove", "5-10"),
        ("REQ-INV-002", "Gate", "12-16"),
        ("REQ-INV-003", "sign", "18-20"),
        ("REQ-INV-004", "LIMIT", "3-3"),
        ("REQ-INV-005", "Gate.check", "13-15"),
    ];
    for (id, symbol, lines) in spans {
        add_invariant(&ws, id);
        let r = attach_symbol(&ws, id, "src/approval.ts", symbol);
        assert_eq!(r.code, 0, "{symbol}: {}", r.stderr);
        assert!(
            r.stdout.contains(&format!(
                "appended span src/approval.ts:{lines} (anchored on symbol `{symbol}`)"
            )),
            "{symbol}: {}",
            r.stdout
        );
    }
    // `helper` is imported and called, not defined.
    add_invariant(&ws, "REQ-INV-006");
    let r = attach_symbol(&ws, "REQ-INV-006", "src/approval.ts", "helper");
    assert_eq!(r.code, 1, "{}", r.stdout);
    assert!(r.stderr.contains("no definition"), "{}", r.stderr);

    let strict = ["check", "--coverage", "--strict", "--format", "json"];
    let r = run_in(&ws, &strict);
    assert!(
        r.stdout
            .contains(r#""span_states":{"ok":5,"changed":0,"out-of-range":0,"broken":0}"#),
        "{}",
        r.stdout
    );

    // Lines added above everything, and `LIMIT` gets a new neighbour.
    let moved = format!(
        "// header\n// more header\n{}",
        TS_SOURCE.replace(
            "export const LIMIT = 3;\n",
            "export const OTHER = 9;\nexport const LIMIT = 3;\n"
        )
    );
    write_file(&ws, "src/approval.ts", &moved);
    let r = run_in(&ws, &strict);
    assert!(
        r.stdout
            .contains(r#""span_states":{"ok":5,"changed":0,"out-of-range":0,"broken":0}"#),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout.contains(
            r#""spans":[{"file":"src/approval.ts","line_start":8,"line_end":13,"state":"ok"}]"#
        ),
        "{}",
        r.stdout
    );

    // A change inside the class body: the class and its method are
    // `changed`, the others stay `ok`.
    write_file(
        &ws,
        "src/approval.ts",
        &moved.replace(
            "    return mayApprove(author, approver);\n",
            "    return !mayApprove(author, approver);\n",
        ),
    );
    let r = run_in(&ws, &strict);
    assert!(
        r.stdout
            .contains(r#""span_states":{"ok":3,"changed":2,"out-of-range":0,"broken":0}"#),
        "{}",
        r.stdout
    );
}
