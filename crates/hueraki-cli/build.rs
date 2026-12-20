//! Bakes `RAKI_GIT_SHA` into the binary at build time (issue #32).
//!
//! Zero-dep: only `std`. Silently absorbs a missing `git` binary, a non-repo
//! checkout, or a non-zero exit (tarball case) by falling back to an empty
//! string, which `main.rs` treats as "no sha suffix".
//!
//! `cargo:rerun-if-changed` hints are resolved via `git rev-parse --git-path`
//! rather than a hardcoded `.git/HEAD` so that worktree checkouts (where
//! `.git` is a file pointing elsewhere, not a directory) still rerun on HEAD
//! changes, and so that switching branches also picks up the resolved ref
//! file (issue #34).

use std::process::Command;

fn main() {
    // Capture short sha (tarball-safe: silent empty fallback).
    let sha = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    println!("cargo:rustc-env=RAKI_GIT_SHA={sha}");

    // Worktree-safe rerun hint: resolve the real HEAD path via git-path,
    // then, if HEAD is a symbolic ref, also rerun on the resolved ref file.
    // Silent no-op when git is absent (tarball) or on detached HEAD.
    if let Some(head_path) = git_path("HEAD") {
        println!("cargo:rerun-if-changed={head_path}");
        if let Ok(contents) = std::fs::read_to_string(&head_path) {
            if let Some(ref_name) = contents.strip_prefix("ref: ").map(str::trim) {
                if let Some(ref_path) = git_path(ref_name) {
                    println!("cargo:rerun-if-changed={ref_path}");
                }
            }
        }
    }
}

fn git_path(inside: &str) -> Option<String> {
    Command::new("git")
        .args(["rev-parse", "--git-path", inside])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}
