//! Integration tests for the REQ-INV-004 lineage-followups CLI surfaces
//! (DEFER-INV-L4-1 / DEFER-INV-L4-2): `raki invariant list --candidates`,
//! `raki invariant list`, `raki invariant remove`, `raki invariant rename`.
//!
//! These exercise the compiled `raki` binary end-to-end (process spawn,
//! stdout/stderr split, exit codes) which cannot live as an inline
//! `#[cfg(test)] mod tests` block inside `main.rs`. Same precedent + style as
//! `tests/extract_version.rs` (design decision D3, REQ-RAKI-002 W4): zero
//! external test crates, RAII temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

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
        let path = std::env::temp_dir().join(format!("raki-l4-{tag}-{pid}-{nanos}-{seq}"));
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

fn raki() -> Command {
    raki_env::command()
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str]) -> Run {
    let output = raki().args(args).output().expect("spawn raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

/// All candidate ids `raki port` emitted, sorted, read from
/// `<target>/.hueraki/port/req-inv-drafts/` — so the test never hardcodes a hash
/// that could drift if the detector changes.
fn candidate_ids(target: &Path) -> Vec<String> {
    let drafts = target.join(".hueraki").join("port").join("req-inv-drafts");
    let mut ids: Vec<String> = std::fs::read_dir(&drafts)
        .expect("read drafts dir")
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("txt") {
                p.file_stem().and_then(|s| s.to_str()).map(String::from)
            } else {
                None
            }
        })
        .collect();
    ids.sort();
    ids
}

/// The first candidate id (sorted) — the flow only needs one to promote.
fn first_candidate_id(target: &Path) -> String {
    let ids = candidate_ids(target);
    assert!(!ids.is_empty(), "expected ≥1 candidate draft");
    ids.into_iter().next().unwrap()
}

/// Seed an upstream that produces at least one detectable candidate via an
/// explicit `REQ-*` tag (the strongest detection signal), `raki port` it into a
/// fresh target, and return `(upstream, target, candidate_id)`. The target's
/// `.hueraki/store` is the default store path used by the followup commands when
/// the test `cd`-equivalent passes `--store <target>/.hueraki/store`.
fn seed_and_port(tmp: &TempDirGuard) -> (PathBuf, PathBuf, String) {
    let upstream = tmp.path().join("upstream");
    let target = tmp.path().join("target");
    write_file(
        &upstream,
        "src/lib.rs",
        "//! REQ-AUTH-001 — tokens must be validated before use\n\
         pub fn validate_token(_t: &str) -> bool { true }\n",
    );
    let up = upstream.to_string_lossy().into_owned();
    let tg = target.to_string_lossy().into_owned();
    let r = run(&["port", "--upstream", &up, "--target", &tg]);
    assert_eq!(r.code, 0, "port failed: {}", r.stderr);
    let cand = first_candidate_id(&target);
    (upstream, target, cand)
}

#[test]
fn full_lineage_followups_flow() {
    let tmp = TempDirGuard::new("flow");
    let (_upstream, target, cand) = seed_and_port(&tmp);
    let from = target.join(".hueraki").join("port");
    let from_s = from.to_string_lossy().into_owned();
    let store = target.join(".hueraki").join("store");
    let store_s = store.to_string_lossy().into_owned();

    // --- candidates list: the just-ported candidate id shows up. ---
    let r = run(&["invariant", "list", "--candidates", "--from", &from_s]);
    assert_eq!(r.code, 0, "candidates list failed: {}", r.stderr);
    assert!(
        r.stdout.contains(&cand),
        "candidate id `{cand}` not in candidates list:\n{}",
        r.stdout
    );
    // The candidate's row is a 6-column, two-space-separated record
    // (id / seam / kind / detection / confidence / upstream-ref).
    let row = r
        .stdout
        .lines()
        .find(|l| l.contains(&cand))
        .expect("candidate row present");
    let cols: Vec<&str> = row.split("  ").filter(|c| !c.is_empty()).collect();
    assert_eq!(
        cols.len(),
        6,
        "expected 6 columns in candidate row `{row}`, got {cols:?}"
    );

    // --- promote: candidate → store as REQ-INV-001 (proposed). ---
    let r = run(&[
        "invariant",
        "promote",
        "--candidate",
        &cand,
        "--from",
        &from_s,
        "--store",
        &store_s,
        "--id",
        "REQ-INV-001",
    ]);
    assert_eq!(r.code, 0, "promote failed: {}", r.stderr);

    // --- invariants list: REQ-INV-001 proposed, lineage=0. ---
    let r = run(&["invariant", "list", "--store", &store_s]);
    assert_eq!(r.code, 0, "invariants list failed: {}", r.stderr);
    assert!(
        r.stdout.contains("REQ-INV-001  proposed  lineage=0"),
        "expected proposed lineage=0 row:\n{}",
        r.stdout
    );

    // --status proposed includes it; --status implemented excludes it.
    let r = run(&[
        "invariant",
        "list",
        "--store",
        &store_s,
        "--status",
        "proposed",
    ]);
    assert_eq!(r.code, 0, "invariants list --status proposed: {}", r.stderr);
    assert!(
        r.stdout.contains("REQ-INV-001"),
        "proposed filter dropped it:\n{}",
        r.stdout
    );
    let r = run(&[
        "invariant",
        "list",
        "--store",
        &store_s,
        "--status",
        "implemented",
    ]);
    assert_eq!(
        r.code, 0,
        "invariants list --status implemented: {}",
        r.stderr
    );
    assert!(
        !r.stdout.contains("REQ-INV-001"),
        "implemented filter should not match a proposed invariant:\n{}",
        r.stdout
    );

    // --- lineage attach: flip to implemented, lineage=1. The span targets a
    //     real file in the upstream so no broken-target warning fires. ---
    let target_file = _upstream.join("src").join("lib.rs");
    let target_file_s = target_file.to_string_lossy().into_owned();
    let r = run(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        &target_file_s,
        "--lines",
        "2-2",
        "--by",
        "alice@example.com",
        "--store",
        &store_s,
    ]);
    assert_eq!(r.code, 0, "lineage attach failed: {}", r.stderr);

    let r = run(&["invariant", "list", "--store", &store_s]);
    assert_eq!(r.code, 0);
    assert!(
        r.stdout.contains("REQ-INV-001  implemented  lineage=1"),
        "expected implemented lineage=1 row:\n{}",
        r.stdout
    );

    // --- invariant rename: REQ-INV-001 → REQ-INV-050 (lineage follows). ---
    let r = run(&[
        "invariant",
        "rename",
        "--from",
        "REQ-INV-001",
        "--to",
        "REQ-INV-050",
        "--store",
        &store_s,
    ]);
    assert_eq!(r.code, 0, "rename failed: {}", r.stderr);
    assert!(
        r.stdout.contains("renamed REQ-INV-001 → REQ-INV-050"),
        "rename stdout: {}",
        r.stdout
    );

    let r = run(&["invariant", "list", "--store", &store_s]);
    assert_eq!(r.code, 0);
    assert!(
        r.stdout.contains("REQ-INV-050  implemented  lineage=1"),
        "renamed id with lineage should appear:\n{}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("REQ-INV-001"),
        "old id should be gone:\n{}",
        r.stdout
    );

    // --- invariant remove on an IMPLEMENTED invariant is refused (exit 1). ---
    let r = run(&[
        "invariant",
        "remove",
        "--id",
        "REQ-INV-050",
        "--store",
        &store_s,
    ]);
    assert_eq!(
        r.code, 2,
        "remove of implemented should exit 2: {}",
        r.stdout
    );
    assert!(
        r.stderr
            .contains("cannot remove implemented invariant REQ-INV-050"),
        "expected demote-first message:\n{}",
        r.stderr
    );
    assert!(
        r.stderr.contains("raki lineage attach --remove"),
        "remove refusal should point at detach:\n{}",
        r.stderr
    );

    // --- detach the only span → demotes REQ-INV-050 back to proposed. ---
    let r = run(&[
        "lineage",
        "attach",
        "--remove",
        "--invariant",
        "REQ-INV-050",
        "--file",
        &target_file_s,
        "--lines",
        "2-2",
        "--store",
        &store_s,
    ]);
    assert_eq!(r.code, 0, "detach failed: {}", r.stderr);

    let r = run(&["invariant", "list", "--store", &store_s]);
    assert_eq!(r.code, 0);
    assert!(
        r.stdout.contains("REQ-INV-050  proposed  lineage=0"),
        "detach should demote back to proposed:\n{}",
        r.stdout
    );

    // --- invariant remove on the now-PROPOSED invariant succeeds (exit 0). ---
    let r = run(&[
        "invariant",
        "remove",
        "--id",
        "REQ-INV-050",
        "--store",
        &store_s,
    ]);
    assert_eq!(r.code, 0, "remove of proposed should succeed: {}", r.stderr);
    assert!(
        r.stdout.contains("removed REQ-INV-050"),
        "remove stdout: {}",
        r.stdout
    );

    // Store is now empty.
    let r = run(&["invariant", "list", "--store", &store_s]);
    assert_eq!(r.code, 0);
    assert!(
        r.stdout.trim().is_empty(),
        "store should be empty after remove; stdout:\n{}",
        r.stdout
    );
    assert!(
        r.stderr.contains("empty"),
        "empty store should print a friendly message:\n{}",
        r.stderr
    );
}

#[test]
fn candidates_list_missing_explicit_dir_exits_66() {
    let tmp = TempDirGuard::new("cand-missing");
    let from = tmp.path().join("nope").join(".hueraki").join("port");
    let from_s = from.to_string_lossy().into_owned();
    let r = run(&["invariant", "list", "--candidates", "--from", &from_s]);
    assert_eq!(r.code, 2, "a missing --from exits 2: {}", r.stderr);
    assert!(
        r.stdout.trim().is_empty(),
        "no rows on missing dir: {}",
        r.stdout
    );
    assert!(
        r.stderr.contains("not a directory"),
        "the message names the problem: {}",
        r.stderr
    );
}

#[test]
fn invariants_list_unknown_status_is_usage_error_exit_2() {
    let tmp = TempDirGuard::new("bad-status");
    let store = tmp.path().join(".hueraki").join("store");
    let store_s = store.to_string_lossy().into_owned();
    let r = run(&[
        "invariant",
        "list",
        "--store",
        &store_s,
        "--status",
        "bogus",
    ]);
    assert_eq!(r.code, 2, "unknown status should exit 2: {}", r.stderr);
    assert!(
        r.stderr.contains("unknown --status value `bogus`"),
        "expected unknown-status diagnostic: {}",
        r.stderr
    );
}

#[test]
fn invariant_remove_unknown_id_exits_1() {
    let tmp = TempDirGuard::new("rm-unknown");
    let store = tmp.path().join(".hueraki").join("store");
    let store_s = store.to_string_lossy().into_owned();
    let r = run(&[
        "invariant",
        "remove",
        "--id",
        "REQ-INV-404",
        "--store",
        &store_s,
    ]);
    assert_eq!(r.code, 2, "unknown remove should exit 2: {}", r.stderr);
    assert!(
        r.stderr.contains("unknown invariant REQ-INV-404"),
        "expected unknown-invariant message: {}",
        r.stderr
    );
}

#[test]
fn invariant_rename_empty_to_is_usage_error_exit_2() {
    // First seed a real invariant so the rename reaches the empty-id guard
    // (the store validates the empty `new` before the existence check).
    let tmp = TempDirGuard::new("rename-empty");
    let (_u, target, cand) = seed_and_port(&tmp);
    let from = target.join(".hueraki").join("port");
    let from_s = from.to_string_lossy().into_owned();
    let store = target.join(".hueraki").join("store");
    let store_s = store.to_string_lossy().into_owned();
    let r = run(&[
        "invariant",
        "promote",
        "--candidate",
        &cand,
        "--from",
        &from_s,
        "--store",
        &store_s,
        "--id",
        "REQ-INV-001",
    ]);
    assert_eq!(r.code, 0, "promote: {}", r.stderr);

    // Empty --to value → InvalidId → exit 2 (usage-level).
    let r = run(&[
        "invariant",
        "rename",
        "--from",
        "REQ-INV-001",
        "--to",
        "",
        "--store",
        &store_s,
    ]);
    assert_eq!(r.code, 2, "empty --to should exit 2: {}", r.stderr);
    assert!(
        r.stderr.contains("invalid id"),
        "expected invalid-id diagnostic: {}",
        r.stderr
    );
}

#[test]
fn old_plural_and_top_level_nouns_are_unknown_commands() {
    // Issue #316: `invariants`, `candidates` and `promote` are no longer
    // top-level commands; there are no aliases.
    for args in [
        &["invariants", "list"][..],
        &["invariants", "remove", "--id", "X"][..],
        &["candidates", "list"][..],
        &["promote", "--candidate", "INV-CAND-x"][..],
    ] {
        let r = run(args);
        assert_eq!(
            r.code,
            2,
            "`{}` must be unknown: {}",
            args.join(" "),
            r.stderr
        );
        assert!(r.stderr.contains("unknown command"), "{}", r.stderr);
    }

    // `invariant list` is now the query itself, not a wrong-noun nudge.
    let r = run(&["invariant", "list", "--store", "/nonexistent-raki-store"]);
    assert!(
        !r.stderr.contains("did you mean"),
        "no wrong-noun nudge: {}",
        r.stderr
    );
}

// ===========================================================================
// DEC-RAKI-004 D1 — `raki drift` exit-band is PRESENCE (0/1), not count.
//
// These spawn the real binary so the exit code is observable end-to-end (the
// inline `render_drift` tests can only validate the count return value; the
// exit code is a `process::exit` side effect). NOTE: these assert the NEW
// DEC-RAKI-004 contract (0 = clean, 1 = drift) — they are not softened versions
// of an old count-as-exit test (no such end-to-end test existed before).
// ===========================================================================

/// Scaffold a `<target>/.hueraki/port/drift.json` with the given raw body, and
/// a minimal existing `--upstream` dir (its existence is validated by
/// `raki drift`). Returns `(upstream_path_string, target_path_string)`.
fn seed_drift_workspace(tmp: &TempDirGuard, drift_json_body: &str) -> (String, String) {
    let upstream = tmp.path().join("up");
    write_file(&upstream, "src/lib.rs", "//! placeholder upstream\n");
    let target = tmp.path().join("tg");
    write_file(&target, ".hueraki/port/drift.json", drift_json_body);
    (
        upstream.to_string_lossy().into_owned(),
        target.to_string_lossy().into_owned(),
    )
}

#[test]
fn drift_clean_run_exits_zero_with_count_footer() {
    let tmp = TempDirGuard::new("drift-clean");
    // One matched row → no drift. Completed run → exit 0.
    let body = "{\"schema\":1,\"invariants\":[{\"invariant_id\":\"REQ-INV-001\",\"status\":\"matched\",\"evidence\":\"present\",\"location\":\"src/x.rs:1\",\"severity\":\"info\"}],\"candidates\":[]}";
    let (up, tg) = seed_drift_workspace(&tmp, body);
    let r = run(&["drift", "--upstream", &up, "--target", &tg]);
    assert_eq!(
        r.code, 0,
        "a completed run with no drift must exit 0 (DEC-RAKI-004 D1):\nstdout={}\nstderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("drift: 0 row(s) with status != matched"),
        "table footer must state the count even when clean:\n{}",
        r.stdout
    );
}

#[test]
fn drift_present_exits_one_not_count() {
    let tmp = TempDirGuard::new("drift-present");
    // Two non-matched rows (missing + divergent) + one matched. Old contract
    // would have exited 2 (the count); the new contract exits 1 (presence).
    let body = "{\"schema\":1,\"invariants\":[\
        {\"invariant_id\":\"REQ-INV-001\",\"status\":\"missing\",\"evidence\":\"gone\",\"location\":\"(target)\",\"severity\":\"high\"},\
        {\"invariant_id\":\"REQ-INV-002\",\"status\":\"divergent\",\"evidence\":\"changed\",\"location\":\"src/y.rs:9\",\"severity\":\"high\"},\
        {\"invariant_id\":\"REQ-INV-003\",\"status\":\"matched\",\"evidence\":\"ok\",\"location\":\"src/z.rs:3\",\"severity\":\"info\"}\
        ],\"candidates\":[]}";
    let (up, tg) = seed_drift_workspace(&tmp, body);
    let r = run(&["drift", "--upstream", &up, "--target", &tg]);
    assert_eq!(
        r.code, 1,
        "drift present must exit 1 regardless of count (DEC-RAKI-004 D1), not the old count of 2:\nstdout={}\nstderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("drift: 2 row(s) with status != matched"),
        "the count (2) must still be visible in the table footer:\n{}",
        r.stdout
    );
}

#[test]
fn drift_error_dominates_presence_missing_file_is_66_not_1() {
    let tmp = TempDirGuard::new("drift-err-66");
    // Upstream exists but the target has NO drift.json → exit 2 (not found),
    // which must dominate the drift presence band (never collapses to 1).
    let upstream = tmp.path().join("up");
    write_file(&upstream, "src/lib.rs", "//! up\n");
    let up = upstream.to_string_lossy().into_owned();
    let target = tmp.path().join("tg-no-drift");
    std::fs::create_dir_all(&target).expect("mkdir target");
    let tg = target.to_string_lossy().into_owned();
    let r = run(&["drift", "--upstream", &up, "--target", &tg]);
    assert_eq!(
        r.code, 2,
        "missing drift.json must exit 2 (error dominates drift presence):\nstderr={}",
        r.stderr
    );
    assert_ne!(
        r.code, 1,
        "an operational error must never alias the drift `1`"
    );
}

#[test]
fn drift_error_dominates_presence_malformed_is_65_not_1() {
    let tmp = TempDirGuard::new("drift-err-65");
    // A malformed envelope short-circuits to 2 BEFORE any drift counting.
    let (up, tg) = seed_drift_workspace(&tmp, "{ this is not valid json ]");
    let r = run(&["drift", "--upstream", &up, "--target", &tg]);
    assert_eq!(
        r.code, 2,
        "malformed drift.json must exit 2 (error dominates):\nstderr={}",
        r.stderr
    );
    assert_ne!(
        r.code, 1,
        "an operational error must never alias the drift `1`"
    );
}

// ===========================================================================
// DEC-RAKI-004 D3 — `raki lineage attach` captures evidence_digest, and the
// advisory semantic-drift signal fires on a changed span / is silent otherwise.
// ===========================================================================

/// Promote a candidate and return `(upstream, target, store_s)` ready to attach
/// REQ-INV-001 against a real upstream file.
fn seed_promoted(tmp: &TempDirGuard) -> (PathBuf, PathBuf, String) {
    let (upstream, target, cand) = seed_and_port(tmp);
    let from = target.join(".hueraki").join("port");
    let from_s = from.to_string_lossy().into_owned();
    let store = target.join(".hueraki").join("store");
    let store_s = store.to_string_lossy().into_owned();
    let r = run(&[
        "invariant",
        "promote",
        "--candidate",
        &cand,
        "--from",
        &from_s,
        "--store",
        &store_s,
        "--id",
        "REQ-INV-001",
    ]);
    assert_eq!(r.code, 0, "promote failed: {}", r.stderr);
    (upstream, target, store_s)
}

#[test]
fn attach_captures_evidence_digest_in_store() {
    let tmp = TempDirGuard::new("attach-digest");
    let (upstream, _target, store_s) = seed_promoted(&tmp);
    let target_file = upstream.join("src").join("lib.rs");
    let target_file_s = target_file.to_string_lossy().into_owned();
    let r = run(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        &target_file_s,
        "--lines",
        "1-2",
        "--by",
        "alice@example.com",
        "--store",
        &store_s,
    ]);
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);
    // The combined store.txt must now carry an `evidence-digest:` line with a
    // 16-char lowercase-hex value (the `evidence_digest_of` contract).
    let store_txt =
        std::fs::read_to_string(Path::new(&store_s).join("store.txt")).expect("store.txt readable");
    let digest_line = store_txt
        .lines()
        .find(|l| l.trim_start().starts_with("evidence-digest:"))
        .expect("attach must persist an evidence-digest line");
    let val = digest_line
        .split_once(':')
        .map(|(_, v)| v.trim())
        .unwrap_or("");
    assert_eq!(val.len(), 16, "digest must be 16 hex chars, got `{val}`");
    assert!(
        val.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "digest must be lowercase hex, got `{val}`"
    );
}

#[test]
fn attach_missing_file_warns_and_stores_no_digest() {
    let tmp = TempDirGuard::new("attach-missing");
    let (_upstream, _target, store_s) = seed_promoted(&tmp);
    // Point at a file that does not exist: attach still succeeds (records the
    // human attestation) but warns and stores digest-unknown (no digest line).
    let ghost = tmp.path().join("ghost.rs");
    let ghost_s = ghost.to_string_lossy().into_owned();
    let r = run(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        &ghost_s,
        "--lines",
        "1-1",
        "--by",
        "alice@example.com",
        "--store",
        &store_s,
    ]);
    assert_eq!(
        r.code, 0,
        "attach must not fail on a missing file: {}",
        r.stderr
    );
    // After the DEC-RAKI-004 review fix-1 DoS guard, a missing file is caught
    // by the broken-target predicate (it is not a regular file), which emits the
    // "does not exist" warning and routes the digest path to store None
    // SILENTLY (no redundant second "could not read" warning). The operator is
    // still warned and no digest is stored — the intent of this test.
    assert!(
        r.stderr.contains("does not exist"),
        "expected a broken-target warning for the missing file on stderr:\n{}",
        r.stderr
    );
    let store_txt =
        std::fs::read_to_string(Path::new(&store_s).join("store.txt")).expect("store.txt readable");
    assert!(
        !store_txt.contains("evidence-digest:"),
        "a missing-target attach must NOT write an evidence-digest line:\n{}",
        store_txt
    );
}

#[test]
fn semantic_drift_advisory_fires_on_changed_span_silent_on_unchanged() {
    let tmp = TempDirGuard::new("sd-e2e");
    let (upstream, _target, store_s) = seed_promoted(&tmp);
    let target_file = upstream.join("src").join("lib.rs");
    let target_file_s = target_file.to_string_lossy().into_owned();

    // Attach against the current 2-line content (captures the digest).
    let r = run(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        &target_file_s,
        "--lines",
        "1-2",
        "--by",
        "alice@example.com",
        "--store",
        &store_s,
    ]);
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);

    // BEFORE any edit: a lineage query must be SILENT (no advisory).
    let r = run(&["lineage", "--invariant", "REQ-INV-001", "--store", &store_s]);
    assert_eq!(r.code, 0, "lineage query failed: {}", r.stderr);
    assert!(
        !r.stderr.contains("semantic-drift:"),
        "unchanged span must not raise the advisory:\n{}",
        r.stderr
    );

    // Now mutate the span content (same line count → NOT a broken target, so
    // only the digest changes — exactly the semantic-drift case).
    std::fs::write(
        &target_file,
        "//! REQ-AUTH-001 — tokens must be validated before use\n\
         pub fn validate_token(_t: &str) -> bool { false }\n",
    )
    .expect("rewrite target file");

    // AFTER the edit: the advisory must fire on the lineage query (stderr) but
    // the query still exits 0 (advisory only).
    let r = run(&["lineage", "--invariant", "REQ-INV-001", "--store", &store_s]);
    assert_eq!(
        r.code, 0,
        "lineage query must still exit 0 (advisory only): {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("semantic-drift:") && r.stderr.contains("REQ-INV-001"),
        "changed span must raise the advisory on stderr:\n{}",
        r.stderr
    );
}

#[test]
fn semantic_drift_advisory_does_not_change_closure_exit() {
    let tmp = TempDirGuard::new("sd-closure");
    let (upstream, _target, store_s) = seed_promoted(&tmp);
    let target_file = upstream.join("src").join("lib.rs");
    let target_file_s = target_file.to_string_lossy().into_owned();

    let r = run(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        &target_file_s,
        "--lines",
        "1-2",
        "--by",
        "alice@example.com",
        "--store",
        &store_s,
    ]);
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);

    // Baseline closure exit (no drift yet) with --verbose.
    let before = run(&["check", "--coverage", "--verbose", "--store", &store_s]);

    // Mutate the span to induce semantic drift.
    std::fs::write(
        &target_file,
        "//! REQ-AUTH-001 — tokens must be validated before use\n\
         pub fn validate_token(_t: &str) -> bool { false }\n",
    )
    .expect("rewrite target file");

    let after = run(&["check", "--coverage", "--verbose", "--store", &store_s]);
    assert_eq!(
        before.code, after.code,
        "semantic-drift advisory must NOT change the closure exit code (DEC-RAKI-004 D3):\nbefore stderr={}\nafter stderr={}",
        before.stderr, after.stderr
    );
    assert!(
        after.stderr.contains("semantic-drift:"),
        "the advisory should appear under --verbose after the edit:\n{}",
        after.stderr
    );
    // And without --verbose, closure-check stays silent on the advisory.
    let terse = run(&["check", "--coverage", "--store", &store_s]);
    assert_eq!(terse.code, after.code, "terse exit matches verbose exit");
    assert!(
        !terse.stderr.contains("semantic-drift:"),
        "closure-check must hide the advisory without --verbose:\n{}",
        terse.stderr
    );
}

#[test]
fn semantic_drift_advisory_fires_at_raki_drift_on_changed_span() {
    // The third display site named by DEC-RAKI-004 D3 is `raki drift`, which
    // opens the TARGET's `.hueraki/store` (the same workspace `seed_and_port`
    // scaffolds) and scans every lineage entry. A fresh port writes
    // `drift.json` with empty `invariants`, so the drift report itself is clean
    // (exit 0) — the advisory must still fire on stderr, independent of the
    // drift.json gate.
    let tmp = TempDirGuard::new("sd-drift");
    let (upstream, target, store_s) = seed_promoted(&tmp);
    let upstream_s = upstream.to_string_lossy().into_owned();
    let target_s = target.to_string_lossy().into_owned();
    let target_file = upstream.join("src").join("lib.rs");
    let target_file_s = target_file.to_string_lossy().into_owned();

    let r = run(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        &target_file_s,
        "--lines",
        "1-2",
        "--by",
        "alice@example.com",
        "--store",
        &store_s,
    ]);
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);

    // Before the edit: a clean drift run, no advisory on stderr.
    let before = run(&["drift", "--upstream", &upstream_s, "--target", &target_s]);
    assert_eq!(
        before.code, 0,
        "fresh port has empty invariants → clean drift run:\nstderr={}",
        before.stderr
    );
    assert!(
        !before.stderr.contains("semantic-drift:"),
        "unchanged span must not raise the advisory at `raki drift`:\n{}",
        before.stderr
    );

    // Mutate the span content (same line count → not a broken target).
    std::fs::write(
        &target_file,
        "//! REQ-AUTH-001 — tokens must be validated before use\n\
         pub fn validate_token(_t: &str) -> bool { false }\n",
    )
    .expect("rewrite target file");

    // After: `raki drift` is still a clean run (exit 0 — drift.json unchanged),
    // but the advisory fires on stderr for the changed lineage span.
    let after = run(&["drift", "--upstream", &upstream_s, "--target", &target_s]);
    assert_eq!(
        after.code, 0,
        "advisory must NOT change the `raki drift` exit code (DEC-RAKI-004 D3):\nstderr={}",
        after.stderr
    );
    assert!(
        after.stderr.contains("semantic-drift:") && after.stderr.contains("REQ-INV-001"),
        "changed span must raise the advisory at `raki drift`:\n{}",
        after.stderr
    );
}

// ===========================================================================
// DEC-RAKI-004 review fix 1 — non-regular-file DoS guard (adversary conf 81)
// ===========================================================================

#[test]
fn attach_non_regular_target_stores_no_digest() {
    // A directory used as the lineage --file is a non-regular target (stand-in
    // for a FIFO, which is awkward to create without a dep). The attach must NOT
    // hang trying to read it, must succeed (records the human attestation), warn
    // about the broken target, and store digest-unknown (no evidence-digest
    // line) — never read the non-regular path.
    let tmp = TempDirGuard::new("attach-nonreg");
    let (_upstream, target, store_s) = seed_promoted(&tmp);
    // The target's own .hueraki dir is a guaranteed-existing directory path.
    let dir_target = target.join(".hueraki");
    let dir_target_s = dir_target.to_string_lossy().into_owned();
    let r = run(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        &dir_target_s,
        "--lines",
        "1-1",
        "--by",
        "alice@example.com",
        "--store",
        &store_s,
    ]);
    assert_eq!(
        r.code, 0,
        "attach against a non-regular target must not fail (and must not hang): {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("not a regular file"),
        "expected a broken-target warning naming the non-regular file:\n{}",
        r.stderr
    );
    let store_txt =
        std::fs::read_to_string(Path::new(&store_s).join("store.txt")).expect("store.txt readable");
    assert!(
        !store_txt.contains("evidence-digest:"),
        "a non-regular target must NOT write an evidence-digest line:\n{}",
        store_txt
    );
}

// ===========================================================================
// DEC-RAKI-004 review fix 2 — `raki drift --store` honored by advisory scan
// (adversary conf 87 + PM conf 82)
// ===========================================================================

#[test]
fn drift_store_flag_honored_by_advisory_scan() {
    // Put the spec store at a NON-default location (outside <target>/.hueraki).
    // `raki drift --store <custom>` must scan it for the advisory; without
    // `--store` the default `<target>/.hueraki/store` is used — and is empty
    // here, so no advisory fires. The contrast proves the flag is honored.
    let tmp = TempDirGuard::new("drift-store-flag");
    let (upstream, target, _default_store_s) = seed_promoted(&tmp);
    let upstream_s = upstream.to_string_lossy().into_owned();

    // Use a fresh target dir whose default store is empty, but which has a
    // drift.json so `raki drift` reaches the advisory scan (exit 0, clean).
    let alt_target = tmp.path().join("alt-target");
    write_file(
        &alt_target,
        ".hueraki/port/drift.json",
        "{\"schema\":1,\"invariants\":[],\"candidates\":[]}",
    );
    let alt_target_s = alt_target.to_string_lossy().into_owned();

    // The real store (with a promoted REQ-INV-001) lives at a custom path
    // outside alt-target — reuse the seed store under the original target.
    let custom_store = target.join(".hueraki").join("store");
    let custom_store_s = custom_store.to_string_lossy().into_owned();

    // Attach a digest against the upstream file, recorded in the custom store.
    let target_file = upstream.join("src").join("lib.rs");
    let target_file_s = target_file.to_string_lossy().into_owned();
    let r = run(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        &target_file_s,
        "--lines",
        "1-2",
        "--by",
        "alice@example.com",
        "--store",
        &custom_store_s,
    ]);
    assert_eq!(r.code, 0, "attach failed: {}", r.stderr);

    // Mutate the span so the advisory has something to report.
    std::fs::write(
        &target_file,
        "//! REQ-AUTH-001 — tokens must be validated before use\n\
         pub fn validate_token(_t: &str) -> bool { false }\n",
    )
    .expect("rewrite target file");

    // WITHOUT --store: alt-target's default store is empty → no advisory.
    let no_flag = run(&[
        "drift",
        "--upstream",
        &upstream_s,
        "--target",
        &alt_target_s,
    ]);
    assert_eq!(
        no_flag.code, 0,
        "clean drift run expected: {}",
        no_flag.stderr
    );
    assert!(
        !no_flag.stderr.contains("semantic-drift:"),
        "default (empty) store must yield no advisory — proves the flag is the differentiator:\n{}",
        no_flag.stderr
    );

    // WITH --store <custom>: the advisory must fire from the custom store.
    let with_flag = run(&[
        "drift",
        "--upstream",
        &upstream_s,
        "--target",
        &alt_target_s,
        "--store",
        &custom_store_s,
    ]);
    assert_eq!(
        with_flag.code, 0,
        "advisory must not change the drift exit code: {}",
        with_flag.stderr
    );
    assert!(
        with_flag.stderr.contains("semantic-drift:") && with_flag.stderr.contains("REQ-INV-001"),
        "`raki drift --store <custom>` must scan the custom store for the advisory:\n{}",
        with_flag.stderr
    );
}

// ===========================================================================
// DEC-RAKI-005 — `raki check --coverage` exit-band → presence.
//
// Old contract: exit = `failures.min(255) as i32` (count-as-code; the open-error
// path also exited `1`, directly aliasing the new presence band).
// New contract:
//   0  — completed, closure satisfied
//   1  — completed, closure NOT satisfied (≥1 failing invariant)
//   2 — malformed spec store (Parse / LineageParse)
//   2 — store IO error
//   2  — usage/refusal (unchanged)
// Operational errors dominate the presence band — a `Store::open` failure must
// NEVER alias the new `1`. The structural-precedence tests below pin that.
// ===========================================================================

#[test]
fn closure_satisfied_exits_zero() {
    // Promote one candidate AND attach a lineage entry with the required
    // attributed_by/date — the DEC-RAKI-003-tightened closure predicate is
    // satisfied for REQ-INV-001 (the only invariant in the store), so the
    // closure must report failures=0 AND exit 0 under the new presence band.
    let tmp = TempDirGuard::new("closure-sat-0");
    let (upstream, _target, store_s) = seed_promoted(&tmp);
    let target_file = upstream.join("src").join("lib.rs");
    let target_file_s = target_file.to_string_lossy().into_owned();
    let r_attach = run(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        &target_file_s,
        "--lines",
        "1-2",
        "--by",
        "alice@example.com",
        "--store",
        &store_s,
    ]);
    assert_eq!(r_attach.code, 0, "attach failed: {}", r_attach.stderr);

    let r = run(&["check", "--coverage", "--store", &store_s]);
    assert_eq!(
        r.code, 0,
        "satisfied closure must exit 0 (DEC-RAKI-005):\nstdout={}\nstderr={}",
        r.stdout, r.stderr
    );
    // The count is still printed for operators (its new home is stdout, not
    // the exit code).
    assert!(
        r.stdout.contains("coverage: total=") && r.stdout.contains("failures=0"),
        "stdout must still show total= + failures=0:\n{}",
        r.stdout
    );
    // No verbose-nudge on a satisfied run (the nudge is meant for unsatisfied
    // runs that hid the per-failure list behind --verbose).
    assert!(
        !r.stderr.contains("re-run with --verbose"),
        "satisfied run must NOT emit the verbose nudge:\nstderr={}",
        r.stderr
    );
}

#[test]
fn closure_unsatisfied_exits_one_not_count() {
    // A promoted invariant with NO attached lineage fails the DEC-RAKI-003
    // closure predicate (missing/no-attribution lineage). Old contract would
    // have exited with the failure count (1 here); the new contract also
    // exits 1 but as the *presence* signal, regardless of count. The
    // stdout-visible `failures=N` line is the count's new home.
    let tmp = TempDirGuard::new("closure-unsat-1");
    let (_up, _tg, store_s) = seed_promoted(&tmp);

    let r = run(&["check", "--coverage", "--store", &store_s]);
    assert_eq!(
        r.code, 1,
        "unsatisfied closure must exit 1 regardless of count (DEC-RAKI-005):\nstdout={}\nstderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("coverage: total=") && r.stdout.contains("failures="),
        "stdout must carry the count footer:\n{}",
        r.stdout
    );
    // And the count must NOT be zero — proves the exit 1 here is genuine
    // presence, not the satisfied path mis-classified.
    assert!(
        !r.stdout.contains(" failures=0"),
        "unsatisfied run must report ≥1 failure on stdout:\n{}",
        r.stdout
    );
    // Verbose-nudge: without --verbose, the operator only sees the count
    // footer, so we point them at the enumeration flag (review fix-3).
    assert!(
        r.stderr
            .contains("re-run with --verbose to list failing invariants"),
        "unsatisfied run without --verbose must emit the verbose nudge on stderr:\nstderr={}",
        r.stderr
    );

    // With --verbose, the per-failure enumeration already prints — emitting
    // the nudge would be redundant noise, so it MUST be suppressed.
    let rv = run(&["check", "--coverage", "--verbose", "--store", &store_s]);
    assert_eq!(
        rv.code, 1,
        "unsatisfied closure must still exit 1 under --verbose:\nstdout={}\nstderr={}",
        rv.stdout, rv.stderr
    );
    assert!(
        !rv.stderr.contains("re-run with --verbose"),
        "verbose unsatisfied run must NOT emit the verbose nudge (redundant):\nstderr={}",
        rv.stderr
    );
}

#[test]
fn closure_json_satisfied_run_emits_only_envelope_on_stdout() {
    // DEFER-RAKI-CLOSURE-JSON: `raki check --coverage --format json` must emit
    // a single JSON object on stdout — no table footer, no verbose
    // enumeration, no `re-run with --verbose` nudge — so a `jq` consumer
    // never sees garbage upstream of the envelope.
    let tmp = TempDirGuard::new("closure-json-sat");
    let (upstream, _target, store_s) = seed_promoted(&tmp);
    let target_file = upstream.join("src").join("lib.rs");
    let target_file_s = target_file.to_string_lossy().into_owned();
    let r_attach = run(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        &target_file_s,
        "--lines",
        "1-2",
        "--by",
        "alice@example.com",
        "--store",
        &store_s,
    ]);
    assert_eq!(r_attach.code, 0, "attach failed: {}", r_attach.stderr);

    let r = run(&[
        "check",
        "--coverage",
        "--store",
        &store_s,
        "--format",
        "json",
    ]);
    assert_eq!(
        r.code, 0,
        "satisfied closure must exit 0 under --format json (presence band unchanged):\nstdout={}\nstderr={}",
        r.stdout, r.stderr
    );
    let line = r.stdout.trim_end_matches('\n');
    assert!(
        line.starts_with('{') && line.ends_with('}'),
        "stdout must be a single JSON object (no table line):\n{}",
        r.stdout
    );
    assert!(
        line.contains(r#""total":1"#),
        "envelope must report total=1: {line}"
    );
    assert!(
        line.contains(r#""failures":0"#),
        "envelope must report failures=0: {line}"
    );
    assert!(
        line.contains(r#""status":"ok""#),
        "satisfied invariant must show status=ok: {line}"
    );
    // The legacy table-mode footer MUST NOT appear on stdout under JSON.
    assert!(
        !r.stdout.contains("coverage: total="),
        "JSON stdout must not carry the table footer:\n{}",
        r.stdout
    );
}

#[test]
fn closure_json_unsatisfied_run_emits_envelope_and_suppresses_nudge() {
    // DEFER-RAKI-CLOSURE-JSON: the unsatisfied path must still exit 1 under
    // --format json (presence band unchanged) AND stdout must carry the
    // JSON envelope (not the table footer), AND stderr must NOT carry the
    // table-mode `re-run with --verbose` nudge (JSON consumers have every
    // entry in the envelope already; the nudge would be noise).
    let tmp = TempDirGuard::new("closure-json-unsat");
    let (_up, _tg, store_s) = seed_promoted(&tmp);
    let r = run(&[
        "check",
        "--coverage",
        "--store",
        &store_s,
        "--format",
        "json",
    ]);
    assert_eq!(
        r.code, 1,
        "unsatisfied closure must exit 1 under --format json:\nstdout={}\nstderr={}",
        r.stdout, r.stderr
    );
    let line = r.stdout.trim_end_matches('\n');
    assert!(
        line.starts_with(r#"{"total":1,"failures":1,"entries":["#),
        "envelope prefix mismatch:\n{line}"
    );
    // Issue #74 (ADR-0004): `span_states` and `strict` follow `entries`, so
    // the envelope no longer ends with the `entries` array. The suffix is
    // pinned in full instead: an invariant without lineage has no spans.
    assert!(
        line.ends_with(
            r#""spans":[]}],"span_states":{"ok":0,"changed":0,"out-of-range":0,"broken":0},"strict":false}"#
        ),
        "envelope suffix mismatch:\n{line}"
    );
    assert!(
        line.contains(r#""status":"missing-lineage""#),
        "unsatisfied entry must surface missing-lineage status:\n{line}"
    );
    assert!(
        line.contains(r#""reason":"no LineageEntry rows for this invariant""#),
        "envelope must carry the per-status reason:\n{line}"
    );
    // Suppression contract: the table-mode footer + verbose-nudge MUST be
    // absent under JSON (they would corrupt the stdout JSON / mislead the
    // operator to a flag they don't need).
    assert!(
        !r.stdout.contains("coverage: total="),
        "JSON stdout must not carry the table footer:\n{}",
        r.stdout
    );
    assert!(
        !r.stderr.contains("re-run with --verbose"),
        "JSON mode must NOT emit the verbose nudge on stderr:\n{}",
        r.stderr
    );
}

#[test]
fn closure_rejects_unknown_format_with_exit_2() {
    // DEFER-RAKI-CLOSURE-JSON: `--format unknown` must exit 2 with the same
    // error pattern as `raki drift --format unknown` so a script driving
    // both commands shares the error shape.
    let tmp = TempDirGuard::new("closure-fmt-unknown");
    let (_up, _tg, store_s) = seed_promoted(&tmp);
    let r = run(&[
        "check",
        "--coverage",
        "--store",
        &store_s,
        "--format",
        "yaml",
    ]);
    assert_eq!(
        r.code, 2,
        "unknown --format value must exit 2 (usage error):\nstdout={}\nstderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr
            .contains("unknown --format value `yaml` (expected json|table)"),
        "stderr must mirror the drift-side error wording verbatim:\nstderr={}",
        r.stderr
    );
    // No envelope on stdout when arg parsing rejects.
    assert!(
        r.stdout.is_empty(),
        "stdout must be empty when --format parse rejects:\n{}",
        r.stdout
    );
}

#[test]
fn closure_error_dominates_presence_malformed_is_65_not_1() {
    // A malformed `store.txt` short-circuits at Store::open with
    // StoreError::Parse / LineageParse — must exit 2, NEVER `1` (which is
    // now the closure-not-satisfied presence band). This is the structural
    // precedence the DEC-RAKI-005 contract pins.
    let tmp = TempDirGuard::new("closure-err-65");
    let store_dir = tmp.path().join("store");
    write_file(
        &store_dir,
        "store.txt",
        "this is not a valid invariants record\n",
    );
    let store_s = store_dir.to_string_lossy().into_owned();
    let r = run(&["check", "--coverage", "--store", &store_s]);
    assert_eq!(
        r.code, 2,
        "malformed store must exit 2 (operational error dominates presence):\nstderr={}",
        r.stderr
    );
    assert_ne!(
        r.code, 1,
        "operational error must NEVER alias the closure-not-satisfied `1`:\nstderr={}",
        r.stderr
    );
    // The diagnostic should land on stderr, and stdout MUST NOT carry the
    // closure footer (we never reached the closure_check call).
    assert!(
        r.stderr.contains("malformed store")
            || r.stderr.contains("store parse error")
            || r.stderr.contains("lineage parse error"),
        "expected malformed-store diagnostic on stderr:\n{}",
        r.stderr
    );
    assert!(
        !r.stdout.contains("coverage: total="),
        "stdout must not carry the closure footer when Store::open failed:\n{}",
        r.stdout
    );
}

#[test]
#[cfg(unix)]
fn closure_error_dominates_presence_io_is_73_not_1() {
    // A store.txt with mode 000 surfaces StoreError::Io at Store::open — must
    // exit 2, NEVER `1`. Unix-only: Windows lacks the `chmod` mechanism.
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDirGuard::new("closure-err-73");
    let store_dir = tmp.path().join("store");
    write_file(
        &store_dir,
        "store.txt",
        "type: invariant\nid: REQ-INV-001\n",
    );
    let store_txt = store_dir.join("store.txt");
    let mut perms = std::fs::metadata(&store_txt)
        .expect("stat store.txt")
        .permissions();
    perms.set_mode(0o000);
    std::fs::set_permissions(&store_txt, perms).expect("chmod 000");
    // Guard: re-enable mode after the test so TempDirGuard's recursive remove
    // can clean up. We do this even on failure via a Drop'd helper.
    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Ok(meta) = std::fs::metadata(&self.0) {
                let mut p = meta.permissions();
                p.set_mode(0o644);
                let _ = std::fs::set_permissions(&self.0, p);
            }
        }
    }
    let _restore = Restore(store_txt.clone());

    let store_s = store_dir.to_string_lossy().into_owned();
    let r = run(&["check", "--coverage", "--store", &store_s]);
    // Root running tests can bypass mode 000 — that would defeat the test,
    // so we skip rather than false-pass.
    if r.code == 0 || r.code == 1 {
        eprintln!(
            "skipping closure_error_dominates_presence_io_is_73_not_1: test process can read mode-000 file (likely running as root or on a filesystem that ignores DAC)"
        );
        return;
    }
    assert_eq!(
        r.code, 2,
        "store IO error must exit 2 (operational error dominates presence):\nstderr={}",
        r.stderr
    );
    assert_ne!(
        r.code, 1,
        "operational error must NEVER alias the closure-not-satisfied `1`:\nstderr={}",
        r.stderr
    );
    assert!(
        !r.stdout.contains("coverage: total="),
        "stdout must not carry the closure footer when Store::open failed:\n{}",
        r.stdout
    );
}
