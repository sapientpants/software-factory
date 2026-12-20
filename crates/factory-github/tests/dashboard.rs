//! The dashboard issue against `fake-github` (15.5, 8.5, PR-3): the create
//! with no label and the pin, the lookup by the marker among the issues
//! that the App created, the edit in place, a body that holds a value of the
//! literal-token scan, which is not written (SEC-13), and the lookup of a
//! nudge among the comments (the row "GitHub" of 19.4).

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;

use factory_core::dashboard::{MARKER, TITLE, nudge_marker};
use factory_core::engine::RunId;
use factory_core::literal_scan::Scan;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Backoff, Error, Gateway, Priority, Scope};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_github::text::{Surface, Text};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, Change, FakeGitHub};
use factory_testkit::timer::FakeTimer;

/// The writes of the dashboard belong to no run (GH-15).
const SCOPE: Scope = Scope::none(Priority::Transition);

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";
const TOKEN: &str = "sk-made-up-token-value-0123456789abcdef";

struct World {
    fake: FakeGitHub,
    app: App,
    operator: Actor,
}

fn world() -> World {
    let table: Vec<_> = TABLE
        .iter()
        .map(|(key, level)| (*key, level.as_str()))
        .collect();
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    fake.add_app(APP, "sf-scratch-app", &key, &table);
    fake.install(APP, &[SCRATCH], &table);
    let operator = Actor::user("sapientpants", 305_936);
    fake.set_role(SCRATCH, &operator, "admin");
    let timer = Arc::new(FakeTimer::new(0.5));
    let gateway = Gateway::new(fake.url(), timer, Backoff::DEFAULT).unwrap();
    let key = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    let scan = Scan::new([TOKEN]).unwrap();
    World {
        fake,
        app: App::new(APP, key, Arc::new(gateway), scan),
        operator,
    }
}

fn scratch() -> Repository {
    Repository::parse(SCRATCH).unwrap()
}

fn body(text: &str) -> Text {
    Text::new(format!("{MARKER}\nThe dashboard.\n\n")).fenced(text, 1024)
}

#[tokio::test]
async fn the_dashboard_is_created_pinned_found_and_edited_in_place() {
    let world = world();
    // Issues that are no dashboard: the operator's, and one of the App's
    // whose marker is not on its first line.
    world
        .fake
        .open_issue(SCRATCH, Some(&world.operator), "Work", MARKER);
    let other = world
        .app
        .create_dashboard(SCOPE, &scratch(), &Text::new(format!("Hello\n{MARKER}\n")))
        .await
        .unwrap();
    assert_eq!(world.app.find_dashboard(&scratch()).await.unwrap(), None);

    let made = world
        .app
        .create_dashboard(SCOPE, &scratch(), &body("42: @someone's #7"))
        .await
        .unwrap();
    world
        .app
        .pin_issue(SCOPE, &scratch(), &made.node_id)
        .await
        .unwrap();
    assert_eq!(world.fake.pinned(SCRATCH), [made.number]);
    assert_eq!(
        world.app.find_dashboard(&scratch()).await.unwrap(),
        Some(made.clone())
    );
    let issue = world
        .fake
        .issues(SCRATCH)
        .into_iter()
        .find(|issue| issue.number == made.number)
        .unwrap();
    assert_eq!(issue.title, TITLE);
    assert!(issue.labels.is_empty(), "{:?}", issue.labels);
    assert!(issue.body.starts_with(MARKER), "{}", issue.body);
    assert!(!issue.body.contains("@someone"), "{}", issue.body);
    assert_eq!(issue.author.as_deref(), Some("sf-scratch-app[bot]"));

    world
        .app
        .edit_dashboard(SCOPE, &scratch(), made.number, &body("edited"))
        .await
        .unwrap();
    let edited = world
        .fake
        .issues(SCRATCH)
        .into_iter()
        .find(|issue| issue.number == made.number)
        .unwrap();
    assert!(edited.body.contains("edited"), "{}", edited.body);
    assert_ne!(other.number, made.number);
}

#[tokio::test]
async fn the_oldest_dashboard_is_found_where_there_are_two() {
    let world = world();
    let first = world
        .app
        .create_dashboard(SCOPE, &scratch(), &body("first"))
        .await
        .unwrap();
    world
        .app
        .create_dashboard(SCOPE, &scratch(), &body("second"))
        .await
        .unwrap();
    assert_eq!(
        world.app.find_dashboard(&scratch()).await.unwrap(),
        Some(first)
    );
}

#[tokio::test]
async fn a_body_with_a_value_of_the_scan_is_not_written() {
    let world = world();
    let error = world
        .app
        .create_dashboard(SCOPE, &scratch(), &body(&format!("title {TOKEN}")))
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            Error::Credential {
                surface: Surface::Dashboard
            }
        ),
        "{error:?}"
    );
    assert!(world.fake.issues(SCRATCH).is_empty());
}

#[tokio::test]
async fn a_nudge_is_found_by_its_marker_on_a_comment_of_the_app() {
    let world = world();
    let made = world
        .app
        .create_dashboard(SCOPE, &scratch(), &body("board"))
        .await
        .unwrap();
    assert!(!world.app.nudged(&scratch(), made.number, 57).await.unwrap());
    // The operator's comment with the marker is no nudge of the factory.
    let by_hand = format!("{}\nby hand", nudge_marker(57));
    world.fake.change_issue(
        SCRATCH,
        made.number,
        Some(&world.operator),
        Change::Comment(&by_hand),
    );
    assert!(!world.app.nudged(&scratch(), made.number, 57).await.unwrap());
    let scope = Scope::of(RunId(1), Priority::Transition);
    world
        .app
        .comment(
            scope,
            &scratch(),
            made.number,
            &Text::new(format!("{}\n@sapientpants, a nudge.\n", nudge_marker(57))),
        )
        .await
        .unwrap();
    assert!(world.app.nudged(&scratch(), made.number, 57).await.unwrap());
    assert!(!world.app.nudged(&scratch(), made.number, 5).await.unwrap());
}
