//! Process tests for `||` and `or` in any letter case in a `where` guard
//! (`docs/solver.md` section "Guards"): a guard with a bare `||` or a bare
//! `or`, in the `where` part or after a bare `&&` on the `where` line, is
//! never disjoint from another, so `raki conflicts` reports the pair it would
//! hide. The quoted forms are values. A `forall` line after the `where` line
//! is a binding and leaves the guard readable.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`).
//! No external test crates.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::path::PathBuf;
use std::process::Output;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A new empty directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-guard-disjunction-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Two rules over `m.Button` with contradictory bodies.
fn spec(left: &str, right: &str) -> String {
    format!(
        r#"module shop

person omar {{
  email = "omar@example.com"
}}

priority P1 = 1

source note = markdown("note.md") lines 1..2

requirement left
  owner omar
  priority P1
  source note
{{
  forall b : m.Button
  {left}
  must b.size == 1
}}

requirement right
  owner omar
  priority P1
  source note
{{
  forall b : m.Button
  {right}
  must b.size == 2
}}
"#
    )
}

/// Run `raki conflicts <spec> <args>` on a spec text.
fn conflicts(text: &str, args: &[&str]) -> Output {
    let dir = TempDir::new();
    let path = dir.0.join("shop.reqspec");
    std::fs::write(&path, text).expect("write spec");
    raki_env::command()
        .arg("conflicts")
        .arg(&path)
        .args(args)
        .current_dir(&dir.0)
        .output()
        .expect("run raki")
}

/// Assert the verdict of `raki conflicts` on a pair of guards, in both
/// orders of the two claims: one hard contradiction and exit code 1, or
/// `no conflicts` and exit code 0.
fn assert_conflict(left: &str, right: &str, conflict: bool) {
    for (first, second) in [(left, right), (right, left)] {
        let text = spec(first, second);
        let out = conflicts(&text, &["--format", "json"]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let what = format!("{first} / {second}: {stdout}");
        assert_eq!(out.status.code(), Some(i32::from(conflict)), "{what}");
        assert_eq!(
            stdout.matches("\"id\":\"conflict_equality_").count(),
            usize::from(conflict),
            "{what}"
        );
        let plain = conflicts(&text, &[]);
        let stdout = String::from_utf8_lossy(&plain.stdout);
        let what = format!("{first} / {second}: {stdout}");
        assert_eq!(plain.status.code(), Some(i32::from(conflict)), "{what}");
        assert_eq!(stdout.contains("no conflicts"), !conflict, "{what}");
        assert_eq!(
            stdout.matches("kind=hard_contradiction").count(),
            usize::from(conflict),
            "{what}"
        );
    }
}

#[test]
fn double_pipe_in_the_where_part_hides_no_conflict() {
    assert_conflict(
        "where b.color == red and b.kind == p || b.color == blue",
        "where b.color == blue",
        true,
    );
    assert_conflict(
        "where b.color == red and b.kind == p||b.color == blue",
        "where b.color == blue",
        true,
    );
}

#[test]
fn upper_case_or_in_the_where_part_hides_no_conflict() {
    for or in ["OR", "Or", "oR", "or"] {
        assert_conflict(
            &format!("where b.color == red and b.kind == p {or} b.color == blue"),
            "where b.color == blue",
            true,
        );
    }
}

#[test]
fn double_pipe_or_upper_case_or_after_a_bare_joint_hides_no_conflict() {
    for or in ["||", "OR", "Or", "or"] {
        assert_conflict(
            &format!("where b.color == red && b.kind == p {or} b.color == blue"),
            "where b.color == blue",
            true,
        );
    }
}

#[test]
fn quoted_double_pipe_and_quoted_or_are_values() {
    for value in [r#""||""#, r#""OR""#, r#""a || b""#, r#""p OR q""#, "ORDER"] {
        assert_conflict(
            &format!("where b.color == red and b.kind == {value}"),
            "where b.color == blue",
            false,
        );
        assert_conflict(
            &format!("where b.color == red && b.kind == {value}"),
            "where b.color == blue",
            false,
        );
    }
}

#[test]
fn forall_line_after_the_where_line_keeps_the_guard_readable() {
    let block = |value: &str| format!("where b.color == {value}\n  forall p : m.Panel");
    assert_conflict(&block("red"), &block("blue"), false);
    assert_conflict(&block("red"), &block("red"), true);
}
