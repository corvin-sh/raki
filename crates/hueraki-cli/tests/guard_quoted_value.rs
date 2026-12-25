//! Process tests for double-quoted values in a `where` guard
//! (`docs/reqspec.md` section "Quoted values in a `where` guard",
//! `docs/solver.md` section "Guards").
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
            "raki-guard-quoted-value-{}-{}",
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

/// Two requirements over `m.Item` with contradictory bodies. The `forall` and
/// `where` lines of the left one are lines 16 and 17.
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
  forall x : m.Item
  {left}
  must x.y == 1
}}

requirement right
  owner omar
  priority P1
  source note
{{
  forall x : m.Item
  {right}
  must x.y == 2
}}
"#
    )
}

/// Run `raki <command> <spec> --format json` on a spec text.
fn raki(command: &str, text: &str) -> Output {
    let dir = TempDir::new();
    let path = dir.0.join("shop.reqspec");
    std::fs::write(&path, text).expect("write spec");
    raki_env::command()
        .arg(command)
        .arg(&path)
        .args(["--format", "json"])
        .current_dir(&dir.0)
        .output()
        .expect("run raki")
}

/// Assert the verdict of `raki conflicts` on a pair of guards.
fn assert_conflict(left: &str, right: &str, conflict: bool) {
    let out = raki("conflicts", &spec(left, right));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let what = format!("{left} / {right}: {stdout}");
    assert_eq!(out.status.code(), Some(i32::from(conflict)), "{what}");
    assert_eq!(
        stdout.matches("\"id\":\"conflict_equality_").count(),
        usize::from(conflict),
        "{what}"
    );
}

#[test]
fn quoted_values_with_spaces_are_compared_whole() {
    assert_conflict(r#"where x.k == "a b""#, r#"where x.k == "a c""#, false);
    assert_conflict(r#"where x.k == "a b""#, r#"where x.k == "a b""#, true);
}

#[test]
fn guard_words_inside_quotes_do_not_hide_a_conflict() {
    assert_conflict(
        r#"where x.n == "p and x.k == q and r""#,
        "where x.k == w",
        true,
    );
}

/// `claim_quote_in_guard_path_or_operator_adds_no_test`: a path with a `"`
/// is no path, so the two guards are not disjoint and the bodies conflict.
#[test]
fn quote_in_the_path_of_a_guard_test_does_not_hide_a_conflict() {
    assert_conflict(r#"where "p1 x.k" == v1"#, r#"where "p2 x.k" == v2"#, true);
    assert_conflict(r#"where "x.k" == v1"#, r#"where "x.k" == v2"#, true);
    assert_conflict(r#"where x."k" == v1"#, r#"where x."k" == v2"#, true);
    assert_conflict(r#"where x.k"z" == v1"#, r#"where x.k"z" == v2"#, true);

    // The text output names the conflict and does not say `no conflicts`.
    let dir = TempDir::new();
    let path = dir.0.join("shop.reqspec");
    let text = spec(r#"where "p1 x.k" == v1"#, r#"where "p2 x.k" == v2"#);
    std::fs::write(&path, text).expect("write spec");
    let out = raki_env::command()
        .arg("conflicts")
        .arg(&path)
        .current_dir(&dir.0)
        .output()
        .expect("run raki");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(!stdout.contains("no conflicts"), "{stdout}");
    assert!(stdout.contains("conflict_equality_"), "{stdout}");
}

/// `claim_quote_in_guard_path_or_operator_adds_no_test`: a quoted `==` is
/// not the operator.
#[test]
fn quoted_operator_of_a_guard_test_does_not_hide_a_conflict() {
    assert_conflict(r#"where x.k "==" v1"#, r#"where x.k "==" v2"#, true);
    assert_conflict(r#"where x.k ="=" v1"#, r#"where x.k ="=" v2"#, true);
}

/// A plain test beside a test with a quoted path is read as before.
#[test]
fn plain_test_beside_a_quoted_path_still_makes_guards_disjoint() {
    let left = r#"where "x.k" == a and x.m == b"#;
    assert_conflict(left, r#"where "x.k" == c and x.m == d"#, false);
    assert_conflict(left, r#"where "x.k" == c and x.m == b"#, true);
}

#[test]
fn unterminated_guard_quote_is_a_parse_error_with_its_line() {
    let good = spec("where x.k == a", "where x.k == a");
    for (text, message) in [
        (
            good.replacen("where x.k == a", r#"where x.k == "a b"#, 1),
            "line 17: unterminated double quote in a `where` line",
        ),
        (
            good.replacen("forall x : m.Item", r#"forall x : "m.Item"#, 1),
            "line 16: unterminated double quote in a `forall` line",
        ),
    ] {
        for command in ["check", "conflicts"] {
            let out = raki(command, &text);
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let what = format!("{command}: {stdout}{stderr}");
            assert_eq!(out.status.code(), Some(1), "{what}");
            assert!(stderr.contains(message), "{what}");
            assert!(stdout.contains("\"status\":\"parse_error\""), "{what}");
            assert!(!stdout.contains("solver_status"), "{what}");
            assert!(!stdout.contains("conflict_equality_"), "{what}");
        }
    }
}
