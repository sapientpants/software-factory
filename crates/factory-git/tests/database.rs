//! The host's clone of the advisory database: created one commit deep on its
//! first fetch, moved to the remote's head on a later one, and fetched by
//! the host only (SPEC 9.1, VAL-1a).

mod common;

use common::{Scratch, Upstream, cli, git, git_dir, within};
use factory_git::{Git as _, Remote};

/// The commit that the clone at `clone` has checked out.
async fn head(clone: &std::path::Path) -> String {
    git(&[
        git_dir(&clone.join(".git")).as_os_str(),
        "rev-parse".as_ref(),
        "HEAD".as_ref(),
    ])
    .await
    .remove(0)
}

#[test]
fn a_first_fetch_clones_the_default_branch_one_commit_deep_with_its_files() {
    within(async {
        let scratch = Scratch::new("database-first");
        let upstream = Upstream::new(&scratch).await;
        upstream
            .commit("main", &[("crates/a/RUSTSEC-1.md", b"one\n")])
            .await;
        let last = upstream
            .commit("main", &[("crates/b/RUSTSEC-2.md", b"two\n")])
            .await;
        let clone = scratch.join("advisory-dbs/advisory-db-3157b0e258782691");

        cli()
            .fetch_database(&clone, &Remote::path(&upstream.bare).unwrap())
            .await
            .unwrap();

        assert_eq!(head(&clone).await, last);
        assert_eq!(
            std::fs::read(clone.join("crates/b/RUSTSEC-2.md")).unwrap(),
            b"two\n"
        );
        // One commit deep (P-38).
        assert!(clone.join(".git/shallow").is_file());
    });
}

#[test]
fn a_later_fetch_checks_out_the_remotes_head_and_writes_fetch_head() {
    within(async {
        let scratch = Scratch::new("database-later");
        let upstream = Upstream::new(&scratch).await;
        upstream
            .commit("main", &[("crates/a/RUSTSEC-1.md", b"one\n")])
            .await;
        let clone = scratch.join("advisory-db");
        let remote = Remote::path(&upstream.bare).unwrap();
        cli().fetch_database(&clone, &remote).await.unwrap();
        std::fs::remove_file(clone.join(".git/FETCH_HEAD")).ok();

        let last = upstream
            .commit("main", &[("crates/a/RUSTSEC-1.md", b"changed\n")])
            .await;
        cli().fetch_database(&clone, &remote).await.unwrap();

        assert_eq!(head(&clone).await, last);
        assert_eq!(
            std::fs::read(clone.join("crates/a/RUSTSEC-1.md")).unwrap(),
            b"changed\n"
        );
        // The file from whose time the check tool reads the last fetch
        // (P-38).
        assert!(clone.join(".git/FETCH_HEAD").is_file());
    });
}

#[test]
fn a_fetch_that_fails_leaves_the_checked_out_commit_as_it_was() {
    within(async {
        let scratch = Scratch::new("database-fails");
        let upstream = Upstream::new(&scratch).await;
        let first = upstream.commit("main", &[("a.md", b"one\n")]).await;
        let clone = scratch.join("advisory-db");
        cli()
            .fetch_database(&clone, &Remote::path(&upstream.bare).unwrap())
            .await
            .unwrap();

        let gone = Remote::path(&scratch.join("gone.git")).unwrap();
        assert!(cli().fetch_database(&clone, &gone).await.is_err());

        assert_eq!(head(&clone).await, first);
        assert_eq!(std::fs::read(clone.join("a.md")).unwrap(), b"one\n");
    });
}

#[test]
fn a_clone_cut_off_earlier_is_removed_and_made_again() {
    within(async {
        let scratch = Scratch::new("database-partial");
        let upstream = Upstream::new(&scratch).await;
        let last = upstream.commit("main", &[("a.md", b"one\n")]).await;
        let clone = scratch.join("advisory-db");
        std::fs::create_dir_all(scratch.join("advisory-db.partial/.git")).unwrap();
        std::fs::write(scratch.join("advisory-db.partial/left.md"), b"x").unwrap();

        cli()
            .fetch_database(&clone, &Remote::path(&upstream.bare).unwrap())
            .await
            .unwrap();

        assert_eq!(head(&clone).await, last);
        assert!(!clone.join("left.md").exists());
        assert!(!scratch.join("advisory-db.partial").exists());
    });
}

#[test]
fn a_first_fetch_that_fails_leaves_no_clone() {
    within(async {
        let scratch = Scratch::new("database-none");
        let clone = scratch.join("advisory-db");
        let gone = Remote::path(&scratch.join("gone.git")).unwrap();

        assert!(cli().fetch_database(&clone, &gone).await.is_err());

        assert!(!clone.exists());
        assert_eq!(std::fs::read_dir(scratch.join("")).unwrap().count(), 0);
    });
}
