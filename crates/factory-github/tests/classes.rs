//! The class of every call of the adapter (GH-15, GH-16): each write names
//! the run and the priority that its caller gave it, the mint of an
//! installation token belongs to no run and goes first, a read has no class,
//! and the writes that create content are a pull request and a comment, an
//! edit of either's text among them, as P-10 left GH-16 counting it.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::{Arc, Mutex};

use factory_core::engine::{FactoryCheck, RunId, Sha};
use factory_core::literal_scan::Scan;
use factory_github::app::{App, MINT, Repository};
use factory_github::checks::CheckReport;
use factory_github::gateway::{Backoff, Class, Content, Gateway, Priority, Request, Scope};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_github::queue::Object;
use factory_github::text::Text;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, Entry, FakeGitHub};
use factory_testkit::timer::FakeTimer;

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";
const BRANCH: &str = "factory/issue-7";
const RUN: RunId = RunId(7);

/// What the gateway was given of one request.
#[derive(Debug, Clone)]
struct Seen {
    path: String,
    mutation: bool,
    class: Option<Class>,
    content: bool,
    object: Option<Object>,
    installation: Option<u64>,
}

struct World {
    fake: FakeGitHub,
    app: App,
    seen: Arc<Mutex<Vec<Seen>>>,
    head: Sha,
    /// The installation on the scratch repository.
    installation: u64,
}

impl World {
    /// The scratch repository with one commit, and the App installed with
    /// every permission of its table, through a gateway that is witnessed.
    fn new() -> Self {
        let table: Vec<_> = TABLE
            .iter()
            .map(|(key, level)| (*key, level.as_str()))
            .collect();
        let key = MadeUpKey::generate();
        let fake = FakeGitHub::start().unwrap();
        fake.add_app(APP, "sf-scratch-app", &key, &table);
        let installation = fake.install(APP, &[SCRATCH], &table);
        let head = Sha(fake.commit(SCRATCH, &[("README.md", Entry::File(b"x\n"))]));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let witness = {
            let seen = Arc::clone(&seen);
            Arc::new(move |request: &Request| {
                seen.lock().unwrap().push(Seen {
                    path: request.path.clone(),
                    mutation: request.is_mutation(),
                    class: request.class(),
                    content: request.creates_content(),
                    object: request.object(),
                    installation: request.auth.installation(),
                });
            })
        };
        let timer = Arc::new(FakeTimer::new(0.5));
        let gateway = Gateway::new(fake.url(), timer, Backoff::DEFAULT)
            .unwrap()
            .witnessed(witness);
        let key = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
        Self {
            fake,
            app: App::new(APP, key, Arc::new(gateway), Scan::default()),
            seen,
            head,
            installation,
        }
    }

    /// What the gateway was given since the last call, without the reads.
    /// Every read has no class and creates no content.
    fn mutations(&self) -> Vec<Seen> {
        let seen: Vec<Seen> = self.seen.lock().unwrap().drain(..).collect();
        for read in seen.iter().filter(|seen| !seen.mutation) {
            assert_eq!(read.class, None, "{read:?}");
            assert!(!read.content, "{read:?}");
        }
        seen.into_iter().filter(|seen| seen.mutation).collect()
    }

    /// The classes of the mutations of one write of the adapter, made with
    /// `scope`: the mint of a token, where there was one, has its own class,
    /// and every other mutation has `scope` and creates content where
    /// `content` says.
    fn written(&self, scope: Scope, content: Content) -> usize {
        self.writes(scope, content, None)
    }

    /// As [`World::written`], where each mutation but the mint writes the
    /// whole of `object`, or none (GH-13).
    fn writes(&self, scope: Scope, content: Content, object: Option<Object>) -> usize {
        let mutations = self.mutations();
        let mut written = 0;
        for mutation in &mutations {
            let class = mutation
                .class
                .unwrap_or_else(|| panic!("a mutation of the adapter has no class: {mutation:?}"));
            if mutation.path.ends_with("/access_tokens") {
                assert_eq!(class, MINT);
                assert_eq!(mutation.object, None);
                // The mint is made with the App's token, of no installation.
                assert_eq!(mutation.installation, None);
                continue;
            }
            assert_eq!(class, scope.class(content), "{mutation:?}");
            assert_eq!(
                mutation.content,
                content == Content::Creates,
                "{mutation:?}"
            );
            assert_eq!(mutation.object, object, "{mutation:?}");
            // Each is made with the installation's token, so that a request
            // that creates content counts for its budget (GH-16).
            assert_eq!(
                mutation.installation,
                Some(self.installation),
                "{mutation:?}"
            );
            written += 1;
        }
        written
    }
}

fn scratch() -> Repository {
    Repository::parse(SCRATCH).unwrap()
}

/// Every write of the adapter, each with a scope of its own, and the
/// classes that reached the gateway.
#[tokio::test]
async fn no_call_of_the_adapter_is_without_its_class() {
    let w = World::new();
    let repository = scratch();
    let claim = Scope::of(RUN, Priority::ClaimMerge);
    let transition = Scope::of(RUN, Priority::Transition);
    let check = Scope::of(RUN, Priority::CheckRun);

    // The claim (8.2): the ref, its force-update, the labels.
    w.app
        .create_ref(claim, &repository, BRANCH, &w.head)
        .await
        .unwrap();
    assert_eq!(w.written(claim, Content::None), 1);
    w.app
        .force_ref(claim, &repository, BRANCH, &w.head)
        .await
        .unwrap();
    assert_eq!(w.written(claim, Content::None), 1);
    let operator = Actor::user("sapientpants", 305_936);
    w.fake.set_role(SCRATCH, &operator, "admin");
    let issue = w.fake.open_issue(SCRATCH, Some(&operator), "Do it", "");
    w.app
        .add_labels(claim, &repository, issue, &["state:in-progress"])
        .await
        .unwrap();
    assert_eq!(w.written(claim, Content::None), 1);
    w.app
        .remove_label(transition, &repository, issue, "state:in-progress")
        .await
        .unwrap();
    assert_eq!(w.written(transition, Content::None), 1);

    // The comments: a create and an edit each create content (GH-16, P-10),
    // and the edit writes the comment whole, so that a newer edit
    // supersedes it while it waits (GH-13).
    let id = w
        .app
        .create_status_comment(claim, &repository, issue, &Text::new("status"))
        .await
        .unwrap();
    assert_eq!(w.written(claim, Content::Creates), 1);
    w.app
        .update_status_comment(transition, &repository, issue, id, &Text::new("again"))
        .await
        .unwrap();
    assert_eq!(
        w.writes(transition, Content::Creates, Some(Object::Comment)),
        1
    );
    w.app
        .comment(transition, &repository, issue, &Text::new("a comment"))
        .await
        .unwrap();
    assert_eq!(w.written(transition, Content::Creates), 1);

    // The pull request: its create and the edit of its body create content.
    let pull = w
        .app
        .create_pull_request(
            transition,
            &repository,
            BRANCH,
            "main",
            &Text::new("Do it"),
            &Text::new("Closes #1"),
        )
        .await
        .unwrap();
    assert_eq!(w.written(transition, Content::Creates), 1);
    w.app
        .update_pull_request_body(transition, &repository, pull.number, &Text::new("Again"))
        .await
        .unwrap();
    assert_eq!(w.written(transition, Content::Creates), 1);

    // The check runs: a create, then an update of the same run, which writes
    // it whole (GH-13).
    for object in [None, Some(Object::CheckRun)] {
        w.app
            .report_check(
                check,
                &repository,
                &CheckReport {
                    check: FactoryCheck::Verify,
                    head: &w.head,
                    external_id: "run-7",
                    conclusion: Some("success"),
                    title: &Text::new("Passed"),
                    summary: &Text::new("All of it"),
                },
            )
            .await
            .unwrap();
        assert_eq!(w.writes(check, Content::None, object), 1);
    }

    // `ready`, a cancel and `done`.
    assert!(
        w.app
            .mark_ready(transition, &repository, pull.number)
            .await
            .unwrap()
    );
    assert_eq!(w.written(transition, Content::None), 1);
    assert!(
        w.app
            .request_review(transition, &repository, pull.number, "sapientpants")
            .await
            .unwrap()
    );
    assert_eq!(w.written(transition, Content::None), 1);
    w.app
        .close_pull_request(transition, &repository, pull.number)
        .await
        .unwrap();
    assert_eq!(w.written(transition, Content::None), 1);
    assert!(
        w.app
            .close_issue(transition, &repository, issue)
            .await
            .unwrap()
    );
    assert_eq!(w.written(transition, Content::None), 1);
    assert!(
        w.app
            .delete_branch(transition, &repository, BRANCH)
            .await
            .unwrap()
    );
    assert_eq!(w.written(transition, Content::None), 1);
}

/// A write that belongs to no run says so, and the mint of a token is one.
#[tokio::test]
async fn the_mint_of_a_token_belongs_to_no_run_and_goes_first() {
    let w = World::new();
    w.app.token(&scratch()).await.unwrap();
    let mutations = w.mutations();
    assert_eq!(mutations.len(), 1, "{mutations:?}");
    assert_eq!(
        mutations[0].class,
        Some(Scope::none(Priority::ClaimMerge).class(Content::None))
    );
    assert!(!mutations[0].content);
}

/// GH-15's order of the priorities: the claim and the merge, then the state
/// transitions, then the check runs.
#[test]
fn the_priorities_stand_in_the_order_of_gh_15() {
    assert!(Priority::ClaimMerge < Priority::Transition);
    assert!(Priority::Transition < Priority::CheckRun);
}
