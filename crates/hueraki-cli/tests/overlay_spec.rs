//! Process tests for issue #186 / ADR-0020: overlay spec layering.
//!
//! The nine probes of the issue are the tests `probe_1_...` to
//! `probe_9_...`. After them come the tests of `$RAKI_OVERLAY_SPEC`, of
//! `overlay-collision`, of the `intent` statement and of the routing of
//! `raki propose`, `approve` and `apply`.
//!
//! Each test builds throwaway git repositories in a temp directory of its
//! own and signs commits with ssh keys that `ssh-keygen` makes there, as
//! `tests/check_attested.rs` does. No global or system git configuration is
//! read, and nothing touches the network or the tree of this repository.
//!
//! The cast: `al` is the human owner, whose key is in the signers file at
//! the trusted revision (the tag `trusted`). `agent` has a key of its own
//! that no trusted revision lists. `public` is the repository of the public
//! spec, `private` the one of the overlay spec.

#![forbid(unsafe_code)]
#![cfg(unix)]

#[path = "support/raki_env.rs"]
mod raki_env;

#[path = "support/overlay.rs"]
mod overlay;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const AL: &str = "al@example.com";
const TRUSTED: &str = "trusted";
const SIGNERS: &str = "keys/allowed_signers";
const QUOTE: &str = "The checkout button must stay red.\n";
const NOTE: &str = "The operator wants red because of the brand.\n";
const ASK_URL: &str = "https://example.com/issues/7";
const NOTE_URL: &str = "https://example.com/private/9";
/// `--public --strict-sources --require-approved --trust-rev trusted`.
const GATE: [&str; 5] = [
    "--public",
    "--strict-sources",
    "--require-approved",
    "--trust-rev",
    TRUSTED,
];
const OVERLAY_SPEC: &str = "../private/overlay.reqspec";
/// Issue #216: the one stderr line of a `raki check` whose two files parse:
/// it parses them and does not solve them.
const CHECK_NOTE: &str = "raki check: note: --overlay-spec ../private/overlay.reqspec is parsed with spec.reqspec, not solved; run `raki conflicts spec.reqspec --overlay-spec ../private/overlay.reqspec` to find conflicts between the two files\n";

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

/// A temp directory that holds the keys, the snapshot overlay and the
/// repositories of one test. Removed on drop.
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
        let path = std::env::temp_dir().join(format!("raki-overlay-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(path.join("keys")).expect("temp dir create");
        Workspace(path)
    }

    /// The snapshot overlay of the workspace: outside both repositories.
    fn snaps(&self) -> String {
        self.0.join("snaps").display().to_string()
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
    /// gets: no configuration from outside, no repository from outside, and
    /// neither overlay variable.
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

    /// Store `quote` in the snapshot overlay and return its source line,
    /// written as the cut snap command wrote it (issue #310).
    fn snap(&self, url: &str, alias: &str, quote: &str, private: bool) -> String {
        let snaps = self.snaps();
        let line = overlay::add(
            std::path::Path::new(&snaps),
            url,
            Some(alias),
            quote,
            private,
            &[],
        );
        line.trim_end().to_owned()
    }

    /// The repository `public`: the signers file (`al` only) and the public
    /// spec with the verified public source `ask` and the claim `red_cta`,
    /// committed with the key of `al` and tagged `trusted`.
    fn public_repo(&self) -> Repo<'_> {
        let repo = self.repo("public");
        let ask = self.snap(ASK_URL, "ask", QUOTE, false);
        repo.write(SIGNERS, &self.signer_line(AL, "al"));
        repo.write("spec.reqspec", &public_spec(&ask));
        repo.commit_signed("al", "spec and signers");
        repo.git(&["tag", TRUSTED]);
        repo
    }

    /// The repository `private` with `overlay.reqspec`: `extends "shop"`,
    /// the verified private source `op_note` and `tail`, committed with the
    /// key of `signer`.
    fn private_repo(&self, signer: &str, tail: &str) -> Repo<'_> {
        let repo = self.repo("private");
        let note = self.snap(NOTE_URL, "op_note", NOTE, true);
        repo.write(
            "overlay.reqspec",
            &format!("# kept out of the public tree\nextends \"shop\"\n{note}\n{tail}"),
        );
        repo.commit_signed(signer, "the overlay spec");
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

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).expect("read file")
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

    /// Run `raki <args>` in the repository with `env` added.
    fn raki_env(&self, args: &[&str], env: &[(&str, &str)]) -> Run {
        let mut command = self.ws.command(env!("CARGO_BIN_EXE_raki"), &self.dir);
        command.args(args);
        for (name, value) in env {
            command.env(name, value);
        }
        let output = command.output().expect("run raki");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
            stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
        }
    }

    fn raki(&self, args: &[&str]) -> Run {
        self.raki_env(args, &[])
    }

    /// `raki check spec.reqspec <extra> --overlay <snaps>`.
    fn check_env(&self, extra: &[&str], env: &[(&str, &str)]) -> Run {
        let snaps = self.ws.snaps();
        let mut args = vec!["check", "spec.reqspec"];
        args.extend_from_slice(extra);
        args.extend_from_slice(&["--overlay", &snaps]);
        self.raki_env(&args, env)
    }

    fn check(&self, extra: &[&str]) -> Run {
        self.check_env(extra, &[])
    }

    /// The names of the files under `.hueraki/store/proposals`.
    fn proposal_files(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(self.dir.join(".hueraki/store/proposals")) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }
}

/// The public spec: 20 lines. `ask` is declared on line 8, `red_cta` on
/// line 9.
fn public_spec(ask: &str) -> String {
    format!(
        "module shop\nhosts example.com\nsigners \"{SIGNERS}\"\nperson al {{\n  email = \"{AL}\"\n}}\npriority P0 = 0\n{ask}\n{}",
        claim("requirement", "red_cta", "ask")
    )
}

/// A claim of `kind` named `name` that cites `source`: 8 lines.
fn claim(kind: &str, name: &str, source: &str) -> String {
    format!(
        "{kind} {name}\n  owner al\n  priority P0\n  source {source}\n{{\n  subject checkout.{name}\n  must design_ui.{name} == red\n}}\n"
    )
}

/// `GATE` with `--overlay-spec ../private/overlay.reqspec` in front.
fn gate_with_overlay() -> Vec<&'static str> {
    let mut args = vec!["--overlay-spec", OVERLAY_SPEC];
    args.extend_from_slice(&GATE);
    args
}

/// A failed layered parse: exit 1, nothing on stdout.
fn assert_parse_failure(run: &Run) {
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(run.stdout, "", "{run:?}");
}

// ---------------------------------------------------------------------------
// The nine probes
// ---------------------------------------------------------------------------

#[test]
fn probe_1_public_file_alone_passes_the_public_gate() {
    let ws = Workspace::new("probe1");
    let public = ws.public_repo();
    let run = public.check(&GATE);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "", "{run:?}");
    let line = run.line("source ask: ");
    assert!(line.starts_with("source ask: current"), "{run:?}");
    assert!(line.ends_with("verified=yes"), "{run:?}");
    assert!(!line.contains("overlay"), "{run:?}");
    assert!(
        run.stdout
            .contains("\nok: module=shop people=1 sources=1 segments=1 claims=1\n"),
        "{run:?}"
    );
}

#[test]
fn probe_2_public_and_overlay_pass_and_the_overlay_source_is_verified_and_attested() {
    let ws = Workspace::new("probe2");
    let public = ws.public_repo();
    let private = ws.private_repo("al", &claim("requirement", "brand_reason", "op_note"));
    let private_commit = private.git(&["rev-parse", "HEAD"]).trim()[..7].to_owned();

    let run = public.check(&gate_with_overlay());
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, CHECK_NOTE, "{run:?}");
    assert_eq!(
        run.line("source op_note: "),
        format!(
            "source op_note: current origin=overlay commit={private_commit} signer={AL} verified=yes"
        )
    );
    let ask = run.line("source ask: ");
    assert!(
        ask.starts_with("source ask: current") && ask.ends_with("verified=yes"),
        "{run:?}"
    );
    assert!(!ask.contains("overlay"), "{run:?}");
    assert!(
        run.stdout
            .contains("\nok: module=shop people=1 sources=2 segments=2 claims=2\n"),
        "{run:?}"
    );

    // The private source is not `private-in-public`, and JSON names the
    // origin of both sources.
    let mut json_args = gate_with_overlay();
    json_args.extend_from_slice(&["--format", "json"]);
    let json = public.check(&json_args);
    assert_eq!(json.code, 0, "{json:?}");
    assert!(json.stdout.contains("\"status\":\"ok\""), "{json:?}");
    assert!(
        json.stdout.contains(&format!(
            "{{\"alias\":\"op_note\",\"url\":\"{NOTE_URL}\",\"state\":\"current\",\"origin\":\"overlay\",\"evidence\":true,\"verified\":true,\"verified_commit\":\"{private_commit}\""
        )),
        "{json:?}"
    );
    assert!(
        json.stdout.contains(&format!(
            "{{\"alias\":\"ask\",\"url\":\"{ASK_URL}\",\"state\":\"current\",\"origin\":\"public\""
        )),
        "{json:?}"
    );
    assert!(
        !json.stdout.contains("private-in-public") && !json.stdout.contains("private_in_public"),
        "{json:?}"
    );

    // Without `--require-approved` the text line is the one of ADR-0018.
    let plain = public.check(&["--overlay-spec", OVERLAY_SPEC, "--public"]);
    assert_eq!(plain.code, 0, "{plain:?}");
    assert_eq!(plain.line("source op_note: "), "source op_note: current");
}

#[test]
fn probe_3_overlay_alone_is_understood_by_check() {
    let ws = Workspace::new("probe3");
    let private = ws.repo("private");
    let note = ws.snap(NOTE_URL, "op_note", NOTE, true);
    private.write(
        "overlay.reqspec",
        &format!(
            "extends \"shop\"\nperson al {{\n  email = \"{AL}\"\n}}\npriority P0 = 0\n{note}\nsource memo = url(\"https://example.com/private/10\") visibility private\n{}intent brand_reason source memo\n",
            claim("requirement", "brand_reason", "op_note")
        ),
    );
    let snaps = ws.snaps();
    let run = private.raki(&["check", "overlay.reqspec", "--overlay", &snaps]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, "", "{run:?}");
    assert!(
        !run.stderr.contains("unexpected top-level statement"),
        "{run:?}"
    );
    assert_eq!(run.line("source op_note: "), "source op_note: current");
    assert!(
        run.stdout
            .ends_with("ok: module=shop people=1 sources=2 segments=2 claims=1\n"),
        "{run:?}"
    );
}

#[test]
fn probe_4_overlay_redeclares_a_public_source_is_an_overlay_collision() {
    let ws = Workspace::new("probe4");
    let public = ws.public_repo();
    ws.private_repo(
        "al",
        "source ask = url(\"https://example.com/private/11\") visibility private\n",
    );
    let run = public.check(&["--overlay-spec", OVERLAY_SPEC]);
    assert_parse_failure(&run);
    assert_eq!(
        run.stderr,
        format!(
            "invalid ReqSpec: {OVERLAY_SPEC}\noverlay-collision: source \"ask\" (public line 8, overlay line 4)\n"
        )
    );
    assert!(!run.stderr.contains("duplicate"), "{run:?}");
    assert!(!run.stderr.contains("first at line"), "{run:?}");

    let json = public.check(&["--overlay-spec", OVERLAY_SPEC, "--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"parse_error\"")
            && json.stdout.contains(
                "\"diagnostics\":[{\"kind\":\"parse\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\"overlay-collision: source \\\"ask\\\" (public line 8, overlay line 4)\"}]"
            ),
        "{json:?}"
    );
    assert!(!json.stdout.contains("\"items\":[{"), "{json:?}");
}

#[test]
fn probe_5_overlay_redeclares_a_public_requirement_is_an_overlay_collision() {
    let ws = Workspace::new("probe5");
    let public = ws.public_repo();
    ws.private_repo("al", &claim("requirement", "red_cta", "op_note"));
    let run = public.check(&["--overlay-spec", OVERLAY_SPEC]);
    assert_parse_failure(&run);
    assert_eq!(
        run.stderr,
        format!(
            "invalid ReqSpec: {OVERLAY_SPEC}\noverlay-collision: requirement \"red_cta\" (public line 9, overlay line 4)\n"
        )
    );
    let json = public.check(&["--overlay-spec", OVERLAY_SPEC, "--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"parse_error\"")
            && json.stdout.contains(
                "\"diagnostics\":[{\"kind\":\"parse\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\"overlay-collision: requirement \\\"red_cta\\\" (public line 9, overlay line 4)\"}]"
            ),
        "{json:?}"
    );
}

#[test]
fn probe_6_overlay_that_extends_another_module_exits_1() {
    let ws = Workspace::new("probe6");
    let public = ws.public_repo();
    let private = ws.repo("private");
    private.write("overlay.reqspec", "extends \"billing\"\n");
    let run = public.check(&["--overlay-spec", OVERLAY_SPEC]);
    assert_parse_failure(&run);
    assert_eq!(
        run.stderr,
        format!(
            "raki check: --overlay-spec {OVERLAY_SPEC} extends \"billing\", but spec.reqspec is module \"shop\"\n"
        )
    );
}

#[test]
fn probe_7_overlay_with_a_module_line_must_start_with_extends() {
    let ws = Workspace::new("probe7");
    let public = ws.public_repo();
    let private = ws.repo("private");
    private.write("overlay.reqspec", "module shop\npriority P1 = 1\n");
    let run = public.check(&["--overlay-spec", OVERLAY_SPEC]);
    assert_parse_failure(&run);
    assert_eq!(
        run.stderr,
        format!(
            "raki check: --overlay-spec {OVERLAY_SPEC} must start with `extends \"shop\"`, the module of spec.reqspec\n"
        )
    );
}

#[test]
fn probe_8_the_variable_behaves_like_the_flag() {
    let ws = Workspace::new("probe8");
    let public = ws.public_repo();
    ws.private_repo("al", &claim("requirement", "brand_reason", "op_note"));
    let env = [("RAKI_OVERLAY_SPEC", OVERLAY_SPEC)];

    let flag = public.check(&gate_with_overlay());
    let variable = public.check_env(&GATE, &env);
    assert_eq!(variable.code, 0, "{variable:?}");
    assert_eq!(variable, flag);
    assert!(
        variable.line("source op_note: ").contains("origin=overlay"),
        "{variable:?}"
    );

    let mut json_args = GATE.to_vec();
    json_args.extend_from_slice(&["--format", "json"]);
    let mut json_flag_args = gate_with_overlay();
    json_flag_args.extend_from_slice(&["--format", "json"]);
    assert_eq!(
        public.check_env(&json_args, &env),
        public.check(&json_flag_args)
    );
}

#[test]
fn probe_9_overlay_committed_with_an_agent_key_reads_attested_no() {
    let ws = Workspace::new("probe9");
    let public = ws.public_repo();
    ws.private_repo("agent", "");
    let run = public.check(&gate_with_overlay());
    assert_eq!(run.code, 1, "{run:?}");
    let line = run.line("source op_note: ");
    assert!(line.contains("origin=overlay"), "{run:?}");
    assert!(line.contains("verified=no"), "{run:?}");
    assert!(!line.contains("verified=yes"), "{run:?}");
    assert!(
        run.stderr.contains("error: unverified: op_note "),
        "{run:?}"
    );
    assert!(!run.stdout.contains("\nok: "), "{run:?}");
    // The public line is still vouched for.
    assert!(
        run.line("source ask: ").ends_with("verified=yes"),
        "{run:?}"
    );
}

// ---------------------------------------------------------------------------
// $RAKI_OVERLAY_SPEC
// ---------------------------------------------------------------------------

#[test]
fn the_flag_wins_over_the_variable_and_an_empty_variable_changes_nothing() {
    let ws = Workspace::new("env");
    let public = ws.public_repo();
    ws.private_repo("al", "");

    // The variable names a file that does not exist: the flag is used.
    let both = public.check_env(
        &["--overlay-spec", OVERLAY_SPEC],
        &[("RAKI_OVERLAY_SPEC", "missing.reqspec")],
    );
    assert_eq!(both, public.check(&["--overlay-spec", OVERLAY_SPEC]));
    assert_eq!(both.code, 0, "{both:?}");

    // Unset and empty: the public file alone.
    let alone = public.check(&[]);
    assert_eq!(alone.code, 0, "{alone:?}");
    assert!(!alone.stdout.contains("op_note"), "{alone:?}");
    assert_eq!(public.check_env(&[], &[("RAKI_OVERLAY_SPEC", "")]), alone);

    // An error run is the same with the variable: stdout, stderr and code.
    let missing_flag = public.check(&["--overlay-spec", "missing.reqspec"]);
    let missing_env = public.check_env(&[], &[("RAKI_OVERLAY_SPEC", "missing.reqspec")]);
    assert_eq!(missing_env.code, 2, "{missing_env:?}");
    assert_eq!(missing_env, missing_flag);
}

// ---------------------------------------------------------------------------
// overlay-collision
// ---------------------------------------------------------------------------

/// `claim_overlay_collision_refused`: a `source`, `person`, `priority` or
/// claim id of the public file that the overlay file declares again is
/// refused with both line numbers, and nothing is bound.
#[test]
fn claim_overlay_collision_refused_for_every_kind_of_id() {
    let ws = Workspace::new("collision");
    let public = ws.public_repo();
    // Overlay lines: 4 person, 7 priority, 8 policy.
    ws.private_repo(
        "al",
        &format!(
            "person al {{\n  email = \"other@example.com\"\n}}\npriority P0 = 0\n{}",
            claim("soft policy", "red_cta", "op_note")
        ),
    );
    let run = public.check(&["--overlay-spec", OVERLAY_SPEC, "--public"]);
    assert_parse_failure(&run);
    assert_eq!(
        run.stderr,
        format!(
            "invalid ReqSpec: {OVERLAY_SPEC}\n\
             overlay-collision: person \"al\" (public line 4, overlay line 4)\n\
             overlay-collision: priority \"P0\" (public line 7, overlay line 7)\n\
             overlay-collision: policy \"red_cta\" (public line 9, overlay line 8)\n"
        )
    );
    assert!(!run.stderr.contains("duplicate"), "{run:?}");
    // No state line and no `ok:` line: the redeclared ids are not bound.
    let json = public.check(&["--overlay-spec", OVERLAY_SPEC, "--format", "json"]);
    assert_eq!(json.code, 1, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"parse_error\"")
            && json.stdout.contains("\"summary\":{}")
            && json.stdout.contains("\"items\":[]"),
        "{json:?}"
    );
}

#[test]
fn an_id_repeated_inside_one_file_keeps_the_duplicate_diagnostic_of_that_file() {
    let ws = Workspace::new("duplicate");
    let public = ws.public_repo();
    // Overlay lines 4 and 6 declare `memo`.
    ws.private_repo(
        "al",
        "source memo = url(\"https://example.com/private/10\") visibility private\n\nsource memo = url(\"https://example.com/private/11\") visibility private\n",
    );
    let run = public.check(&["--overlay-spec", OVERLAY_SPEC]);
    assert_parse_failure(&run);
    assert_eq!(
        run.stderr,
        format!(
            "invalid ReqSpec: {OVERLAY_SPEC}\nline 6: duplicate source \"memo\" (first at line 4)\n"
        )
    );
    assert!(!run.stderr.contains("overlay-collision"), "{run:?}");

    // The public file: its own line numbers, with or without an overlay.
    let spec = public.read("spec.reqspec");
    public.write(
        "twice.reqspec",
        &format!("{spec}source ask = url(\"{ASK_URL}\")\n"),
    );
    let alone = public.raki(&["check", "twice.reqspec"]);
    assert_eq!(alone.code, 1, "{alone:?}");
    assert_eq!(
        alone.stderr,
        "invalid ReqSpec: twice.reqspec\nline 17: duplicate source \"ask\" (first at line 8)\n"
    );
}

#[test]
fn a_claim_name_repeated_inside_one_file_stays_legal() {
    let ws = Workspace::new("legal");
    let public = ws.repo("public");
    let ask = format!("source ask = url(\"{ASK_URL}\") visibility public");
    // `red_cta` twice in the public file, `brand_reason` twice in the
    // overlay file: two owners of one claim, in each file.
    public.write(
        "spec.reqspec",
        &format!(
            "{}{}",
            public_spec(&ask),
            claim("requirement", "red_cta", "ask")
        ),
    );
    let private = ws.repo("private");
    private.write(
        "overlay.reqspec",
        &format!(
            "extends \"shop\"\n{}{}",
            claim("requirement", "brand_reason", "ask"),
            claim("policy", "brand_reason", "ask")
        ),
    );
    let run = public.check(&["--overlay-spec", OVERLAY_SPEC]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, CHECK_NOTE, "{run:?}");
    assert!(
        run.stdout
            .ends_with("ok: module=shop people=1 sources=1 segments=1 claims=4\n"),
        "{run:?}"
    );
}

// ---------------------------------------------------------------------------
// intent <claim> source <alias>
// ---------------------------------------------------------------------------

#[test]
fn intent_adds_an_overlay_source_to_a_public_claim() {
    let ws = Workspace::new("intent");
    let public = ws.public_repo();
    // Overlay line 4.
    let private = ws.private_repo("al", "intent red_cta source op_note\n");

    // Both files: the annotation binds, and the gate passes.
    let run = public.check(&gate_with_overlay());
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stderr, CHECK_NOTE, "{run:?}");
    assert!(
        run.stdout
            .contains("\nok: module=shop people=1 sources=2 segments=2 claims=1\n"),
        "{run:?}"
    );

    // The overlay alone: the claim is not in this file.
    let snaps = ws.snaps();
    let alone = private.raki(&["check", "overlay.reqspec", "--overlay", &snaps]);
    assert_parse_failure(&alone);
    assert_eq!(
        alone.stderr,
        "invalid ReqSpec: overlay.reqspec\nline 4: intent: unknown claim \"red_cta\"\n"
    );

    // The public file alone is unaffected and passes `--public`.
    let public_alone = public.check(&["--public"]);
    assert_eq!(public_alone.code, 0, "{public_alone:?}");
    assert_eq!(public_alone.stderr, "", "{public_alone:?}");
    assert!(
        public_alone
            .stdout
            .ends_with("ok: module=shop people=1 sources=1 segments=1 claims=1\n"),
        "{public_alone:?}"
    );
}

#[test]
fn intent_diagnostics_carry_the_line_of_the_overlay_file() {
    let ws = Workspace::new("intent-errors");
    let public = ws.public_repo();
    // Overlay lines 4, 5, 6.
    ws.private_repo(
        "al",
        "intent ghost source op_note\nintent red_cta source nobody\nintent red_cta op_note\n",
    );
    let run = public.check(&["--overlay-spec", OVERLAY_SPEC]);
    assert_parse_failure(&run);
    assert_eq!(
        run.stderr,
        format!(
            "invalid ReqSpec: {OVERLAY_SPEC}\n\
             line 4: intent: unknown claim \"ghost\"\n\
             line 5: intent: unknown source alias \"nobody\"\n\
             line 6: expected `intent <claim> source <alias>`, got: intent red_cta op_note\n"
        )
    );

    // In the public file the statement is not allowed.
    let spec = public.read("spec.reqspec");
    public.write(
        "annotated.reqspec",
        &format!("{spec}intent red_cta source ask\n"),
    );
    let alone = public.raki(&["check", "annotated.reqspec"]);
    assert_eq!(alone.code, 1, "{alone:?}");
    assert_eq!(
        alone.stderr,
        "invalid ReqSpec: annotated.reqspec\nline 17: `intent` is allowed only in a spec that starts with `extends`\n"
    );
}

// ---------------------------------------------------------------------------
// propose: flags and routing
// ---------------------------------------------------------------------------

const PRIVATE_FRAGMENT: &str =
    "source memo = url(\"https://example.com/private/10\") visibility private\n";

/// A workspace for `propose`: the public repository and the private one,
/// with the fragment files `private.frag` (declares a private source),
/// `citing.frag` (a claim that cites the private source of the overlay),
/// `plain.frag` (a claim that cites the public source) and `intent.frag`
/// (an `intent` line that cites `hint`, a source of the overlay that is not
/// private).
fn propose_workspace(ws: &Workspace) -> (Repo<'_>, Repo<'_>) {
    let public = ws.public_repo();
    let private = ws.private_repo(
        "al",
        "source hint = url(\"https://example.com/hints/1\") visibility public\n",
    );
    public.write("private.frag", PRIVATE_FRAGMENT);
    public.write(
        "citing.frag",
        &claim("requirement", "brand_reason", "op_note"),
    );
    public.write("plain.frag", &claim("requirement", "green_badge", "ask"));
    public.write("intent.frag", "intent red_cta source hint\n");
    (public, private)
}

fn propose(repo: &Repo<'_>, fragment: &str, extra: &[&str]) -> Run {
    let mut args = vec![
        "propose",
        "spec.reqspec",
        "--claims",
        fragment,
        "--max-priority",
        "P0",
    ];
    args.extend_from_slice(extra);
    repo.raki(&args)
}

#[test]
fn propose_into_usage_errors_exit_2_with_no_report() {
    let ws = Workspace::new("into-usage");
    let (public, _private) = propose_workspace(&ws);
    for (extra, message) in [
        (
            &["--into", "public", "--into", "overlay"][..],
            "raki propose: --into given more than once\n",
        ),
        (
            &["--into"][..],
            "raki propose: --into requires a value (public or overlay)\n",
        ),
        (
            &["--into", "both"][..],
            "raki propose: unknown --into value `both` (expected public|overlay)\n",
        ),
        (
            &["--into", "overlay"][..],
            "raki propose: --into overlay needs an overlay spec: give --overlay-spec <file> or set $RAKI_OVERLAY_SPEC\n",
        ),
        (
            &["--overlay-spec"][..],
            "raki propose: --overlay-spec requires a value\n",
        ),
        (
            &["--overlay-spec", "a", "--overlay-spec", "b"][..],
            "raki propose: --overlay-spec given more than once\n",
        ),
    ] {
        let run = propose(&public, "plain.frag", extra);
        assert_eq!(run.code, 2, "{extra:?}: {run:?}");
        assert_eq!(run.stdout, "", "{extra:?}: {run:?}");
        assert!(run.stderr.starts_with(message), "{extra:?}: {run:?}");

        let mut json_extra = extra.to_vec();
        json_extra.extend_from_slice(&["--format", "json"]);
        let json = propose(&public, "plain.frag", &json_extra);
        assert_eq!(json.code, 2, "{extra:?}: {json:?}");
        assert!(
            json.stdout.contains("\"status\":\"usage_error\""),
            "{extra:?}: {json:?}"
        );
        assert!(!json.stdout.contains("proposed_claims"), "{json:?}");

        // The stored form: the same refusal, and nothing is stored.
        let mut record_extra = vec!["--record"];
        record_extra.extend_from_slice(extra);
        let record = propose(&public, "plain.frag", &record_extra);
        assert_eq!(record.code, 2, "{extra:?}: {record:?}");
        assert_eq!(record.stdout, "", "{extra:?}: {record:?}");
    }
    assert_eq!(public.proposal_files(), Vec::<String>::new());
}

#[test]
fn propose_routes_a_fragment_and_names_the_target() {
    let ws = Workspace::new("routing");
    let (public, _private) = propose_workspace(&ws);
    let overlay = ["--overlay-spec", OVERLAY_SPEC];
    let target = |fragment: &str, extra: &[&str]| -> String {
        let run = propose(&public, fragment, extra);
        assert_eq!(run.code, 0, "{fragment} {extra:?}: {run:?}");
        let lines: Vec<&str> = run.stdout.lines().collect();
        assert!(lines[0].starts_with("proposed: module=shop"), "{run:?}");
        lines[1].to_owned()
    };

    // Private: it declares a private source, or cites one of the overlay.
    assert_eq!(target("private.frag", &overlay), "target: overlay");
    assert_eq!(target("citing.frag", &overlay), "target: overlay");
    // An `intent` statement belongs in the overlay.
    assert_eq!(target("intent.frag", &overlay), "target: overlay");
    // Not private: the public spec, unless `--into overlay` says otherwise.
    assert_eq!(target("plain.frag", &overlay), "target: public");
    assert_eq!(
        target(
            "plain.frag",
            &["--overlay-spec", OVERLAY_SPEC, "--into", "overlay"]
        ),
        "target: overlay"
    );
    assert_eq!(
        target("plain.frag", &["--into", "public"]),
        "target: public"
    );

    // The variable is read like the flag.
    let by_env = public.raki_env(
        &["propose", "spec.reqspec", "--claims", "private.frag"],
        &[("RAKI_OVERLAY_SPEC", OVERLAY_SPEC)],
    );
    assert_eq!(by_env.code, 0, "{by_env:?}");
    assert_eq!(by_env.line("target: "), "target: overlay");

    // JSON: `target` in the summary.
    let json = propose(
        &public,
        "citing.frag",
        &["--overlay-spec", OVERLAY_SPEC, "--format", "json"],
    );
    assert_eq!(json.code, 0, "{json:?}");
    assert!(
        json.stdout
            .contains("\"proposed_claims\":[\"claim_brand_reason\"]")
            && json.stdout.contains("\"target\":\"overlay\""),
        "{json:?}"
    );

    // Without an overlay spec and without `--into`, no target is named.
    let plain = propose(&public, "plain.frag", &[]);
    assert_eq!(plain.code, 0, "{plain:?}");
    assert_eq!(
        plain.stdout,
        "proposed: module=shop claims=claim_green_badge\nok: introduced=0 resolved=0 escalated=0 existing=0\n"
    );
    let plain_json = propose(&public, "plain.frag", &["--format", "json"]);
    assert!(!plain_json.stdout.contains("target"), "{plain_json:?}");
}

#[test]
fn propose_checks_the_candidate_of_both_files_with_the_collision_rules() {
    let ws = Workspace::new("propose-collision");
    let (public, private) = propose_workspace(&ws);
    let overlay = ["--overlay-spec", OVERLAY_SPEC];

    // A fragment id that the public file declares, and one of the overlay.
    public.write(
        "ask.frag",
        "\nsource ask = url(\"https://example.com/private/12\")\n",
    );
    let run = propose(&public, "ask.frag", &overlay);
    assert_parse_failure(&run);
    assert!(
        run.stderr
            .contains("line 2: overlay-collision: source \"ask\" (public line 8, claims line 2)\n"),
        "{run:?}"
    );
    public.write(
        "note.frag",
        "source op_note = url(\"https://example.com/private/12\")\n",
    );
    let run = propose(&public, "note.frag", &overlay);
    assert_parse_failure(&run);
    assert!(
        run.stderr.contains(
            "line 1: duplicate source \"op_note\" (first at line 3 of the overlay spec)\n"
        ),
        "{run:?}"
    );
    // A claim of either file cannot be declared again by a fragment.
    public.write("again.frag", &claim("requirement", "red_cta", "ask"));
    let run = propose(&public, "again.frag", &overlay);
    assert_parse_failure(&run);
    assert!(
        run.stderr
            .contains("line 1: claim id `claim_red_cta` is already declared in the spec\n"),
        "{run:?}"
    );

    // A fragment for the public spec cannot cite the overlay: the public
    // file stands on its own.
    public.write(
        "leaning.frag",
        "person bo {\n  email = \"bo@example.com\"\n}\n",
    );
    private.write(
        "overlay.reqspec",
        &format!(
            "{}{}",
            private.read("overlay.reqspec"),
            "person cy {\n  email = \"cy@example.com\"\n}\n"
        ),
    );
    public.write(
        "owned.frag",
        "requirement cy_wish\n  owner cy\n  priority P0\n  source ask\n{\n  subject checkout.cy\n  must design_ui.cy == red\n}\n",
    );
    let run = propose(&public, "owned.frag", &overlay);
    assert_parse_failure(&run);
    assert!(
        run.stderr.contains("line 1: unknown owner alias \"cy\"\n"),
        "{run:?}"
    );
    let run = propose(
        &public,
        "owned.frag",
        &["--overlay-spec", OVERLAY_SPEC, "--into", "overlay"],
    );
    assert_eq!(run.code, 0, "{run:?}");

    // When the two files collide, `propose` fails as `check` does.
    private.write(
        "overlay.reqspec",
        &format!(
            "extends \"shop\"\n{}",
            claim("requirement", "red_cta", "ask")
        ),
    );
    let run = propose(&public, "plain.frag", &overlay);
    assert_parse_failure(&run);
    assert_eq!(
        run.stderr,
        format!(
            "invalid ReqSpec: {OVERLAY_SPEC}\noverlay-collision: requirement \"red_cta\" (public line 9, overlay line 2)\n"
        )
    );
}

/// `claim_propose_private_source_not_into_public`: a fragment that declares
/// or cites a private source is never written to the public spec.
#[test]
fn claim_propose_private_source_not_into_public_exits_64() {
    let ws = Workspace::new("private-refused");
    let (public, private) = propose_workspace(&ws);
    let public_before = public.read("spec.reqspec");
    let overlay_before = private.read("overlay.reqspec");

    let cases: [(&str, &[&str], &str); 5] = [
        // `--into public`, with and without an overlay spec.
        (
            "private.frag",
            &["--into", "public"],
            "never written to the public spec",
        ),
        (
            "private.frag",
            &["--overlay-spec", OVERLAY_SPEC, "--into", "public"],
            "never written to the public spec",
        ),
        (
            "citing.frag",
            &["--overlay-spec", OVERLAY_SPEC, "--into", "public"],
            "never written to the public spec",
        ),
        // No overlay spec configured.
        ("private.frag", &[], "private source needs --overlay-spec"),
        // An `intent` statement is for the overlay spec only.
        (
            "intent.frag",
            &["--overlay-spec", OVERLAY_SPEC, "--into", "public"],
            "belongs in the overlay spec",
        ),
    ];
    for (fragment, extra, message) in cases {
        let run = propose(&public, fragment, extra);
        assert_eq!(run.code, 2, "{fragment} {extra:?}: {run:?}");
        assert_eq!(run.stdout, "", "{fragment} {extra:?}: {run:?}");
        assert!(
            run.stderr.contains(message),
            "{fragment} {extra:?}: {run:?}"
        );

        let mut json_extra = extra.to_vec();
        json_extra.extend_from_slice(&["--format", "json"]);
        let json = propose(&public, fragment, &json_extra);
        assert_eq!(json.code, 2, "{fragment} {extra:?}: {json:?}");
        assert!(
            json.stdout.starts_with(
                "{\"schema\":\"raki.spec-report.v1\",\"command\":\"propose\",\"status\":\"usage_error\""
            ),
            "{fragment} {extra:?}: {json:?}"
        );
        assert!(!json.stdout.contains("\"target\""), "{json:?}");

        // `--record`: no proposal file, and no spec file changes.
        let mut record_extra = extra.to_vec();
        record_extra.push("--record");
        let record = propose(&public, fragment, &record_extra);
        assert_eq!(record.code, 2, "{fragment} {extra:?}: {record:?}");
        assert_eq!(record.stdout, "", "{fragment} {extra:?}: {record:?}");
        assert!(
            record.stderr.contains(message),
            "{fragment} {extra:?}: {record:?}"
        );
        assert_eq!(
            public.proposal_files(),
            Vec::<String>::new(),
            "{fragment} {extra:?}"
        );
        assert_eq!(public.read("spec.reqspec"), public_before);
        assert_eq!(private.read("overlay.reqspec"), overlay_before);
    }

    // The same private fragment, routed: it reaches the overlay only.
    let routed = propose(
        &public,
        "private.frag",
        &["--overlay-spec", OVERLAY_SPEC, "--record"],
    );
    assert_eq!(routed.code, 0, "{routed:?}");
    assert_eq!(routed.line("target: "), "target: overlay");
    assert_eq!(public.read("spec.reqspec"), public_before);
}

// ---------------------------------------------------------------------------
// propose --record, approve, apply for the overlay
// ---------------------------------------------------------------------------

/// `raki propose --record` for `fragment` with the overlay spec; returns
/// the proposal id.
fn record(public: &Repo<'_>, fragment: &str) -> String {
    let run = propose(
        public,
        fragment,
        &["--overlay-spec", OVERLAY_SPEC, "--record"],
    );
    assert_eq!(run.code, 0, "{run:?}");
    run.line("proposal=")
        .trim_start_matches("proposal=")
        .to_owned()
}

fn approve(public: &Repo<'_>, proposal: &str) -> Run {
    public.raki(&["approve", "--proposal", proposal, "--by", AL])
}

fn apply(public: &Repo<'_>, proposal: &str, token: &str) -> Run {
    public.raki(&["apply", "--proposal", proposal, "--token", token])
}

#[test]
fn an_overlay_routed_proposal_is_applied_to_the_overlay_file_only() {
    let ws = Workspace::new("flow");
    let (public, private) = propose_workspace(&ws);
    let public_before = public.read("spec.reqspec");
    let overlay_before = private.read("overlay.reqspec");
    // Issue #195: the overlay path is recorded relative to the repository
    // root of the store, never as an absolute path.
    let overlay_path = OVERLAY_SPEC.to_owned();
    assert!(private.dir.join("overlay.reqspec").is_file());

    let proposal = record(&public, "citing.frag");
    // The record: the target, the overlay path and the versions of both.
    let text = public.read(&format!(".hueraki/store/proposals/{proposal}.proposal"));
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[3].starts_with("spec-version: "), "{text}");
    let tail = &lines[lines.len() - 4..];
    assert_eq!(tail[0], "target: overlay", "{text}");
    assert_eq!(tail[1], format!("overlay-spec: {overlay_path}"), "{text}");
    assert!(tail[2].starts_with("overlay-version: "), "{text}");
    assert!(tail[3].starts_with("overlay-sha256: "), "{text}");

    let approved = approve(&public, &proposal);
    assert_eq!(approved.code, 0, "{approved:?}");
    let token = approved.line("appr-").to_owned();
    let applied = apply(&public, &proposal, &token);
    assert_eq!(applied.code, 0, "{applied:?}");
    assert!(
        applied
            .line("target=overlay ")
            .starts_with(&format!("target=overlay overlay_spec={overlay_path} ")),
        "{applied:?}"
    );

    // The fragment is at the end of the overlay file; the public file has
    // the bytes it had.
    assert_eq!(public.read("spec.reqspec"), public_before);
    assert_eq!(
        private.read("overlay.reqspec"),
        format!("{overlay_before}{}", public.read("citing.frag"))
    );

    // The two files check as one spec, with the new claim.
    let run = public.check(&["--overlay-spec", OVERLAY_SPEC, "--public"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stdout
            .ends_with("ok: module=shop people=1 sources=3 segments=3 claims=2\n"),
        "{run:?}"
    );

    // JSON of `apply` names the target and the overlay versions.
    let second = record(&public, "private.frag");
    let token = approve(&public, &second).line("appr-").to_owned();
    let json = public.raki(&[
        "apply",
        "--proposal",
        &second,
        "--token",
        &token,
        "--format",
        "json",
    ]);
    assert_eq!(json.code, 0, "{json:?}");
    assert!(
        json.stdout.contains("\"status\":\"applied\"")
            && json.stdout.contains("\"target\":\"overlay\"")
            && json
                .stdout
                .contains(&format!("\"overlay_spec\":\"{overlay_path}\""))
            && json.stdout.contains("\"old_overlay_version\":\"")
            && json.stdout.contains("\"new_overlay_version\":\""),
        "{json:?}"
    );
    assert_eq!(public.read("spec.reqspec"), public_before);
    assert!(
        private.read("overlay.reqspec").ends_with(PRIVATE_FRAGMENT),
        "the fragment is appended"
    );
}

/// `claim_apply_refuses_changed_spec` for the overlay: a change of either
/// file after `propose` is exit 2 and leaves both files as they are.
#[test]
fn claim_apply_refuses_changed_spec_for_either_file_of_an_overlay_proposal() {
    for changed in ["spec.reqspec", "overlay.reqspec"] {
        let ws = Workspace::new("changed");
        let (public, private) = propose_workspace(&ws);
        let change = |tag: &str| {
            let repo = if changed == "spec.reqspec" {
                &public
            } else {
                &private
            };
            repo.write(changed, &format!("{}# {tag}\n", repo.read(changed)));
        };
        let both = || (public.read("spec.reqspec"), private.read("overlay.reqspec"));

        // Changed between `approve` and `apply`.
        let proposal = record(&public, "citing.frag");
        let token = approve(&public, &proposal).line("appr-").to_owned();
        change("after approve");
        let before = both();
        let applied = apply(&public, &proposal, &token);
        assert_eq!(applied.code, 2, "{changed}: {applied:?}");
        assert!(
            applied
                .stderr
                .contains("changed since the proposal was checked")
                && applied.stderr.contains(changed),
            "{changed}: {applied:?}"
        );
        assert_eq!(both(), before, "{changed}");

        // Changed between `propose` and `approve`.
        let proposal = record(&public, "citing.frag");
        change("after propose");
        let before = both();
        let approved = approve(&public, &proposal);
        assert_eq!(approved.code, 2, "{changed}: {approved:?}");
        assert_eq!(both(), before, "{changed}");
        assert!(
            !public
                .proposal_files()
                .contains(&format!("{proposal}.approval")),
            "{changed}"
        );
    }
}

#[test]
fn a_proposal_for_the_public_spec_keeps_its_record_and_its_apply() {
    let ws = Workspace::new("public-flow");
    let (public, private) = propose_workspace(&ws);
    let public_before = public.read("spec.reqspec");
    let overlay_before = private.read("overlay.reqspec");

    // Without an overlay spec: the nine lines of ADR-0015 and no other.
    let run = propose(&public, "plain.frag", &["--record"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(!run.stdout.contains("target"), "{run:?}");
    assert!(!run.stdout.contains("overlay"), "{run:?}");
    let proposal = run
        .line("proposal=")
        .trim_start_matches("proposal=")
        .to_owned();
    let text = public.read(&format!(".hueraki/store/proposals/{proposal}.proposal"));
    let keys: Vec<&str> = text
        .lines()
        .map(|line| line.split_once(": ").expect("key").0)
        .collect();
    assert_eq!(
        keys,
        [
            "schema",
            "proposal",
            "spec",
            "spec-version",
            "spec-sha256",
            "fragment-sha256",
            "candidate-sha256",
            "verdict",
            "created"
        ]
    );
    let token = approve(&public, &proposal).line("appr-").to_owned();
    let applied = apply(&public, &proposal, &token);
    assert_eq!(applied.code, 0, "{applied:?}");
    assert!(!applied.stdout.contains("target="), "{applied:?}");
    assert_eq!(
        public.read("spec.reqspec"),
        format!("{public_before}{}", public.read("plain.frag"))
    );
    assert_eq!(private.read("overlay.reqspec"), overlay_before);

    // With an overlay spec, a fragment for the public spec is recorded and
    // applied the same way: the public file is written, the overlay is not.
    public.write("second.frag", &claim("requirement", "blue_badge", "ask"));
    let proposal = record(&public, "second.frag");
    let text = public.read(&format!(".hueraki/store/proposals/{proposal}.proposal"));
    assert!(!text.contains("target: "), "{text}");
    let token = approve(&public, &proposal).line("appr-").to_owned();
    let applied = apply(&public, &proposal, &token);
    assert_eq!(applied.code, 0, "{applied:?}");
    assert!(
        public
            .read("spec.reqspec")
            .ends_with(&public.read("second.frag")),
        "the public spec is written"
    );
    assert_eq!(private.read("overlay.reqspec"), overlay_before);
}
