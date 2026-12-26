//! Process tests for the one reading of a value
//! (`docs/adr/0041-a-value-is-read-one-way-in-guard-in-list-and-rule.md`):
//!
//! - a whole number outside the range of a 64-bit integer is a value of an
//!   `Integer` attribute in the `in` list of its `attr` line, in a rule and
//!   in a `where` test alike;
//! - two bare numbers of equal numeric value (`1`, `1.0`) are one guard
//!   value, so the two guards are never disjoint;
//! - a `&&` outside double quotes joins two tests of a `where` line with or
//!   without spaces, for `raki check` and for the solver.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`).
//! No external test crates.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A new empty directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-value-reading-{}-{}",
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

/// The head of every spec of this file: 6 lines.
const HEAD: &str = r#"module m
person a {
email = "a@example.com"
}
priority P1 = 1
source n = markdown("n.md") lines 1..1
"#;

/// The whole number of the tests: `u64::MAX`, outside the `i64` range.
const LARGE: &str = "18446744073709551615";

/// One claim `policy <name>` under `forall g : m.G` with the body lines.
/// The claim has 6 lines before its body.
fn claim(name: &str, body: &[&str]) -> String {
    let mut text = format!("policy {name}\nowner a\npriority P1\nsource n\n{{\nforall g : m.G\n");
    for line in body {
        text.push_str(line);
        text.push('\n');
    }
    text.push_str("}\n");
    text
}

/// The term `G` with the `attr` lines.
fn term(attrs: &[&str]) -> String {
    let mut text = String::from("term G owner a \"g\"\n");
    for attr in attrs {
        text.push_str(attr);
        text.push('\n');
    }
    text
}

/// A spec with the claim `claim_p` and the term `G`. The first body line of
/// the claim is line 13.
fn single(body: &[&str], attrs: &[&str]) -> String {
    format!("{HEAD}{}{}", claim("p", body), term(attrs))
}

/// A spec with `claim_p` under `where <left>` with `must g.c == red` and
/// `claim_q` under `where <right>` with `must g.c == blue`, and the
/// declarations `declared` after them (none when empty).
fn guarded_pair(left: &str, right: &str, declared: &str) -> String {
    format!(
        "{HEAD}{}{}{declared}",
        claim("p", &[&format!("where {left}"), "must g.c == red"]),
        claim("q", &[&format!("where {right}"), "must g.c == blue"])
    )
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Run `raki <command> <spec>` on a spec text.
fn raki(command: &str, text: &str) -> Run {
    let dir = TempDir::new();
    let path = dir.0.join("m.reqspec");
    std::fs::write(&path, text).expect("write spec");
    let output = raki_env::command()
        .arg(command)
        .arg(&path)
        .current_dir(&dir.0)
        .output()
        .expect("run raki");
    Run {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// Assert that `raki check` accepts the spec.
fn assert_check_ok(text: &str) {
    let run = raki("check", text);
    assert_eq!(run.code, Some(0), "{text}\n{}{}", run.stdout, run.stderr);
}

/// Assert that `raki check` refuses the spec with exactly these
/// `line N: message` lines.
fn assert_check_errors(text: &str, errors: &[(usize, &str)]) {
    let run = raki("check", text);
    assert_eq!(run.code, Some(1), "{text}\n{}{}", run.stdout, run.stderr);
    let output = format!("{}{}", run.stdout, run.stderr);
    let found: Vec<&str> = output
        .lines()
        .filter(|line| line.starts_with("line "))
        .collect();
    let expected: Vec<String> = errors
        .iter()
        .map(|(line, message)| format!("line {line}: {message}"))
        .collect();
    assert_eq!(found, expected, "{text}\n{output}");
}

/// The conflict lines of the text output of `raki conflicts`.
fn conflict_lines(run: &Run) -> Vec<&str> {
    run.stdout
        .lines()
        .filter(|line| line.starts_with("conflict="))
        .collect()
}

/// Assert that `raki conflicts` prints `no conflicts` and exits 0.
fn assert_no_conflicts(text: &str) {
    let run = raki("conflicts", text);
    assert_eq!(run.code, Some(0), "{text}\n{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("no conflicts"), "{}", run.stdout);
}

/// Assert that `raki conflicts` exits 1 with exactly one conflict, whose id
/// starts with `prefix`.
fn assert_one_conflict(text: &str, prefix: &str) {
    let run = raki("conflicts", text);
    assert_eq!(run.code, Some(1), "{text}\n{}{}", run.stdout, run.stderr);
    let lines = conflict_lines(&run);
    assert_eq!(lines.len(), 1, "{text}\n{}", run.stdout);
    assert!(
        lines[0].starts_with(&format!("conflict={prefix}")),
        "{}",
        lines[0]
    );
}

fn in_large() -> String {
    format!("attr f : Integer in {LARGE}")
}

/// The spec of the report: the `in` list and a rule name the same whole
/// number outside the `i64` range.
#[test]
fn large_whole_number_is_accepted_in_the_in_list_as_in_a_rule() {
    let spec = single(&[&format!("must g.f == {LARGE}")], &[&in_large()]);
    assert_eq!(
        spec,
        "module m\nperson a {\nemail = \"a@example.com\"\n}\npriority P1 = 1\nsource n = markdown(\"n.md\") lines 1..1\npolicy p\nowner a\npriority P1\nsource n\n{\nforall g : m.G\nmust g.f == 18446744073709551615\n}\nterm G owner a \"g\"\nattr f : Integer in 18446744073709551615\n"
    );
    assert_check_ok(&spec);
}

#[test]
fn large_whole_number_is_accepted_in_a_where_test() {
    assert_check_ok(&single(
        &[&format!("where g.f == {LARGE}"), "must g.c == red"],
        &[&in_large()],
    ));
    // Without an `in` list too, and with a sign.
    assert_check_ok(&single(
        &[
            &format!("where g.f == -{LARGE}"),
            &format!("must g.f != +{LARGE}"),
        ],
        &["attr f : Integer"],
    ));
}

/// Another whole number outside the range is not the allowed one. The
/// message shows the allowed number as written, not as a rounded float.
#[test]
fn another_large_whole_number_is_refused_and_the_allowed_one_is_shown_as_written() {
    let message = "value \"9223372036854775808\" of attribute \"G.f\" is not an allowed value (allowed: 18446744073709551615)";
    assert_check_errors(
        &single(&["must g.f == 9223372036854775808"], &[&in_large()]),
        &[(13, message)],
    );
    assert_check_errors(
        &single(
            &["where g.f == 9223372036854775808", "must g.c == red"],
            &[&in_large()],
        ),
        &[(13, message)],
    );
    let run = raki(
        "check",
        &single(&["must g.f == 9223372036854775808"], &[&in_large()]),
    );
    assert!(
        !format!("{}{}", run.stdout, run.stderr).contains("18446744073709552000"),
        "{}{}",
        run.stdout,
        run.stderr
    );
}

/// The `in` list of an `Integer` attribute still refuses what is no integer
/// literal, and the same whole number given twice.
#[test]
fn integer_in_list_still_refuses_other_numbers_and_duplicates() {
    for (written, shown) in [
        ("1.5", "1.5"),
        ("1e30", "1e30"),
        ("inf", "inf"),
        ("\"3\"", "3"),
    ] {
        let spec = format!(
            "{HEAD}{}",
            term(&[&format!("attr f : Integer in {written}")])
        );
        let message =
            format!("attr \"f\" in term \"G\": allowed value {shown:?} is not of type Integer");
        assert_check_errors(&spec, &[(8, &message)]);
    }
    for (written, shown) in [
        ("7, 7", "7"),
        ("18446744073709551615, 18446744073709551615", LARGE),
    ] {
        let spec = format!(
            "{HEAD}{}",
            term(&[&format!("attr f : Integer in {written}")])
        );
        let message = format!("attr \"f\" in term \"G\": duplicate allowed value {shown:?}");
        assert_check_errors(&spec, &[(8, &message)]);
    }
    // A rule and a `where` test refuse the same values.
    for value in ["1.5", "1e30", "inf"] {
        let message = format!(
            "value {value:?} of attribute \"G.f\" is not of type Integer (expected a whole number)"
        );
        assert_check_errors(
            &single(&[&format!("must g.f == {value}")], &["attr f : Integer"]),
            &[(13, &message)],
        );
        assert_check_errors(
            &single(
                &[&format!("where g.f == {value}"), "must g.c == red"],
                &["attr f : Integer"],
            ),
            &[(13, &message)],
        );
    }
}

/// The solver matches the rule value to the declared value as the parser
/// does: the rule removes the one value of the domain.
#[test]
fn rule_that_removes_the_one_large_allowed_value_is_a_domain_conflict() {
    assert_one_conflict(
        &single(&[&format!("must g.f != {LARGE}")], &[&in_large()]),
        "conflict_domain_",
    );
    assert_no_conflicts(&single(&[&format!("must g.f == {LARGE}")], &[&in_large()]));
}

/// `1` and `1.0` are one guard value, with `attr k : Float` and with no
/// `term` line at all.
#[test]
fn two_bare_numbers_of_equal_numeric_value_are_one_guard_value() {
    for declared in [term(&["attr k : Float"]), String::new()] {
        assert_one_conflict(
            &guarded_pair("g.k == 1", "g.k == 1.0", &declared),
            "conflict_equality_",
        );
        assert_one_conflict(
            &guarded_pair("g.k == 0", "g.k == -0.0", &declared),
            "conflict_equality_",
        );
    }
}

/// Guards that were disjoint stay disjoint: two numbers, and two quoted
/// texts that would be one number when bare.
#[test]
fn guards_with_two_numbers_or_two_quoted_texts_stay_disjoint() {
    for declared in [term(&["attr k : Float"]), String::new()] {
        assert_no_conflicts(&guarded_pair("g.k == 1", "g.k == 2", &declared));
    }
    // A quoted value is a `String`: no `Float` attribute is declared here.
    for declared in [term(&["attr k : String"]), String::new()] {
        assert_no_conflicts(&guarded_pair("g.k == \"1\"", "g.k == \"1.0\"", &declared));
    }
}

/// A `&&` without a space beside it joins two tests for `raki check`: each
/// test is checked on its own attribute.
#[test]
fn glued_double_ampersand_joins_two_tests_for_check() {
    let attrs = ["attr k : Integer in 1, 2", "attr j : Integer"];
    for guard in [
        "where g.k == 1&&g.j == 5",
        "where g.k == 1&& g.j == 5",
        "where g.k == 1 &&g.j == 5",
        "where g.k == 1 && g.j == 5",
    ] {
        assert_check_ok(&single(&[guard, "must g.c == red"], &attrs));
    }
    assert_check_errors(
        &single(&["where g.k == 3&&g.j == 5", "must g.c == red"], &attrs),
        &[(
            13,
            "value \"3\" of attribute \"G.k\" is not an allowed value (allowed: 1, 2)",
        )],
    );
    assert_check_errors(
        &single(&["where g.k == 1&&g.j == x", "must g.c == red"], &attrs),
        &[(
            13,
            "value \"x\" of attribute \"G.j\" is not of type Integer (expected a whole number)",
        )],
    );
}

/// The solver reads the glued `&&` as the one with spaces: the two guards
/// are disjoint on `k`, with and without a `term` line.
#[test]
fn glued_double_ampersand_guards_are_disjoint_as_the_spaced_ones() {
    let declared = term(&["attr k : Integer in 1, 2", "attr j : Integer"]);
    for declared in [declared, String::new()] {
        assert_no_conflicts(&guarded_pair(
            "g.k == 1&&g.j == 5",
            "g.k == 2&&g.j == 5",
            &declared,
        ));
        assert_no_conflicts(&guarded_pair(
            "g.k == 1 && g.j == 5",
            "g.k == 2 && g.j == 5",
            &declared,
        ));
        // The same value of `k` on both sides: compared.
        assert_one_conflict(
            &guarded_pair("g.k == 1&&g.j == 5", "g.k == 1&&g.j == 5", &declared),
            "conflict_equality_",
        );
    }
}

/// Inside double quotes a `&&` is text: the guard has one test, whose value
/// is `a&&b`.
#[test]
fn double_ampersand_inside_quotes_is_the_value() {
    // The parser: the one test is checked against the `in` list.
    let attrs = ["attr s : String in \"a&&b\", \"a&&c\""];
    assert_check_ok(&single(
        &["where g.s == \"a&&b\"", "must g.c == red"],
        &attrs,
    ));
    assert_check_errors(
        &single(&["where g.s == \"a&&d\"", "must g.c == red"], &attrs),
        &[(
            13,
            "value \"a&&d\" of attribute \"G.s\" is not an allowed value (allowed: a&&b, a&&c)",
        )],
    );
    // The solver: two values are disjoint, one value is compared.
    for declared in [term(&attrs), String::new()] {
        assert_no_conflicts(&guarded_pair(
            "g.s == \"a&&b\"",
            "g.s == \"a&&c\"",
            &declared,
        ));
        assert_one_conflict(
            &guarded_pair("g.s == \"a&&b\"", "g.s == \"a&&b\"", &declared),
            "conflict_equality_",
        );
    }
}

/// `check --format json` gives a whole number outside the `i64` range with
/// its digits, not as the rounded float it is held as.
#[test]
fn large_allowed_value_keeps_its_digits_in_the_json_of_check() {
    let dir = TempDir::new();
    let path = dir.0.join("m.reqspec");
    let attr = format!("attr f : Integer in {LARGE}, -00{LARGE}, 7");
    std::fs::write(&path, single(&["must g.f == 7"], &[&attr])).expect("write spec");
    let output = raki_env::command()
        .args(["check", "--format", "json"])
        .arg(&path)
        .current_dir(&dir.0)
        .output()
        .expect("run raki");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{stdout}");
    assert!(
        stdout.contains(&format!("\"allowed\":[{LARGE},-{LARGE},7]")),
        "{stdout}"
    );
}

/// The `+` strip in the JSON of `check`: a large allowed value written with
/// a leading `+` and zeros is given with its digits alone, as a JSON number.
#[test]
fn large_allowed_value_written_with_a_plus_keeps_its_digits_in_the_json_of_check() {
    let dir = TempDir::new();
    let path = dir.0.join("m.reqspec");
    let attr = format!("attr f : Integer in +00{LARGE}, 7");
    std::fs::write(&path, single(&["must g.f == 7"], &[&attr])).expect("write spec");
    let output = raki_env::command()
        .args(["check", "--format", "json"])
        .arg(&path)
        .current_dir(&dir.0)
        .output()
        .expect("run raki");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{stdout}");
    assert!(
        stdout.contains(&format!("\"allowed\":[{LARGE},7]")),
        "{stdout}"
    );
}

/// The largest 64-bit integer and the whole number after it are two values
/// of an `in` list for the solver, in either order: rules that remove both
/// leave no value.
#[test]
fn integer_inside_the_range_is_not_matched_to_the_large_one_next_to_it() {
    let (inside, outside) = ("9223372036854775807", "9223372036854775808");
    let rules = [
        &format!("must g.f != {inside}"),
        &format!("must g.f != {outside}"),
    ];
    for attr in [
        format!("attr f : Integer in {inside}, {outside}"),
        format!("attr f : Integer in {outside}, {inside}"),
    ] {
        assert_one_conflict(&single(&[rules[0], rules[1]], &[&attr]), "conflict_domain_");
        assert_no_conflicts(&single(&[rules[0], rules[0]], &[&attr]));
        assert_no_conflicts(&single(&[rules[1], rules[1]], &[&attr]));
    }
}

/// With several `forall` lines too, two guards that differ only in the
/// spelling of one number are one guard.
#[test]
fn two_spellings_of_a_number_are_one_guard_value_under_several_forall_lines() {
    let pair = |left: &str, right: &str| {
        let guard = |value: &str| format!("where g.k == {value} and g.k == 2");
        format!(
            "{HEAD}{}{}",
            claim("p", &["forall h : m.H", &guard(left), "must g.c == red"]),
            claim("q", &["forall h : m.H", &guard(right), "must g.c == blue"])
        )
    };
    assert_one_conflict(&pair("1", "1.0"), "conflict_equality_");
    assert_one_conflict(&pair("1", "1"), "conflict_equality_");
}

/// A `&&` between spaces is a word of the `where` line: the words on its
/// two sides are no test.
#[test]
fn double_ampersand_between_an_operator_and_a_word_gives_no_test() {
    assert_check_ok(&single(
        &["where g.k == && x", "must g.c == red"],
        &["attr k : Integer"],
    ));
}

/// A `||` is a word of the `where` line too: the words on its two sides
/// are no test, and a whole test beside it is still checked.
#[test]
fn double_pipe_between_an_operator_and_a_word_gives_no_test() {
    let attrs = ["attr k : Integer", "attr j : Integer"];
    for guard in ["where g.k == || x", "where g.k ==||x", "where g.k ||== x"] {
        assert_check_ok(&single(&[guard, "must g.c == red"], &attrs));
    }
    for guard in ["where g.k == x || g.j == 5", "where g.k == x||g.j == 5"] {
        let text = single(&[guard, "must g.c == red"], &attrs);
        assert_eq!(text.lines().nth(12), Some(guard));
        assert_check_errors(
            &text,
            &[(
                13,
                "value \"x\" of attribute \"G.k\" is not of type Integer (expected a whole number)",
            )],
        );
    }
}

/// The bare word `or` is a joint of the `where` line in any letter case,
/// as the solver reads it: the words on its two sides are no test, and a
/// whole test beside it is still checked.
#[test]
fn or_in_any_letter_case_between_an_operator_and_a_word_gives_no_test() {
    let attrs = ["attr k : Integer", "attr j : Integer"];
    for or in ["OR", "Or", "oR", "or"] {
        let guard = format!("where g.k == {or} x");
        assert_check_ok(&single(&[&guard, "must g.c == red"], &attrs));
    }
    let listed = ["attr k : Integer in 1, 2", "attr j : Integer"];
    for or in ["OR", "Or"] {
        let guard = format!("where g.k == 1 {or} g.j == 5");
        assert_check_ok(&single(&[&guard, "must g.c == red"], &listed));
        let guard = format!("where g.k == 3 {or} g.j == 5");
        let text = single(&[&guard, "must g.c == red"], &listed);
        assert_eq!(text.lines().nth(12), Some(guard.as_str()));
        assert_check_errors(
            &text,
            &[(
                13,
                "value \"3\" of attribute \"G.k\" is not an allowed value (allowed: 1, 2)",
            )],
        );
    }
}
