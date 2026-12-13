//! The gateway's edge cases against `wiremock` (19.4): the retries of GH-14
//! and 8.6, the serial queue of GH-13 and the API version of GH-17. The
//! waits take no real time: the gateway's timer is a [`FakeTimer`].

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use factory_github::gateway::{
    self, API_VERSION, Auth, Backoff, Class, Content, Error, Exhausted, Failure, Gateway, Priority,
    Request, SECONDARY_WAIT, Scope,
};
use factory_testkit::timer::FakeTimer;
use http::StatusCode;
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The class of a mutation that these tests send through the gateway
/// themselves; nothing in M1 reads it (GH-15, GH-16).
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
