//! Process tests for `contains` as set membership in the solver commands
//! (issue #87, `docs/solver.md`).
//!
//! A `contains` assertion is decided by the finite-domain solver: a spec that
//! lists fields with `must x.fields contains "amount"` solves to Sat (exit 0)
//! instead of Unknown (exit 1 of `raki conflicts`), and the same value required by one assertion
//! and forbidden by another is one conflict (exit 1). A `may contains` is a
//! permission: it conflicts with a `must_not contains` of the same value and
//! with nothing else (ADR-0028, issue #215). Membership next to a scalar constraint on the same property is
//! still Unknown.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`).
//! The JSON envelope is compact and its key order is fixed, so the checks are
//! plain substring checks: no external test crates.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A new empty directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-conflicts-contains-{}-{}",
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

/// A spec with one claim, `claim_a`, holding one assertion line.
fn one(line: &str) -> String {
    format!("{HEADER}{}", requirement("a", "P0", line))
}

/// A spec with the claims `claim_a` and `claim_b` under the same subject, one
/// assertion line each.
fn two(line_a: &str, line_b: &str) -> String {
    format!(
        "{HEADER}{}{}",
        requirement("a", "P0", line_a),
        requirement("b", "P1", line_b)
    )
}

fn raki(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .output()
        .expect("run raki")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Run `raki conflicts <spec> --explain` (text format) on `text`; exit code
/// and stdout.
fn explain(text: &str) -> (Option<i32>, String) {
    let dir = TempDir::new();
    let spec = dir.write("spec.reqspec", text);
    let output = raki(&["conflicts", &spec, "--explain"]);
    (output.status.code(), stdout(&output))
}

/// Run `raki conflicts <spec> --format json` on `text`; exit code and stdout.
fn conflicts_json(text: &str) -> (Option<i32>, String) {
    let dir = TempDir::new();
    let spec = dir.write("spec.reqspec", text);
    let output = raki(&["conflicts", &spec, "--format", "json"]);
    (output.status.code(), stdout(&output))
}

fn assert_sat(text: &str) {
    let (code, out) = explain(text);
    assert_eq!(code, Some(0), "{text}\n{out}");
    assert!(out.contains("status=Sat"), "{out}");
    assert!(!out.contains("diagnostic="), "{out}");
    let (code, out) = conflicts_json(text);
    assert_eq!(code, Some(0), "{text}\n{out}");
    assert!(out.contains("\"solver_status\":\"sat\""), "{out}");
    assert!(out.contains("\"conflicts\":0"), "{out}");
}

#[test]
fn issue_repro_must_contains_is_sat() {
    assert_sat(&one("must a.b contains \"x\""));
}

#[test]
fn may_contains_is_sat() {
    assert_sat(&one("may x.y contains \"z\""));
    assert_sat(&two("may x.y contains \"z\"", "must x.y contains \"z\""));
    assert_sat(&two("may x.y contains \"z\"", "may x.y contains \"z\""));
    assert_sat(&two("may x.y contains \"z\"", "should x.y contains \"z\""));
    // Another value than the forbidden one.
    assert_sat(&two(
        "may x.y contains \"z\"",
        "must_not x.y contains \"w\"",
    ));
    // A `may` side next to a scalar assertion: not compared, not undecided.
    assert_sat(&two("may x.y contains \"z\"", "must x.y == \"z\""));
    assert_sat(&two("may x.y == \"z\"", "must_not x.y contains \"z\""));
}

/// ADR-0028: the value is permitted and forbidden as a member.
#[test]
fn may_contains_conflicts_with_must_not_contains_of_the_same_value() {
    let text = two("may x.y contains \"z\"", "must_not x.y contains \"z\"");
    let (code, out) = explain(&text);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("status=Unsat"), "{out}");
    let (code, out) = conflicts_json(&text);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("\"conflicts\":1"), "{out}");
    assert!(out.contains("conflict_membership_"), "{out}");
    assert!(out.contains("\"kind\":\"hard_contradiction\""), "{out}");
    assert!(out.contains("permits x.y Contains z"), "{out}");
    assert!(out.contains("forbids x.y Contains z"), "{out}");
}

#[test]
fn must_and_must_not_contains_same_value_conflict() {
    let text = two(
        "must x.fields contains \"amount\"",
        "must_not x.fields contains \"amount\"",
    );
    let (code, out) = explain(&text);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("status=Unsat"), "{out}");
    assert!(out.contains("conflicts=1"), "{out}");
    assert!(out.contains("kind=hard_contradiction"), "{out}");
    assert!(!out.contains("diagnostic="), "{out}");
    let core = out
        .lines()
        .find(|line| line.starts_with("unsat_core="))
        .expect("unsat_core line");
    assert!(core.contains("claim_a::"), "{core}");
    assert!(core.contains("claim_b::"), "{core}");
    assert!(out.contains(" requires x.fields Contains "), "{out}");
    assert!(out.contains(" forbids x.fields Contains "), "{out}");

    let (code, out) = conflicts_json(&text);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("\"solver_status\":\"unsat\""), "{out}");
    assert!(out.contains("\"conflicts\":1"), "{out}");
    assert!(out.contains("\"kind\":\"hard_contradiction\""), "{out}");
}

#[test]
fn should_side_makes_the_contains_conflict_soft() {
    let (code, out) = explain(&two(
        "should x.fields contains \"amount\"",
        "must_not x.fields contains \"amount\"",
    ));
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("conflicts=1"), "{out}");
    assert!(out.contains("kind=soft_policy_conflict"), "{out}");
    assert!(out.contains(" prefers x.fields Contains "), "{out}");
}

#[test]
fn non_contradicting_contains_combinations_are_sat() {
    assert_sat(&one("must_not a.b contains \"x\""));
    assert_sat(&two("must x.y contains \"a\"", "must x.y contains \"b\""));
    assert_sat(&two(
        "must x.y contains \"a\"",
        "must_not x.y contains \"b\"",
    ));
    assert_sat(&two(
        "must_not x.y contains \"a\"",
        "must_not x.y contains \"b\"",
    ));
}

#[test]
fn contains_next_to_a_scalar_on_the_same_property_is_unknown() {
    let (code, out) = explain(&two("must x.y == \"a\"", "must_not x.y contains \"a\""));
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("status=Unknown"), "{out}");
    assert!(out.contains("conflicts=0"), "{out}");
    assert!(out.contains("solver could not decide: "), "{out}");
    let diagnostic = out
        .lines()
        .find(|line| line.starts_with("diagnostic="))
        .expect("diagnostic line");
    assert!(diagnostic.contains("claim_b::"), "{diagnostic}");
    assert!(!diagnostic.contains("unsupported operator"), "{diagnostic}");
}

#[test]
fn other_unmodelled_operators_are_still_unknown() {
    let (code, out) = explain(&one("must a.b derives_from a.c"));
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("status=Unknown"), "{out}");
    assert!(
        out.contains("diagnostic=unsupported operator DerivesFrom for claim_a::"),
        "{out}"
    );
}
