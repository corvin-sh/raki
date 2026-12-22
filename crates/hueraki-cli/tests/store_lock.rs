//! Process tests for the store write lock, the store and spec versions and
//! `--expect-hash` (issue #121, ADR-0012).
//!
//! Every test drives the compiled binary (`env!("CARGO_BIN_EXE_raki")`). The
//! eight commands that save the spec store are run through their nine save
//! sites (`lineage attach --remove` has two): each is refused while the lock is held,
//! recovers a stale lock, leaves no lock file on any way out, and honours
//! `--expect-hash`. The `supersede` side of ADR-0012 is tested inline in
//! `crates/hueraki-cli/src/main.rs`, the lock and the version themselves in
//! `crates/hueraki-spec/src/lib.rs`.
//!
//! Same style as the sibling process tests: no external crates.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("raki-lock-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&path).expect("temp dir create");
        TempDirGuard(path)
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

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir for write_file");
    }
    std::fs::write(&path, content).expect("write_file");
}

#[derive(Debug, Clone, PartialEq)]
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_in(cwd: &Path, args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("spawn raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

/// Every regular file under `dir` with its bytes, keyed by relative path.
/// An absent directory is an empty map.
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path
                    .strip_prefix(root)
                    .expect("under root")
                    .to_string_lossy()
                    .into_owned();
                out.insert(rel, std::fs::read(&path).expect("read file"));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// The version of ADR-0012 §3, computed here and not by the code under test:
/// FNV-1a 64-bit of the bytes, as 16 lowercase hex digits.
fn version_of(bytes: &[u8]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The version of zero bytes: a missing or empty store.
const EMPTY_VERSION: &str = "cbf29ce484222325";

/// A well-formed version that is the version of no store in these tests.
const OTHER_VERSION: &str = "0123456789abcdef";

/// Exit code of every raki error (ADR-0031 section 2); the JSON `status`
/// says which one.
const EXIT_ERROR: i32 = 2;

/// A pid no process has: far above any `pid_max`.
const DEAD_PID: u32 = 2_000_000_000;

const FILE: &str = "src/lib.rs";
const BY: &str = "dev@example.com";
const CLAIM: &str = "claim_checkout_red_center_cta";
const STORE: &str = ".hueraki/store";

/// The string value of `"key":"value"` in one JSON line, if it is there.
fn json_str<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let marker = format!("\"{key}\":\"");
    let start = json.find(&marker)? + marker.len();
    let rest = &json[start..];
    rest.find('"').map(|end| &rest[..end])
}

/// Assert that `run` printed exactly one v2 envelope line of `command` with
/// `status`, and return the line.
fn envelope<'a>(run: &'a Run, command: &str, status: &str) -> &'a str {
    assert!(
        run.stdout.ends_with('\n') && run.stdout.trim_end().lines().count() == 1,
        "`{command}`: stdout must be exactly one line, got {:?}",
        run.stdout
    );
    let line = run.stdout.trim_end();
    assert!(
        line.starts_with(&format!(
            "{{\"schema\":\"raki.spec-report.v1\",\"command\":\"{command}\",\"status\":\"{status}\","
        )),
        "`{command}`: expected status {status}: {line}"
    );
    line
}

/// A workspace every store write command can run in once. `upstream/` and
/// `target/` hold the same source file and `raki port` ran. The store has
/// `REQ-INV-001` (`implemented`: the line span `src/lib.rs:2-2` and a span
/// anchored on the symbol `other`) and `REQ-INV-020` (`proposed`, no span).
/// Commands run with `target/` as cwd.
struct Workspace {
    _tmp: TempDirGuard,
    upstream: PathBuf,
    target: PathBuf,
    candidate: String,
    spec: String,
}

impl Workspace {
    fn new(tag: &str) -> Self {
        let tmp = TempDirGuard::new(tag);
        let upstream = tmp.path().join("upstream");
        let target = tmp.path().join("target");
        let body = "//! REQ-AUTH-001 — tokens must be validated before use\n\
                    pub fn validate_token(_t: &str) -> bool { true }\n\
                    pub fn publish_pending_version() {}\n\
                    pub fn other() {}\n";
        write_file(&upstream, FILE, body);
        write_file(&target, FILE, body);
        let spec = repo_root()
            .join("docs/examples/checkout.reqspec")
            .to_str()
            .expect("utf8 path")
            .to_owned();
        let mut ws = Workspace {
            _tmp: tmp,
            upstream,
            target,
            candidate: String::new(),
            spec,
        };
        ws.setup(&ws.port_args());
        let listed = ws.setup(&["invariant", "list", "--candidates"]);
        ws.candidate = listed
            .stdout
            .lines()
            .next()
            .and_then(|row| row.split_whitespace().next())
            .expect("at least one candidate")
            .to_owned();
        ws.setup(&[
            "invariant",
            "promote",
            "--candidate",
            &ws.candidate,
            "--id",
            "REQ-INV-001",
        ]);
        ws.setup(&[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            FILE,
            "--lines",
            "2-2",
            "--by",
            BY,
        ]);
        ws.setup(&[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            FILE,
            "--symbol",
            "other",
            "--by",
            BY,
        ]);
        ws.setup(&[
            "invariant",
            "add",
            "--id",
            "REQ-INV-020",
            "--claim",
            CLAIM,
            "--title",
            "to remove or rename",
            "--spec",
            &ws.spec,
        ]);
        ws
    }

    fn setup(&self, args: &[&str]) -> Run {
        let r = self.run(args);
        assert_eq!(r.code, 0, "setup `{}`: {}", args.join(" "), r.stderr);
        r
    }

    fn port_args(&self) -> [&str; 5] {
        [
            "port",
            "--upstream",
            self.upstream.to_str().expect("utf8 path"),
            "--target",
            self.target.to_str().expect("utf8 path"),
        ]
    }

    fn run(&self, args: &[&str]) -> Run {
        run_in(&self.target, args)
    }

    fn store_dir(&self) -> PathBuf {
        self.target.join(STORE)
    }

    fn lock_path(&self) -> PathBuf {
        self.store_dir().join("store.lock")
    }

    /// Every file of the store directory: `store.txt`, and a lock or temp
    /// file if one is there.
    fn store(&self) -> BTreeMap<String, Vec<u8>> {
        snapshot(&self.store_dir())
    }

    fn store_txt(&self) -> Vec<u8> {
        std::fs::read(self.store_dir().join("store.txt")).expect("store.txt")
    }

    fn version(&self) -> String {
        version_of(&self.store_txt())
    }

    /// Put a lock file in the store directory that a running process holds:
    /// this test process, which is not the `raki` under test.
    fn hold_lock(&self, holder: &str) -> String {
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let content = format!(
            "pid: {}\nstarted: {started}\nholder: {holder}\n",
            std::process::id()
        );
        std::fs::write(self.lock_path(), &content).expect("write lock");
        content
    }
}

/// The spec `propose --record`, `approve` and `apply` (ADR-0015) work on in
/// a [`Workspace`]: a copy of the checkout example inside `target/`, so that
/// `apply` writes a file of the test.
const PROPOSAL_SPEC: &str = "proposal.reqspec";
const PROPOSAL_FRAGMENT: &str = "proposal.frag";

/// A fragment that contradicts nothing in the checkout example.
const PROPOSAL_FRAGMENT_TEXT: &str = "\
requirement checkout_cart_badge
  owner alice
  priority P2
  source product_note
{
  subject checkout.cart_badge
  must design_ui.radius == design_ui.Radius.small
}
";

struct ProposalFlow;

impl ProposalFlow {
    fn new(ws: &Workspace) -> Self {
        let spec = std::fs::read_to_string(&ws.spec).expect("read the checkout example");
        write_file(&ws.target, PROPOSAL_SPEC, &spec);
        write_file(&ws.target, PROPOSAL_FRAGMENT, PROPOSAL_FRAGMENT_TEXT);
        ProposalFlow
    }

    fn spec(&self, ws: &Workspace) -> Vec<u8> {
        std::fs::read(ws.target.join(PROPOSAL_SPEC)).expect("read the proposal spec")
    }

    /// `propose --record`: the proposal id.
    fn propose(&self, ws: &Workspace) -> String {
        let r = ws.setup(&[
            "propose",
            PROPOSAL_SPEC,
            "--claims",
            PROPOSAL_FRAGMENT,
            "--record",
        ]);
        r.stdout
            .lines()
            .find_map(|line| line.strip_prefix("proposal="))
            .expect("proposal id")
            .to_owned()
    }

    /// `approve`: the approval token.
    fn approve(&self, ws: &Workspace, proposal: &str) -> String {
        let r = ws.setup(&["approve", "--proposal", proposal, "--by", BY]);
        r.stdout.lines().next().expect("approval token").to_owned()
    }
}

/// One of the nine save sites of the CLI, as a command that succeeds in a
/// fresh [`Workspace`].
struct WriteCase {
    /// For messages, and the tag of the workspace.
    name: &'static str,
    /// The `command` value of its v2 envelope, for the four commands that
    /// accept `--format json`.
    json_command: Option<&'static str>,
    args: fn(&Workspace) -> Vec<String>,
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_owned()).collect()
}

const WRITE_CASES: [WriteCase; 9] = [
    WriteCase {
        name: "port",
        json_command: Some("port"),
        args: |ws| strings(&ws.port_args()),
    },
    WriteCase {
        name: "promote",
        json_command: Some("promote"),
        args: |ws| {
            strings(&[
                "invariant",
                "promote",
                "--candidate",
                &ws.candidate,
                "--id",
                "REQ-INV-002",
            ])
        },
    },
    WriteCase {
        name: "invariant-add",
        json_command: None,
        args: |ws| {
            strings(&[
                "invariant",
                "add",
                "--id",
                "REQ-INV-010",
                "--claim",
                CLAIM,
                "--title",
                "added",
                "--spec",
                &ws.spec,
            ])
        },
    },
    WriteCase {
        name: "invariant-defer",
        json_command: None,
        args: |ws| {
            strings(&[
                "invariant",
                "defer",
                "--id",
                "REQ-INV-011",
                "--trigger",
                "issue #121",
                "--claim",
                CLAIM,
                "--spec",
                &ws.spec,
                "--by",
                BY,
            ])
        },
    },
    WriteCase {
        name: "invariant-remove",
        json_command: None,
        args: |_| strings(&["invariant", "remove", "--id", "REQ-INV-020"]),
    },
    WriteCase {
        name: "invariant-rename",
        json_command: None,
        args: |_| {
            strings(&[
                "invariant",
                "rename",
                "--from",
                "REQ-INV-020",
                "--to",
                "REQ-INV-021",
            ])
        },
    },
    WriteCase {
        name: "lineage-attach",
        json_command: Some("lineage-attach"),
        args: |_| {
            strings(&[
                "lineage",
                "attach",
                "--invariant",
                "REQ-INV-001",
                "--file",
                FILE,
                "--lines",
                "3-3",
                "--by",
                BY,
            ])
        },
    },
    WriteCase {
        name: "lineage-detach-lines",
        json_command: Some("lineage-detach"),
        args: |_| {
            strings(&[
                "lineage",
                "attach",
                "--remove",
                "--invariant",
                "REQ-INV-001",
                "--file",
                FILE,
                "--lines",
                "2-2",
            ])
        },
    },
    WriteCase {
        name: "lineage-detach-symbol",
        json_command: Some("lineage-detach"),
        args: |_| {
            strings(&[
                "lineage",
                "attach",
                "--remove",
                "--invariant",
                "REQ-INV-001",
                "--file",
                FILE,
                "--symbol",
                "other",
            ])
        },
    },
];

/// Run `case` in `ws` with `extra` arguments appended.
fn run_case(ws: &Workspace, case: &WriteCase, extra: &[&str]) -> Run {
    let mut args = (case.args)(ws);
    args.extend(extra.iter().map(|a| (*a).to_owned()));
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    ws.run(&refs)
}

/// `store.txt` after `case` ran, without a lock and without a flag, in a
/// fresh workspace: what the command writes when nothing is in its way.
fn store_after_plain_run(case: &WriteCase) -> Vec<u8> {
    let ws = Workspace::new(&format!("{}-plain", case.name));
    let r = run_case(&ws, case, &[]);
    assert_eq!(r.code, 0, "`{}` plain: {}", case.name, r.stderr);
    assert_eq!(
        ws.store().keys().collect::<Vec<_>>(),
        ["store.txt"],
        "`{}` plain leaves only store.txt",
        case.name
    );
    ws.store_txt()
}

// ---------------------------------------------------------------------------
// ADR-0012 §1 — the lock
// ---------------------------------------------------------------------------

/// `claim_store_write_refused_while_locked`: each of the nine save sites,
/// finds the lock held by a running process, exits 2
/// without waiting, names the lock file and the holder on stderr, and leaves
/// the store directory byte for byte as it was, the holder's lock included.
/// The same holds for `propose --record`, `approve` and `apply`
/// (ADR-0015), which also leave the spec file as it was.
#[test]
fn claim_store_write_refused_while_locked_holds_for_every_write_command() {
    for case in &WRITE_CASES {
        {
            let ws = Workspace::new(&format!("{}-locked", case.name));
            ws.hold_lock("raki other-session");
            let before = ws.store();
            let started = std::time::Instant::now();
            let r = run_case(&ws, case, &[]);
            let shown = format!("`{}`", case.name);
            assert_eq!(r.code, EXIT_ERROR, "{shown}: {}", r.stderr);
            assert!(
                started.elapsed() < std::time::Duration::from_secs(5),
                "{shown}: a locked store is refused at once"
            );
            assert!(r.stdout.is_empty(), "{shown}: {}", r.stdout);
            assert!(r.stderr.contains("store.lock"), "{shown}: {}", r.stderr);
            assert!(
                r.stderr.contains(&format!(
                    "is held by pid {} (raki other-session)",
                    std::process::id()
                )),
                "{shown}: {}",
                r.stderr
            );
            assert_eq!(ws.store(), before, "{shown}: the store directory");

            // `--format json`: one envelope, status `busy`.
            if let Some(command) = case.json_command {
                let r = run_case(&ws, case, &["--format", "json"]);
                assert_eq!(r.code, EXIT_ERROR, "{shown} json: {}", r.stderr);
                let line = envelope(&r, command, "busy");
                assert!(
                    line.contains("\"summary\":{},\"items\":[],\"diagnostics\":[{\"kind\":\"busy\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\""),
                    "{shown}: {line}"
                );
                assert_eq!(ws.store(), before, "{shown} json: the store directory");
            }
        }
    }

    // ADR-0015 §3: `propose --record`, `approve` and `apply` write proposal
    // state under the same lock, and `apply` holds it while it writes the
    // spec.
    {
        let ws = Workspace::new("proposal-locked");
        let flow = ProposalFlow::new(&ws);
        let pending = flow.propose(&ws);
        let approved = flow.propose(&ws);
        let token = flow.approve(&ws, &approved);
        ws.hold_lock("raki other-session");
        let before = ws.store();
        let spec_before = flow.spec(&ws);
        let commands: [(&str, Vec<&str>); 3] = [
            (
                "propose",
                vec![
                    "propose",
                    PROPOSAL_SPEC,
                    "--claims",
                    PROPOSAL_FRAGMENT,
                    "--record",
                ],
            ),
            (
                "approve",
                vec!["approve", "--proposal", &pending, "--by", BY],
            ),
            (
                "apply",
                vec!["apply", "--proposal", &approved, "--token", &token],
            ),
        ];
        for (command, args) in &commands {
            let r = ws.run(args);
            let shown = format!("`{command}`");
            assert_eq!(r.code, EXIT_ERROR, "{shown}: {}", r.stderr);
            assert!(r.stdout.is_empty(), "{shown}: {}", r.stdout);
            assert!(r.stderr.contains("store.lock"), "{shown}: {}", r.stderr);
            assert!(
                r.stderr.contains(&format!(
                    "is held by pid {} (raki other-session)",
                    std::process::id()
                )),
                "{shown}: {}",
                r.stderr
            );
            assert_eq!(ws.store(), before, "{shown}: the store directory");
            assert_eq!(flow.spec(&ws), spec_before, "{shown}: the spec");

            // `--format json`: one response line, status `busy`.
            let mut json_args = args.clone();
            json_args.extend(["--format", "json"]);
            let r = ws.run(&json_args);
            assert_eq!(r.code, EXIT_ERROR, "{shown} json: {}", r.stderr);
            assert_eq!(r.stdout.lines().count(), 1, "{shown}: {}", r.stdout);
            assert!(
                r.stdout.starts_with(&format!(
                    "{{\"schema\":\"raki.spec-report.v1\",\"command\":\"{command}\",\"status\":\"busy\",\
                     \"summary\":{{}},\"items\":[],\"diagnostics\":[{{\"kind\":\"busy\","
                )),
                "{shown}: {}",
                r.stdout
            );
            assert!(
                r.stdout
                    .ends_with(&format!(",\"next\":[\"{command}\"]}}\n")),
                "{shown}: {}",
                r.stdout
            );
            assert_eq!(ws.store(), before, "{shown} json: the store directory");
            assert_eq!(flow.spec(&ws), spec_before, "{shown} json: the spec");
        }

        // Released: `apply` writes the spec and leaves no lock file behind.
        std::fs::remove_file(ws.lock_path()).expect("release the lock");
        let r = ws.run(&["apply", "--proposal", &approved, "--token", &token]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert_ne!(flow.spec(&ws), spec_before, "the spec was written");
        assert!(!ws.lock_path().exists(), "apply left the lock file");
        assert_eq!(ws.store_txt(), before["store.txt"], "store.txt was written");
    }
}

/// A lock file whose holder is gone is removed by the next write command,
/// which reports that on stderr and then writes what it writes without a
/// lock in its way.
#[test]
fn a_lock_left_by_a_dead_process_is_recovered_by_the_next_write() {
    if !Path::new("/proc/self").exists() {
        return; // ADR-0012 §2 rule 1 needs /proc to know that a pid is gone.
    }
    for case in &WRITE_CASES {
        let expected = store_after_plain_run(case);
        let ws = Workspace::new(&format!("{}-stale", case.name));
        std::fs::write(
            ws.lock_path(),
            format!("pid: {DEAD_PID}\nstarted: 1\nholder: raki killed\n"),
        )
        .expect("write stale lock");
        let r = run_case(&ws, case, &[]);
        assert_eq!(r.code, 0, "`{}`: {}", case.name, r.stderr);
        assert!(
            r.stderr.contains("recovered the stale lock")
                && r.stderr.contains("store.lock")
                && r.stderr
                    .contains(&format!("holder pid {DEAD_PID} is not running")),
            "`{}`: {}",
            case.name,
            r.stderr
        );
        assert_eq!(
            ws.store().keys().collect::<Vec<_>>(),
            ["store.txt"],
            "`{}`: the lock is gone",
            case.name
        );
        assert_eq!(ws.store_txt(), expected, "`{}`: the write", case.name);
    }
}

/// A lock that names no pid and was just written counts as held (its holder
/// may be between creating and filling it), so it is not stolen.
#[test]
fn an_unreadable_young_lock_counts_as_held() {
    let ws = Workspace::new("young-lock");
    std::fs::write(ws.lock_path(), "").expect("write empty lock");
    let before = ws.store();
    let r = run_case(&ws, &WRITE_CASES[2], &[]);
    assert_eq!(r.code, EXIT_ERROR, "{}", r.stderr);
    assert!(r.stderr.contains("an unknown pid"), "{}", r.stderr);
    assert_eq!(ws.store(), before);
}

/// No way out of a write command leaves the lock file: success, refusal, a
/// usage error found after the lock was taken, a version mismatch, a store
/// that does not parse, a store that cannot be read.
#[test]
fn no_exit_path_of_a_write_command_leaves_the_lock_file() {
    let only_store_txt = |ws: &Workspace, what: &str| {
        assert_eq!(
            ws.store().keys().collect::<Vec<_>>(),
            ["store.txt"],
            "{what}: only store.txt may be in the store directory"
        );
    };

    // Success, for every save site.
    for case in &WRITE_CASES {
        let ws = Workspace::new(&format!("{}-ok", case.name));
        let r = run_case(&ws, case, &[]);
        assert_eq!(r.code, 0, "`{}`: {}", case.name, r.stderr);
        only_store_txt(&ws, case.name);
    }

    let ws = Workspace::new("exit-paths");
    let before = ws.store_txt();
    // Refused after the store was opened: the id is taken; the invariant is
    // not there; the invariant is implemented.
    let taken = ws.run(&[
        "invariant",
        "add",
        "--id",
        "REQ-INV-001",
        "--claim",
        CLAIM,
        "--title",
        "t",
        "--spec",
        &ws.spec,
    ]);
    assert_eq!(taken.code, 2, "{}", taken.stderr);
    only_store_txt(&ws, "id taken");
    let unknown = ws.run(&[
        "lineage",
        "attach",
        "--invariant",
        "REQ-INV-404",
        "--file",
        FILE,
        "--lines",
        "1-1",
        "--by",
        BY,
    ]);
    assert_eq!(unknown.code, 1, "{}", unknown.stderr);
    only_store_txt(&ws, "unknown invariant");
    let implemented = ws.run(&["invariant", "remove", "--id", "REQ-INV-001"]);
    assert_eq!(implemented.code, 2, "{}", implemented.stderr);
    only_store_txt(&ws, "implemented invariant");
    // A command that opens the store, changes nothing and returns.
    let same = ws.run(&[
        "invariant",
        "rename",
        "--from",
        "REQ-INV-020",
        "--to",
        "REQ-INV-020",
    ]);
    assert_eq!(same.code, 0, "{}", same.stderr);
    only_store_txt(&ws, "rename to itself");
    // A usage error: the empty new id is refused before the lock is taken.
    let empty_to = ws.run(&["invariant", "rename", "--from", "REQ-INV-020", "--to", ""]);
    assert_eq!(empty_to.code, 2, "{}", empty_to.stderr);
    only_store_txt(&ws, "usage error after the lock");
    // Version mismatch.
    let mismatch = ws.run(&[
        "invariant",
        "remove",
        "--id",
        "REQ-INV-020",
        "--expect-hash",
        OTHER_VERSION,
    ]);
    assert_eq!(mismatch.code, EXIT_ERROR, "{}", mismatch.stderr);
    only_store_txt(&ws, "version mismatch");
    assert_eq!(ws.store_txt(), before, "none of the refusals wrote");

    // A store that does not parse: 65.
    write_file(
        &ws.target,
        "bad/store.txt",
        "type: invariant\nid: REQ-INV-001\n",
    );
    let r = ws.run(&["invariant", "remove", "--id", "X", "--store", "bad"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(
        snapshot(&ws.target.join("bad")).keys().collect::<Vec<_>>(),
        ["store.txt"]
    );
    // A store that cannot be read (`store.txt` is a directory): 73.
    std::fs::create_dir_all(ws.target.join("unreadable/store.txt")).expect("mkdir");
    let r = ws.run(&[
        "invariant",
        "remove",
        "--id",
        "X",
        "--store",
        "missing_input",
    ]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        snapshot(&ws.target.join("missing_input")).is_empty(),
        "no lock file next to the unreadable store"
    );
    // A store directory that the command would have created is not left
    // behind, empty, by a command that wrote no store.
    let r = ws.run(&["invariant", "remove", "--id", "X", "--store", "new/store"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        !ws.target.join("new").exists(),
        "the directory made for the lock is removed with it"
    );
}

// ---------------------------------------------------------------------------
// ADR-0012 §5 — `--expect-hash`
// ---------------------------------------------------------------------------

/// `claim_expect_hash_mismatch_refuses_write`: each of the nine save
/// sites, given a version the store does not have,
/// exits 2, names the expected and the actual version, and leaves the store
/// directory as it was (no temp file, no lock file). Given the version the
/// store has, it does what it does without the flag. The same holds for
/// `apply` (ADR-0015), whose `--expect-hash` names the version of the
/// spec it writes.
#[test]
fn claim_expect_hash_mismatch_refuses_write_holds_for_every_write_command() {
    for case in &WRITE_CASES {
        let plain = store_after_plain_run(case);
        {
            let ws = Workspace::new(&format!("{}-version", case.name));
            let shown = format!("`{}`", case.name);
            let before = ws.store();
            let actual = ws.version();
            assert_ne!(actual, OTHER_VERSION);

            let r = run_case(&ws, case, &["--expect-hash", OTHER_VERSION]);
            assert_eq!(r.code, EXIT_ERROR, "{shown}: {}", r.stderr);
            assert!(r.stdout.is_empty(), "{shown}: {}", r.stdout);
            assert!(
                r.stderr.contains(&format!(
                    "--expect-hash {OTHER_VERSION} does not match the store version {actual}"
                )),
                "{shown}: {}",
                r.stderr
            );
            assert_eq!(ws.store(), before, "{shown}: mismatch wrote something");

            if let Some(command) = case.json_command {
                let r = run_case(
                    &ws,
                    case,
                    &["--format", "json", "--expect-hash", OTHER_VERSION],
                );
                assert_eq!(r.code, EXIT_ERROR, "{shown} json: {}", r.stderr);
                let line = envelope(&r, command, "hash_mismatch");
                assert!(
                    line.contains("\"summary\":{},\"items\":[],\"diagnostics\":[{\"kind\":\"hash_mismatch\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\""),
                    "{shown}: {line}"
                );
                assert_eq!(ws.store(), before, "{shown} json: mismatch wrote something");
            }

            // A flag without its value, and the flag twice, are usage errors
            // of the contract. Nothing is written.
            let valueless = run_case(&ws, case, &["--expect-hash"]);
            assert_eq!(valueless.code, 2, "{shown}: {}", valueless.stderr);
            assert!(
                valueless.stderr.contains("--expect-hash requires a value"),
                "{shown}: {}",
                valueless.stderr
            );
            let twice = run_case(
                &ws,
                case,
                &["--expect-hash", &actual, "--expect-hash", &actual],
            );
            assert_eq!(twice.code, 2, "{shown}: {}", twice.stderr);
            assert!(
                twice.stderr.contains("--expect-hash given more than once"),
                "{shown}: {}",
                twice.stderr
            );
            assert_eq!(ws.store(), before, "{shown}: a usage error wrote something");

            // The version the store has: the command runs as without the flag.
            let r = run_case(&ws, case, &["--expect-hash", &actual]);
            assert_eq!(r.code, 0, "{shown}: {}", r.stderr);
            assert_eq!(ws.store_txt(), plain, "{shown}: the matching write");
            assert_eq!(
                ws.store().keys().collect::<Vec<_>>(),
                ["store.txt"],
                "{shown}"
            );
        }
    }

    // ADR-0015 §6: `apply` writes the spec, and its `--expect-hash` names
    // the version of the spec. A version the spec does not have is exit 2
    // with the spec and the proposal state as they were, and the proposal
    // is not consumed.
    {
        let ws = Workspace::new("apply-version");
        let flow = ProposalFlow::new(&ws);
        let proposal = flow.propose(&ws);
        let token = flow.approve(&ws, &proposal);
        let shown = "`apply`".to_owned();
        let before = ws.store();
        let spec_before = flow.spec(&ws);
        let actual = version_of(&spec_before);
        assert_ne!(actual, OTHER_VERSION);
        let apply = |extra: &[&str]| {
            let mut args = vec!["apply", "--proposal", &proposal, "--token", &token];
            args.extend(extra);
            ws.run(&args)
        };

        let r = apply(&["--expect-hash", OTHER_VERSION]);
        assert_eq!(r.code, EXIT_ERROR, "{shown}: {}", r.stderr);
        assert!(r.stdout.is_empty(), "{shown}: {}", r.stdout);
        assert!(
            r.stderr.contains(&format!(
                "--expect-hash {OTHER_VERSION} does not match the spec version {actual}"
            )),
            "{shown}: {}",
            r.stderr
        );
        assert_eq!(ws.store(), before, "{shown}: mismatch wrote the store");
        assert_eq!(
            flow.spec(&ws),
            spec_before,
            "{shown}: mismatch wrote the spec"
        );

        let r = apply(&["--format", "json", "--expect-hash", OTHER_VERSION]);
        assert_eq!(r.code, EXIT_ERROR, "{shown} json: {}", r.stderr);
        assert_eq!(r.stdout.lines().count(), 1, "{shown}: {}", r.stdout);
        assert!(
            r.stdout.starts_with(
                "{\"schema\":\"raki.spec-report.v1\",\"command\":\"apply\",\"status\":\"hash_mismatch\",\
                 \"summary\":{},\"items\":[],\"diagnostics\":[{\"kind\":\"hash_mismatch\","
            ),
            "{shown}: {}",
            r.stdout
        );
        assert!(!r.stdout.contains("exit_code"), "{shown}: {}", r.stdout);
        assert_eq!(ws.store(), before, "{shown} json: mismatch wrote the store");
        assert_eq!(flow.spec(&ws), spec_before, "{shown} json: the spec");

        // A flag without its value, and the flag twice, are usage errors of
        // the contract. Nothing is written.
        let valueless = apply(&["--expect-hash"]);
        assert_eq!(valueless.code, 2, "{shown}: {}", valueless.stderr);
        assert!(
            valueless.stderr.contains("--expect-hash requires a value"),
            "{shown}: {}",
            valueless.stderr
        );
        let twice = apply(&["--expect-hash", &actual, "--expect-hash", &actual]);
        assert_eq!(twice.code, 2, "{shown}: {}", twice.stderr);
        assert!(
            twice.stderr.contains("--expect-hash given more than once"),
            "{shown}: {}",
            twice.stderr
        );
        assert_eq!(ws.store(), before, "{shown}: a usage error wrote something");
        assert_eq!(flow.spec(&ws), spec_before, "{shown}: a usage error");

        // The version the spec has: the proposal is applied, with the token
        // the refused calls did not consume.
        let r = apply(&["--expect-hash", &actual]);
        assert_eq!(r.code, 0, "{shown}: {}", r.stderr);
        assert_eq!(
            flow.spec(&ws),
            [&spec_before[..], PROPOSAL_FRAGMENT_TEXT.as_bytes()].concat(),
            "{shown}: the applied spec"
        );
        assert_eq!(ws.store_txt(), before["store.txt"], "{shown}: store.txt");
        assert!(!ws.lock_path().exists(), "{shown}: the lock file");
    }
}

/// The version is compared after the store was opened: a store that does not
/// parse is the malformed-store error, not a version mismatch. And a store
/// that is not there has the version of zero bytes.
#[test]
fn expect_hash_is_compared_after_the_store_is_opened() {
    let ws = Workspace::new("version-order");
    write_file(
        &ws.target,
        "bad/store.txt",
        "type: invariant\nid: REQ-INV-001\n",
    );
    let r = ws.run(&[
        "invariant",
        "remove",
        "--id",
        "X",
        "--store",
        "bad",
        "--expect-hash",
        OTHER_VERSION,
    ]);
    assert_eq!(r.code, 2, "{}", r.stderr);

    // No store yet: `--expect-hash` of zero bytes creates it, any other
    // version does not.
    let add = |store: &str, version: &str| {
        ws.run(&[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            CLAIM,
            "--title",
            "t",
            "--spec",
            &ws.spec,
            "--store",
            store,
            "--expect-hash",
            version,
        ])
    };
    let refused = add("fresh", OTHER_VERSION);
    assert_eq!(refused.code, EXIT_ERROR, "{}", refused.stderr);
    assert!(refused.stderr.contains(EMPTY_VERSION), "{}", refused.stderr);
    assert!(!ws.target.join("fresh").exists(), "nothing was created");
    let created = add("fresh", EMPTY_VERSION);
    assert_eq!(created.code, 0, "{}", created.stderr);
    assert!(ws.target.join("fresh/store.txt").is_file());
}

/// The flag was renamed to `--expect-hash` with no alias (#323): the old
/// spelling is an unknown flag, a usage error that writes nothing.
#[test]
fn the_old_expect_flag_spelling_is_an_unknown_flag() {
    let ws = Workspace::new("old-expect-flag");
    let old_flag = concat!("--expect-", "vers", "ion");
    let r = ws.run(&[
        "invariant",
        "add",
        "--id",
        "REQ-INV-001",
        "--claim",
        CLAIM,
        "--title",
        "t",
        "--spec",
        &ws.spec,
        "--store",
        "fresh",
        old_flag,
        EMPTY_VERSION,
    ]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains(old_flag), "{}", r.stderr);
    assert!(!ws.target.join("fresh").exists(), "nothing was created");
}

/// `raki port` rewrites `.hueraki/port` as well as the store. A port that is
/// refused, by a held lock or by `--expect-hash`, is refused before the
/// first of those artifacts is written: `.hueraki/` is byte-identical.
#[test]
fn claim_expect_hash_mismatch_refuses_write_leaves_the_port_artifacts() {
    {
        let ws = Workspace::new("port-artifacts");
        // Another upstream: its port would replace graph.json, the drafts,
        // drift.json and seams.yaml.
        let other = ws.upstream.parent().expect("tmp root").join("other");
        write_file(&other, FILE, "//! REQ-PAY-002 — sessions must expire\n");
        let other = other.to_str().expect("utf8 path").to_owned();
        let target = ws.target.to_str().expect("utf8 path").to_owned();
        let hueraki = ws.target.join(".hueraki");
        let before = snapshot(&hueraki);
        assert!(before.contains_key("port/graph.json"), "{before:?}");

        let mismatch = ws.run(&[
            "port",
            "--upstream",
            &other,
            "--target",
            &target,
            "--expect-hash",
            OTHER_VERSION,
        ]);
        assert_eq!(mismatch.code, EXIT_ERROR, "{}", mismatch.stderr);
        assert_eq!(snapshot(&hueraki), before, "refused port wrote artifacts");

        ws.hold_lock("raki test");
        let locked = ws.run(&["port", "--upstream", &other, "--target", &target]);
        assert_eq!(locked.code, EXIT_ERROR, "{}", locked.stderr);
        std::fs::remove_file(ws.lock_path()).expect("remove lock");
        assert_eq!(snapshot(&hueraki), before, "locked port wrote artifacts");

        // The same port, accepted, does replace them.
        let version = ws.version();
        let accepted = ws.run(&[
            "port",
            "--upstream",
            &other,
            "--target",
            &target,
            "--expect-hash",
            &version,
        ]);
        assert_eq!(accepted.code, 0, "{}", accepted.stderr);
        assert_ne!(
            snapshot(&hueraki).get("port/graph.json"),
            before.get("port/graph.json")
        );
    }
}

/// `claim_contract_store_error_is_operational`, for the two outcomes
/// ADR-0012 adds: a store that is locked and a store at
/// another version than expected exit 2, never 0 or 1, in every
/// write command, and the store is not written.
#[test]
fn claim_contract_store_error_is_operational_holds_for_locked_and_version_mismatch() {
    for case in &WRITE_CASES {
        let ws = Workspace::new(&format!("{}-operational", case.name));
        let before = ws.store_txt();
        let mismatch = run_case(&ws, case, &["--expect-hash", OTHER_VERSION]);
        ws.hold_lock("raki other-session");
        let locked = run_case(&ws, case, &[]);
        for (run, code) in [(&mismatch, EXIT_ERROR), (&locked, EXIT_ERROR)] {
            assert!(
                run.code != 0 && run.code != 1,
                "`{}`: exit {} is in the presence band: {}",
                case.name,
                run.code,
                run.stderr
            );
            assert_eq!(run.code, code, "`{}`: {}", case.name, run.stderr);
        }
        // One exit code for both (ADR-0031 section 2); the stderr line
        // tells them apart, and the JSON `status` (`busy`,
        // `hash_mismatch`) in the tests above.
        assert!(
            locked.stderr.contains("is held by") && !mismatch.stderr.contains("is held by"),
            "`{}`: {} / {}",
            case.name,
            locked.stderr,
            mismatch.stderr
        );
        assert!(
            mismatch.stderr.contains("--expect-hash") && !locked.stderr.contains("--expect-hash"),
            "`{}`: {} / {}",
            case.name,
            locked.stderr,
            mismatch.stderr
        );
        assert_eq!(ws.store_txt(), before, "`{}`", case.name);
    }
}

// ---------------------------------------------------------------------------
// Lost update
// ---------------------------------------------------------------------------

/// Sixteen `invariant add` commands start at the same time against one
/// store, half of them with the version they all read before. No accepted
/// write is lost: every command that exited 0 has its record in the final
/// `store.txt`, every other one exited 2 (locked) or 2 (the store had
/// moved on) and has none.
#[test]
fn overlapping_writers_lose_no_accepted_write() {
    const WRITERS: usize = 16;
    let ws = Workspace::new("overlap");
    let initial = ws.version();
    let barrier = std::sync::Barrier::new(WRITERS);
    let codes: Vec<(String, bool, Run)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..WRITERS)
            .map(|n| {
                let (ws, barrier, initial) = (&ws, &barrier, &initial);
                scope.spawn(move || {
                    let id = format!("REQ-INV-1{n:02}");
                    let versioned = n % 2 == 0;
                    let mut args = vec![
                        "invariant",
                        "add",
                        "--id",
                        &id,
                        "--claim",
                        CLAIM,
                        "--title",
                        "concurrent",
                        "--spec",
                        &ws.spec,
                    ];
                    if versioned {
                        args.extend(["--expect-hash", initial.as_str()]);
                    }
                    barrier.wait();
                    let run = ws.run(&args);
                    (id.clone(), versioned, run)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("writer thread"))
            .collect()
    });

    let store = String::from_utf8(ws.store_txt()).expect("utf8 store");
    let mut accepted = 0;
    let mut accepted_versioned = 0;
    for (id, versioned, run) in &codes {
        let recorded = store.contains(&format!("\nid: {id}\n"));
        match run.code {
            0 => {
                accepted += 1;
                accepted_versioned += usize::from(*versioned);
                assert!(recorded, "{id} exited 0 but its record is lost");
            }
            EXIT_ERROR => {
                assert!(!recorded, "{id} exited {} but was written", run.code);
                // The two errors of a concurrent write are told apart by
                // the stderr line: a held lock, or another version.
                let busy = run.stderr.contains("is held by");
                let mismatch = run.stderr.contains("does not match the store version");
                assert!(busy != mismatch, "{id}: {}", run.stderr);
                assert!(
                    *versioned || busy,
                    "{id}: a version mismatch without --expect-hash"
                );
            }
            other => panic!("{id}: unexpected exit {other}: {}", run.stderr),
        }
    }
    assert!(accepted >= 1, "one writer always gets the lock");
    // Every versioned writer named the same version, and an accepted write
    // changes it: at most one of them can have been accepted.
    assert!(
        accepted_versioned <= 1,
        "{accepted_versioned} versioned writes"
    );
    assert_eq!(
        store.matches("\nid: REQ-INV-1").count(),
        accepted,
        "the store holds exactly the accepted writes"
    );
    assert_eq!(ws.store().keys().collect::<Vec<_>>(), ["store.txt"]);

    // A refused writer that tries again, with the version it reads now, is
    // accepted: nothing is lost for good either.
    for (id, _, run) in &codes {
        if run.code == 0 {
            continue;
        }
        let now = ws.version();
        let retry = ws.run(&[
            "invariant",
            "add",
            "--id",
            id,
            "--claim",
            CLAIM,
            "--title",
            "concurrent",
            "--spec",
            &ws.spec,
            "--expect-hash",
            &now,
        ]);
        assert_eq!(retry.code, 0, "{id} retry: {}", retry.stderr);
    }
    let store = String::from_utf8(ws.store_txt()).expect("utf8 store");
    assert_eq!(store.matches("\nid: REQ-INV-1").count(), WRITERS);
}

// ---------------------------------------------------------------------------
// ADR-0012 §3, §4 — versions in JSON reads
// ---------------------------------------------------------------------------

/// `claim_json_read_reports_version`, store side: with
/// `--format json` the three store read commands print the version of the
/// store they read, and the four store write commands the version of the
/// store they saved, as the last field of `summary`.
#[test]
fn claim_json_read_reports_version_holds_for_the_store_commands() {
    let ws = Workspace::new("json-store-version");
    let expected = ws.version();
    for (command, args) in [
        ("invariants-list", &["invariant", "list"][..]),
        (
            "lineage-invariant",
            &["lineage", "--invariant", "REQ-INV-001"],
        ),
        ("lineage-file", &["lineage", "--file", FILE]),
    ] {
        let mut args = args.to_vec();
        args.extend(["--format", "json"]);
        let r = ws.run(&args);
        assert_eq!(r.code, 0, "`{command}`: {}", r.stderr);
        let line = envelope(&r, command, "ok");
        assert_eq!(json_str(line, "store_hash"), Some(expected.as_str()));
        assert!(
            line.contains(&format!("\"store_hash\":\"{expected}\"}},\"items\":[")),
            "`{command}`: store_hash is the last field of summary: {line}"
        );
        // Text mode prints no version.
        let text = ws.run(&args[..args.len() - 2]);
        assert_eq!(text.code, 0);
        assert!(!text.stdout.contains(&expected), "{}", text.stdout);
    }
    assert_eq!(ws.version(), expected, "a read changes nothing");
    assert_eq!(ws.store().keys().collect::<Vec<_>>(), ["store.txt"]);

    // `candidates list` reads port drafts, not the store: no version.
    let r = ws.run(&["invariant", "list", "--candidates", "--format", "json"]);
    let line = envelope(&r, "candidates-list", "ok");
    assert!(!line.contains("version"), "{line}");

    // An error status has an empty summary and no version.
    let r = ws.run(&["invariant", "list", "--store", "nope", "--format", "json"]);
    assert_eq!(r.code, 2);
    assert!(!envelope(&r, "invariants-list", "missing_input").contains("version"));

    // The four JSON write commands: the version of the store they saved.
    for case in &WRITE_CASES {
        let Some(command) = case.json_command else {
            continue;
        };
        let ws = Workspace::new(&format!("{}-json-version", case.name));
        let r = run_case(&ws, case, &["--format", "json"]);
        assert_eq!(r.code, 0, "`{}`: {}", case.name, r.stderr);
        let line = envelope(&r, command, "ok");
        let after = ws.version();
        assert!(
            line.contains(&format!("\"store_hash\":\"{after}\"}},\"items\":[")),
            "`{}`: the resulting version {after}: {line}",
            case.name
        );
        // That version is what the next write may expect.
        let next = ws.run(&[
            "invariant",
            "add",
            "--id",
            "REQ-INV-030",
            "--claim",
            CLAIM,
            "--title",
            "next",
            "--spec",
            &ws.spec,
            "--expect-hash",
            &after,
        ]);
        assert_eq!(next.code, 0, "`{}`: {}", case.name, next.stderr);
    }

    // A promote that changes nothing reports the version the store has.
    let ws = Workspace::new("json-noop-version");
    let r = ws.run(&[
        "invariant",
        "promote",
        "--candidate",
        &ws.candidate,
        "--id",
        "REQ-INV-001",
        "--format",
        "json",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let line = envelope(&r, "promote", "ok");
    assert_eq!(json_str(line, "outcome"), Some("noop"));
    assert_eq!(json_str(line, "store_hash"), Some(ws.version().as_str()));
}

/// A store that is not there, and an empty one, have the version of zero
/// bytes; the store this repository commits opens as it is, with the version
/// of its bytes, and is not touched by the read.
#[test]
fn store_hash_is_defined_for_a_missing_store_and_for_the_committed_one() {
    let empty = TempDirGuard::new("no-store");
    let r = run_in(empty.path(), &["invariant", "list", "--format", "json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        json_str(envelope(&r, "invariants-list", "ok"), "store_hash"),
        Some(EMPTY_VERSION)
    );
    assert_eq!(version_of(b""), EMPTY_VERSION);
    assert!(snapshot(empty.path()).is_empty(), "a read creates nothing");

    let root = repo_root();
    let committed = root.join(".hueraki/store");
    let before = snapshot(&committed);
    let bytes = before.get("store.txt").expect("the committed store.txt");
    let r = run_in(&root, &["invariant", "list", "--format", "json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        json_str(envelope(&r, "invariants-list", "ok"), "store_hash"),
        Some(version_of(bytes).as_str())
    );
    assert_eq!(snapshot(&committed), before, "the committed store");
}

/// `claim_json_read_reports_version`, spec side: with
/// `--format json` each of the eight spec commands prints the version of the
/// spec file it read as the last field of `summary`; text mode prints none.
#[test]
fn claim_json_read_reports_version_holds_for_the_ten_spec_commands() {
    let root = repo_root();
    let spec = "docs/examples/checkout.reqspec";
    let next = "docs/examples/checkout-next.reqspec";
    let spec_hash = version_of(&std::fs::read(root.join(spec)).expect("spec"));
    let next_version = version_of(&std::fs::read(root.join(next)).expect("next spec"));
    assert_ne!(spec_hash, next_version);
    let tmp = TempDirGuard::new("fragment");
    write_file(tmp.path(), "empty.reqspec", "");
    let fragment = tmp.path().join("empty.reqspec");
    let fragment = fragment.to_str().expect("utf8 path");

    let calls: [(&str, Vec<&str>); 8] = [
        ("check", vec!["check", spec]),
        ("conflicts", vec!["conflicts", spec]),
        ("propose", vec!["propose", spec, "--claims", fragment]),
        ("inbox", vec!["inbox", spec, "alice@example.com"]),
        (
            "lineage",
            vec!["lineage", spec, "claim:claim_checkout_red_center_cta"],
        ),
        ("drift", vec!["drift", "--from", spec, "--to", next]),
        ("rank", vec!["rank", spec]),
        ("show", vec!["show", spec]),
    ];
    for (command, args) in &calls {
        let mut args = args.clone();
        args.extend(["--format", "json"]);
        let v2 = run_in(&root, &args);
        let line = v2.stdout.trim_end();
        assert_eq!(
            line.lines().count(),
            1,
            "`{command}`: one line: {}",
            v2.stderr
        );
        assert!(
            line.contains(&format!("\"command\":\"{command}\"")),
            "`{command}`: {line}"
        );
        // `drift --from A --to B` read two files: the current one is `spec_hash`.
        let current = if *command == "drift" {
            assert!(
                line.contains(&format!(
                    "\"previous_spec_hash\":\"{spec_hash}\",\"spec_hash\":\""
                )),
                "`{command}`: {line}"
            );
            &next_version
        } else {
            &spec_hash
        };
        assert!(
            line.contains(&format!("\"spec_hash\":\"{current}\"}},\"items\":[")),
            "`{command}`: spec_hash {current} is the last field of summary: {line}"
        );
    }

    // An error status keeps its empty summary.
    let missing = run_in(&root, &["check", "no-such.reqspec", "--format", "json"]);
    assert_eq!(missing.code, 2);
    assert!(
        missing.stdout.contains("\"summary\":{}") && !missing.stdout.contains("spec_hash"),
        "{}",
        missing.stdout
    );
    // A changed spec file has another version.
    write_file(tmp.path(), "a.reqspec", "module a\n");
    write_file(tmp.path(), "b.reqspec", "module a\n\n");
    let version = |name: &str| {
        let r = run_in(tmp.path(), &["check", name, "--format", "json"]);
        assert_eq!(r.code, 0, "{name}: {}", r.stderr);
        json_str(&r.stdout, "spec_hash")
            .expect("spec_hash")
            .to_owned()
    };
    assert_eq!(version("a.reqspec"), version_of(b"module a\n"));
    assert_ne!(version("a.reqspec"), version("b.reqspec"));
}
