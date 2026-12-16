//! The control API of `sf daemon` (CLI-2): HTTP/1 with JSON on a Unix
//! socket in the data directory, and the client that `sf status` asks it
//! with.
//!
//! - **The socket** is [`SOCKET`] in the data directory (9.1), with mode
//!   0600, and the daemon listens on no TCP port. It is bound once the
//!   daemon holds the store lock (8.4), under a name of its own, given its
//!   mode and then renamed into place, so that no client finds it with
//!   another mode. A socket that a killed daemon left is replaced, since the
//!   lock says that no daemon listens on it.
//! - **What it answers** is read from the store with a [`Reader`] of its
//!   own, which takes no lock and writes nothing, and from the repositories
//!   that the daemon has read, and the kill switch of 13.7. It changes
//!   nothing that the daemon does, but for `POST /v1/refresh`, which starts
//!   the next tick at once, and the kill switch, which [`PAUSE`], [`DRAIN`]
//!   and [`RESUME`] turn, and the requests of `sf cancel` and `sf retry`,
//!   which it hands to the daemon (CLI-4): the daemon is correct without any
//!   client.
//! - **The answers** are those of CLI-2: [`STATE`], `GET /v1/runs/{id}`,
//!   its stream of events, [`REFRESH`], the three of the kill switch, and
//!   `POST /v1/runs/{id}/cancel|retry`. An error is a JSON object with an
//!   `error`.

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path as Segment, State};
use axum::http::{Method, Request, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use axum::routing::{get, post};
use factory_core::config::OperatorConfig;
use factory_core::enforcement::Mode;
use factory_core::engine::{RepoId, RunId, RunStatus};
use factory_github::app::Repository;
use factory_store::{EventRow, Reader, RunRow, UnknownRun};
use http_body_util::{BodyExt as _, Empty};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::asks::{Ask, Asks};
use crate::run::run_id_text;
use crate::switch::Switch;

/// The name of the socket in the data directory (9.1).
pub const SOCKET: &str = "sf.sock";

/// The state of the factory: every non-terminal run and the enforcement
/// mode of each repository.
pub const STATE: &str = "/v1/state";

/// Starts the next tick of the daemon at once.
pub const REFRESH: &str = "/v1/refresh";

/// Stops dispatch, and interrupts each stage execution under way (13.7).
pub const PAUSE: &str = "/v1/pause";

/// Stops dispatch, and lets each stage execution under way reach its
/// checkpoint (13.7).
pub const DRAIN: &str = "/v1/drain";

/// Lets the daemon dispatch again (13.7).
pub const RESUME: &str = "/v1/resume";

/// How often the stream of a run's events reads the journal for more
/// *(tunable)*.
pub const FOLLOW: Duration = Duration::from_secs(1);

/// The most entries of the journal that one read of the stream takes.
/// The most entries of the journal that one read of the stream takes. It
/// bounds the memory of a read, and a client sees no difference.
const BATCH: u32 = 100;

/// How long the server waits at a shutdown for its connections to end
/// before it drops them *(tunable)*, well within the 30 s of 19.3.
pub const LINGER: Duration = Duration::from_secs(5);

/// How long the client waits for a whole answer *(tunable)*.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// The repository of each id that the daemon has read, by which the API
/// names a run's repository.
pub type Names = Arc<Mutex<HashMap<RepoId, Repository>>>;

/// The socket of the data directory `data_dir`.
#[must_use]
pub fn socket(data_dir: &Path) -> PathBuf {
    data_dir.join(SOCKET)
}

/// Binds the socket of the data directory `data_dir` with mode 0600, in
/// place of one that a killed daemon left. The caller holds the store lock,
/// so no other daemon listens there.
///
/// # Errors
///
/// Where the socket cannot be bound, given its mode or put in place.
pub fn bind(data_dir: &Path) -> io::Result<UnixListener> {
    let path = socket(data_dir);
    let new = data_dir.join(format!("{SOCKET}.new"));
    // What a killed daemon left under the new name, where it left any: the
    // bind reports what cannot be removed. The rename replaces what it left
    // at the socket's name.
    let _ = std::fs::remove_file(&new);
    let listener = UnixListener::bind(&new)?;
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(&new, &path)?;
    Ok(listener)
}

/// What the API answers from.
pub struct Api {
    reader: Reader,
    names: Names,
    /// The repositories of `[[repository]]`, in their order (16.4).
    repositories: Vec<String>,
    refresh: Arc<Notify>,
    switch: Arc<Switch>,
    asks: Arc<Asks>,
    shutdown: CancellationToken,
    follow: Duration,
}

impl Api {
    /// The API of a daemon of `config` that reads the store with `reader`,
    /// names repositories by `names`, is woken for a tick by `refresh`,
    /// stops and resumes its dispatch with `switch`, is handed the requests
    /// for its runs in `asks`, and ends each stream at `shutdown`. A stream
    /// reads the journal for more every `follow`.
    #[must_use]
    pub fn new(
        config: &OperatorConfig,
        reader: Reader,
        names: Names,
        (refresh, switch, asks): (Arc<Notify>, Arc<Switch>, Arc<Asks>),
        shutdown: CancellationToken,
        follow: Duration,
    ) -> Self {
        Self {
            reader,
            names,
            repositories: config
                .repositories
                .iter()
                .map(|entry| entry.name.clone())
                .collect(),
            refresh,
            switch,
            asks,
            shutdown,
            follow,
        }
    }

    /// The repository of the id `repo`, where the daemon has read it.
    fn name(&self, repo: RepoId) -> Option<String> {
        let names = self.names.lock().unwrap_or_else(PoisonError::into_inner);
        names.get(&repo).map(ToString::to_string)
    }

    /// The id of the repository `name`, where the daemon has read it.
    fn id(&self, name: &str) -> Option<RepoId> {
        let names = self.names.lock().unwrap_or_else(PoisonError::into_inner);
        names
            .iter()
            .find(|(_, repository)| repository.to_string().eq_ignore_ascii_case(name))
            .map(|(id, _)| *id)
    }

    /// The JSON of a run, as every answer gives it.
    fn run(&self, run: &Result<RunRow, UnknownRun>) -> Value {
        match run {
            Ok(row) => json!({
                "run": run_id_text(row.id),
                "repository": self.name(row.issue.repo),
                "repository_id": row.issue.repo.0,
                "issue": row.issue.number,
                "stage": row.stage.name(),
                "status": status_name(row.status),
                "claimed_at": row.claimed_at.0,
                "branch": row.branch,
                "pull_request": row.pull_request,
                "enforcement_mode": row.enforcement_mode.map(Mode::key),
                "unknown_state_version": Value::Null,
            }),
            Err(unknown) => json!({
                "run": run_id_text(unknown.run),
                "repository": self.name(unknown.issue.repo),
                "repository_id": unknown.issue.repo.0,
                "issue": unknown.issue.number,
                "stage": Value::Null,
                "status": Value::Null,
                "claimed_at": Value::Null,
                "branch": Value::Null,
                "pull_request": Value::Null,
                "enforcement_mode": Value::Null,
                "unknown_state_version": unknown.version,
            }),
        }
    }
}

/// The name of `status`, as the store writes it.
const fn status_name(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Active => "active",
        RunStatus::Done => "done",
        RunStatus::Cancelled => "cancelled",
    }
}

/// The run of the text `text`: as [`run_id_text`] writes it, or its 32
/// hexadecimal digits without the hyphens, in either letter case.
#[must_use]
pub fn parse_run_id(text: &str) -> Option<RunId> {
    let hex: String = text.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let run = RunId(u128::from_str_radix(&hex, 16).ok()?);
    (text == hex || text.eq_ignore_ascii_case(&run_id_text(run))).then_some(run)
}

/// Serves the API `api` on `listener` until `shutdown`, and then until
/// every connection has ended, for [`LINGER`] at most: a stream of events
/// ends at `shutdown`, and a connection that has not ended by then is
/// dropped.
///
/// # Errors
///
/// Where the listener fails.
pub async fn serve(
    listener: UnixListener,
    api: Arc<Api>,
    shutdown: CancellationToken,
) -> io::Result<()> {
    let router = Router::new()
        .route(STATE, get(state))
        .route("/v1/runs/{id}", get(run))
        .route("/v1/runs/{id}/events", get(events))
        .route(REFRESH, post(refresh))
        .route(PAUSE, post(pause))
        .route(DRAIN, post(drain))
        .route(RESUME, post(resume))
        .route("/v1/runs/{id}/cancel", post(cancel))
        .route("/v1/runs/{id}/retry", post(retry))
        .fallback(no_such)
        .method_not_allowed_fallback(no_such_method)
        .with_state(api);
    let ended = shutdown.clone();
    let served = axum::serve(listener, router)
        .with_graceful_shutdown(async move { ended.cancelled().await })
        .into_future();
    tokio::select! {
        served = served => served,
        () = async {
            shutdown.cancelled().await;
            tokio::time::sleep(LINGER).await;
        } => Ok(()),
    }
}

/// A JSON answer with `status`.
fn answer(status: StatusCode, value: &Value) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        format!("{value}\n"),
    )
        .into_response()
}

/// An error, as a JSON object with an `error`.
fn error(status: StatusCode, text: &str) -> Response {
    answer(status, &json!({ "error": text }))
}

/// The text of an answer that the store could not give.
fn unreadable_text(error: &factory_store::StoreError) -> String {
    format!("the store cannot be read: {error}")
}

/// An answer that the store could not give.
fn unreadable(error: &factory_store::StoreError) -> Response {
    self::error(StatusCode::INTERNAL_SERVER_ERROR, &unreadable_text(error))
}

async fn no_such_method() -> Response {
    error(
        StatusCode::METHOD_NOT_ALLOWED,
        "the endpoint of the control API takes another method (CLI-2)",
    )
}

async fn no_such() -> Response {
    error(
        StatusCode::NOT_FOUND,
        "the control API has no such endpoint (CLI-2)",
    )
}

/// `GET /v1/state`.
async fn state(State(api): State<Arc<Api>>) -> Response {
    let runs = match api.reader.active_runs() {
        Ok(runs) => runs,
        Err(error) => return unreadable(&error),
    };
    let modes = match api.reader.modes() {
        Ok(modes) => modes,
        Err(error) => return unreadable(&error),
    };
    let repositories: Vec<Value> = api
        .repositories
        .iter()
        .map(|name| {
            let mode = api.id(name).and_then(|id| {
                modes
                    .iter()
                    .find(|(repo, _)| *repo == id)
                    .map(|(_, mode)| mode.key())
            });
            json!({ "repository": name, "enforcement_mode": mode })
        })
        .collect();
    let runs: Vec<Value> = runs.iter().map(|run| api.run(run)).collect();
    answer(
        StatusCode::OK,
        &json!({
            "runs": runs,
            "repositories": repositories,
            "dispatch": api.switch.view().json(),
        }),
    )
}

/// The run that the segment `id` names, or the status and the text of the
/// error that says why there is none.
fn find(api: &Api, id: &str) -> Result<Result<RunRow, UnknownRun>, (StatusCode, String)> {
    let Some(run) = parse_run_id(id) else {
        return Err((StatusCode::BAD_REQUEST, format!("`{id}` is no run id")));
    };
    match api.reader.run(run) {
        Ok(Some(row)) => Ok(row),
        Ok(None) => Err((
            StatusCode::NOT_FOUND,
            format!("the store has no run {}", run_id_text(run)),
        )),
        Err(error) => Err((StatusCode::INTERNAL_SERVER_ERROR, unreadable_text(&error))),
    }
}

/// `GET /v1/runs/{id}`.
async fn run(State(api): State<Arc<Api>>, Segment(id): Segment<String>) -> Response {
    match find(&api, &id) {
        Ok(row) => answer(StatusCode::OK, &api.run(&row)),
        Err((status, text)) => error(status, &text),
    }
}

/// `GET /v1/runs/{id}/events`: the stream of the run's journal.
async fn events(State(api): State<Arc<Api>>, Segment(id): Segment<String>) -> Response {
    let run = match find(&api, &id) {
        Ok(Ok(row)) => row.id,
        Ok(Err(unknown)) => unknown.run,
        Err((status, text)) => return error(status, &text),
    };
    let follow = Follow {
        api,
        run,
        after: 0,
        lines: VecDeque::new(),
        ended: false,
    };
    let stream = futures_util::stream::unfold(follow, Follow::next);
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/x-ndjson")],
        Body::from_stream(stream),
    )
        .into_response()
}

/// `POST /v1/refresh`.
async fn refresh(State(api): State<Arc<Api>>) -> Response {
    api.refresh.notify_one();
    answer(StatusCode::ACCEPTED, &json!({ "refresh": "requested" }))
}

/// `POST /v1/pause`.
async fn pause(State(api): State<Arc<Api>>) -> Response {
    let view = api.switch.pause();
    answer(StatusCode::OK, &json!({ "dispatch": view.json() }))
}

/// `POST /v1/drain`.
async fn drain(State(api): State<Arc<Api>>) -> Response {
    let view = api.switch.drain();
    answer(StatusCode::OK, &json!({ "dispatch": view.json() }))
}

/// `POST /v1/resume`.
async fn resume(State(api): State<Arc<Api>>) -> Response {
    let view = api.switch.resume();
    answer(StatusCode::OK, &json!({ "dispatch": view.json() }))
}

/// `POST /v1/runs/{id}/cancel` (CLI-4).
async fn cancel(State(api): State<Arc<Api>>, Segment(id): Segment<String>) -> Response {
    hand(&api, &id, Ask::Cancel)
}

/// `POST /v1/runs/{id}/retry` (CLI-4).
async fn retry(State(api): State<Arc<Api>>, Segment(id): Segment<String>) -> Response {
    hand(&api, &id, Ask::Retry)
}

/// Hands `ask` for the run that the segment `id` names to the daemon, which
/// makes it on its next turn, and wakes the daemon: `202` with the run as it
/// is now. `409` where the run takes no such request, with the reason.
fn hand(api: &Api, id: &str, ask: Ask) -> Response {
    let found = match find(api, id) {
        Ok(found) => found,
        Err((status, text)) => return error(status, &text),
    };
    let run = found
        .as_ref()
        .map_or_else(|unknown| unknown.run, |row| row.id);
    if let Some(why) = refused(&found, ask) {
        return error(
            StatusCode::CONFLICT,
            &format!(
                "run {} takes no {}: {why} (CLI-4)",
                run_id_text(run),
                ask.name()
            ),
        );
    }
    api.asks.ask(run, ask);
    api.refresh.notify_one();
    answer(
        StatusCode::ACCEPTED,
        &json!({ ask.name(): "requested", "run": api.run(&found) }),
    )
}

/// Why the run of `found` takes no `ask`, or `None` where it takes it
/// (CLI-4). Neither request is taken of a terminal run, nor of a row of a
/// version that the build does not know, which no daemon of it drives
/// (18.1). A retry is refused as [`crate::asks::retry_refused`] says.
fn refused(found: &Result<RunRow, UnknownRun>, ask: Ask) -> Option<String> {
    let row = match found {
        Ok(row) => row,
        Err(unknown) => {
            return Some(format!(
                "its row has the `state_version` {}, which this build does not know, so no \
                 daemon of it drives the run (18.1)",
                unknown.version
            ));
        }
    };
    if row.status != RunStatus::Active {
        return Some(format!("it is `{}` already", status_name(row.status)));
    }
    match ask {
        Ask::Cancel => None,
        Ask::Retry => crate::asks::retry_refused(row),
    }
}

/// Where the stream of a run's events has come to.
struct Follow {
    api: Arc<Api>,
    run: RunId,
    /// The place of the last entry read.
    after: u64,
    /// The lines read and not yet sent.
    lines: VecDeque<Bytes>,
    /// Whether nothing is read after `lines`.
    ended: bool,
}

impl Follow {
    /// The next line of the stream: an entry of the journal, or an error
    /// that ends it. The stream ends once the run is terminal and its
    /// journal is sent, and at the daemon's shutdown.
    async fn next(mut self) -> Option<(Result<Bytes, Infallible>, Self)> {
        loop {
            // Each pass gives the runtime back its thread, so that a stream
            // never holds one.
            tokio::task::yield_now().await;
            if let Some(line) = self.lines.pop_front() {
                return Some((Ok(line), self));
            }
            if self.ended {
                return None;
            }
            // Its status first: an entry committed with its end is read
            // below.
            let terminal = match self.api.reader.run(self.run) {
                Ok(Some(Ok(row))) => row.status != RunStatus::Active,
                // 18.1: no daemon of this build drives a row that it does
                // not know, so its journal grows no more.
                Ok(Some(Err(_)) | None) => true,
                Err(error) => {
                    self.end(&unreadable_text(&error));
                    continue;
                }
            };
            match self.api.reader.events(self.run, self.after, BATCH) {
                Ok(events) if events.is_empty() => {
                    if terminal {
                        return None;
                    }
                    tokio::select! {
                        () = self.api.shutdown.cancelled() => return None,
                        () = tokio::time::sleep(self.api.follow) => {}
                    }
                }
                Ok(events) => {
                    for event in events {
                        self.after = event.seq;
                        self.lines.push_back(event_line(&event));
                    }
                }
                Err(error) => self.end(&unreadable_text(&error)),
            }
        }
    }

    /// Ends the stream with a line that holds `text` as its `error`.
    fn end(&mut self, text: &str) {
        self.ended = true;
        self.lines
            .push_back(Bytes::from(format!("{}\n", json!({ "error": text }))));
    }
}

/// The line of the stream of an entry of the journal: its detail as the
/// JSON that the journal holds, or as a string where it holds none.
fn event_line(event: &EventRow) -> Bytes {
    let detail =
        serde_json::from_str(&event.detail).unwrap_or_else(|_| Value::String(event.detail.clone()));
    Bytes::from(format!(
        "{}\n",
        json!({
            "seq": event.seq,
            "at": event.at.0,
            "kind": event.kind,
            "detail": detail,
        })
    ))
}

/// Why a client got no answer.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// Nothing listens on the socket: there is no socket, or a killed
    /// daemon left it.
    #[error("no daemon listens on the socket {}: {source}", socket.display())]
    NoDaemon {
        socket: PathBuf,
        #[source]
        source: io::Error,
    },
    /// The socket cannot be reached for another reason.
    #[error("the socket {} cannot be reached: {source}", socket.display())]
    Unreachable {
        socket: PathBuf,
        #[source]
        source: io::Error,
    },
    /// The exchange with the daemon failed.
    #[error("the daemon on the socket {} did not answer: {text}", socket.display())]
    Exchange { socket: PathBuf, text: String },
}

/// The status and the whole body of the answer to `method` on `path`, from
/// the daemon on `socket`, within [`PATIENCE`].
///
/// # Errors
///
/// Where no daemon listens, or the exchange fails or takes too long.
pub async fn fetch(
    socket: &Path,
    method: Method,
    path: &str,
) -> Result<(u16, Vec<u8>), ClientError> {
    let mut body = Vec::new();
    let answered = {
        let mut collect = |chunk: &[u8]| {
            body.extend_from_slice(chunk);
            true
        };
        tokio::time::timeout(PATIENCE, exchange(socket, method, path, &mut collect)).await
    };
    match answered {
        Ok(status) => Ok((status?, body)),
        Err(_) => Err(ClientError::Exchange {
            socket: socket.to_path_buf(),
            text: format!("no whole answer within {} s", PATIENCE.as_secs()),
        }),
    }
}

/// Follows the stream of `GET` on `path` from the daemon on `socket`, and
/// gives `line` each of its lines, until the stream ends or `line` says
/// `false`. The status of the answer.
///
/// # Errors
///
/// Where no daemon listens, or the exchange fails.
pub async fn follow(
    socket: &Path,
    path: &str,
    line: &mut dyn FnMut(&str) -> bool,
) -> Result<u16, ClientError> {
    let mut partial = Vec::new();
    exchange(socket, Method::GET, path, &mut |chunk| {
        partial.extend_from_slice(chunk);
        while let Some(end) = partial.iter().position(|byte| *byte == b'\n') {
            let whole: Vec<u8> = partial.drain(..=end).collect();
            if !line(String::from_utf8_lossy(&whole[..end]).as_ref()) {
                return false;
            }
        }
        true
    })
    .await
}

/// One request of `method` on `path` to the daemon on `socket`: each chunk
/// of the answer's body goes to `chunk`, until it ends or `chunk` says
/// `false`. The status of the answer.
async fn exchange(
    socket: &Path,
    method: Method,
    path: &str,
    chunk: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<u16, ClientError> {
    let failed = |text: String| ClientError::Exchange {
        socket: socket.to_path_buf(),
        text,
    };
    let stream = UnixStream::connect(socket).await.map_err(|source| {
        let socket = socket.to_path_buf();
        match source.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
                ClientError::NoDaemon { socket, source }
            }
            _ => ClientError::Unreachable { socket, source },
        }
    })?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|error| failed(error.to_string()))?;
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, "localhost")
        .body(Empty::<Bytes>::new())
        .map_err(|error| failed(error.to_string()))?;
    let answer = async {
        let response = sender
            .send_request(request)
            .await
            .map_err(|error| failed(error.to_string()))?;
        let status = response.status().as_u16();
        let mut body = response.into_body();
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|error| failed(error.to_string()))?;
            if let Some(data) = frame.data_ref()
                && !chunk(data)
            {
                break;
            }
        }
        Ok(status)
    };
    let mut answer = std::pin::pin!(answer);
    let mut connection = std::pin::pin!(connection);
    tokio::select! {
        biased;
        status = &mut answer => return status,
        ended = &mut connection => {
            if let Err(error) = ended {
                return Err(failed(error.to_string()));
            }
        }
    }
    // The connection closed: what it delivered is still to be read.
    answer.await
}
