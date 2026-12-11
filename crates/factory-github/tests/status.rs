//! The status comment against `fake-github` (5.4, GH-5, D-46): its create,
//! its edit in place, and the lookup of GH-5 that stands in for the journal
//! (ORCH-7). The values searched for are made up, never the operator's token
//! (19.4).

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;

use factory_core::engine::RunId;
use factory_core::literal_scan::Scan;
use factory_core::status::{Marker, Rounds};
use factory_github::app::{App, Repository};
use factory_github::gateway::{Backoff, Error, Gateway, Priority, Scope};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_github::text::{Surface, Text};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, Change, FakeGitHub};
use factory_testkit::timer::FakeTimer;
use http::Method;

/// The run and the priority of the writes of these tests (GH-15).
const SCOPE: Scope = Scope::of(RunId(1), Priority::Transition);

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";
const VALUE: &str = "sk-ant-oat01-madeup-value-1234567890abcdefghij";

struct World {
    fake: FakeGitHub,
    app: App,
    issue: u64,
    operator: Actor,
}

fn world() -> World {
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
    let operator = Actor::user("sapientpants", 305_936);
    let issue = fake.open_issue(SCRATCH, Some(&operator), "Title", "Body.");
    World {
        fake,
        app: App::new(APP, key, Arc::new(gateway), Scan::new([VALUE]).unwrap()),
        issue,
        operator,
    }
}

fn scratch() -> Repository {
    Repository::parse(SCRATCH).unwrap()
}

fn marker(run: &str, stage: &str) -> Marker {
    Marker {
        run_id: run.to_owned(),
        attempt: 1,
        stage: stage.to_owned(),
        branch: Some("factory/issue-1".to_owned()),
        pr: None,
        base_sha: None,
        head_sha: None,
        policy_sha: None,
        snapshot_sha256: None,
        title_body_sha256: None,
        tier: Some(1),
        risk: Some("low".to_owned()),
        plan_sha256: None,
        plan_approved_by: None,
        locked_paths_sha256: None,
        escalation: None,
        spend_usd: 0.0,
        budget_grants: 0,
        rounds: Rounds::default(),
        size_strikes: 0,
        last_failure: None,
        children: Vec::new(),
        factory_version: "0.1.0".to_owned(),
        unknown: serde_json::Map::new(),
    }
}

fn text(marker: &Marker) -> Text {
    Text::new(marker.block()).host("\n**Stage:** `claim`\n")
}

#[tokio::test]
async fn the_comment_is_created_found_and_edited_in_place() {
    let world = world();
    let created = marker("run-1", "claim");
    let id = world
        .app
        .create_status_comment(SCOPE, &scratch(), world.issue, &text(&created))
        .await
        .unwrap();
    let found = world
        .app
        .find_status_comment(&scratch(), world.issue)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.id, id);
    assert_eq!(found.marker, Some(created));
    let edited = marker("run-1", "implement");
    world
        .app
        .update_status_comment(SCOPE, &scratch(), world.issue, id, &text(&edited))
        .await
        .unwrap();
    let comments = world.fake.comments(SCRATCH, world.issue);
    assert_eq!(comments.len(), 1, "edited in place");
    assert!(comments[0].edited);
    assert_eq!(comments[0].author.as_deref(), Some("sf-scratch-app[bot]"));
    assert!(comments[0].body.starts_with("<!-- factory:state v1\n"));
    let found = world
        .app
        .find_status_comment(&scratch(), world.issue)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.marker, Some(edited));
    let edit = world
        .fake
        .requests()
        .into_iter()
        .find(|request| request.method == Method::PATCH)
        .unwrap();
    assert_eq!(edit.path, format!("/repos/{SCRATCH}/issues/comments/{id}"));
}

#[tokio::test]
async fn the_lookup_takes_the_newest_comment_of_the_app_that_starts_with_the_marker() {
    let world = world();
    assert_eq!(
        world
            .app
            .find_status_comment(&scratch(), world.issue)
            .await
            .unwrap(),
        None
    );
    let older = world
        .app
        .create_status_comment(
            SCOPE,
            &scratch(),
            world.issue,
            &text(&marker("run-1", "cancelled")),
        )
        .await
        .unwrap();
    let newer = world
        .app
        .create_status_comment(
            SCOPE,
            &scratch(),
            world.issue,
            &text(&marker("run-2", "claim")),
        )
        .await
        .unwrap();
    assert!(newer > older);
    // A marker that a human wrote, and one further into a comment of the
    // App's, are ignored (GH-5).
    let forged = marker("run-3", "implement").block();
    world.fake.change_issue(
        SCRATCH,
        world.issue,
        Some(&world.operator),
        Change::Comment(&forged),
    );
    world
        .app
        .comment(
            SCOPE,
            &scratch(),
            world.issue,
            &Text::new("A comment of the App's.\n").host(forged.clone()),
        )
        .await
        .unwrap();
    let found = world
        .app
        .find_status_comment(&scratch(), world.issue)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.id, newer);
    assert_eq!(found.marker.unwrap().run_id, "run-2");
}

#[tokio::test]
async fn the_lookup_reads_every_page_of_the_comments() {
    let world = world();
    for at in 0..130 {
        world.fake.change_issue(
            SCRATCH,
            world.issue,
            Some(&world.operator),
            Change::Comment(&format!("comment {at}")),
        );
    }
    let id = world
        .app
        .create_status_comment(
            SCOPE,
            &scratch(),
            world.issue,
            &text(&marker("run-1", "claim")),
        )
        .await
        .unwrap();
    let found = world
        .app
        .find_status_comment(&scratch(), world.issue)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.id, id);
    let pages = world
        .fake
        .requests()
        .into_iter()
        .filter(|request| request.method == Method::GET && request.path.contains("/comments?"))
        .count();
    assert_eq!(pages, 2);
}

#[tokio::test]
async fn the_human_readable_part_passes_through_the_scan_and_the_encoder() {
    let world = world();
    let created = marker("run-1", "claim");
    let id = world
        .app
        .create_status_comment(
            SCOPE,
            &scratch(),
            world.issue,
            &text(&created).fenced("cc @octocat on #12 -->", 1024),
        )
        .await
        .unwrap();
    let body = &world.fake.comments(SCRATCH, world.issue)[0].body;
    assert!(body.contains("@\u{200B}octocat"), "{body}");
    assert!(body.contains("#\u{200B}12"), "{body}");
    assert_eq!(Marker::read(body), Some(created.clone()));
    for write in [true, false] {
        let leaking = text(&created).fenced(format!("env: {VALUE}"), 1024);
        let error = if write {
            world
                .app
                .create_status_comment(SCOPE, &scratch(), world.issue, &leaking)
                .await
                .unwrap_err()
        } else {
            world
                .app
                .update_status_comment(SCOPE, &scratch(), world.issue, id, &leaking)
                .await
                .unwrap_err()
        };
        assert!(
            matches!(error, Error::Credential { surface: Surface::StatusComment { number } } if number == world.issue),
            "{error:?}"
        );
        assert!(!error.to_string().contains(VALUE));
    }
    let comments = world.fake.comments(SCRATCH, world.issue);
    assert_eq!(comments.len(), 1);
    assert!(!comments[0].edited, "no write was sent");
}
