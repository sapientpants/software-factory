//! The test-merge of SPEC 12.3, step 2, in bare `host.git`: a clean merge
//! gives its tree, a conflict its paths, and a clean merge whose tree fails
//! a test of WS-12 or WS-13, with the tree of the default-branch head as the
//! base tree, counts as one that conflicts. Trees are forged into `host.git`
//! from their entries, so no file system has to hold two paths of one fold.

mod common;

use std::path::PathBuf;

use common::{Forge, Scratch, cli, git, git_dir, oid};
use factory_git::{Git as _, Oid, Rejection, TestMerge, TreePath};

/// One `host.git`, written to by a forge.
struct Host {
    _scratch: Scratch,
    host: PathBuf,
    forge: Forge,
}

impl Host {
    async fn new(name: &str) -> Self {
        let scratch = Scratch::new(name);
        let host = scratch.join("host.git");
        git(&[
            "init".as_ref(),
            "-q".as_ref(),
            "--bare".as_ref(),
            "--template=".as_ref(),
            host.as_os_str(),
        ])
        .await;
        let forge = Forge::of(&host);
        Self {
            _scratch: scratch,
            host,
            forge,
        }
    }

    /// The commit of the tree of `entries`, each a path and its bytes, with
    /// `parents`.
    async fn commit(&self, entries: &[(&str, &[u8])], parents: &[&Oid]) -> Oid {
        let entries: Vec<(&str, &str, &[u8])> = entries
            .iter()
            .map(|(path, bytes)| ("100644", *path, *bytes))
            .collect();
        let tree = self.forge.tree(&entries).await;
        self.forge.commit(&tree, parents).await
    }

    async fn merge(&self, head: &Oid, onto: &Oid) -> TestMerge {
        cli()
            .test_merge(&self.host, head, onto)
            .await
            .unwrap_or_else(|error| panic!("{error}"))
    }

    /// The refs of `host.git`.
    async fn refs(&self) -> Vec<String> {
        git(&[git_dir(&self.host).as_os_str(), "for-each-ref".as_ref()]).await
    }
}

fn path(text: &str) -> TreePath {
    TreePath::from(text.as_bytes())
}

#[test]
fn a_clean_merge_gives_its_tree_and_moves_no_ref() {
    common::within(async {
        let host = Host::new("merge-clean").await;
        let base = host.commit(&[("a.txt", b"a\n")], &[]).await;
        let head = host
            .commit(&[("a.txt", b"a\n"), ("new.rs", b"new\n")], &[&base])
            .await;
        let onto = host
            .commit(&[("a.txt", b"a\n"), ("other.md", b"other\n")], &[&base])
            .await;

        let merged = host.merge(&head, &onto).await;

        let TestMerge::Clean(tree) = merged else {
            panic!("{merged:?}");
        };
        let expected = host
            .forge
            .tree(&[
                ("100644", "a.txt", b"a\n"),
                ("100644", "new.rs", b"new\n"),
                ("100644", "other.md", b"other\n"),
            ])
            .await;
        assert_eq!(tree, expected);
        assert!(host.refs().await.is_empty());
    });
}

#[test]
fn a_merge_that_conflicts_names_each_path_once() {
    common::within(async {
        let host = Host::new("merge-conflict").await;
        let base = host
            .commit(&[("a.txt", b"a\n"), ("b.txt", b"b\n")], &[])
            .await;
        let head = host
            .commit(&[("a.txt", b"head\n"), ("b.txt", b"head\n")], &[&base])
            .await;
        let onto = host
            .commit(&[("a.txt", b"onto\n"), ("b.txt", b"onto\n")], &[&base])
            .await;

        let merged = host.merge(&head, &onto).await;

        assert_eq!(
            merged,
            TestMerge::Conflicted(vec![path("a.txt"), path("b.txt")])
        );
    });
}

#[test]
fn a_clean_merge_that_makes_a_pair_of_one_fold_counts_as_a_conflict() {
    common::within(async {
        let host = Host::new("merge-fold").await;
        let base = host.commit(&[("a.txt", b"a\n")], &[]).await;
        // The candidate added one path of the pair, and the default branch
        // gained the other since (12.3).
        let head = host
            .commit(&[("a.txt", b"a\n"), ("README", b"head\n")], &[&base])
            .await;
        let onto = host
            .commit(&[("a.txt", b"a\n"), ("readme", b"onto\n")], &[&base])
            .await;

        let merged = host.merge(&head, &onto).await;

        let TestMerge::Rejected { rejections, .. } = &merged else {
            panic!("{merged:?}");
        };
        assert_eq!(
            rejections,
            &[Rejection::SameFold {
                first: path("README"),
                second: path("readme"),
            }]
        );
    });
}

#[test]
fn a_pair_of_one_fold_that_the_default_branch_holds_is_no_conflict() {
    common::within(async {
        let host = Host::new("merge-fold-base").await;
        let base = host
            .commit(&[("README", b"1\n"), ("readme", b"2\n")], &[])
            .await;
        let head = host
            .commit(
                &[("README", b"1\n"), ("readme", b"2\n"), ("x", b"x\n")],
                &[&base],
            )
            .await;

        let merged = host.merge(&head, &base).await;

        assert!(matches!(merged, TestMerge::Clean(_)), "{merged:?}");
    });
}

#[test]
fn a_clean_merge_that_completes_a_layout_counts_as_a_conflict() {
    common::within(async {
        let host = Host::new("merge-layout").await;
        let base = host.commit(&[("a.txt", b"a\n")], &[]).await;
        // The candidate changed a path below `vendor/x`, and the default
        // branch gave the directory the layout of a repository since.
        let head = host
            .commit(&[("a.txt", b"a\n"), ("vendor/x/config", b"c\n")], &[&base])
            .await;
        let onto = host
            .commit(
                &[
                    ("a.txt", b"a\n"),
                    ("vendor/x/HEAD", b"ref: refs/heads/main\n"),
                    ("vendor/x/objects/.keep", b""),
                    ("vendor/x/refs/.keep", b""),
                ],
                &[&base],
            )
            .await;

        let merged = host.merge(&head, &onto).await;

        let TestMerge::Rejected { rejections, .. } = &merged else {
            panic!("{merged:?}");
        };
        assert_eq!(
            rejections,
            &[Rejection::BelowLayout {
                path: path("vendor/x/config"),
                layout: path("vendor/x"),
            }]
        );
    });
}

#[test]
fn a_name_that_is_no_commit_is_an_error() {
    common::within(async {
        let host = Host::new("merge-missing").await;
        let base = host.commit(&[("a.txt", b"a\n")], &[]).await;
        let missing = oid("1111111111111111111111111111111111111111");

        let error = cli().test_merge(&host.host, &missing, &base).await;

        assert!(error.is_err(), "{error:?}");
    });
}
