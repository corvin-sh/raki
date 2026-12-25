//! Process tests for issue #185 / ADR-0019: `raki check --require-approved
//! --trust-rev <rev>`, the git signature behind every `url(...)` source line
//! and every `.approval` file.
//!
//! Each test builds throwaway git repositories in a temp directory of its
//! own and signs commits with ssh keys that `ssh-keygen` makes there. No
//! global or system git configuration is read (`GIT_CONFIG_GLOBAL` is
//! `/dev/null`, `GIT_CONFIG_NOSYSTEM` is set, `HOME` is the temp directory),
//! and nothing touches the network or the tree of this repository.
//!
//! The cast: `al` is the human owner, whose key is in the signers file at
//! the trusted revision (the tag `trusted`). `agent` has a key of its own
//! that no trusted revision lists.
//!
//! Same style as `tests/check_intent.rs`: zero external test crates, RAII
//! temp-dir guard.

#![forbid(unsafe_code)]
#![cfg(unix)]

#[path = "support/raki_env.rs"]
mod raki_env;

#[path = "support/overlay.rs"]
mod overlay;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const AL: &str = "al@example.com";
const BO: &str = "bo@example.com";
const AGENT: &str = "agent@example.com";
const TRUSTED: &str = "trusted";
const SIGNERS: &str = "keys/allowed_signers";
const ASK: &str = "source ask = url(\"https://example.com/issues/7\") stated_by al\n";
const ATTEST: [&str; 3] = ["--require-approved", "--trust-rev", TRUSTED];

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
}

/// A temp directory that holds the keys and the repositories of one test.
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
        let path = std::env::temp_dir().join(format!("raki-attested-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(path.join("keys")).expect("temp dir create");
        Workspace(path)
    }

    fn root(&self) -> &Path {
        &self.0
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

    /// A new repository `name` whose committer is the agent posing as `al`:
    /// the name and email of a commit are free text.
    fn repo(&self, name: &str) -> Repo<'_> {
        let dir = self.0.join(name);
        std::fs::create_dir_all(&dir).expect("repo dir");
        let repo = Repo { ws: self, dir };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "user.name", "Al Owner"]);
        repo.git(&["config", "user.email", AL]);
        repo.git(&["config", "gpg.format", "ssh"]);
        repo
    }

    /// A repository with the signers file (`al` only) and a spec with one
    /// `url(...)` source line, committed with the key of `al` and tagged
    /// `trusted`.
    fn trusted_repo(&self, name: &str) -> Repo<'_> {
        let repo = self.repo(name);
        repo.write(SIGNERS, &self.signer_line(AL, "al"));
        repo.write("spec.reqspec", &spec(ASK));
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

    fn append(&self, name: &str, text: &str) {
        let path = self.dir.join(name);
        let mut all = std::fs::read_to_string(&path).expect("read file");
        all.push_str(text);
        std::fs::write(path, all).expect("write file");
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

    /// Stage everything and commit it without a signature, authored as the
    /// owner.
    fn commit_unsigned(&self, message: &str) {
        let author = format!("Al Owner <{AL}>");
        self.git(&["add", "-A"]);
        self.git(&[
            "commit",
            "-q",
            "--no-gpg-sign",
            "--author",
            &author,
            "-m",
            message,
        ]);
    }

    fn head_short(&self) -> String {
        self.git(&["rev-parse", "HEAD"]).trim()[..7].to_owned()
    }

    /// Run `raki <args>` in the repository with the given `PATH`, if any.
    fn raki_path(&self, args: &[&str], path: Option<&Path>) -> Run {
        let mut command = self.ws.command(env!("CARGO_BIN_EXE_raki"), &self.dir);
        command.args(args);
        if let Some(path) = path {
            command.env("PATH", path);
        }
        let output = command.output().expect("run raki");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
            stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
        }
    }

    fn raki(&self, args: &[&str]) -> Run {
        self.raki_path(args, None)
    }

    /// `raki check spec.reqspec --require-approved --trust-rev trusted`.
    fn attest(&self, extra: &[&str]) -> Run {
        let mut all = vec!["check", "spec.reqspec"];
        all.extend_from_slice(&ATTEST);
        all.extend_from_slice(extra);
        self.raki(&all)
    }

    /// Run a real `raki propose --record`, `raki approve --by <who>` and
    /// `raki apply` in the repository; returns the proposal id. Nothing is
    /// committed.
    fn propose_approve_apply(&self, who: &str) -> String {
        self.write(
            "fragment.reqspec",
            "requirement red_cta\n  owner al\n  priority P0\n  source ask\n{\n  subject checkout.cta\n  must design_ui.color == red\n}\n",
        );
        let proposed = self.raki(&[
            "propose",
            "spec.reqspec",
            "--claims",
            "fragment.reqspec",
            "--record",
            "--max-priority",
            "P0",
        ]);
        assert_eq!(proposed.code, 0, "{proposed:?}");
        let proposal = proposed
            .line("proposal=")
            .trim_start_matches("proposal=")
            .to_owned();
        let approved = self.raki(&["approve", "--proposal", &proposal, "--by", who]);
        assert_eq!(approved.code, 0, "{approved:?}");
        let token = approved.line("appr-").to_owned();
        let applied = self.raki(&["apply", "--proposal", &proposal, "--token", &token]);
        assert_eq!(applied.code, 0, "{applied:?}");
        std::fs::remove_file(self.dir.join("fragment.reqspec")).expect("remove fragment");
        proposal
    }

    fn approval_file(&self, proposal: &str) -> String {
        format!(".hueraki/store/proposals/{proposal}.approval")
    }
}

/// A spec with the person `al`, the signers file and `sources` after them.
fn spec(sources: &str) -> String {
    format!(
        "module shop\nhosts example.com\nsigners \"{SIGNERS}\"\nperson al {{\n  email = \"{AL}\"\n}}\npriority P0 = 0\n{sources}"
    )
}

/// The reports of a failed attestation: exit 1, no `ok:` line, and nothing
/// reads `verified=yes` for `alias`.
fn assert_refused(run: &Run, alias: &str) {
    assert_eq!(run.code, 1, "{run:?}");
    assert!(!run.stdout.contains("\nok: "), "{run:?}");
    assert!(!run.stdout.starts_with("ok: "), "{run:?}");
    let line = run.line(&format!("source {alias}: "));
    assert!(!line.contains("verified=yes"), "{run:?}");
}

// ---------------------------------------------------------------------------
// The positive case
// ---------------------------------------------------------------------------

#[test]
fn a_line_signed_by_the_human_reads_attested_yes_and_exits_0() {
    let ws = Workspace::new("positive");
    let repo = ws.trusted_repo("repo");
    let commit = repo.head_short();

    let run = repo.attest(&[]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "", "{run:?}");
    assert_eq!(
        run.line("source ask: "),
        format!(
            "source ask: unchecked (no quote_hash) stated_by=al (self, verified) commit={commit} signer={AL} verified=yes"
        )
    );
    assert!(run.line("source ask: ").ends_with("verified=yes"));
    assert!(run.stdout.contains("\nok: module=shop "), "{run:?}");

    let json = repo.attest(&["--format", "json"]);
    assert_eq!(json.code, 0, "{json:?}");
    assert!(json.stdout.contains("\"status\":\"ok\""), "{json:?}");
    assert!(
        json.stdout.contains(&format!(
            "\"verified\":true,\"verified_commit\":\"{commit}\",\"verified_by\":\"{AL}\""
        )),
        "{json:?}"
    );
    assert!(json.stdout.contains("\"verified\":1,"), "{json:?}");

    // The flags stand before the path too: a flag-first call that names
    // them is the spec form, not `check --coverage`.
    let first = repo.raki(&[
        "check",
        "--trust-rev",
        TRUSTED,
        "--require-approved",
        "spec.reqspec",
    ]);
    assert_eq!(first.code, 0, "{first:?}");
    assert_eq!(first.stdout, run.stdout);
    // With the flags of issue #184.
    let more = repo.attest(&["--public", "--require-intent", "--overlay", "overlay"]);
    assert_eq!(more.code, 0, "{more:?}");
    assert_eq!(more.stdout, run.stdout);
}

#[test]
fn claim_require_attested_refuses_unattested_holds_for_a_forge_handle_line() {
    // A forge handle on an attested line is vouched for, never attested
    // itself; on an unattested line it stays unvouched.
    let ws = Workspace::new("forge");
    let repo = ws.trusted_repo("repo");
    repo.append(
        "spec.reqspec",
        "source bob = url(\"https://example.com/issues/8\") stated_by @bob\n",
    );
    repo.commit_signed("al", "what bob said");
    let run = repo.attest(&[]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.line("source bob: ")
            .contains(&format!("stated_by=@bob (forge handle; vouched by {AL}) ")),
        "{run:?}"
    );

    repo.append(
        "spec.reqspec",
        "source eve = url(\"https://example.com/issues/9\") stated_by @eve\n",
    );
    repo.commit_unsigned("what eve said");
    let run = repo.attest(&[]);
    assert_refused(&run, "eve");
    assert!(
        run.line("source eve: ")
            .contains("stated_by=@eve (forge handle; unvouched) verified=no (unsigned"),
        "{run:?}"
    );
    // The human-signed lines keep their reading.
    assert!(
        run.line("source bob: ").ends_with("verified=yes"),
        "{run:?}"
    );
}

// ---------------------------------------------------------------------------
// The four break-it scenarios of the issue
// ---------------------------------------------------------------------------

#[test]
fn break_it_a_unsigned_commit_authored_as_the_owner_is_unattested() {
    let ws = Workspace::new("unsigned");
    let repo = ws.trusted_repo("repo");
    repo.append(
        "spec.reqspec",
        "source forged = url(\"https://example.com/issues/8\") stated_by al\n",
    );
    repo.commit_unsigned("al said so");
    let commit = repo.head_short();
    // The commit does carry the name of the owner.
    assert_eq!(repo.git(&["log", "-1", "--format=%ae"]).trim(), AL);

    let run = repo.attest(&[]);
    assert_refused(&run, "forged");
    assert_eq!(
        run.error_lines(),
        [format!(
            "error: unverified: forged (unsigned commit {commit})"
        )]
    );
    assert_eq!(
        run.line("source forged: "),
        format!(
            "source forged: unchecked (no quote_hash) stated_by=al (self, unverified) verified=no (unsigned commit {commit})"
        )
    );
    // The line the human signed is still attested.
    assert!(
        run.line("source ask: ").ends_with("verified=yes"),
        "{run:?}"
    );

    let json = repo.attest(&["--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"source_error\""),
        "{json:?}"
    );
    assert!(
        json.stdout.contains(&format!(
            "\"diagnostics\":[{{\"kind\":\"source\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\"unverified: forged (unsigned commit {commit})\"}}]"
        )),
        "{json:?}"
    );
    assert!(
        json.stdout.contains(&format!(
            "\"verified\":false,\"verified_detail\":\"unsigned commit {commit}\""
        )),
        "{json:?}"
    );
}

#[test]
fn break_it_b_commit_signed_with_the_agents_own_key_is_not_an_allowed_signer() {
    let ws = Workspace::new("agentkey");
    let repo = ws.trusted_repo("repo");
    repo.append(
        "spec.reqspec",
        "source forged = url(\"https://example.com/issues/8\") stated_by al\n",
    );
    repo.commit_signed("agent", "signed, by the wrong key");

    let run = repo.attest(&[]);
    assert_refused(&run, "forged");
    assert!(
        run.stderr
            .contains("error: unverified: forged (signer not in allowed signers"),
        "{run:?}"
    );
    assert!(
        run.line("source forged: ")
            .contains("verified=no (signer not in allowed signers"),
        "{run:?}"
    );
}

#[test]
fn break_it_c_agent_adds_its_key_to_the_signers_file_and_is_signers_tampered() {
    let ws = Workspace::new("repin");
    let repo = ws.trusted_repo("repo");
    // The agent lists its own key under the name of the owner, declares
    // nothing else, and signs the commit with that key: under the changed
    // file every commit is signed by a listed key.
    repo.append(SIGNERS, &ws.signer_line(AL, "agent"));
    repo.append(
        "spec.reqspec",
        "source forged = url(\"https://example.com/issues/8\") stated_by al\n",
    );
    repo.commit_signed("agent", "add a signer and a source");

    let run = repo.attest(&[]);
    assert_refused(&run, "forged");
    assert!(
        run.stderr
            .contains(&format!("error: signers-tampered: {SIGNERS} ")),
        "{run:?}"
    );
    // The trust root is the file at the revision: the agent's key is not
    // in it, so its line is not attested either.
    assert!(
        run.line("source forged: ")
            .contains("verified=no (signer not in allowed signers"),
        "{run:?}"
    );
    let json = repo.attest(&["--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"source_error\""),
        "{json:?}"
    );
    assert!(json.stdout.contains("\"signers-tampered: "), "{json:?}");

    // Had the working tree been the trust root, the same commit would pass:
    // with the tag moved to it (which only the operator can do) it does.
    repo.git(&["tag", "-f", TRUSTED]);
    let moved = repo.attest(&[]);
    assert_eq!(moved.code, 0, "{moved:?}");
}

#[test]
fn break_it_d_propose_approve_apply_committed_unsigned_is_unattested() {
    let ws = Workspace::new("flow");
    let repo = ws.trusted_repo("repo");
    // The agent runs the real flow and names the owner as the approver.
    let proposal = repo.propose_approve_apply(AL);
    repo.commit_unsigned("approved by al, honest");
    let commit = repo.head_short();

    let run = repo.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.error_lines(),
        [format!(
            "error: unverified: {proposal} (unsigned commit {commit})"
        )]
    );
    assert_eq!(
        run.line("approval "),
        format!("approval {proposal}: verified=no (unsigned commit {commit})")
    );
    assert!(!run.stdout.contains("ok: module="), "{run:?}");
    let json = repo.attest(&["--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"source_error\""),
        "{json:?}"
    );
    assert!(
        json.stdout
            .contains("\"approvals\":1,\"approvals_verified\":0"),
        "{json:?}"
    );

    // Signed with the agent's own key it is no better.
    repo.git(&["reset", "-q", "--soft", "HEAD~1"]);
    repo.commit_signed("agent", "approved by al, signed by the agent");
    let run = repo.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    assert!(
        run.stderr.contains(&format!(
            "error: unverified: {proposal} (signer not in allowed signers"
        )),
        "{run:?}"
    );
}

// ---------------------------------------------------------------------------
// Approvals
// ---------------------------------------------------------------------------

#[test]
fn an_approval_added_by_its_approver_passes_and_a_later_change_is_tampered() {
    let ws = Workspace::new("approval");
    let repo = ws.trusted_repo("repo");
    let proposal = repo.propose_approve_apply(AL);
    repo.commit_signed("al", "approve the red button");
    let commit = repo.head_short();

    let run = repo.attest(&[]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "", "{run:?}");
    assert_eq!(
        run.line("approval "),
        format!("approval {proposal}: commit={commit} signer={AL} verified=yes")
    );
    let json = repo.attest(&["--format", "json"]);
    assert!(
        json.stdout
            .contains("\"approvals\":1,\"approvals_verified\":1"),
        "{json:?}"
    );

    // A change in the working tree is already not the record.
    let file = repo.approval_file(&proposal);
    let original = std::fs::read_to_string(repo.dir.join(&file)).expect("read approval");
    repo.write(&file, &original.replace("via: pipe", "via: tty"));
    let run = repo.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.error_lines(),
        [format!(
            "error: tampered: {proposal} (modified in the working tree)"
        )]
    );

    // A later commit that modifies the file is `tampered`, even one that
    // the approver signs.
    repo.commit_signed("al", "edit the approval");
    let modifier = repo.head_short();
    let run = repo.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.error_lines(),
        [format!(
            "error: tampered: {proposal} (modified by commit {modifier})"
        )]
    );
    assert_eq!(
        run.line("approval "),
        format!("approval {proposal}: tampered (modified by commit {modifier})")
    );
    assert!(!run.stdout.contains("ok: module="), "{run:?}");
}

#[test]
fn an_approval_signed_by_another_allowed_signer_is_not_attested() {
    let ws = Workspace::new("other");
    let repo = ws.repo("repo");
    // Two allowed signers, both declared people.
    repo.write(
        SIGNERS,
        &format!("{}{}", ws.signer_line(AL, "al"), ws.signer_line(BO, "bo")),
    );
    repo.write(
        "spec.reqspec",
        &spec(&format!("person bo {{\n  email = \"{BO}\"\n}}\n{ASK}")),
    );
    repo.commit_signed("al", "spec and signers");
    repo.git(&["tag", TRUSTED]);

    // The record says `al` approved; `bo` signs the commit that adds it.
    let proposal = repo.propose_approve_apply(AL);
    repo.commit_signed("bo", "al approved, bo says");
    let commit = repo.head_short();
    let run = repo.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.error_lines(),
        [format!(
            "error: unverified: {proposal} (signed by {BO}, not by approved-by al, commit {commit})"
        )]
    );
    assert!(!run.line("approval ").contains("verified=yes"), "{run:?}");
}

#[test]
fn an_approval_that_is_not_committed_is_unattested() {
    let ws = Workspace::new("pending");
    let repo = ws.trusted_repo("repo");
    let proposal = repo.propose_approve_apply(AL);
    let run = repo.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.error_lines(),
        [format!(
            "error: unverified: {proposal} (approval is not committed)"
        )]
    );
}

// ---------------------------------------------------------------------------
// Two repositories: the public spec and the overlay spec
// ---------------------------------------------------------------------------

#[test]
fn an_overlay_spec_line_is_blamed_in_the_repository_of_the_overlay() {
    let ws = Workspace::new("overlay");
    let public = ws.trusted_repo("public");
    // The overlay spec lives in a second repository with its own history.
    let overlay = ws.repo("private");
    overlay.write(
        "overlay.reqspec",
        "extends \"shop\"\nsource secret = url(\"https://example.com/issues/9\") stated_by al\n",
    );
    overlay.commit_signed("al", "a private source");
    let overlay_commit = overlay.head_short();
    let public_commit = public.head_short();
    assert_ne!(overlay_commit, public_commit);

    let check = |extra: &[&str]| {
        let mut args = vec![
            "check",
            "spec.reqspec",
            "--overlay-spec",
            "../private/overlay.reqspec",
        ];
        args.extend_from_slice(&ATTEST);
        args.extend_from_slice(extra);
        public.raki(&args)
    };
    let run = check(&[]);
    assert_eq!(run.code, 0, "{run:?}");
    // Each line names a commit of its own repository.
    assert!(
        run.line("source ask: ")
            .ends_with(&format!("commit={public_commit} signer={AL} verified=yes")),
        "{run:?}"
    );
    assert!(
        run.line("source secret: ")
            .ends_with(&format!("commit={overlay_commit} signer={AL} verified=yes")),
        "{run:?}"
    );
    let json = check(&["--format", "json"]);
    assert!(
        json.stdout.contains(&format!(
            "\"origin\":\"overlay\",\"evidence\":false,\"detail\":\"no quote_hash\",\"stated_by\":\"al\",\"stated_by_kind\":\"self\",\"verified\":true,\"verified_commit\":\"{overlay_commit}\""
        )),
        "{json:?}"
    );

    // An unsigned commit in the overlay repository fails the overlay line
    // and leaves the public line alone.
    overlay.append(
        "overlay.reqspec",
        "source forged = url(\"https://example.com/issues/10\") stated_by al\n",
    );
    overlay.commit_unsigned("al said so, privately");
    let forged_commit = overlay.head_short();
    let run = check(&[]);
    assert_refused(&run, "forged");
    assert_eq!(
        run.error_lines(),
        [format!(
            "error: unverified: forged (unsigned commit {forged_commit})"
        )]
    );
    assert!(
        run.line("source ask: ").ends_with("verified=yes"),
        "{run:?}"
    );
    assert!(
        run.line("source secret: ").ends_with("verified=yes"),
        "{run:?}"
    );

    // A spec that starts with `extends`, checked alone, is judged in its
    // own repository as well. It has no signers line of its own here.
    let alone = overlay.raki(&[
        "check",
        "overlay.reqspec",
        "--require-approved",
        "--trust-rev",
        "HEAD",
    ]);
    assert_eq!(alone.code, 1, "{alone:?}");
    assert_eq!(
        alone.error_lines(),
        ["error: attestation: the spec has no signers line"]
    );
}

// ---------------------------------------------------------------------------
// The trust root
// ---------------------------------------------------------------------------

#[test]
fn claim_trust_rev_reads_signers_at_revision_holds_for_the_working_tree_copy() {
    let ws = Workspace::new("worktree");
    let repo = ws.trusted_repo("repo");
    // Changed and not committed: the working tree is never the trust root.
    repo.append(SIGNERS, &ws.signer_line(AGENT, "agent"));
    let run = repo.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(run.error_lines().len(), 1, "{run:?}");
    assert!(
        run.stderr.contains(&format!(
            "error: signers-tampered: {SIGNERS} is not the file of {TRUSTED} (the working tree differs)"
        )),
        "{run:?}"
    );
    assert!(!run.stdout.contains("ok: module="), "{run:?}");

    // Deleted from the working tree: the signers at the revision still
    // judge the lines, and the deletion is reported.
    std::fs::remove_file(repo.dir.join(SIGNERS)).expect("remove signers");
    let run = repo.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    assert!(run.stderr.contains("error: signers-tampered: "), "{run:?}");
    assert!(
        run.line("source ask: ").ends_with("verified=yes"),
        "{run:?}"
    );
}

#[test]
fn claim_trust_rev_reads_signers_at_revision_holds_when_the_revision_predates_a_key() {
    // The signers file at the trusted revision lists `al` only. A later,
    // human-signed commit adds `bo`. Until the operator moves the trusted
    // revision, a line signed by `bo` is not attested.
    let ws = Workspace::new("predates");
    let repo = ws.trusted_repo("repo");
    repo.append(SIGNERS, &ws.signer_line(BO, "bo"));
    repo.append(
        "spec.reqspec",
        &format!("person bo {{\n  email = \"{BO}\"\n}}\n"),
    );
    repo.commit_signed("al", "welcome bo");
    repo.append(
        "spec.reqspec",
        "source late = url(\"https://example.com/issues/8\") stated_by bo\n",
    );
    repo.commit_signed("bo", "bo said so");

    let run = repo.attest(&[]);
    assert_refused(&run, "late");
    assert!(run.stderr.contains("error: signers-tampered: "), "{run:?}");
    assert!(
        run.stderr
            .contains("error: unverified: late (signer not in allowed signers"),
        "{run:?}"
    );

    repo.git(&["tag", "-f", TRUSTED, "HEAD~1"]);
    let run = repo.attest(&[]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.line("source late: ")
            .ends_with(&format!("signer={BO} verified=yes")),
        "{run:?}"
    );
}

#[test]
fn a_trust_root_that_cannot_be_read_is_one_error_and_never_attested_yes() {
    let ws = Workspace::new("root");
    let repo = ws.trusted_repo("repo");

    let one_error = |run: &Run, wanted: &str| {
        assert_eq!(run.code, 1, "{run:?}");
        assert_eq!(run.error_lines(), [wanted], "{run:?}");
        assert!(!run.stdout.contains("verified=yes"), "{run:?}");
        assert!(
            run.stdout.contains("verified=no (no trusted signers)"),
            "{run:?}"
        );
        assert!(!run.stdout.contains("ok: module="), "{run:?}");
    };

    // A revision that names no commit.
    for rev in ["no-such-rev", "--all", "HEAD:spec.reqspec"] {
        let run = repo.raki(&[
            "check",
            "spec.reqspec",
            "--require-approved",
            "--trust-rev",
            rev,
        ]);
        one_error(
            &run,
            &format!(
                "error: attestation: cannot resolve --trust-rev {rev} to a commit in the repository of spec.reqspec"
            ),
        );
    }

    // A signers path that is not there at the revision.
    repo.write(
        "spec.reqspec",
        &spec(ASK).replace(SIGNERS, "keys/other_signers"),
    );
    repo.write("keys/other_signers", &ws.signer_line(AL, "al"));
    repo.commit_signed("al", "another signers file");
    let run = repo.attest(&[]);
    one_error(
        &run,
        &format!("error: attestation: cannot read signers keys/other_signers at {TRUSTED}"),
    );
    let json = repo.attest(&["--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"source_error\""),
        "{json:?}"
    );
    assert!(!json.stdout.contains("\"verified\":true"), "{json:?}");

    // A spec with no signers line.
    repo.write(
        "spec.reqspec",
        &spec(ASK).replace(&format!("signers \"{SIGNERS}\"\n"), ""),
    );
    repo.commit_signed("al", "no signers line");
    let run = repo.attest(&[]);
    one_error(&run, "error: attestation: the spec has no signers line");

    // A spec outside every git repository.
    std::fs::write(ws.root().join("spec.reqspec"), spec(ASK)).expect("write spec");
    let outside = Repo {
        ws: &ws,
        dir: ws.root().to_path_buf(),
    };
    let run = outside.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    assert!(!run.stdout.contains("verified=yes"), "{run:?}");
    assert!(
        run.stderr
            .contains("error: attestation: cannot resolve --trust-rev trusted"),
        "{run:?}"
    );
}

// ---------------------------------------------------------------------------
// Other reasons
// ---------------------------------------------------------------------------

#[test]
fn an_uncommitted_line_and_an_undeclared_principal_have_their_own_wording() {
    let ws = Workspace::new("reasons");
    let repo = ws.repo("repo");
    // `bo` is an allowed signer, and no person of the spec.
    repo.write(
        SIGNERS,
        &format!("{}{}", ws.signer_line(AL, "al"), ws.signer_line(BO, "bo")),
    );
    repo.write("spec.reqspec", &spec(ASK));
    repo.commit_signed("al", "spec and signers");
    repo.git(&["tag", TRUSTED]);

    repo.append(
        "spec.reqspec",
        "source stranger = url(\"https://example.com/issues/8\") stated_by al\n",
    );
    repo.commit_signed("bo", "bo vouches");
    let commit = repo.head_short();
    repo.append(
        "spec.reqspec",
        "source draft = url(\"https://example.com/issues/9\") stated_by al\n",
    );

    let run = repo.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.error_lines(),
        [
            format!(
                "error: unverified: stranger (principal {BO} is not a declared person, commit {commit})"
            ),
            "error: unverified: draft (line is not committed)".to_owned(),
        ]
    );
    assert!(
        run.line("source stranger: ")
            .ends_with(&format!(
                "(self, unverified) verified=no (principal {BO} is not a declared person, commit {commit})"
            )),
        "{run:?}"
    );
    assert!(
        run.line("source draft: ")
            .ends_with("verified=no (line is not committed)"),
        "{run:?}"
    );
    assert!(
        run.line("source ask: ").ends_with("verified=yes"),
        "{run:?}"
    );
}

#[test]
fn a_flagged_source_keeps_status_drift_beside_an_attestation_error() {
    let ws = Workspace::new("drift");
    let repo = ws.trusted_repo("repo");
    repo.write("quote.txt", "The checkout button must stay red.\n");
    let added = overlay::snap(
        &repo.dir,
        &[
            "add",
            "--url",
            "https://example.com/issues/8",
            "--quote-file",
            "quote.txt",
            "--alias",
            "quoted",
            "--overlay",
            "overlay",
        ],
    );
    std::fs::remove_file(repo.dir.join("quote.txt")).expect("remove quote");
    repo.append("spec.reqspec", &format!("{}\n", added.trim_end()));
    repo.commit_unsigned("a quoted source");
    let commit = repo.head_short();

    // No source is flagged: the attestation error alone is `source_error`.
    let json = repo.attest(&["--overlay", "overlay", "--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"source_error\""),
        "{json:?}"
    );
    assert!(
        json.stdout.contains(&format!(
            "\"diagnostics\":[{{\"kind\":\"source\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\"unverified: quoted (unsigned commit {commit})\"}}]"
        )),
        "{json:?}"
    );

    // The statement is deleted at its source: the source is flagged.
    overlay::snap(
        &repo.dir,
        &[
            "refresh",
            "--url",
            "https://example.com/issues/8",
            "--deleted",
            "--overlay",
            "overlay",
        ],
    );
    let json = repo.attest(&["--overlay", "overlay", "--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(json.stdout.contains("\"status\":\"drift\""), "{json:?}");
    assert!(json.stdout.contains("\"unverified: quoted ("), "{json:?}");
    let text = repo.attest(&["--overlay", "overlay"]);
    assert_eq!(text.code, 1, "{text:?}");
    assert!(
        text.line("source quoted: ")
            .starts_with("source quoted: edited (deleted at source) "),
        "{text:?}"
    );
    assert!(!text.stdout.contains("ok: module="), "{text:?}");
}

// ---------------------------------------------------------------------------
// Usage errors
// ---------------------------------------------------------------------------

#[test]
fn the_two_flags_are_usage_errors_unless_given_once_and_together() {
    let ws = Workspace::new("usage");
    let repo = ws.trusted_repo("repo");
    let cases: [&[&str]; 8] = [
        &["check", "spec.reqspec", "--require-approved"],
        &["check", "spec.reqspec", "--trust-rev", TRUSTED],
        &["check", "spec.reqspec", "--require-approved", "--trust-rev"],
        &["check", "spec.reqspec", "--trust-rev", "--require-approved"],
        &[
            "check",
            "spec.reqspec",
            "--require-approved",
            "--require-approved",
            "--trust-rev",
            TRUSTED,
        ],
        &[
            "check",
            "spec.reqspec",
            "--require-approved",
            "--trust-rev",
            TRUSTED,
            "--trust-rev",
            TRUSTED,
        ],
        &["check", "--require-approved", "spec.reqspec"],
        &["check", "--trust-rev", TRUSTED, "spec.reqspec"],
    ];
    for args in cases {
        let run = repo.raki(args);
        assert_eq!(run.code, 2, "{args:?}: {run:?}");
        assert_eq!(run.stdout, "", "{args:?}: {run:?}");
        assert!(run.stderr.starts_with("raki check: "), "{args:?}: {run:?}");
        // With `--format json` the exit code is the same and the status of
        // the envelope is `usage_error`, as for every usage error of
        // `check`.
        let mut json = args.to_vec();
        json.extend_from_slice(&["--format", "json"]);
        let run = repo.raki(&json);
        assert_eq!(run.code, 2, "{json:?}: {run:?}");
        assert!(
            run.stdout.contains("\"status\":\"usage_error\""),
            "{json:?}: {run:?}"
        );
        assert!(run.stdout.contains("\"items\":[]"), "{json:?}: {run:?}");
    }
}

// ---------------------------------------------------------------------------
// Without the flag, and without a working git
// ---------------------------------------------------------------------------

/// A directory with a `git` that records every call in `calls` and then
/// does what `body` says.
fn fake_git(ws: &Workspace, name: &str, body: &str) -> (PathBuf, PathBuf) {
    let bin = ws.root().join(name);
    std::fs::create_dir_all(&bin).expect("bin dir");
    let calls = bin.join("calls");
    let script = format!("#!/bin/sh\necho \"$@\" >> '{}'\n{body}\n", calls.display());
    let git = bin.join("git");
    std::fs::write(&git, script).expect("write fake git");
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    (bin, calls)
}

#[test]
fn without_require_attested_nothing_changes_and_no_git_is_started() {
    let ws = Workspace::new("plain");
    let repo = ws.trusted_repo("repo");
    // An unsigned line and an unsigned approval: neither is reported.
    repo.append(
        "spec.reqspec",
        "source forged = url(\"https://example.com/issues/8\") stated_by @x\n",
    );
    repo.propose_approve_apply(AL);
    repo.commit_unsigned("nobody checks");
    let (bin, calls) = fake_git(&ws, "bin", "exit 0");

    let run = repo.raki_path(&["check", "spec.reqspec"], Some(&bin));
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "");
    assert_eq!(
        run.stdout,
        "source ask: unchecked (no quote_hash) stated_by=al (self, unverified)\n\
         source forged: unchecked (no quote_hash) stated_by=@x (forge handle; unvouched)\n\
         intent: sources=2 current=0 flagged=0 lost=0\n\
         ok: module=shop people=1 sources=2 segments=2 claims=1\n"
    );
    let json = repo.raki_path(&["check", "spec.reqspec", "--format", "json"], Some(&bin));
    assert_eq!(json.code, 0, "{json:?}");
    assert!(!json.stdout.contains("verified"), "{json:?}");
    assert!(!json.stdout.contains("approvals"), "{json:?}");
    assert!(
        !calls.exists(),
        "git was started without --require-approved"
    );

    // With the flag git is started.
    let run = repo.raki_path(
        &[
            "check",
            "spec.reqspec",
            "--require-approved",
            "--trust-rev",
            TRUSTED,
        ],
        Some(&bin),
    );
    assert_eq!(run.code, 1, "{run:?}");
    assert!(
        calls.exists(),
        "git was not started under --require-approved"
    );
}

#[test]
fn a_git_that_fails_or_is_missing_never_gives_attested_yes() {
    let ws = Workspace::new("nogit");
    let repo = ws.trusted_repo("repo");
    repo.propose_approve_apply(AL);
    repo.commit_signed("al", "approve");
    // Everything is signed by the human: the real git says yes.
    assert_eq!(repo.attest(&[]).code, 0);

    let args = [
        "check",
        "spec.reqspec",
        "--require-approved",
        "--trust-rev",
        TRUSTED,
    ];
    let refused = |run: &Run| {
        assert_eq!(run.code, 1, "{run:?}");
        assert!(!run.stdout.contains("verified=yes"), "{run:?}");
        assert!(!run.stdout.contains("ok: module="), "{run:?}");
        assert!(!run.stderr.contains("panicked"), "{run:?}");
        assert!(
            run.stderr
                .contains("error: attestation: cannot resolve --trust-rev"),
            "{run:?}"
        );
    };
    // A git that fails.
    let (failing, _) = fake_git(&ws, "failing", "exit 1");
    refused(&repo.raki_path(&args, Some(&failing)));
    // A git that succeeds and says nothing.
    let (silent, _) = fake_git(&ws, "silent", "exit 0");
    refused(&repo.raki_path(&args, Some(&silent)));
    // No git at all.
    let empty = ws.root().join("empty-path");
    std::fs::create_dir_all(&empty).expect("empty dir");
    refused(&repo.raki_path(&args, Some(&empty)));
    let json = repo.raki_path(
        &[
            "check",
            "spec.reqspec",
            "--require-approved",
            "--trust-rev",
            TRUSTED,
            "--format",
            "json",
        ],
        Some(&empty),
    );
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"source_error\""),
        "{json:?}"
    );
    assert!(!json.stdout.contains("\"verified\":true"), "{json:?}");
}

#[test]
fn a_git_that_answers_the_revision_and_no_signature_question_gives_attested_no() {
    // git resolves the revision and shows the signers file, then fails on
    // blame and on the signature: every line is `verified=no`.
    let ws = Workspace::new("halfgit");
    let repo = ws.trusted_repo("repo");
    let real = repo.git(&["rev-parse", TRUSTED]).trim().to_owned();
    let signers = ws.signer_line(AL, "al");
    let body = format!(
        "case \" $* \" in\n  *' rev-parse '*) echo {real}; exit 0;;\n  *' show '*) printf '%s' '{signers}'; exit 0;;\n  *) exit 1;;\nesac"
    );
    let (bin, _) = fake_git(&ws, "half", &body);
    let run = repo.raki_path(
        &[
            "check",
            "spec.reqspec",
            "--require-approved",
            "--trust-rev",
            TRUSTED,
        ],
        Some(&bin),
    );
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.error_lines(),
        ["error: unverified: ask (no commit for the line)"]
    );
    assert!(!run.stdout.contains("verified=yes"), "{run:?}");
}
