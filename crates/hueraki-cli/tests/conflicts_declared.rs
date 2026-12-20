//! Process tests for the solver commands and claim status (ADR-0005),
//! written for self-reversal step 6, batch 9 (issue #251). They assert what
//! the binary does today and change no behaviour.
//!
//! | Claim | Test |
//! |---|---|
//! | `claim_status_filter_covers_all_solver_commands` | [`every_solver_command_drops_the_conflict_of_an_inactive_claim`] |
//! | `claim_inactive_status_claim_is_not_solved` | [`every_solver_command_drops_the_conflict_of_an_inactive_claim`] |
//! | `claim_inactive_claims_text_line_goes_to_stderr` | [`the_inactive_note_is_one_stderr_line_and_stdout_is_that_of_the_spec_without_the_claim`] |
//! | `claim_inactive_claim_is_left_out_whole` | [`an_inactive_claim_with_an_unsupported_operator_leaves_the_result_sat`] |
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! on spec files in a temporary directory. No external test crates.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

const INACTIVE: [&str; 3] = ["rejected", "superseded", "waived"];
const ACTIVE: [&str; 2] = ["proposed", "accepted"];

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A new empty directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-conflicts-declared-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        TempDir(dir)
    }

    fn write(&self, name: &str, text: &str) -> String {
        let path = self.0.join(name);
        std::fs::write(&path, text).expect("write temp file");
        path.to_str().expect("utf-8 temp path").to_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const HEAD: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
priority P1 = 1\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n";

/// `claim_a` (P0, proposed) with `line_a`.
fn claim_a(line_a: &str) -> String {
    format!(
        "requirement a\n  owner al\n  priority P0\n  source pol\n  status proposed\n{{\n  subject s.t\n  {line_a}\n}}\n"
    )
}

/// `claim_b` (P1, `status_b`) with `line_b`.
fn claim_b(line_b: &str, status_b: &str) -> String {
    format!(
        "requirement b\n  owner al\n  priority P1\n  source pol\n  status {status_b}\n{{\n  subject s.t\n  {line_b}\n}}\n"
    )
}

fn two(line_a: &str, line_b: &str, status_b: &str) -> String {
    format!("{HEAD}{}{}", claim_a(line_a), claim_b(line_b, status_b))
}

fn one(line_a: &str) -> String {
    format!("{HEAD}{}", claim_a(line_a))
}

fn raki(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .output()
        .expect("run raki")
}

fn code(output: &Output) -> i32 {
    output.status.code().expect("raki exited with a code")
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("utf-8 stdout")
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("utf-8 stderr")
}

/// The stderr line of the text mode for one inactive claim, `claim_b`.
fn note(command: &str) -> String {
    format!(
        "raki {command}: 1 inactive claim(s) not solved (status rejected, superseded or waived): claim_b\n"
    )
}

/// `claim_a` requires `x.y == 1` and `claim_b` requires `x.y == 2`: one
/// conflict while `claim_b` is active. Each of the four solver commands
/// shows that conflict for an active `claim_b` and does not for an inactive
/// one: `conflicts`, `propose` (the base spec holds the
/// claim the fragment contradicts), `inbox` and `lineage`.
#[test]
fn every_solver_command_drops_the_conflict_of_an_inactive_claim() {
    let dir = TempDir::new();
    let fragment = dir.write(
        "c.fragment",
        "requirement c\n  owner al\n  priority P1\n  status proposed\n{\n  subject s.t\n  must x.z == 3\n}\n",
    );
    for status in ACTIVE.iter().chain(INACTIVE.iter()) {
        let active = ACTIVE.contains(status);
        let spec = dir.write("t.reqspec", &two("must x.y == 1", "must x.y == 2", status));
        let base = dir.write(
            "base.reqspec",
            &two("must x.y == 1", "must x.z == 2", status),
        );

        let conflicts = raki(&["conflicts", &spec, "--format", "json"]);
        let propose = raki(&["propose", &base, "--claims", &fragment]);
        let inbox = raki(&["inbox", &spec, "al@example.com"]);
        let lineage = raki(&["lineage", &spec, "claim:claim_a"]);

        if active {
            assert_eq!(code(&conflicts), 1, "{status}");
            assert!(
                stdout(&conflicts).contains("\"status\":\"conflicts\""),
                "{status}"
            );
            assert!(
                stdout(&conflicts).contains("\"solver_status\":\"unsat\""),
                "{status}"
            );
            assert!(stdout(&conflicts).contains("\"conflicts\":1"), "{status}");
            assert_eq!(code(&propose), 1, "{status}");
            assert!(
                stdout(&propose).contains("introduced=1"),
                "{status}: {}",
                stdout(&propose)
            );
            assert!(
                stdout(&inbox).starts_with("owner=al@example.com claims=2 conflicts=1\n"),
                "{status}: {}",
                stdout(&inbox)
            );
            assert!(
                stdout(&lineage).contains("conflict:conflict_equality_"),
                "{status}: {}",
                stdout(&lineage)
            );
        } else {
            assert_eq!(code(&conflicts), 0, "{status}");
            assert!(stdout(&conflicts).contains("\"status\":\"ok\""), "{status}");
            assert!(
                stdout(&conflicts).contains("\"solver_status\":\"sat\""),
                "{status}"
            );
            assert!(stdout(&conflicts).contains("\"conflicts\":0"), "{status}");
            assert_eq!(code(&propose), 0, "{status}");
            assert!(
                stdout(&propose).ends_with("ok: introduced=0 resolved=0 escalated=0 existing=0\n"),
                "{status}: {}",
                stdout(&propose)
            );
            assert!(
                stdout(&inbox).starts_with("owner=al@example.com claims=2 conflicts=0\n"),
                "{status}: {}",
                stdout(&inbox)
            );
            assert!(
                !stdout(&lineage).contains("conflict:"),
                "{status}: {}",
                stdout(&lineage)
            );
        }
        for output in [&inbox, &lineage] {
            assert_eq!(code(output), 0, "{status}");
        }
    }
}

/// With one inactive claim each solver command prints exactly
/// one stderr line in text mode, the note that names it. For `conflicts`
/// (with and without `--explain`) and `propose` the stdout is byte for byte that of
/// the same spec without the inactive claim.
#[test]
fn the_inactive_note_is_one_stderr_line_and_stdout_is_that_of_the_spec_without_the_claim() {
    let dir = TempDir::new();
    let fragment = dir.write(
        "c.fragment",
        "requirement c\n  owner al\n  priority P1\n  status proposed\n{\n  subject s.t\n  must x.y == 1\n}\n",
    );
    for status in INACTIVE {
        let with = dir.write(
            "with.reqspec",
            &two("must x.y == 1", "must x.y == 2", status),
        );
        let without = dir.write("without.reqspec", &one("must x.y == 1"));
        for (command, extra) in [
            ("conflicts", vec![]),
            ("conflicts", vec!["--explain"]),
            ("propose", vec!["--claims", fragment.as_str()]),
        ] {
            let mut args_with = vec![command, with.as_str()];
            args_with.extend(extra.iter().copied());
            let mut args_without = vec![command, without.as_str()];
            args_without.extend(extra.iter().copied());
            let left = raki(&args_with);
            let right = raki(&args_without);
            assert_eq!(code(&left), 0, "{status}: {command}: {}", stderr(&left));
            assert_eq!(code(&left), code(&right), "{status}: {command}");
            assert_eq!(stderr(&left), note(command), "{status}: {command}");
            assert_eq!(stderr(&left).lines().count(), 1, "{status}: {command}");
            assert_eq!(stderr(&right), "", "{status}: {command}");
            assert_eq!(stdout(&left), stdout(&right), "{status}: {command}");
        }
        for (command, args) in [
            ("inbox", vec!["inbox", &with, "al@example.com"]),
            ("lineage", vec!["lineage", &with, "claim:claim_a"]),
        ] {
            let output = raki(&args);
            assert_eq!(code(&output), 0, "{status}: {command}");
            assert_eq!(stderr(&output), note(command), "{status}: {command}");
            assert!(!stdout(&output).contains("inactive"), "{status}: {command}");
        }
    }
}

/// An inactive claim is left out whole: its assertions are not compiled
/// (`constraints=1`) and its unsupported operator (`derives_from`) does not
/// make the result `unknown`. The same claim when active is compiled and
/// gives `Unknown`, exit 1 of `raki conflicts`.
#[test]
fn an_inactive_claim_with_an_unsupported_operator_leaves_the_result_sat() {
    let dir = TempDir::new();
    for status in INACTIVE {
        let spec = dir.write(
            "t.reqspec",
            &two("must x.y == 1", "must a.b derives_from a.c", status),
        );
        let text = raki(&["conflicts", &spec, "--explain"]);
        assert_eq!(code(&text), 0, "{status}");
        assert_eq!(
            stdout(&text),
            "status=Sat constraints=1 conflicts=0\nno conflicts\n",
            "{status}"
        );
        let json = raki(&["conflicts", &spec, "--format", "json"]);
        assert_eq!(code(&json), 0, "{status}");
        assert!(
            stdout(&json).contains(
                "\"command\":\"conflicts\",\"status\":\"ok\",\
                 \"summary\":{\"solver_status\":\"sat\",\"constraints\":1,\"conflicts\":0,\
                 \"unsat_core\":[],\"solver_diagnostics\":[],\"inactive_claims\":[\"claim_b\"],"
            ),
            "{status}: {}",
            stdout(&json)
        );
    }
    for status in ACTIVE {
        let spec = dir.write(
            "t.reqspec",
            &two("must x.y == 1", "must a.b derives_from a.c", status),
        );
        let text = raki(&["conflicts", &spec, "--explain"]);
        assert_eq!(code(&text), 1, "{status}");
        assert!(
            stdout(&text).starts_with("status=Unknown constraints=2 conflicts=0\n"),
            "{status}: {}",
            stdout(&text)
        );
        assert!(
            stdout(&text).contains("diagnostic=unsupported operator DerivesFrom for claim_b::"),
            "{status}: {}",
            stdout(&text)
        );
        let json = raki(&["conflicts", &spec, "--format", "json"]);
        assert_eq!(code(&json), 1, "{status}");
        assert!(
            stdout(&json).contains(
                "\"command\":\"conflicts\",\"status\":\"unknown\",\
                 \"summary\":{\"solver_status\":\"unknown\",\"constraints\":2,\"conflicts\":0,"
            ),
            "{status}: {}",
            stdout(&json)
        );
    }
}
