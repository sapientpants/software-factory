//! The pull request of a work branch against `fake-github` (9.4, 8.5): the
//! lookup by the head branch, the create of a draft and the update of its
//! body, each text through the search of the literal-token scan and the
//! encoder (SEC-13, GH-5a), and the label of 5.6 with the calls of an
//! issue's labels (GH-1). And the reads of ORCH-9, the pull request by its
//! number with its reviews and the fields of the issue, and the close of a
//! cancel.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;

use factory_core::engine::{RunId, Sha};
use factory_core::literal_scan::Scan;
use factory_core::readiness::{Account, AccountKind};
use factory_github::app::{App, Repository};
use factory_github::gateway::{Backoff, Error, Gateway, Priority, Scope};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_github::text::{Surface, Text};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{
    Actor, Change, Entry, FakeGitHub, LineComment, PullChange, Submitted,
};
use factory_testkit::timer::FakeTimer;
use http::StatusCode;

/// The run and the priority of the writes of these tests (GH-15).
const SCOPE: Scope = Scope::of(RunId(1), Priority::Transition);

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
            SCOPE,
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
            SCOPE,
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
            SCOPE,
            &scratch(),
            BRANCH,
            "main",
            &Text::new("Do the thing"),
            &body("first"),
        )
        .await
        .unwrap();

    w.app
        .update_pull_request_body(SCOPE, &scratch(), created.number, &body("second"))
        .await
        .unwrap();

    let pulls = w.fake.pull_requests(SCRATCH);
    assert!(pulls[0].body.contains("second"), "{}", pulls[0].body);
    assert_eq!(pulls[0].title, "Do the thing");
}

/// 8.5: the body of a pull request is written under the key of its
/// lookup: a body that the open pull request holds already is not sent
/// again, so that a replay writes it once, and another one is.
#[tokio::test]
async fn a_body_that_the_pull_request_holds_already_is_not_sent_again() {
    let w = world();
    w.app
        .create_pull_request(
            SCOPE,
            &scratch(),
            BRANCH,
            "main",
            &Text::new("Do the thing"),
            &body("first"),
        )
        .await
        .unwrap();
    let patches = |w: &World| {
        w.fake
            .requests()
            .into_iter()
            .filter(|request| request.method == "PATCH")
            .count()
    };
    let open = w
        .app
        .open_pull_request(&scratch(), BRANCH)
        .await
        .unwrap()
        .unwrap();
    assert!(
        open.body
            .as_deref()
            .is_some_and(|text| text.contains("first"))
    );

    let sent = w
        .app
        .write_pull_request_body(SCOPE, &scratch(), &open, &body("first"))
        .await
        .unwrap();

    assert!(!sent);
    assert_eq!(patches(&w), 0);

    let sent = w
        .app
        .write_pull_request_body(SCOPE, &scratch(), &open, &body("second"))
        .await
        .unwrap();

    assert!(sent);
    assert_eq!(patches(&w), 1);
    let pulls = w.fake.pull_requests(SCRATCH);
    assert!(pulls[0].body.contains("second"), "{}", pulls[0].body);
    // The scan searches a body that is not sent, too (SEC-13).
    let error = w
        .app
        .write_pull_request_body(SCOPE, &scratch(), &open, &body(TOKEN))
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
}

#[tokio::test]
async fn a_value_of_the_scan_in_the_title_or_the_body_writes_nothing() {
    let w = world();
    let title = Text::new(format!("Do {TOKEN}"));
    let error = w
        .app
        .create_pull_request(SCOPE, &scratch(), BRANCH, "main", &title, &body("x"))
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
            SCOPE,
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
            SCOPE,
            &scratch(),
            BRANCH,
            "main",
            &Text::new("Do the thing"),
            &body("x"),
        )
        .await
        .unwrap();

    w.app
        .add_labels(SCOPE, &scratch(), created.number, &["factory:origin"])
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
            SCOPE,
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

/// A draft of `BRANCH` whose body closes the issue `issue`, and its number.
async fn draft(w: &World, issue: u64) -> u64 {
    let body = Text::new(format!("Closes #{issue}\n"));
    w.app
        .create_pull_request(SCOPE, &scratch(), BRANCH, "main", &Text::new("T"), &body)
        .await
        .unwrap()
        .number
}

#[tokio::test]
async fn a_pull_request_is_read_by_its_number_with_its_reviews() {
    let w = world();
    let head = w.fake.branch(SCRATCH, BRANCH).unwrap();
    let number = draft(&w, 1).await;

    let read = w.app.pull_request(&scratch(), number).await.unwrap();
    assert_eq!(read.number, number);
    assert!(read.open && !read.merged, "{read:?}");
    assert_eq!(read.head, Some(Sha(head.clone())));
    assert_eq!(w.app.reviews(&scratch(), number).await.unwrap(), []);

    let operator = Actor::user("sapientpants", 305_936);
    w.fake
        .change_pull_request(SCRATCH, number, PullChange::Review(&operator, "APPROVED"));
    let reviews = w.app.reviews(&scratch(), number).await.unwrap();
    assert_eq!(reviews.len(), 1, "{reviews:?}");
    assert_eq!(reviews[0].state, "APPROVED");
    assert_eq!(reviews[0].commit, Some(Sha(head.clone())));
    assert_eq!(reviews[0].login.as_deref(), Some("sapientpants"));

    w.fake
        .change_pull_request(SCRATCH, number, PullChange::Merge);
    let read = w.app.pull_request(&scratch(), number).await.unwrap();
    assert!(!read.open && read.merged, "{read:?}");
    assert_eq!(read.head, Some(Sha(head)));
}

/// PR-1: a review is read with its body and its author's kind and id, and
/// its line comments with their authors, paths and lines, by the review's
/// id.
#[tokio::test]
async fn a_review_is_read_with_its_body_and_its_line_comments() {
    let w = world();
    let number = draft(&w, 1).await;
    let operator = Actor::user("sapientpants", 305_936);
    let bot = Actor::bot("other-app", 99);
    let comments = [
        LineComment {
            user: &operator,
            path: "README.md",
            line: Some(1),
            body: "Say more.",
        },
        LineComment {
            user: &bot,
            path: "README.md",
            line: None,
            body: "A bot's note.",
        },
    ];
    w.fake.change_pull_request(
        SCRATCH,
        number,
        PullChange::Submit(Submitted {
            user: &operator,
            state: "CHANGES_REQUESTED",
            body: "Please rename it.",
            comments: &comments,
        }),
    );
    w.fake
        .change_pull_request(SCRATCH, number, PullChange::Review(&bot, "COMMENTED"));

    let reviews = w.app.reviews(&scratch(), number).await.unwrap();
    assert_eq!(reviews.len(), 2, "{reviews:?}");
    assert_eq!(reviews[0].state, "CHANGES_REQUESTED");
    assert_eq!(reviews[0].body, "Please rename it.");
    assert_eq!(
        reviews[0].author(),
        Some(Account {
            kind: AccountKind::User,
            login: "sapientpants".to_owned(),
            id: Some(305_936),
        })
    );
    assert_eq!(reviews[1].author().unwrap().kind, AccountKind::Bot);

    let read = w
        .app
        .review_comments(&scratch(), number, reviews[0].id)
        .await
        .unwrap();
    assert_eq!(read.len(), 2, "{read:?}");
    assert_eq!(read[0].path, "README.md");
    assert_eq!(read[0].line, Some(1));
    assert_eq!(read[0].body, "Say more.");
    assert_eq!(read[0].author.as_ref().unwrap().id, Some(305_936));
    assert_eq!(read[1].line, None);
    assert_eq!(read[1].author.as_ref().unwrap().kind, AccountKind::Bot);
    assert_eq!(
        w.app
            .review_comments(&scratch(), number, reviews[1].id)
            .await
            .unwrap(),
        []
    );
}

#[tokio::test]
async fn a_close_closes_the_pull_request_once_and_finds_it_closed_after() {
    let w = world();
    let number = draft(&w, 1).await;

    w.app
        .close_pull_request(SCOPE, &scratch(), number)
        .await
        .unwrap();

    let read = w.app.pull_request(&scratch(), number).await.unwrap();
    assert!(!read.open && !read.merged, "{read:?}");
    // 8.5: the pull request is read before the close, and a closed one is
    // not closed again.
    w.app
        .close_pull_request(SCOPE, &scratch(), number)
        .await
        .unwrap();
    let patches = w
        .fake
        .requests()
        .into_iter()
        .filter(|request| request.method == "PATCH")
        .count();
    assert_eq!(patches, 1);
}

#[tokio::test]
async fn a_pull_request_that_is_not_there_is_an_error() {
    let w = world();
    let read = w.app.pull_request(&scratch(), 99).await;
    assert!(
        matches!(read, Err(Error::Status { status, .. }) if status == StatusCode::NOT_FOUND),
        "{read:?}"
    );
}

#[tokio::test]
async fn an_issue_is_read_with_its_state_title_body_and_labels_and_none_of_its_lists() {
    let w = world();
    let operator = Actor::user("sapientpants", 305_936);
    let number = w
        .fake
        .open_issue(SCRATCH, Some(&operator), "Title", "Body.");
    w.fake.change_issue(
        SCRATCH,
        number,
        Some(&operator),
        Change::Label("state:ready"),
    );

    let read = w.app.issue_fields(&scratch(), number).await.unwrap();
    assert!(read.open);
    assert_eq!(read.title, "Title");
    assert_eq!(read.body, "Body.");
    assert_eq!(read.labels, ["state:ready"]);
    // One query, which asks for none of the lists of GH-21.
    let queries: Vec<String> = w
        .fake
        .requests()
        .into_iter()
        .filter(|request| request.path == "/graphql")
        .map(|request| request.body.unwrap()["query"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(queries.len(), 1);
    for list in ["userContentEdits", "timelineItems", "comments"] {
        assert!(!queries[0].contains(list), "{}", queries[0]);
    }

    w.fake
        .change_issue(SCRATCH, number, Some(&operator), Change::Body(""));
    w.fake
        .change_issue(SCRATCH, number, Some(&operator), Change::Close);
    let read = w.app.issue_fields(&scratch(), number).await.unwrap();
    assert!(!read.open);
    assert_eq!(read.body, "");
}

/// The calls of a request: each `(method, path)` that `w.fake` received.
fn calls(w: &World) -> Vec<(String, String)> {
    w.fake
        .requests()
        .into_iter()
        .map(|request| (request.method.to_string(), request.path))
        .collect()
}

/// VAL-14, 8.5: a draft is marked ready with the mutation of GraphQL, after
/// a read that finds it a draft; one that is ready already is not marked
/// again.
#[tokio::test]
async fn a_draft_is_marked_ready_once() {
    let w = world();
    let number = draft(&w, 1).await;
    assert!(w.fake.pull_requests(SCRATCH)[0].draft);

    assert!(w.app.mark_ready(SCOPE, &scratch(), number).await.unwrap());
    assert!(!w.fake.pull_requests(SCRATCH)[0].draft);
    assert!(!w.app.mark_ready(SCOPE, &scratch(), number).await.unwrap());

    let mutations = w
        .fake
        .requests()
        .into_iter()
        .filter(|request| {
            request.path == "/graphql"
                && request.body.as_ref().is_some_and(|body| {
                    body["query"]
                        .as_str()
                        .is_some_and(|query| query.contains("markPullRequestReadyForReview"))
                })
        })
        .count();
    assert_eq!(mutations, 1);
}

#[tokio::test]
async fn a_mark_of_ready_of_a_pull_request_that_is_not_there_is_an_error() {
    let w = world();
    let marked = w.app.mark_ready(SCOPE, &scratch(), 99).await;
    assert!(
        matches!(marked, Err(Error::Status { status, .. }) if status == StatusCode::NOT_FOUND),
        "{marked:?}"
    );
}

/// 4.2, 8.5: a review is requested from the approver after a read of the
/// requested reviewers and of the reviews, so that a replay requests none a
/// second time, nor one from an approver who has reviewed the head since.
#[tokio::test]
async fn a_review_is_requested_once_from_the_approver() {
    let w = world();
    let operator = Actor::user("sapientpants", 305_936);
    w.fake.set_role(SCRATCH, &operator, "admin");
    let number = draft(&w, 1).await;

    assert!(
        w.app
            .request_review(SCOPE, &scratch(), number, "sapientpants")
            .await
            .unwrap()
    );
    assert_eq!(w.fake.pull_requests(SCRATCH)[0].requested, ["sapientpants"]);
    assert!(
        !w.app
            .request_review(SCOPE, &scratch(), number, "sapientpants")
            .await
            .unwrap()
    );
    // GitHub takes a reviewer off the list once they review.
    w.fake
        .change_pull_request(SCRATCH, number, PullChange::Review(&operator, "COMMENTED"));
    assert!(w.fake.pull_requests(SCRATCH)[0].requested.is_empty());
    assert!(
        !w.app
            .request_review(SCOPE, &scratch(), number, "sapientpants")
            .await
            .unwrap()
    );
    let posts = calls(&w)
        .into_iter()
        .filter(|(method, path)| method == "POST" && path.ends_with("/requested_reviewers"))
        .count();
    assert_eq!(posts, 1);
}

/// GitHub refuses a request of an account that is no collaborator with a
/// `422`, as it documents.
#[tokio::test]
async fn a_review_of_an_account_that_is_no_collaborator_is_refused() {
    let w = world();
    let number = draft(&w, 1).await;
    let requested = w
        .app
        .request_review(SCOPE, &scratch(), number, "stranger")
        .await;
    assert!(
        matches!(requested, Err(Error::Status { status, .. })
            if status == StatusCode::UNPROCESSABLE_ENTITY),
        "{requested:?}"
    );
    assert!(w.fake.pull_requests(SCRATCH)[0].requested.is_empty());
}

/// 4.2: a review by another account, or the approver's review of an older
/// head, is no reason to request none: the approver has not reviewed the
/// head that the request is for.
#[tokio::test]
async fn a_review_of_another_account_or_of_an_older_head_requests_one() {
    for older in [false, true] {
        let w = world();
        let operator = Actor::user("sapientpants", 305_936);
        let other = Actor::user("someone", 42);
        w.fake.set_role(SCRATCH, &operator, "admin");
        let number = draft(&w, 1).await;
        if older {
            w.fake
                .change_pull_request(SCRATCH, number, PullChange::Review(&operator, "APPROVED"));
            let next = w
                .fake
                .commit(SCRATCH, &[("README.md", Entry::File(b"y\n"))]);
            w.fake.set_branch(SCRATCH, BRANCH, &next);
        } else {
            w.fake
                .change_pull_request(SCRATCH, number, PullChange::Review(&other, "APPROVED"));
        }

        assert!(
            w.app
                .request_review(SCOPE, &scratch(), number, "sapientpants")
                .await
                .unwrap(),
            "{older}"
        );
        assert_eq!(w.fake.pull_requests(SCRATCH)[0].requested, ["sapientpants"]);
    }
}

/// PR-3: a pull request was marked ready when its events last said so, and
/// a draft, which no mark reached, has no such time.
#[tokio::test]
async fn a_pull_request_was_marked_ready_when_its_last_event_says() {
    let w = world();
    let number = draft(&w, 1).await;
    assert_eq!(w.app.ready_since(&scratch(), number).await.unwrap(), None);

    assert!(w.app.mark_ready(SCOPE, &scratch(), number).await.unwrap());

    let ready = w.app.ready_since(&scratch(), number).await.unwrap();
    let now = w.fake.now();
    let whole = now
        - std::time::Duration::from_nanos(u64::from(
            now.duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos(),
        ));
    assert_eq!(ready, Some(whole));
}
