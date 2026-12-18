//! The GitHub gateway of 5.8 (22, D-39): every request passes through it, a
//! mutation through its one serial queue (GH-13), a read within the bound of
//! GH-14 and, with a cache, as a conditional request; it alone retries
//! (GH-14, 8.6), and it pins the API version (GH-17). It sends the mutations
//! that wait by the priorities of GH-15 between runs, and keeps the requests
//! that create content within the budget of GH-16.
//!
//! - **The class (GH-15, GH-16).** Every mutation carries its [`Class`]: the
//!   run that it is for, or none, one of the three priorities of GH-15, and
//!   whether it creates content as GH-16 counts it. A mutation cannot be
//!   built without one, and a read has none and creates no content. The
//!   queue reads the run and the priority, and the budget the content.
//! - **The budget (GH-16).** Each attempt of a request that creates content
//!   counts for an hour from its send, under the installation whose token
//!   it carries ([`Auth::Installation`]). One that would bring the count to
//!   [`Budget::per_hour`] waits with the turn of the queue until the first
//!   counted is an hour old, and is then sent. [`Gateway::nearly_used`]
//!   says when the daemon claims no new issue of the installation (8.3). The
//!   count lives in memory: a gateway that is made counts from nothing.
//!
//! The HTTP client is octocrab's, built without its retry and without
//! following a redirect, and with no credential of its own: the gateway
//! sends the `Authorization` header of each request.
//!
//! - **The queue (GH-13).** Every request that is not a `GET`, a `HEAD` or a
//!   GraphQL query ([`Request::query`]) is a mutation, a GraphQL mutation
//!   ([`Request::mutation`]) among them. Mutations are sent one at a time,
//!   with at least [`MUTATION_SPACING`] between two sends, a retry included,
//!   and a mutation waits for the one being sent to end, its retries
//!   included. Of those that wait, [`crate::queue`] says which goes next:
//!   by the priority of GH-15 between runs, in the order they came within
//!   one, and none without bound. Nothing in the queue is dropped but a
//!   write of the whole of a comment or a check run ([`Request::writes`])
//!   that a newer write to the same object supersedes while it waits: its
//!   sender is given the answer to the newer write, marked
//!   [`Response::superseded`], and no failure. A sender that gives up leaves
//!   its mutation to be sent by the sender of one that it superseded, where
//!   there is one, and holds up no other; a mutation that no sender waits
//!   for any longer is withdrawn, and not sent.
//! - **The retries (GH-14, 8.6).** A network error and a 5xx are transient:
//!   they are sent again after an exponential backoff with jitter, capped at
//!   [`Backoff::cap`]. A rate limit is followed by its headers: a
//!   `retry-after` is waited for, an `x-ratelimit-remaining` of 0 waits until
//!   `x-ratelimit-reset`, and a 403 or a 429 that names a secondary rate limit
//!   without either waits for a minute at least, and longer by the backoff.
//!   GitHub's documentation has a GraphQL query meet either limit with a 200
//!   too, whose body holds an error: it is followed in the same way.
//!   A request is sent [`Backoff::attempts`] times at most. An attempt that
//!   gets no connection within [`CONNECT_TIMEOUT`], or no answer within
//!   [`READ_TIMEOUT`], is a network error. Any other status,
//!   a 401 among them, is the response: nothing sends it again.
//! - **The bound (GH-14).** No more than [`READS_IN_FLIGHT`] reads are in
//!   flight at once, a GraphQL query among them. A read takes its turn for
//!   each attempt, and gives it back for the wait of a retry; one that waits
//!   for its turn is sent once a read before it ends, in the order in which
//!   the attempts asked for their turns. A mutation takes no turn.
//! - **The cache (GH-14).** A gateway that is given a [`Cache`] keeps the
//!   last answer to each REST `GET` that carries a credential, by its path
//!   and query, where it was a 200 with an `ETag`. The next such read is
//!   sent with `If-None-Match`, each attempt of it, and a 304 gives the
//!   caller the answer that the cache holds, as a 200, with the `Link` that
//!   it had where the 304 has none, and the other headers of the 304. Any
//!   other answer that is no such 200 removes the row. GitHub answers a 304
//!   only to the installation token whose answer gave the `ETag`, and a
//!   later token a 200 with an `ETag` of its own (P-53).

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use factory_core::engine::RunId;
use http::header::{
    ACCEPT, AUTHORIZATION, CONTENT_TYPE, ETAG, HeaderMap, HeaderValue, IF_NONE_MATCH, LINK,
};
use http::{Method, StatusCode};
use http_body_util::BodyExt as _;
use octocrab::Octocrab;
use serde::de::DeserializeOwned;
use tokio::sync::{Semaphore, oneshot};
use tokio::time::Instant;

use crate::queue::{Mutation, Object, Supersede, Waiting};
use crate::timer::Timer;

/// The REST API that the factory talks to.
pub const API: &str = "https://api.github.com";

/// The API version that every request names (GH-17).
pub const API_VERSION: &str = "2026-03-10";

/// The header that names it.
pub const API_VERSION_HEADER: &str = "x-github-api-version";

/// The media type that every request accepts.
pub const MEDIA_TYPE: &str = "application/vnd.github+json";

/// How long an attempt waits for a connection; a longer wait is a network
/// error (GH-14) *(tunable)*.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How long an attempt waits for GitHub to answer, or to take what it
/// sends; a longer wait is a network error (GH-14) *(tunable)*.
pub const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// How many reads are in flight at once at most (GH-14).
pub const READS_IN_FLIGHT: usize = 8;

/// The least time between two mutations (GH-13).
pub const MUTATION_SPACING: Duration = Duration::from_secs(1);

/// The hour over which the content budget of GH-16 counts.
pub const BUDGET_HOUR: Duration = Duration::from_secs(3_600);

/// The content budget of GH-16, for each installation: the count of
/// requests that create content that no hour reaches, and from how many the
/// budget is nearly used, so that the daemon claims no new issue on the
/// repositories of the installation (8.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// The count that the requests sent in any hour stay under; one under 2
    /// is taken as 2, so that one request at least is sent in an hour.
    pub per_hour: usize,
    /// The count in the last hour from which the budget is nearly used.
    pub nearly_used: usize,
}

impl Budget {
    /// The budget of GH-16: 250 an hour, nearly used at 200 *(tunable)*.
    pub const DEFAULT: Self = Self {
        per_hour: 250,
        nearly_used: 200,
    };
}

impl Default for Budget {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The least wait at a secondary rate limit that names no time, as GitHub's
/// documentation asks.
pub const SECONDARY_WAIT: Duration = Duration::from_secs(60);

/// The class of a failure (19.2, 8.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// A network error or a 5xx, still there after the last attempt.
    Transient,
    /// No retry helps: a 401, a 403, a 422, a response that cannot be read.
    Permanent,
    /// A rate limit, still there after the last attempt, until the time
    /// that GitHub named or the gateway waited for.
    RateLimited {
        /// When the limit is expected to end.
        until: SystemTime,
    },
}

/// What a request through the gateway can fail with.
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    /// The response is a status that is not retried, and the caller has no
    /// use for it.
    #[error("{method} {path} returned {status}: {message}")]
    Status {
        /// The method of the request.
        method: Method,
        /// The path of the request.
        path: String,
        /// The status of the response.
        status: StatusCode,
        /// GitHub's `message`, or the body where it has none.
        message: String,
    },
    /// GitHub answered a GraphQL query with errors, with or without data.
    #[error("the GraphQL query failed: {0}")]
    Query(String),
    /// The request was sent as often as the gateway sends one.
    #[error("{method} {path} was sent {attempts} times; the last attempt: {last}")]
    Exhausted {
        /// The method of the request.
        method: Method,
        /// The path of the request.
        path: String,
        /// How often it was sent.
        attempts: u32,
        /// What the last attempt met.
        last: String,
        /// Its class.
        failure: Failure,
    },
    /// The request could not be built, or the response not read; or a text
    /// is not written because agent text would start it (GH-5a).
    #[error("{0}")]
    Invalid(String),
    /// A part of the text for `surface` holds the value of a credential that
    /// a worker's environment holds, and nothing was written (SEC-13). It
    /// names the surface and never the value.
    #[error(
        "the text for {surface} holds the value of a credential that a worker holds, \
         and was not written (SEC-13)"
    )]
    Credential {
        /// What the text was for.
        surface: crate::text::Surface,
    },
}

impl Error {
    /// The class of the failure (8.6).
    #[must_use]
    pub fn failure(&self) -> Failure {
        match self {
            Self::Status { .. } | Self::Query(_) | Self::Invalid(_) | Self::Credential { .. } => {
                Failure::Permanent
            }
            Self::Exhausted { failure, .. } => *failure,
        }
    }

    /// Whether GitHub answered `404 Not Found`: for an object that the
    /// installation does not see, as for one that is none.
    #[must_use]
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::Status { status, .. } if *status == StatusCode::NOT_FOUND)
    }
}

/// The exponential backoff of GH-14 and its attempts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backoff {
    /// The wait before the second attempt, doubled before each further one.
    pub base: Duration,
    /// The longest wait of the backoff (8.6). A rate limit's own time is
    /// waited for even where it is longer.
    pub cap: Duration,
    /// How often a request is sent at most, the first time included.
    pub attempts: u32,
    /// The longest wait that the gateway makes for a rate limit. A limit
    /// that names a longer one ends the request at once, with its class.
    pub longest_wait: Duration,
}

impl Backoff {
    /// The backoff of 8.6: 1 s doubled, capped at 5 minutes, six attempts
    /// *(tunable)*, and the whole wait that a rate limit names (GH-14).
    pub const DEFAULT: Self = Self {
        base: Duration::from_secs(1),
        cap: Duration::from_secs(300),
        attempts: 6,
        longest_wait: Duration::MAX,
    };

    /// The wait after the attempt `attempt`, from 1, before jitter.
    #[must_use]
    pub fn delay(&self, attempt: u32) -> Duration {
        let factor = 1_u32
            .checked_shl(attempt.saturating_sub(1))
            .unwrap_or(u32::MAX);
        self.base.saturating_mul(factor).min(self.cap)
    }
}

impl Default for Backoff {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The priority of a mutation (GH-15), first to last. It applies between
/// runs, never within one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// The claim and the merge, and the mint of an installation token that
    /// every write waits for.
    ClaimMerge,
    /// A state transition, marker writes included: every other write of a
    /// run.
    Transition,
    /// A check run.
    CheckRun,
}

/// What the caller of a write of the adapter says of it: the run that it is
/// for, or none, and its priority (GH-15).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    /// The run, or `None` for a write that belongs to none.
    pub run: Option<RunId>,
    /// The priority.
    pub priority: Priority,
}

impl Scope {
    /// A write of `run` at `priority`.
    #[must_use]
    pub const fn of(run: RunId, priority: Priority) -> Self {
        Self {
            run: Some(run),
            priority,
        }
    }

    /// A write that belongs to no run, at `priority`.
    #[must_use]
    pub const fn none(priority: Priority) -> Self {
        Self {
            run: None,
            priority,
        }
    }

    /// The class of a mutation of this scope that creates content, or none
    /// (GH-16).
    #[must_use]
    pub const fn class(self, content: Content) -> Class {
        Class {
            run: self.run,
            priority: self.priority,
            content,
        }
    }
}

/// Whether a request creates content, as the budget of GH-16 counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    /// It creates content: a pull request or a comment, or an edit of a
    /// comment or of the body of a pull request, which counts as one: P-10
    /// left open the limit of an hour that GH-16 keeps under.
    Creates,
    /// It creates none.
    None,
}

/// The class of a mutation: its run, its priority (GH-15) and whether it
/// creates content (GH-16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Class {
    /// The run, or `None` for a mutation that belongs to none.
    pub run: Option<RunId>,
    /// The priority.
    pub priority: Priority,
    /// Whether it creates content.
    pub content: Content,
}

/// The credential of one request.
#[derive(Clone, PartialEq, Eq)]
pub enum Auth {
    /// No credential.
    None,
    /// `Authorization: Bearer <value>`: a JSON Web Token of the App. The
    /// budget of GH-16 counts nothing that it is sent with.
    Bearer(String),
    /// `Authorization: Bearer <token>` with an installation token of
    /// `installation` (GH-12), for which the content budget of GH-16 counts.
    Installation {
        /// The token.
        token: String,
        /// The id of its installation.
        installation: u64,
    },
}

impl Auth {
    /// The installation whose token the credential is, where it is one.
    #[must_use]
    pub fn installation(&self) -> Option<u64> {
        match self {
            Self::Installation { installation, .. } => Some(*installation),
            Self::None | Self::Bearer(_) => None,
        }
    }

    /// The value of `Authorization: Bearer`, where there is one.
    fn bearer(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Bearer(token) | Self::Installation { token, .. } => Some(token),
        }
    }
}

impl fmt::Debug for Auth {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => formatter.write_str("None"),
            Self::Bearer(_) => formatter.write_str("Bearer(<secret>)"),
            Self::Installation { installation, .. } => {
                write!(formatter, "Installation(<secret>, {installation})")
            }
        }
    }
}

/// One request of the REST API, or a GraphQL query.
#[derive(Debug, Clone)]
pub struct Request {
    /// The method.
    pub method: Method,
    /// The path and query, from `/`.
    pub path: String,
    /// The credential.
    pub auth: Auth,
    /// The JSON body, where there is one.
    pub body: Option<serde_json::Value>,
    /// Whether it is GraphQL: a query, or a mutation where [`Self::write`]
    /// says so. Its answer holds an error with a 200 (GH-14).
    query: bool,
    /// Whether it is a GraphQL mutation, which goes through the queue.
    write: bool,
    /// The class of a mutation; a read has none.
    class: Option<Class>,
    /// The object that a mutation writes whole, which a newer write to it
    /// supersedes it for while it waits (GH-13).
    object: Option<Object>,
}

impl Request {
    /// A `GET` of `path`.
    #[must_use]
    pub fn get(path: impl Into<String>, auth: Auth) -> Self {
        Self {
            method: Method::GET,
            path: path.into(),
            auth,
            body: None,
            query: false,
            write: false,
            class: None,
            object: None,
        }
    }

    /// A `POST` of `body` to `path`, of `class`.
    #[must_use]
    pub fn post(
        path: impl Into<String>,
        auth: Auth,
        body: serde_json::Value,
        class: Class,
    ) -> Self {
        Self {
            method: Method::POST,
            path: path.into(),
            auth,
            body: Some(body),
            query: false,
            write: false,
            class: Some(class),
            object: None,
        }
    }

    /// A `PATCH` of `body` to `path`, of `class`.
    #[must_use]
    pub fn patch(
        path: impl Into<String>,
        auth: Auth,
        body: serde_json::Value,
        class: Class,
    ) -> Self {
        Self {
            method: Method::PATCH,
            ..Self::post(path, auth, body, class)
        }
    }

    /// A `DELETE` of `path`, with no body, of `class`.
    #[must_use]
    pub fn delete(path: impl Into<String>, auth: Auth, class: Class) -> Self {
        Self {
            method: Method::DELETE,
            class: Some(class),
            ..Self::get(path, auth)
        }
    }

    /// The GraphQL query `document` with `variables`, which MUST hold no
    /// mutation: it does not go through the serial queue, and has no class.
    #[must_use]
    pub fn query(document: &str, variables: serde_json::Value, auth: Auth) -> Self {
        let body = serde_json::json!({ "query": document, "variables": variables });
        Self {
            method: Method::POST,
            body: Some(body),
            query: true,
            ..Self::get("/graphql", auth)
        }
    }

    /// The GraphQL mutation `document` with `variables`, of `class`, which
    /// goes through the serial queue as every write does (GH-13).
    #[must_use]
    pub fn mutation(
        document: &str,
        variables: serde_json::Value,
        auth: Auth,
        class: Class,
    ) -> Self {
        Self {
            write: true,
            class: Some(class),
            ..Self::query(document, variables, auth)
        }
    }

    /// The request, as a write of the whole of `object` at its path: a
    /// newer write to that object supersedes it while it waits in the queue
    /// (GH-13). It is for a mutation that sends the whole state of a comment
    /// or a check run, which no other write needs: one that sends a part of
    /// it would lose the rest, and a read never waits in the queue.
    #[must_use]
    pub fn writes(self, object: Object) -> Self {
        Self {
            object: Some(object),
            ..self
        }
    }

    /// The object that the request writes whole, where it names one.
    #[must_use]
    pub fn object(&self) -> Option<Object> {
        self.object
    }

    /// Whether the cache of GH-14 holds the answer: a REST `GET` that
    /// carries a credential.
    fn cacheable(&self) -> bool {
        self.method == Method::GET && !self.query && self.auth.bearer().is_some()
    }

    /// Whether the request goes through the serial queue (GH-13).
    #[must_use]
    pub fn is_mutation(&self) -> bool {
        self.write || (!self.query && self.method != Method::GET && self.method != Method::HEAD)
    }

    /// The class of a mutation (GH-15, GH-16); `None` for a read.
    #[must_use]
    pub fn class(&self) -> Option<Class> {
        self.class
    }

    /// Whether the request creates content, as GH-16 counts it: a read
    /// creates none.
    #[must_use]
    pub fn creates_content(&self) -> bool {
        self.class
            .is_some_and(|class| class.content == Content::Creates)
    }
}

/// A response that the gateway does not retry.
#[derive(Debug, Clone)]
pub struct Response {
    /// The method of the request.
    pub method: Method,
    /// The path of the request.
    pub path: String,
    /// The status.
    pub status: StatusCode,
    /// The headers.
    pub headers: HeaderMap,
    /// The body.
    pub body: Vec<u8>,
    /// Whether an earlier attempt of the request ended in a Transient
    /// failure (8.6): a mutation may then have taken effect unseen, as 8.2
    /// says of the create of the ref.
    pub after_transient: bool,
    /// Whether the request was superseded in the queue by a newer write to
    /// the same object, and this is the answer to that write (GH-13). Its
    /// effect is in that answer: the request is not sent again, and it did
    /// not fail.
    pub superseded: bool,
}

impl Response {
    /// The body read as JSON into `T`, where the status is a success.
    ///
    /// # Errors
    ///
    /// [`Error::Status`] for a status that is no success, and
    /// [`Error::Invalid`] for a body that is no `T`.
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, Error> {
        if !self.status.is_success() {
            return Err(Error::Status {
                method: self.method.clone(),
                path: self.path.clone(),
                status: self.status,
                message: message(&self.body),
            });
        }
        serde_json::from_slice(&self.body).map_err(|error| {
            Error::Invalid(format!(
                "{} {} returned a body that is not read: {error}",
                self.method, self.path
            ))
        })
    }

    /// The `data` of the answer to a GraphQL query, read into `T`. Data that
    /// comes with an error is incomplete, and none of it is used.
    ///
    /// # Errors
    ///
    /// As [`Response::json`], and [`Error::Query`] where the answer holds an
    /// error.
    pub fn data<T: DeserializeOwned>(&self) -> Result<T, Error> {
        let answer: Answer<serde_json::Value> = self.json()?;
        if let Some(errors) = query_errors(&answer) {
            return Err(Error::Query(errors));
        }
        serde_json::from_value(answer.data.unwrap_or_default()).map_err(|error| {
            Error::Invalid(format!("the data of a GraphQL query is not read: {error}"))
        })
    }
}

/// The body of an answer to a GraphQL query.
#[derive(serde::Deserialize)]
struct Answer<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<Message>,
}

/// GitHub's `message` in an error.
#[derive(serde::Deserialize)]
struct Message {
    message: String,
}

/// The messages of the errors of a GraphQL answer, where it has any.
fn query_errors<T>(answer: &Answer<T>) -> Option<String> {
    let messages: Vec<&str> = answer
        .errors
        .iter()
        .map(|error| error.message.as_str())
        .collect();
    (!messages.is_empty()).then(|| messages.join("; "))
}

/// GitHub's `message` in an error body, or the body as text.
fn message(body: &[u8]) -> String {
    serde_json::from_slice::<Message>(body)
        .map(|body| body.message)
        .unwrap_or_else(|_| String::from_utf8_lossy(body).into_owned())
}

/// An answer that the cache of GH-14 holds: a 200 with an `ETag`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cached {
    /// The `ETag`, as GitHub sent it.
    pub etag: String,
    /// The `Link`, where there was one: GitHub sends none with a 304
    /// (P-53).
    pub link: Option<String>,
    /// The body.
    pub body: Vec<u8>,
}

/// The conditional-request cache of GH-14, by the path and query of a
/// read: the table `etags` of the store outside a test (18.1). A cache that
/// fails holds nothing: a read that it cannot find is sent whole, and an
/// answer that it cannot keep is not kept.
pub trait Cache: Send + Sync {
    /// The answer that the cache holds for `key`.
    fn get(&self, key: &str) -> Option<Cached>;

    /// Keeps `cached` for `key` in the place of what it held, at `now`.
    fn put(&self, key: &str, cached: Cached, now: SystemTime);

    /// Removes what the cache holds for `key`.
    fn remove(&self, key: &str);
}

/// What sees each request that the gateway is given, before it is sent: the
/// tests of 19.4 that hold the class of every call of the adapter.
pub type Witness = Arc<dyn Fn(&Request) + Send + Sync>;

/// The gateway of 5.8.
pub struct Gateway {
    client: Octocrab,
    /// The base of the REST API, as [`Gateway::new`] was given it.
    base: String,
    timer: Arc<dyn Timer>,
    backoff: Backoff,
    /// The serial queue of GH-13: the mutations that wait, whether one is
    /// being sent, and when the last was sent.
    queue: std::sync::Mutex<Queue>,
    /// The turns of the reads in flight (GH-14).
    reads: Semaphore,
    /// The cache of GH-14, where the gateway has one.
    cache: Option<Arc<dyn Cache>>,
    witness: Option<Witness>,
    /// The requests that ended in a Transient failure or a rate limit after
    /// their last attempt, which the caller backs off from (8.6).
    exhausted: std::sync::Mutex<Exhausted>,
    /// The content budget of GH-16.
    budget: Budget,
    /// For each installation, when each attempt of a request that created
    /// content was sent in the last [`BUDGET_HOUR`], oldest first.
    content: std::sync::Mutex<HashMap<u64, VecDeque<Instant>>>,
}

/// The requests of a gateway that ended in a Transient failure or a rate
/// limit after the last of their attempts (GH-14): what the daemon reads
/// to tell such a failure of a call from any other, and backs off from
/// (8.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Exhausted {
    /// How many there were since the gateway was made.
    pub count: u64,
    /// When the rate limit that the last of them met ends, where it met one.
    pub until: Option<SystemTime>,
}

tokio::task_local! {
    /// The requests of one caller of [`counted`] that ended exhausted.
    static CALLER: std::cell::Cell<Exhausted>;
}

/// Awaits `future` as one caller of every gateway, with the requests that
/// it made which ended in a Transient failure or a rate limit after their
/// last attempt counted apart from those of every other caller: what the
/// daemon reads of one run while others go on beside it (8.6, 8.3).
pub async fn counted<F: std::future::Future>(future: F) -> (F::Output, Exhausted) {
    CALLER
        .scope(std::cell::Cell::new(Exhausted::default()), async {
            let output = future.await;
            (output, CALLER.with(std::cell::Cell::get))
        })
        .await
}

impl fmt::Debug for Gateway {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Gateway")
            .field("backoff", &self.backoff)
            .finish_non_exhaustive()
    }
}

/// What an attempt came to.
enum Outcome {
    /// A response that is not retried.
    Done(Response),
    /// An attempt to retry after the wait, of the class, for the reason.
    Retry(Duration, Failure, String),
}

impl Gateway {
    /// A gateway to the REST API at `base`, [`API`] outside a test.
    ///
    /// # Errors
    ///
    /// Where `base` is no URI, or the client cannot be built.
    pub fn new(base: &str, timer: Arc<dyn Timer>, backoff: Backoff) -> Result<Self, Error> {
        Ok(Self {
            client: client(base)?,
            base: base.trim_end_matches('/').to_owned(),
            timer,
            backoff,
            queue: std::sync::Mutex::new(Queue::default()),
            reads: Semaphore::new(READS_IN_FLIGHT),
            cache: None,
            witness: None,
            exhausted: std::sync::Mutex::new(Exhausted::default()),
            budget: Budget::DEFAULT,
            content: std::sync::Mutex::new(HashMap::new()),
        })
    }

    /// The gateway, with `budget` the content budget of GH-16 in the place
    /// of [`Budget::DEFAULT`].
    #[must_use]
    pub fn budgeted(self, budget: Budget) -> Self {
        Self { budget, ..self }
    }

    /// How many attempts of requests that create content were sent for
    /// `installation` in the last hour (GH-16).
    #[must_use]
    pub fn content_sent(&self, installation: u64) -> usize {
        let now = self.timer.now();
        let mut content = self.content();
        content.get_mut(&installation).map_or(0, |sent| {
            prune(sent, now);
            sent.len()
        })
    }

    /// Whether the content budget of `installation` is nearly used, so that
    /// the daemon claims no new issue on its repositories (GH-16, 8.3).
    #[must_use]
    pub fn nearly_used(&self, installation: u64) -> bool {
        self.content_sent(installation) >= self.budget.nearly_used
    }

    fn content(&self) -> std::sync::MutexGuard<'_, HashMap<u64, VecDeque<Instant>>> {
        self.content
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Waits until an attempt of `request`, where it creates content for an
    /// installation, keeps the count under the budget of GH-16, and counts
    /// it. Only the sender that holds the turn of the queue waits here, so
    /// the mutations behind it wait with it, and none is dropped (GH-13).
    /// One wait is enough: only that sender counts, so once the first that
    /// was counted is an hour old, it leaves the count.
    async fn within_budget(&self, request: &Request) {
        let Some(installation) = request
            .auth
            .installation()
            .filter(|_| request.creates_content())
        else {
            return;
        };
        let wait = {
            let now = self.timer.now();
            let mut content = self.content();
            let sent = content.entry(installation).or_default();
            prune(sent, now);
            match sent.front() {
                // The count stays under the budget.
                Some(first) if sent.len() + 1 >= self.budget.per_hour.max(2) => {
                    Some(*first + BUDGET_HOUR - now)
                }
                _ => None,
            }
        };
        if let Some(wait) = wait {
            self.timer.sleep(wait).await;
        }
        let now = self.timer.now();
        let mut content = self.content();
        let sent = content.entry(installation).or_default();
        prune(sent, now);
        sent.push_back(now);
    }

    /// The requests that ended in a Transient failure or a rate limit after
    /// their last attempt, so far.
    #[must_use]
    pub fn exhausted(&self) -> Exhausted {
        *self
            .exhausted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The gateway, with `witness` shown each request that it is given. It
    /// changes nothing of what is sent, or when.
    #[doc(hidden)]
    #[must_use]
    pub fn witnessed(self, witness: Witness) -> Self {
        Self {
            witness: Some(witness),
            ..self
        }
    }

    /// The gateway, with `cache` the cache of its reads (GH-14).
    #[must_use]
    pub fn cached(self, cache: Arc<dyn Cache>) -> Self {
        Self {
            cache: Some(cache),
            ..self
        }
    }

    /// The base of the REST API, without a trailing `/`.
    #[must_use]
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The timer of the gateway.
    #[must_use]
    pub fn timer(&self) -> &dyn Timer {
        self.timer.as_ref()
    }

    /// Sends `request`, a mutation through the serial queue and a read
    /// within the bound and through the cache, and retries it as GH-14 says.
    ///
    /// # Errors
    ///
    /// [`Error::Exhausted`] where the last attempt still met a transient
    /// failure or a rate limit, and [`Error::Invalid`] where the request
    /// cannot be built.
    pub async fn send(&self, request: &Request) -> Result<Response, Error> {
        if let Some(witness) = &self.witness {
            witness(request);
        }
        if request.is_mutation() {
            return self.mutate(request).await;
        }
        let cache = self.cache.as_deref().filter(|_| request.cacheable());
        let cached = cache.and_then(|cache| cache.get(&request.path));
        let etag = cached.as_ref().map(|cached| cached.etag.as_str());
        let response = self.attempts(request, false, etag).await?;
        Ok(match cache {
            Some(cache) => self.conditional(cache, &request.path, cached, response),
            None => response,
        })
    }

    /// What the answer to a read sent through `cache` with what it held,
    /// `cached`, comes to: the answer of the cache where it is a 304, and
    /// the answer itself, kept where it is a 200 with an `ETag` (GH-14).
    fn conditional(
        &self,
        cache: &dyn Cache,
        key: &str,
        cached: Option<Cached>,
        mut response: Response,
    ) -> Response {
        if response.status == StatusCode::NOT_MODIFIED
            && let Some(cached) = cached
        {
            if !response.headers.contains_key(LINK)
                && let Some(link) = cached
                    .link
                    .and_then(|link| HeaderValue::from_str(&link).ok())
            {
                response.headers.insert(LINK, link);
            }
            response.status = StatusCode::OK;
            response.body = cached.body;
            return response;
        }
        let etag = response
            .headers
            .get(ETAG)
            .and_then(|etag| etag.to_str().ok());
        if response.status == StatusCode::OK
            && let Some(etag) = etag
        {
            let link = response
                .headers
                .get(LINK)
                .and_then(|link| link.to_str().ok())
                .map(str::to_owned);
            let kept = Cached {
                etag: etag.to_owned(),
                link,
                body: response.body.clone(),
            };
            cache.put(key, kept, self.timer.wall());
        } else if cached.is_some() {
            cache.remove(key);
        }
        response
    }

    /// The serial queue of GH-13.
    fn queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Sends the mutation `request` through the queue, when its turn comes
    /// (GH-13, GH-15); or ends with the answer to the newer write that
    /// superseded it while it waited.
    async fn mutate(&self, request: &Request) -> Result<Response, Error> {
        let (sender, receiver) = oneshot::channel();
        {
            let mut queue = self.queue();
            let ticket = Ticket {
                request: request.clone(),
                senders: vec![sender],
            };
            queue.waiting.push(request.queued(), ticket);
            if !queue.busy {
                queue.grant_next();
            }
            // A sender holds the turn, this one where no other did.
            debug_assert!(queue.busy, "a mutation waits with the queue free");
        }
        let mut waiter = Waiter {
            gateway: self,
            receiver,
        };
        let grant = (&mut waiter.receiver).await;
        let (request, superseded, followers) = match grant {
            Ok(Grant::Turn {
                request,
                superseded,
                followers,
            }) => (request, superseded, followers),
            Ok(Grant::Ended(result)) => return result.map(Response::into_superseded),
            // Every sender in the queue is handed the turn or the answer, or
            // has given up, and the queue lives as long as `self`.
            Err(_) => {
                return Err(Error::Invalid(format!(
                    "{} {} was given neither its turn nor an answer by the queue",
                    request.method, request.path
                )));
            }
        };
        let mut holder = Holder {
            gateway: self,
            request,
            followers: Some(followers),
        };
        let result = self.attempts(&holder.request, true, None).await;
        holder.finish(&result);
        if superseded {
            result.map(Response::into_superseded)
        } else {
            result
        }
    }

    async fn attempts(
        &self,
        request: &Request,
        mutation: bool,
        etag: Option<&str>,
    ) -> Result<Response, Error> {
        let attempts = self.backoff.attempts.max(1);
        let mut ended = (0, Failure::Transient, String::new());
        let mut after_transient = false;
        for attempt in 1..=attempts {
            if mutation {
                // GH-13: only the sender that holds the turn reads and sets
                // the time of the last send.
                let last = self.queue().last;
                if let Some(sent) = last {
                    let next = sent + MUTATION_SPACING;
                    let now = self.timer.now();
                    if next > now {
                        self.timer.sleep(next - now).await;
                    }
                }
                // GH-16: counted at the time of its send, after every wait.
                self.within_budget(request).await;
                self.queue().last = Some(self.timer.now());
            }
            let outcome = if mutation {
                self.once(request, attempt, etag).await?
            } else {
                // GH-14: the turn of a read, for this attempt alone.
                // The semaphore is never closed, so the turn always comes.
                let _turn = self.reads.acquire().await.ok();
                self.once(request, attempt, etag).await?
            };
            let (wait, failure, last) = match outcome {
                Outcome::Done(response) => {
                    return Ok(Response {
                        after_transient,
                        ..response
                    });
                }
                Outcome::Retry(wait, failure, last) => (wait, failure, last),
            };
            after_transient |= failure == Failure::Transient;
            ended = (attempt, failure, last);
            if attempt == attempts || wait > self.backoff.longest_wait {
                break;
            }
            self.timer.sleep(wait).await;
        }
        let (attempts, failure, last) = ended;
        let until = match failure {
            Failure::RateLimited { until } => Some(until),
            Failure::Transient | Failure::Permanent => None,
        };
        {
            let mut exhausted = self
                .exhausted
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            exhausted.count += 1;
            exhausted.until = until;
        }
        // The caller's own count, where it is counted apart.
        let _ = CALLER.try_with(|caller| {
            caller.set(Exhausted {
                count: caller.get().count + 1,
                until,
            });
        });
        Err(Error::Exhausted {
            method: request.method.clone(),
            path: request.path.clone(),
            attempts,
            last,
            failure,
        })
    }

    /// One attempt.
    async fn once(
        &self,
        request: &Request,
        attempt: u32,
        etag: Option<&str>,
    ) -> Result<Outcome, Error> {
        let built = build(request, etag)?;
        let response = match self.client.execute(built).await {
            Ok(response) => response,
            Err(error) => {
                return Ok(Outcome::Retry(
                    self.jittered(attempt),
                    Failure::Transient,
                    format!("a network error: {error}"),
                ));
            }
        };
        let (parts, body) = response.into_parts();
        let body = match body.collect().await {
            Ok(body) => body.to_bytes().to_vec(),
            Err(error) => {
                return Ok(Outcome::Retry(
                    self.jittered(attempt),
                    Failure::Transient,
                    format!("a network error in the body: {error}"),
                ));
            }
        };
        let response = Response {
            method: request.method.clone(),
            path: request.path.clone(),
            status: parts.status,
            headers: parts.headers,
            body,
            after_transient: false,
            superseded: false,
        };
        Ok(self.classify(response, request.query, attempt))
    }

    /// What a response comes to (8.6, GH-14).
    fn classify(&self, response: Response, query: bool, attempt: u32) -> Outcome {
        let status = response.status;
        if status.is_server_error() {
            return Outcome::Retry(
                self.jittered(attempt),
                Failure::Transient,
                format!("{status}: {}", message(&response.body)),
            );
        }
        let refused = if status == StatusCode::FORBIDDEN || status == StatusCode::TOO_MANY_REQUESTS
        {
            Some(message(&response.body))
        } else if query {
            serde_json::from_slice::<Answer<serde::de::IgnoredAny>>(&response.body)
                .ok()
                .and_then(|answer| query_errors(&answer))
        } else {
            None
        };
        let Some(refused) = refused else {
            return Outcome::Done(response);
        };
        let headers = &response.headers;
        let now = self.timer.wall();
        let wait = if let Some(seconds) = number(headers, "retry-after") {
            Duration::from_secs(seconds)
        } else if number(headers, "x-ratelimit-remaining") == Some(0)
            && let Some(reset) = number(headers, "x-ratelimit-reset")
        {
            let reset = UNIX_EPOCH + Duration::from_secs(reset);
            reset.duration_since(now).unwrap_or(Duration::ZERO)
        } else if status == StatusCode::TOO_MANY_REQUESTS
            || refused.to_ascii_lowercase().contains("rate limit")
        {
            self.jittered(attempt).max(SECONDARY_WAIT)
        } else {
            return Outcome::Done(response);
        };
        Outcome::Retry(
            wait,
            Failure::RateLimited { until: now + wait },
            format!("{status}: {refused}"),
        )
    }

    /// The backoff after `attempt`, with equal jitter: half of it and a
    /// random part of the other half.
    fn jittered(&self, attempt: u32) -> Duration {
        let delay = self.backoff.delay(attempt);
        delay / 2 + (delay / 2).mul_f64(self.timer.jitter().clamp(0.0, 1.0))
    }
}

impl Response {
    /// The answer, as the answer to a write that superseded the one that
    /// asked (GH-13).
    fn into_superseded(self) -> Self {
        Self {
            superseded: true,
            ..self
        }
    }
}

impl Request {
    /// What the queue of GH-13 reads of the request, a mutation: its run,
    /// its priority (GH-15), and the object that it writes whole, at its
    /// path.
    fn queued(&self) -> Mutation {
        Mutation {
            run: self.class.and_then(|class| class.run),
            priority: self
                .class
                .map_or(Priority::Transition, |class| class.priority),
            object: self.object.map(|object| (object, self.path.clone())),
        }
    }
}

/// The serial queue of GH-13.
#[derive(Default)]
struct Queue {
    /// The mutations that wait (GH-15).
    waiting: Waiting<Ticket>,
    /// Whether a sender holds the turn: from when it is given it until its
    /// mutation ended, its retries included.
    busy: bool,
    /// When the last mutation was sent, a retry included.
    last: Option<Instant>,
}

impl Queue {
    /// Passes on the turn to send `request`, which a sender gave up, to the
    /// first of `followers` that still waits, or else to the next mutation.
    /// A follower sends it again where it may have reached GitHub already:
    /// only a write of a whole object has followers, so the second send
    /// changes nothing (GH-13).
    fn pass_on(&mut self, request: Request, followers: Vec<oneshot::Sender<Grant>>) {
        if !hand_over(request, followers, true) {
            self.grant_next();
        }
    }

    /// Gives the turn to the next mutation that a sender still waits for, or
    /// leaves the queue free where there is none.
    fn grant_next(&mut self) {
        while let Some(ticket) = self.waiting.pop() {
            if hand_over(ticket.request, ticket.senders, false) {
                self.waiting.sent();
                self.busy = true;
                return;
            }
        }
        self.busy = false;
    }
}

/// What a sender that waits in the queue is given.
enum Grant {
    /// The turn: send `request` and hand its result to `followers`. It is
    /// the newer write that superseded the sender's own where `superseded`.
    Turn {
        request: Request,
        superseded: bool,
        followers: Vec<oneshot::Sender<Grant>>,
    },
    /// The result of the newer write that superseded the sender's own.
    Ended(Result<Response, Error>),
}

/// A mutation that waits: the request, and the senders that wait for it,
/// its own first and then those of the writes that it superseded.
struct Ticket {
    request: Request,
    senders: Vec<oneshot::Sender<Grant>>,
}

impl Supersede for Ticket {
    fn absorb(&mut self, older: Self) {
        self.senders.extend(older.senders);
    }
}

/// Gives the turn to send `request` to the first of `senders` that still
/// waits, with the others as its followers; `false` where none does. The
/// first is the request's own sender unless `superseded`.
fn hand_over(
    mut request: Request,
    mut senders: Vec<oneshot::Sender<Grant>>,
    mut superseded: bool,
) -> bool {
    while !senders.is_empty() {
        let first = senders.remove(0);
        let grant = Grant::Turn {
            request,
            superseded,
            followers: senders,
        };
        match first.send(grant) {
            Ok(()) => return true,
            Err(Grant::Turn {
                request: back,
                followers,
                ..
            }) => {
                request = back;
                senders = followers;
                superseded = true;
            }
            Err(Grant::Ended(_)) => return false,
        }
    }
    false
}

/// A sender that waits for its turn. One that gives up passes on a turn
/// that it was given and did not take.
struct Waiter<'a> {
    gateway: &'a Gateway,
    receiver: oneshot::Receiver<Grant>,
}

impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        self.receiver.close();
        if let Ok(Grant::Turn {
            request, followers, ..
        }) = self.receiver.try_recv()
        {
            self.gateway.queue().pass_on(request, followers);
        }
    }
}

/// The sender that holds the turn. Where it gives up before its mutation
/// ended, a follower sends the mutation in its place, or the next mutation
/// gets the turn.
struct Holder<'a> {
    gateway: &'a Gateway,
    request: Request,
    /// The senders of the writes that the request superseded; `None` once
    /// the mutation ended and the turn went on.
    followers: Option<Vec<oneshot::Sender<Grant>>>,
}

impl Holder<'_> {
    /// Hands `result` to the followers and the turn to the next mutation.
    fn finish(&mut self, result: &Result<Response, Error>) {
        for follower in self.followers.take().into_iter().flatten() {
            let _ = follower.send(Grant::Ended(result.clone()));
        }
        self.gateway.queue().grant_next();
    }
}

impl Drop for Holder<'_> {
    fn drop(&mut self) {
        if let Some(followers) = self.followers.take() {
            let request = self.request.clone();
            self.gateway.queue().pass_on(request, followers);
        }
    }
}

/// Forgets the sends of `sent` that are an hour old at `now` (GH-16).
fn prune(sent: &mut VecDeque<Instant>, now: Instant) {
    while sent
        .front()
        .is_some_and(|first| now.duration_since(*first) >= BUDGET_HOUR)
    {
        sent.pop_front();
    }
}

/// A header that holds a whole number.
fn number(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

/// The octocrab client to `base`: no credential, no retry, no redirect.
fn client(base: &str) -> Result<Octocrab, Error> {
    Octocrab::builder()
        .base_uri(base)
        .map_err(|error| Error::Invalid(format!("{base} is no base URI: {error}")))?
        .set_connect_timeout(Some(CONNECT_TIMEOUT))
        .set_read_timeout(Some(READ_TIMEOUT))
        .set_write_timeout(Some(READ_TIMEOUT))
        .build()
        .map_err(|error| Error::Invalid(format!("the HTTP client cannot be built: {error}")))
}

/// The request that octocrab sends, with the version of GH-17, and with
/// `If-None-Match` where the cache holds `etag` (GH-14).
fn build(request: &Request, etag: Option<&str>) -> Result<http::Request<Vec<u8>>, Error> {
    let invalid = |error: String| {
        Error::Invalid(format!(
            "{} {} cannot be built: {error}",
            request.method, request.path
        ))
    };
    let mut builder = http::Request::builder()
        .method(request.method.clone())
        .uri(request.path.as_str())
        .header(ACCEPT, MEDIA_TYPE)
        .header(API_VERSION_HEADER, API_VERSION);
    if let Some(token) = request.auth.bearer() {
        let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| invalid("the credential is no header value".to_owned()))?;
        value.set_sensitive(true);
        builder = builder.header(AUTHORIZATION, value);
    }
    if let Some(etag) = etag {
        let value = HeaderValue::from_str(etag)
            .map_err(|_| invalid("the cached ETag is no header value".to_owned()))?;
        builder = builder.header(IF_NONE_MATCH, value);
    }
    let body = match &request.body {
        Some(body) => {
            builder = builder.header(CONTENT_TYPE, "application/json");
            serde_json::to_vec(body).map_err(|error| invalid(error.to_string()))?
        }
        None => Vec::new(),
    };
    builder
        .body(body)
        .map_err(|error| invalid(error.to_string()))
}

/// The client of [`Gateway`] alone, for the test of 19.2 that a failed
/// `POST` is not sent again by it.
///
/// # Errors
///
/// As [`Gateway::new`].
#[doc(hidden)]
pub async fn send_once(base: &str, request: &Request) -> Result<StatusCode, Error> {
    let response = client(base)?
        .execute(build(request, None)?)
        .await
        .map_err(|error| Error::Invalid(error.to_string()))?;
    Ok(response.status())
}
