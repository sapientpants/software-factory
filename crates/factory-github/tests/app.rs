//! App authentication against `fake-github` (GH-12, 19.4), with a made-up
//! key that a test generates, so that no key is in the repository.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use factory_core::literal_scan::Scan;
use factory_github::app::{self, App, Repository, TOKEN_MARGIN};
use factory_github::gateway::{API_VERSION, Auth, Backoff, Error, Failure, Gateway, Request};
use factory_github::key::{AppKey, KeyError};
use factory_github::permissions::TABLE;
use factory_testkit::app_key;
use factory_testkit::fake_github::{Credential, FakeGitHub, TOKEN_LIFETIME};
use factory_testkit::timer::FakeTimer;
use http::{Method, StatusCode};

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";

fn table() -> Vec<(&'static str, &'static str)> {
    TABLE
        .iter()
        .map(|(key, level)| (*key, level.as_str()))
        .collect()
}

struct World {
    fake: FakeGitHub,
    timer: Arc<FakeTimer>,
    app: App,
}

/// The fake with the App installed on the scratch repository and one more,
/// and the App as the adapter holds it.
fn world() -> World {
    let key = app_key::MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    fake.add_app(APP, "sf-scratch-app", &key, &table());
    fake.install(APP, &[SCRATCH, "sapientpants/other"], &table());
    let timer = Arc::new(FakeTimer::new(0.5));
    let gateway = Arc::new(Gateway::new(fake.url(), timer.clone(), Backoff::DEFAULT).unwrap());
    let app = App::new(
        APP,
        AppKey::from_pem(key.private_pem.as_bytes()).unwrap(),
        gateway,
        Scan::default(),
    );
    World { fake, timer, app }
}

fn scratch() -> Repository {
    Repository::parse(SCRATCH).unwrap()
}

#[tokio::test]
async fn the_app_signs_a_token_that_github_takes_as_the_apps() {
    let world = world();
    let info = world.app.info().await.unwrap();
    assert_eq!(info.id, APP);
    assert_eq!(info.slug, "sf-scratch-app");
    assert_eq!(info.permissions.len(), 7);
    let requests = world.fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].credential, Credential::Jwt(APP));
    assert_eq!(requests[0].api_version.as_deref(), Some(API_VERSION));
}

#[tokio::test]
async fn a_token_signed_by_another_key_is_refused_with_a_401_that_is_not_sent_again() {
    let world = world();
    let other = app_key::MadeUpKey::generate();
    let gateway = Arc::new(
        Gateway::new(
            world.fake.url(),
            Arc::new(FakeTimer::new(0.5)),
            Backoff::DEFAULT,
        )
        .unwrap(),
    );
    let app = App::new(
        APP,
        AppKey::from_pem(other.private_pem.as_bytes()).unwrap(),
        gateway,
        Scan::default(),
    );
    let error = app.info().await.unwrap_err();
    let Error::Status {
        status, message, ..
    } = &error
    else {
        panic!("{error:?}");
    };
    assert_eq!(*status, StatusCode::UNAUTHORIZED);
    assert_eq!(message, "A JSON web token could not be decoded");
    assert_eq!(error.failure(), Failure::Permanent);
    assert_eq!(world.fake.requests().len(), 1);
    assert_eq!(world.fake.requests()[0].credential, Credential::Invalid);
}

#[tokio::test]
async fn an_installation_token_is_restricted_to_the_one_repository() {
    let world = world();
    let token = world.app.token(&scratch()).await.unwrap();
    assert_eq!(token.permissions.len(), 7);
    let issued = world.fake.issued();
    assert_eq!(issued.len(), 1);
    assert_eq!(issued[0].repositories, [SCRATCH]);
    // 13.5: the token itself, for the credential helper of `git push`.
    assert_eq!(token.secret(), issued[0].token);

    let post = world
        .fake
        .requests()
        .into_iter()
        .find(|request| request.method == Method::POST)
        .unwrap();
    assert_eq!(
        post.path,
        format!(
            "/app/installations/{}/access_tokens",
            issued[0].installation
        )
    );
    assert_eq!(post.credential, Credential::Jwt(APP));
    assert_eq!(
        post.body,
        Some(serde_json::json!({ "repositories": ["sf-scratch"] }))
    );

    // The token reads the one repository it was restricted to.
    let gateway = Gateway::new(
        world.fake.url(),
        Arc::new(FakeTimer::new(0.5)),
        Backoff::DEFAULT,
    )
    .unwrap();
    let listed: serde_json::Value = gateway
        .send(&Request::get("/installation/repositories", token.auth()))
        .await
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(listed["total_count"], 1);
    assert_eq!(listed["repositories"][0]["full_name"], SCRATCH);
}

#[tokio::test]
async fn a_token_is_cached_until_shortly_before_it_expires() {
    let world = world();
    let first = world.app.token(&scratch()).await.unwrap();
    let again = world.app.token(&scratch()).await.unwrap();
    assert_eq!(first.auth(), again.auth());
    assert_eq!(world.fake.issued().len(), 1);

    // A minute before the margin: still the cached token.
    let before_margin = TOKEN_LIFETIME - TOKEN_MARGIN - Duration::from_secs(60);
    world.timer.advance(before_margin);
    world.fake.advance(before_margin);
    world.app.token(&scratch()).await.unwrap();
    assert_eq!(world.fake.issued().len(), 1);

    // Within the margin: a new one.
    world.timer.advance(Duration::from_secs(120));
    world.fake.advance(Duration::from_secs(120));
    let renewed = world.app.token(&scratch()).await.unwrap();
    assert_eq!(world.fake.issued().len(), 2);
    assert_ne!(renewed.auth(), first.auth());
}

#[tokio::test]
async fn a_token_is_minted_again_at_the_margin_and_not_a_moment_before() {
    use factory_github::timer::Timer as _;
    let world = world();
    let first = world.app.token(&scratch()).await.unwrap();
    // To a second before the margin: the cached token.
    let to_margin = first.expires_at.duration_since(world.timer.wall()).unwrap() - TOKEN_MARGIN;
    let before = to_margin - Duration::from_secs(1);
    world.timer.advance(before);
    world.fake.advance(before);
    assert_eq!(
        world.app.token(&scratch()).await.unwrap().auth(),
        first.auth()
    );
    // At the margin: a new one.
    world.timer.advance(Duration::from_secs(1));
    world.fake.advance(Duration::from_secs(1));
    assert_ne!(
        world.app.token(&scratch()).await.unwrap().auth(),
        first.auth()
    );
    assert_eq!(world.fake.issued().len(), 2);
}

#[tokio::test]
async fn neither_the_app_nor_a_token_prints_a_secret() {
    let world = world();
    assert_eq!(world.app.id(), APP);
    assert_eq!(
        format!("{:?}", world.app),
        format!("App {{ id: {APP}, .. }}")
    );
    let token = world.app.token(&scratch()).await.unwrap();
    let shown = format!("{token:?}");
    assert!(shown.contains("value: \"<secret>\""), "{shown}");
    let issued = &world.fake.issued()[0].token;
    assert!(!shown.contains(issued.as_str()), "{shown}");
}

#[tokio::test]
async fn each_repository_has_a_token_of_its_own() {
    let world = world();
    let other = Repository::parse("sapientpants/other").unwrap();
    let a = world.app.token(&scratch()).await.unwrap();
    let b = world.app.token(&other).await.unwrap();
    assert_ne!(a.auth(), b.auth());
    let issued = world.fake.issued();
    assert_eq!(issued[0].repositories, [SCRATCH]);
    assert_eq!(issued[1].repositories, ["sapientpants/other"]);
}

#[tokio::test]
async fn a_repository_that_the_app_is_not_installed_on_has_no_installation_and_no_token() {
    let world = world();
    let factory = Repository::parse("sapientpants/software-factory").unwrap();
    assert_eq!(world.app.installation(&factory).await.unwrap(), None);
    let error = world.app.token(&factory).await.unwrap_err();
    assert!(
        matches!(
            error,
            Error::Status {
                status: StatusCode::NOT_FOUND,
                ..
            }
        ),
        "{error:?}"
    );
    assert!(world.fake.issued().is_empty());
}

#[tokio::test]
async fn the_installation_grants_its_permissions() {
    let world = world();
    let installation = world.app.installation(&scratch()).await.unwrap().unwrap();
    assert_eq!(installation.permissions.get("contents").unwrap(), "write");
}

#[tokio::test]
async fn an_installation_token_is_no_token_of_the_app() {
    let world = world();
    let token = world.app.token(&scratch()).await.unwrap();
    let gateway = Gateway::new(
        world.fake.url(),
        Arc::new(FakeTimer::new(0.5)),
        Backoff::DEFAULT,
    )
    .unwrap();
    let response = gateway
        .send(&Request::get("/app", token.auth()))
        .await
        .unwrap();
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    let none = gateway
        .send(&Request::get("/app", Auth::None))
        .await
        .unwrap();
    assert_eq!(none.status, StatusCode::UNAUTHORIZED);
}

#[test]
fn a_file_that_holds_no_key_is_refused_and_a_key_prints_nothing_of_itself() {
    assert_eq!(
        AppKey::from_pem(b"not a key").unwrap_err(),
        KeyError::NoBlock
    );
    assert_eq!(
        AppKey::from_pem(b"-----BEGIN RSA PRIVATE KEY-----\n!!!\n-----END RSA PRIVATE KEY-----\n")
            .unwrap_err(),
        KeyError::Base64
    );
    assert!(matches!(
        AppKey::from_pem(b"-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----\n"),
        Err(KeyError::Rejected(_))
    ));
    let key = app_key::MadeUpKey::generate();
    let read = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    assert_eq!(format!("{read:?}"), "AppKey(<private>)");
}

#[test]
fn the_token_of_the_app_names_it_and_is_valid_for_five_minutes() {
    use base64::Engine as _;
    let world_key = app_key::MadeUpKey::generate();
    let key = AppKey::from_pem(world_key.private_pem.as_bytes()).unwrap();
    let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let jwt = key.jwt(APP, now).unwrap();
    let claims = jwt.split('.').nth(1).unwrap();
    let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(claims)
        .unwrap();
    let claims: serde_json::Value = serde_json::from_slice(&claims).unwrap();
    assert_eq!(
        claims,
        serde_json::json!({ "iat": 1_799_999_940_u64, "exp": 1_800_000_300_u64, "iss": "5926866" })
    );
}

#[test]
fn a_repository_is_owner_and_name() {
    let repository = Repository::parse(SCRATCH).unwrap();
    assert_eq!(repository.owner(), "sapientpants");
    assert_eq!(repository.name(), "sf-scratch");
    assert_eq!(repository.to_string(), SCRATCH);
    for bad in ["", "a", "a/", "/b", "a/b/c", "a/..", "a/b c", "a/b?x"] {
        assert_eq!(Repository::parse(bad), None, "{bad:?}");
    }
}

#[test]
fn a_timestamp_reads_as_github_writes_it() {
    assert_eq!(
        app::timestamp("2026-11-25T22:16:05Z"),
        Some(UNIX_EPOCH + Duration::from_secs(1_795_644_965))
    );
    assert_eq!(app::timestamp("1970-01-01T00:00:00Z"), Some(UNIX_EPOCH));
    // The last second of each field, and a leap second.
    assert_eq!(
        app::timestamp("1999-12-31T23:59:59Z"),
        Some(UNIX_EPOCH + Duration::from_secs(946_684_799))
    );
    assert_eq!(
        app::timestamp("2016-12-31T23:59:60Z"),
        Some(UNIX_EPOCH + Duration::from_secs(1_483_228_800))
    );
    assert_eq!(
        app::timestamp("2024-02-29T00:00:00Z"),
        Some(UNIX_EPOCH + Duration::from_secs(1_709_164_800))
    );
    for bad in [
        "2026-11-25 22:16:05Z",
        "2026-11-25T22:16:05",
        "2026x11-25T22:16:05Z",
        "2026-11x25T22:16:05Z",
        "2026-11-25T22x16:05Z",
        "2026-11-25T22:16x05Z",
        "2026-13-25T22:16:05Z",
        "2026-11-32T22:16:05Z",
        "2026-11-25T24:16:05Z",
        "2026-11-25T22:60:05Z",
        "2026-11-25T22:16:61Z",
        "+026-11-25T22:16:05Z",
    ] {
        assert_eq!(app::timestamp(bad), None, "{bad:?}");
    }
}

/// 8.6: the App reports the calls that a Transient failure ended after the
/// gateway's last attempt, which the daemon backs off from, and none that
/// succeeded.
#[tokio::test]
async fn the_app_counts_the_calls_that_a_transient_failure_ended() {
    let world = world();
    world.app.info().await.unwrap();
    assert_eq!(world.app.exhausted().count, 0);
    world.fake.refuse_next(
        6,
        &factory_testkit::fake_github::Refusal::new(502, &[], "Bad Gateway"),
    );
    world.app.info().await.unwrap_err();
    assert_eq!(world.app.exhausted().count, 1);
    assert_eq!(world.app.exhausted().until, None);
}
