//! Process tests for issue #189 / ADR-0023: `supersedes` on sources and
//! claims. Which source supersedes under `raki check` with and without
//! `--require-approved`, the errors `supersedes-unknown` and
//! `supersedes-cycle`, the `evidence: superseded-only` report, and
//! `raki propose --cite-successors` with its propose/approve/apply path.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! in a temp directory of its own. Snapshots are written by `support/overlay.rs` in
//! an `overlay` directory there. The attestation tests build a throwaway git
//! repository in that directory and sign commits with ssh keys that
//! `ssh-keygen` makes there; no global or system git configuration is read
//! and nothing touches the network or the tree of this repository.
//!
//! Same style as `tests/check_intent.rs` and `tests/check_attested.rs`: zero
//! external test crates, RAII temp-dir guard.

#![forbid(unsafe_code)]
#![cfg(unix)]

#[path = "support/raki_env.rs"]
mod raki_env;

#[path = "support/overlay.rs"]
mod overlay;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const AL: &str = "al@example.com";
const TRUSTED: &str = "trusted";
const SIGNERS: &str = "signers/allowed_signers";
const URL: &str = "https://example.com/issues/7";
const OTHER_URL: &str = "https://example.com/issues/8";
const QUOTE: &str = "The checkout button must stay red.\nIt is the brand colour.\n";
const CHANGED_QUOTE: &str = "The checkout button may be any colour.\n";
const THIRD_QUOTE: &str = "The checkout button is green from now on.\n";
const ATTEST: [&str; 5] = [
    "--require-approved",
    "--trust-rev",
    TRUSTED,
    "--overlay",
    "overlay",
];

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

    /// The stderr lines that start with `prefix`.
    fn stderr_lines(&self, prefix: &str) -> Vec<&str> {
        self.stderr
            .lines()
            .filter(|line| line.starts_with(prefix))
            .collect()
    }
}

/// A temp directory with a spec, an overlay and, for the attestation tests,
/// a git repository and ssh keys. Removed on drop.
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
        let path = std::env::temp_dir().join(format!("raki-supersedes-{tag}-{pid}-{nanos}-{seq}"));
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

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).expect("read file")
    }

    fn append(&self, name: &str, text: &str) {
        let mut all = self.read(name);
        all.push_str(text);
        self.write(name, &all);
    }

    /// A command with the environment every git and raki call of a test
    /// gets: no configuration from outside, no repository from outside, no
    /// overlay from outside.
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

    /// Run `raki <args>` in the workspace.
    fn run(&self, args: &[&str]) -> Run {
        let output = self
            .command(env!("CARGO_BIN_EXE_raki"))
            .args(args)
            .output()
            .expect("run raki");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
            stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
        }
    }

    /// `raki check <args> --overlay overlay`.
    fn check(&self, args: &[&str]) -> Run {
        let mut all = vec!["check"];
        all.extend_from_slice(args);
        all.extend_from_slice(&["--overlay", "overlay"]);
        self.run(&all)
    }

    /// `raki check spec.reqspec --require-approved --trust-rev trusted
    /// --overlay overlay <extra>`.
    fn attest(&self, extra: &[&str]) -> Run {
        let mut all = vec!["check", "spec.reqspec"];
        all.extend_from_slice(&ATTEST);
        all.extend_from_slice(extra);
        self.run(&all)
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
        line.trim_end().to_owned()
    }

    /// Record a re-fetch of `url` with `text`.
    fn refresh(&self, url: &str, text: &str) {
        self.write("refetch.txt", text);
        self.snap(&["refresh", "--url", url, "--quote-file", "refetch.txt"]);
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

    /// The private key file of `name`, made on first use.
    fn key(&self, name: &str) -> PathBuf {
        let path = self.0.join("keys").join(name);
        if !path.exists() {
            std::fs::create_dir_all(self.0.join("keys")).expect("keys dir");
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

    /// Stage everything and commit it with the ssh key of `signer`.
    fn commit_signed(&self, signer: &str, message: &str) {
        let key = format!("user.signingkey={}", self.key(signer).display());
        self.git(&["add", "-A"]);
        self.git(&["-c", &key, "commit", "-q", "-S", "-m", message]);
    }

    fn head_short(&self) -> String {
        self.git(&["rev-parse", "HEAD"]).trim()[..7].to_owned()
    }

    /// Make the workspace a git repository whose trusted revision holds the
    /// signers file (the key of `al` only) and a spec with the source
    /// `old_ask`, verified, cited by the claim `red_cta`. The committer is
    /// "Al Owner" whoever signs: the name of a commit is free text. Returns
    /// the `source` line of `old_ask`.
    fn trusted_repo(&self) -> String {
        self.git(&["init", "-q", "-b", "main"]);
        self.git(&["config", "user.name", "Al Owner"]);
        self.git(&["config", "user.email", AL]);
        self.git(&["config", "gpg.format", "ssh"]);
        // The keys, the overlay and the quote files stay out of the tree.
        self.write(".gitignore", "keys/\noverlay/\n*.txt\n");
        let public = self.read_key_public("al");
        self.write(SIGNERS, &format!("{AL} {public}\n"));
        let old = self.add(URL, "old_ask", QUOTE);
        let head = HEAD.replace(
            "module shop\n",
            &format!("module shop\nsigners \"{SIGNERS}\"\n"),
        );
        self.write(
            "spec.reqspec",
            &format!("{head}{old}\n{}", claim("red_cta", "old_ask")),
        );
        self.commit_signed("al", "spec and signers");
        self.git(&["tag", TRUSTED]);
        old
    }

    /// The key type and the key of the public key of `name`.
    fn read_key_public(&self, name: &str) -> String {
        let public =
            std::fs::read_to_string(self.key(name).with_extension("pub")).expect("read public key");
        let mut fields = public.split_whitespace();
        let kind = fields.next().expect("key type");
        let key = fields.next().expect("key");
        format!("{kind} {key}")
    }

    /// The statement behind `old_ask` changes at its source, and a
    /// successor `new_ask` with `supersedes` is appended to the spec.
    /// Nothing is committed.
    fn edit_at_source_and_add_successor(&self, old: &str) {
        self.refresh(URL, CHANGED_QUOTE);
        let new = self.add(OTHER_URL, "new_ask", CHANGED_QUOTE);
        self.append(
            "spec.reqspec",
            &format!("{new} supersedes \"{}\"\n", hash_of(old)),
        );
    }
}

/// Every file under `dir`, by relative path, with its bytes.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let rel = path
                .strip_prefix(root)
                .expect("under root")
                .display()
                .to_string();
            if path.is_dir() {
                out.insert(format!("{rel}/"), Vec::new());
                walk(root, &path, out);
            } else {
                out.insert(rel, std::fs::read(&path).unwrap_or_default());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// The head every test spec shares: module `shop`, the host of the test
/// URLs, one person and one priority.
const HEAD: &str = "module shop
hosts example.com
person al {
  email = \"al@example.com\"
}
priority P0 = 0
";

/// A requirement that cites the source `alias`.
fn claim(name: &str, alias: &str) -> String {
    format!(
        "requirement {name}
  owner al
  priority P0
  source {alias}
{{
  subject checkout.{name}
  must design_ui.color == red
}}
"
    )
}

/// A spec of module `shop` with the given `source` lines and one claim
/// `red_cta` that cites `cite`.
fn spec(source_lines: &[&str], cite: &str) -> String {
    let mut text = HEAD.to_owned();
    for line in source_lines {
        text.push_str(line);
        text.push('\n');
    }
    text.push_str(&claim("red_cta", cite));
    text
}

fn hash_of(source_line: &str) -> String {
    let rest = source_line
        .split("quote_hash \"")
        .nth(1)
        .expect("a quote_hash");
    rest.split('"').next().expect("closing quote").to_owned()
}

/// A hand-written `url(...)` source line: its hash is 64 times `digit`, and
/// no snapshot records it.
fn plain_source(alias: &str, digit: char, tail: &str) -> String {
    let hash = digit.to_string().repeat(64);
    format!(
        "source {alias} = url(\"https://example.com/{alias}\") quote_hash \"sha256:{hash}\"{tail}"
    )
}

/// `supersedes` with the hash of [`plain_source`] for `digit`.
fn supersedes(digit: char) -> String {
    let hash = digit.to_string().repeat(64);
    format!(" supersedes \"sha256:{hash}\"")
}

// ---------------------------------------------------------------------------
// S1a, S1b, S2: an edit at the source, with and without a successor
// ---------------------------------------------------------------------------

/// S1a: the statement was edited at its source and nothing supersedes it.
/// Drift is exit 1 (ADR-0018 section 4, ADR-0023 section 5).
#[test]
fn s1a_an_edit_at_source_with_no_successor_is_drift_and_exit_1() {
    let ws = Workspace::new("s1a");
    let old = ws.add(URL, "old_ask", QUOTE);
    ws.write("spec.reqspec", &spec(&[&old], "old_ask"));
    ws.refresh(URL, CHANGED_QUOTE);

    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(run.stderr, "");
    assert_eq!(
        run.stdout,
        "source old_ask: edited (quote changed at source)\n\
         intent: sources=1 current=0 flagged=1 lost=0\n"
    );
    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(json.stdout.contains("\"status\":\"drift\""), "{json:?}");
    assert!(!json.stdout.contains("replaced"), "{json:?}");
}

/// S1b and `claim_supersedes_needs_attested_successor`, the passing side: a
/// successor line that the human owner signed supersedes the drifting
/// source under `--require-approved`.
#[test]
fn s1b_a_human_signed_successor_supersedes_and_exits_0() {
    let ws = Workspace::new("s1b");
    let old = ws.trusted_repo();
    ws.edit_at_source_and_add_successor(&old);
    ws.commit_signed("al", "the statement changed");
    let commit = ws.head_short();

    let run = ws.attest(&[]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "");
    assert!(
        run.line("source old_ask: ")
            .starts_with("source old_ask: replaced by new_ask "),
        "{run:?}"
    );
    assert_eq!(
        run.line("source new_ask: "),
        format!("source new_ask: current commit={commit} signer={AL} verified=yes")
    );
    assert_eq!(
        run.line("intent: "),
        "intent: sources=2 current=1 flagged=0 lost=0"
    );
    // The claim still cites the old alias: a report, and exit 0.
    assert_eq!(
        run.line("claim "),
        "claim red_cta: evidence: superseded-only"
    );
    assert!(run.stdout.contains("\nok: module=shop "), "{run:?}");

    let json = ws.attest(&["--format", "json"]);
    assert_eq!(json.code, 0, "{json:?}");
    assert!(json.stdout.contains("\"status\":\"ok\""), "{json:?}");
    assert!(json.stdout.contains("\"flagged\":0,"), "{json:?}");
    assert!(json.stdout.contains("\"diagnostics\":[]"), "{json:?}");
}

/// S2 and `claim_supersedes_needs_attested_successor`: a successor line
/// signed with a key that is not an allowed signer supersedes nothing. The
/// older source keeps the state it has with no successor.
#[test]
fn claim_supersedes_needs_attested_successor() {
    let ws = Workspace::new("s2");
    let old = ws.trusted_repo();
    ws.edit_at_source_and_add_successor(&old);
    ws.commit_signed("agent", "the statement changed, says the agent");
    let commit = ws.head_short();
    let reason = format!("signer not in allowed signers, commit {commit}");

    let run = ws.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.stderr_lines("warning: "),
        [format!(
            "warning: successor new_ask unverified ({reason}) for old_ask; not superseded"
        )]
    );
    assert_eq!(
        run.stderr_lines("error: "),
        [format!("error: unverified: new_ask ({reason})")]
    );
    assert!(
        run.line("source old_ask: ")
            .starts_with("source old_ask: edited (quote changed at source) "),
        "{run:?}"
    );
    assert!(!run.stdout.contains("replaced"), "{run:?}");
    assert!(!run.stdout.contains("ok: module="), "{run:?}");
    assert_eq!(
        run.line("intent: "),
        "intent: sources=2 current=1 flagged=1 lost=0"
    );

    let json = ws.attest(&["--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(json.stdout.contains("\"status\":\"drift\""), "{json:?}");
    assert!(
        json.stdout.contains(&format!(
            "\"diagnostics\":[{{\"kind\":\"source\",\"file\":null,\"line\":null,\"severity\":\"warning\",\"message\":\"warning: successor new_ask unverified ({reason}) for old_ask; not superseded\"}},{{\"kind\":\"source\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\"unverified: new_ask ({reason})\"}}]"
        )),
        "{json:?}"
    );
    assert!(!json.stdout.contains("\"state\":\"replaced\""), "{json:?}");
    assert!(!json.stdout.contains("superseded_only"), "{json:?}");

    // Without the flag attestation is not required: the same tree reads
    // `replaced`, exit 0, and no git process judges it.
    let plain = ws.check(&["spec.reqspec"]);
    assert_eq!(plain.code, 0, "{plain:?}");
    assert_eq!(plain.stderr, "");
    assert_eq!(
        plain.line("source old_ask: "),
        "source old_ask: replaced by new_ask"
    );
}

/// An unattested successor does not hide a source that is not drifting
/// either: the older source reads what it reads with no successor.
#[test]
fn an_unsigned_successor_leaves_a_verified_source_verified() {
    let ws = Workspace::new("unsigned");
    let old = ws.trusted_repo();
    let new = ws.add(OTHER_URL, "new_ask", CHANGED_QUOTE);
    ws.append(
        "spec.reqspec",
        &format!("{new} supersedes \"{}\"\n", hash_of(&old)),
    );
    ws.git(&["add", "-A"]);
    ws.git(&["commit", "-q", "--no-gpg-sign", "-m", "unsigned successor"]);

    let run = ws.attest(&[]);
    assert_eq!(run.code, 1, "{run:?}");
    assert!(
        run.line("source old_ask: ")
            .starts_with("source old_ask: current "),
        "{run:?}"
    );
    assert_eq!(run.stderr_lines("warning: ").len(), 1, "{run:?}");
    assert!(
        run.stderr_lines("warning: ")[0].ends_with(" for old_ask; not superseded"),
        "{run:?}"
    );
    assert!(!run.stdout.contains("replaced"), "{run:?}");
}

// ---------------------------------------------------------------------------
// S3, S3b: cycles and unknown hashes
// ---------------------------------------------------------------------------

/// S3 and `claim_supersedes_unknown_or_cycle_fails`: two sources that
/// supersede each other are one `supersedes-cycle` line, and neither reads
/// `replaced`.
#[test]
fn claim_supersedes_unknown_or_cycle_fails() {
    let ws = Workspace::new("s3");
    let a = ws.add(URL, "a_ask", QUOTE);
    let b = ws.add(OTHER_URL, "b_ask", CHANGED_QUOTE);
    let a_line = format!("{a} supersedes \"{}\"", hash_of(&b));
    let b_line = format!("{b} supersedes \"{}\"", hash_of(&a));
    ws.write("spec.reqspec", &spec(&[&a_line, &b_line], "a_ask"));

    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(run.stderr, "error: supersedes-cycle: a_ask -> b_ask\n");
    assert_eq!(
        run.stdout,
        "source a_ask: current\n\
         source b_ask: current\n\
         intent: sources=2 current=2 flagged=0 lost=0\n"
    );

    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"source_error\""),
        "{json:?}"
    );
    assert!(
        json.stdout
            .contains("\"diagnostics\":[{\"kind\":\"source\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\"supersedes-cycle: a_ask -> b_ask\"}]"),
        "{json:?}"
    );
    assert!(!json.stdout.contains("exit_code"), "{json:?}");
    assert!(!json.stdout.contains("replaced"), "{json:?}");

    // A member that drifts is flagged: the cycle does not hide it, and the
    // status is `drift`.
    ws.refresh(URL, THIRD_QUOTE);
    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.line("source a_ask: "),
        "source a_ask: edited (quote changed at source)"
    );
    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert!(json.stdout.contains("\"status\":\"drift\""), "{json:?}");
    assert!(
        json.stdout.contains("\"supersedes-cycle: a_ask -> b_ask\""),
        "{json:?}"
    );
}

/// A source outside a cycle that names a member's hash does not supersede
/// that member: each member keeps the state it has with no successor.
#[test]
fn a_source_outside_a_cycle_does_not_supersede_a_member() {
    let ws = Workspace::new("cycle_outside");
    let a = ws.add(URL, "a_ask", QUOTE);
    let b = ws.add(OTHER_URL, "b_ask", CHANGED_QUOTE);
    let a_line = format!("{a} supersedes \"{}\"", hash_of(&b));
    let b_line = format!("{b} supersedes \"{}\"", hash_of(&a));
    let c_line = plain_source("c_ask", 'c', &format!(" supersedes \"{}\"", hash_of(&a)));
    ws.write("spec.reqspec", &spec(&[&a_line, &b_line, &c_line], "a_ask"));

    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(run.stderr, "error: supersedes-cycle: a_ask -> b_ask\n");
    assert_eq!(run.line("source a_ask: "), "source a_ask: current");
    assert!(!run.stdout.contains("replaced"), "{run:?}");
}

/// A cycle of three members is reported once and names each member once.
#[test]
fn a_three_member_cycle_is_one_line_that_names_each_member_once() {
    let ws = Workspace::new("cycle3");
    // a supersedes b, b supersedes c, c supersedes a; d stands outside and
    // supersedes nothing.
    let a = plain_source("a_ask", 'a', &supersedes('b'));
    let b = plain_source("b_ask", 'b', &supersedes('c'));
    let c = plain_source("c_ask", 'c', &supersedes('a'));
    let d = plain_source("d_ask", 'd', "");
    ws.write("spec.reqspec", &spec(&[&d, &c, &a, &b], "d_ask"));

    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    // The line starts with the member that comes first in the spec.
    assert_eq!(
        run.stderr,
        "error: supersedes-cycle: c_ask -> a_ask -> b_ask\n"
    );
    assert_eq!(run.stderr.matches("supersedes-cycle").count(), 1);
    for alias in ["a_ask", "b_ask", "c_ask"] {
        assert_eq!(run.stderr.matches(alias).count(), 1, "{run:?}");
        assert_eq!(
            run.line(&format!("source {alias}: ")),
            format!("source {alias}: unchecked (no snapshot)")
        );
    }
    assert!(!run.stdout.contains("ok: module="), "{run:?}");

    // Two separate cycles are two lines; a source that names its own hash
    // is a cycle of one.
    let e = plain_source("e_ask", 'e', &supersedes('e'));
    ws.write("spec.reqspec", &spec(&[&e, &a, &b, &c], "e_ask"));
    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.stderr,
        "error: supersedes-cycle: e_ask -> e_ask\n\
         error: supersedes-cycle: a_ask -> b_ask -> c_ask\n"
    );
    assert_eq!(
        run.line("source e_ask: "),
        "source e_ask: unchecked (no snapshot)"
    );
}

/// S3b: a `supersedes` hash that is the `quote_hash` of no source of the
/// spec, with and without a flag.
#[test]
fn s3b_an_unknown_supersedes_hash_is_supersedes_unknown_and_exit_1() {
    let ws = Workspace::new("s3b");
    let old = ws.add(URL, "old_ask", QUOTE);
    let new = ws.add(OTHER_URL, "new_ask", CHANGED_QUOTE);
    let new_line = format!("{new}{}", supersedes('9'));
    ws.write("spec.reqspec", &spec(&[&old, &new_line], "old_ask"));
    let error = "error: supersedes-unknown: new_ask (supersedes names the quote_hash of no url source of the spec)\n";

    for flags in [&[][..], &["--require-intent"][..], &["--public"][..]] {
        let mut args = vec!["spec.reqspec"];
        args.extend_from_slice(flags);
        let run = ws.check(&args);
        assert_eq!(run.code, 1, "{flags:?}: {run:?}");
        assert_eq!(run.stderr, error, "{flags:?}");
        assert_eq!(
            run.stdout,
            "source old_ask: current\n\
             source new_ask: current\n\
             intent: sources=2 current=2 flagged=0 lost=0\n",
            "{flags:?}"
        );
    }
    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"source_error\""),
        "{json:?}"
    );
    assert!(
        json.stdout.contains(
            "\"diagnostics\":[{\"kind\":\"source\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\"supersedes-unknown: new_ask (supersedes names the quote_hash of no url source of the spec)\"}]"
        ),
        "{json:?}"
    );

    // A tombstone is not a source: after a purge of a snapshot whose
    // `source` line the spec no longer has, the hash stays unknown.
    ws.snap(&["purge", &hash_of(&old), "--by", AL]);
    let orphan = format!("{new} supersedes \"{}\"", hash_of(&old));
    ws.write("spec.reqspec", &spec(&[&orphan], "new_ask"));
    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(run.stderr, error);
}

// ---------------------------------------------------------------------------
// S4: the old snapshot is deleted or purged after the supersession
// ---------------------------------------------------------------------------

/// S4: a replaced source is neither flagged nor lost and is not evidence,
/// also after its statement is deleted at the source and after its snapshot
/// is purged.
#[test]
fn s4_a_purged_old_snapshot_stays_superseded_and_exits_0() {
    let ws = Workspace::new("s4");
    let old = ws.add(URL, "old_ask", QUOTE);
    let new = ws.add(OTHER_URL, "new_ask", CHANGED_QUOTE);
    let new_line = format!("{new} supersedes \"{}\"", hash_of(&old));
    ws.write("spec.reqspec", &spec(&[&old, &new_line], "new_ask"));
    let stdout = "source old_ask: replaced by new_ask\n\
                  source new_ask: current\n\
                  intent: sources=2 current=1 flagged=0 lost=0\n\
                  ok: module=shop people=1 sources=2 segments=2 claims=1\n";

    let check = |step: &str| {
        for flags in [&[][..], &["--require-intent"][..]] {
            let mut args = vec!["spec.reqspec"];
            args.extend_from_slice(flags);
            let run = ws.check(&args);
            assert_eq!(run.code, 0, "{step} {flags:?}: {run:?}");
            assert_eq!(run.stderr, "", "{step} {flags:?}");
            assert_eq!(run.stdout, stdout, "{step} {flags:?}");
        }
        let json = ws.check(&["spec.reqspec", "--format", "json"]);
        assert_eq!(json.code, 0, "{step}: {json:?}");
        assert!(
            json.stdout.contains(
                "\"state\":\"replaced\",\"origin\":\"public\",\"evidence\":false,\"detail\":\"by new_ask\""
            ),
            "{step}: {json:?}"
        );
        assert!(
            json.stdout
                .contains("\"current\":1,\"flagged\":0,\"lost\":0,"),
            "{step}: {json:?}"
        );
    };
    check("replaced");
    ws.refresh(URL, THIRD_QUOTE);
    check("edited at source");
    ws.snap(&["refresh", "--url", URL, "--deleted"]);
    check("deleted at source");
    ws.snap(&["purge", &hash_of(&old), "--by", AL]);
    check("purged");
}

// ---------------------------------------------------------------------------
// `evidence: superseded-only`
// ---------------------------------------------------------------------------

/// `claim_superseded_only_claim_reported`: a claim whose every cited source
/// is superseded gets one line and one JSON object, and neither the status
/// nor the exit code changes.
#[test]
fn claim_superseded_only_claim_reported() {
    let ws = Workspace::new("only");
    let old = ws.add(URL, "old_ask", QUOTE);
    let new = ws.add(OTHER_URL, "new_ask", CHANGED_QUOTE);
    let new_line = format!("{new} supersedes \"{}\"", hash_of(&old));
    let notes = "source notes = markdown(\"notes.md\") lines 1..2";
    let mut text = spec(&[&old, &new_line, notes], "old_ask");
    text.push_str(&claim("green_cta", "new_ask"));
    text.push_str(&claim("noted_cta", "notes"));
    ws.write("spec.reqspec", &text);

    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "");
    assert_eq!(
        run.stdout,
        "source old_ask: replaced by new_ask\n\
         source new_ask: current\n\
         claim red_cta: evidence: superseded-only\n\
         intent: sources=2 current=1 flagged=0 lost=0\n\
         ok: module=shop people=1 sources=3 segments=3 claims=3\n"
    );

    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert_eq!(json.code, 0, "{json:?}");
    assert!(json.stdout.contains("\"status\":\"ok\""), "{json:?}");
    assert!(
        json.stdout.contains(
            "\"superseded_only\":[{\"claim\":\"red_cta\",\"sources\":[\"old_ask\"],\"evidence\":\"superseded-only\"}]"
        ),
        "{json:?}"
    );
    // The existing summary keys and source items keep their shape.
    assert!(
        json.stdout.contains(
            "\"claims\":3,\"subjects_unbound\":3,\"url_sources\":2,\"current\":1,\"flagged\":0,\"lost\":0,\"superseded_only\":["
        ),
        "{json:?}"
    );
    assert!(
        json.stdout
            .contains("{\"alias\":\"new_ask\",\"url\":\"https://example.com/issues/8\",\"state\":\"current\",\"origin\":\"public\",\"evidence\":true}"),
        "{json:?}"
    );

    // A superseded source that no claim cites alone: the key is there and
    // empty, and no claim line is printed.
    let mut text = spec(&[&old, &new_line], "new_ask");
    text.push_str(&claim("noted_cta", "new_ask"));
    ws.write("spec.reqspec", &text);
    let run = ws.check(&["spec.reqspec"]);
    assert!(!run.stdout.contains("claim "), "{run:?}");
    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert!(json.stdout.contains("\"superseded_only\":[]"), "{json:?}");

    // A spec with no superseded source has neither.
    ws.write("spec.reqspec", &spec(&[&old, &new], "old_ask"));
    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(
        run.stdout,
        "source old_ask: current\n\
         source new_ask: current\n\
         intent: sources=2 current=2 flagged=0 lost=0\n\
         ok: module=shop people=1 sources=2 segments=2 claims=1\n"
    );
    let json = ws.check(&["spec.reqspec", "--format", "json"]);
    assert!(!json.stdout.contains("superseded_only"), "{json:?}");
}

/// A claim that an `intent` statement of the overlay spec also binds to a
/// source in another state is not `superseded-only`; one whose `intent`
/// source is superseded too is, and names both aliases.
#[test]
fn an_intent_statement_counts_as_a_citation_of_the_claim() {
    let ws = Workspace::new("intent");
    let old = plain_source("old_ask", 'a', "");
    let new = plain_source("new_ask", 'b', &supersedes('a'));
    ws.write("spec.reqspec", &spec(&[&old, &new], "old_ask"));
    let memo = plain_source("memo", 'c', "");
    ws.write(
        "overlay.reqspec",
        &format!("extends \"shop\"\n{memo}\nintent red_cta source memo\n"),
    );
    let run = ws.check(&["spec.reqspec", "--overlay-spec", "overlay.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(!run.stdout.contains("claim "), "{run:?}");

    let next = plain_source("next_memo", 'd', &supersedes('c'));
    ws.write(
        "overlay.reqspec",
        &format!("extends \"shop\"\n{memo}\n{next}\nintent red_cta source memo\n"),
    );
    let run = ws.check(&["spec.reqspec", "--overlay-spec", "overlay.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(
        run.line("claim "),
        "claim red_cta: evidence: superseded-only"
    );
    let json = ws.check(&[
        "spec.reqspec",
        "--overlay-spec",
        "overlay.reqspec",
        "--format",
        "json",
    ]);
    assert!(
        json.stdout.contains(
            "\"superseded_only\":[{\"claim\":\"red_cta\",\"sources\":[\"old_ask\",\"memo\"],\"evidence\":\"superseded-only\"}]"
        ),
        "{json:?}"
    );
}

// ---------------------------------------------------------------------------
// `raki propose --cite-successors`
// ---------------------------------------------------------------------------

/// The offer: one line per citation of a `superseded-only` claim, the
/// successor at the end of the chain, and no file created or changed.
#[test]
fn cite_successors_offers_the_edit_and_writes_nothing() {
    let ws = Workspace::new("offer");
    // old_ask <- mid_ask <- new_ask: the chain ends at new_ask.
    let old = plain_source("old_ask", 'a', "");
    let mid = plain_source("mid_ask", 'b', &supersedes('a'));
    let new = plain_source("new_ask", 'c', &supersedes('b'));
    let mut text = spec(&[&old, &mid, &new], "old_ask");
    text.push_str(&claim("mid_cta", "mid_ask"));
    text.push_str(&claim("green_cta", "new_ask"));
    ws.write("spec.reqspec", &text);
    let before = files(ws.root());

    let run = ws.run(&["propose", "spec.reqspec", "--cite-successors"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "");
    assert_eq!(
        run.stdout,
        "claim red_cta: source old_ask -> new_ask\n\
         claim mid_cta: source mid_ask -> new_ask\n"
    );
    assert_eq!(files(ws.root()), before);

    // Nothing to offer: empty stdout, exit 0, also with `--record`.
    ws.write("spec.reqspec", &spec(&[&old, &mid, &new], "new_ask"));
    let before = files(ws.root());
    for args in [
        &["propose", "spec.reqspec", "--cite-successors"][..],
        &["propose", "--cite-successors", "spec.reqspec", "--record"][..],
    ] {
        let run = ws.run(args);
        assert_eq!(run.code, 0, "{run:?}");
        assert_eq!(run.stdout, "", "{run:?}");
        assert_eq!(files(ws.root()), before);
    }
}

/// The usage errors of the form: exit 2, empty stdout, nothing stored.
#[test]
fn cite_successors_usage_errors_are_exit_64_with_empty_stdout() {
    let ws = Workspace::new("usage");
    let old = plain_source("old_ask", 'a', "");
    let new = plain_source("new_ask", 'b', &supersedes('a'));
    ws.write("spec.reqspec", &spec(&[&old, &new], "old_ask"));
    ws.write("fragment.reqspec", &claim("blue_cta", "new_ask"));
    let before = files(ws.root());

    let cases: [&[&str]; 9] = [
        &[
            "propose",
            "spec.reqspec",
            "--cite-successors",
            "--claims",
            "fragment.reqspec",
        ],
        &[
            "propose",
            "spec.reqspec",
            "--claims",
            "fragment.reqspec",
            "--cite-successors",
        ],
        &[
            "propose",
            "spec.reqspec",
            "--cite-successors",
            "--cite-successors",
        ],
        &[
            "propose",
            "spec.reqspec",
            "--cite-successors",
            "--frobnicate",
        ],
        &[
            "propose",
            "spec.reqspec",
            "--cite-successors",
            "--format",
            "json",
        ],
        &[
            "propose",
            "spec.reqspec",
            "--cite-successors",
            "--record",
            "--record",
        ],
        &[
            "propose",
            "spec.reqspec",
            "--cite-successors",
            "--store",
            "store",
        ],
        &[
            "propose",
            "spec.reqspec",
            "--cite-successors",
            "--into",
            "overlay",
        ],
        &["propose", "--cite-successors"],
    ];
    for args in cases {
        let run = ws.run(args);
        assert_eq!(run.code, 2, "{args:?}: {run:?}");
        assert_eq!(run.stdout, "", "{args:?}");
        assert!(
            run.stderr.starts_with("raki propose: "),
            "{args:?}: {run:?}"
        );
        assert_eq!(files(ws.root()), before, "{args:?}");
    }

    // A spec that cannot be read or does not parse.
    let run = ws.run(&["propose", "missing.reqspec", "--cite-successors"]);
    assert_eq!(run.code, 2, "{run:?}");
    assert_eq!(run.stdout, "");
    ws.write("bad.reqspec", "module shop\nnot a statement\n");
    let run = ws.run(&["propose", "bad.reqspec", "--cite-successors"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(run.stdout, "");
}

/// `claim_successor_citation_edit_needs_approved_proposal`: `--record`
/// stores a pending proposal and leaves the spec byte for byte unchanged;
/// only `apply` of the approved proposal replaces the cited alias, and it
/// replaces nothing else.
#[test]
fn claim_successor_citation_edit_needs_approved_proposal() {
    let ws = Workspace::new("apply");
    let old = ws.add(URL, "old_ask", QUOTE);
    let new = ws.add(OTHER_URL, "new_ask", CHANGED_QUOTE);
    let new_line = format!("{new} supersedes \"{}\"", hash_of(&old));
    // The alias is also a word of a comment and of another claim name:
    // only the citation is rewritten.
    let mut text = spec(&[&old, &new_line], "old_ask");
    text.push_str("# old_ask was the first statement\n");
    text.push_str(&claim("old_ask_cta", "new_ask"));
    ws.write("spec.reqspec", &text);

    let recorded = ws.run(&["propose", "spec.reqspec", "--cite-successors", "--record"]);
    assert_eq!(recorded.code, 0, "{recorded:?}");
    let lines: Vec<&str> = recorded.stdout.lines().collect();
    assert_eq!(lines.len(), 4, "{recorded:?}");
    assert_eq!(lines[0], "claim red_cta: source old_ask -> new_ask");
    assert!(lines[1].starts_with("proposal=prop-"), "{recorded:?}");
    assert!(lines[2].starts_with("spec_hash="), "{recorded:?}");
    assert_eq!(lines[3], "next=approve");
    let proposal = lines[1].trim_start_matches("proposal=").to_owned();
    // Stored: a rewrite proposal with one citation edit. Not written: the
    // spec.
    assert_eq!(ws.read("spec.reqspec"), text);
    let dir = format!(".hueraki/store/proposals/{proposal}");
    assert_eq!(
        ws.read(&format!("{dir}.fragment")),
        "cite red_cta old_ask new_ask\n"
    );
    assert!(
        ws.read(&format!("{dir}.proposal"))
            .ends_with("\nrewrite: source-lines\n"),
        "{}",
        ws.read(&format!("{dir}.proposal"))
    );

    // `apply` keeps its gates: no approval, then a wrong token.
    let token = format!("appr-{}", "0".repeat(64));
    let early = ws.run(&["apply", "--proposal", &proposal, "--token", &token]);
    assert_eq!(early.code, 2, "{early:?}");
    assert_eq!(ws.read("spec.reqspec"), text);
    let approved = ws.run(&["approve", "--proposal", &proposal, "--by", "al"]);
    assert_eq!(approved.code, 0, "{approved:?}");
    let wrong = ws.run(&["apply", "--proposal", &proposal, "--token", &token]);
    assert_eq!(wrong.code, 2, "{wrong:?}");
    assert_eq!(ws.read("spec.reqspec"), text);

    let token = approved.line("appr-").to_owned();
    let applied = ws.run(&["apply", "--proposal", &proposal, "--token", &token]);
    assert_eq!(applied.code, 0, "{applied:?}");
    let expected = text.replacen("  source old_ask\n", "  source new_ask\n", 1);
    assert_ne!(expected, text);
    assert_eq!(ws.read("spec.reqspec"), expected);
    // Single use.
    let again = ws.run(&["apply", "--proposal", &proposal, "--token", &token]);
    assert_ne!(again.code, 0, "{again:?}");
    assert_eq!(ws.read("spec.reqspec"), expected);

    // The claim cites the successor now: no `superseded-only` line.
    let run = ws.check(&["spec.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(
        run.stdout,
        "source old_ask: replaced by new_ask\n\
         source new_ask: current\n\
         intent: sources=2 current=1 flagged=0 lost=0\n\
         ok: module=shop people=1 sources=2 segments=2 claims=2\n"
    );
    let offer = ws.run(&["propose", "spec.reqspec", "--cite-successors"]);
    assert_eq!((offer.code, offer.stdout.as_str()), (0, ""), "{offer:?}");
}

/// A proposal that was stored for another version of the spec is not
/// applied: the version gate of ADR-0015 holds for a citation edit.
#[test]
fn a_citation_edit_is_not_applied_to_a_spec_that_changed() {
    let ws = Workspace::new("stale");
    let old = plain_source("old_ask", 'a', "");
    let new = plain_source("new_ask", 'b', &supersedes('a'));
    ws.write("spec.reqspec", &spec(&[&old, &new], "old_ask"));
    let recorded = ws.run(&["propose", "spec.reqspec", "--cite-successors", "--record"]);
    assert_eq!(recorded.code, 0, "{recorded:?}");
    let proposal = recorded
        .line("proposal=")
        .trim_start_matches("proposal=")
        .to_owned();
    let approved = ws.run(&["approve", "--proposal", &proposal, "--by", "al"]);
    assert_eq!(approved.code, 0, "{approved:?}");
    let token = approved.line("appr-").to_owned();

    ws.append("spec.reqspec", "# a later edit\n");
    let changed = ws.read("spec.reqspec");
    let applied = ws.run(&["apply", "--proposal", &proposal, "--token", &token]);
    assert_eq!(applied.code, 2, "{applied:?}");
    assert_eq!(ws.read("spec.reqspec"), changed);
}

/// `claim_propose_private_source_not_into_public` for a citation edit: the
/// alias of a private successor is never offered for, or stored against,
/// the public spec file.
#[test]
fn a_private_successor_is_refused_for_a_citation_of_the_public_spec() {
    let ws = Workspace::new("private");
    let old = plain_source("old_ask", 'a', " visibility public");
    let new = plain_source(
        "new_ask",
        'b',
        &format!(" visibility private{}", supersedes('a')),
    );
    ws.write("spec.reqspec", &spec(&[&old, &new], "old_ask"));
    let before = files(ws.root());
    for args in [
        &["propose", "spec.reqspec", "--cite-successors"][..],
        &["propose", "spec.reqspec", "--cite-successors", "--record"][..],
        &[
            "propose",
            "spec.reqspec",
            "--cite-successors",
            "--record",
            "--into",
            "public",
        ][..],
    ] {
        let run = ws.run(args);
        assert_eq!(run.code, 2, "{args:?}: {run:?}");
        assert_eq!(run.stdout, "", "{args:?}");
        assert!(run.stderr.contains("private source"), "{args:?}: {run:?}");
        assert_eq!(files(ws.root()), before, "{args:?}");
    }

    // The same with the private successor declared in the overlay spec.
    ws.write("spec.reqspec", &spec(&[&old], "old_ask"));
    ws.write("overlay.reqspec", &format!("extends \"shop\"\n{new}\n"));
    let before = files(ws.root());
    let run = ws.run(&[
        "propose",
        "spec.reqspec",
        "--cite-successors",
        "--overlay-spec",
        "overlay.reqspec",
        "--record",
    ]);
    assert_eq!(run.code, 2, "{run:?}");
    assert_eq!(run.stdout, "");
    assert_eq!(files(ws.root()), before);
}

/// Citations of the overlay spec (`intent` statements) are edits of that
/// file: one proposal writes one file, `--into` selects it, and `apply`
/// leaves the other file alone.
#[test]
fn citations_of_the_overlay_spec_are_routed_to_the_overlay_spec() {
    let ws = Workspace::new("routed");
    let old = plain_source("old_ask", 'a', "");
    let new = plain_source("new_ask", 'b', &supersedes('a'));
    let public = spec(&[&old, &new], "old_ask");
    ws.write("spec.reqspec", &public);
    let memo = plain_source("memo", 'c', " visibility private");
    let next = plain_source(
        "next_memo",
        'd',
        &format!(" visibility private{}", supersedes('c')),
    );
    let overlay = format!("extends \"shop\"\n{memo}\n{next}\nintent red_cta source memo\n");
    ws.write("overlay.reqspec", &overlay);
    let layer = ["--overlay-spec", "overlay.reqspec"];
    let propose = |extra: &[&str]| {
        let mut args = vec!["propose", "spec.reqspec", "--cite-successors"];
        args.extend_from_slice(&layer);
        args.extend_from_slice(extra);
        ws.run(&args)
    };

    let offer = propose(&[]);
    assert_eq!(offer.code, 0, "{offer:?}");
    assert_eq!(
        offer.stdout,
        "claim red_cta: source old_ask -> new_ask\n\
         claim red_cta: source memo -> next_memo\n"
    );
    let offer = propose(&["--into", "overlay"]);
    assert_eq!(offer.stdout, "claim red_cta: source memo -> next_memo\n");

    // Two files have edits: `--record` needs `--into`.
    let both = propose(&["--record"]);
    assert_eq!(both.code, 2, "{both:?}");
    assert_eq!(both.stdout, "");
    assert!(!ws.root().join(".hueraki").exists());

    let apply = |recorded: &Run| {
        assert_eq!(recorded.code, 0, "{recorded:?}");
        let proposal = recorded
            .line("proposal=")
            .trim_start_matches("proposal=")
            .to_owned();
        let approved = ws.run(&["approve", "--proposal", &proposal, "--by", "al"]);
        assert_eq!(approved.code, 0, "{approved:?}");
        let token = approved.line("appr-").to_owned();
        let applied = ws.run(&["apply", "--proposal", &proposal, "--token", &token]);
        assert_eq!(applied.code, 0, "{applied:?}");
    };
    let recorded = propose(&["--record", "--into", "overlay"]);
    assert!(recorded.stdout.contains("\noverlay_spec="), "{recorded:?}");
    assert_eq!(ws.read("overlay.reqspec"), overlay);
    apply(&recorded);
    assert_eq!(ws.read("spec.reqspec"), public);
    assert_eq!(
        ws.read("overlay.reqspec"),
        overlay.replace(
            "intent red_cta source memo\n",
            "intent red_cta source next_memo\n"
        )
    );

    // The claim now cites a source that is not superseded: it is no longer
    // `superseded-only`, and nothing is left to offer.
    let run = ws.check(&["spec.reqspec", "--overlay-spec", "overlay.reqspec"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(!run.stdout.contains("claim "), "{run:?}");
    assert_eq!(propose(&[]).stdout, "");
    assert_eq!(propose(&["--record"]).stdout, "");
}

/// `--into public` stores the citation edit of the public file alone and
/// `apply` writes that file only.
#[test]
fn into_public_stores_the_edit_of_the_public_spec_alone() {
    let ws = Workspace::new("into-public");
    let old = plain_source("old_ask", 'a', "");
    let new = plain_source("new_ask", 'b', &supersedes('a'));
    let public = spec(&[&old, &new], "old_ask");
    ws.write("spec.reqspec", &public);
    let memo = plain_source("memo", 'c', "");
    let next = plain_source("next_memo", 'd', &supersedes('c'));
    let overlay = format!("extends \"shop\"\n{memo}\n{next}\nintent red_cta source memo\n");
    ws.write("overlay.reqspec", &overlay);

    let recorded = ws.run(&[
        "propose",
        "spec.reqspec",
        "--cite-successors",
        "--overlay-spec",
        "overlay.reqspec",
        "--into",
        "public",
        "--record",
    ]);
    assert_eq!(recorded.code, 0, "{recorded:?}");
    assert_eq!(
        recorded.line("claim "),
        "claim red_cta: source old_ask -> new_ask"
    );
    assert!(!recorded.stdout.contains("overlay_spec="), "{recorded:?}");
    let proposal = recorded
        .line("proposal=")
        .trim_start_matches("proposal=")
        .to_owned();
    let approved = ws.run(&["approve", "--proposal", &proposal, "--by", "al"]);
    assert_eq!(approved.code, 0, "{approved:?}");
    let token = approved.line("appr-").to_owned();
    let applied = ws.run(&["apply", "--proposal", &proposal, "--token", &token]);
    assert_eq!(applied.code, 0, "{applied:?}");
    assert_eq!(
        ws.read("spec.reqspec"),
        public.replacen("  source old_ask\n", "  source new_ask\n", 1)
    );
    assert_eq!(ws.read("overlay.reqspec"), overlay);
}
