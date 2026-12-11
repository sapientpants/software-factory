//! `fake-github` against what it says it answers (19.4): each call with
//! each credential, the checks of a JSON Web Token at their limits, the
//! restriction and the expiry of a token, the refusals that a test asks
//! for, and the times it writes. The adapter's own tests use the fake; these
//! hold the fake to its table, so that a wrong fake fails here first.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use factory_github::gateway::{
    API_VERSION, Auth, Backoff, Class, Content, Gateway, Priority, Request, Response, Scope,
};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Credential, FakeGitHub, Refusal, TOKEN_LIFETIME, iso};
use factory_testkit::timer::FakeTimer;
use http::{Method, StatusCode};
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde_json::{Value, json};

/// The class of a mutation that these tests send through the gateway
/// themselves; nothing in M1 reads it (GH-15, GH-16).
const CLASS: Class = Scope::none(Priority::Transition).class(Content::None);

const A: u64 = 1;
const B: u64 = 2;
const SCRATCH: &str = "sapientpants/sf-scratch";
const OTHER: &str = "sapientpants/other";

/// The fake with two Apps, A installed on two repositories and B on none.
struct World {
    fake: FakeGitHub,
    a: MadeUpKey,
    b: MadeUpKey,
    gateway: Gateway,
}

fn world() -> World {
    let (a, b) = (MadeUpKey::generate(), MadeUpKey::generate());
    let fake = FakeGitHub::start().unwrap();
    fake.add_app(A, "app-a", &a, &[("issues", "write"), ("metadata", "read")]);
    fake.add_app(B, "app-b", &b, &[("checks", "write")]);
    let backoff = Backoff {
        attempts: 1,
        ..Backoff::DEFAULT
    };
    let gateway = Gateway::new(fake.url(), Arc::new(FakeTimer::new(0.0)), backoff).unwrap();
    World {
        fake,
        a,
        b,
        gateway,
    }
}

impl World {
    fn now(&self) -> u64 {
        self.fake
            .now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    /// A JSON Web Token of `app`, made now, signed by `key`.
    fn jwt(&self, app: u64, key: &MadeUpKey) -> Auth {
        let now = self.now();
        let claims = json!({ "iat": now - 60, "exp": now + 300, "iss": app.to_string() });
        sign(key, &json!({ "alg": "RS256", "typ": "JWT" }), &claims)
    }

    async fn send(&self, request: Request) -> Response {
        // A fake that does not answer fails the test, and does not hang it.
        tokio::time::timeout(Duration::from_secs(5), self.gateway.send(&request))
            .await
            .unwrap()
            .unwrap()
    }

    async fn get(&self, path: &str, auth: Auth) -> Response {
        self.send(Request::get(path, auth)).await
    }

    async fn mint(&self, installation: u64, body: Value) -> Response {
        let path = format!("/app/installations/{installation}/access_tokens");
        self.send(Request::post(path, self.jwt(A, &self.a), body, CLASS))
            .await
    }
}

/// A token of `header` and `claims`, signed by `key` with `RS256`.
fn sign(key: &MadeUpKey, header: &Value, claims: &Value) -> Auth {
    let body: String = key
        .private_pem
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect();
    let pair = RsaKeyPair::from_der(&STANDARD.decode(body).unwrap()).unwrap();
    let signed = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let mut signature = vec![0; pair.public().modulus_len()];
    pair.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        signed.as_bytes(),
        &mut signature,
    )
    .unwrap();
    Auth::Bearer(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

fn body(response: &Response) -> Value {
    serde_json::from_slice(&response.body).unwrap()
}

fn token(response: &Response) -> Auth {
    Auth::Bearer(body(response)["token"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn each_app_reads_itself_with_a_token_that_its_key_signs() {
    let world = world();
    world.fake.install(A, &[SCRATCH], &[("issues", "write")]);

    let a = world.get("/app", world.jwt(A, &world.a)).await;
    assert_eq!(a.status, StatusCode::OK);
    assert_eq!(
        body(&a),
        json!({
            "id": A, "slug": "app-a", "name": "app-a",
            "permissions": { "issues": "write", "metadata": "read" },
            "events": [], "installations_count": 1,
        })
    );
    assert_eq!(
        a.headers.get("x-github-api-version-selected").unwrap(),
        API_VERSION
    );

    let b = world.get("/app", world.jwt(B, &world.b)).await;
    assert_eq!(body(&b)["slug"], "app-b");
    assert_eq!(body(&b)["permissions"], json!({ "checks": "write" }));
    assert_eq!(body(&b)["installations_count"], 0);
}

#[tokio::test]
async fn a_token_is_refused_at_each_limit_that_github_sets() {
    let world = world();
    let now = world.now();
    let rs256 = json!({ "alg": "RS256", "typ": "JWT" });
    let claims = |iat: u64, exp: u64, iss: Value| json!({ "iat": iat, "exp": exp, "iss": iss });
    let cases = [
        (
            "the issuer as a number",
            rs256.clone(),
            claims(now - 60, now + 300, json!(A)),
            &world.a,
            true,
        ),
        (
            "valid for ten minutes",
            rs256.clone(),
            claims(now - 60, now + 540, json!("1")),
            &world.a,
            true,
        ),
        (
            "for a second more",
            rs256.clone(),
            claims(now - 60, now + 541, json!("1")),
            &world.a,
            false,
        ),
        (
            "expiring a second from now",
            rs256.clone(),
            claims(now - 60, now + 1, json!("1")),
            &world.a,
            true,
        ),
        (
            "expiring now",
            rs256.clone(),
            claims(now - 60, now, json!("1")),
            &world.a,
            false,
        ),
        (
            "expired",
            rs256.clone(),
            claims(now - 120, now - 10, json!("1")),
            &world.a,
            false,
        ),
        (
            "issued a minute ahead",
            rs256.clone(),
            claims(now + 60, now + 300, json!("1")),
            &world.a,
            true,
        ),
        (
            "issued further ahead",
            rs256.clone(),
            claims(now + 61, now + 300, json!("1")),
            &world.a,
            false,
        ),
        (
            "of an App the fake does not know",
            rs256.clone(),
            claims(now - 60, now + 300, json!("3")),
            &world.a,
            false,
        ),
        (
            "signed by another App's key",
            rs256.clone(),
            claims(now - 60, now + 300, json!("1")),
            &world.b,
            false,
        ),
        (
            "with another algorithm",
            json!({ "alg": "HS256" }),
            claims(now - 60, now + 300, json!("1")),
            &world.a,
            false,
        ),
    ];
    for (case, header, claims, key, valid) in cases {
        let response = world.get("/app", sign(key, &header, &claims)).await;
        if valid {
            assert_eq!(response.status, StatusCode::OK, "{case}");
            assert_eq!(body(&response)["id"], A, "{case}");
        } else {
            assert_eq!(response.status, StatusCode::UNAUTHORIZED, "{case}");
            assert_eq!(
                body(&response)["message"],
                "A JSON web token could not be decoded",
                "{case}"
            );
        }
    }
    let Auth::Bearer(good) = world.jwt(A, &world.a) else {
        unreachable!()
    };
    for bad in [format!("{good}.x"), "x.y".to_owned(), "garbage".to_owned()] {
        let response = world.get("/app", Auth::Bearer(bad)).await;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    }
    let response = world.get("/app", Auth::None).await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_installation_is_found_for_its_app_and_repository_alone() {
    let world = world();
    let id = world
        .fake
        .install(A, &[SCRATCH, OTHER], &[("contents", "write")]);
    assert_eq!(id, 1_000_001);

    let found = world
        .get(
            "/repos/SapientPants/SF-Scratch/installation",
            world.jwt(A, &world.a),
        )
        .await;
    assert_eq!(found.status, StatusCode::OK);
    assert_eq!(
        body(&found),
        json!({
            "id": id, "app_id": A, "app_slug": "app-a",
            "account": { "login": "sapientpants" },
            "repository_selection": "selected",
            "access_tokens_url": format!("/app/installations/{id}/access_tokens"),
            "permissions": { "contents": "write" },
            "events": [], "suspended_at": null,
        })
    );

    for (path, auth) in [
        (
            "/repos/sapientpants/sf-scratch/installation",
            world.jwt(B, &world.b),
        ),
        (
            "/repos/sapientpants/software-factory/installation",
            world.jwt(A, &world.a),
        ),
    ] {
        let response = world.get(path, auth).await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(
            body(&response),
            json!({
                "message": "Not Found",
                "documentation_url": "https://docs.github.com/rest",
                "status": "404",
            })
        );
    }
    let unsigned = world
        .get("/repos/sapientpants/sf-scratch/installation", Auth::None)
        .await;
    assert_eq!(unsigned.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_token_is_restricted_to_the_repositories_it_names() {
    let world = world();
    let id = world
        .fake
        .install(A, &[SCRATCH, OTHER], &[("issues", "write")]);

    let minted = world
        .mint(id, json!({ "repositories": ["sf-scratch"] }))
        .await;
    assert_eq!(minted.status, StatusCode::CREATED);
    let now = world.fake.now();
    assert_eq!(
        body(&minted),
        json!({
            "token": format!("ghs_{:036}", 1_000_004),
            "expires_at": iso(now + TOKEN_LIFETIME),
            "permissions": { "issues": "write" },
            "repository_selection": "selected",
            "repositories": [{ "id": 1_000_002, "full_name": SCRATCH, "private": false }],
        })
    );
    let issued = world.fake.issued();
    assert_eq!(issued.len(), 1);
    assert_eq!(issued[0].installation, id);
    assert_eq!(issued[0].repositories, [SCRATCH]);
    assert_eq!(issued[0].expires_at, now + TOKEN_LIFETIME);

    let listed = world
        .get("/installation/repositories", token(&minted))
        .await;
    assert_eq!(
        body(&listed),
        json!({
            "total_count": 1,
            "repository_selection": "selected",
            "repositories": [{ "full_name": SCRATCH, "private": false }],
        })
    );

    // Another token, for the other repository, lists that one alone.
    let other = world.mint(id, json!({ "repositories": ["other"] })).await;
    assert_ne!(token(&other), token(&minted));
    let listed = world.get("/installation/repositories", token(&other)).await;
    assert_eq!(body(&listed)["repositories"][0]["full_name"], OTHER);

    // Without `repositories`, every repository of the installation.
    let all = world.mint(id, json!({})).await;
    assert_eq!(body(&all)["repositories"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_token_is_refused_for_what_the_installation_does_not_hold() {
    let world = world();
    let id = world.fake.install(A, &[SCRATCH], &[]);
    let missing = world
        .mint(id, json!({ "repositories": ["software-factory"] }))
        .await;
    assert_eq!(missing.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body(&missing)["message"],
        "There is at least one repository that does not exist or is not accessible to the parent installation."
    );
    let unknown = world.mint(id + 100, json!({})).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let path = format!("/app/installations/{id}/access_tokens");
    let of_another_app = world
        .send(Request::post(
            path.clone(),
            world.jwt(B, &world.b),
            json!({}),
            CLASS,
        ))
        .await;
    assert_eq!(of_another_app.status, StatusCode::NOT_FOUND);
    let unsigned = world
        .send(Request::post(path, Auth::None, json!({}), CLASS))
        .await;
    assert_eq!(unsigned.status, StatusCode::UNAUTHORIZED);
    assert!(world.fake.issued().is_empty());
}

#[tokio::test]
async fn a_token_ends_when_it_expires_and_is_no_token_of_the_app() {
    let world = world();
    let id = world.fake.install(A, &[SCRATCH], &[]);
    let minted = world.mint(id, json!({})).await;

    let app = world.get("/app", token(&minted)).await;
    assert_eq!(app.status, StatusCode::UNAUTHORIZED);
    let jwt = world
        .get("/installation/repositories", world.jwt(A, &world.a))
        .await;
    assert_eq!(jwt.status, StatusCode::UNAUTHORIZED);
    let unknown = world
        .get(
            "/installation/repositories",
            Auth::Bearer(format!("ghs_{:036}", 7)),
        )
        .await;
    assert_eq!(unknown.status, StatusCode::UNAUTHORIZED);
    assert_eq!(body(&unknown)["message"], "Bad credentials");

    world.fake.advance(TOKEN_LIFETIME - Duration::from_secs(1));
    let last_second = world
        .get("/installation/repositories", token(&minted))
        .await;
    assert_eq!(last_second.status, StatusCode::OK);
    world.fake.advance(Duration::from_secs(1));
    let expired = world
        .get("/installation/repositories", token(&minted))
        .await;
    assert_eq!(expired.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_call_the_fake_does_not_know_is_not_found() {
    let world = world();
    for request in [
        Request::get(
            "/repos/sapientpants/sf-scratch/hooks",
            world.jwt(A, &world.a),
        ),
        Request::post("/app", world.jwt(A, &world.a), json!({}), CLASS),
    ] {
        let response = world.send(request).await;
        assert_eq!(response.status, StatusCode::NOT_FOUND);
        assert_eq!(body(&response)["message"], "Not Found");
    }
}

#[tokio::test]
async fn every_request_is_recorded_with_the_kind_of_its_credential() {
    let world = world();
    let id = world.fake.install(A, &[SCRATCH], &[]);
    let minted = world
        .mint(id, json!({ "repositories": ["sf-scratch"] }))
        .await;
    world
        .get("/installation/repositories", token(&minted))
        .await;
    world.get("/app", Auth::None).await;
    world
        .get("/app", Auth::Bearer("not a token".to_owned()))
        .await;

    let requests = world.fake.requests();
    let seen: Vec<_> = requests
        .iter()
        .map(|request| {
            (
                request.method.clone(),
                request.path.as_str(),
                request.credential.clone(),
            )
        })
        .collect();
    let path = format!("/app/installations/{id}/access_tokens");
    assert_eq!(
        seen,
        [
            (Method::POST, path.as_str(), Credential::Jwt(A)),
            (Method::GET, "/installation/repositories", Credential::Token),
            (Method::GET, "/app", Credential::None),
            (Method::GET, "/app", Credential::Invalid),
        ]
    );
    assert!(
        requests
            .iter()
            .all(|request| request.api_version.as_deref() == Some(API_VERSION))
    );
    assert_eq!(
        requests[0].body,
        Some(json!({ "repositories": ["sf-scratch"] }))
    );
    assert_eq!(requests[1].body, None);
}

#[tokio::test]
async fn a_refusal_answers_the_next_requests_and_then_the_fake_answers_again() {
    let world = world();
    world
        .fake
        .refuse_next(2, &Refusal::new(418, &[("x-refused", "7")], "Refused"));
    for _ in 0..2 {
        let refused = world.get("/app", world.jwt(A, &world.a)).await;
        assert_eq!(refused.status, StatusCode::IM_A_TEAPOT);
        assert_eq!(refused.headers.get("x-refused").unwrap(), "7");
        assert_eq!(body(&refused)["message"], "Refused");
    }
    let answered = world.get("/app", world.jwt(A, &world.a)).await;
    assert_eq!(answered.status, StatusCode::OK);
    assert_eq!(world.fake.requests().len(), 3);
}

#[test]
fn a_dropped_fake_serves_nothing() {
    let fake = FakeGitHub::start().unwrap();
    let address = fake.url().trim_start_matches("http://").to_owned();
    assert!(std::net::TcpStream::connect(&address).is_ok());
    drop(fake);
    assert!(std::net::TcpStream::connect(&address).is_err());
}

#[test]
fn the_clock_starts_at_a_whole_second_and_moves_only_when_moved() {
    let fake = FakeGitHub::start().unwrap();
    let start = fake.now();
    assert_eq!(start.duration_since(UNIX_EPOCH).unwrap().subsec_nanos(), 0);
    let system = SystemTime::now();
    assert!(start <= system && system.duration_since(start).unwrap() < Duration::from_secs(5));
    fake.advance(Duration::from_secs(90));
    assert_eq!(fake.now(), start + Duration::from_secs(90));
}

#[test]
fn a_time_is_written_as_github_writes_it() {
    let at = |seconds: u64| iso(UNIX_EPOCH + Duration::from_secs(seconds));
    for (seconds, text) in [
        (0, "1970-01-01T00:00:00Z"),
        (94_694_399, "1972-12-31T23:59:59Z"),
        (946_684_799, "1999-12-31T23:59:59Z"),
        (946_684_800, "2000-01-01T00:00:00Z"),
        (951_825_600, "2000-02-29T12:00:00Z"),
        (1_709_251_200, "2024-03-01T00:00:00Z"),
        (1_736_928_550, "2025-01-15T08:09:10Z"),
        (1_740_787_199, "2025-02-28T23:59:59Z"),
        (1_795_644_965, "2026-11-25T22:16:05Z"),
        (4_107_542_400, "2100-03-01T00:00:00Z"),
    ] {
        assert_eq!(at(seconds), text, "{seconds}");
    }
    // What the fake writes, the adapter reads back to the second.
    for step in 0..2_000_u64 {
        let seconds = step * 2_000_003;
        assert_eq!(
            factory_github::app::timestamp(&at(seconds)),
            Some(UNIX_EPOCH + Duration::from_secs(seconds)),
            "{seconds}"
        );
    }
}

#[test]
fn the_fake_prints_where_it_serves() {
    let fake = FakeGitHub::start().unwrap();
    let shown = format!("{fake:?}");
    assert!(
        shown.starts_with(&format!("FakeGitHub {{ url: {:?}", fake.url())),
        "{shown}"
    );
}
