//! Integration tests for `raki --version` / `raki -V` (issue #32).
//!
//! Same precedent + style as `tests/rank_axes.rs`:
//! zero external test crates, the compiled `raki` binary via
//! `env!("CARGO_BIN_EXE_raki")`.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::process::Command;

fn raki() -> Command {
    raki_env::command()
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str]) -> Run {
    let output = raki().args(args).output().expect("spawn raki");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf8"),
    }
}

/// Hand-rolled check for `^raki \d+\.\d+\.\d+( \([0-9a-f]{7,}\))?\n$` — no
/// `regex` crate per the zero-dep invariant.
fn assert_matches_version_line(stdout: &str) {
    assert!(
        stdout.ends_with('\n'),
        "expected trailing newline, got: {stdout:?}"
    );
    let line = stdout.trim_end_matches('\n');
    assert!(
        !line.contains('\n'),
        "expected exactly one line, got: {stdout:?}"
    );

    let rest = line
        .strip_prefix("raki ")
        .unwrap_or_else(|| panic!("expected `raki ` prefix, got: {line:?}"));

    // Split off an optional ` (<sha>)` suffix.
    let (version_part, sha_part) = match rest.find(" (") {
        Some(idx) => {
            let (v, tail) = rest.split_at(idx);
            (v, Some(tail))
        }
        None => (rest, None),
    };

    // version_part must be three dot-separated digit runs.
    let segments: Vec<&str> = version_part.split('.').collect();
    assert_eq!(
        segments.len(),
        3,
        "expected semver x.y.z, got: {version_part:?}"
    );
    for seg in &segments {
        assert!(
            !seg.is_empty() && seg.chars().all(|c| c.is_ascii_digit()),
            "expected digit run, got: {seg:?} (full: {line:?})"
        );
    }

    if let Some(sha_part) = sha_part {
        let sha_part = sha_part
            .strip_prefix(" (")
            .unwrap_or_else(|| panic!("expected ` (` before sha, got: {line:?}"));
        let sha = sha_part
            .strip_suffix(')')
            .unwrap_or_else(|| panic!("expected trailing `)`, got: {line:?}"));
        assert!(
            sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit()),
            "expected 7+ hex chars, got: {sha:?} (full: {line:?})"
        );
    }
}

#[test]
fn long_flag_prints_version() {
    let out = run(&["--version"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_matches_version_line(&out.stdout);
}

#[test]
fn short_flag_prints_version() {
    let out = run(&["-V"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_matches_version_line(&out.stdout);
}
