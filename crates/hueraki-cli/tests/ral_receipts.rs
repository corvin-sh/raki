//! Process tests for RAL receipt-backed lineage (#10) and coverage (#12).
//! The fixture directories contain genuine ralc receipts (the unnecessary
//! model probes and stderr files are omitted); tests never invoke ralc.

#![forbid(unsafe_code)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
const ID: &str = "INV-1";
const BY: &str = "sam@example.com";

struct Workspace(PathBuf);

impl Workspace {
    fn new(tag: &str, fixture: &str, assertion: &str) -> Self {
        let ws = Self::empty(tag, fixture, assertion);
        ws.receipt(fixture, 1);
        ws
    }

    fn empty(tag: &str, fixture: &str, assertion: &str) -> Self {
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("raki-ral-{tag}-{}-{seq}", std::process::id()));
        std::fs::create_dir(&root).expect("create isolated workspace");
        let ws = Self(root);
        ws.source(fixture);
        ws.spec(assertion);
        ws.write("docs/policy.md", "policy\n");
        let added = ws.run(&[
            "invariant",
            "add",
            "--id",
            ID,
            "--claim",
            "claim_link",
            "--title",
            "RAL link",
            "--spec",
            "spec/s.reqspec",
        ]);
        assert_eq!(added.code, 0, "{added:?}");
        ws
    }

    fn file(&self, relative: &str) -> PathBuf {
        self.0.join(relative)
    }

    fn write(&self, relative: &str, content: &str) {
        let path = self.file(relative);
        std::fs::create_dir_all(path.parent().expect("file parent")).expect("create parent");
        std::fs::write(path, content).expect("write workspace file");
    }

    fn source(&self, fixture: &str) {
        let from = fixture_dir(fixture).join("source.ral");
        let source = std::fs::read_to_string(from).expect("receipt source");
        self.write("program.ral", &source);
    }

    fn spec(&self, assertion: &str) {
        self.table_spec("ResetLink", assertion);
    }

    fn table_spec(&self, table: &str, assertion: &str) {
        self.write(
            "spec/s.reqspec",
            &format!(
                "module accounts\n\
                 person sam {{\n  email = \"{BY}\"\n}}\n\
                 priority P0 = 0\n\
                 source note = markdown(\"docs/policy.md\") lines 1..1\n\
                 term ResetLink owner sam \"A reset link.\"\n  attr valid_minutes : Integer\n\
                 term Inventory owner sam \"An inventory.\"\n  attr stock : Integer\n  attr status : String\n\
                 term Tasks owner sam \"A task.\"\n  attr assignee : Integer\n  attr status : String\n\
                 term Account owner sam \"An account.\"\n  attr balance : Integer\n\
                 policy link\n  owner sam\n  priority P0\n  status proposed\n  source note\n{{\n  forall l : accounts.{table}\n  {assertion}\n}}\n"
            ),
        );
    }

    /// Put a real receipt under a deterministic name. Its source and proof
    /// files are unchanged; only the outer directory name is normalized so
    /// an additional receipt can deterministically supersede it.
    fn receipt(&self, fixture: &str, sequence: u32) -> PathBuf {
        let destination = self.file(&format!("receipts/program.ral.check-1-{sequence:019}"));
        copy_tree(&fixture_dir(fixture), &destination);
        destination
    }

    fn attach(&self, path: &str) -> Run {
        self.run(&[
            "lineage",
            "attach",
            "--invariant",
            ID,
            "--file",
            "program.ral",
            "--obligation",
            path,
            "--ral-receipts",
            "receipts",
            "--by",
            BY,
        ])
    }

    fn store(&self) -> String {
        std::fs::read_to_string(self.file(".hueraki/store/store.txt")).expect("store")
    }

    fn coverage(&self, strict: bool) -> Run {
        let mut args = vec!["check", "--coverage", "--ral-receipts", "receipts"];
        if strict {
            args.push("--strict");
        }
        args.extend(["--spec", "spec/s.reqspec", "--format", "json"]);
        self.run(&args)
    }

    fn discharge(&self) -> Run {
        self.run(&[
            "check",
            "--coverage",
            "--strict",
            "--require-discharge",
            "--claim",
            "claim_link",
            "--spec",
            "spec/s.reqspec",
            "--ral-receipts",
            "receipts",
            "--format",
            "json",
        ])
    }

    fn run(&self, args: &[&str]) -> Run {
        self.run_path(args, None)
    }

    fn run_path(&self, args: &[&str], path: Option<&Path>) -> Run {
        let mut command = Command::new(env!("CARGO_BIN_EXE_raki"));
        command.current_dir(&self.0).args(args);
        if let Some(path) = path {
            command.env("PATH", path);
        }
        let output = command.output().expect("spawn raki");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
            stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
        }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug)]
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn fixture_dir(name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ral");
    let prefix = format!("{name}.ral.check-");
    let matches: Vec<_> = std::fs::read_dir(root)
        .expect("receipt fixtures")
        .map(|entry| entry.expect("fixture entry").path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
        })
        .collect();
    assert_eq!(matches.len(), 1, "one real receipt fixture named {name}");
    matches.into_iter().next().expect("receipt directory")
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create receipt directory");
    for entry in std::fs::read_dir(from).expect("read receipt directory") {
        let entry = entry.expect("receipt entry");
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy real receipt file");
        }
    }
}

fn linked_query(receipt: &Path, number: &str, extension: &str) -> PathBuf {
    let run = std::fs::read_dir(receipt.join("proofs"))
        .expect("proofs")
        .map(|entry| entry.expect("proof entry").path())
        .find(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("run-")
        })
        .expect("proof run");
    run.join(format!("{number}.{extension}"))
}

fn assert_attach_ok(ws: &Workspace, path: &str) {
    let attached = ws.attach(path);
    assert_eq!(attached.code, 0, "{path}: {attached:?}");
    assert!(
        attached.stdout.contains("proposed → implemented"),
        "{path}: {attached:?}"
    );
    let store = ws.store();
    assert!(store.contains("status: implemented"), "{store}");
    assert!(store.contains("anchor: obligation\n"), "{store}");
    assert!(store.contains(&format!("obligation: {path}\n")), "{store}");
    assert!(store.contains("file: program.ral\n"), "{store}");
    assert!(
        store.contains("receipt: program.ral.check-1-0000000000000000001\n"),
        "{store}"
    );
}

fn mcp_call(
    stdin: &mut ChildStdin,
    stdout: &mut BufReader<ChildStdout>,
    id: u32,
    arguments: &str,
) -> String {
    writeln!(
        stdin,
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"tools/call\",\"params\":{{\"name\":\"lineage_attach\",\"arguments\":{arguments}}}}}"
    )
    .expect("MCP request");
    stdin.flush().expect("MCP flush");
    let mut response = String::new();
    stdout.read_line(&mut response).expect("MCP response");
    assert!(!response.is_empty(), "MCP server closed");
    response
}

fn assert_state(ws: &Workspace, state: &str, detail: &str) -> Run {
    let report = ws.coverage(true);
    assert!(
        report.stdout.contains(&format!("\"state\":\"{state}\"")),
        "{report:?}"
    );
    assert!(report.stdout.contains(detail), "{report:?}");
    if state == "ok" {
        assert_eq!(report.code, 0, "{report:?}");
    } else {
        assert_eq!(report.code, 1, "{report:?}");
    }
    report
}

#[test]
fn attaches_all_six_path_forms_including_function_requires_and_unassigned_fields() {
    let cases = [
        ("Inventory.stock", 11),
        ("Inventory.total", 13),
        ("Inventory.invariant.conservation", 15),
        ("Inventory.reserve.ensure.debited", 20),
        ("Inventory.reserve.require.positive", 17),
        ("Inventory.reserve.require.enough", 19),
        ("Inventory.close.require.open2", 25),
        ("Inventory.close.ensure.closed", 26),
        ("remaining.require.positive", 5),
        ("remaining.ensure.nonnegative", 6),
    ];
    for (path, line) in cases {
        let ws = Workspace::new(path, "all", "must l.valid_minutes <= 60");
        assert_attach_ok(&ws, path);
        let store = ws.store();
        assert!(
            store.contains(&format!("line-start: {line}\nline-end: {line}\n")),
            "{path}: {store}"
        );
    }
}

#[test]
fn attach_refusals_do_not_change_store_and_lineage_lists_both_directions() {
    let missing = Workspace::empty("no-receipt", "taut", "must l.valid_minutes <= 60");
    let before = missing.store();
    let run = missing.attach("ResetLink.valid_minutes");
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(missing.store(), before);

    let rejected = Workspace::new("rejected-attach", "bad", "must l.valid_minutes <= 60");
    let before = rejected.store();
    let run = rejected.attach("ResetLink.valid_minutes");
    assert_eq!(run.code, 1, "{run:?}");
    assert!(
        run.stderr.contains("receipt") || run.stderr.contains("unproved"),
        "{run:?}"
    );
    assert_eq!(rejected.store(), before);

    for defect in ["manifest", "saved-verdict", "saved-query"] {
        let ws = Workspace::new(defect, "taut", "must l.valid_minutes <= 60");
        let before = ws.store();
        let receipt = ws.file("receipts/program.ral.check-1-0000000000000000001");
        match defect {
            "manifest" => std::fs::remove_file(receipt.join("proofs/obligations.json"))
                .expect("remove manifest from private copy"),
            "saved-verdict" => {
                std::fs::write(linked_query(&receipt, "00003", "stdout"), "unknown\n")
                    .expect("corrupt saved verdict in private copy")
            }
            "saved-query" => std::fs::remove_file(linked_query(&receipt, "00003", "smt2"))
                .expect("remove query from private copy"),
            _ => unreachable!(),
        }
        let run = ws.attach("ResetLink.extend.require.room");
        assert_eq!(run.code, 1, "{defect}: {run:?}");
        assert_eq!(ws.store(), before, "{defect}: refused attach wrote a span");
    }

    let ws = Workspace::new("listing", "taut", "must l.valid_minutes <= 60");
    let before = ws.store();
    let wrong = ws.attach("ResetLink.valid_for_secs");
    assert_eq!(wrong.code, 1, "{wrong:?}");
    assert!(wrong.stderr.contains("valid_minutes"), "{wrong:?}");
    assert_eq!(ws.store(), before);
    assert_attach_ok(&ws, "ResetLink.valid_minutes");
    let store = ws.store();
    assert!(store.contains("line-start: 4\nline-end: 4\n"), "{store}");
    let listing = ws.run(&["lineage", "--invariant", ID]);
    assert_eq!(listing.code, 0, "{listing:?}");
    assert!(
        listing
            .stdout
            .contains("obligation=ResetLink.valid_minutes"),
        "{listing:?}"
    );
    assert!(
        listing
            .stdout
            .contains("receipt=program.ral.check-1-0000000000000000001"),
        "{listing:?}"
    );
    let by_file = ws.run(&["lineage", "--file", "program.ral"]);
    assert_eq!(by_file.code, 0, "{by_file:?}");
    assert!(by_file.stdout.contains(ID), "{by_file:?}");
}

#[test]
fn invalid_anchor_pairs_and_mutually_exclusive_flags_are_refused() {
    let ws = Workspace::new("anchor-errors", "taut", "must l.valid_minutes <= 60");
    assert_attach_ok(&ws, "ResetLink.valid_minutes");
    let original = ws.store();
    for flags in [vec!["--lines", "4-4"], vec!["--symbol", "ResetLink"]] {
        let mut args = vec![
            "lineage",
            "attach",
            "--invariant",
            ID,
            "--file",
            "program.ral",
            "--obligation",
            "ResetLink.valid_minutes",
            "--ral-receipts",
            "receipts",
            "--by",
            BY,
        ];
        args.extend(flags);
        let run = ws.run(&args);
        assert_eq!(run.code, 2, "{run:?}");
        assert_eq!(ws.store(), original);
    }
    for malformed in [
        original.replace("obligation: ResetLink.valid_minutes\n", ""),
        original.replace("anchor: obligation\n", ""),
    ] {
        assert_ne!(malformed, original);
        ws.write(".hueraki/store/store.txt", &malformed);
        for args in [
            vec!["lineage", "--invariant", ID],
            vec!["check", "--coverage", "--spec", "spec/s.reqspec"],
            vec!["invariant", "list"],
        ] {
            let run = ws.run(&args);
            assert_eq!(run.code, 2, "{args:?}: {run:?}");
            assert!(
                run.stderr.contains("obligation") || run.stdout.contains("obligation"),
                "{run:?}"
            );
        }
    }
}

#[test]
fn coverage_n1_n2_n3_and_typed_receipt_follow_the_actual_field_range() {
    let ws = Workspace::new("bounds", "taut", "must l.valid_minutes <= 60");
    assert_attach_ok(&ws, "ResetLink.valid_minutes");
    let ok = assert_state(&ws, "ok", "discharges");
    assert!(ok.stdout.contains("claim proposed"), "{ok:?}");
    assert!(
        ok.stdout
            .contains("\"obligation\":\"ResetLink.valid_minutes\""),
        "{ok:?}"
    );
    assert!(ok.stdout.contains("\"receipt\":"), "{ok:?}");
    assert!(ok.stdout.contains("\"verdict\":"), "{ok:?}");
    assert!(ok.stdout.contains("\"replayed\":true"), "{ok:?}");

    ws.source("wide");
    ws.receipt("wide", 2);
    assert_state(&ws, "broken", "bound"); // N2: 36000 > 60

    ws.source("renamed");
    ws.receipt("renamed", 3);
    let missing = assert_state(&ws, "broken", "no such field"); // N1
    assert!(missing.stdout.contains("valid_for_secs"), "{missing:?}");

    let typed = Workspace::new("typed", "links", "must l.valid_minutes <= 60");
    assert_attach_ok(&typed, "ResetLink.valid_minutes");
    assert_state(&typed, "ok", "discharges");
}

#[test]
fn coverage_n4_n5_n6_n8_n9_n10_have_distinct_reasons() {
    let changed = Workspace::new("changed", "taut", "must l.valid_minutes <= 60");
    assert_attach_ok(&changed, "ResetLink.valid_minutes");
    changed.write("program.ral", "// edited after the check\n");
    let stale = assert_state(&changed, "changed", "ralc check"); // N4
    assert!(!stale.stdout.contains("\"state\":\"ok\""), "{stale:?}");

    let renamed = Workspace::new("renamed-obligation", "taut", "must l.valid_minutes <= 60");
    assert_attach_ok(&renamed, "ResetLink.extend.require.room");
    renamed.source("renamed-require");
    renamed.receipt("renamed-require", 2);
    let no_longer_there = assert_state(&renamed, "broken", "no such obligation"); // N5
    assert!(
        no_longer_there.stdout.contains("cap"),
        "{no_longer_there:?}"
    );

    let rejected = Workspace::new("rejected-coverage", "taut", "must l.valid_minutes <= 60");
    assert_attach_ok(&rejected, "ResetLink.valid_minutes");
    rejected.source("bad");
    rejected.receipt("bad", 2);
    assert_state(&rejected, "broken", "unproved"); // N6

    let unknown = Workspace::new("unknown-claim", "taut", "must l.valid_minutes <= 60");
    assert_attach_ok(&unknown, "ResetLink.valid_minutes");
    unknown.spec("must l.valid_minutes <= 59");
    // The policy name changed, so the former claim id no longer exists.
    let no_claim = unknown.file("spec/s.reqspec");
    let old = std::fs::read_to_string(&no_claim).expect("spec");
    std::fs::write(&no_claim, old.replace("policy link\n", "policy another\n"))
        .expect("replace policy");
    assert_state(&unknown, "broken", "claim"); // N8

    let no_manifest = Workspace::new("no-manifest", "taut", "must l.valid_minutes <= 60");
    assert_attach_ok(&no_manifest, "ResetLink.valid_minutes");
    std::fs::remove_file(
        no_manifest
            .file("receipts/program.ral.check-1-0000000000000000001/proofs/obligations.json"),
    )
    .expect("remove manifest from private copy");
    assert_state(&no_manifest, "broken", "unproved"); // N9

    let unrelated = Workspace::new("unrelated", "taut", "must l.valid_minutes <= 60");
    assert_attach_ok(&unrelated, "ResetLink.extend.ensure.trivial");
    assert_state(&unrelated, "broken", "names"); // N10
}

#[test]
fn strict_replay_detects_changed_query_but_corrupt_saved_verdict_is_always_rejected() {
    let ws = Workspace::new("query", "taut", "must l.valid_minutes <= 60");
    assert_attach_ok(&ws, "ResetLink.extend.require.room");
    let receipt = ws.file("receipts/program.ral.check-1-0000000000000000001");
    assert_state(&ws, "ok", "enforces (declared)");
    let query = linked_query(&receipt, "00003", "smt2");
    let original = std::fs::read_to_string(&query).expect("linked SMT query");
    assert!(original.contains("(check-sat)"), "{original}");
    std::fs::write(
        &query,
        original.replace("(check-sat)", "(assert false)\n(check-sat)"),
    )
    .expect("change private query, not its saved verdict");
    let without_strict = ws.coverage(false);
    assert_eq!(without_strict.code, 0, "{without_strict:?}");
    assert!(
        without_strict.stdout.contains("\"state\":\"ok\""),
        "{without_strict:?}"
    );
    assert_state(&ws, "broken", "unproved"); // N7: actual unsat, saved sat

    // Unlike the changed query, an invalid saved verdict is not an accepted
    // receipt even without --strict (#10 rule 2). Test both modes explicitly.
    std::fs::write(&query, original).expect("restore private query");
    for corrupt in ["unknown\n", "unsat\n"] {
        std::fs::write(linked_query(&receipt, "00003", "stdout"), corrupt)
            .expect("corrupt saved verdict");
        for strict in [false, true] {
            let report = ws.coverage(strict);
            assert!(report.stdout.contains("\"state\":\"broken\""), "{report:?}");
            assert!(report.stdout.contains("unproved"), "{report:?}");
        }
    }
}

#[test]
fn missing_saved_query_and_newest_rejected_receipt_are_not_accepted() {
    let ws = Workspace::new("missing-query", "taut", "must l.valid_minutes <= 60");
    assert_attach_ok(&ws, "ResetLink.extend.require.room");
    let receipt = ws.file("receipts/program.ral.check-1-0000000000000000001");
    std::fs::remove_file(linked_query(&receipt, "00003", "stdout"))
        .expect("remove saved query verdict");
    for strict in [false, true] {
        let report = ws.coverage(strict);
        assert!(report.stdout.contains("\"state\":\"broken\""), "{report:?}");
        assert!(report.stdout.contains("unproved"), "{report:?}");
    }
    let rejected = Workspace::new("newest-rejected", "taut", "must l.valid_minutes <= 60");
    assert_attach_ok(&rejected, "ResetLink.valid_minutes");
    rejected.source("bad");
    rejected.receipt("bad", 2);
    assert_state(&rejected, "broken", "unproved");
}

#[test]
fn must_not_is_the_complement_and_unproved_bounds_are_not_discharge() {
    let ws = Workspace::new("must-not", "taut", "must_not l.valid_minutes == 1440");
    assert_attach_ok(&ws, "ResetLink.valid_minutes");
    for (assertion, state) in [
        ("must l.valid_minutes <= 60", "ok"),
        ("must l.valid_minutes < 60", "broken"),
        ("must l.valid_minutes < 61", "ok"),
        ("must l.valid_minutes >= 0", "ok"),
        ("must l.valid_minutes > 0", "broken"),
        ("must l.valid_minutes != 61", "ok"),
        ("must l.valid_minutes != 60", "broken"),
        ("must_not l.valid_minutes == 1440", "ok"),
        ("must_not l.valid_minutes <= 60", "broken"),
        ("must_not l.valid_minutes > 60", "ok"),
        ("must_not l.valid_minutes >= 0", "broken"),
    ] {
        ws.spec(assertion);
        assert_state(
            &ws,
            state,
            if state == "ok" { "discharges" } else { "bound" },
        );
    }
}

#[test]
fn strict_with_no_z3_is_a_usage_error_even_for_an_accepted_receipt() {
    let ws = Workspace::new("no-z3", "taut", "must l.valid_minutes <= 60");
    assert_attach_ok(&ws, "ResetLink.extend.require.room");
    let empty_path = ws.file("empty-path");
    std::fs::create_dir(&empty_path).expect("empty PATH directory");
    let run = ws.run_path(
        &[
            "check",
            "--coverage",
            "--strict",
            "--ral-receipts",
            "receipts",
            "--spec",
            "spec/s.reqspec",
        ],
        Some(&empty_path),
    );
    assert_eq!(run.code, 2, "{run:?}");
    assert!(
        run.stderr.contains("z3") || run.stdout.contains("z3"),
        "{run:?}"
    );
}

#[test]
fn relational_discharge_proves_exact_bounds_and_rejects_weaker_predicates() {
    // At stock=58, reserved=0 and buffer=2 both conservation and balanced
    // hold. A bound of 57 is false. Without buffer>=2, stock=60 is possible.
    for (path, scope) in [
        ("Inventory.invariant.conservation", "relational invariant"),
        (
            "Inventory.reserve.ensure.balanced",
            "relational postcondition only",
        ),
    ] {
        let ws = Workspace::new("relational", "ledger", "must l.stock <= 58");
        ws.table_spec("Inventory", "must l.stock <= 58");
        assert_attach_ok(&ws, path);
        assert_state(&ws, "ok", "enforces (declared)");
        for (claim, code) in [
            ("must l.stock <= 58", 0),
            ("must l.stock <= 57", 1),
            ("must_not l.stock > 58", 0),
            ("must_not l.stock >= 58", 1),
            ("must l.stock != 59", 0),
            ("must l.stock == 58", 1),
            ("must l.stock >= 0", 1), // guaranteed only by stock's own type
            ("must l.stock < 59", 0),
        ] {
            ws.table_spec("Inventory", claim);
            let result = ws.discharge();
            assert_eq!(result.code, code, "{path}: {claim}: {result:?}");
            if code == 0 {
                assert!(result.stdout.contains(scope), "{result:?}");
                assert!(result.stdout.contains("\"replayed\":true"), "{result:?}");
            } else {
                assert!(result.stdout.contains("does not imply"), "{result:?}");
            }
        }
    }
}

#[test]
fn relational_discharge_refuses_prestate_cancellation_and_type_only_evidence() {
    for (label, claim, reason) in [
        ("weak", "must l.stock <= 58", "does not imply"),
        ("cancel", "must l.stock <= 1000", "does not imply"),
        (
            "old",
            "must l.stock <= 60",
            "unsupported relational predicate",
        ),
        (
            "balanced",
            "must l.stock <= 58\n  where l.stock > 0",
            "guard",
        ),
        ("balanced", "must l.stock == ample", "integer claim"),
        ("balanced", "must l.status <= 58", "does not declare"),
    ] {
        let ws = Workspace::new("unrelated", "ledger", "must l.stock <= 58");
        ws.table_spec("Inventory", claim);
        assert_attach_ok(&ws, &format!("Inventory.reserve.ensure.{label}"));
        let report = ws.discharge();
        assert_eq!(report.code, 1, "{label}: {report:?}");
        assert!(report.stdout.contains(reason), "{label}: {report:?}");
    }
}

#[test]
fn guarded_task_assignment_proves_only_the_selected_states() {
    let ws = Workspace::new("tasks", "agent-tasks", "must l.assignee == 0");
    ws.table_spec("Tasks", "where l.status == Open\n  must l.assignee == 0");
    assert_attach_ok(&ws, "Tasks.invariant.assignment");
    for (guard, claim, expected) in [
        ("== Open", "must l.assignee == 0", 0),
        ("!= Open", "must l.assignee > 0", 0),
        ("== Claimed", "must_not l.assignee == 0", 0),
        ("== Done", "must l.assignee >= 1", 0),
        ("== Failed", "must l.assignee > 0", 0),
        ("== Claimed", "must l.assignee > 1", 1),
        ("== Open", "must l.assignee > 0", 1),
        ("!= Done", "must l.assignee > 0", 1),
    ] {
        ws.table_spec("Tasks", &format!("where l.status {guard}\n  {claim}"));
        let report = ws.discharge();
        assert_eq!(report.code, expected, "{guard}: {report:?}");
        if expected == 0 {
            assert!(
                report.stdout.contains("discharges (relational invariant)"),
                "{report:?}"
            );
            assert!(report.stdout.contains("\"replayed\":true"), "{report:?}");
        } else {
            assert!(report.stdout.contains("does not imply"), "{report:?}");
        }
    }
    for (condition, reason) in [
        ("l.status == Missing", "unknown guard variant"),
        ("l.assignee == Open", "enum field"),
        ("l.other == Open", "absent from predicate"),
    ] {
        ws.table_spec(
            "Tasks",
            &format!("where {condition}\n  must l.assignee == 0"),
        );
        let report = ws.discharge();
        assert_eq!(report.code, 1, "{report:?}");
        assert!(report.stdout.contains(reason), "{report:?}");
    }
}

#[test]
fn relational_discharge_uses_other_fields_domains_on_ordinary_receipts() {
    let ws = Workspace::new("ordinary", "all", "must l.stock <= 1000000");
    ws.table_spec("Inventory", "must l.stock <= 1000000");
    assert_attach_ok(&ws, "Inventory.invariant.conservation");
    let report = ws.discharge();
    assert_eq!(report.code, 0, "{report:?}");
    assert!(
        report.stdout.contains("discharges (relational invariant)"),
        "{report:?}"
    );
    ws.table_spec("Inventory", "must l.stock <= 999999");
    let report = ws.discharge();
    assert_eq!(report.code, 1, "{report:?}");
    assert!(report.stdout.contains("does not imply"), "{report:?}");
}

#[test]
fn transition_bounds_use_distinct_input_output_and_parameter_domains() {
    // credit(50,50) reaches 100. reserve(1,1) reaches 0; reserve(1000000,1)
    // reaches 999999, and the positive-quantity guard excludes 1000000.
    for (fixture, table, path, cases) in [
        (
            "ensured-transfer",
            "Account",
            "Account.credit.ensure.credited",
            [
                ("must l.balance <= 100", 0),
                ("must l.balance <= 99", 1),
                ("must l.balance >= 0", 0),
                ("must l.balance > 0", 1),
                ("must_not l.balance > 100", 0),
                ("must l.balance == 100", 1),
            ],
        ),
        (
            "all",
            "Inventory",
            "Inventory.reserve.ensure.debited",
            [
                ("must l.stock >= 0", 0),
                ("must l.stock > 0", 1),
                ("must l.stock <= 999999", 0),
                ("must l.stock <= 999998", 1),
                ("must_not l.stock >= 1000000", 0),
                ("must l.stock == 0", 1),
            ],
        ),
    ] {
        let ws = Workspace::new("two-state", fixture, cases[0].0);
        ws.table_spec(table, cases[0].0);
        assert_attach_ok(&ws, path);
        assert_state(&ws, "ok", "enforces (declared)");
        for (claim, code) in cases {
            ws.table_spec(table, claim);
            let report = ws.discharge();
            assert_eq!(report.code, code, "{claim}: {report:?}");
            if code == 0 {
                assert!(
                    report
                        .stdout
                        .contains("discharges (relational postcondition only)"),
                    "{report:?}"
                );
                assert!(report.stdout.contains("\"replayed\":true"), "{report:?}");
            } else {
                assert!(report.stdout.contains("does not imply"), "{report:?}");
            }
        }
    }
}

#[test]
fn transition_bounds_replay_the_same_guard_and_postcondition() {
    let claim = "must l.balance <= 100";
    let ws = Workspace::new("guard-replay", "ensured-transfer", claim);
    ws.table_spec("Account", claim);
    assert_attach_ok(&ws, "Account.credit.ensure.credited");
    let receipt = ws.file("receipts/program.ral.check-1-0000000000000000001");
    let guard = linked_query(&receipt, "00003", "smt2");
    let original = std::fs::read_to_string(&guard).unwrap();
    for (from, to, why) in [
        (
            "Account.credit guard domain",
            "Account.deposit guard domain",
            "missing transition",
        ),
        ("line 12:", "line 13:", "mismatched transition"),
        (
            "(check-sat)",
            "(assert false)\n(check-sat)",
            "returned `unsat`",
        ),
    ] {
        std::fs::write(&guard, original.replace(from, to)).unwrap();
        let report = ws.discharge();
        assert_eq!(report.code, 1, "{report:?}");
        assert!(report.stdout.contains(why), "{report:?}");
    }
    std::fs::write(&guard, original).unwrap();
    let post = linked_query(&receipt, "00007", "smt2");
    let smt = std::fs::read_to_string(&post).unwrap();
    std::fs::write(&post, smt.replacen("(assert (not ", "(assert (or true ", 1)).unwrap();
    let report = ws.discharge();
    assert_eq!(report.code, 1, "{report:?}");
    assert!(report.stdout.contains("returned `sat`"), "{report:?}");
}

#[test]
fn discharge_compares_the_entire_predicate_not_the_label_or_transition_guard() {
    for (name, assertion, expected) in [
        ("bounded", "must l.valid_minutes <= 59", 0),
        ("bounded", "must l.valid_minutes <= 58", 1),
        ("interval", "must_not l.valid_minutes >= 60", 0),
        ("interval", "must_not l.valid_minutes >= 59", 1),
        ("weak", "must l.valid_minutes <= 60", 1),
        ("reflexive", "must l.valid_minutes <= 60", 1),
    ] {
        let ws = Workspace::new(name, "entails", assertion);
        assert_attach_ok(&ws, &format!("ResetLink.issue.ensure.{name}"));
        assert_state(&ws, "ok", "enforces (declared)");
        let result = ws.discharge();
        assert_eq!(result.code, expected, "{name} {assertion} {result:?}");
        if expected == 0 {
            assert!(
                result.stdout.contains("discharges (postcondition only)"),
                "{result:?}"
            );
            assert!(result.stdout.contains("\"replayed\":true"), "{result:?}");
        } else {
            assert!(result.stdout.contains("discharge:"), "{result:?}");
            assert!(
                result.stdout.contains("\"coverage\":\"open\""),
                "{result:?}"
            );
        }
    }
}

#[test]
fn discharge_replays_preservation_and_rejects_prestate_stale_or_tampered_evidence() {
    let ws = Workspace::new("cap", "preserves", "must l.valid_minutes <= 60");
    assert_attach_ok(&ws, "ResetLink.invariant.cap");
    let result = ws.discharge();
    assert_eq!(result.code, 0, "{result:?}");
    assert!(
        result.stdout.contains("discharges (invariant)"),
        "{result:?}"
    );
    ws.source("entails");
    assert_eq!(ws.discharge().code, 1);
    ws.source("preserves");
    let receipt = ws.file("receipts/program.ral.check-1-0000000000000000001");
    let query = linked_query(&receipt, "00008", "smt2");
    let original = std::fs::read_to_string(&query).unwrap();
    std::fs::write(&query, format!("{original}\n")).unwrap();
    let corrupt = ws.discharge();
    assert_eq!(corrupt.code, 1, "{corrupt:?}");
    assert!(corrupt.stdout.contains("digest mismatch"), "{corrupt:?}");
    for (fixture, label) in [
        ("preserves", "issue.ensure.prior"),
        ("taut", "extend.require.room"),
    ] {
        let pre = Workspace::new("pre", fixture, "must l.valid_minutes <= 60");
        assert_attach_ok(&pre, &format!("ResetLink.{label}"));
        assert_eq!(pre.discharge().code, 1);
    }
}

#[test]
fn discharge_requires_a_selected_claim_and_real_obligation() {
    let ws = Workspace::new("only-line", "links", "must l.valid_minutes <= 60");
    let attached = ws.run(&[
        "lineage",
        "attach",
        "--invariant",
        ID,
        "--file",
        "program.ral",
        "--lines",
        "1-1",
        "--by",
        BY,
    ]);
    assert_eq!(attached.code, 0, "{attached:?}");
    let missing = ws.discharge();
    assert_eq!(missing.code, 1, "{missing:?}");
    assert!(
        missing.stderr.contains("no discharged RAL implementation"),
        "{missing:?}"
    );
    let field = ws.attach("ResetLink.valid_minutes");
    assert_eq!(field.code, 0, "{field:?}");
    let args = [
        "check",
        "--coverage",
        "--require-discharge",
        "--spec",
        "spec/s.reqspec",
        "--ral-receipts",
        "receipts",
        "--strict",
        "--all-claims",
    ];
    assert_eq!(ws.run(&args).code, 0);
    for omit in ["--strict", "--all-claims"] {
        let incomplete = args
            .iter()
            .copied()
            .filter(|s| *s != omit)
            .collect::<Vec<_>>();
        assert_eq!(ws.run(&incomplete).code, 2);
    }
    assert_eq!(ws.run_path(&args, Some(&ws.0)).code, 2);
}

#[test]
fn mcp_discharge_refuses_a_proved_tautology() {
    let ws = Workspace::new("mcp-discharge", "entails", "must l.valid_minutes <= 60");
    assert_attach_ok(&ws, "ResetLink.issue.ensure.reflexive");
    let mut child = Command::new(env!("CARGO_BIN_EXE_raki"))
        .arg("mcp")
        .current_dir(&ws.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    for (id, require, status) in [(1, false, "ok"), (2, true, "findings")] {
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"check","arguments":{{"spec":"spec/s.reqspec","coverage":true,"strict":true,"claim":"claim_link","ral_receipts":"receipts","require_discharge":{require}}}}}}}"#).unwrap();
        stdin.flush().unwrap();
        let mut response = String::new();
        stdout.read_line(&mut response).unwrap();
        assert!(
            response.contains(&format!(r#"\"status\":\"{status}\""#)),
            "{response}"
        );
    }
    drop(stdin);
    assert!(child.wait().unwrap().success());
}

#[test]
fn mcp_attaches_an_obligation_and_rejects_multiple_anchors() {
    let ws = Workspace::new("mcp", "taut", "must l.valid_minutes <= 60");
    let mut child = Command::new(env!("CARGO_BIN_EXE_raki"))
        .arg("mcp")
        .current_dir(&ws.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn MCP server");
    let mut stdin = child.stdin.take().expect("MCP stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("MCP stdout"));
    let base = format!("\"invariant\":\"{ID}\",\"file\":\"program.ral\",\"by\":\"{BY}\",\"obligation\":\"ResetLink.valid_minutes\",\"ral_receipts\":\"receipts\",\"idempotency_key\":\"obligation-attach-1\"");
    let attached = mcp_call(&mut stdin, &mut stdout, 1, &format!("{{{base}}}"));
    assert!(attached.contains("\"isError\":false"), "{attached}");
    assert!(ws.store().contains("obligation: ResetLink.valid_minutes\n"));
    let before = ws.store();
    for (id, other) in [(2, "\"lines\":\"4-4\""), (3, "\"symbol\":\"ResetLink\"")] {
        let refused = mcp_call(&mut stdin, &mut stdout, id, &format!("{{{base},{other}}}"));
        assert!(refused.contains("\"code\":-32602"), "{refused}");
        assert_eq!(ws.store(), before, "refused MCP call wrote a span");
    }
    drop(stdin);
    assert_eq!(child.wait().expect("MCP exit").code(), Some(0));
}
