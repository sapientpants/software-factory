//! The reads of a default-branch commit against `fake-github` (INV-10): the
//! head is read once, and the policy and the toolchain file at that commit,
//! from the Git data API and never from a work tree.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;

use factory_core::base_tree;
use factory_core::engine::{RepoId, Sha};
use factory_core::instructions::{self, AgentsMdError};
use factory_core::literal_scan::Scan;
use factory_core::policy::EcosystemName;
use factory_github::app::{App, Repository};
use factory_github::commit::PolicyFault;
use factory_github::gateway::{Backoff, Error, Gateway};
use factory_github::key::AppKey;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Credential, Entry, FakeGitHub};
use factory_testkit::timer::FakeTimer;
use http::Method;
use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";

const POLICY: &[u8] = b"schema_version = 1\necosystem = \"rust\"\n\
    [models]\nimplement = { id = \"claude-opus-5-5\", effort = \"medium\" }\n\
    [verify]\ncommands = [\"make test\"]\n\
    [tools]\nnextest = \"0.9.105\"\n";

const TOOLCHAIN: &[u8] = b"[toolchain]\nchannel = \"1.100.0\"\n";

/// An `AGENTS.md` that the instruction set can start from (AG-2b).
const AGENTS: &[u8] = b"# Agents\n";

/// The toolchain file of the policy's ecosystem.
fn toolchain_file() -> &'static str {
    EcosystemName::Rust.ecosystem().toolchain_file()
}

fn world() -> (FakeGitHub, App) {
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    fake.add_app(APP, "sf-scratch-app", &key, &[]);
    fake.install(APP, &[SCRATCH], &[]);
    let gateway =
        Gateway::new(fake.url(), Arc::new(FakeTimer::new(0.5)), Backoff::DEFAULT).unwrap();
    let key = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    let app = App::new(APP, key, Arc::new(gateway), Scan::default());
    (fake, app)
}

fn scratch() -> Repository {
    Repository::parse(SCRATCH).unwrap()
}

/// The paths of the requests made with an installation token.
fn reads(fake: &FakeGitHub) -> Vec<String> {
    fake.requests()
        .into_iter()
        .filter(|request| request.credential == Credential::Token)
        .map(|request| {
            assert_eq!(request.method, Method::GET, "{request:?}");
            request.path
        })
        .collect()
}

#[tokio::test]
async fn the_head_is_read_once_and_the_files_at_that_commit() {
    let (fake, app) = world();
    let first = fake.commit(
        SCRATCH,
        &[
            ("AGENTS.md", Entry::File(AGENTS)),
            (".factory/policy.toml", Entry::File(POLICY)),
            (toolchain_file(), Entry::File(TOOLCHAIN)),
        ],
    );
    let head = app.default_head(&scratch()).await.unwrap();
    assert_eq!(head, Sha(first.clone()));

    // A later commit to the branch changes nothing of what is read at the
    // head that was read.
    fake.commit(SCRATCH, &[(".factory/policy.toml", Entry::File(b"x"))]);
    let at = app.policy_at(&scratch(), &head).await.unwrap();
    assert_eq!(at.commit, head);
    let governing = at.read.unwrap();
    assert_eq!(
        governing.policy.models.implement.unwrap().id,
        "claude-opus-5-5"
    );
    assert_eq!(governing.toolchain_file, Ok(Some(TOOLCHAIN.to_vec())));

    let reads = reads(&fake);
    let heads: Vec<_> = reads
        .iter()
        .filter(|path| path.contains("/git/ref/"))
        .collect();
    assert_eq!(heads, [&format!("/repos/{SCRATCH}/git/ref/heads/main")]);
    assert_eq!(reads[0], format!("/repos/{SCRATCH}"));
    // Every read of a tree or a blob is at the commit that was read, or
    // below it.
    assert_eq!(reads[2], format!("/repos/{SCRATCH}/git/trees/{first}"));
    assert!(
        reads[2..]
            .iter()
            .all(|path| path.contains("/git/trees/") || path.contains("/git/blobs/")),
        "{reads:?}"
    );
}

#[tokio::test]
async fn the_head_of_a_default_branch_of_another_name() {
    let (fake, app) = world();
    fake.set_default_branch(SCRATCH, "trunk/v1");
    let sha = fake.commit(SCRATCH, &[("a", Entry::File(b"a"))]);
    assert_eq!(app.default_head(&scratch()).await.unwrap(), Sha(sha));
    assert!(
        reads(&fake).contains(&format!("/repos/{SCRATCH}/git/ref/heads/trunk/v1")),
        "{:?}",
        reads(&fake)
    );
}

#[tokio::test]
async fn a_tree_without_a_toolchain_file_names_none() {
    let (fake, app) = world();
    let sha = fake.commit(
        SCRATCH,
        &[
            ("AGENTS.md", Entry::File(AGENTS)),
            (".factory/policy.toml", Entry::File(POLICY)),
        ],
    );
    let at = app.policy_at(&scratch(), &Sha(sha)).await.unwrap();
    assert_eq!(at.read.unwrap().toolchain_file, Ok(None));
}

#[tokio::test]
async fn a_toolchain_file_that_is_a_link_is_not_followed() {
    let (fake, app) = world();
    let sha = fake.commit(
        SCRATCH,
        &[
            ("AGENTS.md", Entry::File(AGENTS)),
            (".factory/policy.toml", Entry::File(POLICY)),
            ("toolchain", Entry::File(TOOLCHAIN)),
            (toolchain_file(), Entry::Link("toolchain")),
        ],
    );
    let at = app.policy_at(&scratch(), &Sha(sha)).await.unwrap();
    let error = at.read.unwrap().toolchain_file.unwrap_err();
    assert_eq!(error.file, toolchain_file());
    assert_eq!(
        error.problem,
        format!(
            "it is no regular file: `{}` has the mode 120000",
            toolchain_file()
        )
    );
}

#[tokio::test]
async fn an_executable_policy_is_a_regular_file() {
    let (fake, app) = world();
    let sha = fake.commit(
        SCRATCH,
        &[
            ("AGENTS.md", Entry::Executable(AGENTS)),
            (".factory/policy.toml", Entry::Executable(POLICY)),
        ],
    );
    let at = app.policy_at(&scratch(), &Sha(sha)).await.unwrap();
    assert!(at.read.is_ok(), "{at:?}");
}

#[tokio::test]
async fn a_commit_without_a_valid_policy_holds_none_and_no_toolchain_is_read() {
    let (fake, app) = world();
    let cases: [(&[(&str, Entry<'_>)], &str); 5] = [
        (
            &[(toolchain_file(), Entry::File(TOOLCHAIN))],
            "the commit holds no `.factory/policy.toml`",
        ),
        (
            &[(".factory/other.toml", Entry::File(POLICY))],
            "the commit holds no `.factory/policy.toml`",
        ),
        (
            &[(".factory", Entry::Link("elsewhere"))],
            "`.factory/policy.toml` is no regular file at the commit: `.factory` has the mode 120000",
        ),
        (
            &[(".factory/policy.toml", Entry::Link("../policy.toml"))],
            "`.factory/policy.toml` is no regular file at the commit: \
             `.factory/policy.toml` has the mode 120000",
        ),
        (
            &[(".factory/policy.toml", Entry::File(b"schema_version = 2\n"))],
            "`.factory/policy.toml` is invalid: ",
        ),
    ];
    for (files, text) in cases {
        let mut files = files.to_vec();
        files.push((toolchain_file(), Entry::File(TOOLCHAIN)));
        let sha = fake.commit(SCRATCH, &files);
        let before = reads(&fake).len();
        let at = app.policy_at(&scratch(), &Sha(sha)).await.unwrap();
        let fault = at.read.unwrap_err();
        assert!(fault.to_string().starts_with(text), "{fault}");
        // The toolchain file is not read where there is no policy.
        let blobs = reads(&fake)[before..]
            .iter()
            .filter(|path| path.contains("/git/blobs/"))
            .count();
        assert!(blobs <= 1, "{:?}", &reads(&fake)[before..]);
    }

    let sha = fake.commit(SCRATCH, &[(".factory/policy.toml", Entry::Submodule)]);
    let at = app.policy_at(&scratch(), &Sha(sha)).await.unwrap();
    assert_eq!(
        at.read.unwrap_err(),
        PolicyFault::NotAFile {
            entry: ".factory/policy.toml".to_owned(),
            mode: "160000".to_owned()
        }
    );
}

/// AG-2b, 16.3: a valid policy beside an `AGENTS.md` that the instruction
/// set cannot start from holds no policy, and no toolchain file is read. The
/// blob of an `AGENTS.md` over the cap is not read.
#[tokio::test]
async fn a_policy_beside_an_agents_md_that_the_set_cannot_start_from_holds_none() {
    let (fake, app) = world();
    let over = vec![b'a'; usize::try_from(instructions::FILE_CAP).unwrap() + 1];
    let cases: [(Option<Entry<'_>>, AgentsMdError, usize); 5] = [
        (None, AgentsMdError::Missing, 0),
        (
            Some(Entry::Link("README.md")),
            AgentsMdError::NotRegularFile,
            0,
        ),
        (Some(Entry::Submodule), AgentsMdError::NotRegularFile, 0),
        (
            Some(Entry::File(&over)),
            AgentsMdError::OverCap {
                size: instructions::FILE_CAP + 1,
            },
            0,
        ),
        (
            Some(Entry::File(b"# Agents\n\xff\n")),
            AgentsMdError::NotUtf8 { offset: 9 },
            1,
        ),
    ];
    for (agents, error, read) in cases {
        let mut files = vec![
            (".factory/policy.toml", Entry::File(POLICY)),
            (toolchain_file(), Entry::File(TOOLCHAIN)),
        ];
        files.extend(agents.map(|entry| ("AGENTS.md", entry)));
        let sha = fake.commit(SCRATCH, &files);
        let before = reads(&fake).len();
        let at = app.policy_at(&scratch(), &Sha(sha)).await.unwrap();
        assert_eq!(at.read, Err(PolicyFault::AgentsMd(error)));
        // The policy's blob, and that of `AGENTS.md` where it is read.
        let blobs = reads(&fake)[before..]
            .iter()
            .filter(|path| path.contains("/git/blobs/"))
            .count();
        assert_eq!(blobs, 1 + read, "{:?}", &reads(&fake)[before..]);
    }
    let fault = PolicyFault::AgentsMd(AgentsMdError::Missing).to_string();
    assert_eq!(
        fault,
        "the policy is invalid: the tree holds no `AGENTS.md` at its root (AG-2b)"
    );
}

#[tokio::test]
async fn a_repository_without_a_commit_or_without_the_app_is_an_error() {
    let (_fake, app) = world();
    assert!(app.default_head(&scratch()).await.is_err());
    let elsewhere = Repository::parse("sapientpants/software-factory").unwrap();
    assert!(app.default_head(&elsewhere).await.is_err());
    let missing = Sha("0".repeat(40));
    assert!(app.policy_at(&scratch(), &missing).await.is_err());
}

// What is not read: answers that GitHub did not give in P-47.

/// An App at a server that answers each path of `answers` with its value,
/// beside those of App authentication.
async fn mocked(answers: &[(&'static str, Value)]) -> (MockServer, App) {
    let server = MockServer::start().await;
    let authentication = [
        (
            "/repos/sapientpants/sf-scratch/installation",
            json!({ "id": 1, "permissions": {} }),
        ),
        (
            "/app/installations/1/access_tokens",
            json!({ "token": "t", "expires_at": "2099-01-01T00:00:00Z" }),
        ),
    ];
    for (at, answer) in authentication.iter().chain(answers) {
        Mock::given(path(*at))
            .respond_with(ResponseTemplate::new(200).set_body_json(answer))
            .mount(&server)
            .await;
    }
    let gateway = Gateway::new(
        &server.uri(),
        Arc::new(FakeTimer::new(0.5)),
        Backoff::DEFAULT,
    )
    .unwrap();
    let key = AppKey::from_pem(MadeUpKey::generate().private_pem.as_bytes()).unwrap();
    (
        server,
        App::new(APP, key, Arc::new(gateway), Scan::default()),
    )
}

const REPO: &str = "/repos/sapientpants/sf-scratch";

#[tokio::test]
async fn a_head_that_is_no_commit_is_not_read() {
    let (_server, app) = mocked(&[
        (REPO, json!({ "default_branch": "main" })),
        (
            "/repos/sapientpants/sf-scratch/git/ref/heads/main",
            json!({ "object": { "sha": "a", "type": "tag" } }),
        ),
    ])
    .await;
    let error = app.default_head(&scratch()).await.unwrap_err();
    assert!(matches!(error, Error::Invalid(_)), "{error:?}");
}

#[tokio::test]
async fn a_branch_name_is_escaped_in_the_path_of_its_ref() {
    let (server, app) = mocked(&[
        (REPO, json!({ "default_branch": "dev #1" })),
        (
            "/repos/sapientpants/sf-scratch/git/ref/heads/dev%20%231",
            json!({ "object": { "sha": "a", "type": "commit" } }),
        ),
    ])
    .await;
    assert_eq!(
        app.default_head(&scratch()).await.unwrap(),
        Sha("a".to_owned())
    );
    let asked: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| request.url.path().to_owned())
        .collect();
    assert!(
        asked.iter().any(|at| at.ends_with("/heads/dev%20%231")),
        "{asked:?}"
    );
}

/// AG-2b: where the tree gives no size for `AGENTS.md`, its blob is read
/// for it, and one over the cap holds no policy.
#[tokio::test]
async fn an_agents_md_without_a_size_in_the_tree_is_read_for_its_size() {
    use base64::Engine as _;
    let policy = json!({ "path": ".factory", "mode": "040000", "type": "tree", "sha": "f" });
    let file = json!({ "path": "policy.toml", "mode": "100644", "type": "blob", "sha": "b" });
    let agents = json!({ "path": "AGENTS.md", "mode": "100644", "type": "blob", "sha": "a" });
    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let over = vec![b'a'; usize::try_from(instructions::FILE_CAP).unwrap() + 1];
    for (bytes, read) in [
        (AGENTS.to_vec(), Ok(())),
        (
            over,
            Err(AgentsMdError::OverCap {
                size: instructions::FILE_CAP + 1,
            }),
        ),
    ] {
        let (_server, app) = mocked(&[
            (
                "/repos/sapientpants/sf-scratch/git/trees/c",
                json!({ "tree": [policy, agents], "truncated": false }),
            ),
            (
                "/repos/sapientpants/sf-scratch/git/trees/f",
                json!({ "tree": [file], "truncated": false }),
            ),
            (
                "/repos/sapientpants/sf-scratch/git/blobs/b",
                json!({ "content": encode(POLICY), "encoding": "base64" }),
            ),
            (
                "/repos/sapientpants/sf-scratch/git/blobs/a",
                json!({ "content": encode(&bytes), "encoding": "base64" }),
            ),
        ])
        .await;
        let at = app
            .policy_at(&scratch(), &Sha("c".to_owned()))
            .await
            .unwrap();
        match read {
            Ok(()) => assert!(at.read.is_ok(), "{at:?}"),
            Err(error) => assert_eq!(at.read, Err(PolicyFault::AgentsMd(error))),
        }
    }
}

#[tokio::test]
async fn a_truncated_tree_and_a_blob_of_another_encoding_are_not_read() {
    let policy = json!({ "path": ".factory", "mode": "040000", "type": "tree", "sha": "f" });
    let (_server, app) = mocked(&[(
        "/repos/sapientpants/sf-scratch/git/trees/c",
        json!({ "tree": [policy], "truncated": true }),
    )])
    .await;
    let error = app
        .policy_at(&scratch(), &Sha("c".to_owned()))
        .await
        .unwrap_err();
    assert!(
        matches!(&error, Error::Invalid(text) if text.contains("truncated")),
        "{error:?}"
    );

    let file = json!({ "path": "policy.toml", "mode": "100644", "type": "blob", "sha": "b" });
    for (blob, said) in [
        (json!({ "content": "eA==", "encoding": "utf-8" }), "utf-8"),
        (
            json!({ "content": "not base64!", "encoding": "base64" }),
            "no base64",
        ),
    ] {
        let (_server, app) = mocked(&[
            (
                "/repos/sapientpants/sf-scratch/git/trees/c",
                json!({ "tree": [policy], "truncated": false }),
            ),
            (
                "/repos/sapientpants/sf-scratch/git/trees/f",
                json!({ "tree": [file], "truncated": false }),
            ),
            ("/repos/sapientpants/sf-scratch/git/blobs/b", blob),
        ])
        .await;
        let error = app
            .policy_at(&scratch(), &Sha("c".to_owned()))
            .await
            .unwrap_err();
        assert!(
            matches!(&error, Error::Invalid(text) if text.contains(said)),
            "{error:?}"
        );
    }
}

#[tokio::test]
async fn the_id_of_the_repository_is_the_one_github_gives_it() {
    let (fake, app) = world();
    let id = app.repository_id(&scratch()).await.unwrap();
    assert_ne!(id, RepoId(0));
    assert_eq!(reads(&fake), [format!("/repos/{SCRATCH}")]);
}

#[tokio::test]
async fn the_base_tree_is_every_entry_below_the_commit_in_one_request() {
    let (fake, app) = world();
    let head = fake.commit(
        SCRATCH,
        &[
            ("README.md", Entry::File(b"")),
            ("vendor/lib", Entry::Submodule),
            ("vendor/deep/x", Entry::Executable(b"")),
            ("link", Entry::Link("README.md")),
        ],
    );
    let entries = app.base_tree(&scratch(), &Sha(head.clone())).await.unwrap();
    let entry = |path: &str, mode: &str| base_tree::Entry {
        path: path.to_owned(),
        mode: mode.to_owned(),
    };
    assert_eq!(
        entries,
        [
            entry("README.md", "100644"),
            entry("link", "120000"),
            entry("vendor", "040000"),
            entry("vendor/deep", "040000"),
            entry("vendor/deep/x", "100755"),
            entry("vendor/lib", "160000"),
        ]
    );
    assert_eq!(
        reads(&fake),
        [format!("/repos/{SCRATCH}/git/trees/{head}?recursive=1")]
    );
}

#[tokio::test]
async fn a_truncated_base_tree_is_no_tree_that_is_read() {
    let (_server, app) = mocked(&[(
        "/repos/sapientpants/sf-scratch/git/trees/abc",
        json!({ "sha": "abc", "tree": [], "truncated": true }),
    )])
    .await;
    let error = app
        .base_tree(&scratch(), &Sha("abc".to_owned()))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Invalid(_)), "{error:?}");
}

/// A workflow of the tests of `App::workflows_at`, which reads its bytes alone.
const WORKFLOW: &[u8] = b"on: pull_request\npermissions: {}\njobs: {}\n";

/// VAL-6a, INV-10: the workflows at a commit are the files of
/// `.github/workflows` that GitHub takes for one, each with its mode, the
/// SHA of its blob, which is the one that Git gives its bytes, and its
/// bytes, read from that commit and never from a later one. A symbolic link
/// among them is not followed, and what is not a workflow is not read.
#[tokio::test]
async fn the_workflows_at_a_commit_are_its_files_of_the_workflow_directory() {
    let (fake, app) = world();
    let other = b"on: issues\n";
    let first = fake.commit(
        SCRATCH,
        &[
            (".github/workflows/ci.yml", Entry::File(WORKFLOW)),
            (".github/workflows/triage.yaml", Entry::Executable(other)),
            (".github/workflows/linked.yml", Entry::Link("ci.yml")),
            (".github/workflows/README.md", Entry::File(b"# Workflows\n")),
            (".github/workflows/nested/deep.yml", Entry::File(WORKFLOW)),
            (".github/dependabot.yml", Entry::File(WORKFLOW)),
            ("ci.yml", Entry::File(WORKFLOW)),
        ],
    );
    fake.commit(
        SCRATCH,
        &[(".github/workflows/ci.yml", Entry::File(b"on: push\n"))],
    );
    let files = app
        .workflows_at(&scratch(), &Sha(first.clone()))
        .await
        .unwrap();
    let found: Vec<(&str, &str, &str, &[u8])> = files
        .iter()
        .map(|file| {
            (
                file.path.as_str(),
                file.mode.as_str(),
                file.blob.as_str(),
                file.content.as_slice(),
            )
        })
        .collect();
    let ci = factory_testkit::fake_github::blob_sha(WORKFLOW);
    let link = factory_testkit::fake_github::blob_sha(b"ci.yml");
    let triage = factory_testkit::fake_github::blob_sha(other);
    assert_eq!(
        found,
        [
            (".github/workflows/ci.yml", "100644", ci.as_str(), WORKFLOW),
            (
                ".github/workflows/linked.yml",
                "120000",
                link.as_str(),
                &[][..]
            ),
            (
                ".github/workflows/triage.yaml",
                "100755",
                triage.as_str(),
                &other[..]
            ),
        ]
    );
    // Git's own SHA of the blob, as `git hash-object` gives it.
    assert_eq!(
        factory_testkit::fake_github::blob_sha(b"hello\n"),
        "ce013625030ba8dba906f756967f9e9ca394464a"
    );
    // The link is not read, and nor is what is no workflow.
    let blobs: Vec<String> = reads(&fake)
        .into_iter()
        .filter(|path| path.contains("/git/blobs/"))
        .collect();
    assert_eq!(
        blobs,
        [
            format!("/repos/{SCRATCH}/git/blobs/{ci}"),
            format!("/repos/{SCRATCH}/git/blobs/{triage}"),
        ]
    );
    assert_eq!(
        reads(&fake)
            .iter()
            .find(|path| path.contains("/git/trees/")),
        Some(&format!("/repos/{SCRATCH}/git/trees/{first}"))
    );
}

/// VAL-6a: a commit without the workflow directory holds no workflow, and
/// a directory that is a symbolic link, at either of its names, is one file
/// of the mode of a link, which the audit fails closed.
#[tokio::test]
async fn a_commit_without_the_directory_holds_none_and_a_link_to_it_is_one() {
    let (fake, app) = world();
    for (files, expected) in [
        (vec![("AGENTS.md", Entry::File(AGENTS))], vec![]),
        (
            vec![(".github/dependabot.yml", Entry::File(WORKFLOW))],
            vec![],
        ),
        (vec![(".github", Entry::File(WORKFLOW))], vec![]),
        (vec![(".github/workflows", Entry::File(WORKFLOW))], vec![]),
        (vec![(".github/workflows", Entry::Submodule)], vec![]),
        (
            vec![(".github/workflows", Entry::Link("../ci"))],
            vec![(".github/workflows", "120000")],
        ),
        (
            vec![(".github", Entry::Link("ci"))],
            vec![(".github", "120000")],
        ),
    ] {
        let commit = fake.commit(SCRATCH, &files);
        let found = app.workflows_at(&scratch(), &Sha(commit)).await.unwrap();
        let found: Vec<(&str, &str)> = found
            .iter()
            .map(|file| (file.path.as_str(), file.mode.as_str()))
            .collect();
        assert_eq!(found, expected, "{files:?}");
    }
}

/// A tree that GitHub truncated is no list of workflows: a workflow in it
/// cannot be told missing.
#[tokio::test]
async fn a_truncated_workflow_directory_is_not_read() {
    let github = json!({ "path": ".github", "mode": "040000", "type": "tree", "sha": "g" });
    let workflows = json!({ "path": "workflows", "mode": "040000", "type": "tree", "sha": "w" });
    let (_server, app) = mocked(&[
        (
            "/repos/sapientpants/sf-scratch/git/trees/c",
            json!({ "tree": [github], "truncated": false }),
        ),
        (
            "/repos/sapientpants/sf-scratch/git/trees/g",
            json!({ "tree": [workflows], "truncated": false }),
        ),
        (
            "/repos/sapientpants/sf-scratch/git/trees/w",
            json!({ "tree": [], "truncated": true }),
        ),
    ])
    .await;
    let error = app
        .workflows_at(&scratch(), &Sha("c".to_owned()))
        .await
        .unwrap_err();
    assert!(
        matches!(&error, Error::Invalid(text) if text.contains("truncated")),
        "{error:?}"
    );
}
