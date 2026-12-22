//! The store write lock and the versions of JSON reads: behaviour that
//! ADR-0012 states and that `tests/store_lock.rs` does not run (issue #240,
//! self-reversal step 6, batch 8). Each test shows what the code does today;
//! none changes it.
//!
//! | Claim | Test |
//! |---|---|
//! | `claim_store_write_takes_lock_before_open` | [`a_write_meets_the_lock_before_the_store_and_a_read_meets_no_lock`] |
//! | `claim_lock_creation_io_error_is_a_store_io_error` | [`a_lock_file_that_cannot_be_created_is_exit_73`] |
//! | `claim_stale_lock_rules`, `claim_stale_lock_is_recovered_by_next_write` | [`the_recovery_of_a_stale_lock_is_one_stderr_line_and_the_write_goes_on`] |
//! | `claim_version_field_per_json_read` | [`a_spec_command_prints_its_version_in_json_and_none_in_text`] |
//!
//! Same style as `tests/store_lock.rs`: every test runs the compiled `raki`
//! binary in a temp directory of its own, zero external test crates.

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
        let path = std::env::temp_dir().join(format!("raki-lockdecl-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&path).expect("temp dir create");
        TempDirGuard(path.canonicalize().expect("canonical temp dir"))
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

/// Run `raki <args>` with `cwd` as the working directory, so the default
/// `./.hueraki/store` applies.
fn run_in(cwd: &Path, args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .current_dir(cwd)
        .args(args)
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

/// A source file with one tagged line, so that `raki port` finds a candidate.
const SOURCE: &str = "//! REQ-X-001 guard\npub fn guard() -> bool { true }\n";

/// Two claims, `claim_a` and `claim_b`.
const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
priority P1 = 1\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n\
requirement b\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n";

const SPEC_REL: &str = "spec/s.reqspec";
const BY: &str = "al@example.com";

/// A workspace `<tmp>/ws` with `src/lib.rs` and `spec/s.reqspec`, and no
/// `.hueraki` directory at all.
fn bare_workspace(tmp: &TempDirGuard) -> PathBuf {
    let ws = tmp.path().join("ws");
    write_file(&ws, "src/lib.rs", SOURCE);
    write_file(&ws, SPEC_REL, SPEC);
    ws
}

fn store_dir(ws: &Path) -> PathBuf {
    ws.join(".hueraki/store")
}

fn store_txt(ws: &Path) -> PathBuf {
    store_dir(ws).join("store.txt")
}

fn ok(ws: &Path, args: &[&str]) -> Run {
    let r = run_in(ws, args);
    assert_eq!(r.code, 0, "`raki {}`: {}", args.join(" "), r.stderr);
    r
}

/// `raki port` of the workspace onto itself, and the id of its one candidate.
fn port_candidate(ws: &Path) -> String {
    ok(ws, &["port", "--upstream", ".", "--target", "."]);
    ok(ws, &["invariant", "list", "--candidates"])
        .stdout
        .lines()
        .next()
        .and_then(|row| row.split_whitespace().next())
        .expect("at least one candidate")
        .to_owned()
}

/// Put a lock file in the store directory that a running process holds: this
/// test process, which is not the `raki` under test.
fn hold_lock(ws: &Path) {
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    write_file(
        &store_dir(ws),
        "store.lock",
        &format!(
            "pid: {}\nstarted: {started}\nholder: raki other-session\n",
            std::process::id()
        ),
    );
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

const ADD: [&str; 10] = [
    "invariant",
    "add",
    "--id",
    "REQ-INV-009",
    "--claim",
    "claim_b",
    "--title",
    "Second guard",
    "--spec",
    SPEC_REL,
];

/// ADR-0012 section 1: a store write takes the lock before it opens the
/// store, and a read takes no lock.
///
/// Seen from outside: each of the nine save sites, given a `store.txt` that
/// does not parse, exits 2; with the lock held by a running process the
/// same call exits 2 and says nothing of the store, so it met the lock
/// first. The read commands give the same exit code and the same bytes with
/// and without the lock held, and leave the store directory as it was.
#[test]
fn a_write_meets_the_lock_before_the_store_and_a_read_meets_no_lock() {
    let tmp = TempDirGuard::new("lock-order");
    let ws = bare_workspace(&tmp);
    let candidate = port_candidate(&ws);
    ok(
        &ws,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-001",
            "--claim",
            "claim_a",
            "--title",
            "Guard holds",
            "--spec",
            SPEC_REL,
        ],
    );
    ok(
        &ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/lib.rs",
            "--lines",
            "1-2",
            "--by",
            BY,
        ],
    );

    // ---- reads ----
    let reads: [&[&str]; 9] = [
        &["invariant", "list"],
        &["invariant", "list", "--format", "json"],
        &["lineage", "--invariant", "REQ-INV-001"],
        &["lineage", "--invariant", "REQ-INV-001", "--format", "json"],
        &["lineage", "--file", "src/lib.rs"],
        &["check", "--coverage"],
        &[
            "check",
            "--coverage",
            "--spec",
            SPEC_REL,
            "--claim",
            "claim_a",
        ],
        &["lineage", SPEC_REL, "claim:claim_a"],
        &["invariant", "list", "--candidates"],
    ];
    let unlocked: Vec<Run> = reads.iter().map(|args| ok(&ws, args)).collect();
    assert_eq!(
        snapshot(&store_dir(&ws)).keys().collect::<Vec<_>>(),
        ["store.txt"],
        "a read leaves no lock file"
    );
    hold_lock(&ws);
    let locked_store = snapshot(&ws.join(".hueraki"));
    for (args, expected) in reads.iter().zip(&unlocked) {
        let r = run_in(&ws, args);
        assert_eq!(&r, expected, "`raki {}` under the lock", args.join(" "));
    }
    assert_eq!(snapshot(&ws.join(".hueraki")), locked_store);

    // ---- writes ----
    let port = ["port", "--upstream", ".", "--target", "."];
    let promote = [
        "invariant",
        "promote",
        "--candidate",
        &candidate,
        "--id",
        "REQ-INV-002",
    ];
    let writes: [(&str, &[&str]); 9] = [
        ("port", &port),
        ("invariant promote", &promote),
        ("invariant add", &ADD),
        (
            "invariant defer",
            &[
                "invariant",
                "defer",
                "--id",
                "REQ-INV-001",
                "--trigger",
                "issue #14",
                "--by",
                BY,
            ],
        ),
        (
            "invariant remove",
            &["invariant", "remove", "--id", "REQ-INV-001"],
        ),
        (
            "invariant rename",
            &[
                "invariant",
                "rename",
                "--from",
                "REQ-INV-001",
                "--to",
                "REQ-INV-003",
            ],
        ),
        (
            "lineage attach",
            &[
                "lineage",
                "attach",
                "--invariant",
                "REQ-INV-001",
                "--file",
                "src/lib.rs",
                "--lines",
                "2-2",
                "--by",
                BY,
            ],
        ),
        (
            "lineage attach --remove",
            &[
                "lineage",
                "attach",
                "--remove",
                "--invariant",
                "REQ-INV-001",
                "--file",
                "src/lib.rs",
                "--lines",
                "1-2",
            ],
        ),
        (
            "lineage attach --remove",
            &[
                "lineage",
                "attach",
                "--remove",
                "--invariant",
                "REQ-INV-001",
                "--file",
                "src/lib.rs",
                "--symbol",
                "guard",
            ],
        ),
    ];

    // A store that does not parse, under the lock: every write is `busy`.
    std::fs::write(store_txt(&ws), "this is not a store\n").expect("write store");
    let before = snapshot(&ws.join(".hueraki"));
    for (command, args) in &writes {
        let r = run_in(&ws, args);
        let shown = format!("`raki {}`", args.join(" "));
        assert_eq!(r.code, 2, "{shown}: {}", r.stderr);
        assert_eq!(r.stdout, "", "{shown}");
        assert!(
            r.stderr.starts_with(&format!("raki {command}: "))
                && r.stderr.contains(&format!(
                    "store.lock is held by pid {} (raki other-session)",
                    std::process::id()
                )),
            "{shown}: {}",
            r.stderr
        );
        assert!(!r.stderr.contains("open store"), "{shown}: {}", r.stderr);
        assert!(!r.stderr.contains("parse error"), "{shown}: {}", r.stderr);
        assert_eq!(snapshot(&ws.join(".hueraki")), before, "{shown}");
    }

    // The same store without the lock: every write fails to open it.
    std::fs::remove_file(store_dir(&ws).join("store.lock")).expect("release the lock");
    let before = snapshot(&ws.join(".hueraki"));
    for (command, args) in &writes {
        let r = run_in(&ws, args);
        let shown = format!("`raki {}`", args.join(" "));
        assert_eq!(r.code, 2, "{shown}: {}", r.stderr);
        assert!(
            r.stderr
                .starts_with(&format!("raki {command}: failed to open store at ")),
            "{shown}: {}",
            r.stderr
        );
        assert_eq!(
            snapshot(&store_dir(&ws)).keys().collect::<Vec<_>>(),
            ["store.txt"],
            "{shown}: no lock file is left"
        );
        assert_eq!(
            snapshot(&store_dir(&ws)).get("store.txt"),
            before.get("store/store.txt"),
            "{shown}: store.txt"
        );
    }
}

/// ADR-0012 section 6: a lock file that cannot be created because of an IO
/// error is a store IO error, exit 2: a store path below a regular file,
/// and a store directory that cannot be written.
#[test]
fn a_lock_file_that_cannot_be_created_is_exit_73() {
    let tmp = TempDirGuard::new("lock-io-error");
    let ws = bare_workspace(&tmp);
    write_file(&ws, "afile", "not a directory\n");
    let before = snapshot(&ws);

    let mut add = ADD.to_vec();
    add.extend(["--store", "afile/store"]);
    let r = run_in(&ws, &add);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(r.stdout, "");
    assert!(
        r.stderr
            .contains("cannot create the lock file afile/store/store.lock: store io error: "),
        "{}",
        r.stderr
    );
    // With `--format json`: one envelope, status `io_error`.
    let r = run_in(
        &ws,
        &[
            "lineage",
            "attach",
            "--invariant",
            "REQ-INV-001",
            "--file",
            "src/lib.rs",
            "--lines",
            "1-2",
            "--by",
            BY,
            "--store",
            "afile/store",
            "--format",
            "json",
        ],
    );
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        r.stdout.starts_with(
            "{\"schema\":\"raki.spec-report.v1\",\"command\":\"lineage-attach\",\
             \"status\":\"io_error\",\"summary\":{},\"items\":[],\"diagnostics\":[{\"kind\":\"io\",\"file\":null,\"line\":null,\"severity\":\"error\",\"message\":\""
        ),
        "{}",
        r.stdout
    );
    assert_eq!(snapshot(&ws), before, "nothing was written");

    // A store directory without write permission (the read-only store
    // directory of the ADR). A process that may write there all the same
    // (root) cannot make this case.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = ws.join("ro/store");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let set_mode = |mode: u32| {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).expect("chmod");
        };
        set_mode(0o555);
        if std::fs::write(dir.join("probe"), "").is_ok() {
            set_mode(0o755);
            return;
        }
        let mut add = ADD.to_vec();
        add.extend(["--store", "ro/store"]);
        let r = run_in(&ws, &add);
        set_mode(0o755);
        assert_eq!(r.code, 2, "{}", r.stderr);
        assert_eq!(r.stdout, "");
        assert!(
            r.stderr
                .contains("cannot create the lock file ro/store/store.lock: store io error: "),
            "{}",
            r.stderr
        );
        assert!(snapshot(&dir).is_empty(), "nothing was written");
    }
}

/// ADR-0012 section 2: the next write removes a stale lock, reports that in
/// one stderr line that names the path and the reason, and then writes what
/// it writes. Stale here: a `started` time more than 600 seconds ago
/// (whatever the pid), and a lock without a pid line that is older than 10
/// seconds. The same two locks, younger, are held: exit 2.
#[test]
fn the_recovery_of_a_stale_lock_is_one_stderr_line_and_the_write_goes_on() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let own_pid = std::process::id();
    // (lock content, age of the file in seconds, reason when stale)
    let cases: [(String, u64, Option<&str>); 4] = [
        (
            format!(
                "pid: {own_pid}\nstarted: {}\nholder: raki slow\n",
                now - 660
            ),
            0,
            Some("s old, more than the 600 s limit"),
        ),
        (
            format!(
                "pid: {own_pid}\nstarted: {}\nholder: raki slow\n",
                now - 540
            ),
            0,
            None,
        ),
        (String::new(), 30, Some("it names no holder and is ")),
        (String::new(), 2, None),
    ];
    for (n, (content, age, reason)) in cases.iter().enumerate() {
        let tmp = TempDirGuard::new(&format!("stale-{n}"));
        let ws = bare_workspace(&tmp);
        ok(
            &ws,
            &[
                "invariant",
                "add",
                "--id",
                "REQ-INV-001",
                "--claim",
                "claim_a",
                "--title",
                "Guard holds",
                "--spec",
                SPEC_REL,
            ],
        );
        let lock = store_dir(&ws).join("store.lock");
        std::fs::write(&lock, content).expect("write lock");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&lock)
            .expect("open lock");
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(*age))
            .expect("set the modification time");
        drop(file);
        let before = snapshot(&store_dir(&ws));

        let r = run_in(&ws, &ADD);
        let Some(reason) = reason else {
            assert_eq!(r.code, 2, "case {n}: {}", r.stderr);
            assert_eq!(snapshot(&store_dir(&ws)), before, "case {n}");
            continue;
        };
        assert_eq!(r.code, 0, "case {n}: {}", r.stderr);
        assert_eq!(r.stderr.lines().count(), 1, "case {n}: {}", r.stderr);
        assert!(
            r.stderr.starts_with(
                "raki invariant add: recovered the stale lock .hueraki/store/store.lock: "
            ) && r.stderr.contains(reason),
            "case {n}: {}",
            r.stderr
        );
        assert!(
            r.stdout
                .starts_with("raki invariant add: added REQ-INV-009 "),
            "case {n}: {}",
            r.stdout
        );
        let after = snapshot(&store_dir(&ws));
        assert_eq!(
            after.keys().collect::<Vec<_>>(),
            ["store.txt"],
            "case {n}: neither the lock nor store.lock.recover is left"
        );
        assert!(
            String::from_utf8_lossy(&after["store.txt"]).contains("\nid: REQ-INV-009\n"),
            "case {n}: the write went through"
        );
    }
}

/// ADR-0012 section 4: each spec command prints `summary.spec_hash` (and
/// `drift --from A --to B` also `summary.previous_spec_hash`) with
/// `--format json`, and no version in text mode.
#[test]
fn a_spec_command_prints_its_version_in_json_and_none_in_text() {
    let root = repo_root();
    let spec = "docs/examples/checkout.reqspec";
    let next = "docs/examples/checkout-next.reqspec";
    let spec_hash = version_of(&std::fs::read(root.join(spec)).expect("spec"));
    let next_version = version_of(&std::fs::read(root.join(next)).expect("next spec"));
    let tmp = TempDirGuard::new("text-version");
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
        let mut json_args = args.clone();
        json_args.extend(["--format", "json"]);
        let json = run_in(&root, &json_args);
        let expected = if *command == "drift" {
            format!(
                "\"previous_spec_hash\":\"{spec_hash}\",\
                 \"spec_hash\":\"{next_version}\"}},\"items\":["
            )
        } else {
            format!("\"spec_hash\":\"{spec_hash}\"}},\"items\":[")
        };
        assert!(
            json.stdout.contains(&expected),
            "`{command}`: {}",
            json.stdout
        );
        assert!(!json.stdout.contains("store_hash"), "`{command}`");

        // Text mode, by default and when asked for: the same exit code, and
        // no version on stdout or stderr.
        let mut text_args = args.clone();
        text_args.extend(["--format", "text"]);
        for args in [args, &text_args] {
            let text = run_in(&root, args);
            assert_eq!(text.code, json.code, "`{command}`: {}", text.stderr);
            for absent in [spec_hash.as_str(), next_version.as_str(), "_version"] {
                assert!(
                    !text.stdout.contains(absent) && !text.stderr.contains(absent),
                    "`{command}` printed `{absent}` in text mode: {}{}",
                    text.stdout,
                    text.stderr
                );
            }
        }
    }
}
