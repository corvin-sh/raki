//! Process tests for `where` guards in blocks with several `forall` lines
//! (`docs/solver.md` section "Guards"): identical guards are never disjoint,
//! tests of different `forall` variables never make two guards disjoint, and
//! a test of the same variable against two values still does.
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
            "raki-guard-variables-{}-{}",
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

const HEAD: &str = r#"module m

person sam {
  email = "sam@example.com"
}

priority P1 = 1

source n = markdown("n.md") lines 1..1

enum Color = red, green, blue

term Button owner sam "A button."
  attr color : Color
  attr size : Integer

term Panel owner sam "A panel."
  attr color : Color
"#;

/// One rule: its `forall` lines, its guard and the value of `b.size`.
struct Rule<'a> {
    name: &'a str,
    foralls: &'a [&'a str],
    guard: &'a str,
    size: u8,
}

impl Rule<'_> {
    fn text(&self) -> String {
        let foralls: String = self
            .foralls
            .iter()
            .map(|forall| format!("  forall {forall}\n"))
            .collect();
        format!(
            "\npolicy {}\n  owner sam\n  priority P1\n  source n\n{{\n{foralls}  where {}\n  must b.size == {}\n}}\n",
            self.name, self.guard, self.size
        )
    }
}

/// Run `raki conflicts <spec> <args>` on a spec text.
fn conflicts(text: &str, args: &[&str]) -> Output {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("n.md"), "# notes\n").expect("write source");
    let path = dir.0.join("s.reqspec");
    std::fs::write(&path, text).expect("write spec");
    raki_env::command()
        .arg("conflicts")
        .arg(&path)
        .args(args)
        .current_dir(&dir.0)
        .output()
        .expect("run raki")
}

/// Assert the verdict of `raki conflicts` on two rules that assert
/// `b.size == 1` and `b.size == 2` under the given `forall` lines and
/// guards, with the two claims in both orders in the file.
fn assert_conflict(foralls: &[&str], guard_a: &str, guard_b: &str, conflict: bool) {
    let a = Rule {
        name: "a",
        foralls,
        guard: guard_a,
        size: 1,
    };
    let b = Rule {
        name: "b",
        foralls,
        guard: guard_b,
        size: 2,
    };
    for (first, second) in [(&a, &b), (&b, &a)] {
        let text = format!("{HEAD}{}{}", first.text(), second.text());
        let what = format!("{foralls:?}: {} / {}", first.guard, second.guard);
        let plain = conflicts(&text, &[]);
        let stdout = String::from_utf8_lossy(&plain.stdout);
        let stderr = String::from_utf8_lossy(&plain.stderr);
        let what = format!("{what}: {stdout}{stderr}");
        assert_eq!(plain.status.code(), Some(i32::from(conflict)), "{what}");
        let first_line = stdout.lines().next().unwrap_or_default();
        if conflict {
            assert!(first_line.contains("status=Unsat conflicts=1"), "{what}");
        } else {
            assert_eq!(first_line, "no conflicts", "{what}");
        }
        let json = conflicts(&text, &["--format", "json"]);
        let stdout = String::from_utf8_lossy(&json.stdout);
        assert_eq!(json.status.code(), Some(i32::from(conflict)), "{what}");
        assert_eq!(
            stdout.matches("\"id\":\"conflict_equality_").count(),
            usize::from(conflict),
            "{what}: {stdout}"
        );
    }
}

const PANEL_AND_BUTTON: [&str; 2] = ["p : m.Panel", "b : m.Button"];
const TWO_BUTTONS: [&str; 2] = ["p : m.Button", "b : m.Button"];
const BOTH: &str = "p.color == red and b.color == green";

#[test]
fn identical_guard_under_two_forall_lines_of_one_type_is_a_conflict() {
    assert_conflict(&TWO_BUTTONS, BOTH, BOTH, true);
}

#[test]
fn identical_guard_under_two_forall_lines_of_two_types_is_a_conflict() {
    assert_conflict(&PANEL_AND_BUTTON, BOTH, BOTH, true);
}

#[test]
fn guard_tests_of_two_variables_are_a_conflict() {
    assert_conflict(
        &PANEL_AND_BUTTON,
        "p.color == red",
        "b.color == green",
        true,
    );
}

#[test]
fn one_variable_with_two_values_under_one_forall_line_is_no_conflict() {
    assert_conflict(
        &["b : m.Button"],
        "b.color == red",
        "b.color == blue",
        false,
    );
}

#[test]
fn one_variable_with_two_values_under_two_forall_lines_is_no_conflict() {
    assert_conflict(
        &PANEL_AND_BUTTON,
        "b.color == red",
        "b.color == blue",
        false,
    );
}

/// Not decided by this rule: `p` is not the variable of the compared
/// attribute `b.size`. The two guards stay disjoint.
#[test]
fn other_variable_with_two_values_stays_no_conflict() {
    assert_conflict(
        &PANEL_AND_BUTTON,
        "p.color == red",
        "p.color == blue",
        false,
    );
}
