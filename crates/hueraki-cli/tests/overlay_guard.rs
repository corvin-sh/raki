//! Process tests for ADR-0017 §7: `raki propose` refuses a fragment that
//! contains words held in the quote overlay, and is unchanged without an
//! overlay or with one that holds no snapshot.
//!
//! Moved from `tests/snap.rs` when issue #310 cut the snap command (tag
//! `pre-cut/snap`). The overlay is written by `support/overlay.rs` in the
//! files the command wrote. Each test runs the compiled `raki` binary in a
//! temp directory of its own; `RAKI_OVERLAY` of the caller is removed from
//! every run. Zero external test crates, RAII temp-dir guard.

#![forbid(unsafe_code)]
#![cfg(unix)]

#[path = "support/overlay.rs"]
mod overlay;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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
        let path =
            std::env::temp_dir().join(format!("raki-overlay-guard-{tag}-{pid}-{nanos}-{seq}"));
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

#[derive(Debug)]
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Run `raki <args>` in `cwd`. `RAKI_OVERLAY` is set to `env_overlay` or
/// removed; `stdin` is written to the standard input when given.
fn run_with(cwd: &Path, args: &[&str], env_overlay: Option<&Path>, stdin: Option<&str>) -> Run {
    let mut command = Command::new(env!("CARGO_BIN_EXE_raki"));
    command
        .current_dir(cwd)
        .args(args)
        .env_remove("RAKI_OVERLAY")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(overlay) = env_overlay {
        command.env("RAKI_OVERLAY", overlay);
    }
    let mut child = command.spawn().expect("spawn raki");
    if let Some(text) = stdin {
        let mut pipe = child.stdin.take().expect("stdin is piped");
        // A command that ends before it reads its input is judged by its
        // exit code.
        let _ = pipe.write_all(text.as_bytes());
    }
    let output = child.wait_with_output().expect("wait for raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

/// Run `raki <args>` in `cwd` with no `RAKI_OVERLAY` and no stdin.
fn run(cwd: &Path, args: &[&str]) -> Run {
    run_with(cwd, args, None, None)
}

/// Every file under `dir`, by its path relative to `dir`, with its bytes.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
                let rel = path.strip_prefix(root).expect("under root");
                out.insert(format!("{}/", rel.display()), Vec::new());
            } else {
                let rel = path.strip_prefix(root).expect("under root");
                out.insert(
                    rel.display().to_string(),
                    std::fs::read(&path).unwrap_or_default(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// The files of `dir` that are not under its `overlay/` directory.
fn files_outside_overlay(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    files(dir)
        .into_iter()
        .filter(|(name, _)| !name.starts_with("overlay/"))
        .collect()
}

const URL: &str = "https://example.com/issues/7";
const QUOTE: &str =
    "The checkout button must stay red.\nIt is the only primary action of the page.\n";
const QUOTE_LINE: &str = "It is the only primary action of the page.";
const OTHER_QUOTE: &str = "Nobody may approve a refund above the daily limit alone.\n";

/// A workspace: a temp directory with `quote.txt`, `other.txt` and the
/// overlay path `overlay` (not created).
struct Workspace {
    dir: TempDirGuard,
}

impl Workspace {
    fn new(tag: &str) -> Self {
        let dir = TempDirGuard::new(tag);
        std::fs::write(dir.path().join("quote.txt"), QUOTE).expect("write quote");
        std::fs::write(dir.path().join("other.txt"), OTHER_QUOTE).expect("write other");
        Workspace { dir }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn overlay(&self) -> PathBuf {
        self.root().join("overlay")
    }

    /// Write the overlay `overlay` as the cut snap command did (`add`,
    /// `refresh` or `purge`); the run is always a success.
    fn snap(&self, args: &[&str]) -> Run {
        let mut all = args.to_vec();
        all.extend_from_slice(&["--overlay", "overlay"]);
        let stdout = overlay::snap(self.root(), &all);
        Run {
            code: 0,
            stdout,
            stderr: String::new(),
        }
    }

    /// Store `file` as the snapshot of `url`; the hash of its line.
    fn add(&self, url: &str, file: &str, extra: &[&str]) -> String {
        let mut args = vec!["add", "--url", url, "--quote-file", file];
        args.extend_from_slice(extra);
        let out = self.snap(&args);
        assert_eq!(out.code, 0, "{out:?}");
        hash_of_line(&out.stdout)
    }
}

/// The value of `quote_hash "<hash>"` in a printed `source` line.
fn hash_of_line(line: &str) -> String {
    line.split("quote_hash \"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("no quote_hash in {line}"))
        .to_owned()
}

// ---------------------------------------------------------------------------
// `raki propose` and the words held in the overlay
// ---------------------------------------------------------------------------

const PROPOSE_SPEC: &str = "module shop
person alice {
  email = \"alice@example.com\"
}
priority P0 = 0
priority P1 = 1
source note = markdown(\"docs/checkout.md\") lines 3..4
";

/// A fragment with one claim, and `comment` as a comment line above it.
fn fragment_with(comment: &str) -> String {
    format!(
        "# {comment}
requirement small_badge
  owner alice
  priority P1
  source note
{{
  subject checkout.badge
  must design_ui.radius == small
}}
"
    )
}

/// A workspace with a spec and one private snapshot (alias `ask`) of
/// `QUOTE`; returns it with the hash of the snapshot.
fn propose_workspace(tag: &str) -> (Workspace, String) {
    let ws = Workspace::new(tag);
    std::fs::write(ws.root().join("spec.reqspec"), PROPOSE_SPEC).expect("write spec");
    let hash = ws.add(URL, "quote.txt", &["--private", "--alias", "ask"]);
    (ws, hash)
}

/// `raki propose spec.reqspec --claims frag <extra>` with the overlay of
/// `ws` in `RAKI_OVERLAY`.
fn propose(ws: &Workspace, fragment: &str, extra: &[&str]) -> Run {
    std::fs::write(ws.root().join("frag"), fragment).expect("write fragment");
    let mut args = vec!["propose", "spec.reqspec", "--claims", "frag"];
    args.extend_from_slice(extra);
    run_with(ws.root(), &args, Some(&ws.overlay()), None)
}

fn assert_names_snapshot_without_words(text: &str, hash: &str) {
    assert!(
        text.contains(hash),
        "the snapshot is not named by hash: {text}"
    );
    assert!(
        text.contains("ask"),
        "the snapshot is not named by alias: {text}"
    );
    for words in [
        "checkout button",
        "must stay red",
        "primary action",
        "only primary",
    ] {
        assert!(!text.contains(words), "the message prints words: {text}");
    }
}

#[test]
fn claim_propose_refuses_overlay_words_holds_for_plain_propose() {
    let (ws, hash) = propose_workspace("propose-plain");
    let whole = fragment_with(&QUOTE.replace('\n', " "));
    let rewrapped = fragment_with("The   checkout button\n#   unrelated\n");
    let one_line = fragment_with(&format!("as said: \"{QUOTE_LINE}\""));
    let respaced_line = fragment_with(&QUOTE_LINE.replace(' ', "\t  "));

    for (name, fragment) in [
        ("the whole quote", &whole),
        ("one line of it", &one_line),
        ("one line, other spacing", &respaced_line),
    ] {
        let out = propose(&ws, fragment, &[]);
        assert_eq!(out.code, 2, "{name}: {out:?}");
        assert_eq!(out.stdout, "", "{name}");
        assert_names_snapshot_without_words(&out.stderr, &hash);

        let json = propose(&ws, fragment, &["--format", "json"]);
        assert_eq!(json.code, 2, "{name}: {json:?}");
        assert!(
            json.stdout.contains("\"status\":\"refused\""),
            "{}",
            json.stdout
        );
        assert_names_snapshot_without_words(&json.stdout, &hash);
    }

    // The text of a re-fetch is held in the overlay as well.
    let out = ws.snap(&["refresh", "--url", URL, "--quote-file", "other.txt"]);
    assert_eq!(out.code, 0, "{out:?}");
    let out = propose(&ws, &fragment_with(OTHER_QUOTE.trim_end()), &[]);
    assert_eq!(out.code, 2, "{out:?}");
    assert!(!out.stderr.contains("daily limit"), "{}", out.stderr);

    // Words that are not held: a part of a line below the minimum length,
    // and a fragment that only cites the alias.
    for fragment in [&rewrapped, &fragment_with("cites ask, says nothing")] {
        let out = propose(&ws, fragment, &[]);
        assert_eq!(out.code, 0, "{out:?}");
        assert!(out.stdout.contains("claim_small_badge"), "{}", out.stdout);
    }

    // Nothing was written anywhere: `propose` without `--record` is read-only.
    assert!(!ws.root().join(".hueraki").exists());
}

#[test]
fn claim_propose_refuses_overlay_words_holds_for_propose_record_and_stores_no_proposal() {
    let (ws, hash) = propose_workspace("propose-record");
    let fragment = fragment_with(&format!("operator said: {QUOTE_LINE}"));

    for extra in [
        vec!["--record"],
        vec!["--record", "--format", "json"],
        vec!["--record", "--idempotency-key", "overlay-words-1"],
    ] {
        let out = propose(&ws, &fragment, &extra);
        assert_eq!(out.code, 2, "{extra:?}: {out:?}");
        assert!(
            !out.stdout.contains("prop-"),
            "a proposal id: {}",
            out.stdout
        );
        if extra.contains(&"json") {
            assert!(
                out.stdout.contains("\"status\":\"refused\""),
                "{}",
                out.stdout
            );
            assert_names_snapshot_without_words(&out.stdout, &hash);
        } else {
            assert_names_snapshot_without_words(&out.stderr, &hash);
        }
        let proposals = files(&ws.root().join(".hueraki/store/proposals"));
        assert!(
            proposals.is_empty(),
            "{extra:?} stored {:?}",
            proposals.keys()
        );
        // The words are in no file outside the overlay but the fragment.
        for (name, bytes) in files_outside_overlay(ws.root()) {
            if name != "frag" && name != "quote.txt" {
                assert!(
                    !String::from_utf8_lossy(&bytes).contains(QUOTE_LINE),
                    "{name} holds the words"
                );
            }
        }
    }

    // A fragment without the words is recorded as before.
    let out = propose(&ws, &fragment_with("cites ask"), &["--record"]);
    assert_eq!(out.code, 0, "{out:?}");
    assert!(out.stdout.contains("proposal=prop-"), "{}", out.stdout);
    assert_eq!(files(&ws.root().join(".hueraki/store/proposals")).len(), 2);
}

#[test]
fn claim_propose_refuses_overlay_words_holds_for_the_mcp_propose_tool() {
    let (ws, hash) = propose_workspace("propose-mcp");
    let fragment = fragment_with(QUOTE_LINE)
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");
    let request = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"propose\",\"arguments\":{{\"spec\":\"spec.reqspec\",\"fragment\":\"{fragment}\",\"idempotency_key\":\"overlay-words-mcp-1\"}}}}}}\n"
    );
    let out = run_with(ws.root(), &["mcp"], Some(&ws.overlay()), Some(&request));
    assert_eq!(out.code, 0, "{out:?}");
    assert_eq!(out.stdout.lines().count(), 1, "{}", out.stdout);
    assert!(out.stdout.contains("\"isError\":true"), "{}", out.stdout);
    assert!(out.stdout.contains("refused"), "{}", out.stdout);
    assert!(!out.stdout.contains("prop-"), "{}", out.stdout);
    assert_names_snapshot_without_words(&out.stdout, &hash);
    assert!(files(&ws.root().join(".hueraki/store/proposals")).is_empty());
}

#[test]
fn propose_is_unchanged_without_an_overlay_or_with_one_that_holds_no_snapshot() {
    let ws = Workspace::new("propose-none");
    std::fs::write(ws.root().join("spec.reqspec"), PROPOSE_SPEC).expect("write spec");
    let fragment = fragment_with(&QUOTE.replace('\n', " "));

    // No overlay directory at all (the default one, and a named one).
    std::fs::write(ws.root().join("frag"), &fragment).expect("write fragment");
    let none = run(ws.root(), &["propose", "spec.reqspec", "--claims", "frag"]);
    assert_eq!(none.code, 0, "{none:?}");
    let named = propose(&ws, &fragment, &[]);
    assert_eq!(
        (named.code, &named.stdout, &named.stderr),
        (0, &none.stdout, &none.stderr)
    );
    assert!(!ws.overlay().exists(), "`propose` creates no overlay");

    // An overlay with a salt, a tombstone and no snapshot.
    let hash = ws.add(URL, "quote.txt", &["--private"]);
    let out = ws.snap(&["purge", &hash, "--by", "al@example.com"]);
    assert_eq!(out.code, 0, "{out:?}");
    let empty = propose(&ws, &fragment, &[]);
    assert_eq!(
        (empty.code, &empty.stdout, &empty.stderr),
        (0, &none.stdout, &none.stderr)
    );
    let recorded = propose(&ws, &fragment, &["--record"]);
    assert_eq!(recorded.code, 0, "{recorded:?}");
    assert!(
        recorded.stdout.contains("proposal=prop-"),
        "{}",
        recorded.stdout
    );
}
