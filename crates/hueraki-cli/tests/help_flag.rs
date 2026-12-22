//! `--help` and `-h` of `raki intent` (issue #229, step 3 of the
//! self-reversal): a test of current behaviour for
//! `claim_help_flag_prints_help`, which was narrowed to the commands whose
//! help flag exits 0.
//!
//! Zero external test crates: the compiled `raki` binary via
//! `env!("CARGO_BIN_EXE_raki")`, in an empty directory of its own.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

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

/// An empty directory that is removed on drop.
struct EmptyDir(PathBuf);

impl EmptyDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-help-flag-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn entries(&self) -> usize {
        std::fs::read_dir(&self.0).expect("read temp dir").count()
    }
}

impl Drop for EmptyDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Issue #308: `raki intent` was cut from the public surface. `raki intent`
/// with any argument, `--help` included, is an unknown command: exit 2, the
/// message on stderr, nothing on stdout, and no file is created.
#[test]
fn intent_is_an_unknown_command_after_the_cut() {
    let dir = EmptyDir::new("intent");
    for argv in [
        &["intent"][..],
        &["intent", "--help"][..],
        &["intent", "-h"][..],
        &["intent", "view", "spec.reqspec", "a..b"][..],
    ] {
        let r = run_in(&dir.0, argv);
        assert_eq!(r.code, 2, "{argv:?}: {}", r.stderr);
        assert!(r.stdout.is_empty(), "{argv:?}: {}", r.stdout);
        assert!(
            r.stderr.starts_with("raki intent: unknown command"),
            "{argv:?}: {}",
            r.stderr
        );
        assert_eq!(dir.entries(), 0, "{argv:?} created a file");
    }
    let help = run_in(&dir.0, &["help"]);
    assert_eq!(help.code, 0, "{}", help.stderr);
    assert!(
        !help
            .stdout
            .lines()
            .any(|l| l.trim_start().starts_with("intent ")),
        "{}",
        help.stdout
    );
}

/// Issue #285 (V4-039), ADR-0011 `claim_contract_usage_error_is_a_raki_error`:
/// a flag a spec command does not know is a usage error, exit 2 with empty
/// stdout, never read as a spec path. `--help` / `-h` are known to every
/// command: they print the page of `raki help <command>`, exit 0.
#[test]
fn claim_contract_usage_error_is_a_raki_error_for_help_flag_of_spec_commands() {
    let dir = EmptyDir::new("spec-cmds");
    let commands = [
        "conflicts",
        "inbox",
        "extract-version",
        "check",
        "rank",
        "show",
        "lineage",
    ];
    for command in commands {
        let page = run_in(&dir.0, &["help", command]);
        assert_eq!(page.code, 0, "help {command}");
        for flag in ["--help", "-h"] {
            let r = run_in(&dir.0, &[command, flag]);
            assert_eq!(r.code, 0, "{command} {flag}: {}", r.stderr);
            assert_eq!(r.stdout, page.stdout, "{command} {flag}");
        }
        let r = run_in(&dir.0, &[command, "--helpx"]);
        assert_eq!(r.code, 2, "{command} --helpx: {}", r.stderr);
        assert!(r.stdout.is_empty(), "{command} --helpx: {}", r.stdout);
        assert!(r.stderr.contains("--helpx"), "{command}: {}", r.stderr);
    }
}

/// Every command of the top-level index, in its order.
const COMMANDS: [&str; 22] = [
    "init",
    "check",
    "rank",
    "show",
    "conflicts",
    "propose",
    "approve",
    "apply",
    "lineage",
    "drift",
    "mcp",
    "source",
    "extract-version",
    "port",
    "invariant",
    "ingest",
    "backlog",
    "supersede",
    "inbox",
    "help",
    "hash",
    "repin",
];

/// Issue #327: `raki --help`, `raki -h`, `raki help` and bare `raki` print
/// the same index of at most 60 lines, exit 0, with exactly one
/// `<name>  <summary>` line per command.
#[test]
fn top_level_help_is_a_short_index_with_one_line_per_command() {
    let dir = EmptyDir::new("index");
    let top = run_in(&dir.0, &["help"]);
    assert_eq!(top.code, 0, "{}", top.stderr);
    assert!(top.stderr.is_empty(), "{}", top.stderr);
    for argv in [&["--help"][..], &["-h"][..], &[][..]] {
        let r = run_in(&dir.0, argv);
        assert_eq!(r.code, 0, "{argv:?}: {}", r.stderr);
        assert_eq!(r.stdout, top.stdout, "{argv:?}");
    }
    let lines = top.stdout.lines().count();
    assert!(lines <= 60, "top-level help has {lines} lines");
    for name in COMMANDS {
        let matching: Vec<&str> = top
            .stdout
            .lines()
            .filter(|l| l.split_whitespace().next() == Some(name))
            .collect();
        assert_eq!(matching.len(), 1, "`{name}`: {matching:?}");
        let rest = matching[0].trim_start().strip_prefix(name).expect("prefix");
        assert!(rest.starts_with("  "), "`{name}`: {}", matching[0]);
        assert!(!rest.trim().is_empty(), "`{name}` has no summary");
    }
    assert!(top.stdout.contains("raki help <command>"), "{}", top.stdout);
    assert_eq!(dir.entries(), 0);
}

/// Issue #327: the top-level help documents exit codes 0, 1 and 2, one
/// line each, and no other number.
#[test]
fn top_level_help_mentions_only_exit_codes_0_1_2() {
    let dir = EmptyDir::new("exits");
    let top = run_in(&dir.0, &["help"]);
    for code in ["0", "1", "2"] {
        let n = top
            .stdout
            .lines()
            .filter(|l| l.split_whitespace().next() == Some(code))
            .count();
        assert_eq!(n, 1, "exit {code}: {}", top.stdout);
    }
    for token in top
        .stdout
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
    {
        assert!(
            matches!(token, "0" | "1" | "2"),
            "top-level help names the number {token}"
        );
    }
}

/// Issue #327: `raki help <cmd>` exists for every command of the index,
/// prints at most 40 lines to stdout, nothing to stderr, and exits 0.
#[test]
fn every_command_has_a_help_page_of_at_most_40_lines() {
    let dir = EmptyDir::new("pages");
    let top = run_in(&dir.0, &["help"]);
    for name in COMMANDS {
        let r = run_in(&dir.0, &["help", name]);
        assert_eq!(r.code, 0, "help {name}: {}", r.stderr);
        assert!(r.stderr.is_empty(), "help {name}: {}", r.stderr);
        assert_ne!(r.stdout, top.stdout, "help {name} is the index");
        let lines = r.stdout.lines().count();
        assert!(lines <= 40, "help {name} has {lines} lines");
        assert!(r.stdout.contains("raki"), "help {name}: {}", r.stdout);
    }
    assert_eq!(dir.entries(), 0);
}

/// Issue #327: an unknown topic keeps its behaviour: one stderr line, the
/// index on stdout, exit 0.
#[test]
fn unknown_help_topic_prints_the_index() {
    let dir = EmptyDir::new("unknown");
    let top = run_in(&dir.0, &["help"]);
    let r = run_in(&dir.0, &["help", "no-such-topic"]);
    assert_eq!(r.code, 0);
    assert_eq!(r.stdout, top.stdout);
    assert_eq!(
        r.stderr,
        "raki help: unknown topic `no-such-topic` (showing top-level help)\n"
    );
}
