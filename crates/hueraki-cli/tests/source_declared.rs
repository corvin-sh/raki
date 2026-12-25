//! Process tests for `raki source repin` and `raki source repin`
//! (ADR-0021), written for self-reversal step 6, batch 9 (issue #251). They
//! assert what the binary does today and change no behaviour.
//!
//! | Claim | Test |
//! |---|---|
//! | `claim_untracked_file_is_never_a_relocate_candidate` | [`relocate_lists_tracked_files_without_the_git_variables_of_the_caller`] |
//! | `claim_relocate_ignores_the_file_name` | [`relocate_matches_the_pinned_lines_and_not_the_file_name`] |
//! | `claim_rewrite_proposal_verdict_is_ok` | [`the_record_of_a_source_repair_has_verdict_ok_and_no_conflict_line`] |
//! | `claim_source_commands_print_text_only` | [`source_help_is_printed_before_anything_is_read`] |
//! | `claim_source_command_exit_codes` | [`source_exit_codes_65_for_a_spec_that_does_not_parse_and_73_for_unwritable_proposals`] |
//! | `claim_source_repair_uses_source_root_and_confinement` | [`source_repair_resolves_the_source_root_as_drift_snapshot_does`] |
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! in a temporary git repository of its own. No external test crates.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "raki-source-declared-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir create");
        TempDirGuard(path)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

const SPEC: &str = "specs/s.reqspec";
const POLICY: &str = "# Policy\nReceipts are kept for seven years.\nRefunds need a receipt.\nA refund is paid in ten days.\nEnd.\n";
const POLICY_EDITED: &str = "# Policy\nReceipts are kept for two years.\nRefunds need a receipt.\nA refund is paid in ten days.\nEnd.\n";
const OTHER: &str = "# Other\nAn order has one buyer.\nEnd.\n";

/// A git work tree in a temp directory; with `.hueraki/` when `marked`.
struct Workspace {
    _tmp: TempDirGuard,
    root: PathBuf,
}

impl Workspace {
    fn new(tag: &str, marked: bool) -> Self {
        let tmp = TempDirGuard::new(tag);
        let root = tmp.0.join("ws");
        std::fs::create_dir_all(&root).expect("mkdir ws");
        if marked {
            std::fs::create_dir_all(root.join(".hueraki")).expect("mkdir .hueraki");
        }
        let ws = Workspace { _tmp: tmp, root };
        ws.git(&["init", "-q", "."]);
        ws
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.path(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        std::fs::write(path, content).expect("write");
    }

    fn git(&self, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(&self.root)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .expect("spawn git");
        assert!(
            output.status.success(),
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn git_mv(&self, from: &str, to: &str) {
        if let Some(parent) = self.path(to).parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        self.git(&["mv", from, to]);
    }

    fn raki_in(&self, cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Run {
        let mut command = raki_env::command();
        command.current_dir(cwd).args(args);
        for (key, value) in env {
            command.env(key, value);
        }
        let output = command.output().expect("spawn raki");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    fn raki(&self, args: &[&str]) -> Run {
        self.raki_in(&self.root, args, &[])
    }

    fn source_hash(&self, file: &str, lines: &str) -> String {
        let r = self.raki(&["source", "hash", file, "--lines", lines]);
        assert_eq!(r.code, 0, "source hash {file} {lines}: {}", r.stderr);
        r.stdout.trim_end().to_owned()
    }

    fn pinned(&self, alias: &str, file: &str, lines: &str) -> String {
        let pin = self.source_hash(file, lines);
        format!("source {alias} = markdown(\"{file}\") lines {lines} hash \"{pin}\"\n")
    }

    /// Every file of the workspace outside `.git`, path to bytes.
    fn files(&self) -> BTreeMap<String, Vec<u8>> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            for entry in std::fs::read_dir(dir).expect("read_dir") {
                let path = entry.expect("entry").path();
                let rel = path
                    .strip_prefix(root)
                    .expect("under root")
                    .to_string_lossy()
                    .into_owned();
                if rel == ".git" {
                    continue;
                }
                if path.is_dir() {
                    out.insert(format!("{rel}/"), Vec::new());
                    walk(root, &path, out);
                } else {
                    out.insert(rel, std::fs::read(&path).expect("read file"));
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.root, &self.root, &mut out);
        out
    }

    fn proposal_ids(&self) -> Vec<String> {
        let Ok(dir) = std::fs::read_dir(self.path(".hueraki/store/proposals")) else {
            return Vec::new();
        };
        let mut ids: Vec<String> = dir
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter_map(|name| name.strip_suffix(".proposal").map(str::to_owned))
            .collect();
        ids.sort();
        ids
    }
}

fn spec_text(sources: &str, cited: &str) -> String {
    format!(
        "module m\n\
person al {{\n  email = \"al@example.com\"\n}}\n\
priority P0 = 0\n\
{sources}\
requirement keep\n  owner al\n  priority P0\n  source {cited}\n{{\n  subject s.t\n  must x.y == 1\n}}\n"
    )
}

/// One pinned source, lines 2..3 of `docs/policy.md`; everything tracked.
fn single_slice(tag: &str) -> Workspace {
    let ws = Workspace::new(tag, true);
    ws.write("docs/policy.md", POLICY);
    let sources = ws.pinned("pol", "docs/policy.md", "2..3");
    ws.write(SPEC, &spec_text(&sources, "pol"));
    ws.git(&["add", "-A"]);
    ws
}

fn proposal_id(stdout: &str) -> String {
    stdout
        .lines()
        .find_map(|line| line.strip_prefix("proposal="))
        .unwrap_or_else(|| panic!("no proposal= line in: {stdout}"))
        .to_owned()
}

/// `raki` starts git without `GIT_DIR`, `GIT_WORK_TREE` and
/// `GIT_INDEX_FILE`: with the three set to paths that do not exist in the
/// environment of the call, `git ls-files` itself fails, and `source
/// relocate` still lists the tracked files of the source root and finds the
/// moved file.
#[test]
fn relocate_lists_tracked_files_without_the_git_variables_of_the_caller() {
    let ws = single_slice("git-env");
    ws.git_mv("docs/policy.md", "docs/moved.md");
    let missing = ws._tmp.0.join("no-such-git");
    let missing = missing.to_str().expect("utf-8 path");
    let env = [
        ("GIT_DIR", missing),
        ("GIT_WORK_TREE", missing),
        ("GIT_INDEX_FILE", missing),
    ];
    let mut git = Command::new("git");
    git.current_dir(&ws.root)
        .args(["ls-files", "-z", "--", "."]);
    for (key, value) in env {
        git.env(key, value);
    }
    let plain = git.output().expect("spawn git");
    assert!(
        !plain.status.success(),
        "git with the variables set must fail"
    );

    let r = ws.raki_in(&ws.root, &["source", "repin", SPEC], &env);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "source pol: docs/policy.md -> docs/moved.md\n");
}

/// The file name plays no part: the moved file under another name is found
/// by its pinned lines, and a tracked file with the old file name and other
/// content is no candidate.
#[test]
fn relocate_matches_the_pinned_lines_and_not_the_file_name() {
    let ws = single_slice("file-name");
    ws.git_mv("docs/policy.md", "handbook/refunds.txt");
    ws.write("other/policy.md", POLICY_EDITED);
    ws.write("docs/old/policy.md", OTHER);
    ws.git(&["add", "-A"]);
    let r = ws.raki(&["source", "repin", SPEC]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout,
        "source pol: docs/policy.md -> handbook/refunds.txt\n"
    );

    // Only files with the old name and other content: no match.
    ws.git(&["rm", "-q", "-f", "handbook/refunds.txt"]);
    let r = ws.raki(&["source", "repin", SPEC]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(r.stdout, "");
    assert!(r.stderr.contains("source pol: "), "{}", r.stderr);
}

/// The record of a stored relocation and of a stored repin has the keys of
/// a proposal and then `rewrite: source-lines`; its `verdict` is `ok` and it
/// has no `conflict` line.
#[test]
fn the_record_of_a_source_repair_has_verdict_ok_and_no_conflict_line() {
    let ws = single_slice("verdict");
    ws.git_mv("docs/policy.md", "docs/moved.md");
    let relocated = ws.raki(&["source", "repin", SPEC, "--write"]);
    assert_eq!(relocated.code, 0, "{}", relocated.stderr);
    let relocate_id = proposal_id(&relocated.stdout);

    ws.write(
        SPEC,
        &spec_text(&ws.pinned("pol", "docs/moved.md", "2..3"), "pol"),
    );
    ws.write("docs/moved.md", POLICY_EDITED);
    let repinned = ws.raki(&["source", "repin", "pol", "--spec", SPEC]);
    assert_eq!(repinned.code, 0, "{}", repinned.stderr);
    let repin_id = proposal_id(&repinned.stdout);

    let mut ids = vec![relocate_id, repin_id];
    ids.sort();
    assert_eq!(ws.proposal_ids(), ids);
    for id in &ids {
        let record =
            std::fs::read_to_string(ws.path(&format!(".hueraki/store/proposals/{id}.proposal")))
                .expect("record");
        let keys: Vec<&str> = record
            .lines()
            .map(|line| line.split_once(": ").expect("key: value").0)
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
                "created",
                "rewrite"
            ],
            "{record}"
        );
        assert!(record.contains("\nverdict: ok\n"), "{record}");
        assert!(
            !record.lines().any(|line| line.starts_with("conflict")),
            "{record}"
        );
    }
}

/// `--help` is answered before anything is read: with a spec that does not
/// exist, a source root that does not exist and a store under a regular
/// file, each form prints the help text of `raki --help`, exits 0 and
/// creates no file.
#[test]
fn source_help_is_printed_before_anything_is_read() {
    let ws = Workspace::new("help", true);
    ws.write("a-file", "x\n");
    let top = ws.raki(&["help", "source"]);
    assert_eq!(top.code, 0);
    let before = ws.files();
    let cases: &[&[&str]] = &[
        &["source", "repin", "specs/none.reqspec", "--help"],
        &[
            "source",
            "repin",
            "specs/none.reqspec",
            "--source-root",
            "no-such-root",
            "--write",
            "--store",
            "a-file/store",
            "--help",
        ],
        &[
            "source",
            "repin",
            "pol",
            "--spec",
            "specs/none.reqspec",
            "--source-root",
            "no-such-root",
            "--store",
            "a-file/store",
            "-h",
        ],
    ];
    for args in cases {
        let r = ws.raki(args);
        let shown = args.join(" ");
        assert_eq!(r.code, 0, "`{shown}`: {}", r.stderr);
        assert_eq!(r.stdout, top.stdout, "`{shown}`");
        assert_eq!(r.stderr, "", "`{shown}`");
        assert_eq!(ws.files(), before, "`{shown}` wrote");
    }
}

/// A spec that does not parse is exit 2 for both commands, with an empty
/// stdout; proposal files that cannot be written (the `proposals` path of
/// the store is a regular file) are exit 2 for `relocate --write` and for
/// `repin`, and no proposal is stored.
#[test]
fn source_exit_codes_65_for_a_spec_that_does_not_parse_and_73_for_unwritable_proposals() {
    let ws = single_slice("exit-codes");
    ws.write("specs/bad.reqspec", "module m\nrequirement ???\n");
    for args in [
        &["source", "repin", "specs/bad.reqspec"][..],
        &["source", "repin", "specs/bad.reqspec", "--write"][..],
        &["source", "repin", "pol", "--spec", "specs/bad.reqspec"][..],
    ] {
        let r = ws.raki(args);
        assert_eq!(r.code, 2, "{}: {}", args.join(" "), r.stderr);
        assert_eq!(r.stdout, "", "{}", args.join(" "));
    }

    ws.write(".hueraki/store/proposals", "not a directory\n");
    ws.git_mv("docs/policy.md", "docs/moved.md");
    let r = ws.raki(&["source", "repin", SPEC, "--write"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(!r.stdout.contains("proposal="), "{}", r.stdout);
    assert!(r.stderr.contains("no proposal was stored"), "{}", r.stderr);

    ws.write(
        SPEC,
        &spec_text(&ws.pinned("pol", "docs/moved.md", "2..3"), "pol"),
    );
    ws.write("docs/moved.md", POLICY_EDITED);
    let r = ws.raki(&["source", "repin", "pol", "--spec", SPEC]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(!r.stdout.contains("proposal="), "{}", r.stdout);
    assert_eq!(
        std::fs::read_to_string(ws.path(".hueraki/store/proposals")).expect("file"),
        "not a directory\n"
    );
    assert!(!ws.path(".hueraki/store/store.lock").exists());
}

/// The source root of a repair is that of `drift --from A --to B`: the nearest
/// ancestor of the spec with `.hueraki/` (here while the call runs in
/// `specs/`), else the working directory, else what `--source-root` names.
/// In each case `source repin` reads the cited lines where `drift --from A --to B`
/// verifies them, and a path that leaves the root is not read.
#[test]
fn source_repair_resolves_the_source_root_as_drift_snapshot_does() {
    // The ancestor with `.hueraki/`, from another working directory.
    let ws = single_slice("root-ancestor");
    let specs = ws.path("specs");
    let drift = ws.raki_in(
        &specs,
        &[
            "drift",
            "--from",
            "s.reqspec",
            "--to",
            "s.reqspec",
            "--format",
            "json",
        ],
        &[],
    );
    assert_eq!(drift.code, 0, "{}", drift.stderr);
    assert!(
        drift.stdout.contains("\"sources_verified\":1"),
        "{}",
        drift.stdout
    );
    let pin = ws.source_hash("docs/policy.md", "2..3");
    let repin = ws.raki_in(
        &specs,
        &["source", "repin", "pol", "--spec", "s.reqspec"],
        &[],
    );
    assert_eq!(repin.code, 0, "{}", repin.stderr);
    assert_eq!(
        repin.stdout,
        format!("source pol: docs/policy.md lines 2..3 hash {pin} unchanged\n")
    );
    ws.git_mv("docs/policy.md", "docs/moved.md");
    let relocate = ws.raki_in(&specs, &["source", "repin", "s.reqspec"], &[]);
    assert_eq!(relocate.code, 0, "{}", relocate.stderr);
    assert_eq!(
        relocate.stdout,
        "source pol: docs/policy.md -> docs/moved.md\n"
    );

    // No `.hueraki/` above the spec: the working directory.
    let plain = Workspace::new("root-cwd", false);
    plain.write("docs/policy.md", POLICY);
    let sources = plain.pinned("pol", "docs/policy.md", "2..3");
    plain.write(SPEC, &spec_text(&sources, "pol"));
    plain.git(&["add", "-A"]);
    let drift = plain.raki(&["drift", "--from", SPEC, "--to", SPEC, "--format", "json"]);
    assert_eq!(drift.code, 0, "{}", drift.stderr);
    assert!(
        drift.stdout.contains("\"sources_verified\":1"),
        "{}",
        drift.stdout
    );
    let repin = plain.raki(&["source", "repin", "pol", "--spec", SPEC]);
    assert_eq!(repin.code, 0, "{}", repin.stderr);
    assert!(repin.stdout.ends_with(" unchanged\n"), "{}", repin.stdout);
    // From `specs/` the cited path is not under the working directory.
    let from_specs = plain.raki_in(
        &plain.path("specs"),
        &["source", "repin", "pol", "--spec", "s.reqspec"],
        &[],
    );
    assert_eq!(from_specs.code, 2, "{}", from_specs.stderr);
    let drift = plain.raki_in(
        &plain.path("specs"),
        &["drift", "--from", "s.reqspec", "--to", "s.reqspec"],
        &[],
    );
    assert_eq!(drift.code, 2, "{}", drift.stderr);

    // `--source-root` names it: from `specs/`, `..` is the root again.
    let flagged = plain.raki_in(
        &plain.path("specs"),
        &[
            "source",
            "repin",
            "pol",
            "--spec",
            "s.reqspec",
            "--source-root",
            "..",
        ],
        &[],
    );
    assert_eq!(flagged.code, 0, "{}", flagged.stderr);
    assert!(
        flagged.stdout.ends_with(" unchanged\n"),
        "{}",
        flagged.stdout
    );
    let drift = plain.raki_in(
        &plain.path("specs"),
        &[
            "drift",
            "--from",
            "s.reqspec",
            "--to",
            "s.reqspec",
            "--source-root",
            "..",
        ],
        &[],
    );
    assert_eq!(drift.code, 0, "{}", drift.stderr);
}
