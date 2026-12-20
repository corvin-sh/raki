//! `raki <command> --help` prints the same page as `raki help <command>`,
//! exit 0. An optional external caller probes `raki check --help` for the flag
//! set this binary speaks (`--coverage`).

#![forbid(unsafe_code)]

use std::process::Command;

fn out(args: &[&str]) -> (i32, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .output()
        .expect("spawn raki");
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8(o.stdout).expect("utf8"),
    )
}

#[test]
fn check_help_flag_matches_help_page_and_names_coverage() {
    let (code, page) = out(&["help", "check"]);
    assert_eq!(code, 0);
    for flag in ["--help", "-h"] {
        let (code, text) = out(&["check", flag]);
        assert_eq!(code, 0, "raki check {flag}");
        assert_eq!(text, page, "raki check {flag}");
    }
    assert!(page.contains("--coverage"));
}

#[test]
fn help_flag_after_other_args_still_prints_page() {
    let (code, page) = out(&["help", "drift"]);
    assert_eq!(code, 0);
    let (code, text) = out(&["drift", "a", "--help"]);
    assert_eq!(code, 0);
    assert_eq!(text, page);
}
