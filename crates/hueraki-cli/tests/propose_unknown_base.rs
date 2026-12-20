//! Process tests for `raki propose` on a base spec the solver cannot fully
//! judge (issue #218, `claim_propose_unknown_base_not_ok`,
//! `docs/reference/cli.md`, "Unknown base").
//!
//! The read-only `propose` solves the base on its own, without the fragment.
//! When that solver status is Unknown, "no conflict" says nothing about the
//! fragment, so the command never answers `ok`: a fragment that shows no
//! conflict and no claim above the priority cap has status `unknown` and
//! exit 1, and the report names the
//! base status and the solver diagnostic. A conflict the solver can see is
//! still reported with exit 1. A Sat or Unsat base, `propose --record` and
//! `raki conflicts` are not changed.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! on specs it writes to a temp directory of its own. The JSON envelope is
//! compact and its key order is fixed, so the checks are plain substring
//! checks: no external test crates.

#![forbid(unsafe_code)]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A new empty directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-propose-unknown-base-{}-{}",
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

    fn path(&self, name: &str) -> String {
        self.0
            .join(name)
            .to_str()
            .expect("utf-8 temp path")
            .to_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn raki(args: &[&str], stdin: Option<&str>) -> Run {
    let mut child = Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .env_remove("RAKI_OVERLAY_SPEC")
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
        child
            .stdin
            .take()
            .expect("stdin pipe")
            .write_all(text.as_bytes())
            .expect("write stdin");
    }
    let output = child.wait_with_output().expect("wait for raki");
    Run {
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).expect("utf-8 stdout"),
        stderr: String::from_utf8(output.stderr).expect("utf-8 stderr"),
    }
}

const HEADER: &str = "module m\n\
     person al {\n  email = \"al@example.com\"\n}\n\
     priority P0 = 0\n\
     priority P1 = 1\n\
     source pol = markdown(\"docs/policy.md\") lines 2..3\n";

fn requirement(name: &str, priority: &str, line: &str) -> String {
    format!(
        "requirement {name}\n  owner al\n  priority {priority}\n  source pol\n  status proposed\n{{\n  subject s.t\n  {line}\n}}\n"
    )
}

/// A base the solver cannot fully judge: `derives_from` is an operator it
/// does not model, so `raki conflicts --explain` answers Unknown (exit 1). The claim
/// `claim_size` is one the solver does model.
fn unknown_base() -> String {
    format!(
        "{HEADER}{}{}",
        requirement("a", "P1", "must a.b derives_from a.c"),
        requirement("size", "P1", "must x.size == 30")
    )
}

/// The same base with a modelled operator in place of `derives_from`: Sat.
fn sat_base() -> String {
    format!(
        "{HEADER}{}{}",
        requirement("a", "P1", "must a.b == 1"),
        requirement("size", "P1", "must x.size == 30")
    )
}

/// A base that contradicts itself and has no unmodelled operator: Unsat.
fn unsat_base() -> String {
    format!(
        "{HEADER}{}{}",
        requirement("a", "P1", "must x.size == 7"),
        requirement("size", "P1", "must x.size == 30")
    )
}

/// A fragment that touches nothing the base states.
fn clean_fragment() -> String {
    requirement("extra", "P1", "must y.color == \"red\"")
}

/// The stderr of a text run with [`clean_fragment`]: `y.color` is an
/// attribute no claim of the base uses, which the name check reports
/// (issue #150, ADR-0027). It does not change stdout or the exit code.
const CLEAN_FRAGMENT_STDERR: &str = "raki propose: name warning: claim=claim_extra \
     kind=unknown_attribute name=y.color: attribute `y.color` is used by no claim of the spec\n";

/// A fragment that contradicts `claim_size` of the base.
fn conflicting_fragment() -> String {
    requirement("extra", "P1", "must x.size == 7")
}

/// The first solver diagnostic of [`unknown_base`]: the claim `a` starts on
/// line 8 of the spec and its assertion is on line 15.
const DIAGNOSTIC: &str = "unsupported operator DerivesFrom for claim_a::assertion_line_15";

const BASE_LINE: &str =
    "base: status=Unknown diagnostic=unsupported operator DerivesFrom for claim_a::assertion_line_15\n";

const BASE_JSON: &str = "\"base_status\":\"unknown\",\"base_solver_diagnostics\":[\"unsupported operator DerivesFrom for claim_a::assertion_line_15\"]";

fn has_ok_line(stdout: &str) -> bool {
    stdout.lines().any(|line| line.starts_with("ok:"))
}

#[test]
fn the_unknown_base_is_unknown_for_conflicts_explain() {
    let dir = TempDir::new();
    let spec = dir.write("base.reqspec", &unknown_base());
    let run = raki(&["conflicts", &spec, "--explain"], None);
    assert_eq!(run.code, Some(1), "{}", run.stdout);
    assert!(run.stdout.contains("status=Unknown"), "{}", run.stdout);
    assert!(
        run.stdout.contains(&format!("diagnostic={DIAGNOSTIC}\n")),
        "{}",
        run.stdout
    );
}

/// The repro of issue #218: an Unknown base with a clean fragment answered
/// `ok`, exit 0.
#[test]
fn claim_propose_unknown_base_not_ok_text_exits_3_and_names_the_diagnostic() {
    let dir = TempDir::new();
    let spec = dir.write("base.reqspec", &unknown_base());
    let fragment = dir.write("clean.frag", &clean_fragment());
    let run = raki(&["propose", &spec, "--claims", &fragment], None);
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert_eq!(
        run.stdout,
        format!(
            "proposed: module=m claims=claim_extra\n\
             {BASE_LINE}\
             unknown: introduced=0 resolved=0 escalated=0 existing=0\n"
        )
    );
    assert!(run.stdout.contains("Unknown"), "{}", run.stdout);
    assert!(run.stdout.contains(DIAGNOSTIC), "{}", run.stdout);
    assert!(!has_ok_line(&run.stdout), "{}", run.stdout);
    assert_eq!(run.stderr, CLEAN_FRAGMENT_STDERR);

    // Standard input gives the same answer as a file.
    let stdin = raki(
        &["propose", &spec, "--claims", "-"],
        Some(&clean_fragment()),
    );
    assert_eq!(stdin.code, Some(1), "{}", stdin.stdout);
    assert_eq!(stdin.stdout, run.stdout);
}

#[test]
fn claim_propose_unknown_base_not_ok_json_exits_3_with_base_status() {
    let dir = TempDir::new();
    let spec = dir.write("base.reqspec", &unknown_base());
    let fragment = dir.write("clean.frag", &clean_fragment());
    let run = raki(
        &["propose", &spec, "--claims", &fragment, "--format", "json"],
        None,
    );
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout.starts_with(
            "{\"schema\":\"raki.spec-report.v1\",\"command\":\"propose\",\"status\":\"unknown\","
        ),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains(BASE_JSON), "{}", run.stdout);
    assert!(
        run.stdout
            .contains("\"conflicts\":0,\"resolved\":0,\"escalated\":0,\"existing_conflicts\":0,"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("\"items\":[]"), "{}", run.stdout);
    assert!(!run.stdout.contains("exit_code"), "{}", run.stdout);
    assert!(!run.stdout.contains("\"status\":\"ok\""), "{}", run.stdout);
    assert_eq!(run.stdout.lines().count(), 1, "{}", run.stdout);
}

/// Every solver diagnostic of the base is in `base_solver_diagnostics`; the
/// text line carries the first one.
#[test]
fn every_base_solver_diagnostic_is_in_the_json_summary() {
    let dir = TempDir::new();
    let spec = dir.write(
        "base.reqspec",
        &format!(
            "{}{}",
            unknown_base(),
            requirement("b", "P1", "must b.b derives_from b.c")
        ),
    );
    let fragment = dir.write("clean.frag", &clean_fragment());
    let json = raki(
        &["propose", &spec, "--claims", &fragment, "--format", "json"],
        None,
    );
    assert_eq!(json.code, Some(1), "{}", json.stdout);
    assert!(
        json.stdout.contains(
            "\"base_solver_diagnostics\":[\"unsupported operator DerivesFrom for claim_a::assertion_line_15\",\"unsupported operator DerivesFrom for claim_b::assertion_line_33\"]"
        ),
        "{}",
        json.stdout
    );
    let text = raki(&["propose", &spec, "--claims", &fragment], None);
    assert_eq!(text.code, Some(1), "{}", text.stdout);
    assert!(text.stdout.contains(BASE_LINE), "{}", text.stdout);
    assert!(!text.stdout.contains("claim_b::"), "{}", text.stdout);
}

#[test]
fn sat_base_with_a_clean_fragment_is_still_ok_and_exit_0() {
    let dir = TempDir::new();
    let spec = dir.write("base.reqspec", &sat_base());
    let fragment = dir.write("clean.frag", &clean_fragment());
    let text = raki(&["propose", &spec, "--claims", &fragment], None);
    assert_eq!(text.code, Some(0), "{}{}", text.stdout, text.stderr);
    assert_eq!(
        text.stdout,
        "proposed: module=m claims=claim_extra\n\
         ok: introduced=0 resolved=0 escalated=0 existing=0\n"
    );
    assert!(has_ok_line(&text.stdout));
    assert_eq!(text.stderr, CLEAN_FRAGMENT_STDERR);

    let json = raki(
        &["propose", &spec, "--claims", &fragment, "--format", "json"],
        None,
    );
    assert_eq!(json.code, Some(0), "{}", json.stdout);
    assert!(json.stdout.contains("\"status\":\"ok\""), "{}", json.stdout);
    assert!(!json.stdout.contains("base_status"), "{}", json.stdout);
    assert!(
        !json.stdout.contains("base_solver_diagnostics"),
        "{}",
        json.stdout
    );
}

/// An Unsat base was judged: its own conflict is only counted, as before.
#[test]
fn unsat_base_with_a_clean_fragment_is_still_ok_and_exit_0() {
    let dir = TempDir::new();
    let spec = dir.write("base.reqspec", &unsat_base());
    let fragment = dir.write("clean.frag", &clean_fragment());
    let text = raki(&["propose", &spec, "--claims", &fragment], None);
    assert_eq!(text.code, Some(0), "{}{}", text.stdout, text.stderr);
    assert_eq!(
        text.stdout,
        "proposed: module=m claims=claim_extra\n\
         ok: introduced=0 resolved=0 escalated=0 existing=1\n"
    );
    let json = raki(
        &["propose", &spec, "--claims", &fragment, "--format", "json"],
        None,
    );
    assert_eq!(json.code, Some(0), "{}", json.stdout);
    assert!(json.stdout.contains("\"status\":\"ok\""), "{}", json.stdout);
    assert!(!json.stdout.contains("base_status"), "{}", json.stdout);
}

#[test]
fn unknown_base_with_a_conflicting_fragment_reports_the_conflict_and_the_note() {
    let dir = TempDir::new();
    let spec = dir.write("base.reqspec", &unknown_base());
    let fragment = dir.write("bad.frag", &conflicting_fragment());
    let text = raki(&["propose", &spec, "--claims", &fragment], None);
    assert_eq!(text.code, Some(1), "{}{}", text.stdout, text.stderr);
    let lines: Vec<&str> = text.stdout.lines().collect();
    assert_eq!(lines.len(), 4, "{}", text.stdout);
    assert_eq!(lines[0], "proposed: module=m claims=claim_extra");
    assert!(
        lines[1].starts_with("conflict conflict_equality_")
            && lines[1].contains(
                "[hard_contradiction] proposed=claim_extra others=claim_size(owner=al@example.com)"
            ),
        "{}",
        text.stdout
    );
    assert_eq!(format!("{}\n", lines[2]), BASE_LINE);
    assert_eq!(
        lines[3],
        "conflicts: introduced=1 resolved=0 escalated=1 existing=0"
    );

    let json = raki(
        &["propose", &spec, "--claims", &fragment, "--format", "json"],
        None,
    );
    assert_eq!(json.code, Some(1), "{}", json.stdout);
    assert!(
        json.stdout.contains("\"status\":\"conflicts\""),
        "{}",
        json.stdout
    );
    assert!(json.stdout.contains("\"conflicts\":1,"), "{}", json.stdout);
    assert!(
        json.stdout
            .contains("\"items\":[{\"id\":\"conflict_equality_"),
        "{}",
        json.stdout
    );
    assert!(json.stdout.contains(BASE_JSON), "{}", json.stdout);
}

#[test]
fn unknown_base_with_a_claim_above_the_cap_keeps_its_status_and_gains_the_note() {
    let dir = TempDir::new();
    let spec = dir.write("base.reqspec", &unknown_base());
    let fragment = dir.write(
        "p0.frag",
        &requirement("extra", "P0", "must y.color == \"red\""),
    );
    let text = raki(&["propose", &spec, "--claims", &fragment], None);
    assert_eq!(text.code, Some(1), "{}{}", text.stdout, text.stderr);
    assert_eq!(
        text.stdout,
        format!(
            "proposed: module=m claims=claim_extra\n\
             priority_above_cap: claim=claim_extra priority=P0 cap=P1\n\
             {BASE_LINE}\
             priority_above_cap: introduced=0 resolved=0 escalated=0 existing=0\n"
        )
    );
    let json = raki(
        &["propose", &spec, "--claims", &fragment, "--format", "json"],
        None,
    );
    assert_eq!(json.code, Some(1), "{}", json.stdout);
    assert!(
        json.stdout.contains("\"status\":\"priority_above_cap\""),
        "{}",
        json.stdout
    );
    assert!(json.stdout.contains(BASE_JSON), "{}", json.stdout);

    // With the cap lifted for the call nothing but the base stands in the
    // way: `unknown`, exit 1.
    let lifted = raki(
        &[
            "propose",
            &spec,
            "--claims",
            &fragment,
            "--max-priority",
            "P0",
        ],
        None,
    );
    assert_eq!(lifted.code, Some(1), "{}", lifted.stdout);
    assert!(!has_ok_line(&lifted.stdout), "{}", lifted.stdout);
}

/// The base is the spec joined with the overlay spec: an operator the solver
/// does not model in the overlay spec makes the base Unknown too.
#[test]
fn an_unknown_overlay_spec_makes_the_base_unknown() {
    let dir = TempDir::new();
    let spec = dir.write("base.reqspec", &sat_base());
    let overlay = dir.write(
        "overlay.reqspec",
        &format!(
            "extends \"m\"\n{}",
            requirement("ov", "P1", "must o.b derives_from o.c")
        ),
    );
    let fragment = dir.write("clean.frag", &clean_fragment());

    let alone = raki(&["propose", &spec, "--claims", &fragment], None);
    assert_eq!(alone.code, Some(0), "{}{}", alone.stdout, alone.stderr);

    let text = raki(
        &[
            "propose",
            &spec,
            "--claims",
            &fragment,
            "--overlay-spec",
            &overlay,
        ],
        None,
    );
    assert_eq!(text.code, Some(1), "{}{}", text.stdout, text.stderr);
    assert!(
        text.stdout.contains(
            "base: status=Unknown diagnostic=unsupported operator DerivesFrom for claim_ov::"
        ),
        "{}",
        text.stdout
    );
    assert!(
        text.stdout.contains("\nunknown: introduced=0 "),
        "{}",
        text.stdout
    );
    assert!(!has_ok_line(&text.stdout), "{}", text.stdout);

    let json = raki(
        &[
            "propose",
            &spec,
            "--claims",
            &fragment,
            "--overlay-spec",
            &overlay,
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(json.code, Some(1), "{}", json.stdout);
    assert!(
        json.stdout.contains("\"status\":\"unknown\"")
            && json.stdout.contains("\"base_status\":\"unknown\""),
        "{}",
        json.stdout
    );
}

/// The stored form is not changed by issue #218: it keeps the verdict `ok`,
/// exit 0, and has no `base_status`.
#[test]
fn propose_record_on_an_unknown_base_is_unchanged() {
    let dir = TempDir::new();
    let spec = dir.write("base.reqspec", &unknown_base());
    let fragment = dir.write("clean.frag", &clean_fragment());
    let store = dir.path("store");
    let text = raki(
        &[
            "propose", &spec, "--claims", &fragment, "--record", "--store", &store,
        ],
        None,
    );
    assert_eq!(text.code, Some(0), "{}{}", text.stdout, text.stderr);
    assert!(
        text.stdout.starts_with(
            "proposed: module=m claims=claim_extra\n\
             ok: introduced=0 resolved=0 escalated=0 existing=0\n\
             proposal=prop-"
        ),
        "{}",
        text.stdout
    );
    assert!(!text.stdout.contains("base:"), "{}", text.stdout);

    let json = raki(
        &[
            "propose", &spec, "--claims", &fragment, "--record", "--store", &store, "--format",
            "json",
        ],
        None,
    );
    assert_eq!(json.code, Some(0), "{}", json.stdout);
    assert!(
        json.stdout.contains("\"status\":\"ok\"") && json.stdout.contains("\"verdict\":\"ok\""),
        "{}",
        json.stdout
    );
    assert!(!json.stdout.contains("base_status"), "{}", json.stdout);
}

/// `raki conflicts` follows ADR-0005 section 7 (issue #304): unknown without
/// a conflict is the status `unknown` and exit 1, not the 3 of `propose`,
/// and `summary.solver_status` says so.
#[test]
fn conflicts_on_an_unknown_base_is_unknown_and_exit_1() {
    let dir = TempDir::new();
    let spec = dir.write("base.reqspec", &unknown_base());
    let text = raki(&["conflicts", &spec], None);
    assert_eq!(text.code, Some(1), "{}{}", text.stdout, text.stderr);
    assert!(
        text.stdout
            .starts_with("solver could not decide: 1 unsupported rule(s)"),
        "{}",
        text.stdout
    );
    let json = raki(&["conflicts", &spec, "--format", "json"], None);
    assert_eq!(json.code, Some(1), "{}", json.stdout);
    assert!(
        json.stdout.contains("\"status\":\"unknown\"")
            && json.stdout.contains("\"solver_status\":\"unknown\""),
        "{}",
        json.stdout
    );
}

/// The help page of `propose` (`raki help propose`) names the exit of a base that could not be
/// judged: exit 1 with status `unknown` (ADR-0031 section 2; it was exit 1).
#[test]
fn help_of_propose_lists_exit_3() {
    {
        let args = ["help", "propose"];
        let run = raki(&args, None);
        assert_eq!(run.code, Some(0), "{args:?}: {}", run.stderr);
        let flat: String = run.stdout.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains("or a base spec the solver could not decide (status `unknown`)"),
            "{args:?}: {}",
            run.stdout
        );
        assert!(
            !flat.contains("3 the base spec has solver status Unknown"),
            "{args:?}: {}",
            run.stdout
        );
    }
}
