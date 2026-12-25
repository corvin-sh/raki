//! The one place where the process tests remove raki's own environment
//! variables.
//!
//! `raki` reads three variables at run time: `RAKI_OVERLAY` (the quote
//! overlay directory), `RAKI_OVERLAY_SPEC` (the overlay spec) and
//! `RAKI_FAULT_KEY_RECORD` (a fault switch of debug builds). A test that
//! spawns the binary must not inherit any of them from the shell that runs
//! `cargo test`: an exported `RAKI_OVERLAY_SPEC` changes what almost every
//! command reads. So a test builds its command with [`command`], or passes a
//! command it built itself through [`scrub`]. A test that wants one of the
//! variables sets it afterwards with `.env(...)`.
//!
//! Include it with `#[path = "support/raki_env.rs"] mod raki_env;`.

#![allow(dead_code)]

use std::process::Command;

/// Every environment variable `raki` reads at run time.
pub const VARIABLES: [&str; 3] = ["RAKI_OVERLAY", "RAKI_OVERLAY_SPEC", "RAKI_FAULT_KEY_RECORD"];

/// A command for the compiled `raki` binary with every variable of
/// [`VARIABLES`] removed from its environment.
pub fn command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_raki"));
    scrub(&mut command);
    command
}

/// Remove every variable of [`VARIABLES`] from the environment of `command`.
pub fn scrub(command: &mut Command) -> &mut Command {
    for name in VARIABLES {
        command.env_remove(name);
    }
    command
}
