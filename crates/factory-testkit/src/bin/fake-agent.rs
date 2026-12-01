//! `fake-agent <script> <pids>`: the agent that the tests of M1 run in the
//! place of the agent CLI (SPEC 19.4).

use std::process::ExitCode;

fn main() -> ExitCode {
    factory_testkit::fake_agent::main(std::env::args_os().skip(1))
}
