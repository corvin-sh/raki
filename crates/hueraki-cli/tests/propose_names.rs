//! Process tests for the name check of `raki propose` and `--strict-names`
//! (issue #150, ADR-0027, `docs/reference/cli.md`, "Name check of
//! `propose`"; `claim_propose_warns_on_unreachable_fragment_name`,
//! `claim_strict_names_fails_on_name_warning`,
//! `claim_propose_name_check_reads_declarations`,
//! `claim_propose_warns_on_term_under_new_full_type`,
//! `claim_propose_name_check_skips_lines_without_property`).
//!
//! The solver compares two assertions only when they are the same attribute
//! under overlapping subjects. A fragment written in names the spec does not
//! use is compared with nothing, and `propose` answered `ok`. It now warns
//! on such a name on stderr. The text output on stdout and the exit code
//! are unchanged; `--format json` carries the warning on stdout, in
//! `diagnostics` and `summary.name_warnings`. `--strict-names` makes the
//! warning a failing status.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! on specs it writes to a temp directory of its own. The JSON envelope is
//! compact and its key order is fixed, so the checks are plain substring
//! checks: no external test crates.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A new empty directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-propose-names-{}-{}",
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

    fn path(&self, name: &str) -> String {
        self.0
            .join(name)
            .to_str()
            .expect("utf-8 temp path")
            .to_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn raki(args: &[&str]) -> Run {
    let output = raki_env::command()
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("run raki");
    Run {
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).expect("utf-8 stdout"),
        stderr: String::from_utf8(output.stderr).expect("utf-8 stderr"),
    }
}

const HEADER: &str = "module shop\n\
     person al {\n  email = \"al@example.com\"\n}\n\
     priority P0 = 0\n\
     priority P1 = 1\n\
     source pol = markdown(\"docs/policy.md\") lines 2..3\n";

/// One claim: `body` is the lines between the braces.
fn claim(kind: &str, name: &str, priority: &str, body: &[&str]) -> String {
    let mut text = format!(
        "{kind} {name}\n  owner al\n  priority {priority}\n  source pol\n  status proposed\n{{\n"
    );
    for line in body {
        text.push_str("  ");
        text.push_str(line);
        text.push('\n');
    }
    text.push_str("}\n");
    text
}

/// The fixture spec. It holds a title limit under its own names
/// (`forall a : raki.TitleArgument` / `a.title_max_chars`), an attribute
/// under a subject (`shop.max_items` under `shop.cart`) and a second
/// subject.
fn base() -> String {
    format!(
        "{HEADER}{}{}{}",
        claim(
            "policy",
            "title_limit",
            "P1",
            &[
                "forall a : raki.TitleArgument",
                "must a.title_max_chars == 120"
            ]
        ),
        claim(
            "requirement",
            "cart_limit",
            "P1",
            &["subject shop.cart", "must shop.max_items <= 50"]
        ),
        claim(
            "requirement",
            "badge_color",
            "P1",
            &["subject shop.badge", "must shop.badge_color == green"]
        ),
    )
}

/// The evidence of issue #150: the title limit, contradicting the spec, in
/// names the spec never uses.
fn misnamed_title_fragment() -> String {
    claim(
        "policy",
        "title_limit_200",
        "P1",
        &["forall t : raki.InvariantTitle", "must t.max_chars == 200"],
    )
}

/// The same rule in the names of the spec.
fn named_title_fragment() -> String {
    claim(
        "policy",
        "title_limit_200",
        "P1",
        &[
            "forall a : raki.TitleArgument",
            "must a.title_max_chars == 200",
        ],
    )
}

/// Known names under the right subject, and no contradiction.
fn known_fragment() -> String {
    claim(
        "requirement",
        "cart_floor",
        "P1",
        &["subject shop.cart", "must shop.max_items >= 1"],
    )
}

struct Fixture {
    _dir: TempDir,
    spec: String,
    fragment: String,
    store: String,
}

fn fixture(spec: &str, fragment: &str) -> Fixture {
    let dir = TempDir::new();
    let spec = dir.write("spec.reqspec", spec);
    let fragment = dir.write("change.frag", fragment);
    let store = dir.path("store");
    Fixture {
        _dir: dir,
        spec,
        fragment,
        store,
    }
}

impl Fixture {
    fn propose(&self, extra: &[&str]) -> Run {
        let mut args = vec!["propose", self.spec.as_str(), "--claims", &self.fragment];
        args.extend_from_slice(extra);
        raki(&args)
    }
}

/// The stderr lines that are name warnings.
fn warning_lines(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter(|line| line.starts_with("raki propose: name warning: "))
        .collect()
}

const OK_LINE: &str = "ok: introduced=0 resolved=0 escalated=0 existing=0\n";

// ---------------------------------------------------------------------------
// The four kinds: each warns, stdout and the exit code stay
// ---------------------------------------------------------------------------

/// The evidence of the issue. Against a spec that holds a limit under its
/// own names, the contradicting limit in names the spec never uses exits 0
/// with `unknown_entity` and `unknown_attribute`, and exits 1 with
/// `--strict-names`. The same rule in the spec's names is a conflict and
/// has no name warning.
#[test]
fn misnamed_rule_warns_and_the_same_rule_in_spec_names_conflicts() {
    let fx = fixture(&base(), &misnamed_title_fragment());
    let run = fx.propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(
        run.stdout,
        format!("proposed: module=shop claims=claim_title_limit_200\n{OK_LINE}")
    );
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_title_limit_200 kind=unknown_entity \
             name=raki.InvariantTitle: forall type `raki.InvariantTitle` is the forall type \
             of no claim of the spec",
            "raki propose: name warning: claim=claim_title_limit_200 kind=unknown_attribute \
             name=raki.InvariantTitle.max_chars: attribute `raki.InvariantTitle.max_chars` \
             is used by no claim of the spec",
        ]
    );

    let strict = fx.propose(&["--strict-names"]);
    assert_eq!(strict.code, Some(1));
    assert_eq!(warning_lines(&strict.stderr), warning_lines(&run.stderr));

    let fx = fixture(&base(), &named_title_fragment());
    for extra in [&[][..], &["--strict-names"][..]] {
        let run = fx.propose(extra);
        assert_eq!(run.code, Some(1), "{extra:?}");
        assert!(
            run.stdout
                .contains("conflicts: introduced=1 resolved=0 escalated=1 existing=0"),
            "stdout: {}",
            run.stdout
        );
        assert!(run.stderr.is_empty(), "stderr: {}", run.stderr);
    }
}

/// `unknown_entity` for a `subject` no claim of the spec has. The attribute
/// is new too.
#[test]
fn unknown_subject_warns_with_exit_0() {
    let fragment = claim(
        "requirement",
        "wishlist_size",
        "P1",
        &["subject shop.wishlist", "must shop.wishlist_size <= 10"],
    );
    let run = fixture(&base(), &fragment).propose(&[]);
    assert_eq!(run.code, Some(0));
    assert!(run.stdout.ends_with(OK_LINE), "stdout: {}", run.stdout);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_wishlist_size kind=unknown_entity \
             name=shop.wishlist: subject `shop.wishlist` is the subject of no claim of the spec",
            "raki propose: name warning: claim=claim_wishlist_size kind=unknown_attribute \
             name=shop.wishlist_size: attribute `shop.wishlist_size` is used by no claim of \
             the spec",
        ]
    );
}

/// `unknown_attribute` alone: the entity is known, the attribute is not.
/// The last segment is not enough (ADR-0026): `shop.min_items` under the
/// known subject is not `shop.max_items`, and `other.max_items` is not
/// either.
#[test]
fn unknown_attribute_under_a_known_subject_warns_with_exit_0() {
    let fragment = claim(
        "requirement",
        "cart_other",
        "P1",
        &[
            "subject shop.cart",
            "must shop.min_items >= 1",
            "must other.max_items <= 10",
        ],
    );
    let run = fixture(&base(), &fragment).propose(&[]);
    assert_eq!(run.code, Some(0));
    assert!(run.stdout.ends_with(OK_LINE), "stdout: {}", run.stdout);
    let lines = warning_lines(&run.stderr);
    assert_eq!(lines.len(), 2, "stderr: {}", run.stderr);
    assert!(lines[0].contains("claim=claim_cart_other kind=unknown_attribute name=shop.min_items:"));
    assert!(lines[1].contains("kind=unknown_attribute name=other.max_items:"));
}

/// `not_under_subject`: the attribute is one the spec uses, under another
/// subject only. Both subjects are known, so this is the only warning; it
/// names the attribute, the fragment subject and the spec subjects. A true
/// contradiction (`<= 50` in the spec, `>= 60` here) is not found by the
/// solver, which is why the warning exists.
#[test]
fn known_attribute_under_another_subject_warns_with_exit_0() {
    let fragment = claim(
        "requirement",
        "badge_items",
        "P1",
        &["subject shop.badge", "must shop.max_items >= 60"],
    );
    let fx = fixture(&base(), &fragment);
    let run = fx.propose(&[]);
    assert_eq!(run.code, Some(0));
    assert!(run.stdout.ends_with(OK_LINE), "stdout: {}", run.stdout);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_badge_items kind=not_under_subject \
             name=shop.max_items: attribute `shop.max_items` is not used under subject \
             `shop.badge`; the spec uses it under: shop.cart"
        ]
    );
    let json = fx.propose(&["--format", "json"]);
    assert!(
        json.stdout.contains(
            "\"kind\":\"not_under_subject\",\"name\":\"shop.max_items\",\"message\":\"attribute \
             `shop.max_items` is not used under subject `shop.badge`; the spec uses it under: \
             shop.cart\",\"subject\":\"shop.badge\",\"spec_subjects\":[\"shop.cart\"]}"
        ),
        "stdout: {}",
        json.stdout
    );
}

/// `no_subject`: a fragment claim with neither `subject` nor `forall`
/// overlaps every subject. The warning says so. Here the claim does reach
/// the spec claim, and without a contradiction the run is `ok`.
#[test]
fn claim_without_subject_warns_with_exit_0() {
    let fragment = "requirement any_items\n  owner al\n  priority P1\n  source pol\n  \
                    status proposed\n{\n  must shop.max_items <= 40\n}\n";
    let fx = fixture(&base(), fragment);
    let run = fx.propose(&[]);
    assert_eq!(run.code, Some(0));
    assert!(run.stdout.ends_with(OK_LINE), "stdout: {}", run.stdout);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_any_items kind=no_subject \
             name=shop.max_items: the claim has neither `subject` nor `forall`: attribute \
             `shop.max_items` is compared with claims under every subject (the spec uses it \
             under: shop.cart)"
        ]
    );
    let json = fx.propose(&["--format", "json"]);
    assert!(json
        .stdout
        .contains("\"kind\":\"no_subject\",\"name\":\"shop.max_items\""));
    assert!(json.stdout.contains("\"spec_subjects\":[\"shop.cart\"]}"));
}

/// A `forall`-typed id meets the id written under a subject (ADR-0026
/// section 2 rule 2), and two `requires` attributes meet whatever the rest
/// of the path is (section 4): neither is an unknown attribute. The check
/// uses the solver's rule, not the written text.
#[test]
fn the_attribute_rule_is_the_one_of_the_solver() {
    let spec = format!(
        "{}{}",
        base(),
        claim(
            "requirement",
            "cart_needs",
            "P1",
            &["subject shop.cart", "must checkout.requires == login"]
        )
    );
    let fragment = format!(
        "{}{}",
        claim(
            "requirement",
            "title_by_subject",
            "P1",
            &["subject shop.cart", "must basket.requires == login"]
        ),
        // `raki.title_max_chars` without a `forall` is the alias of
        // `raki.TitleArgument.title_max_chars`.
        "requirement title_alias\n  owner al\n  priority P1\n  source pol\n  status proposed\n\
         {\n  must raki.title_max_chars == 120\n}\n"
    );
    let run = fixture(&spec, &fragment).propose(&["--strict-names"]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(warning_lines(&run.stderr).is_empty(), "{}", run.stderr);
}

/// `HEADER` with the term `Order`, declared with the `attr` lines given.
fn order_term_header(attrs: &[&str]) -> String {
    let mut text = format!("{HEADER}term Order owner al \"An order.\"\n");
    for attr in attrs {
        text.push_str("  attr ");
        text.push_str(attr);
        text.push('\n');
    }
    text
}

/// The `requires` exemption under a declared term: a candidate attribute
/// whose id ends in `requires` is the attribute of every base assertion
/// that ends in `requires`, so it is a known name under a `forall` of a
/// term that has no `attr requires` line. Without such a base assertion the
/// same candidate gets the warning of the term.
#[test]
fn requires_of_a_base_assertion_is_known_under_a_term_that_does_not_declare_it() {
    let order_limit = claim(
        "requirement",
        "order_limit",
        "P1",
        &["forall o : shop.Order", "must o.max_items == 5"],
    );
    let cart_needs = claim(
        "requirement",
        "cart_needs",
        "P1",
        &["subject shop.cart", "must checkout.requires == login"],
    );
    let header = order_term_header(&["max_items : Integer"]);
    let fragment = claim(
        "requirement",
        "order_needs",
        "P1",
        &["forall o : shop.Order", "must o.requires == login"],
    );

    let with_requires = format!("{header}{order_limit}{cart_needs}");
    let fx = fixture(&with_requires, &fragment);
    for extra in [&[][..], &["--strict-names"][..]] {
        let run = fx.propose(extra);
        assert_eq!(run.code, Some(0), "{extra:?}: {}", run.stderr);
        assert!(
            warning_lines(&run.stderr).is_empty(),
            "{extra:?}: {}",
            run.stderr
        );
    }
    let json = fx.propose(&["--format", "json"]);
    assert_eq!(json.code, Some(0), "stderr: {}", json.stderr);
    assert!(!json.stdout.contains("name_warnings"), "{}", json.stdout);

    // The control: the same spec without the base assertion that ends in
    // `requires`. Only the exemption kept the candidate silent above.
    let without_requires = format!("{header}{order_limit}");
    let fx = fixture(&without_requires, &fragment);
    let run = fx.propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_order_needs kind=unknown_attribute \
             name=shop.Order.requires: attribute \"requires\" is not declared on term \
             \"Order\"; declared: max_items"
        ]
    );
    assert_eq!(fx.propose(&["--strict-names"]).code, Some(1));
}

/// The declared and guard attributes of the names list are matched by equal
/// id or by alias only. An `attr requires` line, or a `where` guard that
/// reads `requires` under the declared term, makes no other attribute that
/// ends in `requires` a known name when no base assertion ends in
/// `requires`; the alias of the listed attribute itself stays known.
#[test]
fn requires_on_the_names_list_makes_no_other_requires_attribute_known() {
    let declared = format!(
        "{}{}",
        order_term_header(&["max_items : Integer", "requires : String"]),
        claim(
            "requirement",
            "order_limit",
            "P1",
            &["forall o : shop.Order", "must o.max_items == 5"]
        ),
    );
    let guarded = format!(
        "{}{}",
        order_term_header(&["max_items : Integer"]),
        claim(
            "requirement",
            "order_limit",
            "P1",
            &[
                "forall o : shop.Order",
                "where o.requires == login",
                "must o.max_items == 5"
            ]
        ),
    );
    // No `forall` line and no bound subject: nothing narrows the name.
    let candidate = |name: &str| {
        format!(
            "requirement needs\n  owner al\n  priority P1\n  source pol\n  status proposed\n\
             {{\n  must {name} == login\n}}\n"
        )
    };
    for (case, spec) in [("attr", &declared), ("guard", &guarded)] {
        let fx = fixture(spec, &candidate("basket.requires"));
        let run = fx.propose(&[]);
        assert_eq!(run.code, Some(0), "{case}: {}", run.stderr);
        assert_eq!(
            warning_lines(&run.stderr),
            [
                "raki propose: name warning: claim=claim_needs kind=unknown_attribute \
                 name=basket.requires: attribute `basket.requires` is used by no claim of \
                 the spec"
            ],
            "{case}"
        );
        let strict = fx.propose(&["--strict-names"]);
        assert_eq!(strict.code, Some(1), "{case}: {}", strict.stderr);
        assert!(
            strict
                .stderr
                .contains("kind=unknown_attribute name=basket.requires: "),
            "{case}: {}",
            strict.stderr
        );

        // The listed attribute itself, by its alias and by its full id.
        for name in ["shop.requires", "shop.Order.requires"] {
            let run = fixture(spec, &candidate(name)).propose(&["--strict-names"]);
            assert_eq!(run.code, Some(0), "{case} {name}: {}", run.stderr);
            assert!(
                warning_lines(&run.stderr).is_empty(),
                "{case} {name}: {}",
                run.stderr
            );
        }
    }
}

/// Names that only another claim of the same fragment uses are not known
/// names, and a base with no claim gives no warning at all.
#[test]
fn fragment_names_are_not_known_names_and_an_empty_base_does_not_warn() {
    let fragment = format!(
        "{}{}",
        claim(
            "requirement",
            "wish_a",
            "P1",
            &["subject shop.wishlist", "must shop.wishlist_size <= 10"]
        ),
        claim(
            "requirement",
            "wish_b",
            "P1",
            &["subject shop.wishlist", "must shop.wishlist_size >= 1"]
        )
    );
    let run = fixture(&base(), &fragment).propose(&[]);
    assert_eq!(run.code, Some(0));
    let lines = warning_lines(&run.stderr);
    assert_eq!(lines.len(), 4, "stderr: {}", run.stderr);
    for claim_id in ["claim_wish_a", "claim_wish_b"] {
        for kind in ["unknown_entity", "unknown_attribute"] {
            assert!(
                lines
                    .iter()
                    .any(|line| line.contains(&format!("claim={claim_id} kind={kind} "))),
                "{claim_id} {kind}: {}",
                run.stderr
            );
        }
    }

    let fx = fixture(HEADER, &fragment);
    for extra in [&[][..], &["--strict-names"][..]] {
        let run = fx.propose(extra);
        assert_eq!(run.code, Some(0), "{extra:?}");
        assert!(run.stderr.is_empty(), "stderr: {}", run.stderr);
    }
}

/// The vocabulary holds the claims of the spec whatever their status: a
/// `rejected` claim still makes its names known.
#[test]
fn names_of_an_inactive_claim_are_known() {
    let spec = format!(
        "{}{}",
        base(),
        "requirement old_wish\n  owner al\n  priority P1\n  source pol\n  status rejected\n\
         {\n  subject shop.wishlist\n  must shop.wishlist_size <= 99\n}\n"
    );
    let fragment = claim(
        "requirement",
        "wish_a",
        "P1",
        &["subject shop.wishlist", "must shop.wishlist_size <= 10"],
    );
    let run = fixture(&spec, &fragment).propose(&["--strict-names"]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(warning_lines(&run.stderr).is_empty(), "{}", run.stderr);
}

/// With an overlay spec the vocabulary is the claims of both files: a name
/// that only the overlay spec uses is a known name.
#[test]
fn names_of_the_overlay_spec_are_known() {
    let overlay = format!(
        "extends \"shop\"\n\nsource plan = markdown(\"plan.md\") lines 1..1\n\n{}",
        claim(
            "requirement",
            "wish_plan",
            "P1",
            &["subject shop.wishlist", "must shop.wishlist_size <= 99"]
        )
    );
    let fragment = claim(
        "requirement",
        "wish_a",
        "P1",
        &["subject shop.wishlist", "must shop.wishlist_size <= 10"],
    );
    let fx = fixture(&base(), &fragment);
    let overlay = fx._dir.write("overlay.reqspec", &overlay);
    let alone = fx.propose(&["--strict-names"]);
    assert_eq!(alone.code, Some(1), "stderr: {}", alone.stderr);
    let layered = fx.propose(&["--strict-names", "--overlay-spec", &overlay]);
    assert_eq!(layered.code, Some(0), "stderr: {}", layered.stderr);
    assert!(
        warning_lines(&layered.stderr).is_empty(),
        "{}",
        layered.stderr
    );
}

// ---------------------------------------------------------------------------
// Known names stay silent
// ---------------------------------------------------------------------------

/// A fragment with known names under the right subject prints no warning,
/// has no `name_warnings` key, and passes with `--strict-names`: the flag
/// changes nothing without a warning.
#[test]
fn known_names_print_no_warning_and_pass_with_strict_names() {
    let fx = fixture(&base(), &known_fragment());
    let plain = fx.propose(&[]);
    let strict = fx.propose(&["--strict-names"]);
    for run in [&plain, &strict] {
        assert_eq!(run.code, Some(0));
        assert_eq!(
            run.stdout,
            format!("proposed: module=shop claims=claim_cart_floor\n{OK_LINE}")
        );
        assert!(run.stderr.is_empty(), "stderr: {}", run.stderr);
    }
    let json = fx.propose(&["--format", "json"]);
    let strict_json = fx.propose(&["--strict-names", "--format", "json"]);
    assert_eq!(json.stdout, strict_json.stdout);
    assert_eq!(strict_json.code, Some(0));
    assert!(json.stdout.contains("\"status\":\"ok\""));
    assert!(!json.stdout.contains("name_warnings"));
    assert!(json.stdout.ends_with("\"diagnostics\":[]}\n"));
}

// ---------------------------------------------------------------------------
// --strict-names
// ---------------------------------------------------------------------------

/// With `--strict-names` a name warning is status `name_warnings`, exit 1,
/// in text and in JSON. Without the flag the same run is `ok`, exit 0, and
/// its JSON differs only in the status.
#[test]
fn strict_names_exits_1_with_status_name_warnings_in_text_and_json() {
    let fx = fixture(&base(), &misnamed_title_fragment());
    let text = fx.propose(&["--strict-names"]);
    assert_eq!(text.code, Some(1));
    assert_eq!(
        text.stdout,
        "proposed: module=shop claims=claim_title_limit_200\n\
         name_warnings: introduced=0 resolved=0 escalated=0 existing=0\n"
    );
    assert_eq!(warning_lines(&text.stderr).len(), 2);

    // The flag stands anywhere.
    let first = raki(&[
        "propose",
        "--strict-names",
        "--claims",
        &fx.fragment,
        &fx.spec,
    ]);
    assert_eq!(first.code, Some(1));
    assert_eq!(first.stdout, text.stdout);

    let json = fx.propose(&["--strict-names", "--format", "json"]);
    assert_eq!(json.code, Some(1));
    assert!(
        json.stdout.starts_with(
            "{\"schema\":\"raki.spec-report.v1\",\"command\":\"propose\",\
             \"status\":\"name_warnings\",\"summary\":{\"module\":\"shop\","
        ),
        "stdout: {}",
        json.stdout
    );
    assert!(json.stdout.contains(
        "\"name_warnings\":[{\"claim\":\"claim_title_limit_200\",\"kind\":\"unknown_entity\",\
         \"name\":\"raki.InvariantTitle\",\"message\":"
    ));
    assert!(json.stdout.contains(
        "{\"claim\":\"claim_title_limit_200\",\"kind\":\"unknown_attribute\",\
         \"name\":\"raki.InvariantTitle.max_chars\",\"message\":"
    ));
    // The same strings as on stderr, without the `raki propose: ` prefix.
    for line in warning_lines(&json.stderr) {
        let text = line.strip_prefix("raki propose: ").expect("prefix");
        assert!(
            json.stdout
                .split("\"diagnostics\":")
                .nth(1)
                .is_some_and(|diagnostics| diagnostics.contains(text)),
            "`{text}` is not in diagnostics: {}",
            json.stdout
        );
    }
    assert!(json.stdout.contains("\"spec_hash\":"));
    assert!(!json.stdout.contains("exit_code"));
    assert_eq!(json.stdout.lines().count(), 1);

    let plain = fx.propose(&["--format", "json"]);
    assert_eq!(plain.code, Some(0));
    assert_eq!(
        plain.stdout,
        json.stdout
            .replace("\"status\":\"name_warnings\"", "\"status\":\"ok\"")
    );
}

/// A conflict wins over `name_warnings`, and so does a claim above the
/// priority cap; the warnings are still printed.
#[test]
fn conflicts_and_priority_above_cap_win_over_name_warnings() {
    let fragment = format!("{}{}", named_title_fragment(), {
        claim(
            "requirement",
            "wishlist_size",
            "P1",
            &["subject shop.wishlist", "must shop.wishlist_size <= 10"],
        )
    });
    let fx = fixture(&base(), &fragment);
    let run = fx.propose(&["--strict-names"]);
    assert_eq!(run.code, Some(1));
    assert!(
        run.stdout
            .ends_with("conflicts: introduced=1 resolved=0 escalated=1 existing=0\n"),
        "stdout: {}",
        run.stdout
    );
    assert_eq!(warning_lines(&run.stderr).len(), 2);
    let json = fx.propose(&["--strict-names", "--format", "json"]);
    assert_eq!(json.code, Some(1));
    assert!(json.stdout.contains("\"status\":\"conflicts\""));
    assert!(json.stdout.contains("\"name_warnings\":[{"));

    let fragment = claim(
        "requirement",
        "wishlist_size",
        "P0",
        &["subject shop.wishlist", "must shop.wishlist_size <= 10"],
    );
    let json = fixture(&base(), &fragment).propose(&["--strict-names", "--format", "json"]);
    assert_eq!(json.code, Some(1));
    assert!(json.stdout.contains("\"status\":\"priority_above_cap\""));
}

/// `name_warnings` (exit 1) wins over `unknown` (exit 1) of a base the
/// solver cannot fully judge; without the flag that run stays `unknown`.
#[test]
fn name_warnings_win_over_an_unknown_base() {
    let spec = format!(
        "{}{}",
        base(),
        claim(
            "requirement",
            "derived",
            "P1",
            &[
                "subject shop.cart",
                "must shop.total derives_from shop.lines"
            ]
        )
    );
    let fx = fixture(&spec, &misnamed_title_fragment());
    let plain = fx.propose(&["--format", "json"]);
    assert_eq!(plain.code, Some(1), "stdout: {}", plain.stdout);
    assert!(plain.stdout.contains("\"status\":\"unknown\""));
    let strict = fx.propose(&["--strict-names", "--format", "json"]);
    assert_eq!(strict.code, Some(1));
    assert!(strict.stdout.contains("\"status\":\"name_warnings\""));
    assert!(strict.stdout.contains("\"base_status\":\"unknown\""));
    // With known names the flag leaves the unknown base as it was.
    let known = fixture(&spec, &known_fragment()).propose(&["--strict-names"]);
    assert_eq!(known.code, Some(1));
}

/// The flag has no value and is given at most once.
#[test]
fn strict_names_twice_is_a_usage_error() {
    let fx = fixture(&base(), &known_fragment());
    let run = fx.propose(&["--strict-names", "--strict-names"]);
    assert_eq!(run.code, Some(2));
    assert!(run.stdout.is_empty());
    assert!(
        run.stderr.contains("--strict-names given more than once"),
        "stderr: {}",
        run.stderr
    );
    let json = fx.propose(&["--strict-names", "--strict-names", "--format", "json"]);
    assert_eq!(json.code, Some(2));
    assert!(json.stdout.contains("\"status\":\"usage_error\""));
}

// ---------------------------------------------------------------------------
// propose --record
// ---------------------------------------------------------------------------

fn proposal_files(store: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(PathBuf::from(store).join("proposals")) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

/// `--strict-names --record` is a usage error (exit 2) that writes
/// nothing: no proposal file, no store directory.
#[test]
fn strict_names_with_record_is_a_usage_error_and_stores_nothing() {
    let fx = fixture(&base(), &misnamed_title_fragment());
    for extra in [
        &["--strict-names", "--record", "--store", &fx.store][..],
        &["--record", "--store", &fx.store, "--strict-names"][..],
        &[
            "--record",
            "--store",
            &fx.store,
            "--strict-names",
            "--format",
            "json",
        ][..],
    ] {
        let run = fx.propose(extra);
        assert_eq!(run.code, Some(2), "{extra:?}: {}", run.stderr);
        assert!(
            run.stderr
                .contains("--strict-names cannot be used with --record"),
            "stderr: {}",
            run.stderr
        );
        assert!(!run.stdout.contains("\"proposal\":\"prop-"));
        assert!(proposal_files(&fx.store).is_empty());
        assert!(!PathBuf::from(&fx.store).exists());
    }
}

/// `propose --record` reports the name warnings in `diagnostics` and stores
/// the proposal with the verdict it had: `ok`, exit 0, next `approve`.
#[test]
fn record_reports_name_warnings_and_keeps_the_verdict() {
    let fx = fixture(&base(), &misnamed_title_fragment());
    let run = fx.propose(&["--record", "--store", &fx.store, "--format", "json"]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(run.stdout.contains("\"status\":\"ok\""));
    assert!(run.stdout.contains("\"verdict\":\"ok\""));
    assert!(run.stdout.contains("\"next\":[\"approve\"]"));
    assert!(
        run.stdout.contains(
            "\"diagnostics\":[{\"kind\":\"name\",\"file\":null,\"line\":null,\"severity\":\"warning\",\
             \"message\":\"name warning: claim=claim_title_limit_200 kind=unknown_entity \
             name=raki.InvariantTitle: "
        ),
        "stdout: {}",
        run.stdout
    );
    assert!(run
        .stdout
        .contains("kind=unknown_attribute name=raki.InvariantTitle.max_chars: "));
    // The summary of a stored proposal has no `name_warnings` key.
    assert!(!run.stdout.contains("\"name_warnings\""));
    assert_eq!(warning_lines(&run.stderr).len(), 2);
    assert!(proposal_files(&fx.store)
        .iter()
        .any(|name| name.ends_with(".proposal")));
}

/// A fragment written in the names the spec uses is compared with its
/// claims and has no name warning.
#[test]
fn a_fragment_written_in_spec_names_has_no_warning() {
    let dir = TempDir::new();
    let spec = dir.write("spec.reqspec", &base());
    let fragment = dir.write(
        "change.frag",
        &claim(
            "requirement",
            "cart_floor",
            "P1",
            &["subject shop.cart", "must shop.max_items >= 1"],
        ),
    );
    let run = raki(&["propose", &spec, "--claims", &fragment, "--strict-names"]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(run.stderr.is_empty());
}

// ---------------------------------------------------------------------------
// Declarations: `term`, `attr` and `enum` are known names
// (`claim_propose_name_check_reads_declarations`)
// ---------------------------------------------------------------------------

/// A spec with one term, one attribute and one claim that uses it.
const FLOW: &str = "module accounts\n\n\
     person sam {\n  email = \"sam@example.com\"\n}\n\n\
     person rita {\n  email = \"rita@example.com\"\n}\n\n\
     priority P0 = 0\npriority P1 = 1\n\n\
     source note = markdown(\"docs/n.md\") lines 1..1\n\n\
     term ResetLink owner sam \"A link sent by email that lets a user set a new password.\"\n  \
     attr valid_minutes : Integer\n\n\
     policy link_dies_fast\n  owner sam\n  priority P0\n  source note\n{\n  \
     forall l : accounts.ResetLink\n  must l.valid_minutes <= 60\n}\n";

/// One claim of the `accounts` module: `body` is the lines between the
/// braces.
fn accounts_claim(name: &str, body: &[&str]) -> String {
    let mut text = format!("policy {name}\n  owner rita\n  priority P1\n  source note\n{{\n");
    for line in body {
        text.push_str("  ");
        text.push_str(line);
        text.push('\n');
    }
    text.push_str("}\n");
    text
}

/// A fragment that brings its own term and a claim on it.
fn session_fragment() -> String {
    format!(
        "term Session owner rita \"A signed-in period of one user.\"\n  \
         attr valid_hours : Integer\n\n{}",
        accounts_claim(
            "session_lives_a_day",
            &["forall s : accounts.Session", "must s.valid_hours == 24"]
        )
    )
}

/// A claim on an attribute the existing term does not declare.
fn link_hours_fragment() -> String {
    accounts_claim(
        "link_lives_a_day",
        &["forall l : accounts.ResetLink", "must l.valid_hours == 24"],
    )
}

const LINK_HOURS_WARNING: &str = "name warning: claim=claim_link_lives_a_day \
     kind=unknown_attribute name=accounts.ResetLink.valid_hours: attribute \"valid_hours\" is \
     not declared on term \"ResetLink\"; declared: valid_minutes";

/// A term, its attribute and an enum that the spec declares are known
/// names although no claim uses them: no `unknown_entity` for the `forall`
/// type, no `unknown_attribute` for the declared attribute, and a `forall`
/// type that names a declared enum is a known type.
#[test]
fn declared_names_of_the_spec_give_no_warning() {
    let spec = format!(
        "{}term Button owner al \"A thing to press.\"\n  attr color : Color\n\
         enum Color = red, blue\n",
        base()
    );
    let fragment = claim(
        "policy",
        "wish",
        "P1",
        &["forall b : shop.Button", "must b.color == red"],
    );
    let fx = fixture(&spec, &fragment);
    for extra in [&[][..], &["--strict-names"][..]] {
        let run = fx.propose(extra);
        assert_eq!(run.code, Some(0), "{extra:?}: {}", run.stderr);
        assert!(run.stderr.is_empty(), "stderr: {}", run.stderr);
    }
    assert!(!fx
        .propose(&["--format", "json"])
        .stdout
        .contains("name_warnings"));

    // Without the declarations the same fragment has both warnings.
    let run = fixture(&base(), &fragment).propose(&[]);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_wish kind=unknown_entity \
             name=shop.Button: forall type `shop.Button` is the forall type of no claim of \
             the spec",
            "raki propose: name warning: claim=claim_wish kind=unknown_attribute \
             name=shop.Button.color: attribute `shop.Button.color` is used by no claim of \
             the spec",
        ]
    );

    // An enum name is a known `forall` type; an attribute under it is
    // under no declared term and warns with the text it had.
    let fragment = claim(
        "policy",
        "tint",
        "P1",
        &["forall c : shop.Color", "must c.contrast >= 3"],
    );
    let run = fixture(&spec, &fragment).propose(&[]);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_tint kind=unknown_attribute \
          name=shop.Color.contrast: attribute `shop.Color.contrast` is used by no claim of \
          the spec"
        ]
    );
}

/// A fragment that brings its own `term` gets no warning for the term and
/// the attribute it declares: exit 0, no `name_warnings` key, and it passes
/// with `--strict-names`.
#[test]
fn declared_names_of_the_fragment_give_no_warning() {
    let fx = fixture(FLOW, &session_fragment());
    let run = fx.propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(run.stderr.is_empty(), "stderr: {}", run.stderr);
    assert_eq!(
        run.stdout,
        format!("proposed: module=accounts claims=claim_session_lives_a_day\n{OK_LINE}")
    );
    let json = fx.propose(&["--format", "json"]);
    assert_eq!(json.code, Some(0));
    assert!(!json.stdout.contains("name_warnings"), "{}", json.stdout);
    assert!(json.stdout.ends_with("\"diagnostics\":[]}\n"));
    let strict = fx.propose(&["--strict-names"]);
    assert_eq!(strict.code, Some(0), "stderr: {}", strict.stderr);
    assert!(strict.stderr.is_empty());

    // The names that only a claim of the fragment uses stay unknown: the
    // same claim without the declaration has both warnings.
    let bare = accounts_claim(
        "session_lives_a_day",
        &["forall s : accounts.Session", "must s.valid_hours == 24"],
    );
    let run = fixture(FLOW, &bare).propose(&[]);
    let lines = warning_lines(&run.stderr);
    assert_eq!(lines.len(), 2, "stderr: {}", run.stderr);
    assert!(lines[0].contains("kind=unknown_entity name=accounts.Session: "));
    assert!(lines[1]
        .ends_with("attribute `accounts.Session.valid_hours` is used by no claim of the spec"));
}

/// A term that the overlay spec declares is a known name of a run with
/// `--overlay-spec`, and of no run without it.
#[test]
fn declared_names_of_the_overlay_spec_give_no_warning() {
    let overlay = "extends \"accounts\"\n\n\
         term Session owner rita \"A signed-in period of one user.\"\n  \
         attr valid_hours : Integer\n";
    let fragment = accounts_claim(
        "session_lives_a_day",
        &["forall s : accounts.Session", "must s.valid_hours == 24"],
    );
    let fx = fixture(FLOW, &fragment);
    let overlay = fx._dir.write("overlay.reqspec", overlay);
    let alone = fx.propose(&["--strict-names"]);
    assert_eq!(alone.code, Some(1), "stderr: {}", alone.stderr);
    assert_eq!(warning_lines(&alone.stderr).len(), 2);
    let layered = fx.propose(&["--strict-names", "--overlay-spec", &overlay]);
    assert_eq!(layered.code, Some(0), "stderr: {}", layered.stderr);
    assert!(
        warning_lines(&layered.stderr).is_empty(),
        "{}",
        layered.stderr
    );

    // An attribute the overlay term does not declare names that term.
    let fragment = accounts_claim(
        "session_idles",
        &["forall s : accounts.Session", "must s.idle_minutes <= 30"],
    );
    let fx = fixture(FLOW, &fragment);
    let run = fx.propose(&["--overlay-spec", &overlay]);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_session_idles kind=unknown_attribute \
          name=accounts.Session.idle_minutes: attribute \"idle_minutes\" is not declared on \
          term \"Session\"; declared: valid_hours"
        ]
    );
}

/// An attribute that the declared term of the `forall` type does not have
/// gives one warning that names the term and lists its declared
/// attributes. The JSON object keeps its four keys and gains `term` and
/// `declared_attributes`, and `diagnostics` holds the stderr line.
#[test]
fn undeclared_attribute_of_a_declared_term_names_the_term_and_its_attributes() {
    let fx = fixture(FLOW, &link_hours_fragment());
    let run = fx.propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(
        warning_lines(&run.stderr),
        [format!("raki propose: {LINK_HOURS_WARNING}")]
    );
    assert!(!run.stderr.contains("is used by no claim of the spec"));
    assert!(!run.stderr.contains("did you mean"));
    assert_eq!(
        run.stdout,
        format!("proposed: module=accounts claims=claim_link_lives_a_day\n{OK_LINE}")
    );

    let json = fx.propose(&["--format", "json"]);
    assert_eq!(json.code, Some(0));
    let message = "attribute \\\"valid_hours\\\" is not declared on term \\\"ResetLink\\\"; \
                   declared: valid_minutes";
    assert!(
        json.stdout.contains(&format!(
            "\"name_warnings\":[{{\"claim\":\"claim_link_lives_a_day\",\
             \"kind\":\"unknown_attribute\",\"name\":\"accounts.ResetLink.valid_hours\",\
             \"message\":\"{message}\",\"term\":\"ResetLink\",\
             \"declared_attributes\":[\"valid_minutes\"]}}]"
        )),
        "stdout: {}",
        json.stdout
    );
    assert!(
        json.stdout.contains(&format!(
            "\"diagnostics\":[{{\"kind\":\"name\",\"file\":null,\"line\":null,\
             \"severity\":\"warning\",\"message\":\"{}\"}}]",
            LINK_HOURS_WARNING.replace('"', "\\\"")
        )),
        "stdout: {}",
        json.stdout
    );

    // The declared attributes are listed in the order written.
    let spec = FLOW.replace(
        "  attr valid_minutes : Integer\n",
        "  attr valid_minutes : Integer\n  attr audience : String\n  attr kind : String\n",
    );
    let run = fixture(&spec, &link_hours_fragment()).propose(&["--format", "json"]);
    assert!(run
        .stderr
        .contains("; declared: valid_minutes, audience, kind\n"));
    assert!(run
        .stdout
        .contains("\"declared_attributes\":[\"valid_minutes\",\"audience\",\"kind\"]"));
}

/// The vocabulary is a union: an attribute the term does not declare, and
/// that a claim of the spec already uses under the same `forall` type, is
/// a known name, whether an assertion or a `where` guard uses it.
#[test]
fn undeclared_attribute_that_a_base_claim_uses_stays_known_under_a_declared_term() {
    let spec = format!(
        "{FLOW}{}",
        accounts_claim(
            "link_is_single_use",
            &[
                "forall l : accounts.ResetLink",
                "where l.audience == staff",
                "must l.uses <= 1"
            ]
        )
    );
    let fragment = accounts_claim(
        "link_is_used",
        &[
            "forall l : accounts.ResetLink",
            "where l.audience == staff and l.uses != 7",
            "must l.uses >= 0",
            "must l.audience != guest",
        ],
    );
    let run = fixture(&spec, &fragment).propose(&["--strict-names"]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(run.stderr.is_empty(), "stderr: {}", run.stderr);
}

/// An attribute that the `where` guard reads through the `forall` variable
/// of a declared term follows the rule of the term: undeclared it warns
/// with the term and its attributes, declared it is silent. A guard under a
/// `forall` type that is no declared term is not checked, and neither is a
/// path inside a quoted guard value.
#[test]
fn guard_attribute_of_a_declared_term_is_checked_against_the_declared_attributes() {
    let spec = FLOW.replace(
        "  attr valid_minutes : Integer\n",
        "  attr valid_minutes : Integer\n  attr kind : String\n",
    );
    let misspelt = accounts_claim(
        "reset_link_is_short",
        &[
            "forall l : accounts.ResetLink",
            "where l.knd == reset",
            "must l.valid_minutes <= 30",
        ],
    );
    let fx = fixture(&spec, &misspelt);
    let run = fx.propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_reset_link_is_short \
          kind=unknown_attribute name=accounts.ResetLink.knd: attribute \"knd\" is not \
          declared on term \"ResetLink\"; declared: valid_minutes, kind"
        ]
    );
    let json = fx.propose(&["--format", "json"]);
    assert!(json
        .stdout
        .contains("\"term\":\"ResetLink\",\"declared_attributes\":[\"valid_minutes\",\"kind\"]"));
    assert_eq!(fx.propose(&["--strict-names"]).code, Some(1));

    let declared = accounts_claim(
        "reset_link_is_short",
        &[
            "forall l : accounts.ResetLink",
            "where l.kind == reset and l.kind != \"see l.other\"",
            "must l.valid_minutes <= 30",
        ],
    );
    let run = fixture(&spec, &declared).propose(&["--strict-names"]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(run.stderr.is_empty(), "stderr: {}", run.stderr);

    // Tests without spaces and tests after `&&` are read too, and a name is
    // reported once for all assertions of the claim.
    let dense = accounts_claim(
        "reset_link_is_short",
        &[
            "forall l : accounts.ResetLink",
            "where l.kind==reset && l.knd==reset",
            "must l.valid_minutes <= 30",
            "must l.knd == reset",
        ],
    );
    let run = fixture(&spec, &dense).propose(&[]);
    let warnings = warning_lines(&run.stderr);
    assert_eq!(warnings.len(), 1, "stderr: {}", run.stderr);
    assert!(warnings[0].contains(" name=accounts.ResetLink.knd: "));

    // No declared term: the guard is not checked, as before.
    let fragment = claim(
        "policy",
        "short_title",
        "P1",
        &[
            "forall a : raki.TitleArgument",
            "where a.knd == short",
            "must a.title_max_chars == 120",
        ],
    );
    let run = fixture(&base(), &fragment).propose(&["--strict-names"]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(run.stderr.is_empty(), "stderr: {}", run.stderr);
}

/// `claim_show_names_lists_spec_vocabulary` and
/// `claim_propose_name_check_reads_declarations`: every attribute that
/// `raki show --names` lists is a known name of the name check by its full
/// id and by its alias, also in a claim without `forall`. The spec has an
/// `attr` no claim uses, an attribute a claim asserts under the term and one
/// that only a `where` guard reads. An id that is not on the list warns.
#[test]
fn listed_names_written_without_a_forall_give_no_warning() {
    let head = "module m\nperson al {\n  email = \"al@example.com\"\n}\npriority P1 = 1\n\
                source pol = markdown(\"docs/policy.md\") lines 2..3\n\
                term T owner al \"A thing.\"\n  attr k : Integer\n";
    let rule = |name: &str, body: &str| {
        format!("policy {name}\n  owner al\n  priority P1\n  source pol\n{{\n{body}}}\n")
    };
    let spec = format!(
        "{head}{}{}",
        rule("plain", "  subject m.q\n  must m.v == 1\n"),
        rule(
            "guarded",
            "  forall t : m.T\n  where t.w == 1\n  must t.size == 1\n"
        ),
    );
    let dir = TempDir::new();
    let spec_path = dir.write("spec.reqspec", &spec);
    let names = raki(&["show", &spec_path, "--names"]);
    assert_eq!(names.code, Some(0), "stderr: {}", names.stderr);
    // Each attribute line: `attribute <id> [alias=<alias>] [subjects=...]`.
    let mut listed: Vec<String> = Vec::new();
    for line in names.stdout.lines() {
        let Some(rest) = line.strip_prefix("attribute ") else {
            continue;
        };
        for (index, word) in rest.split(' ').enumerate() {
            match (index, word.strip_prefix("alias=")) {
                (0, _) => listed.push(word.to_owned()),
                (_, Some(alias)) => listed.push(alias.to_owned()),
                _ => {}
            }
        }
    }
    // The unused `attr`, the asserted attribute and the guard-only one, each
    // by id and by alias, and the attribute of the plain claim.
    for expected in ["m.T.k", "m.k", "m.T.size", "m.size", "m.T.w", "m.w", "m.v"] {
        assert!(
            listed.iter().any(|name| name == expected),
            "{expected} is not listed: {}",
            names.stdout
        );
    }
    assert_eq!(listed.len(), 7, "{}", names.stdout);

    let candidate = |name: &str| rule("new", &format!("  subject m.q\n  must {name} == 1\n"));
    for name in &listed {
        let fx = fixture(&spec, &candidate(name));
        for extra in [&[][..], &["--strict-names"][..]] {
            let run = fx.propose(extra);
            assert_eq!(run.code, Some(0), "{name} {extra:?}: {}", run.stderr);
            assert!(
                !run.stderr.contains("unknown_attribute"),
                "{name} {extra:?}: {}",
                run.stderr
            );
            assert!(
                !run.stdout.contains("unknown_attribute"),
                "{name} {extra:?}: {}",
                run.stdout
            );
        }
        let json = fx.propose(&["--format", "json"]);
        assert_eq!(json.code, Some(0), "{name}: {}", json.stderr);
        assert!(
            !json.stdout.contains("unknown_attribute"),
            "{name}: {}",
            json.stdout
        );
    }

    // Not on the list: the warning stays, by full id and by alias.
    for name in ["m.T.zz", "m.zz"] {
        assert!(!listed.iter().any(|known| known == name));
        let fx = fixture(&spec, &candidate(name));
        let run = fx.propose(&[]);
        assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
        assert_eq!(
            warning_lines(&run.stderr),
            [format!(
                "raki propose: name warning: claim=claim_new kind=unknown_attribute \
                 name={name}: attribute `{name}` is used by no claim of the spec"
            )]
        );
        assert_eq!(fx.propose(&["--strict-names"]).code, Some(1));
    }
}

/// A value outside the enum of an enum-typed declared attribute stays the
/// parse error it was, with its did-you-mean, for an enum the spec
/// declares and for one the fragment declares. The value of a `where`
/// test is checked as the value of a rule is.
#[test]
fn value_outside_a_declared_enum_stays_a_parse_error_with_did_you_mean() {
    let glossary = "enum LinkKind = reset, invite\n";
    let spec = format!(
        "{}{glossary}",
        FLOW.replace(
            "  attr valid_minutes : Integer\n",
            "  attr valid_minutes : Integer\n  attr kind : LinkKind\n",
        )
    );
    let wrong_value = accounts_claim(
        "link_kind",
        &["forall l : accounts.ResetLink", "must l.kind == rest"],
    );
    let expected = "value \"rest\" of attribute \"ResetLink.kind\" is not in enum \
                    \"LinkKind\"; did you mean \"reset\"?";
    let run = fixture(&spec, &wrong_value).propose(&[]);
    assert_eq!(run.code, Some(1), "stderr: {}", run.stderr);
    assert!(run.stderr.contains(expected), "stderr: {}", run.stderr);
    assert!(warning_lines(&run.stderr).is_empty());

    // The enum and the term come with the fragment.
    let fragment = format!(
        "term Invite owner rita \"A link that lets a new user join.\"\n  \
         attr kind : InviteKind\nenum InviteKind = reset, team\n\n{}",
        accounts_claim(
            "invite_kind",
            &["forall i : accounts.Invite", "must i.kind == rest"]
        )
    );
    let run = fixture(FLOW, &fragment).propose(&[]);
    assert_eq!(run.code, Some(1), "stderr: {}", run.stderr);
    assert!(
        run.stderr.contains(
            "value \"rest\" of attribute \"Invite.kind\" is not in enum \"InviteKind\"; did \
             you mean \"reset\"?"
        ),
        "stderr: {}",
        run.stderr
    );

    // A guard value outside the enum is the same parse error, on the line
    // of the `where`.
    let guarded = accounts_claim(
        "reset_link_is_short",
        &[
            "forall l : accounts.ResetLink",
            "where l.kind == rest",
            "must l.valid_minutes <= 30",
        ],
    );
    let run = fixture(&spec, &guarded).propose(&["--strict-names"]);
    assert_eq!(run.code, Some(1), "stderr: {}", run.stderr);
    assert!(run.stderr.contains(expected), "stderr: {}", run.stderr);
    assert!(warning_lines(&run.stderr).is_empty());
}

/// `--strict-names` with an undeclared attribute of a declared term: status
/// `name_warnings`, exit 1, the same message. With `--record` it is still
/// the usage error that writes nothing.
#[test]
fn strict_names_stops_on_an_undeclared_attribute_of_a_declared_term() {
    let fx = fixture(FLOW, &link_hours_fragment());
    let text = fx.propose(&["--strict-names"]);
    assert_eq!(text.code, Some(1));
    assert_eq!(
        warning_lines(&text.stderr),
        [format!("raki propose: {LINK_HOURS_WARNING}")]
    );
    assert_eq!(
        text.stdout,
        "proposed: module=accounts claims=claim_link_lives_a_day\n\
         name_warnings: introduced=0 resolved=0 escalated=0 existing=0\n"
    );
    let json = fx.propose(&["--strict-names", "--format", "json"]);
    assert_eq!(json.code, Some(1));
    assert!(json.stdout.contains("\"status\":\"name_warnings\""));
    assert!(json.stdout.contains("\"term\":\"ResetLink\""));

    let run = fx.propose(&["--strict-names", "--record", "--store", &fx.store]);
    assert_eq!(run.code, Some(2), "stderr: {}", run.stderr);
    assert!(run
        .stderr
        .contains("--strict-names cannot be used with --record"));
    assert!(proposal_files(&fx.store).is_empty());
    assert!(!PathBuf::from(&fx.store).exists());
}

/// A spec that declares no term and no enum: the warnings, stdout and the
/// exit codes are the ones the check gave before it read declarations, and
/// no warning object has `term` or `declared_attributes`.
#[test]
fn spec_without_declared_names_warns_as_before() {
    let fx = fixture(&base(), &misnamed_title_fragment());
    let run = fx.propose(&[]);
    assert_eq!(run.code, Some(0));
    assert_eq!(
        run.stderr,
        "raki propose: name warning: claim=claim_title_limit_200 kind=unknown_entity \
         name=raki.InvariantTitle: forall type `raki.InvariantTitle` is the forall type of no \
         claim of the spec\n\
         raki propose: name warning: claim=claim_title_limit_200 kind=unknown_attribute \
         name=raki.InvariantTitle.max_chars: attribute `raki.InvariantTitle.max_chars` is used \
         by no claim of the spec\n"
    );
    assert_eq!(
        run.stdout,
        format!("proposed: module=shop claims=claim_title_limit_200\n{OK_LINE}")
    );
    assert_eq!(fx.propose(&["--strict-names"]).code, Some(1));
    let json = fx.propose(&["--format", "json"]);
    assert!(json.stdout.contains(
        "\"name_warnings\":[{\"claim\":\"claim_title_limit_200\",\"kind\":\"unknown_entity\",\
         \"name\":\"raki.InvariantTitle\",\"message\":\"forall type `raki.InvariantTitle` is \
         the forall type of no claim of the spec\"},{\"claim\":\"claim_title_limit_200\",\
         \"kind\":\"unknown_attribute\",\"name\":\"raki.InvariantTitle.max_chars\",\
         \"message\":\"attribute `raki.InvariantTitle.max_chars` is used by no claim of the \
         spec\"}]"
    ));
    assert!(!json.stdout.contains("\"term\""));
    assert!(!json.stdout.contains("declared_attributes"));

    // The subject kinds keep their text.
    let fragment = format!(
        "{}{}",
        claim(
            "requirement",
            "badge_items",
            "P1",
            &["subject shop.badge", "must shop.max_items <= 5"]
        ),
        claim(
            "requirement",
            "any_items",
            "P1",
            &["must shop.max_items <= 40"]
        )
    );
    let run = fixture(&base(), &fragment).propose(&[]);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_badge_items kind=not_under_subject \
             name=shop.max_items: attribute `shop.max_items` is not used under subject \
             `shop.badge`; the spec uses it under: shop.cart",
            "raki propose: name warning: claim=claim_any_items kind=no_subject \
             name=shop.max_items: the claim has neither `subject` nor `forall`: attribute \
             `shop.max_items` is compared with claims under every subject (the spec uses it \
             under: shop.cart)",
        ]
    );
}

/// A base with no claim: a name under an undeclared type gives no warning,
/// as before, and the rule of a declared term still holds: a declared
/// attribute is silent and an undeclared one names the term.
#[test]
fn declared_term_rule_holds_for_a_base_with_no_claim() {
    let spec = format!(
        "{HEADER}term Button owner al \"A thing to press.\"\n  attr color : String\n  \
         attr label : String\n"
    );
    let fragment = format!(
        "{}{}{}",
        claim(
            "policy",
            "wish",
            "P1",
            &["forall w : shop.Wish", "must w.size <= 10"]
        ),
        claim(
            "policy",
            "button_color",
            "P1",
            &["forall b : shop.Button", "must b.color == red"]
        ),
        claim(
            "policy",
            "button_colour",
            "P1",
            &["forall b : shop.Button", "must b.colour == red"]
        )
    );
    let fx = fixture(&spec, &fragment);
    let run = fx.propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_button_colour kind=unknown_attribute \
          name=shop.Button.colour: attribute \"colour\" is not declared on term \"Button\"; \
          declared: color, label"
        ]
    );
    assert_eq!(fx.propose(&["--strict-names"]).code, Some(1));
}

// ---------------------------------------------------------------------------
// A declared term under a new full type
// (`claim_propose_warns_on_term_under_new_full_type`)
// ---------------------------------------------------------------------------

/// The header and the term `Order` with one attribute, and no claim.
fn order_header() -> String {
    order_term_header(&["max_items : Integer"])
}

/// One claim on `max_items` of an `Order`: `block` is the `forall` or the
/// `subject` line, `path` the attribute as the rule reads it.
fn order_claim(name: &str, status: &str, block: &str, path: &str, value: u32) -> String {
    format!(
        "policy {name}\n  owner al\n  priority P1\n  source pol\n  status {status}\n{{\n  \
         {block}\n  must {path} == {value}\n}}\n"
    )
}

/// The base of the issue: the term and one claim in force under
/// `shop.Order`.
fn order_base() -> String {
    format!(
        "{}{}",
        order_header(),
        order_claim(
            "claim_a",
            "proposed",
            "forall o : shop.Order",
            "o.max_items",
            5
        )
    )
}

/// The contradicting rule under `forall o : <ty>`.
fn order_fragment(ty: &str) -> String {
    order_claim(
        "claim_b",
        "proposed",
        &format!("forall o : {ty}"),
        "o.max_items",
        9,
    )
}

const NEW_TYPE_WARNING: &str = "raki propose: name warning: claim=claim_claim_b \
     kind=unknown_entity name=billing.Order: forall type `billing.Order` is the forall type \
     of no claim in force of the spec; the spec uses term `Order` as `shop.Order`";

/// The evidence of the issue. `billing.Order` next to a claim in force
/// under `shop.Order` is compared with nothing: it now gives
/// `unknown_entity` with the type in use, on stderr and in the JSON
/// report, and stdout stays what it was. The same rule under `shop.Order`
/// has no name warning and is the conflict.
#[test]
fn term_under_a_new_full_type_warns_and_names_the_type_in_use() {
    let fx = fixture(&order_base(), &order_fragment("billing.Order"));
    let run = fx.propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(
        run.stdout,
        format!("proposed: module=shop claims=claim_claim_b\n{OK_LINE}")
    );
    assert_eq!(warning_lines(&run.stderr), [NEW_TYPE_WARNING]);

    let json = fx.propose(&["--format", "json"]);
    assert_eq!(json.code, Some(0), "stderr: {}", json.stderr);
    assert!(json.stdout.starts_with(
        "{\"schema\":\"raki.spec-report.v1\",\"command\":\"propose\",\"status\":\"ok\","
    ));
    let message = NEW_TYPE_WARNING
        .split_once("name=billing.Order: ")
        .expect("message")
        .1;
    assert!(
        json.stdout.contains(&format!(
            "\"name_warnings\":[{{\"claim\":\"claim_claim_b\",\"kind\":\"unknown_entity\",\
             \"name\":\"billing.Order\",\"message\":\"{message}\"}}]"
        )),
        "stdout: {}",
        json.stdout
    );
    let line = NEW_TYPE_WARNING
        .strip_prefix("raki propose: ")
        .expect("prefix");
    assert!(json
        .stdout
        .split("\"diagnostics\":")
        .nth(1)
        .is_some_and(|diagnostics| diagnostics.contains(line)));

    // The same rule under the type in use: no name warning, the conflict.
    let fx = fixture(&order_base(), &order_fragment("shop.Order"));
    for extra in [&[][..], &["--strict-names"][..]] {
        let run = fx.propose(extra);
        assert_eq!(run.code, Some(1), "{extra:?}: {}", run.stderr);
        assert!(warning_lines(&run.stderr).is_empty(), "{}", run.stderr);
        assert!(
            run.stdout.contains("[hard_contradiction]"),
            "{}",
            run.stdout
        );
        assert!(run.stdout.contains("conflicts: introduced=1 "));
    }
}

/// With `--strict-names` the warning is the status `name_warnings`, exit 1,
/// in text and in JSON; the envelope and the kinds are the ones there were.
#[test]
fn term_under_a_new_full_type_fails_with_strict_names() {
    let fx = fixture(&order_base(), &order_fragment("billing.Order"));
    let run = fx.propose(&["--strict-names"]);
    assert_eq!(run.code, Some(1), "stderr: {}", run.stderr);
    assert_eq!(
        run.stdout,
        "proposed: module=shop claims=claim_claim_b\n\
         name_warnings: introduced=0 resolved=0 escalated=0 existing=0\n"
    );
    assert_eq!(warning_lines(&run.stderr), [NEW_TYPE_WARNING]);

    let json = fx.propose(&["--strict-names", "--format", "json"]);
    assert_eq!(json.code, Some(1));
    assert!(
        json.stdout.starts_with(
            "{\"schema\":\"raki.spec-report.v1\",\"command\":\"propose\",\
             \"status\":\"name_warnings\","
        ),
        "stdout: {}",
        json.stdout
    );
    assert!(json
        .stdout
        .contains("\"kind\":\"unknown_entity\",\"name\":\"billing.Order\","));
}

/// Several full types in use: the warning names every one, sorted and
/// without repeats. A type that a claim in force already uses is a known
/// name.
#[test]
fn term_under_a_new_full_type_names_every_type_in_use_once_and_sorted() {
    let spec = format!(
        "{}{}{}{}",
        order_base(),
        order_claim(
            "claim_c",
            "proposed",
            "forall o : warehouse.Order",
            "o.max_items",
            5
        ),
        order_claim(
            "claim_d",
            "accepted",
            "forall o : shop.Order",
            "o.max_items",
            5
        ),
        order_claim(
            "claim_e",
            "proposed",
            "forall o : archive.Order",
            "o.max_items",
            5
        ),
    );
    let run = fixture(&spec, &order_fragment("billing.Order")).propose(&["--strict-names"]);
    assert_eq!(run.code, Some(1), "stderr: {}", run.stderr);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_claim_b kind=unknown_entity \
             name=billing.Order: forall type `billing.Order` is the forall type of no claim \
             in force of the spec; the spec uses term `Order` as `archive.Order`, \
             `shop.Order`, `warehouse.Order`"
        ]
    );

    // `warehouse.Order` is in use: no warning for the type, and the rule is
    // compared with the claim under it.
    let run = fixture(&spec, &order_fragment("warehouse.Order")).propose(&["--strict-names"]);
    assert_eq!(run.code, Some(1), "stderr: {}", run.stderr);
    assert!(warning_lines(&run.stderr).is_empty(), "{}", run.stderr);
    assert!(
        run.stdout.contains("[hard_contradiction]"),
        "{}",
        run.stdout
    );
}

/// A term that no claim uses yet is a known `forall` type under any full
/// type, also next to claims on other names.
#[test]
fn term_under_a_new_full_type_is_silent_for_a_term_no_claim_uses() {
    let spec = format!(
        "{}term Order owner al \"One purchase.\"\n  attr max_items : Integer\n",
        base()
    );
    for ty in ["billing.Order", "shop.Order", "Order"] {
        let run = fixture(&spec, &order_fragment(ty)).propose(&["--strict-names"]);
        assert_eq!(run.code, Some(0), "{ty}: {}", run.stderr);
        assert!(run.stderr.is_empty(), "{ty}: {}", run.stderr);
    }
}

/// A claim that is `rejected`, `superseded` or `waived` is not in force:
/// when it is the only claim on the term, the term is used under no type.
#[test]
fn term_under_a_new_full_type_is_silent_when_the_only_claim_is_inactive() {
    for status in ["rejected", "superseded", "waived"] {
        let spec = format!(
            "{}{}",
            order_header(),
            order_claim("claim_a", status, "forall o : shop.Order", "o.max_items", 5)
        );
        let run = fixture(&spec, &order_fragment("billing.Order")).propose(&["--strict-names"]);
        assert_eq!(run.code, Some(0), "{status}: {}", run.stderr);
        assert!(
            warning_lines(&run.stderr).is_empty(),
            "{status}: {}",
            run.stderr
        );
    }
}

/// A claim that the same proposal retires with `--supersede` still counts
/// as in use: its replacement cannot move to another full type unseen. The
/// replacement under the type in use has no name warning.
#[test]
fn term_under_a_new_full_type_counts_the_claim_retired_by_supersede() {
    let fx = fixture(&order_base(), &order_fragment("billing.Order"));
    let run = fx.propose(&["--supersede", "claim_claim_a"]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(warning_lines(&run.stderr), [NEW_TYPE_WARNING]);
    let run = fx.propose(&["--supersede", "claim_claim_a", "--strict-names"]);
    assert_eq!(run.code, Some(1), "stderr: {}", run.stderr);
    assert!(run.stdout.contains("name_warnings: "), "{}", run.stdout);
    assert_eq!(warning_lines(&run.stderr), [NEW_TYPE_WARNING]);

    let fx = fixture(&order_base(), &order_fragment("shop.Order"));
    let run = fx.propose(&["--supersede", "claim_claim_a", "--strict-names"]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(warning_lines(&run.stderr).is_empty(), "{}", run.stderr);
}

/// Without `--strict-names` the warning changes neither the status nor the
/// exit code, and `propose --record` stores the proposal: a second module
/// that has its own `Order` is warned about, not refused.
#[test]
fn term_under_a_new_full_type_keeps_exit_0_and_record_stores_the_proposal() {
    let fx = fixture(&order_base(), &order_fragment("billing.Order"));
    let run = fx.propose(&["--format", "json"]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(run.stdout.contains("\"status\":\"ok\""));

    let run = fx.propose(&["--record", "--store", &fx.store, "--format", "json"]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(run.stdout.contains("\"status\":\"ok\""));
    assert!(run.stdout.contains("\"verdict\":\"ok\""));
    assert!(run.stdout.contains("\"next\":[\"approve\"]"));
    assert!(
        run.stdout
            .contains("kind=unknown_entity name=billing.Order: "),
        "stdout: {}",
        run.stdout
    );
    assert_eq!(warning_lines(&run.stderr), [NEW_TYPE_WARNING]);
    assert!(proposal_files(&fx.store)
        .iter()
        .any(|name| name.ends_with(".proposal")));
}

/// The rule reads the type of the block: a subject bound to the term under
/// a new full type warns as a `forall` line does, and a bound subject in
/// the base makes its type a type in use. A type whose last segment is only
/// a declared enum, and a type that names no declared term, are as before.
#[test]
fn term_under_a_new_full_type_reads_a_bound_subject_and_leaves_other_types() {
    let bound = order_claim(
        "claim_b",
        "proposed",
        "subject x : billing.Order",
        "max_items",
        9,
    );
    let run = fixture(&order_base(), &bound).propose(&["--strict-names"]);
    assert_eq!(run.code, Some(1), "stderr: {}", run.stderr);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_claim_b kind=unknown_entity \
             name=billing.Order: type `billing.Order` of subject `x` is the type of no claim \
             in force of the spec; the spec uses term `Order` as `shop.Order`"
        ]
    );

    // The base uses the term under a bound subject only.
    let spec = format!(
        "{}{}",
        order_header(),
        order_claim(
            "claim_a",
            "proposed",
            "subject cart : shop.Order",
            "max_items",
            5
        )
    );
    let run = fixture(&spec, &order_fragment("billing.Order")).propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(warning_lines(&run.stderr), [NEW_TYPE_WARNING]);

    // An enum name under a new prefix stays a known type; a type that names
    // no declaration keeps the text it had.
    let spec = format!(
        "{}enum Color = red, blue\n{}{}",
        order_base(),
        claim(
            "policy",
            "tint",
            "P1",
            &["forall c : shop.Color", "must c.contrast >= 3"]
        ),
        claim(
            "policy",
            "crate_size",
            "P1",
            &["forall c : shop.Crate", "must c.contrast >= 3"]
        ),
    );
    let fragment = format!(
        "{}{}",
        claim(
            "policy",
            "tint_b",
            "P1",
            &["forall c : billing.Color", "must c.contrast >= 4"]
        ),
        claim(
            "policy",
            "crate_b",
            "P1",
            &["forall c : billing.Crate", "must c.contrast >= 4"]
        ),
    );
    let run = fixture(&spec, &fragment).propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_tint_b kind=unknown_attribute \
             name=billing.Color.contrast: attribute `billing.Color.contrast` is used by no \
             claim of the spec",
            "raki propose: name warning: claim=claim_crate_b kind=unknown_entity \
             name=billing.Crate: forall type `billing.Crate` is the forall type of no claim \
             of the spec",
            "raki propose: name warning: claim=claim_crate_b kind=unknown_attribute \
             name=billing.Crate.contrast: attribute `billing.Crate.contrast` is used by no \
             claim of the spec",
        ]
    );
}

// ---------------------------------------------------------------------------
// Declared-term cases pinned after the review of the name check
// ---------------------------------------------------------------------------

/// A declared term without an `attr` line: an attribute under it gives the
/// warning that ends in `declared: (none)`, and the JSON object has
/// `declared_attributes` as an empty array.
#[test]
fn term_without_an_attr_line_gives_declared_none() {
    let spec = format!("{FLOW}\nterm Token owner sam \"A secret sent once.\"\n");
    let fragment = accounts_claim(
        "token_ttl",
        &["forall t : accounts.Token", "must t.ttl_minutes <= 5"],
    );
    let fx = fixture(&spec, &fragment);
    let run = fx.propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_token_ttl kind=unknown_attribute \
             name=accounts.Token.ttl_minutes: attribute \"ttl_minutes\" is not declared on \
             term \"Token\"; declared: (none)"
        ]
    );
    let json = fx.propose(&["--format", "json"]);
    assert_eq!(json.code, Some(0), "stderr: {}", json.stderr);
    assert!(
        json.stdout.contains(
            "\"name_warnings\":[{\"claim\":\"claim_token_ttl\",\"kind\":\"unknown_attribute\",\
             \"name\":\"accounts.Token.ttl_minutes\",\"message\":\"attribute \
             \\\"ttl_minutes\\\" is not declared on term \\\"Token\\\"; declared: (none)\",\
             \"term\":\"Token\",\"declared_attributes\":[]}]"
        ),
        "stdout: {}",
        json.stdout
    );
    assert_eq!(fx.propose(&["--strict-names"]).code, Some(1));
}

/// A `forall` type without a module names the declared term or enum of that
/// name: a declared attribute gives no warning, an undeclared one gives the
/// warning of the term, and the bare name of a declared enum is a known
/// type.
#[test]
fn bare_forall_type_names_the_declared_term_or_enum() {
    let spec = format!(
        "{}term Button owner al \"A thing to press.\"\n  attr color : Color\n\
         enum Color = red, blue\n",
        base()
    );
    let declared = claim(
        "policy",
        "wish",
        "P1",
        &["forall b : Button", "must b.color == red"],
    );
    let fx = fixture(&spec, &declared);
    for extra in [&[][..], &["--strict-names"][..]] {
        let run = fx.propose(extra);
        assert_eq!(run.code, Some(0), "{extra:?}: {}", run.stderr);
        assert!(run.stderr.is_empty(), "stderr: {}", run.stderr);
    }

    let undeclared = claim(
        "policy",
        "wish_b",
        "P1",
        &["forall b : Button", "must b.colour == red"],
    );
    let fx = fixture(&spec, &undeclared);
    let run = fx.propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_wish_b kind=unknown_attribute \
             name=Button.colour: attribute \"colour\" is not declared on term \"Button\"; \
             declared: color"
        ]
    );
    let json = fx.propose(&["--format", "json"]);
    assert!(
        json.stdout
            .contains("\"term\":\"Button\",\"declared_attributes\":[\"color\"]}]"),
        "stdout: {}",
        json.stdout
    );

    // The bare name of a declared enum is a known type; the attribute under
    // it is under no declared term.
    let tint = claim(
        "policy",
        "tint",
        "P1",
        &["forall c : Color", "must c.contrast >= 3"],
    );
    let run = fixture(&spec, &tint).propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(!run.stderr.contains("unknown_entity"), "{}", run.stderr);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_tint kind=unknown_attribute \
             name=Color.contrast: attribute `Color.contrast` is used by no claim of the spec"
        ]
    );
}

/// One warning is given per claim, kind and name: two claims of one
/// candidate that use the same undeclared attribute of one term give two
/// warnings, one per claim, each with the term and what it declares.
#[test]
fn two_claims_with_one_undeclared_attribute_give_one_warning_each() {
    let fragment = format!(
        "{}{}",
        link_hours_fragment(),
        accounts_claim(
            "link_lives_an_hour",
            &[
                "forall l : accounts.ResetLink",
                "must l.valid_hours >= 1",
                "must l.valid_hours <= 24"
            ],
        )
    );
    let fx = fixture(FLOW, &fragment);
    let run = fx.propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            format!("raki propose: {LINK_HOURS_WARNING}"),
            format!(
                "raki propose: {}",
                LINK_HOURS_WARNING.replace("link_lives_a_day", "link_lives_an_hour")
            ),
        ]
    );
    let json = fx.propose(&["--format", "json"]);
    assert_eq!(json.code, Some(0), "stderr: {}", json.stderr);
    assert_eq!(
        json.stdout
            .matches("\"kind\":\"unknown_attribute\"")
            .count(),
        2,
        "stdout: {}",
        json.stdout
    );
    let message = "attribute \\\"valid_hours\\\" is not declared on term \\\"ResetLink\\\"; \
                   declared: valid_minutes";
    for id in ["claim_link_lives_a_day", "claim_link_lives_an_hour"] {
        assert!(
            json.stdout.contains(&format!(
                "{{\"claim\":\"{id}\",\"kind\":\"unknown_attribute\",\
                 \"name\":\"accounts.ResetLink.valid_hours\",\"message\":\"{message}\",\
                 \"term\":\"ResetLink\",\"declared_attributes\":[\"valid_minutes\"]}}"
            )),
            "{id}: {}",
            json.stdout
        );
    }
}

/// The term of a full type is its last segment, also for a type with more
/// than one dot: a base that uses `Order` as `shop.api.Order` is named in
/// the warning of a candidate under `billing.Order`.
#[test]
fn term_under_a_new_full_type_names_a_type_in_use_with_several_dots() {
    let spec = format!(
        "{}{}",
        order_header(),
        order_claim(
            "claim_a",
            "proposed",
            "forall o : shop.api.Order",
            "o.max_items",
            5
        )
    );
    let run = fixture(&spec, &order_fragment("billing.Order")).propose(&["--strict-names"]);
    assert_eq!(run.code, Some(1), "stderr: {}", run.stderr);
    assert_eq!(
        warning_lines(&run.stderr),
        [NEW_TYPE_WARNING.replace("`shop.Order`", "`shop.api.Order`")]
    );
    assert!(run
        .stderr
        .contains("the spec uses term `Order` as `shop.api.Order`\n"));

    // The type with several dots is itself a type in use.
    let run = fixture(&spec, &order_fragment("shop.api.Order")).propose(&[]);
    assert!(warning_lines(&run.stderr).is_empty(), "{}", run.stderr);
    assert_eq!(run.code, Some(1), "the conflict: {}", run.stdout);
}

/// The claims in force are read from the overlay spec too: a term that only
/// a claim of the overlay spec uses is in use under that claim's full type.
#[test]
fn term_under_a_new_full_type_reads_the_claims_of_the_overlay_spec() {
    let overlay = format!(
        "extends \"shop\"\n\n{}",
        order_claim(
            "claim_a",
            "proposed",
            "forall o : shop.Order",
            "o.max_items",
            5
        )
    );
    // The spec declares the term and has no claim on it.
    let spec = format!(
        "{}{}",
        order_header(),
        claim(
            "requirement",
            "cart_limit",
            "P1",
            &["subject shop.cart", "must shop.max_items <= 50"]
        )
    );
    let fx = fixture(&spec, &order_fragment("billing.Order"));
    let overlay = fx._dir.write("overlay.reqspec", &overlay);
    let alone = fx.propose(&["--strict-names"]);
    assert_eq!(alone.code, Some(0), "stderr: {}", alone.stderr);
    assert!(warning_lines(&alone.stderr).is_empty(), "{}", alone.stderr);

    let layered = fx.propose(&["--overlay-spec", &overlay]);
    assert_eq!(layered.code, Some(0), "stderr: {}", layered.stderr);
    assert_eq!(warning_lines(&layered.stderr), [NEW_TYPE_WARNING]);
    let strict = fx.propose(&["--strict-names", "--overlay-spec", &overlay]);
    assert_eq!(strict.code, Some(1), "stderr: {}", strict.stderr);
    assert!(strict.stdout.contains("name_warnings: introduced=0 "));
}

/// A candidate that brings its own `term` is still told when claims in
/// force of the base use that name under another full type: the term and
/// its attribute are declared names, and the block under a new full type
/// gets the `no claim in force` warning. Under the type in use it has none.
#[test]
fn own_term_of_the_candidate_under_a_new_full_type_still_warns() {
    // The base has no `term`; one claim in force is under `shop.Order`.
    let spec = format!(
        "{HEADER}{}",
        order_claim(
            "claim_a",
            "proposed",
            "forall o : shop.Order",
            "o.max_items",
            5
        )
    );
    let term = "term Order owner al \"One purchase.\"\n  attr max_items : Integer\n";
    let fragment = format!("{term}{}", order_fragment("billing.Order"));
    let fx = fixture(&spec, &fragment);
    let run = fx.propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(warning_lines(&run.stderr), [NEW_TYPE_WARNING]);
    assert_eq!(fx.propose(&["--strict-names"]).code, Some(1));

    // The same candidate under the type in use: no name warning.
    let fragment = format!("{term}{}", order_fragment("shop.Order"));
    let run = fixture(&spec, &fragment).propose(&[]);
    assert!(warning_lines(&run.stderr).is_empty(), "{}", run.stderr);
    assert!(
        run.stdout.contains("conflicts: introduced=1 "),
        "{}",
        run.stdout
    );
}

/// The term of a candidate's full type is its last segment too: a
/// candidate under `billing.api.Order`, a new full type with more than one
/// dot, names the term `Order` and gets the `no claim in force` warning.
#[test]
fn term_under_a_new_full_type_with_several_dots_names_the_term() {
    let run = fixture(&order_base(), &order_fragment("billing.api.Order")).propose(&[]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(
        warning_lines(&run.stderr),
        [NEW_TYPE_WARNING.replace("billing.Order", "billing.api.Order")]
    );
}

/// Declared names alone do not pass `--strict-names`. The base declares a
/// term with an `attr` and asserts that attribute by its full id under a
/// subject only. A candidate that uses only the declared attribute gets
/// `no_subject` in a block with no `subject` and no `forall`, and
/// `not_under_subject` under another subject of the base; with the flag
/// each run has the status `name_warnings` and exits 1.
#[test]
fn declared_attribute_still_gets_the_subject_warnings_and_fails_strict_names() {
    let spec = format!(
        "{HEADER}term Order owner al \"One purchase.\"\n  attr max_items : Integer\n{}{}",
        claim(
            "requirement",
            "cart_limit",
            "P1",
            &["subject shop.cart", "must shop.Order.max_items <= 50"]
        ),
        claim(
            "requirement",
            "badge_color",
            "P1",
            &["subject shop.badge", "must shop.badge_color == green"]
        ),
    );
    let cases = [
        (
            &["must shop.Order.max_items >= 1"][..],
            "raki propose: name warning: claim=claim_floor kind=no_subject \
             name=shop.Order.max_items: the claim has neither `subject` nor `forall`: \
             attribute `shop.Order.max_items` is compared with claims under every subject \
             (the spec uses it under: shop.cart)",
        ),
        (
            &["subject shop.badge", "must shop.Order.max_items >= 1"][..],
            "raki propose: name warning: claim=claim_floor kind=not_under_subject \
             name=shop.Order.max_items: attribute `shop.Order.max_items` is not used under \
             subject `shop.badge`; the spec uses it under: shop.cart",
        ),
    ];
    for (body, expected) in cases {
        let fx = fixture(&spec, &claim("requirement", "floor", "P1", body));
        let run = fx.propose(&[]);
        assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
        assert_eq!(warning_lines(&run.stderr), [expected]);
        let strict = fx.propose(&["--strict-names"]);
        assert_eq!(strict.code, Some(1), "stderr: {}", strict.stderr);
        assert_eq!(warning_lines(&strict.stderr), [expected]);
        assert!(
            strict.stdout.contains("name_warnings: introduced=0 "),
            "{}",
            strict.stdout
        );
        let json = fx.propose(&["--strict-names", "--format", "json"]);
        assert_eq!(json.code, Some(1), "stderr: {}", json.stderr);
        assert!(
            json.stdout.contains("\"status\":\"name_warnings\""),
            "{}",
            json.stdout
        );
    }
}

/// `raki help propose` lists `--strict-names`.
#[test]
fn help_lists_strict_names() {
    let run = raki(&["help", "propose"]);
    assert_eq!(run.code, Some(0));
    assert!(run.stdout.contains("[--strict-names]"));
    assert!(run.stdout.contains("name_warnings"));
}

// ---------------------------------------------------------------------------
// A line without a property: `pre` and `always`
// ---------------------------------------------------------------------------

/// `docs/examples/checkout.reqspec` of this repository: a spec with claims,
/// one of which (under the subject `conflict.lifecycle`) has an `always` line.
fn checkout_spec() -> String {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/examples/checkout.reqspec")
        .canonicalize()
        .expect("docs/examples/checkout.reqspec")
        .to_str()
        .expect("utf-8 path")
        .to_owned()
}

/// A fragment claim `zz` in the words of the checkout example.
fn checkout_fragment(body: &[&str]) -> String {
    let mut text =
        String::from("requirement zz\n owner alice\n priority P1\n source product_note\n{\n");
    for line in body {
        text.push_str(&format!(" {line}\n"));
    }
    text.push_str("}\n");
    text
}

/// `claim_propose_name_check_skips_lines_without_property`: a `pre` or an
/// `always` line has no property, so it gives no name warning, whether a
/// claim of the spec has such a line (`always`) or none has (`pre`). Under a
/// bound subject and under `forall` the run passes with `--strict-names`.
#[test]
fn a_pre_or_always_line_gives_no_name_warning_with_strict_names() {
    let spec = checkout_spec();
    let dir = TempDir::new();
    for head in [
        "subject u.x : design_ui.Button",
        "forall b : design_ui.Button",
    ] {
        for line in ["pre loaded(b)", "always shown(b)"] {
            let fragment = dir.write("c.reqspec", &checkout_fragment(&[head, line]));
            for extra in [&["--strict-names"][..], &[]] {
                let mut args = vec!["propose", spec.as_str(), "--claims", fragment.as_str()];
                args.extend_from_slice(extra);
                let run = raki(&args);
                assert_eq!(
                    run.code,
                    Some(0),
                    "{head} / {line}: {} {}",
                    run.stdout,
                    run.stderr
                );
                assert!(
                    !run.stderr.contains("name warning"),
                    "{head} / {line}: {}",
                    run.stderr
                );
                assert!(run.stdout.contains("ok: introduced=0 "), "{}", run.stdout);
            }
        }
    }
}

/// A `pre` line hides no other name: an unknown attribute beside it is the
/// one name warning, and `--strict-names` exits 1 on it.
#[test]
fn a_pre_line_beside_an_unknown_attribute_leaves_that_warning() {
    let spec = checkout_spec();
    let dir = TempDir::new();
    let fragment = dir.write(
        "c.reqspec",
        &checkout_fragment(&[
            "subject u.x : design_ui.Button",
            "pre loaded(b)",
            "must nosuch == 1",
        ]),
    );
    let run = raki(&["propose", &spec, "--claims", &fragment, "--strict-names"]);
    assert_eq!(run.code, Some(1), "{} {}", run.stdout, run.stderr);
    let lines = warning_lines(&run.stderr);
    assert_eq!(lines.len(), 1, "{}", run.stderr);
    assert!(
        lines[0].contains("kind=unknown_attribute name=design_ui.Button.nosuch:"),
        "{}",
        lines[0]
    );
    let default = raki(&["propose", &spec, "--claims", &fragment]);
    assert_eq!(default.code, Some(0), "{}", default.stderr);
    assert_eq!(warning_lines(&default.stderr), lines);
}

/// A property named `always` on a `must` line is an attribute. The `always`
/// line that checkout.reqspec has under the same subject is not on the names
/// list, so `--strict-names` exits 1 on the unknown attribute.
#[test]
fn a_must_line_named_always_is_unknown_beside_an_always_line_of_the_spec() {
    let spec = checkout_spec();
    let dir = TempDir::new();
    let fragment = dir.write(
        "c.reqspec",
        &checkout_fragment(&["subject conflict.lifecycle", "must always == 1"]),
    );
    let run = raki(&["propose", &spec, "--claims", &fragment, "--strict-names"]);
    assert_eq!(run.code, Some(1), "{} {}", run.stdout, run.stderr);
    let lines = warning_lines(&run.stderr);
    assert_eq!(lines.len(), 1, "{}", run.stderr);
    assert!(
        lines[0].contains("kind=unknown_attribute name=always:"),
        "{}",
        lines[0]
    );
}

/// `claim_show_names_omits_lines_without_property`: checkout.reqspec has an
/// `always` line and no `pre` line, and its names list has no attribute for
/// either word. The subject of the claim with the `always` line is listed.
#[test]
fn show_names_lists_no_attribute_for_a_pre_or_an_always_line() {
    let spec = checkout_spec();
    let run = raki(&["show", &spec, "--names"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(
        run.stdout
            .lines()
            .any(|line| line == "subject conflict.lifecycle"),
        "{}",
        run.stdout
    );
    for line in run.stdout.lines() {
        assert!(
            !line.starts_with("attribute always") && !line.starts_with("attribute pre"),
            "{line}"
        );
    }
}
