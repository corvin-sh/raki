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

    /// How many files `proposals/` holds.
    fn proposals(&self) -> usize {
        std::fs::read_dir(self.0.join(".hueraki/store/proposals")).map_or(0, Iterator::count)
    }

    /// Record, approve and apply; every step must succeed. Returns the
    /// stdout of the approve step.
    fn write_through(&self, fragment: &str, flags: &[&str], allow: &[&str]) -> String {
        let id = self.record(fragment, flags);
        let mut args = vec!["approve", "--proposal", &id, "--by", "alice"];
        // The approver confirms each claim the call retires.
        for pair in flags.windows(2).filter(|pair| pair[0] == "--supersede") {
            args.extend(["--retire", pair[1]]);
        }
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

/// `approve` is refused, and writes nothing, until the call names each claim
/// the proposal retires, also for a claim of equal priority. A claim that it
/// does not retire is a usage error. The approval record keeps the list.
#[test]
fn claim_approve_needs_each_retired_claim_confirmed() {
    let ws = Workspace::new(&base());
    let id = ws.record(
        &claim("new_limit", "alice", "", 20),
        &[
            "--supersede",
            "claim_old_limit",
            "--supersede",
            "claim_other",
        ],
    );
    let stored = ws.proposals();
    let approve = |more: &[&str]| {
        let call = ["approve", "--proposal", &id, "--by", "alice"];
        ws.run(&[&call[..], more].concat(), "")
    };
    let bare = approve(&["--format", "json"]);
    assert_eq!(bare.code, 2, "{}", bare.stdout);
    for part in [
        r#""status":"not_permitted""#,
        r#""unconfirmed_claims":[{"claim":"claim_old_limit","owner":"omar"},{"claim":"claim_other","owner":"alice"}]"#,
        r#""next":["approve","propose"]"#,
    ] {
        assert!(bare.stdout.contains(part), "{part}: {}", bare.stdout);
    }
    let half = approve(&["--retire", "claim_old_limit"]);
    assert_eq!(half.code, 2);
    assert!(
        half.stderr.contains("confirmed: claim_other (owner alice)"),
        "{}",
        half.stderr
    );
    let both = ["--retire", "claim_other", "--retire", "claim_old_limit"];
    for (more, message) in [
        ("claim_new_limit", "the proposal does not retire that claim"),
        ("claim_other", "more than once"),
    ] {
        let run = approve(&[&both[..], &["--retire", more, "--format", "json"]].concat());
        assert_eq!(run.code, 2, "{more}");
        assert!(run.stdout.contains(r#""status":"usage_error""#));
        assert!(run.stderr.contains(message), "{}", run.stderr);
    }
    assert_eq!(ws.proposals(), stored, "a refusal wrote a file");

    assert_eq!(approve(&both).code, 0);
    let approval = ws.read(&format!(".hueraki/store/proposals/{id}.approval"));
    assert!(
        approval.ends_with(
            "retire-confirmed: claim_old_limit omar\nretire-confirmed: claim_other alice\n"
        ),
        "{approval}"
    );

    // A proposal that retires nothing takes no `--retire`.
    let id = ws.record(&claim("free", "alice", "", 10), &[]);
    let call = ["approve", "--proposal", &id, "--by", "alice"];
    let run = ws.run(&[&call[..], &["--retire", "claim_other"]].concat(), "");
    assert_eq!(run.code, 2);
    assert_eq!(ws.run(&call, "").code, 0);
}

/// Retiring a claim that a contribution guard names can change the winner
/// between two claims that stay. `propose` reports it and keeps its status.
#[test]
fn claim_propose_supersede_reports_changed_outcomes() {
    let spec = format!(
        "{HEAD}objective speed maximize\ncontribution fast make speed when gate=accepted\n{}{}{}",
        claim("fast", "alice", "", 10),
        claim("slow", "omar", "", 20),
        claim("gate", "omar", "", 1).replace("cart.limit", "cart.gate"),
    );
    let ws = Workspace::new(&spec);
    let run = ws.propose("", &["--supersede", "claim_gate"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(
        run.stderr
            .contains("claims=claim_fast,claim_slow winner_before=claim_fast winner_after=-:"),
        "{}",
        run.stderr
    );
    let json = ws.propose("", &["--supersede", "claim_gate", "--format", "json"]);
    for part in [
        r#""changed_outcomes":[{"conflict":"conflict_"#,
        r#""claims":["claim_fast","claim_slow"],"winner_before":"claim_fast","winner_after":null}]"#,
    ] {
        assert!(json.stdout.contains(part), "{}", json.stdout);
    }
    // The candidate can change the winner too; the line names no cause.
    let guarded = "contribution fast make speed when gate=accepted\n";
    let ws = Workspace::new(&spec.replace(guarded, ""));
    let run = ws.propose(
        "contribution fast make speed\n",
        &["--supersede", "claim_gate"],
    );
    assert!(
        run.stderr.contains(
            "winner_before=- winner_after=claim_fast: this proposal changes which of these \
             claims wins"
        ),
        "{}",
        run.stderr
    );
    // Retiring a side of the conflict ends it: no outcome changed.
    let ws = Workspace::new(&spec);
    let run = ws.propose("", &["--supersede", "claim_slow", "--format", "json"]);
    assert!(!run.stdout.contains("changed_outcomes"), "{}", run.stdout);
}

/// The report does not depend on where the retired claim stands: a new
/// `status` line moves the claims below it, and the conflicts stay the same
/// ones. A conflict that only moved is an existing one, not a new one.
#[test]
fn changed_outcomes_are_found_wherever_the_retired_claim_stands() {
    let intro =
        "objective speed maximize\ncontribution fast make speed when gate=accepted\n".to_owned();
    let sides = [
        claim("fast", "alice", "", 10),
        claim("slow", "omar", "", 20),
        // A conflict between two claims that keeps its outcome.
        claim("low", "alice", "", 1).replace("cart.limit", "cart.size"),
        claim("high", "omar", "", 2).replace("cart.limit", "cart.size"),
    ];
    let wanted = r#""claims":["claim_fast","claim_slow"],"winner_before":"claim_fast","winner_after":null}]"#;
    let check = |ws: &Workspace, flags: &[&str], case: &str| {
        let retire = ["--supersede", "claim_gate", "--format", "json"];
        let run = ws.propose("", &[&retire, flags].concat());
        assert_eq!(run.code, 0, "{case}: {}{}", run.stdout, run.stderr);
        assert!(run.stdout.contains(wanted), "{case}: {}", run.stdout);
        assert_eq!(run.stderr.matches("outcome changed:").count(), 1, "{case}");
        for count in [
            r#""conflicts":0,"resolved":0,"escalated":0"#,
            r#""existing_conflicts":2"#,
        ] {
            assert!(run.stdout.contains(count), "{case}: {}", run.stdout);
        }
        // The id is the one `raki conflicts` gives for the spec as it is.
        let (_, rest) = run.stdout.split_once(r#"[{"conflict":""#).expect("id");
        let id = rest.split('"').next().expect("id").to_owned();
        let mut args = vec!["conflicts", "spec.reqspec"];
        args.extend(flags);
        let now = ws.run(&args, "");
        assert!(now.stdout.contains(&id), "{case}: {id}: {}", now.stdout);
    };
    for status in ["", "  status accepted\n"] {
        let gate = claim("gate", "omar", status, 1).replace("cart.limit", "cart.gate");
        for place in 0..=sides.len() {
            let mut claims = sides.to_vec();
            claims.insert(place, gate.clone());
            let case = format!("gate at {place}, status {status:?}");
            let ws = Workspace::new(&format!("{HEAD}{intro}{}", claims.concat()));
            check(&ws, &[], &case);
        }
        // The retired claim is in the public file, the conflicts are in the
        // overlay spec.
        let ws = Workspace::new(&format!("{HEAD}{gate}"));
        ws.write(
            "overlay.reqspec",
            &format!("extends \"shop\"\n{intro}{}", sides.concat()),
        );
        let layer = ["--overlay-spec", "overlay.reqspec"];
        check(&ws, &layer, &format!("overlay, status {status:?}"));
    }
}

/// A new claim that conflicts is counted as introduced, and a conflict of
/// the spec that only moved as existing.
#[test]
fn a_moved_conflict_is_not_counted_as_introduced() {
    let spec = format!(
        "{HEAD}{}{}{}",
        claim("gate", "omar", "", 1).replace("cart.limit", "cart.gate"),
        claim("fast", "alice", "", 10),
        claim("slow", "omar", "", 10).replace("== 10", "== 20"),
    );
    let ws = Workspace::new(&spec);
    let new = claim("new_gate", "alice", "", 2).replace("cart.limit", "cart.gate");
    let run = ws.propose(&new, &["--supersede", "claim_gate"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let line = "ok: introduced=0 resolved=0 escalated=0 existing=1\n";
    assert!(run.stdout.contains(line), "{}", run.stdout);
    let run = ws.propose(&new, &["--supersede", "claim_fast"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert!(run.stdout.contains("introduced=1"), "{}", run.stdout);
    assert!(run.stdout.contains("existing=0"), "{}", run.stdout);
}

/// The names of a retired claim stay known: its replacement passes
/// `--strict-names` when no other claim used the attribute.
#[test]
fn supersede_keeps_the_names_of_the_retired_claim_known() {
    let ws = Workspace::new(&base());
    let run = ws.propose(
        &claim("new_limit", "alice", "", 20),
        &["--supersede", "claim_old_limit", "--strict-names"],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(!run.stderr.contains("name warning"), "{}", run.stderr);

    // Under a declared term too: `days` is known only because the retired
    // claim uses it. A name that neither the term nor a claim has still fails.
    let under_term = |name: &str, attribute: &str, limit: u32| {
        claim(name, "alice", "", limit)
            .replace("subject shop.cart", "forall c : shop.Coupon")
            .replace("cart.limit", &format!("c.{attribute}"))
    };
    let ws = Workspace::new(&format!(
        "{HEAD}\nterm Coupon owner alice \"A code that lowers a price.\"\n  attr uses : Integer\n{}",
        under_term("old_days", "days", 30)
    ));
    let flags = ["--supersede", "claim_old_days", "--strict-names"];
    for attribute in ["days", "uses"] {
        let run = ws.propose(&under_term("new_rule", attribute, 14), &flags);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        assert!(!run.stderr.contains("name warning"), "{}", run.stderr);
    }
    let run = ws.propose(&under_term("new_rule", "dayz", 14), &flags);
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    let text = "attribute \"dayz\" is not declared on term \"Coupon\"; declared: uses";
    assert!(run.stderr.contains(text), "{}", run.stderr);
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
    let approve = ["approve", "--proposal", &id, "--by", "alice"];
    let refused = ws.run(
        &[&approve[..], &["--retire", "claim_old_limit"]].concat(),
        "",
    );
    assert_eq!(refused.code, 2, "{}", refused.stdout);
    assert!(
        refused.stderr.contains("above the cap"),
        "{}",
        refused.stderr
    );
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
        let approve = ["approve", "--proposal", &id, "--by", "alice"];
        let approved = ws.run(
            &[&approve[..], &["--retire", "claim_old_limit"]].concat(),
            "",
        );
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

/// `apply` retires what the approver confirmed: an approval record whose
/// `retire-confirmed` lines are not the list of the proposal is refused.
#[test]
fn apply_refuses_an_approval_that_confirms_other_claims() {
    let line = "retire-confirmed: claim_old_limit omar\n";
    let more = format!("{line}retire-confirmed: claim_other alice\n");
    for edit in ["", "retire-confirmed: claim_other alice\n", more.as_str()] {
        let ws = Workspace::new(&base());
        let id = ws.record("", &["--supersede", "claim_old_limit"]);
        let approve = ["approve", "--proposal", &id, "--by", "alice"];
        let approved = ws.run(
            &[&approve[..], &["--retire", "claim_old_limit"]].concat(),
            "",
        );
        let token = approved.stdout.lines().next().expect("token");
        let path = format!(".hueraki/store/proposals/{id}.approval");
        let record = ws.read(&path);
        assert!(record.contains(line), "{record}");
        ws.write(&path, &record.replace(line, edit));
        let run = ws.run(&["apply", "--proposal", &id, "--token-stdin"], token);
        assert_eq!(run.code, 2, "{}", run.stdout);
        assert!(
            run.stderr
                .contains("not the claims that the proposal retires"),
            "{}",
            run.stderr
        );
        assert_eq!(ws.read("spec.reqspec"), base());

        // With the record as `approve` wrote it the same token applies.
        ws.write(&path, &record);
        let run = ws.run(&["apply", "--proposal", &id, "--token-stdin"], token);
        assert_eq!(run.code, 0, "{}", run.stderr);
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

/// The MCP `approve` tool takes `retire`. Without it the refusal names the
/// claims and their owners, for the agent to put before the person.
#[test]
fn claim_mcp_approve_takes_retire() {
    let ws = Workspace::new(&base());
    let id = ws.record("", &["--supersede", "claim_old_limit"]);
    let stored = ws.proposals();
    let call = |key: &str, extra: &str| {
        let line = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"approve","arguments":{{"proposal":"{id}","by":"alice","idempotency_key":"{key}"{extra}}}}}}}"#
        );
        let answer = ws.run(&["mcp"], &format!("{line}\n")).stdout;
        answer.replace("\\\"", "\"")
    };
    let bare = call("retire-0003", "");
    for part in [
        r#""status":"not_permitted""#,
        r#""unconfirmed_claims":[{"claim":"claim_old_limit","owner":"omar"}]"#,
    ] {
        assert!(bare.contains(part), "{bare}");
    }
    let wrong = call("retire-0004", r#","retire":["claim_other"]"#);
    assert!(wrong.contains("does not retire that claim"), "{wrong}");
    assert_eq!(ws.proposals(), stored, "a refusal wrote a file");
    let done = call("retire-0005", r#","retire":["claim_old_limit"]"#);
    assert!(done.contains(r#""status":"approved""#), "{done}");
}
