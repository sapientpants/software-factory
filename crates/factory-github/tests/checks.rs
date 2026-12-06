//! The read of the check runs of a head against `fake-github` (VAL-8,
//! ORCH-12, D-46).

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;

use factory_core::engine::Sha;
use factory_core::literal_scan::Scan;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Backoff, Gateway};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{CheckRun, FakeGitHub};
use factory_testkit::timer::FakeTimer;

const APP: u64 = 5_926_866;
const ACTIONS: u64 = 15_368;
const SCRATCH: &str = "sapientpants/sf-scratch";
const HEAD: &str = "1111111111111111111111111111111111111111";

fn world() -> (FakeGitHub, App) {
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    let table: Vec<_> = TABLE
        .iter()
        .map(|(key, level)| (*key, level.as_str()))
        .collect();
    fake.add_app(APP, "sf-scratch-app", &key, &table);
    fake.install(APP, &[SCRATCH], &table);
    let backoff = Backoff {
        attempts: 1,
        ..Backoff::DEFAULT
    };
    let gateway = Gateway::new(fake.url(), Arc::new(FakeTimer::new(0.5)), backoff).unwrap();
    let key = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    let app = App::new(APP, key, Arc::new(gateway), Scan::default());
    (fake, app)
}

fn run<'a>(name: &'a str, status: &'a str, conclusion: Option<&'a str>) -> CheckRun<'a> {
    CheckRun {
        name,
        app_id: ACTIONS,
        status,
        conclusion,
    }
}

#[tokio::test]
async fn the_check_runs_of_a_head_are_read_with_their_app_status_and_conclusion() {
    let (fake, app) = world();
    let repository = Repository::parse(SCRATCH).unwrap();
    let failed = fake.add_check_run(SCRATCH, HEAD, run("test", "completed", Some("failure")));
    let rerun = fake.add_check_run(SCRATCH, HEAD, run("test", "in_progress", None));
    let lint = fake.add_check_run(SCRATCH, HEAD, run("lint", "completed", Some("success")));
    fake.add_check_run(
        SCRATCH,
        "2222222222222222222222222222222222222222",
        run("e2e", "queued", None),
    );
    let seen = app
        .check_runs(&repository, &Sha(HEAD.to_owned()))
        .await
        .unwrap();
    let mut seen: Vec<_> = seen
        .iter()
        .map(|run| {
            (
                run.id,
                run.name.as_str(),
                run.app_id,
                run.status.as_str(),
                run.conclusion.as_deref(),
            )
        })
        .collect();
    seen.sort_unstable();
    // `filter=all`: the run that failed and its re-run. Another commit's
    // run is not listed.
    assert_eq!(
        seen,
        [
            (failed, "test", Some(ACTIONS), "completed", Some("failure")),
            (rerun, "test", Some(ACTIONS), "in_progress", None),
            (lint, "lint", Some(ACTIONS), "completed", Some("success")),
        ]
    );
    let request = fake
        .requests()
        .into_iter()
        .find(|request| request.path.contains("/check-runs"))
        .unwrap();
    assert!(
        request.path.starts_with(&format!(
            "/repos/{SCRATCH}/commits/{HEAD}/check-runs?filter=all"
        )),
        "{}",
        request.path
    );
}

#[tokio::test]
async fn every_page_of_the_check_runs_is_read() {
    let (fake, app) = world();
    let repository = Repository::parse(SCRATCH).unwrap();
    let names: Vec<String> = (0..130).map(|n| format!("job-{n}")).collect();
    for name in &names {
        fake.add_check_run(SCRATCH, HEAD, run(name, "completed", Some("success")));
    }
    let seen = app
        .check_runs(&repository, &Sha(HEAD.to_owned()))
        .await
        .unwrap();
    assert_eq!(seen.len(), 130);
    let pages = fake
        .requests()
        .iter()
        .filter(|request| request.path.contains("/check-runs"))
        .count();
    assert_eq!(pages, 2);
}
