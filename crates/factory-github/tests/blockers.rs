//! The dispatch's read of the blockers of an issue (rule 3 of 5.3) against
//! `fake-github`, which answers as P-52 saw GitHub answer.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;

use factory_core::blockers::{Blockers, IssueRef, State};
use factory_core::literal_scan::Scan;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Backoff, Gateway};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, Change, FakeGitHub};
use factory_testkit::timer::FakeTimer;

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";
const PUBLIC: &str = "sapientpants/sf-scratch-public";
const PRIVATE: &str = "sapientpants/sf-scratch-private";

struct World {
    fake: FakeGitHub,
    app: App,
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
    fake.make_private(PRIVATE);
    let timer = Arc::new(FakeTimer::new(0.5));
    let gateway = Gateway::new(fake.url(), timer, Backoff::DEFAULT).unwrap();
    let key = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    World {
        fake,
        app: App::new(APP, key, Arc::new(gateway), Scan::default()),
        operator: Actor::user("sapientpants", 305_936),
    }
}

fn scratch() -> Repository {
    Repository::parse(SCRATCH).unwrap()
}

fn at(repository: &str, number: u64) -> IssueRef {
    IssueRef::new(repository, number)
}

impl World {
    fn issue_in(&self, repository: &str, body: &str) -> u64 {
        self.fake
            .open_issue(repository, Some(&self.operator), "An issue", body)
    }

    fn issue(&self) -> u64 {
        self.issue_in(SCRATCH, "")
    }

    fn change(&self, repository: &str, number: u64, change: Change<'_>) {
        self.fake
            .change_issue(repository, number, Some(&self.operator), change);
    }

    async fn blockers(&self, number: u64) -> Blockers {
        self.app.blockers(&scratch(), number).await.unwrap()
    }
}

#[tokio::test]
async fn an_issue_without_blockers_is_held_by_none() {
    let world = world();
    let number = world.issue();
    let blockers = world.blockers(number).await;
    assert_eq!(blockers, Blockers::default());
}

/// P-52: each blocker comes with its state and its repository; one closed
/// as completed and one closed as not planned are closed alike, and one of
/// another repository that the App may read is listed like any other.
#[tokio::test]
async fn each_native_blocker_is_read_with_its_state() {
    let world = world();
    let number = world.issue();
    let open = world.issue();
    let completed = world.issue();
    let not_planned = world.issue();
    let public = world.issue_in(PUBLIC, "");
    for blocker in [open, completed, not_planned] {
        world.fake.add_blocker(SCRATCH, number, SCRATCH, blocker);
    }
    world.fake.add_blocker(SCRATCH, number, PUBLIC, public);
    world.change(SCRATCH, completed, Change::CloseAs("completed"));
    world.change(SCRATCH, not_planned, Change::CloseAs("not_planned"));

    let mut blockers = world.blockers(number).await;
    blockers.read.sort();
    assert_eq!(
        blockers,
        Blockers {
            read: vec![
                (at(SCRATCH, open), State::Open),
                (at(SCRATCH, completed), State::Closed),
                (at(SCRATCH, not_planned), State::Closed),
                (at(PUBLIC, public), State::Open),
            ],
            unlisted_open: 0,
        }
    );
}

/// P-52: a blocker that the App may not read is in no list, and the count
/// of the open blockers holds it all the same.
#[tokio::test]
async fn an_open_blocker_that_the_app_may_not_read_is_counted() {
    let world = world();
    let number = world.issue();
    let hidden = world.issue_in(PRIVATE, "");
    world.fake.add_blocker(SCRATCH, number, PRIVATE, hidden);

    let blockers = world.blockers(number).await;
    assert_eq!(
        blockers,
        Blockers {
            read: Vec::new(),
            unlisted_open: 1,
        }
    );
    assert_eq!(
        blockers.holding(),
        ["1 open blocker that the App may not read"]
    );

    world.change(PRIVATE, hidden, Change::Close);
    assert!(world.blockers(number).await.holding().is_empty());
}

/// A list of more blockers than a page holds is read to its end.
#[tokio::test]
async fn a_list_longer_than_a_page_is_read_to_its_end() {
    let world = world();
    let number = world.issue();
    let blockers: Vec<u64> = (0..105).map(|_| world.issue()).collect();
    for blocker in &blockers {
        world.fake.add_blocker(SCRATCH, number, SCRATCH, *blocker);
        world.change(SCRATCH, *blocker, Change::Close);
    }
    let last = *blockers.last().unwrap();
    world.change(SCRATCH, blockers[0], Change::Close);
    let first = world.issue();
    world.fake.add_blocker(SCRATCH, number, SCRATCH, first);

    let read = world.blockers(number).await;
    assert_eq!(read.read.len(), 106);
    assert_eq!(
        read.holding(),
        [format!("{SCRATCH}#{first}, which is open")]
    );
    assert!(read.read.contains(&(at(SCRATCH, last), State::Closed)));
}

/// The line of the fallback: each issue that it names is read, an open one
/// holds, a closed one does not, and one that the App may not read holds.
/// An issue that is also a native blocker is read once.
#[tokio::test]
async fn the_line_of_the_fallback_names_blockers_that_are_read() {
    let world = world();
    let open = world.issue();
    let closed = world.issue();
    let native = world.issue();
    let hidden = world.issue_in(PRIVATE, "");
    let public = world.issue_in(PUBLIC, "");
    world.change(SCRATCH, closed, Change::Close);
    world.change(PUBLIC, public, Change::Close);
    let body = format!(
        "### Outcome\n\nIt works.\n\nBlocked by: #{open}, #{closed}, #{native}\n\
         Blocked by: {PRIVATE}#{hidden} {PUBLIC}#{public}\n"
    );
    let number = world.issue_in(SCRATCH, &body);
    world.fake.add_blocker(SCRATCH, number, SCRATCH, native);

    let mut blockers = world.blockers(number).await;
    blockers.read.sort();
    assert_eq!(
        blockers,
        Blockers {
            read: vec![
                (at(SCRATCH, open), State::Open),
                (at(SCRATCH, closed), State::Closed),
                (at(SCRATCH, native), State::Open),
                (at(PRIVATE, hidden), State::Unreadable),
                (at(PUBLIC, public), State::Closed),
            ],
            unlisted_open: 0,
        }
    );
}

/// An issue that is not there, named on the line, is one that the App may
/// not read: GitHub answers 404 to both. The issue itself, named on its own
/// line, is passed over, as GitHub refuses it as its own blocker (P-52).
#[tokio::test]
async fn an_issue_on_the_line_that_is_not_there_holds() {
    let world = world();
    let number = world.issue();
    let body = format!("Blocked by: #999, #{number}");
    world.change(SCRATCH, number, Change::Body(&body));
    assert_eq!(
        world.blockers(number).await.holding(),
        [format!("{SCRATCH}#999, which the App may not read")]
    );
}
