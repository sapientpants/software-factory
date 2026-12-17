//! The reads of `sf rebuild` against `fake-github` (8.4, GH-5b): the work
//! branches of a repository, and whether a commit is an ancestor of
//! another.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;

use factory_core::engine::Sha;
use factory_core::literal_scan::Scan;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Backoff, Gateway};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_github::rebuild::WorkBranch;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Entry, FakeGitHub};
use factory_testkit::timer::FakeTimer;

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";

fn world() -> (FakeGitHub, App) {
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    let table: Vec<_> = TABLE
        .iter()
        .map(|(key, level)| (*key, level.as_str()))
        .collect();
    fake.add_app(APP, "sf-scratch-app", &key, &table);
    fake.install(APP, &[SCRATCH], &table);
    let gateway =
        Gateway::new(fake.url(), Arc::new(FakeTimer::new(0.5)), Backoff::DEFAULT).unwrap();
    let key = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    (fake, App::new(APP, key, Arc::new(gateway), Scan::default()))
}

fn scratch() -> Repository {
    Repository::parse(SCRATCH).unwrap()
}

#[tokio::test]
async fn the_work_branches_are_listed_by_issue_and_no_other_branch_is() {
    let (fake, app) = world();
    let head = fake.commit(SCRATCH, &[("README.md", Entry::File(b"x\n"))]);
    for branch in [
        "factory/issue-12",
        "factory/issue-3",
        "factory/issue-07",
        "factory/issue-4x",
        "factory/other",
        "feature/issue-5",
    ] {
        fake.set_branch(SCRATCH, branch, &head);
    }

    let branches = app.work_branches(&scratch()).await.unwrap();

    let head = Sha(head);
    assert_eq!(
        branches,
        [
            WorkBranch {
                number: 3,
                head: head.clone()
            },
            WorkBranch { number: 12, head }
        ]
    );
    let request = fake
        .requests()
        .into_iter()
        .find(|request| request.path.contains("matching-refs"))
        .unwrap();
    assert!(
        request.path.starts_with(&format!(
            "/repos/{SCRATCH}/git/matching-refs/heads/factory/issue-"
        )),
        "{}",
        request.path
    );
}

#[tokio::test]
async fn a_commit_is_an_ancestor_of_a_later_head_of_the_default_branch_and_of_itself() {
    let (fake, app) = world();
    let first = Sha(fake.commit(SCRATCH, &[("a", Entry::File(b"1\n"))]));
    let second = Sha(fake.commit(SCRATCH, &[("a", Entry::File(b"2\n"))]));
    // A later commit, which the default branch is then moved back from.
    let later = Sha(fake.commit(SCRATCH, &[("a", Entry::File(b"3\n"))]));
    fake.set_branch(SCRATCH, "main", &second.0);
    let unknown = Sha("9".repeat(40));
    let ancestor = async |of: &Sha, by: &Sha| app.is_ancestor(&scratch(), of, by).await.unwrap();

    assert!(ancestor(&first, &second).await);
    assert!(ancestor(&second, &second).await);
    assert!(!ancestor(&second, &first).await);
    assert!(!ancestor(&unknown, &second).await);
    assert!(!ancestor(&later, &second).await);
    let request = fake
        .requests()
        .into_iter()
        .find(|request| request.path.contains("/compare/"))
        .unwrap();
    assert_eq!(
        request.path,
        format!("/repos/{SCRATCH}/compare/{}...{}", first.0, second.0)
    );
}
