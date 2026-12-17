//! The capability probe of a repository (4.3) against `fake-github`: its
//! labels against those of 5.2 (GH-3a), and the features that GitHub
//! offers there, as P-54 saw GitHub give them.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::collections::BTreeSet;
use std::sync::Arc;

use factory_core::engine::Timestamp;
use factory_core::labels::{LABELS, Missing};
use factory_core::literal_scan::Scan;
use factory_core::probe::Feature;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Backoff, Error, Gateway};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, FakeGitHub, Refusal};
use factory_testkit::timer::FakeTimer;

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";

fn world(labels: &[&str]) -> (FakeGitHub, App) {
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    let table: Vec<_> = TABLE
        .iter()
        .map(|(key, level)| (*key, level.as_str()))
        .collect();
    fake.add_app(APP, "sf-scratch-app", &key, &table);
    fake.install(APP, &[SCRATCH], &table);
    for label in labels {
        fake.add_label(SCRATCH, label);
    }
    let timer = Arc::new(FakeTimer::new(0.5));
    let gateway = Gateway::new(fake.url(), timer, Backoff::DEFAULT).unwrap();
    let key = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    let app = App::new(APP, key, Arc::new(gateway), Scan::default());
    (fake, app)
}

fn scratch() -> Repository {
    Repository::parse(SCRATCH).unwrap()
}

#[tokio::test]
async fn the_scratch_repository_has_every_label_and_the_features_that_p_54_saw() {
    let (fake, app) = world(&LABELS);
    fake.open_issue(
        SCRATCH,
        Some(&Actor::user("sapientpants", 305_936)),
        "An issue",
        "",
    );
    let probe = app.probe(&scratch(), Timestamp(42)).await.unwrap();
    assert_eq!(probe.at, Timestamp(42));
    assert_eq!(probe.missing, []);
    assert_eq!(
        probe.found,
        BTreeSet::from([
            Feature::Rulesets,
            Feature::IssueTypes,
            Feature::SubIssues,
            Feature::IssueDependencies,
        ])
    );
    // The labels in REST, then the one query of the features.
    let paths: Vec<String> = fake
        .requests()
        .into_iter()
        .filter(|request| request.path.contains("/labels") || request.path == "/graphql")
        .map(|request| request.path)
        .collect();
    assert_eq!(
        paths,
        [
            format!("/repos/{SCRATCH}/labels?per_page=100&page=1"),
            "/graphql".to_owned(),
        ]
    );
}

#[tokio::test]
async fn a_repository_that_offers_each_feature_has_each_found() {
    let (fake, app) = world(&LABELS);
    fake.offer_every_feature(SCRATCH);
    let probe = app.probe(&scratch(), Timestamp(0)).await.unwrap();
    assert_eq!(probe.found, BTreeSet::from(Feature::ALL));
}

#[tokio::test]
async fn a_repository_that_offers_none_has_none_found_and_the_probe_does_not_fail() {
    let (fake, app) = world(&LABELS);
    fake.offer_no_feature(SCRATCH);
    let probe = app.probe(&scratch(), Timestamp(0)).await.unwrap();
    assert_eq!(probe.found, BTreeSet::new());
    assert_eq!(probe.missing, []);
}

#[tokio::test]
async fn every_missing_label_is_named_with_the_spelling_that_differs_in_letter_case() {
    let labels: Vec<&str> = LABELS
        .into_iter()
        .filter(|label| *label != "risk:low" && *label != "state:ready")
        .chain(["State:Ready"])
        .collect();
    let (_fake, app) = world(&labels);
    let probe = app.probe(&scratch(), Timestamp(0)).await.unwrap();
    assert_eq!(
        probe.missing,
        [
            Missing {
                name: "state:ready",
                spelled: Some("State:Ready".to_owned()),
            },
            Missing {
                name: "risk:low",
                spelled: None,
            },
        ]
    );
}

#[tokio::test]
async fn a_query_that_fails_fails_the_probe() {
    let (fake, app) = world(&LABELS);
    fake.refuse_once("POST", "/graphql", &Refusal::new(200, &[], "Something"));
    let error = app.probe(&scratch(), Timestamp(0)).await.unwrap_err();
    assert!(matches!(error, Error::Invalid(_)), "{error:?}");
    let (fake, app) = world(&LABELS);
    fake.refuse_once(
        "GET",
        &format!("/repos/{SCRATCH}/labels"),
        &Refusal::new(404, &[], "Not Found"),
    );
    let error = app.probe(&scratch(), Timestamp(0)).await.unwrap_err();
    assert!(matches!(error, Error::Status { .. }), "{error:?}");
}
