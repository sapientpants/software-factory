//! `fake-github` against what it says it answers of the blockers of an
//! issue (19.4, D-46): the issue in REST with its counts, and the counts and
//! the connection `blockedBy` in GraphQL, as P-52 recorded GitHub. The
//! queries here are not the adapter's, so that a wrong fake fails here.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;
use std::time::Duration;

use factory_core::literal_scan::Scan;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Auth, Backoff, Gateway, Request, Response};
use factory_github::key::AppKey;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, Change, FakeGitHub};
use factory_testkit::timer::FakeTimer;
use http::StatusCode;
use serde_json::{Value, json};

const SCRATCH: &str = "sapientpants/sf-scratch";
const PUBLIC: &str = "sapientpants/sf-scratch-public";
const PRIVATE: &str = "sapientpants/sf-scratch-private";

struct World {
    fake: FakeGitHub,
    gateway: Arc<Gateway>,
    /// A token of the scratch repository alone.
    token: Auth,
    operator: Actor,
}

async fn world() -> World {
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    fake.add_app(1, "app-a", &key, &[]);
    fake.install(1, &[SCRATCH], &[]);
    fake.make_private(PRIVATE);
    let backoff = Backoff {
        attempts: 1,
        ..Backoff::DEFAULT
    };
    let gateway =
        Arc::new(Gateway::new(fake.url(), Arc::new(FakeTimer::new(0.0)), backoff).unwrap());
    let pem = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    let app = App::new(1, pem, Arc::clone(&gateway), Scan::default());
    let token = app
        .token(&Repository::parse(SCRATCH).unwrap())
        .await
        .unwrap()
        .auth();
    World {
        fake,
        gateway,
        token,
        operator: Actor::user("sapientpants", 305_936),
    }
}

impl World {
    async fn send(&self, request: Request) -> Response {
        tokio::time::timeout(Duration::from_secs(5), self.gateway.send(&request))
            .await
            .unwrap()
            .unwrap()
    }

    /// The status and the body of `GET /repos/{repository}/issues/{number}`.
    async fn rest(&self, repository: &str, number: u64) -> (StatusCode, Value) {
        let path = format!("/repos/{repository}/issues/{number}");
        let response = self.send(Request::get(path, self.token.clone())).await;
        (
            response.status,
            serde_json::from_slice(&response.body).unwrap(),
        )
    }

    /// What `selection` selects of the issue `number` of the scratch
    /// repository, or the whole answer where it holds an error.
    /// `after` is the variable `$after`.
    async fn issue(&self, number: u64, selection: &str, after: Value) -> Value {
        let document = format!(
            "query {{ repository(owner: $o, name: $r) {{ issue(number: {number}) {{ {selection} }} }} }}"
        );
        let variables = json!({ "o": "sapientpants", "r": "sf-scratch", "after": after });
        let request = Request::query(&document, variables, self.token.clone());
        let response = self.send(request).await;
        assert_eq!(response.status, StatusCode::OK);
        let answer: Value = serde_json::from_slice(&response.body).unwrap();
        if answer["errors"].is_null() {
            answer["data"]["repository"]["issue"].clone()
        } else {
            answer
        }
    }

    fn open_in(&self, repository: &str, body: &str) -> u64 {
        self.fake
            .open_issue(repository, Some(&self.operator), "Title", body)
    }

    fn change(&self, repository: &str, number: u64, change: Change<'_>) {
        self.fake
            .change_issue(repository, number, Some(&self.operator), change);
    }
}

fn summary(open: u64, total: u64, blocking: u64, total_blocking: u64) -> Value {
    json!({
        "blocked_by": open,
        "total_blocked_by": total,
        "blocking": blocking,
        "total_blocking": total_blocking,
    })
}

/// P-52: the issue in REST holds its body, its state, the reason of its
/// close and the counts of its dependencies.
#[tokio::test]
async fn the_issue_in_rest_holds_its_state_body_and_counts() {
    let world = world().await;
    let blocked = world.open_in(SCRATCH, "The body.");
    let open = world.open_in(SCRATCH, "");
    let completed = world.open_in(SCRATCH, "");
    let not_planned = world.open_in(SCRATCH, "");
    for blocker in [open, completed, not_planned, open] {
        world.fake.add_blocker(SCRATCH, blocked, SCRATCH, blocker);
    }
    world.change(SCRATCH, completed, Change::Close);
    world.change(SCRATCH, not_planned, Change::CloseAs("not_planned"));

    let (status, issue) = world.rest(SCRATCH, blocked).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(issue["number"], json!(blocked));
    assert_eq!(issue["body"], json!("The body."));
    assert_eq!(issue["state"], json!("open"));
    assert_eq!(issue["state_reason"], Value::Null);
    assert_eq!(issue["issue_dependencies_summary"], summary(1, 3, 0, 0));

    let (_, closed) = world.rest(SCRATCH, completed).await;
    assert_eq!(closed["state"], json!("closed"));
    assert_eq!(closed["state_reason"], json!("completed"));
    assert_eq!(closed["issue_dependencies_summary"], summary(0, 0, 1, 1));
    let (_, closed) = world.rest(SCRATCH, not_planned).await;
    assert_eq!(closed["state_reason"], json!("not_planned"));
    let (_, open) = world.rest(SCRATCH, open).await;
    assert_eq!(open["issue_dependencies_summary"], summary(0, 0, 1, 1));
}

/// An issue that blocks counts only the issues of the repository and number
/// that name it: the same number in another repository is another issue.
#[tokio::test]
async fn the_issues_that_an_issue_blocks_are_those_that_name_it() {
    let world = world().await;
    let blocker = world.open_in(SCRATCH, "");
    let other = world.open_in(PUBLIC, "");
    assert_eq!(blocker, other);
    let blocked = world.open_in(SCRATCH, "");
    world.fake.add_blocker(SCRATCH, blocked, PUBLIC, other);
    let (_, issue) = world.rest(SCRATCH, blocker).await;
    assert_eq!(issue["issue_dependencies_summary"], summary(0, 0, 0, 0));
    world.change(SCRATCH, blocked, Change::Close);
    let (_, issue) = world.rest(PUBLIC, other).await;
    assert_eq!(issue["issue_dependencies_summary"], summary(0, 0, 0, 1));
}

/// P-52: a token restricted to one repository reads an issue of a public
/// repository, and not one of a private repository, which is a 404 as for
/// an issue that is not there. Its own repository it reads, private or not.
#[tokio::test]
async fn a_token_reads_its_repository_and_public_ones() {
    let world = world().await;
    let public = world.open_in(PUBLIC, "");
    let private = world.open_in(PRIVATE, "");
    let own = world.open_in(SCRATCH, "");
    world.fake.make_private(SCRATCH);
    assert_eq!(world.rest(PUBLIC, public).await.0, StatusCode::OK);
    assert_eq!(world.rest(PRIVATE, private).await.0, StatusCode::NOT_FOUND);
    assert_eq!(world.rest(SCRATCH, own).await.0, StatusCode::OK);
    assert_eq!(world.rest(SCRATCH, 99).await.0, StatusCode::NOT_FOUND);
}

/// P-52: GraphQL lists the blockers that the token may read, the blocker
/// added last first, each with its state and repository; one that it may
/// not read is in no page and no `totalCount`, and the summary counts it.
#[tokio::test]
async fn graphql_lists_the_readable_blockers_newest_first_and_counts_all() {
    let world = world().await;
    let blocked = world.open_in(SCRATCH, "");
    let first = world.open_in(SCRATCH, "");
    let hidden = world.open_in(PRIVATE, "");
    let public = world.open_in(PUBLIC, "");
    let last = world.open_in(SCRATCH, "");
    for (repository, number) in [
        (SCRATCH, first),
        (PRIVATE, hidden),
        (PUBLIC, public),
        (SCRATCH, last),
    ] {
        world.fake.add_blocker(SCRATCH, blocked, repository, number);
    }
    world.change(SCRATCH, first, Change::CloseAs("not_planned"));

    let issue = world
        .issue(
            blocked,
            "issueDependenciesSummary { blockedBy totalBlockedBy blocking totalBlocking }
             blockedBy(first: 10, after: $after) { totalCount
               nodes { number state stateReason closed repository { nameWithOwner } } }",
            Value::Null,
        )
        .await;
    assert_eq!(
        issue["issueDependenciesSummary"],
        json!({ "blockedBy": 3, "totalBlockedBy": 4, "blocking": 0, "totalBlocking": 0 })
    );
    assert_eq!(issue["blockedBy"]["totalCount"], json!(3));
    let node = |number: u64, open: bool, reason: Value, repository: &str| {
        json!({
            "number": number,
            "state": if open { "OPEN" } else { "CLOSED" },
            "stateReason": reason,
            "closed": !open,
            "repository": { "nameWithOwner": repository },
        })
    };
    assert_eq!(
        issue["blockedBy"]["nodes"],
        json!([
            node(last, true, Value::Null, SCRATCH),
            node(public, true, Value::Null, PUBLIC),
            node(first, false, json!("NOT_PLANNED"), SCRATCH),
        ])
    );
}

/// The connection is paged by `first` and `after`, to its end.
#[tokio::test]
async fn graphql_pages_the_blockers_by_after() {
    let world = world().await;
    let blocked = world.open_in(SCRATCH, "");
    let blockers: Vec<u64> = (0..3).map(|_| world.open_in(SCRATCH, "")).collect();
    for blocker in &blockers {
        world.fake.add_blocker(SCRATCH, blocked, SCRATCH, *blocker);
    }
    let page = |after: Value| {
        world.issue(
            blocked,
            "blockedBy(first: 2, after: $after) { pageInfo { hasNextPage endCursor } nodes { number } }",
            after,
        )
    };
    let first = page(Value::Null).await;
    assert_eq!(
        first["blockedBy"]["nodes"],
        json!([{ "number": blockers[2] }, { "number": blockers[1] }])
    );
    assert_eq!(first["blockedBy"]["pageInfo"]["hasNextPage"], json!(true));
    let cursor = first["blockedBy"]["pageInfo"]["endCursor"].clone();
    let second = page(cursor).await;
    assert_eq!(
        second["blockedBy"]["nodes"],
        json!([{ "number": blockers[0] }])
    );
    assert_eq!(second["blockedBy"]["pageInfo"]["hasNextPage"], json!(false));
}
