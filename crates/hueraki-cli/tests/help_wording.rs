//! Integration tests for the wording of `raki help`: the help output names
//! no internal id and none of the retired jargon words. The same ban list
//! is enforced by the `help-lint` target of the Makefile (`make lint`).
//!
//! Zero external test crates; the compiled `raki` binary via
//! `env!("CARGO_BIN_EXE_raki")`.

#![forbid(unsafe_code)]

use std::process::Command;

fn help(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_raki"))
        .args(args)
        .output()
        .expect("spawn raki");
    assert_eq!(output.status.code(), Some(0), "raki {args:?} exit code");
    String::from_utf8(output.stdout).expect("stdout utf8")
}

/// Case-insensitive substrings that no help line may hold.
const BANNED: [&str; 9] = [
    "adr-", "req-", "v4-", "wave", "huemul", "fragment", "attested", "snapshot", "closure",
];

/// The banned tokens of one line: the words above, `#` followed by a digit
/// (an issue number) and `v2` as a whole word.
fn offending(line: &str) -> Vec<String> {
    let lower = line.to_lowercase();
    let mut found: Vec<String> = BANNED
        .iter()
        .filter(|word| lower.contains(*word))
        .map(|word| (*word).to_owned())
        .collect();
    let bytes = lower.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'#' && bytes.get(index + 1).is_some_and(u8::is_ascii_digit) {
            found.push("#NNN".to_owned());
        }
        let word_char = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
        if bytes[index..].starts_with(b"v2")
            && (index == 0 || !word_char(bytes.get(index - 1)))
            && !word_char(bytes.get(index + 2))
        {
            found.push("v2".to_owned());
        }
    }
    found
}

#[test]
fn help_has_no_internal_ids() {
    for args in [&["help"][..], &["--help"][..], &["help", "inbox"][..]] {
        let text = help(args);
        let bad: Vec<String> = text
            .lines()
            .filter(|line| !offending(line).is_empty())
            .map(|line| format!("{:?}: {line}", offending(line)))
            .collect();
        assert!(
            bad.is_empty(),
            "raki {args:?} has banned tokens:\n{}",
            bad.join("\n")
        );
    }
}

#[test]
fn ban_list_matches_the_tokens_it_names() {
    assert!(offending("see ADR-0031").contains(&"adr-".to_owned()));
    assert!(offending("issue #14").contains(&"#NNN".to_owned()));
    assert!(offending("format v2 only").contains(&"v2".to_owned()));
    assert!(offending("raki.spec-report.v1 and items").is_empty());
    assert!(offending("--claims <file|->").is_empty());
}

/// The flag names the help documents reach the same parsers as the old
/// names, which stay as silent aliases.
#[test]
fn documented_flag_names_are_accepted() {
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_raki"))
            .args(args)
            .output()
            .expect("spawn raki");
        String::from_utf8(out.stderr).expect("stderr utf8")
    };
    let check = run(&["check", "absent.reqspec", "--require-approved"]);
    assert!(check.contains("requires --trust-rev"), "{check}");
    let propose = run(&["propose", "absent.reqspec", "--claims", "absent.txt"]);
    assert!(!propose.contains("unknown argument"), "{propose}");
    assert!(propose.contains("absent.reqspec"), "{propose}");
}
