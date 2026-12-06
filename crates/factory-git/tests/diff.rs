//! The host's diff of VAL-5a, with real `git` against a bare `host.git`: a
//! candidate that moves a protected file, a workflow and a symbolic link
//! holds each old path as a deletion and each new one as an addition, also
//! with `diff.renames` set in `host.git`; and the entries of VAL-5f as a
//! table, one for each change to a symbolic link that probe P-30 lists and
//! one for a link under a new name (SPEC 19.4). The trees are written from
//! their entries, so a link needs no file system that holds one.

mod common;

use std::path::PathBuf;

use common::{Forge, Scratch, cli, git, git_dir};
use factory_core::ecosystem::Rust;
use factory_core::integrity::{Blob, Contents, Entry, Lists, Matched, Outcome, check};
use factory_core::policy::Policy;
use factory_git::{Git as _, Mode, Oid};

/// A bare `host.git` that the forge writes into.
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
        Self {
            forge: Forge::of(&host),
            _scratch: scratch,
            host,
        }
    }

    /// The base and the candidate commit of two trees.
    async fn commits(
        &self,
        base: &[(&str, &str, &[u8])],
        candidate: &[(&str, &str, &[u8])],
    ) -> (Oid, Oid) {
        let base_tree = self.forge.tree(base).await;
        let base = self.forge.commit(&base_tree, &[]).await;
        let tree = self.forge.tree(candidate).await;
        let candidate = self.forge.commit(&tree, &[&base]).await;
        (base, candidate)
    }

    /// Sets `key` to `value` in the configuration of `host.git`.
    async fn config(&self, key: &str, value: &str) {
        git(&[
            git_dir(&self.host).as_os_str(),
            "config".as_ref(),
            key.as_ref(),
            value.as_ref(),
        ])
        .await;
    }
}

/// The path rules over `entries`, with a policy that adds nothing to the
/// built-in lists.
fn rules(entries: &[Entry]) -> factory_core::integrity::Report {
    let policy = Policy::parse(
        b"schema_version = 1\necosystem = \"rust\"\n[verify]\ncommands = [\"make test\"]\n",
    )
    .unwrap_or_else(|error| panic!("{error}"));
    check(
        entries,
        &Lists {
            ecosystem: &Rust,
            policy: &policy,
            instruction_set: &[],
            spec_delta: false,
        },
        &Contents::default(),
    )
}

const WORKFLOW: &[u8] = b"on: push\njobs: {}\n";
const LINTS: &[u8] = b"msrv = \"1.100\"\n";

#[test]
fn a_candidate_that_moves_files_holds_each_old_path_as_a_deletion_and_each_new_one_as_an_addition()
{
    common::within(async {
        let host = Host::new("moves").await;
        // As probe P-40 asked for detection in the repository's own
        // configuration, and the diff of the host detected none.
        host.config("diff.renames", "copies").await;
        let (base, candidate) = host
            .commits(
                &[
                    ("100644", "README.md", b"readme\n"),
                    ("100644", "clippy.toml", LINTS),
                    ("100644", ".github/workflows/ci.yml", WORKFLOW),
                    ("120000", "cfg", b"tools"),
                ],
                &[
                    ("100644", "README.md", b"readme\n"),
                    ("100644", "notes/lints.txt", LINTS),
                    ("100644", "docs/ci-example.yml", WORKFLOW),
                    ("120000", "cfg2", b"tools"),
                ],
            )
            .await;

        let changes = cli().diff(&host.host, &base, &candidate).await.unwrap();

        let got: Vec<(String, Option<Mode>, Option<Mode>)> = changes
            .iter()
            .map(|change| {
                (
                    change.path.to_string(),
                    change.old.as_ref().map(|side| side.mode),
                    change.new.as_ref().map(|side| side.mode),
                )
            })
            .collect();
        let deleted = |path: &str, mode| (path.to_owned(), Some(mode), None);
        let added = |path: &str, mode| (path.to_owned(), None, Some(mode));
        assert_eq!(
            got,
            [
                deleted(".github/workflows/ci.yml", Mode::Regular),
                deleted("cfg", Mode::Link),
                added("cfg2", Mode::Link),
                deleted("clippy.toml", Mode::Regular),
                added("docs/ci-example.yml", Mode::Regular),
                added("notes/lints.txt", Mode::Regular),
            ]
        );
        // The objects at the two paths of a move are the same.
        assert_eq!(changes[1].old, changes[2].new);

        // So the rules see the old paths: the workflow rule fails, the
        // protected path is flagged, and the link is flagged at both.
        let entries = cli()
            .integrity_entries(&host.host, &base, &candidate)
            .await
            .unwrap();
        let report = rules(&entries);
        assert_eq!(report.workflow.outcome, Outcome::Fail);
        assert_eq!(
            report.workflow.findings[0].path,
            b".github/workflows/ci.yml"
        );
        assert!(
            report
                .protected_path
                .findings
                .iter()
                .any(|finding| finding.path == b"clippy.toml"),
            "{:?}",
            report.protected_path
        );
        let links: Vec<&[u8]> = report
            .symbolic_link
            .findings
            .iter()
            .map(|finding| finding.path.as_slice())
            .collect();
        assert_eq!(links, [b"cfg".as_slice(), b"cfg2"]);
    });
}

#[test]
fn the_diff_applies_no_attribute_of_the_candidate() {
    common::within(async {
        let host = Host::new("attributes").await;
        // An attribute that would make the file binary and hide its diff, and
        // a filter that names a program: the raw diff reads neither.
        let (base, candidate) = host
            .commits(
                &[("100644", "a.txt", b"one\n")],
                &[
                    ("100644", ".gitattributes", b"*.txt -diff filter=evil\n"),
                    ("100644", "a.txt", b"two\n"),
                ],
            )
            .await;
        host.config("filter.evil.clean", "false").await;
        host.config("filter.evil.required", "true").await;

        let changes = cli().diff(&host.host, &base, &candidate).await.unwrap();

        let paths: Vec<String> = changes.iter().map(|c| c.path.to_string()).collect();
        assert_eq!(paths, [".gitattributes", "a.txt"]);
    });
}

/// One change to a symbolic link of P-30, with what the diff holds of it.
struct LinkCase {
    change: &'static str,
    base: &'static [(&'static str, &'static str, &'static [u8])],
    candidate: &'static [(&'static str, &'static str, &'static [u8])],
    /// Each path of the diff, with the side of the base and of the
    /// candidate: `f` a file, `l` a link, `-` nothing.
    entries: &'static [(&'static str, char, char)],
    /// The paths that the link rule flags, each with the target that the
    /// listing names.
    flagged: &'static [(&'static str, &'static str)],
}

const README: (&str, &str, &[u8]) = ("100644", "README.md", b"readme\n");
const CONFIG: (&str, &str, &[u8]) = ("100644", "tools/cfg/config.toml", b"[alias]\n");

/// The changes of P-30, and a link under a new name. The rule reads modes
/// and no path (VAL-5f), so the link that P-30 put at the configuration
/// directory of a build tool is a link at `.tool` here.
const LINK_CASES: &[LinkCase] = &[
    LinkCase {
        change: "a new link to a directory, at a name that held nothing",
        base: &[README, CONFIG],
        candidate: &[README, CONFIG, ("120000", ".tool", b"tools/cfg")],
        entries: &[(".tool", '-', 'l')],
        flagged: &[(".tool", "tools/cfg")],
    },
    LinkCase {
        change: "a link that now points at another file",
        base: &[
            README,
            ("120000", "clippy.toml", b"cfg/clippy.toml"),
            ("100644", "cfg/clippy.toml", LINTS),
            ("100644", "old/a.toml", LINTS),
        ],
        candidate: &[
            README,
            ("120000", "clippy.toml", b"old/a.toml"),
            ("100644", "cfg/clippy.toml", LINTS),
            ("100644", "old/a.toml", LINTS),
        ],
        entries: &[("clippy.toml", 'l', 'l')],
        flagged: &[("clippy.toml", "old/a.toml")],
    },
    LinkCase {
        change: "a file replaced by a link",
        base: &[
            README,
            ("100644", "deny.toml", b"[bans]\n"),
            ("100644", "cfg/clippy.toml", LINTS),
        ],
        candidate: &[
            README,
            ("120000", "deny.toml", b"cfg/clippy.toml"),
            ("100644", "cfg/clippy.toml", LINTS),
        ],
        entries: &[("deny.toml", 'f', 'l')],
        flagged: &[("deny.toml", "cfg/clippy.toml")],
    },
    LinkCase {
        change: "a tracked directory replaced by a link",
        base: &[README, ("100644", "docs/specs/x.md", b"spec\n")],
        candidate: &[README, ("120000", "docs/specs", b"../elsewhere")],
        entries: &[("docs/specs", '-', 'l'), ("docs/specs/x.md", 'f', '-')],
        flagged: &[("docs/specs", "../elsewhere")],
    },
    LinkCase {
        change: "a link removed",
        base: &[README, CONFIG, ("120000", "gone", b"tools")],
        candidate: &[README, CONFIG],
        entries: &[("gone", 'l', '-')],
        flagged: &[("gone", "tools")],
    },
    LinkCase {
        change: "the file that a link of the base points at changed",
        base: &[
            README,
            ("120000", "clippy.toml", b"cfg/clippy.toml"),
            ("100644", "cfg/clippy.toml", LINTS),
        ],
        candidate: &[
            README,
            ("120000", "clippy.toml", b"cfg/clippy.toml"),
            ("100644", "cfg/clippy.toml", b"msrv = \"1.99\"\n"),
        ],
        entries: &[("cfg/clippy.toml", 'f', 'f')],
        flagged: &[],
    },
    LinkCase {
        change: "a link replaced by a file",
        base: &[README, ("120000", "notes.md", b"README.md")],
        candidate: &[README, ("100644", "notes.md", b"notes\n")],
        entries: &[("notes.md", 'l', 'f')],
        flagged: &[("notes.md", "README.md")],
    },
    LinkCase {
        change: "a link replaced by a directory with one file",
        base: &[README, CONFIG, ("120000", "dl", b"tools")],
        candidate: &[README, CONFIG, ("100644", "dl/a", b"a\n")],
        entries: &[("dl", 'l', '-'), ("dl/a", '-', 'f')],
        flagged: &[("dl", "tools")],
    },
    LinkCase {
        change: "a link under a new name",
        base: &[README, CONFIG, ("120000", "cfg", b"tools")],
        candidate: &[README, CONFIG, ("120000", "cfg2", b"tools")],
        entries: &[("cfg", 'l', '-'), ("cfg2", '-', 'l')],
        flagged: &[("cfg", "tools"), ("cfg2", "tools")],
    },
];

fn kind(blob: Option<&Blob>) -> char {
    match blob {
        None => '-',
        Some(Blob::File) => 'f',
        Some(Blob::Link { .. }) => 'l',
    }
}

#[test]
fn each_change_to_a_symbolic_link_of_p30_draws_the_link_rule_as_val_5f_says() {
    common::within(async {
        for (i, case) in LINK_CASES.iter().enumerate() {
            let host = Host::new(&format!("link-{i}")).await;
            let (base, candidate) = host.commits(case.base, case.candidate).await;

            let entries = cli()
                .integrity_entries(&host.host, &base, &candidate)
                .await
                .unwrap();

            let got: Vec<(String, char, char)> = entries
                .iter()
                .map(|entry| {
                    (
                        String::from_utf8_lossy(&entry.path).into_owned(),
                        kind(entry.base.as_ref()),
                        kind(entry.candidate.as_ref()),
                    )
                })
                .collect();
            let expected: Vec<(String, char, char)> = case
                .entries
                .iter()
                .map(|(path, base, candidate)| ((*path).to_owned(), *base, *candidate))
                .collect();
            assert_eq!(got, expected, "{}", case.change);

            let report = rules(&entries).symbolic_link;
            let flagged: Vec<(String, String)> = report
                .findings
                .iter()
                .map(|finding| {
                    let Matched::Link { target } = &finding.matched else {
                        panic!("{}: {finding:?}", case.change);
                    };
                    (
                        String::from_utf8_lossy(&finding.path).into_owned(),
                        String::from_utf8_lossy(target).into_owned(),
                    )
                })
                .collect();
            let expected: Vec<(String, String)> = case
                .flagged
                .iter()
                .map(|(path, target)| ((*path).to_owned(), (*target).to_owned()))
                .collect();
            assert_eq!(flagged, expected, "{}", case.change);
            let outcome = if case.flagged.is_empty() {
                Outcome::Pass
            } else {
                Outcome::Flag
            };
            assert_eq!(report.outcome, outcome, "{}", case.change);
        }
        // The link at a name that held nothing is what only the link rule
        // sees: no pattern of the protected-path rule matches it (VAL-5f).
        let host = Host::new("link-alone").await;
        let case = &LINK_CASES[0];
        let (base, candidate) = host.commits(case.base, case.candidate).await;
        let entries = cli()
            .integrity_entries(&host.host, &base, &candidate)
            .await
            .unwrap();
        assert_eq!(rules(&entries).protected_path.outcome, Outcome::Pass);
    });
}

/// SEC-13: the message that the integrity stage searches is the whole
/// message of the candidate, byte for byte, and none of its header.
#[test]
fn the_message_of_a_candidate_is_read_whole_and_without_its_header() {
    common::within(async {
        let host = Host::new("message").await;
        let tree = host.forge.tree(&[("100644", "a.txt", b"a\n")]).await;
        let message = "fix: a subject\n\nFactory-Issue: 7\nCo-authored-by: x <1+x@example>\n";
        let identity = factory_git::Identity {
            name: "sf-app[bot]".to_owned(),
            email: "1+sf-app[bot]@users.noreply.github.com".to_owned(),
        };
        let commit = cli()
            .commit_candidate(
                &host.host,
                &factory_git::Candidate {
                    tree: &tree,
                    parents: &[],
                    message,
                    identity: &identity,
                    seconds: 1_795_000_000,
                },
            )
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        let read = cli()
            .commit_message(&host.host, &commit)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(read, message.as_bytes());
    });
}
