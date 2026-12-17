//! The reads of GH-14 against `wiremock` (19.4): no more of them in flight
//! at once than the bound, and the ETag cache, with a 304, a changed answer
//! and a transient failure on a conditional read. The cache is one in
//! memory here; the store's table `etags` holds it outside a test (18.1).

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::{Duration, SystemTime};

use factory_github::gateway::{
    Auth, Backoff, Cache, Cached, Class, Content, Gateway, Priority, READS_IN_FLIGHT, Request,
    Scope,
};
use factory_testkit::timer::FakeTimer;
use http::StatusCode;
use http::header::LINK;
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CLASS: Class = Scope::none(Priority::Transition).class(Content::None);

/// A cache in memory, with the keys that were stored.
#[derive(Default)]
struct Memory {
    rows: Mutex<HashMap<String, Cached>>,
    stored: Mutex<Vec<String>>,
}

impl Memory {
    fn row(&self, key: &str) -> Option<Cached> {
        self.rows.lock().unwrap().get(key).cloned()
    }

    fn stored(&self) -> Vec<String> {
        self.stored.lock().unwrap().clone()
    }
}

impl Cache for Memory {
    fn get(&self, key: &str) -> Option<Cached> {
        self.row(key)
    }

    fn put(&self, key: &str, cached: Cached, _now: SystemTime) {
        self.stored.lock().unwrap().push(key.to_owned());
        self.rows.lock().unwrap().insert(key.to_owned(), cached);
    }

    fn remove(&self, key: &str) {
        self.rows.lock().unwrap().remove(key);
    }
}

fn gateway(server: &MockServer, cache: &Arc<Memory>) -> (Gateway, Arc<FakeTimer>) {
    let timer = Arc::new(FakeTimer::new(0.5));
    let gateway = Gateway::new(&server.uri(), timer.clone(), Backoff::DEFAULT)
        .unwrap()
        .cached(cache.clone());
    (gateway, timer)
}

fn read(path: &str) -> Request {
    Request::get(path, Auth::Bearer("t".to_owned()))
}

fn answer(etag: &str, body: &serde_json::Value) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("etag", etag)
        .insert_header("link", "</x?page=2>; rel=\"next\"")
        .set_body_json(body)
}

/// GitHub's 304 carries no `Link` and no body (P-53).
fn not_modified(etag: &str) -> ResponseTemplate {
    ResponseTemplate::new(304).insert_header("etag", etag)
}

async fn if_none_match(server: &MockServer, etag: &str, response: ResponseTemplate) {
    Mock::given(path("/x"))
        .and(header("if-none-match", etag))
        .respond_with(response)
        .with_priority(2)
        .mount(server)
        .await;
}

async fn otherwise(server: &MockServer, response: ResponseTemplate) {
    Mock::given(path("/x"))
        .respond_with(response)
        .with_priority(5)
        .mount(server)
        .await;
}

/// What each request that the server received sent as `If-None-Match`.
async fn sent(server: &MockServer) -> Vec<Option<String>> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| {
            request
                .headers
                .get("if-none-match")
                .map(|value| value.to_str().unwrap().to_owned())
        })
        .collect()
}

/// GH-14: a `GET` whose answer carried an ETag is sent again with
/// `If-None-Match`, and a 304 gives the caller the answer that the cache
/// holds, with its `Link`, as a 200.
#[tokio::test]
async fn a_304_gives_the_answer_that_the_cache_holds() {
    let server = MockServer::start().await;
    if_none_match(&server, "\"e1\"", not_modified("\"e1\"")).await;
    otherwise(&server, answer("\"e1\"", &json!([1, 2]))).await;
    let cache = Arc::new(Memory::default());
    let (gateway, timer) = gateway(&server, &cache);

    let first = gateway.send(&read("/x")).await.unwrap();
    let second = gateway.send(&read("/x")).await.unwrap();

    assert_eq!(sent(&server).await, [None, Some("\"e1\"".to_owned())]);
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(second.body, first.body);
    assert_eq!(second.json::<Vec<u32>>().unwrap(), [1, 2]);
    assert_eq!(
        second.headers.get(LINK).unwrap(),
        "</x?page=2>; rel=\"next\""
    );
    assert!(!second.after_transient);
    assert!(timer.sleeps().is_empty());
}

/// GH-14: an answer that changed replaces the one that the cache held, and
/// the next read is sent with the new ETag.
#[tokio::test]
async fn a_changed_answer_replaces_the_cached_one() {
    let server = MockServer::start().await;
    if_none_match(&server, "\"e2\"", not_modified("\"e2\"")).await;
    if_none_match(&server, "\"e1\"", answer("\"e2\"", &json!(["new"]))).await;
    otherwise(&server, answer("\"e1\"", &json!(["old"]))).await;
    let cache = Arc::new(Memory::default());
    let (gateway, _) = gateway(&server, &cache);

    let bodies = [
        gateway.send(&read("/x")).await.unwrap(),
        gateway.send(&read("/x")).await.unwrap(),
        gateway.send(&read("/x")).await.unwrap(),
    ]
    .map(|response| response.json::<Vec<String>>().unwrap());

    assert_eq!(bodies, [["old"], ["new"], ["new"]]);
    assert_eq!(
        sent(&server).await,
        [None, Some("\"e1\"".to_owned()), Some("\"e2\"".to_owned())]
    );
    assert_eq!(cache.row("/x").unwrap().etag, "\"e2\"");
}

/// GH-14, 8.6: a conditional read that meets a transient failure is sent
/// again with its ETag, after the backoff it had before, and its 304 gives
/// the cached answer.
#[tokio::test]
async fn a_transient_failure_on_a_conditional_read_is_retried_with_its_etag() {
    let server = MockServer::start().await;
    Mock::given(path("/x"))
        .respond_with(ResponseTemplate::new(502))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    if_none_match(&server, "\"e1\"", not_modified("\"e1\"")).await;
    let cache = Arc::new(Memory::default());
    cache.put(
        "/x",
        Cached {
            etag: "\"e1\"".to_owned(),
            link: None,
            body: b"[7]".to_vec(),
        },
        SystemTime::UNIX_EPOCH,
    );
    let (gateway, timer) = gateway(&server, &cache);

    let response = gateway.send(&read("/x")).await.unwrap();

    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.json::<Vec<u32>>().unwrap(), [7]);
    assert!(response.after_transient);
    assert!(response.headers.get(LINK).is_none());
    assert_eq!(
        sent(&server).await,
        [Some("\"e1\"".to_owned()), Some("\"e1\"".to_owned())]
    );
    assert_eq!(timer.sleeps(), [Duration::from_millis(750)]);
}

/// 18.2: a read that is answered with neither a 304 nor a 200 that carries
/// an ETag removes its row, and the next read is sent without one.
#[tokio::test]
async fn an_answer_without_an_etag_removes_the_row() {
    for gone in [
        ResponseTemplate::new(404).set_body_json(json!({ "message": "Not Found" })),
        ResponseTemplate::new(200).set_body_json(json!([])),
    ] {
        let server = MockServer::start().await;
        if_none_match(&server, "\"e1\"", gone).await;
        otherwise(&server, ResponseTemplate::new(200).set_body_json(json!([]))).await;
        let cache = Arc::new(Memory::default());
        cache.put(
            "/x",
            Cached {
                etag: "\"e1\"".to_owned(),
                link: None,
                body: b"[]".to_vec(),
            },
            SystemTime::UNIX_EPOCH,
        );
        let (gateway, _) = gateway(&server, &cache);

        gateway.send(&read("/x")).await.unwrap();
        assert_eq!(cache.row("/x"), None);
        gateway.send(&read("/x")).await.unwrap();
        assert_eq!(sent(&server).await, [Some("\"e1\"".to_owned()), None]);
    }
}

/// GH-14: the cache holds the answers to the REST `GET`s that carry a
/// credential, by their path and query. A GraphQL query, a mutation and a
/// `GET` without a credential, such as the download of a job log, are
/// neither sent with an ETag nor stored.
#[tokio::test]
async fn only_a_get_with_a_credential_is_cached() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(answer("\"e\"", &json!({ "data": {} })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(answer("\"e\"", &json!({ "data": {} })))
        .mount(&server)
        .await;
    let cache = Arc::new(Memory::default());
    let (gateway, _) = gateway(&server, &cache);
    let bearer = || Auth::Bearer("t".to_owned());
    let requests = [
        Request::query("query { viewer { login } }", json!({}), bearer()),
        Request::post("/x", bearer(), json!({}), CLASS),
        Request::get("/x", Auth::None),
        Request::get("/y?page=2", bearer()),
    ];
    for _ in 0..2 {
        for request in &requests {
            gateway.send(request).await.unwrap();
        }
    }

    assert_eq!(cache.stored(), ["/y?page=2", "/y?page=2"]);
    let sent = sent(&server).await;
    assert_eq!(sent.iter().filter(|etag| etag.is_some()).count(), 1);
    assert_eq!(sent[7], Some("\"e\"".to_owned()));
}

/// A gateway that is given no cache sends no `If-None-Match`, as `sf
/// doctor`'s does.
#[tokio::test]
async fn a_gateway_without_a_cache_sends_every_read_whole() {
    let server = MockServer::start().await;
    otherwise(&server, answer("\"e1\"", &json!([]))).await;
    let gateway = Gateway::new(
        &server.uri(),
        Arc::new(FakeTimer::new(0.5)),
        Backoff::DEFAULT,
    )
    .unwrap();
    gateway.send(&read("/x")).await.unwrap();
    gateway.send(&read("/x")).await.unwrap();
    assert_eq!(sent(&server).await, [None, None]);
}

/// GH-14, GH-13: no more than [`READS_IN_FLIGHT`] reads are in flight at
/// once, a GraphQL query among them; a read that waits for its turn is sent
/// once one ends, and a mutation does not wait for one.
#[tokio::test]
async fn no_more_reads_are_in_flight_than_the_bound() {
    let server = MockServer::start().await;
    let slow = ResponseTemplate::new(200)
        .set_body_json(json!({ "data": {} }))
        .set_delay(Duration::from_millis(1_500));
    Mock::given(path("/slow"))
        .respond_with(slow.clone())
        .mount(&server)
        .await;
    Mock::given(path("/graphql"))
        .respond_with(slow)
        .mount(&server)
        .await;
    Mock::given(path("/write"))
        .respond_with(ResponseTemplate::new(201))
        .mount(&server)
        .await;
    let gateway = Gateway::new(
        &server.uri(),
        Arc::new(FakeTimer::new(0.5)),
        Backoff::DEFAULT,
    )
    .unwrap();
    let bearer = || Auth::Bearer("t".to_owned());
    let requests: Vec<Request> = (0..READS_IN_FLIGHT * 2)
        .map(|index| {
            if index % 3 == 0 {
                Request::query("query { viewer { login } }", json!({}), bearer())
            } else {
                Request::get("/slow", bearer())
            }
        })
        .collect();
    let reads = all(requests
        .iter()
        .map(|request| gateway.send(request))
        .collect());
    let beside = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let write = gateway
            .send(&Request::post("/write", bearer(), json!({}), CLASS))
            .await
            .unwrap();
        let received = server.received_requests().await.unwrap();
        let in_flight = received
            .iter()
            .filter(|request| request.url.path() != "/write")
            .count();
        (write.status, in_flight)
    };
    let (reads, (write, in_flight)) = tokio::join!(reads, beside);

    assert_eq!(write, StatusCode::CREATED);
    assert_eq!(in_flight, READS_IN_FLIGHT);
    for read in reads {
        assert_eq!(read.unwrap().status, StatusCode::OK);
    }
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        READS_IN_FLIGHT * 2 + 1
    );
    assert_eq!(READS_IN_FLIGHT, 8);
}

/// Awaits every future of `futures` side by side in this task, which
/// spawns none (19.3), and gives their outputs in their order.
async fn all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut futures: Vec<Pin<Box<F>>> = futures.into_iter().map(Box::pin).collect();
    let mut outputs: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|context| {
        let mut done = true;
        for (future, output) in futures.iter_mut().zip(&mut outputs) {
            if output.is_none() {
                match future.as_mut().poll(context) {
                    Poll::Ready(value) => *output = Some(value),
                    Poll::Pending => done = false,
                }
            }
        }
        if done { Poll::Ready(()) } else { Poll::Pending }
    })
    .await;
    outputs.into_iter().map(Option::unwrap).collect()
}
