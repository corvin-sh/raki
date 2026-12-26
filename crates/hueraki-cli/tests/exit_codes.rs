//! Issue #321 / ADR-0031 sections 2 and 3: the exit codes of `raki` are 0
//! (ok), 1 (findings) and 2 (raki error), in every command. A closed stdout
//! ends the process with 141, which is no result of the command.
//!
//! * `claim_exit_codes_are_ok_findings_error`: a table over every public
//!   command, with rows of each band, asserts that no run ends with another
//!   code, and that the solver status `unknown` is a finding (exit 1).
//! * `claim_error_detail_is_in_diagnostics`: every error row exits 2; in
//!   text mode stdout is empty and stderr has a `raki <command>: <message>`
//!   line; under `--format json` stdout is exactly one line, the
//!   `raki.spec-report.v1` envelope with the error `status`, `summary` `{}`,
//!   `items` `[]` and a diagnostic object of the kind of the status.
//!
//! Same style as the other process tests: no external crate, the compiled
//! binary via `env!("CARGO_BIN_EXE_raki")`, one temp directory per test.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "support/envelope.rs"]
mod envelope;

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
        let path = std::env::temp_dir().join(format!("raki-it-exit-{tag}-{pid}-{nanos}-{seq}"));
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

#[derive(Debug)]
struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn run_with_stdin(dir: &Path, args: &[&str], stdin: Option<&str>) -> Run {
    let mut child = raki_env::command()
        .current_dir(dir)
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn raki");
    if let Some(text) = stdin {
        // A command that ended before it read its input is reported by its
        // exit code.
        let _ = child
            .stdin
            .take()
            .expect("stdin pipe")
            .write_all(text.as_bytes());
    }
    let output = child.wait_with_output().expect("wait for raki");
    Run {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn run(dir: &Path, args: &[&str]) -> Run {
    run_with_stdin(dir, args, None)
}

const HEADER: &str = "module m\n\
     person al {\n  email = \"al@example.com\"\n}\n\
     priority P0 = 0\n\
     priority P1 = 1\n\
     source pol = markdown(\"docs/policy.md\") lines 2..3\n";

fn requirement(name: &str, line: &str) -> String {
    format!(
        "requirement {name}\n  owner al\n  priority P1\n  source pol\n  status proposed\n{{\n  subject s.t\n  {line}\n}}\n"
    )
}

/// A workspace every command of the table has an input in:
///
/// * `ok.reqspec`: one claim, no conflict;
/// * `conflict.reqspec`: two claims that contradict each other;
/// * `unknown.reqspec`: an operator the solver does not model, so its
///   solver status is `unknown`;
/// * `bad.reqspec`: does not parse;
/// * `clean.frag`: a fragment that touches nothing the specs state;
/// * `.hueraki/store`: one proposed invariant for `claim_a` of `ok.reqspec`;
/// * `badstore/store.txt`: not a store; `empty/`: a store with no invariant;
/// * `reqs/`: a two-document requirements root;
/// * `code/`: a code root with one requirement comment;
/// * `a.json`, `b.json`: two equal outputs of `ingest --format json`.
fn workspace(tag: &str) -> TempDirGuard {
    let tmp = TempDirGuard::new(tag);
    let dir = tmp.path();
    write_file(dir, "docs/policy.md", "a\nb\nc\nd\n");
    write_file(
        dir,
        "ok.reqspec",
        &format!("{HEADER}{}", requirement("a", "must a.b == 1")),
    );
    write_file(
        dir,
        "conflict.reqspec",
        &format!(
            "{HEADER}{}{}",
            requirement("a", "must x.size == 7"),
            requirement("size", "must x.size == 30")
        ),
    );
    write_file(
        dir,
        "unknown.reqspec",
        &format!(
            "{HEADER}{}{}",
            requirement("a", "must a.b derives_from a.c"),
            requirement("size", "must x.size == 30")
        ),
    );
    write_file(dir, "bad.reqspec", "module m\nthis is not a spec\n");
    write_file(
        dir,
        "clean.frag",
        &requirement("extra", "must y.color == \"red\""),
    );
    write_file(dir, "badstore/store.txt", "this is not a store\n");
    std::fs::create_dir_all(dir.join("empty")).expect("mkdir empty");
    for (n, status) in [("001", "approved"), ("002", "proposed")] {
        write_file(
            dir,
            &format!("reqs/foo/requirements/REQ-FOO-{n}-x.md"),
            &format!(
                "---\nid: REQ-FOO-{n}\ntitle: T\nstatus: {status}\nscope: foo\n\
                 priority: high\nowner: \"@ad\"\naudience: [x]\noutcome: o\n---\n\n\
                 ## Summary\n\n"
            ),
        );
    }
    write_file(
        dir,
        "code/src/lib.rs",
        "/// REQ: must clamp\npub fn f(x: i8) -> i8 { x }\n",
    );
    let added = run(
        dir,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_a",
            "--title",
            "guard",
            "--spec",
            "ok.reqspec",
        ],
    );
    assert_eq!(added.code, Some(0), "invariant add: {added:?}");
    let ingest = run(dir, &["ingest", "--root", "reqs", "--format", "json"]);
    assert!(matches!(ingest.code, Some(0 | 1)), "ingest: {ingest:?}");
    write_file(dir, "a.json", &ingest.stdout);
    write_file(dir, "b.json", &ingest.stdout);
    tmp
}

/// A lock file of the store as a running command holds it: the pid is this
/// test process, which is alive for the whole test.
fn hold_store_lock(dir: &Path) {
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    write_file(
        dir,
        ".hueraki/store/store.lock",
        &format!(
            "pid: {}\nstarted: {started}\nholder: raki other-session\n",
            std::process::id()
        ),
    );
}

/// A version that is the version of no store of these tests.
const OTHER_VERSION: &str = "0123456789abcdef";

/// The one code a row must end with, asserted to be in {0, 1, 2} first.
fn assert_code(run: &Run, expected: i32, shown: &str) {
    let code = run
        .code
        .unwrap_or_else(|| panic!("`{shown}`: no exit code: {run:?}"));
    assert!(
        matches!(code, 0..=2),
        "`{shown}`: exit {code} is not 0, 1 or 2: {}",
        run.stderr
    );
    assert_eq!(code, expected, "`{shown}`: {} {}", run.stdout, run.stderr);
    assert!(
        !run.stderr.contains("panicked"),
        "`{shown}`: {}",
        run.stderr
    );
}

// ---------------------------------------------------------------------------
// claim_exit_codes_are_ok_findings_error
// ---------------------------------------------------------------------------

/// `claim_exit_codes_are_ok_findings_error`: rows of the ok band and of the
/// findings band for every public command. No row ends with a code other
/// than 0, 1 or 2, and each ends with the documented one.
#[test]
fn claim_exit_codes_are_ok_findings_error_holds_for_every_public_command() {
    let tmp = workspace("bands");
    let dir = tmp.path();
    let rows: &[(&[&str], i32)] = &[
        // --- exit 0: the command ran and found nothing that fails it ----
        (&["--version"], 0),
        (&["--help"], 0),
        (&["help"], 0),
        (&["help", "inbox"], 0),
        (&["init", "fresh"], 0),
        (&["check", "ok.reqspec"], 0),
        (&["check", "ok.reqspec", "--format", "json"], 0),
        (&["conflicts", "ok.reqspec"], 0),
        (&["conflicts", "ok.reqspec", "--explain"], 0),
        (&["rank", "ok.reqspec"], 0),
        (&["show", "ok.reqspec"], 0),
        (&["inbox", "ok.reqspec", "al@example.com"], 0),
        (&["lineage", "ok.reqspec", "claim:claim_a"], 0),
        (&["lineage", "--invariant", "REQ-INV-001"], 0),
        (&["drift", "--from", "ok.reqspec", "--to", "ok.reqspec"], 0),
        (&["drift", "--from", "a.json", "--to", "b.json"], 0),
        (
            &["drift", "--from", "a.json", "--to", "b.json", "--gate"],
            0,
        ),
        (&["source", "hash", "docs/policy.md", "--lines", "2..3"], 0),
        (&["source", "repin", "ok.reqspec"], 0),
        (&["invariant", "list"], 0),
        (&["invariant", "list", "--format", "json"], 0),
        (&["propose", "ok.reqspec", "--claims", "clean.frag"], 0),
        (&["extract-version", "code"], 0),
        (&["backlog", "--root", "reqs", "--severity", "error"], 0),
        (
            &[
                "supersede",
                "REQ-FOO-001",
                "REQ-FOO-002",
                "--root",
                "reqs",
                "--dry-run",
            ],
            0,
        ),
        // --- exit 1: the command ran and the report is not clean --------
        (&["check", "bad.reqspec"], 1),
        (&["check", "bad.reqspec", "--format", "json"], 1),
        (&["conflicts", "conflict.reqspec"], 1),
        // The solver could not decide: a finding, never a code of its own.
        (&["conflicts", "unknown.reqspec"], 1),
        (&["propose", "unknown.reqspec", "--claims", "clean.frag"], 1),
        (
            &["drift", "--from", "ok.reqspec", "--to", "conflict.reqspec"],
            1,
        ),
        (&["lineage", "ok.reqspec", "claim:no_such_claim"], 1),
        // One proposed invariant without code: the coverage check fails.
        (&["check", "--coverage"], 1),
        (&["check", "--coverage", "--format", "json"], 1),
    ];
    for (args, expected) in rows {
        let shown = args.join(" ");
        let r = run(dir, args);
        assert_code(&r, *expected, &shown);
    }

    // `mcp` reads JSON-RPC from stdin and exits 0 at its end.
    let mcp = run_with_stdin(dir, &["mcp"], Some(""));
    assert_code(&mcp, 0, "mcp");

    // The solver status `unknown` is a finding with report status `unknown`
    // in every command: it was exit 3 of the read-only `propose`.
    for args in [
        &["conflicts", "unknown.reqspec", "--format", "json"][..],
        &[
            "propose",
            "unknown.reqspec",
            "--claims",
            "clean.frag",
            "--format",
            "json",
        ],
    ] {
        let shown = args.join(" ");
        let r = run(dir, args);
        assert_code(&r, 1, &shown);
        assert!(
            r.stdout.contains("\"status\":\"unknown\""),
            "`{shown}`: {}",
            r.stdout
        );
    }
}

// ---------------------------------------------------------------------------
// claim_error_detail_is_in_diagnostics
// ---------------------------------------------------------------------------

/// One error row: the arguments, whether the command accepts `--format
/// json`, the `command` value of its envelope, the error `status` and the
/// diagnostic `kind` ADR-0031 section 3 pairs with it.
struct ErrorRow {
    args: &'static [&'static str],
    json: Option<&'static str>,
    status: &'static str,
    kind: &'static str,
}

const fn row(
    args: &'static [&'static str],
    json: Option<&'static str>,
    status: &'static str,
    kind: &'static str,
) -> ErrorRow {
    ErrorRow {
        args,
        json,
        status,
        kind,
    }
}

/// Error rows that need no state beyond [`workspace`]. Every public command
/// has at least one.
const ERROR_ROWS: &[ErrorRow] = &[
    // --- usage_error / usage: the arguments are wrong ----------------------
    row(&["nope"], None, "usage_error", "usage"),
    row(&["--bogus"], None, "usage_error", "usage"),
    row(&["init", "--bogus"], None, "usage_error", "usage"),
    row(&["check"], Some("check"), "usage_error", "usage"),
    row(
        &["check", "--coverage", "--bogus"],
        Some("check"),
        "usage_error",
        "usage",
    ),
    row(&["conflicts"], Some("conflicts"), "usage_error", "usage"),
    row(&["rank"], Some("rank"), "usage_error", "usage"),
    row(&["show"], Some("show"), "usage_error", "usage"),
    row(
        &["inbox", "ok.reqspec"],
        Some("inbox"),
        "usage_error",
        "usage",
    ),
    row(
        &["lineage", "ok.reqspec"],
        Some("lineage"),
        "usage_error",
        "usage",
    ),
    row(
        &["lineage", "attach"],
        Some("lineage-attach"),
        "usage_error",
        "usage",
    ),
    row(
        &["lineage", "attach", "--remove"],
        Some("lineage-detach"),
        "usage_error",
        "usage",
    ),
    row(&["invariant"], Some("invariant"), "usage_error", "usage"),
    row(
        &["invariant", "add"],
        Some("invariant-add"),
        "usage_error",
        "usage",
    ),
    row(&["invariant", "defer"], None, "usage_error", "usage"),
    row(&["invariant", "remove"], None, "usage_error", "usage"),
    row(&["invariant", "rename"], None, "usage_error", "usage"),
    row(
        &["invariant", "list", "--status", "bogus"],
        Some("invariants-list"),
        "usage_error",
        "usage",
    ),
    row(
        &["invariant", "promote"],
        Some("promote"),
        "usage_error",
        "usage",
    ),
    row(&["drift"], Some("drift"), "usage_error", "usage"),
    row(&["drift", "--bogus"], Some("drift"), "usage_error", "usage"),
    row(&["source"], None, "usage_error", "usage"),
    row(&["source", "hash"], None, "usage_error", "usage"),
    row(&["source", "repin"], None, "usage_error", "usage"),
    row(&["port", "--bogus"], Some("port"), "usage_error", "usage"),
    row(
        &["ingest", "--bogus"],
        Some("ingest"),
        "usage_error",
        "usage",
    ),
    row(
        &["backlog", "--bogus"],
        Some("backlog"),
        "usage_error",
        "usage",
    ),
    row(&["supersede"], Some("supersede"), "usage_error", "usage"),
    row(&["extract-version"], None, "usage_error", "usage"),
    row(&["mcp", "extra"], None, "usage_error", "usage"),
    row(
        &["propose", "ok.reqspec"],
        Some("propose"),
        "usage_error",
        "usage",
    ),
    row(
        &["propose", "ok.reqspec", "--record"],
        Some("propose"),
        "usage_error",
        "usage",
    ),
    row(
        &["propose", "ok.reqspec", "--cite-successors", "--bogus"],
        None,
        "usage_error",
        "usage",
    ),
    row(&["approve"], Some("approve"), "usage_error", "usage"),
    row(&["apply"], Some("apply"), "usage_error", "usage"),
    // --- missing_input / not_found: a named input is not there -------------
    row(
        &["check", "missing.reqspec"],
        Some("check"),
        "missing_input",
        "not_found",
    ),
    row(
        &["conflicts", "missing.reqspec"],
        Some("conflicts"),
        "missing_input",
        "not_found",
    ),
    row(
        &["rank", "missing.reqspec"],
        Some("rank"),
        "missing_input",
        "not_found",
    ),
    row(
        &["show", "missing.reqspec"],
        Some("show"),
        "missing_input",
        "not_found",
    ),
    row(
        &["show", "ok.reqspec", "--claim", "claim_nope"],
        Some("show"),
        "missing_input",
        "not_found",
    ),
    row(
        &["inbox", "missing.reqspec", "al@example.com"],
        Some("inbox"),
        "missing_input",
        "not_found",
    ),
    row(
        &["lineage", "missing.reqspec", "claim:claim_a"],
        Some("lineage"),
        "missing_input",
        "not_found",
    ),
    row(
        &["drift", "--from", "missing.reqspec", "--to", "ok.reqspec"],
        Some("drift"),
        "missing_input",
        "not_found",
    ),
    row(
        &["drift", "--upstream", "no-such-dir", "--target", "."],
        Some("drift"),
        "missing_input",
        "not_found",
    ),
    row(
        &["port", "--upstream", "no-such-dir", "--target", "."],
        Some("port"),
        "missing_input",
        "not_found",
    ),
    row(
        &["check", "--coverage", "--store", "no-such-dir"],
        Some("check"),
        "missing_input",
        "not_found",
    ),
    row(
        &["invariant", "list", "--store", "no-such-dir"],
        Some("invariants-list"),
        "missing_input",
        "not_found",
    ),
    row(
        &["lineage", "--invariant", "X", "--store", "no-such-dir"],
        Some("lineage-invariant"),
        "missing_input",
        "not_found",
    ),
    row(
        &["propose", "missing.reqspec", "--claims", "clean.frag"],
        Some("propose"),
        "missing_input",
        "not_found",
    ),
    row(
        &[
            "approve",
            "--proposal",
            "prop-0123456789abcdef0123456789abcdef",
            "--by",
            "al@example.com",
        ],
        Some("approve"),
        "missing_input",
        "not_found",
    ),
    row(
        &["source", "hash", "missing.md", "--lines", "1..2"],
        None,
        "missing_input",
        "not_found",
    ),
    row(
        &["extract-version", "no-such-dir"],
        None,
        "missing_input",
        "not_found",
    ),
    // --- malformed_input / parse: an input raki must read does not parse ---
    row(
        &["invariant", "list", "--store", "badstore"],
        Some("invariants-list"),
        "malformed_input",
        "parse",
    ),
    row(
        &["check", "--coverage", "--store", "badstore"],
        Some("check"),
        "malformed_input",
        "parse",
    ),
    row(
        &["lineage", "--invariant", "X", "--store", "badstore"],
        Some("lineage-invariant"),
        "malformed_input",
        "parse",
    ),
    row(
        &["drift", "--from", "a.json", "--to", "notjson.json"],
        Some("drift"),
        "malformed_input",
        "parse",
    ),
    row(
        &["source", "repin", "bad.reqspec"],
        None,
        "malformed_input",
        "parse",
    ),
    // --- io_error / io: a read or a write failed for another reason --------
    row(
        &["ingest", "--root", "no-such-dir"],
        Some("ingest"),
        "io_error",
        "io",
    ),
    row(
        &["backlog", "--root", "no-such-dir"],
        Some("backlog"),
        "io_error",
        "io",
    ),
    row(
        &["inbox", "--root", "no-such-dir", "--to", "out"],
        Some("inbox"),
        "io_error",
        "io",
    ),
    // --- refused / refused: the arguments parsed, the command declined -----
    row(
        &["check", "--coverage", "--store", "empty"],
        Some("check"),
        "refused",
        "refused",
    ),
    row(
        &["supersede", "REQ-FOO-001", "DEC-FOO-002", "--root", "reqs"],
        Some("supersede"),
        "refused",
        "refused",
    ),
    row(
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_a",
            "--title",
            "again",
            "--spec",
            "ok.reqspec",
        ],
        Some("invariant-add"),
        "refused",
        "refused",
    ),
    row(
        &["invariant", "remove", "--id", "REQ-INV-404"],
        None,
        "refused",
        "refused",
    ),
];

/// The text rule of ADR-0031 section 3 for one error run: exit 2, nothing
/// on stdout, and a `raki <command>: <message>` line on stderr.
fn assert_text_error(run: &Run, shown: &str) {
    assert_code(run, 2, shown);
    assert_eq!(
        run.stdout, "",
        "`{shown}`: an error prints nothing on stdout"
    );
    assert!(
        run.stderr.lines().any(|line| {
            line.strip_prefix("raki")
                .and_then(|rest| rest.split_once(": "))
                .is_some_and(|(command, message)| {
                    (command.is_empty() || command.starts_with(' ')) && !message.is_empty()
                })
        }),
        "`{shown}`: no `raki <command>: <message>` line on stderr: {:?}",
        run.stderr
    );
}

/// The JSON rule for one error run of a command that accepts `--format
/// json`: exit 2, the one envelope line with `status` and a diagnostic of
/// `kind`, and the same stderr line as in text mode.
fn assert_json_error(run: &Run, shown: &str, command: &str, status: &str, kind: &str) {
    assert_code(run, 2, shown);
    let line = envelope::assert_error_envelope(&run.stdout, command, status, kind);
    // Every diagnostic of an error envelope has the kind of the status.
    let kinds = line.matches("{\"kind\":\"").count();
    assert!(kinds >= 1, "`{shown}`: {line}");
    assert_eq!(
        line.matches(&format!("{{\"kind\":\"{kind}\",\"file\":"))
            .count(),
        kinds,
        "`{shown}`: a diagnostic of another kind: {line}"
    );
    assert!(
        run.stderr.lines().any(|l| l.starts_with("raki")),
        "`{shown}`: no stderr line in JSON mode: {:?}",
        run.stderr
    );
}

/// Run one error row in text mode and, when the command accepts it, under
/// `--format json`.
fn check_error_row(dir: &Path, case: &ErrorRow) {
    let shown = case.args.join(" ");
    assert_text_error(&run(dir, case.args), &shown);
    let mut with_json = case.args.to_vec();
    with_json.extend(["--format", "json"]);
    let shown_json = with_json.join(" ");
    let r = run(dir, &with_json);
    match case.json {
        Some(command) => assert_json_error(&r, &shown_json, command, case.status, case.kind),
        // A command without `--format`: the flag is an unknown one (or is
        // never read), and the text rule applies.
        None => assert_text_error(&r, &shown_json),
    }
}

/// `claim_error_detail_is_in_diagnostics`: every error row exits 2 with the
/// expected `status` and `diagnostics[].kind`, for an unknown command, a
/// usage error, a missing input, a malformed store, an IO error and a
/// refusal, over every public command.
#[test]
fn claim_error_detail_is_in_diagnostics_holds_for_every_error_row() {
    let tmp = workspace("errors");
    let dir = tmp.path();
    write_file(dir, "notjson.json", "{ this is not JSON\n");
    let before = std::fs::read(dir.join(".hueraki/store/store.txt")).expect("store");
    for case in ERROR_ROWS {
        check_error_row(dir, case);
    }
    // Nothing was written by an error.
    assert_eq!(
        std::fs::read(dir.join(".hueraki/store/store.txt")).expect("store"),
        before
    );

    // Every one of the 20 public command names has an error row.
    for command in [
        "init",
        "propose",
        "approve",
        "apply",
        "check",
        "conflicts",
        "rank",
        "show",
        "lineage",
        "invariant",
        "drift",
        "source",
        "inbox",
        "port",
        "ingest",
        "backlog",
        "supersede",
        "extract-version",
        "mcp",
    ] {
        assert!(
            ERROR_ROWS.iter().any(|case| case.args[0] == command),
            "no error row for `{command}`"
        );
    }
    // `help` has no error: an unknown topic prints the top-level help.
    let help = run(dir, &["help", "no-such-topic"]);
    assert_code(&help, 0, "help no-such-topic");
}

/// A held store lock is `busy`, an `--expect-hash` that names another
/// version is `hash_mismatch`: both exit 2 (they were 75 and 76), in text
/// and in JSON mode, and nothing is written.
#[test]
fn a_held_lock_is_busy_and_a_version_mismatch_is_hash_mismatch() {
    let tmp = workspace("lock");
    let dir = tmp.path();
    let before = std::fs::read(dir.join(".hueraki/store/store.txt")).expect("store");
    let attach = [
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-001",
        "--file",
        "code/src/lib.rs",
        "--lines",
        "1-2",
        "--by",
        "al@example.com",
    ];

    // --expect-hash names another version.
    let mut mismatch = attach.to_vec();
    mismatch.extend(["--expect-hash", OTHER_VERSION]);
    let r = run(dir, &mismatch);
    assert_text_error(&r, "lineage attach --expect-hash");
    assert!(r.stderr.contains("--expect-hash"), "{}", r.stderr);
    mismatch.extend(["--format", "json"]);
    let r = run(dir, &mismatch);
    assert_json_error(
        &r,
        "lineage attach --expect-hash --format json",
        "lineage-attach",
        "hash_mismatch",
        "hash_mismatch",
    );

    // The store lock is held by a running process.
    hold_store_lock(dir);
    let r = run(dir, &attach);
    assert_text_error(&r, "lineage attach (locked)");
    assert!(r.stderr.contains("is held by"), "{}", r.stderr);
    let mut locked = attach.to_vec();
    locked.extend(["--format", "json"]);
    let r = run(dir, &locked);
    assert_json_error(
        &r,
        "lineage attach --format json (locked)",
        "lineage-attach",
        "busy",
        "busy",
    );
    // A command without `--format` meets the same lock: exit 2, text rule.
    let r = run(dir, &["invariant", "remove", "--id", "REQ-INV-001"]);
    assert_text_error(&r, "invariant remove (locked)");
    assert!(r.stderr.contains("is held by"), "{}", r.stderr);

    assert_eq!(
        std::fs::read(dir.join(".hueraki/store/store.txt")).expect("store"),
        before
    );
}

/// The proposal id in the JSON response of `propose --record`.
fn proposal_id(stdout: &str) -> String {
    let (_, rest) = stdout
        .split_once("\"proposal\":\"")
        .unwrap_or_else(|| panic!("no proposal id in {stdout}"));
    rest.split('"').next().expect("id").to_owned()
}

/// An `approve` or `apply` that the state of the proposal does not permit
/// is `not_permitted`, exit 2 (it was 77): `apply` before `approve`, and
/// `apply` with a wrong token. A proposal record that does not parse is
/// `malformed_input`. The fine-grained names of the proposal flow are no
/// longer a `status`.
#[test]
fn a_proposal_state_that_does_not_permit_the_call_is_not_permitted() {
    let tmp = workspace("proposal");
    let dir = tmp.path();
    let stored = run(
        dir,
        &[
            "propose",
            "ok.reqspec",
            "--claims",
            "clean.frag",
            "--record",
            "--format",
            "json",
        ],
    );
    assert_code(&stored, 0, "propose --record");
    let id = proposal_id(&stored.stdout);
    let token = format!("appr-{}", "0".repeat(64));
    let spec_before = std::fs::read(dir.join("ok.reqspec")).expect("spec");

    // apply before approve.
    let apply = ["apply", "--proposal", &id, "--token", &token];
    let r = run(dir, &apply);
    assert_text_error(&r, "apply (not approved)");
    let mut apply_json = apply.to_vec();
    apply_json.extend(["--format", "json"]);
    let r = run(dir, &apply_json);
    assert_json_error(
        &r,
        "apply --format json (not approved)",
        "apply",
        "not_permitted",
        "not_permitted",
    );
    // The envelope of the proposal flow names the proposal and the commands
    // that may be called now, after its six keys.
    assert!(
        r.stdout.contains(&format!("\"proposal\":\"{id}\"")) && r.stdout.contains("\"next\":["),
        "{}",
        r.stdout
    );

    // approve, then apply with a wrong token.
    let approved = run(
        dir,
        &[
            "approve",
            "--proposal",
            &id,
            "--by",
            "al@example.com",
            "--format",
            "json",
        ],
    );
    assert_code(&approved, 0, "approve");
    assert!(
        approved.stdout.contains("\"status\":\"approved\""),
        "{}",
        approved.stdout
    );
    let r = run(dir, &apply_json);
    assert_json_error(
        &r,
        "apply --format json (wrong token)",
        "apply",
        "not_permitted",
        "not_permitted",
    );
    // approve again: the proposal is approved already.
    let r = run(
        dir,
        &[
            "approve",
            "--proposal",
            &id,
            "--by",
            "al@example.com",
            "--format",
            "json",
        ],
    );
    assert_json_error(
        &r,
        "approve --format json (approved already)",
        "approve",
        "not_permitted",
        "not_permitted",
    );
    for old in [
        "already_approved",
        "already_applied",
        "not_approved",
        "wrong_token",
        "open_conflicts\":\"",
        "unknown_proposal",
        "malformed_proposal",
        "version_mismatch",
        "\"locked\"",
        "\"unreadable\"",
    ] {
        assert!(!r.stdout.contains(old), "`{old}` is printed: {}", r.stdout);
    }
    assert_eq!(
        std::fs::read(dir.join("ok.reqspec")).expect("spec"),
        spec_before,
        "a refused apply wrote the spec"
    );

    // A proposal record that does not parse.
    let record = dir.join(format!(".hueraki/store/proposals/{id}.proposal"));
    let record = if record.exists() {
        record
    } else {
        // The record file of the proposal, whatever its extension.
        std::fs::read_dir(dir.join(".hueraki/store/proposals"))
            .expect("proposals dir")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(&id))
            })
            .min()
            .expect("a file of the proposal")
    };
    std::fs::write(&record, "this is not a proposal record\n").expect("overwrite record");
    let r = run(dir, &apply_json);
    assert_code(&r, 2, "apply (malformed record)");
    assert!(
        r.stdout.contains("\"status\":\"malformed_input\"")
            || r.stdout.contains("\"status\":\"missing_input\""),
        "{}",
        r.stdout
    );
}

/// When `--format` itself is missing its value, is repeated or has an
/// unknown value, the text rule applies: stdout is empty and the exit is 2.
#[test]
fn a_bad_format_flag_leaves_stdout_empty_and_exits_2() {
    let tmp = workspace("format");
    let dir = tmp.path();
    let commands: &[&[&str]] = &[
        &["check", "ok.reqspec"],
        &["conflicts", "ok.reqspec"],
        &["rank", "ok.reqspec"],
        &["show", "ok.reqspec"],
        &["inbox", "ok.reqspec", "al@example.com"],
        &["lineage", "ok.reqspec", "claim:claim_a"],
        &["lineage", "--invariant", "REQ-INV-001"],
        &["invariant", "list"],
        &["check", "--coverage"],
        &["drift", "--from", "ok.reqspec", "--to", "ok.reqspec"],
        &["ingest", "--root", "reqs"],
        &["backlog", "--root", "reqs"],
        &["propose", "ok.reqspec", "--claims", "clean.frag"],
        &[
            "approve",
            "--proposal",
            "prop-0123456789abcdef0123456789abcdef",
        ],
        // An error of another class under a bad `--format` is text too.
        &["check", "missing.reqspec"],
        &["invariant", "list", "--store", "badstore"],
    ];
    let bad_formats: &[&[&str]] = &[
        &["--format"],
        &["--format", "yaml"],
        &["--format", "json", "--format", "json"],
        &["--format", "json", "--format", "text"],
    ];
    for command in commands {
        for bad in bad_formats {
            let mut args = command.to_vec();
            args.extend_from_slice(bad);
            let shown = args.join(" ");
            let r = run(dir, &args);
            assert_code(&r, 2, &shown);
            assert_eq!(r.stdout, "", "`{shown}`: stdout must be empty");
            assert!(
                r.stderr.lines().any(|line| line.starts_with("raki")),
                "`{shown}`: {:?}",
                r.stderr
            );
        }
    }
}

// ---------------------------------------------------------------------------
// A closed stdout, and a stdout that cannot be written
// ---------------------------------------------------------------------------

/// The write end of a pipe whose read end is already closed (see
/// `tests/broken_pipe.rs`): the helper child holds the only read end and is
/// gone once `wait` returned.
fn closed_pipe_writer() -> Stdio {
    let mut helper = raki_env::command()
        .arg("--version")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn helper");
    let writer = helper.stdin.take().expect("helper stdin");
    helper.wait().expect("wait for helper");
    Stdio::from(writer)
}

/// A closed stdout ends the process with 141 and nothing on stderr: in the
/// ok band, in the findings band, and when the line that cannot be written
/// is the error envelope of an exit 2.
#[test]
fn a_closed_stdout_exits_141_with_nothing_on_stderr() {
    let tmp = workspace("pipe");
    let dir = tmp.path();
    let cases: &[&[&str]] = &[
        &["--version"],
        &["help"],
        &["check", "ok.reqspec"],
        &["check", "bad.reqspec", "--format", "json"],
        &["conflicts", "conflict.reqspec"],
        &["invariant", "list"],
        &["check", "--coverage"],
    ];
    for args in cases {
        let output = raki_env::command()
            .current_dir(dir)
            .args(*args)
            .stdin(Stdio::null())
            .stdout(closed_pipe_writer())
            .stderr(Stdio::piped())
            .output()
            .expect("spawn raki");
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(output.status.code(), Some(141), "{args:?}: {stderr}");
        // `check bad.reqspec` and `check --coverage` write their findings
        // to stderr before the first stdout line; nothing is added for the
        // closed pipe.
        assert!(
            !stderr.contains("Broken pipe")
                && !stderr.contains("cannot write to stdout")
                && !stderr.contains("panicked"),
            "{args:?}: {stderr}"
        );
    }
    // The quiet cases write nothing at all to stderr.
    for args in [&["--version"][..], &["check", "ok.reqspec"]] {
        let output = raki_env::command()
            .current_dir(dir)
            .args(args)
            .stdin(Stdio::null())
            .stdout(closed_pipe_writer())
            .stderr(Stdio::piped())
            .output()
            .expect("spawn raki");
        assert_eq!(output.status.code(), Some(141), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {:?}", output.stderr);
    }
}

/// A stdout write error other than a closed pipe exits 2 (`io_error`; it
/// was 74): `/dev/full` accepts the open and fails every write.
#[test]
fn a_stdout_write_error_other_than_a_closed_pipe_exits_2() {
    let Ok(full) = std::fs::OpenOptions::new().write(true).open("/dev/full") else {
        // No `/dev/full` on this platform: nothing to test.
        return;
    };
    let tmp = workspace("full");
    let output = raki_env::command()
        .current_dir(tmp.path())
        .args(["check", "ok.reqspec"])
        .stdin(Stdio::null())
        .stdout(Stdio::from(full))
        .stderr(Stdio::piped())
        .output()
        .expect("spawn raki");
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("raki: cannot write to stdout: "),
        "{stderr}"
    );
}

/// Issue #370: the old internal flag names are no aliases any more. Each is
/// an unknown flag (exit 2, empty stdout, one `raki <command>:` line), while
/// the public names `--claims` and `--require-approved` still run.
#[test]
fn the_removed_internal_flag_names_are_unknown_flags() {
    let tmp = workspace("removed-flags");
    let dir = tmp.path();
    let fragment = run(dir, &["propose", "ok.reqspec", "--fragment", "clean.frag"]);
    assert_text_error(&fragment, "propose --fragment");
    assert!(fragment.stderr.contains("--fragment"), "{fragment:?}");
    let attested = run(dir, &["check", "ok.reqspec", "--require-attested"]);
    assert_text_error(&attested, "check --require-attested");
    assert!(
        attested.stderr.contains("--require-attested"),
        "{attested:?}"
    );

    let claims = run(dir, &["propose", "ok.reqspec", "--claims", "clean.frag"]);
    assert_code(&claims, 0, "propose --claims");
    assert!(claims.stdout.starts_with("proposed: module="), "{claims:?}");
    assert!(!claims.stdout.contains("fragment"), "{claims:?}");
    let approved = run(dir, &["check", "ok.reqspec", "--require-approved"]);
    assert_code(&approved, 2, "check --require-approved without --trust-rev");
    assert!(
        approved
            .stderr
            .contains("--require-approved requires --trust-rev"),
        "{approved:?}"
    );
}

/// `claim_lineage_attach_missing_target_is_not_found`: `lineage attach` and
/// `lineage attach --remove` answer an invariant, a span or a symbol that is
/// not there with exit 1, and under `--format json` with status `not_found`.
/// That is a finding, not a `refused` run (exit 2), and the store keeps its
/// bytes.
#[test]
fn lineage_attach_and_remove_answer_not_found_with_exit_1() {
    let tmp = workspace("attach-not-found");
    let dir = tmp.path();
    let store = dir.join(".hueraki/store/store.txt");
    let before = std::fs::read(&store).expect("store");

    let rows: [(&str, &[&str]); 4] = [
        (
            "lineage attach, unknown invariant",
            &[
                "lineage",
                "attach",
                "--invariant",
                "REQ-INV-999",
                "--file",
                "code/src/lib.rs",
                "--lines",
                "1-2",
                "--by",
                "al@example.com",
            ],
        ),
        (
            "lineage attach --symbol, symbol not in the file",
            &[
                "lineage",
                "attach",
                "--invariant",
                "REQ-INV-001",
                "--file",
                "code/src/lib.rs",
                "--symbol",
                "no_such_symbol",
                "--by",
                "al@example.com",
            ],
        ),
        (
            "lineage attach --remove, unknown invariant",
            &[
                "lineage",
                "attach",
                "--remove",
                "--invariant",
                "REQ-INV-999",
                "--file",
                "code/src/lib.rs",
                "--lines",
                "1-2",
            ],
        ),
        (
            "lineage attach --remove, no such span",
            &[
                "lineage",
                "attach",
                "--remove",
                "--invariant",
                "REQ-INV-001",
                "--file",
                "code/src/lib.rs",
                "--lines",
                "1-2",
            ],
        ),
    ];
    for (shown, args) in rows {
        // Text mode: exit 1, nothing on stdout that reads as a result.
        let text = run(dir, args);
        assert_code(&text, 1, shown);
        assert!(!text.stderr.is_empty(), "`{shown}`: stderr is empty");
        assert_eq!(
            std::fs::read(&store).expect("store"),
            before,
            "`{shown}`: the store changed"
        );

        // JSON mode: the same exit code, one envelope line, `not_found`.
        let mut json_args = args.to_vec();
        json_args.extend(["--format", "json"]);
        let json = run(dir, &json_args);
        let shown_json = format!("{shown} --format json");
        assert_code(&json, 1, &shown_json);
        assert_eq!(
            json.stdout.lines().count(),
            1,
            "`{shown_json}`: {}",
            json.stdout
        );
        assert!(
            json.stdout.contains("\"status\":\"not_found\""),
            "`{shown_json}`: {}",
            json.stdout
        );
        assert!(
            !json.stdout.contains("\"status\":\"refused\""),
            "`{shown_json}`: {}",
            json.stdout
        );
        assert_eq!(
            std::fs::read(&store).expect("store"),
            before,
            "`{shown_json}`: the store changed"
        );
    }
}
