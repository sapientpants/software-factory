//! The gateway's edge cases against `wiremock` (19.4): the retries of GH-14
//! and 8.6, the serial queue of GH-13 and the API version of GH-17. The
//! waits take no real time: the gateway's timer is a [`FakeTimer`].

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use factory_core::engine::RunId;
use factory_github::gateway::{
    self, API_VERSION, Auth, Backoff, Class, Content, Error, Exhausted, Failure, Gateway, Priority,
    Request, SECONDARY_WAIT, Scope,
};
use factory_github::queue::{AGED_AFTER, Object};
use factory_testkit::timer::FakeTimer;
use http::StatusCode;
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The class of a mutation that these tests send through the gateway
/// themselves (GH-15, GH-16).
const CLASS: Class = Scope::none(Priority::Transition).class(Content::None);

/// A gateway to `server`, with a timer whose jitter is always `jitter`.
fn gateway(server: &MockServer, jitter: f64) -> (Gateway, Arc<FakeTimer>) {
    let timer = Arc::new(FakeTimer::new(jitter));
    let gateway = Gateway::new(&server.uri(), timer.clone(), Backoff::DEFAULT).unwrap();
    (gateway, timer)
}

fn read(path: &str) -> Request {
    Request::get(path, Auth::Bearer("t".to_owned()))
}

fn write(path: &str) -> Request {
    Request::post(path, Auth::Bearer("t".to_owned()), json!({ "a": 1 }), CLASS)
}

/// A response that answers the first `times` requests, and then gives way
/// to the next mock mounted.
async fn first(server: &MockServer, times: u64, response: ResponseTemplate) {
    Mock::given(path("/x"))
        .respond_with(response)
        .up_to_n_times(times)
        .with_priority(1)
        .mount(server)
        .await;
}

async fn then_ok(server: &MockServer) {
    Mock::given(path("/x"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
        .with_priority(2)
        .mount(server)
        .await;
}

async fn count(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

#[tokio::test]
async fn every_request_names_the_pinned_api_version() {
    let server = MockServer::start().await;
    Mock::given(header("x-github-api-version", API_VERSION))
        .and(header("accept", "application/vnd.github+json"))
        .and(header("authorization", "Bearer t"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(2)
        .mount(&server)
        .await;
    let (gateway, _) = gateway(&server, 0.5);
    assert_eq!(gateway.send(&read("/x")).await.unwrap().status, 200);
    assert_eq!(gateway.send(&write("/x")).await.unwrap().status, 200);
    assert_eq!(API_VERSION, "2026-03-10");
}

#[tokio::test]
async fn a_5xx_is_retried_after_a_backoff_with_jitter() {
    let server = MockServer::start().await;
    first(&server, 2, ResponseTemplate::new(502)).await;
    then_ok(&server).await;
    let (gateway, timer) = gateway(&server, 0.5);
    let response = gateway.send(&read("/x")).await.unwrap();
    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(count(&server).await, 3);
    // Half the backoff and half of the other half: 1 s, then 2 s, at 0.75.
    assert_eq!(
        timer.sleeps(),
        [Duration::from_millis(750), Duration::from_millis(1500)]
    );
}

#[tokio::test]
async fn a_retried_mutation_keeps_the_spacing_of_the_queue() {
    let server = MockServer::start().await;
    first(&server, 1, ResponseTemplate::new(500)).await;
    then_ok(&server).await;
    let (gateway, timer) = gateway(&server, 0.0);
    assert_eq!(gateway.send(&write("/x")).await.unwrap().status, 200);
    // A backoff of 0.5 s, then the rest of the second since the first send.
    assert_eq!(
        timer.sleeps(),
        [Duration::from_millis(500), Duration::from_millis(500)]
    );
}

#[tokio::test]
async fn a_transient_failure_ends_after_the_last_attempt_with_its_class() {
    let server = MockServer::start().await;
    Mock::given(path("/x"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let (gateway, timer) = gateway(&server, 1.0);
    let error = gateway.send(&read("/x")).await.unwrap_err();
    assert!(
        matches!(error, Error::Exhausted { attempts: 6, .. }),
        "{error}"
    );
    assert_eq!(error.failure(), Failure::Transient);
    assert_eq!(count(&server).await, 6);
    let seconds: Vec<u64> = timer.sleeps().iter().map(Duration::as_secs).collect();
    assert_eq!(seconds, [1, 2, 4, 8, 16]);
}

/// 8.6: the gateway counts each request that a Transient failure ended
/// after its last attempt, which the daemon backs off from, and none that
/// succeeded after a retry or that a status ended.
#[tokio::test]
async fn a_request_that_a_transient_failure_ended_is_counted_as_exhausted() {
    let server = MockServer::start().await;
    Mock::given(path("/gone"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    Mock::given(path("/refused"))
        .respond_with(ResponseTemplate::new(422))
        .mount(&server)
        .await;
    first(&server, 1, ResponseTemplate::new(502)).await;
    then_ok(&server).await;
    let (gateway, _) = gateway(&server, 0.5);
    assert_eq!(gateway.exhausted(), Exhausted::default());
    gateway.send(&read("/x")).await.unwrap();
    gateway.send(&read("/refused")).await.unwrap();
    assert_eq!(gateway.exhausted().count, 0);
    gateway.send(&read("/gone")).await.unwrap_err();
    gateway.send(&read("/gone")).await.unwrap_err();
    assert_eq!(
        gateway.exhausted(),
        Exhausted {
            count: 2,
            until: None
        }
    );
}

/// 8.6, 8.3: a caller that [`gateway::counted`] counts apart sees the
/// requests of its own that ended exhausted, and none of another caller's
/// that went on beside it, while the gateway counts them all.
#[tokio::test]
async fn each_caller_counted_apart_sees_its_own_exhausted_requests_alone() {
    let server = MockServer::start().await;
    Mock::given(path("/gone"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    Mock::given(path("/x"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let (gateway, _) = gateway(&server, 0.5);
    let failing = gateway::counted(async {
        gateway.send(&read("/gone")).await.unwrap_err();
        gateway.send(&read("/gone")).await.unwrap_err();
    });
    let succeeding = gateway::counted(async {
        gateway.send(&read("/x")).await.unwrap();
    });
    let (((), failed), ((), succeeded)) = tokio::join!(failing, succeeding);
    assert_eq!(
        failed,
        Exhausted {
            count: 2,
            until: None
        }
    );
    assert_eq!(succeeded, Exhausted::default());
    assert_eq!(gateway.exhausted().count, 2);
}

#[test]
fn the_backoff_is_capped_at_five_minutes() {
    let backoff = Backoff::DEFAULT;
    assert_eq!(backoff.delay(1), Duration::from_secs(1));
    assert_eq!(backoff.delay(9), Duration::from_secs(256));
    assert_eq!(backoff.delay(10), Duration::from_secs(300));
    assert_eq!(backoff.delay(200), Duration::from_secs(300));
}

#[tokio::test]
async fn a_primary_rate_limit_waits_until_its_reset() {
    let server = MockServer::start().await;
    let (gateway, timer) = gateway(&server, 0.0);
    // The gateway reads the fake's wall clock, which stands still until the
    // first sleep: the wait is known to the nanosecond (GH-14).
    let wall = {
        use factory_github::timer::Timer as _;
        timer.wall()
    };
    let reset = wall.duration_since(UNIX_EPOCH).unwrap().as_secs() + 1_800;
    first(
        &server,
        1,
        ResponseTemplate::new(403)
            .insert_header("x-ratelimit-remaining", "0")
            .insert_header("x-ratelimit-reset", reset.to_string().as_str())
            .set_body_json(json!({ "message": "API rate limit exceeded for installation ID 1." })),
    )
    .await;
    then_ok(&server).await;
    assert_eq!(gateway.send(&read("/x")).await.unwrap().status, 200);
    let until = UNIX_EPOCH + Duration::from_secs(reset);
    assert_eq!(timer.sleeps(), [until.duration_since(wall).unwrap()]);
}

#[tokio::test]
async fn a_secondary_rate_limit_waits_for_its_retry_after() {
    let server = MockServer::start().await;
    first(
        &server,
        1,
        ResponseTemplate::new(403)
            .insert_header("retry-after", "60")
            .set_body_json(json!({ "message": "You have exceeded a secondary rate limit." })),
    )
    .await;
    then_ok(&server).await;
    let (gateway, timer) = gateway(&server, 0.0);
    assert_eq!(gateway.send(&read("/x")).await.unwrap().status, 200);
    assert_eq!(timer.sleeps(), [Duration::from_secs(60)]);
}

#[tokio::test]
async fn a_secondary_rate_limit_without_a_time_waits_a_minute_at_least() {
    let server = MockServer::start().await;
    first(
        &server,
        1,
        ResponseTemplate::new(403)
            .set_body_json(json!({ "message": "You have exceeded a secondary rate limit." })),
    )
    .await;
    first(&server, 1, ResponseTemplate::new(429)).await;
    then_ok(&server).await;
    let (gateway, timer) = gateway(&server, 0.0);
    assert_eq!(gateway.send(&read("/x")).await.unwrap().status, 200);
    assert_eq!(timer.sleeps(), [SECONDARY_WAIT, SECONDARY_WAIT]);
}

#[tokio::test]
async fn a_rate_limit_after_the_last_attempt_says_until_when() {
    let server = MockServer::start().await;
    Mock::given(path("/x"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "7"))
        .mount(&server)
        .await;
    let timer = Arc::new(FakeTimer::new(0.0));
    let backoff = Backoff {
        attempts: 2,
        ..Backoff::DEFAULT
    };
    let gateway = Gateway::new(&server.uri(), timer.clone(), backoff).unwrap();
    let error = gateway.send(&read("/x")).await.unwrap_err();
    let Failure::RateLimited { until } = error.failure() else {
        panic!("{error:?}");
    };
    use factory_github::timer::Timer as _;
    assert_eq!(until, timer.wall() + Duration::from_secs(7));
}

#[tokio::test]
async fn a_401_is_retried_by_nothing() {
    let server = MockServer::start().await;
    Mock::given(path("/x"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({ "message": "Bad credentials" })),
        )
        .expect(1)
        .mount(&server)
        .await;
    let (gateway, timer) = gateway(&server, 0.5);
    let response = gateway.send(&write("/x")).await.unwrap();
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    let error = response.json::<serde_json::Value>().unwrap_err();
    assert_eq!(error.failure(), Failure::Permanent);
    assert!(error.to_string().contains("Bad credentials"), "{error}");
    assert!(timer.sleeps().is_empty());
}

#[tokio::test]
async fn a_403_that_is_no_rate_limit_is_retried_by_nothing() {
    let server = MockServer::start().await;
    Mock::given(path("/x"))
        .respond_with(
            ResponseTemplate::new(403)
                .set_body_json(json!({ "message": "Resource not accessible by integration" })),
        )
        .expect(1)
        .mount(&server)
        .await;
    let (gateway, timer) = gateway(&server, 0.5);
    assert_eq!(gateway.send(&read("/x")).await.unwrap().status, 403);
    assert!(timer.sleeps().is_empty());
}

#[tokio::test]
async fn the_client_does_not_send_a_failed_post_again() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(1)
        .mount(&server)
        .await;
    let status = gateway::send_once(&server.uri(), &write("/x"))
        .await
        .unwrap();
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn mutations_are_spaced_a_second_apart_and_reads_are_not() {
    let server = MockServer::start().await;
    then_ok(&server).await;
    let (gateway, timer) = gateway(&server, 0.5);
    gateway.send(&write("/x")).await.unwrap();
    gateway.send(&read("/x")).await.unwrap();
    gateway.send(&read("/x")).await.unwrap();
    gateway.send(&write("/x")).await.unwrap();
    assert_eq!(timer.sleeps(), [gateway::MUTATION_SPACING]);
    // A second after the last send the next one goes at once.
    timer.advance(gateway::MUTATION_SPACING);
    gateway.send(&write("/x")).await.unwrap();
    assert_eq!(timer.sleeps(), [gateway::MUTATION_SPACING]);
}

#[tokio::test]
async fn a_rate_limit_as_long_as_the_longest_wait_is_waited_for() {
    let server = MockServer::start().await;
    first(
        &server,
        1,
        ResponseTemplate::new(429).insert_header("retry-after", "60"),
    )
    .await;
    then_ok(&server).await;
    let timer = Arc::new(FakeTimer::new(0.0));
    let backoff = Backoff {
        longest_wait: Duration::from_secs(60),
        ..Backoff::DEFAULT
    };
    let gateway = Gateway::new(&server.uri(), timer.clone(), backoff).unwrap();
    assert_eq!(gateway.send(&read("/x")).await.unwrap().status, 200);
    assert_eq!(timer.sleeps(), [Duration::from_secs(60)]);
}

#[tokio::test]
async fn a_credential_and_a_gateway_print_nothing_of_a_secret() {
    assert_eq!(
        format!("{:?}", Auth::Bearer("ghs_secret".to_owned())),
        "Bearer(<secret>)"
    );
    assert_eq!(format!("{:?}", Auth::None), "None");
    let gateway = Gateway::new(
        "http://127.0.0.1:9",
        Arc::new(FakeTimer::new(0.0)),
        Backoff::DEFAULT,
    )
    .unwrap();
    let shown = format!("{gateway:?}");
    assert!(shown.starts_with("Gateway { backoff: Backoff {"), "{shown}");
}

#[test]
fn the_system_timer_gives_a_jitter_in_the_unit_interval() {
    use factory_github::timer::{SystemTimer, Timer as _};
    let timer = SystemTimer::default();
    let draws: Vec<f64> = (0..2_000).map(|_| timer.jitter()).collect();
    assert!(draws.iter().all(|draw| (0.0..1.0).contains(draw)));
    let mean = draws.iter().sum::<f64>() / 2_000.0;
    assert!((0.4..0.6).contains(&mean), "{mean}");
    assert!(draws.windows(2).any(|pair| pair[0] != pair[1]));
}

#[tokio::test]
async fn mutations_are_sent_one_at_a_time_and_none_is_dropped() {
    let server = MockServer::start().await;
    Mock::given(path("/x"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(200)))
        .mount(&server)
        .await;
    let (gateway, _) = gateway(&server, 0.5);
    let request = write("/x");
    let started = Instant::now();
    let (a, b, c) = tokio::join!(
        gateway.send(&request),
        gateway.send(&request),
        gateway.send(&request),
    );
    assert!(a.is_ok() && b.is_ok() && c.is_ok());
    assert_eq!(count(&server).await, 3);
    assert!(started.elapsed() >= Duration::from_millis(600));
}

#[tokio::test]
async fn reads_are_not_held_by_the_queue() {
    let server = MockServer::start().await;
    Mock::given(path("/x"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(300)))
        .mount(&server)
        .await;
    let (gateway, _) = gateway(&server, 0.5);
    let request = read("/x");
    let started = Instant::now();
    let (a, b) = tokio::join!(gateway.send(&request), gateway.send(&request));
    assert!(a.is_ok() && b.is_ok());
    assert!(started.elapsed() < Duration::from_millis(550));
}

#[tokio::test]
async fn a_rate_limit_longer_than_the_longest_wait_ends_the_request_at_once() {
    let server = MockServer::start().await;
    Mock::given(path("/x"))
        .respond_with(ResponseTemplate::new(403).insert_header("retry-after", "3600"))
        .expect(1)
        .mount(&server)
        .await;
    let timer = Arc::new(FakeTimer::new(0.0));
    let backoff = Backoff {
        longest_wait: Duration::from_secs(60),
        ..Backoff::DEFAULT
    };
    let gateway = Gateway::new(&server.uri(), timer.clone(), backoff).unwrap();
    let error = gateway.send(&read("/x")).await.unwrap_err();
    assert!(
        matches!(error, Error::Exhausted { attempts: 1, .. }),
        "{error}"
    );
    assert!(matches!(error.failure(), Failure::RateLimited { .. }));
    assert!(timer.sleeps().is_empty());
}

/// A GraphQL query, sent to `/graphql`.
fn query() -> Request {
    Request::query(
        "query { x }",
        json!({ "n": 1 }),
        Auth::Bearer("t".to_owned()),
    )
}

/// The answers of `server` to a GraphQL query: `first` once, then data.
async fn query_answers(server: &MockServer, first: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(first)
        .up_to_n_times(1)
        .with_priority(1)
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "x": 7 } })))
        .with_priority(2)
        .mount(server)
        .await;
}

fn query_error(kind: &str, message: &str) -> serde_json::Value {
    json!({ "data": null, "errors": [{ "type": kind, "message": message }] })
}

#[derive(Debug, serde::Deserialize, PartialEq)]
struct X {
    x: u32,
}

#[tokio::test]
async fn a_query_is_a_post_with_its_variables_and_is_not_held_by_the_queue() {
    let server = MockServer::start().await;
    query_answers(
        &server,
        ResponseTemplate::new(200).set_body_json(json!({ "data": { "x": 7 }, "errors": [] })),
    )
    .await;
    let (gateway, timer) = gateway(&server, 0.5);
    for _ in 0..2 {
        let response = gateway.send(&query()).await.unwrap();
        assert_eq!(response.data::<X>().unwrap(), X { x: 7 });
    }
    assert!(timer.sleeps().is_empty());
    let sent = server.received_requests().await.unwrap();
    assert_eq!(
        sent[0].body_json::<serde_json::Value>().unwrap(),
        json!({ "query": "query { x }", "variables": { "n": 1 } })
    );
}

#[tokio::test]
async fn a_primary_rate_limit_of_a_query_comes_with_a_200_and_is_waited_for() {
    let server = MockServer::start().await;
    let (gateway, timer) = gateway(&server, 0.0);
    let reset = {
        use factory_github::timer::Timer as _;
        timer.wall() + Duration::from_secs(90)
    };
    let reset = reset.duration_since(UNIX_EPOCH).unwrap().as_secs();
    query_answers(
        &server,
        ResponseTemplate::new(200)
            .insert_header("x-ratelimit-remaining", "0")
            .insert_header("x-ratelimit-reset", reset.to_string().as_str())
            .set_body_json(query_error("ANY", "Something")),
    )
    .await;
    let response = gateway.send(&query()).await.unwrap();
    assert_eq!(response.data::<X>().unwrap(), X { x: 7 });
    let sleeps = timer.sleeps();
    assert_eq!(sleeps.len(), 1);
    assert!(sleeps[0] > Duration::from_secs(88) && sleeps[0] <= Duration::from_secs(90));
}

#[tokio::test]
async fn a_secondary_rate_limit_of_a_query_comes_with_a_200_and_waits_a_minute() {
    let server = MockServer::start().await;
    query_answers(
        &server,
        ResponseTemplate::new(200).set_body_json(query_error(
            "ANY",
            "You have exceeded a secondary rate limit.",
        )),
    )
    .await;
    let (gateway, timer) = gateway(&server, 0.0);
    gateway.send(&query()).await.unwrap();
    assert_eq!(timer.sleeps(), [SECONDARY_WAIT]);
}

#[tokio::test]
async fn the_last_point_of_a_rate_limit_still_gives_its_data() {
    let server = MockServer::start().await;
    query_answers(
        &server,
        ResponseTemplate::new(200)
            .insert_header("x-ratelimit-remaining", "0")
            .insert_header("x-ratelimit-reset", "99999999999")
            .set_body_json(json!({ "data": { "x": 5 } })),
    )
    .await;
    let (gateway, timer) = gateway(&server, 0.0);
    let response = gateway.send(&query()).await.unwrap();
    assert_eq!(response.data::<X>().unwrap(), X { x: 5 });
    assert!(timer.sleeps().is_empty());
}

#[tokio::test]
async fn a_query_that_github_answers_with_an_error_fails_also_where_it_has_data() {
    let server = MockServer::start().await;
    query_answers(
        &server,
        ResponseTemplate::new(200).set_body_json(json!({
            "data": { "x": 5 },
            "errors": [{ "message": "One." }, { "type": "NOT_FOUND", "message": "Two." }],
        })),
    )
    .await;
    let (gateway, timer) = gateway(&server, 0.0);
    let error = gateway
        .send(&query())
        .await
        .unwrap()
        .data::<X>()
        .unwrap_err();
    assert_eq!(error.to_string(), "the GraphQL query failed: One.; Two.");
    assert_eq!(error.failure(), Failure::Permanent);
    assert!(timer.sleeps().is_empty());
}

#[tokio::test]
async fn a_rest_response_with_an_errors_key_is_no_failed_query() {
    let server = MockServer::start().await;
    first(
        &server,
        1,
        ResponseTemplate::new(200).set_body_json(query_error("ANY", "a rate limit")),
    )
    .await;
    let (gateway, timer) = gateway(&server, 0.0);
    assert_eq!(gateway.send(&write("/x")).await.unwrap().status, 200);
    assert!(timer.sleeps().is_empty());
}

#[tokio::test]
async fn a_query_whose_status_is_no_success_and_one_without_its_data_fail() {
    let server = MockServer::start().await;
    query_answers(
        &server,
        ResponseTemplate::new(401).set_body_json(json!({ "message": "Bad credentials" })),
    )
    .await;
    let (gateway, _) = gateway(&server, 0.0);
    let refused = gateway.send(&query()).await.unwrap();
    assert!(matches!(
        refused.data::<X>().unwrap_err(),
        Error::Status {
            status: StatusCode::UNAUTHORIZED,
            ..
        }
    ));
    let answered = gateway.send(&query()).await.unwrap();
    assert!(matches!(
        answered.data::<String>().unwrap_err(),
        Error::Invalid(_)
    ));
}

#[tokio::test]
async fn a_response_after_a_transient_failure_says_so_and_a_rate_limit_does_not() {
    // 8.2: a create whose earlier attempt ended in a Transient failure may
    // have taken effect unseen, so its answer is read as a replay's.
    let server = MockServer::start().await;
    first(&server, 1, ResponseTemplate::new(502)).await;
    then_ok(&server).await;
    let (retried, _) = gateway(&server, 0.5);
    assert!(retried.send(&write("/x")).await.unwrap().after_transient);
    assert!(!retried.send(&write("/x")).await.unwrap().after_transient);

    let server = MockServer::start().await;
    first(
        &server,
        1,
        ResponseTemplate::new(429).insert_header("retry-after", "3"),
    )
    .await;
    then_ok(&server).await;
    let (limited, _) = gateway(&server, 0.5);
    assert!(!limited.send(&write("/x")).await.unwrap().after_transient);
}

#[tokio::test]
async fn a_patch_and_a_delete_are_mutations_with_their_methods() {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path("/x"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/x"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;
    let (gateway, timer) = gateway(&server, 0.5);
    let auth = || Auth::Bearer("t".to_owned());
    let patch = Request::patch("/x", auth(), json!({ "force": true }), CLASS);
    let delete = Request::delete("/x", auth(), CLASS);
    assert!(patch.is_mutation() && delete.is_mutation());
    assert_eq!(gateway.send(&patch).await.unwrap().status, 200);
    assert_eq!(gateway.send(&delete).await.unwrap().status, 200);
    // The two were spaced as mutations are (GH-13).
    assert_eq!(timer.sleeps(), [gateway::MUTATION_SPACING]);
    let received = server.received_requests().await.unwrap();
    assert_eq!(
        received[0].body_json::<serde_json::Value>().unwrap(),
        json!({ "force": true })
    );
    assert!(received[1].body.is_empty());
}

/// GH-13: a GraphQL query is a read, though it is a `POST`, and a GraphQL
/// mutation goes through the queue as every other write does.
#[test]
fn a_graphql_mutation_goes_through_the_queue_and_a_query_does_not() {
    let auth = || Auth::Bearer("t".to_owned());
    assert!(!Request::query("query { x }", json!({}), auth()).is_mutation());
    assert!(Request::mutation("mutation { x }", json!({}), auth(), CLASS).is_mutation());
    assert!(write("/x").is_mutation());
    assert!(!read("/x").is_mutation());
}

/// Sends `request`, which the future owns.
async fn send(gateway: &Gateway, request: Request) -> Result<gateway::Response, Error> {
    gateway.send(&request).await
}

/// Awaits `test`, which fails where a turn that is lost holds it up.
async fn bounded<F: std::future::Future<Output = ()>>(test: F) {
    let ended = tokio::time::timeout(Duration::from_secs(20), test).await;
    assert!(
        ended.is_ok(),
        "the test was held up: a turn of the queue was lost"
    );
}

/// An edit of the whole of comment 9 by run 1, to `body`.
fn edit(body: &str) -> Request {
    Request::patch(
        "/comments/9",
        Auth::Bearer("t".to_owned()),
        json!({ "body": body }),
        Scope::of(RunId(1), Priority::Transition).class(Content::Creates),
    )
    .writes(Object::Comment)
}

/// A mutation of `run` at `priority`, to `path`.
fn ranked(path: &str, run: u128, priority: Priority) -> Request {
    let class = Scope::of(RunId(run), priority).class(Content::None);
    Request::post(path, Auth::Bearer("t".to_owned()), json!({}), class)
}

/// The paths of the requests that `server` received, in order.
async fn paths(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| request.url.path().to_owned())
        .collect()
}

/// A server that answers every request after `delay`, so that the queue is
/// busy while later mutations come.
async fn slow(delay: Duration) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_delay(delay))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "id": 1 }))
                .set_delay(delay),
        )
        .mount(&server)
        .await;
    server
}

/// GH-15: of the mutations that wait, a merge goes before another run's
/// state transition, and that before a third run's check run; a run's own
/// claim waits for its check run that came before it.
#[tokio::test]
async fn the_mutations_that_wait_are_sent_by_priority_between_runs() {
    let server = slow(Duration::from_millis(100)).await;
    let (gateway, _) = gateway(&server, 0.5);
    let (busy, check, transition, merge, later) = tokio::join!(
        biased;
        send(&gateway, ranked("/busy", 9, Priority::CheckRun)),
        send(&gateway, ranked("/check", 1, Priority::CheckRun)),
        send(&gateway, ranked("/transition", 2, Priority::Transition)),
        send(&gateway, ranked("/merge", 3, Priority::ClaimMerge)),
        send(&gateway, ranked("/later", 1, Priority::ClaimMerge)),
    );
    for response in [busy, check, transition, merge, later] {
        assert!(!response.unwrap().superseded);
    }
    assert_eq!(
        paths(&server).await,
        ["/busy", "/merge", "/transition", "/check", "/later"]
    );
}

/// GH-13: a newer edit of a comment supersedes the one that waits. One edit
/// is sent, with the newer body, and the sender of the older one is given
/// its answer, marked as superseded, and no failure.
#[tokio::test]
async fn a_newer_edit_of_a_comment_supersedes_the_one_that_waits() {
    let server = slow(Duration::from_millis(100)).await;
    let (gateway, timer) = gateway(&server, 0.5);
    let (busy, older, newer) = tokio::join!(
        biased;
        send(&gateway, ranked("/busy", 2, Priority::ClaimMerge)),
        send(&gateway, edit("older")),
        send(&gateway, edit("newer")),
    );
    assert!(!busy.unwrap().superseded);
    let older = older.unwrap();
    let newer = newer.unwrap();
    assert!(older.superseded);
    assert!(!newer.superseded);
    assert_eq!(older.status, 200);
    assert_eq!(older.body, newer.body);
    let received = server.received_requests().await.unwrap();
    assert_eq!(received.len(), 2);
    assert_eq!(
        received[1].body_json::<serde_json::Value>().unwrap(),
        json!({ "body": "newer" })
    );
    // GH-13: the two sends were spaced.
    assert_eq!(timer.sleeps(), [gateway::MUTATION_SPACING]);
}

/// A write that names no object, or a write to another object, supersedes
/// nothing: each is sent.
#[tokio::test]
async fn writes_to_other_objects_are_each_sent() {
    let server = slow(Duration::from_millis(50)).await;
    let (gateway, _) = gateway(&server, 0.5);
    let edit = |path: &str, object: Object| {
        Request::patch(
            path,
            Auth::Bearer("t".to_owned()),
            json!({}),
            Scope::of(RunId(1), Priority::Transition).class(Content::None),
        )
        .writes(object)
    };
    let (_, _, _, _, _) = tokio::join!(
        biased;
        send(&gateway, ranked("/busy", 2, Priority::ClaimMerge)),
        send(&gateway, edit("/comments/9", Object::Comment)),
        send(&gateway, edit("/check-runs/9", Object::CheckRun)),
        send(&gateway, edit("/comments/8", Object::Comment)),
        send(&gateway, ranked("/comments/9", 1, Priority::Transition)),
    );
    assert_eq!(
        paths(&server).await,
        [
            "/busy",
            "/comments/9",
            "/check-runs/9",
            "/comments/8",
            "/comments/9"
        ]
    );
}

/// A sender that gives up while its mutation waits holds up none of the
/// others, and a newer edit whose sender gave up is still sent, by the
/// sender of the edit that it superseded.
#[tokio::test]
async fn a_sender_that_gives_up_holds_up_no_other() {
    bounded(async {
        let server = slow(Duration::from_secs(1)).await;
        let (gateway, _) = gateway(&server, 0.5);
        let given_up = Duration::from_millis(50);
        let (busy, abandoned, older, newer, after) = tokio::join!(
            biased;
            send(&gateway, ranked("/busy", 2, Priority::ClaimMerge)),
            tokio::time::timeout(given_up, send(&gateway, ranked("/abandoned", 3, Priority::ClaimMerge))),
            send(&gateway, edit("older")),
            tokio::time::timeout(given_up, send(&gateway, edit("newer"))),
            send(&gateway, ranked("/after", 4, Priority::CheckRun)),
        );
        assert!(busy.is_ok() && abandoned.is_err() && newer.is_err());
        assert!(older.unwrap().superseded);
        assert!(after.is_ok());
        let received = server.received_requests().await.unwrap();
        let sent: Vec<_> = received.iter().map(|r| r.url.path().to_owned()).collect();
        assert_eq!(sent, ["/busy", "/comments/9", "/after"]);
        assert_eq!(
            received[1].body_json::<serde_json::Value>().unwrap(),
            json!({ "body": "newer" })
        );
    })
    .await;
}

/// A sender that gives up while its mutation is being sent passes the turn
/// on, and the spacing of GH-13 still holds before the next.
#[tokio::test]
async fn a_sender_that_gives_up_while_it_sends_passes_the_turn_on() {
    bounded(async {
        let server = slow(Duration::from_secs(1)).await;
        let (gateway, timer) = gateway(&server, 0.5);
        let given_up = Duration::from_millis(50);
        let (sending, next) = tokio::join!(
            biased;
            tokio::time::timeout(given_up, send(&gateway, ranked("/sending", 1, Priority::ClaimMerge))),
            send(&gateway, ranked("/next", 2, Priority::CheckRun)),
        );
        assert!(sending.is_err());
        assert!(next.is_ok());
        assert_eq!(timer.sleeps(), [gateway::MUTATION_SPACING]);
    })
    .await;
}

/// Awaits each of `futures`, polled in their order, and gives their outputs.
async fn all<F: std::future::Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut futures: Vec<_> = futures.into_iter().map(Box::pin).collect();
    let mut outputs: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|context| {
        let mut pending = false;
        for (future, output) in futures.iter_mut().zip(outputs.iter_mut()) {
            if output.is_none() {
                match future.as_mut().poll(context) {
                    std::task::Poll::Ready(ready) => *output = Some(ready),
                    std::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
    outputs.into_iter().flatten().collect()
}

/// GH-15: a check run that the claims of other runs keep passing is sent
/// once it has waited while `AGED_AFTER` others were sent.
#[tokio::test]
async fn a_check_run_passed_by_claims_waits_a_bounded_time() {
    let server = slow(Duration::from_millis(10)).await;
    let (gateway, _) = gateway(&server, 0.5);
    let mut requests = vec![
        ranked("/busy", 99, Priority::ClaimMerge),
        ranked("/check", 0, Priority::CheckRun),
    ];
    for run in 1..=40 {
        requests.push(ranked(&format!("/claim-{run}"), run, Priority::ClaimMerge));
    }
    let sends = requests.into_iter().map(|request| send(&gateway, request));
    for response in all(sends.collect()).await {
        response.unwrap();
    }
    let sent = paths(&server).await;
    let check = sent.iter().position(|path| path == "/check").unwrap();
    // The busy one, then AGED_AFTER claims, and then the check run.
    assert_eq!(u64::try_from(check).unwrap(), 1 + AGED_AFTER);
}

/// A sender that is handed the turn and gives up before it takes it passes
/// the turn on: its mutation is withdrawn, and the next one is sent.
#[tokio::test]
async fn a_sender_given_the_turn_that_gives_up_passes_it_on() {
    bounded(async {
        let server = slow(Duration::from_millis(50)).await;
        let (gateway, _) = gateway(&server, 0.5);
        let mut first = Box::pin(send(&gateway, ranked("/first", 1, Priority::ClaimMerge)));
        let mut given = Box::pin(send(&gateway, ranked("/given", 2, Priority::Transition)));
        let mut next = Box::pin(send(&gateway, ranked("/next", 3, Priority::CheckRun)));
        // One poll each: the first is sent, and the two others wait.
        std::future::poll_fn(|context| {
            assert!(first.as_mut().poll(context).is_pending());
            assert!(given.as_mut().poll(context).is_pending());
            assert!(next.as_mut().poll(context).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        // The first ends and hands its turn to the one given it, which is
        // not polled again before it is dropped.
        first.await.unwrap();
        drop(given);
        next.await.unwrap();
        assert_eq!(paths(&server).await, ["/first", "/next"]);
    })
    .await;
}
