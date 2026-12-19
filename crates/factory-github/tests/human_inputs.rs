//! What SEC-1 makes of the human inputs of an issue as the read of D-65
//! takes it from `fake-github`, which returns the events in pages as probe
//! P-8 saw GitHub return them: the deciding event on an older page, and who
//! closed the issue of a stop (13.7), and the list of the issues that carry
//! a stop. The claim's read takes no close.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;
use std::time::Duration;

use factory_core::human_inputs::{HumanInputs, Priority, Standing, accounts, human_inputs};
use factory_core::literal_scan::Scan;
use factory_core::readiness::{Authority, Change as Changed, Issue, Risk};
use factory_github::app::{App, Repository};
use factory_github::gateway::{Backoff, Gateway};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, Change, Closer, FakeGitHub};
use factory_testkit::timer::FakeTimer;

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";

struct World {
    fake: FakeGitHub,
    timer: Arc<FakeTimer>,
    app: App,
    operator: Actor,
    stranger: Actor,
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
    let timer = Arc::new(FakeTimer::new(0.5));
    let gateway = Gateway::new(fake.url(), timer.clone(), Backoff::DEFAULT).unwrap();
    let key = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    let operator = Actor::user("sapientpants", 305_936);
    fake.set_role(SCRATCH, &operator, "admin");
    World {
        fake,
        timer,
        app: App::new(APP, key, Arc::new(gateway), Scan::default()),
        operator,
        stranger: Actor::user("octocat", 583_231),
    }
}

fn scratch() -> Repository {
    Repository::parse(SCRATCH).unwrap()
}

impl World {
    fn issue(&self) -> u64 {
        self.fake
            .open_issue(SCRATCH, Some(&self.operator), "Title 0", "Body 0.")
    }

    /// Makes `change` as `actor`, a second after the last.
    fn change(&self, number: u64, actor: Option<&Actor>, change: Change<'_>) {
        self.fake.advance(Duration::from_secs(1));
        self.timer.advance(Duration::from_secs(1));
        self.fake.change_issue(SCRATCH, number, actor, change);
    }

    /// 100 label events of the operator's, which push every earlier event
    /// onto an older page.
    fn fill_a_page(&self, number: u64) {
        for _ in 0..50 {
            self.change(number, Some(&self.operator), Change::Label("bug"));
            self.change(number, Some(&self.operator), Change::Unlabel("bug"));
        }
    }

    /// The issue, with the permissions that the decision asks for, and
    /// the id of the App's bot account.
    async fn read(&self, number: u64) -> (Issue, Authority, u64) {
        let issue = self.app.read_inputs(&scratch(), number).await.unwrap();
        assert!(issue.events.len() > 100, "an older page was read");
        let mut authority = Authority::default();
        self.app
            .read_authority(&scratch(), accounts(&issue), &mut authority)
            .await
            .unwrap();
        let bot = self.app.bot_id(&scratch()).await.unwrap();
        (issue, authority, bot)
    }
}

fn decided<'a>(issue: &'a Issue, authority: &Authority, bot: u64) -> HumanInputs<'a> {
    human_inputs(issue, authority, bot)
}

#[tokio::test]
async fn a_hold_that_the_operator_applied_on_an_older_page_outlasts_its_removal_by_another() {
    let world = world();
    let number = world.issue();
    world.change(number, Some(&world.operator), Change::Label("factory:hold"));
    world.fill_a_page(number);
    world.change(
        number,
        Some(&world.stranger),
        Change::Unlabel("factory:hold"),
    );
    let (read, authority, bot) = world.read(number).await;
    assert_eq!(
        decided(&read, &authority, bot).hold,
        Standing::InForce(&read.events[0])
    );
}

#[tokio::test]
async fn a_restart_that_another_applied_again_fails_whatever_the_older_page_holds() {
    let world = world();
    let number = world.issue();
    world.change(
        number,
        Some(&world.operator),
        Change::Label("factory:restart"),
    );
    world.fill_a_page(number);
    for change in [
        Change::Unlabel("factory:restart"),
        Change::Label("factory:restart"),
    ] {
        world.change(number, Some(&world.stranger), change);
    }
    let (read, authority, bot) = world.read(number).await;
    let Standing::Fails { actor } = decided(&read, &authority, bot).restart else {
        panic!("the restart passed the check");
    };
    assert_eq!(actor.map(|actor| actor.login.as_str()), Some("octocat"));
}

#[tokio::test]
async fn a_class_label_and_a_priority_that_another_removed_keep_their_values() {
    let world = world();
    let number = world.issue();
    for label in ["risk:low", "priority:p0"] {
        world.change(number, Some(&world.operator), Change::Label(label));
    }
    world.fill_a_page(number);
    for label in ["risk:low", "priority:p0"] {
        world.change(number, Some(&world.stranger), Change::Unlabel(label));
    }
    let (read, authority, bot) = world.read(number).await;
    let inputs = decided(&read, &authority, bot);
    assert_eq!(inputs.classes.risk, Risk::Low);
    assert_eq!(inputs.reapply, ["risk:low"]);
    assert_eq!(inputs.priority, Some(Priority::P0));
}

#[tokio::test]
async fn the_close_of_a_stop_on_an_older_page_lifts_it_where_the_operator_closed_it() {
    let world = world();
    let number = world.issue();
    world.change(number, Some(&world.operator), Change::Label("factory:stop"));
    world.change(number, Some(&world.operator), Change::Close);
    world.change(number, Some(&world.stranger), Change::Reopen);
    world.fill_a_page(number);
    let (read, authority, bot) = world.read(number).await;
    assert_eq!(read.events[1].change, Changed::Closed { closer: false });
    assert_eq!(read.events[2].change, Changed::Reopened);
    assert_eq!(decided(&read, &authority, bot).stop, Standing::Absent);
}

#[tokio::test]
async fn a_stop_closed_by_another_or_through_a_pull_request_stays_in_force() {
    let world = world();
    for close in [
        (Some(&world.stranger), Change::Close),
        (
            Some(&world.operator),
            Change::CloseThrough(Closer::PullRequest),
        ),
        (Some(&world.operator), Change::CloseThrough(Closer::Commit)),
        (None, Change::Close),
    ] {
        let number = world.issue();
        world.change(number, Some(&world.operator), Change::Label("factory:stop"));
        world.change(number, close.0, close.1);
        world.fill_a_page(number);
        let (read, authority, bot) = world.read(number).await;
        assert!(!read.open);
        assert_eq!(
            decided(&read, &authority, bot).stop,
            Standing::InForce(&read.events[0]),
            "{close:?}"
        );
    }
}

#[tokio::test]
async fn a_class_label_that_the_app_applied_again_reads_as_its_value() {
    let world = world();
    let number = world.issue();
    world.change(number, Some(&world.operator), Change::Label("risk:low"));
    world.fill_a_page(number);
    world.change(number, Some(&world.stranger), Change::Unlabel("risk:low"));
    let bot = world.app.bot_id(&scratch()).await.unwrap();
    let app = Actor::bot("sf-scratch-app", bot);
    world.change(number, Some(&app), Change::Label("risk:low"));
    let (read, authority, bot) = world.read(number).await;
    let inputs = decided(&read, &authority, bot);
    assert_eq!(inputs.classes.risk, Risk::Low);
    assert!(!inputs.classes.plan_gate);
    assert!(inputs.reapply.is_empty());
}

#[tokio::test]
async fn the_claims_read_takes_no_close() {
    let world = world();
    let number = world.issue();
    world.change(number, Some(&world.operator), Change::Close);
    world.change(number, Some(&world.operator), Change::Reopen);
    let read = world.app.read_issue(&scratch(), number).await.unwrap();
    assert!(read.issue.events.is_empty());
    let inputs = world.app.read_inputs(&scratch(), number).await.unwrap();
    assert_eq!(inputs.events.len(), 2);
}

/// 13.7: the list that the stop is read from holds the issues that carry
/// the label, the open ones alone unless every state is asked for, whoever
/// applied it.
#[tokio::test]
async fn the_issues_that_carry_a_stop_are_listed_open_or_of_every_state() {
    let world = world();
    let open = world.issue();
    let closed = world.issue();
    let other = world.issue();
    let unlabelled = world.issue();
    world.change(open, Some(&world.operator), Change::Label("factory:stop"));
    world.change(closed, Some(&world.operator), Change::Label("factory:stop"));
    world.change(closed, Some(&world.stranger), Change::Close);
    world.change(other, Some(&world.stranger), Change::Label("factory:stop"));
    world.change(unlabelled, Some(&world.operator), Change::Label("bug"));
    let numbers = |every_state: bool| {
        let app = &world.app;
        async move {
            let mut numbers: Vec<u64> = app
                .labelled_issues(&scratch(), "factory:stop", every_state)
                .await
                .unwrap()
                .issues
                .into_iter()
                .map(|issue| issue.number)
                .collect();
            numbers.sort_unstable();
            numbers
        }
    };
    assert_eq!(numbers(false).await, [open, other]);
    assert_eq!(numbers(true).await, [open, closed, other]);
    let asked: Vec<String> = world
        .fake
        .requests()
        .into_iter()
        .map(|request| request.path)
        .filter(|path| path.starts_with(&format!("/repos/{SCRATCH}/issues?")))
        .collect();
    assert_eq!(
        asked,
        [
            format!("/repos/{SCRATCH}/issues?state=open&labels=factory%3Astop&per_page=100&page=1"),
            format!("/repos/{SCRATCH}/issues?state=all&labels=factory%3Astop&per_page=100&page=1"),
        ]
    );
}
