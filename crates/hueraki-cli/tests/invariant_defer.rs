//! Process tests for `raki invariant defer` (issue #93, ADR-0007): marking an
//! invariant's work as planned (`status: deferred` + trigger), and the way
//! back through `raki lineage attach` (`deferred → implemented`).
//!
//! These spawn the compiled `raki` binary (stdout/stderr split, exit codes,
//! working directory), which cannot live as an inline `#[cfg(test)]` block in
//! `main.rs`. Same style as `tests/new_code_invariants.rs`: zero external test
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
        let path = std::env::temp_dir().join(format!("raki-defer-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&path).expect("temp dir create");
        TempDirGuard(path.canonicalize().expect("canonical temp dir"))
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
/// `./.hueraki/store` applies.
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

const SOURCE: &str = "//! guard\npub fn guard() -> bool { true }\n";

/// Two claims, `claim_a` and `claim_b`.
const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
priority P1 = 1\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n\
requirement b\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n";

const SPEC_REL: &str = "spec/s.reqspec";
const BY: &str = "al@example.com";

const DEFER_USAGE: &str = "usage: raki invariant defer --id <id> --trigger <text> \
     [--claim <claim-id> [--spec <path>]] [--title <text>] --by <email> [--store <dir>]";

/// A workspace `<tmp>/ws` with `src/lib.rs` and `spec/s.reqspec`, and no
/// `.hueraki` directory at all.
fn bare_workspace(tmp: &TempDirGuard) -> PathBuf {
    let ws = tmp.path().join("ws");
    write_file(&ws, "src/lib.rs", SOURCE);
    write_file(&ws, SPEC_REL, SPEC);
    ws
}

fn store_txt(ws: &Path) -> PathBuf {
    ws.join(".hueraki/store/store.txt")
}

fn read_store(ws: &Path) -> String {
    std::fs::read_to_string(store_txt(ws)).expect("read store.txt")
}

/// The `type: invariant` block of `id` in `store.txt`, without the blank line
/// that ends it.
fn block_of(ws: &Path, id: &str) -> String {
    let store = read_store(ws);
    let needle = format!("\nid: {id}\n");
    store
        .split("\n\n")
        .map(|b| b.trim_end_matches('\n'))
        .find(|b| format!("\n{b}\n").contains(&needle))
        .unwrap_or_else(|| panic!("no block for {id} in:\n{store}"))
        .to_owned()
}

/// `raki invariant add` (status `proposed`) for `claim`.
fn add(ws: &Path, id: &str, claim: &str) {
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
            "Guard holds",
            "--spec",
            SPEC_REL,
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
}

/// `raki invariant defer --id <id> --trigger <trigger> --by al@example.com`
/// plus `extra`.
fn defer(ws: &Path, id: &str, trigger: &str, extra: &[&str]) -> Run {
    let mut args = vec![
        "invariant",
        "defer",
        "--id",
        id,
        "--trigger",
        trigger,
        "--by",
        BY,
    ];
    args.extend_from_slice(extra);
    run_in(ws, &args)
}

fn attach(ws: &Path, id: &str) -> Run {
    run_in(
        ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            id,
            "--file",
            "src/lib.rs",
            "--lines",
            "1-2",
            "--by",
            BY,
            "--date",
            "2026-12-06",
        ],
    )
}

/// Rewrite the status line of every invariant in the store by hand.
fn set_status(ws: &Path, from: &str, to: &str) {
    let text = read_store(ws);
    let from = format!("status: {from}\n");
    assert!(text.contains(&from), "{text}");
    std::fs::write(
        store_txt(ws),
        text.replace(&from, &format!("status: {to}\n")),
    )
    .expect("write store");
}

const ALL_CLAIMS: [&str; 7] = [
    "check",
    "--coverage",
    "--format",
    "json",
    "--spec",
    SPEC_REL,
    "--all-claims",
];

// ---------------------------------------------------------------------------
// Existing invariants
// ---------------------------------------------------------------------------

#[test]
fn defer_moves_a_proposed_invariant_and_touches_nothing_else() {
    let tmp = TempDirGuard::new("proposed");
    let ws = bare_workspace(&tmp);
    add(&ws, "REQ-INV-001", "claim_a");
    add(&ws, "REQ-INV-002", "claim_b");
    add(&ws, "REQ-INV-003", "claim_b");
    let r = attach(&ws, "REQ-INV-003");
    assert_eq!(r.code, 0, "{}", r.stderr);
    let before = read_store(&ws);

    let r = defer(&ws, "REQ-INV-001", "issue #14", &[]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stderr.is_empty(), "{}", r.stderr);
    assert_eq!(
        r.stdout,
        "raki invariant defer: REQ-INV-001: proposed → deferred (trigger: issue #14) \
         in .hueraki/store\n"
    );

    // Exactly the status line changed and the two defer lines were added, in
    // that one block; every other invariant and the lineage record are as
    // they were.
    let expected = before.replacen(
        "status: proposed\nadversarial-coverage: optional\nclaim: claim_a\n",
        "status: deferred\nadversarial-coverage: optional\n\
         defer-trigger: issue #14\ndefer-by: al@example.com\nclaim: claim_a\n",
        1,
    );
    assert_ne!(expected, before, "the fixture block was not found");
    assert_eq!(read_store(&ws), expected);
    let block = block_of(&ws, "REQ-INV-001");
    assert!(block.contains("\nstatus: deferred\n"), "{block}");
    assert!(block.contains("\ndefer-trigger: issue #14\n"), "{block}");
    assert!(block.contains("\ntitle: Guard holds\n"), "{block}");
}

#[test]
fn redefer_replaces_the_trigger_and_is_idempotent() {
    let tmp = TempDirGuard::new("redefer");
    let ws = bare_workspace(&tmp);
    add(&ws, "REQ-INV-001", "claim_a");
    assert_eq!(defer(&ws, "REQ-INV-001", "issue #14", &[]).code, 0);
    let first = std::fs::read(store_txt(&ws)).expect("store");

    // Same trigger, same --by: byte-identical.
    let r = defer(&ws, "REQ-INV-001", "issue #14", &[]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout
            .contains("REQ-INV-001: deferred → deferred (trigger: issue #14)"),
        "{}",
        r.stdout
    );
    assert_eq!(std::fs::read(store_txt(&ws)).expect("store"), first);

    // Another trigger replaces the old one; there is still one trigger line.
    let r = defer(&ws, "REQ-INV-001", "  issue #15  ", &[]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("(trigger: issue #15)"), "{}", r.stdout);
    let block = block_of(&ws, "REQ-INV-001");
    assert!(block.contains("\ndefer-trigger: issue #15\n"), "{block}");
    assert!(!block.contains("issue #14"), "{block}");
    assert_eq!(block.matches("defer-trigger:").count(), 1, "{block}");
    assert_eq!(block.matches("defer-by:").count(), 1, "{block}");

    // Another --by replaces the attribution.
    let r = run_in(
        &ws,
        &[
            "invariant",
            "defer",
            "--id",
            "REQ-INV-001",
            "--trigger",
            "issue #15",
            "--by",
            "bo@example.com",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let block = block_of(&ws, "REQ-INV-001");
    assert!(block.contains("\ndefer-by: bo@example.com\n"), "{block}");
    assert!(!block.contains("al@example.com"), "{block}");
}

#[test]
fn defer_refuses_implemented_and_invalid() {
    let tmp = TempDirGuard::new("refused");
    let ws = bare_workspace(&tmp);
    add(&ws, "REQ-INV-001", "claim_a");
    assert_eq!(attach(&ws, "REQ-INV-001").code, 0);

    for status in ["implemented", "invalid"] {
        if status == "invalid" {
            set_status(&ws, "implemented", "invalid");
        }
        let before = std::fs::read(store_txt(&ws)).expect("store");
        let r = defer(&ws, "REQ-INV-001", "issue #14", &[]);
        assert_eq!(r.code, 2, "{status}: {} {}", r.stdout, r.stderr);
        assert!(r.stdout.is_empty(), "{}", r.stdout);
        assert!(
            r.stderr.contains(&format!(
                "raki invariant defer: cannot defer `{status}` invariant `REQ-INV-001`"
            )),
            "{}",
            r.stderr
        );
        assert_eq!(std::fs::read(store_txt(&ws)).expect("store"), before);
    }
}

#[test]
fn claim_on_an_existing_invariant_must_match_or_fill_the_link() {
    let tmp = TempDirGuard::new("claim");
    let ws = bare_workspace(&tmp);
    add(&ws, "REQ-INV-001", "claim_a");

    // Equal to the stored link: accepted.
    let r = defer(
        &ws,
        "REQ-INV-001",
        "issue #14",
        &["--claim", "claim_a", "--spec", SPEC_REL],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);

    // Another claim of the same spec: refused, nothing written.
    let before = std::fs::read(store_txt(&ws)).expect("store");
    let r = defer(
        &ws,
        "REQ-INV-001",
        "issue #99",
        &["--claim", "claim_b", "--spec", SPEC_REL],
    );
    assert_eq!(r.code, 2, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr
            .contains("linked to claim `claim_a`, not `claim_b`"),
        "{}",
        r.stderr
    );
    assert_eq!(std::fs::read(store_txt(&ws)).expect("store"), before);

    // An invariant without a claim link: `--claim` is validated against the
    // spec first, then sets the link.
    let text = read_store(&ws);
    std::fs::write(store_txt(&ws), text.replace("claim: claim_a\n", "")).expect("write store");
    let before = std::fs::read(store_txt(&ws)).expect("store");
    let r = defer(
        &ws,
        "REQ-INV-001",
        "issue #14",
        &["--claim", "claim_nope", "--spec", SPEC_REL],
    );
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stderr
            .contains("raki invariant defer: unknown claim `claim_nope`"),
        "{}",
        r.stderr
    );
    assert_eq!(std::fs::read(store_txt(&ws)).expect("store"), before);

    let r = defer(
        &ws,
        "REQ-INV-001",
        "issue #14",
        &["--claim", "claim_b", "--spec", SPEC_REL],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let block = block_of(&ws, "REQ-INV-001");
    assert!(block.ends_with("\nclaim: claim_b"), "{block}");
    // The title of an existing invariant is kept, with or without --title.
    let r = defer(&ws, "REQ-INV-001", "issue #14", &["--title", "Other"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let block = block_of(&ws, "REQ-INV-001");
    assert!(block.contains("\ntitle: Guard holds\n"), "{block}");
}

// ---------------------------------------------------------------------------
// Create
// ---------------------------------------------------------------------------

#[test]
fn defer_with_claim_creates_a_deferred_invariant() {
    let tmp = TempDirGuard::new("create");
    let ws = bare_workspace(&tmp);

    let r = defer(
        &ws,
        "REQ-INV-001",
        "issue #14",
        &["--claim", "claim_a", "--spec", SPEC_REL],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout,
        "raki invariant defer: added REQ-INV-001 (status: deferred, trigger: issue #14, \
         claim: claim_a) in .hueraki/store\n"
    );
    assert_eq!(
        read_store(&ws),
        "format: raki.store.v1\n\n\
         type: invariant\n\
         id: REQ-INV-001\n\
         title: Planned work for claim_a\n\
         seam: model\n\
         kind: validation\n\
         detection: manual\n\
         confidence: 3\n\
         upstream-ref: claim:claim_a\n\
         enforcement-mechanism: runtime-check\n\
         status: deferred\n\
         adversarial-coverage: optional\n\
         defer-trigger: issue #14\n\
         defer-by: al@example.com\n\
         claim: claim_a\n"
    );

    // `--title` names the new invariant; one invariant per call.
    let r = defer(
        &ws,
        "REQ-INV-002",
        "issue #15",
        &[
            "--claim",
            "claim_b",
            "--spec",
            SPEC_REL,
            "--title",
            "  Totals add up ",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let store = read_store(&ws);
    assert_eq!(store.matches("type: invariant\n").count(), 2, "{store}");
    let block = block_of(&ws, "REQ-INV-002");
    assert!(block.contains("\ntitle: Totals add up\n"), "{block}");
    assert!(block.contains("\nupstream-ref: claim:claim_b\n"), "{block}");
    assert!(block.contains("\nstatus: deferred\n"), "{block}");
}

#[test]
fn create_validates_the_claim_before_the_store_is_opened() {
    let tmp = TempDirGuard::new("create-claim");
    let ws = bare_workspace(&tmp);
    // A store that cannot be opened: a bad claim must be reported first.
    write_file(&ws, ".hueraki/store/store.txt", "this is not a store\n");

    let r = defer(
        &ws,
        "REQ-INV-001",
        "issue #14",
        &["--claim", "claim_nope", "--spec", SPEC_REL],
    );
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stderr
            .contains("raki invariant defer: unknown claim `claim_nope`"),
        "{}",
        r.stderr
    );
    assert!(!r.stderr.contains("failed to open store"), "{}", r.stderr);

    // Unreadable spec: 66. No spec to validate against: 2. `--spec` without
    // `--claim`: 2. All as in `invariant add` / `promote --claim`.
    let r = defer(
        &ws,
        "REQ-INV-001",
        "issue #14",
        &["--claim", "claim_a", "--spec", "spec/none.reqspec"],
    );
    assert_eq!(r.code, 2, "{}", r.stderr);
    let r = defer(&ws, "REQ-INV-001", "issue #14", &["--claim", "claim_a"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains(DEFER_USAGE), "{}", r.stderr);
    let r = defer(&ws, "REQ-INV-001", "issue #14", &["--spec", SPEC_REL]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(read_store(&ws), "this is not a store\n");
}

#[test]
fn create_without_claim_is_refused_and_writes_nothing() {
    let tmp = TempDirGuard::new("no-claim");
    let ws = bare_workspace(&tmp);

    let r = defer(&ws, "REQ-INV-001", "issue #14", &[]);
    assert_eq!(r.code, 2, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    assert!(
        r.stderr
            .contains("invariant `REQ-INV-001` is not in .hueraki/store")
            && r.stderr
                .contains("--claim <claim-id> is needed to create the invariant"),
        "{}",
        r.stderr
    );
    assert!(!ws.join(".hueraki").exists(), "no store may be created");

    // With a store that holds another invariant: unchanged.
    add(&ws, "REQ-INV-002", "claim_b");
    let before = std::fs::read(store_txt(&ws)).expect("store");
    let r = defer(&ws, "REQ-INV-001", "issue #14", &["--title", "T"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(std::fs::read(store_txt(&ws)).expect("store"), before);
}

// ---------------------------------------------------------------------------
// Usage errors
// ---------------------------------------------------------------------------

#[test]
fn usage_errors_exit_2_and_write_nothing() {
    let tmp = TempDirGuard::new("usage");
    let ws = bare_workspace(&tmp);
    add(&ws, "REQ-INV-001", "claim_a");
    let before = std::fs::read(store_txt(&ws)).expect("store");

    let cases: &[(&[&str], &str)] = &[
        // Missing required flags.
        (&["--trigger", "t", "--by", BY], "--id is required"),
        (
            &["--id", "REQ-INV-001", "--by", BY],
            "--trigger is required",
        ),
        (
            &["--id", "REQ-INV-001", "--trigger", "t"],
            "--by is required",
        ),
        (&[], "--id is required"),
        // Empty or blank values.
        (
            &["--id", "", "--trigger", "t", "--by", BY],
            "--id is required",
        ),
        (
            &["--id", "REQ-INV-001", "--trigger", "   ", "--by", BY],
            "--trigger is required",
        ),
        (
            &["--id", "REQ-INV-001", "--trigger", "t", "--by", " "],
            "--by is required",
        ),
        (
            &[
                "--id",
                "REQ-INV-001",
                "--trigger",
                "t",
                "--by",
                BY,
                "--title",
                "",
            ],
            "--title is required",
        ),
        // A flag directly followed by another flag, or last on the line.
        (
            &["--id", "--trigger", "t", "--by", BY],
            "--id needs a value",
        ),
        (
            &["--id", "REQ-INV-001", "--trigger", "--by", BY],
            "--trigger needs a value",
        ),
        (
            &["--id", "REQ-INV-001", "--trigger", "t", "--by"],
            "--by needs a value",
        ),
        (
            &[
                "--id",
                "REQ-INV-001",
                "--trigger",
                "t",
                "--by",
                BY,
                "--claim",
            ],
            "--claim needs a claim id",
        ),
        (
            &[
                "--id",
                "REQ-INV-001",
                "--trigger",
                "t",
                "--by",
                BY,
                "--store",
            ],
            "--store needs a directory",
        ),
        // Control characters.
        (
            &["--id", "REQ\tINV", "--trigger", "t", "--by", BY],
            "--id must not contain control characters",
        ),
        (
            &[
                "--id",
                "REQ-INV-001",
                "--trigger",
                "a\nstatus: implemented",
                "--by",
                BY,
            ],
            "--trigger must not contain control characters",
        ),
        (
            &["--id", "REQ-INV-001", "--trigger", "t", "--by", "al\rbo"],
            "--by must not contain control characters",
        ),
        // Unknown flags, including those of `invariant add`.
        (
            &[
                "--id",
                "REQ-INV-001",
                "--trigger",
                "t",
                "--by",
                BY,
                "--seam",
                "wire",
            ],
            "unknown flag `--seam`",
        ),
        (
            &["REQ-INV-001", "--trigger", "t", "--by", BY],
            "unknown flag `REQ-INV-001`",
        ),
    ];
    for (args, message) in cases {
        let mut full = vec!["invariant", "defer"];
        full.extend_from_slice(args);
        let r = run_in(&ws, &full);
        assert_eq!(r.code, 2, "{args:?}: {} {}", r.stdout, r.stderr);
        assert!(r.stdout.is_empty(), "{args:?}: {}", r.stdout);
        assert!(
            r.stderr
                .contains(&format!("raki invariant defer: {message}")),
            "{args:?}: {}",
            r.stderr
        );
        assert!(r.stderr.contains(DEFER_USAGE), "{args:?}: {}", r.stderr);
        assert_eq!(
            std::fs::read(store_txt(&ws)).expect("store"),
            before,
            "{args:?}"
        );
    }
}

#[test]
fn defer_is_listed_in_the_usage_and_the_help() {
    let tmp = TempDirGuard::new("help");
    let synopsis = DEFER_USAGE.trim_start_matches("usage: raki ");

    let r = run_in(tmp.path(), &["invariant"]);
    assert_eq!(r.code, 2);
    assert!(
        r.stderr.contains(&format!("or: raki {synopsis}")),
        "{}",
        r.stderr
    );
    let r = run_in(tmp.path(), &["invariant", "nope"]);
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains(synopsis), "{}", r.stderr);

    let r = run_in(tmp.path(), &["help", "invariant"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains(synopsis), "{}", r.stdout);
}

// ---------------------------------------------------------------------------
// Closure and the way back
// ---------------------------------------------------------------------------

#[test]
fn deferring_every_claim_makes_closure_and_all_claims_pass() {
    let tmp = TempDirGuard::new("closure");
    let ws = bare_workspace(&tmp);

    // Only `claim_a` is planned: `claim_b` has no invariant.
    let r = defer(
        &ws,
        "REQ-INV-001",
        "issue #14",
        &["--claim", "claim_a", "--spec", SPEC_REL],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(&ws, &["check", "--coverage"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    let r = run_in(&ws, &ALL_CLAIMS);
    assert_eq!(r.code, 1, "uncovered = nobody planned it: {}", r.stdout);
    assert!(
        r.stdout
            .contains(r#"{"id":"claim_b","status":"accepted","coverage":"none","invariants":[]}"#),
        "{}",
        r.stdout
    );
    assert!(r.stdout.contains(r#""claim_failures":1"#), "{}", r.stdout);

    // One deferred invariant per claim: both pass.
    let r = defer(
        &ws,
        "REQ-INV-002",
        "issue #15",
        &["--claim", "claim_b", "--spec", SPEC_REL],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = run_in(&ws, &["check", "--coverage"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    let r = run_in(&ws, &ALL_CLAIMS);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    for claim in ["claim_a", "claim_b"] {
        assert!(
            r.stdout.contains(&format!(
                r#"{{"id":"{claim}","status":"accepted","coverage":"deferred","invariants":["#
            )),
            "{claim}: {}",
            r.stdout
        );
    }
    assert!(r.stdout.contains(r#""claim_failures":0"#), "{}", r.stdout);
    let r = run_in(
        &ws,
        &["check", "--coverage", "--spec", SPEC_REL, "--all-claims"],
    );
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
}

#[test]
fn lineage_attach_implements_a_deferred_invariant() {
    let tmp = TempDirGuard::new("attach");
    let ws = bare_workspace(&tmp);
    for (id, claim, trigger) in [
        ("REQ-INV-001", "claim_a", "issue #14"),
        ("REQ-INV-002", "claim_b", "issue #15"),
    ] {
        let r = defer(&ws, id, trigger, &["--claim", claim, "--spec", SPEC_REL]);
        assert_eq!(r.code, 0, "{}", r.stderr);
    }

    let r = attach(&ws, "REQ-INV-001");
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout
            .contains("raki lineage attach: REQ-INV-001: deferred → implemented"),
        "{}",
        r.stdout
    );
    let block = block_of(&ws, "REQ-INV-001");
    assert!(block.contains("\nstatus: implemented\n"), "{block}");
    assert!(!block.contains("defer-trigger:"), "{block}");
    assert!(!block.contains("defer-by:"), "{block}");
    // The other deferred invariant keeps its trigger.
    let other = block_of(&ws, "REQ-INV-002");
    assert!(other.contains("\nstatus: deferred\n"), "{other}");
    assert!(other.contains("\ndefer-trigger: issue #15\n"), "{other}");

    // Closure passes: one claim implemented, one deferred.
    let r = run_in(&ws, &["check", "--coverage"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    let r = run_in(&ws, &ALL_CLAIMS);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains(
            r#"{"id":"claim_a","status":"accepted","coverage":"implemented","invariants":["#
        ),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout.contains(
            r#"{"id":"claim_b","status":"accepted","coverage":"deferred","invariants":["#
        ),
        "{}",
        r.stdout
    );

    // Implemented now, so it cannot be deferred again without a detach.
    let r = defer(&ws, "REQ-INV-001", "issue #16", &[]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("`implemented`"), "{}", r.stderr);
}

#[test]
fn lineage_attach_still_refuses_an_invalid_invariant() {
    let tmp = TempDirGuard::new("attach-invalid");
    let ws = bare_workspace(&tmp);
    add(&ws, "REQ-INV-001", "claim_a");
    set_status(&ws, "proposed", "invalid");
    let before = std::fs::read(store_txt(&ws)).expect("store");

    let r = attach(&ws, "REQ-INV-001");
    assert_eq!(r.code, 2, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr
            .contains("cannot attach to `invalid` invariant `REQ-INV-001`"),
        "{}",
        r.stderr
    );
    assert_eq!(std::fs::read(store_txt(&ws)).expect("store"), before);
}

// ---------------------------------------------------------------------------
// `lineage attach --title` (issue #95): the placeholder title is replaced
// when the planned work lands.
// ---------------------------------------------------------------------------

/// [`attach`] plus `extra`.
fn attach_with(ws: &Path, id: &str, extra: &[&str]) -> Run {
    let mut args = vec![
        "lineage",
        "attach",
        "--invariant",
        id,
        "--file",
        "src/lib.rs",
        "--lines",
        "1-2",
        "--by",
        BY,
        "--date",
        "2026-12-06",
    ];
    args.extend_from_slice(extra);
    run_in(ws, &args)
}

const ATTACH_USAGE: &str = "usage: raki lineage attach --invariant <store-id>";
const TITLE_REFUSAL: &str =
    "--title is only allowed when the invariant moves from deferred to implemented";

#[test]
fn lineage_attach_title_replaces_the_placeholder_of_a_deferred_invariant() {
    let tmp = TempDirGuard::new("attach-title");
    let ws = bare_workspace(&tmp);
    for (id, claim, trigger) in [
        ("REQ-INV-001", "claim_a", "issue #14"),
        ("REQ-INV-002", "claim_b", "issue #15"),
    ] {
        let r = defer(&ws, id, trigger, &["--claim", claim, "--spec", SPEC_REL]);
        assert_eq!(r.code, 0, "{}", r.stderr);
    }
    let before = block_of(&ws, "REQ-INV-001");
    assert!(
        before.contains("\ntitle: Planned work for claim_a\n"),
        "{before}"
    );
    let other_before = block_of(&ws, "REQ-INV-002");

    // The value is stored trimmed.
    let r = attach_with(&ws, "REQ-INV-001", &["--title", "  Guard holds for a  "]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout
            .contains("raki lineage attach: REQ-INV-001: deferred → implemented"),
        "{}",
        r.stdout
    );

    let block = block_of(&ws, "REQ-INV-001");
    assert!(block.contains("\ntitle: Guard holds for a\n"), "{block}");
    assert!(block.contains("\nstatus: implemented\n"), "{block}");
    assert!(!block.contains("defer-trigger:"), "{block}");
    assert!(!block.contains("defer-by:"), "{block}");
    // Nothing else in the block moved: the old block with the three planned
    // changes applied is the new block, line for line.
    let expected: Vec<String> = before
        .lines()
        .filter(|l| !l.starts_with("defer-trigger:") && !l.starts_with("defer-by:"))
        .map(|l| match l {
            "title: Planned work for claim_a" => "title: Guard holds for a".to_owned(),
            "status: deferred" => "status: implemented".to_owned(),
            other => other.to_owned(),
        })
        .collect();
    assert_eq!(block.lines().collect::<Vec<_>>(), expected);
    for kept in [
        "id:",
        "seam:",
        "kind:",
        "detection:",
        "confidence:",
        "upstream-ref:",
        "claim:",
    ] {
        assert!(
            block.lines().any(|l| l.starts_with(kept)),
            "{kept} in {block}"
        );
    }
    // The other invariant is byte-identical, placeholder included.
    assert_eq!(block_of(&ws, "REQ-INV-002"), other_before);
    let store = read_store(&ws);
    assert!(!store.contains("Planned work for claim_a"), "{store}");
    assert!(store.contains("Planned work for claim_b"), "{store}");

    let r = run_in(&ws, &["check", "--coverage"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    let r = run_in(&ws, &ALL_CLAIMS);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);

    // Implemented now: a second titled attach is refused, also for a new span.
    let saved = std::fs::read(store_txt(&ws)).expect("store");
    for lines in ["1-2", "2-2"] {
        let r = run_in(
            &ws,
            &[
                "lineage",
                "attach",
                "--invariant",
                "REQ-INV-001",
                "--file",
                "src/lib.rs",
                "--lines",
                lines,
                "--by",
                "someone-else@example.com",
                "--title",
                "Yet another title",
            ],
        );
        assert_eq!(r.code, 2, "{} {}", r.stdout, r.stderr);
        assert!(r.stderr.contains(TITLE_REFUSAL), "{}", r.stderr);
        assert!(r.stderr.contains("`implemented`"), "{}", r.stderr);
        assert_eq!(std::fs::read(store_txt(&ws)).expect("store"), saved);
    }
}

#[test]
fn lineage_attach_title_absent_keeps_the_stored_title() {
    let tmp = TempDirGuard::new("attach-no-title");
    let ws = bare_workspace(&tmp);
    let r = defer(
        &ws,
        "REQ-INV-001",
        "issue #14",
        &["--claim", "claim_a", "--spec", SPEC_REL],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    add(&ws, "REQ-INV-002", "claim_b");

    for (id, title, from) in [
        ("REQ-INV-001", "Planned work for claim_a", "deferred"),
        ("REQ-INV-002", "Guard holds", "proposed"),
    ] {
        let r = attach(&ws, id);
        assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
        assert!(
            r.stdout.contains(&format!("{id}: {from} → implemented")),
            "{}",
            r.stdout
        );
        let block = block_of(&ws, id);
        assert!(block.contains(&format!("\ntitle: {title}\n")), "{block}");
        assert!(block.contains("\nstatus: implemented\n"), "{block}");
        // And again on the implemented invariant.
        let r = attach(&ws, id);
        assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
        let block = block_of(&ws, id);
        assert!(block.contains(&format!("\ntitle: {title}\n")), "{block}");
    }
}

#[test]
fn lineage_attach_title_is_refused_on_proposed_and_implemented() {
    let tmp = TempDirGuard::new("attach-title-refused");
    let ws = bare_workspace(&tmp);
    add(&ws, "REQ-INV-001", "claim_a");
    add(&ws, "REQ-INV-002", "claim_b");
    // REQ-INV-002 is implemented through a plain attach.
    let r = attach(&ws, "REQ-INV-002");
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    let before = std::fs::read(store_txt(&ws)).expect("store");

    for (id, status) in [("REQ-INV-001", "proposed"), ("REQ-INV-002", "implemented")] {
        let r = attach_with(&ws, id, &["--title", "A real title"]);
        assert_eq!(r.code, 2, "{id}: {} {}", r.stdout, r.stderr);
        assert_eq!(r.stdout, "", "{id}");
        assert!(r.stderr.contains(TITLE_REFUSAL), "{id}: {}", r.stderr);
        assert!(
            r.stderr.contains(&format!("`{id}` is `{status}`")),
            "{id}: {}",
            r.stderr
        );
        assert_eq!(
            std::fs::read(store_txt(&ws)).expect("store"),
            before,
            "{id}: no span, no title, no status change"
        );
    }
    // The proposed one is still proposed and can be attached without a title.
    let block = block_of(&ws, "REQ-INV-001");
    assert!(block.contains("\nstatus: proposed\n"), "{block}");
    let r = attach(&ws, "REQ-INV-001");
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
}

#[test]
fn lineage_attach_title_keeps_the_invalid_and_unknown_refusals() {
    let tmp = TempDirGuard::new("attach-title-invalid");
    let ws = bare_workspace(&tmp);
    add(&ws, "REQ-INV-001", "claim_a");
    set_status(&ws, "proposed", "invalid");
    let before = std::fs::read(store_txt(&ws)).expect("store");

    let r = attach_with(&ws, "REQ-INV-001", &["--title", "A real title"]);
    assert_eq!(r.code, 2, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr
            .contains("cannot attach to `invalid` invariant `REQ-INV-001`"),
        "{}",
        r.stderr
    );
    assert_eq!(std::fs::read(store_txt(&ws)).expect("store"), before);

    let r = attach_with(&ws, "REQ-INV-404", &["--title", "A real title"]);
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("unknown invariant `REQ-INV-404`"),
        "{}",
        r.stderr
    );
    assert_eq!(std::fs::read(store_txt(&ws)).expect("store"), before);
}

#[test]
fn lineage_attach_title_usage_errors_exit_2_and_write_nothing() {
    let tmp = TempDirGuard::new("attach-title-usage");
    let ws = bare_workspace(&tmp);
    let r = defer(
        &ws,
        "REQ-INV-001",
        "issue #14",
        &["--claim", "claim_a", "--spec", SPEC_REL],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let before = std::fs::read(store_txt(&ws)).expect("store");

    let cases: [(&str, &[&str]); 8] = [
        ("missing value at the end", &["--title"]),
        (
            "missing value before a flag",
            &["--title", "--symbol", "guard"],
        ),
        ("empty", &["--title", ""]),
        ("whitespace only", &["--title", "   "]),
        ("newline", &["--title", "two\nlines"]),
        (
            "newline that forges a line",
            &["--title", "x\nstatus: invalid"],
        ),
        ("tab", &["--title", "tab\there"]),
        ("escape", &["--title", "esc\u{1b}[0m"]),
    ];
    for (what, extra) in cases {
        let r = attach_with(&ws, "REQ-INV-001", extra);
        assert_eq!(r.code, 2, "{what}: {} {}", r.stdout, r.stderr);
        assert_eq!(r.stdout, "", "{what}");
        assert!(r.stderr.contains("--title"), "{what}: {}", r.stderr);
        assert!(r.stderr.contains(ATTACH_USAGE), "{what}: {}", r.stderr);
        assert!(
            r.stderr.contains("[--title <text>]"),
            "{what}: {}",
            r.stderr
        );
        assert_eq!(
            std::fs::read(store_txt(&ws)).expect("store"),
            before,
            "{what}"
        );
    }

    // The title is checked before the store is opened: a store that cannot
    // be read is never reached.
    let r = attach_with(
        &ws,
        "REQ-INV-001",
        &["--title", "", "--store", "src/lib.rs"],
    );
    assert_eq!(r.code, 2, "{} {}", r.stdout, r.stderr);

    // Still deferred, and a good title works afterwards.
    let r = attach_with(&ws, "REQ-INV-001", &["--title", "Guard holds for a"]);
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(
        block_of(&ws, "REQ-INV-001").contains("\ntitle: Guard holds for a\n"),
        "{}",
        read_store(&ws)
    );
}
