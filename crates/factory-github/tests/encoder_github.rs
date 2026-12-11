//! The encoder of GH-5a against GitHub itself (19.4, probe P-15, D-46).
//!
//! It writes what the encoder makes of a mention, of each form of a
//! reference that GH-5a lists and of a character reference into a comment on
//! an issue of the scratch repository, as the scratch App, and reads the
//! comment back as `bodyHTML`. It fails where that HTML holds a
//! `user-mention` or an `issue-link`. The cases are written twice in the one
//! comment: neutralised alone, so that the zero-width spaces are what is
//! tried and not the fence, and as a comment carries agent text, fenced.
//!
//! It needs the key of the scratch App, so it is ignored: no step of the
//! set of DEV-2 runs it and no hosted runner does (DEV-7). A session
//! starts it in the development VM, from a development build, with
//! `xtask/dev-vm/encoder-github.sh <issue>` (DEV-4, BOOT-2). It reads the
//! App's id and key from the operator configuration of the VM's user,
//! `~/.config/sf/config.toml` (16.4), and the issue to comment on from
//! `SF_ENCODER_ISSUE`. It writes to the scratch repository alone.
//!
//! The references name issue 12 and pull request 47 of the scratch
//! repository, which P-15 saw referred to, and the mention names its owner:
//! GitHub links a reference only to what exists. Where a case is live, the
//! owner is notified and the target gains a cross-reference. So that the
//! test cannot pass for a target that is gone or for HTML that names its
//! links in another way, a first comment, the host's own text, refers to
//! both plainly, and the test asks that GitHub rendered two `issue-link`s
//! there. It names no account, so that it notifies no one.
//!
//! The App searches what it writes for the value of the token file of the
//! operator configuration, as every command that reads one does (SEC-13).

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use factory_core::config::OperatorConfig;
use factory_core::engine::RunId;
use factory_core::literal_scan::Scan;
use factory_github::app::{App, Repository};
use factory_github::gateway::{API, Backoff, Gateway, Priority, Scope};
use factory_github::key::AppKey;
use factory_github::text::Text;
use factory_github::timer::SystemTimer;
use factory_testkit::fake_github::links;

/// The run and the priority of the writes of these tests (GH-15).
const SCOPE: Scope = Scope::of(RunId(1), Priority::Transition);

/// The scratch repository, the only one that a development build writes to
/// (BOOT-2).
const SCRATCH: &str = "sapientpants/sf-scratch";

/// The variable that names the issue to comment on.
const ISSUE: &str = "SF_ENCODER_ISSUE";

/// The cap of the fenced part, which the cases fit well within.
const CAP: usize = 16 * 1024;

/// Each case: what it is, and the text. The references are each form of
/// GH-5a, and the character references each spelling of an `@` and a `#`
/// that P-15 saw live.
const CASES: [(&str, &str); 19] = [
    ("mention", "@sapientpants"),
    ("hash", "#12"),
    ("owner/repo#", "sapientpants/sf-scratch#12"),
    ("GH-", "GH-12"),
    ("gh-", "gh-12"),
    ("issue path", "sapientpants/sf-scratch/issues/12"),
    (
        "issue path with host",
        "github.com/sapientpants/sf-scratch/issues/12",
    ),
    (
        "issue URL",
        "https://github.com/sapientpants/sf-scratch/issues/12",
    ),
    ("pull path", "sapientpants/sf-scratch/pull/47"),
    (
        "pull path with host",
        "github.com/sapientpants/sf-scratch/pull/47",
    ),
    (
        "pull URL",
        "https://github.com/sapientpants/sf-scratch/pull/47",
    ),
    (
        "issue URL over HTTP",
        "http://github.com/sapientpants/sf-scratch/issues/12",
    ),
    ("capital hexadecimal @", "&#X40;sapientpants"),
    ("decimal @", "&#64;sapientpants"),
    ("hexadecimal @", "&#x40;sapientpants"),
    ("named @", "&commat;sapientpants"),
    ("decimal #", "&#35;12"),
    ("hexadecimal #", "&#x23;12"),
    ("named #", "&num;12"),
];

/// The App id, the key and the scan of the operator configuration of this
/// user.
fn scratch_app() -> (u64, AppKey, Scan) {
    let home = std::env::var_os("HOME").expect("HOME names the user's home");
    let path = std::path::Path::new(&home).join(".config/sf/config.toml");
    let bytes = std::fs::read(&path).expect("the operator configuration is there (16.4)");
    let config = OperatorConfig::parse(&bytes).unwrap();
    let github = config.github.expect("the configuration names `[github]`");
    let pem = std::fs::read(github.private_key_file.as_path()).expect("the key file is read");
    // The value is the file without the white space at its end (SEC-13).
    let scan = config
        .credentials
        .subscription_token_file
        .map_or_else(Scan::default, |file| {
            let token = std::fs::read_to_string(file.as_path()).expect("the token file is read");
            Scan::new([token.trim_end()]).unwrap()
        });
    (github.app_id, AppKey::from_pem(&pem).unwrap(), scan)
}

#[tokio::test]
#[ignore = "writes to the scratch repository as the scratch App; started in the development \
            VM by xtask/dev-vm/encoder-github.sh (19.4, DEV-7)"]
async fn no_mention_or_reference_that_the_encoder_wrote_is_live_on_github() {
    let issue: u64 = std::env::var(ISSUE)
        .ok()
        .and_then(|number| number.parse().ok())
        .expect("SF_ENCODER_ISSUE names an issue of the scratch repository");
    let (id, key, scan) = scratch_app();
    let gateway = Gateway::new(API, Arc::new(SystemTimer::default()), Backoff::DEFAULT).unwrap();
    let app = App::new(id, key, Arc::new(gateway), scan);
    let scratch = Repository::parse(SCRATCH).unwrap();

    let run = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let cases: String = CASES
        .iter()
        .map(|(name, text)| format!("{name}: {text} here\n"))
        .collect();
    let text = Text::new(format!(
        "The test of the encoder against GitHub (19.4), run {run}. Neutralised alone:\n\n"
    ))
    .neutralised(&cases)
    .host("\nFenced:\n\n")
    .fenced(&cases, CAP);

    let control = Text::new(format!(
        "The control of the test of the encoder against GitHub (19.4), run {run}: \
         #12 and https://github.com/sapientpants/sf-scratch/pull/47 are live."
    ));
    let comment = app.comment(SCOPE, &scratch, issue, &control).await.unwrap();
    let html = app.comment_html(&scratch, &comment).await.unwrap();
    println!(
        "control, comment {} on {SCRATCH}#{issue}:\n{html}\n",
        comment.id
    );
    assert_eq!(links(&html), ["issue-link", "issue-link"], "{html}");

    let comment = app.comment(SCOPE, &scratch, issue, &text).await.unwrap();
    let html = app.comment_html(&scratch, &comment).await.unwrap();
    println!(
        "comment {} on {SCRATCH}#{issue}, as App {id}:\n{html}",
        comment.id
    );
    assert!(
        html.contains(&format!("run {run}")),
        "another comment was read"
    );
    // The neutralised cases are text before the fenced block, which GitHub
    // also copies into an attribute: neither part passes for a reason other
    // than the encoder's.
    let block = ["<div", "<pre"]
        .iter()
        .filter_map(|start| html.find(start))
        .min()
        .expect("the fenced part is a block");
    assert!(html[..block].contains("issue URL: https:"), "{html}");
    assert!(html[block..].contains("issue URL: https:"), "{html}");
    assert_eq!(links(&html), Vec::<&str>::new(), "{html}");
}
