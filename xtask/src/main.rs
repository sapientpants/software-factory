//! Developer automation (SPEC 19.1). Run as `cargo xtask <task>`.

mod check;
mod coverage;
mod fetch;
mod hook_skip;
mod links;
mod mutants;
mod pre_tool_use;
mod references;
mod tree;
mod vm;

use std::process::ExitCode;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("check") => check::main(),
        Some("coverage") => coverage::main(),
        Some("fetch") => fetch::main(),
        Some("links") => links::main(),
        Some("mutants") => mutants::main(),
        Some("pre-tool-use") => pre_tool_use::main(),
        Some("references") => references::main(),
        Some("steps") => check::print_steps(),
        Some(task) => {
            eprintln!("xtask: unknown task `{task}`");
            ExitCode::FAILURE
        }
        None => {
            eprintln!(
                "usage: cargo xtask <check | coverage | fetch | links | mutants | pre-tool-use | references | steps>"
            );
            ExitCode::FAILURE
        }
    }
}
