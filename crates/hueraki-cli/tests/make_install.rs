//! Tests for the install targets of the Makefile at the repository root:
//! `make install` builds the code of the checkout and installs it under
//! `PREFIX`, `make install-source` is an alias of it, and `make install-bin`
//! (the release download) is called by no other target. `make uninstall`
//! uninstalls from the same root, and `PREFIX` reaches every command as one
//! single-quoted shell word.
//!
//! Nothing is built, nothing is downloaded and nothing is written: a run is
//! a dry run (`make -n`), `make help`, or `make -s install CARGO=echo`,
//! where `echo` stands in for cargo and prints the arguments the shell gave
//! it. The child gets a cleared environment with only `PATH` and a made-up
//! `HOME`, so `MAKEFLAGS`, `MFLAGS`, `MAKELEVEL`, `PREFIX` and the `CARGO`
//! that cargo sets for a test process cannot change what make prints.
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

/// The arguments of that command as `echo` prints them, up to the root.
const BUILD_ARGS: &str = "install --path crates/hueraki-cli --locked --force --root ";

/// What `make -n <args>` prints in the repository root.
fn dry_run(args: &[&str]) -> String {
    let mut all = vec!["-n"];
    all.extend_from_slice(args);
    make(&all)
}

/// `make <args>` in the repository root, not yet run: a cleared environment
/// with the made-up `HOME`, and `PATH` passed on when it is set.
fn make_command(args: &[&str]) -> Command {
    let mut command = Command::new("make");
    command
        .current_dir(repo_root())
        .env_clear()
        .env("HOME", HOME)
        .args(args);
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    command
}

/// What `make <args>` prints in the repository root.
fn make(args: &[&str]) -> String {
    let output = make_command(args).output().expect("spawn make");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "make {args:?} exit code; stderr: {stderr}"
    );
    String::from_utf8(output.stdout).expect("stdout utf8")
}

/// `PREFIX` values with a single quote, each with the shell word the
/// Makefile has to print for it: the quote of `PREFIX` is the four bytes
/// quote, backslash, quote, quote, and `{}` is where the rest of the word
/// (`/bin`, `/bin/raki` or nothing) goes. The second value would end the
/// word and start a command of its own if the quote were copied as it is.
const SINGLE_QUOTE_PREFIXES: [(&str, &str); 2] = [
    ("/opt/it's", "'/opt/it'\\''s{}'"),
    ("/opt/a'; echo INJ; '", "'/opt/a'\\''; echo INJ; '\\''{}'"),
];

#[test]
fn make_install_builds_the_checkout_and_downloads_nothing() {
    let out = dry_run(&["install"]);
    assert_eq!(
        out.trim_end(),
        format!("{BUILD}'{HOME}/.cargo'"),
        "`make -n install` is the one cargo install command, rooted at $(HOME)/.cargo"
    );
    assert!(!out.contains("release download"), "{out}");
    assert!(!out.contains("gh "), "{out}");
}

#[test]
fn make_install_honours_prefix() {
    let out = dry_run(&["install", "PREFIX=/opt/raki-check"]);
    assert_eq!(out.trim_end(), format!("{BUILD}'/opt/raki-check'"));
}

/// A double quote in `PREFIX` ended the quoted `--root` argument, and the
/// text after it ran as a command of its own.
#[test]
fn make_install_keeps_a_double_quote_in_prefix_inside_the_root_argument() {
    let prefix = "/opt/a\"; echo INJ; \"";
    let assignment = format!("PREFIX={prefix}");
    let out = dry_run(&["install", &assignment]);
    assert_eq!(out.trim_end(), format!("{BUILD}'{prefix}'"));
    assert_eq!(out.lines().count(), 1, "{out}");

    // Run for real with `echo` as cargo: one line, the arguments of the
    // one command, and no line printed by an injected `echo INJ`.
    let ran = make(&["-s", "install", "CARGO=echo", &assignment]);
    assert_eq!(ran.trim_end(), format!("{BUILD_ARGS}{prefix}"));
    assert!(ran.lines().all(|line| line != "INJ"), "{ran}");
}

/// `$(...)` in `PREFIX` (written `$$(...)` for make) was run by the shell
/// inside the double quotes.
#[test]
fn make_install_keeps_a_command_substitution_in_prefix_literal() {
    let out = dry_run(&["install", "PREFIX=/opt/$$(echo INJ)"]);
    assert_eq!(out.trim_end(), format!("{BUILD}'/opt/$(echo INJ)'"));
    assert_eq!(out.lines().count(), 1, "{out}");

    let ran = make(&["-s", "install", "CARGO=echo", "PREFIX=/opt/$$(echo INJ)"]);
    assert_eq!(ran.trim_end(), format!("{BUILD_ARGS}/opt/$(echo INJ)"));
}

/// A single quote, a backquote and a space in `PREFIX` stay text of the one
/// `--root` argument too.
#[test]
fn make_install_keeps_quotes_backquotes_and_spaces_in_prefix_literal() {
    let out = dry_run(&["install", "PREFIX=/opt/it's"]);
    assert_eq!(out.trim_end(), format!("{BUILD}'/opt/it'\\''s'"));

    for prefix in [
        "/opt/it's",
        "/opt/a'; echo INJ; '",
        "/opt/`echo INJ`",
        "/opt/two words",
        "/opt/a\" b' c` d",
    ] {
        let assignment = format!("PREFIX={prefix}");
        let ran = make(&["-s", "install", "CARGO=echo", &assignment]);
        assert_eq!(
            ran.trim_end(),
            format!("{BUILD_ARGS}{prefix}"),
            "prefix {prefix:?}"
        );
    }
}

/// `make uninstall` uninstalls from the root `make install` installs into.
#[test]
fn make_uninstall_uses_prefix_as_the_cargo_root() {
    assert_eq!(
        dry_run(&["uninstall"]).trim_end(),
        format!(
            "cargo uninstall hueraki-cli --root '{HOME}/.cargo'\nrm -f '{HOME}/.cargo/bin/raki'"
        ),
        "with no PREFIX the root is $(HOME)/.cargo"
    );
    assert_eq!(
        dry_run(&["uninstall", "PREFIX=/opt/raki-check"]).trim_end(),
        "cargo uninstall hueraki-cli --root '/opt/raki-check'\nrm -f '/opt/raki-check/bin/raki'"
    );
    let prefix = "/opt/a\"; echo INJ; \"";
    let out = dry_run(&["uninstall", &format!("PREFIX={prefix}")]);
    assert_eq!(
        out.trim_end(),
        format!("cargo uninstall hueraki-cli --root '{prefix}'\nrm -f '{prefix}/bin/raki'")
    );
}

/// A single quote in `PREFIX` stays text of the one word on both lines of
/// `make uninstall`. A dry run only: the real target runs `rm`.
#[test]
fn make_uninstall_keeps_a_single_quote_in_prefix_inside_the_word() {
    assert_eq!(
        dry_run(&["uninstall", "PREFIX=/opt/it's"]),
        "cargo uninstall hueraki-cli --root '/opt/it'\\''s'\nrm -f '/opt/it'\\''s/bin/raki'\n"
    );

    let plain = dry_run(&["uninstall", "PREFIX=/opt/raki-check"]);
    for (prefix, word) in SINGLE_QUOTE_PREFIXES {
        let out = dry_run(&["uninstall", &format!("PREFIX={prefix}")]);
        assert_eq!(
            out,
            format!(
                "cargo uninstall hueraki-cli --root {}\nrm -f {}\n",
                word.replace("{}", ""),
                word.replace("{}", "/bin/raki")
            ),
            "prefix {prefix:?}"
        );
        assert_eq!(
            out.lines().count(),
            plain.lines().count(),
            "prefix {prefix:?} adds no line: {out}"
        );
    }
}

/// The help lines of the install targets say what the targets do.
#[test]
fn make_help_describes_the_install_targets() {
    let out = make(&["help"]);
    let line = |target: &str| -> String {
        let mut found = out.lines().filter_map(|line| {
            let rest = line.strip_prefix("  ")?.strip_prefix(target)?;
            rest.starts_with(' ').then(|| rest.trim_start().to_string())
        });
        let text = found
            .next()
            .unwrap_or_else(|| panic!("no help line for {target}: {out}"));
        assert_eq!(found.next(), None, "one help line for {target}");
        text
    };
    assert_eq!(
        line("install"),
        "Build and install raki from the checkout into PREFIX/bin (default ~/.cargo/bin)"
    );
    assert_eq!(line("install-source"), "Alias of install");
    assert_eq!(
        line("install-bin"),
        "Download a raki release binary into PREFIX/bin instead (needs gh and a published release)"
    );
    assert_eq!(
        line("uninstall"),
        "cargo uninstall raki from the root PREFIX (default ~/.cargo)"
    );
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
        .find("install -m 0755 \".release-bin/raki\" '/opt/raki-check/bin/raki'")
        .expect("install into $(BIN_DIR)");
    assert!(download < unpack && unpack < copy, "{out}");
    assert!(!out.contains("cargo install"), "{out}");
    assert!(
        out.contains("\nmkdir -p \".release-bin\" '/opt/raki-check/bin'\n"),
        "{out}"
    );

    // A quote in PREFIX stays inside the one word of each line that names
    // PREFIX: the directory, the copy and the closing message.
    let prefix = "/opt/a\"; echo INJ; \"";
    let out = dry_run(&["install-bin", &format!("PREFIX={prefix}")]);
    for expected in [
        format!("\nmkdir -p \".release-bin\" '{prefix}/bin'\n"),
        format!("\ninstall -m 0755 \".release-bin/raki\" '{prefix}/bin/raki'\n"),
        format!("\nprintf 'Installed %s to %s\\n' raki '{prefix}/bin'\n"),
    ] {
        assert!(out.contains(&expected), "{expected:?} in {out}");
    }
    assert_eq!(out.matches("INJ").count(), 3, "{out}");

    // A single quote too: it is printed as quote, backslash, quote, quote.
    let out = dry_run(&["install-bin", "PREFIX=/opt/it's"]);
    for expected in [
        "\nmkdir -p \".release-bin\" '/opt/it'\\''s/bin'\n",
        "\ninstall -m 0755 \".release-bin/raki\" '/opt/it'\\''s/bin/raki'\n",
        "\nprintf 'Installed %s to %s\\n' raki '/opt/it'\\''s/bin'\n",
    ] {
        assert!(out.contains(expected), "{expected:?} in {out}");
    }

    // With the quote escaped, PREFIX changes those three lines and no
    // other, and adds none: the dry run is the one of a plain PREFIX with
    // the plain word replaced.
    let plain = dry_run(&["install-bin", "PREFIX=/opt/raki-check"]);
    for (prefix, word) in SINGLE_QUOTE_PREFIXES {
        let out = dry_run(&["install-bin", &format!("PREFIX={prefix}")]);
        let bin = word.replace("{}", "/bin");
        let raki = word.replace("{}", "/bin/raki");
        for expected in [
            format!("\nmkdir -p \".release-bin\" {bin}\n"),
            format!("\ninstall -m 0755 \".release-bin/raki\" {raki}\n"),
            format!("\nprintf 'Installed %s to %s\\n' raki {bin}\n"),
        ] {
            assert!(out.contains(&expected), "{expected:?} in {out}");
        }
        assert_eq!(
            out.lines().count(),
            plain.lines().count(),
            "prefix {prefix:?} adds no line: {out}"
        );
        assert_eq!(
            out,
            plain
                .replace("'/opt/raki-check/bin/raki'", &raki)
                .replace("'/opt/raki-check/bin'", &bin),
            "prefix {prefix:?}"
        );
    }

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
        if line.starts_with(".PHONY:") || continued {
            phony = true;
        } else if line == "install-bin:" {
            header += 1;
        } else {
            assert!(
                is_comment_or_help_line(line),
                "`install-bin` is used by another rule: {line}"
            );
        }
    }
    assert!(phony, "install-bin is in .PHONY");
    assert_eq!(header, 1, "one `install-bin:` rule with no prerequisite");
}

/// A line of the Makefile that may name a target without calling it: a
/// comment, or a help line that is one whole `@echo "..."` with nothing
/// after the closing quote and nothing the shell would run inside it.
fn is_comment_or_help_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return true;
    }
    let Some(text) = trimmed
        .strip_prefix("@echo \"")
        .and_then(|rest| rest.strip_suffix('"'))
    else {
        return false;
    };
    !text.contains(['"', '`', '$', '\\'])
}

#[test]
fn the_install_bin_scan_rejects_a_recipe_that_starts_with_an_echo() {
    for line in [
        "# Nothing calls install-bin.",
        "\t# install-bin",
        "\t@echo \"  install-bin      Download a raki release binary\"",
    ] {
        assert!(is_comment_or_help_line(line), "{line}");
    }
    for line in [
        "\t@echo \"x\"; $(MAKE) install-bin",
        "\t@echo \"x\" && $(MAKE) install-bin",
        "\t@echo \"x\"; $(MAKE) install-bin; echo \"y\"",
        "\t@echo \"$(shell $(MAKE) install-bin)\"",
        "\t@echo \"`make install-bin`\"",
        "\t$(MAKE) install-bin",
        "install: install-bin",
    ] {
        assert!(!is_comment_or_help_line(line), "{line}");
    }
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

/// make splits a recipe at a newline, so the text after one in `PREFIX` ran
/// as a command of its own. A target that names `PREFIX` now refuses it.
#[test]
fn make_refuses_a_newline_in_prefix() {
    for target in ["install", "install-source", "install-bin", "uninstall"] {
        let output = make_command(&["-n", target, "PREFIX=/opt/a\necho INJ #"])
            .output()
            .expect("spawn make");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{target}: {stderr}");
        assert!(!stdout.contains("INJ"), "{target}: {stdout}");
        assert!(
            stderr.contains("a newline in PREFIX is not supported"),
            "{target}: {stderr}"
        );
    }
}
