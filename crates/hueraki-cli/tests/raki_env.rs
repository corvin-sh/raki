//! Tests for the helper `support/raki_env.rs`, which removes raki's own
//! environment variables from the commands the process tests spawn.
//!
//! They read the environment changes recorded on the `Command`, so they do
//! not depend on what the shell that runs `cargo test` exports.
//! No external test crates.

#![forbid(unsafe_code)]

#[path = "support/raki_env.rs"]
mod raki_env;

use std::ffi::OsStr;
use std::process::Command;

/// What `command` records for the variable `name`: `None` when it records
/// nothing, `Some(None)` for a removal, `Some(Some(value))` for a value.
fn recorded(command: &Command, name: &str) -> Option<Option<String>> {
    command
        .get_envs()
        .find(|(key, _)| *key == OsStr::new(name))
        .map(|(_, value)| value.map(|value| value.to_string_lossy().into_owned()))
}

#[test]
fn the_list_names_the_three_variables_raki_reads() {
    assert_eq!(
        raki_env::VARIABLES,
        ["RAKI_OVERLAY", "RAKI_OVERLAY_SPEC", "RAKI_FAULT_KEY_RECORD"]
    );
}

#[test]
fn command_is_the_raki_binary_with_every_variable_removed() {
    let command = raki_env::command();
    assert_eq!(
        command.get_program(),
        OsStr::new(env!("CARGO_BIN_EXE_raki"))
    );
    for name in raki_env::VARIABLES {
        assert_eq!(
            recorded(&command, name),
            Some(None),
            "{name} is not removed"
        );
    }
}

#[test]
fn scrub_removes_every_variable_even_one_set_before() {
    let mut command = Command::new("true");
    command.env("RAKI_OVERLAY", "set-before");
    raki_env::scrub(&mut command);
    for name in raki_env::VARIABLES {
        assert_eq!(
            recorded(&command, name),
            Some(None),
            "{name} is not removed"
        );
    }
}

#[test]
fn a_variable_set_after_the_scrub_is_kept() {
    for name in raki_env::VARIABLES {
        let mut command = raki_env::command();
        command.env(name, "on-purpose");
        assert_eq!(
            recorded(&command, name),
            Some(Some("on-purpose".to_owned())),
            "{name} is not set"
        );
    }
}
