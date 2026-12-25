//! Tests for the install targets of the Makefile at the repository root:
//! `make install` builds the code of the checkout and installs it under
//! `PREFIX`, `make install-source` is an alias of it, and `make install-bin`
//! (the release download) is called by no other target.
//!
//! Every run is a dry run (`make -n`): nothing is built, nothing is
//! downloaded and nothing is written. The child gets a cleared environment
//! with only `PATH` and a made-up `HOME`, so `MAKEFLAGS`, `MFLAGS`,
//! `MAKELEVEL`, `PREFIX` and the `CARGO` that cargo sets for a test process
//! cannot change what make prints.
//!
//! Zero external test crates; the Makefile is located via
//! `env!("CARGO_MANIFEST_DIR")`, and the binary the install command builds
//! is the compiled `raki` of `env!("CARGO_BIN_EXE_raki")`.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::path::PathBuf;
use std::process::Command;

/// The home directory the child sees. It is never created or written.
const HOME: &str = "/nonexistent/raki-make-install-home";

/// The build command of the checkout, up to the install root.
const BUILD: &str = "cargo install --path crates/hueraki-cli --locked --force --root ";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn makefile() -> String {
    let path = repo_root().join("Makefile");
    std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

/// What `make -n <args>` prints in the repository root.
fn dry_run(args: &[&str]) -> String {
    let mut command = Command::new("make");
    command
        .current_dir(repo_root())
        .env_clear()
        .env("HOME", HOME)
        .arg("-n")
        .args(args);
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    let output = command.output().expect("spawn make");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "make -n {args:?} exit code; stderr: {stderr}"
    );
    String::from_utf8(output.stdout).expect("stdout utf8")
}

#[test]
fn make_install_builds_the_checkout_and_downloads_nothing() {
    let out = dry_run(&["install"]);
    assert_eq!(
        out.trim_end(),
        format!("{BUILD}\"{HOME}/.cargo\""),
        "`make -n install` is the one cargo install command, rooted at $(HOME)/.cargo"
    );
    assert!(!out.contains("release download"), "{out}");
    assert!(!out.contains("gh "), "{out}");
}

#[test]
fn make_install_honours_prefix() {
    let out = dry_run(&["install", "PREFIX=/opt/raki-check"]);
    assert_eq!(out.trim_end(), format!("{BUILD}\"/opt/raki-check\""));
}

#[test]
fn make_install_source_is_an_alias_of_install() {
    for prefix in [&[][..], &["PREFIX=/opt/raki-check"][..]] {
        let mut install = vec!["install"];
        install.extend_from_slice(prefix);
        let mut alias = vec!["install-source"];
        alias.extend_from_slice(prefix);
        assert_eq!(dry_run(&install), dry_run(&alias), "prefix {prefix:?}");
    }
    let text = makefile();
    assert_eq!(
        text.matches("$(CARGO) install ").count(),
        1,
        "the build recipe exists once in the Makefile"
    );
    assert!(
        text.contains("\ninstall-source: install\n\n"),
        "install-source has install as its only prerequisite and no recipe"
    );
}

#[test]
fn make_install_bin_still_downloads_a_release_and_nothing_calls_it() {
    let out = dry_run(&["install-bin", "PREFIX=/opt/raki-check"]);
    let download = out.find("release download").expect("release download");
    let unpack = out.find("tar -xzf ").expect("tar");
    let copy = out
        .find("install -m 0755 \".release-bin/raki\" \"/opt/raki-check/bin/raki\"")
        .expect("install into $(BIN_DIR)");
    assert!(download < unpack && unpack < copy, "{out}");
    assert!(!out.contains("cargo install"), "{out}");

    // In the Makefile the name stands in `.PHONY`, in its own rule header,
    // in comments and in help lines, and nowhere else: not as a
    // prerequisite and not in a recipe.
    let text = makefile();
    let mut in_phony = false;
    let mut phony = false;
    let mut header = 0;
    for line in text.lines() {
        let continued = in_phony;
        in_phony = (line.starts_with(".PHONY:") || continued) && line.ends_with('\\');
        if !line.contains("install-bin") {
            continue;
        }
        let trimmed = line.trim_start();
        if line.starts_with(".PHONY:") || continued {
            phony = true;
        } else if line == "install-bin:" {
            header += 1;
        } else {
            assert!(
                trimmed.starts_with('#') || trimmed.starts_with("@echo \""),
                "`install-bin` is used by another rule: {line}"
            );
        }
    }
    assert!(phony, "install-bin is in .PHONY");
    assert_eq!(header, 1, "one `install-bin:` rule with no prerequisite");
}

#[test]
fn make_update_still_reinstalls_through_install_source() {
    let text = makefile();
    let start = text.find("\nupdate:\n").expect("update rule");
    let rule = &text[start + 1..];
    let end = rule.find("\n\n").expect("end of update rule");
    let recipe: Vec<&str> = rule[..end].lines().collect();
    assert!(
        recipe.contains(&"\t$(MAKE) install-source"),
        "update reinstalls with install-source: {recipe:?}"
    );
    assert!(!rule[..end].contains("install-bin"), "{recipe:?}");
}

/// The crate at the path the install command names builds the binary
/// `raki`: cargo gives this test its path only when the crate of this
/// checkout has a binary target of that name, and it runs.
#[test]
fn the_crate_make_install_builds_has_the_raki_binary() {
    assert!(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).ends_with("crates/hueraki-cli"),
        "the install path is this crate"
    );
    let output = raki_env::command()
        .arg("--version")
        .output()
        .expect("spawn raki");
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8(output.stdout).expect("stdout utf8");
    assert!(stdout.starts_with("raki "), "{stdout}");
}
