//! Process tests for `raki lineage attach --replace` and for multi-span
//! invariants (issue #102, ADR-0010).
//!
//! `--replace --lines A-B` looks at the line-range spans of `--invariant` in
//! `--file`: with none the span is appended, with one the new span is stored
//! in its place, with two or more the command exits 1 and leaves the store as
//! it was. Spans of another invariant, spans in another file and
//! symbol-anchored spans are neither removed nor counted. Without `--replace`
//! every attach with a new range appends, so one invariant (and one claim)
//! may carry several spans.
//!
//! Same style as `tests/lineage_attach_remove.rs`: the compiled `raki` binary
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
        let path =
            std::env::temp_dir().join(format!("raki-attach-replace-{tag}-{pid}-{nanos}-{seq}"));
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
const OTHER_FILE: &str = "src/other.rs";
const CLAIM_A: &str = "claim_checkout_red_center_cta";
const CLAIM_B: &str = "claim_brand_primary_cta_color";

/// The example spec of the repository: it declares `CLAIM_A` and `CLAIM_B`.
fn spec_path() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/examples/checkout.reqspec")
        .canonicalize()
        .expect("example spec")
        .to_string_lossy()
        .into_owned()
}

impl Workspace {
    fn new(tag: &str) -> Self {
        let tmp = TempDirGuard::new(tag);
        let upstream = tmp.path().join("upstream");
        let target = tmp.path().join("target");
        // Twelve lines; `guard` is defined once, on lines 9-11.
        let body = "//! REQ-AUTH-001 — tokens must be validated before use\n\
                    pub fn validate_token(_t: &str) -> bool { true }\n\
                    pub fn one() {}\n\
                    pub fn two() {}\n\
                    pub fn three() {}\n\
                    pub fn four() {}\n\
                    pub fn five() {}\n\
                    pub fn six() {}\n\
                    pub fn guard() -> bool {\n\
                    \x20   true\n\
                    }\n\
                    pub fn last() {}\n";
        write_file(&upstream, FILE, body);
        write_file(&target, FILE, body);
        write_file(&target, OTHER_FILE, body);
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

    /// `raki lineage attach --invariant .. --file .. --by .. --date ..` plus
    /// `extra` (`--lines`, `--symbol`, `--replace`, `--claim`, ...).
    fn attach(&self, invariant: &str, file: &str, extra: &[&str]) -> Run {
        let mut args = vec![
            "lineage",
            "attach",
            "--invariant",
            invariant,
            "--file",
            file,
            "--by",
            "alice@example.com",
            "--date",
            "2026-12-06",
        ];
        args.extend_from_slice(extra);
        self.run(&args)
    }

    fn attach_ok(&self, invariant: &str, file: &str, extra: &[&str]) -> Run {
        let r = self.attach(invariant, file, extra);
        assert_eq!(
            r.code, 0,
            "attach {invariant} {file} {extra:?} failed\nstdout: {}\nstderr: {}",
            r.stdout, r.stderr
        );
        r
    }

    /// Every file of the store directory, by name: the bytes a refused
    /// attach must leave alone.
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

    /// The stored lineage blocks of one invariant, as text.
    fn lineage_blocks(&self, invariant: &str) -> Vec<String> {
        let marker = format!("invariant-id: {invariant}\n");
        self.store_text()
            .split("\n\n")
            .filter(|block| {
                block.contains("type: lineage") && format!("{block}\n").contains(&marker)
            })
            .map(str::to_string)
            .collect()
    }

    /// Whether the store holds the line-range `a-b` of `file` for `invariant`.
    fn has_span(&self, invariant: &str, file: &str, a: u32, b: u32) -> bool {
        let wanted = format!("file: {file}\nline-start: {a}\nline-end: {b}\n");
        self.lineage_blocks(invariant)
            .iter()
            .any(|block| format!("{block}\n").contains(&wanted))
    }

    /// The stored block of the span `a-b` of `file` for `invariant`.
    fn span_block(&self, invariant: &str, file: &str, a: u32, b: u32) -> String {
        let wanted = format!("file: {file}\nline-start: {a}\nline-end: {b}\n");
        self.lineage_blocks(invariant)
            .into_iter()
            .find(|block| format!("{block}\n").contains(&wanted))
            .unwrap_or_else(|| panic!("no span {file}:{a}-{b} of {invariant}"))
    }

    /// `raki lineage --invariant ID` stdout.
    fn lineage_of(&self, invariant: &str) -> String {
        self.ok(&["lineage", "--invariant", invariant]).stdout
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
fn replace_swaps_the_one_span_of_the_file_in_one_step() {
    let ws = Workspace::new("one");
    ws.attach_ok("REQ-INV-001", FILE, &["--lines", "2-3"]);
    ws.attach_ok("REQ-INV-001", OTHER_FILE, &["--lines", "2-3"]);
    assert!(ws.list_row("REQ-INV-001").contains("lineage=2"));

    let r = ws.attach_ok("REQ-INV-001", FILE, &["--lines", "5-6", "--replace"]);
    assert!(
        r.stdout.contains(
            "raki lineage attach: REQ-INV-001 — replaced span src/lib.rs:2-3 with src/lib.rs:5-6\n"
        ),
        "stdout: {}",
        r.stdout
    );
    assert!(!r.stdout.contains("appended span"), "stdout: {}", r.stdout);
    assert!(!r.stdout.contains("refreshed span"), "stdout: {}", r.stdout);
    // Already implemented: no status line, and it stays implemented.
    assert!(!r.stdout.contains("→"), "stdout: {}", r.stdout);

    let row = ws.list_row("REQ-INV-001");
    assert!(row.contains("implemented"), "{row}");
    assert!(row.contains("lineage=2"), "same number of spans: {row}");
    assert!(ws.has_span("REQ-INV-001", FILE, 5, 6));
    assert!(!ws.has_span("REQ-INV-001", FILE, 2, 3), "old range stored");
    // The span of the other file is never touched.
    assert!(ws.has_span("REQ-INV-001", OTHER_FILE, 2, 3));

    let listed = ws.lineage_of("REQ-INV-001");
    assert!(listed.contains("matches=2"), "{listed}");
    assert!(listed.contains("src/lib.rs:5-6"), "{listed}");
    assert!(!listed.contains("src/lib.rs:2-3"), "{listed}");
    assert!(listed.contains("src/other.rs:2-3"), "{listed}");
}

#[test]
fn replace_takes_evidence_and_symbol_label_from_the_new_attach() {
    let ws = Workspace::new("fields");
    ws.attach_ok(
        "REQ-INV-001",
        FILE,
        &[
            "--lines",
            "2-3",
            "--symbol",
            "old_sym",
            "--evidence",
            "old evidence",
        ],
    );
    let old_digest = ws
        .span_block("REQ-INV-001", FILE, 2, 3)
        .lines()
        .find(|l| l.starts_with("evidence-digest: "))
        .expect("digest of the old span")
        .to_string();

    let r = ws.run(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        FILE,
        "--lines",
        "9-11",
        "--symbol",
        "new_sym",
        "--evidence",
        "new evidence",
        "--by",
        "bob@example.com",
        "--date",
        "2026-12-07",
        "--replace",
    ]);
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    assert!(
        r.stdout
            .contains("replaced span src/lib.rs:2-3 with src/lib.rs:9-11"),
        "stdout: {}",
        r.stdout
    );
    assert_eq!(ws.lineage_blocks("REQ-INV-001").len(), 1);
    let block = ws.span_block("REQ-INV-001", FILE, 9, 11);
    assert!(block.contains("symbol: new_sym"), "{block}");
    assert!(block.contains("evidence: new evidence"), "{block}");
    assert!(block.contains("attributed-by: bob@example.com"), "{block}");
    assert!(block.contains("date: 2026-12-07"), "{block}");
    assert!(block.contains("evidence-digest: "), "{block}");
    assert!(!block.contains(&old_digest), "{block}");
    let text = ws.store_text();
    assert!(!text.contains("old_sym"), "{text}");
    assert!(!text.contains("old evidence"), "{text}");

    // Same lines, another symbol label: a different span key, so the one
    // span is replaced, not joined by a second one.
    let r = ws.attach_ok(
        "REQ-INV-001",
        FILE,
        &["--lines", "9-11", "--symbol", "guard", "--replace"],
    );
    assert!(
        r.stdout
            .contains("replaced span src/lib.rs:9-11 with src/lib.rs:9-11"),
        "stdout: {}",
        r.stdout
    );
    assert_eq!(ws.lineage_blocks("REQ-INV-001").len(), 1);
    assert!(!ws.store_text().contains("new_sym"));
}

#[test]
fn replace_appends_when_the_file_has_no_span() {
    let ws = Workspace::new("none");
    // No span at all: appended, and proposed becomes implemented, exactly
    // as without --replace.
    let r = ws.attach_ok("REQ-INV-001", FILE, &["--lines", "2-3", "--replace"]);
    assert!(
        r.stdout
            .contains("raki lineage attach: REQ-INV-001 — appended span src/lib.rs:2-3\n"),
        "stdout: {}",
        r.stdout
    );
    assert!(
        r.stdout
            .contains("raki lineage attach: REQ-INV-001: proposed → implemented"),
        "stdout: {}",
        r.stdout
    );
    assert!(!r.stdout.contains("replaced span"), "stdout: {}", r.stdout);

    // A span in another file does not count and is not touched.
    let r = ws.attach_ok("REQ-INV-001", OTHER_FILE, &["--lines", "5-6", "--replace"]);
    assert!(
        r.stdout.contains("appended span src/other.rs:5-6"),
        "stdout: {}",
        r.stdout
    );
    assert!(ws.has_span("REQ-INV-001", FILE, 2, 3));
    assert!(ws.has_span("REQ-INV-001", OTHER_FILE, 5, 6));
    assert!(ws.list_row("REQ-INV-001").contains("lineage=2"));

    // The same range again is a refresh in place, with or without --replace.
    for extra in [
        &["--lines", "2-3", "--replace"][..],
        &["--lines", "2-3"][..],
    ] {
        let r = ws.attach_ok("REQ-INV-001", FILE, extra);
        assert!(
            r.stdout.contains(
                "raki lineage attach: REQ-INV-001 — refreshed span in place src/lib.rs:2-3\n"
            ),
            "stdout: {}",
            r.stdout
        );
    }
    assert!(ws.list_row("REQ-INV-001").contains("lineage=2"));
}

#[test]
fn replace_flips_a_deferred_invariant_when_it_appends() {
    let ws = Workspace::new("deferred");
    ws.ok(&[
        "invariant",
        "defer",
        "--id",
        "REQ-INV-001",
        "--trigger",
        "issue #14",
        "--by",
        "alice@example.com",
    ]);
    assert!(ws.list_row("REQ-INV-001").contains("deferred"));
    let r = ws.attach_ok("REQ-INV-001", FILE, &["--lines", "2-3", "--replace"]);
    assert!(
        r.stdout.contains("appended span src/lib.rs:2-3"),
        "stdout: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("REQ-INV-001: deferred → implemented"),
        "stdout: {}",
        r.stdout
    );
    assert!(ws.list_row("REQ-INV-001").contains("implemented"));
}

#[test]
fn replace_is_refused_with_two_or_more_spans_and_leaves_the_store_alone() {
    let ws = Workspace::new("many");
    ws.attach_ok("REQ-INV-001", FILE, &["--lines", "2-3"]);
    ws.attach_ok("REQ-INV-001", FILE, &["--lines", "5-6", "--symbol", "five"]);
    let before = ws.store_bytes();

    // A new range, and also the range of one of the stored spans: with two
    // spans in the file --replace never picks one.
    for lines in ["9-11", "2-3"] {
        let r = ws.attach("REQ-INV-001", FILE, &["--lines", lines, "--replace"]);
        assert_eq!(r.code, 2, "stdout: {}", r.stdout);
        assert!(r.stdout.is_empty(), "stdout: {}", r.stdout);
        assert!(r.stderr.contains("--replace"), "stderr: {}", r.stderr);
        assert!(r.stderr.contains("src/lib.rs:2-3"), "stderr: {}", r.stderr);
        assert!(
            r.stderr.contains("src/lib.rs:5-6 symbol `five`"),
            "stderr: {}",
            r.stderr
        );
        assert!(
            r.stderr.contains("raki lineage attach --remove"),
            "stderr: {}",
            r.stderr
        );
        assert!(
            r.stderr.contains("without --replace"),
            "stderr: {}",
            r.stderr
        );
        assert_eq!(
            ws.store_bytes(),
            before,
            "store changed on a refused attach"
        );
    }

    // The two ways out the hint names: append without --replace ...
    let r = ws.attach_ok("REQ-INV-001", FILE, &["--lines", "9-11"]);
    assert!(
        r.stdout.contains("appended span src/lib.rs:9-11"),
        "stdout: {}",
        r.stdout
    );
    // ... or detach down to one span, then replace it.
    ws.ok(&[
        "lineage",
        "attach",
        "--remove",
        "--invariant",
        "REQ-INV-001",
        "--file",
        FILE,
        "--lines",
        "2-3",
    ]);
    ws.ok(&[
        "lineage",
        "attach",
        "--remove",
        "--invariant",
        "REQ-INV-001",
        "--file",
        FILE,
        "--lines",
        "5-6",
    ]);
    let r = ws.attach_ok("REQ-INV-001", FILE, &["--lines", "7-8", "--replace"]);
    assert!(
        r.stdout
            .contains("replaced span src/lib.rs:9-11 with src/lib.rs:7-8"),
        "stdout: {}",
        r.stdout
    );
}

#[test]
fn replace_never_touches_another_invariant_or_a_symbol_anchored_span() {
    let ws = Workspace::new("scope");
    // In the same file: a span of another invariant, and a symbol-anchored
    // span of the same invariant.
    ws.attach_ok("REQ-INV-002", FILE, &["--lines", "2-3"]);
    let r = ws.attach_ok("REQ-INV-001", FILE, &["--symbol", "guard"]);
    assert!(
        r.stdout
            .contains("appended span src/lib.rs:9-11 (anchored on symbol `guard`)"),
        "stdout: {}",
        r.stdout
    );

    // Neither is counted: REQ-INV-001 has no line-range span in the file,
    // so the span is appended.
    let r = ws.attach_ok("REQ-INV-001", FILE, &["--lines", "5-6", "--replace"]);
    assert!(
        r.stdout.contains("appended span src/lib.rs:5-6"),
        "stdout: {}",
        r.stdout
    );
    assert!(!r.stdout.contains("replaced span"), "stdout: {}", r.stdout);

    // With one line-range span, only that one is replaced.
    let r = ws.attach_ok("REQ-INV-001", FILE, &["--lines", "7-8", "--replace"]);
    assert!(
        r.stdout
            .contains("replaced span src/lib.rs:5-6 with src/lib.rs:7-8"),
        "stdout: {}",
        r.stdout
    );
    let own = ws.lineage_blocks("REQ-INV-001");
    assert_eq!(own.len(), 2, "{own:?}");
    assert!(ws.has_span("REQ-INV-001", FILE, 7, 8));
    assert!(!ws.has_span("REQ-INV-001", FILE, 5, 6));
    let anchored = ws.span_block("REQ-INV-001", FILE, 9, 11);
    assert!(anchored.contains("symbol: guard"), "{anchored}");
    assert!(anchored.contains("anchor: symbol"), "{anchored}");
    // The other invariant keeps its span.
    assert_eq!(ws.lineage_blocks("REQ-INV-002").len(), 1);
    assert!(ws.has_span("REQ-INV-002", FILE, 2, 3));
    assert!(ws.list_row("REQ-INV-002").contains("implemented"));

    // A line-range span on the very lines of the symbol-anchored one still
    // replaces only the line-range span.
    let r = ws.attach_ok(
        "REQ-INV-001",
        FILE,
        &["--lines", "9-11", "--symbol", "guard", "--replace"],
    );
    assert!(
        r.stdout
            .contains("replaced span src/lib.rs:7-8 with src/lib.rs:9-11"),
        "stdout: {}",
        r.stdout
    );
    let own = ws.lineage_blocks("REQ-INV-001");
    assert_eq!(own.len(), 2, "{own:?}");
    assert_eq!(
        own.iter().filter(|b| b.contains("anchor: symbol")).count(),
        1,
        "{own:?}"
    );
}

#[test]
fn replace_without_lines_is_a_usage_error() {
    let ws = Workspace::new("usage");
    ws.attach_ok("REQ-INV-001", FILE, &["--symbol", "guard"]);
    ws.attach_ok("REQ-INV-001", FILE, &["--lines", "2-3"]);
    let before = ws.store_bytes();

    let r = ws.attach("REQ-INV-001", FILE, &["--symbol", "guard", "--replace"]);
    assert_eq!(r.code, 2, "stdout: {}", r.stdout);
    assert!(r.stdout.is_empty(), "stdout: {}", r.stdout);
    assert!(
        r.stderr
            .lines()
            .next()
            .is_some_and(|l| l.starts_with("raki lineage attach:") && l.contains("--replace")),
        "stderr: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("usage: raki lineage attach"),
        "stderr: {}",
        r.stderr
    );
    // Issue #285 (V4-053): the usage text names the exit code the run has,
    // and no code of the old table (issue #321).
    assert!(!r.stderr.contains("exit 64"), "stderr: {}", r.stderr);
    assert!(
        r.stderr
            .contains("without --lines is a usage error, exit 2"),
        "stderr: {}",
        r.stderr
    );
    assert_eq!(ws.store_bytes(), before);

    // `--replace` takes no value: the flag after it is still read.
    let r = ws.attach_ok("REQ-INV-001", FILE, &["--replace", "--lines", "5-6"]);
    assert!(
        r.stdout
            .contains("replaced span src/lib.rs:2-3 with src/lib.rs:5-6"),
        "stdout: {}",
        r.stdout
    );
}

#[test]
fn replace_keeps_the_claim_link_unless_a_claim_is_given() {
    let ws = Workspace::new("claim");
    let spec = spec_path();
    ws.attach_ok(
        "REQ-INV-001",
        FILE,
        &["--lines", "2-3", "--claim", CLAIM_A, "--spec", &spec],
    );
    assert!(ws
        .span_block("REQ-INV-001", FILE, 2, 3)
        .contains(&format!("claim: {CLAIM_A}")));

    // No --claim: the link of the replaced span is kept.
    let r = ws.attach_ok("REQ-INV-001", FILE, &["--lines", "5-6", "--replace"]);
    assert!(r.stdout.contains("replaced span"), "stdout: {}", r.stdout);
    let block = ws.span_block("REQ-INV-001", FILE, 5, 6);
    assert!(block.contains(&format!("claim: {CLAIM_A}")), "{block}");

    // --claim: the new span takes the new claim.
    let r = ws.attach_ok(
        "REQ-INV-001",
        FILE,
        &[
            "--lines",
            "7-8",
            "--replace",
            "--claim",
            CLAIM_B,
            "--spec",
            &spec,
        ],
    );
    assert!(r.stdout.contains("replaced span"), "stdout: {}", r.stdout);
    let block = ws.span_block("REQ-INV-001", FILE, 7, 8);
    assert!(block.contains(&format!("claim: {CLAIM_B}")), "{block}");
    assert!(!block.contains(CLAIM_A), "{block}");
    assert_eq!(ws.lineage_blocks("REQ-INV-001").len(), 1);

    // A span that had no claim stays without one.
    ws.attach_ok("REQ-INV-002", FILE, &["--lines", "2-3"]);
    ws.attach_ok("REQ-INV-002", FILE, &["--lines", "5-6", "--replace"]);
    let block = ws.span_block("REQ-INV-002", FILE, 5, 6);
    assert!(!block.contains("claim: "), "{block}");
}

#[test]
fn every_refusal_of_attach_still_wins_and_keeps_the_old_span() {
    let ws = Workspace::new("refusals");
    let spec = spec_path();
    ws.attach_ok("REQ-INV-001", FILE, &["--lines", "2-3"]);
    let before = ws.store_bytes();
    let replace = ["--lines", "5-6", "--replace"];

    // Unknown invariant.
    let r = ws.attach("REQ-INV-404", FILE, &replace);
    assert_eq!(r.code, 1, "stdout: {}", r.stdout);
    assert!(
        r.stderr.contains("unknown invariant `REQ-INV-404`"),
        "stderr: {}",
        r.stderr
    );
    assert_eq!(ws.store_bytes(), before);

    // --title on an invariant that is not deferred.
    let mut args = replace.to_vec();
    args.extend(["--title", "A new title"]);
    let r = ws.attach("REQ-INV-001", FILE, &args);
    assert_eq!(r.code, 2, "stdout: {}", r.stdout);
    assert!(r.stderr.contains("--title"), "stderr: {}", r.stderr);
    assert_eq!(ws.store_bytes(), before);

    // Unknown --claim.
    let mut args = replace.to_vec();
    args.extend(["--claim", "claim_nope", "--spec", &spec]);
    let r = ws.attach("REQ-INV-001", FILE, &args);
    assert_eq!(r.code, 1, "stdout: {}", r.stdout);
    assert!(
        r.stderr.contains("unknown claim `claim_nope`"),
        "stderr: {}",
        r.stderr
    );
    assert_eq!(ws.store_bytes(), before);

    // An `invalid` invariant (set by hand: no command writes that status).
    let store_file = ws.target.join(".hueraki/store/store.txt");
    let text = std::fs::read_to_string(&store_file).expect("read store");
    let invalid: String = text
        .split("\n\n")
        .map(|block| {
            if block.contains("type: invariant") && block.contains("id: REQ-INV-001") {
                block.replace("status: implemented", "status: invalid")
            } else {
                block.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    assert_ne!(invalid, text, "the status line was not rewritten");
    std::fs::write(&store_file, invalid).expect("write store");
    assert!(ws.list_row("REQ-INV-001").contains("invalid"));
    let before = ws.store_bytes();
    let r = ws.attach("REQ-INV-001", FILE, &replace);
    assert_eq!(r.code, 2, "stdout: {}", r.stdout);
    assert!(
        r.stderr
            .contains("cannot attach to `invalid` invariant `REQ-INV-001`"),
        "stderr: {}",
        r.stderr
    );
    assert_eq!(ws.store_bytes(), before);
    assert!(ws.has_span("REQ-INV-001", FILE, 2, 3), "old span removed");
}

#[test]
fn one_invariant_and_one_claim_carry_several_spans() {
    let ws = Workspace::new("multi");
    let spec = spec_path();
    let claim = ["--claim", CLAIM_A, "--spec", spec.as_str()];
    for (file, lines) in [(FILE, "2-3"), (FILE, "9-11"), (OTHER_FILE, "5-6")] {
        let mut extra = vec!["--lines", lines];
        extra.extend(claim);
        let r = ws.attach_ok("REQ-INV-001", file, &extra);
        assert!(
            r.stdout.contains(&format!("appended span {file}:{lines}")),
            "stdout: {}",
            r.stdout
        );
    }

    let row = ws.list_row("REQ-INV-001");
    assert!(
        row.contains("implemented") && row.contains("lineage=3"),
        "{row}"
    );
    for (file, a, b) in [(FILE, 2, 3), (FILE, 9, 11), (OTHER_FILE, 5, 6)] {
        let block = ws.span_block("REQ-INV-001", file, a, b);
        assert!(block.contains(&format!("claim: {CLAIM_A}")), "{block}");
    }

    let listed = ws.lineage_of("REQ-INV-001");
    assert!(
        listed.contains("invariant=REQ-INV-001 matches=3"),
        "{listed}"
    );
    for span in ["src/lib.rs:2-3", "src/lib.rs:9-11", "src/other.rs:5-6"] {
        assert!(
            listed.contains(&format!("REQ-INV-001 {span} ")),
            "{span} missing in:\n{listed}"
        );
    }

    // Every span is checked on its own; all three are fresh. (The exit code
    // is 1 only because REQ-INV-002 of the workspace has no span.)
    let r = ws.run(&["check", "--coverage", "--format", "json"]);
    assert!(
        r.stdout
            .contains(r#"{"id":"REQ-INV-001","status":"ok","reason":"covered""#),
        "stdout: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains(r#""span_states":{"ok":3,"changed":0"#),
        "stdout: {}",
        r.stdout
    );
}
