//! Process tests of current `raki help` behaviour that the claims of self-reversal step 7, batch 5
//! (issue #256) state and no other process test showed. No product code was
//! changed for them: each test pins what the binary already does.
//!
//! * `help`: bare `raki` and `raki help` are `raki --help`; the `inbox`
//!   topic; an unknown topic; arguments after the topic are ignored;
//! * issues #307, #310 and #311: `vocab`, `watch`, `snap` and `code` were removed and are
//!   unknown commands.
//!
//! The `dashboard` tests were deleted with the command by issue #313.
//!
//! Same style as `tests/extract_version_ingest_check_drift.rs`: zero
//! external test crates, RAII temp-dir guard, `env!("CARGO_BIN_EXE_raki")`.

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
        let path = std::env::temp_dir().join(format!("raki-step7b5-{tag}-{pid}-{nanos}-{seq}"));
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

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_env(cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Run {
    let mut command = Command::new(env!("CARGO_BIN_EXE_raki"));
    command.current_dir(cwd).args(args);
    for (key, value) in env {
        command.env(key, value);
    }
    let output = command.output().expect("spawn raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

fn run_in(cwd: &Path, args: &[&str]) -> Run {
    run_env(cwd, args, &[])
}

/// Every file and directory under `dir` (relative path -> bytes; a
/// directory maps to no bytes).
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let rel = path
                .strip_prefix(base)
                .expect("under base")
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                out.insert(format!("{rel}/"), Vec::new());
                walk(base, &path, out);
            } else {
                out.insert(rel, std::fs::read(&path).unwrap_or_default());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

// ---------------------------------------------------------------------------
// raki help
// ---------------------------------------------------------------------------

/// `claim_help_command_prints_the_top_level_help`: bare `raki` and
/// `raki help` print the text of `raki --help` on stdout, exit 0, write
/// nothing on stderr and create no file.
#[test]
fn bare_raki_and_raki_help_print_the_top_level_help() {
    let tmp = TempDirGuard::new("help-top");
    let long = run_in(tmp.path(), &["--help"]);
    assert_eq!(long.code, 0, "{}", long.stderr);
    assert!(!long.stdout.is_empty());
    for args in [&[][..], &["help"][..]] {
        let r = run_in(tmp.path(), args);
        assert_eq!(r.code, 0, "`raki {}`: {}", args.join(" "), r.stderr);
        assert_eq!(r.stdout, long.stdout, "`raki {}`", args.join(" "));
        assert!(
            r.stderr.is_empty(),
            "`raki {}`: {}",
            args.join(" "),
            r.stderr
        );
    }
    assert!(snapshot(tmp.path()).is_empty(), "help created a file");
}

/// `claim_help_command_routes_its_topic`: `raki help inbox` is
/// `raki inbox help`; an unknown topic names itself on stderr and prints
/// the top-level help, exit 0; arguments after the topic are ignored.
#[test]
fn raki_help_routes_the_inbox_topic_and_falls_back_on_an_unknown_topic() {
    let tmp = TempDirGuard::new("help-topic");
    let top = run_in(tmp.path(), &["help"]);
    let inbox = run_in(tmp.path(), &["inbox", "help"]);
    assert_eq!(inbox.code, 0, "{}", inbox.stderr);
    assert!(
        inbox.stdout.starts_with("raki inbox — "),
        "{}",
        inbox.stdout
    );
    assert_ne!(inbox.stdout, top.stdout);
    for args in [
        &["help", "inbox"][..],
        &["help", "inbox", "extra", "--x"][..],
    ] {
        let r = run_in(tmp.path(), args);
        assert_eq!(r.code, 0, "`raki {}`: {}", args.join(" "), r.stderr);
        assert_eq!(r.stdout, inbox.stdout, "`raki {}`", args.join(" "));
        assert!(
            r.stderr.is_empty(),
            "`raki {}`: {}",
            args.join(" "),
            r.stderr
        );
    }
    for args in [&["help", "bogus"][..], &["help", "bogus", "inbox"][..]] {
        let r = run_in(tmp.path(), args);
        assert_eq!(r.code, 0, "`raki {}`: {}", args.join(" "), r.stderr);
        assert_eq!(r.stdout, top.stdout, "`raki {}`", args.join(" "));
        assert_eq!(
            r.stderr,
            "raki help: unknown topic `bogus` (showing top-level help)\n",
            "`raki {}`",
            args.join(" ")
        );
    }
    assert!(snapshot(tmp.path()).is_empty(), "help created a file");
}

/// Issue #307: `vocab` and `watch` were removed, and issue #310 removed
/// `snap`, and issue #311 removed `code`; each is now an unknown command (usage error 2, empty stdout, nothing written).
#[test]
fn removed_vocab_watch_snap_and_code_are_unknown_commands() {
    let tmp = TempDirGuard::new("removed-vocab-watch");
    for cmd in ["vocab", "watch", "snap", "code"] {
        let run = run_in(tmp.path(), &[cmd, "--once"]);
        assert_eq!(run.code, 2, "`raki {cmd}`: {}", run.stderr);
        assert!(run.stdout.is_empty(), "`raki {cmd}` stdout: {}", run.stdout);
        assert!(
            run.stderr.contains(&format!("raki {cmd}: unknown command")),
            "`raki {cmd}` stderr: {}",
            run.stderr
        );
    }
    assert!(
        snapshot(tmp.path()).is_empty(),
        "an unknown command wrote a file"
    );
}
