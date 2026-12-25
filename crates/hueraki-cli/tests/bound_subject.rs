//! Process tests for ADR-0037: a `subject` line that names its term,
//! `subject <name> : <Term>`.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`):
//!
//! - a value outside the enum of an attribute is a parse error under a bound
//!   subject, for `check` and `conflicts`, also when the declarations stand
//!   after the claim or in the `--overlay-spec` file;
//! - a subject is bound by its `subject` line only, never by its name;
//! - the name check of `propose` names the term and its declared attributes
//!   for an attribute the term does not have;
//! - a claim under a bound subject and a claim under `forall` of the same
//!   type are compared on one attribute, and so are two bound subjects of
//!   one type whatever their names;
//! - `check --format json` counts the claims whose `subject` line names no
//!   term in `summary.subjects_unbound`, and the text output stays.
//!
//! Same style as `tests/term_enum.rs`: zero external test crates, RAII
//! temp-dir guard.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("raki-bound-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&path).expect("temp dir create");
        TempDirGuard(path)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    /// Write `text` as `name` in the directory.
    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).expect("write spec");
    }
    /// The names of the entries of the directory, sorted.
    fn entries(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .expect("read temp dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Run `raki <args>` with `cwd` as the working directory. The overlay spec
/// variable is removed, so the run reads the named files only.
fn run_in(cwd: &Path, args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .current_dir(cwd)
        .env_remove("RAKI_OVERLAY_SPEC")
        .args(args)
        .output()
        .expect("spawn raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

/// People, priorities and a source: 10 lines. The first line after it is
/// line 11.
const HEAD: &str = "module m
person sam {
  email = \"sam@example.com\"
}
person rita {
  email = \"rita@example.com\"
}
priority P0 = 0
priority P1 = 1
source note = markdown(\"docs/n.md\") lines 1..1
";

/// The dictionary of the tests: 6 lines.
const DICTIONARY: &str = "enum Color = red, green, blue
enum Side = left, right
term Button owner sam \"A button of the interface.\"
  attr color : Color
  attr r : Integer in 0, 255
term Link owner sam \"A link of the interface.\"
  attr color : Color
";

/// One claim: 5 head lines, then the body lines, then `}`. The first body
/// line is the sixth line of the claim.
fn claim(kind: &str, name: &str, owner: &str, priority: &str, body: &[&str]) -> String {
    let mut text =
        format!("{kind} {name}\n  owner {owner}\n  priority {priority}\n  source note\n{{\n");
    for line in body {
        text.push_str("  ");
        text.push_str(line);
        text.push('\n');
    }
    text.push_str("}\n");
    text
}

/// Claim A, a policy of sam at P0.
fn claim_a(body: &[&str]) -> String {
    claim("policy", "claim_a", "sam", "P0", body)
}

/// Claim B, a requirement of rita at P1.
fn claim_b(body: &[&str]) -> String {
    claim("requirement", "claim_b", "rita", "P1", body)
}

/// A spec `s.reqspec` in a new directory.
fn spec_dir(tag: &str, spec: &str) -> TempDirGuard {
    let dir = TempDirGuard::new(tag);
    dir.write("s.reqspec", spec);
    dir
}

fn check(spec: &str) -> Run {
    let dir = spec_dir("check", spec);
    run_in(dir.path(), &["check", "s.reqspec"])
}

fn check_json(spec: &str) -> Run {
    let dir = spec_dir("json", spec);
    run_in(dir.path(), &["check", "s.reqspec", "--format", "json"])
}

fn conflicts(spec: &str) -> Run {
    let dir = spec_dir("conflicts", spec);
    run_in(dir.path(), &["conflicts", "s.reqspec"])
}

/// The `conflict=` lines of a `conflicts` run.
fn conflict_lines(run: &Run) -> Vec<&str> {
    run.stdout
        .lines()
        .filter(|line| line.starts_with("conflict="))
        .collect()
}

const REDD: &str = "value \"redd\" of attribute \"Button.color\" is not in enum \"Color\"; \
                    did you mean \"red\"?";
const HEX: &str = "value \"#FF0000\" of attribute \"Button.color\" is not in enum \"Color\" \
                   (allowed: red, green, blue)";

// ---------------------------------------------------------------------------
// The enum value check
// ---------------------------------------------------------------------------

/// `claim_enum_value_outside_enum_refused` under a bound subject: a typo of
/// an enum value is a parse error with its line and a did-you-mean hint, for
/// `check` and for `conflicts`.
#[test]
fn a_typo_of_an_enum_value_under_a_bound_subject_is_refused() {
    // The dictionary is lines 11..17, claim A lines 18..25: `subject` on
    // line 23, the assertion on line 24.
    let spec = format!(
        "{HEAD}{DICTIONARY}{}{}",
        claim_a(&["subject ui.banner : Button", "must color == redd"]),
        claim_b(&["subject ui.banner : Button", "must color == red"]),
    );
    let run = check(&spec);
    assert_eq!(run.code, 1, "stdout: {}", run.stdout);
    assert_eq!(
        run.stderr,
        format!("invalid ReqSpec: s.reqspec\nline 24: {REDD}\n")
    );
    assert_eq!(run.stdout, "");

    let run = conflicts(&spec);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains(&format!("line 24: {REDD}")));
    assert!(conflict_lines(&run).is_empty(), "{}", run.stdout);
    assert!(!run.stdout.contains("status=Unsat"), "{}", run.stdout);
}

/// A value that is not a value of the enum and is near none of them lists
/// the enum, and `conflicts` reports the parse error and no conflict.
#[test]
fn a_value_outside_the_enum_under_a_bound_subject_is_no_conflict() {
    let spec = format!(
        "{HEAD}{DICTIONARY}{}{}",
        claim_a(&["subject ui.banner : Button", "must color == \"#FF0000\""]),
        claim_b(&["subject ui.banner : Button", "must color == red"]),
    );
    let run = check(&spec);
    assert_eq!(run.code, 1);
    assert_eq!(
        run.stderr,
        format!("invalid ReqSpec: s.reqspec\nline 24: {HEX}\n")
    );

    let run = conflicts(&spec);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains(&format!("line 24: {HEX}")));
    assert!(conflict_lines(&run).is_empty(), "{}", run.stdout);
    assert!(!run.stdout.contains("conflicts="), "{}", run.stdout);

    // Without the type on the `subject` line the two values are compared,
    // as before: that is the false conflict the type removes.
    let unbound = spec.replace(" : Button", "");
    assert_eq!(check(&unbound).code, 0);
    let run = conflicts(&unbound);
    assert_eq!(run.code, 1);
    assert_eq!(conflict_lines(&run).len(), 1);
}

/// The check reads declarations written after the claim.
#[test]
fn the_enum_check_under_a_bound_subject_reads_declarations_after_the_claim() {
    // Claim A is lines 11..18: the assertion is on line 17.
    let spec = format!(
        "{HEAD}{}{DICTIONARY}",
        claim_a(&["subject ui.banner : Button", "must color == redd"]),
    );
    let run = check(&spec);
    assert_eq!(run.code, 1);
    assert_eq!(
        run.stderr,
        format!("invalid ReqSpec: s.reqspec\nline 17: {REDD}\n")
    );
    // The value of the enum parses.
    assert_eq!(check(&spec.replace("redd", "red")).code, 0);
}

/// The check reads the declarations of the `--overlay-spec` file, and
/// without that file the claim is accepted.
#[test]
fn the_enum_check_under_a_bound_subject_reads_the_overlay_spec() {
    let spec = format!(
        "{HEAD}{}",
        claim_a(&["subject ui.banner : Button", "must color == redd"]),
    );
    let dir = spec_dir("overlay", &spec);
    dir.write("g.reqspec", &format!("extends \"m\"\n{DICTIONARY}"));

    let alone = run_in(dir.path(), &["check", "s.reqspec"]);
    assert_eq!(alone.code, 0, "stderr: {}", alone.stderr);

    for command in ["check", "conflicts"] {
        let run = run_in(
            dir.path(),
            &[command, "s.reqspec", "--overlay-spec", "g.reqspec"],
        );
        assert_eq!(run.code, 1, "{command}: {}", run.stdout);
        assert!(
            run.stderr.contains(&format!("line 17: {REDD}")),
            "{command}: {}",
            run.stderr
        );
    }
    dir.write("s.reqspec", &spec.replace("redd", "red"));
    let run = run_in(
        dir.path(),
        &["check", "s.reqspec", "--overlay-spec", "g.reqspec"],
    );
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);
}

/// A subject is bound only by the type on its `subject` line. A name that
/// is, or ends in, the name of a declared term binds nothing: no enum check
/// and no warning about an undeclared attribute.
#[test]
fn a_subject_is_not_bound_by_its_name() {
    for subject in ["subject shop.Button", "subject Button", "subject m.Button"] {
        let body = [
            subject,
            "must color == redd",
            "must Button.color == redd",
            "must colour == red",
        ];
        let spec = format!("{HEAD}{DICTIONARY}{}", claim_a(&body));
        let run = check(&spec);
        assert_eq!(run.code, 0, "{subject}: {}", run.stderr);
        assert_eq!(run.stderr, "", "{subject}");

        // As a candidate of `propose`, against a spec that has the
        // dictionary and no claim: no name warning.
        let dir = spec_dir("unbound", &format!("{HEAD}{DICTIONARY}"));
        dir.write("c.reqspec", &claim_b(&body));
        let run = run_in(
            dir.path(),
            &[
                "propose",
                "s.reqspec",
                "--claims",
                "c.reqspec",
                "--strict-names",
            ],
        );
        assert_eq!(run.code, 0, "{subject}: {} {}", run.stdout, run.stderr);
        assert!(!run.stderr.contains("name warning"), "{subject}");
    }
}

/// A typed `subject` line with an empty name or an empty term is a parse
/// error on its line, and so is a `forall` line in the block of a bound
/// subject.
#[test]
fn a_malformed_typed_subject_line_is_a_parse_error_with_its_line() {
    const SHAPE: &str = "expected `subject <name> : <Term>`";
    // Claim A is lines 11..: its first body line is line 16.
    for (body, line, message) in [
        (&["subject : Button", "must color == red"][..], 16, SHAPE),
        (&["subject ui.banner :", "must color == red"][..], 16, SHAPE),
        (&["must color == red", "subject :"][..], 17, SHAPE),
        (
            &["subject ui.banner : Button Link", "must color == red"][..],
            16,
            SHAPE,
        ),
        (
            &[
                "subject ui.banner : Button",
                "forall b : Button",
                "must b.color == red",
            ][..],
            17,
            "a block with `subject <name> : <Term>` takes no `forall` line",
        ),
    ] {
        let run = check(&format!("{HEAD}{}", claim_a(body)));
        assert_eq!(run.code, 1, "{body:?}");
        assert_eq!(
            run.stderr,
            format!("invalid ReqSpec: s.reqspec\nline {line}: {message}\n"),
            "{body:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The name check of `raki propose`
// ---------------------------------------------------------------------------

/// The spec of the `propose` tests: the dictionary and one claim under a
/// bound subject, and the candidate file `c.reqspec`.
fn propose_dir(candidate: &str) -> TempDirGuard {
    let spec = format!(
        "{HEAD}{DICTIONARY}{}",
        claim_a(&["subject ui.banner : Button", "must color == red"]),
    );
    let dir = spec_dir("propose", &spec);
    dir.write("c.reqspec", candidate);
    dir
}

fn propose(dir: &TempDirGuard, extra: &[&str]) -> Run {
    let mut args = vec!["propose", "s.reqspec", "--claims", "c.reqspec"];
    args.extend_from_slice(extra);
    run_in(dir.path(), &args)
}

/// `claim_propose_name_check_reads_declarations` under a bound subject: an
/// attribute the term does not declare gives `unknown_attribute` with the
/// term and its declared attributes, in text and in JSON, and with
/// `--strict-names` the status `name_warnings`; nothing is written.
#[test]
fn an_undeclared_attribute_under_a_bound_subject_names_the_term() {
    let candidate = claim_b(&["subject ui.footer : Button", "must colour == red"]);
    let dir = propose_dir(&candidate);
    const WARNING: &str = "name warning: claim=claim_claim_b kind=unknown_attribute \
         name=Button.colour: attribute \"colour\" is not declared on term \"Button\"; \
         declared: color, r";

    let run = propose(&dir, &[]);
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);
    let warnings: Vec<&str> = run
        .stderr
        .lines()
        .filter(|line| line.contains("name warning"))
        .collect();
    assert_eq!(warnings, [format!("raki propose: {WARNING}")]);

    let json = propose(&dir, &["--format", "json"]);
    assert_eq!(json.code, 0);
    assert!(json.stdout.contains("\"status\":\"ok\""), "{}", json.stdout);
    assert!(
        json.stdout.contains(
            "\"name_warnings\":[{\"claim\":\"claim_claim_b\",\"kind\":\"unknown_attribute\",\
             \"name\":\"Button.colour\",\"message\":\"attribute \\\"colour\\\" is not declared \
             on term \\\"Button\\\"; declared: color, r\",\"term\":\"Button\",\
             \"declared_attributes\":[\"color\",\"r\"]}]"
        ),
        "{}",
        json.stdout
    );

    let strict = propose(&dir, &["--strict-names"]);
    assert_eq!(strict.code, 1, "stdout: {}", strict.stdout);
    assert!(
        strict.stdout.contains("name_warnings: introduced=0"),
        "{}",
        strict.stdout
    );
    let strict_json = propose(&dir, &["--strict-names", "--format", "json"]);
    assert_eq!(strict_json.code, 1);
    assert!(
        strict_json.stdout.contains("\"status\":\"name_warnings\""),
        "{}",
        strict_json.stdout
    );
    assert!(strict_json.stdout.contains("\"term\":\"Button\""));

    // Nothing is stored and the spec is not changed.
    assert_eq!(dir.entries(), ["c.reqspec", "s.reqspec"]);
    let spec = std::fs::read_to_string(dir.path().join("s.reqspec")).expect("read spec");
    assert!(!spec.contains("claim_b"));
}

/// A declared attribute under a bound subject is a known name, also under a
/// subject name that no claim of the spec has and for an attribute that no
/// claim uses yet. A type that names the term under another full type than
/// the claims in force use is reported. A value outside the enum is the parse
/// error of `check`.
#[test]
fn a_declared_attribute_under_a_bound_subject_gives_no_warning() {
    for body in [
        &["subject ui.footer : Button", "must color == red"][..],
        &["subject ui.footer : Button", "must r <= 200"][..],
        &["subject ui.more : Link", "must color == blue"][..],
    ] {
        let dir = propose_dir(&claim_b(body));
        for extra in [&[][..], &["--strict-names"][..]] {
            let run = propose(&dir, extra);
            assert_eq!(run.code, 0, "{body:?}: {}", run.stderr);
            assert!(
                !run.stderr.contains("name warning"),
                "{body:?}: {}",
                run.stderr
            );
        }
        let json = propose(&dir, &["--format", "json"]);
        assert!(!json.stdout.contains("name_warnings"), "{}", json.stdout);
    }

    // The spec uses the term as `Button`. Under another full type the
    // attribute is still a declared name, and the type is reported with the
    // type in use: the block is compared with no claim under `Button`
    // (`claim_propose_warns_on_term_under_new_full_type`).
    let dir = propose_dir(&claim_b(&["subject ui.footer : m.Button", "must r <= 200"]));
    let run = propose(&dir, &[]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stderr,
        "raki propose: name warning: claim=claim_claim_b kind=unknown_entity name=m.Button: \
         type `m.Button` of subject `ui.footer` is the type of no claim in force of the spec; \
         the spec uses term `Button` as `Button`\n"
    );
    assert_eq!(propose(&dir, &["--strict-names"]).code, 1);

    let dir = propose_dir(&claim_b(&[
        "subject ui.footer : Button",
        "must color == redd",
    ]));
    let run = propose(&dir, &[]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains(REDD), "{}", run.stderr);
}

/// A declared attribute, a `pre` line and an `always` line under a bound
/// subject give no warning when the spec uses the same name under an unbound
/// subject only; an undeclared attribute does. A `pre` line is also no
/// attribute of the term when the spec has no claim.
#[test]
fn a_name_used_under_an_unbound_subject_only_is_known_when_declared() {
    let old = |lines: &[&str]| claim_a(&[&["subject ui.old"], lines].concat());
    let names = old(&["must color == red", "must colour == red"]);
    let words = old(&["pre loaded(b)", "always shown(b)"]);
    for (base, line, warned) in [
        (names.as_str(), "must color == red", false),
        (names.as_str(), "must colour == red", true),
        (words.as_str(), "pre loaded(b)", false),
        (words.as_str(), "always shown(b)", false),
        ("", "pre loaded(b)", false),
        ("", "always shown(b)", false),
    ] {
        let dir = spec_dir("known", &format!("{HEAD}{DICTIONARY}{base}"));
        dir.write("c.reqspec", &claim_b(&["subject ui.new : Button", line]));
        let run = propose(&dir, &["--strict-names"]);
        // The solver does not judge a base with a `pre` line.
        let code = if base == words { 1 } else { i32::from(warned) };
        assert_eq!(run.code, code, "{line}: {} {}", run.stdout, run.stderr);
        assert_eq!(
            run.stderr.contains("kind=not_under_subject"),
            warned,
            "{line}: {}",
            run.stderr
        );
        assert_eq!(run.stderr.contains("name warning"), warned, "{line}");
    }
}

/// The type of a bound subject is checked as a `forall` type is: a type
/// that names no declared term and is the type of no claim is an unknown
/// entity.
#[test]
fn an_unknown_type_of_a_bound_subject_is_an_unknown_entity() {
    let dir = propose_dir(&claim_b(&[
        "subject ui.footer : Footer",
        "must color == red",
    ]));
    let run = propose(&dir, &[]);
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);
    assert!(
        run.stderr.contains(
            "name warning: claim=claim_claim_b kind=unknown_entity name=Footer: type `Footer` \
             of subject `ui.footer` is the type of no claim of the spec"
        ),
        "{}",
        run.stderr
    );
    assert!(!run.stderr.contains("name=ui.footer:"), "{}", run.stderr);
}

// ---------------------------------------------------------------------------
// The comparison
// ---------------------------------------------------------------------------

/// `claim_bound_subject_is_checked_and_compared_as_its_term`: a claim under
/// a bound subject and a claim under `forall` of the same type are compared
/// on one attribute. Incompatible values are one conflict that names both
/// claims; equal values are none.
#[test]
fn a_bound_subject_claim_and_a_forall_claim_of_its_type_conflict() {
    for forall in ["Button", "m.Button"] {
        let subject = format!("subject ui.banner : {forall}");
        let forall = format!("forall b : {forall}");
        let spec = |value: &str| {
            format!(
                "{HEAD}{DICTIONARY}{}{}",
                claim_a(&[&subject, "must color == red"]),
                claim_b(&[&forall, &format!("must b.color == {value}")]),
            )
        };
        let clash = spec("blue");
        assert_eq!(check(&clash).code, 0);
        let run = conflicts(&clash);
        assert_eq!(run.code, 1, "{forall}: {}", run.stdout);
        let lines = conflict_lines(&run);
        assert_eq!(lines.len(), 1, "{forall}: {}", run.stdout);
        assert!(lines[0].contains("kind=hard_contradiction"), "{}", lines[0]);
        assert!(
            lines[0].contains(
                "assertions=claim_claim_a::assertion_line_24,claim_claim_b::assertion_line_32"
            ),
            "{}",
            lines[0]
        );
        assert!(lines[0].contains("owners=rita@example.com,sam@example.com"));

        let same = conflicts(&spec("red"));
        assert_eq!(same.code, 0, "{forall}: {}", same.stdout);
        assert_eq!(same.stdout, "no conflicts\n");
    }
}

/// A bound subject meets the `forall` block of its type also when its `where`
/// line holds a ` && forall v : T` or the prefix of a profile, and for an attribute whose first word is
/// the name of a profile, wherever the `subject` line stands.
#[test]
fn a_guard_text_or_a_profile_word_does_not_hide_a_conflict() {
    let guard = "where x.k == a && forall x : Link";
    for (body, attribute) in [
        (&["subject ui.x : Button", guard][..], "color"),
        (
            &["subject ui.x : Button", "where x.k == api.z"][..],
            "color",
        ),
        (&["subject ui.x : Button"][..], "design_ui"),
        (&["subject ui.x : Button"][..], "api"),
        (&["subject ui.x : Button"][..], "lineage"),
        (&["subject ui.x : Button"][..], "security"),
        (&["subject ui.x : Button"][..], "accessibility"),
        (&["subject ui.x : Button"][..], "security.level"),
    ] {
        let red = format!("must {attribute} == red");
        let blue = format!("must b.{attribute} == blue");
        let forall = claim_b(&["forall b : Button", &blue]);
        let mut first = body.to_vec();
        first.push(&red);
        let mut last = vec![red.as_str()];
        last.extend(body);
        for lines in [first, last] {
            let run = conflicts(&format!("{HEAD}{}{forall}", claim_a(&lines)));
            assert_eq!(run.code, 1, "{lines:?}: {}", run.stdout);
            assert_eq!(conflict_lines(&run).len(), 1, "{lines:?}: {}", run.stdout);
        }
    }
}

/// A profile prefix in a `where` line, on either side or on both, or in the
/// name of a `forall` variable, does not split a bound subject from a block it is compared with, whichever of the
/// two claims is written first.
#[test]
fn a_profile_prefix_in_a_guard_never_splits_a_pair_with_a_bound_subject() {
    let guards = [
        None,
        Some("where x.k == api.z"),
        Some("where x.k == q"),
        Some("where x.k == q && forall v : api.T"),
    ];
    for left in guards {
        for right in guards {
            for (block, blue) in [
                ("subject ui.x", "must color == blue"),
                ("subject ui.y : Button", "must color == blue"),
                ("forall x : Button", "must x.color == blue"),
                ("forall api : Button", "must api.color == blue"),
            ] {
                let lines = |block, guard: Option<&'static str>, must| {
                    let mut lines = vec![block];
                    lines.extend(guard);
                    lines.push(must);
                    lines
                };
                let a = claim_a(&lines("subject ui.x : Button", left, "must color == red"));
                let b = claim_b(&lines(block, right, blue));
                for claims in [format!("{a}{b}"), format!("{b}{a}")] {
                    let run = conflicts(&format!("{HEAD}{claims}"));
                    let what = format!("{left:?} against {block} {right:?}: {}", run.stdout);
                    assert_eq!(run.code, 1, "{what}");
                    assert_eq!(conflict_lines(&run).len(), 1, "{what}");
                }
            }
        }
    }
}

/// In a pair with no bound subject a profile prefix in a `where` line keeps
/// the two blocks apart, as before.
#[test]
fn a_profile_prefix_in_a_guard_splits_a_pair_with_no_bound_subject() {
    for (block, property) in [("subject ui.x", "color"), ("forall x : Button", "x.color")] {
        let red = format!("must {property} == red");
        let blue = format!("must {property} == blue");
        for (guard, expected) in [("where x.k == api.z", 0), ("where x.k == q", 1)] {
            let a = claim_a(&[block, &red]);
            let b = claim_b(&[block, guard, &blue]);
            let run = conflicts(&format!("{HEAD}{a}{b}"));
            assert_eq!(run.code, expected, "{block} {guard}: {}", run.stdout);
        }
    }
}

/// In a claim whose kind has its own profile a property under a bound subject
/// has that profile, as its `forall` twin of the same kind has: the two are
/// compared, and neither meets a policy, which has another profile. The name
/// of the `forall` variable does not count, also when it is one of a profile.
#[test]
fn a_bound_subject_keeps_the_profile_of_the_kind_of_its_claim() {
    for kind in [
        "regulatory",
        "api requirement",
        "lineage requirement",
        "code_contract requirement",
        "temporal requirement",
    ] {
        for (attribute, variable) in [("color", "b"), ("security", "b"), ("color", "api")] {
            let red = format!("must {attribute} == red");
            let bound = claim(
                kind,
                "claim_a",
                "sam",
                "P0",
                &["subject ui.x : Button", &red],
            );
            let forall = format!("forall {variable} : Button");
            let blue = format!("must {variable}.{attribute} == blue");
            for (other, expected) in [(kind, 1), ("policy", 0)] {
                let twin = claim(other, "claim_b", "rita", "P1", &[&forall, &blue]);
                let run = conflicts(&format!("{HEAD}{bound}{twin}"));
                let what = format!(
                    "{kind} against {other}, {variable}.{attribute}: {}",
                    run.stdout
                );
                assert_eq!(run.code, expected, "{what}");
                assert_eq!(conflict_lines(&run).len(), expected as usize, "{what}");
            }
        }
    }
}

/// A bound subject meets the unbound block of its name in a claim of the same
/// kind, for every kind and wherever the prefix of a profile stands in the
/// alias. The bare attribute `security` names no profile and the unbound
/// property `security` does, so these two are not compared. `security(x)` is
/// not a bare word: its alias starts with the prefix of a profile, as
/// `security.level` does, so it is compared.
#[test]
fn a_bound_subject_meets_the_unbound_block_of_its_name_in_every_kind() {
    for kind in [
        "policy",
        "regulatory",
        "api requirement",
        "lineage requirement",
        "code_contract requirement",
        "temporal requirement",
    ] {
        for (ty, attribute, alias, expected) in [
            ("Button", "color", "color", 1),
            ("Button", "security.level", "security.level", 1),
            ("Button", "security.api.level", "security.api.level", 1),
            ("api.Button", "color", "api.color", 1),
            ("design_ui.Button", "color", "design_ui.color", 1),
            ("lineage.Button", "color", "lineage.color", 1),
            ("accessibility.Button", "color", "accessibility.color", 1),
            ("shop.api.Button", "color", "shop.api.color", 1),
            ("Button", "security", "security", 0),
            ("Button", "security(x)", "security(x)", 1),
        ] {
            let subject = format!("subject ui.x : {ty}");
            let red = format!("must {attribute} == red");
            let blue = format!("must {alias} == blue");
            let bound = claim(kind, "claim_a", "sam", "P0", &[&subject, &red]);
            let unbound = claim(kind, "claim_b", "rita", "P1", &["subject ui.x", &blue]);
            let run = conflicts(&format!("{HEAD}{bound}{unbound}"));
            let what = format!("{kind}, {ty}, {alias}: {}", run.stdout);
            assert_eq!(run.code, expected, "{what}");
            assert_eq!(conflict_lines(&run).len(), expected as usize, "{what}");
        }
    }
}

/// Two bound subjects of one type are compared whatever their names: two
/// spellings of one subject are one thing.
#[test]
fn two_spellings_of_a_subject_bound_to_one_term_conflict() {
    let glossary = "term ResetLink owner sam \"A link that resets a password.\"\n  \
                    attr valid_minutes : Integer\n";
    for other in [
        "accounts.resetLink",
        "accounts.reset-link",
        "accounts.reset_link",
    ] {
        let spec = |bound: bool| {
            let (ty, property) = if bound {
                (" : ResetLink", "valid_minutes")
            } else {
                ("", "auth.valid_minutes")
            };
            format!(
                "{HEAD}{glossary}{}{}",
                claim_a(&[
                    &format!("subject accounts.reset_link{ty}"),
                    &format!("must {property} <= 60")
                ]),
                claim_b(&[
                    &format!("subject {other}{ty}"),
                    &format!("must {property} == 1440")
                ]),
            )
        };
        let run = conflicts(&spec(true));
        assert_eq!(run.code, 1, "{other}: {}", run.stdout);
        assert_eq!(conflict_lines(&run).len(), 1, "{other}: {}", run.stdout);
        // Unbound, two names are two things, as before.
        let unbound = conflicts(&spec(false));
        let expected = usize::from(other == "accounts.reset_link");
        assert_eq!(conflict_lines(&unbound).len(), expected, "{other}");
    }
}

/// What is not compared: bound subjects of two terms, a bound subject
/// against an unbound subject with another name, and a `forall` block of
/// another type. Each pair has an attribute with the same last segment.
#[test]
fn bound_subjects_of_other_terms_and_unbound_subjects_are_not_compared() {
    let red = ["subject ui.banner : Button", "must color == red"];
    for (what, body) in [
        (
            "another term",
            &["subject ui.more : Link", "must color == blue"][..],
        ),
        (
            "another term, one name",
            &["subject ui.banner : Link", "must color == blue"][..],
        ),
        (
            "an unbound subject with another name",
            &[
                "subject ui.more",
                "must color == blue",
                "must ui.color == blue",
                "must Button.color == blue",
            ][..],
        ),
        (
            "a forall block of another type",
            &["forall l : Link", "must l.color == blue"][..],
        ),
        (
            "another attribute of the term",
            &["subject ui.more : Button", "must border.color == blue"][..],
        ),
    ] {
        let spec = format!("{HEAD}{DICTIONARY}{}{}", claim_a(&red), claim_b(body));
        assert_eq!(check(&spec).code, 0, "{what}");
        let run = conflicts(&spec);
        assert_eq!(run.code, 0, "{what}: {}", run.stdout);
        assert_eq!(run.stdout, "no conflicts\n", "{what}");
    }
    // The same pairs are compared when the other side is the same term.
    let spec = format!(
        "{HEAD}{DICTIONARY}{}{}",
        claim_a(&red),
        claim_b(&["subject ui.more : Button", "must color == blue"]),
    );
    assert_eq!(conflict_lines(&conflicts(&spec)).len(), 1);
}

// ---------------------------------------------------------------------------
// `summary.subjects_unbound` of `raki check --format json`
// ---------------------------------------------------------------------------

/// The value of the number `key` of the one-line JSON of `check`.
fn json_number(stdout: &str, key: &str) -> Option<u64> {
    let (_, rest) = stdout.split_once(&format!("\"{key}\":"))?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// `check --format json` counts the claims whose `subject` line names no
/// term. The key is absent when there is none, the schema id stays, and the
/// text of `check` has no count.
#[test]
fn check_json_counts_the_unbound_subjects() {
    let bound = claim_a(&["subject ui.banner : Button", "must color == red"]);
    let forall = claim_b(&["forall b : Button", "must b.color == red"]);
    let unbound = |name: &str| {
        claim(
            "requirement",
            name,
            "rita",
            "P1",
            &["subject ui.page", "must ui.width <= 9"],
        )
    };
    let none = claim("requirement", "plain", "rita", "P1", &["must x.y == 1"]);

    for (what, claims, expected) in [
        ("no subject line", format!("{forall}{none}"), None),
        ("bound subjects only", format!("{bound}{forall}"), None),
        ("one unbound subject", unbound("one"), Some(1)),
        (
            "bound and unbound subjects",
            format!("{bound}{}{forall}{}{none}", unbound("one"), unbound("two")),
            Some(2),
        ),
        (
            "claims of every status",
            ["proposed", "accepted", "rejected", "superseded", "waived"]
                .map(|status| {
                    unbound(status).replace(
                        "  source note\n",
                        &format!("  source note\n  status {status}\n"),
                    )
                })
                .concat(),
            Some(5),
        ),
    ] {
        let spec = format!("{HEAD}{DICTIONARY}{claims}");
        let run = check_json(&spec);
        assert_eq!(run.code, 0, "{what}: {}", run.stderr);
        assert!(
            run.stdout
                .starts_with("{\"schema\":\"raki.spec-report.v1\",\"command\":\"check\","),
            "{what}: {}",
            run.stdout
        );
        assert_eq!(
            json_number(&run.stdout, "subjects_unbound"),
            expected,
            "{what}: {}",
            run.stdout
        );
        assert_eq!(
            run.stdout.contains("subjects_unbound"),
            expected.is_some(),
            "{what}"
        );
        // The text output has no count of subjects.
        let text = check(&spec);
        assert_eq!(text.code, 0);
        assert!(!text.stdout.contains("subjects"), "{what}: {}", text.stdout);
    }

    // Without a declaration the key follows `claims`.
    let run = check_json(&format!("{HEAD}{}", unbound("one")));
    assert!(
        run.stdout.contains(
            "\"summary\":{\"module\":\"m\",\"people\":2,\"sources\":1,\"segments\":1,\
             \"claims\":1,\"subjects_unbound\":1,"
        ),
        "{}",
        run.stdout
    );
    let text = check(&format!("{HEAD}{}", unbound("one")));
    assert_eq!(
        text.stdout,
        "ok: module=m people=2 sources=1 segments=1 claims=1\n"
    );
}

/// A `subject` line without a type parses and checks as before: the self
/// spec of this repository has five such claims, `check` and `conflicts`
/// exit 0 on it, and the JSON of `check` reports the five.
#[test]
fn the_unbound_subject_claims_of_the_self_spec_check_as_before() {
    let root = repo_root();
    let text = std::fs::read_to_string(root.join("raki.reqspec")).expect("read raki.reqspec");
    for name in [
        "spec_report",
        "schema_ids",
        "json_key_addition",
        "envelope_keys",
        "closed_enums",
    ] {
        assert!(
            text.contains(&format!("{{\n  subject raki.{name}\n")),
            "raki.reqspec has a claim under `subject raki.{name}` and no type"
        );
    }
    let untyped = text
        .lines()
        .filter(|line| line.trim_start().starts_with("subject "))
        .count();
    assert_eq!(untyped, 5);

    let check = run_in(&root, &["check", "raki.reqspec"]);
    assert_eq!(check.code, 0, "stderr: {}", check.stderr);
    assert!(check.stdout.starts_with("ok: module=raki "));
    assert!(!check.stdout.contains("subjects"));
    let json = run_in(&root, &["check", "raki.reqspec", "--format", "json"]);
    assert_eq!(json.code, 0);
    assert_eq!(json_number(&json.stdout, "subjects_unbound"), Some(5));
    let conflicts = run_in(&root, &["conflicts", "raki.reqspec"]);
    assert_eq!(conflicts.code, 0, "stdout: {}", conflicts.stdout);
    assert_eq!(conflicts.stdout, "no conflicts\n");
}

/// `show` prints a claim under a bound subject with its text, and
/// `show --names` lists the type and the full attribute id.
#[test]
fn show_names_lists_the_type_and_the_attribute_of_a_bound_subject() {
    let spec = format!(
        "{HEAD}{}",
        claim_a(&["subject ui.banner : shop.Button", "must color == red"]),
    );
    let dir = spec_dir("show", &spec);
    let run = run_in(dir.path(), &["show", "s.reqspec", "--names"]);
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);
    assert_eq!(
        run.stdout,
        "subject ui.banner\nforall shop.Button\n\
         attribute shop.Button.color alias=shop.color subjects=ui.banner\n"
    );
    let run = run_in(dir.path(), &["show", "s.reqspec"]);
    assert_eq!(run.code, 0);
    assert!(run.stdout.contains("  subject ui.banner : shop.Button\n"));
}
