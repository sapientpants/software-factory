//! The comments of `fake-github`: written as the App's bot account, and
//! rendered as `bodyHTML` as GitHub rendered the cases of probe P-15 in a
//! comment (`docs/research/probes.md`). Each text is the host's own, so
//! that it reaches the fake as it is written here.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;

use factory_core::engine::RunId;
use factory_core::literal_scan::Scan;
use factory_core::readiness::AccountKind;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Backoff, Gateway, Priority, Scope};
use factory_github::key::AppKey;
use factory_github::text::Text;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, FakeGitHub, links};
use factory_testkit::timer::FakeTimer;
use http::Method;

/// The run and the priority of the writes of these tests (GH-15).
const SCOPE: Scope = Scope::of(RunId(1), Priority::Transition);

const SCRATCH: &str = "sapientpants/sf-scratch";

/// U+200B.
const Z: &str = "\u{200B}";

struct World {
    fake: FakeGitHub,
    app: App,
    issue: u64,
}

fn world() -> World {
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    fake.add_app(1, "app-a", &key, &[]);
    fake.install(1, &[SCRATCH], &[("issues", "write")]);
    let backoff = Backoff {
        attempts: 1,
        ..Backoff::DEFAULT
    };
    let gateway = Gateway::new(fake.url(), Arc::new(FakeTimer::new(0.0)), backoff).unwrap();
    let pem = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    let operator = Actor::user("sapientpants", 305_936);
    let issue = fake.open_issue(SCRATCH, Some(&operator), "Title", "Body.");
    World {
        fake,
        app: App::new(1, pem, Arc::new(gateway), Scan::default()),
        issue,
    }
}

impl World {
    /// The HTML of a comment whose body is `body`.
    async fn html(&self, body: &str) -> String {
        let scratch = Repository::parse(SCRATCH).unwrap();
        let comment = self
            .app
            .comment(SCOPE, &scratch, self.issue, &Text::new(body))
            .await
            .unwrap();
        self.app.comment_html(&scratch, &comment).await.unwrap()
    }

    /// The live links of a comment whose body is `body`.
    async fn links(&self, body: &str) -> Vec<&'static str> {
        links(&self.html(body).await)
    }
}

/// The six lines of P-15, with `at` after each `@`, `hash` after each `#`
/// and the hyphen of `GH-`, and `colon` after the colon of the scheme.
fn lines(at: &str, hash: &str, colon: &str) -> String {
    format!(
        "mention: @{at}sapientpants wrote this.\n\
         hash: see #{hash}12 for the first.\n\
         gh: see GH-{hash}13 for the second.\n\
         full: see sapientpants/sf-scratch#{hash}14 for the third.\n\
         url: see https:{colon}//github.com/sapientpants/sf-scratch/issues/15 for the fourth.\n\
         close: Fixes #{hash}17."
    )
}

const LIVE: [&str; 6] = [
    "user-mention",
    "issue-link",
    "issue-link",
    "issue-link",
    "issue-link",
    "issue-link",
];

#[tokio::test]
async fn the_plain_lines_of_p15_are_live() {
    let world = world();
    assert_eq!(world.links(&lines("", "", "")).await, LIVE);
}

#[tokio::test]
async fn a_zero_width_space_stops_all_but_the_url_broken_after_its_scheme() {
    let world = world();
    assert_eq!(world.links(&lines(Z, Z, Z)).await, ["issue-link"]);
}

#[tokio::test]
async fn a_fence_stops_everything_and_its_text_shows_as_written() {
    let world = world();
    let html = world
        .html(&format!("Host.\n```text\n{}\n```", lines("", "", "")))
        .await;
    assert!(links(&html).is_empty(), "{html}");
    assert!(html.contains("<pre lang=\"text\""), "{html}");
    assert!(
        html.contains("mention: @sapientpants wrote this."),
        "{html}"
    );
}

#[tokio::test]
async fn a_fence_that_the_text_ends_leaves_the_rest_live_and_a_longer_one_does_not() {
    let world = world();
    let text = "```\n```\n@sapientpants and #106\n```";
    assert_eq!(world.links(text).await, ["user-mention", "issue-link"]);
    let longer = "````\n```\n@sapientpants and #106\n````";
    assert!(world.links(longer).await.is_empty());
}

#[tokio::test]
async fn a_backslash_escape_and_a_character_reference_stop_nothing() {
    let world = world();
    let backslash = "mention: \\@sapientpants wrote this.\n\
         hash: see \\#12 for the first.\n\
         gh: see GH\\-13 for the second.\n\
         full: see sapientpants/sf-scratch\\#14 for the third.\n\
         url: see https\\://github.com/sapientpants/sf-scratch/issues/15 for the fourth.\n\
         close: Fixes \\#17.";
    assert_eq!(world.links(backslash).await, LIVE);
    let entity = "mention: &#64;sapientpants wrote this.\n\
         hash: see &#35;12 for the first.\n\
         gh: see GH&#45;13 for the second.\n\
         full: see sapientpants/sf-scratch&#35;14 for the third.\n\
         url: see https&#58;//github.com/sapientpants/sf-scratch/issues/15 for the fourth.\n\
         close: Fixes &#35;17.";
    assert_eq!(world.links(entity).await, LIVE);
}

#[tokio::test]
async fn the_other_spellings_of_p15_are_live_where_it_saw_them_live() {
    let world = world();
    let cases = [
        ("github.com/sapientpants/sf-scratch/issues/80", true),
        ("sapientpants/sf-scratch/issues/81", true),
        ("gh-85", true),
        ("https://github.com/sapientpants/sf-scratch/pull/47", true),
        (
            &format!("https://github.com/sapientpants/sf-scratch/issues/{Z}82"),
            false,
        ),
        (
            &format!("https://github.com/sapientpants/sf-scratch/{Z}issues/83"),
            false,
        ),
        (
            &format!("https://github.com/{Z}sapientpants/sf-scratch/issues/84"),
            false,
        ),
        (
            &format!("https:{Z}//github.com/sapientpants/sf-scratch/issues/{Z}97"),
            false,
        ),
    ];
    for (text, live) in cases {
        let found = world.links(&format!("see {text} here")).await;
        let expected: &[&str] = if live { &["issue-link"] } else { &[] };
        assert_eq!(found, expected, "{text}");
    }
}

#[tokio::test]
async fn the_character_references_of_p15_are_live_where_it_saw_them_live() {
    let world = world();
    let cases = [
        ("&#x40;sapientpants", &["user-mention"][..]),
        ("&commat;sapientpants", &["user-mention"]),
        ("&num;100", &["issue-link"]),
        ("&#x23;101", &["issue-link"]),
        ("&amp;#105;", &["issue-link"]),
        (&format!("&{Z}#x40;sapientpants"), &[]),
        (&format!("&{Z}commat;sapientpants"), &[]),
        (&format!("&{Z}num;102"), &[]),
        (&format!("&{Z}#x23;103"), &[]),
        (&format!("&{Z}#{Z}64;sapientpants"), &[]),
        (&format!("&{Z}#{Z}35;104"), &[]),
        ("\n```\n&#64;sapientpants &#x40;sapientpants\n```\n", &[]),
    ];
    for (text, expected) in cases {
        assert_eq!(
            world.links(&format!("x {text} y")).await,
            expected,
            "{text}"
        );
    }
}

#[tokio::test]
async fn a_mention_or_a_reference_inside_a_word_is_none() {
    let world = world();
    for text in [
        "mail@example.com",
        "issue#12",
        "abcGH-13",
        "a_#12",
        "@-start",
        "# 12",
    ] {
        assert!(world.links(text).await.is_empty(), "{text}");
    }
}

#[tokio::test]
async fn the_html_escapes_the_text_and_keeps_its_paragraphs() {
    let world = world();
    let html = world
        .html("a <b> & \"c\"\r\nd\n\n\ne &unknown; &#xZZ; &#x;")
        .await;
    assert_eq!(
        html,
        "<p dir=\"auto\">a &lt;b&gt; &amp; &quot;c&quot;\nd</p>\n\
         <p dir=\"auto\">e &amp;unknown; &amp;#xZZ; &amp;#x;</p>"
    );
}

#[tokio::test]
async fn a_link_names_its_address_and_a_url_that_is_no_reference_has_no_class() {
    let world = world();
    let html = world
        .html("@octo-cat, sapientpants/other#3 and https://example.com/a/b/issues/4.")
        .await;
    assert_eq!(
        html,
        "<p dir=\"auto\"><a class=\"user-mention notranslate\" href=\"https://github.com/octo-cat\">@octo-cat</a>, \
         <a class=\"issue-link js-issue-link\" href=\"https://github.com/sapientpants/other/issues/3\">sapientpants/other#3</a> \
         and <a href=\"https://example.com/a/b/issues/4\">https://example.com/a/b/issues/4</a>.</p>"
    );
    let html = world.html("GH-7 and #8").await;
    assert!(
        html.contains("href=\"https://github.com/sapientpants/sf-scratch/issues/7\">GH-7</a>")
            && html.contains("href=\"https://github.com/sapientpants/sf-scratch/issues/8\">#8</a>"),
        "{html}"
    );
}

#[tokio::test]
async fn a_comment_is_written_by_the_apps_bot_and_read_with_its_issue() {
    let world = world();
    world.html("Host.").await;
    let written = world
        .fake
        .requests()
        .into_iter()
        .filter(|request| request.method == Method::POST && request.path.ends_with("/comments"))
        .count();
    assert_eq!(written, 1);
    let scratch = Repository::parse(SCRATCH).unwrap();
    let read = world.app.read_issue(&scratch, world.issue).await.unwrap();
    let comment = &read.comments.read[0];
    let author = comment.author.as_ref().unwrap();
    assert_eq!(comment.body, "Host.");
    assert_eq!(
        (author.kind, author.login.as_str(), author.id),
        (
            AccountKind::Bot,
            "app-a",
            Some(world.fake.bot(1).unwrap().id())
        )
    );
}

#[tokio::test]
async fn a_reference_of_the_html_is_decoded_and_written_again_as_one() {
    let world = world();
    assert_eq!(
        world.html("&lt;&gt;&amp;&quot; &#+64;sapientpants").await,
        "<p dir=\"auto\">&lt;&gt;&amp;&quot; &amp;#+64;sapientpants</p>"
    );
}

#[tokio::test]
async fn a_path_without_an_owner_or_a_repository_and_a_word_like_gh_are_no_reference() {
    let world = world();
    for text in [
        "/sf-scratch/issues/12",
        "sapientpants//issues/12",
        "gx-13",
        "gh-x13",
    ] {
        assert!(
            world.links(&format!("a {text} b")).await.is_empty(),
            "{text}"
        );
    }
}

#[tokio::test]
async fn a_path_links_to_its_issue_and_a_url_with_more_after_its_reference_is_one() {
    let world = world();
    let html = world
        .html(
            "sapientpants/sf-scratch/issues/81 and \
             https://github.com/sapientpants/sf-scratch/pull/47/files",
        )
        .await;
    assert_eq!(
        html,
        "<p dir=\"auto\"><a class=\"issue-link js-issue-link\" \
         href=\"https://github.com/sapientpants/sf-scratch/issues/81\">sapientpants/sf-scratch/issues/81</a> \
         and <a class=\"issue-link js-issue-link\" \
         href=\"https://github.com/sapientpants/sf-scratch/pull/47/files\">https://github.com/sapientpants/sf-scratch/pull/47/files</a></p>"
    );
}

/// A test rewrites a comment as its author's edit would (8.4), and leaves
/// every other comment alone.
#[tokio::test]
async fn a_rewritten_comment_holds_its_new_body() {
    let world = world();
    let scratch = Repository::parse(SCRATCH).unwrap();
    for body in ["One.", "Two."] {
        world
            .app
            .comment(SCOPE, &scratch, world.issue, &Text::new(body))
            .await
            .unwrap();
    }
    let id = world.fake.comments(SCRATCH, world.issue)[0].id;

    world.fake.rewrite_comment(SCRATCH, id, "Edited.");

    let bodies: Vec<String> = world
        .fake
        .comments(SCRATCH, world.issue)
        .into_iter()
        .map(|comment| comment.body)
        .collect();
    assert_eq!(bodies, ["Edited.", "Two."]);
}
