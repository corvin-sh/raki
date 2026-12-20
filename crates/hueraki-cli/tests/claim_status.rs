//! Process tests for claim status and modality in the solver commands
//! (issue #82, `docs/adr/0005-claim-status-and-modality-in-the-solver.md`).
//!
//! A claim with status `rejected`, `superseded` or `waived` is not solved by
//! `conflicts`, `propose`, `inbox` and `lineage`
//! (issue #88 for the last two); `summary.inactive_claims`
//! names the claims left out and is absent when there are none. A conflict
//! with a `should` side is a `soft_policy_conflict` and still exits 1.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`).
//! The JSON envelope is compact and its key order is fixed, so the checks are
//! plain substring checks: no external test crates.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

const INACTIVE: [&str; 3] = ["rejected", "superseded", "waived"];
const ACTIVE: [&str; 2] = ["proposed", "accepted"];

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A new empty directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-claim-status-{}-{}",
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

/// A spec with the claims `claim_a` (P0, proposed) and `claim_b` (P1, with
/// `status_b`) under the same subject, one assertion line each. Both cite a
/// source, which an `accepted` claim must have.
fn two(line_a: &str, line_b: &str, status_b: &str) -> String {
    format!(
        "module m\n\
         person al {{\n  email = \"al@example.com\"\n}}\n\
         priority P0 = 0\n\
         priority P1 = 1\n\
         source pol = markdown(\"docs/policy.md\") lines 2..3\n\
         requirement a\n  owner al\n  priority P0\n  source pol\n  status proposed\n{{\n  subject s.t\n  {line_a}\n}}\n\
         requirement b\n  owner al\n  priority P1\n  source pol\n  status {status_b}\n{{\n  subject s.t\n  {line_b}\n}}\n"
    )
}

fn raki(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .output()
        .expect("run raki")
}

fn code(output: &Output) -> i32 {
    output.status.code().expect("raki exited with a code")
}

/// The stdout of a run, without the `"spec_hash":"<16 hex>"` field that
/// ends the `summary` of a JSON report (ADR-0012 §4): it changes with every
/// spec text, and the tests here compare the rest of the line.
/// `inactive_claims_come_before_spec_hash` covers the field itself.
fn stdout(output: &Output) -> String {
    let text = String::from_utf8(output.stdout.clone()).expect("utf-8 stdout");
    const KEY: &str = "\"spec_hash\":\"";
    let Some(at) = text.find(KEY) else {
        return text;
    };
    let end = at + KEY.len() + 16 + 1;
    assert_eq!(text.as_bytes().get(end - 1), Some(&b'"'), "{text}");
    let start = if text[..at].ends_with(',') {
        at - 1
    } else {
        at
    };
    format!("{}{}", &text[..start], &text[end..])
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("utf-8 stderr")
}

/// Run `raki <command> <spec> --format json`; return (exit code, stdout).
fn json(command: &str, spec: &str) -> (i32, String) {
    let output = raki(&[command, spec, "--format", "json"]);
    (code(&output), stdout(&output))
}

#[test]
fn active_statuses_still_conflict() {
    let dir = TempDir::new();
    for status in ACTIVE {
        let spec = dir.write("t.reqspec", &two("must x.y == 1", "must x.y == 2", status));

        assert_eq!(code(&raki(&["conflicts", &spec])), 1, "{status}");

        let (exit, out) = json("conflicts", &spec);
        assert_eq!(exit, 1, "{status}");
        assert!(out.contains("\"status\":\"conflicts\""), "{out}");
        assert!(out.contains("\"solver_status\":\"unsat\""), "{out}");
        assert!(out.contains("\"conflicts\":1"), "{out}");
        assert!(!out.contains("inactive_claims"), "{out}");

        // Nothing is said about inactive claims when there are none.
        assert_eq!(stderr(&raki(&["conflicts", &spec])), "", "{status}");
    }
}

#[test]
fn conflicts_skips_each_inactive_status() {
    let dir = TempDir::new();
    for status in INACTIVE {
        let spec = dir.write("t.reqspec", &two("must x.y == 1", "must x.y == 2", status));

        let text = raki(&["conflicts", &spec]);
        assert_eq!(code(&text), 0, "{status}");
        assert_eq!(stdout(&text), "no conflicts\n", "{status}");
        assert!(stderr(&text).contains("claim_b"), "{}", stderr(&text));

        let (exit, out) = json("conflicts", &spec);
        assert_eq!(exit, 0, "{status}");
        assert!(out.contains("\"status\":\"ok\""), "{out}");
        assert!(
            out.contains(
                "\"summary\":{\"solver_status\":\"sat\",\"constraints\":1,\"conflicts\":0,\"unsat_core\":[],\"solver_diagnostics\":[],\"inactive_claims\":[\"claim_b\"]}"
            ),
            "{out}"
        );
        assert!(out.contains("\"items\":[]"), "{out}");
    }
}

/// The base spec holds `claim_a` and `claim_b` (which do not conflict: other
/// property); the fragment adds `claim_c`, which contradicts `claim_b`.
#[test]
fn propose_skips_each_inactive_status() {
    let dir = TempDir::new();
    let fragment = dir.write(
        "c.fragment",
        "requirement c\n  owner al\n  priority P1\n  status proposed\n{\n  subject s.t\n  must x.z == 3\n}\n",
    );

    for status in ACTIVE {
        let spec = dir.write("t.reqspec", &two("must x.y == 1", "must x.z == 2", status));
        let output = raki(&["propose", &spec, "--claims", &fragment, "--format", "json"]);
        assert_eq!(code(&output), 1, "{status}");
        let out = stdout(&output);
        assert!(out.contains("\"status\":\"conflicts\""), "{out}");
        assert!(!out.contains("inactive_claims"), "{out}");
    }

    for status in INACTIVE {
        let spec = dir.write("t.reqspec", &two("must x.y == 1", "must x.z == 2", status));
        let output = raki(&["propose", &spec, "--claims", &fragment, "--format", "json"]);
        assert_eq!(code(&output), 0, "{status}");
        let out = stdout(&output);
        assert!(out.contains("\"status\":\"ok\""), "{out}");
        assert!(out.contains("\"conflicts\":0"), "{out}");
        assert!(
            out.contains("\"existing_conflicts\":0,\"inactive_claims\":[\"claim_b\"]}"),
            "{out}"
        );

        let text = raki(&["propose", &spec, "--claims", &fragment]);
        assert_eq!(code(&text), 0, "{status}");
        assert!(
            stdout(&text).ends_with("ok: introduced=0 resolved=0 escalated=0 existing=0\n"),
            "{}",
            stdout(&text)
        );
        assert!(stderr(&text).contains("claim_b"), "{}", stderr(&text));
    }
}

/// An inactive claim of the fragment itself is left out as well.
#[test]
fn propose_reports_an_inactive_fragment_claim() {
    let dir = TempDir::new();
    let spec = dir.write(
        "t.reqspec",
        &two("must x.y == 1", "must x.z == 2", "accepted"),
    );
    let fragment = dir.write(
        "c.fragment",
        "requirement c\n  owner al\n  priority P1\n  status waived\n{\n  subject s.t\n  must x.z == 3\n}\n",
    );
    let output = raki(&["propose", &spec, "--claims", &fragment, "--format", "json"]);
    assert_eq!(code(&output), 0);
    let out = stdout(&output);
    assert!(out.contains("\"proposed_claims\":[\"claim_c\"]"), "{out}");
    assert!(out.contains("\"inactive_claims\":[\"claim_c\"]"), "{out}");
}

/// `check` is not a solver command: it sees every claim and says nothing
/// about inactive ones.
#[test]
fn check_is_not_filtered() {
    let dir = TempDir::new();
    let active = dir.write(
        "a.reqspec",
        &two("must x.y == 1", "must x.y == 2", "accepted"),
    );
    let inactive = dir.write(
        "i.reqspec",
        &two("must x.y == 1", "must x.y == 2", "waived"),
    );
    let (exit_a, out_a) = json("check", &active);
    let (exit_i, out_i) = json("check", &inactive);
    assert_eq!((exit_a, exit_i), (0, 0));
    assert_eq!(out_a, out_i);
    assert!(!out_i.contains("inactive_claims"), "{out_i}");
}

/// The lineage graph keeps the node of an inactive claim.
#[test]
fn lineage_graph_keeps_an_inactive_claim() {
    let dir = TempDir::new();
    let spec = dir.write(
        "t.reqspec",
        &two("must x.y == 1", "must x.y == 2", "superseded"),
    );
    let output = raki(&["lineage", &spec, "claim:claim_b"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(
        stdout(&output).contains("node=claim:claim_b"),
        "{}",
        stdout(&output)
    );
}

/// A soft-only result: `conflicts` exits 1 with status `conflicts` (solver
/// status `unsat`).
#[test]
fn soft_only_result_exit_codes() {
    let dir = TempDir::new();
    let spec = dir.write(
        "t.reqspec",
        &two("must x.y == 30", "should x.y == 7", "proposed"),
    );

    let text = raki(&["conflicts", &spec]);
    assert_eq!(code(&text), 1);
    assert!(
        stdout(&text).contains("kind=soft_policy_conflict"),
        "{}",
        stdout(&text)
    );

    let (exit, out) = json("conflicts", &spec);
    assert_eq!(exit, 1);
    assert!(out.contains("\"status\":\"conflicts\""), "{out}");
    assert!(out.contains("\"conflicts\":1"), "{out}");
    assert_eq!(out.matches("\"kind\":").count(), 1, "{out}");
    assert!(out.contains("\"kind\":\"soft_policy_conflict\""), "{out}");
    assert!(out.contains("\"solver_status\":\"unsat\""), "{out}");
}

/// A fragment that introduces only a soft conflict is still exit 1.
#[test]
fn propose_soft_only_result_exits_one() {
    let dir = TempDir::new();
    let spec = dir.write(
        "t.reqspec",
        &two("must x.y == 1", "must x.z == 2", "accepted"),
    );
    let fragment = dir.write(
        "c.fragment",
        "requirement c\n  owner al\n  priority P1\n  status proposed\n{\n  subject s.t\n  should x.z == 3\n}\n",
    );
    let output = raki(&["propose", &spec, "--claims", &fragment, "--format", "json"]);
    assert_eq!(code(&output), 1);
    let out = stdout(&output);
    assert!(out.contains("\"status\":\"conflicts\""), "{out}");
    assert!(out.contains("soft_policy_conflict"), "{out}");
}

/// Modality through the binary: `must_not` negates, and a `may` is compared
/// against `must` and `must_not` only (ADR-0028, issue #215; before that a
/// `may` never conflicted).
#[test]
fn modality_exit_codes() {
    let dir = TempDir::new();
    let cases = [
        ("must x.y == 30", "must_not x.y == 30", 1),
        ("must x.y == 30", "must_not x.y == 7", 0),
        ("must x.y > 10", "must_not x.y > 5", 1),
        ("must x.y > 1", "must_not x.y > 5", 0),
        ("must x.y == 30", "may x.y == 7", 1),
        ("must x.y == 30", "may x.y == 30", 0),
        ("must x.y == 30", "may x.y != 7", 0),
        ("must_not x.y == 30", "may x.y == 30", 1),
        ("must_not x.y == 30", "may x.y == 7", 0),
        ("may x.y == 30", "may x.y == 7", 0),
        ("should x.y == 30", "may x.y == 7", 0),
    ];
    for (a, b, want) in cases {
        let spec = dir.write("t.reqspec", &two(a, b, "proposed"));
        assert_eq!(code(&raki(&["conflicts", &spec])), want, "{a} / {b}");
    }
    let spec = dir.write(
        "t.reqspec",
        &two("must x.y == 30", "may x.y == 7", "proposed"),
    );
    let (exit, out) = json("conflicts", &spec);
    assert_eq!(exit, 1);
    assert!(out.contains("\"conflicts\":1"), "{out}");
    assert_eq!(out.matches("\"kind\":").count(), 1, "{out}");
    assert!(out.contains("\"kind\":\"hard_contradiction\""), "{out}");
    assert!(out.contains("permits x.y Equals 7"), "{out}");
    assert!(out.contains("requires x.y Equals 30"), "{out}");

    let spec = dir.write(
        "t.reqspec",
        &two("may x.y == 30", "may x.y == 7", "proposed"),
    );
    let (_, out) = json("conflicts", &spec);
    assert!(out.contains("\"conflicts\":0"), "{out}");
    assert!(out.contains("\"items\":[]"), "{out}");
}

/// One numeric contradiction is one item, and a value with `api.` in it does
/// not hide a conflict.
#[test]
fn single_count_and_value_profile() {
    let dir = TempDir::new();
    let spec = dir.write(
        "t.reqspec",
        &two("must x.y == 30", "must x.y == 7", "proposed"),
    );
    let (exit, out) = json("conflicts", &spec);
    assert_eq!(exit, 1);
    assert!(out.contains("\"conflicts\":1"), "{out}");
    assert_eq!(out.matches("\"kind\":").count(), 1, "{out}");

    let spec = dir.write(
        "t.reqspec",
        &two(
            "must retention.mode == api.Mode.keep",
            "must retention.mode == other.Mode.drop",
            "proposed",
        ),
    );
    assert_eq!(code(&raki(&["conflicts", &spec])), 1);
}

/// `docs/examples/checkout-next.reqspec`: two rules the solver cannot model,
/// no conflict, so the solver status is `unknown`.
const UNDECIDED_EXAMPLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/examples/checkout-next.reqspec"
);

/// `docs/examples/checkout.reqspec`: one hard contradiction, solver status
/// `unsat`, and the same two rules the solver cannot model.
const UNSAT_EXAMPLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/examples/checkout.reqspec"
);

const UNDECIDED_DIAGNOSTICS: &str = "\"solver_diagnostics\":[\
    \"unsupported operator DerivesFrom for claim_current_claims_owner_lineage::assertion_line_61\",\
    \"unsupported operator Always for claim_conflict_has_owner_route::assertion_line_79\"]";

/// Claim `conflicts_exit_1_on_unknown` (ADR-0005 section 7): a solver status
/// of `unknown` without a conflict is the envelope status `unknown` and exit
/// 1 for `conflicts`, in JSON and in text, where `no conflicts` is not
/// printed. `conflicts` and `propose` have no `--strict` flag: both commands
/// reject the argument (issue #76: no trailing argument is ignored).
#[test]
fn no_strict_flag_on_conflicts_or_propose() {
    let example = UNDECIDED_EXAMPLE;
    let plain = raki(&["conflicts", example, "--format", "json"]);
    assert_eq!(code(&plain), 1);
    assert!(
        stdout(&plain).contains(
            "\"command\":\"conflicts\",\"status\":\"unknown\",\"summary\":{\"solver_status\":\"unknown\","
        ),
        "{}",
        stdout(&plain)
    );
    let text = raki(&["conflicts", example]);
    assert_eq!(code(&text), 1);
    assert_eq!(
        stdout(&text),
        "solver could not decide: 2 unsupported rule(s); run 'raki conflicts --explain'\n"
    );

    let strict = raki(&["conflicts", example, "--strict"]);
    assert_eq!(code(&strict), 2);
    assert!(stderr(&strict).contains("--strict"), "{}", stderr(&strict));
    let strict = raki(&["conflicts", example, "--explain", "--strict"]);
    assert_eq!(code(&strict), 2);
    assert!(stderr(&strict).contains("--strict"), "{}", stderr(&strict));

    let dir = TempDir::new();
    let fragment = dir.write("c.fragment", "");
    let output = raki(&["propose", example, "--claims", &fragment, "--strict"]);
    assert_eq!(code(&output), 2);
    assert!(stderr(&output).contains("--strict"), "{}", stderr(&output));
}

/// Claim `conflicts_json_reports_unsat_core_and_diagnostics`: the JSON
/// summary of `conflicts` always has `constraints`, `unsat_core` and
/// `solver_diagnostics`, in that order, on an unknown result, on an
/// unsat result (non-empty core) and on a sat result (both arrays empty).
#[test]
fn conflicts_json_reports_unsat_core_and_diagnostics() {
    let (exit, out) = json("conflicts", UNDECIDED_EXAMPLE);
    assert_eq!(exit, 1);
    assert!(
        out.contains(&format!(
            "\"status\":\"unknown\",\"summary\":{{\"solver_status\":\"unknown\",\"constraints\":8,\
             \"conflicts\":0,\"unsat_core\":[],{UNDECIDED_DIAGNOSTICS}}},\"items\":[]"
        )),
        "{out}"
    );

    let (exit, out) = json("conflicts", UNSAT_EXAMPLE);
    assert_eq!(exit, 1);
    assert!(
        out.contains(&format!(
            "\"status\":\"conflicts\",\"summary\":{{\"solver_status\":\"unsat\",\"constraints\":8,\
             \"conflicts\":1,\"unsat_core\":[\
             \"claim_brand_primary_cta_color::assertion_line_32\",\
             \"claim_checkout_red_center_cta::assertion_line_41\"],{UNDECIDED_DIAGNOSTICS}}},\"items\":[{{"
        )),
        "{out}"
    );

    let dir = TempDir::new();
    let spec = dir.write(
        "t.reqspec",
        &two("must x.y == 1", "must x.z == 2", "proposed"),
    );
    let (exit, out) = json("conflicts", &spec);
    assert_eq!(exit, 0);
    assert!(
        out.contains(
            "\"status\":\"ok\",\"summary\":{\"solver_status\":\"sat\",\"constraints\":2,\
             \"conflicts\":0,\"unsat_core\":[],\"solver_diagnostics\":[]}"
        ),
        "{out}"
    );
}

/// Claim `conflicts_explain_prints_core_and_diagnostics`: `--explain` adds the
/// `status=`, `unsat_core=` and `diagnostic=` lines to the text of
/// `conflicts`, in any argument position; without it none of the last two is
/// printed. It changes neither the exit code nor the JSON output.
#[test]
fn conflicts_explain_prints_core_and_diagnostics() {
    const DIAGNOSTICS: &str = "diagnostic=unsupported operator DerivesFrom for \
         claim_current_claims_owner_lineage::assertion_line_61\n\
         diagnostic=unsupported operator Always for \
         claim_conflict_has_owner_route::assertion_line_79\n";

    // Unknown: the status line, no core line, one line per diagnostic.
    let explained = raki(&["conflicts", UNDECIDED_EXAMPLE, "--explain"]);
    assert_eq!(code(&explained), 1);
    assert_eq!(
        stdout(&explained),
        format!(
            "status=Unknown constraints=8 conflicts=0\n{DIAGNOSTICS}\
             solver could not decide: 2 unsupported rule(s)\n"
        )
    );
    let first = raki(&["conflicts", "--explain", UNDECIDED_EXAMPLE]);
    assert_eq!(code(&first), 1);
    assert_eq!(stdout(&first), stdout(&explained));
    let plain = raki(&["conflicts", UNDECIDED_EXAMPLE]);
    assert_eq!(code(&plain), 1);
    assert!(
        !stdout(&plain).contains("diagnostic="),
        "{}",
        stdout(&plain)
    );
    assert!(!stdout(&plain).contains("status="), "{}", stdout(&plain));

    // Unsat: the core line too, then the conflict lines.
    let explained = raki(&["conflicts", UNSAT_EXAMPLE, "--explain"]);
    assert_eq!(code(&explained), 1);
    let text = stdout(&explained);
    assert!(
        text.starts_with(&format!(
            "status=Unsat constraints=8 conflicts=1\n\
             unsat_core=claim_brand_primary_cta_color::assertion_line_32,\
             claim_checkout_red_center_cta::assertion_line_41\n{DIAGNOSTICS}\
             conflict=conflict_equality_"
        )),
        "{text}"
    );
    assert_eq!(text.matches("status=").count(), 1, "{text}");
    let plain = raki(&["conflicts", UNSAT_EXAMPLE]);
    assert_eq!(code(&plain), 1);
    let text = stdout(&plain);
    assert!(
        text.starts_with("status=Unsat conflicts=1\nconflict="),
        "{text}"
    );
    assert!(!text.contains("unsat_core="), "{text}");
    assert!(!text.contains("diagnostic="), "{text}");

    // Sat: the status line, then `no conflicts`; exit 0 either way.
    let dir = TempDir::new();
    let spec = dir.write(
        "t.reqspec",
        &two("must x.y == 1", "must x.z == 2", "proposed"),
    );
    let explained = raki(&["conflicts", &spec, "--explain"]);
    assert_eq!(code(&explained), 0);
    assert_eq!(
        stdout(&explained),
        "status=Sat constraints=2 conflicts=0\nno conflicts\n"
    );
    assert_eq!(stdout(&raki(&["conflicts", &spec])), "no conflicts\n");

    // With `--format` and `--overlay-spec`, in any position: the JSON output
    // and the exit code are those of the run without `--explain`.
    // The overlay claim contradicts `claim_a` of the spec.
    let overlay = dir.write(
        "o.reqspec",
        "extends \"m\"\n\
         person ov {\n  email = \"ov@example.com\"\n}\n\
         source plan = markdown(\"docs/plan.md\") lines 1..1\n\
         requirement c\n  owner ov\n  priority P1\n  source plan\n{\n  subject s.t\n  must x.y == 3\n}\n",
    );
    for example in [UNDECIDED_EXAMPLE, UNSAT_EXAMPLE, spec.as_str()] {
        let plain = raki(&["conflicts", example, "--format", "json"]);
        for args in [
            ["conflicts", "--explain", example, "--format", "json"],
            ["conflicts", example, "--format", "json", "--explain"],
            ["conflicts", "--format", "json", "--explain", example],
        ] {
            let explained = raki(&args);
            assert_eq!(code(&explained), code(&plain), "{args:?}");
            assert_eq!(explained.stdout, plain.stdout, "{args:?}");
        }
    }
    let plain = raki(&["conflicts", &spec, "--overlay-spec", &overlay]);
    assert_eq!(code(&plain), 1, "{}", stderr(&plain));
    let explained = raki(&["conflicts", "--overlay-spec", &overlay, "--explain", &spec]);
    assert_eq!(code(&explained), 1, "{}", stderr(&explained));
    let text = stdout(&explained);
    assert!(
        text.starts_with("status=Unsat constraints=3 conflicts=1\nunsat_core=claim_a::"),
        "{text}"
    );
    let conflict_line = |text: &str| {
        text.lines()
            .find(|line| line.starts_with("conflict="))
            .map(str::to_owned)
    };
    assert!(conflict_line(&text).is_some(), "{text}");
    assert_eq!(conflict_line(&text), conflict_line(&stdout(&plain)));
}

/// The stderr line of the text mode for `n` inactive claims.
fn note(command: &str, n: usize, ids: &str) -> String {
    format!(
        "raki {command}: {n} inactive claim(s) not solved (status rejected, superseded or waived): {ids}\n"
    )
}

/// `two`, with a third claim `claim_c` (P1, `status_c`) owned by `bo`.
fn with_other_owner(status_b: &str, status_c: &str) -> String {
    format!(
        "{}\
         person bo {{\n  email = \"bo@example.com\"\n}}\n\
         requirement c\n  owner bo\n  priority P1\n  source pol\n  status {status_c}\n{{\n  subject u.v\n  must u.v == 3\n}}\n",
        two("must x.y == 1", "must x.y == 2", status_b)
    )
}

/// A claim the solver left out, whatever its status and whoever owns it, is
/// named in `summary.inactive_claims` of `inbox` and
/// `lineage` (`claim_solver_commands_list_inactive_claims`).
#[test]
fn solver_commands_list_inactive_claims() {
    let dir = TempDir::new();
    for status in INACTIVE {
        let spec = dir.write("t.reqspec", &two("must x.y == 1", "must x.y == 2", status));
        let key = "\"inactive_claims\":[\"claim_b\"]";
        for args in [
            vec!["inbox", &spec, "al@example.com", "--format", "json"],
            vec!["lineage", &spec, "claim:claim_b", "--format", "json"],
            vec!["lineage", &spec, "owner:al@example.com", "--format", "json"],
        ] {
            let output = raki(&args);
            let out = stdout(&output);
            assert_eq!(code(&output), 0, "{status}: {out}");
            assert!(out.contains(key), "{status}: {args:?}: {out}");
            assert_eq!(stderr(&output), "", "{status}: {args:?}");
        }
    }
    // The list is spec-wide: it names the inactive claims of other owners too.
    let spec = dir.write("three.reqspec", &with_other_owner("rejected", "waived"));
    let output = raki(&["inbox", &spec, "bo@example.com", "--format", "json"]);
    assert!(
        stdout(&output).contains("\"conflicts\":0,\"inactive_claims\":[\"claim_b\",\"claim_c\"]}"),
        "{}",
        stdout(&output)
    );
}

/// With two inactive claims, `lineage` names both, in document
/// order, in JSON and in the text mode stderr line.
#[test]
fn lineage_lists_every_inactive_claim_in_document_order() {
    let dir = TempDir::new();
    for (status_b, status_c) in [
        ("rejected", "superseded"),
        ("superseded", "waived"),
        ("waived", "rejected"),
    ] {
        let spec = dir.write("three.reqspec", &with_other_owner(status_b, status_c));
        let case = format!("{status_b}/{status_c}");
        for node in ["claim:claim_a", "owner:bo@example.com"] {
            let output = raki(&["lineage", &spec, node, "--format", "json"]);
            let out = stdout(&output);
            assert_eq!(code(&output), 0, "{case}: {node}: {out}");
            assert!(
                out.contains("\"inactive_claims\":[\"claim_b\",\"claim_c\"]}"),
                "{case}: {node}: {out}"
            );
            assert_eq!(stderr(&output), "", "{case}: {node}");

            let text = raki(&["lineage", &spec, node]);
            assert_eq!(code(&text), 0, "{case}: {node}");
            assert!(
                stdout(&text).starts_with(&format!("node={node} kind=")),
                "{case}: {node}"
            );
            assert_eq!(
                stderr(&text),
                note("lineage", 2, "claim_b,claim_c"),
                "{case}: {node}"
            );
        }
    }
}

/// The first claim of the spec counts too: an inactive `claim_z` before
/// `claim_a` heads the list of `lineage`.
#[test]
fn inactive_list_starts_with_the_first_claim() {
    let dir = TempDir::new();
    let spec = dir.write(
        "first.reqspec",
        &with_other_owner("superseded", "waived").replacen(
            "requirement a\n",
            "requirement z\n  owner al\n  priority P1\n  source pol\n  status rejected\n{\n  subject u.v\n  must u.v == 4\n}\n\
             requirement a\n",
            1,
        ),
    );
    let ids = "\"inactive_claims\":[\"claim_z\",\"claim_b\",\"claim_c\"]";
    for node in [
        "claim:claim_a",
        "owner:al@example.com",
        "source_artifact:artifact_pol",
    ] {
        let output = raki(&["lineage", &spec, node, "--format", "json"]);
        assert_eq!(code(&output), 0, "{node}: {}", stdout(&output));
        assert!(stdout(&output).contains(ids), "{node}: {}", stdout(&output));
        assert_eq!(stderr(&output), "", "{node}");
        assert_eq!(
            stderr(&raki(&["lineage", &spec, node])),
            note("lineage", 3, "claim_z,claim_b,claim_c"),
            "{node}"
        );
    }
}

/// A claim id is spec text: terminal control bytes in it are escaped in the
/// stderr line of `inbox` and `lineage`.
#[test]
fn inactive_note_escapes_terminal_control_bytes() {
    let dir = TempDir::new();
    let spec = dir.write(
        "esc.reqspec",
        &two("must x.y == 1", "must x.y == 2", "waived").replacen(
            "requirement b\n",
            "requirement b\u{1b}[31mX\u{7f}\n",
            1,
        ),
    );
    for (command, extra) in [
        ("inbox", vec!["al@example.com"]),
        ("lineage", vec!["claim:claim_b\u{1b}[31mX\u{7f}"]),
    ] {
        let mut args = vec![command, &spec];
        args.extend(extra);
        let output = raki(&args);
        assert_eq!(code(&output), 0, "{command}: {args:?}");
        assert_eq!(
            stderr(&output),
            note(command, 1, "claim_b\\u{1b}[31mX\\u{7f}"),
            "{command}: {args:?}"
        );
    }
}

/// A claim id is spec text: every character outside printable ASCII is
/// escaped in the stderr line, the non-ASCII ones too (C1 controls, bidi
/// overrides, homoglyphs), not only the ASCII control bytes.
#[test]
fn inactive_note_escapes_every_non_printable_character() {
    let dir = TempDir::new();
    let cases = [
        ("\u{9b}", "\\u{9b}"),
        ("\u{202e}", "\\u{202e}"),
        ("\u{433}", "\\u{433}"),
        ("\u{feff}", "\\u{feff}"),
        ("\u{1f600}", "\\u{1f600}"),
    ];
    for (raw, escaped) in cases {
        let spec = dir.write(
            "non_ascii.reqspec",
            &two("must x.y == 1", "must x.y == 2", "waived").replacen(
                "requirement b\n",
                &format!("requirement b{raw}x\n"),
                1,
            ),
        );
        let node = format!("claim:claim_b{raw}x");
        for (command, extra) in [
            ("inbox", vec!["al@example.com"]),
            ("lineage", vec![node.as_str()]),
        ] {
            let mut args = vec![command, &spec];
            args.extend(extra);
            let output = raki(&args);
            assert_eq!(code(&output), 0, "{command}: {args:?}");
            let expected = note(command, 1, &format!("claim_b{escaped}x"));
            assert_eq!(stderr(&output), expected, "{command}: {args:?}");
        }
    }
}

/// `inbox` keeps `items` as before (an inactive claim stays listed) and
/// adds the spec-wide `inactive_claims` after `conflicts`.
#[test]
fn inbox_lists_inactive_claims_and_keeps_items() {
    let dir = TempDir::new();
    let two_lines_note = note("inbox", 1, "claim_b");
    for status in INACTIVE {
        let spec = dir.write("t.reqspec", &two("must x.y == 1", "must x.y == 2", status));
        let output = raki(&["inbox", &spec, "al@example.com", "--format", "json"]);
        let out = stdout(&output);
        assert_eq!(code(&output), 0, "{status}");
        assert!(
            out.contains(
                "\"summary\":{\"owner\":\"al@example.com\",\"claims\":2,\"conflicts\":0,\"inactive_claims\":[\"claim_b\"]},\"items\":[\
                 {\"type\":\"claim\",\"id\":\"claim_a\",\"priority\":\"P0\",\"title\":\"a\"},\
                 {\"type\":\"claim\",\"id\":\"claim_b\",\"priority\":\"P1\",\"title\":\"b\"}]"
            ),
            "{status}: {out}"
        );

        let text = raki(&["inbox", &spec, "al@example.com"]);
        assert_eq!(code(&text), 0, "{status}");
        assert_eq!(
            stdout(&text),
            "owner=al@example.com claims=2 conflicts=0\n\
             claim=claim_a priority=P0 title=a\n\
             claim=claim_b priority=P1 title=b\n",
            "{status}"
        );
        assert_eq!(stderr(&text), two_lines_note, "{status}");
    }

    let spec = dir.write("three.reqspec", &with_other_owner("superseded", "waived"));
    let three_note = note("inbox", 2, "claim_b,claim_c");
    for (email, stdout_text) in [
        (
            "al@example.com",
            "owner=al@example.com claims=2 conflicts=0\n\
             claim=claim_a priority=P0 title=a\n\
             claim=claim_b priority=P1 title=b\n",
        ),
        (
            "bo@example.com",
            "owner=bo@example.com claims=1 conflicts=0\nclaim=claim_c priority=P1 title=c\n",
        ),
    ] {
        let output = raki(&["inbox", &spec, email]);
        assert_eq!(code(&output), 0);
        assert_eq!(stdout(&output), stdout_text, "{email}");
        assert_eq!(stderr(&output), three_note, "{email}");
    }
}

/// `lineage` adds `inactive_claims` after `spans` for a claim node and after
/// `downstream` for any other node; the graph keeps the inactive claim.
#[test]
fn lineage_lists_inactive_claims_and_keeps_the_graph() {
    let dir = TempDir::new();
    let one_note = note("lineage", 1, "claim_b");
    for status in INACTIVE {
        let spec = dir.write("t.reqspec", &two("must x.y == 1", "must x.y == 2", status));
        for (node, summary, stdout_text) in [
            (
                "claim:claim_b",
                "\"summary\":{\"node\":{\"id\":\"claim:claim_b\",\"kind\":\"claim\",\"label\":\"b\"},\
                 \"upstream\":[\"owner:al@example.com\",\"source_artifact:artifact_pol\",\"source_segment:segment_pol\"],\
                 \"downstream\":[\"assertion:claim_b::assertion_line_24\"],\"invariants\":[],\"spans\":[],\
                 \"inactive_claims\":[\"claim_b\"]},\"items\":[\
                 {\"from\":\"owner:al@example.com\",\"to\":\"claim:claim_b\",\"relation\":\"owns\"},",
                "node=claim:claim_b kind=Claim label=b\n\
                 upstream=owner:al@example.com,source_artifact:artifact_pol,source_segment:segment_pol\n\
                 downstream=assertion:claim_b::assertion_line_24\n\
                 edge=owner:al@example.com -> claim:claim_b relation=Owns\n\
                 edge=source_artifact:artifact_pol -> claim:claim_b relation=Provenance\n\
                 edge=source_segment:segment_pol -> claim:claim_b relation=Provenance\n\
                 edge=claim:claim_b -> assertion:claim_b::assertion_line_24 relation=Contains\n",
            ),
            (
                "owner:al@example.com",
                "\"summary\":{\"node\":{\"id\":\"owner:al@example.com\",\"kind\":\"owner\",\"label\":\"al@example.com\"},\
                 \"upstream\":[],\"downstream\":[\"assertion:claim_a::assertion_line_15\",\"assertion:claim_b::assertion_line_24\",\
                 \"claim:claim_a\",\"claim:claim_b\"],\"inactive_claims\":[\"claim_b\"]},\"items\":[",
                "node=owner:al@example.com kind=Owner label=al@example.com\n\
                 upstream=\n\
                 downstream=assertion:claim_a::assertion_line_15,assertion:claim_b::assertion_line_24,claim:claim_a,claim:claim_b\n\
                 edge=owner:al@example.com -> claim:claim_a relation=Owns\n\
                 edge=owner:al@example.com -> claim:claim_b relation=Owns\n",
            ),
        ] {
            let output = raki(&["lineage", &spec, node, "--format", "json"]);
            let out = stdout(&output);
            assert_eq!(code(&output), 0, "{status}: {node}: {out}");
            assert!(out.contains(summary), "{status}: {node}: {out}");
            assert!(out.contains("\"to\":\"claim:claim_b\""), "{status}: {node}: {out}");
            assert_eq!(stderr(&output), "", "{status}: {node}");

            let text = raki(&["lineage", &spec, node]);
            assert_eq!(code(&text), 0, "{status}: {node}");
            assert_eq!(stdout(&text), stdout_text, "{status}: {node}");
            assert_eq!(stderr(&text), one_note, "{status}: {node}");
        }
    }
}

/// Without an inactive claim the two commands print what they printed
/// before the key existed, with an empty stderr.
#[test]
fn no_inactive_claim_output_is_unchanged() {
    let dir = TempDir::new();
    let spec = dir.write(
        "t.reqspec",
        &two("must x.y == 1", "must x.z == 2", "proposed"),
    );
    let inbox_json = concat!(
        "{\"schema\":\"raki.spec-report.v1\",\"command\":\"inbox\",\"status\":\"ok\",",
        "\"summary\":{\"owner\":\"al@example.com\",\"claims\":2,\"conflicts\":0},\"items\":[",
        "{\"type\":\"claim\",\"id\":\"claim_a\",\"priority\":\"P0\",\"title\":\"a\"},",
        "{\"type\":\"claim\",\"id\":\"claim_b\",\"priority\":\"P1\",\"title\":\"b\"}],\"diagnostics\":[]}\n"
    );
    let lineage_json = concat!(
        "{\"schema\":\"raki.spec-report.v1\",\"command\":\"lineage\",\"status\":\"ok\",",
        "\"summary\":{\"node\":{\"id\":\"owner:al@example.com\",\"kind\":\"owner\",\"label\":\"al@example.com\"},",
        "\"upstream\":[],\"downstream\":[\"assertion:claim_a::assertion_line_15\",",
        "\"assertion:claim_b::assertion_line_24\",\"claim:claim_a\",\"claim:claim_b\"]},\"items\":[",
        "{\"from\":\"owner:al@example.com\",\"to\":\"claim:claim_a\",\"relation\":\"owns\"},",
        "{\"from\":\"owner:al@example.com\",\"to\":\"claim:claim_b\",\"relation\":\"owns\"}],\"diagnostics\":[]}\n"
    );
    for (args, expected) in [
        (
            vec!["inbox", &spec, "al@example.com", "--format", "json"],
            inbox_json,
        ),
        (
            vec!["lineage", &spec, "owner:al@example.com", "--format", "json"],
            lineage_json,
        ),
        (
            vec!["inbox", &spec, "al@example.com"],
            "owner=al@example.com claims=2 conflicts=0\n\
             claim=claim_a priority=P0 title=a\n\
             claim=claim_b priority=P1 title=b\n",
        ),
        (
            vec!["lineage", &spec, "owner:al@example.com"],
            "node=owner:al@example.com kind=Owner label=al@example.com\n\
             upstream=\n\
             downstream=assertion:claim_a::assertion_line_15,assertion:claim_b::assertion_line_24,claim:claim_a,claim:claim_b\n\
             edge=owner:al@example.com -> claim:claim_a relation=Owns\n\
             edge=owner:al@example.com -> claim:claim_b relation=Owns\n",
        ),
    ] {
        let output = raki(&args);
        assert_eq!(code(&output), 0, "{args:?}");
        assert_eq!(stdout(&output), expected, "{args:?}");
        assert_eq!(stderr(&output), "", "{args:?}");
    }
}

/// The key comes before `spec_hash`, the last key.
#[test]
fn inactive_claims_come_before_spec_hash() {
    let dir = TempDir::new();
    let spec = dir.write(
        "t.reqspec",
        &two("must x.y == 1", "must x.y == 2", "waived"),
    );
    let key = "\"inactive_claims\":[\"claim_b\"],\"spec_hash\":";
    for args in [
        vec!["inbox", "al@example.com", "--format", "json"],
        vec!["lineage", "owner:al@example.com", "--format", "json"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_raki"))
            .arg(args[0])
            .arg(&spec)
            .args(&args[1..])
            .output()
            .expect("run raki");
        let out = String::from_utf8(output.stdout.clone()).expect("utf-8 stdout");
        assert_eq!(code(&output), 0, "{out}");
        assert!(out.contains(key), "{args:?}: {out}");
    }
}

/// The error paths say nothing about inactive claims.
#[test]
fn error_paths_print_no_inactive_note() {
    let dir = TempDir::new();
    let spec = dir.write(
        "t.reqspec",
        &two("must x.y == 1", "must x.y == 2", "rejected"),
    );
    let broken = dir.write("broken.reqspec", "module m\nrequirement ???\n");
    for (args, expected) in [
        (vec!["inbox", &spec], 2),
        (vec!["lineage", &spec], 2),
        (vec!["inbox", &broken, "al@example.com"], 1),
        (vec!["lineage", &broken, "claim:claim_b"], 1),
        (vec!["lineage", &spec, "claim:claim_nope"], 1),
    ] {
        let output = raki(&args);
        assert_eq!(code(&output), expected, "{args:?}");
        assert!(
            !stderr(&output).contains("inactive claim"),
            "{args:?}: {}",
            stderr(&output)
        );
        assert!(!stdout(&output).contains("inactive_claims"), "{args:?}");
    }
}
