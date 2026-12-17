//! The Git transport of `fake-github` with real `git` (19.4): a fetch needs
//! no credential, a push needs an installation token of the repository that
//! may write to its contents, which git takes from its credential helper,
//! and a push that a test refuses meets the lines that the test gave. A push
//! moves the branch that the REST API reads.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use factory_github::gateway::{Auth, Backoff, Class, Content, Gateway, Priority, Request, Scope};
use factory_github::key::AppKey;
use factory_proc::{Command, Line};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Credential, FakeGitHub};
use factory_testkit::timer::FakeTimer;
use serde_json::{Value, json};

/// The class of a mutation that these tests send through the gateway
/// themselves; nothing in M1 reads it (GH-15, GH-16).
const CLASS: Class = Scope::none(Priority::Transition).class(Content::None);

const APP: u64 = 1;
const SCRATCH: &str = "sapientpants/sf-scratch";

/// The `git` of the test process's `PATH`.
fn git_program() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .unwrap()
}

/// What git printed on stdout and stderr, and whether it succeeded.
struct Ran {
    ok: bool,
    stdout: String,
    stderr: String,
}

/// Runs git with `args` in `dir`, with an identity and no prompt.
async fn git(dir: &Path, args: &[&str]) -> Ran {
    let mut command = Command::new(git_program());
    command
        .args(args)
        .current_dir(dir)
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/nonexistent")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid");
    let (reader, writer) = tokio::io::duplex(1 << 16);
    let mut process = command.spawn(writer).await.unwrap();
    let mut stdout = String::new();
    while let Some(line) = process.next_line().await.unwrap() {
        if let Line::Text(text) = line {
            stdout.push_str(&text);
            stdout.push('\n');
        }
    }
    let ok = process.wait().await.unwrap().success();
    drop(process);
    let mut stderr = String::new();
    tokio::io::AsyncReadExt::read_to_string(&mut tokio::io::BufReader::new(reader), &mut stderr)
        .await
        .unwrap();
    Ran { ok, stdout, stderr }
}

struct World {
    fake: FakeGitHub,
    key: AppKey,
    gateway: Gateway,
    dir: PathBuf,
    /// A work tree with one commit more than the bare repository's.
    work: PathBuf,
    url: String,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn world(tag: &str) -> World {
    let dir = std::env::temp_dir().join(format!("fake-git-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    assert!(
        git(
            &dir,
            &["init", "-q", "--bare", "-b", "main", "upstream.git"]
        )
        .await
        .ok
    );
    assert!(git(&work, &["init", "-q", "-b", "main"]).await.ok);
    std::fs::write(work.join("a"), "1\n").unwrap();
    assert!(git(&work, &["add", "a"]).await.ok);
    assert!(git(&work, &["commit", "-q", "-m", "one"]).await.ok);
    let bare = dir.join("upstream.git");
    assert!(
        git(&work, &["push", "-q", bare.to_str().unwrap(), "main"])
            .await
            .ok
    );
    std::fs::write(work.join("a"), "2\n").unwrap();
    assert!(git(&work, &["commit", "-q", "-am", "two"]).await.ok);

    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    fake.add_app(APP, "app-a", &key, &[]);
    fake.attach_git(SCRATCH, &bare);
    let gateway =
        Gateway::new(fake.url(), Arc::new(FakeTimer::new(0.0)), Backoff::DEFAULT).unwrap();
    let url = format!("{}/{SCRATCH}.git", fake.url());
    World {
        key: AppKey::from_pem(key.private_pem.as_bytes()).unwrap(),
        fake,
        gateway,
        dir,
        work,
        url,
    }
}

impl World {
    /// A token of a new installation on the scratch repository that grants
    /// `contents` at `level`.
    async fn token(&self, level: &str) -> String {
        let installation = self.fake.install(APP, &[SCRATCH], &[("contents", level)]);
        let jwt = Auth::Bearer(self.key.jwt(APP, self.fake.now()).unwrap());
        let path = format!("/app/installations/{installation}/access_tokens");
        let response = tokio::time::timeout(
            Duration::from_secs(5),
            self.gateway
                .send(&Request::post(path, jwt, json!({}), CLASS)),
        )
        .await
        .unwrap()
        .unwrap();
        let minted: Value = serde_json::from_slice(&response.body).unwrap();
        minted["token"].as_str().unwrap().to_owned()
    }

    /// Pushes the work tree's head to `branch`, offering `token` through a
    /// helper where there is one.
    async fn push(&self, token: Option<&str>, branch: &str) -> Ran {
        let helper = token.map(|token| {
            format!("credential.helper=!f() {{ echo username=x-access-token; echo password={token}; }}; f")
        });
        let refspec = format!("HEAD:refs/heads/{branch}");
        let mut args = vec!["-c", "credential.helper="];
        if let Some(helper) = &helper {
            args.extend(["-c", helper]);
        }
        args.extend(["push", "--porcelain", &self.url, &refspec]);
        git(&self.work, &args).await
    }

    async fn head(&self) -> String {
        git(&self.work, &["rev-parse", "HEAD"])
            .await
            .stdout
            .trim()
            .to_owned()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fetch_needs_no_credential() {
    let world = world("fetch").await;

    let listed = git(&world.dir, &["ls-remote", &world.url]).await;
    assert!(listed.ok, "{}", listed.stderr);
    assert!(
        listed.stdout.contains("\trefs/heads/main"),
        "{}",
        listed.stdout
    );
    let fetched = git(&world.dir, &["clone", "-q", &world.url, "clone"]).await;
    assert!(fetched.ok, "{}", fetched.stderr);
    assert_eq!(
        std::fs::read_to_string(world.dir.join("clone/a")).unwrap(),
        "1\n"
    );
    assert!(
        world
            .fake
            .requests()
            .iter()
            .all(|request| request.credential == Credential::None)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_needs_a_token_that_may_write_and_moves_the_branch() {
    let world = world("push").await;

    let without = world.push(None, "factory/issue-1").await;
    assert!(!without.ok);
    let reader = world.token("read").await;
    let read_only = world.push(Some(&reader), "factory/issue-1").await;
    assert!(!read_only.ok);
    assert!(read_only.stderr.contains("403"), "{}", read_only.stderr);
    assert_eq!(world.fake.branch(SCRATCH, "factory/issue-1"), None);

    let writer = world.token("write").await;
    let pushed = world.push(Some(&writer), "factory/issue-1").await;
    assert!(pushed.ok, "{}", pushed.stderr);
    assert_eq!(
        world.fake.branch(SCRATCH, "factory/issue-1"),
        Some(world.head().await)
    );
    let pushes: Vec<_> = world
        .fake
        .requests()
        .into_iter()
        .filter(|request| request.path.ends_with("/git-receive-pack"))
        .collect();
    assert_eq!(pushes.len(), 1, "{pushes:?}");
    assert_eq!(pushes[0].credential, Credential::Token);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_push_prints_the_lines_of_the_test_once() {
    let world = world("refuse").await;
    let writer = world.token("write").await;
    let rule = "GH013: Repository rule violations found for refs/heads/factory/issue-1.";
    world
        .fake
        .refuse_push(SCRATCH, &[rule, "- Cannot update this protected ref."])
        .unwrap();

    let refused = world.push(Some(&writer), "factory/issue-1").await;

    assert!(!refused.ok);
    assert!(
        refused.stderr.contains(&format!("remote: {rule}")),
        "{}",
        refused.stderr
    );
    assert!(
        refused
            .stderr
            .contains("remote: - Cannot update this protected ref."),
        "{}",
        refused.stderr
    );
    assert!(
        refused.stdout.contains("[remote rejected]"),
        "{}",
        refused.stdout
    );
    assert_eq!(world.fake.branch(SCRATCH, "factory/issue-1"), None);
    let again = world.push(Some(&writer), "factory/issue-1").await;
    assert!(again.ok, "{}", again.stderr);
}

/// Where the branches live in a bare repository, `git/matching-refs` lists
/// those of its loose refs and of its `packed-refs` whose names start with
/// the prefix, a loose ref over a packed one of its name (8.4, P-1).
#[tokio::test(flavor = "multi_thread")]
async fn the_matching_refs_of_a_bare_repository_are_its_loose_and_packed_branches() {
    let world = world("matching").await;
    let bare = world.dir.join("upstream.git");
    let bare_path = bare.to_str().unwrap();
    let first = git(&bare, &["rev-parse", "main"])
        .await
        .stdout
        .trim()
        .to_owned();
    let second = world.head().await;
    for branch in ["factory/issue-3", "factory/issue-40", "factory/other"] {
        let refspec = format!("HEAD~1:refs/heads/{branch}");
        assert!(
            git(&world.work, &["push", "-q", bare_path, &refspec])
                .await
                .ok
        );
    }
    assert!(git(&bare, &["pack-refs", "--all"]).await.ok);
    // A loose ref over the packed one of its name, and one only loose.
    for branch in ["factory/issue-40", "factory/issue-7"] {
        let refspec = format!("HEAD:refs/heads/{branch}");
        assert!(
            git(&world.work, &["push", "-q", bare_path, &refspec])
                .await
                .ok
        );
    }
    let token = world.token("read").await;

    let response = world
        .gateway
        .send(&Request::get(
            format!("/repos/{SCRATCH}/git/matching-refs/heads/factory/issue-"),
            Auth::Bearer(token),
        ))
        .await
        .unwrap();

    let listed: Vec<(String, String)> = serde_json::from_slice::<Value>(&response.body)
        .unwrap()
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
    let named = |branch: &str, sha: &str| (format!("refs/heads/{branch}"), sha.to_owned());
    assert_eq!(
        listed,
        [
            named("factory/issue-3", &first),
            named("factory/issue-40", &second),
            named("factory/issue-7", &second),
        ]
    );
}
