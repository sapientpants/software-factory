//! The advisory database that the host fetches and shows a worker (SPEC
//! VAL-1, VAL-1a): when a `sf run` fetches it, what a fetch that fails
//! leaves, and the mount of an instance. Each test fetches from a
//! repository of its own on this host, so none needs the network.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use factory_core::ecosystem::{AdvisoryDatabase, Ecosystem as _, Rust};
use factory_daemon::advisory::{self, DAILY, Fetched};
use factory_daemon::sandbox_exec::HOME;
use factory_git::{GitCli, Remote};
use factory_sandbox::{Access, Mount};
use tokio_util::sync::CancellationToken;

/// What the tests add to a day, since the clone writes its time after the
/// `now` that the first fetch is given.
const MINUTE: Duration = Duration::from_secs(60);

fn database() -> AdvisoryDatabase {
    Rust.advisory_database()
}

/// A fresh directory for one test, removed when the value is dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sf-advisory-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap_or_else(|error| panic!("{error}"));
        Self(
            path.canonicalize()
                .unwrap_or_else(|error| panic!("{error}")),
        )
    }

    fn data_dir(&self) -> PathBuf {
        self.0.join("data")
    }

    fn clone(&self) -> PathBuf {
        advisory::clone_dir(&self.data_dir(), &database())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn git_program() -> PathBuf {
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .map(|dir| dir.join("git"))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("no git on PATH"))
}

/// Runs git with `args` in `dir`, with a fixed identity and no
/// configuration of the account that runs the test.
fn git(dir: &Path, args: &[&str]) {
    let mut command = factory_daemon::process::Command::new(git_program());
    command
        .args(args)
        .current_dir(dir)
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/nonexistent")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid");
    let status = run(async {
        let mut process = command
            .spawn(tokio::io::sink())
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        while process
            .next_line()
            .await
            .unwrap_or_else(|error| panic!("{error}"))
            .is_some()
        {}
        process
            .wait()
            .await
            .unwrap_or_else(|error| panic!("{error}"))
    });
    assert!(status.success(), "git {args:?}: {status}");
}

/// A repository that stands in for RustSec's, with one commit.
fn upstream(scratch: &Scratch) -> Remote {
    let work = scratch.0.join("upstream");
    std::fs::create_dir_all(work.join("crates/a")).unwrap_or_else(|error| panic!("{error}"));
    std::fs::write(work.join("crates/a/RUSTSEC-1.md"), "one\n")
        .unwrap_or_else(|error| panic!("{error}"));
    git(&work, &["init", "-q", "-b", "main"]);
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "one"]);
    Remote::path(&work).unwrap_or_else(|error| panic!("{error}"))
}

fn gone(scratch: &Scratch) -> Remote {
    Remote::path(&scratch.0.join("gone")).unwrap_or_else(|error| panic!("{error}"))
}

fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|error| panic!("{error}"))
        .block_on(future)
}

fn fetch(scratch: &Scratch, remote: &Remote, now: SystemTime) -> Fetched {
    let git = GitCli::new(git_program());
    run(advisory::fetch(
        &git,
        &scratch.clone(),
        remote,
        now,
        &CancellationToken::new(),
    ))
}

fn fetch_head(scratch: &Scratch) -> PathBuf {
    scratch.clone().join(".git/FETCH_HEAD")
}

fn modified(file: &Path) -> SystemTime {
    std::fs::metadata(file)
        .and_then(|meta| meta.modified())
        .unwrap_or_else(|error| panic!("{}: {error}", file.display()))
}

fn set_modified(file: &Path, time: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(file)
        .and_then(|handle| handle.set_times(std::fs::FileTimes::new().set_modified(time)))
        .unwrap_or_else(|error| panic!("{}: {error}", file.display()));
}

#[test]
fn the_clone_lies_in_the_data_directory_under_the_name_that_the_check_tool_gives_it() {
    assert_eq!(
        advisory::clone_dir(Path::new("/srv/sf/data"), &database()),
        Path::new("/srv/sf/data/advisory-dbs/advisory-db-3157b0e258782691")
    );
}

#[test]
fn a_run_without_a_clone_clones_the_database() {
    let scratch = Scratch::new("first");
    let remote = upstream(&scratch);

    assert_eq!(
        fetch(&scratch, &remote, SystemTime::now()),
        Fetched::Updated
    );

    assert!(scratch.clone().join("crates/a/RUSTSEC-1.md").is_file());
    assert!(advisory::last_fetch(&scratch.clone()).is_some());
}

#[test]
fn a_run_within_a_day_of_the_last_good_fetch_fetches_nothing() {
    let scratch = Scratch::new("recent");
    let remote = upstream(&scratch);
    let now = SystemTime::now();
    assert_eq!(fetch(&scratch, &remote, now), Fetched::Updated);

    // The remote is gone, so a fetch would fail.
    let later = now + DAILY - MINUTE;
    assert_eq!(fetch(&scratch, &gone(&scratch), later), Fetched::Recent);
}

#[test]
fn a_run_a_day_to_the_moment_after_the_last_good_fetch_fetches() {
    let scratch = Scratch::new("day");
    let remote = upstream(&scratch);
    let now = SystemTime::now();
    fetch(&scratch, &remote, now);
    let last = advisory::last_fetch(&scratch.clone()).unwrap_or_else(|| panic!("no clone"));

    // The remote is gone, so the fetch is tried and fails.
    assert!(matches!(
        fetch(&scratch, &gone(&scratch), last + DAILY),
        Fetched::Failed(_)
    ));
}

#[test]
fn a_run_a_day_after_the_last_good_fetch_fetches_and_writes_fetch_head() {
    let scratch = Scratch::new("daily");
    let remote = upstream(&scratch);
    let now = SystemTime::now();
    assert_eq!(fetch(&scratch, &remote, now), Fetched::Updated);

    assert_eq!(
        fetch(&scratch, &remote, now + DAILY + MINUTE),
        Fetched::Updated
    );

    assert!(fetch_head(&scratch).is_file());
}

/// A stand-in for `git` that does what a fetch that fails did in probe
/// P-38: it writes an empty `FETCH_HEAD` into the repository that it is
/// named, and fails.
fn failing_git(scratch: &Scratch) -> GitCli {
    use std::os::unix::fs::PermissionsExt as _;
    let program = scratch.0.join("failing-git");
    std::fs::write(
        &program,
        "#!/bin/sh\nfor arg in \"$@\"; do\n  case \"$arg\" in --git-dir=*) dir=\"${arg#--git-dir=}\";; esac\ndone\n\
         : > \"$dir/FETCH_HEAD\"\nexit 1\n",
    )
    .unwrap_or_else(|error| panic!("{error}"));
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|error| panic!("{error}"));
    GitCli::new(program)
}

/// A stand-in for `git` that writes an empty `FETCH_HEAD`, as a fetch does
/// before it ends, and then hangs.
fn hanging_git(scratch: &Scratch) -> GitCli {
    use std::os::unix::fs::PermissionsExt as _;
    let program = scratch.0.join("hanging-git");
    std::fs::write(
        &program,
        "#!/bin/sh\nfor arg in \"$@\"; do\n  case \"$arg\" in --git-dir=*) dir=\"${arg#--git-dir=}\";; esac\ndone\n\
         : > \"$dir/FETCH_HEAD\"\nexec sleep 60\n",
    )
    .unwrap_or_else(|error| panic!("{error}"));
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|error| panic!("{error}"));
    GitCli::new(program)
}

fn fetch_failing(scratch: &Scratch, now: SystemTime) -> advisory::Failure {
    let git = failing_git(scratch);
    match run(advisory::fetch(
        &git,
        &scratch.clone(),
        &gone(scratch),
        now,
        &CancellationToken::new(),
    )) {
        Fetched::Failed(failure) => failure,
        other => panic!("the stand-in's fetch gave {other:?}"),
    }
}

#[test]
fn a_fetch_that_fails_puts_back_the_time_of_the_last_good_fetch() {
    let scratch = Scratch::new("fails");
    let remote = upstream(&scratch);
    let now = SystemTime::now();
    fetch(&scratch, &remote, now);
    fetch(&scratch, &remote, now + DAILY + MINUTE);
    let eight_days_ago = now - 8 * DAILY;
    set_modified(&fetch_head(&scratch), eight_days_ago);

    let failure = fetch_failing(&scratch, now);

    assert_eq!(modified(&fetch_head(&scratch)), eight_days_ago);
    assert_eq!(failure.age, Some(8 * DAILY));
    assert!(
        failure.text().contains("192 hours old"),
        "{}",
        failure.text()
    );
}

#[test]
fn a_fetch_that_fails_into_a_clone_without_fetch_head_leaves_none() {
    let scratch = Scratch::new("no-fetch-head");
    let remote = upstream(&scratch);
    let now = SystemTime::now();
    fetch(&scratch, &remote, now);
    assert!(!fetch_head(&scratch).exists());
    set_modified(&scratch.clone().join(".git/HEAD"), now - 2 * DAILY);

    let failure = fetch_failing(&scratch, now);

    assert!(!fetch_head(&scratch).exists());
    assert_eq!(failure.age, Some(2 * DAILY));
}

#[test]
fn a_fetch_that_a_shutdown_cuts_off_puts_back_the_time_of_the_last_good_fetch() {
    let scratch = Scratch::new("interrupted");
    let remote = upstream(&scratch);
    let now = SystemTime::now();
    fetch(&scratch, &remote, now);
    fetch(&scratch, &remote, now + DAILY + MINUTE);
    let eight_days_ago = now - 8 * DAILY;
    set_modified(&fetch_head(&scratch), eight_days_ago);
    let git = hanging_git(&scratch);
    let shutdown = CancellationToken::new();

    let clone = scratch.clone();
    let fetched = run(async {
        let file = fetch_head(&scratch);
        let fetch = advisory::fetch(&git, &clone, &remote, now, &shutdown);
        tokio::pin!(fetch);
        // Once the stand-in has written the file, as a fetch would.
        let written = async {
            while modified(&file) == eight_days_ago {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::select! {
            fetched = &mut fetch => fetched,
            () = written => {
                shutdown.cancel();
                fetch.await
            }
        }
    });

    assert_eq!(fetched, Fetched::Interrupted);
    assert_eq!(modified(&fetch_head(&scratch)), eight_days_ago);
}

#[test]
fn a_first_fetch_that_fails_leaves_no_clone_and_says_so() {
    let scratch = Scratch::new("none");

    let Fetched::Failed(failure) = fetch(&scratch, &gone(&scratch), SystemTime::now()) else {
        panic!("the fetch from a remote that is gone passed");
    };

    assert!(!scratch.clone().exists());
    assert_eq!(failure.age, None);
    assert!(!failure.error.contains("put back"), "{}", failure.error);
    assert!(
        failure.text().contains("there is no clone"),
        "{}",
        failure.text()
    );
}

#[test]
fn an_instance_is_shown_the_clone_read_only_below_a_home_of_its_own() {
    let scratch = Scratch::new("mount");
    let remote = upstream(&scratch);
    fetch(&scratch, &remote, SystemTime::now());
    let home = scratch.0.join("exec/1/home");
    std::fs::create_dir_all(&home).unwrap_or_else(|error| panic!("{error}"));

    let mount = advisory::mount(&scratch.data_dir(), &database(), &home)
        .unwrap_or_else(|error| panic!("{error}"));

    assert_eq!(
        mount,
        Some(Mount {
            host: scratch.clone(),
            sandbox: Path::new(HOME).join(database().shown_at),
            access: Access::ReadOnly,
        })
    );
    // The mount point, in the instance's own home, which stays writable.
    assert!(home.join(database().shown_at).is_dir());
}

#[test]
fn without_a_clone_an_instance_is_shown_none() {
    let scratch = Scratch::new("no-mount");
    let home = scratch.0.join("home");
    std::fs::create_dir_all(&home).unwrap_or_else(|error| panic!("{error}"));

    let mount = advisory::mount(&scratch.data_dir(), &database(), &home)
        .unwrap_or_else(|error| panic!("{error}"));

    assert_eq!(mount, None);
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0);
}
