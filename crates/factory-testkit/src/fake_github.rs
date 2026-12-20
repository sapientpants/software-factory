//! `fake-github`: a stateful HTTP fake of the REST calls and the GraphQL
//! queries that the gateway makes, hosted by the test process (19.4, D-46).
//!
//! It starts here with the calls of App authentication (GH-12) and of the
//! App check of `sf doctor` (CLI-1), and each later call joins it in the
//! change that adds the call to the adapter. Where a probe saw GitHub answer
//! a call, the fake answers as GitHub did: `docs/research/17-scratch-app.md`
//! and probes P-5, P-8, P-25, P-38, P-45, P-52, P-54 and P-56 of `docs/research/probes.md`, as
//! the scratch App.
//!
//! | Call | Credential | Answer |
//! |---|---|---|
//! | `GET /app` | the App's JSON Web Token | the App, with its permissions; any other credential gets `401 A JSON web token could not be decoded`, as an installation token did in P-5 |
//! | `GET /repos/{o}/{r}/installation` | the App's token | the installation, or `404 Not Found` where the App is not installed on the repository, as in `17-scratch-app` |
//! | `POST /app/installations/{id}/access_tokens` | the App's token | `201` with a token valid for one hour, its permissions and the repositories that `repositories` named, as in P-5 |
//! | `GET /installation/repositories` | an installation token | the repositories that the token was restricted to, as in P-5 |
//! | `GET /repos/{o}/{r}/labels` | an installation token of the repository, as for each call below | its labels, as in P-25 |
//! | `GET /repos/{o}/{r}/rules/branches/{branch}` | | the rules that a test gave the name, whether or not there is such a ref, as in P-45, each entry as the test wrote it, with its `parameters`: each rule once for each ruleset that holds it, as in P-38. Of a repository that a test gave no rulesets ([`FakeGitHub::without_rulesets`]), `403 Upgrade to GitHub Pro or make this repository public to enable this feature.`, the answer that report 07 saw to `GET /repos/{o}/{r}/rulesets` on such a repository. This call was not sent there, so the answer is an inference |
//! | `GET /repos/{o}/{r}/rulesets/{id}` | | the ruleset where a rule that a test added names it, with its `id`, `name`, `target`, `source_type`, `source`, `enforcement`, `created_at`, `updated_at` and its rules, as GitHub documents it, and no `bypass_actors`, as P-14 saw the scratch App's token read it. Its `current_user_can_bypass` is `never` until a test puts the App on its bypass list ([`FakeGitHub::bypass_ruleset`]), which gives the mode that the App's token read there. Its `updated_at` is `2026-11-19T10:00:00Z` until a test changes it ([`FakeGitHub::change_ruleset`]), which sets it to the fake's clock. `404 Not Found` for a ruleset that no rule names, and the 403 of the rules read on a repository without rulesets, neither of which was observed |
//! | `GET /repos/{o}/{r}/collaborators/{username}/permission` | | the permission and the role, as in P-8: `read` for a User without a role, `none` and an empty role for a bot. An account that the fake does not know gets a 404, which was not observed |
//! | `GET /users/{login}` | any installation token | the account, a bot under its login with `[bot]`, as in P-8 |
//! | `POST /repos/{o}/{r}/issues/{n}/comments` | an installation token that holds `issues: write` | `201` with the comment, written by the App's bot account, as GitHub documents it; `403 Resource not accessible by integration` for a token without that permission, and `404 Not Found` for an issue that is not there. None of it was observed |
//! | `GET /repos/{o}/{r}/issues/{n}/comments` | an installation token of the repository | the comments of the issue, the oldest first, each with its `id`, `body`, `user`, `created_at` and `updated_at`, in pages, as GitHub documents it, which was not observed |
//! | `PATCH /repos/{o}/{r}/issues/comments/{id}` | `issues: write` | `200` with the comment, its `body` the one that the request names, as GitHub documents it, which was not observed; `404 Not Found` for a comment that the repository's issues do not hold, and `422` for a request without a `body` |
//! | `GET /repos/{o}/{r}` | | the repository, with its `id`, the one that its installation lists, and its `default_branch`, `main` unless a test named another, as in P-47 |
//! | `GET /repos/{o}/{r}/git/ref/heads/{branch}` | | the ref, with the SHA of the commit at its head, as in P-47; `404 Not Found` for a branch that is not there, which was not observed. Of a repository that a test gave a bare repository ([`FakeGitHub::attach_git`]), the head is that repository's, where a push moves it |
//! | `GET /repos/{o}/{r}/git/matching-refs/heads/{prefix}` | | every branch whose name starts with the prefix, each as the ref of the call above, in the order of the names, in pages, as P-1 saw GitHub list a branch of the prefix |
//! | `GET /repos/{o}/{r}/compare/{base}...{head}` | | the comparison with its `status`: `identical` for one commit, `ahead` where the default branch was at `base` before it was at `head`, and `behind` the other way, since the fake's commits hold no parents and each was the head of the default branch once; never `diverged`; `404 Not Found` where either was never that head. GitHub documents the `status`, which was not observed |
//! | `GET /repos/{o}/{r}/git/trees/{sha}` | | the tree, or that of a commit with the commit's SHA, each entry with its `mode` and `type`, and a blob with its `size`, which the read of `AGENTS.md` takes (AG-2b), as in P-47; `404 Not Found` for any other SHA, as in P-47. With `recursive`, every entry below it too, each by its path from the tree, as GitHub documents the parameter, which was not observed |
//! | `GET /repos/{o}/{r}/git/blobs/{sha}` | | the blob in base64, with a line break after every 60 characters, as in P-47; `404 Not Found` for any other SHA, which was not observed. A blob has the SHA that Git gives its bytes ([`blob_sha`]), so that a file that two commits hold alike has one blob, which the workflow audit compares with those that the operator acknowledged (VAL-6a); the trees and the commits have SHAs of the fake's own |
//! | `POST /repos/{o}/{r}/git/refs` | an installation token that holds `contents: write`, as for each write below | `201` with the ref; a `422` with the message that P-1 saw for each fault: `Object does not exist` before anything else, `Reference already exists`, and `Reference update failed` for a tree or a blob and for a name that collides with another branch's. Under a rule of type `creation`, or `required_status_checks` without `do_not_enforce_on_create`, `422 Reference update failed` whether the ref exists or not, as in P-45. A token without the permission gets `403 Resource not accessible by integration`, and a request without a credential `401 Requires authentication` (P-1) |
//! | `PATCH /repos/{o}/{r}/git/refs/heads/{branch}` | | the ref at `sha`, with `force`; a rule of type `update`, or of type `non_fast_forward` for a forced update, refuses it with a `422` that names the rule, as in P-45. Without `force` an update to another commit is refused, since the fake keeps no history to tell a fast-forward by, which was not observed |
//! | `POST /repos/{o}/{r}/issues` | `issues: write` | `201` with the issue and its `node_id`, opened by the App's bot under the next number of the repository's issues, with the `title`, the `body` and the `labels` of the request, each label added by the bot at the creation of the issue, so that its `labeled` event has the time of the creation, and created where the repository lacks it, as the add of a label does in P-25; `422` for a request without a `title`, as GitHub documents it. None of it was observed (6.5) |
//! | `PATCH /repos/{o}/{r}/issues/{n}` | `issues: write` | `200` with the issue; a `body` is its body from then on, an edit by the App's bot, and a `state` of `closed` closes it as the App's bot with the `state_reason` that the request names, as GitHub documents it, which was not observed; `404 Not Found` for an issue that is not there |
//! | `GET /repos/{o}/{r}/issues/{n}/events` | an installation token of the repository | of a pull request, a `ready_for_review` event for each time that the mutation `markPullRequestReadyForReview` took it out of draft, the oldest first, each with its `id`, `event` and `created_at`, as GitHub documents the event, which was not observed; of an issue, an empty list, since the fake keeps no other event in this form; `404 Not Found` for a number that is none |
//! | `DELETE /repos/{o}/{r}/git/refs/heads/{branch}` | `contents: write` | `204`, and the branch is gone; `422 Reference does not exist` for a branch that is not there, as GitHub documents it, which was not observed |
//! | `GET /repos/{o}/{r}/issues` | | the issues in the `state` that `state` names, `open` where it names none, that carry every label that `labels` names, that the account whose login in REST `creator` names opened, where it names one, and whose `updated_at` is at or after `since`, where it names one, the newest first, by `updated_at` where `sort` is `updated` and by creation otherwise, in pages, each with its `number`, `node_id`, `state`, `title`, `body`, `user`, `labels`, `created_at` and `updated_at`, as GitHub documents it, which was not observed (GH-18, GH-19). An issue's `updated_at` is its creation or its latest change, a comment that the App writes among them. No pull request is listed: the fake keeps them apart from the issues, and the daemon reads the run of one on every tick |
//! | `GET /repos/{o}/{r}/issues/{n}` | an installation token of the repository, or of another where this one is public ([`FakeGitHub::make_private`]) | the issue with its `state`, its `state_reason` (`completed` for a close that named none), its `body`, its labels and its `issue_dependencies_summary`: `blocked_by` the open blockers and `total_blocked_by` all of them, whoever may read them, and `blocking` and `total_blocking` the same of the issues that it blocks, as in P-52; `404 Not Found` for an issue of a private repository that the token does not hold, as in P-52, and for one that is not there |
//! | `GET /repos/{o}/{r}/issues/{n}/labels` | | the labels that the issue carries, as GitHub documents it, which was not observed |
//! | `POST /repos/{o}/{r}/issues/{n}/labels` | `issues: write` | adds each label that the issue lacks, as the App's bot, and creates a label that the repository lacks, as in P-25; `200` with the issue's labels |
//! | `DELETE /repos/{o}/{r}/issues/{n}/labels/{name}` | `issues: write` | removes the label as the App's bot, `200` with the labels left; `404 Label does not exist` for a label that the issue does not carry, as GitHub documents it, which was not observed |
//! | `GET /repos/{o}/{r}/pulls` | | the pull requests of the head `owner:branch` that `head` names, in the `state` that `state` names (`open` where it names none), the newest first, as GitHub documents it, which was not observed |
//! | `GET /repos/{o}/{r}/pulls/{n}` | | the pull request with its `node_id`, its `draft`, its `state` and `merged`, and the head that it had when it was closed or merged, as GitHub documents it, which was not observed; `404 Not Found` for a number that is none |
//! | `GET /repos/{o}/{r}/pulls/{n}/reviews` | | the reviews that a test submitted, the oldest first, each with its `state`, its `body`, its `user` with `type`, its `commit_id` and its `submitted_at`, the fake's clock when the test submitted it, as GitHub documents it, which was not observed |
//! | `GET /repos/{o}/{r}/pulls/{n}/reviews/{id}/comments` | | the line comments of the review, in the order submitted, each with its `user`, `path`, `line` (`null` for one on no line of the current diff) and `body`, as GitHub documents it, which was not observed; `404 Not Found` for a review that is none |
//! | `GET /repos/{o}/{r}/pulls/{n}/requested_reviewers` | | the accounts that a review is requested from as `users`, and no `teams`; a review that an account submits takes it off, as GitHub documents it, which was not observed |
//! | `POST /repos/{o}/{r}/pulls/{n}/requested_reviewers` | `pull_requests: write` | `201` with the pull request, each login of `reviewers` requested once; a `422` where a login has no role on the repository, as GitHub documents it for one that is no collaborator, which was not observed |
//! | `POST /repos/{o}/{r}/pulls` | `pull_requests: write` | `201` with the pull request, a draft where `draft` says so, opened by the App's bot under the next number of the repository's issues, whose labels are its own; a `422 Validation Failed` where the head or the base is no branch, or an open pull request has the head already, as GitHub documents it, which was not observed |
//! | `GET /repos/{o}/{r}/commits/{sha}/check-runs` | an installation token of the repository | `{ total_count, check_runs }` with the check runs on the commit, those that a test made ([`FakeGitHub::add_check_run`]) and those that an App created, the newest first, in pages, each with its `external_id` and its `output`; with `filter=latest`, the default, the newest of each name from each App, and with `filter=all` every one; with `check_name` and `app_id`, those of that name and of that App, as GitHub documents it, which was not observed |
//! | `POST /repos/{o}/{r}/check-runs` | `checks: write` | `201` with the check run of the token's App on `head_sha`, with the `name`, the `external_id`, the `status`, the `conclusion` and the `output` that the request names, a `conclusion` making it `completed`; `422` for a request without `name` or `head_sha`, as GitHub documents it, which was not observed |
//! | `PATCH /repos/{o}/{r}/check-runs/{id}` | `checks: write` | `200` with the check run, changed as the request names; `404 Not Found` for an id that is none, and `403 Resource not accessible by integration` for a run of another App, which is a guess. None of it was observed |
//! | `GET /repos/{o}/{r}/actions/jobs/{id}` | an installation token of the repository | the job of GitHub Actions that a test gave the check run `id` ([`FakeGitHub::add_job`]), with its `steps`, each with its `name`, `conclusion`, `started_at` and `completed_at`, as GitHub documents it; `404 Not Found` for a check run without a job. Not observed |
//! | `GET /repos/{o}/{r}/actions/jobs/{id}/logs` | | `302` with a `Location` of the fake, `/_job-logs/{o}/{r}/{id}`, whose `GET` needs no credential and answers the job's log as plain text, as GitHub documents the download URL; `404 Not Found` for a check run without a job. Not observed |
//! | `PATCH /repos/{o}/{r}/pulls/{n}` | `pull_requests: write` | the pull request with the `title`, the `body` and the `state` that the request names: `closed` closes it, as GitHub documents it, which was not observed |
//! | `GET`, `POST /{o}/{r}.git/{info/refs, git-upload-pack, git-receive-pack}` | none for a fetch; for a push an installation token of the repository that holds `contents: write`, as the password of HTTP Basic | git's smart HTTP protocol, served by `git http-backend` over the bare repository of [`FakeGitHub::attach_git`]. A push without a credential gets `401` with `WWW-Authenticate: Basic`, which makes git ask its credential helper. A push that [`FakeGitHub::refuse_push`] refuses meets a `pre-receive` hook that prints the lines of the test, as a rule's refusal names its rule (P-45) |
//! | `POST /graphql` | | the query of the capability probe (4.3): of a repository and none of its issues, `hasIssuesEnabled`, `rulesets` with a node for each ruleset that a rule a test added names, `mergeQueue`, `issueTypes`, `issueFields`, and `issues` with `subIssuesSummary` and `issueDependenciesSummary`, as P-54 saw GitHub answer for the scratch repository: rulesets, issue types `Task`, `Bug` and `Feature`, no merge queue and no issue field. [`FakeGitHub::offer_every_feature`] gives it a merge queue and an issue field, which was not observed, and [`FakeGitHub::offer_no_feature`] no rulesets, no issue types and its issues switched off, with `rulesets` null and an error of type `FORBIDDEN` at its path, which was not observed either. A repository that the token does not hold is null, with an error of type `NOT_FOUND`. And a query of one issue, with the fields that it selects of its state, title, body, labels, edit history, events and comments, each list in pages as in P-8: the claim's, and the read of ORCH-9, which selects no list but the labels. Of its blockers ([`FakeGitHub::add_blocker`]), the counts of `issueDependenciesSummary`, as REST gives them, and the connection `blockedBy`, the blocker added last first, each with its `number`, `state`, `stateReason`, `closed` and `repository { nameWithOwner }`, paged by `first` and `after` with a cursor for each place, as in P-52. A blocker of a private repository that the token does not hold is in no page and in no `totalCount`, as in P-52. Adding or removing a blocker moves neither issue's `updated_at`, as in P-52, and leaves no event on the timeline, where GitHub leaves one. An issue that is not there is null, with an error of type `NOT_FOUND`, as GitHub answered the adapter's query on 2026-12-01, sent with the operator's token. And a query of the `node` of a comment, with its `bodyHTML` rendered after what P-15 saw (`render.rs`); a node that is not there is null, with an error of type `NOT_FOUND`. And the mutation `markPullRequestReadyForReview` of a pull request by its node id, which it takes out of draft for a token with `pull_requests: write`, as GitHub documents it, which was not observed. And the mutation `pinIssue` of an issue by its node id, which pins it for a token with `issues: write`, as the scratch App pinned one in P-56 ([`FakeGitHub::pinned`]); GitHub's limit on the pinned issues of a repository is not kept |
//!
//! A list of the REST API comes in pages of 30, or of `per_page` up to 100,
//! with a `Link` header that names the next page and the last one, as P-8 saw
//! for the events of an issue. A page after the last is empty.
//!
//! The fake verifies the signature of a JSON Web Token with the public key
//! of the App it names, and that it is no longer valid than the ten
//! minutes GitHub accepts. Every response names the API version that the
//! request named, in `X-GitHub-Api-Version-Selected`, as GitHub did in P-5.
//! Every answer carries a `Date`, the fake's clock to the second, as
//! GitHub's carries its own. A `GET` answered 200 carries an `ETag` of its
//! answer and of the installation token that read it, and a `GET` whose
//! `If-None-Match` names it is answered `304` with no body and no `Link`,
//! as in P-53; another token's ETag is no match, and the App's JSON Web
//! Token is no part of it. Every request is recorded, credentials as their
//! kind alone, with whether it was answered `304`. A test may
//! give one request of a method and a path an answer in place of its own
//! ([`FakeGitHub::refuse_once`]), also one that follows a number of such
//! requests ([`FakeGitHub::refuse_after`]), or the next requests whatever
//! they are ([`FakeGitHub::refuse_next`]).

mod checks;
mod git;
mod graphql;
mod pulls;
mod render;
mod repository;
mod transport;

use std::collections::{BTreeMap, BTreeSet};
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

pub use self::checks::{CheckRun, JobStep, StoredCheckRun};
pub use self::git::{DEFAULT_BRANCH, Entry, blob_sha};
use self::graphql::{Failed, Item, Node, Query};
pub use self::pulls::{LineComment, PullChange, PullRequest, PullState, Submitted};
pub use self::repository::{Actor, Change, Closer, LabelChange};
use self::repository::{Issue, Repository};

/// How long an installation token is valid, as in P-5.
pub const TOKEN_LIFETIME: Duration = Duration::from_secs(3600);

/// The longest a JSON Web Token may be valid, as GitHub documents it.
pub const JWT_LIMIT: Duration = Duration::from_secs(600);

/// What the id of an App's bot account is above the id of the App.
const BOT_IDS: u64 = 300_000_000;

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

/// A comment on an issue, as a test reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueComment {
    /// Its id in REST.
    pub id: u64,
    /// Its author's login as REST gives it, where GitHub names one.
    pub author: Option<String>,
    pub body: String,
    /// Whether it was edited since it was written.
    pub edited: bool,
}

/// An issue, as a test reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredIssue {
    pub number: u64,
    /// Its author's login as REST gives it, where GitHub names one.
    pub author: Option<String>,
    pub title: String,
    pub body: String,
    /// The labels that it carries, in the order they were added.
    pub labels: Vec<String>,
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
    /// Whether it was answered `304 Not Modified`: a `GET` whose
    /// `If-None-Match` named the ETag of its answer (P-53).
    pub not_modified: bool,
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
    bot: Actor,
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
    /// Answers that a later request of a method and a path gets in place
    /// of its own, each once, in order: after as many such requests as the
    /// count says have passed.
    targeted: Vec<(Method, String, usize, Refusal)>,
    /// The repositories, as `owner/repo`.
    repositories: BTreeMap<String, Repository>,
    /// The accounts, by their login in REST: the last that a test named by
    /// a login has it.
    accounts: BTreeMap<String, Actor>,
    /// The `git` that serves the Git transport, once a test attached a bare
    /// repository.
    git: Option<std::path::PathBuf>,
    /// The base URI of the fake, where a redirect points.
    url: String,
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
            git: None,
            targeted: Vec::new(),
            repositories: BTreeMap::new(),
            accounts: BTreeMap::new(),
            url: String::new(),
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

    fn know(&mut self, actor: &Actor) {
        self.accounts.insert(actor.rest_login(), actor.clone());
    }

    /// The id of the repository `name`: the one that its installation gave
    /// it, and 0 for one that no App is installed on.
    fn repository_id(&self, name: &str) -> u64 {
        self.installations
            .iter()
            .flat_map(|installation| &installation.repositories)
            .find(|(known, _)| known == name)
            .map_or(0, |(_, id)| *id)
    }

    fn repository(&mut self, name: &str) -> &mut Repository {
        self.repositories.entry(name.to_owned()).or_default()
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
            url: url.clone(),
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
        let mut state = lock(&self.state);
        let bot = Actor::bot(slug, BOT_IDS + id);
        state.know(&bot);
        state.apps.push(App {
            id,
            slug: slug.to_owned(),
            bot,
            public_der: key.public_der.clone(),
            permissions: map(permissions),
        });
    }

    /// The id that `GET /repos/{o}/{r}` gives `repository`: the one that its
    /// installation lists, and 0 for one that no App is installed on.
    #[must_use]
    pub fn repository_id(&self, repository: &str) -> u64 {
        lock(&self.state).repository_id(repository)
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

    /// The bot account of the App `app`, whose id is not the App's (P-8).
    #[must_use]
    pub fn bot(&self, app: u64) -> Option<Actor> {
        lock(&self.state)
            .apps
            .iter()
            .find(|known| known.id == app)
            .map(|known| known.bot.clone())
    }

    /// Adds the label `name` to `repository`, `owner/repo`.
    pub fn add_label(&self, repository: &str, name: &str) {
        let mut state = lock(&self.state);
        state.repository(repository).labels.push(name.to_owned());
    }

    /// Adds `entry` to the rules that GitHub lists for the name `branch`.
    pub fn add_rule(&self, repository: &str, branch: &str, entry: Value) {
        let mut state = lock(&self.state);
        let rules = &mut state.repository(repository).rules;
        rules.entry(branch.to_owned()).or_default().push(entry);
    }

    /// Changes the ruleset `id` of `repository` at the fake's clock, which
    /// moves its `updated_at` (DEP-4).
    pub fn change_ruleset(&self, repository: &str, id: u64) {
        let mut state = lock(&self.state);
        let now = iso(state.now);
        state
            .repository(repository)
            .rulesets_updated
            .insert(id, now);
    }

    /// Puts the App on the bypass list of the ruleset `id` of `repository`,
    /// with the mode that its token reads as `current_user_can_bypass`:
    /// `always`, `pull_requests_only` or `exempt` (P-14).
    pub fn bypass_ruleset(&self, repository: &str, id: u64, mode: &str) {
        lock(&self.state)
            .repository(repository)
            .rulesets_bypass
            .insert(id, mode.to_owned());
    }

    /// Gives `repository` the plan of a private repository of a Free
    /// personal account, which has no rulesets: the rules read gets a 403
    /// (4.1, `docs/research/07-gaps.md`).
    pub fn without_rulesets(&self, repository: &str) {
        lock(&self.state).repository(repository).without_rulesets = true;
    }

    /// Gives `repository` every feature of the capability probe (4.3):
    /// rulesets, a native merge queue on its default branch, issue types,
    /// an issue field, and issues, with their sub-issues and dependencies.
    pub fn offer_every_feature(&self, repository: &str) {
        let mut state = lock(&self.state);
        let repository = state.repository(repository);
        repository.without_rulesets = false;
        repository.merge_queue = true;
        repository.without_issue_types = false;
        repository.issue_fields = true;
        repository.without_issues = false;
    }

    /// Gives `repository` no feature of the capability probe (4.3): the
    /// plan of [`FakeGitHub::without_rulesets`], no merge queue, no issue
    /// types and no issue field, and its issues switched off.
    pub fn offer_no_feature(&self, repository: &str) {
        let mut state = lock(&self.state);
        let repository = state.repository(repository);
        repository.without_rulesets = true;
        repository.merge_queue = false;
        repository.without_issue_types = true;
        repository.issue_fields = false;
        repository.without_issues = true;
    }

    /// Makes `repository` private: a token that does not hold it may not
    /// read its issues, which a list of blockers then leaves out (P-52).
    pub fn make_private(&self, repository: &str) {
        lock(&self.state).repository(repository).private = true;
    }

    /// Adds the issue `blocker` of `of` to the blockers of the issue
    /// `number` of `repository`, as an account that may read both, with no
    /// change to either's `updated_at` (P-52).
    pub fn add_blocker(&self, repository: &str, number: u64, of: &str, blocker: u64) {
        let mut state = lock(&self.state);
        if let Some(issue) = state.repository(repository).issues.get_mut(&number) {
            issue.add_blocker(of, blocker);
        }
    }

    /// Commits a tree of `files`, each at its path from the root with `/`
    /// between the names, to the head of the default branch of
    /// `repository`, and gives the SHA of the commit. Its SHA and those of
    /// its objects are made up.
    pub fn commit(&self, repository: &str, files: &[(&str, Entry<'_>)]) -> String {
        let mut state = lock(&self.state);
        state.repository(repository).git.commit(files)
    }

    /// Commits a tree of `files` as [`FakeGitHub::commit`] does, under the
    /// SHA `sha` in the place of a made-up one: that of a commit of a real
    /// repository with the same files, which a test serves the host's fetch
    /// from, by its path or through the Git transport of the fake.
    pub fn commit_as(&self, repository: &str, sha: &str, files: &[(&str, Entry<'_>)]) {
        let mut state = lock(&self.state);
        state.repository(repository).git.commit_as(sha, files);
    }

    /// Has the branches of `repository` live in the bare repository `bare`,
    /// which the host pushes to (19.4): the REST API reads and writes their
    /// heads there from now on, and the Git transport of the fake serves it
    /// at `<url>/<owner>/<repo>.git`, with the `git` of the test process's
    /// `PATH`.
    ///
    /// # Panics
    ///
    /// Where no `git` is on the `PATH`.
    pub fn attach_git(&self, repository: &str, bare: &std::path::Path) {
        #[expect(clippy::expect_used, reason = "a fault of the test's host")]
        let git = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|dir| dir.join("git"))
            .find(|git| git.is_file())
            .expect("no git on PATH");
        let mut state = lock(&self.state);
        state.git = Some(git);
        state.repository(repository).git.attach(bare);
    }

    /// Has the next push to the bare repository of `repository` refused,
    /// with `lines` printed from the remote, as a rule of GitHub's refuses
    /// one (GH-22). Only a push through the Git transport of the fake meets
    /// it: git runs no hook of a repository that it pushes to by its path
    /// with the configuration of the host's commands.
    ///
    /// # Errors
    ///
    /// Where no bare repository is attached, or the hook cannot be written.
    pub fn refuse_push(&self, repository: &str, lines: &[&str]) -> std::io::Result<()> {
        let state = lock(&self.state);
        let bare = state
            .repositories
            .get(repository)
            .and_then(|repository| repository.git.bare())
            .ok_or_else(|| std::io::Error::other("no bare repository is attached"))?;
        transport::refuse_next_push(bare, lines)
    }

    /// Every pull request of `repository`, by its number.
    #[must_use]
    pub fn pull_requests(&self, repository: &str) -> Vec<PullRequest> {
        let state = lock(&self.state);
        state
            .repositories
            .get(repository)
            .map(pulls::listed)
            .unwrap_or_default()
    }

    /// Makes `change` to the pull request `number` of `repository` as a
    /// human would. A merge closes each issue that the body closes (see
    /// [`PullChange::Merge`]).
    pub fn change_pull_request(&self, repository: &str, number: u64, change: PullChange<'_>) {
        let mut state = lock(&self.state);
        let mut comment_ids = Vec::new();
        match change {
            PullChange::Review(actor, _) => state.know(actor),
            PullChange::Submit(submitted) => {
                state.know(submitted.user);
                for comment in submitted.comments {
                    state.know(comment.user);
                    comment_ids.push(state.id());
                }
            }
            _ => {}
        }
        let id = state.id();
        let now = state.now;
        let closed = pulls::change(
            state.repository(repository),
            number,
            change,
            (id, &comment_ids, now),
        );
        for issue in closed {
            change_issue(
                &mut state,
                repository,
                issue,
                None,
                Change::CloseThrough(Closer::PullRequest),
            );
        }
    }

    /// Edits the review `review` of the pull request `number` of
    /// `repository` as its author would: its body where `body` names one,
    /// and the text of each line comment that `comments` names by its index
    /// in the order submitted.
    pub fn edit_review(
        &self,
        repository: &str,
        number: u64,
        review: u64,
        body: Option<&str>,
        comments: &[(usize, &str)],
    ) {
        let mut state = lock(&self.state);
        pulls::edit_review(state.repository(repository), number, review, body, comments);
    }

    /// Makes `run` on the commit `sha` of `repository`, as its App would,
    /// and gives its id. A later run of the same name and App is newer, as a
    /// re-run of a job is.
    pub fn add_check_run(&self, repository: &str, sha: &str, run: CheckRun<'_>) -> u64 {
        let mut state = lock(&self.state);
        let id = state.id();
        state
            .repository(repository)
            .checks
            .push(checks::StoredCheckRun::new(id, Some(sha), run));
        id
    }

    /// Makes `run` stand on every commit of `repository`, as the job of a
    /// workflow that runs on each push would, and gives its id.
    pub fn add_check_run_on_every_commit(&self, repository: &str, run: CheckRun<'_>) -> u64 {
        let mut state = lock(&self.state);
        let id = state.id();
        state
            .repository(repository)
            .checks
            .push(checks::StoredCheckRun::new(id, None, run));
        id
    }

    /// Gives the check run `id` of `repository` a job of GitHub Actions with
    /// `steps` and `log` (VAL-9).
    pub fn add_job(&self, repository: &str, id: u64, steps: &[JobStep<'_>], log: &str) {
        let mut state = lock(&self.state);
        state
            .repository(repository)
            .jobs
            .insert(id, checks::StoredJob::new(steps, log));
    }

    /// Every check run of `repository`, the oldest first: those that a test
    /// made and those that an App created.
    #[must_use]
    pub fn check_runs(&self, repository: &str) -> Vec<StoredCheckRun> {
        let state = lock(&self.state);
        state
            .repositories
            .get(repository)
            .map(|repository| repository.checks.clone())
            .unwrap_or_default()
    }

    /// The head of `branch` of `repository`, where it is there.
    #[must_use]
    pub fn branch(&self, repository: &str, branch: &str) -> Option<String> {
        let state = lock(&self.state);
        state.repositories.get(repository)?.git.head(branch)
    }

    /// Makes `branch` of `repository` a branch at `sha`, as a push by
    /// someone else would.
    pub fn set_branch(&self, repository: &str, branch: &str, sha: &str) {
        let mut state = lock(&self.state);
        state.repository(repository).git.set_branch(branch, sha);
    }

    /// Deletes `branch` of `repository`, as the operator would.
    pub fn delete_branch(&self, repository: &str, branch: &str) {
        let mut state = lock(&self.state);
        state.repository(repository).git.delete_branch(branch);
    }

    /// The labels that the issue `number` carries.
    #[must_use]
    pub fn issue_labels(&self, repository: &str, number: u64) -> Vec<String> {
        let state = lock(&self.state);
        state
            .repositories
            .get(repository)
            .and_then(|repository| repository.issues.get(&number))
            .map(|issue| issue.labels().to_vec())
            .unwrap_or_default()
    }

    /// Every issue of `repository` that is no pull request, by its number.
    #[must_use]
    pub fn issues(&self, repository: &str) -> Vec<StoredIssue> {
        let state = lock(&self.state);
        state
            .repositories
            .get(repository)
            .map(|repository| {
                repository
                    .issues
                    .iter()
                    .filter(|(number, _)| !repository.pulls.contains_key(number))
                    .map(|(number, issue)| StoredIssue {
                        number: *number,
                        author: issue.author().map(Actor::rest_login),
                        title: issue.title().to_owned(),
                        body: issue.body().to_owned(),
                        labels: issue.labels().to_vec(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The numbers of the issues of `repository` that an App pinned.
    #[must_use]
    pub fn pinned(&self, repository: &str) -> Vec<u64> {
        let state = lock(&self.state);
        state
            .repositories
            .get(repository)
            .map(|repository| repository.pinned.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Whether the issue `number` is open, where it is there.
    #[must_use]
    pub fn issue_open(&self, repository: &str, number: u64) -> Option<bool> {
        let state = lock(&self.state);
        let repository = state.repositories.get(repository)?;
        Some(repository.issues.get(&number)?.is_open())
    }

    /// The `state_reason` of the close of the issue `number`, where a close
    /// named one.
    #[must_use]
    pub fn issue_state_reason(&self, repository: &str, number: u64) -> Option<String> {
        let state = lock(&self.state);
        let repository = state.repositories.get(repository)?;
        repository
            .issues
            .get(&number)?
            .state_reason()
            .map(str::to_owned)
    }

    /// The comments of the issue `number`, the oldest first, each with its
    /// id, its author's login as REST gives it, and its body.
    #[must_use]
    pub fn comments(&self, repository: &str, number: u64) -> Vec<IssueComment> {
        let state = lock(&self.state);
        state
            .repositories
            .get(repository)
            .and_then(|repository| repository.issues.get(&number))
            .map(|issue| {
                issue
                    .comments()
                    .iter()
                    .map(|comment| IssueComment {
                        id: comment.id,
                        author: comment.author.as_ref().map(Actor::rest_login),
                        body: comment.body.clone(),
                        edited: comment.edited.is_some(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Replaces the body of the comment `id` of `repository` with `body`,
    /// as its author's edit would, where the fake holds such a comment.
    pub fn rewrite_comment(&self, repository: &str, id: u64, body: &str) {
        let mut state = lock(&self.state);
        if let Some(comment) = state
            .repository(repository)
            .issues
            .values_mut()
            .find_map(|issue| issue.comment_mut(id))
        {
            body.clone_into(&mut comment.body);
        }
    }

    /// Each change of a label of the issue `number`, the oldest first.
    #[must_use]
    pub fn label_changes(&self, repository: &str, number: u64) -> Vec<LabelChange> {
        let state = lock(&self.state);
        state
            .repositories
            .get(repository)
            .and_then(|repository| repository.issues.get(&number))
            .map(Issue::label_changes)
            .unwrap_or_default()
    }

    /// Makes `branch` the default branch of `repository`.
    pub fn set_default_branch(&self, repository: &str, branch: &str) {
        let mut state = lock(&self.state);
        state.repository(repository).git.set_default_branch(branch);
    }

    /// Gives `actor` the role `role` on `repository`. The login of `actor`
    /// is then that account's, also where another had it.
    pub fn set_role(&self, repository: &str, actor: &Actor, role: &str) {
        let mut state = lock(&self.state);
        state.know(actor);
        let roles = &mut state.repository(repository).roles;
        roles.insert(actor.rest_login(), role.to_owned());
    }

    /// Opens an issue of `author` at the fake's time, and gives its number.
    /// An `author` of none is one that GitHub does not name.
    pub fn open_issue(
        &self,
        repository: &str,
        author: Option<&Actor>,
        title: &str,
        body: &str,
    ) -> u64 {
        let mut state = lock(&self.state);
        if let Some(author) = author {
            state.know(author);
        }
        let issue = Issue::new(state.now, author.cloned(), title, body);
        let issues = &mut state.repository(repository).issues;
        let number = issues.last_key_value().map_or(1, |(last, _)| last + 1);
        issues.insert(number, issue);
        number
    }

    /// Makes `change` to the issue `number` as `actor`, at the fake's time.
    /// An `actor` of none is one that GitHub does not name.
    pub fn change_issue(
        &self,
        repository: &str,
        number: u64,
        actor: Option<&Actor>,
        change: Change<'_>,
    ) {
        let mut state = lock(&self.state);
        if let Some(actor) = actor {
            state.know(actor);
        }
        change_issue(&mut state, repository, number, actor, change);
    }

    /// Makes `change` to the issue `number` as `actor` at `at`, a time that
    /// may lie behind the fake's: its events carry `at`, and the issue's
    /// `updated_at` moves to `at` where that is later. So a test makes a
    /// change that GitHub records but that a list since a later time leaves
    /// out, as one that the watermark of GH-18 missed.
    pub fn change_issue_at(
        &self,
        repository: &str,
        number: u64,
        actor: Option<&Actor>,
        change: Change<'_>,
        at: SystemTime,
    ) {
        let mut state = lock(&self.state);
        if let Some(actor) = actor {
            state.know(actor);
        }
        change_issue_at(&mut state, repository, number, actor, change, at);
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

    /// Gives the next request of `method` to `path`, its path without its
    /// query, `refusal` in place of its own answer, after it was recorded:
    /// once for each call, in the order of the calls.
    pub fn refuse_once(&self, method: &str, path: &str, refusal: &Refusal) {
        self.refuse_after(method, path, 0, refusal);
    }

    /// As [`FakeGitHub::refuse_once`], for the request of `method` to `path`
    /// that follows `passed` such requests, which get their own answers.
    pub fn refuse_after(&self, method: &str, path: &str, passed: usize, refusal: &Refusal) {
        let mut state = lock(&self.state);
        let method = Method::from_bytes(method.as_bytes()).unwrap_or(Method::GET);
        state
            .targeted
            .push((method, path.to_owned(), passed, refusal.clone()));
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
    let path = parts
        .uri
        .path_and_query()
        .map_or_else(|| parts.uri.path().to_owned(), ToString::to_string);
    if let Some(route) = transport::Route::of(&path) {
        return git_transport(state, &parts, &path, &route, body).await;
    }
    if let Some(rest) = path.strip_prefix(JOB_LOGS) {
        return job_log(state, &parts, &path, rest);
    }
    let body: Option<Value> = serde_json::from_slice(&body).ok();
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
        not_modified: false,
    });
    let bare = path.split('?').next().unwrap_or(&path);
    let targeted = state
        .targeted
        .iter()
        .position(|(method, target, _, _)| *method == parts.method && target == bare);
    let refusal = match targeted {
        Some(at) if state.targeted[at].2 > 0 => {
            state.targeted[at].2 -= 1;
            state.refusals.pop_front()
        }
        Some(at) => Some(state.targeted.remove(at).3),
        None => state.refusals.pop_front(),
    };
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
    // GitHub's clock, which the watermark of GH-18 is read from.
    let date = http_date(state.now);
    let (value, link) = match value {
        // The one list that GitHub gives in an object (`checks`).
        Value::Array(items) if bare.ends_with("/check-runs") => {
            let total = items.len();
            let (items, link) = page(items, &path);
            (json!({ "total_count": total, "check_runs": items }), link)
        }
        Value::Array(items) => page(items, &path),
        value => (value, None),
    };
    // The `Location` of a redirect is the value's.
    let location = (status == StatusCode::FOUND)
        .then(|| {
            value
                .get("location")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .flatten();
    // A redirect has no body.
    let body = match location {
        Some(_) => Bytes::new(),
        None => Bytes::from(value.to_string()),
    };
    // P-53: a `GET` that is answered 200 carries an ETag of its answer and
    // of the installation token that read it, and of no JSON Web Token; a
    // request that names it in `If-None-Match` is answered 304, without a
    // body and without a `Link`.
    let etag = (parts.method == Method::GET && status == StatusCode::OK).then(|| {
        let token = bearer
            .as_deref()
            .filter(|_| credential == Credential::Token);
        etag(&body, link.as_deref(), token)
    });
    let matched = etag.as_deref().is_some_and(|etag| {
        parts
            .headers
            .get(hyper::header::IF_NONE_MATCH)
            .is_some_and(|sent| sent.as_bytes() == etag.as_bytes())
    });
    let (status, body, link) = if matched {
        if let Some(recorded) = state.requests.last_mut() {
            recorded.not_modified = true;
        }
        (StatusCode::NOT_MODIFIED, Bytes::new(), None)
    } else {
        (status, body, link)
    };
    let mut response = Response::new(Full::new(body));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    if let Some(etag) = etag.and_then(|etag| hyper::header::HeaderValue::from_str(&etag).ok()) {
        headers.insert(hyper::header::ETAG, etag);
    }
    if let Some(location) =
        location.and_then(|location| hyper::header::HeaderValue::from_str(&location).ok())
    {
        headers.insert(hyper::header::LOCATION, location);
    }
    for (name, value) in refusal.iter().flat_map(|refusal| &refusal.headers) {
        if let (Ok(name), Ok(value)) = (
            hyper::header::HeaderName::from_bytes(name.as_bytes()),
            hyper::header::HeaderValue::from_str(value),
        ) {
            headers.insert(name, value);
        }
    }
    if let Some(link) = link.and_then(|link| hyper::header::HeaderValue::from_str(&link).ok()) {
        headers.insert(hyper::header::LINK, link);
    }
    headers.insert(
        hyper::header::CONTENT_TYPE,
        hyper::header::HeaderValue::from_static("application/json; charset=utf-8"),
    );
    if let Ok(date) = hyper::header::HeaderValue::from_str(&date) {
        headers.insert(hyper::header::DATE, date);
    }
    if let Ok(selected) =
        hyper::header::HeaderValue::from_str(version.as_deref().unwrap_or(DEFAULT_VERSION))
    {
        headers.insert("x-github-api-version-selected", selected);
    }
    response
}

/// The ETag of an answer of `body` and `link` to `token`, quoted, as P-53
/// saw GitHub give one: it changes with the answer and with the token.
fn etag(body: &[u8], link: Option<&str>, token: Option<&str>) -> String {
    let digest = ring::digest::digest(
        &ring::digest::SHA256,
        &[
            body,
            link.unwrap_or_default().as_bytes(),
            token.unwrap_or_default().as_bytes(),
        ]
        .join(&0_u8),
    );
    let hex: String = digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("\"{hex}\"")
}

/// A request of the Git transport ([`transport`]): recorded as any other,
/// with the kind of its credential, and served where the repository has a
/// bare repository and, for a push, the credential may write to it.
async fn git_transport(
    state: &Mutex<State>,
    parts: &hyper::http::request::Parts,
    path: &str,
    route: &transport::Route,
    body: Bytes,
) -> Answer {
    let query = path.split_once('?').map_or("", |(_, query)| query);
    let password = transport::password(&parts.headers);
    let (git, bare, user) = {
        let mut state = lock(state);
        let credential = match &password {
            None => Credential::None,
            Some(password) => credential(&state, Some(password)),
        };
        state.requests.push(Recorded {
            method: parts.method.clone(),
            path: path.to_owned(),
            api_version: None,
            credential,
            body: None,
            not_modified: false,
        });
        let bare = state
            .repositories
            .get(&route.repository)
            .and_then(|repository| repository.git.bare())
            .map(std::path::Path::to_owned);
        let (Some(git), Some(bare)) = (state.git.clone(), bare) else {
            return json_answer(not_found());
        };
        let mut user = None;
        if route.pushes(query) {
            let token = password
                .as_deref()
                .and_then(|password| state.issued.iter().find(|issued| issued.token == password))
                .cloned();
            match writer(
                &state,
                token.as_ref(),
                password.as_deref(),
                &route.repository,
                "contents",
            ) {
                Ok(bot) => user = Some(bot.rest_login()),
                Err(_) if token.is_none() => return transport::challenge(),
                Err(refused) => return json_answer(refused),
            }
        }
        (git, bare, user)
    };
    transport::serve(transport::Served {
        git: &git,
        bare: &bare,
        method: &parts.method,
        rest: &route.rest,
        query,
        headers: &parts.headers,
        user: user.as_deref(),
        body,
    })
    .await
}

/// The path below which the fake serves the log of a job, as GitHub's
/// download URL does.
const JOB_LOGS: &str = "/_job-logs/";

/// A `GET` of the log of a job, `{o}/{r}/{id}` in `rest`: recorded as any
/// other request, and answered with the log as plain text whatever the
/// credential, as a signed URL is.
fn job_log(
    state: &Mutex<State>,
    parts: &hyper::http::request::Parts,
    path: &str,
    rest: &str,
) -> Answer {
    let mut state = lock(state);
    let bearer = parts
        .headers
        .get(hyper::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    let credential = credential(&state, bearer);
    state.requests.push(Recorded {
        method: parts.method.clone(),
        path: path.to_owned(),
        api_version: None,
        credential,
        body: None,
        not_modified: false,
    });
    let log = rest.rsplit_once('/').and_then(|(name, id)| {
        let id = id.parse::<u64>().ok()?;
        Some(state.repositories.get(name)?.jobs.get(&id)?.log.clone())
    });
    let Some(log) = log.filter(|_| parts.method == Method::GET) else {
        return json_answer(not_found());
    };
    let mut response = Response::new(Full::new(Bytes::from(log)));
    response.headers_mut().insert(
        hyper::header::CONTENT_TYPE,
        hyper::header::HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

/// The answer of `status` with the JSON `value`.
fn json_answer((status, value): (StatusCode, Value)) -> Answer {
    let mut response = Response::new(Full::new(Bytes::from(value.to_string())));
    *response.status_mut() = status;
    response.headers_mut().insert(
        hyper::header::CONTENT_TYPE,
        hyper::header::HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
}

/// The `updated_at` of a ruleset that no test changed.
pub(crate) const RULESET_UPDATED: &str = "2026-11-19T10:00:00Z";

/// `GET /repos/{o}/{r}/rulesets/{id}`: the ruleset `id` of `repository`
/// where a rule that a test added names it, as GitHub documents the
/// answer, with no `bypass_actors` and with `current_user_can_bypass`
/// `never` or the mode that a test gave the App on its bypass list, as
/// P-14 saw the scratch App's token read a ruleset of the scratch
/// repository. Its rules are those that the tests added for any branch.
fn ruleset(name: &str, repository: &Repository, id: &str) -> Option<Value> {
    let id: u64 = id.parse().ok()?;
    let rules: Vec<Value> = repository
        .rules
        .values()
        .flatten()
        .filter(|rule| rule["ruleset_id"].as_u64() == Some(id))
        .map(|rule| json!({ "type": rule["type"], "parameters": rule["parameters"] }))
        .collect();
    if rules.is_empty() {
        return None;
    }
    let updated_at = repository
        .rulesets_updated
        .get(&id)
        .map_or(RULESET_UPDATED, String::as_str);
    let bypass = repository
        .rulesets_bypass
        .get(&id)
        .map_or("never", String::as_str);
    Some(json!({
        "id": id,
        "name": format!("ruleset {id}"),
        "target": "branch",
        "source_type": "Repository",
        "source": name,
        "enforcement": "active",
        "current_user_can_bypass": bypass,
        "node_id": format!("RRS_fake{id}"),
        "rules": rules,
        "created_at": RULESET_UPDATED,
        "updated_at": updated_at,
    }))
}

/// The message of GitHub's 403 to a read of rulesets on a repository whose
/// plan has none, as report 07 saw it for `GET /repos/{o}/{r}/rulesets`.
const WITHOUT_RULESETS: &str =
    "Upgrade to GitHub Pro or make this repository public to enable this feature.";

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

/// The page of `items` that the query of `path` asks for, and its `Link`
/// header where there is a next page.
fn page(items: Vec<Value>, path: &str) -> (Value, Option<String>) {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let number = |name: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value.parse::<usize>().ok())
            .filter(|number| *number > 0)
    };
    let size = number("per_page").unwrap_or(30).min(100);
    let at = number("page").unwrap_or(1);
    let last = items.len().div_ceil(size);
    let link = (at < last).then(|| {
        let to = |page: usize, rel: &str| {
            format!("<https://api.github.com{path}?per_page={size}&page={page}>; rel=\"{rel}\"")
        };
        format!("{}, {}", to(at + 1, "next"), to(last, "last"))
    });
    let items = items.into_iter().skip((at - 1) * size).take(size);
    (items.collect(), link)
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
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let path = &path.replace("%5B", "[").replace("%5D", "]");
    let token = bearer
        .filter(|_| *credential == Credential::Token)
        .and_then(|bearer| state.issued.iter().find(|issued| issued.token == bearer))
        .cloned();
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
        (&Method::GET, ["users", login]) if token.is_some() => state
            .accounts
            .get(*login)
            .map_or_else(not_found, |account| (StatusCode::OK, account.rest())),
        (&Method::POST, ["graphql"]) => match (token, body) {
            (Some(token), Some(body)) => (StatusCode::OK, graphql(state, &token, body)),
            _ => error(StatusCode::UNAUTHORIZED, "Bad credentials"),
        },
        (&Method::POST, ["repos", owner, repo, "issues", number, "comments"]) => write_comment(
            state,
            token.as_ref(),
            &format!("{owner}/{repo}"),
            number,
            body,
        ),
        (&Method::PATCH, ["repos", owner, repo, "issues", "comments", id]) => {
            let name = format!("{owner}/{repo}");
            match writer(state, token.as_ref(), bearer, &name, "issues") {
                Ok(_) => edit_comment(state, &name, id, body),
                Err(refused) => refused,
            }
        }
        (&Method::POST, ["repos", owner, repo, "git", "refs"]) => {
            let name = format!("{owner}/{repo}");
            match writer(state, token.as_ref(), bearer, &name, "contents") {
                Ok(_) => create_ref(state, &name, body),
                Err(refused) => refused,
            }
        }
        (&Method::PATCH, ["repos", owner, repo, "git", "refs", "heads", branch @ ..]) => {
            let name = format!("{owner}/{repo}");
            match writer(state, token.as_ref(), bearer, &name, "contents") {
                Ok(_) => update_ref(state, &name, &branch.join("/"), body),
                Err(refused) => refused,
            }
        }
        (&Method::DELETE, ["repos", owner, repo, "git", "refs", "heads", branch @ ..]) => {
            let name = format!("{owner}/{repo}");
            match writer(state, token.as_ref(), bearer, &name, "contents") {
                Ok(_) => delete_ref(state, &name, &branch.join("/")),
                Err(refused) => refused,
            }
        }
        (&Method::POST, ["repos", owner, repo, "issues"]) => {
            let name = format!("{owner}/{repo}");
            match writer(state, token.as_ref(), bearer, &name, "issues") {
                Ok(bot) => create_issue(state, &name, &bot, body),
                Err(refused) => refused,
            }
        }
        (&Method::PATCH, ["repos", owner, repo, "issues", number]) => {
            let name = format!("{owner}/{repo}");
            match writer(state, token.as_ref(), bearer, &name, "issues") {
                Ok(bot) => update_issue(state, &name, number, &bot, body),
                Err(refused) => refused,
            }
        }
        (&Method::POST, ["repos", owner, repo, "pulls"]) => {
            let name = format!("{owner}/{repo}");
            match writer(state, token.as_ref(), bearer, &name, "pull_requests") {
                Ok(bot) => pulls::create(state, &name, &bot, body),
                Err(refused) => refused,
            }
        }
        (&Method::POST, ["repos", owner, repo, "check-runs"]) => {
            let name = format!("{owner}/{repo}");
            match checks_app(state, token.as_ref(), bearer, &name) {
                Ok((app, slug)) => {
                    let id = state.id();
                    let stored = &mut state.repository(&name).checks;
                    checks::create(stored, &name, id, app, &slug, body)
                }
                Err(refused) => refused,
            }
        }
        (&Method::PATCH, ["repos", owner, repo, "check-runs", id]) => {
            let name = format!("{owner}/{repo}");
            match checks_app(state, token.as_ref(), bearer, &name) {
                Ok((app, slug)) => {
                    let stored = &mut state.repository(&name).checks;
                    checks::update(stored, &name, id, app, &slug, body)
                }
                Err(refused) => refused,
            }
        }
        (&Method::POST, ["repos", owner, repo, "pulls", number, "requested_reviewers"]) => {
            let name = format!("{owner}/{repo}");
            match writer(state, token.as_ref(), bearer, &name, "pull_requests") {
                Ok(_) => pulls::request(state, &name, number, body),
                Err(refused) => refused,
            }
        }
        (&Method::PATCH, ["repos", owner, repo, "pulls", number]) => {
            let name = format!("{owner}/{repo}");
            match writer(state, token.as_ref(), bearer, &name, "pull_requests") {
                Ok(_) => pulls::update(state, &name, number, body),
                Err(refused) => refused,
            }
        }
        (&Method::GET, ["repos", owner, repo, "issues", number, "labels"]) => {
            let name = format!("{owner}/{repo}");
            match issue_labels(state, &name, number) {
                Some(labels) => read_as(token.as_ref(), &name, (StatusCode::OK, labels)),
                None => read_as(token.as_ref(), &name, not_found()),
            }
        }
        (&Method::POST, ["repos", owner, repo, "issues", number, "labels"]) => {
            let name = format!("{owner}/{repo}");
            match writer(state, token.as_ref(), bearer, &name, "issues") {
                Ok(bot) => add_labels(state, &name, number, &bot, body),
                Err(refused) => refused,
            }
        }
        (&Method::DELETE, ["repos", owner, repo, "issues", number, "labels", label]) => {
            let name = format!("{owner}/{repo}");
            match writer(state, token.as_ref(), bearer, &name, "issues") {
                Ok(bot) => remove_label(state, &name, number, &bot, &percent_decoded(label)),
                Err(refused) => refused,
            }
        }
        (&Method::GET, ["repos", owner, repo, "issues", number]) => {
            get_issue(state, token.as_ref(), &format!("{owner}/{repo}"), number)
        }
        (&Method::GET, ["repos", owner, repo, rest @ ..]) => read(
            state,
            token.as_ref(),
            &format!("{owner}/{repo}"),
            rest,
            query,
        ),
        _ => not_found(),
    }
}

/// A read of the repository `name`, which is not there for a token of
/// another. `query` is the part of the path after its `?`.
fn read(
    state: &State,
    token: Option<&Issued>,
    name: &str,
    rest: &[&str],
    query: &str,
) -> (StatusCode, Value) {
    let empty = Repository::default();
    let repository = state.repositories.get(name).unwrap_or(&empty);
    let base = format!("https://api.github.com/repos/{name}");
    let found =
        |value: Option<Value>| value.map_or_else(not_found, |value| (StatusCode::OK, value));
    let (status, value) = match rest {
        [] => {
            let (_, short) = name.split_once('/').unwrap_or(("", name));
            (
                StatusCode::OK,
                json!({
                    "id": state.repository_id(name),
                    "name": short,
                    "full_name": name,
                    "private": repository.private,
                    "default_branch": repository.git.default_branch(),
                }),
            )
        }
        ["git", "ref", "heads", branch @ ..] => {
            found(repository.git.reference(&base, &branch.join("/")))
        }
        ["git", "matching-refs", "heads", prefix @ ..] => (
            StatusCode::OK,
            repository.git.matching(&base, &prefix.join("/")).into(),
        ),
        ["compare", basehead] => {
            let compared = basehead.split_once("...").and_then(|(from, to)| {
                let status = repository.git.compare(from, to)?;
                Some(json!({ "status": status, "base_commit": { "sha": from } }))
            });
            found(compared)
        }
        ["git", "trees", sha] => {
            // GitHub documents that any value of `recursive` asks for it.
            let recursive = query.split('&').any(|pair| {
                pair.split_once('=')
                    .is_some_and(|(key, _)| key == "recursive")
            });
            found(repository.git.tree_json(&base, sha, recursive))
        }
        ["git", "blobs", sha] => found(repository.git.blob_json(&base, sha)),
        ["labels"] => {
            let label = |name| json!({ "name": name, "color": "ededed", "default": false, "description": null });
            (
                StatusCode::OK,
                repository.labels.iter().map(label).collect(),
            )
        }
        ["issues"] => (StatusCode::OK, issues(repository, query)),
        ["issues", number, "comments"] => {
            let issue = number
                .parse::<u64>()
                .ok()
                .and_then(|number| Some((number, repository.issues.get(&number)?)));
            found(issue.map(|(number, issue)| {
                issue
                    .comments()
                    .iter()
                    .map(|comment| comment_json(name, number, comment))
                    .collect()
            }))
        }
        ["issues", number, "events"] => {
            let number = number.parse::<u64>().ok();
            let events = number.and_then(|number| {
                pulls::events(repository, number).or_else(|| {
                    repository
                        .issues
                        .contains_key(&number)
                        .then(|| Value::Array(Vec::new()))
                })
            });
            found(events)
        }
        ["pulls"] => (StatusCode::OK, pulls::list(repository, name, query)),
        ["pulls", number] => pulls::get(repository, name, number),
        ["pulls", number, "reviews"] => pulls::reviews(repository, number),
        ["pulls", number, "reviews", review, "comments"] => {
            pulls::review_comments(repository, number, review)
        }
        ["pulls", number, "requested_reviewers"] => {
            pulls::requested(repository, &state.accounts, number)
        }
        ["actions", "jobs", id] => found(
            id.parse::<u64>()
                .ok()
                .and_then(|id| Some(repository.jobs.get(&id)?.json(name, id))),
        ),
        ["actions", "jobs", id, "logs"] => match id.parse::<u64>() {
            Ok(id) if repository.jobs.contains_key(&id) => (
                StatusCode::FOUND,
                json!({ "location": format!("{}{JOB_LOGS}{name}/{id}", state.url) }),
            ),
            _ => not_found(),
        },
        ["commits", sha, "check-runs"] => {
            let slug = |id: u64| {
                state
                    .apps
                    .iter()
                    .find(|app| app.id == id)
                    .map_or_else(|| format!("app-{id}"), |app| app.slug.clone())
            };
            (
                StatusCode::OK,
                checks::list(name, &repository.checks, sha, query, slug).into(),
            )
        }
        ["rules", "branches", ..] | ["rulesets", ..] if repository.without_rulesets => {
            error(StatusCode::FORBIDDEN, WITHOUT_RULESETS)
        }
        ["rulesets", id] => found(ruleset(name, repository, id)),
        ["rules", "branches", branch @ ..] => {
            let rules = repository.rules.get(&branch.join("/"));
            (StatusCode::OK, rules.cloned().unwrap_or_default().into())
        }
        ["collaborators", login, "permission"] => state
            .accounts
            .get(*login)
            .map_or_else(not_found, |account| {
                (StatusCode::OK, repository.permission(account))
            }),
        _ => return not_found(),
    };
    read_as(token, name, (status, value))
}

/// `GET /repos/{o}/{r}/issues`: the issues of `repository` in the `state`
/// that `query` names, `open` where it names none, that carry every label
/// of `labels`, a list of names joined by commas, and that changed at or
/// after `since` where it names one, as GitHub documents them, which was
/// not observed. They come the newest first: by `updated_at` where `sort`
/// is `updated`, and by their creation otherwise. A pull request, which
/// GitHub lists among the issues, is not listed.
fn issues(repository: &Repository, query: &str) -> Value {
    let parameter = |name: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| percent_decoded(value))
    };
    let state = parameter("state").unwrap_or_else(|| "open".to_owned());
    let labels = parameter("labels").unwrap_or_default();
    let creator = parameter("creator");
    // GitHub's times have one form, so their text orders as they do.
    let since = parameter("since");
    let by_update = parameter("sort").as_deref() == Some("updated");
    let wanted: Vec<&str> = labels.split(',').filter(|name| !name.is_empty()).collect();
    let label = |name: &String| json!({ "name": name, "color": "ededed", "default": false, "description": null });
    let mut listed: Vec<_> = repository
        .issues
        .iter()
        .filter(|(_, issue)| match state.as_str() {
            "all" => true,
            "closed" => !issue.is_open(),
            _ => issue.is_open(),
        })
        .filter(|(_, issue)| {
            wanted
                .iter()
                .all(|wanted| issue.labels().iter().any(|name| name == wanted))
        })
        .filter(|(_, issue)| {
            since
                .as_ref()
                .is_none_or(|since| iso(issue.updated()) >= *since)
        })
        .filter(|(_, issue)| {
            creator.as_ref().is_none_or(|creator| {
                issue
                    .author()
                    .is_some_and(|author| author.rest_login() == *creator)
            })
        })
        .collect();
    if by_update {
        listed.sort_by_key(|(number, issue)| (issue.updated(), **number));
    }
    listed
        .into_iter()
        .rev()
        .map(|(number, issue)| {
            json!({
                "number": number,
                "node_id": format!("{ISSUE_NODE}{number}"),
                "state": if issue.is_open() { "open" } else { "closed" },
                "title": issue.title(),
                "body": issue.body(),
                "user": issue.author().map(Actor::rest),
                "labels": issue.labels().iter().map(label).collect::<Vec<_>>(),
                "created_at": iso(issue.created()),
                "updated_at": iso(issue.updated()),
            })
        })
        .collect()
}

/// Whether `token` may read the issues of the repository `name`: one that
/// it holds, or one that is public, as P-52 saw a token restricted to one
/// repository read an issue of another that is public, and not one of
/// another that is private.
fn reads_issues_of(state: &State, token: &Issued, name: &str) -> bool {
    token.repositories.iter().any(|known| known == name)
        || state
            .repositories
            .get(name)
            .is_some_and(|repository| !repository.private)
}

/// The issue `number` of the repository `name`, where it is there.
fn find_issue<'a>(state: &'a State, name: &str, number: u64) -> Option<&'a Issue> {
    state.repositories.get(name)?.issues.get(&number)
}

/// The counts of `issue_dependencies_summary` of the issue `number` of
/// `name`: its open blockers, all of them, the open issues that it blocks
/// and all of those. Each counts every issue, whoever may read it (P-52).
fn dependencies(state: &State, name: &str, number: u64) -> [usize; 4] {
    let open = |(name, number): &(String, u64)| {
        find_issue(state, name, *number).is_some_and(Issue::is_open)
    };
    let blockers = find_issue(state, name, number).map_or(&[][..], Issue::blocked_by);
    let blocked: Vec<(String, u64)> = state
        .repositories
        .iter()
        .flat_map(|(other, repository)| {
            repository
                .issues
                .iter()
                .filter(|(_, issue)| {
                    issue
                        .blocked_by()
                        .iter()
                        .any(|(of, known)| of == name && *known == number)
                })
                .map(move |(known, _)| (other.clone(), *known))
        })
        .collect();
    [
        blockers.iter().filter(|blocker| open(blocker)).count(),
        blockers.len(),
        blocked.iter().filter(|issue| open(issue)).count(),
        blocked.len(),
    ]
}

/// The `state_reason` of a closed issue in REST: the one that its close
/// named, and `completed` where it named none, as GitHub closes an issue.
fn state_reason(issue: &Issue) -> Option<String> {
    (!issue.is_open()).then(|| issue.state_reason().unwrap_or("completed").to_owned())
}

/// `GET /repos/{o}/{r}/issues/{n}`: the issue, with its `body`, its state
/// and the counts of its dependencies, as P-52 saw GitHub give them, for a
/// token that may read the repository's issues; `404 Not Found` otherwise,
/// as P-52 saw for an issue of a private repository, and for an issue that
/// is not there.
fn get_issue(
    state: &State,
    token: Option<&Issued>,
    name: &str,
    number: &str,
) -> (StatusCode, Value) {
    let Some(token) = token else {
        return error(StatusCode::UNAUTHORIZED, "Bad credentials");
    };
    let found = number
        .parse::<u64>()
        .ok()
        .filter(|_| reads_issues_of(state, token, name))
        .and_then(|number| Some((number, find_issue(state, name, number)?)));
    let Some((number, issue)) = found else {
        return not_found();
    };
    let label = |name: &String| json!({ "name": name, "color": "ededed", "default": false, "description": null });
    let [open, total, blocking, total_blocking] = dependencies(state, name, number);
    (
        StatusCode::OK,
        json!({
            "number": number,
            "repository_url": format!("https://api.github.com/repos/{name}"),
            "state": if issue.is_open() { "open" } else { "closed" },
            "state_reason": state_reason(issue),
            "title": issue.title(),
            "body": issue.body(),
            "labels": issue.labels().iter().map(label).collect::<Vec<_>>(),
            "created_at": iso(issue.created()),
            "updated_at": iso(issue.updated()),
            "issue_dependencies_summary": {
                "blocked_by": open,
                "total_blocked_by": total,
                "blocking": blocking,
                "total_blocking": total_blocking,
            },
        }),
    )
}

/// The fields `issueDependenciesSummary` and `blockedBy` of the issue
/// `number` of `name`, as a query of `token` reads them (P-52): the counts
/// of every blocker, and the list of those whose repository `token` may
/// read, the blocker added last first. The cursor of an entry is its place
/// in the list, from 1, as GitHub's was.
fn dependency_nodes(
    state: &State,
    token: &Issued,
    name: &str,
    number: u64,
) -> [(&'static str, Node); 2] {
    let [open, total, blocking, total_blocking] = dependencies(state, name, number);
    let leaf = |value: Value| Node::Leaf(value);
    let summary = Node::Object(
        "IssueDependenciesSummary",
        BTreeMap::from([
            ("blockedBy", leaf(json!(open))),
            ("totalBlockedBy", leaf(json!(total))),
            ("blocking", leaf(json!(blocking))),
            ("totalBlocking", leaf(json!(total_blocking))),
        ]),
    );
    let blockers = find_issue(state, name, number).map_or(&[][..], Issue::blocked_by);
    let listed = blockers
        .iter()
        .rev()
        .filter(|(of, _)| reads_issues_of(state, token, of))
        .filter_map(|(of, known)| Some((of, *known, find_issue(state, of, *known)?)))
        .zip(1..)
        .map(|((of, known, blocker), id)| {
            let reason = state_reason(blocker).map(|reason| reason.to_uppercase());
            Item {
                id,
                node: Node::Object(
                    "Issue",
                    BTreeMap::from([
                        ("number", leaf(json!(known))),
                        (
                            "state",
                            leaf(json!(if blocker.is_open() { "OPEN" } else { "CLOSED" })),
                        ),
                        ("stateReason", leaf(json!(reason))),
                        ("closed", leaf(json!(!blocker.is_open()))),
                        (
                            "repository",
                            Node::Object(
                                "Repository",
                                BTreeMap::from([("nameWithOwner", leaf(json!(of)))]),
                            ),
                        ),
                    ]),
                ),
            }
        })
        .collect();
    [
        ("issueDependenciesSummary", summary),
        ("blockedBy", Node::List(listed)),
    ]
}

/// `answer` to a read of the repository `name` with `token`: there is no
/// such repository for a token of another.
fn read_as(token: Option<&Issued>, name: &str, answer: (StatusCode, Value)) -> (StatusCode, Value) {
    match token {
        None => error(StatusCode::UNAUTHORIZED, "Bad credentials"),
        Some(token) if !token.repositories.iter().any(|known| known == name) => not_found(),
        Some(_) => answer,
    }
}

/// The bot account that writes to the repository `name` with `token`,
/// whose installation must hold `permission` at `write`; or the answer
/// that refuses the write. A request with no credential gets `401 Requires
/// authentication`, as in P-1, and a token without the permission `403
/// Resource not accessible by integration`, which was not observed.
fn writer(
    state: &State,
    token: Option<&Issued>,
    bearer: Option<&str>,
    name: &str,
    permission: &str,
) -> Result<Actor, (StatusCode, Value)> {
    let Some(token) = token else {
        return Err(match bearer {
            None => error(StatusCode::UNAUTHORIZED, "Requires authentication"),
            Some(_) => error(StatusCode::UNAUTHORIZED, "Bad credentials"),
        });
    };
    if !token.repositories.iter().any(|known| known == name) {
        return Err(not_found());
    }
    let installation = state
        .installations
        .iter()
        .find(|installation| installation.id == token.installation);
    let writes = installation.is_some_and(|installation| {
        installation.permissions.get(permission).map(String::as_str) == Some("write")
    });
    if !writes {
        return Err(error(
            StatusCode::FORBIDDEN,
            "Resource not accessible by integration",
        ));
    }
    installation
        .and_then(|installation| state.apps.iter().find(|app| app.id == installation.app))
        .map(|app| app.bot.clone())
        .ok_or_else(not_found)
}

/// The App, by its id and its slug, that writes a check run to the
/// repository `name` with `token`, whose installation must hold `checks` at
/// `write`; or the answer that refuses the write, as [`writer`] gives it.
fn checks_app(
    state: &State,
    token: Option<&Issued>,
    bearer: Option<&str>,
    name: &str,
) -> Result<(u64, String), (StatusCode, Value)> {
    writer(state, token, bearer, name, "checks")?;
    token
        .and_then(|token| {
            state
                .installations
                .iter()
                .find(|installation| installation.id == token.installation)
        })
        .and_then(|installation| state.apps.iter().find(|app| app.id == installation.app))
        .map(|app| (app.id, app.slug.clone()))
        .ok_or_else(not_found)
}

/// The types of rule that refused the create of a new ref in P-45, with
/// `required_status_checks` only where it does not set
/// `do_not_enforce_on_create`. `required_linear_history` refused it only at
/// a commit with merge commits behind it, which the fake makes none of.
fn refuses_create(rule: &Value) -> bool {
    match rule.get("type").and_then(Value::as_str) {
        Some("creation") => true,
        Some("required_status_checks") => !rule
            .pointer("/parameters/do_not_enforce_on_create")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        _ => false,
    }
}

/// The JSON of the ref `branch` at `sha`.
fn ref_json(name: &str, branch: &str, sha: &str) -> Value {
    let base = format!("https://api.github.com/repos/{name}");
    json!({
        "ref": format!("refs/heads/{branch}"),
        "url": format!("{base}/git/refs/heads/{branch}"),
        "object": { "sha": sha, "type": "commit", "url": format!("{base}/git/commits/{sha}") },
    })
}

/// `POST /repos/{o}/{r}/git/refs`, as P-1 and P-45 saw GitHub answer it.
fn create_ref(state: &mut State, name: &str, body: Option<&Value>) -> (StatusCode, Value) {
    let unprocessable = |message: &str| error(StatusCode::UNPROCESSABLE_ENTITY, message);
    let field = |key: &str| body.and_then(|body| body.get(key)).and_then(Value::as_str);
    let Some(reference) = field("ref") else {
        return unprocessable("Invalid request.\n\n\"ref\" wasn't supplied.");
    };
    let Some(sha) = field("sha") else {
        return unprocessable("Invalid request.\n\n\"sha\" wasn't supplied.");
    };
    let Some(branch) = reference.strip_prefix("refs/heads/") else {
        return unprocessable("Reference name must start with 'refs/'.");
    };
    if sha.len() != 40 || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return unprocessable(&format!(
            "Invalid request.\n\nAt least 40 characters are required; only {} were supplied.",
            sha.len()
        ));
    }
    let repository = state.repository(name);
    if !repository.git.is_commit(sha) {
        // A SHA of no object is reported before an existing ref and before
        // a rule, and a tree or a blob as `Reference update failed` (P-1).
        let refused = repository.git.create_branch(branch, sha).err();
        return unprocessable(refused.unwrap_or("Reference update failed"));
    }
    let ruled = repository
        .rules
        .get(branch)
        .is_some_and(|rules| rules.iter().any(refuses_create));
    if ruled {
        return unprocessable("Reference update failed");
    }
    match repository.git.create_branch(branch, sha) {
        Ok(()) => (StatusCode::CREATED, ref_json(name, branch, sha)),
        Err(message) => unprocessable(message),
    }
}

/// `PATCH /repos/{o}/{r}/git/refs/heads/{branch}` with `sha` and `force`.
/// GitHub's documentation has a `force` of false refuse an update that is
/// no fast-forward; the fake has no history to tell one by, so it moves the
/// ref only with `force`. A rule of type `update`, or of type
/// `non_fast_forward` for a forced update, refuses it with the message that
/// names the rule, as in P-45.
fn update_ref(
    state: &mut State,
    name: &str,
    branch: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let unprocessable = |message: &str| error(StatusCode::UNPROCESSABLE_ENTITY, message);
    let Some(sha) = body
        .and_then(|body| body.get("sha"))
        .and_then(Value::as_str)
    else {
        return unprocessable("Invalid request.\n\n\"sha\" wasn't supplied.");
    };
    let force = body
        .and_then(|body| body.get("force"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let repository = state.repository(name);
    if repository.git.head(branch).is_none() {
        return unprocessable("Reference does not exist");
    }
    if !repository.git.is_commit(sha) {
        return unprocessable("Object does not exist");
    }
    let rules = repository.rules.get(branch).cloned().unwrap_or_default();
    let ruled = |kind: &str| {
        rules
            .iter()
            .any(|rule| rule.get("type").and_then(Value::as_str) == Some(kind))
    };
    if ruled("update") {
        return unprocessable(
            "Repository rule violations found\n\nCannot update this protected ref.\n\n",
        );
    }
    if force && ruled("non_fast_forward") {
        return unprocessable(
            "Repository rule violations found\n\nCannot force-push to this branch\n\n",
        );
    }
    if !force && repository.git.head(branch).as_deref() != Some(sha) {
        return unprocessable("Update is not a fast forward");
    }
    repository.git.set_branch(branch, sha);
    (StatusCode::OK, ref_json(name, branch, sha))
}

/// `DELETE /repos/{o}/{r}/git/refs/heads/{branch}`: `204` with no body,
/// and `422 Reference does not exist` for a branch that is not there, as
/// GitHub documents it, which was not observed.
fn delete_ref(state: &mut State, name: &str, branch: &str) -> (StatusCode, Value) {
    let repository = state.repository(name);
    if repository.git.head(branch).is_none() {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "Reference does not exist");
    }
    repository.git.delete_branch(branch);
    (StatusCode::NO_CONTENT, Value::Null)
}

/// `PATCH /repos/{o}/{r}/issues/{n}` with `body`, `state` and
/// `state_reason`: a `body` is the issue's body from then on, edited by
/// `bot`, and a `state` of `closed` closes the issue as `bot`, with the
/// `state_reason` that the request names; the answer is the issue, as
/// GitHub documents it, which was not observed. Nothing else of the request
/// is read.
fn update_issue(
    state: &mut State,
    name: &str,
    number: &str,
    bot: &Actor,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let Ok(number) = number.parse::<u64>() else {
        return not_found();
    };
    let field = |key: &str| body.and_then(|body| body.get(key)).and_then(Value::as_str);
    if let Some(text) = field("body") {
        change_issue(state, name, number, Some(bot), Change::Body(text));
    }
    if field("state") == Some("closed") {
        let reason = field("state_reason").unwrap_or("completed").to_owned();
        change_issue(state, name, number, Some(bot), Change::CloseAs(&reason));
    }
    let Some(issue) = state
        .repositories
        .get(name)
        .and_then(|repository| repository.issues.get(&number))
    else {
        return not_found();
    };
    (
        StatusCode::OK,
        json!({
            "number": number,
            "state": if issue.is_open() { "open" } else { "closed" },
            "state_reason": issue.state_reason(),
            "title": issue.title(),
        }),
    )
}

/// The labels of the issue `number` of the repository `name` as REST lists
/// them, or `None` for an issue that is not there.
fn issue_labels(state: &State, name: &str, number: &str) -> Option<Value> {
    let number = number.parse::<u64>().ok()?;
    let issue = state.repositories.get(name)?.issues.get(&number)?;
    let label = |name: &String| json!({ "name": name, "color": "ededed", "default": false, "description": null });
    Some(issue.labels().iter().map(label).collect())
}

/// `POST /repos/{o}/{r}/issues`: an issue of `bot` with the `title`, the
/// `body` and the `labels` of the request, under the next number of the
/// repository's issues, each label added as `bot` at its creation and
/// created where the repository lacks it, as the add of a label does in
/// P-25; `201` with the issue, and `422` for a request without a `title`,
/// as GitHub documents it. None of it was observed.
fn create_issue(
    state: &mut State,
    name: &str,
    bot: &Actor,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let Some(title) = body
        .and_then(|body| body.get("title"))
        .and_then(Value::as_str)
        .filter(|title| !title.is_empty())
    else {
        return error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid request.\n\n\"title\" wasn't supplied.",
        );
    };
    let text = body
        .and_then(|body| body.get("body"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let labels: Vec<String> = body
        .and_then(|body| body.get("labels"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let now = state.now;
    state.know(bot);
    let repository = state.repository(name);
    let number = repository
        .issues
        .last_key_value()
        .map_or(1, |(last, _)| last + 1);
    repository
        .issues
        .insert(number, Issue::new(now, Some(bot.clone()), title, text));
    for label in &labels {
        let repository = state.repository(name);
        if !repository.labels.contains(label) {
            repository.labels.push(label.clone());
        }
        change_issue(state, name, number, Some(bot), Change::Label(label));
    }
    let label = |name: &String| json!({ "name": name, "color": "ededed", "default": false, "description": null });
    let issue = &state.repository(name).issues[&number];
    (
        StatusCode::CREATED,
        json!({
            "number": number,
            "node_id": format!("{ISSUE_NODE}{number}"),
            "html_url": format!("https://github.com/{name}/issues/{number}"),
            "state": "open",
            "title": issue.title(),
            "body": issue.body(),
            "user": bot.rest(),
            "labels": issue.labels().iter().map(label).collect::<Vec<_>>(),
            "created_at": iso(issue.created()),
        }),
    )
}

/// `POST /repos/{o}/{r}/issues/{n}/labels`: adds each label of `labels`
/// that the issue does not carry, as `bot`, and answers with every label
/// of the issue, as GitHub documents it. A label that the repository lacks
/// is created, as in P-25.
fn add_labels(
    state: &mut State,
    name: &str,
    number: &str,
    bot: &Actor,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let Some(labels) = body
        .and_then(|body| body.get("labels"))
        .and_then(Value::as_array)
        .map(|labels| {
            labels
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
    else {
        return error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid request.\n\n\"labels\" wasn't supplied.",
        );
    };
    let Ok(number) = number.parse::<u64>() else {
        return not_found();
    };
    if !state
        .repositories
        .get(name)
        .is_some_and(|repository| repository.issues.contains_key(&number))
    {
        return not_found();
    }
    for label in &labels {
        let repository = state.repository(name);
        if !repository.labels.contains(label) {
            repository.labels.push(label.clone());
        }
        change_issue(state, name, number, Some(bot), Change::Label(label));
    }
    issue_labels(state, name, &number.to_string())
        .map_or_else(not_found, |labels| (StatusCode::OK, labels))
}

/// `DELETE /repos/{o}/{r}/issues/{n}/labels/{name}`: removes the label as
/// `bot`, and answers with the labels left, as GitHub documents it; `404
/// Label does not exist` where the issue does not carry it, which GitHub
/// documents and no probe observed.
fn remove_label(
    state: &mut State,
    name: &str,
    number: &str,
    bot: &Actor,
    label: &str,
) -> (StatusCode, Value) {
    let Ok(number) = number.parse::<u64>() else {
        return not_found();
    };
    let carries = state
        .repositories
        .get(name)
        .and_then(|repository| repository.issues.get(&number))
        .map(|issue| issue.labels().iter().any(|known| known == label));
    match carries {
        None => return not_found(),
        Some(false) => return error(StatusCode::NOT_FOUND, "Label does not exist"),
        Some(true) => {}
    }
    change_issue(state, name, number, Some(bot), Change::Unlabel(label));
    issue_labels(state, name, &number.to_string())
        .map_or_else(not_found, |labels| (StatusCode::OK, labels))
}

/// Makes `change` to the issue `number` of `name` as `actor`, at the
/// fake's time. An `actor` of none is one that GitHub does not name.
fn change_issue(
    state: &mut State,
    name: &str,
    number: u64,
    actor: Option<&Actor>,
    change: Change<'_>,
) {
    let now = state.now;
    change_issue_at(state, name, number, actor, change, now);
}

/// Makes `change` to the issue `number` of `name` as `actor`, at `now`.
fn change_issue_at(
    state: &mut State,
    name: &str,
    number: u64,
    actor: Option<&Actor>,
    change: Change<'_>,
    now: SystemTime,
) {
    let next = &mut state.next_id;
    if let Some(issue) = state
        .repositories
        .get_mut(name)
        .and_then(|repository| repository.issues.get_mut(&number))
    {
        let id = || {
            *next += 1;
            *next
        };
        issue.change(actor, now, id, change);
    }
}

/// A segment of a path with its percent escapes decoded.
fn percent_decoded(segment: &str) -> String {
    let hex = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok();
    let mut decoded = Vec::with_capacity(segment.len());
    let mut rest = segment.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        let escape = (first == b'%')
            .then(|| tail.get(..2).and_then(hex))
            .flatten();
        match (escape, tail.get(2..)) {
            (Some(byte), Some(after)) => {
                decoded.push(byte);
                rest = after;
            }
            _ => {
                decoded.push(first);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// The prefix of the node id of a comment, before its id in REST.
const COMMENT_NODE: &str = "IC_kwDOfake";

/// The prefix of the node id of an issue; the number follows it.
const ISSUE_NODE: &str = "I_kwDOfake";

/// A comment that the bot of the App of `token` writes on the issue `number`
/// of the repository `name`.
fn write_comment(
    state: &mut State,
    token: Option<&Issued>,
    name: &str,
    number: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let Some(token) = token else {
        return error(StatusCode::UNAUTHORIZED, "Bad credentials");
    };
    if !token.repositories.iter().any(|known| known == name) {
        return not_found();
    }
    let installation = state
        .installations
        .iter()
        .find(|installation| installation.id == token.installation);
    let writes = installation.is_some_and(|installation| {
        installation.permissions.get("issues").map(String::as_str) == Some("write")
    });
    if !writes {
        return error(
            StatusCode::FORBIDDEN,
            "Resource not accessible by integration",
        );
    }
    let bot = installation.and_then(|installation| {
        state
            .apps
            .iter()
            .find(|app| app.id == installation.app)
            .map(|app| app.bot.clone())
    });
    let Some(text) = body
        .and_then(|body| body.get("body"))
        .and_then(Value::as_str)
    else {
        return error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid request.\n\n\"body\" wasn't supplied.",
        );
    };
    let (Some(bot), Ok(number)) = (bot, number.parse::<u64>()) else {
        return not_found();
    };
    let (id, now) = (state.id(), state.now);
    let Some(issue) = state
        .repositories
        .get_mut(name)
        .and_then(|repository| repository.issues.get_mut(&number))
    else {
        return not_found();
    };
    let comment = issue.add_comment(id, now, bot, text);
    (StatusCode::CREATED, comment_json(name, number, comment))
}

/// A comment of the issue `number` of the repository `name`, as REST gives
/// it.
fn comment_json(name: &str, number: u64, comment: &repository::Comment) -> Value {
    json!({
        "id": comment.id,
        "node_id": format!("{COMMENT_NODE}{}", comment.id),
        "html_url": format!("https://github.com/{name}/issues/{number}#issuecomment-{}", comment.id),
        "body": comment.body,
        "user": comment.author.as_ref().map(Actor::rest),
        "created_at": iso(comment.at),
        "updated_at": iso(comment.edited.unwrap_or(comment.at)),
    })
}

/// The edit of the comment `id` of the repository `name` to the `body` of
/// the request.
fn edit_comment(
    state: &mut State,
    name: &str,
    id: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let Some(text) = body
        .and_then(|body| body.get("body"))
        .and_then(Value::as_str)
    else {
        return error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid request.\n\n\"body\" wasn't supplied.",
        );
    };
    let (Ok(id), now) = (id.parse::<u64>(), state.now) else {
        return not_found();
    };
    let Some((number, issue)) = state.repositories.get_mut(name).and_then(|repository| {
        repository
            .issues
            .iter_mut()
            .find(|(_, issue)| issue.comment(id).is_some())
    }) else {
        return not_found();
    };
    let number = *number;
    let Some(comment) = issue.comment_mut(id) else {
        return not_found();
    };
    text.clone_into(&mut comment.body);
    comment.edited = Some(now);
    (StatusCode::OK, comment_json(name, number, comment))
}

/// The answer to the GraphQL query of `body`: its data, or its error.
fn graphql(state: &mut State, token: &Issued, body: &Value) -> Value {
    let document = body.get("query").and_then(Value::as_str).unwrap_or("");
    let answered = match Query::read(document, body.get("variables").unwrap_or(&Value::Null)) {
        Ok(query) if query.mutation => mutation(state, token, &query),
        Ok(query) if query.arguments(&["node"]).is_some() => node_query(state, token, &query),
        Ok(query) if query.arguments(&["repository", "issue"]).is_none() => {
            return repository_query(state, token, &query);
        }
        Ok(query) => issue_query(state, token, &query),
        Err(failed) => Err(failed),
    };
    answered.map_or_else(
        |failed| {
            json!({
                "data": failed.data,
                "errors": [{ "type": failed.kind, "message": failed.message }],
            })
        },
        |data| json!({ "data": data }),
    )
}

/// The data of a mutation: `markPullRequestReadyForReview` alone, on a pull
/// request of a repository that `token` holds and may write pull requests
/// to. A node that is none is null with an error of type `NOT_FOUND`, and
/// a token without the permission gets the error of type `FORBIDDEN`.
fn mutation(state: &mut State, token: &Issued, query: &Query) -> Result<Value, Failed> {
    const FIELD: &str = "markPullRequestReadyForReview";
    if query.arguments(&["pinIssue"]).is_some() {
        return pin_issue(state, token, query);
    }
    let Some(arguments) = query.arguments(&[FIELD]) else {
        return Err(Failed {
            kind: "NOT_BUILT",
            message: "a mutation that the fake does not make".to_owned(),
            data: Value::Null,
        });
    };
    let id = arguments
        .get("input")
        .and_then(|input| input.get("pullRequestId"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let writes = |state: &State, name: &str| {
        writer(
            state,
            Some(token),
            Some(&token.token),
            name,
            "pull_requests",
        )
        .is_ok()
    };
    match pulls::mark_ready(state, &token.repositories, &id, writes) {
        None => Err(Failed {
            kind: "NOT_FOUND",
            message: format!("Could not resolve to a node with the global id of '{id}'"),
            data: json!({ FIELD: null }),
        }),
        Some(Err(())) => Err(Failed {
            kind: "FORBIDDEN",
            message: "Resource not accessible by integration".to_owned(),
            data: json!({ FIELD: null }),
        }),
        Some(Ok((number, draft))) => {
            let pull = Node::Object(
                "PullRequest",
                [
                    ("number", Node::Leaf(json!(number))),
                    ("isDraft", Node::Leaf(json!(draft))),
                ]
                .into(),
            );
            let payload = Node::Object(
                "MarkPullRequestReadyForReviewPayload",
                [("pullRequest", pull)].into(),
            );
            query.answer(&Node::Object("Mutation", [(FIELD, payload)].into()))
        }
    }
}

/// The data of the mutation `pinIssue` on the issue whose node id is
/// `issueId`, of a repository that `token` holds and may write issues to:
/// the issue is pinned, as the scratch App pinned one in P-56. A node that
/// is none is null with an error of type `NOT_FOUND`, and a token without
/// the permission gets the error of type `FORBIDDEN`, neither of which was
/// observed. GitHub's limit on the pinned issues of a repository is not
/// kept.
fn pin_issue(state: &mut State, token: &Issued, query: &Query) -> Result<Value, Failed> {
    const FIELD: &str = "pinIssue";
    let id = query
        .arguments(&[FIELD])
        .and_then(|arguments| arguments.get("input"))
        .and_then(|input| input.get("issueId"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let found = id
        .strip_prefix(ISSUE_NODE)
        .and_then(|number| number.parse::<u64>().ok())
        .and_then(|number| {
            token
                .repositories
                .iter()
                .find(|name| {
                    state
                        .repositories
                        .get(*name)
                        .is_some_and(|repository| repository.issues.contains_key(&number))
                })
                .map(|name| (name.clone(), number))
        });
    let Some((name, number)) = found else {
        return Err(Failed {
            kind: "NOT_FOUND",
            message: format!("Could not resolve to a node with the global id of '{id}'"),
            data: json!({ FIELD: null }),
        });
    };
    if writer(state, Some(token), Some(&token.token), &name, "issues").is_err() {
        return Err(Failed {
            kind: "FORBIDDEN",
            message: "Resource not accessible by integration".to_owned(),
            data: json!({ FIELD: null }),
        });
    }
    state.repository(&name).pinned.insert(number);
    let issue = Node::Object(
        "Issue",
        [
            ("number", Node::Leaf(json!(number))),
            ("isPinned", Node::Leaf(json!(true))),
        ]
        .into(),
    );
    let payload = Node::Object("PinIssuePayload", [("issue", issue)].into());
    query.answer(&Node::Object("Mutation", [(FIELD, payload)].into()))
}

/// The data of a query of the node of a comment, in a repository that
/// `token` holds.
fn node_query(state: &State, token: &Issued, query: &Query) -> Result<Value, Failed> {
    let id = query
        .arguments(&["node"])
        .and_then(|arguments| arguments.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let found = id
        .strip_prefix(COMMENT_NODE)
        .and_then(|number| number.parse::<u64>().ok())
        .and_then(|number| {
            token.repositories.iter().find_map(|name| {
                let repository = state.repositories.get(name)?;
                repository
                    .issues
                    .values()
                    .find_map(|issue| issue.comment(number))
                    .map(|comment| (name, comment))
            })
        });
    let Some((name, comment)) = found else {
        return Err(Failed {
            kind: "NOT_FOUND",
            message: format!("Could not resolve to a node with the global id of '{id}'"),
            data: json!({ "node": null }),
        });
    };
    let node = Node::Object(
        "IssueComment",
        BTreeMap::from([
            ("id", Node::Leaf(json!(id))),
            ("body", Node::Leaf(json!(comment.body))),
            (
                "bodyHTML",
                Node::Leaf(json!(render::body_html(&comment.body, name))),
            ),
        ]),
    );
    query.answer(&Node::Object("Query", BTreeMap::from([("node", node)])))
}

/// The answer to a query of a repository and none of its issues: the query
/// of the capability probe (4.3), with the fields that P-54 saw GitHub
/// answer. Without rulesets, `rulesets` is null with an error of type
/// `FORBIDDEN` at its path, which was not observed.
fn repository_query(state: &State, token: &Issued, query: &Query) -> Value {
    let text = |name| {
        query
            .arguments(&["repository"])
            .and_then(|arguments| arguments.get(name))
            .and_then(Value::as_str)
    };
    let name = format!(
        "{}/{}",
        text("owner").unwrap_or(""),
        text("name").unwrap_or("")
    );
    let failed = |failed: Failed| {
        json!({
            "data": failed.data,
            "errors": [{ "type": failed.kind, "message": failed.message }],
        })
    };
    let Some(repository) = state
        .repositories
        .get(&name)
        .filter(|_| token.repositories.contains(&name))
    else {
        return failed(Failed {
            kind: "NOT_FOUND",
            message: format!("Could not resolve to a Repository with the name '{name}'."),
            data: json!({ "repository": null }),
        });
    };
    let named = |kind: &'static str, names: &[&str]| {
        Node::List(
            names
                .iter()
                .zip(1..)
                .map(|(name, id)| Item {
                    id,
                    node: Node::Object(kind, BTreeMap::from([("name", Node::Leaf(json!(name)))])),
                })
                .collect(),
        )
    };
    let rulesets: BTreeSet<u64> = repository
        .rules
        .values()
        .flatten()
        .filter_map(|rule| rule["ruleset_id"].as_u64())
        .collect();
    let rulesets = if repository.without_rulesets {
        Node::Leaf(Value::Null)
    } else {
        Node::List(
            rulesets
                .into_iter()
                .map(|id| Item {
                    id,
                    node: Node::Object(
                        "RepositoryRuleset",
                        BTreeMap::from([("databaseId", Node::Leaf(json!(id)))]),
                    ),
                })
                .collect(),
        )
    };
    let merge_queue = if repository.merge_queue {
        Node::Object(
            "MergeQueue",
            BTreeMap::from([("id", Node::Leaf(json!("MQ_kwDOfake")))]),
        )
    } else {
        Node::Leaf(Value::Null)
    };
    let types: &[&str] = if repository.without_issue_types {
        &[]
    } else {
        &["Task", "Bug", "Feature"]
    };
    let fields: &[&str] = if repository.issue_fields {
        &["Priority"]
    } else {
        &[]
    };
    let issues = repository
        .issues
        .keys()
        .map(|number| {
            let [blocked_by, total_blocked_by, blocking, total_blocking] =
                dependencies(state, &name, *number);
            let leaf = |value: usize| Node::Leaf(json!(value));
            let node = Node::Object(
                "Issue",
                BTreeMap::from([
                    ("number", Node::Leaf(json!(number))),
                    (
                        "subIssuesSummary",
                        Node::Object(
                            "SubIssuesSummary",
                            BTreeMap::from([
                                ("total", leaf(0)),
                                ("completed", leaf(0)),
                                ("percentCompleted", leaf(0)),
                            ]),
                        ),
                    ),
                    (
                        "issueDependenciesSummary",
                        Node::Object(
                            "IssueDependenciesSummary",
                            BTreeMap::from([
                                ("blockedBy", leaf(blocked_by)),
                                ("totalBlockedBy", leaf(total_blocked_by)),
                                ("blocking", leaf(blocking)),
                                ("totalBlocking", leaf(total_blocking)),
                            ]),
                        ),
                    ),
                ]),
            );
            Item { id: *number, node }
        })
        .collect();
    let node = Node::Object(
        "Repository",
        BTreeMap::from([
            (
                "hasIssuesEnabled",
                Node::Leaf(json!(!repository.without_issues)),
            ),
            ("rulesets", rulesets),
            ("mergeQueue", merge_queue),
            ("issueTypes", named("IssueType", types)),
            ("issueFields", named("IssueFieldText", fields)),
            ("issues", Node::List(issues)),
        ]),
    );
    let root = Node::Object("Query", BTreeMap::from([("repository", node)]));
    match query.answer(&root) {
        Err(error) => failed(error),
        Ok(data) if repository.without_rulesets && data["repository"].get("rulesets").is_some() => {
            json!({
                "data": data,
                "errors": [{
                    "type": "FORBIDDEN",
                    "path": ["repository", "rulesets"],
                    "message": WITHOUT_RULESETS,
                }],
            })
        }
        Ok(data) => json!({ "data": data }),
    }
}

/// The data of a query of one issue.
fn issue_query(state: &State, token: &Issued, query: &Query) -> Result<Value, Failed> {
    let argument = |path: &[&str], name: &str| {
        query
            .arguments(path)
            .and_then(|arguments| arguments.get(name))
    };
    let text = |name| argument(&["repository"], name).and_then(Value::as_str);
    let name = format!(
        "{}/{}",
        text("owner").unwrap_or(""),
        text("name").unwrap_or("")
    );
    let missing = |data: Value, message: String| Failed {
        kind: "NOT_FOUND",
        message,
        data,
    };
    if !token.repositories.contains(&name) {
        return Err(missing(
            json!({ "repository": null }),
            format!("Could not resolve to a Repository with the name '{name}'."),
        ));
    }
    let number = argument(&["repository", "issue"], "number")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let issue = state
        .repositories
        .get(&name)
        .and_then(|repository| repository.issues.get(&number))
        .ok_or_else(|| {
            missing(
                json!({ "repository": { "issue": null } }),
                format!("Could not resolve to an Issue with the number of {number}."),
            )
        })?;
    let types: Vec<&str> = argument(&["repository", "issue", "timelineItems"], "itemTypes")
        .and_then(Value::as_array)
        .map(|types| types.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut node = issue.node(&types);
    if let Node::Object(_, fields) = &mut node {
        fields.extend(dependency_nodes(state, token, &name, number));
    }
    let object = |kind, name, node| Node::Object(kind, BTreeMap::from([(name, node)]));
    query.answer(&object(
        "Query",
        "repository",
        object("Repository", "issue", node),
    ))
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

/// The live links of HTML as GitHub renders it: for each link whose class
/// is `user-mention` or `issue-link`, in the order of the HTML, that class.
/// In probe P-15 a `user-mention` went with a notification and an
/// `issue-link` with a cross-reference in every case (19.4).
///
/// A class is read from a `class="…"` attribute alone, so a text that names
/// one is no link: GitHub writes the `"` of a text as `&quot;`.
#[must_use]
pub fn links(html: &str) -> Vec<&'static str> {
    let mut found = Vec::new();
    for attribute in html.split("class=\"").skip(1) {
        let classes = attribute.split('"').next().unwrap_or_default();
        for class in classes.split_ascii_whitespace() {
            if let Some(live) = ["user-mention", "issue-link"]
                .into_iter()
                .find(|live| *live == class)
            {
                found.push(live);
            }
        }
    }
    found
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

/// A time as an HTTP date, `Sat, 12 Dec 2026 15:22:04 GMT`, to the second:
/// the form that RFC 9110 has a server send in `Date`.
#[must_use]
pub fn http_date(time: SystemTime) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let text = iso(time);
    let days = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 86_400;
    let field = |range: std::ops::Range<usize>| text.get(range).unwrap_or_default();
    let month = field(5..7).parse::<usize>().unwrap_or(1);
    format!(
        "{}, {} {} {} {} GMT",
        DAYS[usize::try_from(days % 7).unwrap_or(0)],
        field(8..10),
        MONTHS[month - 1],
        field(0..4),
        field(11..19),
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
