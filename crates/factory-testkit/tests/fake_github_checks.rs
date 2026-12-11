//! `fake-github` against what it says it answers to the read of the check
//! runs of a commit (VAL-8, D-46): the runs that a test made, with
//! `filter=latest` and `filter=all`, in pages of an object, and with
//! `check_name` and `app_id`; and to the create and the update of a check
//! run by an App (5.5, 8.5). No probe read or wrote a check run, so the
//! answers are those that GitHub documents. The requests here are not the
//! adapter's, so that a wrong fake fails here.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;
use std::time::Duration;

use factory_core::literal_scan::Scan;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Auth, Backoff, Class, Content, Gateway, Priority, Request, Scope};
use factory_github::key::AppKey;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{CheckRun, FakeGitHub, JobStep};
use factory_testkit::timer::FakeTimer;
use http::StatusCode;
use http::header::LINK;
use serde_json::{Value, json};

/// The class of a mutation that these tests send through the gateway
/// themselves; nothing in M1 reads it (GH-15, GH-16).
const CLASS: Class = Scope::none(Priority::Transition).class(Content::None);

const SCRATCH: &str = "sapientpants/sf-scratch";
const ACTIONS: u64 = 15_368;
const HEAD: &str = "1111111111111111111111111111111111111111";
const OTHER: &str = "2222222222222222222222222222222222222222";

/// An App that may read the repository and write nothing.
const READER: u64 = 7;

struct World {
    fake: FakeGitHub,
    gateway: Arc<Gateway>,
    /// A token of App 1, which may write check runs.
    token: Auth,
    /// A token of the App of GitHub Actions, which may write check runs.
    actions: Auth,
    /// A token of [`READER`].
    reader: Auth,
}

async fn world() -> World {
    let fake = FakeGitHub::start().unwrap();
    let backoff = Backoff {
        attempts: 1,
        ..Backoff::DEFAULT
    };
    let gateway =
        Arc::new(Gateway::new(fake.url(), Arc::new(FakeTimer::new(0.0)), backoff).unwrap());
    let mut tokens = Vec::new();
    for (id, slug, permissions) in [
        (1, "app-a", &[("checks", "write")][..]),
        (ACTIONS, "github-actions", &[("checks", "write")][..]),
        (READER, "reader", &[("checks", "read")][..]),
    ] {
        let key = MadeUpKey::generate();
        fake.add_app(id, slug, &key, &[]);
        fake.install(id, &[SCRATCH], permissions);
        let pem = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
        let app = App::new(id, pem, Arc::clone(&gateway), Scan::default());
        let token = app
            .token(&Repository::parse(SCRATCH).unwrap())
            .await
            .unwrap()
            .auth();
        tokens.push(token);
    }
    let reader = tokens.pop().unwrap();
    let actions = tokens.pop().unwrap();
    let token = tokens.pop().unwrap();
    World {
        fake,
        gateway,
        token,
        actions,
        reader,
    }
}

impl World {
    /// The answer to the read of the check runs of `sha` with `query`.
    async fn checks(&self, sha: &str, query: &str) -> (Value, Option<String>) {
        let path = format!("/repos/{SCRATCH}/commits/{sha}/check-runs?{query}");
        let response = tokio::time::timeout(
            Duration::from_secs(5),
            self.gateway.send(&Request::get(path, self.token.clone())),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(response.status, StatusCode::OK);
        let link = response
            .headers
            .get(LINK)
            .map(|link| link.to_str().unwrap().to_owned());
        (response.json().unwrap(), link)
    }
}

impl World {
    /// The answer to `request`: its status and its body.
    async fn send(&self, request: Request) -> (StatusCode, Value) {
        let response = tokio::time::timeout(Duration::from_secs(5), self.gateway.send(&request))
            .await
            .unwrap()
            .unwrap();
        (
            response.status,
            serde_json::from_slice(&response.body).unwrap(),
        )
    }

    /// The create of a check run with `body`, with `auth`.
    async fn create(&self, auth: &Auth, body: Value) -> (StatusCode, Value) {
        let path = format!("/repos/{SCRATCH}/check-runs");
        self.send(Request::post(path, auth.clone(), body, CLASS))
            .await
    }

    /// The update of the check run `id` with `body`, with `auth`.
    async fn update(&self, auth: &Auth, id: u64, body: Value) -> (StatusCode, Value) {
        let path = format!("/repos/{SCRATCH}/check-runs/{id}");
        self.send(Request::patch(path, auth.clone(), body, CLASS))
            .await
    }
}

fn run<'a>(name: &'a str, app_id: u64, conclusion: Option<&'a str>) -> CheckRun<'a> {
    CheckRun {
        name,
        app_id,
        status: if conclusion.is_some() {
            "completed"
        } else {
            "in_progress"
        },
        conclusion,
    }
}

/// `(id, name, app, conclusion)` of each run of an answer, in its order.
fn listed(answer: &Value) -> Vec<(u64, String, u64, Option<String>)> {
    answer["check_runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| {
            (
                run["id"].as_u64().unwrap(),
                run["name"].as_str().unwrap().to_owned(),
                run["app"]["id"].as_u64().unwrap(),
                run["conclusion"].as_str().map(str::to_owned),
            )
        })
        .collect()
}

#[tokio::test]
async fn latest_keeps_the_newest_run_of_each_name_from_each_app_and_all_keeps_every_one() {
    let world = world().await;
    let fake = &world.fake;
    let failed = fake.add_check_run(SCRATCH, HEAD, run("test", ACTIONS, Some("failure")));
    let rerun = fake.add_check_run(SCRATCH, HEAD, run("test", ACTIONS, None));
    let other_app = fake.add_check_run(SCRATCH, HEAD, run("test", 1, Some("success")));
    let elsewhere = fake.add_check_run(SCRATCH, OTHER, run("lint", ACTIONS, None));
    let everywhere =
        fake.add_check_run_on_every_commit(SCRATCH, run("e2e", ACTIONS, Some("skipped")));
    let ids = [failed, rerun, other_app, elsewhere, everywhere];
    for (at, id) in ids.iter().enumerate() {
        assert!(ids[at + 1..].iter().all(|later| later > id), "{ids:?}");
    }
    let s = |text: &str| text.to_owned();

    for query in ["", "filter=latest"] {
        let (answer, _) = world.checks(HEAD, query).await;
        assert_eq!(answer["total_count"], 3, "{query}");
        assert_eq!(
            listed(&answer),
            [
                (everywhere, s("e2e"), ACTIONS, Some(s("skipped"))),
                (other_app, s("test"), 1, Some(s("success"))),
                (rerun, s("test"), ACTIONS, None),
            ],
            "{query}"
        );
    }
    let (answer, _) = world.checks(HEAD, "filter=all").await;
    assert_eq!(answer["total_count"], 4);
    assert_eq!(
        listed(&answer),
        [
            (everywhere, s("e2e"), ACTIONS, Some(s("skipped"))),
            (other_app, s("test"), 1, Some(s("success"))),
            (rerun, s("test"), ACTIONS, None),
            (failed, s("test"), ACTIONS, Some(s("failure"))),
        ]
    );
    let first = &answer["check_runs"][0];
    assert_eq!(first["head_sha"], HEAD);
    assert_eq!(first["status"], "completed");
    assert_eq!(first["app"]["slug"], "github-actions");
    assert_eq!(answer["check_runs"][2]["status"], "in_progress");

    // The run of another commit, and the one that stands on every commit.
    let (answer, _) = world.checks(OTHER, "filter=all").await;
    assert_eq!(
        listed(&answer),
        [
            (everywhere, s("e2e"), ACTIONS, Some(s("skipped"))),
            (elsewhere, s("lint"), ACTIONS, None),
        ]
    );
    assert_eq!(answer["check_runs"][0]["head_sha"], OTHER);
}

#[tokio::test]
async fn the_check_runs_come_in_pages_of_an_object() {
    let world = world().await;
    for n in 0..130 {
        world
            .fake
            .add_check_run(SCRATCH, HEAD, run(&format!("job-{n}"), ACTIONS, None));
    }
    let (first, link) = world.checks(HEAD, "per_page=100&page=1").await;
    assert_eq!(first["total_count"], 130);
    assert_eq!(first["check_runs"].as_array().unwrap().len(), 100);
    assert!(link.unwrap().contains("rel=\"next\""));
    let (second, link) = world.checks(HEAD, "per_page=100&page=2").await;
    assert_eq!(second["total_count"], 130);
    assert_eq!(second["check_runs"].as_array().unwrap().len(), 30);
    assert_eq!(link, None);
}

#[tokio::test]
async fn an_app_creates_a_check_run_with_what_the_request_names() {
    let world = world().await;

    let (status, created) = world
        .create(
            &world.token,
            json!({
                "name": "factory/verify",
                "head_sha": HEAD,
                "external_id": "run-1",
                "status": "completed",
                "conclusion": "success",
                "output": { "title": "Passed", "summary": "All of it." },
            }),
        )
        .await;

    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_u64().unwrap();
    assert_eq!(created["name"], "factory/verify");
    assert_eq!(created["head_sha"], HEAD);
    assert_eq!(created["external_id"], "run-1");
    assert_eq!(created["status"], "completed");
    assert_eq!(created["conclusion"], "success");
    assert_eq!(created["output"]["title"], "Passed");
    assert_eq!(created["output"]["summary"], "All of it.");
    assert_eq!(created["app"]["id"], 1);
    assert_eq!(created["app"]["slug"], "app-a");
    let stored = world.fake.check_runs(SCRATCH);
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert_eq!(stored[0].id, id);
    assert_eq!(stored[0].app_id, 1);
    assert_eq!(stored[0].head_sha.as_deref(), Some(HEAD));
    assert_eq!(stored[0].summary.as_deref(), Some("All of it."));

    // A conclusion completes a run whatever its status says, and a run
    // without one is queued.
    let (_, concluded) = world
        .create(
            &world.actions,
            json!({ "name": "test", "head_sha": HEAD, "conclusion": "failure" }),
        )
        .await;
    assert_eq!(concluded["status"], "completed");
    assert_eq!(concluded["app"]["id"], ACTIONS);
    assert_eq!(concluded["external_id"], "");
    let (_, queued) = world
        .create(&world.token, json!({ "name": "lint", "head_sha": HEAD }))
        .await;
    assert_eq!(queued["status"], "queued");
    assert_eq!(queued["conclusion"], Value::Null);
}

#[tokio::test]
async fn a_create_needs_a_name_a_head_and_the_permission() {
    let world = world().await;
    for body in [json!({ "head_sha": HEAD }), json!({ "name": "x" })] {
        let (status, _) = world.create(&world.token, body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let (status, _) = world
        .create(&world.reader, json!({ "name": "x", "head_sha": HEAD }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(world.fake.check_runs(SCRATCH), []);
}

#[tokio::test]
async fn an_update_changes_what_it_names_on_a_run_of_its_own_app_alone() {
    let world = world().await;
    let (_, created) = world
        .create(
            &world.token,
            json!({
                "name": "factory/verify",
                "head_sha": HEAD,
                "external_id": "run-1",
                "conclusion": "failure",
                "output": { "title": "Failed", "summary": "No." },
            }),
        )
        .await;
    let id = created["id"].as_u64().unwrap();

    let (status, updated) = world
        .update(
            &world.token,
            id,
            json!({
                "status": "completed",
                "conclusion": "success",
                "output": { "title": "Passed", "summary": "Yes." },
            }),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["id"], id);
    assert_eq!(updated["head_sha"], HEAD);
    assert_eq!(updated["external_id"], "run-1");
    assert_eq!(updated["conclusion"], "success");
    assert_eq!(updated["output"]["summary"], "Yes.");
    let stored = world.fake.check_runs(SCRATCH);
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].title.as_deref(), Some("Passed"));
    assert_eq!(stored[0].conclusion.as_deref(), Some("success"));

    let (status, _) = world
        .update(&world.actions, id, json!({ "conclusion": "failure" }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = world
        .update(&world.reader, id, json!({ "conclusion": "failure" }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = world
        .update(&world.token, id + 1_000, json!({ "conclusion": "failure" }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        world.fake.check_runs(SCRATCH)[0].conclusion.as_deref(),
        Some("success")
    );
}

#[tokio::test]
async fn check_name_and_app_id_keep_the_runs_of_that_name_and_that_app() {
    let world = world().await;
    let fake = &world.fake;
    let ours = fake.add_check_run(SCRATCH, HEAD, run("factory/verify", 1, Some("success")));
    let theirs = fake.add_check_run(SCRATCH, HEAD, run("factory/verify", ACTIONS, None));
    let lint = fake.add_check_run(SCRATCH, HEAD, run("lint", 1, Some("success")));
    let s = |text: &str| text.to_owned();

    let (answer, _) = world
        .checks(HEAD, "filter=all&check_name=factory%2Fverify")
        .await;
    assert_eq!(
        listed(&answer),
        [
            (theirs, s("factory/verify"), ACTIONS, None),
            (ours, s("factory/verify"), 1, Some(s("success"))),
        ]
    );
    let (answer, _) = world.checks(HEAD, "filter=all&app_id=1").await;
    assert_eq!(
        listed(&answer),
        [
            (lint, s("lint"), 1, Some(s("success"))),
            (ours, s("factory/verify"), 1, Some(s("success"))),
        ]
    );
    let (answer, _) = world
        .checks(HEAD, "filter=all&check_name=factory%2Fverify&app_id=1")
        .await;
    assert_eq!(
        listed(&answer),
        [(ours, s("factory/verify"), 1, Some(s("success")))]
    );
    assert_eq!(answer["check_runs"][0]["external_id"], "");
    assert_eq!(answer["check_runs"][0]["output"]["summary"], Value::Null);
}

/// VAL-9: the job of a check run with its steps, and its log through a
/// `302` to a URL of the fake that needs no credential; a check run without
/// a job has neither.
#[tokio::test]
async fn the_job_of_a_check_run_and_its_log_are_read_as_documented() {
    let world = world().await;
    let id = world.fake.add_check_run(
        SCRATCH,
        HEAD,
        CheckRun {
            name: "test",
            app_id: ACTIONS,
            status: "completed",
            conclusion: Some("failure"),
        },
    );
    let step = JobStep {
        name: "Test",
        conclusion: Some("failure"),
        started_at: "2026-12-07T10:00:03Z",
        completed_at: "2026-12-07T10:00:09Z",
    };
    let jobs = format!("/repos/{SCRATCH}/actions/jobs/{id}");
    let (status, _) = world.send(Request::get(&jobs, world.token.clone())).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    world.fake.add_job(SCRATCH, id, &[step], "line one\n");
    let (status, job) = world.send(Request::get(&jobs, world.token.clone())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(job["id"], id);
    assert_eq!(
        job["steps"],
        json!([{
            "name": "Test",
            "status": "completed",
            "conclusion": "failure",
            "number": 1,
            "started_at": "2026-12-07T10:00:03Z",
            "completed_at": "2026-12-07T10:00:09Z",
        }])
    );
    let logs = world
        .gateway
        .send(&Request::get(format!("{jobs}/logs"), world.token.clone()))
        .await
        .unwrap();
    assert_eq!(logs.status, StatusCode::FOUND);
    assert!(logs.body.is_empty());
    let location = logs.headers["location"].to_str().unwrap().to_owned();
    assert_eq!(
        location,
        format!("{}/_job-logs/{SCRATCH}/{id}", world.fake.url())
    );
    let log = world
        .gateway
        .send(&Request::get(location, Auth::None))
        .await
        .unwrap();
    assert_eq!(log.status, StatusCode::OK);
    assert_eq!(log.body, b"line one\n");
    assert_eq!(log.headers["content-type"], "text/plain; charset=utf-8");
    let none = world
        .gateway
        .send(&Request::get(format!("{jobs}9/logs"), world.token.clone()))
        .await
        .unwrap();
    assert_eq!(none.status, StatusCode::NOT_FOUND);
}
