//! Process tests for ADR-0036: a fragment adds `attr` lines to a term of the
//! spec through `propose`, `approve` and `apply`, and the owner of the term
//! is the one who approves.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! in a temp directory of its own. No external test crates.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// A temp directory with `flow.reqspec`, removed on drop.
struct Workspace(PathBuf);

impl Workspace {
    fn new(spec: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-term-extension-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(dir.join(".hueraki/store")).expect("create temp dir");
        let ws = Workspace(dir);
        ws.write("flow.reqspec", spec);
        ws.write("m.md", "# memo\nline two\nline three\n");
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

    /// `raki propose flow.reqspec --claims <name> <flags>` with the file
    /// `name` holding `fragment`.
    fn propose(&self, name: &str, fragment: &str, flags: &[&str]) -> Run {
        self.write(name, fragment);
        let mut args = vec!["propose", "flow.reqspec", "--claims", name];
        args.extend(flags);
        self.run(&args, "")
    }

    /// `raki propose --record`, which must store a proposal; its id.
    fn record(&self, name: &str, fragment: &str, flags: &[&str]) -> String {
        let run = self.propose(name, fragment, &[&["--record"], flags].concat());
        assert_eq!(run.code, 0, "{run:?}");
        proposal_id(&run)
    }

    fn approve(&self, id: &str, by: &str) -> Run {
        self.run(&["approve", "--proposal", id, "--by", by], "")
    }

    /// Approve as `by` and apply; both steps must succeed.
    fn approve_and_apply(&self, id: &str, by: &str) {
        let approved = self.approve(id, by);
        assert_eq!(approved.code, 0, "{approved:?}");
        let token = approved.stdout.lines().next().expect("token");
        let applied = self.run(&["apply", "--proposal", id, "--token-stdin"], token);
        assert_eq!(applied.code, 0, "{applied:?}");
    }

    /// Every file of the store, by name, with its bytes.
    fn store(&self) -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        let mut dirs = vec![self.0.join(".hueraki/store")];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).expect("read store") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    let bytes = std::fs::read(&path).expect("read store file");
                    files.insert(path.to_string_lossy().into_owned(), bytes);
                }
            }
        }
        files
    }

    /// The names of the stored proposal files that end with `suffix`.
    fn proposal_files(&self, suffix: &str) -> Vec<String> {
        self.store()
            .into_keys()
            .filter(|name| name.contains("/proposals/") && name.ends_with(suffix))
            .collect()
    }

    /// A refused `propose --record`: exit 1, the claims file heading, the
    /// line `message`, and nothing new in the store.
    fn assert_refused(&self, name: &str, fragment: &str, flags: &[&str], message: &str) {
        let stored = self.store();
        let run = self.propose(name, fragment, &[&["--record"], flags].concat());
        assert_eq!(run.code, 1, "{run:?}");
        assert!(
            run.stderr
                .contains(&format!("invalid ReqSpec claims file: {name}\n")),
            "{run:?}"
        );
        assert!(run.stderr.contains(&format!("{message}\n")), "{run:?}");
        assert!(
            run.stderr
                .contains("raki propose: no proposal was stored\n"),
            "{run:?}"
        );
        assert!(!run.stdout.contains("proposal="), "{run:?}");
        assert_eq!(self.store(), stored, "{run:?}");
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The id of the proposal that `run` stored.
fn proposal_id(run: &Run) -> String {
    run.stdout
        .lines()
        .find_map(|line| line.strip_prefix("proposal="))
        .unwrap_or_else(|| panic!("no proposal: {run:?}"))
        .to_owned()
}

/// The base spec of the issue: the term `ResetLink` of `sam` at line 16,
/// with one attribute, and one claim on it.
const FLOW: &str = r#"module accounts
# the accounts of the shop

person sam {
  email = "sam@example.com"
}

person rita {
  email = "rita@example.com"
}

priority P1 = 1

source memo = markdown("m.md") lines 1..3

term ResetLink owner sam "A link sent by email that lets a user set a new password."
  attr valid_minutes : Integer

requirement reset_link_expires
  owner sam
  priority P1
  source memo
{
  forall l : accounts.ResetLink
  must l.valid_minutes <= 30
}
"#;

const HEADER: &str =
    "term ResetLink owner sam \"A link sent by email that lets a user set a new password.\"\n";

/// `f4.txt` of the issue, with `sam` as the owner.
fn f4() -> String {
    format!("{HEADER}  attr valid_hours : Integer\n")
}

fn count(text: &str, needle: &str) -> usize {
    text.matches(needle).count()
}

#[test]
fn the_flow_of_the_issue_adds_an_attribute_to_the_term_of_its_owner() {
    let ws = Workspace::new(FLOW);
    // Without --record the fragment is reported ok and nothing is written.
    let dry = ws.propose("f4.txt", &f4(), &[]);
    assert_eq!(dry.code, 0, "{dry:?}");
    assert!(dry.stdout.contains("ok: introduced=0"), "{dry:?}");
    assert!(ws.proposal_files("").is_empty());
    assert_eq!(ws.read("flow.reqspec"), FLOW);

    let id = ws.record("f4.txt", &f4(), &[]);
    let stored = ws.store();

    // Another declared person and a value that names nobody are refused,
    // with no token, and the store keeps every byte.
    for by in ["rita", "rita@example.com", "stranger"] {
        let refused = ws.approve(&id, by);
        assert_eq!(refused.code, 2, "{refused:?}");
        assert_eq!(refused.stdout, "", "{refused:?}");
        assert_eq!(
            refused.stderr,
            format!(
                "raki approve: proposal {id} declares or extends term \"ResetLink\" of owner \
                 `sam`: only that person approves it, and --by `{by}` does not name that \
                 person; nothing was written\nraki approve: next: approve\n"
            )
        );
        assert_eq!(ws.store(), stored, "the store changed for --by {by}");
    }
    let json = ws.run(
        &[
            "approve",
            "--proposal",
            &id,
            "--by",
            "rita",
            "--format",
            "json",
        ],
        "",
    );
    assert_eq!(json.code, 2, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"not_permitted\""),
        "{json:?}"
    );
    assert_eq!(ws.store(), stored);

    ws.approve_and_apply(&id, "sam");
    let spec = ws.read("flow.reqspec");
    assert_eq!(
        spec,
        FLOW.replace(
            "  attr valid_minutes : Integer\n",
            "  attr valid_minutes : Integer\n  attr valid_hours : Integer\n"
        )
    );
    assert_eq!(count(&spec, "term ResetLink"), 1);
    let approval = ws.read(&ws.proposal_files(".approval")[0]);
    assert!(approval.contains("approved-by: sam\n"), "{approval}");

    let check = ws.run(&["check", "flow.reqspec", "--format", "json"], "");
    assert_eq!(check.code, 0, "{check:?}");
    assert!(
        check.stdout.contains(
            "\"term_declarations\":[{\"name\":\"ResetLink\",\"owner\":\"sam\",\
             \"definition\":\"A link sent by email that lets a user set a new password.\",\
             \"attributes\":[{\"name\":\"valid_minutes\",\"type\":\"Integer\",\"allowed\":[]},\
             {\"name\":\"valid_hours\",\"type\":\"Integer\",\"allowed\":[]}]}]"
        ),
        "{check:?}"
    );
    assert!(check.stdout.contains("\"terms\":1"), "{check:?}");
}

#[test]
fn the_owner_approves_by_declared_email_and_the_record_holds_the_alias() {
    let ws = Workspace::new(FLOW);
    let id = ws.record("f4.txt", &f4(), &[]);
    ws.approve_and_apply(&id, "sam@example.com");
    let approval = ws.read(&ws.proposal_files(".approval")[0]);
    assert!(approval.contains("approved-by: sam\n"), "{approval}");
}

#[test]
fn the_owner_approves_by_an_email_that_another_person_has_too() {
    let rita = "person rita {\n  email = \"sam@example.com\"\n}\n";
    let ws = Workspace::new(&FLOW.replace("rita@example.com", "sam@example.com"));
    let id = ws.record("f4.txt", &f4(), &[]);
    let refused = ws.approve(&id, "rita");
    assert_eq!(refused.code, 2, "{refused:?}");
    ws.approve_and_apply(&id, "sam@example.com");
    let approval = ws.read(&ws.proposal_files(".approval")[0]);
    assert!(approval.contains("approved-by: sam\n"), "{approval}");

    // The owner is found in the overlay file behind a public person.
    let ws = Workspace::new(&format!("module accounts\n{rita}"));
    ws.write(
        "overlay.reqspec",
        "extends \"accounts\"\nperson sam {\n  email = \"sam@example.com\"\n}\n",
    );
    let id = ws.record("f4.txt", &f4(), &LAYER);
    ws.approve_and_apply(&id, "sam@example.com");
    let approval = ws.read(&ws.proposal_files(".approval")[0]);
    assert!(approval.contains("approved-by: sam\n"), "{approval}");
}

/// The id of the one conflict line in `stdout`.
fn conflict_id(run: &Run) -> String {
    let ids: Vec<&str> = run
        .stdout
        .split([' ', '='])
        .filter(|word| word.starts_with("conflict_numeric_"))
        .collect();
    assert_eq!(ids.len(), 1, "{run:?}");
    ids[0].to_owned()
}

#[test]
fn an_extension_is_judged_on_the_text_apply_writes() {
    let fragment = format!(
        "{}\nrequirement reset_link_lasts\n  owner sam\n  priority P1\n  source memo\n{{\n  \
         forall l : accounts.ResetLink\n  must l.valid_minutes >= 60\n}}\n",
        f4()
    );
    // For the public spec, alone and with an overlay spec beside it.
    for layer in [&[][..], &LAYER[..2]] {
        let ws = Workspace::new(FLOW);
        ws.write("overlay.reqspec", OVERLAY);
        let run = ws.propose("f.txt", &fragment, &[&["--record"], layer].concat());
        assert_eq!(run.code, 1, "{run:?}");
        let proposed = conflict_id(&run);
        let id = proposal_id(&run);
        let resolve = format!("{proposed}=claim_reset_link_lasts");
        let approved = ws.run(
            &[
                "approve",
                "--proposal",
                &id,
                "--by",
                "sam",
                "--resolve",
                &resolve,
            ],
            "",
        );
        assert_eq!(approved.code, 0, "{approved:?}");
        let token = approved.stdout.lines().next().expect("token");
        let applied = ws.run(&["apply", "--proposal", &id, "--token-stdin"], token);
        assert_eq!(applied.code, 0, "{applied:?}");
        assert_eq!(ws.read("overlay.reqspec"), OVERLAY);
        // The written spec has the conflict under the id `propose` printed.
        let conflicts = ws.run(&[&["conflicts", "flow.reqspec"], layer].concat(), "");
        assert_eq!(conflict_id(&conflicts), proposed);
    }
}

#[test]
fn an_extension_with_a_claim_keeps_one_block_and_appends_the_claim() {
    let ws = Workspace::new(FLOW);
    let claim = "\nrequirement reset_link_hours\n  owner sam\n  priority P1\n  source memo\n{\n  forall l : accounts.ResetLink\n  must l.valid_hours <= 1\n}\n";
    let fragment =
        format!("{HEADER}  # in hours\n  attr valid_hours : Integer\n  attr used : Bool\n{claim}");
    let id = ws.record("f.txt", &fragment, &[]);
    let record = ws.read(&ws.proposal_files(".proposal")[0]);
    ws.approve_and_apply(&id, "sam");
    let spec = ws.read("flow.reqspec");
    // The comment moves with the `attr` lines; the header is not written;
    // the claim is appended.
    let expected = format!(
        "{}{claim}",
        FLOW.replace(
            "  attr valid_minutes : Integer\n",
            "  attr valid_minutes : Integer\n  # in hours\n  attr valid_hours : Integer\n  attr used : Bool\n"
        )
    );
    assert_eq!(spec, expected);
    assert_eq!(count(&spec, "term ResetLink"), 1);
    // The written text is the candidate whose digest the proposal recorded.
    let applied = ws.read(&ws.proposal_files(".applied")[0]);
    let digest = |text: &str, key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key))
            .expect("digest line")
            .to_owned()
    };
    assert_eq!(
        digest(&record, "candidate-sha256: "),
        digest(&applied, "new-spec-sha256: ")
    );
    let check = ws.run(&["check", "flow.reqspec"], "");
    assert_eq!(
        check.stdout,
        "ok: module=accounts people=2 sources=1 segments=1 claims=2 terms=1 enums=0\n"
    );
}

#[test]
fn a_header_that_differs_is_refused_with_the_file_and_line_of_both() {
    let ws = Workspace::new(FLOW);
    ws.assert_refused(
        "f4.txt",
        "term ResetLink owner rita \"A link sent by email that lets a user set a new password.\"\n  attr valid_hours : Integer\n",
        &[],
        "line 1: duplicate term \"ResetLink\" (first at line 16 of flow.reqspec, repeated at line 1 of f4.txt): the owner differs",
    );
    ws.assert_refused(
        "f5.txt",
        "# a comment\nterm ResetLink owner sam \"A link.\"\n  attr valid_hours : Integer\n",
        &[],
        "line 2: duplicate term \"ResetLink\" (first at line 16 of flow.reqspec, repeated at line 2 of f5.txt): the definition differs",
    );
    ws.assert_refused(
        "f6.txt",
        "term ResetLink owner rita \"A link.\"\n  attr valid_hours : Integer\n",
        &[],
        "line 1: duplicate term \"ResetLink\" (first at line 16 of flow.reqspec, repeated at line 1 of f6.txt): the owner and the definition differ",
    );
    // The JSON form has the status of every parse error of a fragment.
    let json = ws.propose("f6.txt", &ws.read("f6.txt"), &["--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"parse_error\""),
        "{json:?}"
    );
    assert!(json.stdout.contains("the owner and the definition differ"));
    assert_eq!(ws.read("flow.reqspec"), FLOW);
}

#[test]
fn an_attribute_the_term_has_is_refused() {
    let ws = Workspace::new(FLOW);
    ws.assert_refused(
        "f.txt",
        &format!("{HEADER}  attr valid_minutes : Integer\n"),
        &[],
        "line 2: duplicate attribute \"valid_minutes\" of term \"ResetLink\" (first at line 17 of flow.reqspec)",
    );
    // Twice in the fragment: the first line is one of the fragment.
    ws.assert_refused(
        "g.txt",
        &format!("{HEADER}  attr valid_hours : Integer\n  attr valid_hours : Bool\n"),
        &[],
        "line 3: duplicate attribute \"valid_hours\" of term \"ResetLink\" (first at line 2)",
    );
    // An undeclared type has the diagnostic of every `attr` line.
    ws.assert_refused(
        "h.txt",
        &format!("{HEADER}  attr state : LinkState\n"),
        &[],
        "line 2: unknown type \"LinkState\" of attr \"state\" in term \"ResetLink\" (expected Bool, Integer, Float, String, List, Map or a declared enum)",
    );
    // A repeated header that adds nothing.
    ws.assert_refused(
        "i.txt",
        HEADER,
        &[],
        "line 1: duplicate term \"ResetLink\" (first at line 16 of flow.reqspec, repeated at line 1 of i.txt): the header is repeated without an `attr` line",
    );
    // Two blocks of the term in one fragment.
    ws.assert_refused(
        "j.txt",
        &format!("{HEADER}  attr a : Bool\n{HEADER}  attr b : Bool\n"),
        &[],
        "line 3: duplicate term \"ResetLink\" (first at line 1)",
    );
}

#[test]
fn a_leading_attr_line_is_never_read_into_the_last_term_of_the_spec() {
    // The spec ends in a term block: with comments and blank lines after
    // it, and with nothing after it.
    for tail in ["\n# the end\n\n", "", "\n"] {
        let spec = format!(
            "module accounts\nperson sam {{\n  email = \"sam@example.com\"\n}}\nperson rita {{\n  email = \"rita@example.com\"\n}}\nterm ResetLink owner sam \"A link.\"\n  attr valid_minutes : Integer{tail}"
        );
        let ws = Workspace::new(&spec);
        for fragment in ["attr sneaky : Integer\n", "\n  attr sneaky : Integer\n"] {
            let line = fragment.lines().count();
            ws.assert_refused(
                "f.txt",
                fragment,
                &[],
                &format!("line {line}: `attr` line outside a term"),
            );
        }
        assert_eq!(ws.read("flow.reqspec"), spec);
        // With its header the same line is an extension.
        let id = ws.record(
            "g.txt",
            "term ResetLink owner sam \"A link.\"\n  attr sneaky : Integer\n",
            &[],
        );
        assert_eq!(ws.approve(&id, "rita").code, 2);
        ws.approve_and_apply(&id, "sam");
        let written = ws.read("flow.reqspec");
        assert_eq!(count(&written, "term ResetLink"), 1, "{written}");
        assert!(
            written.contains("  attr valid_minutes : Integer\n  attr sneaky : Integer\n"),
            "{written:?}"
        );
        assert_eq!(ws.run(&["check", "flow.reqspec"], "").code, 0);
    }
}

#[test]
fn a_new_term_with_its_claim_is_approved_by_the_owner_its_header_names() {
    let ws = Workspace::new(FLOW);
    let fragment = "term Session owner rita \"The time a user stays signed in.\"\n  attr valid_hours : Integer\n\nrequirement session_lives_a_day\n  owner rita\n  priority P1\n  source memo\n{\n  forall s : accounts.Session\n  must s.valid_hours <= 24\n}\n";
    let run = ws.propose("f1.txt", fragment, &["--record"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stdout.starts_with(
            "proposed: module=accounts claims=claim_session_lives_a_day\nok: introduced=0 resolved=0 escalated=0 existing=0\nproposal=prop-"
        ),
        "{run:?}"
    );
    let id = ws.proposal_files(".proposal")[0]
        .rsplit('/')
        .next()
        .and_then(|name| name.strip_suffix(".proposal"))
        .expect("id")
        .to_owned();
    let stored = ws.store();
    // The owner of another term is not the owner of this one.
    for by in ["sam", "stranger"] {
        let refused = ws.approve(&id, by);
        assert_eq!(refused.code, 2, "{refused:?}");
        assert!(
            refused
                .stderr
                .contains("declares or extends term \"Session\" of owner `rita`"),
            "{refused:?}"
        );
        assert_eq!(ws.store(), stored);
    }
    ws.approve_and_apply(&id, "rita");
    // The term block is appended before its claim, as the fragment has it.
    assert_eq!(ws.read("flow.reqspec"), format!("{FLOW}{fragment}"));
    let check = ws.run(&["check", "flow.reqspec"], "");
    assert_eq!(
        check.stdout,
        "ok: module=accounts people=2 sources=1 segments=1 claims=2 terms=2 enums=0\n"
    );
    for suffix in [".fragment", ".proposal", ".approval", ".applied"] {
        assert_eq!(ws.proposal_files(suffix).len(), 1, "{suffix}");
    }
    let approval = ws.read(&ws.proposal_files(".approval")[0]);
    assert!(approval.contains("approved-by: rita\n"), "{approval}");
}

#[test]
fn terms_of_two_owners_in_one_fragment_are_refused() {
    let ws = Workspace::new(FLOW);
    ws.assert_refused(
        "f.txt",
        &format!("{HEADER}  attr valid_hours : Integer\nterm Session owner rita \"A session.\"\n"),
        &[],
        "line 3: the claims file declares or extends terms of more than one owner (term \"ResetLink\" of `sam`, term \"Session\" of `rita`): a proposal has one approver, propose them apart",
    );
    // Two terms of one owner are one proposal.
    let id = ws.record(
        "g.txt",
        &format!("{HEADER}  attr valid_hours : Integer\nterm Session owner sam \"A session.\"\n"),
        &[],
    );
    ws.approve_and_apply(&id, "sam");
    assert_eq!(
        ws.run(&["check", "flow.reqspec"], "").stdout,
        "ok: module=accounts people=2 sources=1 segments=1 claims=1 terms=2 enums=0\n"
    );
}

#[test]
fn a_person_the_fragment_declares_approves_the_term_it_owns() {
    let ws = Workspace::new(FLOW);
    let fragment =
        "person zoe {\n  email = \"zoe@example.com\"\n}\nterm Badge owner zoe \"A badge.\"\n";
    for by in ["zoe", "zoe@example.com"] {
        let id = ws.record("f.txt", &format!("# {by}\n{fragment}"), &[]);
        let refused = ws.approve(&id, "sam");
        assert_eq!(refused.code, 2, "{refused:?}");
        let approved = ws.approve(&id, by);
        assert_eq!(approved.code, 0, "{approved:?}");
        assert!(approved.stdout.contains("approved_by=zoe "), "{approved:?}");
        assert_eq!(approved.stderr, "", "{approved:?}");
    }
}

#[test]
fn approve_refuses_a_swapped_fragment_file_before_it_reads_the_owner() {
    let ws = Workspace::new(FLOW);
    let id = ws.record("f4.txt", &f4(), &[]);
    let fragment_file = ws.proposal_files(".fragment").remove(0);
    let original = std::fs::read(&fragment_file).expect("read fragment");
    // A fragment with no `term` line would be approved by anyone.
    std::fs::write(&fragment_file, "enum E = a\n").expect("swap fragment");
    let stored = ws.store();
    for format in [&[][..], &["--format", "json"][..]] {
        let mut args = vec!["approve", "--proposal", &id, "--by", "rita"];
        args.extend(format);
        let refused = ws.run(&args, "");
        assert_eq!(refused.code, 2, "{refused:?}");
        assert!(
            refused.stderr.contains(
                ".fragment does not have the digest the proposal recorded; nothing was written\n"
            ),
            "{refused:?}"
        );
        if format.is_empty() {
            assert_eq!(refused.stdout, "", "{refused:?}");
        } else {
            assert!(
                refused.stdout.contains("\"status\":\"malformed_input\""),
                "{refused:?}"
            );
        }
        assert_eq!(ws.store(), stored);
    }
    // The owner is refused as well: the file is not the one checked.
    assert_eq!(ws.approve(&id, "sam").code, 2);
    assert!(ws.proposal_files(".approval").is_empty());
    // With the checked bytes back the owner rule holds again.
    std::fs::write(&fragment_file, original).expect("restore fragment");
    assert_eq!(ws.approve(&id, "rita").code, 2);
    ws.approve_and_apply(&id, "sam");
}

#[test]
fn a_fragment_without_a_term_line_is_approved_as_before() {
    let ws = Workspace::new(FLOW);
    let fragment = "enum LinkState = fresh, used\n\nrequirement reset_link_single_use\n  owner sam\n  priority P1\n  source memo\n{\n  forall l : accounts.ResetLink\n  must l.uses <= 1\n}\n";
    let id = ws.record("f.txt", fragment, &[]);
    let approved = ws.approve(&id, "stranger");
    assert_eq!(approved.code, 0, "{approved:?}");
    assert_eq!(
        approved.stderr,
        "warning: --by `stranger` is not a declared person of flow.reqspec; the approval record holds it as given and cannot be attested\n"
    );
    let approval = ws.read(&ws.proposal_files(".approval")[0]);
    assert!(approval.contains("approved-by: stranger\n"), "{approval}");
}

#[test]
fn a_spec_file_refuses_a_second_block_of_a_term_also_with_an_equal_header() {
    for second in [
        format!("{HEADER}  attr valid_hours : Integer\n"),
        "term ResetLink owner rita \"Another.\"\n".to_owned(),
    ] {
        let ws = Workspace::new(&format!("{FLOW}\n{second}"));
        let check = ws.run(&["check", "flow.reqspec"], "");
        assert_eq!(check.code, 1, "{check:?}");
        assert_eq!(
            check.stderr,
            "invalid ReqSpec: flow.reqspec\nline 28: duplicate term \"ResetLink\" (first at line 16)\n"
        );
    }
}

/// An overlay spec beside the public one.
const OVERLAY: &str =
    "extends \"accounts\"\n\nterm Session owner rita \"A session.\"\n  attr hours : Integer\n";
const LAYER: [&str; 4] = ["--overlay-spec", "overlay.reqspec", "--into", "overlay"];

#[test]
fn an_overlay_fragment_extends_a_public_term_and_the_public_file_keeps_its_bytes() {
    let ws = Workspace::new(FLOW);
    ws.write("overlay.reqspec", OVERLAY);
    let id = ws.record("f4.txt", &f4(), &LAYER);
    let stored = ws.store();
    for by in ["rita", "stranger"] {
        let refused = ws.approve(&id, by);
        assert_eq!(refused.code, 2, "{refused:?}");
        assert!(
            refused
                .stderr
                .contains("declares or extends term \"ResetLink\" of owner `sam`"),
            "{refused:?}"
        );
        assert_eq!(ws.store(), stored);
    }
    ws.approve_and_apply(&id, "sam");
    assert_eq!(ws.read("flow.reqspec"), FLOW);
    // The overlay file has no block of the term: the fragment is appended
    // with its header.
    assert_eq!(ws.read("overlay.reqspec"), format!("{OVERLAY}{}", f4()));
    let layered = [
        "check",
        "flow.reqspec",
        "--overlay-spec",
        "overlay.reqspec",
        "--format",
        "json",
    ];
    let check = ws.run(&layered, "");
    assert_eq!(check.code, 0, "{check:?}");
    assert!(
        check.stdout.contains(
            "\"attributes\":[{\"name\":\"valid_minutes\",\"type\":\"Integer\",\"allowed\":[]},\
             {\"name\":\"valid_hours\",\"type\":\"Integer\",\"allowed\":[]}]"
        ),
        "{check:?}"
    );
    assert!(check.stdout.contains("\"terms\":2"), "{check:?}");

    // A second extension goes into the block the overlay file has now.
    let more = format!("{HEADER}  attr valid_days : Integer\n");
    let id = ws.record("f5.txt", &more, &LAYER);
    ws.approve_and_apply(&id, "sam");
    assert_eq!(ws.read("flow.reqspec"), FLOW);
    assert_eq!(
        ws.read("overlay.reqspec"),
        format!("{OVERLAY}{}  attr valid_days : Integer\n", f4())
    );
    assert_eq!(ws.run(&layered, "").code, 0);

    // An attribute that the overlay file added is known to a later fragment.
    ws.assert_refused(
        "f6.txt",
        &f4(),
        &LAYER,
        "line 2: duplicate attribute \"valid_hours\" of term \"ResetLink\" (first at line 6 of the overlay spec)",
    );
    ws.assert_refused(
        "f7.txt",
        &format!("{HEADER}  attr valid_minutes : Integer\n"),
        &LAYER,
        "line 2: duplicate attribute \"valid_minutes\" of term \"ResetLink\" (first at line 17 of the public spec)",
    );
}

#[test]
fn overlay_collisions_stay_and_name_the_line_in_each_file() {
    let ws = Workspace::new(FLOW);
    ws.write("overlay.reqspec", OVERLAY);
    ws.assert_refused(
        "f.txt",
        "term ResetLink owner rita \"A link sent by email that lets a user set a new password.\"\n  attr valid_hours : Integer\n",
        &LAYER,
        "line 1: overlay-collision: term \"ResetLink\" (public line 16, claims line 1): the owner differs",
    );
    ws.assert_refused(
        "g.txt",
        "term Session owner rita \"Another session.\"\n  attr days : Integer\n",
        &LAYER,
        "line 1: duplicate term \"Session\" (first at line 3 of the overlay spec): the definition differs",
    );
    // Any other id that both texts declare.
    ws.assert_refused(
        "h.txt",
        "source memo = markdown(\"m.md\") lines 1..2\n",
        &LAYER,
        "line 1: overlay-collision: source \"memo\" (public line 14, claims line 1)",
    );
    // A leading `attr` line is not read into the term that ends the overlay
    // file.
    ws.assert_refused(
        "i.txt",
        "  attr sneaky : Integer\n",
        &LAYER,
        "line 1: `attr` line outside a term",
    );
    // A fragment for the public spec cannot add to a term of the overlay.
    ws.assert_refused(
        "j.txt",
        "term Session owner rita \"A session.\"\n  attr days : Integer\n",
        &["--overlay-spec", "overlay.reqspec"],
        "line 1: duplicate term \"Session\" (first at line 3 of the overlay spec)",
    );

    // The overlay file itself: a header that differs is a collision, and a
    // second block of one name is a duplicate in its own numbering.
    let layered = ["check", "flow.reqspec", "--overlay-spec", "overlay.reqspec"];
    ws.write(
        "overlay.reqspec",
        "extends \"accounts\"\nterm ResetLink owner sam \"Another link.\"\n  attr valid_hours : Integer\n",
    );
    let check = ws.run(&layered, "");
    assert_eq!(check.code, 1, "{check:?}");
    assert_eq!(
        check.stderr,
        "invalid ReqSpec: overlay.reqspec\noverlay-collision: term \"ResetLink\" (public line 16, overlay line 2): the definition differs\n"
    );
    ws.write(
        "overlay.reqspec",
        &format!("extends \"accounts\"\n{HEADER}  attr a : Bool\n{HEADER}  attr b : Bool\n"),
    );
    let check = ws.run(&layered, "");
    assert_eq!(check.code, 1, "{check:?}");
    assert_eq!(
        check.stderr,
        "invalid ReqSpec: overlay.reqspec\nline 4: duplicate term \"ResetLink\" (first at line 2)\n"
    );
}
