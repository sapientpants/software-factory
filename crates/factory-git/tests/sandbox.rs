//! The sandbox tests of SPEC 19.4 for capture, at level `process`: the
//! staging step of 9.4 in an instance of the bubblewrap backend, which shows
//! what the capture's mounts name (SEC-6) and nothing else of the run.
//!
//! The binary has a harness of its own, as that of `factory-sandbox` has
//! (DEV-2a). Run as `<binary> __supervise ...` it is the supervisor shim of
//! AG-16 that the backend starts, and as `<binary> __sandbox-init ...` the
//! first process of SEC-10a, which the backend shows as the `sf` binary.
//! Otherwise its tests are ignored unless [`GATE`] holds `process`, so the
//! plain test run runs none of them, and the sandbox step of the check and
//! the mutation step set the variable. A test fails where bubblewrap is
//! missing or cannot start: it is never skipped (DEV-11).
//!
//! The directories of a run lie below `/var/tmp`: the sandbox shows each at
//! the path that it has on the host, since the staging git names them by
//! those paths, and it shows no path below `/tmp` (SEC-6c).

use std::process::ExitCode;

#[cfg(target_os = "linux")]
mod common;

#[cfg(target_os = "linux")]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test binary whose harness is its own, which clippy does not see as test code (19.3)"
)]
mod linux {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::time::Duration;

    use factory_core::engine::RunId;
    use factory_git::{CaptureDirs, Captured, Error, Git as _, Limits, Oid, Remote, Trees};
    use factory_proc::Supervisor;
    use factory_proc::supervise::{FAILED, Supervise};
    use factory_sandbox::bubblewrap::Bubblewrap;
    use factory_sandbox::bubblewrap::init::{self, Init};
    use factory_sandbox::{ExecSpec, Sandbox as _, SandboxInstance, SandboxPolicy};

    use crate::common::{OnTheHost, Scratch, Upstream, cli, main, oid, within};

    /// The first argument that makes this binary the shim.
    pub const SHIM: &str = "__supervise";

    /// The first argument that makes this binary the first process.
    pub const INIT: &str = init::SUBCOMMAND;

    /// The first process's part.
    pub fn first_process() -> ExitCode {
        match Init::parse(std::env::args_os().skip(2)) {
            Ok(init) => init.run(),
            Err(message) => {
                eprintln!("{message}");
                ExitCode::from(FAILED)
            }
        }
    }

    /// The shim's part.
    pub fn shim() -> ExitCode {
        match Supervise::parse(std::env::args_os().skip(2)) {
            Ok(supervise) => supervise.run(),
            Err(message) => {
                eprintln!("{message}");
                ExitCode::from(FAILED)
            }
        }
    }

    /// The `bwrap` that the `PATH` of the test finds.
    fn bwrap() -> PathBuf {
        std::env::var_os("PATH")
            .iter()
            .flat_map(std::env::split_paths)
            .map(|dir| dir.join("bwrap"))
            .find(|path| path.is_file())
            .expect("bubblewrap is installed and on the PATH (SPEC 4.4)")
    }

    fn backend() -> Bubblewrap {
        let this = std::env::current_exe().unwrap();
        Bubblewrap::new(bwrap(), Supervisor::new(&this, [SHIM]), this)
    }

    /// A subject that the rule of 9.4 admits.
    const SUBJECT: &str = "fix: a candidate";

    /// One run's directories (9.1), with a workspace at the base, and the
    /// directory of a stage execution with a socket that stands in for the
    /// proxy's, which no connection reaches: a capture has no network.
    struct Run {
        scratch: Scratch,
        mirror: PathBuf,
        host: PathBuf,
        workspace: PathBuf,
        base_tree: Oid,
        _proxy: std::os::unix::net::UnixListener,
    }

    impl Run {
        async fn new(name: &str) -> Self {
            let scratch = Scratch::below(Path::new("/var/tmp"), name);
            let upstream = Upstream::new(&scratch).await;
            let base = upstream
                .commit(
                    "main",
                    &[
                        ("README.md", b"# fixture\n"),
                        ("src/lib.rs", b"pub fn f() {}\n"),
                        ("docs/guide.md", b"guide\n"),
                        (".gitignore", b"*.log\n"),
                    ],
                )
                .await;
            let git = cli();
            let mirror = scratch.join("mirror.git");
            git.fetch_mirror(&mirror, &Remote::path(&upstream.bare).unwrap())
                .await
                .unwrap();
            let host = scratch.join("host.git");
            git.create_host_repository(&mirror, &main(), &host)
                .await
                .unwrap();
            let workspace = scratch.join("workspace");
            let base = oid(&base);
            git.create_workspace(&mirror, &main(), &base, &workspace)
                .await
                .unwrap();
            let base_tree = git.tree_of(&host, &base).await.unwrap();
            fs::create_dir_all(scratch.join("exec/1")).unwrap();
            let proxy =
                std::os::unix::net::UnixListener::bind(scratch.join("exec/1/proxy.sock")).unwrap();
            Self {
                scratch,
                mirror,
                host,
                workspace,
                base_tree,
                _proxy: proxy,
            }
        }

        fn quarantine(&self, name: &str) -> PathBuf {
            self.scratch.join(&format!("{name}-quarantine"))
        }

        fn dirs<'a>(&'a self, quarantine: &'a Path, ingest: &'a Path) -> CaptureDirs<'a> {
            CaptureDirs {
                workspace: &self.workspace,
                host_git: &self.host,
                quarantine,
                ingest,
            }
        }

        /// An instance of the backend with the mounts of a capture whose
        /// quarantine is `quarantine`.
        async fn instance(&self, quarantine: &Path) -> Box<dyn SandboxInstance> {
            let ingest = self.scratch.join("unused-ingest");
            let policy = SandboxPolicy {
                mounts: self.dirs(quarantine, &ingest).mounts(),
                tmp: self.scratch.join("exec/1/tmp"),
                proxy: self.scratch.join("exec/1/proxy.sock"),
            };
            backend().create(RunId(1), &policy).await.unwrap()
        }

        async fn capture(
            &self,
            name: &str,
            limits: Limits,
            instance: &dyn SandboxInstance,
        ) -> Result<Captured, Error> {
            let quarantine = self.quarantine(name);
            let ingest = self.scratch.join(&format!("{name}-ingest"));
            cli()
                .capture(
                    self.dirs(&quarantine, &ingest),
                    Trees {
                        previous: &self.base_tree,
                        base: &self.base_tree,
                    },
                    SUBJECT,
                    limits,
                    instance,
                )
                .await
        }
    }

    /// Whether `/bin/sh -c script` with `arg` exits with 0 in `instance`.
    async fn sh(instance: &dyn SandboxInstance, script: &str, arg: &Path) -> bool {
        let spec = ExecSpec::new(
            "/bin/sh",
            [
                "-c".as_ref(),
                script.as_ref(),
                "sh".as_ref(),
                arg.as_os_str(),
            ],
            "/",
        )
        .with_env("PATH", "/usr/bin:/bin");
        let mut command = instance.command(&spec).unwrap();
        let mut process = command.spawn(tokio::io::sink()).await.unwrap();
        while process.next_line().await.unwrap().is_some() {}
        process.wait().await.unwrap().success()
    }

    fn the_staging_git_in_an_instance_builds_the_tree_that_it_builds_on_the_host() {
        within(async {
            // Two runs of the same base, whose workspaces the same round
            // changed, the one captured in an instance and the other on the
            // host.
            let run = Run::new("same-tree").await;
            let twin = Run::new("same-tree-twin").await;
            for workspace in [&run.workspace, &twin.workspace] {
                fs::write(workspace.join("src/lib.rs"), b"pub fn changed() {}\n").unwrap();
                fs::write(workspace.join("src/new.rs"), b"new\n").unwrap();
                fs::write(workspace.join("debug.log"), b"ignored\n").unwrap();
                fs::remove_file(workspace.join("docs/guide.md")).unwrap();
                symlink("../README.md", workspace.join("src/readme")).unwrap();
            }

            let instance = run.instance(&run.quarantine("sandboxed")).await;
            let sandboxed = run
                .capture("sandboxed", Limits::default(), instance.as_ref())
                .await
                .unwrap();
            instance.destroy().await.unwrap();
            let on_the_host = twin
                .capture("on-the-host", Limits::default(), &OnTheHost::default())
                .await
                .unwrap();

            let Captured::Tree(tree) = &sandboxed else {
                panic!("{sandboxed:?}");
            };
            assert_ne!(tree, &run.base_tree);
            assert_eq!(sandboxed, on_the_host);
        });
    }

    fn the_instance_of_a_capture_shows_what_sec_6_gives_it_and_no_more() {
        within(async {
            let run = Run::new("mounts").await;
            // A capture makes the quarantine, with its configuration and its
            // alternate, before the first command of the staging git.
            let quarantine = run.quarantine("mounts");
            let instance = run.instance(&quarantine).await;
            let captured = run
                .capture("mounts", Limits::default(), instance.as_ref())
                .await
                .unwrap();
            assert!(matches!(captured, Captured::Tree(_)), "{captured:?}");
            let instance = instance.as_ref();
            let write = "echo x > \"$1\"";

            assert!(sh(instance, "test -f \"$1\"", &run.workspace.join("README.md")).await);
            assert!(!sh(instance, write, &run.workspace.join("planted")).await);
            assert!(!sh(instance, write, &run.workspace.join("README.md")).await);
            assert!(sh(instance, write, &quarantine.join("written")).await);
            assert!(!sh(instance, write, &quarantine.join("config")).await);
            assert!(!sh(instance, write, &quarantine.join("objects/info/alternates")).await);
            assert!(sh(instance, "test -d \"$1\"", &run.host.join("objects")).await);
            assert!(!sh(instance, write, &run.host.join("objects/planted")).await);
            // Nothing else of the run: not the rest of host.git, and not the
            // mirror, which holds other runs' branches.
            assert!(!sh(instance, "test -e \"$1\"", &run.host.join("config")).await);
            assert!(!sh(instance, "test -e \"$1\"", &run.mirror).await);
            assert!(!fs::exists(run.workspace.join("planted")).unwrap());
        });
    }

    fn a_staging_step_over_its_time_leaves_no_process_of_the_instance() {
        within(async {
            let run = Run::new("timeout").await;
            let instance = run.instance(&run.quarantine("timeout")).await;
            let result = run
                .capture(
                    "timeout",
                    Limits {
                        staging: Duration::ZERO,
                        ..Limits::default()
                    },
                    instance.as_ref(),
                )
                .await;
            assert!(matches!(result, Err(Error::TimedOut(_))), "{result:?}");
            // The capture killed what the instance ran; a second kill finds
            // nothing left.
            instance.kill_all().await.unwrap();
            instance.destroy().await.unwrap();
        });
    }

    pub const TESTS: &[(&str, fn())] = &[
        (
            "the_staging_git_in_an_instance_builds_the_tree_that_it_builds_on_the_host",
            the_staging_git_in_an_instance_builds_the_tree_that_it_builds_on_the_host,
        ),
        (
            "the_instance_of_a_capture_shows_what_sec_6_gives_it_and_no_more",
            the_instance_of_a_capture_shows_what_sec_6_gives_it_and_no_more,
        ),
        (
            "a_staging_step_over_its_time_leaves_no_process_of_the_instance",
            a_staging_step_over_its_time_leaves_no_process_of_the_instance,
        ),
    ];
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
        return linux::shim();
    }
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some(linux::INIT) {
        return linux::first_process();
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
