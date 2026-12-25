//! Process tests for the name check of `raki propose` and `--strict-names`
//! (issue #150, ADR-0027, `docs/reference/cli.md`, "Name check of
//! `propose`"; `claim_propose_warns_on_unreachable_fragment_name`,
//! `claim_strict_names_fails_on_name_warning`).
//!
//! The solver compares two assertions only when they are the same attribute
//! under overlapping subjects. A fragment written in names the spec does not
//! use is compared with nothing, and `propose` answered `ok`. It now warns
//! on such a name, on stderr and in `diagnostics`, without changing stdout
//! or the exit code; `--strict-names` makes the warning a failing status.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! on specs it writes to a temp directory of its own. The JSON envelope is
//! compact and its key order is fixed, so the checks are plain substring
//! checks: no external test crates.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::{Command, Stdio};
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
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .env_remove("RAKI_OVERLAY_SPEC")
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
// Declared terms (ADR-0036)
// ---------------------------------------------------------------------------

const ORDER_TERM: &str = "term Order owner al \"A request to buy one cart.\"\n  \
                          attr state : String\n  attr shipping.country : String\n";

fn order_claim(name: &str, assertion: &str) -> String {
    claim(
        "requirement",
        name,
        "P1",
        &["forall o : shop.Order", assertion],
    )
}

/// `claim_declared_term_is_a_known_name`: a term of the spec, of the
/// candidate or of the overlay spec makes the matching `forall` type and its
/// `attr` names known. Without the term the same candidate warns twice.
#[test]
fn claim_declared_term_is_a_known_name() {
    let rule = order_claim("order_state", "must o.state == paid");
    let nested = order_claim("order_country", "must o.shipping.country == de");
    let undeclared = fixture(&base(), &rule).propose(&["--strict-names"]);
    assert_eq!(undeclared.code, Some(1));
    assert_eq!(warning_lines(&undeclared.stderr).len(), 2);

    let with_term = format!("{}{ORDER_TERM}", base());
    for (spec, fragment) in [
        (with_term.clone(), rule.clone()),
        (with_term, nested),
        (base(), format!("{ORDER_TERM}{rule}")),
        (base(), format!("{rule}{ORDER_TERM}")),
    ] {
        let run = fixture(&spec, &fragment).propose(&["--strict-names"]);
        assert_eq!(run.code, Some(0), "{fragment}: {}", run.stderr);
        assert!(run.stdout.ends_with(OK_LINE), "stdout: {}", run.stdout);
        assert!(run.stderr.is_empty(), "stderr: {}", run.stderr);
    }

    let fx = fixture(&base(), &rule);
    let overlay = fx._dir.write(
        "overlay.reqspec",
        &format!("extends \"shop\"\n{ORDER_TERM}"),
    );
    let layered = fx.propose(&["--strict-names", "--overlay-spec", &overlay]);
    assert_eq!(layered.code, Some(0), "stderr: {}", layered.stderr);
}

/// `claim_undeclared_attribute_of_a_term_is_reported`: the term makes only
/// its own attributes known, whole names only. An attribute that a claim of
/// the spec uses stays known, and a term makes no `subject` known.
#[test]
fn claim_undeclared_attribute_of_a_term_is_reported() {
    let spec = format!(
        "{}{ORDER_TERM}{}",
        base(),
        order_claim("order_total", "must o.total_cents >= 1")
    );
    for (assertion, name) in [
        ("must o.stat == paid", "shop.Order.stat"),
        ("must o.shipping == fast", "shop.Order.shipping"),
        ("must o.state.code == paid", "shop.Order.state.code"),
    ] {
        let fx = fixture(&spec, &order_claim("order_new", assertion));
        let run = fx.propose(&["--strict-names"]);
        assert_eq!(run.code, Some(1), "{assertion}");
        assert_eq!(
            warning_lines(&run.stderr),
            [format!(
                "raki propose: name warning: claim=claim_order_new kind=unknown_attribute \
                 name={name}: attribute `{name}` is used by no claim of the spec and is not \
                 declared by term `Order`"
            )]
        );
    }
    let used = fixture(
        &spec,
        &order_claim("order_cap", "must o.total_cents <= 900"),
    );
    assert_eq!(used.propose(&["--strict-names"]).code, Some(0));

    let by_subject = claim(
        "requirement",
        "order_subject",
        "P1",
        &["subject shop.Order", "must shop.max_items <= 50"],
    );
    let run = fixture(&spec, &by_subject).propose(&["--strict-names"]);
    assert_eq!(run.code, Some(1));
    assert!(
        run.stderr.contains("kind=unknown_entity name=shop.Order:"),
        "stderr: {}",
        run.stderr
    );
}

/// `claim_term_stands_for_the_types_in_use`: when claims in force use the
/// term under a full type, only that type is known through the term, and the
/// warning names it. A claim that is not in force does not count; one that
/// the same proposal retires still does.
#[test]
fn claim_term_stands_for_the_types_in_use() {
    let used = order_claim("order_total", "must o.total_cents >= 1");
    let wrong = order_claim("bill", "must o.state == paid").replace("shop.Order", "billing.Order");
    let spec = format!("{}{ORDER_TERM}{used}", base());
    let run = fixture(&spec, &wrong).propose(&["--strict-names"]);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert_eq!(
        warning_lines(&run.stderr),
        [
            "raki propose: name warning: claim=claim_bill kind=unknown_entity \
             name=billing.Order: forall type `billing.Order` is the forall type of no claim of \
             the spec; the spec uses term `Order` as `shop.Order`",
            "raki propose: name warning: claim=claim_bill kind=unknown_attribute \
             name=billing.Order.state: attribute `billing.Order.state` is used by no claim of \
             the spec",
        ]
    );
    let right = order_claim("bill", "must o.state == paid");
    let run = fixture(&spec, &right).propose(&["--strict-names"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);

    // The proposal that retires the only claim on the type is checked against
    // the type as well; a replacement on the right type passes.
    let retire = ["--strict-names", "--supersede", "claim_order_total"];
    let run = fixture(&spec, &wrong).propose(&retire);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(
        run.stderr
            .contains("the spec uses term `Order` as `shop.Order`"),
        "{}",
        run.stderr
    );
    let run = fixture(&spec, &right).propose(&retire);
    assert_eq!(run.code, Some(0), "{}", run.stderr);

    let gone = spec.replace(&used, &used.replace("status proposed", "status rejected"));
    let run = fixture(&gone, &wrong).propose(&["--strict-names"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
}

/// `claim_show_names_lists_declared_terms`: the terms come last, sorted,
/// with their attributes, in text and in JSON; `--after` reaches them.
#[test]
fn claim_show_names_lists_declared_terms() {
    let spec = format!(
        "{}{ORDER_TERM}term Cart owner al \"What a visitor collects.\"\n",
        base()
    );
    let fx = fixture(&spec, "");
    let before = raki(&["show", &fixture(&base(), "").spec, "--names"]);
    let text = raki(&["show", &fx.spec, "--names"]);
    assert_eq!(text.code, Some(0), "stderr: {}", text.stderr);
    assert_eq!(
        text.stdout,
        format!(
            "{}term Cart\nterm Order attributes=state,shipping.country\n",
            before.stdout
        )
    );
    let after = before.stdout.lines().count().to_string();
    let json = raki(&[
        "show", &fx.spec, "--names", "--after", &after, "--format", "json",
    ]);
    assert!(
        json.stdout.contains(
            "\"items\":[{\"kind\":\"term\",\"name\":\"Cart\",\"attributes\":[]},\
             {\"kind\":\"term\",\"name\":\"Order\",\
             \"attributes\":[\"state\",\"shipping.country\"]}]"
        ),
        "stdout: {}",
        json.stdout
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

/// `raki help propose` lists `--strict-names`.
#[test]
fn help_lists_strict_names() {
    let run = raki(&["help", "propose"]);
    assert_eq!(run.code, Some(0));
    assert!(run.stdout.contains("[--strict-names]"));
    assert!(run.stdout.contains("name_warnings"));
}
