//! Process tests for the `may` modality in the solver commands (issue #215,
//! ADR-0028, `docs/solver.md` section "Modality").
//!
//! A `may` assertion is a permission. It is compared against `must` and
//! `must_not` assertions on the same attribute, and such a conflict is a
//! `hard_contradiction`. A `may` against a `may` or a `should` is never a
//! conflict.
//!
//! The three fragments are the repro files of the issue, copied here with
//! their base specs: `blindA/R5.frag` and `blindB/R5.frag` of the dev-loop
//! research ("primary buttons may be blue" against the brand colour rule)
//! and `F02_may_vs_must.frag` of the shared-glossary research. Before
//! ADR-0028 `raki propose` reported no conflict for each of them.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`).
//! No external test crates.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A new empty directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-may-modality-{}-{}",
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

/// Base spec of the dev-loop case: module `checkout` with owner alice.
const DEV_LOOP_BASE: &str = r#"module checkout

person alice {
  email = "alice@example.com"
  display_name = "Alice Product"
  team = "product.checkout"
}

person bruna {
  email = "bruna@example.com"
  display_name = "Bruna Brand"
  team = "brand"
}

priority P0 = 0
priority P1 = 1
priority P2 = 2
priority P3 = 3

source brandbook = pdf("brandbook-2026.pdf") page 14
source product_note = markdown("docs/checkout.md") lines 42..49
source openapi_spec = openapi("openapi.yaml")
source lineage_note = markdown("docs/data-marts.md") lines 11..18

policy brand_primary_cta_color
  owner bruna
  priority P0
  source brandbook
{
  forall b : design_ui.Button
  where b.role == primary and b.surface == web
  must b.color == design_ui.Color.brand_green_600
}

requirement checkout_red_center_cta
  owner alice
  priority P1
  source product_note
{
  subject checkout.primary_cta
  must design_ui.color == design_ui.Color.brand_green_600
  must design_ui.position == design_ui.Position.center
}

api requirement checkout_api_contract
  owner alice
  priority P1
  source openapi_spec
{
  subject api.POST("/checkout")
  must api.POST("/checkout").request.required contains "cart_id"
  must api.POST("/checkout").response[201].schema == CheckoutSession
}

lineage requirement current_claims_owner_lineage
  owner alice
  priority P2
  source lineage_note
{
  subject mart.current_claims.owner_email
  must lineage.column("mart.current_claims.owner_email") derives_from lineage.column("attr_Person_email.value")
}

code_contract requirement solver_unknown_not_success
  owner alice
  priority P0
  source product_note
{
  subject hueraki_solver.SolverResult
  post result.status != SolverStatus.Unknown
}

temporal requirement conflict_has_owner_route
  owner alice
  priority P0
  source product_note
{
  subject conflict.lifecycle
  always open_conflict implies inbox_contains(decision_required_from)
}
"#;

/// Fragment R5, first blind wording: a bare `may` permission on a colour.
const BLIND_A_R5: &str = r#"requirement req_r5
  owner alice
  priority P1
  source product_note
{
  subject website.primary_button
  may design_ui.color == design_ui.Color.blue_600
}
"#;

/// Fragment R5, second blind wording: the same permission
/// under a `where` guard.
const BLIND_B_R5: &str = r#"requirement req_r5
  owner alice
  priority P1
  source product_note
{
  subject design_ui.Button
  where design_ui.role == design_ui.Role.primary
  may design_ui.color == design_ui.Color.blue_600
}
"#;

/// Base spec of the shared-glossary case: module `shop` with `must` rules.
const SHOP_BASE: &str = r#"module shop

person alice {
  email = "alice@example.com"
  team = "product.checkout"
}
person omar {
  email = "omar@example.com"
  team = "ops.fulfilment"
}

priority P0 = 0
priority P1 = 1
priority P2 = 2

source note = markdown("docs/checkout.md") lines 1..5

requirement order_paid_before_ship
  owner alice
  priority P0
  source note
{
  subject order
  must order.state_after_pay == paid
}

requirement no_cancel_after_ship
  owner omar
  priority P0
  source note
{
  subject order
  must order.cancel_after_ship == false
}

requirement session_timeout_minutes
  owner alice
  priority P1
  source note
{
  subject checkout.session
  must checkout.session.timeout <= 30
}

requirement cta_text_color
  owner alice
  priority P2
  source note
{
  subject checkout.primary_cta
  must text.color == white
}

requirement transition_paid_to_shipped
  owner omar
  priority P0
  source note
{
  subject order
  must transition.paid_to_shipped.allowed == true
  must transition.paid_to_shipped.guard == payment_captured
}
"#;

/// Fragment F02: a `may` permission set against a `must` of the base spec.
const F02_MAY_VS_MUST: &str = r#"requirement req_F02_may_vs_must
  owner alice
  priority P1
  source note
{
  subject order
  may order.cancel_after_ship == true
}
"#;

fn raki(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .output()
        .expect("run raki")
}

/// Run `raki propose <base> --claims <fragment>` in text format; exit
/// code and stdout.
fn propose(base: &str, fragment: &str) -> (Option<i32>, String) {
    let dir = TempDir::new();
    let spec = dir.write("base.reqspec", base);
    let frag = dir.write("change.frag", fragment);
    let output = raki(&["propose", &spec, "--claims", &frag]);
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

/// Same, with `--format json`.
fn propose_json(base: &str, fragment: &str) -> (Option<i32>, String) {
    let dir = TempDir::new();
    let spec = dir.write("base.reqspec", base);
    let frag = dir.write("change.frag", fragment);
    let output = raki(&["propose", &spec, "--claims", &frag, "--format", "json"]);
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

/// The `conflict …` lines of a text report.
fn conflict_lines(out: &str) -> Vec<&str> {
    out.lines()
        .filter(|line| line.starts_with("conflict "))
        .collect()
}

/// Exit 1 and one `hard_contradiction` conflict line of `fragment_claim`
/// against `other_claim`.
fn assert_one_hard_conflict(base: &str, fragment: &str, fragment_claim: &str, other_claim: &str) {
    let (code, out) = propose(base, fragment);
    assert_eq!(code, Some(1), "{out}");
    let lines = conflict_lines(&out);
    assert_eq!(lines.len(), 1, "{out}");
    let line = lines[0];
    assert!(line.contains("[hard_contradiction]"), "{line}");
    assert!(line.starts_with("conflict conflict_equality_"), "{line}");
    assert!(
        line.contains(&format!("proposed={fragment_claim} ")),
        "{line}"
    );
    assert!(line.contains(&format!("others={other_claim}(")), "{line}");
    assert!(out.contains("conflicts: introduced=1 "), "{out}");
}

#[test]
fn blind_a_r5_may_be_blue_conflicts_with_the_brand_colour_rule() {
    assert_one_hard_conflict(
        DEV_LOOP_BASE,
        BLIND_A_R5,
        "claim_req_r5",
        "claim_brand_primary_cta_color",
    );
    // The brand rule is P0 and the fragment P1: resolved for the rule, as a
    // `must` twin of the fragment would be.
    let (_, out) = propose(DEV_LOOP_BASE, BLIND_A_R5);
    assert!(
        out.contains("RESOLVED winner=claim_brand_primary_cta_color losers=claim_req_r5"),
        "{out}"
    );
}

#[test]
fn blind_b_r5_with_a_where_guard_conflicts_with_the_brand_colour_rule() {
    assert_one_hard_conflict(
        DEV_LOOP_BASE,
        BLIND_B_R5,
        "claim_req_r5",
        "claim_brand_primary_cta_color",
    );
}

#[test]
fn f02_may_cancel_after_ship_conflicts_with_no_cancel_after_ship() {
    assert_one_hard_conflict(
        SHOP_BASE,
        F02_MAY_VS_MUST,
        "claim_req_F02_may_vs_must",
        "claim_no_cancel_after_ship",
    );
    let (code, out) = propose_json(SHOP_BASE, F02_MAY_VS_MUST);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("\"status\":\"conflicts\""), "{out}");
    assert!(out.contains("\"kind\":\"hard_contradiction\""), "{out}");
    assert!(
        out.contains("requires order.cancel_after_ship Equals false, while")
            && out.contains("permits order.cancel_after_ship Equals true"),
        "{out}"
    );
}

/// The `may` fragment gives the conflict its `must` twin gives: same id,
/// same kind, same winner.
#[test]
fn may_fragment_reports_the_conflict_of_its_must_twin() {
    for (base, fragment) in [
        (DEV_LOOP_BASE, BLIND_A_R5),
        (DEV_LOOP_BASE, BLIND_B_R5),
        (SHOP_BASE, F02_MAY_VS_MUST),
    ] {
        let twin = fragment.replace("  may ", "  must ");
        assert_ne!(twin, fragment);
        let (may_code, may_out) = propose(base, fragment);
        let (must_code, must_out) = propose(base, &twin);
        assert_eq!(may_code, must_code);
        assert_eq!(conflict_lines(&may_out), conflict_lines(&must_out));
    }
}

/// A `may` claim of the base against a `may` (or `should`) fragment on the
/// same attribute with another value: no conflict is introduced and the
/// exit code is the one of the base with a fragment that touches nothing.
#[test]
fn may_against_may_or_should_introduces_no_conflict() {
    let shop_with_may = format!(
        "{SHOP_BASE}\nrequirement gift_wrap_allowed\n  owner alice\n  priority P1\n  \
         source note\n{{\n  subject order\n  may order.gift_wrap == true\n}}\n"
    );
    let dev_loop_with_may = format!(
        "{DEV_LOOP_BASE}\nrequirement secondary_cta_may_be_round\n  owner alice\n  priority P1\n  \
         source product_note\n{{\n  subject checkout.secondary_cta\n  \
         may design_ui.corner == design_ui.Corner.round\n}}\n"
    );
    let fragment = |subject: &str, line: &str| {
        format!(
            "requirement req_weak\n  owner alice\n  priority P1\n  source {}\n{{\n  \
             subject {subject}\n  {line}\n}}\n",
            if subject == "order" {
                "note"
            } else {
                "product_note"
            }
        )
    };
    // The shop base is Sat: exit 0. The dev-loop base is Unknown because of
    // its `derives_from` and `always` lines: exit 1, with or without `may`.
    for (base, subject, attribute, value, want_code, want_status) in [
        (
            &shop_with_may,
            "order",
            "order.gift_wrap",
            "false",
            Some(0),
            "ok: ",
        ),
        (
            &dev_loop_with_may,
            "checkout.secondary_cta",
            "design_ui.corner",
            "design_ui.Corner.square",
            Some(1),
            "unknown: ",
        ),
    ] {
        for modality in ["may", "should"] {
            let frag = fragment(subject, &format!("{modality} {attribute} == {value}"));
            let (code, out) = propose(base, &frag);
            assert_eq!(code, want_code, "{modality}\n{out}");
            assert!(conflict_lines(&out).is_empty(), "{modality}\n{out}");
            assert!(
                out.contains(&format!("{want_status}introduced=0 ")),
                "{modality}\n{out}"
            );
            // The control: an untouched attribute gives the same exit code.
            let control = fragment(
                subject,
                &format!("{modality} {attribute}_control == {value}"),
            );
            assert_eq!(propose(base, &control).0, want_code, "{modality}");
        }
        // The `must` twin of the fragment is a conflict with the `may`
        // claim of the base, so the pair above is compared at all.
        let frag = fragment(subject, &format!("must {attribute} == {value}"));
        let (code, out) = propose(base, &frag);
        assert_eq!(code, Some(1), "{out}");
        assert!(out.contains("[hard_contradiction]"), "{out}");
    }
}
