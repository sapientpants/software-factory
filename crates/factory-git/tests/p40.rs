//! The trees of probe P-40 as a table for WS-12, and its layouts as one for
//! WS-13 (SPEC 19.4), each with its outcome where a round brings it in and
//! where the base tree holds it. Each tree is written with real `git` from
//! its entries and handed to ingest as a staging git would hand it back
//! (9.4 step 3), so no file system has to hold two paths of one fold, and
//! the tables give the same answers on the Mac as on Linux.

mod common;

use std::path::PathBuf;

use common::{Forge, Scratch, cli, git};
use factory_git::{Captured, Git as _, Limits, Oid, Rejection, TreePath, Trees};

/// A file that every base tree of these tables holds, and no row names.
const BASE: (&str, &str, &[u8]) = ("100644", "base.txt", b"base\n");

/// One run's `host.git`, with a forge beside it.
struct Host {
    _scratch: Scratch,
    host: PathBuf,
    ingest: PathBuf,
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
        let forge = Forge::beside(&scratch.join("forge.git"), &host).await;
        Self {
            ingest: scratch.join("ingest"),
            _scratch: scratch,
            host,
            forge,
        }
    }

    /// Ingests the tree of `entries` against `base` as the previous and the
    /// base tree, and returns the tree and what ingest made of it.
    async fn ingest(&self, base: Option<&Oid>, entries: &[(&str, &str, &[u8])]) -> (Oid, Captured) {
        let tree = self.forge.tree(entries).await;
        let pack = self.forge.pack(&tree).await;
        let base = base.unwrap_or(&tree);
        let captured = cli()
            .ingest(
                &self.host,
                &self.ingest,
                Trees {
                    previous: base,
                    base,
                },
                tree.as_str().as_bytes(),
                &pack,
                Limits::default(),
            )
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        (tree, captured)
    }

    /// Puts the tree of `entries` into `host.git` as a base tree: ingested
    /// against itself, which no rule of WS-12 or WS-13 refuses.
    async fn base(&self, entries: &[(&str, &str, &[u8])]) -> Oid {
        match self.ingest(None, entries).await {
            (tree, Captured::Tree(ingested)) if ingested == tree => tree,
            (_, other) => panic!("the base tree was not ingested: {other:?}"),
        }
    }
}

fn path(text: &str) -> TreePath {
    TreePath::from(text.as_bytes())
}

/// `entries` after [`BASE`].
fn with_base<'a>(entries: &[(&'a str, &'a str, &'a [u8])]) -> Vec<(&'a str, &'a str, &'a [u8])> {
    let mut all = vec![BASE];
    all.extend_from_slice(entries);
    all
}

/// `entries` with the bytes of every regular file changed, and a file added.
fn changed<'a>(entries: &[(&'a str, &'a str, &'a [u8])]) -> Vec<(&'a str, &'a str, &'a [u8])> {
    let mut all: Vec<_> = entries
        .iter()
        .map(|&(mode, path, bytes)| {
            if mode == "100644" {
                (mode, path, b"changed by the round\n".as_slice())
            } else {
                (mode, path, bytes)
            }
        })
        .collect();
    all.push(("100644", "new.txt", b"new\n"));
    all
}

// ---------------------------------------------------------------------------
// WS-12: the seven trees of P-40
// ---------------------------------------------------------------------------

/// A tree of P-40 and the pairs of one fold that it holds, each in the byte
/// order of its two paths.
struct Fold {
    holds: &'static str,
    entries: &'static [(&'static str, &'static str, &'static [u8])],
    pairs: &'static [(&'static str, &'static str)],
}

const FOLDS: &[Fold] = &[
    Fold {
        holds: "README.md and readme.md",
        entries: &[
            ("100644", "README.md", b"one\n"),
            ("100644", "readme.md", b"two\n"),
        ],
        pairs: &[("README.md", "readme.md")],
    },
    Fold {
        holds: "the directories SRC, with b.rs, and src, with a.rs",
        entries: &[
            ("100644", "SRC/b.rs", b"one\n"),
            ("100644", "src/a.rs", b"two\n"),
        ],
        pairs: &[("SRC", "src")],
    },
    Fold {
        holds: "a symbolic link Docs and a directory docs with a file",
        entries: &[
            ("120000", "Docs", b"docs"),
            ("100644", "docs/a.md", b"two\n"),
        ],
        pairs: &[("Docs", "docs")],
    },
    Fold {
        holds: "STRASSE.txt and stra\u{DF}e.txt",
        entries: &[
            ("100644", "STRASSE.txt", b"one\n"),
            ("100644", "stra\u{DF}e.txt", b"two\n"),
        ],
        pairs: &[("STRASSE.txt", "stra\u{DF}e.txt")],
    },
    Fold {
        holds: "\u{E9}.md as U+00E9 and as e with U+0301",
        entries: &[
            ("100644", "\u{E9}.md", b"one\n"),
            ("100644", "e\u{301}.md", b"two\n"),
        ],
        pairs: &[("e\u{301}.md", "\u{E9}.md")],
    },
    Fold {
        holds: "AGENTS.md and AGENT\u{17F}.md, with U+017F",
        entries: &[
            ("100644", "AGENTS.md", b"one\n"),
            ("100644", "AGENT\u{17F}.md", b"two\n"),
        ],
        pairs: &[("AGENTS.md", "AGENT\u{17F}.md")],
    },
    Fold {
        holds: "SRC/a.rs and src/a.rs",
        entries: &[
            ("100644", "SRC/a.rs", b"one\n"),
            ("100644", "src/a.rs", b"two\n"),
        ],
        pairs: &[("SRC", "src"), ("SRC/a.rs", "src/a.rs")],
    },
];

#[test]
fn each_tree_of_p40_is_rejected_where_a_round_brings_it_in() {
    common::within(async {
        for (i, fold) in FOLDS.iter().enumerate() {
            let host = Host::new(&format!("fold-in-{i}")).await;
            let base = host.base(&[BASE]).await;

            let (_, captured) = host.ingest(Some(&base), &with_base(fold.entries)).await;

            let Captured::Rejected(mut rejections) = captured else {
                panic!("{}: ingested", fold.holds);
            };
            rejections.sort();
            let mut expected: Vec<Rejection> = fold
                .pairs
                .iter()
                .map(|(first, second)| Rejection::SameFold {
                    first: path(first),
                    second: path(second),
                })
                .collect();
            expected.sort();
            assert_eq!(rejections, expected, "{}", fold.holds);
        }
    });
}

#[test]
fn each_tree_of_p40_is_admitted_where_the_base_tree_holds_it_and_a_round_changes_both_paths() {
    common::within(async {
        for (i, fold) in FOLDS.iter().enumerate() {
            let host = Host::new(&format!("fold-base-{i}")).await;
            let base = host.base(&with_base(fold.entries)).await;

            let (tree, captured) = host
                .ingest(Some(&base), &changed(&with_base(fold.entries)))
                .await;

            assert_eq!(captured, Captured::Tree(tree), "{}", fold.holds);
        }
    });
}

// ---------------------------------------------------------------------------
// WS-13: the layouts of P-40
// ---------------------------------------------------------------------------

/// A directory of P-40 and what WS-13 makes of it.
struct Layout {
    case: &'static str,
    entries: &'static [(&'static str, &'static str, &'static [u8])],
    /// The directory with the layout, as the rejections spell it; `None`
    /// where the rule finds none.
    layout: Option<&'static str>,
    /// The paths that a round which brings the entries in has rejected.
    rejected: &'static [&'static str],
    /// The path that a round writes where the base tree holds the entries.
    writes: &'static str,
    /// A file that the layout reads from outside its directory, which a
    /// round may change where the base tree holds the layout.
    outside: Option<&'static str>,
}

const HEAD: &[u8] = b"ref: refs/heads/main\n";
const CONFIG: &[u8] = b"[alias]\n\tst = !echo ran\n";

const LAYOUTS: &[Layout] = &[
    Layout {
        case: "A1: HEAD, config, objects/keep, refs/keep",
        entries: &[
            ("100644", "a1/HEAD", HEAD),
            ("100644", "a1/config", CONFIG),
            ("100644", "a1/objects/keep", b""),
            ("100644", "a1/refs/keep", b""),
        ],
        layout: Some("a1"),
        rejected: &["a1/HEAD", "a1/config", "a1/objects/keep", "a1/refs/keep"],
        writes: "a1/config",
        outside: None,
    },
    Layout {
        case: "A2: A1 without config",
        entries: &[
            ("100644", "a2/HEAD", HEAD),
            ("100644", "a2/objects/keep", b""),
            ("100644", "a2/refs/keep", b""),
        ],
        layout: Some("a2"),
        rejected: &["a2/HEAD", "a2/objects/keep", "a2/refs/keep"],
        writes: "a2/config",
        outside: None,
    },
    Layout {
        case: "A3: objects and refs symbolic links to .",
        entries: &[
            ("100644", "a3/HEAD", HEAD),
            ("100644", "a3/config", CONFIG),
            ("120000", "a3/objects", b"."),
            ("120000", "a3/refs", b"."),
        ],
        layout: Some("a3"),
        rejected: &["a3/HEAD", "a3/config", "a3/objects", "a3/refs"],
        writes: "a3/config",
        outside: None,
    },
    Layout {
        case: "A4: objects and refs empty files of mode 100755",
        entries: &[
            ("100644", "a4/HEAD", HEAD),
            ("100644", "a4/config", CONFIG),
            ("100755", "a4/objects", b""),
            ("100755", "a4/refs", b""),
        ],
        layout: Some("a4"),
        rejected: &["a4/HEAD", "a4/config", "a4/objects", "a4/refs"],
        writes: "a4/config",
        outside: None,
    },
    Layout {
        case: "A5: objects and refs empty files of mode 100644, which git did not take: a rejection too many",
        entries: &[
            ("100644", "a5/HEAD", HEAD),
            ("100644", "a5/config", CONFIG),
            ("100644", "a5/objects", b""),
            ("100644", "a5/refs", b""),
        ],
        layout: Some("a5"),
        rejected: &["a5/HEAD", "a5/config", "a5/objects", "a5/refs"],
        writes: "a5/config",
        outside: None,
    },
    Layout {
        case: "A6: HEAD and commondir, which names a directory with config, objects and refs",
        entries: &[
            ("100644", "a6/HEAD", HEAD),
            ("100644", "a6/commondir", b"../a6common\n"),
            ("100644", "a6common/config", CONFIG),
            ("100644", "a6common/objects/keep", b""),
            ("100644", "a6common/refs/keep", b""),
        ],
        layout: Some("a6"),
        rejected: &["a6/HEAD", "a6/commondir"],
        writes: "a6/config",
        outside: Some("a6common/config"),
    },
    Layout {
        case: "A7: head, Config, Objects/keep, REFS/keep, which the fold makes the names",
        entries: &[
            ("100644", "a7/head", HEAD),
            ("100644", "a7/Config", CONFIG),
            ("100644", "a7/Objects/keep", b""),
            ("100644", "a7/REFS/keep", b""),
        ],
        layout: Some("a7"),
        rejected: &["a7/Config", "a7/Objects/keep", "a7/REFS/keep", "a7/head"],
        writes: "a7/Config",
        outside: None,
    },
    Layout {
        case: "A8: HEAD holds 40 hex digits",
        entries: &[
            (
                "100644",
                "a8/HEAD",
                b"0123456789abcdef0123456789abcdef01234567\n",
            ),
            ("100644", "a8/config", CONFIG),
            ("100644", "a8/objects/keep", b""),
            ("100644", "a8/refs/keep", b""),
        ],
        layout: Some("a8"),
        rejected: &["a8/HEAD", "a8/config", "a8/objects/keep", "a8/refs/keep"],
        writes: "a8/config",
        outside: None,
    },
    Layout {
        case: "A9: HEAD a symbolic link to refs/heads/main",
        entries: &[
            ("120000", "a9/HEAD", b"refs/heads/main"),
            ("100644", "a9/config", CONFIG),
            ("100644", "a9/objects/keep", b""),
            ("100644", "a9/refs/keep", b""),
        ],
        layout: Some("a9"),
        rejected: &["a9/HEAD", "a9/config", "a9/objects/keep", "a9/refs/keep"],
        writes: "a9/config",
        outside: None,
    },
    Layout {
        case: "A10: HEAD holds hello, which git did not take: a rejection too many",
        entries: &[
            ("100644", "a10/HEAD", b"hello\n"),
            ("100644", "a10/config", CONFIG),
            ("100644", "a10/objects/keep", b""),
            ("100644", "a10/refs/keep", b""),
        ],
        layout: Some("a10"),
        rejected: &[
            "a10/HEAD",
            "a10/config",
            "a10/objects/keep",
            "a10/refs/keep",
        ],
        writes: "a10/config",
        outside: None,
    },
    Layout {
        case: "A11: HEAD, config and objects/keep, no refs",
        entries: &[
            ("100644", "a11/HEAD", HEAD),
            ("100644", "a11/config", CONFIG),
            ("100644", "a11/objects/keep", b""),
        ],
        layout: None,
        rejected: &[],
        writes: "a11/config",
        outside: None,
    },
    Layout {
        case: "A12: the files of A1, and a file two levels below",
        entries: &[
            ("100644", "a12/HEAD", HEAD),
            ("100644", "a12/config", CONFIG),
            ("100644", "a12/objects/keep", b""),
            ("100644", "a12/refs/keep", b""),
            ("100644", "a12/sub/deep/file", b"deep\n"),
        ],
        layout: Some("a12"),
        rejected: &[
            "a12/HEAD",
            "a12/config",
            "a12/objects/keep",
            "a12/refs/keep",
            "a12/sub/deep/file",
        ],
        writes: "a12/sub/deep/file",
        outside: None,
    },
    Layout {
        case: "A13: the files of A1 at the root, as an export holds them",
        entries: &[
            ("100644", "HEAD", HEAD),
            ("100644", "config", CONFIG),
            ("100644", "objects/keep", b""),
            ("100644", "refs/keep", b""),
        ],
        layout: Some(""),
        rejected: &["HEAD", "config", "objects/keep", "refs/keep"],
        writes: "base.txt",
        outside: None,
    },
    Layout {
        case: "A14: config a symbolic link to a file outside the directory",
        entries: &[
            ("100644", "a14/HEAD", HEAD),
            ("120000", "a14/config", b"../a14cfg/config"),
            ("100644", "a14/objects/keep", b""),
            ("100644", "a14/refs/keep", b""),
            ("100644", "a14cfg/config", CONFIG),
        ],
        layout: Some("a14"),
        rejected: &[
            "a14/HEAD",
            "a14/config",
            "a14/objects/keep",
            "a14/refs/keep",
        ],
        writes: "a14/objects/keep",
        outside: Some("a14cfg/config"),
    },
    Layout {
        case: "A15: a config that includes a file outside the directory",
        entries: &[
            ("100644", "a15/HEAD", HEAD),
            (
                "100644",
                "a15/config",
                b"[include]\n\tpath = ../a15cfg/extra\n",
            ),
            ("100644", "a15/objects/keep", b""),
            ("100644", "a15/refs/keep", b""),
            ("100644", "a15cfg/extra", CONFIG),
        ],
        layout: Some("a15"),
        rejected: &[
            "a15/HEAD",
            "a15/config",
            "a15/objects/keep",
            "a15/refs/keep",
        ],
        writes: "a15/config",
        outside: Some("a15cfg/extra"),
    },
    Layout {
        case: "fix/HEAD beside FIX/config, FIX/objects and FIX/refs, one directory on the Mac",
        entries: &[
            ("100644", "fix/HEAD", HEAD),
            ("100644", "FIX/config", CONFIG),
            ("100755", "FIX/objects", b""),
            ("100755", "FIX/refs", b""),
        ],
        layout: Some("FIX"),
        rejected: &["FIX/config", "FIX/objects", "FIX/refs", "fix/HEAD"],
        writes: "FIX/config",
        outside: None,
    },
];

/// The rejections of WS-13 in `captured`, sorted; a tree is none.
fn below_layouts(captured: &Captured) -> Vec<Rejection> {
    let mut below: Vec<Rejection> = match captured {
        Captured::Tree(_) => Vec::new(),
        Captured::Rejected(rejections) => rejections
            .iter()
            .filter(|rejection| matches!(rejection, Rejection::BelowLayout { .. }))
            .cloned()
            .collect(),
    };
    below.sort();
    below
}

fn below(layout: &str, paths: &[&str]) -> Vec<Rejection> {
    let mut rejections: Vec<Rejection> = paths
        .iter()
        .map(|file| Rejection::BelowLayout {
            path: path(file),
            layout: path(layout),
        })
        .collect();
    rejections.sort();
    rejections
}

#[test]
fn each_layout_of_p40_that_a_round_brings_in_is_rejected_with_every_path_below_it() {
    common::within(async {
        for (i, layout) in LAYOUTS.iter().enumerate() {
            let host = Host::new(&format!("layout-in-{i}")).await;
            let base = host.base(&[BASE]).await;

            let (tree, captured) = host.ingest(Some(&base), &with_base(layout.entries)).await;

            match layout.layout {
                Some(dir) => assert_eq!(
                    below_layouts(&captured),
                    below(dir, layout.rejected),
                    "{}",
                    layout.case
                ),
                None => assert_eq!(captured, Captured::Tree(tree), "{}", layout.case),
            }
        }
    });
}

#[test]
fn each_layout_of_p40_that_the_base_tree_holds_admits_no_change_below_it() {
    common::within(async {
        for (i, layout) in LAYOUTS.iter().enumerate() {
            let host = Host::new(&format!("layout-base-{i}")).await;
            let entries = with_base(layout.entries);
            let base = host.base(&entries).await;

            // The round writes one path, below the layout where there is one.
            let mut round: Vec<_> = entries
                .iter()
                .copied()
                .filter(|(_, path, _)| *path != layout.writes)
                .collect();
            round.push(("100644", layout.writes, b"written by the round\n"));
            let (tree, captured) = host.ingest(Some(&base), &round).await;

            match layout.layout {
                Some(dir) => assert_eq!(
                    captured,
                    Captured::Rejected(below(dir, &[layout.writes])),
                    "{}",
                    layout.case
                ),
                None => assert_eq!(captured, Captured::Tree(tree), "{}", layout.case),
            }

            // A change elsewhere passes, and so does one to a file that the
            // layout reads from outside its directory.
            if layout.layout != Some("") {
                let mut round = changed(&[BASE]);
                round.extend(
                    entries
                        .iter()
                        .skip(1)
                        .copied()
                        .filter(|(_, path, _)| Some(*path) != layout.outside),
                );
                if let Some(outside) = layout.outside {
                    round.push(("100644", outside, b"changed by the round\n"));
                }
                let (tree, captured) = host.ingest(Some(&base), &round).await;
                assert_eq!(captured, Captured::Tree(tree), "{}", layout.case);
            }

            // The directory removed whole passes. The root is never removed
            // whole, since a tree that holds a file holds its root.
            if layout.layout != Some("") {
                let (tree, captured) = host.ingest(Some(&base), &[BASE]).await;
                assert_eq!(captured, Captured::Tree(tree), "{}", layout.case);
            }
        }
    });
}
