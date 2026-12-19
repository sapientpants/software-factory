//! The claim's reads against `fake-github`, which returns each list in pages
//! as probe P-8 saw GitHub return it, and what the claim decides from them:
//! the cases of the row "Issue" of 19.4 that turn on a page.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;
use std::time::Duration;

use factory_core::config::RequiredCheck;
use factory_core::enforcement::{Detection, Mode, Ruleset, Unmet};
use factory_core::labels;
use factory_core::literal_scan::Scan;
use factory_core::readiness::{
    Account, AccountKind, Authority, Place, Refusal, Risk, Tier, accounts, approval, classes,
};
use factory_core::snapshot::{Snapshot, snapshot};
use factory_github::app::{App, Repository};
use factory_github::gateway::{Backoff, Error, Gateway};
use factory_github::issue::IssueRead;
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_github::reads::{BranchRule, work_branch};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{
    Actor, Change, Credential, FakeGitHub, Recorded, Refusal as Answer,
};
use factory_testkit::timer::FakeTimer;
use http::StatusCode;
use serde_json::json;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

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
    /// An issue of the operator's, without a label.
    fn issue(&self) -> u64 {
        self.fake
            .open_issue(SCRATCH, Some(&self.operator), "Title 0", "Body 0.")
    }

    /// A second passes, for the fake and for the adapter.
    fn tick(&self) {
        self.fake.advance(Duration::from_secs(1));
        self.timer.advance(Duration::from_secs(1));
    }

    /// Makes `change` as `actor`, a second after the last.
    fn change(&self, number: u64, actor: &Actor, change: Change<'_>) {
        self.tick();
        self.fake.change_issue(SCRATCH, number, Some(actor), change);
    }

    /// Adds and removes a label, `pairs` times, which makes two events each.
    fn label_events(&self, number: u64, pairs: usize) {
        for _ in 0..pairs {
            self.change(number, &self.operator, Change::Label("bug"));
            self.change(number, &self.operator, Change::Unlabel("bug"));
        }
    }

    fn approve(&self, number: u64) {
        self.change(number, &self.operator, Change::Label("state:ready"));
    }

    /// The issue and the permissions that the rules ask for.
    async fn read(&self, number: u64) -> (IssueRead, Authority) {
        let read = self.app.read_issue(&scratch(), number).await.unwrap();
        let mut authority = Authority::default();
        self.app
            .read_authority(&scratch(), accounts(&read.issue), &mut authority)
            .await
            .unwrap();
        (read, authority)
    }

    async fn refusals(&self, number: u64) -> Vec<Refusal> {
        let (read, authority) = self.read(number).await;
        let bot = self.app.bot_id(&scratch()).await.unwrap();
        approval(&read.issue, &authority, bot)
            .err()
            .unwrap_or_default()
    }

    async fn snapshot(&self, number: u64) -> Snapshot {
        let (mut read, mut authority) = self.read(number).await;
        self.app
            .read_comments(&mut read, &mut authority)
            .await
            .unwrap();
        let admitted = read.comments.admitted(&authority);
        snapshot(&read.comments.texts(&read.issue, &admitted)).unwrap()
    }

    /// The requests whose path holds `part`.
    fn sent(&self, part: &str) -> Vec<Recorded> {
        let mut requests = self.fake.requests();
        requests.retain(|request| request.path.contains(part));
        requests
    }
}

fn octocat() -> Option<Account> {
    Some(Account {
        kind: AccountKind::User,
        login: "octocat".to_owned(),
        id: Some(583_231),
    })
}

// The repository.

#[tokio::test]
async fn every_label_of_a_repository_is_read_also_past_the_first_page() {
    let world = world();
    for at in 0..100 {
        world.fake.add_label(SCRATCH, &format!("label {at}"));
    }
    for name in labels::LABELS {
        let spelled = if name == "state:ready" {
            "State:Ready"
        } else {
            name
        };
        world.fake.add_label(SCRATCH, spelled);
    }
    let names = world.app.labels(&scratch()).await.unwrap();
    assert_eq!(names.len(), 125);
    assert_eq!(
        labels::missing(&names),
        [labels::Missing {
            name: "state:ready",
            spelled: Some("State:Ready".to_owned())
        }]
    );
    assert_eq!(world.sent("/labels").len(), 2);
}

#[tokio::test]
async fn a_list_of_one_full_page_is_one_request() {
    let world = world();
    for at in 0..100 {
        world.fake.add_label(SCRATCH, &format!("label {at}"));
    }
    assert_eq!(world.app.labels(&scratch()).await.unwrap().len(), 100);
    assert_eq!(world.sent("/labels").len(), 1);
}

/// GH-19: every open issue, of every page, with its labels, the time it
/// was opened and the time it last changed, and the `Date` of the answer;
/// a closed issue is not listed.
#[tokio::test]
async fn every_open_issue_is_listed_to_the_last_page_with_the_date_of_the_answer() {
    let world = world();
    let mut open = Vec::new();
    for at in 0..101 {
        let number = world.issue();
        if at == 3 {
            world.change(number, &world.operator, Change::Label("priority:p1"));
        }
        open.push(number);
    }
    let closed = world.issue();
    world.change(closed, &world.operator, Change::CloseAs("completed"));

    let listing = world.app.open_issues(&scratch()).await.unwrap();

    let mut numbers: Vec<u64> = listing.issues.iter().map(|issue| issue.number).collect();
    numbers.sort_unstable();
    assert_eq!(numbers, open);
    assert!(listing.issues.iter().all(|issue| issue.open));
    let fourth = listing
        .issues
        .iter()
        .find(|issue| issue.number == open[3])
        .unwrap();
    assert_eq!(fourth.labels, ["priority:p1"]);
    assert!(fourth.updated_at > fourth.created_at, "{fourth:?}");
    assert_eq!(listing.date, Some(world.fake.now()));
    let sent = world.sent("/issues");
    assert_eq!(sent.len(), 2);
    assert!(sent[0].path.contains("state=open"), "{sent:?}");
}

/// GH-18: the poll asks for every state, by the latest change, since the
/// time it is given, to the whole second; it lists a closed issue, and
/// leaves out one that has not changed since.
#[tokio::test]
async fn the_issues_that_changed_since_a_time_are_listed_with_the_parameters_of_gh_18() {
    let world = world();
    let quiet = world.issue();
    world.tick();
    let since = world.fake.now() + Duration::from_millis(400);
    let labelled = world.issue();
    world.change(labelled, &world.operator, Change::Label("state:ready"));
    let closed = world.issue();
    world.change(closed, &world.operator, Change::Close);

    let listing = world
        .app
        .issues_changed_since(&scratch(), since)
        .await
        .unwrap();

    let listed: Vec<(u64, bool)> = listing
        .issues
        .iter()
        .map(|issue| (issue.number, issue.open))
        .collect();
    assert_eq!(listed, [(closed, false), (labelled, true)]);
    assert!(!listed.iter().any(|(number, _)| *number == quiet));
    assert_eq!(listing.date, Some(world.fake.now()));
    let sent = world.sent("/issues");
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0].path.contains(&format!(
            "issues?state=all&sort=updated&since={}&",
            factory_testkit::fake_github::iso(since)
        )),
        "{sent:?}"
    );
}

/// The forms of a time: GitHub's, which `iso` writes and `timestamp` reads
/// back, and the HTTP date of `Date`, which `http_date` reads; a text of
/// neither form is no time.
#[test]
fn a_time_is_written_and_read_in_the_forms_that_github_gives() {
    use factory_github::app::{http_date, iso, timestamp};
    let time = timestamp("2026-12-12T15:22:04Z").unwrap();
    assert_eq!(
        iso(time + Duration::from_millis(999)),
        "2026-12-12T15:22:04Z"
    );
    assert_eq!(http_date("Sat, 12 Dec 2026 15:22:04 GMT"), Some(time));
    assert_eq!(
        http_date("Thu, 29 Feb 2024 00:00:00 GMT")
            .map(iso)
            .as_deref(),
        Some("2024-02-29T00:00:00Z")
    );
    // Each side of the turns of `civil_from_days`: a month, a year, a leap
    // day, a century and an era.
    for text in [
        "1970-01-01T00:00:00Z",
        "1999-12-31T23:59:59Z",
        "2000-01-01T00:00:00Z",
        "2000-02-29T12:00:00Z",
        "2000-03-01T00:00:00Z",
        "2026-01-31T08:00:00Z",
        "2026-02-01T00:00:00Z",
        "2026-10-31T00:00:00Z",
        "2026-11-01T00:00:00Z",
        "2100-02-28T00:00:00Z",
        "2100-03-01T00:00:00Z",
        "2399-12-31T23:59:59Z",
        "2400-02-29T00:00:00Z",
    ] {
        assert_eq!(iso(timestamp(text).unwrap()), text);
    }
    for text in [
        "Sat, 12 Dec 2026 15:22:04 UTC",
        "Sat, 12 Dek 2026 15:22:04 GMT",
        "Sat, 1 Dec 2026 15:22:04 GMT",
        "Sat 12 Dec 2026 15:22:04 GMT",
        "Sat, 12 Dec 2026 15:22:04 GMT extra",
        "2026-12-12T15:22:04Z",
    ] {
        assert_eq!(http_date(text), None, "{text}");
    }
}

#[tokio::test]
async fn every_rule_on_the_work_branch_is_read_of_whatever_type_and_on_whatever_page() {
    let world = world();
    let branch = work_branch(7);
    assert_eq!(branch, "factory/issue-7");
    let entry = |kind: &str, id: u64| {
        json!({
            "type": kind,
            "ruleset_source_type": "Repository",
            "ruleset_source": SCRATCH,
            "ruleset_id": id,
        })
    };
    let rule = |kind: &str, id: u64| BranchRule {
        kind: kind.to_owned(),
        ruleset_id: Some(id),
        ruleset_source_type: Some("Repository".to_owned()),
        ruleset_source: Some(SCRATCH.to_owned()),
        parameters: serde_json::Value::Null,
    };
    assert_eq!(
        world.app.branch_rules(&scratch(), &branch).await.unwrap(),
        []
    );
    for id in 0..100 {
        world.fake.add_rule(SCRATCH, &branch, entry("creation", id));
    }
    let mut with_parameters = entry("a_rule_of_tomorrow", 100);
    with_parameters["parameters"] = json!({ "a": [1] });
    world.fake.add_rule(SCRATCH, &branch, with_parameters);
    world
        .fake
        .add_rule(SCRATCH, &branch, json!({ "type": "bare" }));
    world
        .fake
        .add_rule(SCRATCH, "factory/issue-70", entry("update", 1));

    let rules = world.app.branch_rules(&scratch(), &branch).await.unwrap();
    assert_eq!(rules.len(), 102);
    assert_eq!(rules[0], rule("creation", 0));
    assert_eq!(
        rules[100],
        BranchRule {
            parameters: json!({ "a": [1] }),
            ..rule("a_rule_of_tomorrow", 100)
        }
    );
    assert_eq!(
        rules[101],
        BranchRule {
            kind: "bare".to_owned(),
            ruleset_id: None,
            ruleset_source_type: None,
            ruleset_source: None,
            parameters: serde_json::Value::Null,
        }
    );
    let paths: Vec<String> = world
        .sent("/rules/")
        .into_iter()
        .map(|request| request.path)
        .collect();
    let page = |page| format!("/repos/{SCRATCH}/rules/branches/{branch}?per_page=100&page={page}");
    assert_eq!(paths, [page(1), page(1), page(2)]);
}

/// The rules of the ruleset of 20.3 for the default branch, with `ci` as
/// its one CI check, from the App 15368.
fn recommended(ruleset: u64) -> Vec<serde_json::Value> {
    let entry = |kind: &str, parameters: serde_json::Value| {
        json!({
            "type": kind,
            "ruleset_source_type": "Repository",
            "ruleset_source": SCRATCH,
            "ruleset_id": ruleset,
            "parameters": parameters,
        })
    };
    vec![
        entry(
            "pull_request",
            json!({
                "required_approving_review_count": 1,
                "dismiss_stale_reviews_on_push": true,
                "require_code_owner_review": true,
                "require_last_push_approval": true,
                "required_review_thread_resolution": false,
            }),
        ),
        entry(
            "required_status_checks",
            json!({
                "strict_required_status_checks_policy": false,
                "do_not_enforce_on_create": false,
                "required_status_checks": [
                    { "context": "factory/integrity", "integration_id": APP },
                    { "context": "factory/verify", "integration_id": APP },
                    { "context": "factory/review", "integration_id": APP },
                    { "context": "ci", "integration_id": 15_368 },
                ],
            }),
        ),
        json!({ "type": "non_fast_forward", "ruleset_id": ruleset }),
        json!({ "type": "deletion", "ruleset_id": ruleset }),
    ]
}

fn ci() -> Vec<RequiredCheck> {
    vec![RequiredCheck {
        name: "ci".to_owned(),
        app_id: 15_368,
    }]
}

#[tokio::test]
async fn the_mode_is_read_from_the_rules_of_the_default_branch() {
    let world = world();
    world.fake.set_default_branch(SCRATCH, "trunk");
    for entry in recommended(28_133_233) {
        world.fake.add_rule(SCRATCH, "trunk", entry);
    }
    let detection = world.app.enforcement(&scratch(), &ci()).await.unwrap();
    assert_eq!(detection.mode, Mode::EnforcedUnverified);
    assert_eq!(
        world.sent("/rules/")[0].path,
        format!("/repos/{SCRATCH}/rules/branches/trunk?per_page=100&page=1")
    );
}

/// DEP-4: each detection reads the `updated_at` of each contributing
/// ruleset, and no other, with `current_user_can_bypass` as it was read.
#[tokio::test]
async fn each_contributing_ruleset_is_read_with_its_updated_at() {
    let world = world();
    for entry in recommended(28_133_233) {
        world.fake.add_rule(SCRATCH, "main", entry);
    }
    // A ruleset whose rule 20.3 does not name contributes nothing.
    world.fake.add_rule(
        SCRATCH,
        "main",
        json!({ "type": "required_signatures", "ruleset_id": 3 }),
    );
    let detection = world.app.enforcement(&scratch(), &ci()).await.unwrap();
    assert_eq!(detection.contributing, [28_133_233]);
    assert_eq!(
        detection.rulesets,
        [Ruleset {
            id: 28_133_233,
            updated_at: "2026-11-19T10:00:00Z".to_owned(),
            current_user_can_bypass: Some("never".to_owned()),
        }]
    );
    let read: Vec<String> = world
        .sent("/rulesets/")
        .into_iter()
        .map(|request| request.path)
        .collect();
    assert_eq!(read, [format!("/repos/{SCRATCH}/rulesets/28133233")]);

    world.fake.advance(std::time::Duration::from_secs(60));
    world.fake.change_ruleset(SCRATCH, 28_133_233);
    let detection = world.app.enforcement(&scratch(), &ci()).await.unwrap();
    assert_ne!(detection.rulesets[0].updated_at, "2026-11-19T10:00:00Z");
}

#[tokio::test]
async fn a_failed_read_of_a_contributing_ruleset_is_an_error() {
    let world = world();
    for entry in recommended(28_133_233) {
        world.fake.add_rule(SCRATCH, "main", entry);
    }
    world.fake.refuse_once(
        "GET",
        &format!("/repos/{SCRATCH}/rulesets/28133233"),
        &Answer::new(404, &[], "Not Found"),
    );
    let error = world.app.enforcement(&scratch(), &ci()).await.unwrap_err();
    assert!(error.to_string().contains("404"), "{error}");
}

#[tokio::test]
async fn the_rules_of_another_branch_or_from_another_app_are_factory_enforced() {
    let world = world();
    for entry in recommended(1) {
        world.fake.add_rule(SCRATCH, "develop", entry);
    }
    let detection = world.app.enforcement(&scratch(), &ci()).await.unwrap();
    assert_eq!(detection.mode, Mode::FactoryEnforced);
    assert_eq!(detection.unmet.len(), 4);
    for entry in recommended(1) {
        world.fake.add_rule(SCRATCH, "main", entry);
    }
    let other = [RequiredCheck {
        name: "ci".to_owned(),
        app_id: 1,
    }];
    let detection = world.app.enforcement(&scratch(), &other).await.unwrap();
    assert_eq!(detection.unmet, [Unmet::StatusChecks]);
}

#[tokio::test]
async fn a_403_of_the_rules_read_is_factory_enforced() {
    let world = world();
    world.fake.without_rulesets(SCRATCH);
    let detection = world.app.enforcement(&scratch(), &ci()).await.unwrap();
    assert_eq!(detection, Detection::refused());
}

#[tokio::test]
async fn another_failure_of_the_rules_read_is_an_error() {
    let world = world();
    world.fake.refuse_once(
        "GET",
        &format!("/repos/{SCRATCH}/rules/branches/main"),
        &Answer::new(404, &[], "Not Found"),
    );
    let error = world.app.enforcement(&scratch(), &ci()).await.unwrap_err();
    assert!(error.to_string().contains("404"), "{error}");
}

#[tokio::test]
async fn the_bot_account_has_an_id_of_its_own() {
    let world = world();
    let id = world.app.bot_id(&scratch()).await.unwrap();
    assert_eq!(id, world.fake.bot(APP).unwrap().id());
    assert_ne!(id, APP);
    assert_eq!(
        world.sent("/users/")[0].path,
        "/users/sf-scratch-app%5Bbot%5D"
    );
}

// The issue.

#[tokio::test]
async fn an_ordinary_issue_is_one_query_with_a_token_and_nothing_is_written() {
    let world = world();
    let number = world.issue();
    world.change(number, &world.operator, Change::Body("Body 1."));
    world.change(number, &world.operator, Change::Title("Title 1"));
    world.change(number, &world.operator, Change::Label("risk:high"));
    world.change(number, &world.operator, Change::Label("tier:0"));
    world.change(number, &world.operator, Change::Comment("A comment."));
    world.approve(number);

    let (read, authority) = world.read(number).await;
    assert!(read.issue.open && !read.issue.more_edits);
    assert_eq!(read.issue.title, "Title 1");
    assert_eq!(read.issue.body, "Body 1.");
    assert_eq!(
        read.issue.labels,
        ["risk:high", "tier:0", "state:ready"].map(str::to_owned)
    );
    assert_eq!(read.issue.edits.len(), 2);
    assert_eq!(
        read.issue.last_edited_at.as_ref(),
        Some(&read.issue.edits[0].at)
    );
    assert!(read.issue.edits[0].at > read.issue.edits[1].at);
    assert_eq!(read.issue.events.len(), 4);
    assert_eq!(read.comments.total_count, 1);
    assert!(read.comments.oldest_read);

    let approved = approval(&read.issue, &authority, 0).unwrap();
    assert_eq!(approved.approver.login, "sapientpants");
    let classes = classes(&read.issue, &authority, 0);
    assert_eq!((classes.tier, classes.risk), (Tier::Zero, Risk::High));

    let queries = world.sent("/graphql");
    assert_eq!(queries.len(), 1);
    assert_eq!(queries[0].credential, Credential::Token);
    assert_eq!(world.sent("/permission").len(), 1);
    // The mint of the token and the query are the only requests that are no
    // `GET`.
    let posts = world.fake.requests();
    let posts = posts.iter().filter(|request| request.method != "GET");
    assert_eq!(posts.count(), 2);
}

#[tokio::test]
async fn a_closed_issue_is_read_as_closed() {
    let world = world();
    let number = world.issue();
    world.approve(number);
    world.change(number, &world.operator, Change::Close);
    assert_eq!(world.refusals(number).await, [Refusal::Closed]);
}

#[tokio::test]
async fn an_issue_that_is_not_there_is_a_failed_query() {
    let world = world();
    let error = world.app.read_issue(&scratch(), 9).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "the GraphQL query failed: Could not resolve to an Issue with the number of 9."
    );
}

#[tokio::test]
async fn an_issue_with_more_labels_than_a_page_is_not_read() {
    let world = world();
    let number = world.issue();
    for at in 0..100 {
        let label = format!("label {at}");
        world.change(number, &world.operator, Change::Label(&label));
    }
    let read = world.app.read_issue(&scratch(), number).await.unwrap();
    assert_eq!(read.issue.labels.len(), 100);
    world.change(number, &world.operator, Change::Label("one more"));
    let error = world.app.read_issue(&scratch(), number).await.unwrap_err();
    assert!(matches!(error, Error::Invalid(_)), "{error:?}");
}

#[tokio::test]
async fn the_only_rename_by_another_account_on_the_oldest_of_three_pages_is_found() {
    let world = world();
    let number = world.issue();
    world.change(number, &world.stranger, Change::Title("Theirs"));
    world.label_events(number, 100);
    world.approve(number);
    let (read, _) = world.read(number).await;
    assert_eq!(read.issue.events.len(), 202);
    assert!(
        read.issue
            .events
            .windows(2)
            .all(|two| two[0].at < two[1].at)
    );
    assert_eq!(world.sent("/graphql").len(), 3);
    let at = read.issue.events[0].at.clone();
    assert_eq!(
        world.refusals(number).await,
        [Refusal::NotAdmitted {
            account: octocat(),
            place: Place::Rename(at)
        }]
    );
}

#[tokio::test]
async fn the_approval_on_an_older_page_is_found() {
    let world = world();
    let number = world.issue();
    world.approve(number);
    world.label_events(number, 51);
    let (read, authority) = world.read(number).await;
    let approved = approval(&read.issue, &authority, 0).unwrap();
    assert_eq!(approved.at, &read.issue.events[0].at);
}

#[tokio::test]
async fn the_last_rename_on_an_older_page_fails_rule_6() {
    let world = world();
    let number = world.issue();
    world.approve(number);
    world.change(number, &world.operator, Change::Title("Title 1"));
    world.label_events(number, 51);
    let (read, _) = world.read(number).await;
    assert_eq!(
        world.refusals(number).await,
        [Refusal::TitleEdited {
            edited: read.issue.events[1].at.clone(),
            approved: read.issue.events[0].at.clone(),
        }]
    );
}

#[tokio::test]
async fn an_edit_history_of_100_entries_refuses_the_issue_and_one_of_99_does_not() {
    let world = world();
    let number = world.issue();
    // With the entry for the text as created, 98 edits make 99 entries.
    for at in 1..=98 {
        let body = format!("Body {at}.");
        world.change(number, &world.operator, Change::Body(&body));
    }
    world.approve(number);
    assert_eq!(world.refusals(number).await, []);

    let number = world.issue();
    world.change(number, &world.stranger, Change::Body("Theirs."));
    for at in 1..=99 {
        let body = format!("Body {at}.");
        world.change(number, &world.operator, Change::Body(&body));
    }
    world.approve(number);
    // The stranger's edit is in no response.
    assert_eq!(world.refusals(number).await, [Refusal::EditHistoryNotWhole]);
}

#[tokio::test]
async fn an_author_an_editor_and_an_actor_that_the_response_does_not_name_are_refused() {
    let world = world();
    let number = world.fake.open_issue(SCRATCH, None, "Title", "Body");
    for change in [Change::Body("Body 1."), Change::Title("Title 1")] {
        world.tick();
        world.fake.change_issue(SCRATCH, number, None, change);
    }
    world.approve(number);
    let (read, _) = world.read(number).await;
    let refused = |place| Refusal::NotAdmitted {
        account: None,
        place,
    };
    assert_eq!(
        world.refusals(number).await,
        [
            refused(Place::Author),
            refused(Place::BodyEdit(read.issue.edits[0].at.clone())),
            refused(Place::BodyEdit(read.issue.edits[1].at.clone())),
            refused(Place::Rename(read.issue.events[0].at.clone())),
        ]
    );
}

#[tokio::test]
async fn an_issue_that_the_app_filed_is_admitted_and_no_permission_of_a_bot_is_asked_for() {
    let world = world();
    let bot = world.fake.bot(APP).unwrap();
    let number = world
        .fake
        .open_issue(SCRATCH, Some(&bot), "Title 0", "Body 0.");
    world.change(number, &bot, Change::Body("Body 1."));
    world.change(number, &bot, Change::Title("Title 1"));
    world.approve(number);
    // A User who has the login that GraphQL gives the bot.
    world
        .fake
        .set_role(SCRATCH, &Actor::user("sf-scratch-app", 9), "admin");
    assert_eq!(world.refusals(number).await, []);
    let asked = world.sent("/permission");
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked[0].path,
        format!("/repos/{SCRATCH}/collaborators/sapientpants/permission")
    );
}

// The permissions.

#[tokio::test]
async fn write_maintain_and_admin_make_an_authorised_actor_and_no_other_role() {
    let world = world();
    for (role, authorised) in [
        ("admin", true),
        ("maintain", true),
        ("write", true),
        ("triage", false),
        ("read", false),
        ("none", false),
    ] {
        world.fake.set_role(SCRATCH, &world.stranger, role);
        let mut authority = Authority::default();
        let account = octocat();
        world
            .app
            .read_authority(&scratch(), &account, &mut authority)
            .await
            .unwrap();
        assert!(authority.holds(583_231));
        assert_eq!(authority.authorises(account.as_ref()), authorised, "{role}");
    }
}

#[tokio::test]
async fn a_login_that_is_another_accounts_by_now_gives_no_authority() {
    let world = world();
    let successor = Actor::user("octocat", 9);
    world.fake.set_role(SCRATCH, &successor, "admin");
    let mut authority = Authority::default();
    let account = octocat();
    world
        .app
        .read_authority(&scratch(), &account, &mut authority)
        .await
        .unwrap();
    assert!(!authority.authorises(account.as_ref()));
}

#[tokio::test]
async fn an_account_that_the_endpoint_does_not_find_is_no_authorised_actor() {
    let world = world();
    let account = octocat();
    let mut authority = Authority::default();
    world
        .app
        .read_authority(&scratch(), &account, &mut authority)
        .await
        .unwrap();
    assert!(authority.holds(583_231) && !authority.authorises(account.as_ref()));
}

#[tokio::test]
async fn a_permission_that_cannot_be_read_is_a_failure_of_the_request() {
    let world = world();
    world.app.token(&scratch()).await.unwrap();
    world
        .fake
        .refuse_next(1, &Answer::new(403, &[], "Resource not accessible"));
    let mut authority = Authority::default();
    let error = world
        .app
        .read_authority(&scratch(), &octocat(), &mut authority)
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            Error::Status {
                status: StatusCode::FORBIDDEN,
                ..
            }
        ),
        "{error:?}"
    );
    assert!(!authority.holds(583_231));
}

// What is not read: an answer that GitHub did not give in any probe.

/// What the adapter makes of `issue` as the answer to the first read.
async fn read_of(issue: serde_json::Value) -> Result<IssueRead, Error> {
    let server = MockServer::start().await;
    let answers = [
        (
            "/repos/sapientpants/sf-scratch/installation",
            json!({ "id": 1, "permissions": {} }),
        ),
        (
            "/app/installations/1/access_tokens",
            json!({ "token": "t", "expires_at": "2099-01-01T00:00:00Z" }),
        ),
        (
            "/graphql",
            json!({ "data": { "repository": { "issue": issue } } }),
        ),
    ];
    for (at, answer) in answers {
        Mock::given(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(answer))
            .mount(&server)
            .await;
    }
    let timer = Arc::new(FakeTimer::new(0.5));
    let gateway = Gateway::new(&server.uri(), timer, Backoff::DEFAULT).unwrap();
    let key = AppKey::from_pem(MadeUpKey::generate().private_pem.as_bytes()).unwrap();
    App::new(APP, key, Arc::new(gateway), Scan::default())
        .read_issue(&scratch(), 1)
        .await
}

/// GH-18: a list whose first answer gives a `Date` that does not read as
/// an HTTP date has none, and its issues are read all the same. (A server
/// of `wiremock` gives a `Date` of its own where a test sets none.)
#[tokio::test]
async fn a_list_whose_date_does_not_read_has_none() {
    for date in ["yesterday", "2026-12-12T15:22:04Z"] {
        let server = MockServer::start().await;
        let issue = json!({
            "number": 7, "state": "open", "labels": [],
            "created_at": "2026-12-12T15:22:04Z", "updated_at": "2026-12-12T15:22:04Z",
        });
        let list = ResponseTemplate::new(200)
            .set_body_json(json!([issue]))
            .insert_header("date", date);
        let answers = [
            (
                "/repos/sapientpants/sf-scratch/installation",
                json!({ "id": 1, "permissions": {} }),
            ),
            (
                "/app/installations/1/access_tokens",
                json!({ "token": "t", "expires_at": "2099-01-01T00:00:00Z" }),
            ),
        ];
        for (at, answer) in answers {
            Mock::given(path(at))
                .respond_with(ResponseTemplate::new(200).set_body_json(answer))
                .mount(&server)
                .await;
        }
        Mock::given(path("/repos/sapientpants/sf-scratch/issues"))
            .respond_with(list)
            .mount(&server)
            .await;
        let timer = Arc::new(FakeTimer::new(0.5));
        let gateway = Gateway::new(&server.uri(), timer, Backoff::DEFAULT).unwrap();
        let key = AppKey::from_pem(MadeUpKey::generate().private_pem.as_bytes()).unwrap();
        let listing = App::new(APP, key, Arc::new(gateway), Scan::default())
            .open_issues(&scratch())
            .await
            .unwrap();
        assert_eq!(listing.date, None, "{date:?}");
        assert_eq!(listing.issues.len(), 1);
    }
}

#[tokio::test]
async fn an_answer_that_lacks_what_a_rule_asks_about_is_not_read() {
    let forward = json!({ "pageInfo": { "hasNextPage": false }, "nodes": [] });
    let backward = json!({
        "pageInfo": { "hasPreviousPage": false, "startCursor": null },
        "totalCount": 0, "nodes": [],
    });
    let whole = json!({
        "state": "OPEN", "createdAt": "2026-11-20T20:10:00Z", "title": "", "body": "", "lastEditedAt": null,
        "author": { "__typename": "Organization", "login": "o" },
        "labels": forward, "userContentEdits": forward,
        "timelineItems": backward, "comments": backward,
    });
    let read = read_of(whole.clone()).await.unwrap();
    assert_eq!(read.issue.author.unwrap().kind, AccountKind::Other);

    let mut no_edit_time = whole.clone();
    no_edit_time.as_object_mut().unwrap().remove("lastEditedAt");
    let mut no_count = whole.clone();
    no_count["comments"]
        .as_object_mut()
        .unwrap()
        .remove("totalCount");
    let mut null_event = whole.clone();
    null_event["timelineItems"]["nodes"] = json!([null]);
    let mut no_cursor = whole.clone();
    no_cursor["timelineItems"]["pageInfo"]["hasPreviousPage"] = json!(true);
    let mut no_history = whole;
    no_history["userContentEdits"] = json!(null);
    for answer in [no_edit_time, no_count, null_event, no_cursor, no_history] {
        let error = read_of(answer.clone()).await.unwrap_err();
        assert!(matches!(error, Error::Invalid(_)), "{answer}: {error:?}");
    }
}

#[tokio::test]
async fn an_edit_history_with_a_further_page_is_read_as_one() {
    let forward = |more| json!({ "pageInfo": { "hasNextPage": more }, "nodes": [] });
    let backward = json!({
        "pageInfo": { "hasPreviousPage": false, "startCursor": null },
        "totalCount": 0, "nodes": [],
    });
    let read = read_of(json!({
        "state": "OPEN", "createdAt": "2026-11-20T20:10:00Z", "title": "", "body": "",
        "lastEditedAt": null, "author": null,
        "labels": forward(false), "userContentEdits": forward(true),
        "timelineItems": backward, "comments": backward,
    }))
    .await
    .unwrap();
    assert!(read.issue.more_edits);
}

// The comments.

#[tokio::test]
async fn the_comments_are_read_to_the_oldest_and_none_is_left_out() {
    let world = world();
    let number = world.issue();
    world.change(number, &world.stranger, Change::Comment("Theirs."));
    world.change(number, &world.operator, Change::MinimisedComment("Hidden."));
    for at in 1..=150 {
        let body = format!("Comment {at}.");
        world.change(number, &world.operator, Change::Comment(&body));
    }
    let snapshot = world.snapshot(number).await;
    assert_eq!(snapshot.left_out, 0);
    assert_eq!(snapshot.comments.len(), 150);
    assert!(
        snapshot
            .comments
            .windows(2)
            .all(|two| two[0].created_at < two[1].created_at)
    );
    assert_eq!(world.sent("/graphql").len(), 2);
    // The operator, whom rule 7 asked for already, and the stranger.
    assert_eq!(world.sent("/permission").len(), 2);
}

#[tokio::test]
async fn the_author_of_a_minimised_comment_alone_is_not_asked_for() {
    let world = world();
    let number = world.issue();
    world.change(number, &world.stranger, Change::MinimisedComment("Hidden."));
    assert_eq!(world.snapshot(number).await.comments, []);
    assert_eq!(world.sent("/permission").len(), 1);
}

#[tokio::test]
async fn a_comment_on_an_older_page_that_does_not_fit_ends_the_read() {
    let world = world();
    let number = world.issue();
    // More than a page before the one that does not fit, which stands on
    // the second page back.
    for _ in 0..101 {
        world.change(number, &world.operator, Change::Comment("Old."));
    }
    let large = "x".repeat(8 * 1024);
    for _ in 0..9 {
        world.change(number, &world.operator, Change::Comment(&large));
    }
    for _ in 0..99 {
        world.change(number, &world.operator, Change::Comment("New."));
    }
    let snapshot = world.snapshot(number).await;
    // The 99 short ones and seven large ones fit; the eighth, with the
    // title, the body and the short ones, is over the 64 KiB.
    assert_eq!(snapshot.comments.len(), 106);
    assert_eq!(snapshot.left_out, 209 - 106);
    assert_eq!(world.sent("/graphql").len(), 2);
}

#[tokio::test]
async fn the_comments_before_ten_pages_are_not_read_and_are_counted() {
    let world = world();
    let number = world.issue();
    world.change(number, &world.stranger, Change::Comment("Theirs."));
    for _ in 0..1_002 {
        world.change(number, &world.operator, Change::Comment("x"));
    }
    let snapshot = world.snapshot(number).await;
    assert_eq!(snapshot.comments.len(), 1_000);
    assert_eq!(snapshot.left_out, 3);
    assert_eq!(world.sent("/graphql").len(), 10);
    // The stranger's comment lies before the ten pages.
    assert_eq!(world.sent("/permission").len(), 1);
}
