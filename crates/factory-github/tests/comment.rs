//! A text on its way to GitHub (SEC-13, GH-5a), against `fake-github`: the
//! search of the literal-token scan first, then the encoder, on the write
//! of a comment on an issue, and the comment read back as `bodyHTML` (D-46).
//! The values searched for are made up, never the operator's token (19.4).

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;

use factory_core::engine::RunId;
use factory_core::literal_scan::Scan;
use factory_core::outbound::ZERO_WIDTH_SPACE;
use factory_github::app::{App, Repository};
use factory_github::comment::Comment;
use factory_github::gateway::{Backoff, Error, Failure, Gateway, Priority, Scope};
use factory_github::key::AppKey;
use factory_github::permissions::TABLE;
use factory_github::text::{Surface, Text};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, FakeGitHub, links};
use factory_testkit::timer::FakeTimer;
use http::{Method, StatusCode};

/// The run and the priority of the writes of these tests (GH-15).
const SCOPE: Scope = Scope::of(RunId(1), Priority::Transition);

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";

/// A made-up value of the length of a subscription token's start, which
/// holds an `@` and a `#` before a digit: the encoder would change it.
const VALUE: &str = "sk-ant-oat01-madeup@value#1234567890abcdefghij";

struct World {
    fake: FakeGitHub,
    app: App,
    issue: u64,
}

fn world_with(permissions: &[(&str, &str)]) -> World {
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    let table: Vec<_> = TABLE
        .iter()
        .map(|(key, level)| (*key, level.as_str()))
        .collect();
    fake.add_app(APP, "sf-scratch-app", &key, &table);
    fake.install(APP, &[SCRATCH], permissions);
    let backoff = Backoff {
        attempts: 1,
        ..Backoff::DEFAULT
    };
    let gateway = Gateway::new(fake.url(), Arc::new(FakeTimer::new(0.5)), backoff).unwrap();
    let key = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    let scan = Scan::new([VALUE]).unwrap();
    let operator = Actor::user("sapientpants", 305_936);
    let issue = fake.open_issue(SCRATCH, Some(&operator), "Title", "Body.");
    World {
        fake,
        app: App::new(APP, key, Arc::new(gateway), scan),
        issue,
    }
}

fn world() -> World {
    let table: Vec<_> = TABLE
        .iter()
        .map(|(key, level)| (*key, level.as_str()))
        .collect();
    world_with(&table)
}

fn scratch() -> Repository {
    Repository::parse(SCRATCH).unwrap()
}

impl World {
    /// The comments that the fake was asked to write.
    fn writes(&self) -> usize {
        self.fake
            .requests()
            .iter()
            .filter(|request| request.method == Method::POST && request.path.contains("/comments"))
            .count()
    }
}

#[tokio::test]
async fn a_comment_holds_the_hosts_part_as_it_is_and_the_agents_fenced_and_neutralised() {
    let world = world();
    let text = Text::new("The host's line.\n\n").fenced("@octocat fixed #12.", 1024);
    let comment = world
        .app
        .comment(SCOPE, &scratch(), world.issue, &text)
        .await
        .unwrap();
    let sent = world
        .fake
        .requests()
        .into_iter()
        .find(|request| request.method == Method::POST && request.path.contains("/comments"))
        .unwrap();
    assert_eq!(
        sent.path,
        format!("/repos/{SCRATCH}/issues/{}/comments", world.issue)
    );
    assert_eq!(
        sent.body.unwrap()["body"],
        "The host's line.\n\n```agent-output\n@\u{200B}octocat fixed #\u{200B}12.\n```\n"
    );
    let html = world.app.comment_html(&scratch(), &comment).await.unwrap();
    assert!(html.contains("octocat fixed"), "{html}");
    assert_eq!(links(&html), Vec::<&str>::new());
}

#[tokio::test]
async fn a_part_that_is_neutralised_alone_takes_no_fence() {
    let world = world();
    let text = Text::new("Host: ").neutralised("@octocat and GH-13");
    let comment = world
        .app
        .comment(SCOPE, &scratch(), world.issue, &text)
        .await
        .unwrap();
    let html = world.app.comment_html(&scratch(), &comment).await.unwrap();
    assert!(!html.contains("<pre"), "{html}");
    assert!(
        html.contains(&format!("@{ZERO_WIDTH_SPACE}octocat")),
        "{html}"
    );
    assert_eq!(links(&html), Vec::<&str>::new());
}

#[tokio::test]
async fn what_the_host_writes_is_not_encoded_and_a_live_mention_renders_as_one() {
    let world = world();
    let text = Text::new("cc @sapientpants on #1");
    let comment = world
        .app
        .comment(SCOPE, &scratch(), world.issue, &text)
        .await
        .unwrap();
    let html = world.app.comment_html(&scratch(), &comment).await.unwrap();
    assert_eq!(links(&html), ["user-mention", "issue-link"]);
}

#[tokio::test]
async fn a_value_that_the_encoder_would_change_is_found_as_it_was_before() {
    let world = world();
    for text in [
        Text::new("Host.\n").fenced(format!("env: {VALUE}\n"), 1024),
        Text::new("Host.\n").neutralised(format!("x{VALUE}x")),
        Text::new(format!("Host {VALUE}.")),
    ] {
        let error = world
            .app
            .comment(SCOPE, &scratch(), world.issue, &text)
            .await
            .unwrap_err();
        let surface = Surface::IssueComment {
            number: world.issue,
        };
        assert!(
            matches!(&error, Error::Credential { surface: found } if *found == surface),
            "{error:?}"
        );
        assert_eq!(error.failure(), Failure::Permanent);
        let report = error.to_string();
        assert!(report.contains(&format!("a comment on issue {}", world.issue)));
        assert!(
            !report.contains(VALUE) && !report.contains("madeup"),
            "{report}"
        );
        assert!(!format!("{error:?}").contains("madeup"));
    }
    assert_eq!(world.writes(), 0);
}

#[tokio::test]
async fn a_value_that_a_cap_would_cut_is_found_before_the_cap() {
    let world = world();
    let agent = format!("line one\n{VALUE}\n");
    let text = Text::new("Host.\n").fenced(&agent, 40);
    let error = world
        .app
        .comment(SCOPE, &scratch(), world.issue, &text)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Credential { .. }), "{error:?}");
    assert_eq!(world.writes(), 0);
}

#[tokio::test]
async fn a_text_that_agent_text_would_start_is_not_written() {
    let world = world();
    let text = Text::new("").fenced("agent", 1024);
    let error = world
        .app
        .comment(SCOPE, &scratch(), world.issue, &text)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("GH-5a") && matches!(error, Error::Invalid(_)),
        "{error}"
    );
    assert_eq!(world.writes(), 0);
}

#[tokio::test]
async fn a_comment_on_an_issue_that_is_not_there_is_a_404() {
    let world = world();
    let error = world
        .app
        .comment(SCOPE, &scratch(), world.issue + 1, &Text::new("Host."))
        .await
        .unwrap_err();
    assert!(
        matches!(error, Error::Status { status, .. } if status == StatusCode::NOT_FOUND),
        "{error:?}"
    );
    // D-63: the 404 that a cancel passes over.
    assert!(error.is_not_found());
}

#[tokio::test]
async fn an_installation_without_issues_write_is_refused_the_comment() {
    let world = world_with(&[("metadata", "read"), ("issues", "read")]);
    let error = world
        .app
        .comment(SCOPE, &scratch(), world.issue, &Text::new("Host."))
        .await
        .unwrap_err();
    assert!(
        matches!(error, Error::Status { status, ref message, .. }
            if status == StatusCode::FORBIDDEN && message == "Resource not accessible by integration"),
        "{error:?}"
    );
    assert!(!error.is_not_found());
}

#[tokio::test]
async fn a_comment_that_is_not_there_reads_back_as_an_error() {
    let world = world();
    let comment = world
        .app
        .comment(SCOPE, &scratch(), world.issue, &Text::new("Host."))
        .await
        .unwrap();
    let other = Comment {
        id: comment.id + 1000,
        node_id: "IC_kwDOnothere".to_owned(),
    };
    let error = world
        .app
        .comment_html(&scratch(), &other)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Query(_)), "{error:?}");
}

#[test]
fn links_names_the_class_of_each_link_that_github_rendered_live() {
    // Two links as GitHub rendered them in probe P-15, and a text that
    // names the classes without being a link.
    let html = concat!(
        r#"<p dir="auto"><a class="user-mention notranslate" href="https://github.com/sapientpants">@sapientpants</a> "#,
        r#"see <a class="issue-link js-issue-link" data-id="6520140509" href="https://github.com/sapientpants/sf-scratch/issues/12">#12</a> "#,
        r#"and class=&quot;issue-link&quot; user-mention</p>"#,
    );
    assert_eq!(links(html), ["user-mention", "issue-link"]);
    assert_eq!(links("<p>nothing</p>"), Vec::<&str>::new());
}

#[test]
fn the_debug_form_of_a_text_holds_none_of_it() {
    let text = Text::new(format!("Host {VALUE}")).fenced(VALUE, 1024);
    assert_eq!(format!("{text:?}"), "Text { parts: 2 }");
}
