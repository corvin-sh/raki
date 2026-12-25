//! Process tests for `raki source repin` and `raki source repin`
//! (issue #187, ADR-0021): the repair of a pinned markdown source whose
//! file moved or whose cited lines were edited.
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! in a temporary git repository of its own. Break-it scenario T1 (move a
//! pinned markdown file) runs on two fixture slices: a spec with one pinned
//! source, and a spec where several aliases cite different line ranges of
//! the moved file.
//!
//! | Claim | Test |
//! |---|---|
//! | `claim_source_repin_needs_approved_proposal` | [`claim_source_repin_needs_approved_proposal_holds_for_relocate_and_repin`] |
//!
//! Same style as the sibling process tests: no external test crates, RAII
//! temp-dir guard.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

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
        let path = std::env::temp_dir().join(format!("raki-repair-{tag}-{pid}-{nanos}-{seq}"));
        std::fs::create_dir_all(&path).expect("temp dir create");
        TempDirGuard(path)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

const BY: &str = "al@example.com";
const SPEC: &str = "specs/s.reqspec";

const POLICY: &str = "# Policy\nReceipts are kept for seven years.\nRefunds need a receipt.\nA refund is paid in ten days.\nEnd.\n";
const POLICY_EDITED: &str = "# Policy\nReceipts are kept for two years.\nRefunds need a receipt.\nA refund is paid in ten days.\nEnd.\n";
const OTHER: &str = "# Other\nAn order has one buyer.\nEnd.\n";

/// A git work tree with `.hueraki/` (so it is the source root), in a temp
/// directory.
struct Workspace {
    _tmp: TempDirGuard,
    root: PathBuf,
}

impl Workspace {
    fn new(tag: &str) -> Self {
        let tmp = TempDirGuard::new(tag);
        let root = tmp.0.join("ws");
        std::fs::create_dir_all(root.join(".hueraki")).expect("mkdir .hueraki");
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

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path(rel)).unwrap_or_else(|err| panic!("read {rel}: {err}"))
    }

    /// `git <args>` in the workspace, without the variables that would
    /// point git at the repository the tests run in.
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

    /// `git mv` with the directory of the new path created first.
    fn git_mv(&self, from: &str, to: &str) {
        if let Some(parent) = self.path(to).parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        self.git(&["mv", from, to]);
    }

    fn raki(&self, args: &[&str]) -> Run {
        let output = raki_env::command()
            .current_dir(&self.root)
            .args(args)
            .output()
            .expect("spawn raki");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
            stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
        }
    }

    /// The digest `raki source hash` prints for `lines` of `file`.
    fn source_hash(&self, file: &str, lines: &str) -> String {
        let r = self.raki(&["source", "hash", file, "--lines", lines]);
        assert_eq!(r.code, 0, "source hash {file} {lines}: {}", r.stderr);
        r.stdout.trim_end().to_owned()
    }

    /// A `source` line pinned to what `file` holds now.
    fn pinned(&self, alias: &str, file: &str, lines: &str) -> String {
        let pin = self.source_hash(file, lines);
        format!("source {alias} = markdown(\"{file}\") lines {lines} hash \"{pin}\"\n")
    }

    fn drift(&self) -> Run {
        self.raki(&["drift", "--from", SPEC, "--to", SPEC, "--format", "json"])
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

    /// The ids of the proposals in the default store, sorted.
    fn proposals(&self) -> Vec<String> {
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

    fn proposal_file(&self, id: &str, suffix: &str) -> PathBuf {
        self.path(&format!(".hueraki/store/proposals/{id}.{suffix}"))
    }

    /// `approve` of `id`: the approval token.
    fn approve(&self, id: &str) -> String {
        let r = self.raki(&["approve", "--proposal", id, "--by", BY]);
        assert_eq!(r.code, 0, "approve: {}", r.stderr);
        r.stdout.lines().next().expect("token line").to_owned()
    }

    fn apply(&self, id: &str, token: &str) -> Run {
        self.raki(&["apply", "--proposal", id, "--token", token])
    }

    /// Put a lock file in the store directory that a running process holds:
    /// this test process, which is not the `raki` under test.
    fn hold_lock(&self) {
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let content = format!(
            "pid: {}\nstarted: {started}\nholder: raki other-session\n",
            std::process::id()
        );
        std::fs::create_dir_all(self.path(".hueraki/store")).expect("mkdir store");
        std::fs::write(self.path(".hueraki/store/store.lock"), content).expect("write lock");
    }
}

/// A spec whose declarations are `sources` and whose one claim cites
/// `cited`.
fn spec_text(sources: &str, cited: &str) -> String {
    format!(
        "module m\n\
person al {{\n  email = \"al@example.com\"\n}}\n\
priority P0 = 0\n\
{sources}\
requirement keep\n  owner al\n  priority P0\n  source {cited}\n{{\n  subject s.t\n  must x.y == 1\n}}\n"
    )
}

/// The proposal id of the `proposal=` line of `stdout`.
fn proposal_id(stdout: &str) -> String {
    let id = stdout
        .lines()
        .find_map(|line| line.strip_prefix("proposal="))
        .unwrap_or_else(|| panic!("no proposal= line in: {stdout}"));
    assert!(id.starts_with("prop-") && id.len() == 37, "{id}");
    id.to_owned()
}

/// Slice 1: one pinned source, lines 2..3 of `docs/policy.md`. Everything
/// is tracked.
fn single_slice(tag: &str) -> Workspace {
    let ws = Workspace::new(tag);
    ws.write("docs/policy.md", POLICY);
    let sources = ws.pinned("pol", "docs/policy.md", "2..3");
    ws.write(SPEC, &spec_text(&sources, "pol"));
    ws.git(&["add", "-A"]);
    ws
}

/// Slice 2: three aliases cite different line ranges of `docs/policy.md`,
/// one alias cites another pinned file that stays, and one unpinned alias
/// cites the policy too.
fn multi_slice(tag: &str) -> Workspace {
    let ws = Workspace::new(tag);
    ws.write("docs/policy.md", POLICY);
    ws.write("docs/other.md", OTHER);
    let mut sources = ws.pinned("receipts", "docs/policy.md", "2..2");
    sources.push_str(&ws.pinned("refunds", "docs/policy.md", "3..4"));
    sources.push_str(&ws.pinned("orders", "docs/other.md", "2..2"));
    sources.push_str(&ws.pinned("whole", "docs/policy.md", "1..5"));
    sources.push_str("source loose = markdown(\"docs/policy.md\") lines 1..1\n");
    ws.write(SPEC, &spec_text(&sources, "receipts"));
    ws.git(&["add", "-A"]);
    ws
}

// ---------------------------------------------------------------------------
// Break-it scenario T1: move a pinned markdown file
// ---------------------------------------------------------------------------

/// T1 on slice 1. After `git mv` of the cited file `drift --from A --to B` exits
/// 2; `source repin` prints the new path and writes nothing;
/// `--write` stores one proposal and leaves the spec; `approve` and `apply`
/// write the spec with only the path string replaced, and `drift --from A --to B`
/// verifies the source again.
#[test]
fn t1_moved_file_is_relocated_through_a_proposal_single_source_slice() {
    let ws = single_slice("t1-single");
    assert_eq!(ws.drift().code, 0);
    ws.git_mv("docs/policy.md", "docs/moved/policy v2.md");

    let broken = ws.drift();
    assert_eq!(broken.code, 2, "{}", broken.stderr);
    assert!(
        broken.stderr.contains("is missing under the source root"),
        "{}",
        broken.stderr
    );

    let spec_before = ws.read(SPEC);
    let files_before = ws.files();
    let found = ws.raki(&["source", "repin", SPEC]);
    assert_eq!(found.code, 0, "{}", found.stderr);
    assert_eq!(
        found.stdout,
        "source pol: docs/policy.md -> docs/moved/policy v2.md\n"
    );
    assert_eq!(ws.files(), files_before, "relocate without --write wrote");

    let stored = ws.raki(&["source", "repin", SPEC, "--write"]);
    assert_eq!(stored.code, 0, "{}", stored.stderr);
    assert!(
        stored
            .stdout
            .starts_with("source pol: docs/policy.md -> docs/moved/policy v2.md\nproposal=prop-"),
        "{}",
        stored.stdout
    );
    assert!(
        stored.stdout.ends_with("next=approve\n"),
        "{}",
        stored.stdout
    );
    let id = proposal_id(&stored.stdout);
    assert_eq!(ws.proposals(), vec![id.clone()]);
    assert_eq!(ws.read(SPEC), spec_before, "--write changed the spec");
    assert!(!ws.path(".hueraki/store/store.lock").exists());
    assert_eq!(
        std::fs::read_to_string(ws.proposal_file(&id, "fragment")).expect("edits"),
        "path pol docs/moved/policy v2.md\n"
    );
    let record = std::fs::read_to_string(ws.proposal_file(&id, "proposal")).expect("record");
    assert!(record.ends_with("\nrewrite: source-lines\n"), "{record}");
    // The spec is still broken: nothing but `apply` repairs it.
    assert_eq!(ws.drift().code, 2);

    let token = ws.approve(&id);
    assert_eq!(ws.read(SPEC), spec_before, "approve changed the spec");
    let applied = ws.apply(&id, &token);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    let spec_after = ws.read(SPEC);
    assert_eq!(
        spec_after,
        spec_before.replace(
            "markdown(\"docs/policy.md\")",
            "markdown(\"docs/moved/policy v2.md\")"
        ),
        "only the path string of the source line changes"
    );
    assert_ne!(spec_after, spec_before);

    let repaired = ws.drift();
    assert_eq!(repaired.code, 0, "{}", repaired.stderr);
    assert!(
        repaired.stdout.contains("\"sources_verified\":1"),
        "{}",
        repaired.stdout
    );
    // Nothing is left to relocate.
    let again = ws.raki(&["source", "repin", SPEC, "--write"]);
    assert_eq!(
        (again.code, again.stdout.as_str()),
        (0, ""),
        "{}",
        again.stderr
    );
    assert_eq!(ws.proposals(), vec![id]);
}

/// T1 on slice 2: several aliases cite different line ranges of the moved
/// file. Each is relocated to the same new path by its own range and pin,
/// in one proposal; the pinned source of a file that stayed and the
/// unpinned source are not touched.
#[test]
fn t1_moved_file_is_relocated_through_a_proposal_multi_alias_slice() {
    let ws = multi_slice("t1-multi");
    assert_eq!(ws.drift().code, 0);
    ws.git_mv("docs/policy.md", "handbook/refund-policy.md");

    let broken = ws.drift();
    assert_eq!(broken.code, 2, "{}", broken.stderr);
    assert!(
        broken.stderr.contains("is missing under the source root"),
        "{}",
        broken.stderr
    );
    for alias in ["receipts", "refunds", "whole"] {
        assert!(
            broken.stderr.contains(&format!("source {alias}: ")),
            "{}",
            broken.stderr
        );
    }

    let spec_before = ws.read(SPEC);
    let files_before = ws.files();
    let found = ws.raki(&["source", "repin", SPEC]);
    assert_eq!(found.code, 0, "{}", found.stderr);
    assert_eq!(
        found.stdout,
        "source receipts: docs/policy.md -> handbook/refund-policy.md\n\
source refunds: docs/policy.md -> handbook/refund-policy.md\n\
source whole: docs/policy.md -> handbook/refund-policy.md\n"
    );
    assert_eq!(ws.files(), files_before, "relocate without --write wrote");

    let stored = ws.raki(&["source", "repin", "--write", SPEC]);
    assert_eq!(stored.code, 0, "{}", stored.stderr);
    let id = proposal_id(&stored.stdout);
    assert_eq!(
        ws.proposals(),
        vec![id.clone()],
        "one proposal for the call"
    );
    assert_eq!(ws.read(SPEC), spec_before);
    assert_eq!(
        std::fs::read_to_string(ws.proposal_file(&id, "fragment")).expect("edits"),
        "path receipts handbook/refund-policy.md\n\
path refunds handbook/refund-policy.md\n\
path whole handbook/refund-policy.md\n"
    );

    let token = ws.approve(&id);
    let applied = ws.apply(&id, &token);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    let spec_after = ws.read(SPEC);
    // Line by line: the three pinned lines get the new path string and keep
    // alias, range and pin; every other line is the same bytes.
    let before: Vec<&str> = spec_before.split_inclusive('\n').collect();
    let after: Vec<&str> = spec_after.split_inclusive('\n').collect();
    assert_eq!(before.len(), after.len());
    let mut changed = 0;
    for (old, new) in before.iter().zip(&after) {
        let relocated = ["receipts", "refunds", "whole"]
            .iter()
            .any(|alias| old.starts_with(&format!("source {alias} = ")));
        if relocated {
            changed += 1;
            assert_eq!(
                *new,
                old.replace("\"docs/policy.md\"", "\"handbook/refund-policy.md\"")
            );
        } else {
            assert_eq!(new, old);
        }
    }
    assert_eq!(changed, 3);
    assert!(spec_after.contains("source loose = markdown(\"docs/policy.md\") lines 1..1\n"));
    assert!(spec_after.contains("source orders = markdown(\"docs/other.md\") lines 2..2 hash \""));

    let repaired = ws.drift();
    assert_eq!(repaired.code, 0, "{}", repaired.stderr);
    assert!(
        repaired.stdout.contains("\"sources_verified\":4"),
        "{}",
        repaired.stdout
    );
}

// ---------------------------------------------------------------------------
// claim_source_repin_needs_approved_proposal
// ---------------------------------------------------------------------------

/// `claim_source_repin_needs_approved_proposal`: a `source repin` or
/// `source repin` call leaves the spec file unchanged, and so does every
/// refused `apply`; only `apply` of the approved proposal writes it. The
/// spec bytes are compared after every step, on both slices.
#[test]
fn claim_source_repin_needs_approved_proposal_holds_for_relocate_and_repin() {
    for multi in [false, true] {
        let ws = if multi {
            multi_slice("claim-multi")
        } else {
            single_slice("claim-single")
        };
        let moved_alias = if multi { "refunds" } else { "pol" };
        ws.git_mv("docs/policy.md", "docs/policy-2027.md");
        let original = std::fs::read(ws.path(SPEC)).expect("spec bytes");
        let unchanged = |step: &str| {
            assert_eq!(
                std::fs::read(ws.path(SPEC)).expect("spec bytes"),
                original,
                "the spec changed after {step} (multi={multi})"
            );
        };

        assert_eq!(ws.raki(&["source", "repin", SPEC]).code, 0);
        unchanged("source repin");
        assert!(ws.proposals().is_empty(), "relocate without --write stored");

        let stored = ws.raki(&["source", "repin", SPEC, "--write"]);
        assert_eq!(stored.code, 0, "{}", stored.stderr);
        unchanged("source repin --write");
        let id = proposal_id(&stored.stdout);

        // `repin` of a source whose file is missing is refused; of a source
        // whose file is there and current it stores nothing.
        let refused = ws.raki(&["source", "repin", moved_alias, "--spec", SPEC]);
        assert_eq!(refused.code, 2, "{}", refused.stderr);
        unchanged("a refused source repin");

        // `apply` of the pending proposal: not approved.
        let wrong = format!("appr-{}", "0".repeat(64));
        let pending = ws.apply(&id, &wrong);
        assert_eq!(pending.code, 2, "{}", pending.stderr);
        assert!(
            pending.stderr.contains("is not approved"),
            "{}",
            pending.stderr
        );
        unchanged("apply of an unapproved proposal");

        let files_before_approve = ws.files();
        let token = ws.approve(&id);
        unchanged("approve");

        // `apply` with a token that is not the approval token.
        let files_approved = ws.files();
        let refused = ws.apply(&id, &wrong);
        assert_eq!(refused.code, 2, "{}", refused.stderr);
        assert!(
            refused.stderr.contains("not the approval token"),
            "{}",
            refused.stderr
        );
        unchanged("apply with a wrong token");
        assert_eq!(ws.files(), files_approved, "a refused apply wrote a file");
        assert_ne!(files_approved, files_before_approve);

        // The approved proposal with its token: the one write of the spec.
        let applied = ws.apply(&id, &token);
        assert_eq!(applied.code, 0, "{}", applied.stderr);
        let relocated = std::fs::read(ws.path(SPEC)).expect("spec bytes");
        assert_ne!(relocated, original, "apply did not write the spec");
        assert_eq!(ws.drift().code, 0);

        // A second apply of the same proposal does not write again.
        let second = ws.apply(&id, &token);
        assert_eq!(second.code, 2, "{}", second.stderr);
        assert!(second.stderr.contains("is applied"), "{}", second.stderr);
        assert_eq!(std::fs::read(ws.path(SPEC)).expect("spec bytes"), relocated);

        // `repin` after an edit of the cited lines: a proposal, no write.
        ws.write("docs/policy-2027.md", POLICY_EDITED);
        let repin_alias = if multi { "receipts" } else { "pol" };
        let repin = ws.raki(&["source", "repin", repin_alias, "--spec", SPEC]);
        assert_eq!(repin.code, 0, "{}", repin.stderr);
        assert_eq!(
            std::fs::read(ws.path(SPEC)).expect("spec bytes"),
            relocated,
            "source repin changed the spec"
        );
        let repin_id = proposal_id(&repin.stdout);
        let pending = ws.apply(&repin_id, &token);
        assert_eq!(pending.code, 2, "{}", pending.stderr);
        assert_eq!(std::fs::read(ws.path(SPEC)).expect("spec bytes"), relocated);
        let repin_token = ws.approve(&repin_id);
        assert_eq!(std::fs::read(ws.path(SPEC)).expect("spec bytes"), relocated);
        assert_eq!(ws.apply(&repin_id, &repin_token).code, 0);
        assert_ne!(std::fs::read(ws.path(SPEC)).expect("spec bytes"), relocated);
    }
}

/// A spec that changed after the proposal was stored is exit 2 at
/// `apply`, with the spec as it is and the proposal not consumed: the same
/// token applies once the spec has the recorded bytes again.
#[test]
fn apply_of_a_relocation_refuses_a_changed_spec_and_does_not_consume_the_proposal() {
    let ws = single_slice("changed-spec");
    ws.git_mv("docs/policy.md", "docs/p2.md");
    let original = ws.read(SPEC);
    let stored = ws.raki(&["source", "repin", SPEC, "--write"]);
    let id = proposal_id(&stored.stdout);
    let token = ws.approve(&id);

    let edited = format!("{original}# a note\n");
    ws.write(SPEC, &edited);
    let refused = ws.apply(&id, &token);
    assert_eq!(refused.code, 2, "{}", refused.stderr);
    assert_eq!(ws.read(SPEC), edited);
    assert!(!ws.proposal_file(&id, "applied").exists(), "consumed");
    // `approve` of a new proposal for the changed spec is the way on; the
    // old proposal applies only to the bytes it was stored for.
    ws.write(SPEC, &original);
    let applied = ws.apply(&id, &token);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    assert!(ws.proposal_file(&id, "applied").exists());
    assert_eq!(ws.drift().code, 0);
}

/// An edits file that was changed after `propose` no longer has the
/// recorded digest: `apply` exits 2 and writes nothing.
#[test]
fn apply_of_a_relocation_refuses_a_changed_edits_file() {
    let ws = single_slice("changed-bytes");
    ws.write("docs/decoy.md", OTHER);
    ws.git(&["add", "-A"]);
    ws.git_mv("docs/policy.md", "docs/p2.md");
    let original = ws.read(SPEC);
    let stored = ws.raki(&["source", "repin", SPEC, "--write"]);
    let id = proposal_id(&stored.stdout);
    let token = ws.approve(&id);
    std::fs::write(
        ws.proposal_file(&id, "fragment"),
        "path pol docs/decoy.md\n",
    )
    .expect("edit");
    let refused = ws.apply(&id, &token);
    assert_eq!(refused.code, 2, "{}", refused.stderr);
    assert_eq!(ws.read(SPEC), original);
    assert!(!ws.proposal_file(&id, "applied").exists());
}

// ---------------------------------------------------------------------------
// relocate: no match, several matches, untracked files
// ---------------------------------------------------------------------------

/// No tracked file has the pinned lines: exit 2, the alias on stderr,
/// nothing on stdout and no proposal with `--write`. An untracked copy of
/// the file is never offered.
#[test]
fn relocate_without_a_match_fails_and_never_offers_an_untracked_file() {
    let ws = single_slice("no-match");
    ws.git(&["rm", "-q", "--cached", "docs/policy.md"]);
    std::fs::rename(ws.path("docs/policy.md"), ws.path("docs/untracked.md")).expect("rename");
    let files_before = ws.files();
    for args in [
        &["source", "repin", SPEC][..],
        &["source", "repin", SPEC, "--write"][..],
    ] {
        let r = ws.raki(args);
        assert_eq!(r.code, 2, "{}", r.stderr);
        assert_eq!(r.stdout, "");
        assert!(r.stderr.contains("source pol: "), "{}", r.stderr);
        assert!(r.stderr.contains("no tracked file"), "{}", r.stderr);
        assert!(!r.stderr.contains("untracked.md"), "{}", r.stderr);
        assert_eq!(ws.files(), files_before, "a failed relocate wrote");
    }
    // Once git tracks the file it is found.
    ws.git(&["add", "docs/untracked.md"]);
    let found = ws.raki(&["source", "repin", SPEC]);
    assert_eq!(
        (found.code, found.stdout.as_str()),
        (0, "source pol: docs/policy.md -> docs/untracked.md\n"),
        "{}",
        found.stderr
    );
}

/// A moved file whose cited lines were also edited has no match: the pin is
/// the identity of the lines, not the file name.
#[test]
fn relocate_does_not_match_a_file_whose_cited_lines_changed() {
    let ws = single_slice("moved-and-edited");
    ws.git_mv("docs/policy.md", "docs/p2.md");
    ws.write("docs/p2.md", POLICY_EDITED);
    ws.git(&["add", "-A"]);
    let r = ws.raki(&["source", "repin", SPEC, "--write"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(r.stdout, "");
    assert!(r.stderr.contains("source pol: "), "{}", r.stderr);
    assert!(ws.proposals().is_empty());
}

/// Two tracked files have the pinned lines: exit 2, the alias and every
/// candidate on stderr, none chosen, and with `--write` no proposal at all,
/// also not for a source of the same spec that has one match.
#[test]
fn relocate_with_several_matches_names_every_candidate_and_chooses_none() {
    let ws = Workspace::new("ambiguous");
    ws.write("docs/policy.md", POLICY);
    ws.write("docs/other.md", OTHER);
    let mut sources = ws.pinned("pol", "docs/policy.md", "2..3");
    sources.push_str(&ws.pinned("orders", "docs/other.md", "2..2"));
    ws.write(SPEC, &spec_text(&sources, "pol"));
    ws.git(&["add", "-A"]);
    ws.git_mv("docs/policy.md", "a/policy.md");
    ws.git_mv("docs/other.md", "a/other.md");
    ws.write("b/copy.md", POLICY);
    ws.git(&["add", "-A"]);
    let spec_before = ws.read(SPEC);
    let files_before = ws.files();

    for args in [
        &["source", "repin", SPEC][..],
        &["source", "repin", SPEC, "--write"][..],
    ] {
        let r = ws.raki(args);
        assert_eq!(r.code, 2, "{}", r.stderr);
        // The source with one match is printed; the ambiguous one is not.
        assert_eq!(r.stdout, "source orders: docs/other.md -> a/other.md\n");
        let line = r
            .stderr
            .lines()
            .find(|line| line.contains("source pol: "))
            .unwrap_or_else(|| panic!("no line for pol: {}", r.stderr));
        assert!(line.contains("a/policy.md, b/copy.md"), "{line}");
        assert!(line.contains("none was chosen"), "{line}");
        assert_eq!(ws.files(), files_before, "an ambiguous relocate wrote");
    }
    assert!(ws.proposals().is_empty());
    assert_eq!(ws.read(SPEC), spec_before);
}

/// A spec with no missing pinned source: exit 0, nothing on stdout, and no
/// file created, with and without `--write`. An unpinned source whose file
/// is missing is not looked at.
#[test]
fn relocate_with_nothing_missing_exits_0_and_proposes_nothing() {
    let ws = Workspace::new("nothing-missing");
    ws.write("docs/policy.md", POLICY);
    let mut sources = ws.pinned("pol", "docs/policy.md", "2..3");
    sources.push_str("source gone = markdown(\"docs/gone.md\") lines 1..2\n");
    ws.write(SPEC, &spec_text(&sources, "pol"));
    ws.git(&["add", "-A"]);
    let files_before = ws.files();
    for args in [
        &["source", "repin", SPEC][..],
        &["source", "repin", SPEC, "--write"][..],
        &["source", "repin", SPEC, "--write", "--store", "elsewhere"][..],
    ] {
        let r = ws.raki(args);
        assert_eq!((r.code, r.stdout.as_str()), (0, ""), "{}", r.stderr);
        assert_eq!(ws.files(), files_before);
    }
}

/// `--source-root` and `--store`: the root that paths resolve against and
/// the store the proposal goes to are the ones named.
#[test]
fn relocate_takes_the_source_root_and_the_store_from_its_flags() {
    let ws = Workspace::new("flags");
    ws.write("tree/docs/policy.md", POLICY);
    let pin = ws.source_hash("tree/docs/policy.md", "2..3");
    let sources = format!("source pol = markdown(\"docs/policy.md\") lines 2..3 hash \"{pin}\"\n");
    ws.write(SPEC, &spec_text(&sources, "pol"));
    ws.git(&["add", "-A"]);
    ws.git_mv("tree/docs/policy.md", "tree/kept/policy.md");
    // A copy outside the root is not a candidate.
    ws.write("outside/policy.md", POLICY);
    ws.git(&["add", "-A"]);

    let r = ws.raki(&[
        "source",
        "repin",
        SPEC,
        "--source-root",
        "tree",
        "--write",
        "--store",
        "st",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout
            .starts_with("source pol: docs/policy.md -> kept/policy.md\n"),
        "{}",
        r.stdout
    );
    let id = proposal_id(&r.stdout);
    assert!(ws.path(&format!("st/proposals/{id}.proposal")).is_file());
    assert!(!ws.path(".hueraki/store").exists());
}

// ---------------------------------------------------------------------------
// store.lock
// ---------------------------------------------------------------------------

/// While a running process holds `store.lock`, `source repin --write`
/// and `source repin` exit 2 and store nothing; the spec is unchanged.
/// `source repin` without `--write` takes no lock.
#[test]
fn a_held_store_lock_refuses_the_two_writes_with_exit_75() {
    let ws = multi_slice("busy");
    ws.git_mv("docs/policy.md", "docs/p2.md");
    ws.write("docs/other.md", "# Other\nAn order has two buyers.\nEnd.\n");
    let spec_before = ws.read(SPEC);
    ws.hold_lock();
    let files_before = ws.files();

    let read_only = ws.raki(&["source", "repin", SPEC]);
    assert_eq!(read_only.code, 0, "{}", read_only.stderr);

    for args in [
        &["source", "repin", SPEC, "--write"][..],
        &["source", "repin", "orders", "--spec", SPEC][..],
    ] {
        let r = ws.raki(args);
        assert_eq!(r.code, 2, "{}: {}", args.join(" "), r.stderr);
        assert!(r.stderr.contains("store.lock"), "{}", r.stderr);
        assert!(!r.stdout.contains("proposal="), "{}", r.stdout);
        assert_eq!(ws.files(), files_before, "a locked call wrote");
    }
    assert!(ws.proposals().is_empty());
    assert_eq!(ws.read(SPEC), spec_before);

    std::fs::remove_file(ws.path(".hueraki/store/store.lock")).expect("release");
    let r = ws.raki(&["source", "repin", "orders", "--spec", SPEC]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(!ws.path(".hueraki/store/store.lock").exists());
}

// ---------------------------------------------------------------------------
// repin
// ---------------------------------------------------------------------------

/// Repin end to end: after an edit of the cited lines `drift --from A --to B`
/// exits 1; `source repin` prints the old and the new digest and stores one
/// proposal; after `approve` and `apply` the spec carries the digest
/// `raki source hash` prints, with only the 16 hex digits of that `hash`
/// clause replaced, and `drift --from A --to B` exits 0.
#[test]
fn repin_replaces_the_pin_of_an_edited_source_through_a_proposal() {
    let ws = multi_slice("repin");
    let old = ws.source_hash("docs/policy.md", "2..2");

    // A pin that is current: exit 0, no proposal, no file.
    let files_before = ws.files();
    let current = ws.raki(&["source", "repin", "receipts", "--spec", SPEC]);
    assert_eq!(current.code, 0, "{}", current.stderr);
    assert_eq!(
        current.stdout,
        format!("source receipts: docs/policy.md lines 2..2 hash {old} unchanged\n")
    );
    assert_eq!(ws.files(), files_before);

    ws.write("docs/policy.md", POLICY_EDITED);
    let drifted = ws.drift();
    assert_eq!(drifted.code, 1, "{}", drifted.stderr);
    let new = ws.source_hash("docs/policy.md", "2..2");
    assert_ne!(new, old);

    let spec_before = ws.read(SPEC);
    let repin = ws.raki(&["source", "repin", "receipts", "--spec", SPEC]);
    assert_eq!(repin.code, 0, "{}", repin.stderr);
    assert!(
        repin.stdout.starts_with(&format!(
            "source receipts: docs/policy.md lines 2..2 hash {old} -> {new}\nproposal=prop-"
        )),
        "{}",
        repin.stdout
    );
    let id = proposal_id(&repin.stdout);
    assert_eq!(ws.proposals(), vec![id.clone()]);
    assert_eq!(ws.read(SPEC), spec_before, "repin changed the spec");
    assert_eq!(
        std::fs::read_to_string(ws.proposal_file(&id, "fragment")).expect("edits"),
        format!("hash receipts {new}\n")
    );
    assert_eq!(ws.drift().code, 1, "the spec is repaired by apply only");

    let token = ws.approve(&id);
    let applied = ws.apply(&id, &token);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    let old_line =
        format!("source receipts = markdown(\"docs/policy.md\") lines 2..2 hash \"{old}\"\n");
    let new_line =
        format!("source receipts = markdown(\"docs/policy.md\") lines 2..2 hash \"{new}\"\n");
    assert_eq!(spec_before.matches(&old_line).count(), 1);
    assert_eq!(ws.read(SPEC), spec_before.replace(&old_line, &new_line));

    // `whole` cites the edited line too and is still pinned to the old
    // text: repin is per alias.
    assert_eq!(ws.drift().code, 1);
    let whole = ws.raki(&["source", "repin", "--spec", SPEC, "whole"]);
    assert_eq!(whole.code, 0, "{}", whole.stderr);
    let whole_id = proposal_id(&whole.stdout);
    let whole_token = ws.approve(&whole_id);
    assert_eq!(ws.apply(&whole_id, &whole_token).code, 0);
    let repaired = ws.drift();
    assert_eq!(repaired.code, 0, "{}", repaired.stderr);
    assert!(
        repaired.stdout.contains("\"sources_verified\":4"),
        "{}",
        repaired.stdout
    );
    assert!(ws.read(SPEC).contains(&format!(
        "lines 1..5 hash \"{}\"",
        ws.source_hash("docs/policy.md", "1..5")
    )));
}

/// Every refusal of `source repin` is one stderr line that names the alias,
/// with empty stdout, no proposal and the spec unchanged. A file that is
/// missing, outside the source root or not a regular file is exit 2; an
/// alias that is not a pinned markdown source, and a line range that is not
/// in the file, are exit 2.
#[test]
fn repin_refuses_with_one_line_that_names_the_alias() {
    let ws = Workspace::new("repin-refused");
    ws.write("docs/policy.md", POLICY);
    ws.write("docs/short.md", POLICY);
    ws.write("docs/gone.md", POLICY);
    ws.write("docs/dir.md", POLICY);
    std::fs::write(ws.root.parent().expect("tmp").join("outside.md"), POLICY).expect("outside");
    let mut sources = ws.pinned("pol", "docs/policy.md", "2..3");
    sources.push_str(&ws.pinned("short", "docs/short.md", "4..5"));
    sources.push_str(&ws.pinned("gone", "docs/gone.md", "2..3"));
    sources.push_str(&ws.pinned("dir", "docs/dir.md", "2..3"));
    sources.push_str(&ws.pinned("outside", "../outside.md", "2..3"));
    sources.push_str("source loose = markdown(\"docs/policy.md\") lines 1..1\n");
    sources.push_str("source paper = pdf(\"docs/paper.pdf\") page 2\n");
    ws.write(SPEC, &spec_text(&sources, "pol"));
    ws.git(&["add", "-A"]);
    ws.write("docs/short.md", "# Policy\nshort now\n");
    std::fs::remove_file(ws.path("docs/gone.md")).expect("rm");
    std::fs::remove_file(ws.path("docs/dir.md")).expect("rm");
    std::fs::create_dir(ws.path("docs/dir.md")).expect("mkdir");
    let files_before = ws.files();

    for (alias, code) in [
        ("nobody", 2),
        ("loose", 2),
        ("paper", 2),
        ("short", 2),
        ("gone", 2),
        ("dir", 2),
        ("outside", 2),
    ] {
        let r = ws.raki(&["source", "repin", alias, "--spec", SPEC]);
        assert_eq!(r.code, code, "{alias}: {}", r.stderr);
        assert_eq!(r.stdout, "", "{alias}");
        let lines: Vec<&str> = r.stderr.lines().collect();
        assert_eq!(lines.len(), 1, "{alias}: {}", r.stderr);
        assert!(
            lines[0].starts_with(&format!("raki source repin: source {alias}")),
            "{alias}: {}",
            r.stderr
        );
        assert_eq!(ws.files(), files_before, "{alias}: a refused repin wrote");
    }
    assert!(ws.proposals().is_empty());

    // A spec that cannot be read is exit 2 as well.
    let r = ws.raki(&["source", "repin", "pol", "--spec", "specs/none.reqspec"]);
    assert_eq!((r.code, r.stdout.as_str()), (2, ""), "{}", r.stderr);
}

// ---------------------------------------------------------------------------
// Arguments, help, and the commands that were there before
// ---------------------------------------------------------------------------

/// Usage errors of `raki source` exit 2 with empty stdout and create no
/// file.
#[test]
fn source_usage_errors_exit_2_with_an_empty_stdout() {
    let ws = single_slice("usage");
    ws.git_mv("docs/policy.md", "docs/p2.md");
    let files_before = ws.files();
    let cases: &[&[&str]] = &[
        &["source"],
        &["source", "move"],
        &["source", "repin"],
        &["source", "repin", "--write"],
        &["source", "repin", SPEC, "--bogus"],
        &["source", "repin", SPEC, "--format", "json"],
        &["source", "repin", SPEC, "--write", "--write"],
        &["source", "repin", SPEC, "--source-root"],
        &[
            "source",
            "repin",
            SPEC,
            "--source-root",
            ".",
            "--source-root",
            ".",
        ],
        &[
            "source", "repin", SPEC, "--write", "--store", "a", "--store", "b",
        ],
        &["source", "repin", SPEC, "--store", "st"],
        &["source", "repin", SPEC, "--write", "--store=st"],
        &["source", "repin", SPEC, "extra"],
        &["source", "repin"],
        &["source", "repin", "--spec", SPEC],
        &["source", "repin", "pol", "--spec"],
        &["source", "repin", "pol", "--spec", SPEC, "--spec", SPEC],
        &["source", "repin", "pol", "--spec", SPEC, "--write"],
        &["source", "repin", "pol", "--spec", SPEC, "--bogus"],
        &[
            "source", "repin", "pol", "--spec", SPEC, "--store", "a", "--store", "b",
        ],
        &["source", "repin", "pol", "--spec", SPEC, "extra"],
    ];
    for args in cases {
        let r = ws.raki(args);
        let shown = args.join(" ");
        assert_eq!(r.code, 2, "`{shown}`: {}", r.stderr);
        assert_eq!(r.stdout, "", "`{shown}`");
        assert!(
            r.stderr.contains("raki source repin <spec>"),
            "`{shown}`: {}",
            r.stderr
        );
        assert_eq!(ws.files(), files_before, "`{shown}` wrote");
    }
}

/// `--help` of the two commands prints the help text, exits 0 and creates
/// no file, also when the other arguments would store a proposal.
#[test]
fn source_help_prints_help_and_creates_no_file() {
    let ws = single_slice("help");
    ws.git_mv("docs/policy.md", "docs/p2.md");
    let files_before = ws.files();
    let top = ws.raki(&["help", "source"]);
    assert_eq!(top.code, 0);
    let page = ws.raki(&["help", "source"]);
    assert_eq!(page.code, 0);
    for needle in [
        "source repin <spec> [--source-root <dir>] [--write [--store <dir>]]",
        "source repin <alias> --spec <path> [--source-root <dir>] [--store <dir>]",
        "source hash <file> --lines <a>..<b>",
    ] {
        assert!(page.stdout.contains(needle), "help lacks `{needle}`");
    }
    let cases: &[&[&str]] = &[
        &["source", "repin", "--help"],
        &["source", "repin", "--help"],
        &["source", "repin", SPEC, "--write", "--help"],
        &["source", "repin", "pol", "--spec", SPEC, "-h"],
        &["source", "--help"],
    ];
    for args in cases {
        let r = ws.raki(args);
        let shown = args.join(" ");
        assert_eq!(r.code, 0, "`{shown}`: {}", r.stderr);
        assert_eq!(r.stdout, top.stdout, "`{shown}`");
        assert_eq!(ws.files(), files_before, "`{shown}` wrote");
    }
}

/// `raki source hash` is what it was: the digest on stdout, exit 2 for a
/// bad argument.
#[test]
fn source_hash_behaves_as_before() {
    let ws = single_slice("source hash");
    let r = ws.raki(&["source", "hash", "docs/policy.md", "--lines", "2..3"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let digest = r.stdout.trim_end();
    assert_eq!(r.stdout, format!("{digest}\n"));
    assert!(digest.len() == 16 && digest.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(ws.read(SPEC).contains(&format!("hash \"{digest}\"")));
    let bad = ws.raki(&["source", "hash", "docs/policy.md"]);
    assert_eq!((bad.code, bad.stdout.as_str()), (2, ""));
    let missing = ws.raki(&["source", "hash", "docs/none.md", "--lines", "1..1"]);
    assert_eq!((missing.code, missing.stdout.as_str()), (2, ""));
}

/// A proposal of `propose --record` has no `rewrite` line, before and after
/// a source repair in the same store, and applies to the spec followed by
/// the fragment, byte for byte.
#[test]
fn a_fragment_proposal_is_stored_and_applied_as_before() {
    let ws = single_slice("fragment");
    ws.git_mv("docs/policy.md", "docs/p2.md");
    let stored = ws.raki(&["source", "repin", SPEC, "--write"]);
    let repair = proposal_id(&stored.stdout);
    let token = ws.approve(&repair);
    assert_eq!(ws.apply(&repair, &token).code, 0);

    let fragment = "\nrequirement more\n  owner al\n  priority P0\n  source pol\n{\n  subject s.u\n  must x.z == 2\n}\n";
    ws.write("fragment.reqspec", fragment);
    let before = ws.read(SPEC);
    let proposed = ws.raki(&["propose", SPEC, "--claims", "fragment.reqspec", "--record"]);
    assert_eq!(proposed.code, 0, "{}", proposed.stderr);
    let id = proposal_id(&proposed.stdout);
    let record = std::fs::read_to_string(ws.proposal_file(&id, "proposal")).expect("record");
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
            "created"
        ]
    );
    assert_eq!(
        std::fs::read_to_string(ws.proposal_file(&id, "fragment")).expect("fragment"),
        fragment
    );
    let token = ws.approve(&id);
    let applied = ws.apply(&id, &token);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    let after = ws.read(SPEC);
    assert!(after.starts_with(&before), "the spec is the prefix");
    assert!(
        after.ends_with(fragment.trim_start_matches('\n')),
        "{after}"
    );
    assert_eq!(ws.drift().code, 0);
}

/// Issue #317: the former bulk subcommand name is a usage error that names
/// the valid subcommands; nothing is written.
#[test]
fn the_old_bulk_subcommand_name_is_unknown() {
    let ws = Workspace::new("old-bulk-name");
    ws.write("docs/policy.md", POLICY);
    let sources = ws.pinned("pol", "docs/policy.md", "2..3");
    ws.write(SPEC, &spec_text(&sources, "pol"));
    ws.git(&["add", "-A"]);
    let files_before = ws.files();
    let old = ["re", "locate"].concat();
    let r = ws.raki(&["source", &old, SPEC, "--write"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    assert!(r.stderr.contains("expected hash or repin"), "{}", r.stderr);
    assert_eq!(ws.files(), files_before);
}
