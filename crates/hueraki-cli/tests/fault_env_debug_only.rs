//! Issue #324: the fault-injection environment variable is honoured in
//! debug builds only.
//!
//! Every line of non-test code under `crates/` that names a variable
//! starting with `RAKI_FAULT`, and every read of the constant that holds
//! the name, stands directly under `#[cfg(debug_assertions)]`, so a release
//! build has no code that reads it. `RAKI_FAULT_KEY_RECORD` is the only such
//! variable, and no public document lists it as supported surface.
//!
//! The prefix is assembled at run time so that this file is not a match of
//! its own scan.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root")
}

fn prefix() -> String {
    format!("RAKI_{}", "FAULT")
}

/// The `src/*.rs` files of every crate.
fn source_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for krate in std::fs::read_dir(root.join("crates")).expect("crates/") {
        let src = krate.expect("crate entry").path().join("src");
        let Ok(entries) = std::fs::read_dir(&src) else {
            continue;
        };
        for entry in entries {
            let path = entry.expect("src entry").path();
            if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    assert!(files.len() >= 9, "{files:?}");
    files
}

/// The lines of `text` before its trailing `mod tests` block.
fn non_test_lines(text: &str) -> Vec<&str> {
    let end = text
        .find("\n#[cfg(test)]\nmod tests {")
        .unwrap_or(text.len());
    text[..end].lines().collect()
}

/// The last line before `index` that is neither a comment nor empty.
fn line_above<'a>(lines: &[&'a str], index: usize) -> &'a str {
    lines[..index]
        .iter()
        .rev()
        .map(|line| line.trim())
        .find(|line| !line.is_empty() && !line.starts_with("//"))
        .unwrap_or("")
}

#[test]
fn fault_variable_is_read_under_debug_assertions_only() {
    let root = repo_root();
    let prefix = prefix();
    let only = format!("{prefix}_KEY_RECORD");
    let mut constants: Vec<String> = Vec::new();
    let mut named = 0;
    let files = source_files(&root);
    for path in &files {
        let text = std::fs::read_to_string(path).expect("read source");
        let lines = non_test_lines(&text);
        for (index, line) in lines.iter().enumerate() {
            let code = line.trim();
            if code.starts_with("//") || !code.contains(&prefix) {
                continue;
            }
            named += 1;
            let at = format!("{}:{}", path.display(), index + 1);
            // The one variable, and nothing that only starts like it.
            let rest = &code[code.find(&prefix).expect("prefix")..];
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_')
                .collect();
            assert_eq!(name, only, "{at}: another fault variable");
            assert_eq!(
                line_above(&lines, index),
                "#[cfg(debug_assertions)]",
                "{at}: `{code}` is not under #[cfg(debug_assertions)]"
            );
            let constant = code
                .strip_prefix("const ")
                .and_then(|rest| rest.split_once(':'))
                .map(|(name, _)| name.trim().to_owned())
                .unwrap_or_else(|| panic!("{at}: the name is not held by a `const`"));
            constants.push(constant);
        }
    }
    assert_eq!(named, 1, "the variable is named once, by its constant");

    // Every statement that reads the environment through the constant is
    // under the same attribute.
    let mut reads = 0;
    for path in &files {
        let text = std::fs::read_to_string(path).expect("read source");
        let lines = non_test_lines(&text);
        for (index, line) in lines.iter().enumerate() {
            let code = line.trim();
            if code.starts_with("//") || code.starts_with("const ") {
                continue;
            }
            let reads_env = code.contains("env::var");
            if !reads_env || !constants.iter().any(|name| code.contains(name.as_str())) {
                continue;
            }
            reads += 1;
            assert_eq!(
                line_above(&lines, index),
                "#[cfg(debug_assertions)]",
                "{}:{}: `{code}` is not under #[cfg(debug_assertions)]",
                path.display(),
                index + 1
            );
        }
    }
    assert!(reads >= 1, "no read of the fault variable was found");
}

#[test]
fn fault_variable_is_not_documented_as_public_surface() {
    let root = repo_root();
    let prefix = prefix();
    // The help of the binary does not name it, for any topic.
    for args in [&["--help"][..], &["help"][..], &["help", "apply"][..]] {
        let out = Command::new(env!("CARGO_BIN_EXE_raki"))
            .args(args)
            .current_dir(std::env::temp_dir())
            .output()
            .expect("spawn raki");
        let printed = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!printed.is_empty(), "{args:?} printed nothing");
        assert!(
            !printed.contains(&prefix),
            "`raki {args:?}` names a fault-injection variable"
        );
    }
    let mut documents = vec![root.join("README.md")];
    let mut stack = vec![root.join("docs/reference")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("docs/reference") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                documents.push(path);
            }
        }
    }
    assert!(documents.len() >= 2, "{documents:?}");
    for path in documents {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        assert!(
            !text.contains(&prefix),
            "{} names a fault-injection variable",
            path.display()
        );
    }
}
