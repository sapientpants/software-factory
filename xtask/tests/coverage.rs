//! `cargo xtask coverage` as `cargo xtask check` runs it (SPEC DEV-2a): its
//! exit code and what it says. The task runs in a tree of the test's own,
//! with a stand-in for cargo, so that it never sweeps the repository.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A fresh directory for one test, removed when the value is dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("xtask-coverage-task-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("bin")).expect("create the scratch directory");
        std::fs::create_dir_all(path.join("tree/crates/factory-cli")).expect("create the tree");
        Self(path)
    }

    fn tree(&self) -> PathBuf {
        self.0.join("tree")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The profile file that the stand-in cargo leaves in the tree.
const LEFT: &str = "crates/factory-cli/default_1814_0_7858.profraw";

/// Runs the task in the scratch tree, with a stand-in cargo that leaves a
/// profile file and exits with `code` as the one `cargo` it finds.
fn coverage(scratch: &Scratch, code: u8) -> Output {
    let cargo = scratch.0.join("bin/cargo");
    std::fs::write(&cargo, format!("#!/bin/sh\necho p > {LEFT}\nexit {code}\n"))
        .expect("write the stand-in cargo");
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755))
        .expect("make the stand-in cargo executable");
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("coverage")
        .current_dir(scratch.tree())
        .env("PATH", scratch.0.join("bin"))
        .output()
        .expect("run xtask")
}

fn left(tree: &Path) -> bool {
    tree.join(LEFT).exists()
}

#[test]
fn a_run_that_passes_passes_the_task_and_leaves_no_profile() {
    let scratch = Scratch::new("passes");

    let output = coverage(&scratch, 0);

    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    assert!(said.contains("removed 1 profile file(s)"), "{said}");
    assert!(!left(&scratch.tree()));
}

#[test]
fn a_run_that_fails_fails_the_task_by_name_and_leaves_no_profile() {
    let scratch = Scratch::new("fails");

    let output = coverage(&scratch, 3);

    let said = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{said}");
    assert!(
        said.contains("`cargo llvm-cov` failed with exit code 3"),
        "{said}"
    );
    assert!(!left(&scratch.tree()));
}
