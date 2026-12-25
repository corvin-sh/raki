//! Process tests for issue #188 / ADR-0022: `raki approve` prints the
//! attestation state of the record it wrote, warns about a `--by` that names
//! no declared person, and stores the person alias, never the email. Under
//! `raki check --require-approved` an alias is attested through the email of
//! that person, and a record that holds an email is `unattested (legacy)`.
//!
//! Each test works in a throwaway git repository in a temp directory of its
//! own and signs commits with ssh keys that `ssh-keygen` makes there, as
//! `tests/check_attested.rs` does. No global or system git configuration is
//! read and nothing touches the network or the tree of this repository.
//!
//! Same style as the sibling process tests: zero external test crates, RAII
//! temp-dir guard.

#![forbid(unsafe_code)]
#![cfg(unix)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const AL: &str = "al@example.com";
const TRUSTED: &str = "trusted";
const SIGNERS: &str = "keys/allowed_signers";
const ASK: &str = "source ask = url(\"https://example.com/issues/7\") stated_by al\n";
const ATTESTED_DETAIL: &str =
    "sign the commit that applies this proposal (allowed signer required)";
const ATTESTED_LINE: &str =
    "verified: no -- sign the commit that applies this proposal (allowed signer required)";

#[derive(Debug)]
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Run {
    /// The stdout line that starts with `prefix`.
    fn line(&self, prefix: &str) -> &str {
        self.stdout
            .lines()
            .find(|line| line.starts_with(prefix))
            .unwrap_or_else(|| panic!("no stdout line `{prefix}...`: {self:?}"))
    }

    fn error_lines(&self) -> Vec<&str> {
        self.stderr
            .lines()
            .filter(|line| line.starts_with("error: "))
            .collect()
    }

    fn warning_lines(&self) -> Vec<&str> {
        self.stderr
            .lines()
            .filter(|line| line.contains("warning"))
            .collect()
    }
}

/// A temp directory that holds the keys and the repository of one test.
/// Removed on drop.
struct Workspace(PathBuf);

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Workspace {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("raki-alias-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(path.join("keys")).expect("temp dir create");
        Workspace(path)
    }

    /// The private key file of `name`, made on first use.
    fn key(&self, name: &str) -> PathBuf {
        let path = self.0.join("keys").join(name);
        if !path.exists() {
            let status = Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", name, "-f"])
                .arg(&path)
                .stdin(Stdio::null())
                .status()
                .expect("run ssh-keygen");
            assert!(status.success(), "ssh-keygen for {name}");
        }
        path
    }

    /// One line of an allowed-signers file: `principal` vouches with the
    /// key of `name`.
    fn signer_line(&self, principal: &str, name: &str) -> String {
        let public =
            std::fs::read_to_string(self.key(name).with_extension("pub")).expect("read public key");
        let mut fields = public.split_whitespace();
        let kind = fields.next().expect("key type");
        let key = fields.next().expect("key");
        format!("{principal} {kind} {key}\n")
    }

    /// A command with the environment every git and raki call of a test
    /// gets: no configuration from outside, no repository from outside.
    fn command(&self, program: &str, dir: &Path) -> Command {
        let mut command = Command::new(program);
        raki_env::scrub(&mut command);
        command
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &self.0)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// A repository with the signers file (`al` only) and a spec with the
    /// person `al` and one `url(...)` source line, committed with the key
    /// of `al` and tagged `trusted`.
    fn trusted_repo(&self) -> Repo<'_> {
        let dir = self.0.join("repo");
        std::fs::create_dir_all(&dir).expect("repo dir");
        let repo = Repo { ws: self, dir };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "user.name", "Al Owner"]);
        repo.git(&["config", "user.email", AL]);
        repo.git(&["config", "gpg.format", "ssh"]);
        repo.write(SIGNERS, &self.signer_line(AL, "al"));
        repo.write("spec.reqspec", &spec());
        repo.commit_signed("al", "spec and signers");
        repo.git(&["tag", TRUSTED]);
        repo
    }
}

/// One git repository of a workspace.
struct Repo<'a> {
    ws: &'a Workspace,
    dir: PathBuf,
}

impl Repo<'_> {
    fn write(&self, name: &str, text: &str) {
        let path = self.dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent dir");
        }
        std::fs::write(path, text).expect("write file");
    }

    fn read_bytes(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.dir.join(name)).unwrap_or_else(|err| panic!("read {name}: {err}"))
    }

    fn read(&self, name: &str) -> String {
        String::from_utf8(self.read_bytes(name)).expect("utf8 file")
    }

    /// Run git in the repository; it must succeed. Returns its stdout.
    fn git(&self, args: &[&str]) -> String {
        let output = self
            .ws
            .command("git", &self.dir)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("git stdout utf8")
    }

    /// Stage everything and commit it with the ssh key of `signer`.
    fn commit_signed(&self, signer: &str, message: &str) {
        let key = format!("user.signingkey={}", self.ws.key(signer).display());
        self.git(&["add", "-A"]);
        self.git(&["-c", &key, "commit", "-q", "-S", "-m", message]);
    }

    fn head_short(&self) -> String {
        self.git(&["rev-parse", "HEAD"]).trim()[..7].to_owned()
    }

    fn raki(&self, args: &[&str]) -> Run {
        let output = self
            .ws
            .command(env!("CARGO_BIN_EXE_raki"), &self.dir)
            .args(args)
            .output()
            .expect("run raki");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
            stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
        }
    }

    /// `raki check spec.reqspec --require-approved --trust-rev trusted`.
    fn attest(&self, extra: &[&str]) -> Run {
        let mut all = vec![
            "check",
            "spec.reqspec",
            "--require-approved",
            "--trust-rev",
            TRUSTED,
        ];
        all.extend_from_slice(extra);
        self.raki(&all)
    }

    /// Store the claim `name` as a pending proposal (`raki propose
    /// --record` with `extra`); returns the proposal id.
    fn propose_with(&self, name: &str, priority: &str, extra: &[&str]) -> String {
        let fragment = format!("{name}.frag");
        self.write(
            &fragment,
            &format!(
                "requirement {name}\n  owner al\n  priority {priority}\n  source ask\n{{\n  subject checkout.{name}\n  must design_ui.{name} == red\n}}\n"
            ),
        );
        let mut args = vec!["propose", "spec.reqspec", "--claims", &fragment, "--record"];
        args.extend_from_slice(extra);
        let proposed = self.raki(&args);
        std::fs::remove_file(self.dir.join(&fragment)).expect("remove fragment");
        proposed
            .line("proposal=")
            .trim_start_matches("proposal=")
            .to_owned()
    }

    /// A pending proposal under a cap of `P0`: nothing is above the cap.
    fn propose(&self, name: &str) -> String {
        self.propose_with(name, "P0", &["--max-priority", "P0"])
    }

    fn approve(&self, proposal: &str, by: &str, extra: &[&str]) -> Run {
        let mut args = vec!["approve", "--proposal", proposal, "--by", by];
        args.extend_from_slice(extra);
        self.raki(&args)
    }

    fn apply(&self, proposal: &str, approved: &Run) -> Run {
        let token = approved.line("appr-").to_owned();
        self.raki(&["apply", "--proposal", proposal, "--token", &token])
    }

    fn approval_file(&self, proposal: &str) -> String {
        format!(".hueraki/store/proposals/{proposal}.approval")
    }

    /// Every file under the store, by path, with its bytes.
    fn store(&self) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.file_name().is_some_and(|name| name != "store.lock") {
                    let bytes = std::fs::read(&path).expect("read store file");
                    out.push((path, bytes));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.dir.join(".hueraki"), &mut out);
        out.sort();
        out
    }
}

/// A spec with the person `al`, the signers file, two priorities and one
/// `url(...)` source.
fn spec() -> String {
    format!(
        "module shop\nhosts example.com\nsigners \"{SIGNERS}\"\nperson al {{\n  email = \"{AL}\"\n}}\npriority P0 = 0\npriority P1 = 1\n{ASK}"
    )
}

/// The string value of `key` in the one-line JSON object `json`.
fn json_str<'a>(json: &'a str, key: &str) -> &'a str {
    let start = format!("\"{key}\":\"");
    let at = json
        .find(&start)
        .unwrap_or_else(|| panic!("no string key `{key}` in {json}"))
        + start.len();
    let end = json[at..].find('"').expect("closing quote");
    &json[at..at + end]
}

// ---------------------------------------------------------------------------
// Behaviour 1: approve prints the attestation state
// ---------------------------------------------------------------------------

#[test]
fn approve_text_prints_the_attested_line_between_the_token_and_next() {
    let ws = Workspace::new("attested-text");
    let repo = ws.trusted_repo();
    let proposal = repo.propose("red_cta");

    let run = repo.approve(&proposal, "al", &[]);
    assert_eq!(run.code, 0, "{run:?}");
    let lines: Vec<&str> = run.stdout.lines().collect();
    assert!(lines[0].starts_with("appr-"), "{run:?}");
    assert_eq!(lines.last().copied(), Some("next=apply"), "{run:?}");
    let between = &lines[1..lines.len() - 1];
    assert_eq!(
        between
            .iter()
            .filter(|line| line.starts_with("verified"))
            .copied()
            .collect::<Vec<_>>(),
        [ATTESTED_LINE],
        "{run:?}"
    );
    // After the `approved_by=` line, directly before `next=`.
    assert_eq!(between.last().copied(), Some(ATTESTED_LINE), "{run:?}");
    assert!(between[0].starts_with("proposal="), "{run:?}");
    // ASCII only: `--`, no dash of another kind.
    assert!(run.stdout.is_ascii(), "{run:?}");
    assert!(!run.stdout.contains("verified: yes"), "{run:?}");
    assert!(!run.stdout.contains("verified=yes"), "{run:?}");
}

#[test]
fn approve_text_prints_the_attested_line_after_the_priority_raised_lines() {
    let ws = Workspace::new("attested-raised");
    let repo = ws.trusted_repo();
    // A P0 claim under a cap of P1 is above the cap.
    let proposal = repo.propose_with("red_cta", "P0", &["--max-priority", "P1"]);

    let run = repo.approve(&proposal, AL, &["--allow-priority", "P0"]);
    assert_eq!(run.code, 0, "{run:?}");
    let lines: Vec<&str> = run.stdout.lines().collect();
    assert!(lines[0].starts_with("appr-"), "{run:?}");
    assert!(lines[1].contains(" approved_by=al "), "{run:?}");
    assert_eq!(
        lines[2], "priority_raised: claim=claim_red_cta priority=P0 allowed_by=al",
        "{run:?}"
    );
    assert_eq!(lines[3], ATTESTED_LINE, "{run:?}");
    assert_eq!(lines[4], "next=apply", "{run:?}");
    assert_eq!(lines.len(), 5, "{run:?}");
    assert!(!repo.read(&repo.approval_file(&proposal)).contains('@'));
}

#[test]
fn approve_json_carries_attested_false_and_the_detail_also_in_a_replay() {
    let ws = Workspace::new("attested-json");
    let repo = ws.trusted_repo();
    let proposal = repo.propose("red_cta");
    let extra = [
        "--format",
        "json",
        "--idempotency-key",
        "approve-alias-key-0001",
    ];

    let run = repo.approve(&proposal, "al", &extra);
    assert_eq!(run.code, 0, "{run:?}");
    let json = run.stdout.trim_end();
    assert_eq!(json.lines().count(), 1, "{run:?}");
    assert!(json.contains("\"verified\":false"), "{run:?}");
    assert_eq!(json_str(json, "verified_detail"), ATTESTED_DETAIL);
    assert!(!json.contains("\"exit_code\""), "{run:?}");
    // Every key the response had before is still there.
    for key in [
        "\"schema\":\"raki.proposal.v1\"",
        "\"command\":\"approve\"",
        "\"status\":\"approved\"",
        "\"proposal\":",
        "\"approved_by\":\"al\"",
        "\"approved_on\":",
        "\"via\":\"pipe\"",
        "\"spec_hash\":",
        "\"resolutions\":[]",
        "\"token\":\"appr-",
        "\"next\":[\"apply\"]",
        "\"diagnostics\":[]",
    ] {
        assert!(json.contains(key), "{key}: {run:?}");
    }

    // The response recorded for the key: the same two fields, no token.
    let before = repo.store();
    let replay = repo.approve(&proposal, "al", &extra);
    assert_eq!(replay.code, 0, "{replay:?}");
    let again = replay.stdout.trim_end();
    assert!(again.contains("\"verified\":false"), "{replay:?}");
    assert_eq!(json_str(again, "verified_detail"), ATTESTED_DETAIL);
    assert!(again.contains("\"token\":null"), "{replay:?}");
    assert!(again.contains("\"approved_by\":\"al\""), "{replay:?}");
    assert!(!again.contains("\"exit_code\""), "{replay:?}");
    assert_eq!(repo.store(), before, "a replay writes nothing");
}

// ---------------------------------------------------------------------------
// Behaviour 2: the warning for a `--by` that names no declared person
// ---------------------------------------------------------------------------

#[test]
fn approve_warns_about_an_undeclared_by_and_still_records_it() {
    let ws = Workspace::new("warning");
    let repo = ws.trusted_repo();

    for (name, who) in [("red_cta", "alx"), ("blue_cta", "ghost@example.com")] {
        let proposal = repo.propose(name);
        let run = repo.approve(&proposal, who, &[]);
        assert_eq!(run.code, 0, "{who}: {run:?}");
        let stderr: Vec<&str> = run.stderr.lines().collect();
        assert_eq!(stderr.len(), 1, "{who}: {run:?}");
        assert!(stderr[0].starts_with("warning: "), "{who}: {run:?}");
        assert!(stderr[0].contains(&format!("`{who}`")), "{who}: {run:?}");
        assert!(
            stderr[0].contains("is not a declared person"),
            "{who}: {run:?}"
        );
        // The value is recorded as given, and the output says the same.
        let record = repo.read(&repo.approval_file(&proposal));
        assert!(
            record.contains(&format!("\napproved-by: {who}\n")),
            "{record}"
        );
        assert!(
            run.stdout.contains(&format!(" approved_by={who} ")),
            "{run:?}"
        );
        assert!(run.stdout.contains(ATTESTED_LINE), "{who}: {run:?}");
        // `apply` accepts the record, also the one that holds an email.
        let applied = repo.apply(&proposal, &run);
        assert_eq!(applied.code, 0, "{who}: {applied:?}");
    }

    // JSON mode: the same line is in `diagnostics`.
    let proposal = repo.propose("green_cta");
    let run = repo.approve(&proposal, "alx", &["--format", "json"]);
    assert_eq!(run.code, 0, "{run:?}");
    let warning = run.stderr.trim_end();
    assert_eq!(run.warning_lines(), [warning], "{run:?}");
    assert!(warning.starts_with("warning: "), "{run:?}");
    assert!(
        run.stdout.contains(&format!(
            "\"diagnostics\":[{{\"kind\":\"note\",\"file\":null,\"line\":null,\"severity\":\"info\",\"message\":\"{}\"}}]",
            warning.replace('"', "\\\"")
        )),
        "{run:?}"
    );
    assert!(run.stdout.contains("\"approved_by\":\"alx\""), "{run:?}");
    assert!(run.stdout.contains("\"status\":\"approved\""), "{run:?}");
}

#[test]
fn approve_prints_no_warning_for_a_declared_person() {
    let ws = Workspace::new("no-warning");
    let repo = ws.trusted_repo();

    for (name, who, extra) in [
        ("red_cta", "al", &[][..]),
        ("blue_cta", AL, &[][..]),
        ("green_cta", "al", &["--format", "json"][..]),
        ("grey_cta", AL, &["--format", "json"][..]),
    ] {
        let proposal = repo.propose(name);
        let run = repo.approve(&proposal, who, extra);
        assert_eq!(run.code, 0, "{who}: {run:?}");
        assert_eq!(run.stderr, "", "{who}: {run:?}");
        assert!(!run.stdout.contains("warning"), "{who}: {run:?}");
        if !extra.is_empty() {
            assert!(run.stdout.contains("\"diagnostics\":[]"), "{who}: {run:?}");
        }
    }
}

#[test]
fn a_by_that_is_neither_an_email_nor_an_alias_is_a_usage_error() {
    let ws = Workspace::new("usage");
    let repo = ws.trusted_repo();
    let proposal = repo.propose("red_cta");
    let before = repo.store();

    for who in ["Alice Product", "al owner", "al-owner", "7al", "@al"] {
        let run = repo.approve(&proposal, who, &[]);
        assert_eq!(run.code, 2, "{who}: {run:?}");
        assert_eq!(run.stdout, "", "{who}: {run:?}");
        assert!(
            run.stderr.contains(&format!(
                "raki approve: --by `{who}` is neither an email address nor a person alias"
            )),
            "{who}: {run:?}"
        );
        assert_eq!(repo.store(), before, "{who}: something was written");
    }
    // The proposal is still pending.
    let run = repo.approve(&proposal, "al", &[]);
    assert_eq!(run.code, 0, "{run:?}");
}

// ---------------------------------------------------------------------------
// Behaviour 3: the record holds the alias, not the email
// ---------------------------------------------------------------------------

#[test]
fn claim_approve_records_alias_not_email() {
    let ws = Workspace::new("alias");
    let repo = ws.trusted_repo();

    for (name, who) in [("red_cta", "al"), ("blue_cta", AL)] {
        let proposal = repo.propose(name);
        let run = repo.approve(&proposal, who, &[]);
        assert_eq!(run.code, 0, "{who}: {run:?}");
        let bytes = repo.read_bytes(&repo.approval_file(&proposal));
        assert!(!bytes.contains(&b'@'), "{who}: the record holds an `@`");
        let record = String::from_utf8(bytes).expect("utf8 record");
        assert!(record.contains("\napproved-by: al\n"), "{who}: {record}");
        assert!(!record.contains(AL), "{who}: {record}");
        assert!(
            run.stdout
                .contains(&format!("proposal={proposal} approved_by=al approved_on=")),
            "{who}: {run:?}"
        );
        assert!(!run.stdout.contains('@'), "{who}: {run:?}");
        // The proposal is applied with the alias record.
        let applied = repo.apply(&proposal, &run);
        assert_eq!(applied.code, 0, "{who}: {applied:?}");
    }

    // JSON: `approved_by` is the alias for the email too.
    let proposal = repo.propose("green_cta");
    let run = repo.approve(&proposal, AL, &["--format", "json"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(json_str(&run.stdout, "approved_by"), "al", "{run:?}");
    assert!(!run.stdout.contains('@'), "{run:?}");
    assert!(!repo.read(&repo.approval_file(&proposal)).contains('@'));
}

#[test]
fn a_person_of_the_public_or_of_the_overlay_spec_is_declared_for_an_overlay_proposal() {
    let ws = Workspace::new("overlay");
    let repo = ws.trusted_repo();
    repo.write(
        "overlay.reqspec",
        "extends \"shop\"\nperson zo {\n  email = \"zo@example.com\"\n}\n",
    );
    let routed = [
        "--max-priority",
        "P0",
        "--overlay-spec",
        "overlay.reqspec",
        "--into",
        "overlay",
    ];

    for (name, who, alias) in [
        ("red_cta", "zo@example.com", "zo"),
        ("blue_cta", "zo", "zo"),
        ("green_cta", AL, "al"),
        ("grey_cta", "al", "al"),
    ] {
        let overlay_before = repo.read("overlay.reqspec");
        let proposal = repo.propose_with(name, "P0", &routed);
        let run = repo.approve(&proposal, who, &[]);
        assert_eq!(run.code, 0, "{who}: {run:?}");
        assert_eq!(run.stderr, "", "{who}: {run:?}");
        let record = repo.read(&repo.approval_file(&proposal));
        assert!(
            record.contains(&format!("\napproved-by: {alias}\n")),
            "{who}: {record}"
        );
        assert!(!record.contains('@'), "{who}: {record}");
        // The proposal was routed: `apply` writes the overlay file.
        let applied = repo.apply(&proposal, &run);
        assert_eq!(applied.code, 0, "{who}: {applied:?}");
        assert_ne!(repo.read("overlay.reqspec"), overlay_before, "{who}");
    }

    // Declared in neither file: the warning.
    let proposal = repo.propose_with("pink_cta", "P0", &routed);
    let run = repo.approve(&proposal, "nobody", &[]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(run.stderr.starts_with("warning: "), "{run:?}");
    assert_eq!(run.stderr.lines().count(), 1, "{run:?}");
}

// ---------------------------------------------------------------------------
// Attestation: an alias, and a legacy record that holds an email
// ---------------------------------------------------------------------------

#[test]
fn an_alias_record_is_attested_by_the_email_of_that_person() {
    let ws = Workspace::new("attest-alias");
    let repo = ws.trusted_repo();
    let proposal = repo.propose("red_cta");
    let approved = repo.approve(&proposal, "al", &[]);
    assert_eq!(repo.apply(&proposal, &approved).code, 0);
    repo.commit_signed("al", "al approves");
    let commit = repo.head_short();

    let run = repo.attest(&[]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(
        run.line(&format!("approval {proposal}: ")),
        format!("approval {proposal}: commit={commit} signer={AL} verified=yes")
    );
}

#[test]
fn an_alias_of_no_declared_person_is_never_attested() {
    let ws = Workspace::new("attest-undeclared");
    let repo = ws.trusted_repo();
    let proposal = repo.propose("red_cta");
    let approved = repo.approve(&proposal, "zed", &[]);
    assert_eq!(approved.code, 0, "{approved:?}");
    assert_eq!(repo.apply(&proposal, &approved).code, 0);
    // Signed by an allowed signer, and `zed` is still nobody.
    repo.commit_signed("al", "zed approves");

    let run = repo.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    let line = run.line(&format!("approval {proposal}: "));
    assert!(
        line.starts_with(&format!("approval {proposal}: verified=no (")),
        "{run:?}"
    );
    assert!(!run
        .stdout
        .contains(&format!("approval {proposal}: commit=")));
    assert_eq!(
        run.error_lines(),
        [format!(
            "error: unverified: {proposal} (approved-by zed is not a declared person)"
        )]
    );
}

#[test]
fn an_alias_record_signed_by_another_principal_is_not_attested() {
    let ws = Workspace::new("attest-other");
    let repo = ws.trusted_repo();
    // `bo` is an allowed signer at the trusted revision, and not `al`.
    repo.write(
        SIGNERS,
        &format!(
            "{}{}",
            ws.signer_line(AL, "al"),
            ws.signer_line("bo@example.com", "bo")
        ),
    );
    repo.commit_signed("al", "bo may sign");
    repo.git(&["tag", "-f", TRUSTED]);
    let proposal = repo.propose("red_cta");
    let approved = repo.approve(&proposal, "al", &[]);
    assert_eq!(repo.apply(&proposal, &approved).code, 0);
    repo.commit_signed("bo", "al approved, bo says");
    let commit = repo.head_short();

    let run = repo.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    assert!(
        run.error_lines().contains(
            &format!(
                "error: unverified: {proposal} (signed by bo@example.com, not by approved-by al, commit {commit})"
            )
            .as_str()
        ),
        "{run:?}"
    );
    assert!(
        !run.line(&format!("approval {proposal}: "))
            .contains("verified=yes"),
        "{run:?}"
    );
}

#[test]
fn a_signed_record_that_holds_an_email_is_unattested_legacy_and_is_not_rewritten() {
    let ws = Workspace::new("legacy");
    let repo = ws.trusted_repo();
    let proposal = repo.propose("red_cta");
    let approved = repo.approve(&proposal, "al", &[]);
    assert_eq!(approved.code, 0, "{approved:?}");

    // The record as `approve` wrote it before issue #188: written by hand
    // with the email of `al` in `approved-by`.
    let file = repo.approval_file(&proposal);
    let written = repo.read(&file);
    let legacy = written.replace("\napproved-by: al\n", &format!("\napproved-by: {AL}\n"));
    assert_ne!(legacy, written);
    repo.write(&file, &legacy);

    // `apply` still accepts a proposal whose record holds an email.
    let applied = repo.apply(&proposal, &approved);
    assert_eq!(applied.code, 0, "{applied:?}");
    assert_eq!(repo.read(&file), legacy, "apply changed the record");

    // Committed and signed by `al`, an allowed signer whose principal is
    // that very email: the best case a legacy record can have.
    repo.commit_signed("al", "al approves, the old way");
    let before = repo.read_bytes(&file);

    for extra in [&[][..], &["--format", "json"][..]] {
        let run = repo.attest(extra);
        assert_eq!(run.code, 1, "{run:?}");
        assert!(!run
            .stdout
            .contains(&format!("approval {proposal}: commit=")));
        assert_eq!(run.error_lines().len(), 1, "{run:?}");
        assert!(
            run.error_lines()[0].starts_with(&format!("error: unverified: {proposal} (legacy")),
            "{run:?}"
        );
        if extra.is_empty() {
            assert_eq!(
                run.line(&format!("approval {proposal}")),
                format!("approval {proposal}: unverified (legacy)")
            );
            assert!(!run.stdout.contains("\nok: "), "{run:?}");
        } else {
            assert!(run.stdout.contains("\"approvals\":1"), "{run:?}");
            assert!(run.stdout.contains("\"approvals_verified\":0"), "{run:?}");
        }
        assert_eq!(repo.read_bytes(&file), before, "check rewrote the record");
    }
    assert_eq!(repo.git(&["status", "--porcelain"]), "", "the tree changed");

    // A record that `approve` wrote for an undeclared email is legacy too.
    let second = repo.propose("blue_cta");
    let approved = repo.approve(&second, "ghost@example.com", &[]);
    assert_eq!(repo.apply(&second, &approved).code, 0);
    repo.commit_signed("al", "ghost approves");
    let run = repo.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.line(&format!("approval {second}")),
        format!("approval {second}: unverified (legacy)")
    );
    assert_eq!(repo.read_bytes(&file), before, "check rewrote the record");
}
