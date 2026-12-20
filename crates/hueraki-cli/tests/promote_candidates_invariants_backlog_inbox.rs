//! Process tests of current `raki invariant promote`, `raki invariant list --candidates`,
//! `raki invariant list`, `raki backlog` and `raki inbox --root` behaviour
//! that the claims of self-reversal step 7, batch 4 (issue #255) state and no
//! other process test showed. No product code was changed for them: each
//! test pins what the binary already does.
//!
//! * `promote`: the candidate id is checked (64) before any file is read; a
//!   missing draft or `graph.json` exits 2 and a malformed draft exits 1;
//!   a promote stores the invariant as `proposed` with the candidate id and
//!   the fnv1a64 hash of `graph.json`; a repeat is a no-op that writes
//!   nothing and an id taken by another candidate exits 1;
//! * `candidates list`: sorted rows, the `no candidates` case, 2 and 1;
//! * `invariants list`: sorted rows with lineage counts, `--status`, the exit 2 errors;
//! * `backlog`: the exit gate on backlog findings only, the table and JSON
//!   output under `--severity`, exit 2;
//! * `inbox --root`: the files it writes, its status line and exit codes.
//!
//! Same style as `tests/extract_version_ingest_check_drift.rs`: zero
//! external test crates, RAII temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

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
        let path = std::env::temp_dir().join(format!("raki-step7b4-{tag}-{pid}-{nanos}-{seq}"));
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

/// Every file under `dir` (relative path -> bytes).
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                let rel = path
                    .strip_prefix(base)
                    .expect("under base")
                    .to_string_lossy()
                    .into_owned();
                out.insert(rel, std::fs::read(&path).expect("read file"));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// Sorted names of the entries of `dir`.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("read dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// fnv1a64 over bytes, as hex: the documented `source-graph-hash` digest.
fn fnv1a64_hex(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

const CAND_A: &str = "INV-CAND-00000000aaaaaaaa";
const CAND_B: &str = "INV-CAND-00000000deadbeef";
const GRAPH: &str = "{\"schema\":1,\"candidates\":[]}";

/// A candidate draft as `raki port` writes it.
fn draft(id: &str, seam: &str, kind: &str, detection: &str, conf: u8, upstream: &str) -> String {
    format!(
        "id: {id}\ntitle: t {id}\nseam: {seam}\nkind: {kind}\ndetection: {detection}\n\
         confidence: {conf}\nupstream-ref: {upstream}\nenforcement-mechanism: validator\n\
         status: proposed\nadversarial-coverage: optional\n"
    )
}

/// A port directory `rel` with the drafts of CAND_A and CAND_B and a
/// `graph.json`.
fn write_port(root: &Path, rel: &str) {
    write_file(
        root,
        &format!("{rel}/req-inv-drafts/{CAND_B}.txt"),
        &draft(CAND_B, "wire", "charset", "heuristic", 1, "src/lib.rs:10"),
    );
    write_file(
        root,
        &format!("{rel}/req-inv-drafts/{CAND_A}.txt"),
        &draft(CAND_A, "model", "validation", "tag", 2, "src/a.rs:3"),
    );
    write_file(root, &format!("{rel}/graph.json"), GRAPH);
}

/// A requirements root with an alignment file and one `@alice`-owned REQ
/// that lacks its `## Acceptance criteria` section: ingest reports warnings
/// and backlog reports a `missing-acceptance-criteria` (warning) finding and
/// two info findings; none at `error`.
fn write_corpus(root: &Path) {
    write_file(
        root,
        "raki/alignment.toml",
        "[owners.alice]\nhandle=\"@alice\"\nemail=\"maintainer@example.invalid\"\n\
         [owners.ad]\nhandle=\"@ad\"\nemail=\"ad@example.invalid\"\n",
    );
    write_file(
        root,
        "raki/requirements/REQ-RAKI-301-alice.md",
        "---\nid: REQ-RAKI-301\ntitle: T\nstatus: draft\nscope: raki\n\
         priority: high\nowner: \"@alice\"\naudience: [a]\noutcome: o\n\
         ---\n\n## Summary\n",
    );
}

// ---------------------------------------------------------------------------
// promote
// ---------------------------------------------------------------------------

#[test]
fn promote_candidate_is_checked_with_exit_64_before_any_file_is_read() {
    let tmp = TempDirGuard::new("promote-usage");
    let dir = tmp.path();
    for args in [
        &["invariant", "promote"][..],
        &[
            "invariant",
            "promote",
            "--candidate",
            "../../etc/x",
            "--from",
            "nope",
        ],
        &[
            "invariant",
            "promote",
            "--candidate",
            "INV-CAND-ABCDEF",
            "--from",
            "nope",
        ],
        &[
            "invariant",
            "promote",
            "--candidate",
            "INV-CAND-",
            "--store",
            "st",
        ],
        &["invariant", "promote", "--candidate", "REQ-INV-001"],
    ] {
        let r = run_in(dir, args);
        let shown = args.join(" ");
        assert_eq!(r.code, 2, "`{shown}`: {}", r.stderr);
        assert!(r.stdout.is_empty(), "`{shown}`: {}", r.stdout);
        assert!(r.stderr.contains("--candidate"), "`{shown}`: {}", r.stderr);
    }
    assert!(snapshot(dir).is_empty(), "a usage error wrote a file");
}

#[test]
fn promote_missing_draft_or_graph_exits_66_and_malformed_draft_exits_1() {
    let tmp = TempDirGuard::new("promote-input");
    let dir = tmp.path();
    // No draft for the candidate.
    let r = run_in(
        dir,
        &[
            "invariant",
            "promote",
            "--candidate",
            CAND_A,
            "--store",
            "st",
        ],
    );
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        r.stderr.contains("cannot read candidate draft"),
        "{}",
        r.stderr
    );
    // A draft, but no graph.json next to it.
    write_file(
        dir,
        &format!("p/req-inv-drafts/{CAND_A}.txt"),
        &draft(CAND_A, "model", "validation", "tag", 2, "src/a.rs:3"),
    );
    let r = run_in(
        dir,
        &[
            "invariant",
            "promote",
            "--candidate",
            CAND_A,
            "--from",
            "p",
            "--store",
            "st",
        ],
    );
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("graph.json"), "{}", r.stderr);
    // A draft that does not parse.
    write_file(dir, "p/graph.json", GRAPH);
    write_file(dir, &format!("p/req-inv-drafts/{CAND_B}.txt"), "garbage\n");
    let r = run_in(
        dir,
        &[
            "invariant",
            "promote",
            "--candidate",
            CAND_B,
            "--from",
            "p",
            "--store",
            "st",
        ],
    );
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(r.stderr.contains("is malformed"), "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    assert!(
        !dir.join("st").exists(),
        "a failed promote created the store"
    );
}

#[test]
fn promote_stores_proposed_with_candidate_id_and_graph_hash() {
    let tmp = TempDirGuard::new("promote-ok");
    let dir = tmp.path();
    write_port(dir, ".hueraki/port");
    // The draft says `implemented`; promote stores `proposed` all the same.
    write_file(
        dir,
        &format!(".hueraki/port/req-inv-drafts/{CAND_A}.txt"),
        &draft(CAND_A, "model", "validation", "tag", 2, "src/a.rs:3")
            .replace("status: proposed", "status: implemented"),
    );
    let hash = fnv1a64_hex(GRAPH.as_bytes());
    // Default --from and --store, no --id: the draft id is kept.
    let r = run_in(dir, &["invariant", "promote", "--candidate", CAND_A]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout,
        format!(
            "raki invariant promote: promoted {CAND_A} → {CAND_A} (status: proposed) in \
             .hueraki/store [source-graph-hash {hash}]\n"
        )
    );
    // --id renames the stored invariant.
    let r = run_in(
        dir,
        &[
            "invariant",
            "promote",
            "--candidate",
            CAND_B,
            "--id",
            "REQ-INV-900",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let store = std::fs::read_to_string(dir.join(".hueraki/store/store.txt")).expect("store");
    let block_a = format!(
        "id: {CAND_A}\ntitle: t {CAND_A}\nseam: model\nkind: validation\ndetection: tag\n\
         confidence: 2\nupstream-ref: src/a.rs:3\nenforcement-mechanism: validator\n\
         status: proposed\nadversarial-coverage: optional\n\
         source-candidate-id: {CAND_A}\nsource-graph-hash: {hash}\n"
    );
    assert!(store.contains(&block_a), "{store}");
    assert!(store.contains("id: REQ-INV-900\n"), "{store}");
    assert!(
        store.contains(&format!(
            "source-candidate-id: {CAND_B}\nsource-graph-hash: {hash}\n"
        )),
        "{store}"
    );
    assert!(!store.contains("status: implemented"), "{store}");
}

#[test]
fn promote_repeat_is_a_noop_that_writes_nothing_and_a_taken_id_exits_1() {
    let tmp = TempDirGuard::new("promote-repeat");
    let dir = tmp.path();
    write_port(dir, "p");
    let first = run_in(
        dir,
        &[
            "invariant",
            "promote",
            "--candidate",
            CAND_A,
            "--from",
            "p",
            "--store",
            "st",
        ],
    );
    assert_eq!(first.code, 0, "{}", first.stderr);
    let store_file = dir.join("st/store.txt");
    let before = std::fs::read(&store_file).expect("store");
    let mtime = std::fs::metadata(&store_file)
        .and_then(|m| m.modified())
        .expect("mtime");

    let again = run_in(
        dir,
        &[
            "invariant",
            "promote",
            "--candidate",
            CAND_A,
            "--from",
            "p",
            "--store",
            "st",
        ],
    );
    assert_eq!(again.code, 0, "{}", again.stderr);
    assert_eq!(
        again.stdout,
        format!("raki invariant promote: {CAND_A} already promoted from {CAND_A} (same source) — no-op\n")
    );
    assert_eq!(std::fs::read(&store_file).expect("store"), before);
    assert_eq!(
        std::fs::metadata(&store_file)
            .and_then(|m| m.modified())
            .expect("mtime"),
        mtime,
        "a no-op promote rewrote the store"
    );

    // Another candidate onto the id CAND_A already holds.
    let taken = run_in(
        dir,
        &[
            "invariant",
            "promote",
            "--candidate",
            CAND_B,
            "--from",
            "p",
            "--store",
            "st",
            "--id",
            CAND_A,
        ],
    );
    assert_eq!(taken.code, 2, "{}", taken.stderr);
    assert!(taken.stdout.is_empty(), "{}", taken.stdout);
    assert!(taken.stderr.contains("id conflict"), "{}", taken.stderr);
    assert_eq!(std::fs::read(&store_file).expect("store"), before);
}

// ---------------------------------------------------------------------------
// candidates list
// ---------------------------------------------------------------------------

#[test]
fn candidates_list_prints_one_sorted_row_per_draft() {
    let tmp = TempDirGuard::new("candidates-rows");
    let dir = tmp.path();
    write_port(dir, ".hueraki/port");
    // Only `.txt` files are drafts.
    write_file(
        dir,
        ".hueraki/port/req-inv-drafts/notes.md",
        "not a draft\n",
    );
    let expected = format!(
        "{CAND_A}  model  validation  tag  2  src/a.rs:3\n\
         {CAND_B}  wire  charset  heuristic  1  src/lib.rs:10\n"
    );
    let r = run_in(dir, &["invariant", "list", "--candidates"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, expected);
    let r = run_in(
        dir,
        &[
            "invariant",
            "list",
            "--candidates",
            "--from",
            ".hueraki/port",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, expected);
}

#[test]
fn candidates_list_without_drafts_exits_0_and_bad_input_exits_66_or_1() {
    let tmp = TempDirGuard::new("candidates-empty");
    let dir = tmp.path();
    // The default port dir is missing; then a port dir without drafts dir;
    // then an empty drafts dir.
    std::fs::create_dir_all(dir.join("bare")).expect("mkdir");
    std::fs::create_dir_all(dir.join("empty/req-inv-drafts")).expect("mkdir");
    for args in [
        &["invariant", "list", "--candidates"][..],
        &["invariant", "list", "--candidates", "--from", "bare"],
        &["invariant", "list", "--candidates", "--from", "empty"],
    ] {
        let r = run_in(dir, args);
        let shown = args.join(" ");
        assert_eq!(r.code, 0, "`{shown}`: {}", r.stderr);
        assert!(r.stdout.is_empty(), "`{shown}`: {}", r.stdout);
        assert_eq!(
            r.stderr, "raki invariant list --candidates: no candidates (run `raki port` first)\n",
            "`{shown}`"
        );
    }
    // An explicit --from that is not a directory.
    let r = run_in(
        dir,
        &["invariant", "list", "--candidates", "--from", "nope"],
    );
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    // A draft that does not parse.
    write_file(dir, "empty/req-inv-drafts/INV-CAND-01.txt", "garbage\n");
    let r = run_in(
        dir,
        &["invariant", "list", "--candidates", "--from", "empty"],
    );
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    assert!(r.stderr.contains("is malformed"), "{}", r.stderr);
}

// ---------------------------------------------------------------------------
// invariants list
// ---------------------------------------------------------------------------

#[test]
fn invariants_list_prints_sorted_rows_with_lineage_counts_and_filters_by_status() {
    let tmp = TempDirGuard::new("invariants-rows");
    let dir = tmp.path();
    write_port(dir, "p");
    write_file(dir, "src/lib.rs", "pub fn a() {}\n");
    for (cand, id) in [(CAND_A, "REQ-INV-002"), (CAND_B, "REQ-INV-001")] {
        let r = run_in(
            dir,
            &[
                "invariant",
                "promote",
                "--candidate",
                cand,
                "--from",
                "p",
                "--store",
                "st",
                "--id",
                id,
            ],
        );
        assert_eq!(r.code, 0, "{}", r.stderr);
    }
    let r = run_in(
        dir,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-002",
            "--file",
            "src/lib.rs",
            "--lines",
            "1-1",
            "--by",
            "dev@example.com",
            "--store",
            "st",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);

    let all = run_in(dir, &["invariant", "list", "--store", "st"]);
    assert_eq!(all.code, 0, "{}", all.stderr);
    assert_eq!(
        all.stdout,
        "REQ-INV-001  proposed  lineage=0\nREQ-INV-002  implemented  lineage=1\n"
    );
    let implemented = run_in(
        dir,
        &[
            "invariant",
            "list",
            "--store",
            "st",
            "--status",
            "implemented",
        ],
    );
    assert_eq!(implemented.code, 0, "{}", implemented.stderr);
    assert_eq!(implemented.stdout, "REQ-INV-002  implemented  lineage=1\n");
    let deferred = run_in(
        dir,
        &["invariant", "list", "--store", "st", "--status", "deferred"],
    );
    assert_eq!(deferred.code, 0, "{}", deferred.stderr);
    assert!(deferred.stdout.is_empty(), "{}", deferred.stdout);
    assert_eq!(
        deferred.stderr,
        "raki invariant list: no `deferred` invariants in st\n"
    );
}

#[test]
fn invariants_list_unknown_status_exits_64_and_missing_store_exits_66() {
    let tmp = TempDirGuard::new("invariants-errors");
    let dir = tmp.path();
    let r = run_in(dir, &["invariant", "list", "--status", "done"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    assert!(
        r.stderr.contains("unknown --status value `done`"),
        "{}",
        r.stderr
    );
    let r = run_in(dir, &["invariant", "list", "--store", "nope"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    // Without --store a missing default store lists nothing and exits 0.
    let r = run_in(dir, &["invariant", "list"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    assert!(snapshot(dir).is_empty(), "invariants list wrote a file");
}

// ---------------------------------------------------------------------------
// backlog
// ---------------------------------------------------------------------------

#[test]
fn backlog_exit_gates_only_on_backlog_findings_at_the_severity_floor() {
    let tmp = TempDirGuard::new("backlog-gate");
    let dir = tmp.path();
    write_corpus(&dir.join("c"));
    std::fs::create_dir_all(dir.join("empty")).expect("mkdir");
    // Backlog findings at warning and info: exit 1 under the default `all`,
    // `info` and `warning`.
    for severity in ["all", "info", "warning"] {
        let r = run_in(dir, &["backlog", "--root", "c", "--severity", severity]);
        assert_eq!(r.code, 1, "--severity {severity}: {}", r.stderr);
    }
    assert_eq!(run_in(dir, &["backlog", "--root", "c"]).code, 1);
    // None at `error`: exit 0, although ingest diagnostics (warnings) exist.
    let r = run_in(
        dir,
        &[
            "backlog",
            "--root",
            "c",
            "--severity",
            "error",
            "--format",
            "json",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout.contains("\"missing-required-section\""),
        "{}",
        r.stdout
    );
    assert!(!r.stdout.contains("\"backlog-attention\""), "{}", r.stdout);
    // An empty root has no backlog findings.
    assert_eq!(run_in(dir, &["backlog", "--root", "empty"]).code, 0);
}

#[test]
fn backlog_table_and_json_follow_the_severity_filter() {
    let tmp = TempDirGuard::new("backlog-shape");
    let dir = tmp.path();
    write_corpus(&dir.join("c"));
    let table = run_in(dir, &["backlog", "--root", "c", "--severity", "error"]);
    assert_eq!(
        table.stdout,
        "raki backlog\n============\nroot: c\n\
         stale_cutoff_days: 90\nseverity filter: error\n\nSummary: 0 finding(s)\n\n\
         [error] approved-no-outcome: 0 doc(s)\n"
    );
    let table = run_in(dir, &["backlog", "--root", "c", "--stale-days", "30"]);
    assert!(
        table.stdout.contains("stale_cutoff_days: 30\n"),
        "{}",
        table.stdout
    );
    assert!(
        table
            .stdout
            .contains("[warning] missing-acceptance-criteria: 1 doc(s)\n    REQ-RAKI-301\n"),
        "{}",
        table.stdout
    );
    assert_eq!(table.stdout.matches("] ").count(), 8, "{}", table.stdout);

    let json = run_in(
        dir,
        &[
            "backlog",
            "--root",
            "c",
            "--severity",
            "warning",
            "--format",
            "json",
        ],
    );
    assert_eq!(json.code, 1, "{}", json.stderr);
    assert_eq!(json.stdout.lines().count(), 1, "{}", json.stdout);
    assert!(
        json.stdout.starts_with("{\"fatal\":null,\"discovery\":"),
        "{}",
        json.stdout
    );
    assert!(
        json.stdout.ends_with(
            "\"backlog\":{\"stale_cutoff_days\":90,\"checks\":{\"approved-no-outcome\":[],\
             \"dec-empty-affects\":[],\"missing-acceptance-criteria\":[\"REQ-RAKI-301\"],\
             \"missing-demo-plan\":[],\"orphan-doc\":[],\"stale-proposed\":[],\
             \"vague-audience\":[],\"xprod-without-products\":[]},\
             \"summary\":{\"total\":1,\"error\":0,\"warning\":1,\"info\":0}}}\n"
        ),
        "{}",
        json.stdout
    );
}

#[test]
fn backlog_fatal_root_exits_73_and_bad_flags_exit_64() {
    let tmp = TempDirGuard::new("backlog-errors");
    let dir = tmp.path();
    let r = run_in(dir, &["backlog", "--root", "nope"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    for args in [
        &["backlog", "--stale-days", "-1"][..],
        &["backlog", "--stale-days", "x"],
        &["backlog", "--severity", "fatal"],
        &["backlog", "--format", "yaml"],
        &["backlog", "--root"],
        &["backlog", "extra"],
    ] {
        let r = run_in(dir, args);
        let shown = args.join(" ");
        assert_eq!(r.code, 2, "`{shown}`: {}", r.stderr);
        assert!(r.stdout.is_empty(), "`{shown}`: {}", r.stdout);
    }
}

// ---------------------------------------------------------------------------
// inbox --root
// ---------------------------------------------------------------------------

#[test]
fn inbox_root_writes_one_file_per_bucket_and_an_index_into_to_only() {
    let tmp = TempDirGuard::new("inbox-files");
    let dir = tmp.path();
    write_corpus(&dir.join("c"));
    let corpus = snapshot(&dir.join("c"));
    let md = run_in(dir, &["inbox", "--root", "c", "--to", "out"]);
    assert_eq!(md.code, 1, "{}", md.stderr);
    assert_eq!(
        md.stdout,
        "raki inbox: wrote 2 per-owner file(s) + 1 index to `out`\n"
    );
    // `@ad` owns nothing: no file. The info finding without owner routing
    // lands in `_operator`.
    assert_eq!(
        names(&dir.join("out")),
        vec!["_operator.md", "index.md", "maintainer.md"]
    );
    let json = run_in(
        dir,
        &[
            "inbox", "--root", "c", "--to", "out-json", "--format", "json",
        ],
    );
    assert_eq!(json.code, 1, "{}", json.stderr);
    assert_eq!(
        names(&dir.join("out-json")),
        vec!["_operator.json", "index.json", "maintainer.json"]
    );
    assert_eq!(
        snapshot(&dir.join("c")),
        corpus,
        "inbox --root wrote into the root"
    );
    assert_eq!(names(dir), vec!["c", "out", "out-json"]);
}

#[test]
fn inbox_root_exit_codes() {
    let tmp = TempDirGuard::new("inbox-codes");
    let dir = tmp.path();
    write_file(
        dir,
        "clean/raki/alignment.toml",
        "[owners.alice]\nhandle=\"@alice\"\nemail=\"maintainer@example.invalid\"\n",
    );
    write_file(dir, "plain-file", "x\n");
    for args in [
        &["inbox", "--to", "out"][..],
        &["inbox", "--root", "clean"],
        &["inbox", "--root", "clean", "--to", "out", "--format", "txt"],
        &["inbox", "--root", "clean", "--to", "out", "--bogus"],
    ] {
        let r = run_in(dir, args);
        let shown = args.join(" ");
        assert_eq!(r.code, 2, "`{shown}`: {}", r.stderr);
        assert!(r.stdout.is_empty(), "`{shown}`: {}", r.stdout);
    }
    assert!(!dir.join("out").exists(), "a usage error created --to");
    // A fatal root, and a --to that cannot be created.
    let r = run_in(dir, &["inbox", "--root", "nope", "--to", "out"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    assert!(!dir.join("out").exists(), "a fatal root created --to");
    let r = run_in(dir, &["inbox", "--root", "clean", "--to", "plain-file"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    // No diagnostics: exit 0, the index only.
    let r = run_in(dir, &["inbox", "--root", "clean", "--to", "out"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(names(&dir.join("out")), vec!["index.md"]);
}
