//! Process tests for the one `raki inbox` command (issue #315, ADR-0031 §5).
//!
//! `inbox <path> <email>` is the owner view of a ReqSpec and
//! `inbox --root <path> --to <dir>` the per-owner file dump; the old
//! owner view command name and the `dump` subcommand are usage errors, and so
//! is a mix of the two forms. Text mode escapes the control characters of
//! spec-controlled ids and titles (issue #168).

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "raki-inbox-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        TempDir(dir)
    }

    fn write(&self, name: &str, text: &str) -> String {
        let path = self.0.join(name);
        std::fs::write(&path, text).expect("write temp file");
        path.to_str().expect("utf-8 temp path").to_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn raki(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .output()
        .expect("run raki")
}

fn code(output: &Output) -> i32 {
    output.status.code().expect("raki exited with a code")
}

/// One claim owned by `al`, named `name`.
fn spec(name: &str) -> String {
    format!(
        "module m\n\
         person al {{\n  email = \"al@example.com\"\n}}\n\
         priority P0 = 0\n\
         source pol = markdown(\"docs/policy.md\") lines 2..3\n\
         requirement {name}\n  owner al\n  priority P0\n  source pol\n{{\n  subject s.t\n  must s.t == 1\n}}\n"
    )
}

#[test]
fn inbox_spec_form_prints_the_owner_view_and_a_json_envelope_named_inbox() {
    let dir = TempDir::new();
    let path = dir.write("a.reqspec", &spec("a"));
    let text = raki(&["inbox", &path, "al@example.com"]);
    assert_eq!(code(&text), 0, "{}", String::from_utf8_lossy(&text.stderr));
    assert_eq!(
        String::from_utf8_lossy(&text.stdout),
        "owner=al@example.com claims=1 conflicts=0\nclaim=claim_a priority=P0 title=a\n"
    );
    let json = raki(&["inbox", &path, "al@example.com", "--format", "json"]);
    assert_eq!(code(&json), 0);
    let out = String::from_utf8_lossy(&json.stdout);
    assert!(
        out.starts_with("{\"schema\":\"raki.spec-report.v1\",\"command\":\"inbox\","),
        "{out}"
    );
}

#[test]
fn inbox_text_escapes_esc_and_del_of_spec_controlled_ids_and_titles() {
    let dir = TempDir::new();
    let path = dir.write("e.reqspec", &spec("a\u{1b}[31mb\u{7f}c"));
    let output = raki(&["inbox", &path, "al@example.com"]);
    assert_eq!(
        code(&output),
        0,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let raw = output
        .stdout
        .iter()
        .filter(|b| **b == 0x1b || **b == 0x7f)
        .count();
    assert_eq!(raw, 0, "{}", String::from_utf8_lossy(&output.stdout));
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(out.contains("claim=claim_a\\u{1b}[31mb\\u{7f}c"), "{out}");
    assert!(out.contains("title=a\\u{1b}[31mb\\u{7f}c"), "{out}");
}

#[test]
fn removed_inbox_spellings_and_mixed_forms_are_usage_errors() {
    let dir = TempDir::new();
    let path = dir.write("a.reqspec", &spec("a"));
    let out = dir.0.join("out");
    let out = out.to_str().expect("utf-8");
    let root = dir.0.to_str().expect("utf-8");
    let old_command = ["owner", "inbox"].join("-");
    let cases: Vec<Vec<&str>> = vec![
        vec![&old_command, &path, "al@example.com"],
        vec!["inbox", "dump", "--root", root, "--to", out],
        vec!["inbox", "dump"],
        vec!["inbox", &path, "al@example.com", "--root", root],
        vec!["inbox", &path, "al@example.com", "--to", out],
        vec!["inbox", "--root", root, "--to", out, &path],
        vec!["inbox", &path, "al@example.com", "--bogus"],
        vec!["inbox"],
    ];
    for args in cases {
        let output = raki(&args);
        assert_eq!(code(&output), 2, "`{}`", args.join(" "));
        assert!(output.stdout.is_empty(), "`{}`", args.join(" "));
    }
    assert!(!dir.0.join("out").exists(), "a usage error wrote files");
}

#[test]
fn help_inbox_documents_both_forms() {
    let output = raki(&["help", "inbox"]);
    assert_eq!(code(&output), 0);
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(out.contains("<path> <email> [--format json|text]"), "{out}");
    assert!(
        out.contains("--root <path> --to <dir> [--format md|json]"),
        "{out}"
    );
}
