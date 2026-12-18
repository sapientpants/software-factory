//! The content budget of GH-16 against `wiremock` (19.4, row "GitHub"): the
//! gateway counts the requests that create content, for each installation
//! over a moving hour, sends none that would pass the budget until the hour
//! has moved on, and drops none. The waits take no real time: the gateway's
//! timer is a [`FakeTimer`].

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;
use std::time::Duration;

use factory_core::engine::RunId;
use factory_core::literal_scan::Scan;
use factory_github::app::{App, Repository};
use factory_github::gateway::{
    Auth, Backoff, Budget, Content, Gateway, MUTATION_SPACING, Priority, Request, Scope,
};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_github::text::Text;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, FakeGitHub};
use factory_testkit::timer::FakeTimer;
use serde_json::json;
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A budget under which three requests fit in an hour, nearly used at two.
const SMALL: Budget = Budget {
    per_hour: 4,
    nearly_used: 2,
};

const HOUR: Duration = Duration::from_secs(3_600);

async fn server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 1 })))
        .mount(&server)
        .await;
    server
}

fn gateway(server: &MockServer, budget: Budget) -> (Gateway, Arc<FakeTimer>) {
    let timer = Arc::new(FakeTimer::new(0.5));
    let gateway = Gateway::new(&server.uri(), timer.clone(), Backoff::DEFAULT)
        .unwrap()
        .budgeted(budget);
    (gateway, timer)
}

/// The credential of an installation token of `installation`.
fn token(installation: u64) -> Auth {
    Auth::Installation {
        token: "ghs_t".to_owned(),
        installation,
    }
}

/// A comment of `installation`, which creates content (GH-16).
fn comment(installation: u64) -> Request {
    let class = Scope::none(Priority::Transition).class(Content::Creates);
    Request::post("/comments", token(installation), json!({}), class)
}

/// A label of `installation`, which creates none.
fn label(installation: u64) -> Request {
    let class = Scope::none(Priority::Transition).class(Content::None);
    Request::post("/labels", token(installation), json!({}), class)
}

/// GH-16: each request that creates content counts for its installation, and
/// the budget is nearly used from the count that it names.
#[tokio::test]
async fn the_requests_that_create_content_are_counted_by_installation() {
    let server = server().await;
    let (gateway, _) = gateway(&server, SMALL);
    assert_eq!(gateway.content_sent(1), 0);
    assert!(!gateway.nearly_used(1));
    gateway.send(&comment(1)).await.unwrap();
    assert_eq!(gateway.content_sent(1), 1);
    assert!(!gateway.nearly_used(1));
    gateway.send(&comment(1)).await.unwrap();
    assert_eq!(gateway.content_sent(1), 2);
    assert!(gateway.nearly_used(1));
    // Another installation has a budget of its own.
    assert_eq!(gateway.content_sent(2), 0);
    assert!(!gateway.nearly_used(2));
}

/// A write that creates no content, a read and a request without an
/// installation token count for nothing.
#[tokio::test]
async fn nothing_else_is_counted() {
    let server = server().await;
    let (gateway, _) = gateway(&server, SMALL);
    gateway.send(&label(1)).await.unwrap();
    gateway
        .send(&Request::get("/issues", token(1)))
        .await
        .unwrap();
    let class = Scope::none(Priority::Transition).class(Content::Creates);
    let jwt = Request::post("/x", Auth::Bearer("jwt".to_owned()), json!({}), class);
    gateway.send(&jwt).await.unwrap();
    assert_eq!(gateway.content_sent(1), 0);
}

/// The hour moves: a request counts for an hour after it was sent, and no
/// longer.
#[tokio::test]
async fn a_request_counts_for_the_hour_after_it_was_sent() {
    let server = server().await;
    let (gateway, timer) = gateway(&server, SMALL);
    gateway.send(&comment(1)).await.unwrap();
    timer.advance(Duration::from_secs(1_800));
    gateway.send(&comment(1)).await.unwrap();
    assert!(gateway.nearly_used(1));
    timer.advance(Duration::from_secs(1_799));
    assert_eq!(gateway.content_sent(1), 2);
    timer.advance(Duration::from_secs(1));
    assert_eq!(gateway.content_sent(1), 1);
    assert!(!gateway.nearly_used(1));
    timer.advance(Duration::from_secs(1_800));
    assert_eq!(gateway.content_sent(1), 0);
}

/// GH-13, GH-16: a request that would pass the budget is not dropped: it
/// waits until the first of the hour is an hour old, and is then sent.
#[tokio::test]
async fn a_request_past_the_budget_waits_for_the_hour_and_is_sent() {
    let server = server().await;
    let (gateway, timer) = gateway(&server, SMALL);
    for _ in 0..3 {
        gateway.send(&comment(1)).await.unwrap();
        timer.advance(Duration::from_secs(600));
    }
    // A label of the same installation does not wait for the budget.
    gateway.send(&label(1)).await.unwrap();
    assert_eq!(timer.sleeps(), Vec::<Duration>::new());
    gateway.send(&comment(1)).await.unwrap();
    // The spacing after the label, and then the rest of the hour since the
    // first, which was sent 30 minutes before the fourth asked.
    assert_eq!(
        timer.sleeps(),
        [
            MUTATION_SPACING,
            HOUR - Duration::from_secs(1_800) - MUTATION_SPACING
        ]
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 5);
    assert_eq!(gateway.content_sent(1), 3);
    // Another installation does not wait.
    timer.advance(MUTATION_SPACING);
    gateway.send(&comment(2)).await.unwrap();
    assert_eq!(timer.sleeps().len(), 2);
}

/// Each attempt counts: a request that a 5xx made the gateway send again
/// counts twice, since the first may have created its content.
#[tokio::test]
async fn each_attempt_of_a_request_counts() {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(502))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 1 })))
        .with_priority(2)
        .mount(&server)
        .await;
    let (gateway, _) = gateway(&server, SMALL);
    gateway.send(&comment(1)).await.unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    assert_eq!(gateway.content_sent(1), 2);
}

/// The budget of GH-16 by default: 250 an hour, nearly used at 200.
#[test]
fn the_default_budget_is_that_of_gh_16() {
    assert_eq!(
        Budget::DEFAULT,
        Budget {
            per_hour: 250,
            nearly_used: 200
        }
    );
    assert_eq!(Budget::default(), Budget::DEFAULT);
}

/// GH-16, 8.3: the App says whether the budget of the installation on a
/// repository is nearly used, by the comments that its own writes created
/// there. It reads the installation once and mints no token to say it: a
/// mint is a mutation, which could wait behind a write that waits for the
/// budget.
#[tokio::test]
async fn the_app_says_when_the_budget_of_a_repository_is_nearly_used() {
    const SCRATCH: &str = "sapientpants/sf-scratch";
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    let table: Vec<_> = TABLE
        .iter()
        .map(|(key, level)| (*key, level.as_str()))
        .collect();
    fake.add_app(5_926_866, "sf-scratch-app", &key, &table);
    fake.install(5_926_866, &[SCRATCH], &table);
    let operator = Actor::user("sapientpants", 305_936);
    let issue = fake.open_issue(SCRATCH, Some(&operator), "Title", "Body.");
    let gateway = Gateway::new(fake.url(), Arc::new(FakeTimer::new(0.5)), Backoff::DEFAULT)
        .unwrap()
        .budgeted(SMALL);
    let key = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    let app = App::new(5_926_866, key, Arc::new(gateway), Scan::default());
    let repository = Repository::parse(SCRATCH).unwrap();
    let scope = Scope::of(RunId(1), Priority::Transition);

    assert!(!app.content_nearly_used(&repository).await.unwrap());
    let asked = fake.requests();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].path.ends_with("/installation"), "{asked:?}");
    app.comment(scope, &repository, issue, &Text::new("one"))
        .await
        .unwrap();
    assert!(!app.content_nearly_used(&repository).await.unwrap());
    app.comment(scope, &repository, issue, &Text::new("two"))
        .await
        .unwrap();
    let before = fake.requests().len();
    assert!(app.content_nearly_used(&repository).await.unwrap());
    // The installation that it read is kept: nothing more is sent.
    assert_eq!(fake.requests().len(), before);
}
