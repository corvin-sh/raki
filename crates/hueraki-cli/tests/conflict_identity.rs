//! Process tests for conflict identity by full attribute id (issue #78,
//! ADR-0026, `docs/solver.md` section "Attribute identity").
//!
//! Two assertions are compared only when they are about the same attribute.
//! The attribute is the full attribute id (the written property, with a
//! leading `forall` variable replaced by its `forall` type), not the last
//! segment of the property path: `border.color` and `text.color` under one
//! subject do not conflict. The demo conflict of
//! `docs/examples/checkout.reqspec` (`b.color` under
//! `forall b : design_ui.Button` against `design_ui.color` under a subject)
//! stays.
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
            "raki-conflict-identity-{}-{}",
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

const HEADER: &str = "module shop\n\
     person al {\n  email = \"al@example.com\"\n}\n\
     priority P0 = 0\n\
     priority P1 = 1\n\
     source pol = markdown(\"docs/policy.md\") lines 2..3\n";

/// One accepted-by-default requirement `claim_<name>` whose block is `body`
/// (lines indented by the caller).
fn requirement(name: &str, body: &str) -> String {
    format!("requirement {name}\n  owner al\n  priority P1\n  source pol\n{{\n{body}}}\n")
}

/// One requirement under `subject checkout.primary_cta` with one line.
fn cta(name: &str, line: &str) -> String {
    requirement(name, &format!("  subject checkout.primary_cta\n  {line}\n"))
}

/// One policy-like block: `forall <binding>` and one line.
fn forall(name: &str, binding: &str, line: &str) -> String {
    requirement(name, &format!("  forall {binding}\n  {line}\n"))
}

fn raki(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .output()
        .expect("run raki")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// `raki conflicts <spec>` on `text`: exit code and stdout.
fn conflicts(text: &str) -> (Option<i32>, String) {
    let dir = TempDir::new();
    let spec = dir.write("spec.reqspec", text);
    let out = raki(&["conflicts", &spec]);
    (out.status.code(), stdout(&out))
}

/// `raki propose <spec> --claims <fragment>`: exit code and stdout.
fn propose(spec_text: &str, fragment_text: &str) -> (Option<i32>, String) {
    let dir = TempDir::new();
    let spec = dir.write("spec.reqspec", spec_text);
    let fragment = dir.write("change.frag", fragment_text);
    let out = raki(&["propose", &spec, "--claims", &fragment]);
    (out.status.code(), stdout(&out))
}

fn checkout_example() -> String {
    concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/examples/checkout.reqspec"
    )
    .to_owned()
}

/// Shared-glossary case F05: a fragment about the border colour of the CTA
/// does not clash with the spec's claim about its text colour.
#[test]
fn propose_of_another_attribute_with_the_same_last_segment_is_clean() {
    let spec = format!(
        "{HEADER}{}",
        cta("cta_text_color", "must text.color == white")
    );
    let fragment = cta("cta_border_color", "must border.color == blue");
    let (code, out) = propose(&spec, &fragment);
    assert_eq!(code, Some(0), "{out}");
    assert!(
        out.contains("ok: introduced=0 resolved=0 escalated=0 existing=0"),
        "{out}"
    );
    assert!(!out.contains("conflict_"), "{out}");
}

/// The same fragment against a claim about the same attribute is a conflict.
#[test]
fn propose_of_the_same_attribute_with_another_value_is_a_conflict() {
    let spec = format!(
        "{HEADER}{}",
        cta("cta_border_white", "must border.color == white")
    );
    let fragment = cta("cta_border_color", "must border.color == blue");
    let (code, out) = propose(&spec, &fragment);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("introduced=1"), "{out}");
    assert!(out.contains("conflict_equality_"), "{out}");
}

/// `retention.days` and `erasure.days` under one subject: no conflict.
#[test]
fn retention_and_erasure_days_under_one_subject_do_not_conflict() {
    let spec = format!(
        "{HEADER}{}{}",
        cta("keep", "must retention.days == 30"),
        cta("erase", "must erasure.days == 7")
    );
    let (code, out) = conflicts(&spec);
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(out, "no conflicts\n");
}

/// Two `forall` blocks conflict on `v.attr` only when the types are the same.
#[test]
fn forall_blocks_conflict_only_with_the_same_type() {
    let two_types = format!(
        "{HEADER}{}{}",
        forall("a_on", "a : x.A", "must a.state == on"),
        forall("b_off", "b : x.B", "must b.state == off")
    );
    let (code, out) = conflicts(&two_types);
    assert_eq!(code, Some(0), "{out}");

    let one_type = format!(
        "{HEADER}{}{}",
        forall("a_on", "a : x.A", "must a.state == on"),
        forall("b_off", "b : x.A", "must b.state == off")
    );
    let (code, out) = conflicts(&one_type);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.starts_with("status=Unsat conflicts=1\n"), "{out}");
}

/// The demo conflict of the checkout example is unchanged: one
/// `hard_contradiction` between the brand policy and the product requirement.
#[test]
fn checkout_example_keeps_its_one_conflict() {
    let out = raki(&["conflicts", &checkout_example()]);
    let text = stdout(&out);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.starts_with("status=Unsat conflicts=1\n"), "{text}");
    assert_eq!(text.matches("conflict=").count(), 1, "{text}");
    assert!(
        text.contains(
            "conflict=conflict_equality_532b7ebf1d34e6bb kind=hard_contradiction \
             owners=alice@example.com,bruna@example.com \
             assertions=claim_brand_primary_cta_color::assertion_line_32,\
             claim_checkout_red_center_cta::assertion_line_41 "
        ),
        "{text}"
    );
}
