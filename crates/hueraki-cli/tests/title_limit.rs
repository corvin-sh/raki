//! Process tests for the invariant title limit (issue #103, ADR-0008):
//! `raki invariant add --title`, `raki invariant defer --title` and
//! `raki lineage attach --title` refuse a title longer than 120 characters,
//! and a store that already holds a longer title keeps working.
//!
//! Same style as `tests/closure_strict.rs`: zero external test crates, RAII
//! temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

#![forbid(unsafe_code)]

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
        let path = std::env::temp_dir().join(format!("raki-title-{tag}-{pid}-{nanos}-{seq}"));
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

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir for write_file");
    }
    std::fs::write(&path, content).expect("write_file");
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Run `raki <args>` with `cwd` as the working directory, so the default
/// `./.hueraki/store` applies and relative span files resolve.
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

/// Two claims, `claim_a` and `claim_b`.
const SPEC: &str = "module m\n\
person al {\n  email = \"al@example.com\"\n}\n\
priority P0 = 0\n\
priority P1 = 1\n\
source pol = markdown(\"docs/policy.md\") lines 2..3\n\
requirement a\n  owner al\n  priority P0\n  source pol\n{\n  subject s.t\n  must x.y == 1\n}\n\
requirement b\n  owner al\n  priority P1\n  source pol\n{\n  subject s.u\n  must x.z == 1\n}\n";

const SOURCE: &str = "//! REQ-X-001 guard\npub fn guard() -> bool { true }\n";
const SPEC_REL: &str = "spec/s.reqspec";
const LIMIT: usize = 120;

fn workspace(tmp: &TempDirGuard) -> PathBuf {
    let ws = tmp.path().join("ws");
    write_file(&ws, "src/lib.rs", SOURCE);
    write_file(&ws, SPEC_REL, SPEC);
    ws
}

fn store_txt(ws: &Path) -> PathBuf {
    ws.join(".hueraki/store/store.txt")
}

/// The store file, `None` while it does not exist.
fn store_bytes(ws: &Path) -> Option<Vec<u8>> {
    std::fs::read(store_txt(ws)).ok()
}

fn add(ws: &Path, id: &str, claim: &str, title: &str) -> Run {
    run_in(
        ws,
        &[
            "invariant",
            "add",
            "--id",
            id,
            "--claim",
            claim,
            "--title",
            title,
            "--spec",
            SPEC_REL,
        ],
    )
}

fn defer(ws: &Path, id: &str, claim: &str, title: &str) -> Run {
    run_in(
        ws,
        &[
            "invariant",
            "defer",
            "--id",
            id,
            "--trigger",
            "issue #14",
            "--by",
            "al@example.com",
            "--claim",
            claim,
            "--spec",
            SPEC_REL,
            "--title",
            title,
        ],
    )
}

fn attach(ws: &Path, id: &str, title: Option<&str>) -> Run {
    let mut args = vec![
        "lineage",
        "attach",
        "--invariant",
        id,
        "--file",
        "src/lib.rs",
        "--lines",
        "1-2",
        "--by",
        "al@example.com",
    ];
    if let Some(title) = title {
        args.extend(["--title", title]);
    }
    run_in(ws, &args)
}

/// Exit 2, stderr names `--title`, the limit and the actual length, stdout is
/// empty.
fn assert_refused(r: &Run, length: usize) {
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(r.stdout, "");
    assert!(
        r.stderr.contains(&format!(
            "--title is too long: {length} characters, the limit is {LIMIT}"
        )),
        "{}",
        r.stderr
    );
}

fn title_line(ws: &Path, id: &str) -> String {
    let text = String::from_utf8(store_bytes(ws).expect("store exists")).expect("utf8");
    let block = text
        .split("type: invariant\n")
        .find(|b| b.starts_with(&format!("id: {id}\n")))
        .unwrap_or_else(|| panic!("no invariant {id} in:\n{text}"));
    block
        .lines()
        .find(|l| l.starts_with("title: "))
        .expect("title line")
        .to_owned()
}

#[test]
fn invariant_add_refuses_121_and_accepts_120() {
    let tmp = TempDirGuard::new("add");
    let ws = workspace(&tmp);

    // Refused before the store exists: nothing is created.
    let r = add(&ws, "REQ-INV-001", "claim_a", &"a".repeat(LIMIT + 1));
    assert_refused(&r, LIMIT + 1);
    assert!(!ws.join(".hueraki").exists(), "no store may be created");

    let exact = "a".repeat(LIMIT);
    let r = add(&ws, "REQ-INV-001", "claim_a", &exact);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(title_line(&ws, "REQ-INV-001"), format!("title: {exact}"));

    // Refused with a store: the file is unchanged.
    let before = store_bytes(&ws);
    let r = add(&ws, "REQ-INV-002", "claim_b", &"b".repeat(190));
    assert_refused(&r, 190);
    assert_eq!(store_bytes(&ws), before);
}

#[test]
fn the_limit_counts_chars_after_trimming() {
    let tmp = TempDirGuard::new("chars");
    let ws = workspace(&tmp);

    // 120 two-byte characters (240 bytes) with surrounding blanks: accepted.
    let exact = "é".repeat(LIMIT);
    let r = add(&ws, "REQ-INV-001", "claim_a", &format!("  {exact}  "));
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(title_line(&ws, "REQ-INV-001"), format!("title: {exact}"));

    // 121 of them: refused, and the length is in characters.
    let before = store_bytes(&ws);
    let r = add(&ws, "REQ-INV-002", "claim_b", &"é".repeat(LIMIT + 1));
    assert_refused(&r, LIMIT + 1);
    assert_eq!(store_bytes(&ws), before);
}

#[test]
fn invariant_defer_refuses_121_and_accepts_120() {
    let tmp = TempDirGuard::new("defer");
    let ws = workspace(&tmp);

    let r = defer(&ws, "REQ-INV-001", "claim_a", &"a".repeat(LIMIT + 1));
    assert_refused(&r, LIMIT + 1);
    assert!(!ws.join(".hueraki").exists(), "no store may be created");

    let exact = "d".repeat(LIMIT);
    let r = defer(&ws, "REQ-INV-001", "claim_a", &exact);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(title_line(&ws, "REQ-INV-001"), format!("title: {exact}"));

    let before = store_bytes(&ws);
    let r = defer(&ws, "REQ-INV-002", "claim_b", &"b".repeat(LIMIT + 1));
    assert_refused(&r, LIMIT + 1);
    assert_eq!(store_bytes(&ws), before);
}

#[test]
fn lineage_attach_refuses_121_and_accepts_120() {
    let tmp = TempDirGuard::new("attach");
    let ws = workspace(&tmp);
    let r = defer(&ws, "REQ-INV-001", "claim_a", "Planned guard");
    assert_eq!(r.code, 0, "{}", r.stderr);

    let before = store_bytes(&ws);
    let r = attach(&ws, "REQ-INV-001", Some(&"a".repeat(LIMIT + 1)));
    assert_refused(&r, LIMIT + 1);
    assert_eq!(store_bytes(&ws), before, "a refused attach writes nothing");
    assert_eq!(title_line(&ws, "REQ-INV-001"), "title: Planned guard");

    let exact = "t".repeat(LIMIT);
    let r = attach(&ws, "REQ-INV-001", Some(&exact));
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(title_line(&ws, "REQ-INV-001"), format!("title: {exact}"));
}

#[test]
fn a_store_with_a_longer_title_still_opens_and_keeps_it() {
    let tmp = TempDirGuard::new("legacy");
    let ws = workspace(&tmp);
    let r = add(&ws, "REQ-INV-001", "claim_a", "Guard holds");
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = attach(&ws, "REQ-INV-001", None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let closure = |ws: &Path| run_in(ws, &["check", "--coverage", "--format", "json", "--strict"]);
    let short = closure(&ws);
    assert_eq!(short.code, 0, "{}", short.stderr);

    // A title of 190 characters, as stores written before the limit hold.
    let long = "x".repeat(190);
    let text = String::from_utf8(store_bytes(&ws).expect("store")).expect("utf8");
    assert!(text.contains("title: Guard holds\n"), "{text}");
    std::fs::write(
        store_txt(&ws),
        text.replace("title: Guard holds\n", &format!("title: {long}\n")),
    )
    .expect("write store");

    // The store opens and the closure report is what it was.
    let r = closure(&ws);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, short.stdout);
    assert_eq!(r.stderr, short.stderr);

    // Commands that set no title rewrite the store with the title unchanged.
    let r = add(&ws, "REQ-INV-002", "claim_b", "Other guard");
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(title_line(&ws, "REQ-INV-001"), format!("title: {long}"));
    let r = attach(&ws, "REQ-INV-001", None);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(title_line(&ws, "REQ-INV-001"), format!("title: {long}"));
    let r = closure(&ws);
    assert_eq!(r.code, 1, "REQ-INV-002 has no lineage: {}", r.stderr);
    assert!(
        r.stdout.contains(r#""id":"REQ-INV-001","status":"ok""#),
        "{}",
        r.stdout
    );
}
