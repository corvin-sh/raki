//! Integration tests for the DEFER-TELEO-10 keystone: the teleo CLI surface
//! (`rank`) driven from REAL `.reqspec` files rather than the `--fixture`
//! line format. These complement (do not replace) `tests/rank_axes.rs`,
//! which pins the `--fixture` contract.
//!
//! Same precedent + style as the sibling test files: zero external test crates,
//! the compiled `raki` binary via `env!("CARGO_BIN_EXE_raki")`, fixtures via
//! `env!("CARGO_MANIFEST_DIR")` so the tests are cwd-independent.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::path::PathBuf;
use std::process::Command;

fn raki() -> Command {
    raki_env::command()
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str]) -> Run {
    let output = raki().args(args).output().expect("spawn raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

/// The dig-41 constraint wall end-to-end from a REAL reqspec: `rank` partitions
/// Hard/Regulatory claims into a `constraints:` section (never scored) and the
/// Soft claims into a DESC-ranked `optimized:` section. The two sections are
/// physically separate; no weighted desirability can move a Soft claim into the
/// constraint tier.
#[test]
fn rank_reqspec_separates_constraints_from_optimized() {
    let path = fixture("teleo-rank.reqspec");
    let out = run(&["rank", path.to_str().unwrap()]);

    assert_eq!(out.code, 0, "stderr: {}", out.stderr);

    // Both a Hard requirement and a Regulatory claim land in the constraint
    // tier (Hard OR Regulatory), each annotated with hardness/kind.
    assert!(
        out.stdout
            .contains("[constraint] claim_checkout_must_authenticate (hard/requirement)"),
        "expected the Hard requirement as a constraint, got: {}",
        out.stdout
    );
    assert!(
        out.stdout
            .contains("[constraint] claim_pci_card_storage (hard/regulatory)"),
        "expected the Regulatory claim as a constraint, got: {}",
        out.stdout
    );

    // The two soft claims are ranked DESC by weighted desirability: fast_checkout
    // (make) outscores saved_cards (help) through the same conversion->revenue
    // chain. The wall is visible: the `optimized:` header comes AFTER all
    // `[constraint]` lines.
    let opt_idx = out.stdout.find("optimized:").expect("optimized section");
    let con_idx = out
        .stdout
        .find("constraints:")
        .expect("constraints section");
    assert!(
        con_idx < opt_idx,
        "constraints section must precede optimized, got: {}",
        out.stdout
    );
    let optimized = &out.stdout[opt_idx..];
    let r1 = optimized
        .find("claim_fast_checkout")
        .expect("fast_checkout ranked");
    let r2 = optimized
        .find("claim_saved_cards")
        .expect("saved_cards ranked");
    assert!(
        r1 < r2,
        "fast_checkout (make) must outrank saved_cards (help), got: {}",
        out.stdout
    );
    // No constraint claim leaks into the optimized ranking.
    assert!(
        !optimized.contains("claim_pci_card_storage")
            && !optimized.contains("claim_checkout_must_authenticate"),
        "constraint claims must never be scored in optimized, got: {}",
        out.stdout
    );
}
