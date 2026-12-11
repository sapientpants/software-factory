//! The sandbox tests of SPEC 19.4 at level `process`: those that need no
//! proxy of SEC-10b, which a listener on a Unix socket stands in for.
//!
//! The cases that the row "Sandbox" of 19.4 gives for every backend lie in
//! [`per_backend`], written once against the traits of 13.3, and each is run
//! once for each backend that [`backends`] hands it, under the name
//! `per_backend::<backend>::<case>`. Those that the row gives for one backend
//! lie in that backend's module, under the name `<backend>::<case>`: for the
//! bubblewrap backend, [`bubblewrap`]. What both share, and which names no
//! backend, lies in [`support`].
//!
//! The binary has a harness of its own. Run as `<binary> __supervise ...` it
//! is the supervisor shim of AG-16 that the backend starts, and runs no test;
//! run as `<binary> __sandbox-init ...` it is the first process of SEC-10a,
//! which the backend shows as the `sf` binary.
//! Run as `<binary> __call <calls>` it makes the calls of the table of SEC-6e
//! and prints what each returned, which the tests of the filter have it do
//! inside an instance.
//! Otherwise its tests are ignored unless [`GATE`] holds `process`: listed to
//! nextest as ignored, and run only where `--ignored` or `--include-ignored`
//! asks for them. So the plain test run runs none of them, and the sandbox
//! step of the check and the mutation step set the variable (DEV-2a). The
//! factory's other ignored tests are no sandbox tests, so `--run-ignored`
//! would not tell the two apart.
//! A test fails where its backend is missing or cannot start: it is never
//! skipped (DEV-11).

use std::process::ExitCode;

#[cfg(target_os = "linux")]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test binary whose harness is its own, which clippy does not see as test code (19.3)"
)]
mod bubblewrap;
#[cfg(target_os = "linux")]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test binary whose harness is its own, which clippy does not see as test code (19.3)"
)]
mod per_backend;
#[cfg(target_os = "linux")]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test binary whose harness is its own, which clippy does not see as test code (19.3)"
)]
mod support;

/// One test: its name, and what runs it.
type Test = (String, Box<dyn Fn()>);

/// What makes a backend for one case.
#[cfg(target_os = "linux")]
type Backend = fn() -> Box<dyn factory_sandbox::Sandbox>;

/// The backends that each case of [`per_backend`] is handed, each with its
/// name. Level `process` has one.
#[cfg(target_os = "linux")]
fn backends() -> [(&'static str, Backend); 1] {
    [("bubblewrap", || Box::new(bubblewrap::backend()))]
}

#[cfg(target_os = "linux")]
fn tests() -> Vec<Test> {
    let mut tests: Vec<Test> = Vec::new();
    for (backend, make) in backends() {
        for &(name, case) in per_backend::CASES {
            let run = move || case(make().as_ref());
            tests.push((format!("per_backend::{backend}::{name}"), Box::new(run)));
        }
    }
    for &(name, test) in bubblewrap::CASES {
        tests.push((format!("bubblewrap::{name}"), Box::new(test)));
    }
    tests
}

#[cfg(not(target_os = "linux"))]
fn tests() -> Vec<Test> {
    // The backend is compiled out of a macOS build (SPEC 4.4).
    Vec::new()
}

/// The variable that makes the tests of level `process` ordinary tests.
const GATE: &str = "SF_SANDBOX_TESTS";

/// The flags of libtest that take a value, which is no filter.
const WITH_VALUE: &[&str] = &["--format", "--test-threads", "--skip", "--color", "-Z"];

fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some(bubblewrap::SHIM) {
        return bubblewrap::shim();
    }
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some(bubblewrap::INIT) {
        return bubblewrap::first_process();
    }
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some(bubblewrap::CALL) {
        return bubblewrap::call(std::env::args().nth(2).as_deref().unwrap_or(""));
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().any(|arg| arg == name);
    // Without the gate every test is ignored: listed with `--ignored` alone,
    // and run where the ignored tests are asked for. With it no test is.
    let gated = std::env::var_os(GATE).is_some_and(|level| level == "process");
    let listed = if gated {
        !flag("--ignored")
    } else {
        flag("--ignored")
    };
    if flag("--list") {
        if listed {
            for (name, _) in tests() {
                println!("{name}: test");
            }
        }
        return ExitCode::SUCCESS;
    }
    let run = if gated {
        !flag("--ignored")
    } else {
        flag("--ignored") || flag("--include-ignored")
    };
    if !run {
        return ExitCode::SUCCESS;
    }
    let mut filters = Vec::new();
    let mut words = args.iter();
    while let Some(arg) = words.next() {
        if WITH_VALUE.contains(&arg.as_str()) {
            words.next();
        } else if !arg.starts_with('-') {
            filters.push(arg.as_str());
        }
    }
    let exact = flag("--exact");
    let mut failed = 0;
    for (name, test) in tests() {
        let selected = filters.is_empty()
            || filters.iter().any(|filter| {
                if exact {
                    *filter == name
                } else {
                    name.contains(filter)
                }
            });
        if selected {
            let passed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(test)).is_ok();
            println!("test {name} ... {}", if passed { "ok" } else { "FAILED" });
            failed += usize::from(!passed);
        }
    }
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
