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
    raki_env::command().args(args).output().expect("run raki")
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

// ---- The two claims of an undecided `contains` pair ------------------------

/// Two rules about two types, `Document` and `Job`, each with one line on
/// `tags`; `doc_line` and `job_line` are the two assertion lines.
fn two_types(doc_line: &str, job_line: &str) -> String {
    format!(
        "module demo\n\
         person alice {{\n  email = \"alice@example.com\"\n}}\n\
         person bob {{\n  email = \"bob@example.com\"\n}}\n\
         priority P0 = 0\n\
         priority P1 = 1\n\
         source notes = markdown(\"notes.md\") lines 1..1\n\
         requirement doc_tags\n  owner alice\n  priority P1\n  source notes\n\
         {{\n  forall d: Document\n  {doc_line}\n}}\n\
         requirement job_tags\n  owner bob\n  priority P1\n  source notes\n\
         {{\n  forall j: Job\n  {job_line}\n}}\n"
    )
}

/// Run `raki conflicts <spec>` (text format, no `--explain`) on `text`; exit
/// code and stdout.
fn conflicts_text(text: &str) -> (Option<i32>, String) {
    let dir = TempDir::new();
    let spec = dir.write("spec.reqspec", text);
    let output = raki(&["conflicts", &spec]);
    (output.status.code(), stdout(&output))
}

const FIRST_LINE: &str =
    "solver could not decide: 1 unsupported rule(s); run 'raki conflicts --explain'\n";
const PAIR_LINE: &str =
    "undecided: claim_job_tags (contains) and claim_doc_tags (==) both constrain tags\n";
const HINT_LINE: &str = "hint: the two blocks are about different types (Job and Document); \
     write j.tags and d.tags to keep the attributes apart\n";

/// `claim_conflicts_text_names_undecided_contains_pair`: an attribute written
/// without the `forall` variable in two blocks of different types is one
/// attribute, so a `contains` next to an `==` is undecided. The default text
/// names both claims and says how to keep the two apart.
#[test]
fn undecided_pair_of_two_forall_types_names_both_claims_and_gives_the_hint() {
    let spec = two_types("must tags == \"public\"", "must tags contains \"nightly\"");
    let (code, out) = conflicts_text(&spec);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(out, format!("{FIRST_LINE}{PAIR_LINE}{HINT_LINE}"));
    assert!(
        out.contains("claim_job_tags") && out.contains("claim_doc_tags"),
        "{out}"
    );
    assert!(out.contains("j.tags") && out.contains("d.tags"), "{out}");
}

/// With `--explain` the lines printed before are unchanged, the `diagnostic=`
/// line names the pair, and the hint follows.
#[test]
fn undecided_pair_explain_keeps_its_lines_and_adds_the_hint() {
    let spec = two_types("must tags == \"public\"", "must tags contains \"nightly\"");
    let (code, out) = explain(&spec);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(
        out,
        format!(
            "status=Unknown constraints=2 conflicts=0\n\
             diagnostic=undecided contains for claim_job_tags::assertion_line_25: \
             overlaps Equals assertion claim_doc_tags::assertion_line_17 on tags\n\
             solver could not decide: 1 unsupported rule(s)\n\
             {HINT_LINE}"
        )
    );
}

/// The JSON output has no new key and the same diagnostic text.
#[test]
fn undecided_pair_leaves_the_json_output_as_it_was() {
    let spec = two_types("must tags == \"public\"", "must tags contains \"nightly\"");
    let (code, out) = conflicts_json(&spec);
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.starts_with(
            "{\"schema\":\"raki.spec-report.v1\",\"command\":\"conflicts\",\"status\":\"unknown\",\
             \"summary\":{\"solver_status\":\"unknown\",\"constraints\":2,\"conflicts\":0,\
             \"unsat_core\":[],\"solver_diagnostics\":[\"undecided contains for \
             claim_job_tags::assertion_line_25: overlaps Equals assertion \
             claim_doc_tags::assertion_line_17 on tags\"],\"spec_hash\":\""
        ),
        "{out}"
    );
    assert!(
        out.ends_with("\"},\"items\":[],\"diagnostics\":[]}\n"),
        "{out}"
    );
    assert!(!out.contains("hint"), "{out}");
}

/// Written with the variable of each block the two attributes have different
/// full ids: nothing is undecided.
#[test]
fn undecided_pair_is_decided_when_each_side_names_its_variable() {
    let spec = two_types(
        "must d.tags == \"public\"",
        "must j.tags contains \"nightly\"",
    );
    let (code, out) = conflicts_text(&spec);
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(out, "no conflicts\n");
}

/// A pair in blocks without a `forall` line is named, with no hint: there is
/// no variable to write.
#[test]
fn undecided_pair_without_forall_names_both_claims_and_gives_no_hint() {
    let spec = two("must x.y == \"a\"", "must_not x.y contains \"a\"");
    let (code, out) = conflicts_text(&spec);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(
        out,
        format!("{FIRST_LINE}undecided: claim_b (contains) and claim_a (==) both constrain y\n")
    );
    assert!(!out.contains("hint"), "{out}");
    let (code, out) = explain(&spec);
    assert_eq!(code, Some(1), "{out}");
    assert!(!out.contains("hint"), "{out}");
    assert!(
        out.ends_with("solver could not decide: 1 unsupported rule(s)\n"),
        "{out}"
    );
}

/// The hint writes every segment of a dotted attribute, and following it
/// decides the spec.
#[test]
fn undecided_pair_hint_keeps_the_segments_of_a_dotted_attribute() {
    let spec = two_types(
        "must meta.tags == \"public\"",
        "must meta.tags contains \"nightly\"",
    );
    let (code, out) = conflicts_text(&spec);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(
        out,
        format!(
            "{FIRST_LINE}{PAIR_LINE}\
             hint: the two blocks are about different types (Job and Document); \
             write j.meta.tags and d.meta.tags to keep the attributes apart\n"
        )
    );
    let spec = two_types(
        "must d.meta.tags == \"public\"",
        "must j.meta.tags contains \"nightly\"",
    );
    assert_eq!(
        conflicts_text(&spec),
        (Some(0), "no conflicts\n".to_owned())
    );
}

/// With one side written with its variable the two are still one attribute:
/// the hint is printed and names that side as written.
#[test]
fn undecided_pair_hint_is_printed_when_one_side_names_its_variable() {
    let spec = two_types(
        "must d.tags == \"public\"",
        "must tags contains \"nightly\"",
    );
    let (code, out) = conflicts_text(&spec);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(out, format!("{FIRST_LINE}{PAIR_LINE}{HINT_LINE}"));
}

/// Two attributes that end in `requires` are compared whatever their types
/// are (ADR-0026 section 4): the variable does not keep them apart, so the
/// pair is named and no hint is printed.
#[test]
fn undecided_pair_on_requires_gives_no_hint() {
    for (doc_line, job_line) in [
        ("must requires == \"p\"", "must requires contains \"n\""),
        ("must d.requires == \"p\"", "must j.requires contains \"n\""),
    ] {
        let (code, out) = conflicts_text(&two_types(doc_line, job_line));
        assert_eq!(code, Some(1), "{out}");
        assert_eq!(
            out,
            format!(
                "{FIRST_LINE}undecided: claim_job_tags (contains) and claim_doc_tags (==) \
                 both constrain requires\n"
            )
        );
    }
}

/// Two rules, `claim_first` with an `==` line and `claim_second` with a
/// `contains` line, each with its `forall` line and the property it writes.
fn two_blocks(first: (&str, &str), second: (&str, &str)) -> String {
    format!(
        "module demo\n\
         person alice {{\n  email = \"alice@example.com\"\n}}\n\
         priority P0 = 0\n\
         priority P1 = 1\n\
         source notes = markdown(\"notes.md\") lines 1..1\n\
         requirement first\n  owner alice\n  priority P1\n  source notes\n\
         {{\n  {}\n  must {} == \"public\"\n}}\n\
         requirement second\n  owner alice\n  priority P1\n  source notes\n\
         {{\n  {}\n  must {} contains \"nightly\"\n}}\n",
        first.0, first.1, second.0, second.1
    )
}

/// When one `forall` type is a prefix of the other and both blocks write the
/// full property, the spellings the hint would give (`a.Item.state` and
/// `i.state`) have one full id. The pair is named and no hint is printed.
#[test]
fn undecided_pair_of_nested_forall_types_gives_no_hint() {
    for (outer, inner, property) in [
        ("forall a: shop", "forall i: shop.Item", "shop.Item.state"),
        ("forall j: Job", "forall p: Job.Part", "Job.Part.tags"),
        (
            "forall i: shop.Item",
            "forall s: shop.Item.Sub",
            "shop.Item.Sub.state",
        ),
    ] {
        for (first, second) in [(outer, inner), (inner, outer)] {
            let spec = two_blocks((first, property), (second, property));
            let attribute = property.rsplit('.').next().unwrap();
            let (code, out) = conflicts_text(&spec);
            assert_eq!(code, Some(1), "{out}");
            assert_eq!(
                out,
                format!(
                    "{FIRST_LINE}undecided: claim_second (contains) and claim_first (==) \
                     both constrain {attribute}\n"
                ),
                "{first} / {second}"
            );
            let (code, out) = explain(&spec);
            assert_eq!(code, Some(1), "{out}");
            assert!(out.contains("diagnostic=undecided contains for"), "{out}");
            assert!(
                !out.lines().any(|line| line.starts_with("hint:")),
                "{first} / {second}: {out}"
            );
        }
    }
}

/// Following a printed hint decides the spec: the two spellings read out of
/// the `hint:` line, written in place of the two properties, give
/// `no conflicts`.
#[test]
fn undecided_pair_hint_round_trip_decides_the_spec() {
    let document = "forall d: Document";
    let job = "forall j: Job";
    let order = "forall o: shop.Order";
    let item = "forall i: shop.Item";
    for (first, second) in [
        ((document, "tags"), (job, "tags")),
        ((document, "meta.tags"), (job, "meta.tags")),
        ((document, "d.tags"), (job, "tags")),
        ((document, "tags"), (job, "j.tags")),
        ((order, "shop.state"), (item, "shop.state")),
        ((order, "shop.Item.state"), (item, "shop.Item.state")),
        ((item, "shop.Item.state"), (order, "shop.Item.state")),
        ((document, "Job.tags"), (job, "Job.tags")),
    ] {
        let (code, out) = conflicts_text(&two_blocks(first, second));
        assert_eq!(code, Some(1), "{first:?} {second:?}: {out}");
        let hint = out
            .lines()
            .find(|line| line.starts_with("hint:"))
            .unwrap_or_else(|| panic!("no hint for {first:?} {second:?}: {out}"));
        let (contains, scalar) = hint
            .split_once("; write ")
            .and_then(|(_, rest)| rest.strip_suffix(" to keep the attributes apart"))
            .and_then(|spellings| spellings.split_once(" and "))
            .unwrap_or_else(|| panic!("{hint}"));
        let written = two_blocks((first.0, scalar), (second.0, contains));
        assert_eq!(
            conflicts_text(&written),
            (Some(0), "no conflicts\n".to_owned()),
            "{first:?} {second:?}: {hint}"
        );
    }
}

/// The line of a pair shows the operator of the scalar rule as the spec
/// writes it.
#[test]
fn undecided_pair_line_shows_each_scalar_operator_as_written() {
    for operator in ["==", "!=", ">", ">=", "<", "<="] {
        let spec = two(&format!("must x.y {operator} 3"), "must x.y contains \"a\"");
        let (code, out) = conflicts_text(&spec);
        assert_eq!(code, Some(1), "{out}");
        assert_eq!(
            out,
            format!(
                "{FIRST_LINE}undecided: claim_b (contains) and claim_a ({operator}) \
                 both constrain y\n"
            )
        );
    }
}

/// Two undecided pairs give two lines, and a hint after each.
#[test]
fn undecided_pair_lines_are_printed_for_every_pair() {
    let spec = two_types(
        "must tags == \"public\"\n  must labels == \"x\"",
        "must tags contains \"nightly\"\n  must labels contains \"y\"",
    );
    let (code, out) = conflicts_text(&spec);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(
        out,
        format!(
            "solver could not decide: 2 unsupported rule(s); run 'raki conflicts --explain'\n\
             {PAIR_LINE}{HINT_LINE}\
             undecided: claim_job_tags (contains) and claim_doc_tags (==) both constrain labels\n\
             hint: the two blocks are about different types (Job and Document); \
             write j.labels and d.labels to keep the attributes apart\n"
        )
    );
}

/// A run whose diagnostics are all `unsupported operator` prints one line, as
/// before.
#[test]
fn undecided_pair_lines_are_absent_for_an_unsupported_operator() {
    let (code, out) = conflicts_text(&one("must a.b derives_from a.c"));
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(out, FIRST_LINE);
}

/// A `forall` type comes from the spec: an ESC in it is printed escaped, so
/// the default text sends no control character to the terminal.
#[test]
fn undecided_pair_lines_escape_control_characters_of_the_spec() {
    let spec = two_blocks(
        ("forall d: Doc\u{1b}[2K", "tags"),
        ("forall j: Job", "tags"),
    );
    let (code, out) = conflicts_text(&spec);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(
        out,
        format!(
            "{FIRST_LINE}undecided: claim_second (contains) and claim_first (==) \
             both constrain tags\n\
             hint: the two blocks are about different types (Job and Doc\\u{{1b}}[2K); \
             write j.tags and d.tags to keep the attributes apart\n"
        )
    );
}

/// The attribute comes from the spec too. A Unicode format character in it
/// (U+202E, right-to-left override) is invisible and can reorder what the
/// terminal shows: both lines print it escaped and stdout holds no raw byte
/// of it.
#[test]
fn undecided_pair_lines_escape_a_format_character_of_the_attribute() {
    let spec = two_types(
        "must ta\u{202e}gs == \"public\"",
        "must ta\u{202e}gs contains \"nightly\"",
    );
    let dir = TempDir::new();
    let path = dir.write("spec.reqspec", &spec);
    let output = raki(&["conflicts", &path]);
    assert_eq!(output.status.code(), Some(1));
    let raw = [0xe2_u8, 0x80, 0xae];
    assert!(
        !output.stdout.windows(raw.len()).any(|bytes| bytes == raw),
        "a raw U+202E in stdout"
    );
    assert_eq!(
        stdout(&output),
        format!(
            "{FIRST_LINE}undecided: claim_job_tags (contains) and claim_doc_tags (==) \
             both constrain ta\\u{{202e}}gs\n\
             hint: the two blocks are about different types (Job and Document); \
             write j.ta\\u{{202e}}gs and d.ta\\u{{202e}}gs to keep the attributes apart\n"
        )
    );
}

/// The `undecided:` line escapes by itself: with no `forall` line there is no
/// hint, and a control character (ESC) and a format character (U+202E) of
/// the attribute are both printed escaped on the one line.
#[test]
fn undecided_pair_line_escapes_control_and_format_characters_of_the_attribute() {
    let spec = two(
        "must x.ta\u{1b}\u{202e}gs == \"public\"",
        "must x.ta\u{1b}\u{202e}gs contains \"nightly\"",
    );
    let (code, out) = conflicts_text(&spec);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(
        out,
        format!(
            "{FIRST_LINE}undecided: claim_b (contains) and claim_a (==) \
             both constrain ta\\u{{1b}}\\u{{202e}}gs\n"
        )
    );
}

/// The zero-width and isolate characters are escaped on both lines, and
/// ordinary non-ASCII text (an accented and a Cyrillic letter) is printed as
/// written.
#[test]
fn undecided_pair_lines_escape_format_characters_and_keep_other_text() {
    let spec = two_types(
        "must t\u{e9}\u{436}\u{200b}\u{2066}\u{2069}\u{feff}s == \"public\"",
        "must t\u{e9}\u{436}\u{200b}\u{2066}\u{2069}\u{feff}s contains \"nightly\"",
    );
    let (code, out) = conflicts_text(&spec);
    assert_eq!(code, Some(1), "{out}");
    let name = "t\u{e9}\u{436}\\u{200b}\\u{2066}\\u{2069}\\u{feff}s";
    assert_eq!(
        out,
        format!(
            "{FIRST_LINE}undecided: claim_job_tags (contains) and claim_doc_tags (==) \
             both constrain {name}\n\
             hint: the two blocks are about different types (Job and Document); \
             write j.{name} and d.{name} to keep the attributes apart\n"
        )
    );
}
