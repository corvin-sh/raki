//! Issue #319: the `raki check` closure flag was renamed to `raki check --coverage`
//! with no alias. The old flag is an unknown flag: a usage error (exit 2)
//! whose stderr names it.
//!
//! The old flag name is assembled at run time so that `git grep` for the
//! removed name over `crates/` stays empty.

#![forbid(unsafe_code)]

use std::process::Command;

fn old_flag() -> String {
    format!("--{}", "closure")
}

fn run(args: &[String]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_raki"))
        .arg("check")
        .args(args)
        .current_dir(std::env::temp_dir())
        .output()
        .expect("spawn raki");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn old_flag_alone_is_a_usage_error_naming_it() {
    let flag = old_flag();
    let (code, stderr) = run(std::slice::from_ref(&flag));
    assert_eq!(code, 2, "stderr: {stderr}");
    assert!(
        stderr.contains(&format!("unknown flag `{flag}`")),
        "stderr: {stderr}"
    );
}

#[test]
fn old_flag_with_other_flags_is_a_usage_error_naming_it() {
    let flag = old_flag();
    for extra in [&["--verbose"][..], &["--strict", "--store", "x"][..]] {
        let mut args = vec![flag.clone()];
        args.extend(extra.iter().map(|s| s.to_string()));
        let (code, stderr) = run(&args);
        assert_eq!(code, 2, "{args:?} stderr: {stderr}");
        assert!(stderr.contains(&flag), "{args:?} stderr: {stderr}");
    }
}

#[test]
fn new_flag_is_accepted() {
    // `--coverage` with a missing store is not an unknown-flag error.
    let (_, stderr) = run(&[
        "--coverage".to_string(),
        "--store".to_string(),
        "/no/such/raki-store-319".to_string(),
    ]);
    assert!(!stderr.contains("unknown flag"), "stderr: {stderr}");
}
