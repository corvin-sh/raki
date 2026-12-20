//! Process tests for the matching rule of `raki lineage attach --remove` (issue #99).
//!
//! `--symbol` is optional when file and lines pick one span of the invariant;
//! when they do not, or when `--symbol` names a symbol no span has, the
//! command exits 1, leaves the store as it was and names the stored
//! symbol(s) on stderr.
//!
//! Same style as `tests/lineage_followups.rs`: the compiled `raki` binary
//! (`env!("CARGO_BIN_EXE_raki")`), an RAII temp-dir guard, no external crates.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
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
        let path = std::env::temp_dir().join(format!("raki-detach-{tag}-{pid}-{nanos}-{seq}"));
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

/// A ported workspace with two promoted invariants, `REQ-INV-001` and
/// `REQ-INV-002`, both `proposed` and without lineage. Commands run with the
/// target directory as cwd, so `--file src/lib.rs` and the default store
/// (`./.hueraki/store`) resolve inside it.
struct Workspace {
    _tmp: TempDirGuard,
    target: PathBuf,
}

const FILE: &str = "src/lib.rs";

impl Workspace {
    fn new(tag: &str) -> Self {
        let tmp = TempDirGuard::new(tag);
        let upstream = tmp.path().join("upstream");
        let target = tmp.path().join("target");
        let body = "//! REQ-AUTH-001 — tokens must be validated before use\n\
                    pub fn validate_token(_t: &str) -> bool { true }\n\
                    pub fn publish_pending_version() {}\n\
                    pub fn other() {}\n";
        write_file(&upstream, FILE, body);
        write_file(&target, FILE, body);
        let ws = Workspace { _tmp: tmp, target };
        let up = upstream.to_string_lossy().into_owned();
        let tg = ws.target.to_string_lossy().into_owned();
        let r = ws.run(&["port", "--upstream", &up, "--target", &tg]);
        assert_eq!(r.code, 0, "port failed: {}", r.stderr);
        let cand = ws.first_candidate_id();
        ws.ok(&[
            "invariant",
            "promote",
            "--candidate",
            &cand,
            "--id",
            "REQ-INV-001",
        ]);
        ws.ok(&[
            "invariant",
            "promote",
            "--candidate",
            &cand,
            "--id",
            "REQ-INV-002",
        ]);
        ws
    }

    fn first_candidate_id(&self) -> String {
        let drafts = self.target.join(".hueraki/port/req-inv-drafts");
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
        assert!(!ids.is_empty(), "expected at least one candidate draft");
        ids.remove(0)
    }

    fn run(&self, args: &[&str]) -> Run {
        let output = Command::new(env!("CARGO_BIN_EXE_raki"))
            .args(args)
            .current_dir(&self.target)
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
        assert_eq!(
            r.code,
            0,
            "`raki {}` failed\nstdout: {}\nstderr: {}",
            args.join(" "),
            r.stdout,
            r.stderr
        );
        r
    }

    fn attach(&self, invariant: &str, lines: &str, symbol: Option<&str>) {
        let mut args = vec![
            "lineage",
            "attach",
            "--invariant",
            invariant,
            "--file",
            FILE,
            "--lines",
            lines,
            "--by",
            "alice@example.com",
            "--date",
            "2026-12-06",
        ];
        if let Some(sym) = symbol {
            args.extend(["--symbol", sym]);
        }
        self.ok(&args);
    }

    fn detach(&self, invariant: &str, lines: &str, symbol: Option<&str>) -> Run {
        let mut args = vec![
            "lineage",
            "attach",
            "--remove",
            "--invariant",
            invariant,
            "--file",
            FILE,
            "--lines",
            lines,
        ];
        if let Some(sym) = symbol {
            args.extend(["--symbol", sym]);
        }
        self.run(&args)
    }

    /// Every file of the store directory, by name: the bytes a failed detach
    /// must leave alone.
    fn store_bytes(&self) -> BTreeMap<String, Vec<u8>> {
        let dir = self.target.join(".hueraki/store");
        std::fs::read_dir(&dir)
            .expect("read store dir")
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| {
                (
                    e.file_name().to_string_lossy().into_owned(),
                    std::fs::read(e.path()).expect("read store file"),
                )
            })
            .collect()
    }

    /// The store as text, all files concatenated.
    fn store_text(&self) -> String {
        self.store_bytes()
            .values()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect()
    }

    /// `raki invariant list` row of one invariant.
    fn list_row(&self, invariant: &str) -> String {
        let r = self.ok(&["invariant", "list"]);
        r.stdout
            .lines()
            .find(|l| l.starts_with(invariant))
            .unwrap_or_else(|| panic!("no row for {invariant} in:\n{}", r.stdout))
            .to_string()
    }
}

#[test]
fn symbol_less_detach_removes_the_only_span_and_names_its_symbol() {
    let ws = Workspace::new("only");
    ws.attach("REQ-INV-002", "2-3", Some("publishPendingVersion"));
    assert!(ws.store_text().contains("publishPendingVersion"));
    assert!(ws.list_row("REQ-INV-002").contains("implemented"));

    let r = ws.detach("REQ-INV-002", "2-3", None);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(
        r.stdout
            .contains("removed span src/lib.rs:2-3 (symbol `publishPendingVersion`)"),
        "stdout: {}",
        r.stdout
    );
    // Last span of an implemented invariant: demoted, as before.
    assert!(
        r.stdout
            .contains("implemented → proposed (last span removed)"),
        "stdout: {}",
        r.stdout
    );
    assert!(!ws.store_text().contains("publishPendingVersion"));
    assert!(ws.list_row("REQ-INV-002").contains("proposed"));
}

#[test]
fn symbol_less_detach_is_refused_when_two_symbols_share_the_range() {
    let ws = Workspace::new("ambiguous");
    ws.attach("REQ-INV-002", "2-3", Some("alpha_sym"));
    ws.attach("REQ-INV-002", "2-3", Some("beta_sym"));
    let before = ws.store_bytes();

    let r = ws.detach("REQ-INV-002", "2-3", None);
    assert_eq!(r.code, 2, "stdout: {}", r.stdout);
    assert!(r.stdout.is_empty(), "stdout: {}", r.stdout);
    assert!(r.stderr.contains("`alpha_sym`"), "stderr: {}", r.stderr);
    assert!(r.stderr.contains("`beta_sym`"), "stderr: {}", r.stderr);
    assert!(r.stderr.contains("--symbol"), "stderr: {}", r.stderr);
    assert_eq!(
        ws.store_bytes(),
        before,
        "store changed on a refused detach"
    );

    // Naming one of them removes only that one.
    let r = ws.detach("REQ-INV-002", "2-3", Some("alpha_sym"));
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    let text = ws.store_text();
    assert!(!text.contains("alpha_sym"));
    assert!(text.contains("beta_sym"));
    assert!(!r.stdout.contains("last span removed"));
}

#[test]
fn wrong_symbol_is_refused_and_names_the_stored_symbol() {
    let ws = Workspace::new("wrong");
    ws.attach("REQ-INV-002", "2-3", Some("publishPendingVersion"));
    let before = ws.store_bytes();

    let r = ws.detach("REQ-INV-002", "2-3", Some("publishPending"));
    assert_eq!(r.code, 1, "stdout: {}", r.stdout);
    assert!(
        r.stderr.contains("a span with that file and lines exists"),
        "stderr: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("symbol `publishPendingVersion`"),
        "stderr: {}",
        r.stderr
    );
    assert_eq!(ws.store_bytes(), before);

    // A span stored without a symbol is reported as such.
    ws.attach("REQ-INV-002", "4-4", None);
    let before = ws.store_bytes();
    let r = ws.detach("REQ-INV-002", "4-4", Some("other"));
    assert_eq!(r.code, 1, "stdout: {}", r.stdout);
    assert!(r.stderr.contains("no symbol"), "stderr: {}", r.stderr);
    assert_eq!(ws.store_bytes(), before);

    // A range no span has keeps the old message, with or without --symbol.
    for symbol in [None, Some("publishPendingVersion")] {
        let r = ws.detach("REQ-INV-002", "1-1", symbol);
        assert_eq!(r.code, 1, "stdout: {}", r.stdout);
        assert!(
            r.stderr
                .contains("no lineage entry for `REQ-INV-002` matching src/lib.rs:1-1"),
            "stderr: {}",
            r.stderr
        );
        assert!(!r.stderr.contains("exists"), "stderr: {}", r.stderr);
    }
    assert_eq!(ws.store_bytes(), before);
}

#[test]
fn symbol_less_detach_prefers_the_span_stored_without_a_symbol() {
    let ws = Workspace::new("prefer-none");
    ws.attach("REQ-INV-002", "2-3", None);
    ws.attach("REQ-INV-002", "2-3", Some("alpha_sym"));
    ws.attach("REQ-INV-002", "2-3", Some("beta_sym"));

    let r = ws.detach("REQ-INV-002", "2-3", None);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(
        r.stdout.contains("removed span src/lib.rs:2-3\n"),
        "stdout: {}",
        r.stdout
    );
    let text = ws.store_text();
    assert!(text.contains("alpha_sym") && text.contains("beta_sym"));
    assert!(ws.list_row("REQ-INV-002").contains("implemented"));

    // The symbol-less span is gone, so the same call is now ambiguous.
    let r = ws.detach("REQ-INV-002", "2-3", None);
    assert_eq!(r.code, 2, "stdout: {}", r.stdout);
}

#[test]
fn a_span_of_another_invariant_is_neither_removed_nor_counted() {
    let ws = Workspace::new("other-invariant");
    ws.attach("REQ-INV-001", "2-3", Some("alpha_sym"));
    ws.attach("REQ-INV-002", "2-3", Some("beta_sym"));

    // `beta_sym` is the symbol of REQ-INV-002's span: it does not match for
    // REQ-INV-001, and the hint lists only REQ-INV-001's own span.
    let before = ws.store_bytes();
    let r = ws.detach("REQ-INV-001", "2-3", Some("beta_sym"));
    assert_eq!(r.code, 1, "stdout: {}", r.stdout);
    assert!(
        r.stderr.contains("symbol `alpha_sym`"),
        "stderr: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("a span with that file and lines exists"),
        "stderr: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("symbol `beta_sym`,"),
        "stderr: {}",
        r.stderr
    );
    assert_eq!(ws.store_bytes(), before);

    // Two spans share file and lines across invariants, but each invariant
    // has one: the symbol-less match is unique and removes only its own.
    let r = ws.detach("REQ-INV-002", "2-3", None);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(
        r.stdout.contains("(symbol `beta_sym`)"),
        "stdout: {}",
        r.stdout
    );
    let text = ws.store_text();
    assert!(text.contains("alpha_sym"));
    assert!(!text.contains("beta_sym"));
    assert!(ws.list_row("REQ-INV-001").contains("implemented"));
    assert!(ws.list_row("REQ-INV-002").contains("proposed"));

    // Nothing left for REQ-INV-002 at that range.
    let r = ws.detach("REQ-INV-002", "2-3", None);
    assert_eq!(r.code, 1, "stdout: {}", r.stdout);
    assert!(
        r.stderr
            .contains("no lineage entry for `REQ-INV-002` matching src/lib.rs:2-3"),
        "stderr: {}",
        r.stderr
    );
    assert!(ws.store_text().contains("alpha_sym"));
}

// ---------------------------------------------------------------------------
// claim_lineage_attach_remove_symbol_needs_value (issue #104)
// ---------------------------------------------------------------------------

/// `claim_lineage_attach_remove_symbol_needs_value`, the command of issue #104: a
/// `--symbol` that is the last argument is a usage error (exit 2), raised
/// while the arguments are parsed, so the store that does not exist is never
/// opened (that would be exit 1).
#[test]
fn claim_lineage_attach_remove_symbol_needs_value_holds_without_a_store() {
    let tmp = TempDirGuard::new("symbol-no-value");
    let missing_store = tmp.path().join("nonexistent").join("s");
    let store = missing_store.to_string_lossy().into_owned();
    let with_lines: &[&str] = &["--lines", "1-2"];
    let without_lines: &[&str] = &[];
    for lines in [with_lines, without_lines] {
        let mut args = vec![
            "lineage",
            "attach",
            "--remove",
            "--invariant",
            "X",
            "--file",
            "a.rs",
        ];
        args.extend_from_slice(lines);
        args.extend(["--store", &store, "--symbol"]);
        let output = Command::new(env!("CARGO_BIN_EXE_raki"))
            .args(&args)
            .current_dir(tmp.path())
            .output()
            .expect("spawn raki");
        let stderr = String::from_utf8(output.stderr).expect("stderr utf8");
        assert_eq!(
            output.status.code(),
            Some(2),
            "`raki {}`\nstderr: {stderr}",
            args.join(" ")
        );
        assert!(output.stdout.is_empty(), "stdout is not empty");
        assert!(
            stderr.contains("raki lineage attach --remove: --symbol needs a value"),
            "stderr: {stderr}"
        );
        assert!(
            stderr.contains("usage: raki lineage attach --remove"),
            "stderr: {stderr}"
        );
        assert!(!missing_store.exists(), "the store directory was created");
    }
}

/// `claim_lineage_attach_remove_symbol_needs_value` against a real store: the
/// invariant has one span at the file and lines, stored with a symbol. A
/// trailing `--symbol` used to be read as "no `--symbol`", which removed that
/// span and demoted the invariant. It exits 2 and leaves the store as it
/// was, for a known and for an unknown invariant, with and without
/// `--lines`.
#[test]
fn claim_lineage_attach_remove_symbol_needs_value_leaves_the_store_unchanged() {
    let ws = Workspace::new("symbol-no-value-store");
    ws.attach("REQ-INV-002", "2-3", Some("publishPendingVersion"));
    assert!(ws.list_row("REQ-INV-002").contains("implemented"));
    let before = ws.store_bytes();

    let calls: [&[&str]; 4] = [
        &[
            "--invariant",
            "REQ-INV-002",
            "--file",
            FILE,
            "--lines",
            "2-3",
        ],
        &["--invariant", "REQ-INV-002", "--file", FILE],
        &[
            "--invariant",
            "REQ-INV-999",
            "--file",
            FILE,
            "--lines",
            "2-3",
        ],
        &[
            "--invariant",
            "REQ-INV-002",
            "--file",
            FILE,
            "--lines",
            "2-3",
            "--store",
            ".hueraki/store",
        ],
    ];
    for call in calls {
        let mut args = vec!["lineage", "attach", "--remove"];
        args.extend_from_slice(call);
        args.push("--symbol");
        let r = ws.run(&args);
        assert_eq!(
            r.code,
            2,
            "`raki {}`\nstdout: {}\nstderr: {}",
            args.join(" "),
            r.stdout,
            r.stderr
        );
        assert!(r.stdout.is_empty(), "stdout: {}", r.stdout);
        assert!(
            r.stderr
                .contains("raki lineage attach --remove: --symbol needs a value"),
            "stderr: {}",
            r.stderr
        );
        assert_eq!(
            ws.store_bytes(),
            before,
            "store changed on `raki {}`",
            args.join(" ")
        );
    }
    assert!(ws.store_text().contains("publishPendingVersion"));
    assert!(ws.list_row("REQ-INV-002").contains("implemented"));

    // A `--symbol` with a value, and no `--symbol` at all, work as before.
    let r = ws.detach("REQ-INV-002", "2-3", Some("publishPendingVersion"));
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    ws.attach("REQ-INV-002", "2-3", Some("publishPendingVersion"));
    let r = ws.detach("REQ-INV-002", "2-3", None);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(ws.list_row("REQ-INV-002").contains("proposed"));
}

// ---------------------------------------------------------------------------
// Issue #317: the former detach subcommand is gone; `--remove` with
// `--replace` is a usage error.
// ---------------------------------------------------------------------------

#[test]
fn the_old_detach_subcommand_is_not_dispatched() {
    let ws = Workspace::new("old-name");
    ws.attach("REQ-INV-002", "2-3", Some("publishPendingVersion"));
    let before = ws.store_bytes();
    let old = ["de", "tach"].concat();
    let r = ws.run(&[
        "lineage",
        &old,
        "--invariant",
        "REQ-INV-002",
        "--file",
        FILE,
        "--lines",
        "2-3",
    ]);
    assert_ne!(r.code, 0, "stdout: {}", r.stdout);
    assert_eq!(ws.store_bytes(), before, "the old name wrote to the store");
}

#[test]
fn remove_with_replace_is_a_usage_error() {
    let ws = Workspace::new("remove-replace");
    ws.attach("REQ-INV-002", "2-3", Some("publishPendingVersion"));
    let before = ws.store_bytes();
    let r = ws.run(&[
        "lineage",
        "attach",
        "--remove",
        "--replace",
        "--invariant",
        "REQ-INV-002",
        "--file",
        FILE,
        "--lines",
        "2-3",
    ]);
    assert_eq!(r.code, 2, "stderr: {}", r.stderr);
    assert!(r.stdout.is_empty(), "stdout: {}", r.stdout);
    assert_eq!(ws.store_bytes(), before);
}
