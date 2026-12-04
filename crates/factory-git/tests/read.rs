//! What the host reads of a commit as data, from the object database of a
//! bare repository: the entries of its tree and the bytes of a blob (SPEC
//! INV-2, AG-2b).

mod common;

use common::{Scratch, Upstream, cli, git as run, git_dir, oid, within};
use factory_git::{Git as _, Oid};

#[test]
fn the_listing_holds_every_entry_at_every_depth_with_its_mode_and_size() {
    within(async {
        let scratch = Scratch::new("read-listing");
        let upstream = Upstream::new(&scratch).await;
        let head = upstream
            .commit(
                "main",
                &[
                    ("AGENTS.md", b"Read `docs/a.md`.\n"),
                    ("docs/a.md", b"twelve bytes"),
                ],
            )
            .await;
        let git = cli();

        let listing = git.listing(&upstream.bare, &oid(&head)).await.unwrap();

        let paths: Vec<&[u8]> = listing.keys().map(Vec::as_slice).collect();
        assert_eq!(
            paths,
            [
                b"AGENTS.md".as_slice(),
                b"docs".as_slice(),
                b"docs/a.md".as_slice()
            ]
        );
        let docs = &listing[b"docs".as_slice()];
        assert_eq!((docs.mode.as_str(), docs.size), ("040000", 0));
        let file = &listing[b"docs/a.md".as_slice()];
        assert_eq!((file.mode.as_str(), file.size), ("100644", 12));
        let blob = git
            .read_blob(&upstream.bare, &Oid::parse(&file.oid).unwrap())
            .await
            .unwrap();
        assert_eq!(blob, b"twelve bytes");
    });
}

#[test]
fn a_blob_that_the_repository_lacks_is_an_error() {
    within(async {
        let scratch = Scratch::new("read-missing");
        let upstream = Upstream::new(&scratch).await;
        upstream.commit("main", &[("a", b"a\n")]).await;
        let missing = Oid::parse("0123456789012345678901234567890123456789").unwrap();

        assert!(cli().read_blob(&upstream.bare, &missing).await.is_err());
        let objects = run(&[
            git_dir(&upstream.bare).as_os_str(),
            "count-objects".as_ref(),
        ])
        .await;
        assert_eq!(objects.len(), 1, "{objects:?}");
    });
}
