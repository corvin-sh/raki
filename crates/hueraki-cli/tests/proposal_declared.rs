//! Process tests for issue #235 (self-reversal step 6, batch 3): behaviour of
//! `raki propose --record`, `raki approve` and `raki apply` that ADR-0015,
//! ADR-0017, ADR-0020, ADR-0021, ADR-0022 and ADR-0023 state and that no
//! test showed yet. Every test asserts what the code already does; none of
//! them changes it.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! in a temp directory of its own. Nothing touches the network or the tree
//! of this repository, and no real `git` is started: the two tests that
//! look for a git process put a recording script named `git` first on
//! `PATH`.
//!
//! Same style as `tests/proposal_flow.rs` and `tests/check_declared.rs`:
//! zero external test crates, RAII temp-dir guard.

#![forbid(unsafe_code)]
#![cfg(unix)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const SCHEMA_LINE: &str = "schema: raki.proposal.v1";
const SPEC: &str = "spec.reqspec";
const PROPOSALS: &str = ".hueraki/store/proposals";

/// The base spec of `tests/proposal_flow.rs`: person `alice`, priorities P0
/// and P1, and a P0 claim and a P1 claim that contradict each other.
const BASE_SPEC: &str = include_str!("fixtures/conflict-priority-winner.reqspec");

/// Contradicts nothing.
const CLEAN_FRAGMENT: &str = "\
requirement cart_badge
  owner alice
  priority P1
  source note
{
  subject checkout.cart_badge
  must design_ui.radius == design_ui.Radius.small
}
";

/// Loses to the P0 claim (resolved) and ties with `cta_red_center`, P1
/// against P1 (escalated: an open conflict).
const TYING_FRAGMENT: &str = "\
requirement cta_blue
  owner alice
  priority P1
  source note
{
  subject checkout.primary_cta
  must design_ui.color == design_ui.Color.blue_500
}
";

/// The head of the specs of module `shop`: one person and one priority.
const SHOP_HEAD: &str = "module shop
hosts example.com
person al {
  email = \"al@example.com\"
}
priority P0 = 0
";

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

    /// The value of the `proposal=` line.
    fn proposal(&self) -> String {
        self.line("proposal=")
            .trim_start_matches("proposal=")
            .to_owned()
    }

    /// The first stdout line: the token of an `approve`.
    fn token(&self) -> String {
        let token = self.stdout.lines().next().unwrap_or_default();
        assert!(token.starts_with("appr-"), "{self:?}");
        token.to_owned()
    }
}

/// A temp directory; commands run with it as cwd. Removed on drop.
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
            .map_or(0, |d| d.as_nanos());
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let root = std::env::temp_dir().join(format!("raki-b3-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&root).expect("create temp dir");
        Workspace(root)
    }

    /// A workspace with the base spec and the two fragments.
    fn with_base_spec(tag: &str) -> Self {
        let ws = Self::new(tag);
        ws.write(SPEC, BASE_SPEC);
        ws.write("clean.frag", CLEAN_FRAGMENT);
        ws.write("tying.frag", TYING_FRAGMENT);
        ws
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.path(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        std::fs::write(path, content).expect("write file");
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path(rel)).unwrap_or_else(|err| panic!("read {rel}: {err}"))
    }

    /// Run raki with `args`, the extra environment `env` and `stdin`.
    fn run_full(&self, args: &[&str], env: &[(&str, &str)], stdin: Stdio) -> Run {
        let mut command = Command::new(env!("CARGO_BIN_EXE_raki"));
        command
            .args(args)
            .current_dir(&self.0)
            .env_remove("RAKI_OVERLAY")
            .env_remove("RAKI_OVERLAY_SPEC")
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in env {
            command.env(key, value);
        }
        let output = command.output().expect("run raki");
        Run {
            code: output.status.code().expect("raki exited with a code"),
            stdout: String::from_utf8(output.stdout).expect("stdout is UTF-8"),
            stderr: String::from_utf8(output.stderr).expect("stderr is UTF-8"),
        }
    }

    fn run(&self, args: &[&str]) -> Run {
        self.run_full(args, &[], Stdio::null())
    }

    fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> Run {
        self.run_full(args, env, Stdio::null())
    }

    /// Every file under the workspace with its bytes; a directory is a key
    /// that ends with `/`.
    fn files(&self) -> BTreeMap<String, Vec<u8>> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let rel = path
                    .strip_prefix(root)
                    .expect("under root")
                    .to_string_lossy()
                    .into_owned();
                if path.is_dir() {
                    out.insert(format!("{rel}/"), Vec::new());
                    walk(root, &path, out);
                } else {
                    out.insert(rel, std::fs::read(&path).unwrap_or_default());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.0, &self.0, &mut out);
        out
    }

    /// `propose --record` of `fragment` against `spec.reqspec`: the id.
    fn propose(&self, fragment: &str) -> String {
        let run = self.run(&["propose", SPEC, "--claims", fragment, "--record"]);
        assert!(run.code == 0 || run.code == 1, "{run:?}");
        run.proposal()
    }

    /// `approve --by alice` of `id`: the token.
    fn approve(&self, id: &str) -> String {
        let run = self.run(&["approve", "--proposal", id, "--by", "alice"]);
        assert_eq!(run.code, 0, "{run:?}");
        run.token()
    }

    fn state_file(&self, id: &str, suffix: &str) -> String {
        format!("{PROPOSALS}/{id}.{suffix}")
    }

    /// Put a lock file in the store directory that a running process holds:
    /// this test process, which is not the `raki` under test.
    fn hold_lock(&self) {
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.write(
            ".hueraki/store/store.lock",
            &format!(
                "pid: {}\nstarted: {started}\nholder: raki other-session\n",
                std::process::id()
            ),
        );
    }

    /// A directory `bin` with a script `git` that appends a line to the
    /// file `git-calls` of the workspace and exits 1. Returns a `PATH` that
    /// has the directory first, and the path of `git-calls`.
    fn recording_git(&self) -> (String, PathBuf) {
        let calls = self.path("git-calls");
        let script = format!("#!/bin/sh\necho \"$@\" >> '{}'\nexit 1\n", calls.display());
        self.write("bin/git", &script);
        std::fs::set_permissions(self.path("bin/git"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod git");
        let path = format!(
            "{}:{}",
            self.path("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        (path, calls)
    }
}

/// The version of ADR-0012 section 3, computed here and not by the code
/// under test: FNV-1a 64-bit of the bytes, as 16 lowercase hex digits.
fn version_of(bytes: &[u8]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The keys of the top-level object of the one-line JSON text `json`, in
/// their order. Reads strings and nesting only; that is enough for the
/// output of raki, which escapes every `"` inside a string as `\"`.
fn top_level_keys(json: &str) -> Vec<String> {
    let chars: Vec<char> = json.trim_end().chars().collect();
    assert_eq!(chars.first(), Some(&'{'), "{json}");
    assert_eq!(chars.last(), Some(&'}'), "{json}");
    let mut keys = Vec::new();
    let mut depth = 0_usize;
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '{' | '[' => depth += 1,
            '}' | ']' => depth -= 1,
            '"' => {
                let start = i + 1;
                i += 1;
                while chars[i] != '"' {
                    if chars[i] == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
                if depth == 1 && chars.get(i + 1) == Some(&':') {
                    keys.push(chars[start..i].iter().collect());
                }
            }
            _ => {}
        }
        i += 1;
    }
    assert_eq!(depth, 0, "{json}");
    keys
}

/// The keys of a JSON response of `propose --record`, `approve` or `apply`
/// between `status` and `next`. The frame around them is asserted: for exit
/// 0 and 1 the response (`schema`, `command`, `status`, the keys, `next`,
/// `diagnostics`), for exit 2 the `raki.spec-report.v1` error envelope with
/// the keys and `next` after its six (ADR-0031 section 3).
fn keys_between_status_and_next(run: &Run) -> Vec<String> {
    assert_eq!(run.stdout.lines().count(), 1, "{run:?}");
    let keys = top_level_keys(&run.stdout);
    assert!(keys.len() >= 5, "{run:?}");
    assert_eq!(keys[..3], ["schema", "command", "status"], "{run:?}");
    if run.code == 2 {
        assert!(
            run.stdout
                .starts_with("{\"schema\":\"raki.spec-report.v1\",\"command\":\""),
            "{run:?}"
        );
        assert!(
            run.stdout
                .contains(",\"summary\":{},\"items\":[],\"diagnostics\":[{\"kind\":\""),
            "{run:?}"
        );
        assert_eq!(keys[3..6], ["summary", "items", "diagnostics"], "{run:?}");
        assert_eq!(keys[keys.len() - 1], "next", "{run:?}");
        return keys[6..keys.len() - 1].to_vec();
    }
    assert!(
        run.stdout
            .starts_with("{\"schema\":\"raki.proposal.v1\",\"command\":\""),
        "{run:?}"
    );
    assert_eq!(keys[keys.len() - 2..], ["next", "diagnostics"], "{run:?}");
    keys[3..keys.len() - 2].to_vec()
}

fn with_json<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut all = args.to_vec();
    all.extend(["--format", "json"]);
    all
}

/// A claim of module `shop` named `name` that cites `source`.
fn shop_claim(name: &str, source: &str) -> String {
    format!(
        "requirement {name}\n  owner al\n  priority P0\n  source {source}\n{{\n  subject checkout.{name}\n  must design_ui.{name} == red\n}}\n"
    )
}

/// A spec of module `shop` with one public `url(...)` source `ask` and the
/// claim `red_cta` that cites it.
fn shop_spec() -> String {
    format!(
        "{SHOP_HEAD}source ask = url(\"https://example.com/issues/7\")\n{}",
        shop_claim("red_cta", "ask")
    )
}

// ---------------------------------------------------------------------------
// ADR-0015 section 2: a token is never part of a path
// ---------------------------------------------------------------------------

/// `claim_proposal_id_checked_before_any_path_is_built`, the token part: a
/// `--token` value that is a path (to a file that exists, to the approval
/// record, out of the store) is compared with the recorded digest and with
/// nothing else. Each such value is the refusal `wrong_token`, exit 2, of
/// any other wrong token, and no file is created, changed or removed.
#[test]
fn a_token_that_is_a_path_is_a_wrong_token_and_touches_no_file() {
    let ws = Workspace::with_base_spec("token-path");
    let id = ws.propose("clean.frag");
    let token = ws.approve(&id);
    ws.write("outside/secret", &token);
    let approval = ws.state_file(&id, "approval");
    let absolute = ws.path("outside/secret").display().to_string();
    let candidates = [
        "outside/secret".to_owned(),
        "../outside/secret".to_owned(),
        absolute,
        approval.clone(),
        format!("../proposals/{id}"),
        format!("{token}/../{token}"),
        "..".to_owned(),
        SPEC.to_owned(),
    ];
    let before = ws.files();
    for candidate in &candidates {
        let args = ["apply", "--proposal", &id, "--token", candidate];
        let text = ws.run(&args);
        assert_eq!(text.code, 2, "{candidate}: {text:?}");
        assert_eq!(text.stdout, "", "{candidate}: {text:?}");
        assert!(
            text.stderr.contains("is not the approval token"),
            "{candidate}: {text:?}"
        );
        let json = ws.run(&with_json(&args));
        assert_eq!(json.code, 2, "{candidate}: {json:?}");
        assert!(
            json.stdout.contains("\"status\":\"not_permitted\""),
            "{candidate}: {json:?}"
        );
        assert_eq!(ws.files(), before, "{candidate}: a file changed");
    }
    // The token itself still applies: the refused calls consumed nothing.
    let applied = ws.run(&["apply", "--proposal", &id, "--token", &token]);
    assert_eq!(applied.code, 0, "{applied:?}");
}

// ---------------------------------------------------------------------------
// ADR-0015 section 3: the four state files
// ---------------------------------------------------------------------------

/// `claim_proposal_state_files` and the record part of
/// `claim_applied_spec_is_the_checked_candidate_text`: after one whole run
/// the store holds `<id>.proposal`, `<id>.fragment`, `<id>.approval` and
/// `<id>.applied` under `proposals/` and nothing else; the three records
/// start with the line `schema: raki.proposal.v1`, the fragment file is
/// the bytes of the fragment, and the applied record holds the version of
/// the spec before and after the write.
#[test]
fn a_whole_run_leaves_four_state_files_and_three_of_them_start_with_the_schema_line() {
    let ws = Workspace::with_base_spec("state-files");
    let id = ws.propose("clean.frag");
    let token = ws.approve(&id);
    let applied = ws.run(&["apply", "--proposal", &id, "--token", &token]);
    assert_eq!(applied.code, 0, "{applied:?}");

    let mut names: Vec<String> = std::fs::read_dir(ws.path(PROPOSALS))
        .expect("proposals directory")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("name")
        })
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            format!("{id}.applied"),
            format!("{id}.approval"),
            format!("{id}.fragment"),
            format!("{id}.proposal"),
        ]
    );
    let mut store: Vec<String> = std::fs::read_dir(ws.path(".hueraki/store"))
        .expect("store directory")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("name")
        })
        .collect();
    store.sort();
    assert_eq!(store, ["proposals"], "the store holds proposal state only");

    for suffix in ["proposal", "approval", "applied"] {
        let text = ws.read(&ws.state_file(&id, suffix));
        assert_eq!(text.lines().next(), Some(SCHEMA_LINE), "{suffix}: {text}");
        assert_eq!(
            text.lines().nth(1),
            Some(format!("proposal: {id}").as_str()),
            "{suffix}: {text}"
        );
    }
    assert_eq!(ws.read(&ws.state_file(&id, "fragment")), CLEAN_FRAGMENT);

    let written = format!("{BASE_SPEC}{CLEAN_FRAGMENT}");
    assert_eq!(ws.read(SPEC), written);
    let record = ws.read(&ws.state_file(&id, "applied"));
    let old = format!("old-spec-version: {}", version_of(BASE_SPEC.as_bytes()));
    let new = format!("new-spec-version: {}", version_of(written.as_bytes()));
    assert!(record.lines().any(|line| line == old), "{record}");
    assert!(record.lines().any(|line| line == new), "{record}");
}

// ---------------------------------------------------------------------------
// ADR-0015 section 5: resolutions and the channel
// ---------------------------------------------------------------------------

/// `claim_approve_resolutions_are_a_record_only`: `--resolve` is stored in
/// the approval record and changes nothing that is written. The applied
/// spec is the spec followed by the fragment as it was checked, and
/// `raki conflicts` on that spec still reports the conflict the approver
/// resolved.
#[test]
fn a_conflict_resolved_at_approve_is_still_reported_on_the_applied_spec() {
    let ws = Workspace::with_base_spec("resolution-record");
    let id = ws.propose("tying.frag");
    let record = ws.read(&ws.state_file(&id, "proposal"));
    let open: Vec<&str> = record
        .lines()
        .filter_map(|line| line.strip_prefix("conflict: "))
        .filter(|line| line.contains(" escalate "))
        .filter_map(|line| line.split(' ').next())
        .collect();
    assert_eq!(open.len(), 1, "{record}");
    let open = open[0];

    let winner = format!("{open}=claim_cta_blue");
    let approved = ws.run(&[
        "approve",
        "--proposal",
        &id,
        "--by",
        "alice",
        "--resolve",
        &winner,
    ]);
    assert_eq!(approved.code, 0, "{approved:?}");
    let approval = ws.read(&ws.state_file(&id, "approval"));
    assert!(approval.contains("approved-by: alice\n"), "{approval}");
    assert!(
        approval.contains(&format!("resolution: {open} claim_cta_blue\n")),
        "{approval}"
    );

    let applied = ws.run(&["apply", "--proposal", &id, "--token", &approved.token()]);
    assert_eq!(applied.code, 0, "{applied:?}");
    assert_eq!(ws.read(SPEC), format!("{BASE_SPEC}{TYING_FRAGMENT}"));

    let conflicts = ws.run(&["conflicts", SPEC]);
    assert_eq!(conflicts.code, 1, "{conflicts:?}");
    let line = conflicts.line(&format!("conflict={open} "));
    assert!(
        line.contains("claim_cta_blue::") && line.contains("claim_cta_red_center::"),
        "{conflicts:?}"
    );
}

/// `claim_approve_records_channel_and_prints_token`: the channel of the
/// approval record is `tty` when the standard input of `approve` is a
/// terminal and `pipe` when it is not. The terminal is the master side of a
/// new pseudo-terminal (`/dev/ptmx`); the test fails where that device
/// cannot be opened, so the `tty` half never passes without running.
#[test]
fn approve_records_via_tty_for_a_terminal_and_via_pipe_otherwise() {
    let ws = Workspace::with_base_spec("channel");

    let id = ws.propose("clean.frag");
    let run = ws.run(&["approve", "--proposal", &id, "--by", "alice"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(run.stdout.lines().next().is_some_and(|l| l == run.token()));
    assert!(run.line("proposal=").ends_with(" via=pipe"), "{run:?}");
    let approval = ws.read(&ws.state_file(&id, "approval"));
    assert!(approval.contains("\nvia: pipe\n"), "{approval}");

    let terminal = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/ptmx")
        .expect("open /dev/ptmx: the via=tty half needs a pseudo-terminal");
    let id = ws.propose("clean.frag");
    let run = ws.run_full(
        &["approve", "--proposal", &id, "--by", "alice"],
        &[],
        Stdio::from(terminal),
    );
    assert_eq!(run.code, 0, "{run:?}");
    assert!(run.line("proposal=").ends_with(" via=tty"), "{run:?}");
    let approval = ws.read(&ws.state_file(&id, "approval"));
    assert!(approval.contains("\nvia: tty\n"), "{approval}");
}

// ---------------------------------------------------------------------------
// ADR-0015 section 6: the applied record comes after the rename
// ---------------------------------------------------------------------------

/// `claim_applied_spec_is_the_checked_candidate_text`, the order: the
/// applied record is written after the spec is renamed into place. With a
/// `proposals/` directory that takes no new file, `apply` still writes the
/// spec, byte for byte the candidate text, then fails on the record: exit
/// 2, status `io_error`, an empty `next`, and no applied record.
#[test]
fn the_applied_record_is_written_after_the_spec_is_renamed() {
    let ws = Workspace::with_base_spec("record-after-rename");
    let id = ws.propose("clean.frag");
    let token = ws.approve(&id);
    let proposals = ws.path(PROPOSALS);
    let set_mode = |mode: u32| {
        std::fs::set_permissions(&proposals, std::fs::Permissions::from_mode(mode)).expect("chmod");
    };
    set_mode(0o555);
    let probe = std::fs::write(proposals.join("probe"), b"");
    if probe.is_ok() {
        let _ = std::fs::remove_file(proposals.join("probe"));
        set_mode(0o755);
    }
    // A user that ignores directory permissions (root) cannot make the write
    // of the record fail here: fail rather than pass without running.
    assert!(
        probe.is_err(),
        "proposals/ accepted a file at mode 0555; run this test as a non-root user"
    );
    let run = ws.run(&with_json(&["apply", "--proposal", &id, "--token", &token]));
    set_mode(0o755);
    assert_eq!(run.code, 2, "{run:?}");
    assert!(run.stdout.contains("\"status\":\"io_error\""), "{run:?}");
    assert!(run.stdout.contains("\"next\":[]"), "{run:?}");
    assert!(run.stderr.contains("was written, but"), "{run:?}");
    assert_eq!(ws.read(SPEC), format!("{BASE_SPEC}{CLEAN_FRAGMENT}"));
    assert!(!ws.path(&ws.state_file(&id, "applied")).exists());
    assert!(!ws.path(".hueraki/store/store.lock").exists());
}

// ---------------------------------------------------------------------------
// ADR-0015 section 7: the keys of each response
// ---------------------------------------------------------------------------

/// `claim_proposal_json_keys_per_response`: the keys between `status` and
/// `next` of a stored `propose` (verdict `ok` and verdict `conflicts`), of
/// an `apply` that wrote the spec, and of refusals and errors, which carry
/// `proposal` alone. The keys of `approve` are asserted as the code prints
/// them: the seven of ADR-0015 with `attested` and `attested_detail` of
/// ADR-0022 before `token`.
#[test]
fn each_response_has_its_keys_between_status_and_next() {
    let ws = Workspace::with_base_spec("json-keys");
    let propose_keys = [
        "proposal",
        "verdict",
        "spec",
        "spec_hash",
        "summary",
        "items",
    ];
    let only_proposal = ["proposal"];

    // propose --record: ok, conflicts, and a failure.
    let ok = ws.run(&with_json(&[
        "propose",
        SPEC,
        "--claims",
        "clean.frag",
        "--record",
    ]));
    assert_eq!(ok.code, 0, "{ok:?}");
    assert!(ok.stdout.contains("\"status\":\"ok\""), "{ok:?}");
    assert_eq!(keys_between_status_and_next(&ok), propose_keys);
    let conflicts = ws.run(&with_json(&[
        "propose",
        SPEC,
        "--claims",
        "tying.frag",
        "--record",
    ]));
    assert_eq!(conflicts.code, 1, "{conflicts:?}");
    assert!(
        conflicts.stdout.contains("\"status\":\"conflicts\""),
        "{conflicts:?}"
    );
    assert_eq!(keys_between_status_and_next(&conflicts), propose_keys);
    let unreadable = ws.run(&with_json(&[
        "propose",
        SPEC,
        "--claims",
        "missing.frag",
        "--record",
    ]));
    assert_eq!(unreadable.code, 2, "{unreadable:?}");
    assert_eq!(keys_between_status_and_next(&unreadable), only_proposal);

    // Errors and refusals of approve and apply before the approval.
    let id = ws.propose("clean.frag");
    let other = ws.propose("clean.frag");
    const UNKNOWN: &str = "prop-0123456789abcdef0123456789abcdef";
    let early: [(&[&str], i32, &str); 5] = [
        (&["approve", "--proposal", &id], 2, "usage_error"),
        (
            &["approve", "--proposal", UNKNOWN, "--by", "alice"],
            2,
            "missing_input",
        ),
        (
            &["apply", "--proposal", UNKNOWN, "--token", "t"],
            2,
            "missing_input",
        ),
        (
            &["apply", "--proposal", &id, "--token", "t"],
            2,
            "not_permitted",
        ),
        (
            &["apply", "--proposal", "nope", "--token", "t"],
            2,
            "usage_error",
        ),
    ];
    for (args, code, status) in early {
        let run = ws.run(&with_json(args));
        assert_eq!(run.code, code, "{args:?}: {run:?}");
        assert!(
            run.stdout.contains(&format!("\"status\":\"{status}\"")),
            "{args:?}: {run:?}"
        );
        assert_eq!(
            keys_between_status_and_next(&run),
            only_proposal,
            "{args:?}"
        );
    }

    // approve, as the code prints it.
    let approved = ws.run(&with_json(&["approve", "--proposal", &id, "--by", "alice"]));
    assert_eq!(approved.code, 0, "{approved:?}");
    assert_eq!(
        keys_between_status_and_next(&approved),
        [
            "proposal",
            "approved_by",
            "approved_on",
            "via",
            "spec_hash",
            "resolutions",
            "verified",
            "verified_detail",
            "token",
        ]
    );
    let token = approved
        .stdout
        .split("\"token\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("token")
        .to_owned();
    let other_token = ws.approve(&other);

    // Refusals after the approval, a held lock, then the apply.
    let wrong = format!("appr-{}", "0".repeat(64));
    let late: [(&[&str], i32, &str); 2] = [
        (
            &["approve", "--proposal", &id, "--by", "alice"],
            2,
            "not_permitted",
        ),
        (
            &["apply", "--proposal", &id, "--token", &wrong],
            2,
            "not_permitted",
        ),
    ];
    for (args, code, status) in late {
        let run = ws.run(&with_json(args));
        assert_eq!(run.code, code, "{args:?}: {run:?}");
        assert!(
            run.stdout.contains(&format!("\"status\":\"{status}\"")),
            "{args:?}: {run:?}"
        );
        assert_eq!(
            keys_between_status_and_next(&run),
            only_proposal,
            "{args:?}"
        );
    }
    ws.hold_lock();
    let locked = ws.run(&with_json(&["apply", "--proposal", &id, "--token", &token]));
    assert_eq!(locked.code, 2, "{locked:?}");
    assert_eq!(keys_between_status_and_next(&locked), only_proposal);
    std::fs::remove_file(ws.path(".hueraki/store/store.lock")).expect("release");

    let applied = ws.run(&with_json(&["apply", "--proposal", &id, "--token", &token]));
    assert_eq!(applied.code, 0, "{applied:?}");
    assert_eq!(
        keys_between_status_and_next(&applied),
        ["proposal", "spec", "old_spec_hash", "new_spec_hash"]
    );
    let again: [(&[&str], i32, &str); 3] = [
        (
            &["apply", "--proposal", &id, "--token", &token],
            2,
            "not_permitted",
        ),
        (
            &["approve", "--proposal", &id, "--by", "alice"],
            2,
            "not_permitted",
        ),
        (
            &["apply", "--proposal", &other, "--token", &other_token],
            2,
            "hash_mismatch",
        ),
    ];
    for (args, code, status) in again {
        let run = ws.run(&with_json(args));
        assert_eq!(run.code, code, "{args:?}: {run:?}");
        assert!(
            run.stdout.contains(&format!("\"status\":\"{status}\"")),
            "{args:?}: {run:?}"
        );
        assert_eq!(
            keys_between_status_and_next(&run),
            only_proposal,
            "{args:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// ADR-0017 section 7: an overlay text that cannot be read
// ---------------------------------------------------------------------------

/// `claim_unreadable_overlay_text_refuses_the_fragment`: with an overlay
/// directory that holds a text raki cannot read (here `snap/x.txt` and
/// `refetch/x.txt` are directories), `propose` refuses the fragment: status
/// `refused`, exit 2, nothing on stdout in text mode, and `--record` stores
/// no proposal. The same fragment against the same spec with an overlay
/// directory that holds no text is checked as without one.
#[test]
fn an_overlay_text_that_cannot_be_read_refuses_the_fragment() {
    let ws = Workspace::with_base_spec("overlay-unreadable");
    let args = ["propose", SPEC, "--claims", "clean.frag"];
    let plain = ws.run(&args);
    assert_eq!(plain.code, 0, "{plain:?}");

    std::fs::create_dir_all(ws.path("empty-overlay/snap")).expect("mkdir");
    let empty = ws.run_env(&args, &[("RAKI_OVERLAY", "empty-overlay")]);
    assert_eq!(
        (empty.code, &empty.stdout, &empty.stderr),
        (plain.code, &plain.stdout, &plain.stderr)
    );

    for dir in ["snap", "refetch"] {
        let overlay = format!("overlay-{dir}");
        std::fs::create_dir_all(ws.path(&format!("{overlay}/{dir}/x.txt"))).expect("mkdir");
        let env = [("RAKI_OVERLAY", overlay.as_str())];
        let before = ws.files();

        let text = ws.run_env(&args, &env);
        assert_eq!(text.code, 2, "{dir}: {text:?}");
        assert_eq!(text.stdout, "", "{dir}: {text:?}");
        assert!(
            text.stderr
                .starts_with("raki propose: the overlay cannot be checked: cannot read "),
            "{dir}: {text:?}"
        );
        let json = ws.run_env(&with_json(&args), &env);
        assert_eq!(json.code, 2, "{dir}: {json:?}");
        assert!(
            json.stdout.contains("\"status\":\"refused\""),
            "{dir}: {json:?}"
        );

        let mut record = args.to_vec();
        record.push("--record");
        let stored = ws.run_env(&record, &env);
        assert_eq!(stored.code, 2, "{dir}: {stored:?}");
        assert_eq!(stored.stdout, "", "{dir}: {stored:?}");
        let stored = ws.run_env(&with_json(&record), &env);
        assert_eq!(stored.code, 2, "{dir}: {stored:?}");
        assert!(
            stored.stdout.contains("\"status\":\"refused\"")
                && stored.stdout.contains("\"proposal\":null"),
            "{dir}: {stored:?}"
        );
        assert_eq!(ws.files(), before, "{dir}: something was written");
        assert!(!ws.path(".hueraki").exists(), "{dir}: a store was created");
    }
}

// ---------------------------------------------------------------------------
// ADR-0020 sections 7 and 8: `--into`, the target, and the overlay of a
// proposal for the public spec
// ---------------------------------------------------------------------------

/// A workspace with the `shop` spec, an overlay spec that declares one
/// private source, and `plain.frag`, a claim that cites the public source.
fn shop_workspace(tag: &str) -> Workspace {
    let ws = Workspace::new(tag);
    ws.write(SPEC, &shop_spec());
    ws.write(
        "overlay.reqspec",
        "extends \"shop\"\nsource op_note = url(\"https://example.com/private/9\") visibility private\n",
    );
    ws.write("plain.frag", &shop_claim("green_badge", "ask"));
    ws
}

/// `claim_into_flag_errors_store_nothing`: `--into` given twice, without a
/// value or with a value that is neither `public` nor `overlay` is exit 2,
/// with `--record` too, in text and in JSON; no proposal is stored, no
/// store directory is made and no file of the workspace changes.
#[test]
fn a_bad_into_flag_stores_nothing_and_changes_no_file() {
    let ws = shop_workspace("into-errors");
    let before = ws.files();
    let cases: [&[&str]; 3] = [
        &["--into", "public", "--into", "overlay"],
        &["--into"],
        &["--into", "both"],
    ];
    for extra in cases {
        for record in [false, true] {
            let mut args = vec!["propose", SPEC, "--claims", "plain.frag"];
            if record {
                args.push("--record");
            }
            args.extend_from_slice(extra);
            let text = ws.run(&args);
            assert_eq!(text.code, 2, "{args:?}: {text:?}");
            assert_eq!(text.stdout, "", "{args:?}: {text:?}");
            // `--format json` goes first: a valueless `--into` is last.
            let mut json_args = vec!["propose", "--format", "json"];
            json_args.extend_from_slice(&args[1..]);
            let json = ws.run(&json_args);
            assert_eq!(json.code, 2, "{json_args:?}: {json:?}");
            assert!(
                json.stdout.contains("\"status\":\"usage_error\""),
                "{json_args:?}: {json:?}"
            );
            assert!(!json.stdout.contains("prop-"), "{json_args:?}: {json:?}");
            assert_eq!(ws.files(), before, "{args:?}: something was written");
        }
    }
    assert!(!ws.path(".hueraki").exists());
}

/// `claim_propose_report_names_the_target`: with `--into` or an overlay
/// spec the JSON report carries `target` inside `summary` and not as a
/// top-level key; without both no `target` is printed at all.
#[test]
fn the_target_of_a_fragment_is_a_key_of_the_json_summary() {
    let ws = shop_workspace("summary-target");
    let base = [
        "propose",
        SPEC,
        "--claims",
        "plain.frag",
        "--format",
        "json",
    ];
    let summary_of = |run: &Run| -> String {
        let start = run.stdout.find("\"summary\":{").expect("summary");
        let rest = &run.stdout[start..];
        let end = rest.find("},\"items\":").expect("end of summary");
        rest[..=end].to_owned()
    };

    let mut into = base.to_vec();
    into.extend(["--into", "public"]);
    let mut layered = base.to_vec();
    layered.extend(["--overlay-spec", "overlay.reqspec"]);
    let mut routed = layered.clone();
    routed.extend(["--into", "overlay"]);
    for (args, target) in [(into, "public"), (layered, "public"), (routed, "overlay")] {
        let run = ws.run(&args);
        assert_eq!(run.code, 0, "{args:?}: {run:?}");
        assert!(
            summary_of(&run).contains(&format!("\"target\":\"{target}\"")),
            "{args:?}: {run:?}"
        );
        assert!(
            !top_level_keys(&run.stdout).contains(&"target".to_owned()),
            "{args:?}: {run:?}"
        );
    }

    let plain = ws.run(&base);
    assert_eq!(plain.code, 0, "{plain:?}");
    assert!(!plain.stdout.contains("target"), "{plain:?}");
}

/// `claim_public_proposal_does_not_guard_the_overlay`: a proposal for the
/// public spec that was checked with an overlay spec has the nine record
/// lines of a proposal without one, and the overlay file is not guarded: it
/// may change after `propose` and after `approve`, and `apply` still writes
/// the public file and leaves the overlay file as it then is.
#[test]
fn a_proposal_for_the_public_spec_is_applied_after_the_overlay_file_changed() {
    let ws = shop_workspace("overlay-not-guarded");
    let public = ws.read(SPEC);
    let recorded = ws.run(&[
        "propose",
        SPEC,
        "--claims",
        "plain.frag",
        "--overlay-spec",
        "overlay.reqspec",
        "--record",
    ]);
    assert_eq!(recorded.code, 0, "{recorded:?}");
    assert_eq!(recorded.line("target: "), "target: public");
    let id = recorded.proposal();
    let record = ws.read(&ws.state_file(&id, "proposal"));
    let keys: Vec<&str> = record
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

    let change = |tag: &str| {
        let text = format!("{}# {tag}\n", ws.read("overlay.reqspec"));
        ws.write("overlay.reqspec", &text);
        text
    };
    change("after propose");
    let approved = ws.run(&["approve", "--proposal", &id, "--by", "al"]);
    assert_eq!(approved.code, 0, "{approved:?}");
    let overlay = change("after approve");
    let applied = ws.run(&["apply", "--proposal", &id, "--token", &approved.token()]);
    assert_eq!(applied.code, 0, "{applied:?}");
    assert!(!applied.stdout.contains("target="), "{applied:?}");
    assert_eq!(
        ws.read(SPEC),
        format!("{public}{}", ws.read("plain.frag")),
        "the public spec is the spec followed by the fragment"
    );
    assert_eq!(ws.read("overlay.reqspec"), overlay);
}

// ---------------------------------------------------------------------------
// ADR-0021 section 4: `apply` of a rewrite proposal
// ---------------------------------------------------------------------------

/// `claim_apply_of_rewrite_keeps_every_gate`: a proposal whose record ends
/// with `rewrite: source-lines` (here from `raki source repin`) goes through
/// the gates of any other proposal. `apply` is refused while it is pending
/// (77), with a wrong token (77), under a held `store.lock` (75) and for a
/// changed spec (76), each time with every file unchanged; then it writes
/// the spec once, with only the pin replaced and no other file left next to
/// it, and a second `apply` is exit 2.
#[test]
fn apply_of_a_rewrite_proposal_passes_the_gates_of_every_proposal() {
    let ws = Workspace::new("rewrite-gates");
    ws.write("docs/p.md", "one\ntwo\nthree\n");
    let spec = "module m\nperson al {\n  email = \"al@example.com\"\n}\npriority P0 = 0\n\
         source pol = markdown(\"docs/p.md\") lines 2..3 hash \"0000000000000000\"\n\
         requirement keep\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n"
        .to_owned();
    ws.write(SPEC, &spec);
    let stored = ws.run(&["source", "repin", "pol", "--spec", SPEC]);
    assert_eq!(stored.code, 0, "{stored:?}");
    let id = stored.proposal();
    let record = ws.read(&ws.state_file(&id, "proposal"));
    assert!(record.ends_with("rewrite: source-lines\n"), "{record}");
    let edits = ws.read(&ws.state_file(&id, "fragment"));
    let pin = edits
        .trim_end()
        .strip_prefix("hash pol ")
        .unwrap_or_else(|| panic!("the edits file: {edits}"))
        .to_owned();
    assert_eq!(ws.read(SPEC), spec, "repin wrote the spec");

    let wrong = format!("appr-{}", "0".repeat(64));
    let refused = |token: &str, code: i32, what: &str| {
        let before = ws.files();
        let run = ws.run(&["apply", "--proposal", &id, "--token", token]);
        assert_eq!(run.code, code, "{what}: {run:?}");
        assert_eq!(run.stdout, "", "{what}: {run:?}");
        assert_eq!(ws.files(), before, "{what}: something was written");
    };
    refused(&wrong, 2, "pending");
    let approved = ws.run(&["approve", "--proposal", &id, "--by", "al"]);
    assert_eq!(approved.code, 0, "{approved:?}");
    let token = approved.token();
    refused(&wrong, 2, "wrong token");
    ws.hold_lock();
    refused(&token, 2, "held lock");
    std::fs::remove_file(ws.path(".hueraki/store/store.lock")).expect("release");
    ws.write(SPEC, &format!("{spec}# a note\n"));
    refused(&token, 2, "changed spec");
    ws.write(SPEC, &spec);

    let mut names_before: Vec<String> = ws.files().into_keys().collect();
    let applied = ws.run(&["apply", "--proposal", &id, "--token", &token]);
    assert_eq!(applied.code, 0, "{applied:?}");
    assert_eq!(
        ws.read(SPEC),
        spec.replace("hash \"0000000000000000\"", &format!("hash \"{pin}\"")),
        "only the pin is replaced"
    );
    names_before.push(ws.state_file(&id, "applied"));
    names_before.sort();
    let names_after: Vec<String> = ws.files().into_keys().collect();
    assert_eq!(
        names_after, names_before,
        "one new file: the applied record"
    );
    refused(&token, 2, "second apply");
}

// ---------------------------------------------------------------------------
// ADR-0022 sections 4 and 6: no signature check, no rewrite of a record
// ---------------------------------------------------------------------------

/// `claim_approve_prints_attested_no` (`approve` checks no signature) and
/// `claim_cite_successors_without_record_writes_nothing` (`propose` starts
/// no git process): with a recording `git` first on `PATH`, `approve` and
/// the two forms of `propose --cite-successors` start it not once, and
/// `approve` prints `attested: no`. The same `PATH` under
/// `raki check --require-approved` does start it, so the recording works.
#[test]
fn approve_and_cite_successors_start_no_git_process() {
    let ws = Workspace::new("no-git");
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    let spec = format!(
        "{SHOP_HEAD}signers \"keys/allowed_signers\"\n\
         source old_ask = url(\"https://example.com/old_ask\") quote_hash \"sha256:{a}\"\n\
         source new_ask = url(\"https://example.com/new_ask\") quote_hash \"sha256:{b}\" supersedes \"sha256:{a}\"\n{}",
        shop_claim("red_cta", "old_ask")
    );
    ws.write(SPEC, &spec);
    let (path, calls) = ws.recording_git();
    let env = [("PATH", path.as_str())];

    let offer = ws.run_env(&["propose", SPEC, "--cite-successors"], &env);
    assert_eq!(offer.code, 0, "{offer:?}");
    assert_eq!(offer.stdout, "claim red_cta: source old_ask -> new_ask\n");
    let recorded = ws.run_env(&["propose", SPEC, "--cite-successors", "--record"], &env);
    assert_eq!(recorded.code, 0, "{recorded:?}");
    let id = recorded.proposal();

    for format in ["text", "json"] {
        let id = if format == "text" {
            id.clone()
        } else {
            ws.run_env(&["propose", SPEC, "--cite-successors", "--record"], &env)
                .proposal()
        };
        let approved = ws.run_env(
            &[
                "approve",
                "--proposal",
                &id,
                "--by",
                "al",
                "--format",
                format,
            ],
            &env,
        );
        assert_eq!(approved.code, 0, "{approved:?}");
        if format == "text" {
            assert!(
                approved.line("verified: ").starts_with("verified: no -- "),
                "{approved:?}"
            );
        } else {
            assert!(
                approved.stdout.contains("\"verified\":false,"),
                "{approved:?}"
            );
        }
    }
    assert!(
        !calls.exists(),
        "a git process was started: {}",
        std::fs::read_to_string(&calls).unwrap_or_default()
    );

    // The control: a command that asks git does reach the recording script.
    let check = ws.run_env(
        &["check", SPEC, "--require-approved", "--trust-rev", "HEAD"],
        &env,
    );
    assert_ne!(check.code, 0, "{check:?}");
    assert!(
        calls.exists(),
        "the recording git was not started: {check:?}"
    );
}

/// `claim_no_command_rewrites_an_approval_record`: an approval record that
/// holds an email address (an undeclared `--by`) is accepted by `apply`,
/// and its bytes are the same after a second `approve`, after `apply`,
/// after a second `apply`, after a later `propose --record` and after
/// `raki check`.
#[test]
fn an_approval_record_with_an_email_is_applied_and_never_rewritten() {
    let ws = Workspace::with_base_spec("record-kept");
    let id = ws.propose("clean.frag");
    let approved = ws.run(&["approve", "--proposal", &id, "--by", "ghost@example.com"]);
    assert_eq!(approved.code, 0, "{approved:?}");
    assert!(approved.stderr.starts_with("warning: "), "{approved:?}");
    let token = approved.token();
    let file = ws.state_file(&id, "approval");
    let record = ws.read(&file);
    assert!(
        record.contains("\napproved-by: ghost@example.com\n"),
        "{record}"
    );
    let unchanged = |step: &str| assert_eq!(ws.read(&file), record, "after {step}");

    let again = ws.run(&["approve", "--proposal", &id, "--by", "alice"]);
    assert_eq!(again.code, 2, "{again:?}");
    unchanged("a second approve");
    let applied = ws.run(&["apply", "--proposal", &id, "--token", &token]);
    assert_eq!(applied.code, 0, "{applied:?}");
    assert_eq!(ws.read(SPEC), format!("{BASE_SPEC}{CLEAN_FRAGMENT}"));
    unchanged("apply");
    let again = ws.run(&["apply", "--proposal", &id, "--token", &token]);
    assert_eq!(again.code, 2, "{again:?}");
    unchanged("a second apply");
    let again = ws.run(&["approve", "--proposal", &id, "--by", "alice"]);
    assert_eq!(again.code, 2, "{again:?}");
    unchanged("an approve of the applied proposal");
    ws.propose("tying.frag");
    unchanged("a later propose --record");
    let check = ws.run(&["check", SPEC]);
    assert_eq!(check.code, 0, "{check:?}");
    unchanged("raki check");
}

// ---------------------------------------------------------------------------
// ADR-0023 section 7: a citation candidate that does not parse
// ---------------------------------------------------------------------------

/// `claim_cite_successors_refusals`, the exit 2 part: when the successor
/// of a source that the public spec cites is declared in the overlay spec,
/// the public file with the edit would cite an alias it does not declare.
/// That candidate does not parse: exit 2, empty stdout, with and without
/// `--record`, and nothing is stored or changed.
#[test]
fn a_citation_candidate_that_does_not_parse_is_exit_65_and_stores_nothing() {
    let ws = Workspace::new("cite-65");
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    ws.write(
        SPEC,
        &format!(
            "{SHOP_HEAD}source old_ask = url(\"https://example.com/old_ask\") quote_hash \"sha256:{a}\"\n{}",
            shop_claim("red_cta", "old_ask")
        ),
    );
    ws.write(
        "overlay.reqspec",
        &format!(
            "extends \"shop\"\nsource new_ask = url(\"https://example.com/new_ask\") quote_hash \"sha256:{b}\" supersedes \"sha256:{a}\"\n"
        ),
    );
    let before = ws.files();
    let base = [
        "propose",
        SPEC,
        "--cite-successors",
        "--overlay-spec",
        "overlay.reqspec",
    ];
    let mut record = base.to_vec();
    record.push("--record");
    let mut into = record.clone();
    into.extend(["--into", "public"]);
    for args in [base.to_vec(), record, into] {
        let run = ws.run(&args);
        assert_eq!(run.code, 2, "{args:?}: {run:?}");
        assert_eq!(run.stdout, "", "{args:?}: {run:?}");
        assert!(
            run.stderr.contains("does not parse as a ReqSpec")
                && run.stderr.ends_with("nothing was stored\n"),
            "{args:?}: {run:?}"
        );
        assert_eq!(ws.files(), before, "{args:?}: something was written");
    }
    assert!(!ws.path(".hueraki").exists());
}
