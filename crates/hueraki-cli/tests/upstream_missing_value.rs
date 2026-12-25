//! Integration tests for the --upstream missing-value guard (hardening polish,
//! conf-68 finding from the W7-FIX red-team pass).
//!
//! Both sites that parse `--upstream` (`lineage_invariant` and
//! `check_closure_impl`) must reject a trailing `--upstream` with no following
//! value: exit 2, message to stderr, nothing to stdout. The sibling `--format`
//! arm in `check_closure_impl` already had this guard; these tests pin
//! equivalent behavior for `--upstream` at both call sites.
//!
//! `check_closure_impl` is also covered by an inline `#[test]` (it returns
//! `i32` and can be called without process spawn). `lineage_invariant` calls
//! `std::process::exit(2)` so must be exercised here via process spawn.
//!
//! Same style as `tests/extract_version.rs` (design decision D3).

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::process::Command;

fn raki() -> Command {
    raki_env::command()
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

// ---------------------------------------------------------------------------
// Site 1: `raki lineage` — lineage_invariant(), which calls exit(2) directly.
// ---------------------------------------------------------------------------

#[test]
fn lineage_upstream_trailing_no_value_exits_2() {
    // `--upstream` is the last arg: no following value. Must exit 2 with a
    // clear stderr message. Must NOT silently fall through to workspace
    // confinement (the pre-fix bug: silently broader confinement).
    let r = run(&["lineage", "--invariant", "some-id", "--upstream"]);
    assert_eq!(
        r.code, 2,
        "raki lineage: --upstream with no following value must exit 2; got {}. stderr: {}",
        r.code, r.stderr
    );
    assert!(
        r.stderr.contains("--upstream requires a path"),
        "stderr must say '--upstream requires a path'; got: {:?}",
        r.stderr
    );
    assert!(
        r.stdout.is_empty(),
        "stdout must be empty on usage error; got: {:?}",
        r.stdout
    );
}

// ---------------------------------------------------------------------------
// Site 2: `raki check --coverage` — check_closure_impl(), which returns 2.
// Process-spawn version complements the inline #[test] in main.rs.
// ---------------------------------------------------------------------------

#[test]
fn check_closure_upstream_trailing_no_value_exits_2() {
    // `--upstream` is the last arg: no following value. Must exit 2 with a
    // clear stderr message. `--coverage` is needed to reach the upstream-flag
    // parse path (without it we hit the missing-closure-flag error first).
    let r = run(&["check", "--coverage", "--upstream"]);
    assert_eq!(
        r.code, 2,
        "raki check: --upstream with no following value must exit 2; got {}. stderr: {}",
        r.code, r.stderr
    );
    assert!(
        r.stderr.contains("--upstream requires a path"),
        "stderr must say '--upstream requires a path'; got: {:?}",
        r.stderr
    );
    assert!(
        r.stdout.is_empty(),
        "stdout must be empty on usage error; got: {:?}",
        r.stdout
    );
}
