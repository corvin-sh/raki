//! Process tests of current `raki lineage attach` / `detach` behaviour that
//! the declared claims of ADR-0009 and ADR-0010 state and no other test
//! showed (self-reversal step 6, batch 5, issue #237). No product code was
//! changed for them: each test pins what the binary already does.
//!
//! * a symbol-anchored span is detached also when its symbol no longer
//!   resolves;
//! * the symbol lookup reads a file of 8 MiB and refuses a larger one, and
//!   takes content that is not UTF-8;
//! * a stored symbol-anchored span whose file lies outside the allowed roots
//!   is `broken` with the reason of a missing file: the file is not read;
//! * `--replace` with no candidate, or with the one span of the same key,
//!   writes the bytes of a plain attach;
//! * a span with an unknown `anchor` value is never replaced;
//! * an invariant carries many spans and is `ok` under `--strict` only when
//!   each of them is;
//! * the stdout lines and the stored block of a plain line-range attach.
//!
//! Same style as `tests/lineage_symbol_anchor.rs`: zero external test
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
        let path =
            std::env::temp_dir().join(format!("raki-lineage-declared-{tag}-{pid}-{nanos}-{seq}"));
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

fn write_bytes(root: &Path, rel: &str, content: &[u8]) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir for write_bytes");
    }
    std::fs::write(&path, content).expect("write_bytes");
}

fn write_file(root: &Path, rel: &str, content: &str) {
    write_bytes(root, rel, content.as_bytes());
}

fn store_txt(ws: &Path) -> PathBuf {
    ws.join(".hueraki/store/store.txt")
}

fn read_store(ws: &Path) -> String {
    std::fs::read_to_string(store_txt(ws)).expect("read store.txt")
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
/// line 5 is not part of the definition), `sign` on 13-15.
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

const BY: &str = "al@example.com";
const DATE: &str = "2026-12-13";
const CLOSURE_JSON: [&str; 5] = ["check", "--coverage", "--strict", "--format", "json"];

/// A workspace `<tmp>/<name>` with the spec, `src/approval.rs` ([`SOURCE`])
/// and one proposed invariant `REQ-INV-001`.
fn workspace_named(tmp: &TempDirGuard, name: &str) -> PathBuf {
    let ws = tmp.path().join(name);
    write_file(&ws, "src/approval.rs", SOURCE);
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
    ws
}

fn workspace(tmp: &TempDirGuard) -> PathBuf {
    workspace_named(tmp, "ws")
}

/// `raki lineage attach --invariant REQ-INV-001 --file <file> <extra>` with
/// a fixed attribution and date, so two runs write the same bytes.
fn attach(ws: &Path, file: &str, extra: &[&str]) -> Run {
    let mut args = vec![
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        file,
        "--by",
        BY,
        "--date",
        DATE,
    ];
    args.extend_from_slice(extra);
    run_in(ws, &args)
}

fn attach_ok(ws: &Path, file: &str, extra: &[&str]) -> Run {
    let r = attach(ws, file, extra);
    assert_eq!(r.code, 0, "attach {file} {extra:?}: {}", r.stderr);
    r
}

/// The lineage blocks of the store, in the order they are stored.
fn lineage_blocks(store: &str) -> Vec<String> {
    store
        .split("\n\n")
        .map(|block| block.trim_end_matches('\n'))
        .filter(|block| block.starts_with("type: lineage"))
        .map(str::to_owned)
        .collect()
}

/// `file:line-start-line-end` of every lineage block, in stored order.
fn stored_spans(store: &str) -> Vec<String> {
    let field = |block: &str, key: &str| -> String {
        let prefix = format!("{key}: ");
        block
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .unwrap_or_else(|| panic!("no `{key}` in block:\n{block}"))
            .to_owned()
    };
    lineage_blocks(store)
        .iter()
        .map(|block| {
            format!(
                "{}:{}-{}",
                field(block, "file"),
                field(block, "line-start"),
                field(block, "line-end")
            )
        })
        .collect()
}

/// The value of the first `"reason":"..."` in a closure JSON line.
fn reason_of(json: &str) -> &str {
    let marker = "\"reason\":\"";
    let start = json
        .find(marker)
        .unwrap_or_else(|| panic!("no reason in: {json}"))
        + marker.len();
    let len = json[start..]
        .find('"')
        .unwrap_or_else(|| panic!("unterminated reason in: {json}"));
    &json[start..start + len]
}

/// FNV-1a 64 over `bytes`, as 16 lowercase hex digits: the evidence digest
/// of a span that holds those bytes.
fn fnv1a64_hex(bytes: &[u8]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

// ---------------------------------------------------------------------------
// ADR-0009 §4: detach of a symbol that no longer resolves
// ---------------------------------------------------------------------------

/// `detach --symbol` without `--lines` removes the symbol-anchored span when
/// the symbol was renamed, and when the file is gone; the last span removed
/// makes the invariant `proposed`.
#[test]
fn symbol_detach_removes_the_span_of_a_symbol_that_no_longer_resolves() {
    for tag in ["renamed", "no-file"] {
        let tmp = TempDirGuard::new(tag);
        let ws = workspace(&tmp);
        attach_ok(&ws, "src/approval.rs", &["--symbol", "may_approve"]);
        assert_eq!(stored_spans(&read_store(&ws)), ["src/approval.rs:6-11"]);

        if tag == "renamed" {
            write_file(
                &ws,
                "src/approval.rs",
                &SOURCE.replace("pub fn may_approve(", "pub fn can_approve("),
            );
        } else {
            std::fs::remove_file(ws.join("src/approval.rs")).expect("remove");
        }
        // The span is broken now: the symbol has no definition to find.
        let r = run_in(&ws, &CLOSURE_JSON);
        assert_eq!(r.code, 1, "{tag}: {} {}", r.stdout, r.stderr);
        assert!(
            r.stdout.contains(r#""state":"broken""#),
            "{tag}: {}",
            r.stdout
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
                "--symbol",
                "may_approve",
            ],
        );
        assert_eq!(r.code, 0, "{tag}: {} {}", r.stdout, r.stderr);
        assert_eq!(
            r.stdout,
            "raki lineage attach --remove: REQ-INV-001 — removed span src/approval.rs \
             (anchored on symbol `may_approve`)\n\
             raki lineage attach --remove: REQ-INV-001: implemented → proposed (last span removed)\n",
            "{tag}"
        );
        let store = read_store(&ws);
        assert!(lineage_blocks(&store).is_empty(), "{tag}: {store}");
        assert!(store.contains("\nstatus: proposed\n"), "{tag}: {store}");
    }
}

// ---------------------------------------------------------------------------
// ADR-0009 §5: the read of the lookup
// ---------------------------------------------------------------------------

/// The read cap of a lineage target, 8 MiB.
const READ_CAP_BYTES: usize = 8 * 1024 * 1024;

/// A Rust file of exactly `len` bytes whose lines 1-3 define `target`.
fn padded_source(len: usize) -> Vec<u8> {
    let mut bytes = b"fn target() -> u32 {\n    1\n}\n".to_vec();
    let filler = b"// filler\n";
    while bytes.len() + filler.len() <= len {
        bytes.extend_from_slice(filler);
    }
    bytes.resize(len, b' ');
    bytes
}

/// A file of exactly 8 MiB is read and its symbol resolves, at attach and at
/// check. One byte more and the attach is refused (exit 1, nothing written),
/// and a stored span on a file that grew past the cap is `broken`. The
/// content need not be UTF-8.
#[test]
fn symbol_lookup_reads_at_most_8_mib_and_takes_bytes_that_are_not_utf8() {
    let tmp = TempDirGuard::new("cap");
    let ws = workspace(&tmp);
    write_bytes(&ws, "src/at_cap.rs", &padded_source(READ_CAP_BYTES));
    write_bytes(&ws, "src/over_cap.rs", &padded_source(READ_CAP_BYTES + 1));
    write_bytes(
        &ws,
        "src/binary.rs",
        b"\xff\xfe\x00junk\nfn target() -> u32 {\n    1\n}\n\xff\xff",
    );
    assert!(String::from_utf8(std::fs::read(ws.join("src/binary.rs")).expect("read")).is_err());

    let r = attach_ok(&ws, "src/at_cap.rs", &["--symbol", "target"]);
    assert!(
        r.stdout
            .contains("appended span src/at_cap.rs:1-3 (anchored on symbol `target`)"),
        "{}",
        r.stdout
    );
    let before = read_store(&ws);

    let r = attach(&ws, "src/over_cap.rs", &["--symbol", "target"]);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert_eq!(r.stdout, "");
    assert!(
        r.stderr.contains(
            "cannot resolve symbol `target` in `src/over_cap.rs`: \
             the file is larger than the 8388608-byte read cap"
        ),
        "{}",
        r.stderr
    );
    assert_eq!(read_store(&ws), before, "a refused attach writes nothing");

    let r = attach_ok(&ws, "src/binary.rs", &["--symbol", "target"]);
    assert!(
        r.stdout
            .contains("appended span src/binary.rs:2-4 (anchored on symbol `target`)"),
        "{}",
        r.stdout
    );

    // Both stored spans are read again and are fresh.
    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains(
            r#""spans":[{"file":"src/at_cap.rs","line_start":1,"line_end":3,"state":"ok"},{"file":"src/binary.rs","line_start":2,"line_end":4,"state":"ok"}]"#
        ),
        "{}",
        r.stdout
    );

    // The file grows by one byte, below the definition: over the cap, so the
    // span is broken although its text did not change.
    write_bytes(&ws, "src/at_cap.rs", &padded_source(READ_CAP_BYTES + 1));
    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        reason_of(&r.stdout),
        "0 span(s) changed, 0 out of range, 1 broken; cannot resolve symbol `target` in \
         `src/at_cap.rs`: the file is larger than the 8388608-byte read cap"
    );
    assert!(
        r.stdout.contains(
            r#"{"file":"src/at_cap.rs","line_start":1,"line_end":3,"state":"broken"},{"file":"src/binary.rs","line_start":2,"line_end":4,"state":"ok"}"#
        ),
        "{}",
        r.stdout
    );
}

/// A stored symbol-anchored span whose file lies outside the allowed roots
/// is `broken`, with the very reason of a file that does not exist, although
/// the file is there and defines the symbol once: had it been read, the span
/// would be `ok`.
#[test]
fn a_symbol_span_outside_the_allowed_roots_is_broken_like_a_missing_file() {
    let tmp = TempDirGuard::new("confined");
    // The allowed root of the store-only readers is the parent of the
    // directory that holds `.hueraki/`: here `<tmp>/space`.
    let ws = workspace_named(&tmp, "space/ws");
    attach_ok(&ws, "src/approval.rs", &["--symbol", "may_approve"]);
    let honest = read_store(&ws);
    assert!(honest.contains("\nfile: src/approval.rs\n"), "{honest}");
    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);

    // The same content outside that root, and a path that names no file.
    write_file(tmp.path(), "outside/approval.rs", SOURCE);
    let outside = tmp.path().join("outside/approval.rs");
    let outside = outside.to_str().expect("utf8 path");
    let missing = tmp.path().join("outside/nothing.rs");
    let missing = missing.to_str().expect("utf8 path");

    let mut reasons = Vec::new();
    for file in [outside, missing] {
        let edited = honest.replace("\nfile: src/approval.rs\n", &format!("\nfile: {file}\n"));
        assert_ne!(edited, honest);
        std::fs::write(store_txt(&ws), &edited).expect("edit store");
        let r = run_in(&ws, &CLOSURE_JSON);
        assert_eq!(r.code, 1, "{file}: {} {}", r.stdout, r.stderr);
        assert!(
            r.stdout
                .contains(r#""line_start":6,"line_end":11,"state":"broken""#),
            "{file}: {}",
            r.stdout
        );
        let reason = reason_of(&r.stdout).to_owned();
        assert!(
            reason.contains(
                "cannot resolve symbol `may_approve`: target is missing or outside the allowed roots"
            ),
            "{file}: {reason}"
        );
        reasons.push(reason);
        let r = run_in(&ws, &["lineage", "--invariant", "REQ-INV-001"]);
        assert!(
            r.stdout.contains("(stale: broken target)"),
            "{file}: {}",
            r.stdout
        );
        // A read that reports is not a write.
        assert_eq!(read_store(&ws), edited);
    }
    assert_eq!(reasons[0], reasons[1], "outside and missing read the same");
}

// ---------------------------------------------------------------------------
// ADR-0010 §1: `--replace`
// ---------------------------------------------------------------------------

/// With no line-range span of the invariant in the file, and with the one
/// span that has the key of the new attach, `--replace` prints the lines and
/// writes the store bytes of the same attach without it.
#[test]
fn replace_with_no_candidate_or_the_same_span_writes_the_bytes_of_a_plain_attach() {
    let tmp = TempDirGuard::new("as-plain");
    let plain = workspace_named(&tmp, "plain");
    let replacing = workspace_named(&tmp, "replacing");
    let steps: [&[&str]; 4] = [
        // No candidate: appended, proposed → implemented.
        &["--lines", "6-11"],
        // One candidate with the same key: refreshed in place.
        &["--lines", "6-11", "--evidence", "read again"],
        // A span with a symbol label, appended without --replace in both, so
        // the next step finds its one candidate ...
        &["--lines", "1-3", "--symbol", "helper"],
        &[
            "--lines",
            "1-3",
            "--symbol",
            "helper",
            "--evidence",
            "again",
        ],
    ];
    for (index, step) in steps.iter().enumerate() {
        let file = if index < 2 {
            "src/approval.rs"
        } else {
            "src/second.rs"
        };
        if index == 2 {
            write_file(&plain, file, SOURCE);
            write_file(&replacing, file, SOURCE);
        }
        let without = attach_ok(&plain, file, step);
        // ... except that step 2 itself must not replace anything either:
        // `src/second.rs` has no span yet.
        let mut with_flag = step.to_vec();
        with_flag.push("--replace");
        let with = attach_ok(&replacing, file, &with_flag);
        assert_eq!(with.stdout, without.stdout, "step {index}");
        assert_eq!(with.stderr, without.stderr, "step {index}");
        assert!(!with.stdout.contains("replaced span"), "step {index}");
        assert_eq!(
            std::fs::read(store_txt(&replacing)).expect("store"),
            std::fs::read(store_txt(&plain)).expect("store"),
            "step {index}: the two stores differ"
        );
    }
    let store = read_store(&replacing);
    assert_eq!(
        stored_spans(&store),
        ["src/approval.rs:6-11", "src/second.rs:1-3"]
    );
    assert!(store.contains("\nstatus: implemented\n"), "{store}");
}

/// A store that holds a span with an `anchor` value other than `symbol` is
/// refused as malformed (exit 2) before `--replace` looks for a candidate:
/// the span is neither replaced nor removed, and the store is not written.
#[test]
fn a_span_with_an_unknown_anchor_value_is_never_replaced() {
    let tmp = TempDirGuard::new("unknown-anchor");
    let ws = workspace(&tmp);
    attach_ok(
        &ws,
        "src/approval.rs",
        &["--lines", "1-3", "--symbol", "helper"],
    );
    let honest = read_store(&ws);
    let edited = honest.replace("symbol: helper\n", "symbol: helper\nanchor: quantum\n");
    assert_ne!(edited, honest);
    std::fs::write(store_txt(&ws), &edited).expect("edit store");

    for extra in [
        &["--lines", "6-11", "--replace"][..],
        &["--lines", "1-3", "--symbol", "helper", "--replace"],
    ] {
        let r = attach(&ws, "src/approval.rs", extra);
        assert_eq!(r.code, 2, "{extra:?}: {} {}", r.stdout, r.stderr);
        assert_eq!(r.stdout, "", "{extra:?}");
        assert!(
            r.stderr.contains("unknown `anchor` value `quantum`"),
            "{extra:?}: {}",
            r.stderr
        );
        assert!(!r.stderr.contains("replaced span"), "{}", r.stderr);
        assert_eq!(read_store(&ws), edited, "{extra:?}: the store was written");
    }
    assert_eq!(stored_spans(&edited), ["src/approval.rs:1-3"]);
}

// ---------------------------------------------------------------------------
// ADR-0010 §6: many spans on one invariant
// ---------------------------------------------------------------------------

/// One invariant takes forty line-range spans in two files and one
/// symbol-anchored span. Under `--strict` it is `ok` while each span is
/// `ok`, and `stale-lineage` as soon as one of the forty-one is `changed`.
#[test]
fn an_invariant_carries_forty_one_spans_and_is_ok_only_when_each_span_is_ok() {
    let tmp = TempDirGuard::new("many");
    let ws = workspace(&tmp);
    let lines: String = (1..=20).map(|n| format!("// rule line {n}\n")).collect();
    write_file(&ws, "src/rules_a.rs", &lines);
    write_file(&ws, "src/rules_b.rs", &lines);
    for file in ["src/rules_a.rs", "src/rules_b.rs"] {
        for n in 1..=20 {
            let range = format!("{n}-{n}");
            let r = attach_ok(&ws, file, &["--lines", &range]);
            assert!(
                r.stdout.contains(&format!("appended span {file}:{range}")),
                "{}",
                r.stdout
            );
        }
    }
    attach_ok(&ws, "src/approval.rs", &["--symbol", "may_approve"]);
    assert_eq!(lineage_blocks(&read_store(&ws)).len(), 41);

    let r = run_in(&ws, &["invariant", "list"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "REQ-INV-001  implemented  lineage=41\n");

    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.starts_with(
            r#"{"total":1,"failures":0,"entries":[{"id":"REQ-INV-001","status":"ok","reason":"covered","spans":["#
        ),
        "{}",
        r.stdout
    );
    assert_eq!(r.stdout.matches(r#""state":"ok""#).count(), 41);
    assert!(
        r.stdout
            .contains(r#""span_states":{"ok":41,"changed":0,"out-of-range":0,"broken":0}"#),
        "{}",
        r.stdout
    );

    // One line of one file changes: one span of forty-one is `changed`.
    write_file(
        &ws,
        "src/rules_b.rs",
        &lines.replace("// rule line 13\n", "// rule line thirteen\n"),
    );
    let r = run_in(&ws, &CLOSURE_JSON);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.starts_with(
            r#"{"total":1,"failures":1,"entries":[{"id":"REQ-INV-001","status":"stale-lineage","reason":"1 span(s) changed, 0 out of range, 0 broken","spans":["#
        ),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout.contains(
            r#"{"file":"src/rules_b.rs","line_start":13,"line_end":13,"state":"changed"}"#
        ),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout
            .contains(r#""span_states":{"ok":40,"changed":1,"out-of-range":0,"broken":0}"#),
        "{}",
        r.stdout
    );
    // Without `--strict` the same store passes: the rule is the strict one.
    let r = run_in(&ws, &["check", "--coverage", "--format", "json"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
}

// ---------------------------------------------------------------------------
// ADR-0010, consequences: an attach without `--replace`
// ---------------------------------------------------------------------------

/// The stdout lines and the stored block of a line-range attach without
/// `--replace`, byte for byte: appended, appended next to a span of the same
/// file (never replaced), and refreshed in place.
#[test]
fn a_plain_attach_prints_its_lines_and_stores_one_block_per_span() {
    let tmp = TempDirGuard::new("plain-bytes");
    let ws = workspace(&tmp);
    let invariant_block = read_store(&ws);
    assert_eq!(lineage_blocks(&invariant_block).len(), 0);

    let r = attach_ok(&ws, "src/approval.rs", &["--lines", "6-11"]);
    assert_eq!(
        r.stdout,
        "raki lineage attach: REQ-INV-001 — appended span src/approval.rs:6-11\n\
         raki lineage attach: REQ-INV-001: proposed → implemented\n"
    );
    assert_eq!(r.stderr, "");
    let definition: String = SOURCE.split_inclusive('\n').skip(5).take(6).collect();
    assert!(
        definition.starts_with("pub fn may_approve("),
        "{definition}"
    );
    let first = format!(
        "type: lineage\ninvariant-id: REQ-INV-001\nfile: src/approval.rs\nline-start: 6\n\
         line-end: 11\nattributed-by: {BY}\ndate: {DATE}\nevidence-digest: {}",
        fnv1a64_hex(definition.as_bytes())
    );
    let store = read_store(&ws);
    assert_eq!(lineage_blocks(&store), [first.as_str()]);
    // Nothing but the status line of the invariant changed above the span.
    assert_eq!(
        store,
        format!(
            "{}\n{first}\n",
            invariant_block.replace("status: proposed\n", "status: implemented\n")
        )
    );

    // A second range in the same file is a second span: nothing is replaced.
    let r = attach_ok(
        &ws,
        "src/approval.rs",
        &["--lines", "1-3", "--symbol", "helper"],
    );
    assert_eq!(
        r.stdout,
        "raki lineage attach: REQ-INV-001 — appended span src/approval.rs:1-3\n"
    );
    let helper: String = SOURCE.split_inclusive('\n').take(3).collect();
    let second = format!(
        "type: lineage\ninvariant-id: REQ-INV-001\nfile: src/approval.rs\nline-start: 1\n\
         line-end: 3\nsymbol: helper\nattributed-by: {BY}\ndate: {DATE}\nevidence-digest: {}",
        fnv1a64_hex(helper.as_bytes())
    );
    // The store keeps the spans of an invariant sorted by file and line.
    assert_eq!(lineage_blocks(&read_store(&ws)), [second, first]);

    // The same range again: refreshed in place, the same bytes.
    let before = read_store(&ws);
    let r = attach_ok(&ws, "src/approval.rs", &["--lines", "6-11"]);
    assert_eq!(
        r.stdout,
        "raki lineage attach: REQ-INV-001 — refreshed span in place src/approval.rs:6-11\n"
    );
    assert_eq!(read_store(&ws), before);
}
