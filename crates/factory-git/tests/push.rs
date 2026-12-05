//! The push of a candidate and the read of the remote ref before it (9.4,
//! 8.5), with real `git` against a local bare repository that stands in for
//! GitHub (19.4): the read finds the head of exactly the branch named, or
//! none; a push creates the branch and fast-forwards it, a push of the head
//! again changes nothing, and a push whose remote head is no ancestor of
//! the commit is not sent. The credential helper is the daemon's test, which
//! has a transport that asks for one.

mod common;

use std::path::PathBuf;

use common::{Scratch, Upstream, cli, git, git_dir, oid, within};
use factory_git::{Branch, Credential, Error, Git as _, Remote};

struct World {
    _scratch: Scratch,
    upstream: Upstream,
    /// The host's repository, which holds every commit of the upstream.
    host: PathBuf,
    /// The remote that the host pushes to, empty at first.
    remote: PathBuf,
}

impl World {
    async fn new(name: &str) -> Self {
        let scratch = Scratch::new(name);
        let upstream = Upstream::new(&scratch).await;
        let host = scratch.join("host.git");
        let remote = scratch.join("remote.git");
        for bare in [&host, &remote] {
            git(&[
                "init".as_ref(),
                "-q".as_ref(),
                "--bare".as_ref(),
                "--template=".as_ref(),
                bare.as_os_str(),
            ])
            .await;
        }
        Self {
            _scratch: scratch,
            upstream,
            host,
            remote,
        }
    }

    /// Fetches every branch of the upstream into the host.
    async fn fetch(&self) {
        git(&[
            git_dir(&self.host).as_os_str(),
            "fetch".as_ref(),
            "-q".as_ref(),
            self.upstream.bare.as_os_str(),
            "+refs/heads/*:refs/heads/*".as_ref(),
        ])
        .await;
    }

    fn remote(&self) -> Remote {
        Remote::path(&self.remote).unwrap_or_else(|error| panic!("{error}"))
    }
}

fn branch() -> Branch {
    Branch::new("factory/issue-1").unwrap_or_else(|error| panic!("{error}"))
}

fn credential() -> Credential {
    Credential::new("x-access-token", "made-up").unwrap_or_else(|error| panic!("{error}"))
}

#[test]
fn a_push_creates_and_fast_forwards_the_branch_that_the_read_then_finds() {
    within(async {
        let world = World::new("push-forward").await;
        let first = world.upstream.commit("main", &[("a", b"1")]).await;
        let second = world.upstream.commit("main", &[("a", b"2")]).await;
        world.fetch().await;
        let git = cli();
        let remote = world.remote();

        assert_eq!(
            git.remote_head(&remote, &branch(), &credential())
                .await
                .unwrap(),
            None
        );
        git.push(&world.host, &remote, &oid(&first), &branch(), &credential())
            .await
            .unwrap();
        assert_eq!(
            git.remote_head(&remote, &branch(), &credential())
                .await
                .unwrap(),
            Some(oid(&first))
        );
        git.push(
            &world.host,
            &remote,
            &oid(&second),
            &branch(),
            &credential(),
        )
        .await
        .unwrap();
        // The same head again changes nothing, and succeeds.
        git.push(
            &world.host,
            &remote,
            &oid(&second),
            &branch(),
            &credential(),
        )
        .await
        .unwrap();
        assert_eq!(
            git.remote_head(&remote, &branch(), &credential())
                .await
                .unwrap(),
            Some(oid(&second))
        );
    });
}

#[test]
fn the_read_names_the_branch_whole_and_no_ref_whose_name_ends_with_it() {
    within(async {
        let world = World::new("push-read").await;
        let first = world.upstream.commit("main", &[("a", b"1")]).await;
        world.fetch().await;
        let git = cli();
        let remote = world.remote();
        let longer = Branch::new("x/refs/heads/factory/issue-1").unwrap();
        git.push(&world.host, &remote, &oid(&first), &longer, &credential())
            .await
            .unwrap();

        assert_eq!(
            git.remote_head(&remote, &branch(), &credential())
                .await
                .unwrap(),
            None
        );
    });
}

#[test]
fn a_push_over_a_head_that_is_no_ancestor_is_not_sent() {
    within(async {
        let world = World::new("push-behind").await;
        let first = world.upstream.commit("main", &[("a", b"1")]).await;
        let second = world.upstream.commit("main", &[("a", b"2")]).await;
        world.fetch().await;
        let git = cli();
        let remote = world.remote();
        git.push(
            &world.host,
            &remote,
            &oid(&second),
            &branch(),
            &credential(),
        )
        .await
        .unwrap();

        let error = git
            .push(&world.host, &remote, &oid(&first), &branch(), &credential())
            .await
            .unwrap_err();

        assert!(matches!(error, Error::NotFastForward), "{error}");
        assert_eq!(
            git.remote_head(&remote, &branch(), &credential())
                .await
                .unwrap(),
            Some(oid(&second))
        );
    });
}

#[test]
fn a_push_that_reaches_no_remote_is_a_failure_of_the_command() {
    within(async {
        let world = World::new("push-nowhere").await;
        let first = world.upstream.commit("main", &[("a", b"1")]).await;
        world.fetch().await;
        let nowhere = Remote::path(&world.host.with_file_name("missing.git")).unwrap();

        let error = cli()
            .push(
                &world.host,
                &nowhere,
                &oid(&first),
                &branch(),
                &credential(),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, Error::Failed { .. }), "{error}");
    });
}
