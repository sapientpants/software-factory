//! `cargo xtask coverage`: the coverage step of `cargo xtask check` (SPEC
//! DEV-2, DEV-2a). It runs `cargo llvm-cov nextest --workspace --locked`,
//! and then removes every profile file that the run left in the work tree.

use std::path::Path;
use std::process::{Command, ExitCode};

use crate::{tree, vm};

/// The extension of a profile file of LLVM's instrumentation.
const PROFILE: &str = "profraw";

/// Runs in the directory that it is started in: `cargo xtask check` starts
/// each of its steps in the repository's root (DEV-1). The task does not go
/// to the root by itself, as the other tasks do, so that its test can run
/// it on a tree of its own and never sweeps the repository.
pub fn main() -> ExitCode {
    let root = match std::env::current_dir() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("xtask coverage: cannot read the current directory: {error}");
            return ExitCode::FAILURE;
        }
    };
    match run("cargo", &root) {
        Ok(removed) => {
            eprintln!("xtask coverage: removed {removed} profile file(s) from the work tree");
            ExitCode::SUCCESS
        }
        Err(failure) => {
            eprintln!("xtask coverage: {failure}");
            ExitCode::FAILURE
        }
    }
}

/// Runs `cargo llvm-cov nextest --workspace --locked` in `root` with
/// `cargo`, then sweeps the work tree whatever the outcome: a run that
/// failed left its files too. Returns how many files the sweep removed.
fn run(cargo: &str, root: &Path) -> Result<usize, String> {
    let status = Command::new(cargo)
        .args(["llvm-cov", "nextest", "--workspace", "--locked"])
        .current_dir(root)
        .status();
    let swept = sweep(root);
    let ran = match status {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("`{cargo} llvm-cov` {}", vm::ended(status))),
        Err(error) => Err(format!("`{cargo} llvm-cov` could not be started: {error}")),
    };
    match (ran, swept) {
        (Ok(()), swept) => swept,
        (Err(failure), Ok(_)) => Err(failure),
        (Err(failure), Err(swept)) => Err(format!("{failure}; {swept}")),
    }
}

/// Removes every profile file below `root`, outside `.git` and `target` at
/// the root, and returns how many it removed. The build output keeps those
/// of `cargo llvm-cov` itself, which its report reads. A file that cannot
/// be removed does not stop the sweep: each is named in the error.
fn sweep(root: &Path) -> Result<usize, String> {
    let mut removed = 0;
    let mut kept = Vec::new();
    for file in tree::files(root) {
        if file
            .extension()
            .is_some_and(|extension| extension == PROFILE)
        {
            let path = root.join(&file);
            match std::fs::remove_file(&path) {
                Ok(()) => removed += 1,
                Err(error) => kept.push(format!("{}: {error}", path.display())),
            }
        }
    }
    if kept.is_empty() {
        Ok(removed)
    } else {
        Err(format!("cannot remove {}", kept.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;

    use super::*;
    use crate::tree::Tree;

    /// The profile file that the stand-in cargo leaves.
    const LEFT: &str = "crates/factory-cli/default_1814_0_7858.profraw";

    /// A stand-in for cargo that records its arguments in `runs` outside
    /// the tree, leaves a profile file in a crate's directory, as an
    /// instrumented binary does, and exits with `code`.
    fn cargo_that_leaves_a_profile(tree: &Tree, code: u8) -> String {
        std::fs::create_dir_all(tree.0.join("target")).expect("create the build output");
        let cargo = tree.0.join("target/cargo");
        std::fs::write(
            &cargo,
            format!(
                "#!/bin/sh\necho \"$*\" > target/runs\n\
                 echo p > {LEFT}\nexit {code}\n"
            ),
        )
        .expect("write the stand-in cargo");
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755))
            .expect("make the stand-in cargo executable");
        cargo.to_string_lossy().into_owned()
    }

    #[test]
    fn the_step_runs_llvm_cov_and_removes_the_profiles_that_the_run_left() {
        let tree = Tree::new("coverage-run").with("crates/factory-cli/src/main.rs", "");
        let cargo = cargo_that_leaves_a_profile(&tree, 0);

        assert_eq!(run(&cargo, &tree.0), Ok(1));

        let runs = std::fs::read_to_string(tree.0.join("target/runs")).expect("cargo ran");
        assert_eq!(runs, "llvm-cov nextest --workspace --locked\n");
        assert!(!tree.0.join(LEFT).exists());
    }

    #[test]
    fn a_run_that_fails_fails_the_step_and_still_leaves_no_profile() {
        let tree = Tree::new("coverage-fails").with("crates/factory-cli/src/main.rs", "");
        let cargo = cargo_that_leaves_a_profile(&tree, 3);

        let failure = run(&cargo, &tree.0).expect_err("the step fails");

        assert!(failure.contains("llvm-cov"), "{failure}");
        assert!(failure.contains('3'), "{failure}");
        assert!(!tree.0.join(LEFT).exists());
    }

    #[test]
    fn a_cargo_that_does_not_start_fails_the_step() {
        let tree = Tree::new("coverage-no-cargo").with("crates/x.profraw", "p");

        let failure = run("xtask-no-such-cargo", &tree.0).expect_err("the step fails");

        assert!(failure.contains("could not be started"), "{failure}");
        assert!(!failure.contains("cannot remove"), "{failure}");
        assert!(!tree.0.join("crates/x.profraw").exists());
    }

    #[test]
    fn the_sweep_removes_the_profile_files_of_the_work_tree_and_nothing_else() {
        let tree = Tree::new("coverage-sweep")
            .with("crates/factory-cli/default_1814_0_78582.profraw", "p")
            .with("crates/factory-proc/default_8304_0_109969.profraw", "p")
            .with("crates/factory-cli/src/main.rs", "fn main() {}")
            .with("crates/factory-cli/profraw", "a file of that name")
            .with("crates/factory-cli/notes.profraw.md", "text")
            .with("target/llvm-cov-target/sf-1-2.profraw", "kept")
            .with(".git/x.profraw", "kept");

        assert_eq!(sweep(&tree.0), Ok(2));

        assert_eq!(
            tree::files(&tree.0),
            [
                "crates/factory-cli/notes.profraw.md",
                "crates/factory-cli/profraw",
                "crates/factory-cli/src/main.rs",
            ]
            .map(PathBuf::from)
        );
        assert!(
            tree.0
                .join("target/llvm-cov-target/sf-1-2.profraw")
                .exists()
        );
        assert!(tree.0.join(".git/x.profraw").exists());
    }

    #[test]
    fn a_file_that_cannot_be_removed_is_named_and_the_sweep_goes_on() {
        let tree = Tree::new("coverage-kept")
            .with("crates/a/default_1_0_1.profraw", "p")
            .with("crates/b/default_2_0_2.profraw", "p");
        let locked = tree.0.join("crates/a");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555))
            .expect("make the directory read-only");

        let outcome = sweep(&tree.0);

        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755))
            .expect("make the directory writable again");
        let failure = outcome.expect_err("one file is kept");
        assert!(failure.contains("default_1_0_1.profraw"), "{failure}");
        assert!(!tree.0.join("crates/b/default_2_0_2.profraw").exists());
    }

    #[test]
    fn a_tree_without_profile_files_is_left_as_it_is() {
        let tree = Tree::new("coverage-none").with("README.md", "text");

        assert_eq!(sweep(&tree.0), Ok(0));
        assert!(tree.0.join("README.md").exists());
    }
}
