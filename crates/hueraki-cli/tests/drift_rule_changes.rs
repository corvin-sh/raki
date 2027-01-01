//! Process tests of what `raki drift --from A --to B` calls a changed rule:
//! everything the rule says, and never the line it stands on.
//!
//! Same style as `tests/drift_from_to.rs`: zero external test crates, RAII
//! temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new() -> Self {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "raki-drift-rule-changes-{}-{nanos}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("temp dir create");
        TempDirGuard(path)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn raki(cwd: &Path, args: &[&str]) -> (i32, String) {
    let output = raki_env::command()
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn raki");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8(output.stdout).expect("stdout utf8"),
    )
}

/// The exit code and stdout of `raki drift` between two texts that both pass
/// `raki check`.
fn drift(from: &str, to: &str) -> (i32, String) {
    let dir = TempDirGuard::new();
    std::fs::write(dir.0.join("n.md"), "# notes\n").expect("write notes");
    for (name, text) in [("from.reqspec", from), ("to.reqspec", to)] {
        std::fs::write(dir.0.join(name), text).expect("write spec");
        let (code, stdout) = raki(&dir.0, &["check", name]);
        assert_eq!(code, 0, "raki check {name}: {stdout}\n{text}");
    }
    raki(
        &dir.0,
        &["drift", "--from", "from.reqspec", "--to", "to.reqspec"],
    )
}

/// `from` -> `to` gives one changed-rule event that names `parts`.
fn assert_changed(name: &str, from: &str, to: &str, parts: &str) {
    let (code, stdout) = drift(from, to);
    assert_eq!(code, 1, "{name}: {stdout}");
    assert!(stdout.starts_with("drift_events=1\n"), "{name}: {stdout}");
    assert!(
        stdout.contains(" kind=ClaimAssertionsChanged "),
        "{name}: {stdout}"
    );
    assert!(
        stdout.ends_with(&format!(" changed without explicit resolution: {parts}\n")),
        "{name}: expected the parts {parts:?}: {stdout}"
    );
}

/// `from` -> `to` gives no event.
fn assert_unchanged(name: &str, from: &str, to: &str) {
    let (code, stdout) = drift(from, to);
    assert!(stdout.starts_with("drift_events=0\n"), "{name}: {stdout}");
    assert_eq!(code, 0, "{name}: {stdout}");
}

const BASE: &str = r#"module m

person dana {
  email = "dana@example.com"
}
person bob {
  email = "bob@example.com"
}
priority P1 = 1
priority P2 = 2

source r1 = markdown("n.md") lines 1..1
source r2 = markdown("n.md") lines 1..1

enum Who = customer, courier, staff
enum Door = open, locked

term Attempt owner dana "One try to open a door."
  attr who : Who
  attr late : Bool
  attr door : Door

term Code owner dana "The pickup code of one parcel."
  attr hours : Integer

requirement A_customer
  owner dana
  priority P1
  source r1
{
  forall a : Attempt
  where a.who == customer and a.late == true
  must a.door == locked
}

requirement B_staff
  owner dana
  priority P1
  source r1
{
  forall a : Attempt
  where a.who == staff
  must a.door == open
}

requirement C_expiry
  owner dana
  priority P1
  source r1
{
  forall c : Code
  must c.hours == 72
}
"#;

const NEW_RULE: &str = "requirement N_new\n  owner dana\n  priority P1\n  source r1\n{\n  forall c : Code\n  must c.hours >= 1\n}\n";

/// `text` with the first `old` replaced; `old` must be there.
fn edit(text: &str, old: &str, new: &str) -> String {
    assert!(text.contains(old), "{old:?} is not in the text");
    text.replacen(old, new, 1)
}

/// The start of the rules A, B and C of [`BASE`].
fn rule_starts() -> [usize; 3] {
    ["requirement A_", "requirement B_", "requirement C_"]
        .map(|header| BASE.find(header).expect("rule header"))
}

/// [`BASE`] with an edit in its last rule.
fn edit_last_rule(old: &str, new: &str) -> String {
    let (head, last) = BASE.split_at(rule_starts()[2]);
    format!("{head}{}", edit(last, old, new))
}

#[test]
fn every_edit_of_a_rule_is_one_event_and_a_moved_line_is_none() {
    let [a, b, c] = rule_starts();
    // (edit, text, kind of the one event and the end of its line)
    let changed = Some("ClaimAssertionsChanged");
    let cases: [(&str, String, Option<&str>, &str); 17] = [
        (
            "value 72 -> 48",
            edit(BASE, "== 72", "== 48"),
            changed,
            ": assertions",
        ),
        (
            "rule added at the end",
            format!("{BASE}\n{NEW_RULE}"),
            Some("ClaimAdded"),
            "",
        ),
        (
            "last rule removed",
            BASE[..c].to_owned(),
            Some("ClaimRemoved"),
            "",
        ),
        (
            "who it applies to",
            edit(BASE, "a.who == customer", "a.who == courier"),
            changed,
            ": condition",
        ),
        (
            "condition blanked, line kept",
            edit(BASE, "  where a.who == staff", ""),
            changed,
            ": condition",
        ),
        (
            "must -> should",
            edit_last_rule("must", "should"),
            changed,
            ": modality",
        ),
        (
            "priority P1 -> P2",
            edit_last_rule("P1", "P2"),
            changed,
            ": priority",
        ),
        (
            "owner dana -> bob",
            edit_last_rule("owner dana", "owner bob"),
            changed,
            ": owner",
        ),
        (
            "cited source r1 -> r2",
            edit_last_rule("source r1", "source r2"),
            changed,
            ": source",
        ),
        // Changed enums and terms are not compared yet: reporting them is
        // left to a follow-up issue, which changes these two rows.
        (
            "enum value added",
            edit(BASE, "open, locked", "open, locked, ajar"),
            None,
            "",
        ),
        (
            "term text reworded",
            edit(BASE, "One try to open a door.", "Any touch of a door."),
            None,
            "",
        ),
        (
            "rule added at the top",
            format!("{}{NEW_RULE}\n{}", &BASE[..a], &BASE[a..]),
            Some("ClaimAdded"),
            "",
        ),
        (
            "first rule removed",
            format!("{}{}", &BASE[..a], &BASE[b..]),
            Some("ClaimRemoved"),
            "",
        ),
        (
            "condition line removed",
            edit(BASE, "  where a.who == customer and a.late == true\n", ""),
            changed,
            ": condition",
        ),
        (
            "one blank line at the top",
            edit(BASE, "module m\n", "module m\n\n"),
            None,
            "",
        ),
        (
            "two rules swapped",
            format!("{}{}{}{}", &BASE[..a], &BASE[b..c], &BASE[a..b], &BASE[c..]),
            None,
            "",
        ),
        (
            "two halves of `and` swapped",
            edit(
                BASE,
                "a.who == customer and a.late == true",
                "a.late == true and a.who == customer",
            ),
            None,
            "",
        ),
    ];
    for (name, text, kind, end) in cases {
        assert_ne!(text, BASE, "{name}");
        let (code, stdout) = drift(BASE, &text);
        let events = usize::from(kind.is_some());
        assert!(
            stdout.starts_with(&format!("drift_events={events}\n")),
            "{name}: {stdout}"
        );
        assert_eq!(code, i32::from(kind.is_some()), "{name}: {stdout}");
        if let Some(kind) = kind {
            assert!(
                stdout.contains(&format!(" kind={kind} ")),
                "{name}: {stdout}"
            );
            assert!(stdout.trim_end().ends_with(end), "{name}: {stdout}");
        }
    }
}

#[test]
fn comments_and_indentation_are_no_change() {
    assert_unchanged(
        "comment line in a rule",
        BASE,
        &edit(BASE, "  must a.door", "  # why\n\n  must a.door"),
    );
    assert_unchanged("other indentation", BASE, &BASE.replace("\n  ", "\n\t    "));
}

#[test]
fn kind_status_hardness_and_subject_are_part_of_the_rule() {
    for (name, old, new, parts) in [
        ("kind", "requirement C_", "policy C_", "kind"),
        ("soft", "requirement C_", "soft requirement C_", "hardness"),
        (
            "status",
            "source r1\n",
            "source r1\n  status proposed\n",
            "status",
        ),
        ("forall", "c : Code", "k : Code", "condition"),
        ("must_not", "must ", "must_not ", "modality"),
        ("may", "must ", "may ", "modality"),
        ("operator", "== 72", ">= 72", "assertions"),
        ("property", "c.hours", "c.hours.max", "assertions"),
        (
            "line added",
            "== 72\n",
            "== 72\n  should c.hours >= 1\n",
            "assertions",
        ),
    ] {
        assert_changed(name, BASE, &edit_last_rule(old, new), parts);
    }
    let all = edit_last_rule("dana", "bob").replace(
        "must c.hours == 72",
        "where c.hours != 1\n  should c.hours == 48",
    );
    assert_changed("all", BASE, &all, "modality, owner, condition, assertions");

    let subject = |line: &str| {
        edit_last_rule(
            "forall c : Code\n  must c.hours",
            &format!("{line}\n  must hours"),
        )
    };
    assert_changed(
        "subject name",
        &subject("subject code"),
        &subject("subject parcel"),
        "subject",
    );
    assert_changed(
        "subject type",
        &subject("subject code : Code"),
        &subject("subject code : Attempt"),
        "subject",
    );
}

#[test]
fn a_guard_with_or_keeps_its_order_and_quotes_are_text() {
    // The rule is about a type no `term` line declares, so any value is legal.
    let rule = |guard: &str, lines: &str| {
        edit_last_rule(
            "  forall c : Code\n  must c.hours == 72\n",
            &format!("  forall x : Thing\n  where {guard}\n{lines}"),
        )
    };
    let guard = |text: &str| rule(text, "  must x.k == 1\n");
    for (from, to) in [
        (
            "x.a == 1 and x.b == 2 or x.c == 3",
            "x.c == 3 and x.b == 2 or x.a == 1",
        ),
        (
            "x.a == 1 and x.b == 2 OR x.c == 3",
            "x.c == 3 and x.b == 2 OR x.a == 1",
        ),
        (
            "x.a == 1 and x.b == 2 || x.c == 3",
            "x.c == 3 and x.b == 2 || x.a == 1",
        ),
        (
            "(x.a == 1 or x.b == 2) and x.c == 3",
            "(x.c == 3 or x.b == 2) and x.a == 1",
        ),
        ("x.a == \"p and q\"", "x.a == \"q and p\""),
        ("x.a == \"p\" and x.b == 1", "x.a == \"p and x.b == 1\""),
    ] {
        assert_changed(from, &guard(from), &guard(to), "condition");
    }
    assert_unchanged(
        "quoted `and`",
        &guard("x.a == \"p and q\" and x.b == 1"),
        &guard("x.b == 1 and x.a == \"p and q\""),
    );

    let lines = |text: &str| rule("x.a == 1", text);
    let (one, two) = ("  must x.k == 1\n", "  must x.j == 2\n");
    assert_unchanged(
        "assertion lines swapped",
        &lines(&format!("{one}{two}")),
        &lines(&format!("{two}{one}")),
    );
    assert_changed(
        "one of two equal lines removed",
        &lines(&format!("{one}{one}")),
        &lines(one),
        "assertions",
    );
    assert_changed(
        "modalities of two lines swapped",
        &lines("  must x.k == 1\n  should x.j == 2\n"),
        &lines("  should x.k == 1\n  must x.j == 2\n"),
        "modality",
    );
    assert_changed(
        "number -> quoted number",
        &lines(one),
        &lines("  must x.k == \"1\"\n"),
        "assertions",
    );
}

/// One claim name may be declared more than once: each declaration counts.
#[test]
fn a_change_in_the_first_of_two_declarations_of_one_name_is_reported() {
    let [_, _, c] = rule_starts();
    let second = edit(&BASE[c..], "== 72", ">= 1");
    let twice = format!("{BASE}\n{second}");
    assert_changed(
        "first declaration",
        &twice,
        &edit(&twice, "== 72", "== 48"),
        "assertions",
    );
    assert_changed("one of two removed", &twice, BASE, "number of declarations");
    let swapped = format!("{}{second}\n{}", &BASE[..c], &BASE[c..]);
    assert_unchanged("declarations swapped", &twice, &swapped);
}

/// The blank line moves every claim of the spec of this repository. The
/// `hash` clauses are left out of both copies: with one, `raki drift` reads the
/// cited file, and a public copy of the repository does not hold all of them.
#[test]
fn a_blank_line_in_the_spec_of_this_repository_changes_no_claim() {
    let spec = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../raki.reqspec");
    let text = std::fs::read_to_string(&spec).expect("read raki.reqspec");
    let text: String = text
        .lines()
        .map(|line| match line.split_once(" hash \"") {
            Some((source, _)) if line.starts_with("source ") => format!("{source}\n"),
            _ => format!("{line}\n"),
        })
        .collect();
    let (first, rest) = text.split_once('\n').expect("a first line");
    let (code, stdout) = drift(&text, &format!("{first}\n\n{rest}"));
    assert_eq!(
        stdout.matches("kind=ClaimAssertionsChanged").count(),
        0,
        "{stdout}"
    );
    assert!(stdout.starts_with("drift_events=0\n"), "{stdout}");
    assert_eq!(code, 0, "{stdout}");
}
