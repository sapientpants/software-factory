//! The writes of the claim against `fake-github` (8.2, steps 3 and 4): the
//! create of the ref and its 422s as probes P-1 and P-45 saw GitHub answer
//! them, the read of the ref by its exact name, the force-update, and the
//! changes of labels with the add-label and remove-label endpoints (GH-1).

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;

use factory_core::engine::{RunId, Sha};
use factory_core::literal_scan::Scan;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Backoff, Error, Gateway, Priority, Scope};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_github::writes::RefCreate;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, Change, Entry, FakeGitHub};
use factory_testkit::timer::FakeTimer;
use http::{Method, StatusCode};
use serde_json::json;

/// The run and the priority of the writes of these tests (GH-15).
const SCOPE: Scope = Scope::of(RunId(1), Priority::Transition);

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";
const BRANCH: &str = "factory/issue-7";

struct World {
    fake: FakeGitHub,
    app: App,
    head: Sha,
}

/// The scratch repository with one commit, and the App installed with
/// `permissions`.
fn world_with(permissions: &[(&str, &str)]) -> World {
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    fake.add_app(APP, "sf-scratch-app", &key, permissions);
    fake.install(APP, &[SCRATCH], permissions);
    let head = Sha(fake.commit(SCRATCH, &[("README.md", Entry::File(b"x\n"))]));
    let timer = Arc::new(FakeTimer::new(0.5));
    let gateway = Gateway::new(fake.url(), timer, Backoff::DEFAULT).unwrap();
    let key = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    World {
        fake,
        app: App::new(APP, key, Arc::new(gateway), Scan::default()),
        head,
    }
}

fn world() -> World {
    let table: Vec<_> = TABLE
        .iter()
        .map(|(key, level)| (*key, level.as_str()))
        .collect();
    world_with(&table)
}

fn scratch() -> Repository {
    Repository::parse(SCRATCH).unwrap()
}

fn refused(message: &str) -> RefCreate {
    RefCreate {
        refused: Some(message.to_owned()),
        after_transient: false,
    }
}

#[tokio::test]
async fn a_ref_is_created_once_and_a_second_create_gets_a_422() {
    let w = world();
    let created = w
        .app
        .create_ref(SCOPE, &scratch(), BRANCH, &w.head)
        .await
        .unwrap();
    assert_eq!(
        created,
        RefCreate {
            refused: None,
            after_transient: false
        }
    );
    assert_eq!(w.fake.branch(SCRATCH, BRANCH), Some(w.head.0.clone()));
    // P-1: the same ref again, at the base, is refused with this message.
    let again = w
        .app
        .create_ref(SCOPE, &scratch(), BRANCH, &w.head)
        .await
        .unwrap();
    assert_eq!(again, refused("Reference already exists"));
    // The read by the exact name finds it, and not a name it is a prefix of.
    assert_eq!(
        w.app.branch_head(&scratch(), BRANCH).await.unwrap(),
        Some(w.head.clone())
    );
    assert_eq!(
        w.app
            .branch_head(&scratch(), "factory/issue-70")
            .await
            .unwrap(),
        None
    );
    let create = w
        .fake
        .requests()
        .into_iter()
        .find(|request| request.method == Method::POST && request.path.ends_with("/git/refs"))
        .unwrap();
    assert_eq!(
        create.body,
        Some(json!({ "ref": format!("refs/heads/{BRANCH}"), "sha": w.head.0 }))
    );
}

#[tokio::test]
async fn a_rule_on_creation_and_a_colliding_branch_both_answer_reference_update_failed() {
    let w = world();
    w.fake.add_rule(
        SCRATCH,
        BRANCH,
        json!({ "type": "creation", "ruleset_id": 1 }),
    );
    let create = w
        .app
        .create_ref(SCOPE, &scratch(), BRANCH, &w.head)
        .await
        .unwrap();
    assert_eq!(create, refused("Reference update failed"));
    assert_eq!(w.app.branch_head(&scratch(), BRANCH).await.unwrap(), None);

    // P-1: a branch `factory` is in the way of every work branch.
    let w = world();
    w.fake.set_branch(SCRATCH, "factory", &w.head.0);
    let create = w
        .app
        .create_ref(SCOPE, &scratch(), BRANCH, &w.head)
        .await
        .unwrap();
    assert_eq!(create, refused("Reference update failed"));
    assert_eq!(w.app.branch_head(&scratch(), BRANCH).await.unwrap(), None);

    // P-45: `required_status_checks` refuses it unless it sets
    // `do_not_enforce_on_create`.
    let w = world();
    w.fake.add_rule(
        SCRATCH,
        BRANCH,
        json!({ "type": "required_status_checks",
                "parameters": { "do_not_enforce_on_create": true } }),
    );
    let create = w
        .app
        .create_ref(SCOPE, &scratch(), BRANCH, &w.head)
        .await
        .unwrap();
    assert_eq!(create.refused, None);
}

#[tokio::test]
async fn a_sha_of_no_object_is_reported_before_an_existing_ref() {
    let w = world();
    w.app
        .create_ref(SCOPE, &scratch(), BRANCH, &w.head)
        .await
        .unwrap();
    let nothing = Sha("0123456789abcdef0123456789abcdef01234567".to_owned());
    let create = w
        .app
        .create_ref(SCOPE, &scratch(), BRANCH, &nothing)
        .await
        .unwrap();
    assert_eq!(create, refused("Object does not exist"));
}

#[tokio::test]
async fn a_force_update_moves_the_ref_unless_a_rule_refuses_it_by_name() {
    let w = world();
    let other = Sha(w.fake.commit(SCRATCH, &[("b.md", Entry::File(b"b\n"))]));
    w.fake.set_branch(SCRATCH, BRANCH, &other.0);
    w.app
        .force_ref(SCOPE, &scratch(), BRANCH, &w.head)
        .await
        .unwrap();
    assert_eq!(w.fake.branch(SCRATCH, BRANCH), Some(w.head.0.clone()));

    w.fake.set_branch(SCRATCH, BRANCH, &other.0);
    w.fake
        .add_rule(SCRATCH, BRANCH, json!({ "type": "non_fast_forward" }));
    let error = w
        .app
        .force_ref(SCOPE, &scratch(), BRANCH, &w.head)
        .await
        .unwrap_err();
    let Error::Status {
        status, message, ..
    } = error
    else {
        panic!("{error:?}");
    };
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(message.contains("Cannot force-push"), "{message}");
    assert_eq!(w.fake.branch(SCRATCH, BRANCH), Some(other.0));
}

#[tokio::test]
async fn the_labels_change_one_at_a_time_as_the_apps_bot() {
    let w = world();
    let operator = Actor::user("sapientpants", 305_936);
    let number = w.fake.open_issue(SCRATCH, Some(&operator), "T", "B");
    w.fake.change_issue(
        SCRATCH,
        number,
        Some(&operator),
        Change::Label("state:ready"),
    );
    w.app
        .add_labels(SCOPE, &scratch(), number, &["state:in-progress"])
        .await
        .unwrap();
    w.app
        .remove_label(SCOPE, &scratch(), number, "state:ready")
        .await
        .unwrap();
    assert_eq!(
        w.app.issue_labels(&scratch(), number).await.unwrap(),
        ["state:in-progress"]
    );
    let bot = Some("sf-scratch-app".to_owned());
    assert_eq!(
        w.fake
            .label_changes(SCRATCH, number)
            .into_iter()
            .map(|change| (change.added, change.label, change.actor))
            .collect::<Vec<_>>(),
        [
            (
                true,
                "state:ready".to_owned(),
                Some("sapientpants".to_owned())
            ),
            (true, "state:in-progress".to_owned(), bot.clone()),
            (false, "state:ready".to_owned(), bot),
        ]
    );
    // A label that the issue does not carry is removed already.
    w.app
        .remove_label(SCOPE, &scratch(), number, "state:triage")
        .await
        .unwrap();
    assert_eq!(w.fake.label_changes(SCRATCH, number).len(), 3);
    let delete = w
        .fake
        .requests()
        .into_iter()
        .find(|request| request.method == Method::DELETE)
        .unwrap();
    assert!(
        delete.path.ends_with("/issues/1/labels/state%3Aready"),
        "{}",
        delete.path
    );
}

#[tokio::test]
async fn a_token_without_the_permission_is_refused_each_write() {
    let w = world_with(&[
        ("metadata", "read"),
        ("contents", "read"),
        ("issues", "read"),
    ]);
    let operator = Actor::user("sapientpants", 305_936);
    let number = w.fake.open_issue(SCRATCH, Some(&operator), "T", "B");
    let forbidden = |error: Error| matches!(error, Error::Status { status, .. } if status == StatusCode::FORBIDDEN);
    assert!(forbidden(
        w.app
            .create_ref(SCOPE, &scratch(), BRANCH, &w.head)
            .await
            .unwrap_err()
    ));
    assert!(forbidden(
        w.app
            .add_labels(SCOPE, &scratch(), number, &["state:in-progress"])
            .await
            .unwrap_err()
    ));
    assert!(forbidden(
        w.app
            .remove_label(SCOPE, &scratch(), number, "state:ready")
            .await
            .unwrap_err()
    ));
    assert_eq!(w.fake.branch(SCRATCH, BRANCH), None);
}
