//! Process tests for `raki propose --supersede` (ADR-0035): a proposal that
//! retires claims of the spec together with its new claims.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! in a temp directory of its own. No external test crates.

#![forbid(unsafe_code)]

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// A temp directory with a spec, removed on drop.
struct Workspace(PathBuf);

impl Workspace {
    fn new(spec: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-propose-supersede-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(dir.join(".hueraki/store")).expect("create temp dir");
        let ws = Workspace(dir);
        ws.write("spec.reqspec", spec);
        ws
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).expect("write file");
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).expect("read file")
    }

    fn run(&self, args: &[&str], stdin: &str) -> Run {
        let mut child = Command::new(env!("CARGO_BIN_EXE_raki"))
            .args(args)
            .current_dir(&self.0)
            .env_remove("RAKI_OVERLAY_SPEC")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run raki");
        // A command that refuses its arguments may not read its input.
        let _ = child
            .stdin
            .take()
            .expect("stdin")
            .write_all(stdin.as_bytes());
        let out = child.wait_with_output().expect("raki ends");
        Run {
            code: out.status.code().expect("exit code"),
            stdout: String::from_utf8(out.stdout).expect("utf-8"),
            stderr: String::from_utf8(out.stderr).expect("utf-8"),
        }
    }

    /// `raki propose spec.reqspec --claims - <flags>` with `fragment`.
    fn propose(&self, fragment: &str, flags: &[&str]) -> Run {
        let mut args = vec!["propose", "spec.reqspec", "--claims", "-"];
        args.extend(flags);
        self.run(&args, fragment)
    }

    /// The names of the files under `proposals/`.
    fn proposals(&self) -> usize {
        std::fs::read_dir(self.0.join(".hueraki/store/proposals")).map_or(0, Iterator::count)
    }

    /// Record, approve and apply; every step must succeed. Returns the
    /// stdout of the approve step.
    fn write_through(&self, fragment: &str, flags: &[&str], allow: &[&str]) -> String {
        let id = self.record(fragment, flags);
        let mut args = vec!["approve", "--proposal", &id, "--by", "alice"];
        args.extend(allow);
        let approved = self.run(&args, "");
        assert_eq!(approved.code, 0, "{}", approved.stderr);
        let token = approved.stdout.lines().next().expect("token");
        let applied = self.run(&["apply", "--proposal", &id, "--token-stdin"], token);
        assert_eq!(applied.code, 0, "{}", applied.stderr);
        approved.stdout
    }

    /// `raki propose --record`; the proposal id.
    fn record(&self, fragment: &str, flags: &[&str]) -> String {
        let run = self.propose(fragment, &[&["--record"], flags].concat());
        run.stdout
            .lines()
            .find_map(|line| line.strip_prefix("proposal="))
            .unwrap_or_else(|| panic!("no proposal: {}{}", run.stdout, run.stderr))
            .to_owned()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const HEAD: &str = r#"module shop

person alice {
  email = "alice@example.com"
}
person omar {
  email = "omar@example.com"
}

priority P0 = 0
priority P1 = 1

source note = markdown("note.md") lines 1..2
"#;

fn claim(name: &str, owner: &str, head: &str, limit: u32) -> String {
    format!(
        "\nrequirement {name}\n  owner {owner}\n  priority P1\n  source note\n{head}{{\n  \
         subject shop.cart\n  must cart.limit == {limit}\n}}\n"
    )
}

fn base() -> String {
    format!(
        "{HEAD}{}{}",
        claim("old_limit", "omar", "", 10),
        claim("other", "alice", "  status proposed\n", 10).replace("cart.limit", "cart.size")
    )
}

/// The candidate is judged as the spec would be after the change, and
/// `apply` writes the `status` line, the new claim and nothing else.
#[test]
fn claim_propose_supersede_judges_the_spec_after_the_change() {
    let ws = Workspace::new(&base());
    let new = claim("new_limit", "alice", "", 20);

    let clash = ws.propose(&new, &[]);
    assert_eq!(clash.code, 1, "{}", clash.stdout);
    assert!(clash.stdout.contains("conflicts: introduced=1"));

    let run = ws.propose(&new, &["--supersede", "claim_old_limit"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout
            .contains("superseded_claim: claim=claim_old_limit owner=omar\n"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("ok: introduced=0"), "{}", run.stdout);
    assert_eq!(ws.read("spec.reqspec"), base(), "propose wrote the spec");

    // A claim that is not retired still counts.
    let run = ws.propose(&new, &["--supersede", "claim_other"]);
    assert_eq!(run.code, 1, "{}", run.stdout);

    let json = ws.propose(
        &new,
        &["--supersede", "claim_old_limit", "--format", "json"],
    );
    assert!(
        json.stdout
            .contains(r#""superseded_claims":[{"claim":"claim_old_limit","owner":"omar"}]"#),
        "{}",
        json.stdout
    );
    let plain = ws.propose("", &["--format", "json"]);
    assert!(
        !plain.stdout.contains("superseded_claims"),
        "{}",
        plain.stdout
    );
}

/// One `apply` writes both; the head of each named claim gets the status and
/// every other byte stays. The record and `approve` name claim and owner.
#[test]
fn claim_apply_supersede_adds_only_the_status_line() {
    let ws = Workspace::new(&base());
    let new = claim("new_limit", "alice", "", 20);
    let flags = [
        "--supersede",
        "claim_other",
        "--supersede",
        "claim_old_limit",
    ];
    let id = ws.record(&new, &flags);
    let record = ws.read(&format!(".hueraki/store/proposals/{id}.proposal"));
    assert!(
        record.ends_with(
            "superseded-claim: claim_other alice\nsuperseded-claim: claim_old_limit omar\n"
        ),
        "{record}"
    );
    assert_eq!(ws.read("spec.reqspec"), base());

    let approved = ws.write_through(&new, &flags, &[]);
    for line in [
        "superseded_claim: claim=claim_other owner=alice",
        "superseded_claim: claim=claim_old_limit owner=omar",
    ] {
        assert!(approved.lines().any(|found| found == line), "{approved}");
    }
    let expected = format!(
        "{HEAD}{}{}{new}",
        claim("old_limit", "omar", "  status superseded\n", 10),
        claim("other", "alice", "  status superseded\n", 10).replace("cart.limit", "cart.size"),
    );
    assert_eq!(ws.read("spec.reqspec"), expected);
    assert_eq!(ws.run(&["conflicts", "spec.reqspec"], "").code, 0);

    // The first proposal was checked against the older spec: it is dead.
    let late = ws.run(&["approve", "--proposal", &id, "--by", "alice"], "");
    assert_eq!(late.code, 2);
    assert!(late.stderr.contains("changed since"), "{}", late.stderr);
}

/// CRLF line ends, comments, a tab indent and trailing spaces in the head
/// are kept; an empty candidate retires a claim and adds nothing.
#[test]
fn apply_supersede_keeps_the_bytes_of_an_uneven_head() {
    let head = "requirement old\r\n\towner omar  \r\n\tpriority P1\r\n\r\n\tsource note  \r\n  # why\r\n{\r\n  must cart.limit == 1\r\n}\r\n";
    let spec = format!("{HEAD}\n{head}");
    let ws = Workspace::new(&spec);
    ws.write_through("", &["--supersede", "claim_old"], &[]);
    assert_eq!(
        ws.read("spec.reqspec"),
        spec.replace(
            "\tsource note  \r\n",
            "\tsource note  \r\n\tstatus superseded\r\n"
        )
    );
    // A `status` line in the middle of the head is edited where it stands.
    let spec = base().replace("  owner alice\n", "  owner alice\n  status   accepted  \n");
    let spec = spec.replace("  status proposed\n", "");
    let ws = Workspace::new(&spec);
    ws.write_through("", &["--supersede", "claim_other"], &[]);
    assert_eq!(
        ws.read("spec.reqspec"),
        spec.replace("status   accepted  \n", "status   superseded  \n")
    );
}

/// Every claim that cannot be named for certain, or is not in force, is
/// refused in both forms, with nothing stored.
#[test]
fn claim_propose_supersede_refuses_a_claim_it_cannot_retire() {
    let twice = format!(
        "{}{}{}{}",
        base(),
        claim("twice", "alice", "", 10),
        claim("twice", "omar", "", 10),
        claim("gone", "omar", "  status superseded\n", 5)
    ) + &claim("waived", "omar", "  status waived\n", 5);
    let ws = Workspace::new(&twice);
    for (flags, message) in [
        (
            vec!["--supersede", "claim_nope"],
            "the spec declares no claim with that id",
        ),
        (
            vec!["--supersede", "old_limit"],
            "the spec declares no claim with that id",
        ),
        (
            vec!["--supersede", "claim_twice"],
            "the spec declares 2 claims with that id",
        ),
        (
            vec!["--supersede", "claim_gone"],
            "has the status `superseded` already",
        ),
        (
            vec!["--supersede", "claim_waived"],
            "has the status `waived` already",
        ),
        (
            vec!["--supersede", "claim_other", "--supersede", "claim_other"],
            "more than once",
        ),
        (vec!["--supersede"], "requires a value"),
        (vec!["--supersede", "--record"], "requires a value"),
    ] {
        for form in [&["--format", "json"][..], &["--record", "--format", "json"]] {
            let run = ws.propose("", &[form, flags.as_slice()].concat());
            let what = format!("{flags:?}: {}{}", run.stdout, run.stderr);
            assert_eq!(run.code, 2, "{what}");
            assert!(run.stderr.contains(message), "{what}");
            assert!(run.stdout.contains("\"status\":\"usage_error\""), "{what}");
        }
    }
    // The id of a retired claim stays taken.
    let run = ws.propose(
        &claim("other", "alice", "", 1),
        &["--record", "--supersede", "claim_other"],
    );
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("already declared"), "{}", run.stderr);
    assert_eq!(ws.proposals(), 0);
    assert_eq!(ws.read("spec.reqspec"), twice);
}

/// To retire a claim above the priority cap takes `--allow-priority`, as to
/// add one does.
#[test]
fn claim_supersede_above_the_cap_needs_allow_priority() {
    let ws = Workspace::new(&base().replacen("priority P1\n", "priority P0\n", 1));
    let flags = ["--supersede", "claim_old_limit"];
    let run = ws.propose("", &flags);
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert!(
        run.stdout
            .contains("priority_above_cap: claim=claim_old_limit priority=P0 cap=P1"),
        "{}",
        run.stdout
    );
    let id = ws.record("", &flags);
    let refused = ws.run(&["approve", "--proposal", &id, "--by", "alice"], "");
    assert_eq!(refused.code, 2, "{}", refused.stdout);
    ws.write_through("", &flags, &["--allow-priority", "P0"]);
    assert!(ws.read("spec.reqspec").contains("  status superseded\n"));
}

/// A record whose list of retired claims was edited is not applied: the text
/// to write is then not the text that was checked.
#[test]
fn apply_refuses_a_record_with_an_edited_supersede_list() {
    for edit in ["", "superseded-claim: claim_other alice\n"] {
        let ws = Workspace::new(&base());
        let id = ws.record("", &["--supersede", "claim_old_limit"]);
        let approved = ws.run(&["approve", "--proposal", &id, "--by", "alice"], "");
        let token = approved.stdout.lines().next().expect("token");
        let path = format!(".hueraki/store/proposals/{id}.proposal");
        let line = "superseded-claim: claim_old_limit omar\n";
        ws.write(&path, &ws.read(&path).replace(line, edit));
        let run = ws.run(&["apply", "--proposal", &id, "--token-stdin"], token);
        assert_eq!(run.code, 2, "{}", run.stdout);
        assert!(
            run.stderr
                .contains("does not have the digest the proposal recorded"),
            "{}",
            run.stderr
        );
        assert_eq!(ws.read("spec.reqspec"), base());
    }
}

/// With an overlay spec one proposal writes one file: a claim of the other
/// file is refused, and `--into` picks the file.
#[test]
fn supersede_with_an_overlay_spec_writes_the_file_of_the_claim() {
    let ws = Workspace::new(&base());
    let overlay = format!(
        "extends \"shop\"\n{}",
        claim("inner", "omar", "", 7).replace("cart.limit", "cart.weight")
    );
    ws.write("overlay.reqspec", &overlay);
    let layer = ["--overlay-spec", "overlay.reqspec"];
    for (id, into, file) in [
        ("claim_inner", "public", "public"),
        ("claim_old_limit", "overlay", "overlay"),
    ] {
        let run = ws.propose(
            "",
            &[&layer[..], &["--into", into, "--supersede", id]].concat(),
        );
        assert_eq!(run.code, 2, "{}", run.stdout);
        let message = format!("this proposal writes the {file} spec, and the claim is in");
        assert!(run.stderr.contains(&message), "{}", run.stderr);
    }

    let new = claim("inner_new", "omar", "", 8).replace("cart.limit", "cart.weight");
    ws.write_through(
        &new,
        &[
            &layer[..],
            &["--into", "overlay", "--supersede", "claim_inner"],
        ]
        .concat(),
        &[],
    );
    assert_eq!(ws.read("spec.reqspec"), base());
    let retired = overlay.replace("  source note\n", "  source note\n  status superseded\n");
    assert_eq!(ws.read("overlay.reqspec"), format!("{retired}{new}"));

    let new = claim("new_limit", "alice", "", 20);
    ws.write_through(
        &new,
        &[&layer[..], &["--supersede", "claim_old_limit"]].concat(),
        &[],
    );
    assert!(ws.read("spec.reqspec").ends_with(&new));
    assert_eq!(
        ws.read("overlay.reqspec"),
        format!(
            "{retired}{new2}",
            new2 = claim("inner_new", "omar", "", 8).replace("cart.limit", "cart.weight")
        )
    );
}

/// A key covers the retired claims: a retry stores nothing new, and the same
/// key with another claim is refused.
#[test]
fn supersede_is_part_of_the_idempotent_call() {
    let ws = Workspace::new(&base());
    let call = |id: &str| {
        ws.propose(
            "",
            &[
                "--record",
                "--supersede",
                id,
                "--idempotency-key",
                "retire-0001",
            ],
        )
    };
    assert_eq!(call("claim_old_limit").code, 0);
    let stored = ws.proposals();
    let again = call("claim_old_limit");
    assert_eq!(again.code, 0);
    assert!(again.stdout.contains("replayed=true"), "{}", again.stdout);
    assert_eq!(call("claim_other").code, 2);
    assert_eq!(ws.proposals(), stored);
}

/// The MCP `propose` tool takes `supersede`, in both of its forms.
#[test]
fn claim_mcp_propose_takes_supersede() {
    let ws = Workspace::new(&base());
    let call = |extra: &str| {
        let line = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"propose","arguments":{{"spec":"spec.reqspec","fragment":"","idempotency_key":"retire-0002","supersede":["claim_old_limit"]{extra}}}}}}}"#
        );
        // The envelope is a JSON text inside the answer.
        let answer = ws.run(&["mcp"], &format!("{line}\n")).stdout;
        answer.replace("\\\"", "\"")
    };
    let named = r#""superseded_claims":[{"claim":"claim_old_limit","owner":"omar"}]"#;
    let strict = call(r#","strict_names":true"#);
    assert!(strict.contains(named), "{strict}");
    assert_eq!(ws.proposals(), 0);
    let stored = call("");
    assert!(stored.contains(named), "{stored}");
    assert!(stored.contains(r#""next":["approve"]"#), "{stored}");
    assert_eq!(ws.proposals(), 2, "one record and one fragment");
}
