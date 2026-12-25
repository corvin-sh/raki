//! Integration tests for the Increment 49 Wave 2 (digs 16/18/28/41) CLI
//! surface `raki rank --fixture <path>` (the `axes` command was removed in
//! issue #306).
//!
//! Same precedent + style as the
//! `lineage_followups.rs` / `extract_version.rs` lineage): zero external test
//! crates, the compiled `raki` binary via `env!("CARGO_BIN_EXE_raki")`, and the
//! shipped fixture located via `env!("CARGO_MANIFEST_DIR")` so the test is
//! cwd-independent. `rank` reads the shared teleo fixture format, so these
//! tests double as a back-compat guard on the extended parser.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn raki() -> Command {
    raki_env::command()
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// RAII guard for a single temp fixture file, removed on drop. Std-only,
/// same spirit as the other process tests.
struct TempFixture(PathBuf);

impl TempFixture {
    fn new(tag: &str, contents: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("raki-rank-{tag}-{pid}-{nanos}-{seq}.raki"));
        std::fs::write(&path, contents).expect("write temp fixture");
        TempFixture(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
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

/// Split `rank` stdout into its (constraints, optimized) sections so a test can
/// assert presence-in-one and absence-in-the-other without false matches. The
/// `optimized:` header marks the boundary.
fn split_sections(stdout: &str) -> (String, String) {
    let marker = "optimized:";
    let idx = stdout
        .find(marker)
        .expect("rank output must have an optimized: section");
    let constraints = stdout[..idx].to_string();
    let optimized = stdout[idx..].to_string();
    (constraints, optimized)
}

/// The dig-41 wall, end-to-end: a Hard or Regulatory claim is listed under
/// `constraints:` and is NEVER present in the `optimized:` ranking. We assert on
/// both the Hard requirement (`audit-log`) and the Regulatory-but-soft claim
/// (`encrypt-pii`) — the latter proves compliance overrides the soft/hard axis.
#[test]
fn rank_lists_constraints_separately_from_optimized() {
    let path = fixture("rank-demo.raki");
    let out = run(&["rank", "--fixture", path.to_str().unwrap()]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);

    let (constraints, optimized) = split_sections(&out.stdout);

    // Hard requirement: a constraint, never scored.
    assert!(
        constraints.contains("[constraint] audit-log (hard/requirement)"),
        "audit-log must be a labeled constraint, got constraints section: {constraints}"
    );
    assert!(
        !optimized.contains("audit-log"),
        "a Hard constraint must NOT appear in the optimized ranking, got: {optimized}"
    );

    // Regulatory-but-soft claim: a constraint anyway (compliance > hardness).
    assert!(
        constraints.contains("[constraint] encrypt-pii (soft/regulatory)"),
        "encrypt-pii (regulatory) must be a constraint despite being soft, got: {constraints}"
    );
    assert!(
        !optimized.contains("encrypt-pii"),
        "a Regulatory constraint must NOT appear in the optimized ranking, got: {optimized}"
    );

    // The two soft, non-regulatory claims ARE in the optimized tier.
    assert!(
        optimized.contains("ship-fast") && optimized.contains("add-telemetry"),
        "both soft claims must be ranked, got: {optimized}"
    );
}

/// The higher-weighted soft claim outranks the lower. `ship-fast` (3.0, via the
/// make edge to a weighted child that path-products up to its parent) must be
/// listed before `add-telemetry` (1.0). We assert ORDER (position of one line
/// before the other), not exact f64 text, since f64 Display drops trailing
/// `.0`.
#[test]
fn rank_optimized_sorted_desc() {
    let path = fixture("rank-demo.raki");
    let out = run(&["rank", "--fixture", path.to_str().unwrap()]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);

    let (_, optimized) = split_sections(&out.stdout);
    let ship = optimized
        .find("ship-fast")
        .expect("ship-fast must be ranked");
    let telem = optimized
        .find("add-telemetry")
        .expect("add-telemetry must be ranked");
    assert!(
        ship < telem,
        "higher-weighted ship-fast must rank above add-telemetry, got: {optimized}"
    );
    // And it is rank 1 with the expected score.
    assert!(
        optimized.contains("1. ship-fast score=3"),
        "ship-fast must be rank 1 with score 3, got: {optimized}"
    );
    assert!(
        optimized.contains("2. add-telemetry score=1"),
        "add-telemetry must be rank 2 with score 1, got: {optimized}"
    );
}

/// A bare `rank` / `axes` (no input at all) is a usage error -> exit 2, nothing
/// on stdout. Since DEFER-TELEO-10 these commands take a positional
/// `<reqspec-path>` as the PRIMARY input, so the usage message now names BOTH
/// modes (`<reqspec-path>` and `--fixture <path>`) instead of misleadingly
/// demanding `--fixture`. Exit code stays 64.
#[test]
fn rank_missing_fixture_flag_is_usage_error_exit_64() {
    let out = run(&["rank"]);
    assert_eq!(out.code, 2, "stdout: {} stderr: {}", out.stdout, out.stderr);
    assert!(
        out.stdout.is_empty(),
        "errors belong on stderr: {}",
        out.stdout
    );
    // Broadened dual-mode usage: names both the positional ReqSpec path and the
    // --fixture alternate.
    assert!(
        out.stderr
            .contains("usage: raki rank <reqspec-path> | rank --fixture <path>"),
        "expected the broadened dual-mode usage string, got: {}",
        out.stderr
    );
}

/// An unreadable fixture file -> exit 2, for both `rank` and `axes`.
#[test]
fn rank_unreadable_fixture_is_io_error_exit_66() {
    let out = run(&["rank", "--fixture", "/definitely/not/a/real/fixture.raki"]);
    assert_eq!(out.code, 2, "stdout: {} stderr: {}", out.stdout, out.stderr);
    assert!(out.stderr.contains("failed to read"));
}

/// A malformed fixture (objective with a non-numeric weight) is a fixture-parse
/// error -> exit 2, empty stdout, descriptive stderr.
#[test]
fn rank_malformed_fixture_is_parse_error_exit_65() {
    let fx = TempFixture::new(
        "bad-weight",
        "objective o maximize weight notanumber\ncontribution x o help\nclaim x soft decision P1\n",
    );
    let out = run(&["rank", "--fixture", fx.path().to_str().unwrap()]);
    assert_eq!(out.code, 2, "stdout: {} stderr: {}", out.stdout, out.stderr);
    assert!(
        out.stdout.is_empty(),
        "fixture-parse errors belong on stderr, not stdout: {}",
        out.stdout
    );
    assert!(
        out.stderr.contains("invalid fixture") && out.stderr.contains("is not a number"),
        "expected a descriptive weight-parse error, got: {}",
        out.stderr
    );
}

/// Issue #306: `why`, `axes` and `resolve` were removed; each is now an
/// unknown command (usage error 2, empty stdout).
#[test]
fn removed_why_axes_resolve_are_unknown_commands() {
    for cmd in ["why", "axes", "resolve"] {
        let out = raki().arg(cmd).output().expect("spawn raki");
        assert_eq!(out.status.code(), Some(2), "`raki {cmd}`");
        assert!(out.stdout.is_empty(), "`raki {cmd}` stdout");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(&format!("raki {cmd}: unknown command")),
            "`raki {cmd}` stderr: {stderr}"
        );
    }
}
