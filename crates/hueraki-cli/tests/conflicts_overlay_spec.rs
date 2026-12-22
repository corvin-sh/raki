//! Process tests for issue #216: `raki conflicts` (with and without
//! `--explain`) with an overlay spec (`--overlay-spec FILE`, else
//! `$RAKI_OVERLAY_SPEC`), `claim_solver_commands_read_overlay_spec`,
//! `docs/reference/cli.md`, "Two spec files".
//!
//! With an overlay spec the solver commands join and parse the two files as
//! `raki check` does and solve the claims of both as one spec. They never
//! report a result of the public file alone. The failures of the layering
//! (`overlay-collision`, a wrong `extends`, an unreadable overlay file) have
//! the wording and the exit codes of `check`. `check` itself still only
//! parses and says so in one note on stderr.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! on specs it writes to a temp directory of its own, with that directory as
//! the working directory, so the messages name the files as given. The JSON
//! envelope is compact and its key order is fixed, so the checks are plain
//! substring checks: no external test crates.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// The public spec: finance says the refund window is at least 14 days.
const CENTRAL: &str = r#"module commerce

person fin {
  email = "fin@example.com"
  display_name = "Finance"
  team = "finance"
}

priority P1 = 1

source finance_policy = markdown("policy.md") lines 1..1

policy refund_window_14_days
  owner fin
  priority P1
  source finance_policy
{
  forall o : commerce.Order
  must order.refund.window_days >= 14
}
"#;

/// An overlay spec of module `module` whose one claim sets the refund
/// window to `days`.
fn shop(module: &str, days: u32) -> String {
    format!(
        r#"extends "{module}"

person shop {{
  email = "shop@example.com"
  display_name = "Shop"
  team = "shop"
}}

source shop_plan = markdown("plan.md") lines 1..1

requirement shop_refund_window
  owner shop
  priority P1
  source shop_plan
{{
  forall o : commerce.Order
  must order.refund.window_days == {days}
}}
"#
    )
}

/// An overlay spec that declares the source `finance_policy` of the public
/// spec again.
const COLLIDE_SOURCE: &str = r#"extends "commerce"

source finance_policy = markdown("other.md") lines 1..1
"#;

/// The solver commands that take an overlay spec.
const SOLVER_COMMANDS: [&str; 1] = ["conflicts"];

/// A new directory under the system temp dir with `central.reqspec` and the
/// overlay files of the tests in it, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-conflicts-overlay-spec-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let temp = TempDir(dir);
        temp.write("central.reqspec", CENTRAL);
        temp.write("shop7.reqspec", &shop("commerce", 7));
        temp.write("shop30.reqspec", &shop("commerce", 30));
        temp.write("other_module.reqspec", &shop("billing", 7));
        temp.write("collide.reqspec", COLLIDE_SOURCE);
        temp
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).expect("write temp file");
    }

    /// Run `raki <args>` in the directory, without `$RAKI_OVERLAY_SPEC`.
    fn raki(&self, args: &[&str]) -> Run {
        self.raki_env(args, None)
    }

    /// Run `raki <args>` in the directory with `$RAKI_OVERLAY_SPEC` set to
    /// `overlay_spec`, or unset for `None`.
    fn raki_env(&self, args: &[&str], overlay_spec: Option<&str>) -> Run {
        let mut command = Command::new(env!("CARGO_BIN_EXE_raki"));
        command
            .args(args)
            .current_dir(&self.0)
            .env_remove("RAKI_OVERLAY_SPEC")
            .env_remove("RAKI_OVERLAY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(value) = overlay_spec {
            command.env("RAKI_OVERLAY_SPEC", value);
        }
        let output = command.output().expect("run raki");
        Run {
            code: output.status.code(),
            stdout: String::from_utf8(output.stdout).expect("utf-8 stdout"),
            stderr: String::from_utf8(output.stderr).expect("utf-8 stderr"),
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// `stderr` without the `raki <command>: ` prefix of its lines, so the text
/// of one command can be compared with the text of another.
fn without_prefix(stderr: &str, command: &str) -> String {
    let prefix = format!("raki {command}: ");
    stderr
        .lines()
        .map(|line| line.strip_prefix(&prefix).unwrap_or(line))
        .collect::<Vec<_>>()
        .join("\n")
}

const BOTH_SIDES: &str = r#""sides":[{"claim":"claim_refund_window_14_days","owner":"fin@example.com"},{"claim":"claim_shop_refund_window","owner":"shop@example.com"}]"#;

// --- the repro of the issue -------------------------------------------------

#[test]
fn claim_solver_commands_read_overlay_spec_explain_reports_unsat_for_overlay_that_breaks_public_rule(
) {
    let dir = TempDir::new();
    // The public file alone is satisfiable: the conflict comes from the pair.
    let alone = dir.raki(&["conflicts", "central.reqspec", "--explain"]);
    assert_eq!(alone.code, Some(0), "{alone:?}");
    assert_eq!(
        alone.stdout,
        "status=Sat constraints=1 conflicts=0\nno conflicts\n"
    );

    for args in [
        [
            "conflicts",
            "--explain",
            "central.reqspec",
            "--overlay-spec",
            "shop7.reqspec",
        ],
        [
            "conflicts",
            "--overlay-spec",
            "shop7.reqspec",
            "central.reqspec",
            "--explain",
        ],
    ] {
        let run = dir.raki(&args);
        assert_eq!(run.code, Some(1), "{args:?}: {run:?}");
        assert!(
            run.stdout
                .starts_with("status=Unsat constraints=2 conflicts=1\n"),
            "{args:?}: {run:?}"
        );
        assert!(
            run.stdout.contains("claim_refund_window_14_days"),
            "{run:?}"
        );
        assert!(run.stdout.contains("claim_shop_refund_window"), "{run:?}");
        let core = run
            .stdout
            .lines()
            .find(|line| line.starts_with("unsat_core="))
            .expect("unsat_core line");
        assert!(
            core.contains("claim_refund_window_14_days::")
                && core.contains("claim_shop_refund_window::"),
            "{run:?}"
        );
        assert_eq!(
            run.stdout
                .lines()
                .filter(|line| line.starts_with("conflict="))
                .count(),
            1,
            "{run:?}"
        );
        assert_eq!(run.stderr, "", "{run:?}");
    }
}

#[test]
fn conflicts_json_envelope_is_unsat_with_one_item_that_holds_both_claims() {
    let dir = TempDir::new();
    for args in [
        [
            "conflicts",
            "central.reqspec",
            "--overlay-spec",
            "shop7.reqspec",
            "--format",
            "json",
        ],
        [
            "conflicts",
            "--format",
            "json",
            "--overlay-spec",
            "shop7.reqspec",
            "central.reqspec",
        ],
    ] {
        let run = dir.raki(&args);
        assert_eq!(run.code, Some(1), "{args:?}: {run:?}");
        assert_eq!(run.stdout.lines().count(), 1, "{run:?}");
        assert!(
            run.stdout
                .contains(r#""command":"conflicts","status":"conflicts""#),
            "{run:?}"
        );
        assert!(
            run.stdout
                .contains(r#""summary":{"solver_status":"unsat","constraints":2,"conflicts":1,"unsat_core":["claim_"#),
            "{run:?}"
        );
        assert!(
            run.stdout.contains(r#""solver_diagnostics":[],"#),
            "{run:?}"
        );
        assert_eq!(run.stdout.matches(r#""sides":"#).count(), 1, "{run:?}");
        assert!(run.stdout.contains(BOTH_SIDES), "{run:?}");
        assert_eq!(run.stderr, "", "{run:?}");
    }
}

#[test]
fn claim_solver_commands_read_overlay_spec_conflicts_reports_the_conflict_between_the_two_files() {
    let dir = TempDir::new();
    let alone = dir.raki(&["conflicts", "central.reqspec"]);
    assert_eq!(alone.code, Some(0), "{alone:?}");
    assert_eq!(alone.stdout, "no conflicts\n");

    let text = dir.raki(&[
        "conflicts",
        "central.reqspec",
        "--overlay-spec",
        "shop7.reqspec",
    ]);
    assert_eq!(text.code, Some(1), "{text:?}");
    let conflict_lines: Vec<&str> = text
        .stdout
        .lines()
        .filter(|line| line.starts_with("conflict="))
        .collect();
    assert_eq!(conflict_lines.len(), 1, "{text:?}");
    assert!(
        conflict_lines[0].contains("claim_refund_window_14_days"),
        "{text:?}"
    );
    assert!(
        conflict_lines[0].contains("claim_shop_refund_window"),
        "{text:?}"
    );
    assert!(
        conflict_lines[0].contains("owners=fin@example.com,shop@example.com"),
        "{text:?}"
    );

    // The conflict is the one `--explain` reports for the same pair.
    let explained = dir.raki(&[
        "conflicts",
        "central.reqspec",
        "--overlay-spec",
        "shop7.reqspec",
        "--explain",
    ]);
    assert_eq!(explained.code, Some(1), "{explained:?}");
    assert!(
        explained.stdout.contains(conflict_lines[0]),
        "{explained:?}"
    );

    let json = dir.raki(&[
        "conflicts",
        "--overlay-spec",
        "shop7.reqspec",
        "central.reqspec",
        "--format",
        "json",
    ]);
    assert_eq!(json.code, Some(1), "{json:?}");
    assert!(
        json.stdout
            .contains(r#""command":"conflicts","status":"conflicts""#),
        "{json:?}"
    );
    assert!(json.stdout.contains(r#""conflicts":1,"#), "{json:?}");
    assert_eq!(json.stdout.matches(r#""sides":"#).count(), 1, "{json:?}");
    assert!(json.stdout.contains(BOTH_SIDES), "{json:?}");
}

// --- the refine case ----------------------------------------------------------

#[test]
fn overlay_that_refines_the_public_rule_stays_sat() {
    let dir = TempDir::new();
    let explain = dir.raki(&[
        "conflicts",
        "central.reqspec",
        "--overlay-spec",
        "shop30.reqspec",
        "--explain",
    ]);
    assert_eq!(explain.code, Some(0), "{explain:?}");
    assert_eq!(
        explain.stdout,
        "status=Sat constraints=2 conflicts=0\nno conflicts\n"
    );
    assert_eq!(explain.stderr, "");

    let conflicts = dir.raki(&[
        "conflicts",
        "central.reqspec",
        "--overlay-spec",
        "shop30.reqspec",
    ]);
    assert_eq!(conflicts.code, Some(0), "{conflicts:?}");
    assert_eq!(conflicts.stdout, "no conflicts\n");
    assert_eq!(conflicts.stderr, "");

    let json = dir.raki(&[
        "conflicts",
        "central.reqspec",
        "--overlay-spec",
        "shop30.reqspec",
        "--format",
        "json",
    ]);
    assert_eq!(json.code, Some(0), "{json:?}");
    assert!(
        json.stdout
            .contains(r#""command":"conflicts","status":"ok""#)
            && json
                .stdout
                .contains(r#""solver_status":"sat","constraints":2,"conflicts":0,"#),
        "{json:?}"
    );
}

// --- the layering failures have the wording and the codes of `check` --------

#[test]
fn overlay_that_extends_another_module_is_exit_1_with_the_message_of_check() {
    let dir = TempDir::new();
    let expected = "--overlay-spec other_module.reqspec extends \"billing\", but central.reqspec is module \"commerce\"\n";
    let check = dir.raki(&[
        "check",
        "central.reqspec",
        "--overlay-spec",
        "other_module.reqspec",
    ]);
    assert_eq!(check.code, Some(1), "{check:?}");
    assert_eq!(check.stderr, format!("raki check: {expected}"));
    for command in SOLVER_COMMANDS {
        let run = dir.raki(&[
            command,
            "central.reqspec",
            "--overlay-spec",
            "other_module.reqspec",
        ]);
        assert_eq!(run.code, Some(1), "{command}: {run:?}");
        assert_eq!(run.stdout, "", "{command}: {run:?}");
        assert_eq!(run.stderr, format!("raki {command}: {expected}"));

        let json = dir.raki(&[
            command,
            "central.reqspec",
            "--overlay-spec",
            "other_module.reqspec",
            "--format",
            "json",
        ]);
        assert_eq!(json.code, Some(1), "{command}: {json:?}");
        assert!(
            json.stdout.contains(r#""status":"parse_error""#)
                && json.stdout.contains(r#""items":[]"#),
            "{command}: {json:?}"
        );
    }
}

#[test]
fn overlay_without_extends_is_exit_1_with_the_message_of_check() {
    let dir = TempDir::new();
    // The public spec is not an overlay of itself: it starts with `module`.
    let expected = "--overlay-spec central.reqspec must start with `extends \"commerce\"`, the module of central.reqspec\n";
    let check = dir.raki(&[
        "check",
        "central.reqspec",
        "--overlay-spec",
        "central.reqspec",
    ]);
    assert_eq!(check.code, Some(1), "{check:?}");
    assert_eq!(check.stderr, format!("raki check: {expected}"));
    for command in SOLVER_COMMANDS {
        let run = dir.raki(&[
            command,
            "central.reqspec",
            "--overlay-spec",
            "central.reqspec",
        ]);
        assert_eq!(run.code, Some(1), "{command}: {run:?}");
        assert_eq!(run.stdout, "", "{command}: {run:?}");
        assert_eq!(run.stderr, format!("raki {command}: {expected}"));
    }
}

#[test]
fn overlay_file_that_cannot_be_read_is_exit_66() {
    let dir = TempDir::new();
    let check = dir.raki(&[
        "check",
        "central.reqspec",
        "--overlay-spec",
        "missing.reqspec",
    ]);
    assert_eq!(check.code, Some(2), "{check:?}");
    for command in SOLVER_COMMANDS {
        let run = dir.raki(&[
            command,
            "central.reqspec",
            "--overlay-spec",
            "missing.reqspec",
        ]);
        assert_eq!(run.code, Some(2), "{command}: {run:?}");
        assert_eq!(run.stdout, "", "{command}: {run:?}");
        assert!(
            run.stderr
                .starts_with(&format!("raki {command}: failed to read missing.reqspec: ")),
            "{command}: {run:?}"
        );
        assert_eq!(
            without_prefix(&run.stderr, command),
            without_prefix(&check.stderr, "check"),
            "{command}"
        );

        let json = dir.raki(&[
            command,
            "central.reqspec",
            "--overlay-spec",
            "missing.reqspec",
            "--format",
            "json",
        ]);
        assert_eq!(json.code, Some(2), "{command}: {json:?}");
        assert!(
            json.stdout.contains(r#""status":"missing_input""#),
            "{command}: {json:?}"
        );
    }
}

#[test]
fn claim_overlay_collision_refused_on_solver_commands_for_every_kind_of_id() {
    let dir = TempDir::new();
    dir.write(
        "collide_person.reqspec",
        "extends \"commerce\"\n\nperson fin {\n  email = \"other@example.com\"\n}\n",
    );
    dir.write(
        "collide_priority.reqspec",
        "extends \"commerce\"\n\npriority P1 = 2\n",
    );
    // The overlay claim has the name of the public claim.
    dir.write(
        "collide_claim.reqspec",
        &shop("commerce", 7).replace("shop_refund_window", "refund_window_14_days"),
    );
    for (overlay, line) in [
        (
            "collide.reqspec",
            "overlay-collision: source \"finance_policy\" (public line 11, overlay line 3)",
        ),
        (
            "collide_person.reqspec",
            "overlay-collision: person \"fin\" (public line 3, overlay line 3)",
        ),
        (
            "collide_priority.reqspec",
            "overlay-collision: priority \"P1\" (public line 9, overlay line 3)",
        ),
        (
            "collide_claim.reqspec",
            "overlay-collision: requirement \"refund_window_14_days\" (public line 13, overlay line 11)",
        ),
    ] {
        let check = dir.raki(&["check", "central.reqspec", "--overlay-spec", overlay]);
        assert_eq!(check.code, Some(1), "{overlay}: {check:?}");
        assert_eq!(check.stdout, "", "{overlay}: {check:?}");
        // `check` prints its note first; the diagnostic lines follow it.
        let check_lines: Vec<&str> = check
            .stderr
            .lines()
            .filter(|l| !l.starts_with("raki check: note: "))
            .collect();
        assert_eq!(
            check_lines,
            [format!("invalid ReqSpec: {overlay}").as_str(), line],
            "{overlay}: {check:?}"
        );
        for command in SOLVER_COMMANDS {
            let run = dir.raki(&[command, "central.reqspec", "--overlay-spec", overlay]);
            assert_eq!(run.code, Some(1), "{command} {overlay}: {run:?}");
            // Nothing is solved: no status line, no conflict line.
            assert_eq!(run.stdout, "", "{command} {overlay}: {run:?}");
            assert_eq!(
                run.stderr.lines().collect::<Vec<_>>(),
                check_lines,
                "{command} {overlay}"
            );

            let json = dir.raki(&[
                command,
                "--format",
                "json",
                "central.reqspec",
                "--overlay-spec",
                overlay,
            ]);
            assert_eq!(json.code, Some(1), "{command} {overlay}: {json:?}");
            assert!(
                json.stdout.contains(&format!(
                    r#""command":"{command}","status":"parse_error","summary":{{}},"items":[]"#
                )),
                "{command} {overlay}: {json:?}"
            );
            assert!(
                json.stdout.contains(&line.replace('"', "\\\"")),
                "{command} {overlay}: {json:?}"
            );
            assert_eq!(json.stderr, run.stderr, "{command} {overlay}");
        }
    }
}

// --- usage errors -------------------------------------------------------------

#[test]
fn overlay_spec_flag_without_a_value_or_given_twice_is_exit_64() {
    let dir = TempDir::new();
    for command in SOLVER_COMMANDS {
        for (args, message) in [
            (
                vec![command, "central.reqspec", "--overlay-spec"],
                "--overlay-spec requires a value",
            ),
            (
                vec![command, "central.reqspec", "--overlay-spec", ""],
                "--overlay-spec requires a value",
            ),
            (
                vec![
                    command,
                    "central.reqspec",
                    "--overlay-spec",
                    "shop7.reqspec",
                    "--overlay-spec",
                    "shop30.reqspec",
                ],
                "--overlay-spec given more than once",
            ),
            (
                vec![
                    command,
                    "central.reqspec",
                    "--overlay-spec",
                    "shop7.reqspec",
                    "extra",
                ],
                "unexpected argument `extra`",
            ),
            (
                vec![
                    command,
                    "central.reqspec",
                    "shop7.reqspec",
                    "--overlay-spec",
                    "shop7.reqspec",
                ],
                "unexpected argument `shop7.reqspec`",
            ),
        ] {
            let run = dir.raki(&args);
            assert_eq!(run.code, Some(2), "{args:?}: {run:?}");
            assert_eq!(run.stdout, "", "{args:?}: {run:?}");
            assert_eq!(
                run.stderr,
                format!("raki {command}: {message}\n"),
                "{args:?}"
            );

            let mut json_args = vec![args[0], "--format", "json"];
            json_args.extend_from_slice(&args[1..]);
            let json = dir.raki(&json_args);
            assert_eq!(json.code, Some(2), "{json_args:?}: {json:?}");
            assert!(
                json.stdout.contains(&format!(
                    r#""command":"{command}","status":"usage_error","summary":{{}},"items":[]"#
                )),
                "{json_args:?}: {json:?}"
            );
            assert_eq!(json.stderr, run.stderr, "{json_args:?}");
        }
    }
}

// --- $RAKI_OVERLAY_SPEC -------------------------------------------------------

#[test]
fn overlay_spec_variable_gives_the_result_of_the_flag() {
    let dir = TempDir::new();
    for command in SOLVER_COMMANDS {
        for overlay in [
            "shop7.reqspec",
            "shop30.reqspec",
            "other_module.reqspec",
            "collide.reqspec",
            "missing.reqspec",
        ] {
            for format in ["text", "json"] {
                let with_flag = dir.raki(&[
                    command,
                    "central.reqspec",
                    "--overlay-spec",
                    overlay,
                    "--format",
                    format,
                ]);
                let with_variable = dir.raki_env(
                    &[command, "central.reqspec", "--format", format],
                    Some(overlay),
                );
                assert_eq!(with_variable, with_flag, "{command} {overlay} {format}");
            }
        }
    }
    // Not a vacuous comparison: the variable alone makes the spec Unsat.
    let run = dir.raki_env(
        &["conflicts", "central.reqspec", "--explain"],
        Some("shop7.reqspec"),
    );
    assert_eq!(run.code, Some(1), "{run:?}");
    assert!(run.stdout.starts_with("status=Unsat "), "{run:?}");
}

#[test]
fn overlay_spec_flag_wins_over_the_variable() {
    let dir = TempDir::new();
    for extra in [&[][..], &["--explain"][..], &["--format", "json"][..]] {
        let mut args = vec![
            "conflicts",
            "central.reqspec",
            "--overlay-spec",
            "shop30.reqspec",
        ];
        args.extend_from_slice(extra);
        let flag_only = dir.raki(&args);
        assert_eq!(flag_only.code, Some(0), "{extra:?}: {flag_only:?}");
        // The variable names a file that would make the run fail.
        for variable in ["shop7.reqspec", "missing.reqspec"] {
            let both = dir.raki_env(&args, Some(variable));
            assert_eq!(both, flag_only, "{extra:?} {variable}");
        }
    }
}

#[test]
fn empty_overlay_spec_variable_is_the_run_without_an_overlay_spec() {
    let dir = TempDir::new();
    for command in SOLVER_COMMANDS {
        for format in ["text", "json"] {
            let args = [command, "central.reqspec", "--format", format];
            let unset = dir.raki(&args);
            let empty = dir.raki_env(&args, Some(""));
            assert_eq!(empty, unset, "{command} {format}");
            assert_eq!(unset.code, Some(0), "{command} {format}: {unset:?}");
        }
    }
    let explain = dir.raki(&["conflicts", "central.reqspec", "--explain"]);
    assert_eq!(
        explain.stdout,
        "status=Sat constraints=1 conflicts=0\nno conflicts\n"
    );
    assert_eq!(explain.stderr, "");
}

// --- the commands that read one spec file -----------------------------------

#[test]
fn commands_that_read_one_spec_file_refuse_the_flag_and_do_not_read_the_variable() {
    let dir = TempDir::new();
    for args in [
        vec!["rank", "central.reqspec"],
        vec!["show", "central.reqspec"],
        vec!["inbox", "central.reqspec", "fin@example.com"],
        vec![
            "lineage",
            "central.reqspec",
            "claim:claim_refund_window_14_days",
        ],
        vec![
            "drift",
            "--from",
            "central.reqspec",
            "--to",
            "central.reqspec",
        ],
    ] {
        let command = args[0];
        // The flag, with and without a value, after the positional
        // arguments and between them.
        let mut with_value = args.clone();
        with_value.extend_from_slice(&["--overlay-spec", "shop7.reqspec"]);
        let mut without_value = args.clone();
        without_value.push("--overlay-spec");
        // (`drift` names its files with `--from` and `--to`: the flag goes
        // between the two pairs.)
        let split = if command == "drift" { 3 } else { 2 };
        let mut between = args[..split].to_vec();
        between.extend_from_slice(&["--overlay-spec", "shop7.reqspec"]);
        between.extend_from_slice(&args[split..]);
        for refused in [&with_value, &without_value, &between] {
            let run = dir.raki(refused);
            assert_eq!(run.code, Some(2), "{refused:?}: {run:?}");
            assert_eq!(run.stdout, "", "{refused:?}: {run:?}");
            assert_eq!(
                run.stderr,
                format!("raki {command}: unexpected argument `--overlay-spec`\n"),
                "{refused:?}"
            );
            let mut json_args = vec![refused[0], "--format", "json"];
            json_args.extend_from_slice(&refused[1..]);
            let json = dir.raki(&json_args);
            assert_eq!(json.code, Some(2), "{json_args:?}: {json:?}");
            assert!(
                json.stdout.contains(r#""status":"usage_error""#),
                "{json_args:?}: {json:?}"
            );
        }
        // The variable changes nothing, even when it names a file that is
        // not there.
        let unset = dir.raki(&args);
        for variable in ["shop7.reqspec", "missing.reqspec"] {
            let set = dir.raki_env(&args, Some(variable));
            assert_eq!(set, unset, "{args:?} with the variable {variable}");
        }
        assert_eq!(unset.code, Some(0), "{args:?}: {unset:?}");
    }
}

// --- `check` parses and says so ---------------------------------------------

#[test]
fn check_with_overlay_spec_prints_one_note_that_it_does_not_solve() {
    let dir = TempDir::new();
    let note = "raki check: note: --overlay-spec shop7.reqspec is parsed with central.reqspec, not solved; run `raki conflicts central.reqspec --overlay-spec shop7.reqspec` to find conflicts between the two files\n";
    let ok_line = "ok: module=commerce people=2 sources=2 segments=2 claims=2\n";

    // The pair contradicts itself, and `check` still says ok, exit 0: the
    // stdout and the exit code are what they were before the note.
    let flag = dir.raki(&[
        "check",
        "central.reqspec",
        "--overlay-spec",
        "shop7.reqspec",
    ]);
    assert_eq!(flag.code, Some(0), "{flag:?}");
    assert_eq!(flag.stdout, ok_line);
    assert_eq!(flag.stderr, note);

    let variable = dir.raki_env(&["check", "central.reqspec"], Some("shop7.reqspec"));
    assert_eq!(variable, flag);

    let json = dir.raki(&[
        "check",
        "central.reqspec",
        "--overlay-spec",
        "shop7.reqspec",
        "--format",
        "json",
    ]);
    assert_eq!(json.code, Some(0), "{json:?}");
    assert_eq!(json.stdout.lines().count(), 1, "{json:?}");
    assert!(
        json.stdout.contains(r#""command":"check","status":"ok""#)
            && json.stdout.contains(r#""claims":2"#),
        "{json:?}"
    );
    assert_eq!(json.stderr, note);

    // The command the note names finds the conflict.
    let conflicts = dir.raki(&[
        "conflicts",
        "central.reqspec",
        "--overlay-spec",
        "shop7.reqspec",
    ]);
    assert_eq!(conflicts.code, Some(1), "{conflicts:?}");
    assert!(
        conflicts.stdout.starts_with("status=Unsat conflicts=1\n"),
        "{conflicts:?}"
    );

    // One file: no note.
    let alone = dir.raki(&["check", "central.reqspec"]);
    assert_eq!(alone.code, Some(0), "{alone:?}");
    assert_eq!(alone.stderr, "");
    // The solver commands print no note.
    for command in SOLVER_COMMANDS {
        let run = dir.raki(&[
            command,
            "central.reqspec",
            "--overlay-spec",
            "shop30.reqspec",
        ]);
        assert_eq!(run.stderr, "", "{command}: {run:?}");
    }
}
