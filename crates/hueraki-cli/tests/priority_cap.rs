//! Process tests for the priority cap of `raki propose` and `raki approve`
//! (issue #170, ADR-0015 §9).
//!
//! `resolve` is priority-first, so a fragment that declares the highest
//! priority would win every conflict it introduces. `propose` lists a
//! fragment claim above the cap and exits 1; `approve` refuses such a
//! proposal unless the approver passes `--allow-priority`.
//!
//! Same style as the sibling process tests: the compiled `raki` binary, a
//! temp-dir guard, no external crates.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-priority-cap-{tag}-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        TempDirGuard(dir)
    }

    fn path(&self) -> &Path {
        &self.0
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

fn raki(cwd: &Path, args: &[&str]) -> Run {
    let out = Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run raki");
    Run {
        code: out.status.code().expect("exit code"),
        stdout: String::from_utf8(out.stdout).expect("utf-8 stdout"),
        stderr: String::from_utf8(out.stderr).expect("utf-8 stderr"),
    }
}

/// Every file under `dir`, by relative path.
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path.strip_prefix(root).unwrap().display().to_string();
                out.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// A spec that declares the priorities `declared` and one claim at the last
/// of them. `extra` is put between the declarations and the claim.
fn spec_text(declared: &[&str], extra: &str) -> String {
    let mut text = String::from(
        "module demo\n\nperson alice {\n  email = \"alice@example.com\"\n  display_name = \"Alice\"\n  team = \"owners\"\n}\n\n",
    );
    for label in declared {
        text.push_str(&format!("priority {label} = {}\n", &label[1..]));
    }
    text.push_str("\nsource note = markdown(\"note.md\") lines 1..2\n");
    text.push_str(extra);
    text.push_str(&format!(
        "\nrequirement base_color\n  owner alice\n  priority {}\n  source note\n{{\n  subject checkout.cta\n  must design_ui.color == design_ui.Color.green\n}}\n",
        declared.last().expect("one priority")
    ));
    text
}

/// A fragment with one claim `agent_size` at `priority`, on a property no
/// claim of the spec constrains: it introduces no conflict.
fn fragment_text(priority: &str) -> String {
    format!(
        "\nrequirement agent_size\n  owner alice\n  priority {priority}\n  source note\n{{\n  subject checkout.cta\n  must design_ui.size == design_ui.Size.large\n}}\n"
    )
}

const ALL: [&str; 4] = ["P0", "P1", "P2", "P3"];
const ABOVE: &str = "\"priority_above_cap\":[{\"claim\":\"claim_agent_size\",\"priority\":\"P0\"}]";

struct Case {
    dir: TempDirGuard,
}

impl Case {
    fn new(tag: &str, declared: &[&str], extra: &str, fragment_priority: &str) -> Self {
        let dir = TempDirGuard::new(tag);
        std::fs::write(dir.path().join("spec.reqspec"), spec_text(declared, extra)).unwrap();
        std::fs::write(
            dir.path().join("frag.reqspec"),
            fragment_text(fragment_priority),
        )
        .unwrap();
        Case { dir }
    }

    fn run(&self, args: &[&str]) -> Run {
        raki(self.dir.path(), args)
    }

    fn propose(&self, extra: &[&str]) -> Run {
        let mut args = vec!["propose", "spec.reqspec", "--claims", "frag.reqspec"];
        args.extend_from_slice(extra);
        self.run(&args)
    }

    /// `propose --record` into `store/`; the proposal id.
    fn record(&self) -> (Run, String) {
        let run = self.propose(&["--record", "--store", "store"]);
        let id = run
            .stdout
            .lines()
            .find_map(|line| line.strip_prefix("proposal="))
            .unwrap_or_else(|| panic!("no proposal id: {}{}", run.stdout, run.stderr))
            .to_owned();
        (run, id)
    }

    fn store_file(&self, id: &str, suffix: &str) -> PathBuf {
        self.dir
            .path()
            .join("store/proposals")
            .join(format!("{id}.{suffix}"))
    }
}

/// Criterion 1 of issue #170, `claim_propose_flags_priority_above_cap`: a
/// fragment claim at P0 against a spec declaring P0..P3 is listed, in text
/// and in JSON, and `propose` exits 1.
#[test]
fn claim_propose_flags_priority_above_cap_holds_for_a_p0_fragment_claim() {
    let case = Case::new("flag", &ALL, "", "P0");
    let before = snapshot(case.dir.path());

    let text = case.propose(&[]);
    assert_eq!(text.code, 1, "{}{}", text.stdout, text.stderr);
    assert!(
        text.stdout
            .contains("priority_above_cap: claim=claim_agent_size priority=P0 cap=P1\n"),
        "{}",
        text.stdout
    );

    let json = case.propose(&["--format", "json"]);
    assert_eq!(json.code, 1, "{}", json.stderr);
    assert!(
        json.stdout.contains("\"status\":\"priority_above_cap\""),
        "{}",
        json.stdout
    );
    assert!(json.stdout.contains(ABOVE), "{}", json.stdout);
    assert!(
        json.stdout.contains("\"priority_cap\":\"P1\""),
        "{}",
        json.stdout
    );
    assert!(json.stdout.contains("\"conflicts\":0"), "{}", json.stdout);

    // The read-only form writes nothing.
    assert_eq!(snapshot(case.dir.path()), before);
}

/// Criterion 2: the same claim at the cap (P1), and below it, is not listed
/// and does not fail the command.
#[test]
fn a_claim_at_or_below_the_cap_is_not_listed() {
    for priority in ["P1", "P2", "P3"] {
        let case = Case::new("at-cap", &ALL, "", priority);
        let text = case.propose(&[]);
        assert_eq!(text.code, 0, "{priority}: {}{}", text.stdout, text.stderr);
        assert!(
            !text.stdout.contains("priority_above_cap"),
            "{priority}: {}",
            text.stdout
        );
        let json = case.propose(&["--format", "json"]);
        assert_eq!(json.code, 0, "{priority}: {}", json.stderr);
        assert!(
            json.stdout.contains("\"status\":\"ok\"")
                && !json.stdout.contains("priority_above_cap")
                && !json.stdout.contains("priority_cap"),
            "{priority}: {}",
            json.stdout
        );
    }
}

/// Criterion 3, `claim_approve_refuses_priority_above_cap`: `approve` of a
/// proposal with a claim above the cap exits non-zero, writes nothing and
/// leaves the proposal pending, without `--allow-priority` and with a label
/// that does not cover the claim.
#[test]
fn claim_approve_refuses_priority_above_cap_holds_without_the_allow_flag() {
    let case = Case::new("refuse", &ALL, "", "P0");
    let (recorded, id) = case.record();
    assert_eq!(recorded.code, 1, "{}", recorded.stderr);
    let record = std::fs::read_to_string(case.store_file(&id, "proposal")).unwrap();
    assert!(
        record.contains("verdict: ok\n")
            && record.ends_with("priority-above-cap: claim_agent_size P0\n"),
        "{record}"
    );
    let before = snapshot(case.dir.path());

    let plain = ["approve", "--proposal", &id, "--by", "alice@example.com"];
    let mut too_low = plain.to_vec();
    too_low.extend(["--allow-priority", "P1"]);
    let mut json = plain.to_vec();
    json.extend(["--format", "json"]);
    for args in [&plain[..], &too_low, &json] {
        let mut args = args.to_vec();
        args.extend(["--store", "store"]);
        let run = case.run(&args);
        assert_eq!(run.code, 2, "{args:?}: {}{}", run.stdout, run.stderr);
        assert!(
            run.stderr.contains("claim_agent_size (P0)")
                && run.stderr.contains("--allow-priority P0"),
            "{args:?}: {}",
            run.stderr
        );
        if args.contains(&"json") {
            assert!(
                run.stdout.contains("\"status\":\"not_permitted\"")
                    && run
                        .stdout
                        .contains("\"diagnostics\":[{\"kind\":\"not_permitted\",")
                    && run.stdout.contains(ABOVE),
                "{}",
                run.stdout
            );
        } else {
            assert!(run.stdout.is_empty(), "{args:?}: {}", run.stdout);
        }
        assert_eq!(
            snapshot(case.dir.path()),
            before,
            "{args:?} wrote something"
        );
        assert!(!case.store_file(&id, "approval").exists());
    }

    // A label that is not a priority is a usage error and writes nothing.
    let bad = case.run(&[
        "approve",
        "--proposal",
        &id,
        "--by",
        "alice@example.com",
        "--allow-priority",
        "highest",
        "--store",
        "store",
    ]);
    assert_eq!(bad.code, 2, "{}", bad.stderr);
    assert_eq!(snapshot(case.dir.path()), before);
}

/// Criterion 4: with `--allow-priority P0 --by <owner>` the approval is
/// written, and the stored approval and the report name the raised priority
/// and the approver. `apply` then writes the spec as for any approval.
#[test]
fn approve_with_allow_priority_records_the_raise_and_the_approver() {
    let case = Case::new("allow", &ALL, "", "P0");
    let (_, id) = case.record();
    let run = case.run(&[
        "approve",
        "--proposal",
        &id,
        "--by",
        "alice@example.com",
        "--allow-priority",
        "P0",
        "--store",
        "store",
        "--format",
        "json",
    ]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout.contains("\"status\":\"approved\"")
            && run.stdout.contains("\"approved_by\":\"alice\"")
            && run.stdout.contains("\"allowed_priority\":\"P0\"")
            && run.stdout.contains(
                "\"raised_priorities\":[{\"claim\":\"claim_agent_size\",\"priority\":\"P0\"}]"
            ),
        "{}",
        run.stdout
    );
    let approval = std::fs::read_to_string(case.store_file(&id, "approval")).unwrap();
    assert!(
        approval.contains("approved-by: alice\n")
            && approval.ends_with("priority-raised: claim_agent_size P0\n"),
        "{approval}"
    );

    // `apply` is unchanged: the token of the approval writes the spec.
    let token = run
        .stdout
        .split("\"token\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("token in the response")
        .to_owned();
    let applied = case.run(&[
        "apply",
        "--proposal",
        &id,
        "--token",
        &token,
        "--store",
        "store",
    ]);
    assert_eq!(applied.code, 0, "{}{}", applied.stdout, applied.stderr);
    let spec = std::fs::read_to_string(case.dir.path().join("spec.reqspec")).unwrap();
    assert!(spec.contains("requirement agent_size"), "{spec}");

    // The text form names the raise and the approver too.
    let case = Case::new("allow-text", &ALL, "", "P0");
    let (_, id) = case.record();
    let run = case.run(&[
        "approve",
        "--proposal",
        &id,
        "--by",
        "alice@example.com",
        "--allow-priority",
        "P0",
        "--store",
        "store",
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .contains("priority_raised: claim=claim_agent_size priority=P0 allowed_by=alice\n"),
        "{}",
        run.stdout
    );
}

/// A proposal without a claim above the cap is approved as before, and its
/// report and approval record carry no raise.
#[test]
fn approve_of_an_unflagged_proposal_is_unchanged() {
    let case = Case::new("unflagged", &ALL, "", "P1");
    let (recorded, id) = case.record();
    assert_eq!(recorded.code, 0, "{}", recorded.stderr);
    let run = case.run(&[
        "approve",
        "--proposal",
        &id,
        "--by",
        "alice@example.com",
        "--store",
        "store",
        "--format",
        "json",
    ]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(
        !run.stdout.contains("raised_priorities") && !run.stdout.contains("allowed_priority"),
        "{}",
        run.stdout
    );
    let approval = std::fs::read_to_string(case.store_file(&id, "approval")).unwrap();
    assert!(!approval.contains("priority-raised"), "{approval}");
}

/// Criterion 5: a spec that declares only P0 has the cap P0, so a P0
/// fragment claim is not listed.
#[test]
fn a_spec_with_one_priority_has_that_priority_as_its_cap() {
    let case = Case::new("only-p0", &["P0"], "", "P0");
    let run = case.propose(&["--format", "json"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(!run.stdout.contains("priority_above_cap"), "{}", run.stdout);
}

/// Criterion 6: no text of the spec or of the fragment changes the cap; the
/// command line does. A line that looks like a cap is not ReqSpec grammar,
/// and a comment or a source that names one is ignored.
#[test]
fn only_the_command_line_changes_the_cap() {
    // Text that names a cap, in places the grammar accepts text.
    let extra = "source max_priority = markdown(\"max-priority-P0.md\") lines 1..2\n";
    let case = Case::new("in-spec", &ALL, extra, "P0");
    let run = case.propose(&["--format", "json"]);
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains(ABOVE), "{}", run.stdout);

    // A fragment that declares or names a cap does not lift it either.
    for line in ["max-priority P0", "priority-cap P0", "max_priority = P0"] {
        let case = Case::new("in-fragment", &ALL, "", "P0");
        let fragment = format!("{line}\n{}", fragment_text("P0"));
        std::fs::write(case.dir.path().join("frag.reqspec"), fragment).unwrap();
        let run = case.propose(&["--format", "json"]);
        assert_eq!(run.code, 1, "{line}: {}{}", run.stdout, run.stderr);
        assert!(
            !run.stdout.contains("\"status\":\"ok\""),
            "{line}: {}",
            run.stdout
        );
    }

    // `--max-priority` is the one way: P0 lifts the cap, P2 lowers it.
    let case = Case::new("flag-lifts", &ALL, "", "P0");
    let lifted = case.propose(&["--max-priority", "P0", "--format", "json"]);
    assert_eq!(lifted.code, 0, "{}{}", lifted.stdout, lifted.stderr);
    assert!(!lifted.stdout.contains("priority_above_cap"));

    let case = Case::new("flag-lowers", &ALL, "", "P1");
    let lowered = case.propose(&["--max-priority", "P2", "--format", "json"]);
    assert_eq!(lowered.code, 1, "{}", lowered.stderr);
    assert!(
        lowered.stdout.contains("\"priority_cap\":\"P2\"")
            && lowered
                .stdout
                .contains("{\"claim\":\"claim_agent_size\",\"priority\":\"P1\"}"),
        "{}",
        lowered.stdout
    );

    // A label the spec does not declare is a usage error, in both forms.
    let case = Case::new("undeclared", &["P0", "P1"], "", "P1");
    for extra in [
        &["--max-priority", "P3"][..],
        &["--max-priority", "top"],
        &["--max-priority"],
        &["--max-priority", "P3", "--record", "--store", "store"],
    ] {
        let run = case.propose(extra);
        assert_eq!(run.code, 2, "{extra:?}: {}{}", run.stdout, run.stderr);
        assert!(run.stdout.is_empty(), "{extra:?}: {}", run.stdout);
        assert!(!case.dir.path().join("store/proposals").exists());
    }
}

/// The `propose` tool of `raki mcp` has the same default cap: the result
/// carries `priority_above_cap` for a P0 fragment claim.
#[test]
fn mcp_propose_applies_the_default_cap() {
    use std::io::Write as _;
    let case = Case::new("mcp", &ALL, "", "P0");
    let spec = case.dir.path().join("spec.reqspec");
    let fragment = fragment_text("P0").replace('\n', "\\n");
    let request = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{{}},\"clientInfo\":{{\"name\":\"t\",\"version\":\"0\"}}}}}}\n\
         {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}}\n\
         {{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{{\"name\":\"propose\",\"arguments\":{{\"spec\":\"{}\",\"fragment\":\"{fragment}\",\"store\":\"{}\",\"idempotency_key\":\"priority-cap-0001\"}}}}}}\n",
        spec.display(),
        case.dir.path().join("store").display()
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_raki"))
        .arg("mcp")
        .current_dir(case.dir.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn raki mcp");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.as_bytes())
        .unwrap();
    let out = child.wait_with_output().expect("raki mcp output");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.contains("priority_above_cap") && stdout.contains("claim_agent_size"),
        "stdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The MCP `approve` tool has no argument that lifts the cap.
    assert!(
        std::fs::read_dir(case.dir.path().join("store/proposals"))
            .unwrap()
            .flatten()
            .any(|entry| {
                std::fs::read_to_string(entry.path())
                    .is_ok_and(|text| text.contains("priority-above-cap: claim_agent_size P0"))
            }),
        "the proposal record does not keep the claim above the cap"
    );
}
