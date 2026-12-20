//! `fake-github` against what it says it answers to the claim's reads
//! (19.4): the lists of the REST API, the permission endpoint, the queries
//! of an issue, and the reads of a default-branch commit, each as probes
//! P-8, P-25, P-45 and P-47 recorded GitHub.
//! The queries here are not the adapter's, so that a wrong fake fails here.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use factory_core::literal_scan::Scan;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Auth, Backoff, Cache, Cached, Gateway, Request, Response};
use factory_github::key::AppKey;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, Change, Closer, Entry, FakeGitHub, iso};
use factory_testkit::timer::FakeTimer;
use http::StatusCode;
use serde_json::{Value, json};

const SCRATCH: &str = "sapientpants/sf-scratch";
const OTHER: &str = "sapientpants/other";
const THREE: &str = "itemTypes: [RENAMED_TITLE_EVENT, LABELED_EVENT, UNLABELED_EVENT]";

struct World {
    fake: FakeGitHub,
    gateway: Arc<Gateway>,
    /// A token of the scratch repository alone.
    token: Auth,
    operator: Actor,
}

async fn world() -> World {
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    fake.add_app(1, "app-a", &key, &[]);
    fake.install(1, &[SCRATCH, OTHER], &[]);
    let backoff = Backoff {
        attempts: 1,
        ..Backoff::DEFAULT
    };
    let gateway =
        Arc::new(Gateway::new(fake.url(), Arc::new(FakeTimer::new(0.0)), backoff).unwrap());
    let pem = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    let app = App::new(1, pem, Arc::clone(&gateway), Scan::default());
    let scratch = Repository::parse(SCRATCH).unwrap();
    let token = app.token(&scratch).await.unwrap().auth();
    World {
        fake,
        gateway,
        token,
        operator: Actor::user("sapientpants", 305_936),
    }
}

impl World {
    async fn send(&self, request: Request) -> Response {
        // A fake that does not answer fails the test, and does not hang it.
        tokio::time::timeout(Duration::from_secs(5), self.gateway.send(&request))
            .await
            .unwrap()
            .unwrap()
    }

    async fn get(&self, path: &str) -> Response {
        self.send(Request::get(path, self.token.clone())).await
    }

    /// The whole answer to `document`.
    async fn ask(&self, document: &str, variables: Value) -> Value {
        let request = Request::query(document, variables, self.token.clone());
        let response = self.send(request).await;
        assert_eq!(response.status, StatusCode::OK);
        body(&response)
    }

    /// What `selection` selects of the issue `number`.
    async fn issue(&self, number: u64, selection: &str) -> Value {
        let document = format!(
            "query {{ repository(owner: $o, name: $r) {{ issue(number: {number}) {{ {selection} }} }} }}"
        );
        let variables = json!({ "o": "sapientpants", "r": "sf-scratch" });
        let answer = self.ask(&document, variables).await;
        if answer["errors"].is_null() {
            answer["data"]["repository"]["issue"].clone()
        } else {
            answer
        }
    }

    fn open(&self) -> u64 {
        self.fake
            .open_issue(SCRATCH, Some(&self.operator), "Title 0", "Body 0.")
    }

    fn change(&self, number: u64, change: Change<'_>) {
        self.fake
            .change_issue(SCRATCH, number, Some(&self.operator), change);
    }
}

fn body(response: &Response) -> Value {
    serde_json::from_slice(&response.body).unwrap()
}

fn link(response: &Response) -> Option<&str> {
    response
        .headers
        .get("link")
        .map(|link| link.to_str().unwrap())
}

fn error(answer: &Value) -> (&str, &str) {
    (
        answer["errors"][0]["type"].as_str().unwrap(),
        answer["errors"][0]["message"].as_str().unwrap(),
    )
}

#[tokio::test]
async fn a_list_comes_in_pages_of_30_or_of_per_page_up_to_100() {
    let world = world().await;
    for at in 0..111 {
        world.fake.add_label(SCRATCH, &format!("label {at}"));
    }
    let path = format!("/repos/{SCRATCH}/labels");
    let to = |size: usize, page: usize, rel: &str| {
        format!("<https://api.github.com{path}?per_page={size}&page={page}>; rel=\"{rel}\"")
    };
    for (query, count, first, next) in [
        ("", 30, "label 0", Some((30, 2, 4))),
        ("?page=0", 30, "label 0", Some((30, 2, 4))),
        ("?per_page=100", 100, "label 0", Some((100, 2, 2))),
        ("?per_page=500", 100, "label 0", Some((100, 2, 2))),
        ("?per_page=50&page=2", 50, "label 50", Some((50, 3, 3))),
        ("?per_page=100&page=2", 11, "label 100", None),
    ] {
        let response = world.get(&format!("{path}{query}")).await;
        let list = body(&response);
        assert_eq!(list.as_array().unwrap().len(), count, "{query}");
        assert_eq!(list[0]["name"], first, "{query}");
        let expected = next.map(|(size, next, last)| {
            format!("{}, {}", to(size, next, "next"), to(size, last, "last"))
        });
        assert_eq!(link(&response), expected.as_deref(), "{query}");
    }
    let beyond = world.get(&format!("{path}?per_page=100&page=9")).await;
    assert_eq!((body(&beyond), link(&beyond)), (json!([]), None));
}

#[tokio::test]
async fn a_label_and_a_rule_are_those_that_a_test_added() {
    let world = world().await;
    world.fake.add_label(SCRATCH, "bug");
    let labels = world.get(&format!("/repos/{SCRATCH}/labels")).await;
    assert_eq!(
        body(&labels),
        json!([{ "name": "bug", "color": "ededed", "default": false, "description": null }])
    );
    let entry = json!({ "type": "creation", "ruleset_id": 28_195_358 });
    world
        .fake
        .add_rule(SCRATCH, "factory/issue-1", entry.clone());
    let rules = format!("/repos/{SCRATCH}/rules/branches");
    let listed = world.get(&format!("{rules}/factory/issue-1")).await;
    assert_eq!(body(&listed), json!([entry]));
    let main = world.get(&format!("{rules}/main")).await;
    assert_eq!((main.status, body(&main)), (StatusCode::OK, json!([])));
}

/// `GET /repos/{o}/{r}/issues`: the open issues by default, the closed
/// ones or all of them as `state` names, those that carry every label of
/// `labels`, escaped or not, the newest first, each with its number, state,
/// title, labels and the time it was opened.
#[tokio::test]
async fn the_issues_are_listed_by_state_and_by_label_the_newest_first() {
    let world = world().await;
    let opened = iso(world.fake.now());
    let plain = world.open();
    let ready = world.open();
    world.change(ready, Change::Label("state:ready"));
    let both = world.open();
    world.change(both, Change::Label("state:ready"));
    world.change(both, Change::Label("priority:p1"));
    let closed = world.open();
    world.change(closed, Change::Label("state:ready"));
    world.change(closed, Change::CloseAs("completed"));
    let numbers = |answer: &Value| {
        answer
            .as_array()
            .unwrap()
            .iter()
            .map(|issue| issue["number"].as_u64().unwrap())
            .collect::<Vec<_>>()
    };
    let listed = |query: &'static str| {
        let world = &world;
        async move { body(&world.get(&format!("/repos/{SCRATCH}/issues{query}")).await) }
    };

    let open = listed("").await;
    assert_eq!(numbers(&open), [both, ready, plain]);
    assert_eq!(
        open[0],
        json!({
            "number": both,
            "node_id": format!("I_kwDOfake{both}"),
            "state": "open",
            "title": "Title 0",
            "body": "Body 0.",
            "user": { "login": "sapientpants", "id": 305_936, "type": "User" },
            "labels": [
                { "name": "state:ready", "color": "ededed", "default": false, "description": null },
                { "name": "priority:p1", "color": "ededed", "default": false, "description": null },
            ],
            "created_at": opened,
            "updated_at": opened,
        })
    );
    assert_eq!(numbers(&listed("?state=open").await), [both, ready, plain]);
    assert_eq!(numbers(&listed("?state=closed").await), [closed]);
    assert_eq!(listed("?state=closed").await[0]["state"], "closed");
    assert_eq!(
        numbers(&listed("?state=all").await),
        [closed, both, ready, plain]
    );
    assert_eq!(
        numbers(&listed("?state=open&labels=state%3Aready").await),
        [both, ready]
    );
    assert_eq!(
        numbers(&listed("?labels=state:ready,priority:p1").await),
        [both]
    );
    assert_eq!(
        numbers(&listed("?state=all&labels=state:ready").await),
        [closed, both, ready]
    );
}

/// GH-18: with `sort=updated` the issues come the latest change first, and
/// with `since` only those whose `updated_at` is at or after it are listed,
/// a closed one among them under `state=all`. A label, a comment and a close
/// move `updated_at`; a change that changes nothing does not, and a change
/// made at a time behind the fake's moves it no further than that time.
/// Every answer carries the fake's clock in `Date`.
#[tokio::test]
async fn the_issues_that_changed_since_a_time_are_listed_the_latest_change_first() {
    let world = world().await;
    let start = world.fake.now();
    let second = |seconds: u64| start + Duration::from_secs(seconds);
    let first = world.open();
    let middle = world.open();
    let last = world.open();
    world.fake.advance(Duration::from_secs(10));
    world.change(first, Change::Label("state:ready"));
    world.fake.advance(Duration::from_secs(10));
    world.change(last, Change::Comment("A comment."));
    world.change(middle, Change::Unlabel("bug"));
    world.fake.advance(Duration::from_secs(10));
    world.change(middle, Change::Close);
    world.fake.change_issue_at(
        SCRATCH,
        last,
        Some(&world.operator),
        Change::Label("state:triage"),
        second(5),
    );
    let listed = |query: String| {
        let world = &world;
        async move { world.get(&format!("/repos/{SCRATCH}/issues{query}")).await }
    };
    let changes = |answer: &Value| {
        answer
            .as_array()
            .unwrap()
            .iter()
            .map(|issue| {
                (
                    issue["number"].as_u64().unwrap(),
                    issue["updated_at"].as_str().unwrap().to_owned(),
                )
            })
            .collect::<Vec<_>>()
    };

    let all = listed("?state=all&sort=updated".to_owned()).await;
    assert_eq!(
        changes(&body(&all)),
        [
            (middle, iso(second(30))),
            (last, iso(second(20))),
            (first, iso(second(10))),
        ]
    );
    let since = listed(format!("?state=all&sort=updated&since={}", iso(second(20)))).await;
    assert_eq!(
        changes(&body(&since)),
        [(middle, iso(second(30))), (last, iso(second(20)))]
    );
    let open = listed(format!("?sort=updated&since={}", iso(second(11)))).await;
    assert_eq!(changes(&body(&open)), [(last, iso(second(20)))]);
    assert_eq!(
        world.fake.issue_labels(SCRATCH, last),
        ["state:triage".to_owned()]
    );
}

/// The `Date` of an answer, in the form of RFC 9110, with the day of the
/// week; and the delete of the oldest comment moves `updated_at` where
/// there is one to delete, and not where there is none.
#[tokio::test]
async fn an_answer_is_dated_and_a_delete_of_a_comment_moves_the_time_of_a_change() {
    use factory_testkit::fake_github::http_date;
    let at = |seconds: u64| std::time::UNIX_EPOCH + Duration::from_secs(seconds);
    assert_eq!(
        http_date(at(1_797_088_924)),
        "Sat, 12 Dec 2026 15:22:04 GMT"
    );
    assert_eq!(http_date(at(0)), "Thu, 01 Jan 1970 00:00:00 GMT");
    assert_eq!(
        http_date(at(1_709_164_800)),
        "Thu, 29 Feb 2024 00:00:00 GMT"
    );

    let world = world().await;
    let start = world.fake.now();
    let bare = world.open();
    let commented = world.open();
    world.change(commented, Change::Comment("A comment."));
    world.fake.advance(Duration::from_secs(10));
    world.change(bare, Change::DeleteOldestComment);
    world.change(commented, Change::DeleteOldestComment);
    let answer = world
        .get(&format!("/repos/{SCRATCH}/issues?sort=updated"))
        .await;
    assert_eq!(
        answer.headers.get("date").unwrap(),
        &http_date(world.fake.now())
    );
    let times: Vec<(u64, String)> = body(&answer)
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| {
            (
                issue["number"].as_u64().unwrap(),
                issue["updated_at"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        times,
        [
            (commented, iso(start + Duration::from_secs(10))),
            (bare, iso(start)),
        ]
    );
}

/// `GET /repos/{o}/{r}/rulesets/{id}` (DEP-4): a ruleset that a rule names,
/// with its rules, `current_user_can_bypass` `never` and no
/// `bypass_actors`, last updated at a fixed time until a test changes it at
/// the fake's clock; a ruleset that no rule names is not found.
#[tokio::test]
async fn a_ruleset_is_read_by_its_id_with_its_updated_at() {
    let world = world().await;
    world.fake.add_rule(
        SCRATCH,
        "main",
        json!({ "type": "deletion", "ruleset_id": 7 }),
    );
    world.fake.add_rule(
        SCRATCH,
        "main",
        json!({ "type": "creation", "ruleset_id": 8 }),
    );
    let path = format!("/repos/{SCRATCH}/rulesets/7");
    let read = world.get(&path).await;
    assert_eq!(read.status, StatusCode::OK);
    let ruleset = body(&read);
    assert_eq!(ruleset["id"], 7);
    assert_eq!(ruleset["source"], SCRATCH);
    assert_eq!(ruleset["current_user_can_bypass"], "never");
    assert_eq!(ruleset.get("bypass_actors"), None);
    assert_eq!(
        ruleset["rules"],
        json!([{ "type": "deletion", "parameters": null }])
    );
    assert_eq!(ruleset["updated_at"], "2026-11-19T10:00:00Z");

    world.fake.advance(std::time::Duration::from_secs(60));
    world.fake.change_ruleset(SCRATCH, 7);
    let changed = world.get(&path).await;
    assert_eq!(body(&changed)["updated_at"], json!(iso(world.fake.now())));
    let other = world.get(&format!("/repos/{SCRATCH}/rulesets/8")).await;
    assert_eq!(body(&other)["updated_at"], "2026-11-19T10:00:00Z");

    let missing = world.get(&format!("/repos/{SCRATCH}/rulesets/9")).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    world.fake.without_rulesets(SCRATCH);
    let refused = world.get(&path).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
}

/// A ruleset whose bypass list names the App reads the mode of its entry
/// as `current_user_can_bypass`, and still no `bypass_actors` (P-14); the
/// others read `never`.
#[tokio::test]
async fn a_ruleset_that_names_the_app_reads_the_mode_of_its_entry() {
    let world = world().await;
    for id in [7, 8] {
        world.fake.add_rule(
            SCRATCH,
            "main",
            json!({ "type": "deletion", "ruleset_id": id }),
        );
    }
    world.fake.bypass_ruleset(SCRATCH, 7, "exempt");
    let ruleset = body(&world.get(&format!("/repos/{SCRATCH}/rulesets/7")).await);
    assert_eq!(ruleset["current_user_can_bypass"], "exempt");
    assert_eq!(ruleset.get("bypass_actors"), None);
    let other = body(&world.get(&format!("/repos/{SCRATCH}/rulesets/8")).await);
    assert_eq!(other["current_user_can_bypass"], "never");
}

#[tokio::test]
async fn a_repository_without_rulesets_refuses_the_rules_read_with_a_403() {
    let world = world().await;
    world.fake.add_rule(
        SCRATCH,
        "main",
        json!({ "type": "deletion", "ruleset_id": 1 }),
    );
    world.fake.without_rulesets(SCRATCH);
    let main = world
        .get(&format!("/repos/{SCRATCH}/rules/branches/main"))
        .await;
    assert_eq!(
        (main.status, body(&main)["message"].clone()),
        (
            StatusCode::FORBIDDEN,
            json!("Upgrade to GitHub Pro or make this repository public to enable this feature.")
        )
    );
}

#[tokio::test]
async fn the_permission_is_that_of_the_role() {
    let world = world().await;
    let stranger = Actor::user("octocat", 583_231);
    world.fake.open_issue(SCRATCH, Some(&stranger), "", "");
    let ask = async |login: &str| {
        let path = format!("/repos/{SCRATCH}/collaborators/{login}/permission");
        world.get(&path).await
    };
    assert_eq!(
        body(&ask("octocat").await),
        json!({
            "permission": "read", "role_name": "read",
            "user": { "login": "octocat", "id": 583_231, "type": "User" },
        })
    );
    let bot = world.fake.bot(1).unwrap();
    assert_eq!(
        body(&ask("app-a%5Bbot%5D").await),
        json!({
            "permission": "none", "role_name": "",
            "user": { "login": "app-a[bot]", "id": bot.id(), "type": "Bot" },
        })
    );
    for (role, permission) in [
        ("admin", "admin"),
        ("maintain", "write"),
        ("write", "write"),
        ("triage", "read"),
    ] {
        world.fake.set_role(SCRATCH, &stranger, role);
        let answer = body(&ask("octocat").await);
        assert_eq!(
            (&answer["permission"], &answer["role_name"]),
            (&json!(permission), &json!(role))
        );
    }
    assert_eq!(ask("app-a").await.status, StatusCode::NOT_FOUND);
    // An account that a change named is known too.
    let editor = Actor::user("editor", 5);
    let change = Change::Title("Theirs");
    world.fake.change_issue(SCRATCH, 1, Some(&editor), change);
    assert_eq!(ask("editor").await.status, StatusCode::OK);
}

#[tokio::test]
async fn each_app_has_a_bot_account() {
    let world = world().await;
    let bot = world.fake.bot(1).unwrap();
    assert_eq!(bot.id(), 300_000_001);
    assert_eq!(world.fake.bot(2), None);
    let account = world.get("/users/app-a%5Bbot%5D").await;
    assert_eq!(
        body(&account),
        json!({ "login": "app-a[bot]", "id": bot.id(), "type": "Bot" })
    );
    let none = world.get("/users/app-a").await;
    assert_eq!(none.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_read_takes_a_token_of_its_repository() {
    let world = world().await;
    let labels = |name: &str| format!("/repos/{name}/labels");
    let other = world.get(&labels(OTHER)).await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
    let unknown = world.get(&format!("/repos/{SCRATCH}/unknown")).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    for request in [
        Request::get(labels(SCRATCH), Auth::None),
        Request::query("query { x }", json!({}), Auth::None),
    ] {
        let refused = world.send(request).await;
        assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    }
    let user = Request::get("/users/app-a%5Bbot%5D", Auth::None);
    assert_eq!(world.send(user).await.status, StatusCode::NOT_FOUND);

    let document = "query { repository(owner: $o, name: $n) { issue(number: 1) { title } } }";
    world.fake.open_issue(OTHER, None, "", "");
    let answer = world
        .ask(document, json!({ "o": "sapientpants", "n": "other" }))
        .await;
    assert_eq!(answer["data"], json!({ "repository": null }));
    assert_eq!(error(&answer).0, "NOT_FOUND");
}

#[tokio::test]
async fn an_issue_that_is_not_there_is_null_with_an_error() {
    let world = world().await;
    let answer = world.issue(9, "title").await;
    assert_eq!(answer["data"], json!({ "repository": { "issue": null } }));
    assert_eq!(
        error(&answer),
        (
            "NOT_FOUND",
            "Could not resolve to an Issue with the number of 9."
        )
    );
}

#[tokio::test]
async fn an_answer_holds_what_is_selected_and_an_unknown_field_is_an_error() {
    let world = world().await;
    let number = world.open();
    assert_eq!(number, 1);
    assert_eq!(world.open(), 2);
    assert_eq!(
        world
            .issue(number, "title state lastEditedAt author { login }")
            .await,
        json!({
            "title": "Title 0", "state": "OPEN", "lastEditedAt": null,
            "author": { "login": "sapientpants" },
        })
    );
    let answer = world.issue(number, "author { name }").await;
    assert_eq!(answer["data"], Value::Null);
    assert_eq!(
        error(&answer),
        (
            "undefinedField",
            "Field 'name' doesn't exist on type 'User'"
        )
    );
    let answer = world.issue(number, "comments(last: 1) { edges }").await;
    assert_eq!(error(&answer).0, "undefinedField");
}

#[tokio::test]
async fn a_fragment_selects_for_its_type_and_for_an_actor() {
    let world = world().await;
    let number = world.open();
    let document = "query Q($n: Int!) {
        repository(owner: $o, name: $r) { issue(number: $n) { author { ...who } } }
    }
    fragment who on Actor { __typename, ... on User { databaseId } ... on Bot { login } }";
    let mut variables = json!({ "o": "sapientpants", "r": "sf-scratch", "n": number });
    let answer = world.ask(document, variables.clone()).await;
    assert_eq!(
        answer["data"]["repository"]["issue"]["author"],
        json!({ "__typename": "User", "databaseId": 305_936 })
    );
    let bot = world.fake.bot(1).unwrap();
    variables["n"] = json!(world.fake.open_issue(SCRATCH, Some(&bot), "", ""));
    let answer = world.ask(document, variables).await;
    assert_eq!(
        answer["data"]["repository"]["issue"]["author"],
        json!({ "__typename": "Bot", "login": "app-a" })
    );
    let answer = world.issue(number, "author { ...who }").await;
    assert_eq!(error(&answer).0, "undefinedFragment");
}

#[tokio::test]
async fn a_document_that_the_fake_cannot_read_is_an_error() {
    let world = world().await;
    for (document, message) in [
        ("subscription { x }", "Unexpected \"subscription\""),
        ("query", "Unexpected end of document"),
        ("query { x", "Unexpected end of document"),
        ("query { x(a 1) }", "Unexpected \"1\""),
        ("query { 1 }", "Unexpected \"1\""),
        ("query { _x: y }", "Unexpected \":\""),
        ("fragment f at T { x }", "Unexpected \"at\""),
    ] {
        let answer = world.ask(document, json!({})).await;
        assert_eq!(error(&answer), ("SYNTAX", message), "{document}");
    }
    // A mutation is read, and one that the fake does not make is refused.
    let answer = world.ask("mutation { x }", json!({})).await;
    assert_eq!(
        error(&answer),
        ("NOT_BUILT", "a mutation that the fake does not make")
    );
}

#[tokio::test]
async fn the_edit_history_is_the_text_as_created_and_the_newest_99_edits() {
    let world = world().await;
    let number = world.open();
    let created = iso(world.fake.now());
    let all = "userContentEdits(first: 100) {
        totalCount pageInfo { hasNextPage } nodes { editedAt editor { login } }
    } lastEditedAt body";
    let read = world.issue(number, all).await;
    assert_eq!(read["userContentEdits"]["totalCount"], 0);

    let stranger = Actor::user("octocat", 583_231);
    for at in 1..=100 {
        world.fake.advance(Duration::from_secs(1));
        let actor = if at == 1 { &stranger } else { &world.operator };
        let body = format!("Body {at}.");
        world
            .fake
            .change_issue(SCRATCH, number, Some(actor), Change::Body(&body));
        let read = world.issue(number, all).await;
        let edits = &read["userContentEdits"];
        let count = (at + 1).min(100);
        assert_eq!(edits["totalCount"], count);
        assert_eq!(edits["nodes"].as_array().unwrap().len(), count);
        assert_eq!(edits["pageInfo"]["hasNextPage"], false);
        // The newest comes first, and the text as created last.
        let now = iso(world.fake.now());
        assert_eq!(read["body"], body);
        assert_eq!(read["lastEditedAt"], now);
        assert_eq!(edits["nodes"][0]["editedAt"], now);
        let last = &edits["nodes"][count - 1];
        assert_eq!(last["editedAt"], created);
        assert_eq!(last["editor"]["login"], "sapientpants");
        // The first edit leaves the list with the hundredth.
        let first = &edits["nodes"][count - 2]["editor"]["login"];
        assert_eq!(first == "octocat", at < 100);
    }
}

#[tokio::test]
async fn the_edit_history_has_the_limits_that_p_8_met() {
    let world = world().await;
    let number = world.open();
    for body in ["Body 1.", "Body 2."] {
        world.change(number, Change::Body(body));
    }
    let edits = async |arguments: &str| {
        let selection = format!(
            "userContentEdits{arguments} {{ pageInfo {{ hasNextPage hasPreviousPage }} nodes {{ editedAt }} }}"
        );
        world.issue(number, &selection).await
    };
    let page = edits("(first: 2)").await;
    assert_eq!(
        page["userContentEdits"]["pageInfo"],
        json!({ "hasNextPage": true, "hasPreviousPage": false })
    );
    assert_eq!(
        error(&edits("(first: 101)").await),
        (
            "EXCESSIVE_PAGINATION",
            "Requesting 101 records on the `userContentEdits` connection exceeds the `first` limit of 100 records."
        )
    );
    assert_eq!(error(&edits("").await).0, "MISSING_PAGINATION_BOUNDARIES");
    for not_built in [
        "(first: 1, before: $o)",
        "(first: 1, after: $o)",
        "(first: 1, itemTypes: [X])",
    ] {
        assert_eq!(error(&edits(not_built).await).0, "NOT_BUILT", "{not_built}");
    }
}

#[tokio::test]
async fn a_change_leaves_its_trace_and_one_that_changes_nothing_leaves_none() {
    let world = world().await;
    let number = world.open();
    for change in [
        Change::Title("Title 0"),
        Change::Body("Body 0."),
        Change::Unlabel("bug"),
        Change::DeleteOldestComment,
        Change::Title("Title 1"),
        Change::Label("bug"),
        Change::Label("bug"),
        Change::Label("risk:low"),
        Change::Unlabel("bug"),
        Change::Close,
    ] {
        world.change(number, change);
    }
    let selection = format!(
        "title state labels(first: 5) {{ nodes {{ name }} }}
         userContentEdits(first: 5) {{ totalCount }}
         timelineItems(last: 101, {THREE}) {{ nodes {{
            __typename ... on LabeledEvent {{ label {{ name }} actor {{ login }} }}
         }} }}"
    );
    assert_eq!(
        world.issue(number, &selection).await,
        json!({
            "title": "Title 1", "state": "CLOSED",
            "labels": { "nodes": [{ "name": "risk:low" }] },
            "userContentEdits": { "totalCount": 0 },
            "timelineItems": { "nodes": [
                { "__typename": "RenamedTitleEvent" },
                {
                    "__typename": "LabeledEvent",
                    "label": { "name": "bug" }, "actor": { "login": "sapientpants" },
                },
                {
                    "__typename": "LabeledEvent",
                    "label": { "name": "risk:low" }, "actor": { "login": "sapientpants" },
                },
                { "__typename": "UnlabeledEvent" },
            ] },
        })
    );
    // The filter takes the types that it names.
    let labeled = "timelineItems(last: 1, itemTypes: [LABELED_EVENT]) {
        totalCount nodes { ... on LabeledEvent { label { name } } }
    }";
    assert_eq!(
        world.issue(number, labeled).await["timelineItems"],
        json!({ "totalCount": 2, "nodes": [{ "label": { "name": "risk:low" } }] })
    );
}

#[tokio::test]
async fn a_close_and_a_reopen_leave_events_and_a_close_names_its_closer() {
    let world = world().await;
    let number = world.open();
    for change in [
        Change::Reopen,
        Change::Close,
        Change::Close,
        Change::Reopen,
        Change::Reopen,
        Change::CloseThrough(Closer::PullRequest),
        Change::Reopen,
        Change::CloseThrough(Closer::Commit),
        Change::Label("bug"),
    ] {
        world.change(number, change);
    }
    let selection = "state timelineItems(last: 100, itemTypes: [CLOSED_EVENT, REOPENED_EVENT]) {
        nodes { __typename ... on ClosedEvent { closer { __typename } } }
    }";
    assert_eq!(
        world.issue(number, selection).await,
        json!({
            "state": "CLOSED",
            "timelineItems": { "nodes": [
                { "__typename": "ClosedEvent", "closer": null },
                { "__typename": "ReopenedEvent" },
                { "__typename": "ClosedEvent", "closer": { "__typename": "PullRequest" } },
                { "__typename": "ReopenedEvent" },
                { "__typename": "ClosedEvent", "closer": { "__typename": "Commit" } },
            ] },
        })
    );
}

#[tokio::test]
async fn a_list_pages_from_either_end_and_a_cursor_names_an_item() {
    let world = world().await;
    let number = world.open();
    for at in 1..=5 {
        world.change(number, Change::Comment(&format!("Comment {at}.")));
    }
    let comments = async |arguments: String| {
        let selection = format!(
            "comments({arguments}) {{
                totalCount nodes {{ body }}
                pageInfo {{ hasNextPage hasPreviousPage startCursor endCursor }}
            }}"
        );
        let page = world.issue(number, &selection).await;
        assert!(page["errors"].is_null(), "{page}");
        page["comments"].clone()
    };
    let numbers = |page: &Value| -> Vec<char> {
        let nodes = page["nodes"].as_array().unwrap();
        nodes
            .iter()
            .filter_map(|node| node["body"].as_str()?.chars().nth(8))
            .collect()
    };
    let info = |page: &Value| {
        (
            page["pageInfo"]["hasNextPage"] == true,
            page["pageInfo"]["hasPreviousPage"] == true,
        )
    };
    let oldest = comments("first: 2".to_owned()).await;
    assert_eq!(numbers(&oldest), ['1', '2']);
    assert_eq!(info(&oldest), (true, false));
    let newest = comments("last: 2".to_owned()).await;
    assert_eq!(numbers(&newest), ['4', '5']);
    assert_eq!(info(&newest), (false, true));
    assert_eq!(newest["totalCount"], 5);
    let all = comments("last: 5".to_owned()).await;
    assert_eq!(numbers(&all), ['1', '2', '3', '4', '5']);
    assert_eq!(info(&all), (false, false));
    assert_eq!(
        all["pageInfo"]["endCursor"],
        newest["pageInfo"]["endCursor"]
    );

    // The page before a cursor is the same after a comment was added, and
    // the count is that of the list as it then is.
    let document = "query { repository(owner: $o, name: $r) { issue(number: $n) {
        comments(last: 2, before: $before) {
            totalCount nodes { body } pageInfo { hasPreviousPage }
        }
    } } }";
    let before = async |cursor: &Value| {
        let variables = json!({
            "o": "sapientpants", "r": "sf-scratch", "n": number, "before": cursor,
        });
        world.ask(document, variables).await
    };
    let cursor = &newest["pageInfo"]["startCursor"];
    for count in [5, 6] {
        let answer = before(cursor).await;
        let page = &answer["data"]["repository"]["issue"]["comments"];
        assert_eq!(numbers(page), ['2', '3']);
        assert_eq!(info(page), (false, true));
        assert_eq!(page["totalCount"], count);
        world.change(number, Change::MinimisedComment("Comment 6."));
    }
    // And after the comment that the cursor names was deleted.
    for _ in 0..4 {
        world.change(number, Change::DeleteOldestComment);
    }
    let answer = before(cursor).await;
    let page = &answer["data"]["repository"]["issue"]["comments"];
    assert_eq!((numbers(page), info(page)), (vec![], (false, false)));
    assert_eq!(page["totalCount"], 3);

    let answer = before(&json!("no cursor")).await;
    assert_eq!(error(&answer).0, "INVALID_CURSOR_ARGUMENTS");
}

#[tokio::test]
async fn a_comment_has_its_author_its_time_and_whether_it_is_minimised() {
    let world = world().await;
    let number = world.open();
    world.change(number, Change::Comment("Shown."));
    let hidden = Change::MinimisedComment("Hidden.");
    world.fake.change_issue(SCRATCH, number, None, hidden);
    let selection = "comments(last: 5) {
        nodes { author { login } createdAt isMinimized body }
    }";
    let now = iso(world.fake.now());
    assert_eq!(
        world.issue(number, selection).await["comments"]["nodes"],
        json!([
            {
                "author": { "login": "sapientpants" }, "createdAt": now,
                "isMinimized": false, "body": "Shown.",
            },
            { "author": null, "createdAt": now, "isMinimized": true, "body": "Hidden." },
        ])
    );
}

#[tokio::test]
async fn the_head_of_the_default_branch_its_tree_and_its_blobs() {
    let world = world().await;
    let repository = world.get(&format!("/repos/{SCRATCH}")).await;
    assert_eq!(body(&repository)["default_branch"], "main");
    assert_eq!(body(&repository)["full_name"], SCRATCH);
    let head = format!("/repos/{SCRATCH}/git/ref/heads/main");
    // A repository without a commit has no branch.
    assert_eq!(world.get(&head).await.status, StatusCode::NOT_FOUND);

    let readme = b"# sf-scratch\nScratch repository for live GitHub probes of software-factory\n";
    let sha = world.fake.commit(
        SCRATCH,
        &[
            ("README.md", Entry::File(readme)),
            (".factory/policy.toml", Entry::File(b"schema_version = 1\n")),
            ("run.sh", Entry::Executable(b"#!/bin/sh\n")),
            ("link", Entry::Link("README.md")),
            ("vendor", Entry::Submodule),
        ],
    );
    let reference = body(&world.get(&head).await);
    assert_eq!(reference["ref"], "refs/heads/main");
    assert_eq!(reference["object"]["sha"], sha.as_str());
    assert_eq!(reference["object"]["type"], "commit");

    // The tree of a commit names the commit's SHA, as in P-47.
    let tree = body(
        &world
            .get(&format!("/repos/{SCRATCH}/git/trees/{sha}"))
            .await,
    );
    assert_eq!(tree["sha"], sha.as_str());
    assert_eq!(tree["truncated"], false);
    let entries: Vec<(&str, &str, &str)> = tree["tree"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["path"].as_str().unwrap(),
                entry["mode"].as_str().unwrap(),
                entry["type"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        entries,
        [
            (".factory", "040000", "tree"),
            ("README.md", "100644", "blob"),
            ("link", "120000", "blob"),
            ("run.sh", "100755", "blob"),
            ("vendor", "160000", "commit"),
        ]
    );
    assert_eq!(tree["tree"][1]["size"], 75);
    // An entry names the URL of its object, but a submodule's, whose commit
    // lies in another repository.
    let blob_url = format!("https://api.github.com/repos/{SCRATCH}/git/blobs/");
    assert!(
        tree["tree"][1]["url"]
            .as_str()
            .unwrap()
            .starts_with(&blob_url)
    );
    assert!(tree["tree"][4].get("url").is_none(), "{tree}");

    let factory = tree["tree"][0]["sha"].as_str().unwrap();
    let inner = body(
        &world
            .get(&format!("/repos/{SCRATCH}/git/trees/{factory}"))
            .await,
    );
    assert_eq!(inner["sha"], factory);
    assert_eq!(inner["tree"][0]["path"], "policy.toml");

    // The blob in lines of 60 characters of base64 and the rest, each
    // ending in a line break, as in P-47.
    let blob = tree["tree"][1]["sha"].as_str().unwrap();
    let read = body(
        &world
            .get(&format!("/repos/{SCRATCH}/git/blobs/{blob}"))
            .await,
    );
    assert_eq!(read["encoding"], "base64");
    assert_eq!(read["size"], 75);
    let content = read["content"].as_str().unwrap();
    let lines: Vec<usize> = content.split_terminator('\n').map(str::len).collect();
    assert_eq!(lines, [60, 40]);
    assert!(content.ends_with('\n'));
    let decoded = STANDARD.decode(content.replace('\n', "")).unwrap();
    assert_eq!(decoded, readme);

    let zeros = "0".repeat(40);
    for path in [
        format!("git/trees/{zeros}"),
        format!("git/blobs/{zeros}"),
        format!("git/blobs/{sha}"),
    ] {
        let missing = world.get(&format!("/repos/{SCRATCH}/{path}")).await;
        assert_eq!(missing.status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn a_default_branch_that_a_test_named_and_a_token_of_another_repository() {
    let world = world().await;
    world.fake.set_default_branch(SCRATCH, "trunk");
    let sha = world.fake.commit(SCRATCH, &[("a", Entry::File(b"a"))]);
    let repository = body(&world.get(&format!("/repos/{SCRATCH}")).await);
    assert_eq!(repository["default_branch"], "trunk");
    let head = world
        .get(&format!("/repos/{SCRATCH}/git/ref/heads/trunk"))
        .await;
    assert_eq!(body(&head)["object"]["sha"], sha.as_str());

    // The token is of the scratch repository alone.
    world.fake.commit(OTHER, &[("a", Entry::File(b"a"))]);
    let other = world
        .get(&format!("/repos/{OTHER}/git/ref/heads/main"))
        .await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_repository_has_the_id_that_its_installation_lists() {
    let world = world().await;
    let scratch = world.fake.repository_id(SCRATCH);
    let other = world.fake.repository_id(OTHER);
    assert!(scratch > 1 && other > 1 && scratch != other);
    assert_eq!(world.fake.repository_id("sapientpants/nowhere"), 0);
    let read = body(&world.get(&format!("/repos/{SCRATCH}")).await);
    assert_eq!(read["id"], scratch);
}

#[tokio::test]
async fn a_recursive_tree_lists_every_entry_below_it_by_its_path() {
    let world = world().await;
    let sha = world.fake.commit(
        SCRATCH,
        &[
            ("a/b/c", Entry::File(b"c")),
            ("a/d", Entry::Submodule),
            ("e", Entry::File(b"e")),
        ],
    );
    let paths = |tree: &Value| -> Vec<String> {
        tree["tree"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["path"].as_str().unwrap().to_owned())
            .collect()
    };
    let path = format!("/repos/{SCRATCH}/git/trees/{sha}");
    let recursive = body(&world.get(&format!("{path}?recursive=1")).await);
    assert_eq!(paths(&recursive), ["a", "a/b", "a/b/c", "a/d", "e"]);
    assert_eq!(recursive["truncated"], false);
    // Without the parameter, or with another, the root alone.
    for query in ["", "?per_page=1"] {
        let flat = body(&world.get(&format!("{path}{query}")).await);
        assert_eq!(paths(&flat), ["a", "e"], "{query}");
    }
}

#[tokio::test]
async fn a_commit_under_a_given_sha_is_the_head_and_names_its_tree() {
    let world = world().await;
    let sha = "0123456789abcdef0123456789abcdef01234567";
    world
        .fake
        .commit_as(SCRATCH, sha, &[("README.md", Entry::File(b"hello\n"))]);

    let reference = body(
        &world
            .get(&format!("/repos/{SCRATCH}/git/ref/heads/main"))
            .await,
    );
    assert_eq!(reference["object"]["sha"], sha);
    assert_eq!(world.fake.branch(SCRATCH, "main").as_deref(), Some(sha));
    let tree = body(
        &world
            .get(&format!("/repos/{SCRATCH}/git/trees/{sha}"))
            .await,
    );
    assert_eq!(tree["tree"][0]["path"], "README.md");
}

/// `compare` orders commits as the default branch was at them, and answers
/// `404` for a commit that it never was at, or for no `...` (8.4).
#[tokio::test]
async fn a_comparison_follows_the_heads_of_the_default_branch() {
    let world = world().await;
    let first = world.fake.commit(SCRATCH, &[("a", Entry::File(b"1\n"))]);
    let second = world.fake.commit(SCRATCH, &[("a", Entry::File(b"2\n"))]);
    // Another branch at a commit leaves the order alone.
    world.fake.set_branch(SCRATCH, "factory/issue-3", &first);
    let unknown = "9".repeat(40);
    let compare = async |base: &str, head: &str| {
        let response = world
            .get(&format!("/repos/{SCRATCH}/compare/{base}...{head}"))
            .await;
        (response.status, body(&response))
    };

    for (base, head, status) in [
        (&first, &second, "ahead"),
        (&second, &first, "behind"),
        (&second, &second, "identical"),
    ] {
        let (code, answer) = compare(base, head).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(answer["status"], status, "{base} {head}");
        assert_eq!(answer["base_commit"]["sha"], base.as_str());
    }
    assert_eq!(compare(&unknown, &second).await.0, StatusCode::NOT_FOUND);
    assert_eq!(compare(&first, &unknown).await.0, StatusCode::NOT_FOUND);
    let response = world
        .get(&format!("/repos/{SCRATCH}/compare/{first}..{second}"))
        .await;
    assert_eq!(response.status, StatusCode::NOT_FOUND);
}

/// `git/matching-refs` lists each branch whose name starts with the prefix,
/// in the order of the names, as P-1 saw (8.4).
#[tokio::test]
async fn the_matching_refs_are_the_branches_of_the_prefix() {
    let world = world().await;
    let head = world.fake.commit(SCRATCH, &[("a", Entry::File(b"1\n"))]);
    for branch in ["factory/issue-9001", "factory/issue-12", "factory/other"] {
        world.fake.set_branch(SCRATCH, branch, &head);
    }

    let response = world
        .get(&format!(
            "/repos/{SCRATCH}/git/matching-refs/heads/factory/issue-"
        ))
        .await;

    assert_eq!(response.status, StatusCode::OK);
    let listed: Vec<(String, String)> = body(&response)
        .as_array()
        .unwrap()
        .iter()
        .map(|reference| {
            (
                reference["ref"].as_str().unwrap().to_owned(),
                reference["object"]["sha"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("refs/heads/factory/issue-12".to_owned(), head.clone()),
            ("refs/heads/factory/issue-9001".to_owned(), head),
        ]
    );
}

/// A cache in memory for the gateway (GH-14).
#[derive(Default)]
struct Memory(std::sync::Mutex<std::collections::HashMap<String, Cached>>);

impl Cache for Memory {
    fn get(&self, key: &str) -> Option<Cached> {
        self.0.lock().unwrap().get(key).cloned()
    }

    fn put(&self, key: &str, cached: Cached, _now: std::time::SystemTime) {
        self.0.lock().unwrap().insert(key.to_owned(), cached);
    }

    fn remove(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }
}

/// P-53: a `GET` answered 200 carries an ETag, and the same `GET` that
/// names it is answered 304 with no `Link`, which the gateway's cache turns
/// back into the answer with its `Link`. A changed answer has another ETag;
/// so has the answer to a later token, which is answered 200; and a JSON Web
/// Token of the App is no part of it.
#[tokio::test]
async fn a_read_is_answered_304_to_the_token_that_read_it() {
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    fake.add_app(1, "app-a", &key, &[]);
    fake.install(1, &[SCRATCH], &[]);
    fake.add_label(SCRATCH, "a");
    fake.add_label(SCRATCH, "b");
    let gateway = Arc::new(
        Gateway::new(fake.url(), Arc::new(FakeTimer::new(0.0)), Backoff::DEFAULT)
            .unwrap()
            .cached(Arc::new(Memory::default())),
    );
    let app = |gateway: &Arc<Gateway>| {
        let pem = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
        App::new(1, pem, Arc::clone(gateway), Scan::default())
    };
    let scratch = Repository::parse(SCRATCH).unwrap();
    let path = "/repos/sapientpants/sf-scratch/labels?per_page=1&page=1";
    let read = |token: Auth| {
        let gateway = Arc::clone(&gateway);
        async move { gateway.send(&Request::get(path, token)).await.unwrap() }
    };
    let answered_304 = |at: &str| {
        fake.requests()
            .iter()
            .filter(|request| request.not_modified && request.path == at)
            .count()
    };
    let first = app(&gateway).token(&scratch).await.unwrap().auth();

    // Only a `GET` answered 200 carries one: no 404 and no write.
    let missing = Request::get("/repos/sapientpants/sf-scratch/issues/999", first.clone());
    let missing = gateway.send(&missing).await.unwrap();
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert!(missing.headers.get(http::header::ETAG).is_none());
    let comment = Request::post(
        "/repos/sapientpants/sf-scratch/issues/999/comments",
        first.clone(),
        json!({ "body": "x" }),
        factory_github::gateway::Scope::none(factory_github::gateway::Priority::Transition)
            .class(factory_github::gateway::Content::Creates),
    );
    let comment = gateway.send(&comment).await.unwrap();
    assert!(comment.headers.get(http::header::ETAG).is_none());

    let whole = read(first.clone()).await;
    let again = read(first.clone()).await;
    assert_eq!(answered_304(path), 1);
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.body, whole.body);
    assert!(again.headers.get(http::header::LINK).is_some());

    fake.add_label(SCRATCH, "c");
    let changed = read(first.clone()).await;
    assert_eq!(answered_304(path), 1);
    assert_ne!(
        changed.headers.get(http::header::LINK),
        whole.headers.get(http::header::LINK)
    );

    let later = app(&gateway).token(&scratch).await.unwrap().auth();
    assert_ne!(later, first);
    read(later.clone()).await;
    assert_eq!(answered_304(path), 1);
    read(later).await;
    assert_eq!(answered_304(path), 2);

    // The second token's mint read the installation again with a JSON Web
    // Token of its own.
    assert_eq!(
        answered_304("/repos/sapientpants/sf-scratch/installation"),
        1
    );
    app(&gateway).info().await.unwrap();
    app(&gateway).info().await.unwrap();
    assert_eq!(answered_304("/app"), 1);
}

// The query of the capability probe (4.3, P-54).

impl World {
    /// The answer to the query of the features of `repository`.
    async fn features(&self, document: &str, repository: &str) -> Value {
        let (owner, name) = repository.split_once('/').unwrap();
        self.ask(document, json!({ "owner": owner, "name": name }))
            .await
    }
}

#[tokio::test]
async fn the_scratch_repository_answers_the_features_as_p_54_saw() {
    let world = world().await;
    world.open();
    world.fake.add_rule(
        SCRATCH,
        "main",
        json!({ "type": "deletion", "ruleset_id": 7 }),
    );
    world
        .fake
        .add_rule(SCRATCH, "x", json!({ "type": "creation", "ruleset_id": 7 }));
    let answer = world
        .features(factory_github::probe::FEATURES, SCRATCH)
        .await;
    assert_eq!(
        answer,
        json!({ "data": { "repository": {
            "hasIssuesEnabled": true,
            "rulesets": { "totalCount": 1 },
            "mergeQueue": null,
            "issueTypes": { "totalCount": 3 },
            "issueFields": { "totalCount": 0 },
            "issues": { "nodes": [{
                "subIssuesSummary": { "total": 0 },
                "issueDependenciesSummary": { "totalBlockedBy": 0 },
            }] },
        } } })
    );
}

#[tokio::test]
async fn a_repository_that_offers_every_feature_answers_each() {
    let world = world().await;
    world.fake.offer_every_feature(SCRATCH);
    let answer = world
        .features(
            "query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { \
             mergeQueue { id } issueFields(first: 5) { totalCount nodes { name } } \
             issueTypes(first: 5) { nodes { name } } } }",
            SCRATCH,
        )
        .await;
    assert_eq!(
        answer,
        json!({ "data": { "repository": {
            "mergeQueue": { "id": "MQ_kwDOfake" },
            "issueFields": { "totalCount": 1, "nodes": [{ "name": "Priority" }] },
            "issueTypes": { "nodes": [{ "name": "Task" }, { "name": "Bug" }, { "name": "Feature" }] },
        } } })
    );
}

#[tokio::test]
async fn a_repository_that_offers_no_feature_refuses_its_rulesets_at_their_path() {
    let world = world().await;
    world.open();
    world.fake.offer_no_feature(SCRATCH);
    let answer = world
        .features(factory_github::probe::FEATURES, SCRATCH)
        .await;
    assert_eq!(
        answer["data"]["repository"],
        json!({
            "hasIssuesEnabled": false,
            "rulesets": null,
            "mergeQueue": null,
            "issueTypes": { "totalCount": 0 },
            "issueFields": { "totalCount": 0 },
            "issues": { "nodes": [{
                "subIssuesSummary": { "total": 0 },
                "issueDependenciesSummary": { "totalBlockedBy": 0 },
            }] },
        })
    );
    assert_eq!(error(&answer).0, "FORBIDDEN");
    assert_eq!(
        answer["errors"][0]["path"],
        json!(["repository", "rulesets"])
    );
    // A query that does not select the rulesets meets no error.
    let answer = world
        .features(
            "query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { \
             hasIssuesEnabled } }",
            SCRATCH,
        )
        .await;
    assert_eq!(
        answer,
        json!({ "data": { "repository": { "hasIssuesEnabled": false } } })
    );
}

#[tokio::test]
async fn the_features_of_a_repository_that_the_token_does_not_hold_are_null() {
    let world = world().await;
    let answer = world.features(factory_github::probe::FEATURES, OTHER).await;
    assert_eq!(answer["data"], json!({ "repository": null }));
    assert_eq!(
        error(&answer),
        (
            "NOT_FOUND",
            "Could not resolve to a Repository with the name 'sapientpants/other'."
        )
    );
    let answer = world
        .features(
            "query { repository(owner: $o, name: $r) { nothing } }",
            SCRATCH,
        )
        .await;
    assert_eq!(error(&answer).0, "NOT_FOUND");
}
