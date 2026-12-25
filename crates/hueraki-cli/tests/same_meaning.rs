//! Regression set "the same meaning in other words": 30 cases, two claims
//! each, where a person reads the two claims as one statement or as a clash
//! and `raki conflicts` must come to the same outcome.
//!
//! The cases are the spec files of `tests/fixtures/same_meaning/`; the
//! manifest `manifest.txt` next to them holds one record per case (its
//! format is described at the top of that file). Run the set with
//!
//! ```sh
//! cargo test -p hueraki-cli --test same_meaning --locked -- --nocapture
//! ```
//!
//! It prints one line per case: the id, the expected outcome (the target),
//! the outcome raki gave, and `ok`, `gap` or `open`.
//!
//! - `asserted` rows have the right outcome today. The test fails when one
//!   of them does not give its target.
//! - `gap` rows have a wrong outcome today. The test prints them with their
//!   target and the issue that closes them and never fails on them, whatever
//!   raki returns. The wrong outcome is not an expected value anywhere: the
//!   manifest field `at_425a3f8` is a record and no assertion reads it.
//! - `open` rows depend on a relation or a hierarchy that is not declared.
//!   The test prints them with the reason and never fails on them.
//!
//! The change that makes a gap reachable moves its row from `gap` to
//! `asserted` in the same change: it edits `group` in the manifest and the
//! counts in [`EXPECTED_ASSERTED`] and [`EXPECTED_GAPS`] below. The test
//! fails when the manifest and these counts differ, so a row cannot change
//! its group unnoticed.
//!
//! The test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`).
//! No external test crates.

#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const MANIFEST: &str = "manifest.txt";

/// Number of rows the test asserts.
const EXPECTED_ASSERTED: usize = 13;

/// Number of gap rows per closing issue (`open`: no issue closes the row).
/// `#510 with #506` counts for `#510`.
const EXPECTED_GAPS: [(&str, usize); 5] = [
    ("#508", 0),
    ("#509", 5),
    ("#510", 2),
    ("#511", 4),
    ("open", 4),
];

/// Number of rows whose outcome depends on something that is not declared.
const EXPECTED_OPEN: usize = 2;

/// The values `closed_by` may have.
const CLOSED_BY: [&str; 7] = [
    "#508",
    "#509",
    "#510",
    "#510 with #506",
    "#511",
    "control",
    "open",
];

const CONFLICT: &str = "conflict";
const NO_CONFLICT: &str = "no conflict";
const COULD_NOT_DECIDE: &str = "could not decide";
const DEPENDS: &str = "depends";

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Group {
    Asserted,
    Gap,
    Open,
}

/// One record of the manifest.
#[derive(Debug)]
struct Row {
    id: String,
    file: String,
    layer: String,
    subject_a: String,
    subject_b: String,
    body_a: Vec<String>,
    body_b: Vec<String>,
    /// The `term`, `attr` and `enum` lines at the end of the spec file.
    declare: Vec<String>,
    person: String,
    /// What raki 425a3f8 returned. A record: printed in failure messages
    /// about the manifest itself, never compared with a result.
    at_425a3f8: String,
    target: String,
    closed_by: String,
    group: Group,
    reason: String,
}

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("same_meaning")
}

/// The value of the one `key` line of a record; panics when the key is
/// missing, empty or repeated.
fn one(record: &[(String, String)], key: &str, at: &str) -> String {
    let values = all(record, key);
    assert!(
        values.len() == 1 && !values[0].is_empty(),
        "manifest record {at}: expected one non-empty `{key}`, found {values:?}"
    );
    values[0].clone()
}

fn all(record: &[(String, String)], key: &str) -> Vec<String> {
    record
        .iter()
        .filter(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .collect()
}

fn parse_row(record: &[(String, String)]) -> Row {
    const KEYS: [&str; 14] = [
        "id",
        "file",
        "layer",
        "subject_a",
        "subject_b",
        "a",
        "b",
        "declare",
        "person",
        "at_425a3f8",
        "target",
        "closed_by",
        "group",
        "note",
    ];
    let id = one(record, "id", "(no id)");
    for (key, _) in record {
        assert!(
            KEYS.contains(&key.as_str()) || key == "reason",
            "manifest record {id}: unknown key `{key}`"
        );
    }
    let group = match one(record, "group", &id).as_str() {
        "asserted" => Group::Asserted,
        "gap" => Group::Gap,
        "open" => Group::Open,
        other => panic!("manifest record {id}: unknown group `{other}`"),
    };
    let subject_a = one(record, "subject_a", &id);
    let subject_b = match all(record, "subject_b").as_slice() {
        [] => subject_a.clone(),
        [subject] if !subject.is_empty() => subject.clone(),
        other => panic!("manifest record {id}: bad `subject_b` {other:?}"),
    };
    let reason = match (group, all(record, "reason").as_slice()) {
        (Group::Open, [reason]) if !reason.is_empty() => reason.clone(),
        (Group::Asserted | Group::Gap, []) => String::new(),
        (_, other) => panic!(
            "manifest record {id}: `reason` is for group `open` only, exactly once; found {other:?}"
        ),
    };
    let row = Row {
        file: one(record, "file", &id),
        layer: one(record, "layer", &id),
        subject_a,
        subject_b,
        body_a: all(record, "a"),
        body_b: all(record, "b"),
        declare: all(record, "declare"),
        person: one(record, "person", &id),
        at_425a3f8: one(record, "at_425a3f8", &id),
        target: one(record, "target", &id),
        closed_by: one(record, "closed_by", &id),
        group,
        reason,
        id,
    };
    let id = &row.id;
    assert!(
        row.file.is_ascii() && row.file.ends_with(".reqspec") && !row.file.contains('/'),
        "manifest record {id}: `file` must be an ASCII `.reqspec` name in the fixture directory"
    );
    assert!(
        !row.body_a.is_empty() && !row.body_b.is_empty(),
        "manifest record {id}: `a` and `b` need one assertion or more"
    );
    assert!(
        row.body_a.iter().chain(&row.body_b).all(|l| !l.is_empty()),
        "manifest record {id}: empty assertion"
    );
    assert!(
        CLOSED_BY.contains(&row.closed_by.as_str()),
        "manifest record {id}: unknown `closed_by` `{}`",
        row.closed_by
    );
    match row.group {
        Group::Asserted | Group::Gap => assert!(
            row.target == CONFLICT || row.target == NO_CONFLICT,
            "manifest record {id}: the target of an asserted or gap row is `{CONFLICT}` or \
             `{NO_CONFLICT}`, found `{}`",
            row.target
        ),
        Group::Open => assert!(
            row.target == DEPENDS && row.closed_by == "open",
            "manifest record {id}: an open row has target `{DEPENDS}` and closed_by `open`"
        ),
    }
    assert!(
        row.group != Group::Gap || row.closed_by != "control",
        "manifest record {id}: a control row cannot be a gap"
    );
    row
}

/// Reads the manifest: records separated by empty lines, `key: value` lines,
/// `#` comment lines.
fn read_manifest(dir: &Path) -> Vec<Row> {
    let path = dir.join(MANIFEST);
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut rows = Vec::new();
    let mut record: Vec<(String, String)> = Vec::new();
    for (number, line) in text.lines().chain(std::iter::once("")).enumerate() {
        if line.starts_with('#') {
            continue;
        }
        if line.trim().is_empty() {
            if !record.is_empty() {
                rows.push(parse_row(&record));
                record.clear();
            }
            continue;
        }
        let (key, value) = line
            .split_once(": ")
            .unwrap_or_else(|| panic!("manifest line {}: expected `key: value`", number + 1));
        // A `declare` value keeps its indentation: an `attr` line is written
        // under its `term` line.
        let value = if key == "declare" {
            value.trim_end()
        } else {
            value.trim()
        };
        record.push((key.to_owned(), value.to_owned()));
    }
    rows
}

/// One claim body: the `subject` line and the assertions, one per line.
fn body(subject: &str, assertions: &[String]) -> String {
    let mut text = format!("  subject {subject}\n");
    for assertion in assertions {
        text.push_str("  ");
        text.push_str(assertion);
        text.push('\n');
    }
    text
}

/// The base spec of the set, filled with the subjects and bodies of `row`,
/// and after an empty line its `declare` lines when it has any.
fn expected_spec(row: &Row) -> String {
    let mut declarations = String::new();
    for (index, line) in row.declare.iter().enumerate() {
        if index == 0 {
            declarations.push('\n');
        }
        declarations.push_str(line);
        declarations.push('\n');
    }
    format!(
        "module m\n\
         \n\
         person sam {{\n  email = \"sam@example.com\"\n}}\n\
         \n\
         person rita {{\n  email = \"rita@example.com\"\n}}\n\
         \n\
         priority P0 = 0\n\
         priority P1 = 1\n\
         \n\
         source note = markdown(\"docs/n.md\") lines 1..1\n\
         \n\
         policy claim_a\n  owner sam\n  priority P0\n  source note\n{{\n{a}}}\n\
         \n\
         requirement claim_b\n  owner rita\n  priority P1\n  source note\n{{\n{b}}}\n\
         {declarations}",
        a = body(&row.subject_a, &row.body_a),
        b = body(&row.subject_b, &row.body_b),
    )
}

/// The directory holds the manifest and the spec files of its records, and
/// nothing else; ids and files are unique.
fn check_directory(dir: &Path, rows: &[Row], problems: &mut Vec<String>) {
    let ids: BTreeSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let files: BTreeSet<&str> = rows.iter().map(|r| r.file.as_str()).collect();
    if ids.len() != rows.len() || files.len() != rows.len() {
        problems.push("the manifest repeats an id or a file".to_owned());
    }
    let mut expected: BTreeSet<String> = files.iter().map(|f| (*f).to_owned()).collect();
    expected.insert(MANIFEST.to_owned());
    let found: BTreeSet<String> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|entry| {
            entry
                .expect("read fixture directory entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    for name in found.difference(&expected) {
        problems.push(format!(
            "{name}: in the fixture directory, not in the manifest"
        ));
    }
    for name in expected.difference(&found) {
        problems.push(format!(
            "{name}: in the manifest, not in the fixture directory"
        ));
    }
}

/// The groups of the manifest have the sizes this file names.
fn check_counts(rows: &[Row], problems: &mut Vec<String>) {
    let count = |group: Group| rows.iter().filter(|r| r.group == group).count();
    let total =
        EXPECTED_ASSERTED + EXPECTED_GAPS.iter().map(|(_, n)| n).sum::<usize>() + EXPECTED_OPEN;
    if rows.len() != total {
        problems.push(format!(
            "the manifest has {} rows, expected {total}",
            rows.len()
        ));
    }
    if count(Group::Asserted) != EXPECTED_ASSERTED {
        problems.push(format!(
            "{} asserted rows, expected {EXPECTED_ASSERTED}",
            count(Group::Asserted)
        ));
    }
    if count(Group::Open) != EXPECTED_OPEN {
        problems.push(format!(
            "{} open rows, expected {EXPECTED_OPEN}",
            count(Group::Open)
        ));
    }
    for (issue, expected) in EXPECTED_GAPS {
        let found = rows
            .iter()
            .filter(|r| r.group == Group::Gap)
            // `#510 with #506` counts for `#510`.
            .filter(|r| r.closed_by.split(' ').next() == Some(issue))
            .count();
        if found != expected {
            problems.push(format!(
                "{found} gap rows closed by {issue}, expected {expected}"
            ));
        }
    }
}

fn raki(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_raki"))
        .env_remove("RAKI_OVERLAY_SPEC")
        .args(args)
        .output()
        .expect("run raki")
}

/// Reduces one `raki conflicts` run to `conflict`, `no conflict` or
/// `could not decide`; any other result is described as it is.
fn outcome(output: &Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let code = output.status.code();
    if code == Some(0) && stdout.lines().any(|l| l.trim() == "no conflicts") {
        NO_CONFLICT.to_owned()
    } else if code == Some(1) && stdout.lines().any(|l| l.starts_with("conflict=")) {
        CONFLICT.to_owned()
    } else if code == Some(1)
        && stdout
            .lines()
            .chain(stderr.lines())
            .any(|l| l.starts_with("solver could not decide"))
    {
        COULD_NOT_DECIDE.to_owned()
    } else {
        format!("unexpected result (exit {code:?})")
    }
}

#[test]
fn same_meaning_set_gives_the_target_of_every_asserted_row() {
    let dir = fixture_dir();
    let rows = read_manifest(&dir);
    let mut problems = Vec::new();
    check_directory(&dir, &rows, &mut problems);
    check_counts(&rows, &mut problems);

    let mut report = String::new();
    for row in &rows {
        let id = &row.id;
        let path = dir.join(&row.file);
        let spec = path.to_str().expect("utf-8 fixture path");

        match std::fs::read_to_string(&path) {
            Ok(text) if text == expected_spec(row) => {}
            Ok(_) => problems.push(format!(
                "{id}: {} differs from the base filled with its manifest record \
                 (layer `{}`, a person says `{}`, at 425a3f8 `{}`)",
                row.file, row.layer, row.person, row.at_425a3f8
            )),
            Err(e) => problems.push(format!("{id}: read {}: {e}", row.file)),
        }

        let check = raki(&["check", spec]);
        if check.status.code() != Some(0) {
            problems.push(format!(
                "{id}: `raki check` did not exit 0 (exit {:?}): {}",
                check.status.code(),
                String::from_utf8_lossy(&check.stderr).trim()
            ));
        }
        let got = outcome(&raki(&["conflicts", spec]));

        let verdict = match row.group {
            Group::Asserted => {
                if got == row.target {
                    "ok".to_owned()
                } else {
                    problems.push(format!("{id}: expected `{}`, got `{got}`", row.target));
                    "FAILED".to_owned()
                }
            }
            Group::Gap => {
                let closes = if row.closed_by == "open" {
                    "no issue closes it yet (open)".to_owned()
                } else {
                    format!("closed by {}", row.closed_by)
                };
                if got == row.target {
                    format!("gap: {closes}; the target is reached, move the row to `asserted`")
                } else {
                    format!("gap: {closes}")
                }
            }
            Group::Open => format!("open: {}", row.reason),
        };
        report.push_str(&format!(
            "{id:<6} expected: {:<12} got: {got:<17} {verdict}\n",
            row.target
        ));
    }
    print!("{report}");

    assert!(
        problems.is_empty(),
        "same-meaning set: {} problem(s):\n{}",
        problems.len(),
        problems.join("\n")
    );
}
