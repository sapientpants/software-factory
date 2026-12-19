//! The check runs of a head against `fake-github` (D-46): the read of the
//! `ci` wait (VAL-8, ORCH-12), the factory's own checks under their key of
//! 8.5 (5.5, SEC-13, GH-5a), and the job and the log of a red check (VAL-9).

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;

use factory_core::ci::JobStep;
use factory_core::engine::{FactoryCheck, RunId, Sha};
use factory_core::literal_scan::Scan;
use factory_github::app::{App, Repository};
use factory_github::checks::{CheckReport, Reported};
use factory_github::gateway::{Backoff, Error, Gateway, Priority, Scope};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_github::text::{Surface, Text};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{
    CheckRun, Credential, FakeGitHub, JobStep as FakeStep, Refusal,
};
use factory_testkit::timer::FakeTimer;

/// The run and the priority of the writes of these tests (GH-15).
const SCOPE: Scope = Scope::of(RunId(1), Priority::Transition);

const APP: u64 = 5_926_866;
const ACTIONS: u64 = 15_368;
const SCRATCH: &str = "sapientpants/sf-scratch";
const HEAD: &str = "1111111111111111111111111111111111111111";
const VALUE: &str = "sk-ant-oat01-madeup-value-1234567890abcdefghij";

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
    let app = App::new(APP, key, Arc::new(gateway), Scan::new([VALUE]).unwrap());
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

/// The report of `check` on `HEAD` for the run `run` with `conclusion`.
async fn report(
    app: &App,
    check: FactoryCheck,
    run: &str,
    conclusion: Option<&str>,
    summary: &Text,
) -> Result<Reported, Error> {
    let repository = Repository::parse(SCRATCH).unwrap();
    let head = Sha(HEAD.to_owned());
    let title = Text::new("Passed");
    app.report_check(
        SCOPE,
        &repository,
        &CheckReport {
            check,
            head: &head,
            external_id: run,
            conclusion,
            title: &title,
            summary,
        },
    )
    .await
}

#[tokio::test]
async fn a_check_is_created_on_the_head_with_the_run_id_and_updated_under_its_key() {
    let (fake, app) = world();
    let summary = Text::new("Every command passed.");

    let created = report(
        &app,
        FactoryCheck::Verify,
        "run-1",
        Some("success"),
        &summary,
    )
    .await
    .unwrap();
    assert!(created.created);
    let runs = fake.check_runs(SCRATCH);
    assert_eq!(runs.len(), 1, "{runs:?}");
    let run = &runs[0];
    assert_eq!(run.id, created.id);
    assert_eq!(run.head_sha.as_deref(), Some(HEAD));
    assert_eq!(run.name, "factory/verify");
    assert_eq!(run.app_id, APP);
    assert_eq!(run.external_id, "run-1");
    assert_eq!(run.status, "completed");
    assert_eq!(run.conclusion.as_deref(), Some("success"));
    assert_eq!(run.title.as_deref(), Some("Passed"));
    assert_eq!(run.summary.as_deref(), Some("Every command passed."));

    // 8.5: the run of this name, App and run id is found and updated.
    let again = report(
        &app,
        FactoryCheck::Verify,
        "run-1",
        Some("failure"),
        &summary,
    )
    .await
    .unwrap();
    assert_eq!(
        again,
        Reported {
            id: created.id,
            created: false
        }
    );
    let runs = fake.check_runs(SCRATCH);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].conclusion.as_deref(), Some("failure"));
    let lookup = fake
        .requests()
        .into_iter()
        .find(|request| request.method == "GET" && request.path.contains("/check-runs"))
        .unwrap();
    assert!(
        lookup.path.starts_with(&format!(
            "/repos/{SCRATCH}/commits/{HEAD}/check-runs?filter=all&check_name=factory%2Fverify&app_id={APP}"
        )),
        "{}",
        lookup.path
    );
}

#[tokio::test]
async fn a_check_of_another_run_another_name_or_another_app_is_not_taken() {
    let (fake, app) = world();
    let summary = Text::new("Passed.");
    let other_app = fake.add_check_run(
        SCRATCH,
        HEAD,
        CheckRun {
            name: "factory/verify",
            app_id: ACTIONS,
            status: "completed",
            conclusion: Some("failure"),
        },
    );
    let earlier = report(
        &app,
        FactoryCheck::Verify,
        "run-1",
        Some("success"),
        &summary,
    )
    .await
    .unwrap();
    let integrity = report(
        &app,
        FactoryCheck::Integrity,
        "run-2",
        Some("success"),
        &summary,
    )
    .await
    .unwrap();

    let reported = report(
        &app,
        FactoryCheck::Verify,
        "run-2",
        Some("success"),
        &summary,
    )
    .await
    .unwrap();

    assert!(reported.created);
    assert!(![other_app, earlier.id, integrity.id].contains(&reported.id));
    assert_eq!(fake.check_runs(SCRATCH).len(), 4);
}

#[tokio::test]
async fn the_output_passes_through_the_scan_and_the_encoder() {
    let (fake, app) = world();
    let flagged =
        Text::new("The rule `protected path`:\n\n").fenced("@octocat/x.md (x)\nsee #12", 1024);

    report(
        &app,
        FactoryCheck::Integrity,
        "run-1",
        Some("neutral"),
        &flagged,
    )
    .await
    .unwrap();

    let summary = fake.check_runs(SCRATCH)[0].summary.clone().unwrap();
    assert!(
        summary.starts_with("The rule `protected path`:\n\n```"),
        "{summary}"
    );
    assert!(summary.contains("@\u{200B}octocat/x.md (x)"), "{summary}");
    assert!(summary.contains("#\u{200B}12"), "{summary}");

    // SEC-13: a value of the scan, in a part of the host's or one that the
    // encoder changes, sends nothing.
    let before = fake.requests().len();
    for summary in [
        Text::new(format!("Passed {VALUE}.")),
        Text::new("The rule:").fenced(format!("a/{VALUE}"), 1024),
    ] {
        let error = report(
            &app,
            FactoryCheck::Verify,
            "run-1",
            Some("success"),
            &summary,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(
                error,
                Error::Credential {
                    surface: Surface::CheckRun(FactoryCheck::Verify)
                }
            ),
            "{error:?}"
        );
        assert!(!error.to_string().contains(VALUE), "{error}");
    }
    assert_eq!(fake.requests().len(), before);
    assert_eq!(fake.check_runs(SCRATCH).len(), 1);
}

const STEPS: [FakeStep<'static>; 2] = [
    FakeStep {
        name: "Set up job",
        conclusion: Some("success"),
        started_at: "2026-12-07T10:00:01Z",
        completed_at: "2026-12-07T10:00:02Z",
    },
    FakeStep {
        name: "Test",
        conclusion: Some("failure"),
        started_at: "2026-12-07T10:00:03Z",
        completed_at: "2026-12-07T10:00:09Z",
    },
];

/// VAL-9: the job of a red check is read with its steps, and its log through
/// the redirect, whose download is sent no credential.
#[tokio::test]
async fn the_job_of_a_check_is_read_with_its_steps_and_its_log_without_a_credential() {
    let (fake, app) = world();
    let repository = Repository::parse(SCRATCH).unwrap();
    let id = fake.add_check_run(SCRATCH, HEAD, run("test", "completed", Some("failure")));
    let log = "2026-12-07T10:00:04.0000000Z boom\n";
    fake.add_job(SCRATCH, id, &STEPS, log);
    let steps = app.job_steps(&repository, id).await.unwrap().unwrap();
    assert_eq!(
        steps[1],
        JobStep {
            name: "Test".to_owned(),
            conclusion: Some("failure".to_owned()),
            started_at: Some("2026-12-07T10:00:03Z".to_owned()),
            completed_at: Some("2026-12-07T10:00:09Z".to_owned()),
        }
    );
    assert_eq!(steps.len(), 2);
    let read = app.job_log(&repository, id).await.unwrap().unwrap();
    assert_eq!(read, log.as_bytes());
    let requests = fake.requests();
    let download = requests
        .iter()
        .find(|request| request.path.starts_with("/_job-logs/"))
        .unwrap();
    assert_eq!(download.path, format!("/_job-logs/{SCRATCH}/{id}"));
    assert_eq!(download.credential, Credential::None);
    let redirect = requests
        .iter()
        .find(|request| request.path.ends_with("/logs"))
        .unwrap();
    assert_eq!(redirect.credential, Credential::Token);
}

/// A check of another App has no job: neither its steps nor its log are a
/// failure.
#[tokio::test]
async fn a_check_without_a_job_has_no_steps_and_no_log() {
    let (fake, app) = world();
    let repository = Repository::parse(SCRATCH).unwrap();
    let id = fake.add_check_run(SCRATCH, HEAD, run("test", "completed", Some("failure")));
    assert_eq!(app.job_steps(&repository, id).await.unwrap(), None);
    assert_eq!(app.job_log(&repository, id).await.unwrap(), None);
    // A log whose retention passed.
    fake.add_job(SCRATCH, id, &STEPS, "x");
    fake.refuse_once(
        "GET",
        &format!("/repos/{SCRATCH}/actions/jobs/{id}/logs"),
        &Refusal::new(410, &[], "Gone"),
    );
    assert_eq!(app.job_log(&repository, id).await.unwrap(), None);
}

/// A redirect to a URL that is neither `https` nor of the API is not
/// followed, and no error names the URL; another status is a failure.
#[tokio::test]
async fn a_redirect_elsewhere_is_not_followed_and_a_failure_is_reported() {
    let (fake, app) = world();
    let repository = Repository::parse(SCRATCH).unwrap();
    let id = fake.add_check_run(SCRATCH, HEAD, run("test", "completed", Some("failure")));
    fake.add_job(SCRATCH, id, &STEPS, "x");
    let path = format!("/repos/{SCRATCH}/actions/jobs/{id}/logs");
    let elsewhere = "http://example.invalid/log?sig=secret";
    fake.refuse_once(
        "GET",
        &path,
        &Refusal::new(302, &[("location", elsewhere)], ""),
    );
    let error = app.job_log(&repository, id).await.unwrap_err();
    assert!(matches!(error, Error::Invalid(_)), "{error}");
    assert!(!error.to_string().contains("secret"), "{error}");
    assert!(
        !fake
            .requests()
            .iter()
            .any(|request| request.path.contains("example.invalid"))
    );
    fake.refuse_once("GET", &path, &Refusal::new(302, &[], ""));
    assert!(matches!(
        app.job_log(&repository, id).await.unwrap_err(),
        Error::Invalid(_)
    ));
    fake.refuse_once("GET", &path, &Refusal::new(403, &[], "Forbidden"));
    assert!(matches!(
        app.job_log(&repository, id).await.unwrap_err(),
        Error::Status { .. }
    ));
}

/// 8.4, GH-9: a head carries a factory check of a run only where this App
/// reported the check with the run id as its `external_id`.
#[tokio::test]
async fn a_head_carries_a_check_of_a_run_by_its_name_app_and_external_id() {
    let (fake, app) = world();
    let repository = Repository::parse(SCRATCH).unwrap();
    let head = Sha(HEAD.to_owned());
    // Another App's run of the same name counts for nothing.
    fake.add_check_run(
        SCRATCH,
        HEAD,
        run("factory/integrity", "completed", Some("success")),
    );
    let carries = async |check, run: &str| {
        app.carries_check_of(&repository, &head, check, run)
            .await
            .unwrap()
    };
    assert!(!carries(FactoryCheck::Integrity, "run-1").await);

    report(
        &app,
        FactoryCheck::Integrity,
        "run-1",
        Some("success"),
        &Text::new("Passed"),
    )
    .await
    .unwrap();

    assert!(carries(FactoryCheck::Integrity, "run-1").await);
    assert!(!carries(FactoryCheck::Integrity, "run-2").await);
    assert!(!carries(FactoryCheck::Verify, "run-1").await);
    assert!(
        !app.carries_check_of(
            &repository,
            &Sha("2222222222222222222222222222222222222222".to_owned()),
            FactoryCheck::Integrity,
            "run-1",
        )
        .await
        .unwrap()
    );
}

/// 5.5, GH-8: `factory/review` is queued with no conclusion from the push
/// of a head, and the report of the verdict completes the same check run
/// under its key.
#[tokio::test]
async fn a_check_reported_without_a_conclusion_is_queued_and_completed_by_its_next_report() {
    let (fake, app) = world();
    let summary = Text::new("The reviewer has not read this head yet.");
    let queued = report(&app, FactoryCheck::Review, "run-1", None, &summary)
        .await
        .unwrap();
    let runs = fake.check_runs(SCRATCH);
    assert_eq!(runs[0].status, "queued");
    assert_eq!(runs[0].conclusion, None);
    let repository = Repository::parse(SCRATCH).unwrap();
    let head = Sha(HEAD.to_owned());
    let awaits = |run: &'static str| {
        let (app, repository, head) = (&app, &repository, &head);
        async move {
            app.awaits_check_of(repository, head, FactoryCheck::Review, run)
                .await
                .unwrap()
        }
    };
    assert!(awaits("run-1").await);
    assert!(!awaits("run-2").await, "a check of another run");
    let completed = report(
        &app,
        FactoryCheck::Review,
        "run-1",
        Some("success"),
        &summary,
    )
    .await
    .unwrap();
    assert_eq!(completed.id, queued.id);
    assert!(!completed.created);
    let runs = fake.check_runs(SCRATCH);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, "completed");
    assert_eq!(runs[0].conclusion.as_deref(), Some("success"));
    assert!(!awaits("run-1").await, "a completed check awaits nothing");
}
