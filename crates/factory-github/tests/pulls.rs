//! The pull request of a work branch against `fake-github` (9.4, 8.5): the
//! lookup by the head branch, the create of a draft and the update of its
//! body, each text through the search of the literal-token scan and the
//! encoder (SEC-13, GH-5a), and the label of 5.6 with the calls of an
//! issue's labels (GH-1).

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;

use factory_core::literal_scan::Scan;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Backoff, Error, Gateway};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_github::text::{Surface, Text};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Entry, FakeGitHub};
use factory_testkit::timer::FakeTimer;
use http::StatusCode;

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";
const BRANCH: &str = "factory/issue-7";
const TOKEN: &str = "sk-made-up-token-value-0123456789abcdef";

struct World {
    fake: FakeGitHub,
    app: App,
}

/// The scratch repository with a work branch, and the App installed with
/// every permission of its table, searching for [`TOKEN`].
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
    let scan = Scan::new([TOKEN]).unwrap();
    World {
        fake,
        app: App::new(APP, key, Arc::new(gateway), scan),
    }
}

fn scratch() -> Repository {
    Repository::parse(SCRATCH).unwrap()
}

fn body(outcome: &str) -> Text {
    Text::new("## Outcome\n\n")
        .fenced(outcome, 1024)
        .host("\nCloses #7\n")
}

#[tokio::test]
async fn a_draft_is_created_once_and_found_by_its_head_branch() {
    let w = world();
    assert_eq!(
        w.app.open_pull_request(&scratch(), BRANCH).await.unwrap(),
        None
    );

    let created = w
        .app
        .create_pull_request(
            &scratch(),
            BRANCH,
            "main",
            &Text::new("Do the thing"),
            &body("Ping @octocat about #3."),
        )
        .await
        .unwrap();

    assert!(created.draft);
    assert_eq!(
        created.html_url,
        format!("https://github.com/{SCRATCH}/pull/{}", created.number)
    );
    let found = w.app.open_pull_request(&scratch(), BRANCH).await.unwrap();
    assert_eq!(found, Some(created.clone()));
    // The lookup asks for the open pull requests of `owner:branch`.
    let lookup = w
        .fake
        .requests()
        .into_iter()
        .find(|request| request.path.contains("/pulls?"))
        .unwrap();
    assert!(
        lookup
            .path
            .contains("state=open&head=sapientpants%3Afactory%2Fissue-7"),
        "{}",
        lookup.path
    );
    let pulls = w.fake.pull_requests(SCRATCH);
    assert_eq!(pulls.len(), 1);
    assert_eq!(pulls[0].title, "Do the thing");
    assert_eq!(
        (pulls[0].head.as_str(), pulls[0].base.as_str()),
        (BRANCH, "main")
    );
    // GH-5a: the text of the issue is fenced and neutralised.
    assert_eq!(
        pulls[0].body,
        "## Outcome\n\n```agent-output\nPing @\u{200B}octocat about #\u{200B}3.\n```\n\nCloses #7\n"
    );
    // GitHub holds one open pull request for a head.
    let again = w
        .app
        .create_pull_request(
            &scratch(),
            BRANCH,
            "main",
            &Text::new("Do the thing"),
            &body("x"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&again, Error::Status { status, message, .. }
            if *status == StatusCode::UNPROCESSABLE_ENTITY
                && message.contains("A pull request already exists")),
        "{again}"
    );
}

#[tokio::test]
async fn the_body_of_an_open_pull_request_is_written_again() {
    let w = world();
    let created = w
        .app
        .create_pull_request(
            &scratch(),
            BRANCH,
            "main",
            &Text::new("Do the thing"),
            &body("first"),
        )
        .await
        .unwrap();

    w.app
        .update_pull_request_body(&scratch(), created.number, &body("second"))
        .await
        .unwrap();

    let pulls = w.fake.pull_requests(SCRATCH);
    assert!(pulls[0].body.contains("second"), "{}", pulls[0].body);
    assert_eq!(pulls[0].title, "Do the thing");
}

#[tokio::test]
async fn a_value_of_the_scan_in_the_title_or_the_body_writes_nothing() {
    let w = world();
    let title = Text::new(format!("Do {TOKEN}"));
    let error = w
        .app
        .create_pull_request(&scratch(), BRANCH, "main", &title, &body("x"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            Error::Credential {
                surface: Surface::PullRequestTitle
            }
        ),
        "{error}"
    );
    let error = w
        .app
        .create_pull_request(
            &scratch(),
            BRANCH,
            "main",
            &Text::new("Do the thing"),
            &body(&format!("It works with {TOKEN}.")),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            Error::Credential {
                surface: Surface::PullRequestBody
            }
        ),
        "{error}"
    );
    assert!(!error.to_string().contains(TOKEN), "{error}");
    assert!(
        w.fake
            .requests()
            .iter()
            .all(|request| !request.path.ends_with("/pulls")),
        "a create was sent"
    );
    assert_eq!(w.fake.pull_requests(SCRATCH), []);
}

#[tokio::test]
async fn a_pull_request_carries_labels_as_its_issue_does() {
    let w = world();
    let created = w
        .app
        .create_pull_request(
            &scratch(),
            BRANCH,
            "main",
            &Text::new("Do the thing"),
            &body("x"),
        )
        .await
        .unwrap();

    w.app
        .add_labels(&scratch(), created.number, &["factory:origin"])
        .await
        .unwrap();

    assert_eq!(
        w.app
            .issue_labels(&scratch(), created.number)
            .await
            .unwrap(),
        ["factory:origin"]
    );
    assert_eq!(w.fake.pull_requests(SCRATCH)[0].labels, ["factory:origin"]);
}

#[tokio::test]
async fn a_draft_of_a_branch_that_is_not_there_is_refused() {
    let w = world();
    let error = w
        .app
        .create_pull_request(
            &scratch(),
            "factory/issue-8",
            "main",
            &Text::new("Do the thing"),
            &body("x"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&error, Error::Status { status, .. } if *status == StatusCode::UNPROCESSABLE_ENTITY),
        "{error}"
    );
}
