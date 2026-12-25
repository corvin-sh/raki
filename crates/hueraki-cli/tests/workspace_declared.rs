//! Layout tests of the workspace (ADR-0002, ADR-0003), written for
//! self-reversal step 6, batch 9 (issue #251). They read the files of the
//! repository as they are and change nothing.
//!
//! | Claim | Test |
//! |---|---|
//! | `claim_library_crate_tests_are_inline` | [`library_crates_keep_their_tests_in_an_inline_cfg_test_module`] |
//! | `claim_cli_crate_keeps_process_spawn_tests_in_tests_dir` | [`cli_crate_tests_dir_holds_process_spawn_tests`] |
//!
//! No external test crates.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::path::{Path, PathBuf};

/// The one binary crate of the workspace.
const BINARY_CRATE: &str = "hueraki-cli";

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root")
}

/// The names of the directories under `crates/`, sorted.
fn crate_names(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root.join("crates"))
        .expect("read crates/")
        .map(|entry| entry.expect("crates/ entry"))
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The `.rs` files anywhere under `dir`, sorted.
fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            out.extend(rust_files(&path));
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// Every library crate keeps its tests in `src/lib.rs`, in a
/// `#[cfg(test)]` `mod tests` block: it has a `tests/` directory nowhere,
/// and no `.rs` file outside `src/lib.rs` holds a `#[test]` (the examples
/// of `hueraki-extract` are no tests).
#[test]
fn library_crates_keep_their_tests_in_an_inline_cfg_test_module() {
    let root = repo_root();
    let names = crate_names(&root);
    assert!(names.iter().any(|name| name == BINARY_CRATE), "{names:?}");
    let libraries: Vec<&String> = names.iter().filter(|name| *name != BINARY_CRATE).collect();
    assert_eq!(libraries.len(), 8, "{libraries:?}");
    for name in libraries {
        let dir = root.join("crates").join(name);
        assert!(!dir.join("tests").exists(), "{name} has a tests/ directory");
        let lib = dir.join("src").join("lib.rs");
        let text = std::fs::read_to_string(&lib).expect("read lib.rs");
        assert!(
            text.contains("#[cfg(test)]\nmod tests {"),
            "{name}: src/lib.rs has no `#[cfg(test)] mod tests` block"
        );
        let module_at = text.find("#[cfg(test)]\nmod tests {").expect("module");
        assert!(
            text[module_at..].contains("#[test]"),
            "{name}: the test module holds no test"
        );
        for file in rust_files(&dir) {
            if file == lib {
                continue;
            }
            let other = std::fs::read_to_string(&file).expect("read rust file");
            assert!(
                !other.contains("#[test]"),
                "{name}: {} holds a test outside src/lib.rs",
                file.display()
            );
        }
    }
}

/// The integration tests of `hueraki-cli` are in its `tests/` directory,
/// and each `.rs` file there spawns the compiled `raki` binary
/// (with `std::process::Command`, the path from the `CARGO_BIN_EXE_raki`
/// variable, named in the file or in the shared `support/raki_env.rs`).
#[test]
fn cli_crate_tests_dir_holds_process_spawn_tests() {
    let root = repo_root();
    let tests = root.join("crates").join(BINARY_CRATE).join("tests");
    assert!(tests.is_dir(), "{} is not a directory", tests.display());
    let mut files: Vec<PathBuf> = std::fs::read_dir(&tests)
        .expect("read tests/")
        .map(|entry| entry.expect("tests/ entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .collect();
    files.sort();
    assert!(files.len() > 1, "{files:?}");
    assert!(
        files
            .iter()
            .any(|file| file.ends_with("workspace_declared.rs")),
        "this file is one of them"
    );
    // The shared helper holds the path of the binary; a test file names the
    // path itself or builds its command with the helper.
    let helper = std::fs::read_to_string(tests.join("support").join("raki_env.rs"))
        .expect("read support/raki_env.rs");
    assert!(
        helper.contains("Command::new(env!(\"CARGO_BIN_EXE_raki\"))"),
        "support/raki_env.rs spawns no raki binary"
    );
    // This file spawns the binary too.
    let help = raki_env::command()
        .arg("--help")
        .output()
        .expect("spawn raki");
    assert_eq!(help.status.code(), Some(0));
    for file in &files {
        let text = std::fs::read_to_string(file).expect("read test file");
        // The helper call is both: it starts a `Command` for the binary.
        let through_helper = text.contains("raki_env::command()");
        assert!(
            through_helper || text.contains("env!(\"CARGO_BIN_EXE_raki\")"),
            "{} spawns no raki binary",
            file.display()
        );
        assert!(
            through_helper || text.contains("Command"),
            "{} starts no process",
            file.display()
        );
    }
    // The crate's own source is one file, src/main.rs.
    let src: Vec<String> = std::fs::read_dir(root.join("crates").join(BINARY_CRATE).join("src"))
        .expect("read src/")
        .map(|entry| {
            entry
                .expect("src/ entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(src, ["main.rs"]);
}
