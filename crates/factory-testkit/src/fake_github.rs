//! `fake-github`: a stateful HTTP fake of the REST calls that the gateway
//! makes, hosted by the test process (19.4, D-46).
//!
//! It starts here with the calls of App authentication (GH-12) and of the
//! App check of `sf doctor` (CLI-1), and each later call joins it in the
//! change that adds the call to the adapter. Where a probe saw GitHub answer
//! a call, the fake answers as GitHub did: `docs/research/17-scratch-app.md`
//! and probe P-5 of `docs/research/probes.md`, as the scratch App.
//!
//! | Call | Credential | Answer |
//! |---|---|---|
//! | `GET /app` | the App's JSON Web Token | the App, with its permissions; any other credential gets `401 A JSON web token could not be decoded`, as an installation token did in P-5 |
//! | `GET /repos/{o}/{r}/installation` | the App's token | the installation, or `404 Not Found` where the App is not installed on the repository, as in `17-scratch-app` |
//! | `POST /app/installations/{id}/access_tokens` | the App's token | `201` with a token valid for one hour, its permissions and the repositories that `repositories` named, as in P-5 |
//! | `GET /installation/repositories` | an installation token | the repositories that the token was restricted to, as in P-5 |
//!
//! The fake verifies the signature of a JSON Web Token with the public key
//! of the App it names, and that it is no longer valid than the ten
//! minutes GitHub accepts. Every response names the API version that the
//! request named, in `X-GitHub-Api-Version-Selected`, as GitHub did in P-5.
//! Every request is recorded, credentials as their kind alone.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinSet;

use crate::app_key::MadeUpKey;

/// How long an installation token is valid, as in P-5.
pub const TOKEN_LIFETIME: Duration = Duration::from_secs(3600);

/// The longest a JSON Web Token may be valid, as GitHub documents it.
pub const JWT_LIMIT: Duration = Duration::from_secs(600);

/// The version that GitHub selects where a request names none.
const DEFAULT_VERSION: &str = "2022-11-28";

/// The credential that a recorded request carried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Credential {
    /// None.
    None,
    /// A valid JSON Web Token of the App with this id.
    Jwt(u64),
    /// An installation token that the fake issued.
    Token,
    /// Something else.
    Invalid,
}

/// One request that the fake received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    /// The method.
    pub method: Method,
    /// The path and query.
    pub path: String,
    /// The value of `X-GitHub-Api-Version`, where there was one.
    pub api_version: Option<String>,
    /// The kind of the credential.
    pub credential: Credential,
    /// The body, where it was JSON.
    pub body: Option<Value>,
}

/// An installation token that the fake issued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issued {
    /// The token.
    pub token: String,
    /// The installation it is of.
    pub installation: u64,
    /// The repositories it is restricted to, as `owner/repo`.
    pub repositories: Vec<String>,
    /// When it expires.
    pub expires_at: SystemTime,
}

struct App {
    id: u64,
    slug: String,
    public_der: Vec<u8>,
    permissions: BTreeMap<String, String>,
}

struct Installation {
    id: u64,
    app: u64,
    account: String,
    /// The repositories, as `owner/repo`, each with its id.
    repositories: Vec<(String, u64)>,
    permissions: BTreeMap<String, String>,
}

struct State {
    apps: Vec<App>,
    installations: Vec<Installation>,
    issued: Vec<Issued>,
    requests: Vec<Recorded>,
    next_id: u64,
    /// The fake's clock: the second at which it started, moved on only by
    /// [`FakeGitHub::advance`].
    now: SystemTime,
    /// Answers that the next requests get in place of their own, in order.
    refusals: std::collections::VecDeque<Refusal>,
}

/// An answer that a request gets in place of its own: a status, its
/// headers and GitHub's `message`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The status.
    pub status: u16,
    /// The headers, such as `retry-after`.
    pub headers: Vec<(String, String)>,
    /// The `message` of the body.
    pub message: String,
}

impl Refusal {
    /// A refusal with `status`, `headers` and `message`.
    #[must_use]
    pub fn new(status: u16, headers: &[(&str, &str)], message: &str) -> Self {
        Self {
            status,
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            message: message.to_owned(),
        }
    }
}

impl Default for State {
    fn default() -> Self {
        Self {
            apps: Vec::new(),
            installations: Vec::new(),
            issued: Vec::new(),
            requests: Vec::new(),
            next_id: 0,
            now: UNIX_EPOCH,
            refusals: std::collections::VecDeque::new(),
        }
    }
}

impl State {
    fn now(&self) -> SystemTime {
        self.now
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        1_000_000 + self.next_id
    }
}

/// The fake, serving on a port of the loopback interface until dropped.
pub struct FakeGitHub {
    url: String,
    state: Arc<Mutex<State>>,
    stop: watch::Sender<bool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for FakeGitHub {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FakeGitHub")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl FakeGitHub {
    /// Starts the fake on a thread of its own, with a runtime of its own, so
    /// that it outlives whatever the test kills.
    ///
    /// # Errors
    ///
    /// Where no port can be bound or no runtime built.
    pub fn start() -> std::io::Result<Self> {
        let listener = std::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}", listener.local_addr()?);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let state = Arc::new(Mutex::new(State {
            now: UNIX_EPOCH + Duration::from_secs(started),
            ..State::default()
        }));
        let (stop, stopped) = watch::channel(false);
        let served = Arc::clone(&state);
        let thread = std::thread::Builder::new()
            .name("fake-github".to_owned())
            .spawn(move || runtime.block_on(serve(listener, served, stopped)))?;
        Ok(Self {
            url,
            state,
            stop,
            thread: Some(thread),
        })
    }

    /// The base URI of the fake's REST API.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Adds an App with `id` and `slug`, whose key is `key` and which asks
    /// for `permissions`.
    pub fn add_app(&self, id: u64, slug: &str, key: &MadeUpKey, permissions: &[(&str, &str)]) {
        lock(&self.state).apps.push(App {
            id,
            slug: slug.to_owned(),
            public_der: key.public_der.clone(),
            permissions: map(permissions),
        });
    }

    /// Installs the App `app` on the repositories `repositories`, each
    /// `owner/repo` of one account, granting `permissions`, and gives the
    /// installation id.
    pub fn install(&self, app: u64, repositories: &[&str], permissions: &[(&str, &str)]) -> u64 {
        let mut state = lock(&self.state);
        let id = state.id();
        let repositories = repositories
            .iter()
            .map(|name| ((*name).to_owned(), state.id()))
            .collect::<Vec<_>>();
        let account = repositories
            .first()
            .and_then(|(name, _)| name.split_once('/'))
            .map(|(owner, _)| owner.to_owned())
            .unwrap_or_default();
        state.installations.push(Installation {
            id,
            app,
            account,
            repositories,
            permissions: map(permissions),
        });
        id
    }

    /// Gives each of the next `times` requests `refusal` in place of its own
    /// answer, after it was recorded: a 5xx or a rate limit, for a test of
    /// what the adapter does with one.
    pub fn refuse_next(&self, times: usize, refusal: &Refusal) {
        let mut state = lock(&self.state);
        state
            .refusals
            .extend(std::iter::repeat_n(refusal.clone(), times));
    }

    /// The fake's clock: the whole second at which it started, moved on
    /// only by [`FakeGitHub::advance`], so that a test reaches a limit to
    /// the second.
    #[must_use]
    pub fn now(&self) -> SystemTime {
        lock(&self.state).now
    }

    /// Moves the fake's clock on by `duration`, as a test moves the
    /// adapter's, so that a token made at the adapter's time is valid here.
    pub fn advance(&self, duration: Duration) {
        lock(&self.state).now += duration;
    }

    /// Every request received, in order.
    #[must_use]
    pub fn requests(&self) -> Vec<Recorded> {
        lock(&self.state).requests.clone()
    }

    /// Every installation token issued, in order.
    #[must_use]
    pub fn issued(&self) -> Vec<Issued> {
        lock(&self.state).issued.clone()
    }
}

impl Drop for FakeGitHub {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

async fn serve(
    listener: std::net::TcpListener,
    state: Arc<Mutex<State>>,
    mut stopped: watch::Receiver<bool>,
) {
    let Ok(listener) = TcpListener::from_std(listener) else {
        return;
    };
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            _ = stopped.changed() => break,
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { continue };
                let state = Arc::clone(&state);
                connections.spawn(async move {
                    let service = service_fn(move |request| {
                        let state = Arc::clone(&state);
                        async move { Ok::<_, Infallible>(answer(request, &state).await) }
                    });
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
            Some(_) = connections.join_next() => {}
        }
    }
    connections.shutdown().await;
}

type Answer = Response<Full<Bytes>>;

async fn answer(request: Request<Incoming>, state: &Mutex<State>) -> Answer {
    let (parts, body) = request.into_parts();
    let body = body
        .collect()
        .await
        .map(|body| body.to_bytes())
        .unwrap_or_default();
    let body: Option<Value> = serde_json::from_slice(&body).ok();
    let path = parts
        .uri
        .path_and_query()
        .map_or_else(|| parts.uri.path().to_owned(), ToString::to_string);
    let version = parts
        .headers
        .get("x-github-api-version")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let bearer = parts
        .headers
        .get(hyper::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            value
                .strip_prefix("Bearer ")
                .or_else(|| value.strip_prefix("token "))
        })
        .map(str::to_owned);
    let mut state = lock(state);
    let credential = credential(&state, bearer.as_deref());
    state.requests.push(Recorded {
        method: parts.method.clone(),
        path: path.clone(),
        api_version: version.clone(),
        credential: credential.clone(),
        body: body.clone(),
    });
    let refusal = state.refusals.pop_front();
    let (status, value) = match &refusal {
        Some(refusal) => error(
            StatusCode::from_u16(refusal.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            &refusal.message,
        ),
        None => route(
            &mut state,
            &parts.method,
            &path,
            &credential,
            bearer.as_deref(),
            body.as_ref(),
        ),
    };
    let mut response = Response::new(Full::new(Bytes::from(value.to_string())));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    for (name, value) in refusal.iter().flat_map(|refusal| &refusal.headers) {
        if let (Ok(name), Ok(value)) = (
            hyper::header::HeaderName::from_bytes(name.as_bytes()),
            hyper::header::HeaderValue::from_str(value),
        ) {
            headers.insert(name, value);
        }
    }
    headers.insert(
        hyper::header::CONTENT_TYPE,
        hyper::header::HeaderValue::from_static("application/json; charset=utf-8"),
    );
    if let Ok(selected) =
        hyper::header::HeaderValue::from_str(version.as_deref().unwrap_or(DEFAULT_VERSION))
    {
        headers.insert("x-github-api-version-selected", selected);
    }
    response
}

fn error(status: StatusCode, message: &str) -> (StatusCode, Value) {
    (
        status,
        json!({
            "message": message,
            "documentation_url": "https://docs.github.com/rest",
            "status": status.as_u16().to_string(),
        }),
    )
}

fn not_found() -> (StatusCode, Value) {
    error(StatusCode::NOT_FOUND, "Not Found")
}

fn route(
    state: &mut State,
    method: &Method,
    path: &str,
    credential: &Credential,
    bearer: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let path = path.split_once('?').map_or(path, |(path, _)| path);
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let jwt = match credential {
        Credential::Jwt(app) => Some(*app),
        _ => None,
    };
    match (method, segments.as_slice()) {
        (&Method::GET, ["app"]) => match jwt {
            Some(app) => get_app(state, app),
            None => error(
                StatusCode::UNAUTHORIZED,
                "A JSON web token could not be decoded",
            ),
        },
        (&Method::GET, ["repos", owner, repo, "installation"]) => match jwt {
            Some(app) => installation(state, app, &format!("{owner}/{repo}")),
            None => error(
                StatusCode::UNAUTHORIZED,
                "A JSON web token could not be decoded",
            ),
        },
        (&Method::POST, ["app", "installations", id, "access_tokens"]) => match jwt {
            Some(app) => access_token(state, app, id, body),
            None => error(
                StatusCode::UNAUTHORIZED,
                "A JSON web token could not be decoded",
            ),
        },
        (&Method::GET, ["installation", "repositories"]) => match (credential, bearer) {
            (Credential::Token, Some(token)) => repositories(state, token),
            _ => error(StatusCode::UNAUTHORIZED, "Bad credentials"),
        },
        _ => not_found(),
    }
}

fn get_app(state: &State, id: u64) -> (StatusCode, Value) {
    let Some(app) = state.apps.iter().find(|app| app.id == id) else {
        return not_found();
    };
    let installations = state
        .installations
        .iter()
        .filter(|installation| installation.app == id)
        .count();
    (
        StatusCode::OK,
        json!({
            "id": app.id,
            "slug": app.slug,
            "name": app.slug,
            "permissions": app.permissions,
            "events": [],
            "installations_count": installations,
        }),
    )
}

fn installation_json(installation: &Installation, slug: &str) -> Value {
    json!({
        "id": installation.id,
        "app_id": installation.app,
        "app_slug": slug,
        "account": { "login": installation.account },
        "repository_selection": "selected",
        "access_tokens_url": format!("/app/installations/{}/access_tokens", installation.id),
        "permissions": installation.permissions,
        "events": [],
        "suspended_at": null,
    })
}

fn installation(state: &State, app: u64, repository: &str) -> (StatusCode, Value) {
    let slug = state
        .apps
        .iter()
        .find(|known| known.id == app)
        .map(|known| known.slug.clone())
        .unwrap_or_default();
    state
        .installations
        .iter()
        .find(|installation| {
            installation.app == app
                && installation
                    .repositories
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case(repository))
        })
        .map_or_else(not_found, |installation| {
            (StatusCode::OK, installation_json(installation, &slug))
        })
}

fn access_token(
    state: &mut State,
    app: u64,
    id: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let Some(index) = state
        .installations
        .iter()
        .position(|installation| installation.app == app && installation.id.to_string() == id)
    else {
        return not_found();
    };
    let installation = &state.installations[index];
    let asked: Option<Vec<String>> = body
        .and_then(|body| body.get("repositories"))
        .and_then(Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        });
    let repositories: Vec<(String, u64)> = match &asked {
        None => installation.repositories.clone(),
        Some(names) => {
            let mut found = Vec::new();
            for name in names {
                let Some(repository) = installation.repositories.iter().find(|(full, _)| {
                    full.split_once('/')
                        .is_some_and(|(_, short)| short.eq_ignore_ascii_case(name))
                }) else {
                    return error(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "There is at least one repository that does not exist or is not accessible to the parent installation.",
                    );
                };
                found.push(repository.clone());
            }
            found
        }
    };
    let permissions = installation.permissions.clone();
    let installation = installation.id;
    let token = new_token(state.id());
    let expires_at = state.now() + TOKEN_LIFETIME;
    state.issued.push(Issued {
        token: token.clone(),
        installation,
        repositories: repositories.iter().map(|(name, _)| name.clone()).collect(),
        expires_at,
    });
    (
        StatusCode::CREATED,
        json!({
            "token": token,
            "expires_at": iso(expires_at),
            "permissions": permissions,
            "repository_selection": "selected",
            "repositories": repositories
                .iter()
                .map(|(name, id)| json!({ "id": id, "full_name": name, "private": false }))
                .collect::<Vec<_>>(),
        }),
    )
}

fn repositories(state: &State, token: &str) -> (StatusCode, Value) {
    let Some(issued) = state.issued.iter().find(|issued| issued.token == token) else {
        return error(StatusCode::UNAUTHORIZED, "Bad credentials");
    };
    let names: Vec<Value> = issued
        .repositories
        .iter()
        .map(|name| json!({ "full_name": name, "private": false }))
        .collect();
    (
        StatusCode::OK,
        json!({
            "total_count": names.len(),
            "repository_selection": "selected",
            "repositories": names,
        }),
    )
}

/// The token of the `id`, of the length and the prefix of one that GitHub
/// gives an installation, `ghs_` and 36 characters. Unique, and no secret:
/// the fake holds no credential of anyone's.
fn new_token(id: u64) -> String {
    format!("ghs_{id:036}")
}

/// A time as GitHub writes it, `2026-11-25T22:16:05Z`, to the second.
#[must_use]
pub fn iso(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    let rest = seconds % 86_400;
    // Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// The kind of the credential `bearer`.
fn credential(state: &State, bearer: Option<&str>) -> Credential {
    let Some(bearer) = bearer else {
        return Credential::None;
    };
    if state
        .issued
        .iter()
        .any(|issued| issued.token == bearer && issued.expires_at > state.now())
    {
        return Credential::Token;
    }
    jwt(state, bearer).map_or(Credential::Invalid, Credential::Jwt)
}

/// The App whose valid JSON Web Token `token` is.
fn jwt(state: &State, token: &str) -> Option<u64> {
    let mut parts = token.split('.');
    let (header, claims, signature) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let decode = |part: &str| URL_SAFE_NO_PAD.decode(part).ok();
    let header: Value = serde_json::from_slice(&decode(header)?).ok()?;
    if header.get("alg")?.as_str()? != "RS256" {
        return None;
    }
    let claims: Value = serde_json::from_slice(&decode(claims)?).ok()?;
    let issuer = claims.get("iss")?;
    let app: u64 = issuer
        .as_u64()
        .or_else(|| issuer.as_str().and_then(|text| text.parse().ok()))?;
    let known = state.apps.iter().find(|known| known.id == app)?;
    let signed = token.rsplit_once('.')?.0;
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, &known.public_der)
        .verify(signed.as_bytes(), &decode(signature)?)
        .ok()?;
    let now = state.now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let iat = claims.get("iat")?.as_u64()?;
    let exp = claims.get("exp")?.as_u64()?;
    let fresh = iat <= now + 60 && exp > now && exp.saturating_sub(iat) <= JWT_LIMIT.as_secs();
    fresh.then_some(app)
}
