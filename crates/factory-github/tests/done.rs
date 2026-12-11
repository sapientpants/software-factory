//! The writes of `done` against `fake-github` (12.3, step 4): the close of
//! the issue as completed and the delete of the work branch, each made once
//! after a read that finds it still to be made (8.5).

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;

use factory_core::engine::RunId;
use factory_core::literal_scan::Scan;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Backoff, Error, Gateway, Priority, Scope};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, Change, Entry, FakeGitHub, Refusal};
use factory_testkit::timer::FakeTimer;
use http::StatusCode;

/// The run and the priority of the writes of these tests (GH-15).
const SCOPE: Scope = Scope::of(RunId(1), Priority::Transition);

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";
const BRANCH: &str = "factory/issue-1";

struct World {
    fake: FakeGitHub,
    app: App,
}

fn world() -> World {
    let table: Vec<_> = TABLE
        .iter()
        .map(|(key, level)| (*key, level.as_str()))
        .collect();
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    fake.add_app(APP, "sf-scratch-app", &key, &table);
    fake.install(APP, &[SCRATCH], &table);
    let head = fake.commit(SCRATCH, &[("README.md", Entry::File(b"x\n"))]);
    fake.set_branch(SCRATCH, BRANCH, &head);
    let timer = Arc::new(FakeTimer::new(0.5));
    let gateway = Gateway::new(fake.url(), timer, Backoff::DEFAULT).unwrap();
    let key = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    World {
        fake,
        app: App::new(APP, key, Arc::new(gateway), Scan::default()),
    }
}

fn scratch() -> Repository {
    Repository::parse(SCRATCH).unwrap()
}

/// The writes that reached `w.fake`, as `(method, path)`.
fn writes(w: &World) -> Vec<(String, String)> {
    w.fake
        .requests()
        .into_iter()
        .filter(|request| request.method == "PATCH" || request.method == "DELETE")
        .map(|request| (request.method.to_string(), request.path))
        .collect()
}

#[tokio::test]
async fn an_open_issue_is_closed_as_completed_once() {
    let w = world();
    let operator = Actor::user("sapientpants", 305_936);
    let number = w.fake.open_issue(SCRATCH, Some(&operator), "Do it", "");

    assert!(w.app.close_issue(SCOPE, &scratch(), number).await.unwrap());

    assert_eq!(w.fake.issue_open(SCRATCH, number), Some(false));
    assert_eq!(
        w.fake.issue_state_reason(SCRATCH, number).as_deref(),
        Some("completed")
    );
    // A closed issue is not closed again.
    assert!(!w.app.close_issue(SCOPE, &scratch(), number).await.unwrap());
    assert_eq!(
        writes(&w),
        [(
            "PATCH".to_owned(),
            format!("/repos/{SCRATCH}/issues/{number}")
        )]
    );
}

#[tokio::test]
async fn an_issue_that_a_merge_closed_is_left_as_it_is() {
    let w = world();
    let number = w.fake.open_issue(SCRATCH, None, "Do it", "");
    w.fake.change_issue(SCRATCH, number, None, Change::Close);

    assert!(!w.app.close_issue(SCOPE, &scratch(), number).await.unwrap());

    assert!(writes(&w).is_empty());
}

#[tokio::test]
async fn the_work_branch_is_deleted_once() {
    let w = world();

    assert!(
        w.app
            .delete_branch(SCOPE, &scratch(), BRANCH)
            .await
            .unwrap()
    );

    assert_eq!(w.fake.branch(SCRATCH, BRANCH), None);
    // A branch that is gone, as GitHub may delete the head branch of a
    // merged pull request itself, is not deleted again.
    assert!(
        !w.app
            .delete_branch(SCOPE, &scratch(), BRANCH)
            .await
            .unwrap()
    );
    assert_eq!(
        writes(&w),
        [(
            "DELETE".to_owned(),
            format!("/repos/{SCRATCH}/git/refs/heads/{BRANCH}")
        )]
    );
}

/// A branch that is gone between the read and the delete gets the `422`
/// that GitHub documents for it, and that is no failure; any other `422` is
/// one, with GitHub's message.
#[tokio::test]
async fn a_branch_gone_before_its_delete_is_none_and_another_refusal_fails() {
    let w = world();
    let path = format!("/repos/{SCRATCH}/git/refs/heads/{BRANCH}");
    let gone = Refusal::new(422, &[], "Reference does not exist");
    w.fake.refuse_once("DELETE", &path, &gone);

    assert!(
        !w.app
            .delete_branch(SCOPE, &scratch(), BRANCH)
            .await
            .unwrap()
    );

    let ruled = Refusal::new(422, &[], "Cannot delete this protected ref.");
    w.fake.refuse_once("DELETE", &path, &ruled);
    let refused = w.app.delete_branch(SCOPE, &scratch(), BRANCH).await;
    assert!(
        matches!(
            &refused,
            Err(Error::Status { status, message, .. })
                if *status == StatusCode::UNPROCESSABLE_ENTITY && message.contains("protected")
        ),
        "{refused:?}"
    );
    let missing = Refusal::new(404, &[], "Reference does not exist");
    w.fake.refuse_once("DELETE", &path, &missing);
    assert!(
        w.app
            .delete_branch(SCOPE, &scratch(), BRANCH)
            .await
            .is_err()
    );
}
