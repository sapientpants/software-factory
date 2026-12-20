//! The writes of the claim in `fake-github` against what it says it answers
//! (19.4): the create of a ref and its 422s as probes P-1 and P-45 saw
//! GitHub answer them, the force-update of a ref, and the labels of an
//! issue, each with each credential; the list and the edit of a comment;
//! and the refusal that a test gives one call. The adapter's own tests use
//! the fake; these hold the fake to its table, so that a wrong fake fails
//! here first.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::sync::Arc;
use std::time::Duration;

use factory_github::gateway::{
    Auth, Backoff, Class, Content, Gateway, Priority, Request, Response, Scope,
};
use factory_github::key::AppKey;
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{
    Actor, Change, Entry, FakeGitHub, LabelChange, LineComment, PullChange, PullState, Refusal,
    Submitted, iso,
};
use factory_testkit::timer::FakeTimer;
use http::StatusCode;
use serde_json::{Value, json};

/// The class of a mutation that these tests send through the gateway
/// themselves; nothing in M1 reads it (GH-15, GH-16).
const CLASS: Class = Scope::none(Priority::Transition).class(Content::None);

const APP: u64 = 1;
const SCRATCH: &str = "sapientpants/sf-scratch";
const OTHER: &str = "sapientpants/other";
const BRANCH: &str = "factory/issue-7";
const NO_OBJECT: &str = "0123456789abcdef0123456789abcdef01234567";

struct World {
    fake: FakeGitHub,
    key: AppKey,
    gateway: Gateway,
    /// The commit at the head of the default branch of the scratch
    /// repository.
    head: String,
    /// The SHA of the blob of its one file.
    blob: String,
    /// An issue of the operator's that carries `state:ready`.
    issue: u64,
}

async fn world() -> World {
    let key = MadeUpKey::generate();
    let fake = FakeGitHub::start().unwrap();
    fake.add_app(APP, "app-a", &key, &[]);
    let head = fake.commit(SCRATCH, &[("README.md", Entry::File(b"x\n"))]);
    let backoff = Backoff {
        attempts: 1,
        ..Backoff::DEFAULT
    };
    let gateway = Gateway::new(fake.url(), Arc::new(FakeTimer::new(0.0)), backoff).unwrap();
    let operator = Actor::user("sapientpants", 305_936);
    let issue = fake.open_issue(SCRATCH, Some(&operator), "Title", "Body.");
    fake.change_issue(
        SCRATCH,
        issue,
        Some(&operator),
        Change::Label("state:ready"),
    );
    let key = AppKey::from_pem(key.private_pem.as_bytes()).unwrap();
    let mut world = World {
        fake,
        key,
        gateway,
        head,
        blob: String::new(),
        issue,
    };
    // The SHA of the blob of `README.md`, read from the tree.
    let token = world.token(&[("contents", "read")]).await;
    let path = format!("/repos/{SCRATCH}/git/trees/{}", world.head);
    let tree = body(&world.send(Request::get(path, token)).await);
    world.blob = tree["tree"][0]["sha"].as_str().unwrap().to_owned();
    world
}

impl World {
    async fn send(&self, request: Request) -> Response {
        // A fake that does not answer fails the test, and does not hang it.
        tokio::time::timeout(Duration::from_secs(5), self.gateway.send(&request))
            .await
            .unwrap()
            .unwrap()
    }

    /// A token of a new installation on the scratch repository that grants
    /// `permissions`.
    async fn token(&self, permissions: &[(&str, &str)]) -> Auth {
        self.token_on(SCRATCH, permissions).await
    }

    async fn token_on(&self, repository: &str, permissions: &[(&str, &str)]) -> Auth {
        let installation = self.fake.install(APP, &[repository], permissions);
        let jwt = Auth::Bearer(self.key.jwt(APP, self.fake.now()).unwrap());
        let path = format!("/app/installations/{installation}/access_tokens");
        let minted = body(&self.send(Request::post(path, jwt, json!({}), CLASS)).await);
        Auth::Bearer(minted["token"].as_str().unwrap().to_owned())
    }

    async fn writer(&self) -> Auth {
        self.token(&[("contents", "write"), ("issues", "write")])
            .await
    }

    async fn create(&self, auth: Auth, body: Value) -> Response {
        let path = format!("/repos/{SCRATCH}/git/refs");
        self.send(Request::post(path, auth, body, CLASS)).await
    }

    async fn create_at(&self, sha: &str) -> Response {
        let body = json!({ "ref": format!("refs/heads/{BRANCH}"), "sha": sha });
        self.create(self.writer().await, body).await
    }

    async fn update(&self, sha: &str, force: bool) -> Response {
        let path = format!("/repos/{SCRATCH}/git/refs/heads/{BRANCH}");
        let body = json!({ "sha": sha, "force": force });
        self.send(Request::patch(path, self.writer().await, body, CLASS))
            .await
    }

    fn labels_path(&self) -> String {
        format!("/repos/{SCRATCH}/issues/{}/labels", self.issue)
    }

    fn changes(&self) -> Vec<LabelChange> {
        self.fake.label_changes(SCRATCH, self.issue)
    }
}

fn body(response: &Response) -> Value {
    serde_json::from_slice(&response.body).unwrap()
}

/// The status and GitHub's `message` of `response`.
fn refused(response: &Response) -> (StatusCode, String) {
    let message = body(response)["message"].as_str().unwrap_or("").to_owned();
    (response.status, message)
}

fn unprocessable(message: &str) -> (StatusCode, String) {
    (StatusCode::UNPROCESSABLE_ENTITY, message.to_owned())
}

fn names(response: &Response) -> Vec<String> {
    body(response)
        .as_array()
        .unwrap()
        .iter()
        .map(|label| label["name"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_ref_is_created_and_then_refused_as_it_exists() {
    let world = world().await;
    let created = world.create_at(&world.head).await;
    assert_eq!(created.status, StatusCode::CREATED);
    assert_eq!(body(&created)["ref"], format!("refs/heads/{BRANCH}"));
    assert_eq!(body(&created)["object"]["sha"], world.head);
    assert_eq!(world.fake.branch(SCRATCH, BRANCH), Some(world.head.clone()));
    let again = world.create_at(&world.head).await;
    assert_eq!(refused(&again), unprocessable("Reference already exists"));
    // A SHA of no object is reported before the existing ref (P-1).
    let nothing = world.create_at(NO_OBJECT).await;
    assert_eq!(refused(&nothing), unprocessable("Object does not exist"));
}

#[tokio::test]
async fn each_fault_of_the_name_or_the_object_gets_its_message() {
    let world = world().await;
    let auth = world.writer().await;
    let faults = [
        (
            json!({ "sha": world.head }),
            "Invalid request.\n\n\"ref\" wasn't supplied.",
        ),
        (
            json!({ "ref": format!("refs/heads/{BRANCH}") }),
            "Invalid request.\n\n\"sha\" wasn't supplied.",
        ),
        (
            json!({ "ref": BRANCH, "sha": world.head }),
            "Reference name must start with 'refs/'.",
        ),
    ];
    for (request, message) in faults {
        let response = world.create(auth.clone(), request).await;
        assert_eq!(refused(&response), unprocessable(message));
    }
    let short = world
        .create(
            auth.clone(),
            json!({ "ref": format!("refs/heads/{BRANCH}"), "sha": "abc123" }),
        )
        .await;
    let (status, message) = refused(&short);
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(message.contains("only 6 were supplied"), "{message}");
    let hex = "g".repeat(40);
    let (_, message) = refused(&world.create_at(&hex).await);
    assert!(message.contains("only 40 were supplied"), "{message}");
    let nothing = world.create_at(NO_OBJECT).await;
    assert_eq!(refused(&nothing), unprocessable("Object does not exist"));
    // A blob is no commit.
    let blob = world.create_at(&world.blob).await;
    assert_eq!(refused(&blob), unprocessable("Reference update failed"));
    assert_eq!(world.fake.branch(SCRATCH, BRANCH), None);
}

#[tokio::test]
async fn a_branch_whose_name_collides_refuses_the_create_both_ways() {
    let world = world().await;
    world.fake.set_branch(SCRATCH, "factory", &world.head);
    let response = world.create_at(&world.head).await;
    assert_eq!(refused(&response), unprocessable("Reference update failed"));
    world.fake.delete_branch(SCRATCH, "factory");
    assert_eq!(world.fake.branch(SCRATCH, "factory"), None);
    world
        .fake
        .set_branch(SCRATCH, &format!("{BRANCH}/sub"), &world.head);
    let response = world.create_at(&world.head).await;
    assert_eq!(refused(&response), unprocessable("Reference update failed"));
    // A name that the ref's is only a prefix of does not collide.
    world.fake.delete_branch(SCRATCH, &format!("{BRANCH}/sub"));
    world
        .fake
        .set_branch(SCRATCH, &format!("{BRANCH}0"), &world.head);
    assert_eq!(
        world.create_at(&world.head).await.status,
        StatusCode::CREATED
    );
}

#[tokio::test]
async fn the_rules_that_refused_a_create_in_p45_refuse_it_and_the_others_do_not() {
    for (rule, refuses) in [
        (json!({ "type": "creation" }), true),
        (json!({ "type": "required_status_checks" }), true),
        (
            json!({ "type": "required_status_checks",
                    "parameters": { "do_not_enforce_on_create": false } }),
            true,
        ),
        (
            json!({ "type": "required_status_checks",
                    "parameters": { "do_not_enforce_on_create": true } }),
            false,
        ),
        (json!({ "type": "deletion" }), false),
        (json!({ "type": "update" }), false),
    ] {
        let world = world().await;
        world.fake.add_rule(SCRATCH, BRANCH, rule.clone());
        let response = world.create_at(&world.head).await;
        if refuses {
            assert_eq!(
                refused(&response),
                unprocessable("Reference update failed"),
                "{rule}"
            );
            // A SHA of no object is still reported as such.
            let nothing = world.create_at(NO_OBJECT).await;
            assert_eq!(refused(&nothing), unprocessable("Object does not exist"));
        } else {
            assert_eq!(response.status, StatusCode::CREATED, "{rule}");
        }
    }
}

#[tokio::test]
async fn a_write_is_refused_without_a_credential_or_its_permission() {
    let world = world().await;
    let request = json!({ "ref": format!("refs/heads/{BRANCH}"), "sha": world.head });
    let none = world.create(Auth::None, request.clone()).await;
    assert_eq!(
        refused(&none),
        (
            StatusCode::UNAUTHORIZED,
            "Requires authentication".to_owned()
        )
    );
    let bad = world
        .create(Auth::Bearer("ghs_made_up".to_owned()), request.clone())
        .await;
    assert_eq!(
        refused(&bad),
        (StatusCode::UNAUTHORIZED, "Bad credentials".to_owned())
    );
    let elsewhere = world
        .token_on(OTHER, &[("contents", "write"), ("issues", "write")])
        .await;
    let other = world.create(elsewhere.clone(), request.clone()).await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
    let reader = world
        .token(&[("contents", "read"), ("issues", "write")])
        .await;
    let forbidden = world.create(reader, request.clone()).await;
    assert_eq!(
        refused(&forbidden),
        (
            StatusCode::FORBIDDEN,
            "Resource not accessible by integration".to_owned()
        )
    );
    // The labels ask for `issues: write`, and `contents` does not do.
    let contents = world
        .token(&[("contents", "write"), ("issues", "read")])
        .await;
    let add = Request::post(
        world.labels_path(),
        contents,
        json!({ "labels": ["x"] }),
        CLASS,
    );
    assert_eq!(world.send(add).await.status, StatusCode::FORBIDDEN);
    let read = world
        .send(Request::get(world.labels_path(), elsewhere))
        .await;
    assert_eq!(read.status, StatusCode::NOT_FOUND);
    assert_eq!(world.fake.branch(SCRATCH, BRANCH), None);
    assert_eq!(world.changes().len(), 1);
}

#[tokio::test]
async fn a_force_update_moves_the_ref_and_a_rule_refuses_it_by_name() {
    let world = world().await;
    let other = world.fake.commit(SCRATCH, &[("b.md", Entry::File(b"b\n"))]);
    let missing = world.update(&world.head, true).await;
    assert_eq!(refused(&missing), unprocessable("Reference does not exist"));
    world.fake.set_branch(SCRATCH, BRANCH, &other);
    let nothing = world.update(NO_OBJECT, true).await;
    assert_eq!(refused(&nothing), unprocessable("Object does not exist"));
    // Without `force`, the fake moves the ref nowhere else.
    let unforced = world.update(&world.head, false).await;
    assert_eq!(
        refused(&unforced),
        unprocessable("Update is not a fast forward")
    );
    assert_eq!(world.update(&other, false).await.status, StatusCode::OK);
    let forced = world.update(&world.head, true).await;
    assert_eq!(forced.status, StatusCode::OK);
    assert_eq!(body(&forced)["object"]["sha"], world.head);
    assert_eq!(world.fake.branch(SCRATCH, BRANCH), Some(world.head.clone()));

    world
        .fake
        .add_rule(SCRATCH, BRANCH, json!({ "type": "non_fast_forward" }));
    let (status, message) = refused(&world.update(&other, true).await);
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        message.contains("Cannot force-push to this branch"),
        "{message}"
    );
    // An update to the head it has already is no force-push.
    assert_eq!(
        world.update(&world.head, false).await.status,
        StatusCode::OK
    );
    world
        .fake
        .add_rule(SCRATCH, BRANCH, json!({ "type": "update" }));
    let (_, message) = refused(&world.update(&world.head, false).await);
    assert!(
        message.contains("Cannot update this protected ref"),
        "{message}"
    );
    assert_eq!(world.fake.branch(SCRATCH, BRANCH), Some(world.head.clone()));
    let unsupplied = Request::patch(
        format!("/repos/{SCRATCH}/git/refs/heads/{BRANCH}"),
        world.writer().await,
        json!({ "force": true }),
        CLASS,
    );
    assert_eq!(
        refused(&world.send(unsupplied).await),
        unprocessable("Invalid request.\n\n\"sha\" wasn't supplied.")
    );
}

#[tokio::test]
async fn labels_are_added_and_removed_as_the_apps_bot_and_listed() {
    let world = world().await;
    let auth = world.writer().await;
    let listed = world
        .send(Request::get(world.labels_path(), auth.clone()))
        .await;
    assert_eq!(names(&listed), ["state:ready"]);
    let add = Request::post(
        world.labels_path(),
        auth.clone(),
        json!({ "labels": ["state:in-progress", "state:ready"] }),
        CLASS,
    );
    let added = world.send(add).await;
    assert_eq!(added.status, StatusCode::OK);
    assert_eq!(names(&added), ["state:ready", "state:in-progress"]);
    // Each label that the repository lacked is created (P-25): the
    // operator's `state:ready` was applied without one.
    let labels = world
        .send(Request::get(
            format!("/repos/{SCRATCH}/labels"),
            auth.clone(),
        ))
        .await;
    assert_eq!(names(&labels), ["state:in-progress", "state:ready"]);
    let path = format!("{}/state%3Aready", world.labels_path());
    let removed = world
        .send(Request::delete(path.clone(), auth.clone(), CLASS))
        .await;
    assert_eq!(removed.status, StatusCode::OK);
    assert_eq!(names(&removed), ["state:in-progress"]);
    let again = world.send(Request::delete(path, auth.clone(), CLASS)).await;
    assert_eq!(
        refused(&again),
        (StatusCode::NOT_FOUND, "Label does not exist".to_owned())
    );
    assert_eq!(
        world.fake.issue_labels(SCRATCH, world.issue),
        ["state:in-progress"]
    );
    let bot = Some("app-a".to_owned());
    assert_eq!(
        world.changes(),
        [
            LabelChange {
                added: true,
                label: "state:ready".to_owned(),
                actor: Some("sapientpants".to_owned()),
            },
            LabelChange {
                added: true,
                label: "state:in-progress".to_owned(),
                actor: bot.clone(),
            },
            LabelChange {
                added: false,
                label: "state:ready".to_owned(),
                actor: bot,
            },
        ]
    );
}

#[tokio::test]
async fn a_label_name_is_read_with_its_escapes_decoded() {
    let world = world().await;
    let auth = world.writer().await;
    for name in ["50%", "a%zz", "b%2"] {
        let add = Request::post(
            world.labels_path(),
            auth.clone(),
            json!({ "labels": [name] }),
            CLASS,
        );
        assert_eq!(world.send(add).await.status, StatusCode::OK);
    }
    // `%25` is `%`; an escape that is not two hex digits is taken as it is.
    for path in ["50%25", "a%25zz", "b%252"] {
        let delete = Request::delete(
            format!("{}/{path}", world.labels_path()),
            auth.clone(),
            CLASS,
        );
        assert_eq!(world.send(delete).await.status, StatusCode::OK, "{path}");
    }
    assert_eq!(
        world.fake.issue_labels(SCRATCH, world.issue),
        ["state:ready"]
    );
}

#[tokio::test]
async fn the_labels_of_an_issue_that_is_not_there_are_not_found() {
    let world = world().await;
    let auth = world.writer().await;
    for number in ["99", "x"] {
        let path = format!("/repos/{SCRATCH}/issues/{number}/labels");
        let read = world.send(Request::get(path.clone(), auth.clone())).await;
        assert_eq!(read.status, StatusCode::NOT_FOUND, "{number}");
        let add = Request::post(
            path.clone(),
            auth.clone(),
            json!({ "labels": ["x"] }),
            CLASS,
        );
        assert_eq!(
            world.send(add).await.status,
            StatusCode::NOT_FOUND,
            "{number}"
        );
        let delete = Request::delete(format!("{path}/x"), auth.clone(), CLASS);
        assert_eq!(
            world.send(delete).await.status,
            StatusCode::NOT_FOUND,
            "{number}"
        );
    }
    let unsupplied = Request::post(world.labels_path(), auth, json!({}), CLASS);
    assert_eq!(
        refused(&world.send(unsupplied).await),
        unprocessable("Invalid request.\n\n\"labels\" wasn't supplied.")
    );
    assert_eq!(world.fake.issue_labels(SCRATCH, 99), Vec::<String>::new());
    assert_eq!(world.fake.label_changes(SCRATCH, 99), []);
}

#[tokio::test]
async fn a_refusal_for_one_call_answers_that_call_once_and_no_other() {
    let world = world().await;
    let auth = world.writer().await;
    world.fake.refuse_once(
        "POST",
        &world.labels_path(),
        &Refusal::new(403, &[], "Forbidden for the test"),
    );
    // Another method of the same path, and another path, are answered.
    let read = world
        .send(Request::get(
            format!("{}?per_page=100", world.labels_path()),
            auth.clone(),
        ))
        .await;
    assert_eq!(read.status, StatusCode::OK);
    let add = || {
        Request::post(
            world.labels_path(),
            auth.clone(),
            json!({ "labels": ["x"] }),
            CLASS,
        )
    };
    let first = world.send(add()).await;
    assert_eq!(
        refused(&first),
        (StatusCode::FORBIDDEN, "Forbidden for the test".to_owned())
    );
    assert_eq!(world.send(add()).await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_pull_request_needs_its_permission_and_is_listed_by_its_head() {
    let world = world().await;
    let created = world.create_at(&world.head).await;
    assert_eq!(created.status, StatusCode::CREATED);
    let path = format!("/repos/{SCRATCH}/pulls");
    let draft = json!({
        "title": "Do the thing",
        "body": "The body.",
        "head": BRANCH,
        "base": "main",
        "draft": true,
    });

    let reader = world.token(&[("pull_requests", "read")]).await;
    let refused_create = world
        .send(Request::post(path.clone(), reader, draft.clone(), CLASS))
        .await;
    assert_eq!(
        refused(&refused_create),
        (
            StatusCode::FORBIDDEN,
            "Resource not accessible by integration".to_owned()
        )
    );

    let writer = world.token(&[("pull_requests", "write")]).await;
    let made = world
        .send(Request::post(
            path.clone(),
            writer.clone(),
            draft.clone(),
            CLASS,
        ))
        .await;
    assert_eq!(made.status, StatusCode::CREATED);
    let made = body(&made);
    // A pull request takes the next number of the repository's issues.
    assert_eq!(made["number"], world.issue + 1);
    assert_eq!(made["draft"], true);
    assert_eq!(made["head"]["ref"], BRANCH);
    assert_eq!(made["head"]["sha"], world.head.as_str());
    let again = world
        .send(Request::post(path.clone(), writer.clone(), draft, CLASS))
        .await;
    assert_eq!(again.status, StatusCode::UNPROCESSABLE_ENTITY);

    let listed = |head: &str| {
        let path = format!("{path}?state=open&head={head}");
        let writer = writer.clone();
        let world = &world;
        async move { body(&world.send(Request::get(path, writer)).await) }
    };
    let found = listed("sapientpants%3Afactory%2Fissue-7").await;
    assert_eq!(found.as_array().unwrap().len(), 1, "{found}");
    assert_eq!(found[0]["number"], made["number"]);
    let other = listed("sapientpants%3Afactory%2Fissue-8").await;
    assert_eq!(other, json!([]));
    // None is closed yet.
    let closed = format!("{path}?state=closed");
    let closed = body(&world.send(Request::get(closed, writer.clone())).await);
    assert_eq!(closed, json!([]));
    // A head or a base that is no branch is refused, and nothing is made.
    for (head, base) in [("gone", "main"), (BRANCH, "gone")] {
        let draft = json!({ "title": "T", "head": head, "base": base });
        let refused_draft = world
            .send(Request::post(path.clone(), writer.clone(), draft, CLASS))
            .await;
        assert_eq!(
            refused_draft.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{head} {base}"
        );
    }
    assert_eq!(world.fake.pull_requests(SCRATCH).len(), 1);

    let number = made["number"].as_u64().unwrap();
    let patched = world
        .send(Request::patch(
            format!("{path}/{number}"),
            writer,
            json!({ "body": "Another body." }),
            CLASS,
        ))
        .await;
    assert_eq!(patched.status, StatusCode::OK);
    let pulls = world.fake.pull_requests(SCRATCH);
    assert_eq!(pulls.len(), 1);
    assert_eq!(pulls[0].body, "Another body.");
    assert_eq!(pulls[0].title, "Do the thing");
}

#[tokio::test]
async fn the_branches_of_an_attached_bare_repository_are_its_refs() {
    let world = world().await;
    let bare = std::env::temp_dir().join(format!("fake-bare-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bare);
    std::fs::create_dir_all(bare.join("refs/heads")).unwrap();
    std::fs::write(
        bare.join("packed-refs"),
        format!("# pack-refs with: peeled\n{} refs/heads/main\n", world.head),
    )
    .unwrap();
    world.fake.attach_git(SCRATCH, &bare);

    // The default branch is read from `packed-refs`, and a create writes
    // the file of the ref.
    assert_eq!(world.fake.branch(SCRATCH, "main"), Some(world.head.clone()));
    assert_eq!(
        world.create_at(&world.head).await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        std::fs::read_to_string(bare.join("refs/heads").join(BRANCH)).unwrap(),
        format!("{}\n", world.head)
    );
    // A push moves the file, and the API reads it.
    let pushed = "0123456789abcdef0123456789abcdef0123abcd";
    std::fs::write(bare.join("refs/heads").join(BRANCH), format!("{pushed}\n")).unwrap();
    let token = world.token(&[("contents", "read")]).await;
    let path = format!("/repos/{SCRATCH}/git/ref/heads/{BRANCH}");
    let read = body(&world.send(Request::get(path, token)).await);
    assert_eq!(read["object"]["sha"], pushed);
    // A name that collides with a ref of the bare repository, either way,
    // gets the message of P-1.
    for (existing, created) in [
        ("factory/issue-9", "factory/issue-9/x"),
        ("other/x/y", "other/x"),
    ] {
        let file = bare.join("refs/heads").join(existing);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, format!("{}\n", world.head)).unwrap();
        let body = json!({ "ref": format!("refs/heads/{created}"), "sha": world.head });
        let response = world.create(world.writer().await, body).await;
        assert_eq!(
            refused(&response),
            unprocessable("Reference update failed"),
            "{created}"
        );
    }
    let _ = std::fs::remove_dir_all(&bare);
}

#[tokio::test]
async fn a_push_through_the_git_transport_asks_for_a_token_that_may_write() {
    let world = world().await;
    let bare = std::env::temp_dir().join(format!("fake-push-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bare);
    std::fs::create_dir_all(&bare).unwrap();
    world.fake.attach_git(SCRATCH, &bare);
    let path = format!("/{SCRATCH}.git/info/refs?service=git-receive-pack");

    // Without a credential, git is asked for one.
    let asked = world.send(Request::get(path.clone(), Auth::None)).await;
    assert_eq!(asked.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        asked.headers.get(http::header::WWW_AUTHENTICATE).unwrap(),
        "Basic realm=\"GitHub\""
    );
    // A request of the transport is recorded with the kind of its
    // credential.
    let recorded = world.fake.requests();
    let last = recorded.last().unwrap();
    assert_eq!(last.path, path);
    assert_eq!(
        last.credential,
        factory_testkit::fake_github::Credential::None
    );
    let _ = std::fs::remove_dir_all(&bare);
}

/// The draft of the branch `BRANCH`, opened by the App, and its number.
async fn draft(world: &World, text: &str) -> u64 {
    assert_eq!(
        world.create_at(&world.head).await.status,
        StatusCode::CREATED
    );
    let writer = world.token(&[("pull_requests", "write")]).await;
    let draft =
        json!({ "title": "T", "body": text, "head": BRANCH, "base": "main", "draft": true });
    let made = world
        .send(Request::post(
            format!("/repos/{SCRATCH}/pulls"),
            writer,
            draft,
            CLASS,
        ))
        .await;
    body(&made)["number"].as_u64().unwrap()
}

/// PR-1: a review is listed with its body and the type of its author, and
/// its line comments by its id; a review that is none gets a 404.
#[tokio::test]
async fn a_review_is_listed_with_its_body_and_its_line_comments() {
    let world = world().await;
    let number = draft(&world, "The body.").await;
    let reader = world.token(&[("pull_requests", "read")]).await;
    let reviewer = Actor::user("sapientpants", 305_936);
    world.fake.set_role(SCRATCH, &reviewer, "write");
    let writer = world.token(&[("pull_requests", "write")]).await;
    let asked = world
        .send(Request::post(
            format!("/repos/{SCRATCH}/pulls/{number}/requested_reviewers"),
            writer,
            json!({ "reviewers": ["sapientpants"] }),
            CLASS,
        ))
        .await;
    assert_eq!(asked.status, StatusCode::CREATED);
    let bot = Actor::bot("other-app", 99);
    let comments = [
        LineComment {
            user: &reviewer,
            path: "src/lib.rs",
            line: Some(3),
            body: "Rename it.",
        },
        LineComment {
            user: &bot,
            path: "src/lib.rs",
            line: None,
            body: "Noise.",
        },
    ];
    world.fake.change_pull_request(
        SCRATCH,
        number,
        PullChange::Submit(Submitted {
            user: &reviewer,
            state: "CHANGES_REQUESTED",
            body: "See the comments.",
            comments: &comments,
        }),
    );
    let path = format!("/repos/{SCRATCH}/pulls/{number}/reviews");
    let listed = body(&world.send(Request::get(path.clone(), reader.clone())).await);
    assert_eq!(listed[0]["body"], "See the comments.");
    // The review took its author off the requested reviewers.
    assert!(
        world.fake.pull_requests(SCRATCH)[0].requested.is_empty(),
        "{:?}",
        world.fake.pull_requests(SCRATCH)
    );
    assert_eq!(listed[0]["user"]["type"], "User");
    let id = listed[0]["id"].as_u64().unwrap();
    let read = body(
        &world
            .send(Request::get(
                format!("{path}/{id}/comments"),
                reader.clone(),
            ))
            .await,
    );
    let read = read.as_array().unwrap();
    assert_eq!(read.len(), 2, "{read:?}");
    assert_eq!(read[0]["path"], "src/lib.rs");
    assert_eq!(read[0]["line"], 3);
    assert_eq!(read[0]["body"], "Rename it.");
    assert_eq!(read[0]["pull_request_review_id"], id);
    assert_eq!(read[1]["line"], Value::Null);
    assert_eq!(read[1]["user"]["type"], "Bot");
    // Its author edits the body and the second line comment; another id
    // edits nothing.
    world
        .fake
        .edit_review(SCRATCH, number, id + 1_000, Some("Other."), &[]);
    world
        .fake
        .edit_review(SCRATCH, number, id, Some("Edited."), &[(1, "Also edited.")]);
    let listed = body(&world.send(Request::get(path.clone(), reader.clone())).await);
    assert_eq!(listed[0]["body"], "Edited.");
    let read = body(
        &world
            .send(Request::get(
                format!("{path}/{id}/comments"),
                reader.clone(),
            ))
            .await,
    );
    assert_eq!(read[0]["body"], "Rename it.");
    assert_eq!(read[1]["body"], "Also edited.");
    let none = world
        .send(Request::get(format!("{path}/1/comments"), reader.clone()))
        .await;
    assert_eq!(none.status, StatusCode::NOT_FOUND);
    // An account that reviews is known to the permission endpoint, which
    // answers `read` for one without a role, and so is the author of a line
    // comment (SEC-1).
    let passer = Actor::user("passer-by", 7);
    world
        .fake
        .change_pull_request(SCRATCH, number, PullChange::Review(&passer, "COMMENTED"));
    for login in ["passer-by", "other-app[bot]"] {
        let permission = world
            .send(Request::get(
                format!("/repos/{SCRATCH}/collaborators/{login}/permission"),
                reader.clone(),
            ))
            .await;
        assert_eq!(permission.status, StatusCode::OK, "{login}");
    }
}

#[tokio::test]
async fn a_pull_request_is_read_with_its_reviews_and_closed_by_a_patch() {
    let world = world().await;
    let number = draft(&world, "The body.").await;
    let reader = world.token(&[("pull_requests", "read")]).await;
    let path = format!("/repos/{SCRATCH}/pulls/{number}");
    let read = body(&world.send(Request::get(path.clone(), reader.clone())).await);
    assert_eq!(
        (&read["state"], &read["merged"]),
        (&json!("open"), &json!(false))
    );
    assert_eq!(read["head"]["sha"], world.head.as_str());
    let reviews = format!("{path}/reviews");
    let none = body(
        &world
            .send(Request::get(reviews.clone(), reader.clone()))
            .await,
    );
    assert_eq!(none, json!([]));

    let reviewer = Actor::user("sapientpants", 305_936);
    world.fake.change_pull_request(
        SCRATCH,
        number,
        PullChange::Review(&reviewer, "CHANGES_REQUESTED"),
    );
    let listed = body(&world.send(Request::get(reviews, reader.clone())).await);
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed[0]["state"], "CHANGES_REQUESTED");
    assert_eq!(listed[0]["commit_id"], world.head.as_str());
    assert_eq!(listed[0]["user"]["login"], "sapientpants");

    // A close needs the permission to write.
    let close = json!({ "state": "closed" });
    let refused_close = world
        .send(Request::patch(
            path.clone(),
            reader.clone(),
            close.clone(),
            CLASS,
        ))
        .await;
    assert_eq!(refused_close.status, StatusCode::FORBIDDEN);
    let writer = world.token(&[("pull_requests", "write")]).await;
    let closed = world
        .send(Request::patch(path.clone(), writer, close, CLASS))
        .await;
    assert_eq!(closed.status, StatusCode::OK);
    let read = body(&world.send(Request::get(path, reader.clone())).await);
    assert_eq!(
        (&read["state"], &read["merged"]),
        (&json!("closed"), &json!(false))
    );
    // The head is kept after the branch is gone.
    world.fake.delete_branch(SCRATCH, BRANCH);
    assert_eq!(read["head"]["sha"], world.head.as_str());
    assert_eq!(
        world.fake.pull_requests(SCRATCH)[0].state,
        PullState::Closed
    );
    let open = format!("/repos/{SCRATCH}/pulls?state=open");
    assert_eq!(
        body(&world.send(Request::get(open, reader.clone())).await),
        json!([])
    );
    let closed = format!("/repos/{SCRATCH}/pulls?state=closed");
    let closed = body(&world.send(Request::get(closed, reader.clone())).await);
    assert_eq!(closed[0]["number"], number);
    let gone = format!("/repos/{SCRATCH}/pulls/999");
    assert_eq!(
        world.send(Request::get(gone, reader)).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn a_merge_into_the_default_branch_closes_the_issue_that_the_body_closes() {
    let world = world().await;
    let operator = Actor::user("sapientpants", 305_936);
    let other = world
        .fake
        .open_issue(SCRATCH, Some(&operator), "Other", "Body.");
    let number = draft(&world, &format!("Closes #{other}\n")).await;
    assert_eq!(world.fake.issue_open(SCRATCH, other), Some(true));
    world
        .fake
        .change_pull_request(SCRATCH, number, PullChange::Merge);
    let reader = world.token(&[("pull_requests", "read")]).await;
    let path = format!("/repos/{SCRATCH}/pulls/{number}");
    let read = body(&world.send(Request::get(path.clone(), reader.clone())).await);
    assert_eq!(
        (&read["state"], &read["merged"]),
        (&json!("closed"), &json!(true))
    );
    assert_eq!(read["head"]["sha"], world.head.as_str());
    assert_eq!(world.fake.issue_open(SCRATCH, other), Some(false));
    assert_eq!(world.fake.issue_open(SCRATCH, world.issue), Some(true));
    assert_eq!(
        world.fake.pull_requests(SCRATCH)[0].state,
        PullState::Merged
    );
    // A merged pull request is not opened again.
    let writer = world.token(&[("pull_requests", "write")]).await;
    let open = json!({ "state": "open" });
    world.send(Request::patch(path, writer, open, CLASS)).await;
    assert_eq!(
        world.fake.pull_requests(SCRATCH)[0].state,
        PullState::Merged
    );
}

#[tokio::test]
async fn a_closed_pull_request_closes_nothing_when_merged_and_opens_again() {
    let world = world().await;
    let number = draft(&world, &format!("Closes #{}\n", world.issue)).await;
    let writer = world.token(&[("pull_requests", "write")]).await;
    let path = format!("/repos/{SCRATCH}/pulls/{number}");
    let patch = |state: &str| {
        Request::patch(
            path.clone(),
            writer.clone(),
            json!({ "state": state }),
            CLASS,
        )
    };
    world.send(patch("closed")).await;
    // A merge of a closed pull request merges nothing and closes nothing.
    world
        .fake
        .change_pull_request(SCRATCH, number, PullChange::Merge);
    assert_eq!(world.fake.issue_open(SCRATCH, world.issue), Some(true));
    assert_eq!(
        world.fake.pull_requests(SCRATCH)[0].state,
        PullState::Closed
    );
    // `state=all` lists it, beside a new one of the same head, which a closed
    // one does not refuse.
    let pulls = format!("/repos/{SCRATCH}/pulls");
    let again = json!({ "title": "T", "head": BRANCH, "base": "main" });
    let made = world
        .send(Request::post(pulls.clone(), writer.clone(), again, CLASS))
        .await;
    assert_eq!(made.status, StatusCode::CREATED);
    let all = format!("{pulls}?state=all");
    let all = body(&world.send(Request::get(all, writer.clone())).await);
    assert_eq!(all.as_array().unwrap().len(), 2, "{all}");
    // A closed pull request opens again.
    world.send(patch("open")).await;
    assert_eq!(world.fake.pull_requests(SCRATCH)[0].state, PullState::Open);
}

#[tokio::test]
async fn a_comment_is_listed_and_edited_in_place_as_its_table_says() {
    let world = world().await;
    let writer = world.writer().await;
    let comments = format!("/repos/{SCRATCH}/issues/{}/comments", world.issue);
    let written = world
        .send(Request::post(
            comments.clone(),
            writer.clone(),
            json!({ "body": "first" }),
            CLASS,
        ))
        .await;
    assert_eq!(written.status, StatusCode::CREATED);
    let id = body(&written)["id"].as_u64().unwrap();
    let edit = format!("/repos/{SCRATCH}/issues/comments/{id}");
    let edited = world
        .send(Request::patch(
            edit.clone(),
            writer.clone(),
            json!({ "body": "second" }),
            CLASS,
        ))
        .await;
    assert_eq!(edited.status, StatusCode::OK);
    assert_eq!(body(&edited)["body"], "second");
    assert_eq!(body(&edited)["user"]["login"], "app-a[bot]");
    let listed = body(&world.send(Request::get(comments, writer.clone())).await);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["id"], id);
    assert_eq!(listed[0]["body"], "second");
    assert_eq!(listed[0]["user"]["type"], "Bot");
    // A comment that is not there, a body that is not given, and a token
    // without the permission.
    let missing = format!("/repos/{SCRATCH}/issues/comments/{}", id + 1000);
    let response = world
        .send(Request::patch(
            missing,
            writer.clone(),
            json!({ "body": "x" }),
            CLASS,
        ))
        .await;
    assert_eq!(response.status, StatusCode::NOT_FOUND);
    let response = world
        .send(Request::patch(edit.clone(), writer, json!({}), CLASS))
        .await;
    assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY);
    let reader = world.token(&[("issues", "read")]).await;
    let response = world
        .send(Request::patch(edit, reader, json!({ "body": "x" }), CLASS))
        .await;
    assert_eq!(
        refused(&response),
        (
            StatusCode::FORBIDDEN,
            "Resource not accessible by integration".to_owned()
        )
    );
    assert_eq!(world.fake.comments(SCRATCH, world.issue)[0].body, "second");
}

#[tokio::test]
async fn a_refusal_after_a_count_lets_that_many_requests_pass_first() {
    let world = world().await;
    let writer = world.writer().await;
    let comments = format!("/repos/{SCRATCH}/issues/{}/comments", world.issue);
    world
        .fake
        .refuse_after("POST", &comments, 2, &Refusal::new(403, &[], "Forbidden"));
    let mut statuses = Vec::new();
    for _ in 0..4 {
        let response = world
            .send(Request::post(
                comments.clone(),
                writer.clone(),
                json!({ "body": "x" }),
                CLASS,
            ))
            .await;
        statuses.push(response.status);
    }
    assert_eq!(
        statuses,
        [
            StatusCode::CREATED,
            StatusCode::CREATED,
            StatusCode::FORBIDDEN,
            StatusCode::CREATED
        ]
    );
}

/// The requested reviewers of a pull request, as the table says: listed as
/// `users` with no `teams`; a request adds each login once, needs the
/// permission to write, and is refused for a login with no role, for none,
/// and for a pull request that is not there; a review takes its author off
/// the list and leaves the others.
#[tokio::test]
async fn a_review_is_requested_once_from_a_collaborator_and_a_review_takes_it_off() {
    let world = world().await;
    let operator = Actor::user("sapientpants", 305_936);
    let other = Actor::user("someone", 42);
    world.fake.set_role(SCRATCH, &operator, "admin");
    world.fake.set_role(SCRATCH, &other, "write");
    let number = draft(&world, "The body.").await;
    let reader = world.token(&[("pull_requests", "read")]).await;
    let writer = world.token(&[("pull_requests", "write")]).await;
    let path = format!("/repos/{SCRATCH}/pulls/{number}/requested_reviewers");
    let listed = |world: &World| world.fake.pull_requests(SCRATCH)[0].requested.clone();
    let request = |logins: Value| json!({ "reviewers": logins });

    let none = body(&world.send(Request::get(path.clone(), reader.clone())).await);
    assert_eq!(none, json!({ "users": [], "teams": [] }));

    let refused_read = world
        .send(Request::post(
            path.clone(),
            reader.clone(),
            request(json!(["sapientpants"])),
            CLASS,
        ))
        .await;
    assert_eq!(refused_read.status, StatusCode::FORBIDDEN);
    for logins in [
        json!([]),
        json!(["stranger"]),
        json!(["sapientpants", "stranger"]),
    ] {
        let refused = world
            .send(Request::post(
                path.clone(),
                writer.clone(),
                request(logins.clone()),
                CLASS,
            ))
            .await;
        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY, "{logins}");
    }
    assert!(listed(&world).is_empty());
    let gone = format!("/repos/{SCRATCH}/pulls/999/requested_reviewers");
    let missing = world
        .send(Request::post(
            gone,
            writer.clone(),
            request(json!(["sapientpants"])),
            CLASS,
        ))
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    for _ in 0..2 {
        let made = world
            .send(Request::post(
                path.clone(),
                writer.clone(),
                request(json!(["sapientpants", "someone"])),
                CLASS,
            ))
            .await;
        assert_eq!(made.status, StatusCode::CREATED);
        assert_eq!(body(&made)["number"], number);
    }
    assert_eq!(listed(&world), ["sapientpants", "someone"]);
    let read = body(&world.send(Request::get(path.clone(), reader.clone())).await);
    assert_eq!(read["users"][0]["login"], "sapientpants");
    assert_eq!(read["users"][0]["id"], 305_936);
    assert_eq!(read["users"][1]["login"], "someone");

    world
        .fake
        .change_pull_request(SCRATCH, number, PullChange::Review(&operator, "COMMENTED"));
    assert_eq!(listed(&world), ["someone"]);
}

/// The mutation `markPullRequestReadyForReview`: a token that may write
/// pull requests takes the draft of the node id out of draft, and the
/// answer holds what the mutation selects; a token that may only read is
/// refused, and a node id that names no pull request is not found.
#[tokio::test]
async fn a_draft_is_marked_ready_by_its_node_id() {
    let world = world().await;
    let number = draft(&world, "The body.").await;
    let reader = world.token(&[("pull_requests", "read")]).await;
    let writer = world.token(&[("pull_requests", "write")]).await;
    let read = body(
        &world
            .send(Request::get(
                format!("/repos/{SCRATCH}/pulls/{number}"),
                reader.clone(),
            ))
            .await,
    );
    assert_eq!(read["draft"], true);
    let node = read["node_id"].as_str().unwrap().to_owned();
    let document = "mutation($input: MarkPullRequestReadyForReviewInput!) {
      markPullRequestReadyForReview(input: $input) { pullRequest { number isDraft } }
    }";
    let mark = |id: &str, auth: Auth| {
        Request::mutation(
            document,
            json!({ "input": { "pullRequestId": id } }),
            auth,
            CLASS,
        )
    };

    let refused = body(&world.send(mark(&node, reader)).await);
    assert_eq!(refused["errors"][0]["type"], "FORBIDDEN");
    assert!(world.fake.pull_requests(SCRATCH)[0].draft);
    let unknown = body(&world.send(mark("PR_kwDOfake999", writer.clone())).await);
    assert_eq!(unknown["errors"][0]["type"], "NOT_FOUND");
    let elsewhere = body(&world.send(mark("IC_kwDOfake1", writer.clone())).await);
    assert_eq!(elsewhere["errors"][0]["type"], "NOT_FOUND");

    let marked = body(&world.send(mark(&node, writer)).await);
    assert_eq!(
        marked,
        json!({ "data": { "markPullRequestReadyForReview": {
            "pullRequest": { "number": number, "isDraft": false }
        } } })
    );
    assert!(!world.fake.pull_requests(SCRATCH)[0].draft);
}

/// 12.3, step 4: the delete of a branch, `204` with no body and a `422` for
/// one that is not there; it asks for `contents: write`.
#[tokio::test]
async fn a_branch_is_deleted_once_and_then_refused_as_it_is_not_there() {
    let world = world().await;
    world.fake.set_branch(SCRATCH, BRANCH, &world.head);
    let path = format!("/repos/{SCRATCH}/git/refs/heads/{BRANCH}");
    let reader = world
        .token(&[("contents", "read"), ("issues", "write")])
        .await;
    let forbidden = world
        .send(Request::delete(path.clone(), reader, CLASS))
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
    assert!(world.fake.branch(SCRATCH, BRANCH).is_some());

    let deleted = world
        .send(Request::delete(path.clone(), world.writer().await, CLASS))
        .await;

    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert_eq!(world.fake.branch(SCRATCH, BRANCH), None);
    let again = world
        .send(Request::delete(path, world.writer().await, CLASS))
        .await;
    assert_eq!(refused(&again), unprocessable("Reference does not exist"));
}

/// 12.3, step 4: the close of an issue with its `state_reason`, as the
/// App's bot; it asks for `issues: write`.
#[tokio::test]
async fn an_issue_is_closed_with_its_state_reason() {
    let world = world().await;
    let path = format!("/repos/{SCRATCH}/issues/{}", world.issue);
    let close = json!({ "state": "closed", "state_reason": "completed" });
    let reader = world
        .token(&[("contents", "write"), ("issues", "read")])
        .await;
    let forbidden = world
        .send(Request::patch(path.clone(), reader, close.clone(), CLASS))
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
    assert_eq!(world.fake.issue_open(SCRATCH, world.issue), Some(true));

    let closed = world
        .send(Request::patch(path, world.writer().await, close, CLASS))
        .await;

    assert_eq!(closed.status, StatusCode::OK);
    let issue = body(&closed);
    assert_eq!(issue["state"], "closed");
    assert_eq!(issue["state_reason"], "completed");
    assert_eq!(issue["title"], "Title");
    assert_eq!(world.fake.issue_open(SCRATCH, world.issue), Some(false));
    assert_eq!(
        world
            .fake
            .issue_state_reason(SCRATCH, world.issue)
            .as_deref(),
        Some("completed")
    );
    let missing = format!("/repos/{SCRATCH}/issues/999");
    let none = world
        .send(Request::patch(
            missing,
            world.writer().await,
            json!({}),
            CLASS,
        ))
        .await;
    assert_eq!(none.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_issue_is_created_by_the_app_with_its_labels_and_listed_by_its_creator() {
    let world = world().await;
    let path = format!("/repos/{SCRATCH}/issues");
    let issue = json!({
        "title": "A follow-up",
        "body": "The body.",
        "labels": ["state:ready", "new-label"],
    });

    let reader = world.token(&[("issues", "read")]).await;
    let refused_create = world
        .send(Request::post(path.clone(), reader, issue.clone(), CLASS))
        .await;
    assert_eq!(refused_create.status, StatusCode::FORBIDDEN);

    let writer = world.writer().await;
    let untitled = world
        .send(Request::post(
            path.clone(),
            writer.clone(),
            json!({ "title": "", "body": "x" }),
            CLASS,
        ))
        .await;
    assert_eq!(untitled.status, StatusCode::UNPROCESSABLE_ENTITY);

    let made = world
        .send(Request::post(path.clone(), writer.clone(), issue, CLASS))
        .await;
    assert_eq!(made.status, StatusCode::CREATED);
    let made = body(&made);
    // The next number of the repository's issues.
    let number = world.issue + 1;
    assert_eq!(made["number"], number);
    assert_eq!(made["title"], "A follow-up");
    assert_eq!(made["body"], "The body.");
    assert_eq!(made["user"]["login"], "app-a[bot]");
    // Each label added by the bot at the creation; a label that the
    // repository lacked is created once, and one that it had is not again.
    assert_eq!(
        world.fake.label_changes(SCRATCH, number),
        [
            LabelChange {
                added: true,
                label: "state:ready".to_owned(),
                actor: Some("app-a".to_owned()),
            },
            LabelChange {
                added: true,
                label: "new-label".to_owned(),
                actor: Some("app-a".to_owned()),
            },
        ]
    );
    let labels = body(
        &world
            .send(Request::get(
                format!("/repos/{SCRATCH}/labels"),
                writer.clone(),
            ))
            .await,
    );
    let names: Vec<&str> = labels
        .as_array()
        .unwrap()
        .iter()
        .map(|label| label["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names.iter().filter(|name| **name == "new-label").count(),
        1,
        "{names:?}"
    );
    assert_eq!(
        names.iter().filter(|name| **name == "state:ready").count(),
        1,
        "{names:?}"
    );

    // Listed by its creator, and the operator's issue by none but theirs.
    let listed = |creator: &str| {
        let path = format!("{path}?state=all&creator={creator}");
        let writer = writer.clone();
        let world = &world;
        async move {
            body(&world.send(Request::get(path, writer)).await)
                .as_array()
                .unwrap()
                .iter()
                .map(|issue| issue["number"].as_u64().unwrap())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(listed("app-a%5Bbot%5D").await, [number]);
    assert_eq!(listed("sapientpants").await, [world.issue]);

    // A test reads the issue, and no pull request among the issues.
    let created = world.create_at(&world.head).await;
    assert_eq!(created.status, StatusCode::CREATED);
    let pull = world
        .send(Request::post(
            format!("/repos/{SCRATCH}/pulls"),
            world.token(&[("pull_requests", "write")]).await,
            json!({ "title": "T", "body": "B", "head": BRANCH, "base": "main" }),
            CLASS,
        ))
        .await;
    assert_eq!(pull.status, StatusCode::CREATED);
    let stored: Vec<(u64, Option<String>, Vec<String>)> = world
        .fake
        .issues(SCRATCH)
        .into_iter()
        .map(|issue| (issue.number, issue.author, issue.labels))
        .collect();
    assert_eq!(
        stored,
        [
            (
                world.issue,
                Some("sapientpants".to_owned()),
                vec!["state:ready".to_owned()]
            ),
            (
                number,
                Some("app-a[bot]".to_owned()),
                vec!["state:ready".to_owned(), "new-label".to_owned()]
            ),
        ]
    );
}

/// P-56, 15.5: the mutation `pinIssue` pins the issue of the node id that
/// the create answered, for a token that may write issues; a token that may
/// only read is refused, and a node id that names no issue is not found.
#[tokio::test]
async fn an_issue_is_pinned_by_the_node_id_of_its_create() {
    let world = world().await;
    let writer = world.token(&[("issues", "write")]).await;
    let reader = world.token(&[("issues", "read")]).await;
    let created = world
        .send(Request::post(
            format!("/repos/{SCRATCH}/issues"),
            writer.clone(),
            json!({ "title": "Factory dashboard", "body": "Body." }),
            CLASS,
        ))
        .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let created = body(&created);
    let number = created["number"].as_u64().unwrap();
    let node = created["node_id"].as_str().unwrap().to_owned();
    let document = "mutation($input: PinIssueInput!) {
      pinIssue(input: $input) { issue { number isPinned } }
    }";
    let pin = |id: &str, auth: Auth| {
        Request::mutation(document, json!({ "input": { "issueId": id } }), auth, CLASS)
    };

    let refused = body(&world.send(pin(&node, reader)).await);
    assert_eq!(refused["errors"][0]["type"], "FORBIDDEN");
    assert!(world.fake.pinned(SCRATCH).is_empty());
    let unknown = body(&world.send(pin("I_kwDOfake999", writer.clone())).await);
    assert_eq!(unknown["errors"][0]["type"], "NOT_FOUND");

    let pinned = body(&world.send(pin(&node, writer)).await);
    assert_eq!(
        pinned,
        json!({ "data": { "pinIssue": { "issue": { "number": number, "isPinned": true } } } })
    );
    assert_eq!(world.fake.pinned(SCRATCH), [number]);
}

/// PR-3: the events of a pull request hold a `ready_for_review` for each
/// time it was marked ready, with its time; an issue has none of them, and
/// a number that is neither is not found.
#[tokio::test]
async fn the_events_of_a_pull_request_name_each_mark_of_ready() {
    let world = world().await;
    let number = draft(&world, "The body.").await;
    let reader = world.token(&[("issues", "read")]).await;
    let events = |number: u64| {
        Request::get(
            format!("/repos/{SCRATCH}/issues/{number}/events"),
            reader.clone(),
        )
    };
    assert_eq!(body(&world.send(events(number)).await), json!([]));

    let writer = world.token(&[("pull_requests", "write")]).await;
    let read = body(
        &world
            .send(Request::get(
                format!("/repos/{SCRATCH}/pulls/{number}"),
                writer.clone(),
            ))
            .await,
    );
    let document = "mutation($input: MarkPullRequestReadyForReviewInput!) {
      markPullRequestReadyForReview(input: $input) { pullRequest { number } }
    }";
    let marked = world
        .send(Request::mutation(
            document,
            json!({ "input": { "pullRequestId": read["node_id"] } }),
            writer,
            CLASS,
        ))
        .await;
    assert!(body(&marked)["errors"].is_null());
    let now = iso(world.fake.now());

    assert_eq!(
        body(&world.send(events(number)).await),
        json!([{ "id": 1, "event": "ready_for_review", "created_at": now }])
    );
    let issue = world
        .fake
        .open_issue(SCRATCH, None, "An issue", "Its body.");
    assert_eq!(body(&world.send(events(issue)).await), json!([]));
    assert_eq!(world.send(events(999)).await.status, StatusCode::NOT_FOUND);
}
