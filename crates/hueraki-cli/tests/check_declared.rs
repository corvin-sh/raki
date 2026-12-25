//! Process tests for issue #234 (self-reversal step 6, batch 2): behaviour of
//! `raki check <spec>` that ADR-0018, ADR-0019, ADR-0020 and ADR-0023 state
//! and that no test showed yet. Every test asserts what the code already
//! does; none of them changes it.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! in a temp directory of its own. The tests that need signatures build a
//! throwaway git repository there and sign with ssh keys that `ssh-keygen`
//! makes there. No global or system git configuration is read, and nothing
//! touches the network or the tree of this repository.
//!
//! Same style as `tests/check_intent.rs` and `tests/check_attested.rs`: zero
//! external test crates, RAII temp-dir guard.

#![forbid(unsafe_code)]
#![cfg(unix)]

#[path = "support/raki_env.rs"]
mod raki_env;

#[path = "support/overlay.rs"]
mod overlay;

use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const AL: &str = "al@example.com";
const URL: &str = "https://example.com/issues/7";
const OTHER_URL: &str = "https://example.com/issues/8";
const QUOTE: &str = "The checkout button must stay red.\n";
const CHANGED_QUOTE: &str = "The checkout button may be any colour.\n";
const SIGNERS: &str = "keys/allowed_signers";
const TRUSTED: &str = "trusted";

#[derive(Debug, PartialEq, Eq)]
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
}

/// A temp directory. Removed on drop.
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
        let path = std::env::temp_dir().join(format!("raki-declared-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&path).expect("temp dir create");
        Workspace(path)
    }

    fn root(&self) -> &Path {
        &self.0
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent dir");
        }
        std::fs::write(path, text).expect("write file");
    }

    fn append(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        let mut all = std::fs::read_to_string(&path).expect("read file");
        all.push_str(text);
        std::fs::write(path, all).expect("write file");
    }

    /// A command that runs in the workspace with no configuration and no
    /// repository from outside.
    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        raki_env::scrub(&mut command);
        command
            .current_dir(&self.0)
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

    /// Run `raki <args>` with extra environment variables and, when given,
    /// bytes on its stdin.
    fn raki_with(&self, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Run {
        let mut command = self.command(env!("CARGO_BIN_EXE_raki"));
        command.args(args);
        for (name, value) in env {
            command.env(name, value);
        }
        if stdin.is_some() {
            command.stdin(Stdio::piped());
        }
        let mut child = command.spawn().expect("start raki");
        if let Some(bytes) = stdin {
            let mut pipe = child.stdin.take().expect("stdin pipe");
            // raki may never read it; a closed pipe is fine.
            let _ = pipe.write_all(bytes);
        }
        let output = child.wait_with_output().expect("run raki");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
            stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
        }
    }

    fn raki(&self, args: &[&str]) -> Run {
        self.raki_with(args, &[], None)
    }

    /// `raki check <args> --overlay overlay`.
    fn check(&self, args: &[&str]) -> Run {
        let mut all = vec!["check"];
        all.extend_from_slice(args);
        all.extend_from_slice(&["--overlay", "overlay"]);
        self.raki(&all)
    }

    /// Write the overlay `overlay` as the cut snap command did
    /// (issue #310): `add`, `refresh` or `purge`.
    fn snap(&self, args: &[&str]) -> String {
        let mut all = args.to_vec();
        all.extend_from_slice(&["--overlay", "overlay"]);
        overlay::snap(&self.0, &all)
    }

    /// Store `text` as the quote of `url` under `alias` and return the
    /// finished `source` line.
    fn add(&self, url: &str, alias: &str, text: &str) -> String {
        self.write("quote.txt", text);
        let line = self.snap(&[
            "add",
            "--url",
            url,
            "--quote-file",
            "quote.txt",
            "--alias",
            alias,
        ]);
        std::fs::remove_file(self.0.join("quote.txt")).expect("remove quote");
        line.trim_end().to_owned()
    }

    /// Run git in the workspace; it must succeed. Returns its stdout.
    fn git(&self, args: &[&str]) -> String {
        let output = self.command("git").args(args).output().expect("run git");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("git stdout utf8")
    }

    /// The private key file of `name`, kept beside the workspace files in
    /// `secret/`, made on first use.
    fn key(&self, name: &str) -> PathBuf {
        let dir = self.0.join("secret");
        std::fs::create_dir_all(&dir).expect("key dir");
        let path = dir.join(name);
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

    /// Stage everything but the keys and commit it with the ssh key of
    /// `signer`.
    fn commit_signed(&self, signer: &str, message: &str) {
        let key = format!("user.signingkey={}", self.key(signer).display());
        self.git(&["add", "-A"]);
        self.git(&["-c", &key, "commit", "-q", "-S", "-m", message]);
    }

    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"]).trim().to_owned()
    }

    /// Make the workspace a git repository with the signers file (`al`
    /// only) and a spec with one `url(...)` source line, committed with the
    /// key of `al` and tagged `trusted`.
    fn trusted_repo(&self) {
        self.git(&["init", "-q", "-b", "main"]);
        self.git(&["config", "user.name", "Al Owner"]);
        self.git(&["config", "user.email", AL]);
        self.git(&["config", "gpg.format", "ssh"]);
        self.write(".gitignore", "secret/\n");
        self.write(SIGNERS, &self.signer_line(AL, "al"));
        self.write(
            "spec.reqspec",
            &format!("{}source ask = url(\"{URL}\") stated_by al\n", head(true)),
        );
        self.commit_signed("al", "spec and signers");
        self.git(&["tag", TRUSTED]);
    }

    /// `raki check spec.reqspec --require-approved --trust-rev trusted`.
    fn attest(&self) -> Run {
        self.raki(&ATTEST)
    }
}

const ATTEST: [&str; 5] = [
    "check",
    "spec.reqspec",
    "--require-approved",
    "--trust-rev",
    TRUSTED,
];

/// The head every test spec shares: module `shop`, the host of the test
/// URLs, one person and one priority; with `signers`, the signers line.
fn head(signers: bool) -> String {
    let signers = if signers {
        format!("signers \"{SIGNERS}\"\n")
    } else {
        String::new()
    };
    format!(
        "module shop\nhosts example.com\n{signers}person al {{\n  email = \"{AL}\"\n}}\npriority P0 = 0\n"
    )
}

/// A requirement `name` that cites the source `alias`: 8 lines.
fn claim(name: &str, alias: &str) -> String {
    format!(
        "requirement {name}\n  owner al\n  priority P0\n  source {alias}\n{{\n  subject checkout.{name}\n  must design_ui.{name} == red\n}}\n"
    )
}

fn hash_of(source_line: &str) -> String {
    let rest = source_line
        .split("quote_hash \"")
        .nth(1)
        .expect("a quote_hash");
    rest.split('"').next().expect("closing quote").to_owned()
}

/// A `url(...)` source line with a hash that no snapshot records.
fn plain_source(alias: &str, digit: char, tail: &str) -> String {
    format!(
        "source {alias} = url(\"https://example.com/plain/{alias}\") quote_hash \"sha256:{}\"{tail}",
        digit.to_string().repeat(64)
    )
}

// ---------------------------------------------------------------------------
// ADR-0018: exit codes of the states, overlay files that cannot be read
// ---------------------------------------------------------------------------

/// `claim_unflagged_intent_states_exit_0`: a spec whose only source is
/// `current` or `unchecked` (no snapshot, no quote hash, purged) exits 0
/// and its JSON status is `ok`.
#[test]
fn the_four_unflagged_states_exit_0_with_json_status_ok() {
    let ws = Workspace::new("unflagged");
    let verified = ws.add(URL, "ask", QUOTE);
    let purged = ws.add(OTHER_URL, "gone", CHANGED_QUOTE);
    ws.snap(&["purge", &hash_of(&purged), "--by", AL]);
    let no_snapshot = plain_source("nowhere", 'a', "");
    let link_only = "source link = url(\"https://example.com/issues/9\")".to_owned();

    let cases = [
        ("ask", verified, "current", "source ask: current"),
        (
            "nowhere",
            no_snapshot,
            "unchecked",
            "source nowhere: unchecked (no snapshot)",
        ),
        (
            "link",
            link_only,
            "unchecked",
            "source link: unchecked (no quote_hash)",
        ),
        (
            "gone",
            purged,
            "unchecked",
            "source gone: unchecked (purged)",
        ),
    ];
    for (alias, source, state, line) in cases {
        ws.write(
            "spec.reqspec",
            &format!("{}{source}\n{}", head(false), claim("red_cta", alias)),
        );
        let text = ws.check(&["spec.reqspec"]);
        assert_eq!(text.code, 0, "{state}: {text:?}");
        assert_eq!(text.stderr, "", "{state}");
        assert_eq!(text.line("source "), line, "{state}");
        assert!(
            text.stdout.contains("\nok: module=shop "),
            "{state}: {text:?}"
        );

        let json = ws.check(&["spec.reqspec", "--format", "json"]);
        assert_eq!(json.code, 0, "{state}: {json:?}");
        assert!(
            json.stdout
                .contains("\"command\":\"check\",\"status\":\"ok\","),
            "{state}: {json:?}"
        );
        assert!(
            json.stdout.contains(&format!("\"state\":\"{state}\"")),
            "{state}: {json:?}"
        );
    }
}

/// `claim_malformed_or_unreadable_overlay_never_verifies`: an overlay file
/// that is there and cannot be read is exit 2 with status `missing_input`, and
/// no source reads `current`.
#[test]
fn an_overlay_file_that_cannot_be_read_exits_66_and_never_verifies() {
    let ws = Workspace::new("missing_input");
    let line = ws.add(URL, "ask", QUOTE);
    ws.write(
        "spec.reqspec",
        &format!("{}{line}\n{}", head(false), claim("red_cta", "ask")),
    );
    assert_eq!(
        ws.check(&["spec.reqspec"]).line("source "),
        "source ask: current"
    );

    // The text of the snapshot is a directory now: it exists and no read
    // of it succeeds, for any user.
    let text_file = std::fs::read_dir(ws.root().join("overlay/snap"))
        .expect("snap dir")
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|ext| ext == "txt"))
        .expect("the snapshot text");
    std::fs::remove_file(&text_file).expect("remove text");
    std::fs::create_dir(&text_file).expect("a directory in its place");

    let text = ws.check(&["spec.reqspec"]);
    assert_eq!(text.code, 2, "{text:?}");
    assert_eq!(text.stdout, "", "{text:?}");
    assert!(
        text.stderr
            .starts_with("raki check: cannot read overlay/snap/"),
        "{text:?}"
    );

    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert_eq!(json.code, 2, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"missing_input\""),
        "{json:?}"
    );
    assert!(json.stdout.contains("\"items\":[]"), "{json:?}");
    assert!(!json.stdout.contains("\"current\""), "{json:?}");
}

// ---------------------------------------------------------------------------
// ADR-0019: the git calls of the attestation check, approval records
// ---------------------------------------------------------------------------

/// The first `git` on `PATH`.
fn real_git() -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH");
    std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|candidate| candidate.is_file())
        .expect("git on PATH")
}

/// `claim_attestation_git_calls_are_scrubbed`: the variables that point git
/// at another repository or lend it another object store do not reach the
/// git that raki starts, its stdin is closed, and nothing in the
/// configuration of the repository chooses the signers file, the verifier
/// or a commit that stands in for the one blamed.
#[test]
fn attestation_git_calls_ignore_the_environment_stdin_and_the_repository_configuration() {
    let ws = Workspace::new("scrub");
    ws.trusted_repo();
    let clean = ws.attest();
    assert_eq!(clean.code, 0, "{clean:?}");
    assert!(
        clean.line("source ask: ").ends_with("verified=yes"),
        "{clean:?}"
    );

    // ---- the environment ----
    // Another, empty repository. A git that honoured one of the variables
    // would not find the revision `trusted` or the objects of the commits.
    let other = Workspace::new("scrub-other");
    other.git(&["init", "-q"]);
    let other_git = other.root().join(".git");
    let other_objects = other_git.join("objects");
    let junk_index = other.root().join("no-such-index");
    let variables = [
        ("GIT_DIR", other_git.to_str().expect("utf8 path")),
        ("GIT_WORK_TREE", other.root().to_str().expect("utf8 path")),
        ("GIT_INDEX_FILE", junk_index.to_str().expect("utf8 path")),
        ("GIT_COMMON_DIR", other_git.to_str().expect("utf8 path")),
        (
            "GIT_OBJECT_DIRECTORY",
            other_objects.to_str().expect("utf8 path"),
        ),
        (
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            other_objects.to_str().expect("utf8 path"),
        ),
    ];
    let pointed_away = ws.raki_with(&ATTEST, &variables, None);
    assert_eq!(pointed_away, clean);

    // A `git` that writes down the `GIT_*` variables it was given and
    // whatever it can read on stdin, and then is the real git.
    let bin = ws.root().join("secret/bin");
    std::fs::create_dir_all(&bin).expect("bin dir");
    let seen_env = ws.root().join("secret/seen-env");
    let seen_stdin = ws.root().join("secret/seen-stdin");
    let wrapper = bin.join("git");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nenv | grep '^GIT_' >> '{}'\ncat >> '{}'\nexec '{}' \"$@\"\n",
            seen_env.display(),
            seen_stdin.display(),
            real_git().display()
        ),
    )
    .expect("write wrapper");
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").expect("PATH is utf8")
    );
    let mut with_wrapper = variables.to_vec();
    with_wrapper.push(("PATH", &path));
    let watched = ws.raki_with(
        &ATTEST,
        &with_wrapper,
        Some(b"words on the stdin of raki\n"),
    );
    assert_eq!(watched, clean);
    let env = std::fs::read_to_string(&seen_env).expect("the wrapper ran");
    for (name, _) in &variables {
        assert!(
            !env.lines()
                .any(|line| line.starts_with(&format!("{name}="))),
            "{name} reached git:\n{env}"
        );
    }
    assert!(
        env.lines().any(|line| line == "GIT_NO_REPLACE_OBJECTS=1"),
        "{env}"
    );
    assert_eq!(
        std::fs::read(&seen_stdin).expect("the wrapper ran"),
        b"",
        "git could read the stdin of raki"
    );

    // ---- the configuration of the repository ----
    // The agent signs a new line with its own key.
    ws.append(
        "spec.reqspec",
        "source forged = url(\"https://example.com/issues/8\") stated_by al\n",
    );
    ws.commit_signed("agent", "signed by the agent");
    let forged = ws.head();
    let refused = format!(
        "error: unverified: forged (signer not in allowed signers, commit {})\n",
        &forged[..7]
    );
    let good = format!("G\t{AL}\n");
    let signature = |config: &[&str], commit: &str| {
        let mut args = config.to_vec();
        args.extend_from_slice(&["log", "-1", "--format=%G?%x09%GS", commit]);
        ws.git(&args)
    };
    let trusted_file = format!("gpg.ssh.allowedSignersFile={SIGNERS}");

    // Another signers file: it lists the key of the agent under the name
    // of the owner. git alone now calls the commit good; raki does not.
    ws.write("secret/agent_signers", &ws.signer_line(AL, "agent"));
    let agent_signers = ws.root().join("secret/agent_signers");
    ws.git(&[
        "config",
        "gpg.ssh.allowedSignersFile",
        agent_signers.to_str().expect("utf8 path"),
    ]);
    assert_eq!(signature(&[], &forged), good);
    let run = ws.attest();
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(run.stderr, refused, "{run:?}");
    ws.git(&["config", "--unset", "gpg.ssh.allowedSignersFile"]);

    // Another verifier: a program that calls every signature good.
    ws.write(
        "secret/verifier",
        &format!(
            "#!/bin/sh\ncase \" $* \" in\n  *' find-principals '*) echo {AL};;\n  *' verify '*) cat > /dev/null; echo 'Good \"git\" signature for {AL} with ED25519 key SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA';;\nesac\nexit 0\n"
        ),
    );
    let verifier = ws.root().join("secret/verifier");
    std::fs::set_permissions(&verifier, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    ws.git(&[
        "config",
        "gpg.ssh.program",
        verifier.to_str().expect("utf8 path"),
    ]);
    assert_eq!(signature(&["-c", &trusted_file], &forged), good);
    let run = ws.attest();
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(run.stderr, refused, "{run:?}");
    ws.git(&["config", "--unset", "gpg.ssh.program"]);

    // A replace ref: an unsigned commit, and a twin of it that the owner
    // signed, which git reads in its place.
    ws.git(&["reset", "-q", "--hard", "HEAD~1"]);
    ws.append(
        "spec.reqspec",
        "source late = url(\"https://example.com/issues/9\") stated_by al\n",
    );
    ws.git(&["add", "-A"]);
    ws.git(&["commit", "-q", "--no-gpg-sign", "-m", "unsigned"]);
    let unsigned = ws.head();
    let key = format!("user.signingkey={}", ws.key("al").display());
    ws.git(&["-c", &key, "commit", "-q", "--amend", "--no-edit", "-S"]);
    let twin = ws.head();
    assert_ne!(twin, unsigned);
    ws.git(&["update-ref", "refs/heads/main", &unsigned]);
    ws.git(&["replace", &unsigned, &twin]);
    assert_eq!(signature(&["-c", &trusted_file], &unsigned), good);
    let run = ws.attest();
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.stderr,
        format!(
            "error: unverified: late (unsigned commit {})\n",
            &unsigned[..7]
        ),
        "{run:?}"
    );
    assert!(
        run.line("source ask: ").ends_with("verified=yes"),
        "{run:?}"
    );
}

/// Store a proposal that adds the claim `name`, approve it by `al` and
/// return its id and the stdout of `approve`.
fn propose_and_approve(ws: &Workspace, name: &str) -> (String, Run) {
    ws.write("fragment.reqspec", &claim(name, "ask"));
    let proposed = ws.raki(&[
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
    let approved = ws.raki(&["approve", "--proposal", &proposal, "--by", "al"]);
    assert_eq!(approved.code, 0, "{approved:?}");
    std::fs::remove_file(ws.root().join("fragment.reqspec")).expect("remove fragment");
    (proposal, approved)
}

/// The names of the files in `proposals/` of the store, sorted.
fn proposal_files(ws: &Workspace) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(ws.root().join(".hueraki/store/proposals"))
        .expect("proposals dir")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A workspace outside every git repository with a spec that has a signers
/// line and one source with no quote hash.
fn plain_workspace(tag: &str) -> Workspace {
    let ws = Workspace::new(tag);
    ws.write(
        "spec.reqspec",
        &format!("{}source ask = url(\"{URL}\") stated_by al\n", head(true)),
    );
    ws
}

/// `claim_approval_modified_after_commit_is_tampered`, the line "an
/// approval record is written once": a second `raki approve` of the same
/// proposal is refused and leaves the record byte for byte as it was.
#[test]
fn a_second_approve_writes_nothing_to_the_approval_record() {
    let ws = plain_workspace("once");
    let (proposal, _) = propose_and_approve(&ws, "red_cta");
    let file = ws
        .root()
        .join(format!(".hueraki/store/proposals/{proposal}.approval"));
    let record = std::fs::read(&file).expect("the approval record");
    let listed = proposal_files(&ws);

    for by in ["al", "bo@example.com"] {
        let again = ws.raki(&["approve", "--proposal", &proposal, "--by", by]);
        assert_eq!(again.code, 2, "{again:?}");
        assert_eq!(again.stdout, "", "{again:?}");
        assert!(
            again
                .stderr
                .contains("a proposal is approved once, nothing was written"),
            "{again:?}"
        );
        assert_eq!(std::fs::read(&file).expect("the approval record"), record);
        assert_eq!(proposal_files(&ws), listed);
    }
}

/// `claim_every_approval_file_is_checked_under_require_attested`: each
/// `*.approval` file in `proposals/` of the store gets one line and is
/// counted, and no other file there does.
#[test]
fn every_approval_file_of_the_store_is_checked() {
    let ws = plain_workspace("approvals");
    let (first, _) = propose_and_approve(&ws, "red_cta");
    let (second, _) = propose_and_approve(&ws, "blue_cta");
    assert_ne!(first, second);
    // Beside the two records: their `.proposal` and `.fragment` files, and
    // one file that only looks like a record.
    ws.write(
        ".hueraki/store/proposals/notes.approval.bak",
        "not a record\n",
    );
    assert_eq!(proposal_files(&ws).len(), 7);

    // Outside a repository the revision resolves to nothing: every record
    // is still listed, and none is attested.
    let args = [
        "check",
        "spec.reqspec",
        "--require-approved",
        "--trust-rev",
        "HEAD",
    ];
    let run = ws.raki(&args);
    assert_eq!(run.code, 1, "{run:?}");
    let mut expected = vec![
        format!("approval {first}: verified=no (no trusted signers)"),
        format!("approval {second}: verified=no (no trusted signers)"),
    ];
    expected.sort();
    let lines: Vec<&str> = run
        .stdout
        .lines()
        .filter(|line| line.starts_with("approval "))
        .collect();
    assert_eq!(lines, expected, "{run:?}");

    let mut json_args = args.to_vec();
    json_args.extend_from_slice(&["--format", "json"]);
    let json = ws.raki(&json_args);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout
            .contains("\"approvals\":2,\"approvals_verified\":0"),
        "{json:?}"
    );

    // Without the flag no record is looked at.
    let plain = ws.raki(&["check", "spec.reqspec"]);
    assert_eq!(plain.code, 0, "{plain:?}");
    assert!(!plain.stdout.contains("approval "), "{plain:?}");
}

// ---------------------------------------------------------------------------
// ADR-0020: the public file and the overlay file
// ---------------------------------------------------------------------------

/// `claim_overlay_layering_is_add_only`: the public file cites nothing of
/// the overlay file. A public claim that cites a source the overlay file
/// declares does not parse, alone or with the overlay file.
#[test]
fn a_public_file_that_cites_an_overlay_id_does_not_parse() {
    let ws = Workspace::new("cites-overlay");
    ws.write(
        "public.reqspec",
        &format!(
            "{}source ask = url(\"{URL}\") visibility public\n{}",
            head(false),
            claim("red_cta", "memo")
        ),
    );
    ws.write(
        "overlay.reqspec",
        "extends \"shop\"\nsource memo = url(\"https://example.com/private/10\") visibility private\n",
    );
    let wanted = "invalid ReqSpec: public.reqspec\nline 8: unknown source alias \"memo\"\n";

    let alone = ws.check(&["public.reqspec"]);
    assert_eq!(alone.code, 1, "{alone:?}");
    assert_eq!(alone.stdout, "", "{alone:?}");
    assert_eq!(alone.stderr, wanted);

    let layered = ws.check(&["public.reqspec", "--overlay-spec", "overlay.reqspec"]);
    assert_eq!(layered.code, 1, "{layered:?}");
    assert_eq!(layered.stdout, "", "{layered:?}");
    assert_eq!(layered.stderr, wanted);

    // The other way round is the layering: the overlay file cites `ask`.
    ws.write(
        "public.reqspec",
        &format!(
            "{}source ask = url(\"{URL}\") visibility public\n{}",
            head(false),
            claim("red_cta", "ask")
        ),
    );
    ws.append("overlay.reqspec", &claim("brand_reason", "ask"));
    let run = ws.check(&["public.reqspec", "--overlay-spec", "overlay.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stdout
            .ends_with("ok: module=shop people=1 sources=2 segments=2 claims=2\n"),
        "{run:?}"
    );
}

/// `claim_overlay_collision_is_a_parse_failure`: a redeclared id is the
/// same parse failure with and without `--public` and `--strict-sources`.
#[test]
fn an_overlay_collision_is_the_same_with_and_without_the_flags() {
    let ws = Workspace::new("collision-flags");
    ws.write(
        "public.reqspec",
        &format!(
            "{}source ask = url(\"{URL}\") visibility public\n{}",
            head(false),
            claim("red_cta", "ask")
        ),
    );
    // Overlay line 2 declares `ask` again, as a private source on a host
    // that is not listed: what each flag would report is there as well.
    ws.write(
        "overlay.reqspec",
        "extends \"shop\"\nsource ask = url(\"https://evil.example.org/1\") visibility private\n",
    );
    let wanted = "invalid ReqSpec: overlay.reqspec\noverlay-collision: source \"ask\" (public line 7, overlay line 2)\n";
    let flag_sets: [&[&str]; 4] = [
        &[],
        &["--public"],
        &["--strict-sources"],
        &["--public", "--strict-sources"],
    ];
    for flags in flag_sets {
        let mut args = vec!["public.reqspec", "--overlay-spec", "overlay.reqspec"];
        args.extend_from_slice(flags);
        let text = ws.check(&args);
        assert_eq!(text.code, 1, "{flags:?}: {text:?}");
        assert_eq!(text.stdout, "", "{flags:?}");
        assert_eq!(text.stderr, wanted, "{flags:?}");

        args.extend_from_slice(&["--format", "json"]);
        let json = ws.check(&args);
        assert_eq!(json.code, 1, "{flags:?}: {json:?}");
        assert!(
            json.stdout.contains("\"status\":\"parse_error\"")
                && json.stdout.contains(
                    "\"diagnostics\":[{\"kind\":\"parse\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\"overlay-collision: source \\\"ask\\\" (public line 7, overlay line 2)\"}]"
                ),
            "{flags:?}: {json:?}"
        );
        assert!(!json.stdout.contains("unknown-host"), "{flags:?}: {json:?}");
        assert!(
            !json.stdout.contains("private-in-public")
                && !json.stdout.contains("private_in_public"),
            "{flags:?}: {json:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// ADR-0023: supersession
// ---------------------------------------------------------------------------

/// `claim_unreadable_trust_root_supersedes_nothing`: under
/// `--require-approved` with a trust root that cannot be read no source
/// reads `replaced`; without the flag the same spec has one.
#[test]
fn a_trust_root_that_cannot_be_read_supersedes_nothing() {
    let ws = Workspace::new("no-root");
    let old = ws.add(URL, "old_ask", QUOTE);
    let new = ws.add(OTHER_URL, "new_ask", CHANGED_QUOTE);
    let sources = format!("{old}\n{new} supersedes \"{}\"\n", hash_of(&old));

    // With a signers line and a revision that names no commit, and with no
    // signers line at all.
    let cases = [
        (
            true,
            "error: attestation: cannot resolve --trust-rev no-such-rev to a commit in the repository of spec.reqspec",
        ),
        (false, "error: attestation: the spec has no signers line"),
    ];
    for (signers, error) in cases {
        ws.write(
            "spec.reqspec",
            &format!("{}{sources}{}", head(signers), claim("red_cta", "old_ask")),
        );
        let plain = ws.check(&["spec.reqspec"]);
        assert_eq!(plain.code, 0, "{plain:?}");
        assert_eq!(
            plain.line("source old_ask: "),
            "source old_ask: replaced by new_ask"
        );

        let args = [
            "spec.reqspec",
            "--require-approved",
            "--trust-rev",
            "no-such-rev",
        ];
        let run = ws.check(&args);
        assert_eq!(run.code, 1, "{run:?}");
        assert!(!run.stdout.contains("replaced"), "{run:?}");
        assert_eq!(
            run.line("source old_ask: "),
            "source old_ask: current verified=no (no trusted signers)"
        );
        assert_eq!(
            run.stderr,
            format!(
                "warning: successor new_ask unverified (no trusted signers) for old_ask; not superseded\n{error}\n"
            ),
            "{run:?}"
        );

        let mut json_args = args.to_vec();
        json_args.extend_from_slice(&["--format", "json"]);
        let json = ws.check(&json_args);
        assert_eq!(json.code, 1, "{json:?}");
        assert!(!json.stdout.contains("\"state\":\"replaced\""), "{json:?}");
        assert!(!json.stdout.contains("superseded_only"), "{json:?}");
    }
}

/// `claim_first_successor_by_alias_is_named`: when several sources
/// supersede one hash, the state line names the first of them by alias,
/// wherever it stands in the spec.
#[test]
fn the_first_successor_by_alias_is_named() {
    let ws = Workspace::new("first-successor");
    let old = plain_source("old_ask", 'a', "");
    let supersedes = format!(" supersedes \"sha256:{}\"", "a".repeat(64));
    let zed = plain_source("zed", 'b', &supersedes);
    let mid = plain_source("mid", 'c', &supersedes);
    let abe = plain_source("abe", 'd', &supersedes);

    for order in [[&zed, &mid, &abe], [&abe, &mid, &zed], [&mid, &abe, &zed]] {
        ws.write(
            "spec.reqspec",
            &format!(
                "{}{old}\n{}\n{}\n{}\n{}",
                head(false),
                order[0],
                order[1],
                order[2],
                claim("red_cta", "abe")
            ),
        );
        let run = ws.check(&["spec.reqspec"]);
        assert_eq!(run.code, 0, "{run:?}");
        assert_eq!(run.stderr, "", "{run:?}");
        assert_eq!(
            run.line("source old_ask: "),
            "source old_ask: replaced by abe"
        );
        let json = ws.check(&["spec.reqspec", "--format", "json"]);
        assert!(
            json.stdout
                .contains("\"state\":\"replaced\",\"origin\":\"public\",\"evidence\":false,\"detail\":\"by abe\""),
            "{json:?}"
        );
    }

    // Without `abe` the next one by alias is named.
    ws.write(
        "spec.reqspec",
        &format!(
            "{}{old}\n{zed}\n{mid}\n{}",
            head(false),
            claim("red_cta", "mid")
        ),
    );
    assert_eq!(
        ws.check(&["spec.reqspec"]).line("source old_ask: "),
        "source old_ask: replaced by mid"
    );
}
