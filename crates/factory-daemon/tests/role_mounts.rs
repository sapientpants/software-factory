//! What the sandbox shows a session of each role (10.2, 9.1): what it works
//! in, writable or not by the mount mode, and its read-only view of the
//! run's handoff and logs.

#![expect(
    clippy::unwrap_used,
    reason = "helpers outside a `#[test]` function, which clippy does not see as test code (19.3)"
)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use factory_core::engine::RunId;
use factory_core::role::Role;
use factory_daemon::run::implement::{RunDir, view_mounts};
use factory_daemon::sandbox_exec::{self, Given, Layout, WORK};
use factory_sandbox::{Access, Mount};

/// A fresh directory, removed when the value is dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "sf-role-mounts-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A run directory whose handoff holds every file that a view can name.
fn run_dir(scratch: &Scratch, plan: bool) -> RunDir {
    let dirs = RunDir::new(&scratch.0, RunId(7));
    for dir in [dirs.feedback(), dirs.logs()] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let handoff = dirs.handoff();
    if plan {
        std::fs::write(handoff.join("plan.md"), "plan").unwrap();
    }
    std::fs::write(handoff.join("progress.md"), "notes").unwrap();
    std::fs::write(handoff.join("diff.patch"), "diff").unwrap();
    std::fs::write(dirs.feedback().join("3-implement.md"), "feedback").unwrap();
    dirs
}

fn read_only(host: PathBuf, sandbox: &str) -> Mount {
    Mount {
        host,
        sandbox: sandbox.into(),
        access: Access::ReadOnly,
    }
}

#[test]
fn the_implementer_sees_the_handoff_and_the_logs() {
    let scratch = Scratch::new();
    let dirs = run_dir(&scratch, true);
    assert_eq!(
        view_mounts(Role::Implementer, &dirs),
        [
            read_only(dirs.handoff(), "/handoff"),
            read_only(dirs.logs(), "/logs"),
        ]
    );
}

#[test]
fn the_reviewer_sees_the_plan_and_the_diff_and_neither_progress_nor_feedback() {
    let scratch = Scratch::new();
    let dirs = run_dir(&scratch, true);
    assert_eq!(
        view_mounts(Role::Reviewer, &dirs),
        [
            read_only(dirs.handoff().join("plan.md"), "/handoff/plan.md"),
            read_only(dirs.handoff().join("diff.patch"), "/handoff/diff.patch"),
        ]
    );
    let scratch = Scratch::new();
    let dirs = run_dir(&scratch, false);
    assert_eq!(
        view_mounts(Role::Reviewer, &dirs),
        [read_only(
            dirs.handoff().join("diff.patch"),
            "/handoff/diff.patch"
        )]
    );
}

#[test]
fn the_planner_sees_nothing_of_the_handoff_and_the_test_author_the_plan() {
    let scratch = Scratch::new();
    let dirs = run_dir(&scratch, true);
    assert_eq!(view_mounts(Role::Planner, &dirs), []);
    assert_eq!(
        view_mounts(Role::TestAuthor, &dirs),
        [read_only(
            dirs.handoff().join("plan.md"),
            "/handoff/plan.md"
        )]
    );
}

fn work_access(role: Role, scratch: &Scratch) -> Vec<Access> {
    let layout = Layout::create(&scratch.0.join("data"), None).unwrap();
    let given = Given {
        toolchain: None,
        tools: Vec::new(),
    };
    let policy = sandbox_exec::role_policy(role, &scratch.0, &layout, &given);
    policy
        .mounts
        .iter()
        .filter(|mount| mount.sandbox == Path::new(WORK))
        .map(|mount| mount.access)
        .collect()
}

#[test]
fn a_read_only_role_works_in_a_read_only_mount() {
    let scratch = Scratch::new();
    assert_eq!(work_access(Role::Planner, &scratch), [Access::ReadOnly]);
    assert_eq!(work_access(Role::Reviewer, &scratch), [Access::ReadOnly]);
    assert_eq!(
        work_access(Role::Implementer, &scratch),
        [Access::ReadWrite]
    );
    assert_eq!(work_access(Role::TestAuthor, &scratch), [Access::ReadWrite]);
}
