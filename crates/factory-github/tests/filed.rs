//! The issues that the factory files, against `fake-github` (6.5, 8.5): the
//! create with its labels, its title and its body through the search of the
//! literal-token scan and the encoder (SEC-13, GH-5a), the lookup of the
//! issues that the App created since a time, and what SEC-1 makes of a label
//! that the App applied at the creation, as PLAN-6 says (the row "GitHub" of
//! 19.4).

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;
use std::time::Duration;

use factory_core::engine::RunId;
use factory_core::follow_up::{marker, read_marker};
use factory_core::human_inputs::{accounts, human_inputs};
use factory_core::literal_scan::Scan;
use factory_core::outbound::ZERO_WIDTH_SPACE;
use factory_core::readiness::{Authority, Risk, classes};
use factory_github::app::{App, Repository};
use factory_github::gateway::{Backoff, Error, Gateway, Priority, Scope};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_github::text::{Surface, Text};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, Change, FakeGitHub};
use factory_testkit::timer::FakeTimer;

/// The run and the priority of the writes of these tests (GH-15).
const SCOPE: Scope = Scope::of(RunId(1), Priority::Transition);

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";
const TOKEN: &str = "sk-made-up-token-value-0123456789abcdef";
const RUN: &str = "00000000-0000-0000-0000-000000000001";

struct World {
    fake: FakeGitHub,
    timer: Arc<FakeTimer>,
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
    let gateway = Gateway::new(fake.url(), timer.clone(), Backoff::DEFAULT).unwrap();
    let key = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    let scan = Scan::new([TOKEN]).unwrap();
    World {
        fake,
        timer,
        app: App::new(APP, key, Arc::new(gateway), scan),
        operator,
    }
}

fn scratch() -> Repository {
    Repository::parse(SCRATCH).unwrap()
}

fn body(index: usize, text: &str) -> Text {
    Text::new(format!("{}\nFiled from #7.\n\n", marker(RUN, index))).fenced(text, 1024)
}

impl World {
    async fn file(&self, index: usize, title: &str, text: &str) -> Result<u64, Error> {
        self.app
            .create_follow_up(
                SCOPE,
                &scratch(),
                index,
                title,
                &body(index, text),
                &["state:triage", "factory:origin"],
            )
            .await
    }

    /// Moves both clocks on by a second.
    fn tick(&self) {
        self.fake.advance(Duration::from_secs(1));
        self.timer.advance(Duration::from_secs(1));
    }
}

#[tokio::test]
async fn an_issue_is_created_with_its_labels_as_the_app() {
    let w = world();
    let number = w.file(0, "Fix #3 for @octocat", "See #4.").await.unwrap();

    let issues = w.fake.issues(SCRATCH);
    assert_eq!(issues.len(), 1);
    let issue = &issues[0];
    assert_eq!(issue.number, number);
    assert_eq!(issue.author.as_deref(), Some("sf-scratch-app[bot]"));
    assert_eq!(issue.labels, ["state:triage", "factory:origin"]);
    // GH-5a: the title is neutralised and the body starts with the marker.
    assert_eq!(
        issue.title,
        format!("Fix #{ZERO_WIDTH_SPACE}3 for @{ZERO_WIDTH_SPACE}octocat")
    );
    assert_eq!(read_marker(&issue.body), Some((RUN, 0)));
    assert!(issue.body.contains(&format!("#{ZERO_WIDTH_SPACE}4")));
    assert!(issue.body.contains("Filed from #7."));
    // The labels were added by the App at the creation (PLAN-6).
    let changes = w.fake.label_changes(SCRATCH, number);
    assert_eq!(changes.len(), 2);
    assert!(
        changes
            .iter()
            .all(|change| change.added && change.actor.as_deref() == Some("sf-scratch-app"))
    );
}

#[tokio::test]
async fn a_value_of_the_scan_in_the_title_or_the_body_sends_nothing() {
    let w = world();
    let title = w.file(1, &format!("Leak {TOKEN}"), "Fine.").await;
    assert!(
        matches!(
            title,
            Err(Error::Credential {
                surface: Surface::FollowUpTitle { index: 1 }
            })
        ),
        "{title:?}"
    );
    let body = w.file(2, "Fine", &format!("Leak {TOKEN}")).await;
    assert!(
        matches!(
            body,
            Err(Error::Credential {
                surface: Surface::FollowUpBody { index: 2 }
            })
        ),
        "{body:?}"
    );
    assert!(w.fake.issues(SCRATCH).is_empty());
    assert!(
        w.fake
            .requests()
            .iter()
            .all(|request| request.method != "POST" || !request.path.ends_with("/issues"))
    );
}

#[tokio::test]
async fn the_lookup_lists_the_issues_that_the_app_created_since_a_time() {
    let w = world();
    let before = w
        .fake
        .open_issue(SCRATCH, Some(&w.operator), "Mine", "Body.");
    let earlier = w.file(0, "Earlier", "Old.").await.unwrap();
    w.tick();
    let since = w.fake.now();
    let filed = w.file(1, "Later", "New.").await.unwrap();

    let created = w.app.created_issues(&scratch(), since).await.unwrap();

    let numbers: Vec<u64> = created.iter().map(|issue| issue.number).collect();
    assert_eq!(numbers, [filed]);
    assert_eq!(created[0].title, "Later");
    assert_eq!(read_marker(&created[0].body), Some((RUN, 1)));
    // Each issue that the App created is listed from an earlier time, and
    // none of another author's.
    let all = w
        .app
        .created_issues(&scratch(), since - Duration::from_secs(60))
        .await
        .unwrap();
    let mut numbers: Vec<u64> = all.iter().map(|issue| issue.number).collect();
    numbers.sort_unstable();
    assert_eq!(numbers, [earlier, filed]);
    assert!(!numbers.contains(&before));
    // 8.5: the list of the repository's issues, by `creator`; no search.
    let paths: Vec<String> = w
        .fake
        .requests()
        .into_iter()
        .map(|request| request.path)
        .filter(|path| path.contains("/issues?"))
        .collect();
    assert!(
        paths
            .iter()
            .all(|path| path.contains("state=all&creator=sf-scratch-app%5Bbot%5D&since=")),
        "{paths:?}"
    );
    assert!(
        w.fake
            .requests()
            .iter()
            .all(|request| !request.path.starts_with("/search"))
    );
}

#[tokio::test]
async fn a_label_that_the_app_applied_at_the_creation_is_honoured_once_approved() {
    let w = world();
    let number = w
        .app
        .create_follow_up(
            SCOPE,
            &scratch(),
            0,
            "Lower",
            &body(0, "Text."),
            &["state:triage", "risk:low"],
        )
        .await
        .unwrap();
    w.tick();
    w.fake.change_issue(
        SCRATCH,
        number,
        Some(&w.operator),
        Change::Label("state:ready"),
    );
    let bot = w.app.bot_id(&scratch()).await.unwrap();

    // The read of the human inputs (D-65) and the claim's read alike.
    let inputs = w.app.read_inputs(&scratch(), number).await.unwrap();
    assert!(inputs.created_at.is_some() && inputs.author.is_some());
    let mut authority = Authority::default();
    w.app
        .read_authority(&scratch(), accounts(&inputs), &mut authority)
        .await
        .unwrap();
    assert_eq!(
        human_inputs(&inputs, &authority, bot).classes.risk,
        Risk::Low
    );
    let read = w.app.read_issue(&scratch(), number).await.unwrap();
    assert_eq!(read.issue.created_at, inputs.created_at);
    assert_eq!(classes(&read.issue, &authority, bot).risk, Risk::Low);

    // Changed since by another account: no longer covered.
    let stranger = Actor::user("octocat", 583_231);
    w.tick();
    w.fake.change_issue(
        SCRATCH,
        number,
        Some(&stranger),
        Change::Unlabel("risk:low"),
    );
    w.fake
        .change_issue(SCRATCH, number, Some(&stranger), Change::Label("risk:low"));
    let inputs = w.app.read_inputs(&scratch(), number).await.unwrap();
    let mut authority = Authority::default();
    w.app
        .read_authority(&scratch(), accounts(&inputs), &mut authority)
        .await
        .unwrap();
    assert_eq!(
        human_inputs(&inputs, &authority, bot).classes.risk,
        Risk::High
    );
}

#[tokio::test]
async fn the_search_of_a_follow_up_finds_a_value_and_sends_nothing() {
    let w = world();
    assert!(w.app.search_follow_up(0, "Fine", &body(0, "Fine.")).is_ok());
    assert!(matches!(
        w.app
            .search_follow_up(1, &format!("Leak {TOKEN}"), &body(1, "Fine.")),
        Err(Error::Credential {
            surface: Surface::FollowUpTitle { index: 1 }
        })
    ));
    assert!(matches!(
        w.app
            .search_follow_up(2, "Fine", &body(2, &format!("Leak {TOKEN}"))),
        Err(Error::Credential {
            surface: Surface::FollowUpBody { index: 2 }
        })
    ));
    assert!(w.fake.requests().is_empty());
}
