//! The control API of CLI-2 on its socket, against a real store and with
//! no daemon: the socket's mode and its place in the data directory, a
//! socket that a killed daemon left, each answer of `GET /v1/state`,
//! `GET /v1/runs/{id}` and its stream of events, `POST /v1/refresh`, an
//! endpoint that the API does not have, and the end of the stream and of
//! the server at a shutdown. The daemon that serves it is in `run_implement`.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::os::unix::fs::{FileTypeExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::Method;
use factory_core::config::OperatorConfig;
use factory_core::enforcement::Mode;
use factory_core::engine::{
    EscalationCategory, IssueKey, RepoId, Rounds, RunId, RunStatus, Sha, Stage, Timestamp,
};
use factory_daemon::asks::{Ask, Asks};
use factory_daemon::control::{self, Api, ClientError, Names};
use factory_daemon::run::run_id_text;
use factory_daemon::status::{self, Turn};
use factory_daemon::switch::{Switch, Tokens};
use factory_github::app::Repository;
use factory_github::timer::{SystemTimer, Timer};
use factory_store::{
    EngineRun, NewEvent, Reader, RunRow, RunWrite, SqliteStore, Store as _, StoredSnapshot,
    Transition, Usage,
};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const SCRATCH: &str = "sapientpants/sf-scratch";
const OTHER: &str = "sapientpants/other";
const SCRATCH_ID: RepoId = RepoId(1_051_234);
const OTHER_ID: RepoId = RepoId(1_051_999);

/// A data directory for one test, below `/tmp` so that the path of its
/// socket is short on every system, removed when the value is dropped.
struct Data(PathBuf);

impl Data {
    fn new(test: &str) -> Self {
        let path = Path::new("/tmp").join(format!("sf-control-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn socket(&self) -> PathBuf {
        control::socket(&self.0)
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn config(data: &Data) -> OperatorConfig {
    OperatorConfig::parse(
        format!(
            "schema_version = 1\ndata_dir = {:?}\n[sandbox]\nlevel = \"process\"\n\
             [[repository]]\nname = \"{SCRATCH}\"\nreview = false\n\
             [[repository]]\nname = \"{OTHER}\"\nreview = false\n\
             [[repository]]\nname = \"sapientpants/unread\"\n",
            data.0
        )
        .as_bytes(),
    )
    .unwrap()
}

fn row(id: u128, issue: IssueKey, stage: Stage, mode: Option<Mode>) -> RunRow {
    RunRow {
        id: RunId(id),
        issue,
        claimed_at: Timestamp(1_000 + u64::try_from(id).unwrap()),
        stage,
        status: RunStatus::Active,
        attempt: 1,
        rounds: Rounds::default(),
        deadline: None,
        branch: Some(format!("factory/issue-{}", issue.number)),
        pull_request: None,
        status_comment: None,
        snapshot: StoredSnapshot {
            bytes: b"{\"title\":\"The control API\"}".to_vec(),
            snapshot_sha256: "a".repeat(64),
            title_body_sha256: "b".repeat(64),
        },
        base_sha: Sha("1".repeat(40)),
        policy_sha: Sha("1".repeat(40)),
        ref_attempted: true,
        candidate: None,
        captured_tree: None,
        pushed_head: None,
        feedback: None,
        hit: None,
        enforcement_mode: mode,
        size_strikes: 0,
        review: None,
        engine: EngineRun::default(),
        spend: Usage::default(),
    }
}

fn event(run: u128, kind: &str, detail: &Value) -> NewEvent {
    NewEvent {
        run: RunId(run),
        at: Timestamp(2_000),
        kind: kind.to_owned(),
        detail: detail.to_string(),
    }
}

fn claim(store: &SqliteStore, row: RunRow) {
    let id = row.id.0;
    store
        .commit(
            Transition::event(event(id, "claim", &json!({ "issue": row.issue.number })))
                .with_run(RunWrite::Insert(row)),
        )
        .unwrap();
}

/// The store of `data` with three runs: two of the scratch repository, one
/// of which is done, and one of another.
fn stocked(data: &Data) -> SqliteStore {
    let store = SqliteStore::open(&data.0).unwrap();
    let scratch = |number| IssueKey {
        repo: SCRATCH_ID,
        number,
    };
    let done = row(1, scratch(3), Stage::Done, Some(Mode::EnforcedUnverified));
    claim(
        &store,
        row(1, scratch(3), Stage::Claim, Some(Mode::EnforcedUnverified)),
    );
    store
        .commit(
            Transition::event(event(1, "done", &json!({}))).with_run(RunWrite::Update(RunRow {
                status: RunStatus::Done,
                ..done
            })),
        )
        .unwrap();
    claim(
        &store,
        row(2, scratch(7), Stage::Implement, Some(Mode::FactoryEnforced)),
    );
    claim(
        &store,
        row(
            3,
            IssueKey {
                repo: OTHER_ID,
                number: 12,
            },
            Stage::Verify,
            None,
        ),
    );
    store
}

/// The repositories that a daemon has read: the scratch repository alone.
fn names() -> Names {
    let names = Names::default();
    names
        .lock()
        .unwrap()
        .insert(SCRATCH_ID, Repository::parse(SCRATCH).unwrap());
    names
}

/// A server of the API on the socket of `data`, beside `test`, which is
/// given the refresh and the shutdown; once `test` is done the server is
/// shut down, and its result is checked.
async fn serving<T>(
    data: &Data,
    names: Names,
    test: impl AsyncFnOnce(Arc<Notify>, CancellationToken) -> T,
) -> T {
    let shutdown = CancellationToken::new();
    let switch = Arc::new(Switch::new(None, shutdown.clone(), timer()));
    let asks = Arc::new(Asks::default());
    serving_with(data, names, (switch, asks, shutdown), test).await
}

/// The timer of a switch.
fn timer() -> Arc<dyn Timer> {
    Arc::new(SystemTimer::default())
}

/// [`serving`] with `switch` as the kill switch of the daemon (13.7),
/// `asks` as the requests that it takes of its runs (CLI-4), and `shutdown`
/// as its shutdown.
async fn serving_with<T>(
    data: &Data,
    names: Names,
    (switch, asks, shutdown): (Arc<Switch>, Arc<Asks>, CancellationToken),
    test: impl AsyncFnOnce(Arc<Notify>, CancellationToken) -> T,
) -> T {
    let listener = control::bind(&data.0).unwrap();
    let refresh = Arc::new(Notify::new());
    let api = Api::new(
        &config(data),
        Reader::open(&data.0).unwrap(),
        names,
        (Arc::clone(&refresh), switch, asks),
        shutdown.clone(),
        Duration::from_millis(10),
    );
    let server = control::serve(listener, Arc::new(api), shutdown.clone());
    let test = async {
        let answer = test(refresh, shutdown.clone()).await;
        shutdown.cancel();
        answer
    };
    let (served, answer) = tokio::join!(server, test);
    served.unwrap();
    answer
}

async fn get(data: &Data, path: &str) -> (u16, Value) {
    let (code, body) = control::fetch(&data.socket(), Method::GET, path)
        .await
        .unwrap();
    let body = serde_json::from_slice(&body)
        .unwrap_or_else(|error| panic!("{error}: {}", String::from_utf8_lossy(&body)));
    (code, body)
}

#[tokio::test]
async fn the_socket_has_mode_0600_in_the_data_directory_and_replaces_one_left() {
    let data = Data::new("socket");
    drop(SqliteStore::open(&data.0).unwrap());
    // What a killed daemon left, at both names.
    drop(std::os::unix::net::UnixListener::bind(data.socket()).unwrap());
    std::fs::write(data.0.join("sf.sock.new"), "left").unwrap();

    serving(&data, names(), async |_, _| {
        let meta = std::fs::metadata(data.socket()).unwrap();
        assert!(meta.file_type().is_socket());
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert!(!data.0.join("sf.sock.new").exists());
        let (code, _) = get(&data, control::STATE).await;
        assert_eq!(code, 200);
    })
    .await;
}

#[tokio::test]
async fn the_state_holds_every_non_terminal_run_and_the_mode_of_each_repository() {
    let data = Data::new("state");
    let _store = stocked(&data);

    let (code, state) = serving(&data, names(), async |_, _| {
        get(&data, control::STATE).await
    })
    .await;

    assert_eq!(code, 200);
    assert_eq!(
        state,
        json!({
            "runs": [
                {
                    "run": run_id_text(RunId(2)),
                    "repository": SCRATCH,
                    "repository_id": SCRATCH_ID.0,
                    "issue": 7,
                    "stage": "implement",
                    "status": "active",
                    "claimed_at": 1_002,
                    "branch": "factory/issue-7",
                    "pull_request": null,
                    "enforcement_mode": "factory_enforced",
                    "unknown_state_version": null,
                },
                {
                    "run": run_id_text(RunId(3)),
                    "repository": null,
                    "repository_id": OTHER_ID.0,
                    "issue": 12,
                    "stage": "verify",
                    "status": "active",
                    "claimed_at": 1_003,
                    "branch": "factory/issue-12",
                    "pull_request": null,
                    "enforcement_mode": null,
                    "unknown_state_version": null,
                },
            ],
            "repositories": [
                { "repository": SCRATCH, "enforcement_mode": "factory_enforced" },
                { "repository": OTHER, "enforcement_mode": null },
                { "repository": "sapientpants/unread", "enforcement_mode": null },
            ],
            "dispatch": { "state": "dispatching", "since": null, "drives": 0 },
        })
    );
    assert_eq!(
        status::text(&state),
        format!(
            "Dispatch: dispatching\n\
             Runs that are not terminal: 2\n  \
             {SCRATCH}#7  stage implement  run {}\n  \
             repository {}#12  stage verify  run {}\n\
             Enforcement mode of each repository (DEP-1):\n  \
             {SCRATCH}  factory-enforced\n  \
             {OTHER}  not detected\n  \
             sapientpants/unread  not detected\n",
            run_id_text(RunId(2)),
            OTHER_ID.0,
            run_id_text(RunId(3)),
        )
    );
}

#[tokio::test]
async fn sf_status_prints_the_state_as_text_and_as_data() {
    let data = Data::new("status");
    let _store = stocked(&data);

    let (text, json, state) = serving(&data, names(), async |_, _| {
        (
            status::status(&data.0, false).await.unwrap(),
            status::status(&data.0, true).await.unwrap(),
            get(&data, control::STATE).await.1,
        )
    })
    .await;

    assert_eq!(text, status::text(&state));
    assert_eq!(serde_json::from_str::<Value>(&json).unwrap(), state);
    assert!(json.ends_with('\n'));
}

#[tokio::test]
async fn an_empty_store_has_no_run_to_show() {
    let data = Data::new("empty");
    drop(SqliteStore::open(&data.0).unwrap());

    let state = serving(&data, Names::default(), async |_, _| {
        get(&data, control::STATE).await.1
    })
    .await;

    assert_eq!(state["runs"], json!([]));
    assert!(
        status::text(&state)
            .starts_with("Dispatch: dispatching\nRuns that are not terminal: none\n"),
        "{state}"
    );
}

#[tokio::test]
async fn a_run_is_found_by_its_id_terminal_or_not() {
    let data = Data::new("run");
    let _store = stocked(&data);

    let answers = serving(&data, names(), async |_, _| {
        let text = run_id_text(RunId(1));
        let mut answers = Vec::new();
        for path in [
            format!("/v1/runs/{text}"),
            format!("/v1/runs/{}", text.replace('-', "").to_uppercase()),
            format!("/v1/runs/{}", run_id_text(RunId(9))),
            "/v1/runs/7".to_owned(),
        ] {
            answers.push(get(&data, &path).await);
        }
        answers
    })
    .await;

    assert_eq!(answers[0].0, 200);
    assert_eq!(answers[0].1["status"], "done");
    assert_eq!(answers[0].1["stage"], "done");
    assert_eq!(answers[0].1["issue"], 3);
    assert_eq!(answers[0].1["enforcement_mode"], "enforced_unverified");
    assert_eq!(answers[1], answers[0]);
    assert_eq!(answers[2].0, 404);
    assert!(
        answers[2].1["error"]
            .as_str()
            .unwrap()
            .contains("the store has no run"),
        "{:?}",
        answers[2]
    );
    assert_eq!(answers[3].0, 400);
    assert_eq!(answers[3].1["error"], "`7` is no run id");
}

#[tokio::test]
async fn an_endpoint_that_the_api_does_not_have_is_not_found() {
    let data = Data::new("nowhere");
    drop(SqliteStore::open(&data.0).unwrap());

    let (code, body) = serving(&data, Names::default(), async |_, _| {
        get(&data, "/v1/nowhere").await
    })
    .await;

    assert_eq!(code, 404);
    assert!(body["error"].as_str().unwrap().contains("no such endpoint"));
}

#[tokio::test]
async fn a_refresh_wakes_the_daemon_for_its_next_tick() {
    let data = Data::new("refresh");
    drop(SqliteStore::open(&data.0).unwrap());

    serving(&data, Names::default(), async |refresh, _| {
        let (code, body) = control::fetch(&data.socket(), Method::POST, control::REFRESH)
            .await
            .unwrap();
        assert_eq!(code, 202);
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({ "refresh": "requested" })
        );
        // The permit waits for the daemon's next wait.
        tokio::time::timeout(Duration::from_secs(5), refresh.notified())
            .await
            .unwrap();
        // A refresh is a POST.
        let (code, body) = control::fetch(&data.socket(), Method::GET, control::REFRESH)
            .await
            .unwrap();
        assert_eq!(code, 405);
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert!(
            body["error"].as_str().unwrap().contains("another method"),
            "{body}"
        );
    })
    .await;
}

/// 13.7, CLI-2: `POST /v1/pause`, `/v1/drain` and `/v1/resume` turn the
/// kill switch of the daemon, and each answers with the dispatch as it then
/// is, which `GET /v1/state` gives too, with the drives under way. A drain
/// leaves a pause as it is, a pause replaces a drain, and a resume lets
/// the drives to come go on. Each takes a POST alone.
#[tokio::test]
async fn the_kill_switch_stops_and_resumes_the_dispatch() {
    let data = Data::new("switch");
    drop(SqliteStore::open(&data.0).unwrap());
    let shutdown = CancellationToken::new();
    let switch = Arc::new(Switch::new(None, shutdown.clone(), timer()));
    let before = switch.tokens();
    let turned = Arc::clone(&switch);

    let asks = Arc::new(Asks::default());
    serving_with(
        &data,
        Names::default(),
        (turned, asks, shutdown),
        async |_, _| {
            let post = async |turn: Turn| {
                let text = status::turn(&data.0, turn, false).await.unwrap();
                let json = status::turn(&data.0, turn, true).await.unwrap();
                let answer: Value = serde_json::from_str(&json).unwrap();
                (text, answer["dispatch"].clone())
            };
            let (text, drained) = post(Turn::Drain).await;
            assert_eq!(drained["state"], "draining");
            let since = drained["since"].as_u64().unwrap();
            assert!(
                text.starts_with("Dispatch: draining since ")
                    && text.ends_with(
                        ", until `sf resume`; the drain is complete: no stage execution is under \
                     way (13.7)\n"
                    ),
                "{text}"
            );
            assert!(before.drain.is_cancelled() && !before.cut.is_cancelled());

            // The drives under way, which the daemon counts.
            switch.set_drives(2);
            let (_, state) = get(&data, control::STATE).await;
            assert_eq!(
                state["dispatch"],
                json!({ "state": "draining", "since": since, "drives": 2 })
            );
            assert!(
                status::text(&state).starts_with("Dispatch: draining since ")
                    && status::text(&state).contains("; 2 drive(s) still under way (13.7)\n"),
                "{}",
                status::text(&state)
            );

            let (text, paused) = post(Turn::Pause).await;
            assert_eq!(paused["state"], "paused");
            assert!(paused["since"].as_u64().unwrap() >= since);
            assert!(text.starts_with("Dispatch: paused since "), "{text}");
            assert!(before.cut.is_cancelled());
            let (_, again) = post(Turn::Drain).await;
            assert_eq!(again, paused);

            let (text, resumed) = post(Turn::Resume).await;
            assert_eq!(text, "Dispatch: dispatching\n");
            assert_eq!(
                resumed,
                json!({ "state": "dispatching", "since": null, "drives": 2 })
            );
            assert!(!switch.tokens().halted());

            for path in [control::PAUSE, control::DRAIN, control::RESUME] {
                let (code, _) = control::fetch(&data.socket(), Method::GET, path)
                    .await
                    .unwrap();
                assert_eq!(code, 405, "{path}");
            }
        },
    )
    .await;
}

/// 13.7, CLI-2: where no daemon listens, a command of the kill switch says
/// so and that dispatch is not changed.
#[tokio::test]
async fn the_kill_switch_without_a_daemon_says_so() {
    let data = Data::new("switch-none");
    let error = status::turn(&data.0, Turn::Pause, false).await.unwrap_err();
    assert!(
        error.starts_with("no daemon listens on the socket ")
            && error.ends_with(
                ", so dispatch is not changed: `sf pause` asks the daemon alone (CLI-2)"
            ),
        "{error}"
    );
}

/// The store of `data` with the runs of [`stocked`] and three more of the
/// scratch repository, each of which a retry refuses: one that a hit of the
/// literal-token scan stopped (SEC-13), one in `needs-human` (7.5), and one
/// that waits in `human_review`.
fn refusing(data: &Data) -> SqliteStore {
    let store = stocked(data);
    let scratch = |number| IssueKey {
        repo: SCRATCH_ID,
        number,
    };
    let mut hit = row(4, scratch(21), Stage::Verify, None);
    hit.hit = Some("the candidate, at src/lib.rs".to_owned());
    claim(&store, hit);
    let mut escalated = row(5, scratch(22), Stage::Implement, None);
    escalated.engine.escalation = Some(EscalationCategory::Clarification);
    claim(&store, escalated);
    claim(&store, row(6, scratch(23), Stage::HumanReview, None));
    store
}

/// The status and the body of a POST on `path`.
async fn post(data: &Data, path: &str) -> (u16, Value) {
    let (code, body) = control::fetch(&data.socket(), Method::POST, path)
        .await
        .unwrap();
    (code, serde_json::from_slice(&body).unwrap())
}

/// CLI-2, CLI-4: `POST /v1/runs/{id}/cancel` and `POST /v1/runs/{id}/retry`
/// hand the request to the daemon, which makes it on its next turn, and
/// answer `202` with the run as it then is. The request cuts the drive of
/// the run where one is under way, and no other. A terminal run takes
/// neither request, and a retry is refused for a run that a hit stopped,
/// one in `needs-human` and one in `human_review`. Neither writes to the
/// store.
#[tokio::test]
async fn a_cancel_and_a_retry_are_handed_to_the_daemon() {
    let data = Data::new("asks");
    let store = refusing(&data);
    let shutdown = CancellationToken::new();
    let switch = Arc::new(Switch::new(None, shutdown.clone(), timer()));
    let asks = Arc::new(Asks::default());
    let taken = Arc::clone(&asks);
    // The drives of runs 2 and 3, under way.
    let two = asks.admit(RunId(2), &Tokens::default());
    let three = asks.admit(RunId(3), &Tokens::default());
    let journal = || {
        Reader::open(&data.0)
            .unwrap()
            .events(RunId(2), 0, 100)
            .unwrap()
            .len()
    };
    let before = journal();

    serving_with(
        &data,
        names(),
        (switch, asks, shutdown),
        async |refresh, _| {
            let id = run_id_text(RunId(2));
            let (code, body) = post(&data, &format!("/v1/runs/{id}/cancel")).await;
            assert_eq!(code, 202, "{body}");
            assert_eq!(body["cancel"], "requested");
            assert_eq!(body["run"]["run"], id);
            assert_eq!(body["run"]["stage"], "implement");
            assert_eq!(body["run"]["status"], "active");
            assert!(two.cut.is_cancelled() && !three.cut.is_cancelled());
            assert_eq!(taken.cut_by(RunId(2)), Some(Ask::Cancel));
            // The daemon is woken for its next turn.
            tokio::time::timeout(Duration::from_secs(5), refresh.notified())
                .await
                .unwrap();

            let (code, body) =
                post(&data, &format!("/v1/runs/{}/retry", run_id_text(RunId(3)))).await;
            assert_eq!(code, 202, "{body}");
            assert_eq!(body["retry"], "requested");
            assert_eq!(body["run"]["stage"], "verify");
            assert!(three.cut.is_cancelled());
            assert_eq!(
                taken.take(),
                [(RunId(2), Ask::Cancel), (RunId(3), Ask::Retry)]
            );
            assert_eq!(taken.take(), []);

            // 409: what neither request, or a retry, may be made of.
            for (run, ask, why) in [
                (1, "cancel", "is `done` already"),
                (1, "retry", "is `done` already"),
                (4, "retry", "a hit of the literal-token scan stopped it"),
                (5, "retry", "`needs-human`"),
                (6, "retry", "`human_review`"),
            ] {
                let path = format!("/v1/runs/{}/{ask}", run_id_text(RunId(run)));
                let (code, body) = post(&data, &path).await;
                assert_eq!(code, 409, "{path}: {body}");
                let error = body["error"].as_str().unwrap();
                assert!(error.contains(why), "{path}: {error}");
            }
            assert_eq!(taken.take(), []);
            // A run that `needs-human` or a hit holds is cancelled still.
            for run in [4, 5, 6] {
                let path = format!("/v1/runs/{}/cancel", run_id_text(RunId(run)));
                assert_eq!(post(&data, &path).await.0, 202, "{path}");
            }
            assert_eq!(taken.take().len(), 3);

            let (code, _) = post(
                &data,
                &format!("/v1/runs/{}/cancel", run_id_text(RunId(99))),
            )
            .await;
            assert_eq!(code, 404);
            let (code, _) = post(&data, "/v1/runs/nine/retry").await;
            assert_eq!(code, 400);
            let (code, _) = control::fetch(
                &data.socket(),
                Method::GET,
                &format!("/v1/runs/{id}/cancel"),
            )
            .await
            .unwrap();
            assert_eq!(code, 405);
        },
    )
    .await;
    // The daemon writes what the request asks for, and the API nothing.
    assert_eq!(journal(), before);
    drop(store);
}

/// CLI-4: `sf cancel` and `sf retry` print what they handed to the daemon,
/// or the answer as data; a refusal and a daemon that does not listen fail
/// with what they say.
#[tokio::test]
async fn sf_cancel_and_sf_retry_say_what_they_handed_to_the_daemon() {
    let data = Data::new("ask-text");
    drop(refusing(&data));
    let id = run_id_text(RunId(2));
    let none = status::ask(&data.0, Ask::Cancel, &id, false)
        .await
        .unwrap_err();
    assert!(
        none.starts_with("no daemon listens on the socket ")
            && none.ends_with(
                ", so the run is not cancelled: `sf cancel` asks the daemon alone (CLI-2)"
            ),
        "{none}"
    );

    serving(&data, names(), async |_, _| {
        let text = status::ask(&data.0, Ask::Cancel, &id, false).await.unwrap();
        assert_eq!(
            text,
            format!(
                "The cancel of run {id} of {SCRATCH}#7, at the stage `implement`, is handed to \
                 the daemon, which makes it on its next turn; `sf status` shows the run until \
                 it is cancelled (CLI-4)\n"
            )
        );
        let json = status::ask(&data.0, Ask::Retry, &id, true).await.unwrap();
        let answer: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(answer["retry"], "requested");
        let text = status::ask(&data.0, Ask::Retry, &id, false).await.unwrap();
        assert!(
            text.starts_with(&format!("The retry of run {id} of {SCRATCH}#7, at the stage `implement`, is handed to the daemon")),
            "{text}"
        );
        let refused = status::ask(&data.0, Ask::Retry, &run_id_text(RunId(1)), false)
            .await
            .unwrap_err();
        assert!(
            refused.starts_with("the daemon answered 409: ") && refused.contains("`done` already"),
            "{refused}"
        );
    })
    .await;
}

/// The stream of a run: the entries of its journal, then each that is
/// committed while it is followed, until the run is terminal. On a runtime
/// of several threads, so that a stream that never ends fails the test in
/// time.
#[tokio::test(flavor = "multi_thread")]
async fn the_stream_of_a_run_follows_its_journal_until_the_run_is_terminal() {
    let data = Data::new("events");
    let store = stocked(&data);
    store
        .commit(Transition::event(event(
            2,
            "stage_started",
            &json!({ "stage": "implement" }),
        )))
        .unwrap();
    let store = Mutex::new(store);

    let lines = serving(&data, names(), async |_, _| {
        let mut lines: Vec<Value> = Vec::new();
        let path = format!("/v1/runs/{}/events", run_id_text(RunId(2)));
        let socket = data.socket();
        let mut read = |line: &str| {
            let line: Value = serde_json::from_str(line).unwrap();
            lines.push(line);
            // Each line read commits the next entry, and the third ends
            // the run.
            let store = store.lock().unwrap();
            match lines.len() {
                2 => store
                    .commit(Transition::event(event(2, "pushed", &json!({}))))
                    .unwrap(),
                3 => store
                    .commit(
                        Transition::event(event(2, "cancelled", &json!({ "by": "test" })))
                            .with_run(RunWrite::Update(RunRow {
                                status: RunStatus::Cancelled,
                                ..row(
                                    2,
                                    IssueKey {
                                        repo: SCRATCH_ID,
                                        number: 7,
                                    },
                                    Stage::Implement,
                                    None,
                                )
                            })),
                    )
                    .unwrap(),
                _ => {}
            }
            true
        };
        let followed = control::follow(&socket, &path, &mut read);
        let code = tokio::time::timeout(Duration::from_secs(10), followed)
            .await
            .expect("the stream ended in time")
            .unwrap();
        assert_eq!(code, 200);
        lines
    })
    .await;

    let kinds: Vec<&str> = lines
        .iter()
        .map(|line| line["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["claim", "stage_started", "pushed", "cancelled"]);
    assert_eq!(lines[0]["detail"], json!({ "issue": 7 }));
    assert_eq!(lines[1]["at"], 2_000);
    let seqs: Vec<u64> = lines
        .iter()
        .map(|line| line["seq"].as_u64().unwrap())
        .collect();
    assert!(seqs.windows(2).all(|pair| pair[0] < pair[1]), "{seqs:?}");
}

/// A run that does not exist has no stream, and a shutdown ends a stream
/// that is followed, and then the server.
#[tokio::test]
async fn a_shutdown_ends_a_stream_and_then_the_server() {
    let data = Data::new("shutdown");
    let _store = stocked(&data);

    serving(&data, names(), async |_, shutdown| {
        let missing = format!("/v1/runs/{}/events", run_id_text(RunId(9)));
        let (code, _) = get(&data, &missing).await;
        assert_eq!(code, 404);

        let path = format!("/v1/runs/{}/events", run_id_text(RunId(2)));
        let socket = data.socket();
        let mut read = 0;
        let mut line = |_: &str| {
            read += 1;
            shutdown.cancel();
            true
        };
        let followed = control::follow(&socket, &path, &mut line);
        let code = tokio::time::timeout(Duration::from_secs(5), followed)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((code, read), (200, 1));
    })
    .await;

    // Nothing listens once the server is done, and the file is the
    // daemon's to remove.
    let error = control::fetch(&data.socket(), Method::GET, control::STATE)
        .await
        .unwrap_err();
    assert!(matches!(error, ClientError::NoDaemon { .. }), "{error}");
}

/// 19.3: a client that sent half a request head holds the server no longer
/// than the drain after a shutdown, so the daemon releases the store lock
/// in time.
#[tokio::test]
async fn a_stuck_client_holds_the_server_no_longer_than_the_drain() {
    use tokio::io::AsyncWriteExt as _;

    let data = Data::new("drain");
    drop(SqliteStore::open(&data.0).unwrap());
    let started = std::time::Instant::now();

    serving(&data, Names::default(), async |_, _| {
        let mut stuck = tokio::net::UnixStream::connect(data.socket())
            .await
            .unwrap();
        stuck
            .write_all(b"GET /v1/state HTTP/1.1\r\nHo")
            .await
            .unwrap();
        // Kept open past the shutdown, which `serving` makes on return.
        std::mem::forget(stuck);
    })
    .await;

    let took = started.elapsed();
    assert!(took < control::LINGER + Duration::from_secs(3), "{took:?}");
}

/// A store that cannot be read is answered with `500` and the reason, which
/// `sf status` reports, and it ends a stream with a line that holds it.
#[tokio::test(flavor = "multi_thread")]
async fn a_store_that_cannot_be_read_is_answered_with_its_reason() {
    let data = Data::new("unreadable");
    let _store = stocked(&data);
    let db = rusqlite::Connection::open(data.0.join(factory_store::STORE_FILE)).unwrap();

    serving(&data, names(), async |_, _| {
        db.execute_batch("ALTER TABLE events RENAME TO gone")
            .unwrap();
        let socket = data.socket();
        let path = format!("/v1/runs/{}/events", run_id_text(RunId(2)));
        let mut lines = Vec::new();
        let mut line = |line: &str| {
            lines.push(serde_json::from_str::<Value>(line).unwrap());
            true
        };
        let followed = control::follow(&socket, &path, &mut line);
        let code = tokio::time::timeout(Duration::from_secs(10), followed)
            .await
            .expect("the stream ended in time")
            .unwrap();
        assert_eq!(code, 200);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0]["error"]
                .as_str()
                .unwrap()
                .starts_with("the store cannot be read: "),
            "{lines:?}"
        );

        db.execute_batch("ALTER TABLE runs RENAME TO gone_runs")
            .unwrap();
        let (code, body) = get(&data, control::STATE).await;
        assert_eq!(code, 500);
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .starts_with("the store cannot be read: "),
            "{body}"
        );
        let (code, body) = get(&data, &format!("/v1/runs/{}", run_id_text(RunId(2)))).await;
        assert_eq!(code, 500);
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .starts_with("the store cannot be read: "),
            "{body}"
        );
        let error = status::status(&data.0, false).await.unwrap_err();
        assert!(
            error.starts_with("the daemon answered 500: the store cannot be read: "),
            "{error}"
        );
    })
    .await;
}

/// Set where the test binary runs [`status::main`] as a process of its own.
const MAIN: &str = "SF_TEST_STATUS_MAIN";

/// `sf status`, and `sf pause` with it (13.7), exit with a failure where
/// they cannot read the operator configuration: the test binary runs
/// [`status::main`] or [`status::turn_main`] again as a process of its own,
/// with an empty `HOME`.
#[test]
fn status_main_fails_where_there_is_no_operator_configuration() {
    if let Some(which) = std::env::var_os(MAIN) {
        let code = if which == "pause" {
            status::turn_main(Turn::Pause, false)
        } else if which == "cancel" {
            status::ask_main(Ask::Cancel, &run_id_text(RunId(2)), false)
        } else {
            status::main(false)
        };
        std::process::exit(i32::from(code != std::process::ExitCode::SUCCESS));
    }
    for which in ["status", "pause", "cancel"] {
        assert_eq!(exited(which), Some(1), "{which}");
    }
}

/// The exit code of the test binary run again with [`MAIN`] set to `which`.
fn exited(which: &str) -> Option<i32> {
    let home = Path::new("/tmp").join(format!("sf-control-{}-main", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let code = runtime.block_on(async {
        let mut command = factory_daemon::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "status_main_fails_where_there_is_no_operator_configuration",
                "--exact",
            ])
            .env("HOME", &home)
            .env(MAIN, which)
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        let mut process = command.spawn(tokio::io::sink()).await.unwrap();
        while process.next_line().await.unwrap().is_some() {}
        process.wait().await.unwrap().code()
    });
    let _ = std::fs::remove_dir_all(&home);
    code
}
