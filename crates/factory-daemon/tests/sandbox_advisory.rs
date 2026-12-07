//! The sandbox test of SPEC 19.4 for the advisory database that the host
//! shows a worker (VAL-1a), at level `process`: `cargo deny` in an instance
//! of a verify or an implementer session, with the policy that both stages
//! give it, takes the host's clone and fetches nothing.
//!
//! It runs the check tool of the `rust` ecosystem by name, so it has a file
//! of its own, which the search of the structural test leaves out (9.5,
//! 19.1). It finds the toolchain through `rustc` and `cargo-deny` on its
//! `PATH`, and the database that `cargo xtask fetch` fetched under
//! `$CARGO_HOME/advisory-dbs` (DEV-14), which the host's fetch clones from,
//! so it needs no network (DEV-6).
//!
//! The binary has a harness of its own, as that of `sandbox` has (DEV-2a):
//! run as `<binary> __supervise ...` it is the supervisor shim of AG-16, and
//! as `<binary> __sandbox-init ...` the first process of SEC-10a. Otherwise
//! its test is ignored unless [`GATE`] holds `process`. It fails where
//! bubblewrap is missing or cannot start: it is never skipped (DEV-11).

use std::process::ExitCode;

#[cfg(target_os = "linux")]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test binary whose harness is its own, which clippy does not see as test code (19.3)"
)]
mod linux {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    use factory_core::ecosystem::{Ecosystem as _, Rust};
    use factory_core::engine::RunId;
    use factory_daemon::advisory::{self, Fetched};
    use factory_daemon::host::{FoundCheckTool, Toolchain};
    use factory_daemon::process::{Command, Line, Supervisor};
    use factory_daemon::sandbox_exec::{self, CheckTool, Given, Layout, WORK};
    use factory_git::{GitCli, Remote};
    use factory_sandbox::bubblewrap::Bubblewrap;
    use factory_sandbox::{ExecSpec, Sandbox as _};
    use tokio_util::sync::CancellationToken;

    /// The first argument that makes this binary the shim.
    pub const SHIM: &str = factory_daemon::supervise::SUBCOMMAND;

    /// The first argument that makes this binary the first process.
    pub const INIT: &str = factory_daemon::sandbox_init::SUBCOMMAND;

    /// The program `name` that the `PATH` of the test finds.
    fn on_the_path(name: &str) -> PathBuf {
        std::env::var_os("PATH")
            .iter()
            .flat_map(std::env::split_paths)
            .map(|dir| dir.join(name))
            .find(|path| path.is_file())
            .unwrap_or_else(|| panic!("{name} is on the PATH"))
    }

    fn backend() -> Bubblewrap {
        let this = std::env::current_exe().unwrap();
        Bubblewrap::new(on_the_path("bwrap"), Supervisor::new(&this, [SHIM]), this)
    }

    /// A fresh directory for one test, removed when the value is dropped.
    /// It lies below `/tmp` on the host, which only the instance's own
    /// `/tmp` hides (SEC-6c), so that the path of the proxy's socket fits.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(test: &str) -> Self {
            let path = Path::new("/tmp").join(format!("sf-advisory-{}-{test}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn data(&self) -> PathBuf {
            self.0.join("data")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The toolchain of the test's own build, read from `rustc`, and
    /// `cargo-deny`'s directory, as the host gives them (WS-7, WS-7a).
    async fn given() -> Given {
        let mut rustc = Command::new(on_the_path("rustc"));
        rustc.args(["--print", "sysroot"]);
        let mut process = rustc.spawn(tokio::io::stderr()).await.unwrap();
        let mut sysroot = None;
        while let Some(line) = process.next_line().await.unwrap() {
            if let Line::Text(text) = line {
                sysroot = Some(PathBuf::from(text.trim()));
            }
        }
        assert!(process.wait().await.unwrap().success());
        let sysroot = sysroot.expect("rustc prints its sysroot");
        let deny = on_the_path("cargo-deny").canonicalize().unwrap();
        let deny = deny.parent().unwrap().to_owned();
        Given {
            toolchain: Some(Toolchain {
                bin: sysroot.join("bin"),
                directory: sysroot,
            }),
            tools: vec![FoundCheckTool {
                tool: CheckTool::new("cargo-deny", "0.22.1").unwrap(),
                directory: deny.clone(),
                bin: deny,
            }],
        }
    }

    /// Runs `cargo deny --locked --offline check advisories`, the step of
    /// DEV-2a for the advisories alone, on a crate with no dependency, in a
    /// new instance with the policy of [`sandbox_exec::policy`] and the
    /// mount of [`advisory::mount`], as a verify and an implementer session
    /// have them. Its status and its stderr.
    async fn deny_in_an_instance(scratch: &Scratch, given: &Given) -> (Option<i32>, String) {
        let work = scratch.0.join("work");
        std::fs::create_dir_all(work.join("src")).unwrap();
        std::fs::write(
            work.join("Cargo.toml"),
            "[package]\nname = \"lone\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        std::fs::write(
            work.join("Cargo.lock"),
            "version = 4\n\n[[package]]\nname = \"lone\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(work.join("src/lib.rs"), "").unwrap();
        let layout = Layout::create(&scratch.data(), None).unwrap();
        // The instance reaches no host: nothing answers the proxy's socket.
        let _proxy = std::os::unix::net::UnixListener::bind(&layout.proxy).unwrap();
        let mut policy = sandbox_exec::policy(&work, &layout, given);
        policy.mounts.extend(
            advisory::mount(&scratch.data(), &Rust.advisory_database(), &layout.home).unwrap(),
        );
        let spec = ExecSpec {
            program: "cargo".into(),
            args: ["deny", "--locked", "--offline", "check", "advisories"]
                .into_iter()
                .map(OsString::from)
                .collect(),
            env: sandbox_exec::environment(&Rust, given).unwrap(),
            dir: WORK.into(),
        };
        let instance = backend().create(RunId(1), &policy).await.unwrap();
        let log = scratch.0.join("deny.log");
        let stderr = tokio::fs::File::create(&log).await.unwrap();
        let mut process = instance
            .command(&spec)
            .unwrap()
            .spawn(stderr)
            .await
            .unwrap();
        while process.next_line().await.unwrap().is_some() {}
        let code = process.wait().await.unwrap().code();
        instance.destroy().await.unwrap();
        layout.remove().unwrap();
        (code, std::fs::read_to_string(log).unwrap())
    }

    /// VAL-1a: `cargo deny` in an instance takes the host's clone, which it
    /// is shown read-only below a directory of its own, in which it takes its
    /// lock, and fetches nothing. Without the clone it fails, as anywhere.
    pub fn cargo_deny_runs_without_fetching_where_the_instance_shows_the_hosts_database() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(60), async {
                let scratch = Scratch::new("deny");
                let given = given().await;
                let database = Rust.advisory_database();

                let (code, stderr) = deny_in_an_instance(&scratch, &given).await;
                assert_eq!(code, Some(1), "{stderr}");
                // It looked where an instance shows the clone.
                let shown = Path::new(sandbox_exec::HOME).join(database.shown_at);
                assert!(stderr.contains(shown.to_str().unwrap()), "{stderr}");

                let cargo_home = std::env::var_os("CARGO_HOME").map_or_else(
                    || Path::new(&std::env::var_os("HOME").unwrap()).join(".cargo"),
                    PathBuf::from,
                );
                let source = cargo_home.join("advisory-dbs").join(database.name);
                let git = GitCli::new(on_the_path("git"));
                let clone = advisory::clone_dir(&scratch.data(), &database);
                let fetched = advisory::fetch(
                    &git,
                    &clone,
                    &Remote::path(&source).unwrap(),
                    SystemTime::now(),
                    &CancellationToken::new(),
                )
                .await;
                assert_eq!(fetched, Fetched::Updated);

                let (code, stderr) = deny_in_an_instance(&scratch, &given).await;
                assert_eq!(code, Some(0), "{stderr}");
                // The worker wrote nothing into the host's clone.
                assert!(!clone.join(".git/FETCH_HEAD").exists());
            })
            .await
            .unwrap_or_else(|_| panic!("the test took more than a minute"));
        });
    }

    pub const TESTS: &[(&str, fn())] = &[(
        "cargo_deny_runs_without_fetching_where_the_instance_shows_the_hosts_database",
        cargo_deny_runs_without_fetching_where_the_instance_shows_the_hosts_database,
    )];
}

/// The variable that makes the tests of level `process` ordinary tests.
const GATE: &str = "SF_SANDBOX_TESTS";

/// The flags of libtest that take a value, which is no filter.
const WITH_VALUE: &[&str] = &["--format", "--test-threads", "--skip", "--color", "-Z"];

#[cfg(target_os = "linux")]
fn tests() -> &'static [(&'static str, fn())] {
    linux::TESTS
}

#[cfg(not(target_os = "linux"))]
fn tests() -> &'static [(&'static str, fn())] {
    // The backend is compiled out of a macOS build (SPEC 4.4).
    &[]
}

fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some(linux::SHIM) {
        return factory_daemon::supervise::run(std::env::args_os().skip(2).collect());
    }
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some(linux::INIT) {
        return factory_daemon::sandbox_init::run(std::env::args_os().skip(2).collect());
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
                    filter == name
                } else {
                    name.contains(filter)
                }
            });
        if selected {
            let passed = std::panic::catch_unwind(test).is_ok();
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
