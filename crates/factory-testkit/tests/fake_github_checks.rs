//! `fake-github` against what it says it answers to the read of the check
//! runs of a commit (VAL-8, D-46): the runs that a test made, with
//! `filter=latest` and `filter=all`, in pages of an object. No probe read a
//! check run, so the answers are those that GitHub documents. The requests
//! here are not the adapter's, so that a wrong fake fails here.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;
use std::time::Duration;

use factory_core::literal_scan::Scan;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Auth, Backoff, Gateway, Request};
use factory_github::key::AppKey;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{CheckRun, FakeGitHub};
use factory_testkit::timer::FakeTimer;
use http::StatusCode;
use http::header::LINK;
use serde_json::Value;

const SCRATCH: &str = "sapientpants/sf-scratch";
const ACTIONS: u64 = 15_368;
const HEAD: &str = "1111111111111111111111111111111111111111";
const OTHER: &str = "2222222222222222222222222222222222222222";

struct World {
    fake: FakeGitHub,
    gateway: Arc<Gateway>,
    token: Auth,
}

async fn world() -> World {
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    fake.add_app(1, "app-a", &key, &[]);
    fake.add_app(ACTIONS, "github-actions", &MadeUpKey::generate(), &[]);
    fake.install(1, &[SCRATCH], &[]);
    let backoff = Backoff {
        attempts: 1,
        ..Backoff::DEFAULT
    };
    let gateway =
        Arc::new(Gateway::new(fake.url(), Arc::new(FakeTimer::new(0.0)), backoff).unwrap());
    let pem = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    let app = App::new(1, pem, Arc::clone(&gateway), Scan::default());
    let token = app
        .token(&Repository::parse(SCRATCH).unwrap())
        .await
        .unwrap()
        .auth();
    World {
        fake,
        gateway,
        token,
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
