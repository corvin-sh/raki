//! Process tests for `raki port` (ADR-0006), written for self-reversal
//! step 6, batch 9 (issue #251). They assert what the binary does today and
//! change no behaviour.
//!
//! | Claim | Test |
//! |---|---|
//! | `claim_port_never_emits_detection_manual` | [`port_emits_tag_signature_and_heuristic_and_never_manual`] |
//! | `claim_port_never_writes_absolute_root` | [`port_leaves_the_root_out_when_no_relative_form_exists`] |
//!
//! Each test runs the compiled `raki` binary (`env!("CARGO_BIN_EXE_raki")`)
//! in a temporary directory. No external test crates.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "raki-port-declared-{tag}-{}-{seq}",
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

fn run_in(cwd: &Path, args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// Every file under `dir`, path to text.
fn texts(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).expect("read_dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            out.extend(texts(&path));
        } else {
            let text = std::fs::read_to_string(&path).expect("read file");
            out.push((path, text));
        }
    }
    out
}

/// A port of the crates of this repository finds candidates of the three
/// scan kinds `tag`, `signature` and `heuristic`, and none with `manual`:
/// not in the JSON report, not in `graph.json`, not in a draft, not in the
/// store.
#[test]
fn port_emits_tag_signature_and_heuristic_and_never_manual() {
    let tmp = TempDirGuard::new("manual");
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .expect("crates directory");
    let crates = crates.to_str().expect("utf-8 path");
    let r = run_in(
        &tmp.0,
        &[
            "port",
            "--upstream",
            crates,
            "--target",
            ".",
            "--format",
            "json",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    for kind in ["tag", "signature", "heuristic"] {
        assert!(
            r.stdout.contains(&format!("\"detection\":\"{kind}\"")),
            "no {kind} candidate"
        );
    }
    let detections = r.stdout.matches("\"detection\":\"").count();
    let known: usize = ["tag", "signature", "heuristic"]
        .iter()
        .map(|kind| {
            r.stdout
                .matches(&format!("\"detection\":\"{kind}\""))
                .count()
        })
        .sum();
    assert_eq!(detections, known, "a detection other than the scan kinds");
    assert!(!r.stdout.contains("\"detection\":\"manual\""));

    let files = texts(&tmp.0.join(".hueraki"));
    assert!(
        files
            .iter()
            .any(|(path, _)| path.ends_with("port/graph.json")),
        "no graph.json"
    );
    let drafts = files
        .iter()
        .filter(|(path, _)| path.to_string_lossy().contains("req-inv-drafts"))
        .count();
    assert!(drafts > 0, "no draft written");
    for (path, text) in &files {
        assert!(
            !text.contains("detection: manual") && !text.contains("\"detection\":\"manual\""),
            "{} holds a manual detection",
            path.display()
        );
    }
}

/// When the upstream has no relative form the store line format can hold
/// (here: a directory whose name ends in a space), `raki port` writes no
/// `port-upstream-root` at all: the `store_meta` block is left out (the
/// `store.txt` of an empty store is empty), and a value an earlier port
/// wrote is removed. Nothing absolute is written.
#[test]
fn port_leaves_the_root_out_when_no_relative_form_exists() {
    let tmp = TempDirGuard::new("no-relative");
    let ws = tmp.0.join("ws");
    std::fs::create_dir_all(ws.join("up /src")).expect("mkdir");
    std::fs::create_dir_all(ws.join("good/src")).expect("mkdir");
    std::fs::write(ws.join("up /src/lib.rs"), "pub fn f() {}\n").expect("write");
    std::fs::write(ws.join("good/src/lib.rs"), "pub fn f() {}\n").expect("write");
    let store = ws.join(".hueraki/store/store.txt");

    let r = run_in(&ws, &["port", "--upstream", "up ", "--target", "."]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(ws.join(".hueraki/port").is_dir());
    assert_eq!(
        std::fs::read_to_string(&store).unwrap_or_default(),
        "format: raki.store.v1\n",
        "a store_meta block was written"
    );

    let r = run_in(&ws, &["port", "--upstream", "good", "--target", "."]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        std::fs::read_to_string(&store).expect("store"),
        "format: raki.store.v1\n\ntype: store_meta\nport-upstream-root: good\n"
    );

    let r = run_in(&ws, &["port", "--upstream", "up ", "--target", "."]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let after = std::fs::read_to_string(&store).unwrap_or_default();
    assert_eq!(
        after, "format: raki.store.v1\n",
        "the earlier root was kept"
    );
    assert!(!after.contains(&*tmp.0.to_string_lossy()), "{after}");
}
