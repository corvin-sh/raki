//! Process tests for parentheses in a `where` guard (`docs/solver.md` section
//! "Guards"): parentheses around a test, a value or a group of tests do not
//! change the guard, and a guard with a parenthesis that has no such reading
//! is never disjoint from another.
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
            "raki-guard-parentheses-{}-{}",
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
/// orders of the two claims.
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
        assert_eq!(plain.status.code(), Some(i32::from(conflict)), "{what}");
        assert_eq!(stdout.contains("no conflicts"), !conflict, "{what}");
    }
}

#[test]
fn parenthesised_guard_conflicts_with_the_same_guard_written_plain() {
    assert_conflict("where b.color == red", "where (b.color == red)", true);
    assert_conflict("where b.color == red", "where ( b.color == red )", true);
    assert_conflict("where b.color == red", "where ((b.color == red))", true);
    assert_conflict("where b.color == red", "where b.color == (red)", true);
    assert_conflict("where (b.color == red)", "where (b.color == red)", true);
}

#[test]
fn parenthesised_guard_is_disjoint_from_another_value() {
    assert_conflict("where (b.color == red)", "where b.color == blue", false);
    assert_conflict("where ( b.color == red )", "where b.color == blue", false);
    assert_conflict("where b.color == (red)", "where (b.color == blue)", false);
    assert_conflict(
        "where (b.color == red) and (b.kind == x)",
        "where b.color == red and b.kind == y",
        false,
    );
}

#[test]
fn parenthesis_inside_a_quoted_value_is_part_of_the_value() {
    assert_conflict(r#"where b.color == "(red)""#, "where b.color == red", false);
    assert_conflict(
        r#"where b.color == "(red)""#,
        r#"where b.color == "(red)""#,
        true,
    );
}

#[test]
fn guard_with_an_unpaired_parenthesis_hides_no_conflict() {
    for guard in [
        "where (b.color == red",
        "where b.color == red)",
        "where b.color == re(d",
        "where (b.color == red) or(b.kind == x)",
    ] {
        assert_conflict(guard, "where b.color == blue", true);
    }
}

#[test]
fn guard_with_or_inside_parentheses_hides_no_conflict() {
    assert_conflict(
        "where (b.color == red or b.kind == x)",
        "where b.color == blue",
        true,
    );
}
