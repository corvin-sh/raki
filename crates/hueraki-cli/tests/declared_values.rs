//! Process tests for the declared values of a spec
//! (`docs/adr/0040-declared-values-are-enforced.md`):
//!
//! - a closed domain (an `enum` type or an `in` list) that the rules leave
//!   without a value is one `conflict_domain_...` conflict;
//! - an enum word in a `where` test is checked like one in a rule;
//! - a value of the wrong kind on a `Bool` or an `Integer` attribute, and a
//!   value outside an `in` list, are refused with the line number;
//! - a spec without `term` and `enum` lines gives what it gave.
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
            "raki-declared-values-{}-{}",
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

/// The head of every spec of this file: 14 lines.
const HEAD: &str = r#"module m

person sam {
  email = "sam@example.com"
}

person rita {
  email = "rita@example.com"
}

priority P0 = 0
priority P1 = 1

source note = markdown("docs/n.md") lines 1..1
"#;

/// The declarations of the measured table. They stand after the claims, so
/// they move no line of a claim.
const DECLARATIONS: &str = r#"
enum Color = red, green, blue
enum Hand = left, right

term Button owner sam "A button of the interface."
  attr color : Color
  attr size : Integer
  attr on : Bool
  attr r : Integer in 0, 255
  attr ttl : Integer
  attr tone : Color in red, green

term Arm owner sam "An arm of a body."
  attr side : Hand
"#;

/// One claim: `keyword name`, its owner and priority, and the body lines.
fn claim(keyword: &str, name: &str, owner: &str, priority: &str, body: &[&str]) -> String {
    let mut text =
        format!("\n{keyword} {name}\n  owner {owner}\n  priority {priority}\n  source note\n{{\n");
    for line in body {
        text.push_str("  ");
        text.push_str(line);
        text.push('\n');
    }
    text.push_str("}\n");
    text
}

/// A spec with the claims `claim_a` (of sam) and `claim_b` (of rita) and the
/// declarations. The first body line of `claim_a` is line 21 of the spec.
fn pair(a: &[&str], b: &[&str]) -> String {
    format!(
        "{HEAD}{}{}{DECLARATIONS}",
        claim("policy", "claim_a", "sam", "P0", a),
        claim("requirement", "claim_b", "rita", "P1", b)
    )
}

/// A spec with the one claim `claim_a` and the declarations. The first body
/// line of the claim is line 21, the second is line 22.
fn single(body: &[&str]) -> String {
    format!(
        "{HEAD}{}{DECLARATIONS}",
        claim("policy", "claim_a", "sam", "P0", body)
    )
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn run_output(output: Output) -> Run {
    Run {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// Run `raki <command> <spec> <args>` on a spec text.
fn raki(command: &str, text: &str, args: &[&str]) -> Run {
    let dir = TempDir::new();
    let path = dir.0.join("m.reqspec");
    std::fs::write(&path, text).expect("write spec");
    run_output(
        raki_env::command()
            .arg(command)
            .arg(&path)
            .args(args)
            .current_dir(&dir.0)
            .output()
            .expect("run raki"),
    )
}

/// The conflict lines of the text output of `raki conflicts`.
fn conflict_lines(run: &Run) -> Vec<&str> {
    run.stdout
        .lines()
        .filter(|line| line.starts_with("conflict="))
        .collect()
}

/// Assert that `raki conflicts` gives exactly one conflict, a domain
/// conflict of kind `hard_contradiction` with these assertion labels, in the
/// text and in the JSON output.
fn assert_one_domain_conflict(text: &str, labels: &[&str]) {
    let run = raki("conflicts", text, &[]);
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    let lines = conflict_lines(&run);
    assert_eq!(lines.len(), 1, "{}", run.stdout);
    assert!(
        lines[0].starts_with("conflict=conflict_domain_"),
        "{}",
        lines[0]
    );
    assert!(
        lines[0].contains(" kind=hard_contradiction "),
        "{}",
        lines[0]
    );
    assert!(
        lines[0].contains(&format!(" assertions={} ", labels.join(","))),
        "{}",
        lines[0]
    );

    let json = raki("conflicts", text, &["--format", "json"]);
    assert_eq!(json.code, Some(1), "{}", json.stdout);
    assert_eq!(
        json.stdout.matches("\"id\":\"conflict_").count(),
        1,
        "{}",
        json.stdout
    );
    assert!(
        json.stdout.contains("\"id\":\"conflict_domain_"),
        "{}",
        json.stdout
    );
    assert!(
        json.stdout.contains("\"kind\":\"hard_contradiction\""),
        "{}",
        json.stdout
    );
    let quoted: Vec<String> = labels.iter().map(|label| format!("\"{label}\"")).collect();
    let listed = format!("[{}]", quoted.join(","));
    assert!(
        json.stdout.contains(&format!("\"unsat_core\":{listed}")),
        "{}",
        json.stdout
    );
    assert!(
        json.stdout.contains(&format!("\"assertions\":{listed}")),
        "{}",
        json.stdout
    );
}

fn assert_no_conflicts(text: &str) {
    let run = raki("conflicts", text, &[]);
    assert_eq!(run.code, Some(0), "{}{}", run.stdout, run.stderr);
    assert_eq!(run.stdout, "no conflicts\n");
    let json = raki("conflicts", text, &["--format", "json"]);
    assert_eq!(json.code, Some(0), "{}", json.stdout);
    assert!(json.stdout.contains("\"conflicts\":0"), "{}", json.stdout);
}

/// Assert that `raki check` refuses the spec with exactly this error line.
fn assert_refused(text: &str, line: &str) {
    let run = raki("check", text, &[]);
    assert_eq!(run.code, Some(1), "{line}: {}{}", run.stdout, run.stderr);
    let errors: Vec<&str> = run
        .stderr
        .lines()
        .filter(|l| l.starts_with("line "))
        .collect();
    assert_eq!(errors, [line], "{}", run.stderr);
    // The solver commands report the parse error and no solver result.
    let conflicts = raki("conflicts", text, &[]);
    assert_eq!(conflicts.code, Some(1), "{line}");
    assert!(conflicts.stderr.contains(line), "{}", conflicts.stderr);
    assert!(!conflicts.stdout.contains("no conflicts"), "{line}");
}

fn assert_accepted(text: &str, what: &str) {
    let run = raki("check", text, &[]);
    assert_eq!(run.code, Some(0), "{what}: {}{}", run.stdout, run.stderr);
}

const LABEL_A: &str = "claim_claim_a::assertion_line_22";
const LABEL_B: &str = "claim_claim_b::assertion_line_31";

// ---------------------------------------------------------------------------
// The closed domain
// ---------------------------------------------------------------------------

/// `claim_closed_domain_without_a_value_is_a_conflict`: the two `side` rows
/// of the measured table. With `enum Hand = left, right`, forbidding `left`
/// and forbidding `right` is one domain conflict, in both spellings.
#[test]
fn two_claims_that_exclude_both_values_of_an_enum_are_one_domain_conflict() {
    for (a, b) in [
        ("must_not a.side == left", "must_not a.side == right"),
        ("must a.side != left", "must a.side != right"),
    ] {
        let text = pair(&["forall a : m.Arm", a], &["forall a : m.Arm", b]);
        assert_one_domain_conflict(&text, &[LABEL_A, LABEL_B]);
        let run = raki("conflicts", &text, &[]);
        let line = conflict_lines(&run)[0];
        // The owners of both claims decide, as for every other conflict.
        assert!(
            line.contains(" owners=rita@example.com,sam@example.com "),
            "{line}"
        );
        assert!(
            line.contains(
                "explanation=no declared value of m.Arm.side is left (declared: left, right): "
            ),
            "{line}"
        );
        let json = raki("conflicts", &text, &["--format", "json"]);
        assert!(
            json.stdout.contains(
                "\"sides\":[{\"claim\":\"claim_claim_a\",\"owner\":\"sam@example.com\"},\
                 {\"claim\":\"claim_claim_b\",\"owner\":\"rita@example.com\"}]"
            ),
            "{}",
            json.stdout
        );

        // The control: with a third value in `Hand` one value is left.
        let third = text.replace("enum Hand = left, right", "enum Hand = left, right, both");
        assert_ne!(third, text);
        assert_no_conflicts(&third);
        // And without the declarations nothing closes the attribute.
        assert_no_conflicts(&text.replace(DECLARATIONS, ""));
    }
}

/// The core of a domain conflict lists every assertion that removed a value
/// and no other, also for three claims on an enum of three values.
#[test]
fn domain_conflict_lists_every_assertion_that_removed_a_value() {
    let third = claim(
        "requirement",
        "claim_c",
        "rita",
        "P1",
        &[
            "forall b : m.Button",
            "must b.color != blue",
            "should b.color != red",
            "may b.color != green",
            "must b.size == 1",
        ],
    );
    let text = format!(
        "{HEAD}{}{}{third}{DECLARATIONS}",
        claim(
            "policy",
            "claim_a",
            "sam",
            "P0",
            &["forall b : m.Button", "must_not b.color == red"]
        ),
        claim(
            "requirement",
            "claim_b",
            "rita",
            "P1",
            &["forall b : m.Button", "must b.color != green"]
        ),
    );
    assert_one_domain_conflict(
        &text,
        &[LABEL_A, LABEL_B, "claim_claim_c::assertion_line_40"],
    );
    let json = raki("conflicts", &text, &["--format", "json"]);
    for claim in ["claim_claim_a", "claim_claim_b", "claim_claim_c"] {
        assert!(
            json.stdout.contains(&format!("{{\"claim\":\"{claim}\",")),
            "{}",
            json.stdout
        );
    }
    // Two of the three values removed: one is left.
    assert_no_conflicts(&text.replace("must b.color != blue", "must b.size >= 0"));
}

/// The domain is the `in` list when the `attr` line has one, else the values
/// of the enum; an attribute with neither has none. A `should`, a `may`, a
/// `contains` and a bound remove no value.
#[test]
fn domain_is_the_in_list_else_the_enum_and_only_obligations_remove_a_value() {
    let on = |a: &str, b: &str| pair(&["forall b : m.Button", a], &["forall b : m.Button", b]);
    // `attr r : Integer in 0, 255`.
    assert_one_domain_conflict(
        &on("must_not b.r == 0", "must b.r != 255"),
        &[LABEL_A, LABEL_B],
    );
    // `attr tone : Color in red, green`: the `in` list, not the enum.
    assert_one_domain_conflict(
        &on("must_not b.tone == red", "must_not b.tone == green"),
        &[LABEL_A, LABEL_B],
    );
    // `attr color : Color` has the three values of the enum.
    assert_no_conflicts(&on("must_not b.color == red", "must_not b.color == green"));
    // `attr size : Integer` and `attr on : Bool` have no domain.
    assert_no_conflicts(&on("must_not b.size == 0", "must_not b.size == 255"));
    assert_no_conflicts(&on("must_not b.on == true", "must_not b.on == false"));
    // What removes no value.
    for other in [
        "should b.r != 255",
        "may b.r != 255",
        "must b.r < 255",
        "must_not b.r >= 255",
    ] {
        assert_no_conflicts(&on("must_not b.r == 0", other));
    }
    let run = raki(
        "conflicts",
        &on("must_not b.r == 0", "must_not b.r contains 255"),
        &[],
    );
    assert!(!run.stdout.contains("conflict_domain_"), "{}", run.stdout);
}

/// Values are intersected only among rules that can hold for the same
/// thing: disjoint `where` guards are not combined, and bound subjects of
/// one type are one thing.
#[test]
fn domain_is_intersected_only_among_rules_that_overlap() {
    let guarded = |left: &str, right: &str| {
        pair(
            &["forall a : m.Arm", left, "must_not a.side == left"],
            &["forall a : m.Arm", right, "must_not a.side == right"],
        )
    };
    assert_no_conflicts(&guarded("where a.kind == x", "where a.kind == y"));
    let labels = [
        "claim_claim_a::assertion_line_23",
        "claim_claim_b::assertion_line_33",
    ];
    assert_one_domain_conflict(&guarded("where a.kind == x", "where a.kind == x"), &labels);
    assert_one_domain_conflict(&guarded("where a.kind == x", "where a.size == y"), &labels);

    // Two bound subjects of one type, whatever their names, and a bound
    // subject next to a `forall` block of the type.
    let bound = pair(
        &["subject body.left_arm : m.Arm", "must_not side == left"],
        &["subject body.right_arm : m.Arm", "must_not side == right"],
    );
    assert_one_domain_conflict(&bound, &[LABEL_A, LABEL_B]);
    let mixed = pair(
        &["subject body.left_arm : m.Arm", "must_not side == left"],
        &["forall a : m.Arm", "must a.side != right"],
    );
    assert_one_domain_conflict(&mixed, &[LABEL_A, LABEL_B]);
    // Unbound subjects have no declared attribute.
    assert_no_conflicts(&pair(
        &["subject body.arm", "must_not body.side == left"],
        &["subject body.arm", "must_not body.side == right"],
    ));
    // Two types as written are two attributes.
    assert_no_conflicts(&pair(
        &["forall a : m.Arm", "must_not a.side == left"],
        &["forall a : Arm", "must_not a.side == right"],
    ));
}

/// A pair that is an equality conflict already is reported once, with the
/// id it had before the declarations were read by the solver.
#[test]
fn equality_conflict_on_a_declared_attribute_is_reported_once() {
    let text = pair(
        &["forall a : m.Arm", "must a.side == left"],
        &["forall a : m.Arm", "must a.side == right"],
    );
    let run = raki("conflicts", &text, &[]);
    assert_eq!(run.code, Some(1));
    let lines = conflict_lines(&run);
    assert_eq!(lines.len(), 1, "{}", run.stdout);
    assert!(
        lines[0].starts_with("conflict=conflict_equality_"),
        "{}",
        lines[0]
    );
    // The id is the one of the same two claims without declarations.
    let plain = raki("conflicts", &text.replace(DECLARATIONS, ""), &[]);
    assert_eq!(conflict_lines(&plain), lines);
}

/// Every command that solves reads the declarations: `propose` (the base
/// and the candidate), `inbox`, `lineage`, and `conflicts` with the
/// declarations in the overlay spec.
#[test]
fn every_solver_command_solves_with_the_declarations() {
    let text = pair(
        &["forall a : m.Arm", "must_not a.side == left"],
        &["forall a : m.Arm", "must_not a.side == right"],
    );
    let inbox = raki("inbox", &text, &["sam@example.com"]);
    assert!(
        inbox.stdout.contains("conflict_domain_"),
        "{}{}",
        inbox.stdout,
        inbox.stderr
    );
    let lineage = raki("lineage", &text, &["claim:claim_claim_a"]);
    assert!(
        lineage.stdout.contains("conflict_domain_"),
        "{}{}",
        lineage.stdout,
        lineage.stderr
    );

    // `propose`: the candidate removes the last value the base leaves.
    let dir = TempDir::new();
    let base = format!(
        "{HEAD}{}{DECLARATIONS}",
        claim(
            "policy",
            "claim_a",
            "sam",
            "P0",
            &["forall a : m.Arm", "must_not a.side == left"]
        )
    );
    let spec = dir.0.join("m.reqspec");
    std::fs::write(&spec, &base).expect("write spec");
    let fragment = dir.0.join("change.frag");
    std::fs::write(
        &fragment,
        claim(
            "requirement",
            "claim_b",
            "rita",
            "P1",
            &["forall a : m.Arm", "must_not a.side == right"],
        ),
    )
    .expect("write fragment");
    let propose = run_output(
        raki_env::command()
            .arg("propose")
            .arg(&spec)
            .arg("--claims")
            .arg(&fragment)
            .current_dir(&dir.0)
            .output()
            .expect("run raki"),
    );
    assert_eq!(
        propose.code,
        Some(1),
        "{}{}",
        propose.stdout,
        propose.stderr
    );
    assert!(
        propose.stdout.contains("conflict_domain_"),
        "{}{}",
        propose.stdout,
        propose.stderr
    );
    assert!(
        propose.stdout.contains("introduced=1"),
        "{}",
        propose.stdout
    );

    // The declarations in the overlay spec: the public spec alone has no
    // conflict, the two as one spec have the domain conflict.
    let public = text.replace(DECLARATIONS, "");
    std::fs::write(&spec, &public).expect("write spec");
    let overlay = dir.0.join("private.reqspec");
    std::fs::write(&overlay, format!("extends \"m\"\n{DECLARATIONS}")).expect("write overlay");
    let conflicts = |args: &[&str]| {
        run_output(
            raki_env::command()
                .arg("conflicts")
                .arg(&spec)
                .args(args)
                .current_dir(&dir.0)
                .output()
                .expect("run raki"),
        )
    };
    let alone = conflicts(&[]);
    assert_eq!(alone.stdout, "no conflicts\n", "{}", alone.stderr);
    let layered = conflicts(&["--overlay-spec", overlay.to_str().expect("utf-8 path")]);
    assert_eq!(
        layered.code,
        Some(1),
        "{}{}",
        layered.stdout,
        layered.stderr
    );
    assert!(
        layered.stdout.contains("conflict=conflict_domain_"),
        "{}",
        layered.stdout
    );
}

/// A rule value is matched to a declared value as the parser matches it to
/// the `in` list: exactly on an `Integer` attribute, by its number on a
/// `Float` attribute. No rule that `raki check` accepts is left out.
#[test]
fn rule_value_is_matched_to_the_declared_value_as_the_parser_reads_it() {
    let spec = |attr: &str, first: &str, second: &str| {
        format!(
            "{HEAD}{}{}\nterm Gauge owner sam \"A gauge.\"\n  attr level : {attr}\n",
            claim(
                "policy",
                "claim_a",
                "sam",
                "P0",
                &[
                    "forall g : m.Gauge",
                    &format!("must_not g.level == {first}")
                ]
            ),
            claim(
                "requirement",
                "claim_b",
                "rita",
                "P1",
                &[
                    "forall g : m.Gauge",
                    &format!("must_not g.level == {second}")
                ]
            )
        )
    };
    for (attr, first, second) in [
        (
            "Integer in 9007199254740992, 9007199254740993",
            "9007199254740992",
            "9007199254740993",
        ),
        // The integer literal above 2^53 is the float of the `in` list.
        ("Float in 1, 9007199254740993", "1", "9007199254740993"),
        // `-0.0` is `0`.
        ("Float in 0, 1", "-0.0", "1"),
    ] {
        let text = spec(attr, first, second);
        assert_accepted(&text, attr);
        assert_one_domain_conflict(&text, &[LABEL_A, LABEL_B]);
    }
    // One of two whole numbers that are the same float, excluded twice,
    // leaves the other.
    assert_no_conflicts(&spec(
        "Integer in 9007199254740992, 9007199254740993",
        "9007199254740993",
        "9007199254740993",
    ));
}

/// `must_not l.grip == <value>` under `where l.<guard>`, as a claim.
fn grip_rule(name: &str, guard: &str, value: &str) -> String {
    claim(
        "policy",
        name,
        "sam",
        "P1",
        &[
            "forall l : m.Limb",
            &format!("where l.{guard}"),
            &format!("must_not l.grip == {value}"),
        ],
    )
}

/// The claims of a spec whose domain search is long: twelve guard
/// attributes with three disjoint rules each, all on `near`, and three
/// rules with disjoint guards on `z`, one on `far` and two on `near`. No
/// rule removes `none`, so nothing is searched.
fn limb_claims() -> String {
    let mut text = grip_rule("z0", "z == v0", "far")
        + &grip_rule("z1", "z == v1", "near")
        + &grip_rule("z2", "z == v2", "near");
    for attribute in 0..12 {
        for guard in ["x", "y", "w"] {
            text.push_str(&grip_rule(
                &format!("k{attribute}{guard}"),
                &format!("k{attribute} == {guard}"),
                "near",
            ));
        }
    }
    text
}

const LIMB: &str = "\nterm Limb owner sam \"A limb.\"\n  attr grip : String in near, far, none\n";

/// The rule that removes `none` under a guard disjoint from the one of the
/// rule on `far`: no group empties the domain, and there are 3^12 groups to
/// look at, more than the step limit.
fn last_grip_rule() -> String {
    grip_rule("z9", "z == v9", "none")
}

const UNDECIDED: &str = "undecided closed domain of m.Limb.grip: the search stopped after";

/// A domain search that stops at its step limit with no conflict found is
/// never silent: `raki conflicts` exits 1 with the solver status `unknown`
/// and the diagnostic, and does not print `no conflicts`.
#[test]
fn stopped_domain_search_with_no_conflict_found_is_unknown() {
    let base = format!("{HEAD}{}{LIMB}", limb_claims());
    assert_no_conflicts(&base);

    let stopped = format!("{HEAD}{}{}{LIMB}", limb_claims(), last_grip_rule());
    assert_accepted(&stopped, "the spec parses");
    let run = raki("conflicts", &stopped, &[]);
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert!(!run.stdout.contains("no conflicts"), "{}", run.stdout);
    assert!(conflict_lines(&run).is_empty(), "{}", run.stdout);
    let json = raki("conflicts", &stopped, &["--format", "json"]);
    assert_eq!(json.code, Some(1), "{}", json.stdout);
    assert!(
        json.stdout.contains("\"status\":\"unknown\""),
        "{}",
        json.stdout
    );
    assert!(json.stdout.contains(UNDECIDED), "{}", json.stdout);
    assert!(json.stdout.contains("\"conflicts\":0"), "{}", json.stdout);
}

/// The read-only `raki propose` is never `ok` when the domain search of the
/// candidate stopped: `unknown`, exit 1, and the report shows the
/// diagnostic, on a Sat base and on a base whose own search stopped.
#[test]
fn propose_is_never_ok_when_the_domain_search_of_the_candidate_stopped() {
    let dir = TempDir::new();
    let spec = dir.0.join("m.reqspec");
    let fragment = dir.0.join("change.frag");
    let propose = |base: &str, change: &str, args: &[&str]| {
        std::fs::write(&spec, base).expect("write spec");
        std::fs::write(&fragment, change).expect("write fragment");
        run_output(
            raki_env::command()
                .arg("propose")
                .arg(&spec)
                .arg("--claims")
                .arg(&fragment)
                .args(args)
                .current_dir(&dir.0)
                .output()
                .expect("run raki"),
        )
    };
    let candidate_line = format!("candidate: diagnostic={UNDECIDED}");
    let other = claim(
        "requirement",
        "other",
        "rita",
        "P1",
        &["forall l : m.Limb", "must l.length == 3"],
    );

    // A Sat base: the fragment adds the rule that makes the search long.
    let sat_base = format!("{HEAD}{}{LIMB}", limb_claims());
    let run = propose(&sat_base, &last_grip_rule(), &[]);
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains(&candidate_line), "{}", run.stdout);
    assert!(!run.stdout.contains("base: status="), "{}", run.stdout);
    assert!(
        run.stdout
            .ends_with("unknown: introduced=0 resolved=0 escalated=0 existing=0\n"),
        "{}",
        run.stdout
    );
    let json = propose(&sat_base, &last_grip_rule(), &["--format", "json"]);
    assert_eq!(json.code, Some(1), "{}", json.stdout);
    assert!(
        json.stdout.contains("\"status\":\"unknown\""),
        "{}",
        json.stdout
    );
    assert!(
        json.stdout
            .contains(&format!("\"candidate_solver_diagnostics\":[\"{UNDECIDED}")),
        "{}",
        json.stdout
    );
    assert!(!json.stdout.contains("base_status"), "{}", json.stdout);

    // The same base with a fragment that stops no search is judged as
    // before.
    let run = propose(&sat_base, &other, &[]);
    assert_eq!(run.code, Some(0), "{}{}", run.stdout, run.stderr);
    assert!(!run.stdout.contains("candidate:"), "{}", run.stdout);
    assert!(
        run.stdout
            .ends_with("ok: introduced=0 resolved=0 escalated=0 existing=0\n"),
        "{}",
        run.stdout
    );
    let json = propose(&sat_base, &other, &["--format", "json"]);
    assert!(
        !json.stdout.contains("candidate_solver_diagnostics"),
        "{}",
        json.stdout
    );

    // A base whose own search stopped: its status is Unknown, and the
    // search of the candidate stops as well.
    let stopped_base = format!("{HEAD}{}{}{LIMB}", limb_claims(), last_grip_rule());
    let run = propose(&stopped_base, &other, &[]);
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout
            .contains(&format!("base: status=Unknown diagnostic={UNDECIDED}")),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains(&candidate_line), "{}", run.stdout);
    assert!(
        run.stdout
            .ends_with("unknown: introduced=0 resolved=0 escalated=0 existing=0\n"),
        "{}",
        run.stdout
    );
}

/// The same on a base that has a conflict (its solver result is Unsat) and
/// whose own search does not stop: the conflict of the base is `existing`,
/// the fragment introduces none, and the stopped search of the candidate
/// still makes the run `unknown`, exit 1, with the diagnostic in the text
/// and in the JSON report.
#[test]
fn propose_on_an_unsat_base_is_never_ok_when_the_domain_search_of_the_candidate_stopped() {
    let dir = TempDir::new();
    let spec = dir.0.join("m.reqspec");
    let fragment = dir.0.join("change.frag");
    let propose = |base: &str, change: &str, args: &[&str]| {
        std::fs::write(&spec, base).expect("write spec");
        std::fs::write(&fragment, change).expect("write fragment");
        run_output(
            raki_env::command()
                .arg("propose")
                .arg(&spec)
                .arg("--claims")
                .arg(&fragment)
                .args(args)
                .current_dir(&dir.0)
                .output()
                .expect("run raki"),
        )
    };
    let length = |name: &str, value: &str| {
        claim(
            "requirement",
            name,
            "rita",
            "P1",
            &["forall l : m.Limb", &format!("must l.length == {value}")],
        )
    };
    let unsat_base = format!(
        "{HEAD}{}{}{}{LIMB}",
        limb_claims(),
        length("short", "3"),
        length("long", "4")
    );
    // The base is Unsat with one conflict, and its search is complete.
    let base = raki("conflicts", &unsat_base, &["--format", "json"]);
    assert_eq!(base.code, Some(1), "{}", base.stdout);
    assert!(
        base.stdout.contains("\"solver_status\":\"unsat\"")
            && base.stdout.contains("\"conflicts\":1")
            && !base.stdout.contains("undecided closed domain"),
        "{}",
        base.stdout
    );

    let run = propose(&unsat_base, &last_grip_rule(), &[]);
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout
            .contains(&format!("candidate: diagnostic={UNDECIDED}")),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("base: status="), "{}", run.stdout);
    assert!(
        run.stdout
            .ends_with("unknown: introduced=0 resolved=0 escalated=0 existing=1\n"),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("\nok: "), "{}", run.stdout);
    let json = propose(&unsat_base, &last_grip_rule(), &["--format", "json"]);
    assert_eq!(json.code, Some(1), "{}", json.stdout);
    assert!(
        json.stdout.contains("\"status\":\"unknown\""),
        "{}",
        json.stdout
    );
    assert!(
        json.stdout
            .contains(&format!("\"candidate_solver_diagnostics\":[\"{UNDECIDED}")),
        "{}",
        json.stdout
    );

    // The same base with a fragment that stops no search is `ok`: the
    // conflict of the base is not the fragment's.
    let other = claim(
        "requirement",
        "other",
        "rita",
        "P1",
        &["forall l : m.Limb", "must l.width == 3"],
    );
    let run = propose(&unsat_base, &other, &[]);
    assert_eq!(run.code, Some(0), "{}{}", run.stdout, run.stderr);
    assert!(!run.stdout.contains("candidate:"), "{}", run.stdout);
    assert!(
        run.stdout
            .ends_with("ok: introduced=0 resolved=0 escalated=0 existing=1\n"),
        "{}",
        run.stdout
    );
}

// ---------------------------------------------------------------------------
// Enum words in a `where` test
// ---------------------------------------------------------------------------

const REDD: &str =
    "line 22: value \"redd\" of attribute \"Button.color\" is not in enum \"Color\"; did you mean \"red\"?";

/// `claim_guard_enum_word_outside_enum_refused`: every `where` row of the
/// measured table. The word `redd` is refused on the line of the `where`
/// with the did-you-mean of the rule check, in every form of the guard.
#[test]
fn enum_word_outside_the_enum_in_a_where_test_is_refused_in_every_guard_form() {
    // The rule row of the table, for comparison: the same message.
    assert_refused(
        &single(&["forall b : m.Button", "must b.color == redd"]),
        REDD,
    );
    for guard in [
        "where b.color == redd",
        "where b.color == \"redd\"",
        "where (b.color == redd)",
        "where b.color != redd",
        "where b.color == redd and b.size == 1",
        "where b.color == red or b.color == redd",
    ] {
        let text = single(&["forall b : m.Button", guard, "must b.size == 1"]);
        assert_refused(&text, REDD);
        let json = raki("check", &text, &["--format", "json"]);
        assert_eq!(json.code, Some(1), "{guard}");
        assert!(
            json.stdout.contains("\"status\":\"parse_error\""),
            "{}",
            json.stdout
        );
    }
    // The row that hid a conflict: the guard with the typo was disjoint from
    // the guard with the right word. It is refused now.
    let hidden = pair(
        &[
            "forall b : m.Button",
            "where b.color == redd",
            "must b.size == 1",
        ],
        &[
            "forall b : m.Button",
            "where b.color == red",
            "must b.size == 2",
        ],
    );
    assert_refused(&hidden, REDD);
}

/// A `where` test with a value of the enum is accepted in the same forms,
/// and a test on a name that is not declared is not checked.
#[test]
fn where_test_with_an_enum_value_or_on_an_undeclared_name_is_accepted() {
    for guard in [
        "where b.color == red",
        "where b.color == \"red\"",
        "where (b.color == red)",
        "where b.color != red",
        "where b.color == red and b.size == 1",
        "where b.color == red or b.color == green",
        // An attribute the term does not declare.
        "where b.colour == redd",
    ] {
        let text = single(&["forall b : m.Button", guard, "must b.size == 1"]);
        assert_accepted(&text, guard);
    }
    // A type that names no declared term.
    assert_accepted(
        &single(&[
            "forall b : m.Link",
            "where b.color == redd",
            "must b.size == 1",
        ]),
        "a type that is no term",
    );
    // The two guards are the same guard, so the rules still conflict.
    let same = pair(
        &[
            "forall b : m.Button",
            "where b.color == red",
            "must b.size == 1",
        ],
        &[
            "forall b : m.Button",
            "where b.color == \"red\"",
            "must b.size == 2",
        ],
    );
    let run = raki("conflicts", &same, &[]);
    assert_eq!(conflict_lines(&run).len(), 1, "{}", run.stdout);
}

// ---------------------------------------------------------------------------
// Value kind and allowed values
// ---------------------------------------------------------------------------

/// `claim_value_of_wrong_kind_or_outside_allowed_refused`: every wrong-kind
/// row of the measured table, and the `300` row. Each is refused with the
/// line number, the value, the attribute and the declared type.
#[test]
fn value_of_the_wrong_kind_or_outside_the_allowed_values_is_refused_in_a_rule() {
    for (rule, message) in [
        (
            "must b.on == \"yes\"",
            "value \"yes\" of attribute \"Button.on\" is not of type Bool (expected true or false)",
        ),
        (
            "must b.on == 1",
            "value \"1\" of attribute \"Button.on\" is not of type Bool (expected true or false)",
        ),
        (
            "must b.ttl == \"1 hour\"",
            "value \"1 hour\" of attribute \"Button.ttl\" is not of type Integer (expected a whole number)",
        ),
        (
            "must b.size == \"3\"",
            "value \"3\" of attribute \"Button.size\" is not of type Integer (a quoted value is a String; write 3)",
        ),
        (
            "must b.size == 1.5",
            "value \"1.5\" of attribute \"Button.size\" is not of type Integer (expected a whole number)",
        ),
        // A number is named as it is written.
        (
            "must b.size == 3.50",
            "value \"3.50\" of attribute \"Button.size\" is not of type Integer (expected a whole number)",
        ),
        (
            "must b.r == 300",
            "value \"300\" of attribute \"Button.r\" is not an allowed value (allowed: 0, 255)",
        ),
        // In the enum, and not in the `in` list of the attribute.
        (
            "must b.tone == blue",
            "value \"blue\" of attribute \"Button.tone\" is not an allowed value (allowed: red, green)",
        ),
        // A quoted `true` is a String.
        (
            "must b.on == \"true\"",
            "value \"true\" of attribute \"Button.on\" is not of type Bool (a quoted value is a String; write true)",
        ),
    ] {
        let text = single(&["forall b : m.Button", rule]);
        assert_refused(&text, &format!("line 22: {message}"));
        // Under a bound subject, as under `forall`.
        let bare = rule.replace(" b.", " ");
        let text = single(&["subject ui.banner : m.Button", &bare]);
        assert_refused(&text, &format!("line 22: {message}"));
    }
    for rule in [
        "must b.on == true",
        "must_not b.on == false",
        "must b.size == 3",
        "must b.ttl <= 60",
        "must b.r == 255",
        "must b.r != 0",
        "must b.tone == green",
        // A whole number too large for an Integer value is a whole number.
        "must b.size <= 18446744073709551615",
    ] {
        assert_accepted(&single(&["forall b : m.Button", rule]), rule);
        let bare = rule.replace(" b.", " ");
        assert_accepted(&single(&["subject ui.banner : m.Button", &bare]), &bare);
    }
}

/// A whole number too large for an Integer value is of the kind Integer and
/// in no `in` list. `nan` in an `in` list is a value a rule can name.
#[test]
fn large_whole_number_and_nan_are_read_as_they_are_declared() {
    assert_refused(
        &single(&["forall b : m.Button", "must b.r == 18446744073709551615"]),
        "line 22: value \"18446744073709551615\" of attribute \"Button.r\" is not an allowed value (allowed: 0, 255)",
    );
    let gauge = |rule: &str| {
        format!(
            "{HEAD}{}\nterm Gauge owner sam \"A gauge.\"\n  attr f : Float in nan, 1\n",
            claim(
                "policy",
                "claim_a",
                "sam",
                "P0",
                &["forall g : m.Gauge", rule]
            )
        )
    };
    assert_accepted(&gauge("must g.f == nan"), "nan");
    // The declared `nan` is a value of the domain for the solver too.
    assert_one_domain_conflict(
        &format!(
            "{HEAD}{}\nterm Gauge owner sam \"A gauge.\"\n  attr f : Float in nan, 1\n",
            claim(
                "policy",
                "claim_a",
                "sam",
                "P0",
                &[
                    "forall g : m.Gauge",
                    "must_not g.f == nan",
                    "must_not g.f == 1"
                ]
            )
        ),
        &[
            "claim_claim_a::assertion_line_22",
            "claim_claim_a::assertion_line_23",
        ],
    );
    assert_refused(
        &gauge("must g.f == 2"),
        "line 22: value \"2\" of attribute \"Gauge.f\" is not an allowed value (allowed: NaN, 1)",
    );
}

/// A `||` written without spaces joins two tests of a `where` line: both
/// are checked, and neither value holds the `||`.
#[test]
fn where_tests_joined_by_a_glued_double_pipe_are_both_checked() {
    let guarded = |guard: &str| single(&["forall b : m.Button", guard, "must b.size == 1"]);
    assert_accepted(
        &guarded("where b.color == red||b.color == green"),
        "glued ||",
    );
    assert_refused(
        &guarded("where b.color == red||b.color == redd"),
        "line 22: value \"redd\" of attribute \"Button.color\" is not in enum \"Color\"; did you mean \"red\"?",
    );
}

/// A fragment of declarations only can leave a closed domain of two claims
/// of the spec without a value. That conflict is one the fragment
/// introduces, not one the spec has.
#[test]
fn propose_counts_a_conflict_that_only_the_declarations_of_the_fragment_make() {
    let dir = TempDir::new();
    let claims = format!(
        "{}{}",
        claim(
            "policy",
            "claim_a",
            "sam",
            "P0",
            &["forall a : m.Arm", "must_not a.side == left"]
        ),
        claim(
            "requirement",
            "claim_b",
            "rita",
            "P1",
            &["forall a : m.Arm", "must_not a.side == right"]
        )
    );
    let fragment = dir.0.join("change.frag");
    std::fs::write(
        &fragment,
        "enum Hand = left, right\n\nterm Arm owner sam \"An arm of a body.\"\n  attr side : Hand\n",
    )
    .expect("write fragment");
    let propose = |base: &str| {
        let spec = dir.0.join("m.reqspec");
        std::fs::write(&spec, base).expect("write spec");
        run_output(
            raki_env::command()
                .arg("propose")
                .arg(&spec)
                .arg("--claims")
                .arg(&fragment)
                .current_dir(&dir.0)
                .output()
                .expect("run raki"),
        )
    };
    let run = propose(&format!("{HEAD}{claims}"));
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout.contains("conflict conflict_domain_")
            && run.stdout.contains(" proposed=- ")
            && run.stdout.contains("introduced=1")
            && run.stdout.contains("existing=0"),
        "{}",
        run.stdout
    );
    // A conflict the spec has on its own stays an existing one.
    let equal = claim(
        "policy",
        "claim_c",
        "sam",
        "P0",
        &["forall a : m.Arm", "must a.reach == 1", "must a.reach == 2"],
    );
    let run = propose(&format!("{HEAD}{equal}"));
    assert_eq!(run.code, Some(0), "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout.contains("introduced=0") && run.stdout.contains("existing=1"),
        "{}",
        run.stdout
    );
    // The spec has a domain conflict on `side` between two claims, and the
    // fragment makes a second one on `grip` between the same two: the one
    // on `grip` is introduced, the one on `side` is not.
    let both = |name: &str, kind: &str, value: &str| {
        claim(
            kind,
            name,
            "sam",
            "P0",
            &[
                "forall a : m.Arm",
                &format!("must_not a.grip == {value}"),
                &format!("must_not a.side == {value}"),
            ],
        )
    };
    let arm = |attr: &str| format!("\nterm Arm owner sam \"An arm.\"\n  attr {attr} : Hand\n");
    std::fs::write(&fragment, arm("grip")).expect("write fragment");
    let run = propose(&format!(
        "{HEAD}{}{}\nenum Hand = left, right\n{}",
        both("claim_a", "policy", "left"),
        both("claim_b", "requirement", "right"),
        arm("side")
    ));
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout.contains("introduced=1") && run.stdout.contains("existing=1"),
        "{}",
        run.stdout
    );
    let json = run_output(
        raki_env::command()
            .arg("propose")
            .arg(dir.0.join("m.reqspec"))
            .arg("--claims")
            .arg(&fragment)
            .args(["--format", "json"])
            .current_dir(&dir.0)
            .output()
            .expect("run raki"),
    );
    assert!(
        json.stdout
            .contains("no declared value of m.Arm.grip is left")
            && !json
                .stdout
                .contains("no declared value of m.Arm.side is left"),
        "{}",
        json.stdout
    );
}

/// The same refusals in a `where` test, with the line of the `where`:
/// `where b.on == "yes"` and `where b.r == 300`, in the guard forms of the
/// enum check and under a bound subject.
#[test]
fn value_of_the_wrong_kind_or_outside_the_allowed_values_is_refused_in_a_where_test() {
    let not_bool =
        "line 22: value \"yes\" of attribute \"Button.on\" is not of type Bool (expected true or false)";
    for guard in [
        "where b.on == \"yes\"",
        "where b.on == yes",
        "where (b.on == \"yes\")",
        "where b.on != \"yes\"",
        "where b.on == \"yes\" and b.size == 1",
        "where b.on == true or b.on == \"yes\"",
    ] {
        let text = single(&["forall b : m.Button", guard, "must b.size == 1"]);
        assert_refused(&text, not_bool);
    }
    let not_allowed =
        "line 22: value \"300\" of attribute \"Button.r\" is not an allowed value (allowed: 0, 255)";
    for guard in ["where b.r == 300", "where (b.r != 300)"] {
        let text = single(&["forall b : m.Button", guard, "must b.size == 1"]);
        assert_refused(&text, not_allowed);
    }
    assert_refused(
        &single(&["forall b : m.Button", "where b.size == \"3\"", "must b.size == 1"]),
        "line 22: value \"3\" of attribute \"Button.size\" is not of type Integer (a quoted value is a String; write 3)",
    );
    // Under a bound subject the path of a test is the attribute.
    assert_refused(
        &single(&[
            "subject x : Button",
            "where on == \"yes\"",
            "must size == 1",
        ]),
        not_bool,
    );
    assert_refused(
        &single(&["subject x : Button", "where r == 300", "must size == 1"]),
        not_allowed,
    );

    // The row that hid a conflict: `true` against `"yes"` were two disjoint
    // guards. The second is refused; with `true` twice the rules conflict.
    let hidden = pair(
        &[
            "forall b : m.Button",
            "where b.on == true",
            "must b.size == 1",
        ],
        &[
            "forall b : m.Button",
            "where b.on == \"yes\"",
            "must b.size == 2",
        ],
    );
    assert_refused(
        &hidden,
        "line 32: value \"yes\" of attribute \"Button.on\" is not of type Bool (expected true or false)",
    );
    for guard in [
        "where b.on == true",
        "where b.on != false and b.r == 255",
        "where (b.size == 3) or b.size == 4",
    ] {
        let text = single(&["forall b : m.Button", guard, "must b.size == 1"]);
        assert_accepted(&text, guard);
    }
}

// ---------------------------------------------------------------------------
// A `Float` value written in two ways, and an infinite one
// ---------------------------------------------------------------------------

/// A spec of 30 lines with `term Gauge` and its attribute `f : <attr>`, and
/// the claims `one` and `two`, each with one rule on `g.f`: line 20 and
/// line 29.
fn gauge(attr: &str, one: &str, two: &str) -> String {
    format!(
        "module demo\n\nperson alice {{\n  email = \"alice@example.com\"\n}}\n\n\
         priority P1 = 1\n\n\
         term Gauge owner alice \"A gauge.\"\n  attr f : {attr}\n\n\
         source notes = markdown(\"notes.md\") lines 1..1\n\n\
         requirement one\n  owner alice\n  priority P1\n  source notes\n{{\n  \
         forall g: Gauge\n  {one}\n}}\n\n\
         requirement two\n  owner alice\n  priority P1\n  source notes\n{{\n  \
         forall g: Gauge\n  {two}\n}}\n"
    )
}

/// The conflict id of the pair of the two rules of [`gauge`] after its
/// prefix: it is made of the two assertion labels, whatever the rules say.
const GAUGE_PAIR: &str = "17afc6cdb9cba224";

/// Assert that `raki check` accepts the spec and that `raki conflicts`
/// prints exactly one conflict line, the one of the pair of [`gauge`] with
/// this prefix, and exits 1; one conflict in the JSON output too.
fn assert_one_gauge_conflict(text: &str, prefix: &str) {
    assert_accepted(text, text);
    let run = raki("conflicts", text, &[]);
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    let lines = conflict_lines(&run);
    assert_eq!(lines.len(), 1, "{}", run.stdout);
    let start = format!(
        "conflict={prefix}{GAUGE_PAIR} kind=hard_contradiction owners=alice@example.com \
         assertions=claim_one::assertion_line_20,claim_two::assertion_line_29 "
    );
    assert!(lines[0].starts_with(&start), "{}", lines[0]);
    assert!(
        run.stdout.starts_with("status=Unsat conflicts=1\n"),
        "{}",
        run.stdout
    );
    let json = raki("conflicts", text, &["--format", "json"]);
    assert_eq!(json.code, Some(1), "{}", json.stdout);
    assert_eq!(
        json.stdout.matches("\"id\":\"conflict_").count(),
        1,
        "{}",
        json.stdout
    );
}

/// On `Float in 0, 1` a `must ==` and a `must_not ==` of the same number
/// leave no value, however the number is written. Written with one text the
/// pair is the equality conflict it was; written as `0` and `-0.0` it is
/// one domain conflict. No pair is reported twice.
#[test]
fn must_and_must_not_of_one_float_written_in_two_ways_are_one_conflict() {
    for (one, two) in [
        ("must g.f == 0", "must_not g.f == -0.0"),
        ("must g.f == -0.0", "must_not g.f == 0"),
        ("must g.f == 0", "must g.f != -0.0"),
        ("must_not g.f == -0.0", "must g.f == 0"),
    ] {
        assert_one_gauge_conflict(&gauge("Float in 0, 1", one, two), "conflict_domain_");
    }
    // Two integer literals that are one float.
    assert_one_gauge_conflict(
        &gauge(
            "Float in 9007199254740992, 1",
            "must g.f == 9007199254740993",
            "must_not g.f == 9007199254740992",
        ),
        "conflict_domain_",
    );
    // The control rows: one text is the equality conflict, and two
    // exclusions are the domain conflict, with the ids they had.
    assert_one_gauge_conflict(
        &gauge("Float in 0, 1", "must g.f == 0", "must_not g.f == 0"),
        "conflict_equality_",
    );
    assert_one_gauge_conflict(
        &gauge("Float in 1, 2", "must_not g.f == 1", "must_not g.f == 2"),
        "conflict_domain_",
    );
    // Two `must ==` with two texts of one number are the equality conflict
    // they are without declarations.
    assert_one_gauge_conflict(
        &gauge("Float in 0, 1", "must g.f == 0", "must g.f == -0.0"),
        "conflict_equality_",
    );
    // A `must ==` and the exclusion of another value leave a value.
    assert_no_conflicts(&gauge(
        "Float in 0, 1",
        "must g.f == 0",
        "must_not g.f == 1.0",
    ));
}

/// The pair written in two ways is reported once also next to other rules:
/// inside a group that empties the domain on its own it is part of that one
/// conflict, and next to the pair written with one text it is a second
/// pair, with its own two assertions.
#[test]
fn pair_written_in_two_ways_is_not_reported_next_to_a_group_that_holds_it() {
    let text = gauge(
        "Float in 0, 1",
        "must g.f == 0",
        "must_not g.f == -0.0\n  must_not g.f == 1",
    );
    let run = raki("conflicts", &text, &[]);
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    let lines = conflict_lines(&run);
    assert_eq!(lines.len(), 1, "{}", run.stdout);
    assert!(
        lines[0].contains(
            " assertions=claim_one::assertion_line_20,claim_two::assertion_line_29,\
             claim_two::assertion_line_30 "
        ),
        "{}",
        lines[0]
    );

    let text = gauge(
        "Float in 0, 1",
        "must g.f == 0",
        "must_not g.f == -0.0\n  must_not g.f == 0",
    );
    let run = raki("conflicts", &text, &[]);
    let lines = conflict_lines(&run);
    assert_eq!(lines.len(), 2, "{}", run.stdout);
    assert!(
        lines[0].starts_with("conflict=conflict_equality_")
            && lines[0]
                .contains(" assertions=claim_one::assertion_line_20,claim_two::assertion_line_30 "),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].starts_with(&format!("conflict=conflict_domain_{GAUGE_PAIR} "))
            && lines[1]
                .contains(" assertions=claim_one::assertion_line_20,claim_two::assertion_line_29 "),
        "{}",
        lines[1]
    );
}

/// An infinite `Float` (`1e999`, `inf`) is accepted and is a value of its
/// domain like any other number: it equals itself, and `-inf` is another
/// value.
#[test]
fn infinite_float_is_a_value_of_its_domain_and_its_sign_matters() {
    assert_one_gauge_conflict(
        &gauge(
            "Float in 1, 1e999",
            "must_not g.f == 1",
            "must_not g.f == 1e999",
        ),
        "conflict_domain_",
    );
    for (low, high) in [("-1e999", "1e999"), ("-inf", "inf")] {
        let domain = format!("Float in {low}, {high}");
        let rule = |verb: &str, value: &str| format!("{verb} g.f == {value}");
        // Both infinities removed: no value is left.
        assert_one_gauge_conflict(
            &gauge(&domain, &rule("must_not", high), &rule("must_not", low)),
            "conflict_domain_",
        );
        // One infinity removed twice, or kept while the other is removed:
        // the other sign is not matched.
        for (one, two) in [
            (rule("must_not", high), rule("must_not", high)),
            (rule("must_not", low), rule("must_not", low)),
            (rule("must", high), rule("must_not", low)),
            (rule("must", low), rule("must_not", high)),
        ] {
            let text = gauge(&domain, &one, &two);
            assert_accepted(&text, &text);
            assert_no_conflicts(&text);
        }
    }
    // `inf` and `1e999` are one value, with one text: the equality conflict.
    assert_one_gauge_conflict(
        &gauge(
            "Float in -inf, inf",
            "must g.f == inf",
            "must_not g.f == 1e999",
        ),
        "conflict_equality_",
    );
}

/// A wrong-kind and a not-allowed message show an `Integer` literal as it
/// is written (`007`, not `7`), in a rule and in a `where` test.
#[test]
fn integer_literal_is_shown_as_written_in_a_rule_and_in_a_where_test() {
    let not_bool =
        "line 22: value \"007\" of attribute \"Button.on\" is not of type Bool (expected true or false)";
    let not_allowed =
        "line 22: value \"007\" of attribute \"Button.r\" is not an allowed value (allowed: 0, 255)";
    let not_in_enum =
        "line 22: value \"007\" of attribute \"Button.color\" is not in enum \"Color\" (allowed: red, green, blue)";
    for (attribute, message) in [("on", not_bool), ("r", not_allowed), ("color", not_in_enum)] {
        assert_refused(
            &single(&["forall b : m.Button", &format!("must b.{attribute} == 007")]),
            message,
        );
        assert_refused(
            &single(&[
                "forall b : m.Button",
                &format!("where b.{attribute} == 007"),
                "must b.size == 1",
            ]),
            message,
        );
        // Under a bound subject, as under `forall`.
        assert_refused(
            &single(&[
                "subject ui.banner : m.Button",
                &format!("must {attribute} == 007"),
            ]),
            message,
        );
        assert_refused(
            &single(&[
                "subject x : Button",
                &format!("where {attribute} == 007"),
                "must size == 1",
            ]),
            message,
        );
    }
    // The issue's row: `attr f : Bool` and `must g.f == 007` on line 20.
    assert_refused(
        &gauge("Bool", "must g.f == 007", "must g.f == true"),
        "line 20: value \"007\" of attribute \"Gauge.f\" is not of type Bool (expected true or false)",
    );
    // A literal with leading zeros that is an allowed value is accepted.
    assert_accepted(
        &single(&["forall b : m.Button", "must b.r == 0255"]),
        "0255",
    );
}

// ---------------------------------------------------------------------------
// A spec without declarations
// ---------------------------------------------------------------------------

/// A spec without `term` and `enum` lines is read by none of the checks: the
/// values and guards that are refused next to declarations pass, and
/// `check` and `conflicts` print, byte for byte, what they printed before
/// the declared values were enforced, with the same conflict id.
#[test]
fn spec_without_declarations_gives_the_output_it_gave() {
    let text = format!(
        "{HEAD}{}{}",
        claim(
            "policy",
            "claim_a",
            "sam",
            "P0",
            &[
                "forall a : m.Arm",
                "where a.kind == \"yes\"",
                "must_not a.side == left",
                "must a.on == \"yes\"",
                "must a.size == 1.5",
            ]
        ),
        claim(
            "requirement",
            "claim_b",
            "rita",
            "P1",
            &[
                "forall a : m.Arm",
                "where a.kind == yes",
                "must_not a.side == right",
                "must a.on == 1",
                "must a.size == 1.5",
            ]
        )
    );
    let check = raki("check", &text, &[]);
    assert_eq!(check.code, Some(0), "{}", check.stderr);
    assert_eq!(
        check.stdout,
        "ok: module=m people=2 sources=1 segments=1 claims=2\n"
    );
    let check_json = raki("check", &text, &["--format", "json"]);
    assert_eq!(check_json.code, Some(0));
    assert_eq!(
        check_json.stdout,
        "{\"schema\":\"raki.spec-report.v1\",\"command\":\"check\",\"status\":\"ok\",\
         \"summary\":{\"module\":\"m\",\"people\":2,\"sources\":1,\"segments\":1,\"claims\":2,\
         \"spec_hash\":\"1c65f726608a6e21\"},\"items\":[],\"diagnostics\":[]}\n"
    );

    let conflicts = raki("conflicts", &text, &[]);
    assert_eq!(conflicts.code, Some(1));
    assert_eq!(
        conflicts.stdout,
        "status=Unsat conflicts=1\n\
         conflict=conflict_equality_ac5923b5a050fdf5 kind=hard_contradiction \
         owners=rita@example.com,sam@example.com \
         assertions=claim_claim_a::assertion_line_24,claim_claim_b::assertion_line_36 \
         explanation=claim_claim_a::assertion_line_24 requires a.on Equals yes, while \
         claim_claim_b::assertion_line_36 requires a.on Equals 1\n"
    );
    let conflicts_json = raki("conflicts", &text, &["--format", "json"]);
    assert_eq!(conflicts_json.code, Some(1));
    assert_eq!(
        conflicts_json.stdout,
        "{\"schema\":\"raki.spec-report.v1\",\"command\":\"conflicts\",\"status\":\"conflicts\",\
         \"summary\":{\"solver_status\":\"unsat\",\"constraints\":6,\"conflicts\":1,\
         \"unsat_core\":[\"claim_claim_a::assertion_line_24\",\"claim_claim_b::assertion_line_36\"],\
         \"solver_diagnostics\":[],\"spec_hash\":\"1c65f726608a6e21\"},\
         \"items\":[{\"id\":\"conflict_equality_ac5923b5a050fdf5\",\"kind\":\"hard_contradiction\",\
         \"sides\":[{\"claim\":\"claim_claim_a\",\"owner\":\"sam@example.com\"},\
         {\"claim\":\"claim_claim_b\",\"owner\":\"rita@example.com\"}],\
         \"assertions\":[\"claim_claim_a::assertion_line_24\",\"claim_claim_b::assertion_line_36\"],\
         \"explanation\":\"claim_claim_a::assertion_line_24 requires a.on Equals yes, while \
         claim_claim_b::assertion_line_36 requires a.on Equals 1\"}],\"diagnostics\":[]}\n"
    );
}
