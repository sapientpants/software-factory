//! `cargo xtask mutants`: the mutation step of `cargo xtask check` (SPEC
//! DEV-2, DEV-2a). `cargo mutants --in-diff` is given the diff from a base
//! commit to the work tree as it stands, new files included.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{check, vm};

/// The files whose code the sandbox tests of 19.4 test, and the plain test
/// run does not, or only in part: in a worker's sandbox, where those tests do not run (DEV-11),
/// the step does not mutate them.
pub const SANDBOX_CODE: &[&str] = &[
    "crates/factory-sandbox/src/bubblewrap.rs",
    "crates/factory-sandbox/src/bubblewrap/init.rs",
    "crates/factory-daemon/src/sandbox_exec.rs",
    "crates/factory-daemon/src/doctor.rs",
];

/// The variable through which the development VM is given the diff that the
/// Mac wrote: the copy of the work tree in the VM holds no `.git` (DEV-3).
pub const DIFF_VARIABLE: &str = "XTASK_MUTANTS_DIFF";

/// The variable through which the development VM tells the step the free
/// space, in KiB, that `cargo mutants` needs there; the step fails by name
/// where less is free, before the tool runs (DEV-2a, DEV-3).
pub const ROOM_VARIABLE: &str = "XTASK_MUTANTS_ROOM";

/// The file below the build output `target` that holds the diff.
pub fn diff_file(target: &Path) -> PathBuf {
    target.join("xtask").join("mutants.diff")
}

pub fn main() -> ExitCode {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    if let Err(error) = std::env::set_current_dir(&root) {
        eprintln!("xtask mutants: cannot enter the repository's root: {error}");
        return ExitCode::FAILURE;
    }
    match run(&root) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            eprintln!("xtask mutants: {failure}");
            ExitCode::FAILURE
        }
    }
}

fn run(root: &Path) -> Result<(), String> {
    let target =
        std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    let file = match std::env::var_os(DIFF_VARIABLE) {
        Some(file) => PathBuf::from(file),
        None => {
            let diff = diff_of_the_work_tree(root, std::env::var_os("SF_BASE_SHA"))?;
            let file = diff_file(&target);
            write(&file, &diff)?;
            file
        }
    };
    let worker = check::is_a_worker(std::env::var_os("SF_SANDBOX").as_deref());
    let room =
        match std::env::var(ROOM_VARIABLE) {
            Ok(room) => Some(room.parse().map_err(|_| {
                format!("`{ROOM_VARIABLE}` holds `{room}`, which is no number of KiB")
            })?),
            Err(_) => None,
        };
    mutate("cargo", &file, &target, worker, room)
}

/// The diff from the base to the work tree at `root`, each found as DEV-2a
/// says. `sf_base_sha` is the value of `SF_BASE_SHA`, where it is set.
pub fn diff_of_the_work_tree(
    root: &Path,
    sf_base_sha: Option<OsString>,
) -> Result<Vec<u8>, String> {
    let base = base(root, sf_base_sha)?;
    eprintln!("xtask mutants: the diff runs from {base} to the work tree");
    diff(root, &base)
}

/// The base commit (DEV-2a): the commit that `sf_base_sha` names where it is
/// set, and otherwise the merge base of `HEAD` and `origin/main`. Where
/// neither gives a commit the step fails by name.
fn base(root: &Path, sf_base_sha: Option<OsString>) -> Result<String, String> {
    if let Some(named) = sf_base_sha {
        let named = named.to_string_lossy().into_owned();
        return git(
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{named}^{{commit}}"),
            ],
            None,
        )
        .map(|output| output.trim().to_owned())
        .map_err(|error| {
            format!(
                "the mutation step has no base: `SF_BASE_SHA` holds `{named}`, which names \
                     no commit of the repository ({error}) (DEV-2a)"
            )
        });
    }
    git(root, &["merge-base", "HEAD", "origin/main"], None)
        .map(|output| output.trim().to_owned())
        .map_err(|error| {
            format!(
                "the mutation step has no base: `SF_BASE_SHA` is not set, and `HEAD` and \
                 `origin/main` have no merge base ({error}); fetch `main` from `origin` \
                 (DEV-2a)"
            )
        })
}

/// The diff from `base` to the work tree at `root`, new files included and
/// the files that git ignores left out. The repository's index is left as
/// it is: a copy of it is given every file of the work tree.
///
/// Git takes a tracked file whose stat data match its index entry for
/// unchanged, and the copy's fresh mtime hides the racy entries whose stat
/// data it would not trust. `--renormalize` adds every tracked file again
/// from its content, so a file rewritten at the same size within a tick of
/// the last write of the index is in the diff too (DEV-2a).
fn diff(root: &Path, base: &str) -> Result<Vec<u8>, String> {
    let index = git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        None,
    )?;
    static COPIES: AtomicUsize = AtomicUsize::new(0);
    let copy = std::env::temp_dir().join(format!(
        "xtask-mutants-index-{}-{}",
        std::process::id(),
        COPIES.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_file(&copy);
    if Path::new(index.trim()).exists() {
        std::fs::copy(index.trim(), &copy)
            .map_err(|error| format!("cannot copy the index of the repository: {error}"))?;
    }
    let diff = git(root, &["add", "--all"], Some(&copy))
        .and_then(|_| git(root, &["add", "--renormalize", "--", ":/"], Some(&copy)))
        .and_then(|_| {
            git_bytes(
                root,
                &[
                    "diff",
                    "--cached",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-renames",
                    "--src-prefix=a/",
                    "--dst-prefix=b/",
                    base,
                ],
                Some(&copy),
            )
        });
    let _ = std::fs::remove_file(&copy);
    diff
}

/// Runs `cargo mutants` on the diff in `file`, with `cargo` as the program,
/// and fails where a mutant survives. An empty diff runs nothing, and the step
/// says that it had nothing to mutate. `mutants.out` is written below
/// `target`, the build output, and not in the work tree. The mutated copies
/// are built without `CARGO_TARGET_DIR`, each in a build output of its own,
/// and lie in `target/mutants.tmp`, which `TMPDIR` names to `cargo mutants`.
///
/// The tests of each mutant include the sandbox tests of 19.4, which nextest
/// sees as ignored unless [`check::SANDBOX_TESTS`] is set: without them every
/// mutant of the sandbox's code survives.
/// In a worker's sandbox (`worker`) they cannot run, and the files of
/// [`SANDBOX_CODE`] are left out of the mutation, which the step says.
///
/// Where `room` is given, the step fails by name where less than that many
/// KiB are free on the disk of the copies, before `cargo mutants` runs: the
/// build of the steps before it may have filled what the check freed (DEV-3).
pub fn mutate(
    cargo: &str,
    file: &Path,
    target: &Path,
    worker: bool,
    room: Option<u64>,
) -> Result<(), String> {
    let diff = std::fs::read(file)
        .map_err(|error| format!("cannot read the diff {}: {error}", file.display()))?;
    if diff.is_empty() {
        eprintln!("xtask mutants: the diff is empty, so there is nothing to mutate");
        return Ok(());
    }
    let mut step: Vec<String> = [
        "mutants",
        "--in-diff",
        &file.to_string_lossy(),
        "--test-tool=nextest",
        "--cargo-arg=--locked",
        "--output",
        &target.to_string_lossy(),
    ]
    .map(str::to_owned)
    .into();
    if worker {
        eprintln!(
            "xtask mutants: in a worker's sandbox the sandbox tests do not run, \
             so {} is not mutated (DEV-11)",
            SANDBOX_CODE.join(", ")
        );
        step.extend(SANDBOX_CODE.iter().map(|path| format!("--exclude={path}")));
    }
    eprintln!("xtask mutants: {cargo} {}", step.join(" "));
    // The copies that `cargo mutants` builds share no build output with the
    // check: with the check's `CARGO_TARGET_DIR` a mutated build would take
    // the place of the check's own (DEV-2a).
    // `cargo mutants` copies the tree and builds each copy below `TMPDIR`. In
    // the development VM `/tmp` is a tmpfs of a few gigabytes, which the
    // copy and its build output filled (DEV-2a), so the copies lie in the
    // build output, on disk.
    // The path is canonical: in CI the build output is `xtask/../target`, and
    // the tests that compare paths below `TMPDIR` failed in the copy with a
    // `..` in it (observed on 2026-12-01).
    let copies = target.join("mutants.tmp");
    std::fs::create_dir_all(&copies)
        .map_err(|error| format!("cannot create {}: {error}", copies.display()))?;
    let copies = std::fs::canonicalize(&copies)
        .map_err(|error| format!("cannot resolve {}: {error}", copies.display()))?;
    if let Some(needed) = room {
        let free = free_below(&copies)?;
        if !vm::enough(free, needed) {
            return Err(format!(
                "the disk of {} has {} free, and `cargo mutants` needs {} for its copies \
                 (DEV-3); `cargo mutants` was not run",
                copies.display(),
                vm::gib(free),
                vm::gib(needed)
            ));
        }
    }
    let mut command = Command::new(cargo);
    command
        .args(&step)
        .env_remove("CARGO_TARGET_DIR")
        .env("TMPDIR", &copies);
    if worker {
        command.env_remove(check::SANDBOX_TESTS.0);
    } else {
        command.env(check::SANDBOX_TESTS.0, check::SANDBOX_TESTS.1);
    }
    let status = command
        .status()
        .map_err(|error| format!("`{cargo} mutants` could not be started: {error}"))?;
    if status.success() {
        return Ok(());
    }
    let report = target.join("mutants.out");
    let failure = format!(
        "`{cargo} mutants` {}: a mutant survived, timed out or the tests failed without one; \
         its report is in {}",
        vm::ended(status),
        report.display()
    );
    // `cargo mutants` keeps the output of each build in its logs, and says of
    // a build that failed for want of space only that it failed (DEV-2a).
    Err(match log_out_of_space(&report) {
        Some(log) => format!(
            "{failure}; a build ran out of space: its log {} says `{}` (DEV-3)",
            log.display(),
            check::NO_SPACE
        ),
        None => failure,
    })
}

/// Whether a build in `log`, a log of `cargo mutants`, says
/// [`check::NO_SPACE`]. The log is made of sections, each under a line that
/// starts with `*** `: the mutation's diff, which quotes the source, and each
/// command with its output, the tests' output among them. Only the sections
/// of a command that builds are read.
fn a_build_says_no_space(log: &[u8]) -> bool {
    let mut building = false;
    log.split(|&byte| byte == b'\n').any(|line| {
        if let Some(header) = line.strip_prefix(b"*** ") {
            building = String::from_utf8_lossy(header)
                .split_whitespace()
                .any(|word| ["build", "check", "--no-run"].contains(&word));
            return false;
        }
        building && check::says_no_space(line)
    })
}

/// The free space of the disk of `directory`, in KiB, as `df -Pk` says.
fn free_below(directory: &Path) -> Result<u64, String> {
    let output = Command::new("df")
        .arg("-Pk")
        .arg(directory)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|error| format!("`df` could not be started: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "`df -Pk {}` {}",
            directory.display(),
            vm::ended(output.status)
        ));
    }
    vm::free_of(&String::from_utf8_lossy(&output.stdout))
}

/// The first file below `report`, in the order of their paths, in which a
/// build says [`check::NO_SPACE`]: one of the logs of `cargo mutants`.
fn log_out_of_space(report: &Path) -> Option<PathBuf> {
    let mut directories = vec![report.to_path_buf()];
    let mut logs = Vec::new();
    while let Some(directory) = directories.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => directories.push(path),
                // A file of the report that is no log has no section of a
                // build, and one that cannot be read is passed over.
                _ => logs.push(path),
            }
        }
    }
    logs.sort();
    logs.into_iter()
        .find(|log| std::fs::read(log).is_ok_and(|text| a_build_says_no_space(&text)))
}

/// Writes `contents` to `file`, creating its directory.
fn write(file: &Path, contents: &[u8]) -> Result<(), String> {
    if let Some(directory) = file.parent() {
        std::fs::create_dir_all(directory)
            .map_err(|error| format!("cannot create {}: {error}", directory.display()))?;
    }
    std::fs::write(file, contents)
        .map_err(|error| format!("cannot write {}: {error}", file.display()))
}

fn git(root: &Path, arguments: &[&str], index: Option<&Path>) -> Result<String, String> {
    git_bytes(root, arguments, index).map(|output| String::from_utf8_lossy(&output).into_owned())
}

/// Runs git in `root` with `index` as its index where it is given, and
/// returns what it printed.
fn git_bytes(root: &Path, arguments: &[&str], index: Option<&Path>) -> Result<Vec<u8>, String> {
    let call = format!("git {}", arguments.join(" "));
    let mut command = Command::new("git");
    command
        .args(arguments)
        .current_dir(root)
        .stderr(Stdio::piped());
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let output = command
        .output()
        .map_err(|error| format!("`{call}` could not be started: {error}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let said = String::from_utf8_lossy(&output.stderr);
        let said = said.trim();
        Err(match said {
            "" => format!("`{call}` {}", vm::ended(output.status)),
            said => format!("`{call}` {}: {said}", vm::ended(output.status)),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::*;

    /// A fresh directory for one test, removed when the value is dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(test: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("xtask-mutants-{}-{test}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create the scratch directory");
            Self(path)
        }

        fn write(&self, file: &str, contents: &str) {
            let path = self.0.join(file);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("create a directory");
            std::fs::write(path, contents).expect("write a file");
        }

        /// A repository with one commit, which holds `.gitignore` and `kept`.
        fn repository(test: &str) -> Self {
            let scratch = Self::new(test);
            git_in(&scratch.0, &["init", "--quiet"]);
            scratch.write(".gitignore", "/target\n");
            scratch.write("kept", "one\n");
            git_in(&scratch.0, &["add", "--all"]);
            git_in(&scratch.0, &["commit", "--quiet", "-m", "first"]);
            scratch
        }

        fn head(&self) -> String {
            let output = Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(&self.0)
                .output()
                .expect("run git");
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        }

        /// A stand-in `cargo` that records its arguments and exits with `exit`.
        fn cargo(&self, exit: i32) -> String {
            let cargo = self.0.join("cargo");
            std::fs::write(
                &cargo,
                format!(
                    "#!/bin/sh\necho \"$* with SF_SANDBOX_TESTS=$SF_SANDBOX_TESTS\" >> '{runs}'\n\
                     test -d \"$TMPDIR\" && echo \"$TMPDIR\" > '{tmpdir}'\nexit {exit}\n",
                    runs = self.0.join("runs").display(),
                    tmpdir = self.0.join("tmpdir").display()
                ),
            )
            .expect("write the stand-in cargo");
            let status = Command::new("chmod")
                .arg("+x")
                .arg(&cargo)
                .status()
                .expect("run chmod");
            assert!(status.success());
            cargo.to_string_lossy().into_owned()
        }

        fn runs(&self) -> Option<String> {
            std::fs::read_to_string(self.0.join("runs")).ok()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Runs git in `directory`, cut off from the configuration of whoever
    /// runs the test.
    fn git_in(directory: &Path, arguments: &[&str]) {
        let status = Command::new("git")
            .args(arguments)
            .current_dir(directory)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE")
            .status()
            .expect("run git");
        assert!(status.success(), "git {arguments:?}");
    }

    fn text(diff: &[u8]) -> String {
        String::from_utf8_lossy(diff).into_owned()
    }

    #[test]
    fn the_diff_runs_to_the_work_tree_with_its_new_files_and_without_what_git_ignores() {
        let scratch = Scratch::repository("work-tree");
        let base = scratch.head();
        scratch.write("kept", "two\n");
        scratch.write("src/new.rs", "fn new() {}\n");
        scratch.write("target/built", "built\n");

        let diff = text(&diff(&scratch.0, &base).expect("the diff"));

        assert!(diff.contains("diff --git a/kept b/kept"), "{diff}");
        assert!(diff.contains("+two"), "{diff}");
        assert!(
            diff.contains("diff --git a/src/new.rs b/src/new.rs"),
            "{diff}"
        );
        assert!(diff.contains("+fn new() {}"), "{diff}");
        assert!(!diff.contains("target/built"), "{diff}");
    }

    #[test]
    fn the_diff_holds_a_file_rewritten_with_the_stat_data_of_its_index_entry() {
        let scratch = Scratch::repository("stat");
        let base = scratch.head();
        // Git compares no ctime, and the index records an mtime well before
        // its own, so the entry is not racy and git trusts its stat data.
        git_in(&scratch.0, &["config", "core.trustctime", "false"]);
        let kept = scratch.0.join("kept");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let set_mtime = || {
            std::fs::File::options()
                .write(true)
                .open(&kept)
                .and_then(|file| file.set_modified(old))
                .expect("set the mtime of kept");
        };
        set_mtime();
        git_in(&scratch.0, &["update-index", "--refresh"]);
        // The same size, the same inode and, set back, the same mtime.
        scratch.write("kept", "two\n");
        set_mtime();

        let diff = text(&diff(&scratch.0, &base).expect("the diff"));

        assert!(diff.contains("diff --git a/kept b/kept"), "{diff}");
        assert!(diff.contains("+two"), "{diff}");
    }

    #[test]
    fn the_diff_leaves_the_index_of_the_repository_as_it_is() {
        let scratch = Scratch::repository("index");
        let base = scratch.head();
        scratch.write("untracked", "new\n");
        let index = scratch.0.join(".git/index");
        let before = std::fs::read(&index).expect("read the index");

        diff(&scratch.0, &base).expect("the diff");

        assert_eq!(std::fs::read(&index).expect("read the index"), before);
    }

    #[test]
    fn the_base_is_the_commit_that_sf_base_sha_names() {
        let scratch = Scratch::repository("named");
        let first = scratch.head();
        scratch.write("second", "two\n");
        git_in(&scratch.0, &["add", "second"]);
        git_in(&scratch.0, &["commit", "--quiet", "-m", "second"]);
        let second = scratch.head();
        // A remote-tracking `main` that would give another base.
        git_in(
            &scratch.0,
            &["update-ref", "refs/remotes/origin/main", &second],
        );

        let base = base(&scratch.0, Some(first.clone().into())).expect("a base");
        let diff =
            text(&diff_of_the_work_tree(&scratch.0, Some(first.clone().into())).expect("the diff"));

        assert_eq!(base, first);
        assert!(diff.contains("b/second"), "{diff}");
    }

    #[test]
    fn without_sf_base_sha_the_base_is_the_merge_base_of_head_and_origin_main() {
        let scratch = Scratch::repository("merge-base");
        let first = scratch.head();
        git_in(
            &scratch.0,
            &["update-ref", "refs/remotes/origin/main", &first],
        );
        scratch.write("committed", "on the branch\n");
        git_in(&scratch.0, &["add", "committed"]);
        git_in(&scratch.0, &["commit", "--quiet", "-m", "on the branch"]);

        let base = base(&scratch.0, None).expect("a base");
        let diff = text(&diff_of_the_work_tree(&scratch.0, None).expect("the diff"));

        assert_eq!(base, first);
        assert!(diff.contains("+on the branch"), "{diff}");
    }

    #[test]
    fn a_sf_base_sha_that_names_no_commit_fails_by_name() {
        let scratch = Scratch::repository("no-commit");
        git_in(
            &scratch.0,
            &["update-ref", "refs/remotes/origin/main", &scratch.head()],
        );

        let failure = base(&scratch.0, Some("0123456789abcdef".into())).expect_err("no base");

        assert!(failure.contains("mutation step"), "{failure}");
        assert!(failure.contains("`SF_BASE_SHA`"), "{failure}");
        assert!(failure.contains("0123456789abcdef"), "{failure}");
    }

    #[test]
    fn without_sf_base_sha_and_origin_main_the_step_fails_by_name() {
        let scratch = Scratch::repository("no-origin");

        let failure = base(&scratch.0, None).expect_err("no base");

        assert!(failure.contains("mutation step"), "{failure}");
        assert!(failure.contains("`origin/main`"), "{failure}");
    }

    #[test]
    fn the_diff_is_written_to_its_file_with_its_directory() {
        let scratch = Scratch::new("write");
        let file = scratch.0.join("target/xtask/mutants.diff");

        write(&file, b"the diff\n").expect("write the diff");

        assert_eq!(std::fs::read(&file).expect("read the diff"), b"the diff\n");
    }

    #[test]
    fn an_empty_diff_says_that_it_had_nothing_to_mutate_and_runs_nothing() {
        let scratch = Scratch::new("empty");
        let cargo = scratch.cargo(2);
        let file = scratch.0.join("mutants.diff");
        std::fs::write(&file, "").expect("write the diff");

        let outcome = mutate(&cargo, &file, &scratch.0.join("target"), false, None);

        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(scratch.runs(), None, "cargo ran");
    }

    #[test]
    fn a_diff_is_given_to_cargo_mutants_and_its_passing_run_passes() {
        let scratch = Scratch::new("passes");
        let cargo = scratch.cargo(0);
        let file = scratch.0.join("mutants.diff");
        std::fs::write(&file, "diff --git a/x b/x\n").expect("write the diff");
        let target = scratch.0.join("target");

        let outcome = mutate(&cargo, &file, &target, false, None);

        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(
            scratch.runs().as_deref(),
            Some(
                format!(
                    "mutants --in-diff {} --test-tool=nextest --cargo-arg=--locked --output {} \
                     with SF_SANDBOX_TESTS=process\n",
                    file.display(),
                    target.display()
                )
                .as_str()
            )
        );
        // The copies lie in the build output, which exists, and not in /tmp.
        let copies = std::fs::canonicalize(target.join("mutants.tmp")).expect("resolve");
        assert_eq!(
            std::fs::read_to_string(scratch.0.join("tmpdir")).ok(),
            Some(format!("{}\n", copies.display()))
        );
    }

    #[test]
    fn the_directory_of_the_copies_is_named_without_a_dot_dot() {
        let scratch = Scratch::new("dot-dot");
        let cargo = scratch.cargo(0);
        let file = scratch.0.join("mutants.diff");
        std::fs::write(&file, "diff --git a/x b/x\n").expect("write the diff");
        std::fs::create_dir_all(scratch.0.join("xtask")).expect("create xtask");
        // The build output as CI names it, `xtask/../target`.
        let target = scratch.0.join("xtask").join("..").join("target");

        let outcome = mutate(&cargo, &file, &target, false, None);

        assert!(outcome.is_ok(), "{outcome:?}");
        let named = std::fs::read_to_string(scratch.0.join("tmpdir")).expect("read TMPDIR");
        assert!(!named.contains(".."), "{named}");
        let copies =
            std::fs::canonicalize(scratch.0.join("target").join("mutants.tmp")).expect("resolve");
        assert_eq!(named, format!("{}\n", copies.display()));
    }

    #[test]
    fn in_a_workers_sandbox_the_sandboxs_code_is_not_mutated() {
        let scratch = Scratch::new("worker");
        let cargo = scratch.cargo(0);
        let file = scratch.0.join("mutants.diff");
        std::fs::write(&file, "diff --git a/x b/x\n").expect("write the diff");
        let target = scratch.0.join("target");

        let outcome = mutate(&cargo, &file, &target, true, None);

        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(
            scratch.runs().as_deref(),
            Some(
                format!(
                    "mutants --in-diff {} --test-tool=nextest --cargo-arg=--locked --output {} \
                     --exclude=crates/factory-sandbox/src/bubblewrap.rs \
                     --exclude=crates/factory-sandbox/src/bubblewrap/init.rs \
                     --exclude=crates/factory-daemon/src/sandbox_exec.rs \
                     --exclude=crates/factory-daemon/src/doctor.rs with SF_SANDBOX_TESTS=\n",
                    file.display(),
                    target.display()
                )
                .as_str()
            )
        );
    }

    #[test]
    fn the_sandboxs_code_is_a_file_of_the_tree() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        for path in SANDBOX_CODE {
            assert!(root.join(path).is_file(), "{path}");
        }
    }

    #[test]
    fn a_surviving_mutant_fails_the_step_by_name() {
        let scratch = Scratch::new("survives");
        // `cargo mutants` exits with 2 where a mutant was missed.
        let cargo = scratch.cargo(2);
        let file = scratch.0.join("mutants.diff");
        std::fs::write(&file, "diff --git a/x b/x\n").expect("write the diff");

        let failure =
            mutate(&cargo, &file, &scratch.0.join("target"), false, None).expect_err("it fails");

        assert!(failure.contains("mutants"), "{failure}");
        assert!(failure.contains("exit code 2"), "{failure}");
        assert!(failure.contains("survived"), "{failure}");
        assert!(!failure.contains("space"), "{failure}");
    }

    #[test]
    fn a_build_that_ran_out_of_space_fails_the_step_by_name_with_its_log() {
        let scratch = Scratch::new("no-space");
        let cargo = scratch.cargo(4);
        let file = scratch.0.join("mutants.diff");
        std::fs::write(&file, "diff --git a/x b/x\n").expect("write the diff");
        scratch.write("target/mutants.out/log/a.log", "test result: ok\n");
        scratch.write(
            "target/mutants.out/log/baseline.log",
            "*** /bin/cargo nextest run --no-run --locked\n\
             error: failed to write: No space left on device (os error 28)\n",
        );
        scratch.write(
            "target/mutants.out/outcomes.json",
            "No space left on device",
        );

        let failure =
            mutate(&cargo, &file, &scratch.0.join("target"), false, None).expect_err("it fails");

        assert!(failure.contains("exit code 4"), "{failure}");
        assert!(failure.contains("survived"), "{failure}");
        assert!(failure.contains("ran out of space"), "{failure}");
        assert!(
            failure.contains("mutants.out/log/baseline.log says `No space left on device`"),
            "{failure}"
        );
    }

    #[test]
    fn without_the_room_it_needs_the_step_fails_by_name_before_cargo_mutants_runs() {
        let scratch = Scratch::new("no-room");
        let cargo = scratch.cargo(0);
        let file = scratch.0.join("mutants.diff");
        std::fs::write(&file, "diff --git a/x b/x\n").expect("write the diff");

        let failure = mutate(
            &cargo,
            &file,
            &scratch.0.join("target"),
            false,
            Some(u64::MAX),
        )
        .expect_err("there is never room");

        assert!(
            failure.contains("free, and `cargo mutants` needs"),
            "{failure}"
        );
        assert_eq!(scratch.runs(), None, "cargo mutants ran");
    }

    #[test]
    fn with_the_room_it_needs_the_step_runs_cargo_mutants() {
        let scratch = Scratch::new("room");
        let cargo = scratch.cargo(0);
        let file = scratch.0.join("mutants.diff");
        std::fs::write(&file, "diff --git a/x b/x\n").expect("write the diff");

        let outcome = mutate(&cargo, &file, &scratch.0.join("target"), false, Some(1));

        assert!(outcome.is_ok(), "{outcome:?}");
        assert!(scratch.runs().is_some(), "cargo mutants did not run");
    }

    #[test]
    fn the_free_space_of_a_directory_is_that_of_its_disk() {
        let scratch = Scratch::new("free");

        let free = free_below(&scratch.0).expect("df reads the disk");

        // Every disk that runs the tests has more than two KiB free.
        assert!(free > 2, "{free}");
        assert!(free_below(&scratch.0.join("absent")).is_err());
    }

    #[test]
    fn only_a_log_that_says_it_names_a_want_of_space() {
        let scratch = Scratch::new("logs");
        let report = scratch.0.join("mutants.out");
        scratch.write("mutants.out/outcomes.json", "No space left on device");
        scratch.write("mutants.out/log/a.log", "ok\n");
        std::fs::create_dir_all(report.join("log/dir.log")).expect("create a directory");

        assert_eq!(log_out_of_space(&report), None);

        scratch.write(
            "mutants.out/log/dir.log/b.log",
            "*** /bin/cargo build --tests\nNo space left on device\n",
        );
        assert_eq!(
            log_out_of_space(&report),
            Some(report.join("log/dir.log/b.log"))
        );
    }

    #[test]
    fn a_want_of_space_counts_in_the_output_of_a_build_alone() {
        let log = |text: &str| a_build_says_no_space(text.as_bytes());
        let diff = "*** mutation diff:\n pub const NO_SPACE: &str = \"No space left on device\";\n";
        let tests = "*** /bin/cargo nextest run --locked\n  left: \"No space left on device\"\n";

        assert!(!log(diff));
        assert!(!log(tests));
        assert!(!log("No space left on device\n"), "before any section");
        for build in [
            "cargo build --tests",
            "cargo check",
            "cargo nextest run --no-run",
        ] {
            let said = format!("{diff}*** /bin/{build}\nerror: No space left on device\n");
            assert!(log(&said), "{build}");
        }
        assert!(!log(&format!(
            "*** /bin/cargo build\n*** result: Success\n{}",
            "No space left on device\n"
        )));
    }
}
