//! `raki invariant add|defer|rename` and the store lines they write:
//! behaviour that ADR-0006, ADR-0007, ADR-0011 and ADR-0012 state and that
//! the sibling process tests do not run (issue #240, self-reversal step 6,
//! batch 8). Each test shows what the code does today; none changes it.
//!
//! | Claim | Test |
//! |---|---|
//! | `claim_invariant_add_creates_without_port`, `claim_defer_record_leaves_create_paths_and_invalid_alone` | [`candidate_provenance_is_written_by_promote_and_by_no_other_create_path`] |
//! | `claim_invariant_subcommands_have_no_json_output` | [`no_invariant_subcommand_takes_format_or_prints_a_version`] |
//! | `claim_invariant_rename_rejects_empty_to_before_store` | [`rename_with_an_empty_to_is_refused_before_the_store_is_opened`] |
//! | `claim_defer_by_is_an_optional_store_line` | [`closure_reads_the_trigger_of_a_deferred_block_and_not_defer_by`] |
//!
//! Same style as `tests/invariant_defer.rs`: every test runs the compiled
//! `raki` binary in a temp directory of its own, zero external test crates.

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
        let path = std::env::temp_dir().join(format!("raki-invdecl-{tag}-{pid}-{nanos}-{seq}"));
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

/// The `type: invariant` block of `id` in `store.txt`.
fn block_of(ws: &Path, id: &str) -> String {
    let store = std::fs::read_to_string(store_txt(ws)).expect("read store.txt");
    store
        .split("\n\n")
        .find(|block| block.lines().any(|line| line == format!("id: {id}")))
        .unwrap_or_else(|| panic!("no block for {id} in:\n{store}"))
        .to_owned()
}

/// ADR-0006 section 1 and ADR-0007: `promote`, `invariant add` and
/// `invariant defer --claim` create an invariant. Only `promote` writes the
/// candidate provenance lines; `promote` and `invariant add` create
/// `proposed`.
#[test]
fn candidate_provenance_is_written_by_promote_and_by_no_other_create_path() {
    let tmp = TempDirGuard::new("provenance");
    let ws = bare_workspace(&tmp);
    let candidate = port_candidate(&ws);
    ok(
        &ws,
        &[
            "invariant",
            "promote",
            "--candidate",
            &candidate,
            "--id",
            "REQ-INV-P",
        ],
    );
    ok(
        &ws,
        &[
            "invariant",
            "add",
            "--id",
            "REQ-INV-A",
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
            "invariant",
            "defer",
            "--id",
            "REQ-INV-D",
            "--trigger",
            "issue #14",
            "--claim",
            "claim_b",
            "--spec",
            SPEC_REL,
            "--by",
            BY,
        ],
    );

    let promoted = block_of(&ws, "REQ-INV-P");
    assert!(
        promoted
            .lines()
            .any(|line| line == format!("source-candidate-id: {candidate}")),
        "{promoted}"
    );
    assert!(
        promoted
            .lines()
            .any(|line| line.starts_with("source-graph-hash: ")),
        "{promoted}"
    );
    assert!(
        promoted.lines().any(|line| line == "status: proposed"),
        "{promoted}"
    );

    let added = block_of(&ws, "REQ-INV-A");
    assert!(
        added.lines().any(|line| line == "status: proposed"),
        "{added}"
    );
    let deferred = block_of(&ws, "REQ-INV-D");
    assert!(
        deferred.lines().any(|line| line == "status: deferred"),
        "{deferred}"
    );
    for block in [&added, &deferred] {
        assert!(!block.contains("source-candidate-id"), "{block}");
        assert!(!block.contains("source-graph-hash"), "{block}");
        assert!(
            block.lines().any(|line| line == "detection: manual"),
            "{block}"
        );
    }
    // In the whole store the two lines stand once: in the promoted block.
    let store = std::fs::read_to_string(store_txt(&ws)).expect("read store.txt");
    assert_eq!(store.matches("source-candidate-id: ").count(), 1, "{store}");
    assert_eq!(store.matches("source-graph-hash: ").count(), 1, "{store}");
    assert_eq!(store.matches("type: invariant\n").count(), 3, "{store}");
}

/// ADR-0012 section 4: `invariant defer`, `remove` and `rename` have no
/// JSON output and print no version. `--format` is an unknown flag of each
/// (exit 2, empty stdout, nothing written). `invariant add` accepts
/// `--format` since ADR-0034 section 2 (`tests/mcp_link.rs`), so that part
/// is not run for it. What each of the four prints without the flag is one
/// line of text without the version of the store it found or left;
/// `invariants list --format json` gives the version after them.
#[test]
fn no_invariant_subcommand_takes_format_or_prints_a_version() {
    let tmp = TempDirGuard::new("no-json");
    let ws = bare_workspace(&tmp);
    let calls: [(&str, Vec<&str>); 4] = [
        (
            "add",
            vec![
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
        ),
        (
            "defer",
            vec![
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
            "rename",
            vec![
                "invariant",
                "rename",
                "--from",
                "REQ-INV-001",
                "--to",
                "REQ-INV-002",
            ],
        ),
        ("remove", vec!["invariant", "remove", "--id", "REQ-INV-002"]),
    ];
    for (name, args) in &calls {
        let before = snapshot(&ws.join(".hueraki"));
        let version_before = version_of(before.get("store/store.txt").map_or(&[][..], |b| b));

        // `--format json` and `--format text`: a usage error, nothing printed
        // on stdout, nothing written.
        let formats: &[&str] = if *name == "add" {
            &[]
        } else {
            &["json", "text"]
        };
        for format in formats.iter().copied() {
            let mut with_format = args.clone();
            with_format.extend(["--format", format]);
            let r = run_in(&ws, &with_format);
            assert_eq!(r.code, 2, "`{name}` --format {format}: {}", r.stderr);
            assert_eq!(r.stdout, "", "`{name}` --format {format}");
            assert!(
                r.stderr.starts_with(&format!(
                    "raki invariant {name}: unknown flag `--format`\nusage: raki invariant {name} "
                )),
                "`{name}` --format {format}: {}",
                r.stderr
            );
            assert_eq!(
                snapshot(&ws.join(".hueraki")),
                before,
                "`{name}` --format {format} wrote something"
            );
        }

        // The command itself: one text line, no JSON, no version.
        let r = ok(&ws, args);
        assert_eq!(r.stderr, "", "`{name}`");
        assert_eq!(r.stdout.lines().count(), 1, "`{name}`: {}", r.stdout);
        assert!(
            r.stdout.starts_with(&format!("raki invariant {name}: ")),
            "`{name}`: {}",
            r.stdout
        );
        let version_after = version_of(&std::fs::read(store_txt(&ws)).expect("store.txt"));
        assert_ne!(version_after, version_before, "`{name}` changed the store");
        for absent in [
            version_before.as_str(),
            version_after.as_str(),
            "version",
            "schema",
            "{",
        ] {
            assert!(
                !r.stdout.contains(absent),
                "`{name}` printed `{absent}`: {}",
                r.stdout
            );
        }

        // `invariants list --format json` gives the version after it.
        let listed = ok(&ws, &["invariant", "list", "--format", "json"]);
        assert!(
            listed
                .stdout
                .contains(&format!("\"store_hash\":\"{version_after}\"}},\"items\":[")),
            "after `{name}`: {}",
            listed.stdout
        );
    }
}

/// ADR-0011 (consequences): `invariant rename` rejects an empty `--to` before
/// it opens the store. With a `store.txt` that does not parse, and with the
/// store lock held, an empty `--to` is the usage error (exit 2); any other
/// `--to` meets the lock (75) or the store (65).
#[test]
fn rename_with_an_empty_to_is_refused_before_the_store_is_opened() {
    let tmp = TempDirGuard::new("rename-empty-to");
    let ws = bare_workspace(&tmp);
    write_file(&ws, ".hueraki/store/store.txt", "this is not a store\n");
    let rename = |to: &str| {
        run_in(
            &ws,
            &["invariant", "rename", "--from", "REQ-INV-001", "--to", to],
        )
    };
    let assert_usage_error = |r: &Run| {
        assert_eq!(r.code, 2, "{}", r.stderr);
        assert_eq!(r.stdout, "");
        assert!(
            r.stderr.starts_with(
                "raki invariant rename: invalid id ``: must not be empty\n\
                 usage: raki invariant rename --from <old> --to <new> [--store <dir>]"
            ),
            "{}",
            r.stderr
        );
        assert!(!r.stderr.contains("failed to open store"), "{}", r.stderr);
        assert!(!r.stderr.contains("store.lock"), "{}", r.stderr);
    };

    // A store that cannot be opened.
    let before = snapshot(&ws.join(".hueraki"));
    assert_usage_error(&rename(""));
    let opened = rename("REQ-INV-002");
    assert_eq!(opened.code, 2, "{}", opened.stderr);
    assert!(
        opened
            .stderr
            .starts_with("raki invariant rename: failed to open store at .hueraki/store: "),
        "{}",
        opened.stderr
    );
    assert_eq!(snapshot(&ws.join(".hueraki")), before);

    // The same store, locked by a running process.
    hold_lock(&ws);
    let before = snapshot(&ws.join(".hueraki"));
    assert_usage_error(&rename(""));
    let locked = rename("REQ-INV-002");
    assert_eq!(locked.code, 2, "{}", locked.stderr);
    assert_eq!(snapshot(&ws.join(".hueraki")), before);

    // No store directory at all: none is made for the refused call.
    let empty = TempDirGuard::new("rename-empty-to-no-store");
    let r = run_in(
        empty.path(),
        &["invariant", "rename", "--from", "REQ-INV-001", "--to", ""],
    );
    assert_usage_error(&r);
    assert!(snapshot(empty.path()).is_empty());
}

/// A `deferred` block as `invariant defer` writes it, with the two lines
/// `defer` adds given by the caller.
fn deferred_block(defer_lines: &str) -> String {
    format!(
        "format: raki.store.v1\n\n\
         type: invariant\n\
         id: REQ-INV-001\n\
         title: Guard holds\n\
         seam: model\n\
         kind: validation\n\
         detection: manual\n\
         confidence: 3\n\
         upstream-ref: claim:claim_a\n\
         enforcement-mechanism: runtime-check\n\
         status: deferred\n\
         adversarial-coverage: optional\n\
         {defer_lines}\
         claim: claim_a\n"
    )
}

/// ADR-0007 section 3: `defer-by` is an optional line after `defer-trigger`.
/// A `deferred` block written by hand without it opens, passes closure as
/// the block with the line does, and is saved back byte for byte. Closure
/// reads `defer-trigger` only: without that line the block fails, with or
/// without `defer-by`.
#[test]
fn closure_reads_the_trigger_of_a_deferred_block_and_not_defer_by() {
    let tmp = TempDirGuard::new("defer-by-optional");
    let ws = bare_workspace(&tmp);
    let closure = || run_in(&ws, &["check", "--coverage"]);

    // As `invariant defer` writes it: both lines, `defer-by` after the trigger.
    ok(
        &ws,
        &[
            "invariant",
            "defer",
            "--id",
            "REQ-INV-001",
            "--trigger",
            "issue #14",
            "--claim",
            "claim_a",
            "--spec",
            SPEC_REL,
            "--title",
            "Guard holds",
            "--by",
            BY,
        ],
    );
    let with_both = deferred_block("defer-trigger: issue #14\ndefer-by: al@example.com\n");
    assert_eq!(
        std::fs::read_to_string(store_txt(&ws)).expect("store.txt"),
        with_both
    );
    let passed = closure();
    assert_eq!(passed.code, 0, "{}", passed.stderr);
    assert_eq!(
        passed.stdout,
        "coverage: total=1 failures=0 claim_failures=0\n"
    );

    // Without `defer-by`: the same closure result, and a save keeps the bytes.
    let trigger_only = deferred_block("defer-trigger: issue #14\n");
    std::fs::write(store_txt(&ws), &trigger_only).expect("write store");
    assert_eq!(closure(), passed);
    let listed = ok(&ws, &["invariant", "list"]);
    assert_eq!(listed.stdout, "REQ-INV-001  deferred  lineage=0\n");
    for (from, to) in [
        ("REQ-INV-001", "REQ-INV-TMP"),
        ("REQ-INV-TMP", "REQ-INV-001"),
    ] {
        ok(&ws, &["invariant", "rename", "--from", from, "--to", to]);
    }
    assert_eq!(
        std::fs::read_to_string(store_txt(&ws)).expect("store.txt"),
        trigger_only
    );
    assert_eq!(closure(), passed);

    // Without `defer-trigger` the deferred block fails closure, whether or
    // not `defer-by` is there.
    for defer_lines in ["defer-by: al@example.com\n", ""] {
        std::fs::write(store_txt(&ws), deferred_block(defer_lines)).expect("write store");
        let failed = closure();
        assert_eq!(failed.code, 1, "{defer_lines:?}: {}", failed.stderr);
        assert!(
            failed
                .stdout
                .starts_with("coverage: total=1 failures=1 claim_failures=0\n"),
            "{defer_lines:?}: {}",
            failed.stdout
        );
    }
}
