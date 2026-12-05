//! The credential helper of `git push` (9.4, 13.5), which `factory-cli`
//! reaches here as the hidden subcommand `sf __credential` (19.1). It is
//! the helper of `factory-git`.

use std::ffi::OsString;
use std::process::ExitCode;

/// The name of the hidden subcommand.
pub const SUBCOMMAND: &str = factory_git::credential::SUBCOMMAND;

/// Runs the helper with the arguments that follow the subcommand.
pub fn run(args: Vec<OsString>) -> ExitCode {
    factory_git::credential::run(args)
}
