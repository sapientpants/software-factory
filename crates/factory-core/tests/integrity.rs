//! The path rules of the integrity check that M1a builds (11.3): the
//! examples of VAL-5e and VAL-5f as tables, the built-in lists, the patterns
//! of policy beside them, and the listing of VAL-3 and VAL-3b with the cases
//! of the row "Outbound text" of 19.4.

use factory_core::ecosystem::{Ecosystem, Rust};
use factory_core::integrity::{
    Blob, DENIED, Entry, INSTRUCTION_SET, LISTING_CAP, Lists, Matched, Outcome, PROTECTED, Report,
    Rule, SPECIFICATIONS, WORKFLOWS, check,
};
use factory_core::path_pattern::PathPattern;
use factory_core::policy::Policy;

/// A policy that adds nothing to the built-in lists.
const MINIMAL: &str =
    "schema_version = 1\necosystem = \"rust\"\n[verify]\ncommands = [\"make test\"]\n";

fn policy(extra: &str) -> Policy {
    Policy::parse(format!("{MINIMAL}{extra}").as_bytes()).unwrap_or_else(|error| panic!("{error}"))
}

/// A regular file that the candidate adds.
fn added(path: &str) -> Entry {
    Entry {
        path: path.into(),
        base: None,
        candidate: Some(Blob::File),
    }
}

/// A regular file that the candidate changes.
fn changed(path: &str) -> Entry {
    Entry {
        path: path.into(),
        base: Some(Blob::File),
        candidate: Some(Blob::File),
    }
}

fn link(target: &str) -> Blob {
    Blob::Link {
        target: target.into(),
    }
}

fn check_with(entries: &[Entry], policy: &Policy) -> Report {
    check_set(entries, policy, &[])
}

/// The check with the files of an instruction set, outside a
/// `type:spec-delta` issue.
fn check_set(entries: &[Entry], policy: &Policy, instruction_set: &[Vec<u8>]) -> Report {
    check(
        entries,
        &Lists {
            ecosystem: &Rust,
            policy,
            instruction_set,
            spec_delta: false,
        },
    )
}

/// The files of the instruction set of two tests.
fn instruction_set() -> [Vec<u8>; 2] {
    [b"GLOSSARY.md".to_vec(), b"docs/agents/domain.md".to_vec()]
}

fn checked(entries: &[Entry]) -> Report {
    check_with(entries, &policy(""))
}

/// The rules that did not pass, each with its outcome.
fn outcomes(report: &Report) -> Vec<(Rule, Outcome)> {
    report
        .rules()
        .into_iter()
        .filter(|rule| rule.outcome != Outcome::Pass)
        .map(|rule| (rule.rule, rule.outcome))
        .collect()
}

/// The examples of VAL-5e that M1a builds: the workflow rule and the name
/// of a build script. The rows of `package.build` and of the dependency
/// rule are M1b's, and the locked paths M3's (22).
#[test]
fn the_examples_of_val_5e() {
    let cases: &[(&str, &[(Rule, Outcome)])] = &[
        (
            ".github/workflows/ci.yml",
            &[
                (Rule::Workflow, Outcome::Fail),
                (Rule::ProtectedPath, Outcome::Flag),
            ],
        ),
        (
            ".GitHub/workflows/ci.yml",
            &[
                (Rule::Workflow, Outcome::Fail),
                (Rule::ProtectedPath, Outcome::Flag),
            ],
        ),
        (
            "sub/.github/workflows/ci.yml",
            &[(Rule::ProtectedPath, Outcome::Flag)],
        ),
        ("crates/a/build.rs", &[(Rule::BuildScript, Outcome::Flag)]),
        ("src/build.rs", &[(Rule::BuildScript, Outcome::Flag)]),
    ];
    for (path, expected) in cases {
        assert_eq!(outcomes(&checked(&[changed(path)])), *expected, "{path}");
    }
    // A build script that the candidate removes is neither new nor changed.
    let removed = Entry {
        path: "crates/a/build.rs".into(),
        base: Some(Blob::File),
        candidate: None,
    };
    assert_eq!(outcomes(&checked(&[removed])), []);
}

/// The examples of VAL-5f. Each entry is checked alone but the last, which
/// is the two entries of a link that moved.
#[test]
fn the_examples_of_val_5f() {
    let link_only: &[(Rule, Outcome)] = &[(Rule::SymbolicLink, Outcome::Flag)];
    let with_protected: &[(Rule, Outcome)] = &[
        (Rule::ProtectedPath, Outcome::Flag),
        (Rule::SymbolicLink, Outcome::Flag),
    ];
    let new_link = |path: &str, target: &str| Entry {
        path: path.into(),
        base: None,
        candidate: Some(link(target)),
    };
    let cases: Vec<(Entry, &[(Rule, Outcome)])> = vec![
        (new_link(".cargo", "tools/cfg"), link_only),
        (new_link("docs", "elsewhere"), link_only),
        (
            Entry {
                path: "clippy.toml".into(),
                base: Some(link("cfg/a.toml")),
                candidate: Some(link("cfg/b.toml")),
            },
            with_protected,
        ),
        (
            Entry {
                path: "notes.md".into(),
                base: Some(link("other.md")),
                candidate: Some(Blob::File),
            },
            link_only,
        ),
        (new_link(".github", "gh"), link_only),
        (new_link(".github/workflows", "wf"), with_protected),
        (
            new_link(".github/workflows/ci.yml", "ci.yml"),
            &[
                (Rule::Workflow, Outcome::Fail),
                (Rule::ProtectedPath, Outcome::Flag),
                (Rule::SymbolicLink, Outcome::Flag),
            ],
        ),
        (new_link("target", "/tmp/out"), link_only),
        (changed("tools/cfg/config.toml"), &[]),
    ];
    for (entry, expected) in cases {
        let path = String::from_utf8_lossy(&entry.path).into_owned();
        assert_eq!(outcomes(&checked(&[entry])), expected, "{path}");
    }

    let moved = checked(&[
        new_link("cfg2", "tools/cfg"),
        Entry {
            path: "cfg".into(),
            base: Some(link("tools/cfg")),
            candidate: None,
        },
    ]);
    assert_eq!(outcomes(&moved), link_only);
    assert_eq!(
        moved.symbolic_link.listing().paths,
        ["cfg -> tools/cfg", "cfg2 -> tools/cfg"]
    );
}

#[test]
fn the_listing_of_a_link_shows_the_target_the_candidate_holds() {
    let report = checked(&[
        Entry {
            path: "a".into(),
            base: Some(link("old")),
            candidate: Some(link("new target")),
        },
        Entry {
            path: "b".into(),
            base: Some(link("gone")),
            candidate: Some(Blob::File),
        },
    ]);
    assert_eq!(
        report.symbolic_link.listing().paths,
        [r#"a -> "new target""#, "b -> gone"]
    );
}

/// The patterns that the protected-path rule names for each path.
fn protected(report: &Report) -> Vec<(String, String)> {
    report
        .protected_path
        .findings
        .iter()
        .map(|finding| {
            (
                String::from_utf8_lossy(&finding.path).into_owned(),
                match &finding.matched {
                    Matched::Pattern(pattern) => pattern.clone(),
                    Matched::Link { .. } => String::new(),
                },
            )
        })
        .collect()
}

#[test]
fn every_built_in_pattern_is_readable() {
    let lists = [
        PROTECTED,
        DENIED,
        Rust.protected_patterns(),
        Rust.denied_patterns(),
        Rust.build_script_patterns(),
        &[WORKFLOWS, SPECIFICATIONS],
    ];
    for pattern in lists.concat() {
        assert!(PathPattern::new(pattern).is_ok(), "{pattern}");
    }
}

/// `CLAUDE.local.md` is in both built-in lists (VAL-5h), and the names of
/// VAL-5j are protected.
#[test]
fn the_built_in_lists_hold_the_names_of_val_5h_and_val_5j() {
    assert!(PROTECTED.contains(&"CLAUDE.local.md"));
    assert!(DENIED.contains(&"CLAUDE.local.md"));
    let val_5j = [
        "clippy.toml",
        ".clippy.toml",
        "rustfmt.toml",
        ".rustfmt.toml",
        "nextest.toml",
        "deny.toml",
        ".deny.toml",
        "deny.exceptions.toml",
        ".deny.exceptions.toml",
        "rust-toolchain.toml",
        "rust-toolchain",
        ".cargo/**",
    ];
    let mut names = Rust.protected_patterns().to_vec();
    names.sort_unstable();
    let mut expected = val_5j.to_vec();
    expected.sort_unstable();
    assert_eq!(names, expected);
}

/// Each built-in protected pattern flags a change at any depth (VAL-5b),
/// under the fold (VAL-5d), and the files that VAL-5j says a tool reads.
#[test]
fn a_built_in_protected_path_is_flagged_at_any_depth() {
    let cases = [
        ("AGENTS.md", "AGENTS.md"),
        ("sub/agents.MD", "AGENTS.md"),
        ("CLAUDE.md", "CLAUDE.md"),
        (".claude/settings.json", ".claude/**"),
        ("x/.mcp.json", ".mcp.json"),
        (".factory/policy.toml", ".factory/**"),
        (".GitHub/CODEOWNERS", ".github/**"),
        ("docs/CODEOWNERS", "CODEOWNERS"),
        ("a/.gitattributes", ".gitattributes"),
        (".gitignore", ".gitignore"),
        ("crates/x/Clippy.toml", "clippy.toml"),
        (".config/nextest.toml", "nextest.toml"),
        (".config/deny.toml", "deny.toml"),
        (".cargo/deny.exceptions.toml", "deny.exceptions.toml"),
        ("rust-toolchain", "rust-toolchain"),
    ];
    for (path, pattern) in cases {
        let report = checked(&[changed(path)]);
        assert!(
            protected(&report).contains(&(path.to_owned(), pattern.to_owned())),
            "{path}: {:?}",
            protected(&report)
        );
        assert_eq!(report.protected_path.outcome, Outcome::Flag, "{path}");
    }
    assert_eq!(
        protected(&checked(&[changed(".cargo/deny.exceptions.toml")])),
        [
            (
                ".cargo/deny.exceptions.toml".to_owned(),
                ".cargo/**".to_owned()
            ),
            (
                ".cargo/deny.exceptions.toml".to_owned(),
                "deny.exceptions.toml".to_owned()
            ),
        ]
    );
    assert_eq!(outcomes(&checked(&[changed("src/lib.rs")])), []);
}

/// An added path that the deny list matches fails (11.3, VAL-5h); a change
/// to such a path that the base holds, or its removal, is flagged alone.
#[test]
fn the_deny_list_reads_added_paths() {
    assert_eq!(
        outcomes(&checked(&[added("sub/claude.LOCAL.md")])),
        [
            (Rule::ProtectedPath, Outcome::Flag),
            (Rule::DenyList, Outcome::Fail)
        ]
    );
    assert_eq!(
        outcomes(&checked(&[added("target/debug/app")])),
        [(Rule::DenyList, Outcome::Fail)]
    );
    assert_eq!(
        outcomes(&checked(&[added("crates/a/target/x.o")])),
        [(Rule::DenyList, Outcome::Fail)]
    );
    assert_eq!(
        outcomes(&checked(&[changed("CLAUDE.local.md")])),
        [(Rule::ProtectedPath, Outcome::Flag)]
    );
    let removed = Entry {
        path: "CLAUDE.local.md".into(),
        base: Some(Blob::File),
        candidate: None,
    };
    assert_eq!(
        outcomes(&checked(&[removed])),
        [(Rule::ProtectedPath, Outcome::Flag)]
    );
    // A link at that name is a path that the pattern matches.
    let linked = Entry {
        path: "CLAUDE.local.md".into(),
        base: None,
        candidate: Some(link("AGENTS.md")),
    };
    assert_eq!(
        outcomes(&checked(&[linked])),
        [
            (Rule::ProtectedPath, Outcome::Flag),
            (Rule::SymbolicLink, Outcome::Flag),
            (Rule::DenyList, Outcome::Fail)
        ]
    );
    let report = checked(&[added("target/a"), added("CLAUDE.local.md")]);
    let denied: Vec<_> = report
        .deny_list
        .findings
        .iter()
        .map(|finding| (finding.path.clone(), finding.matched.clone()))
        .collect();
    assert_eq!(
        denied,
        [
            (
                b"CLAUDE.local.md".to_vec(),
                Matched::Pattern("CLAUDE.local.md".to_owned())
            ),
            (
                b"target/a".to_vec(),
                Matched::Pattern("target/**".to_owned())
            ),
        ]
    );
}

/// The patterns of `protected_extra` and the instruction directories are
/// read beside the built-in list (11.3, 16.2), as policy wrote them.
#[test]
fn the_lists_of_policy_are_read_beside_the_built_in_list() {
    let policy = policy(
        "[instructions]\ndirectories = [\"/guides/**\"]\n[paths]\nprotected_extra = [\"mise.toml\", \"/top.md\", \"AGENTS.md\"]\n",
    );
    let report = check_with(
        &[
            changed("mise.toml"),
            changed("sub/mise.toml"),
            changed("top.md"),
            changed("sub/top.md"),
            changed("guides/a.md"),
            changed("sub/guides/a.md"),
            changed("AGENTS.md"),
        ],
        &policy,
    );
    assert_eq!(
        protected(&report),
        [
            ("AGENTS.md".to_owned(), "AGENTS.md".to_owned()),
            ("guides/a.md".to_owned(), "/guides/**".to_owned()),
            ("mise.toml".to_owned(), "mise.toml".to_owned()),
            ("sub/mise.toml".to_owned(), "mise.toml".to_owned()),
            ("top.md".to_owned(), "/top.md".to_owned()),
        ]
    );
    // The default instruction directory is `/docs/**` (16.2).
    assert_eq!(
        protected(&checked(&[changed("docs/a.md")])),
        [("docs/a.md".to_owned(), "/docs/**".to_owned())]
    );
}

/// `docs/specs/**` is protected outside a `type:spec-delta` issue (11.3).
#[test]
fn a_spec_delta_issue_changes_the_specifications_without_a_flag() {
    let policy = policy("[instructions]\ndirectories = []\n");
    let entries = [changed("sub/docs/specs/a.md")];
    let lists = |spec_delta| Lists {
        ecosystem: &Rust,
        policy: &policy,
        instruction_set: &[],
        spec_delta,
    };
    assert_eq!(
        protected(&check(&entries, &lists(false))),
        [("sub/docs/specs/a.md".to_owned(), "docs/specs/**".to_owned())]
    );
    assert_eq!(protected(&check(&entries, &lists(true))), []);
}

/// A file of the instruction set is an exact path, equal to a path of the
/// diff under the fold (VAL-5e), and named under `[instruction-set]`.
#[test]
fn a_file_of_the_instruction_set_is_an_exact_path() {
    let policy = policy("");
    let report = check_set(
        &[
            changed("glossary.MD"),
            changed("sub/GLOSSARY.md"),
            changed("docs/agents/domain.md"),
        ],
        &policy,
        &instruction_set(),
    );
    assert_eq!(
        protected(&report),
        [
            ("docs/agents/domain.md".to_owned(), "/docs/**".to_owned()),
            (
                "docs/agents/domain.md".to_owned(),
                INSTRUCTION_SET.to_owned()
            ),
            ("glossary.MD".to_owned(), INSTRUCTION_SET.to_owned()),
        ]
    );
}

/// The lists of the example of VAL-3b, as `protected_extra`, and no
/// instruction directory.
fn example_policy() -> Policy {
    policy(
        "[instructions]\ndirectories = []\n[paths]\nprotected_extra = [\"crates/**\", \"xtask/**\", \"mise.toml\", \"Cargo.toml\"]\n",
    )
}

/// The example of VAL-3b: `mise.toml`, the `Cargo.toml` at the root, 57
/// files under `crates/`, one of them a manifest, and three under `xtask/`.
#[test]
fn the_example_of_val_3b() {
    let mut entries = vec![changed("mise.toml"), changed("Cargo.toml")];
    entries.push(changed("crates/factory-core/Cargo.toml"));
    entries.extend((0..56).map(|n| changed(&format!("crates/factory-core/src/f{n:02}.rs"))));
    entries.extend(
        [
            "xtask/src/check.rs",
            "xtask/src/main.rs",
            "xtask/tests/x.rs",
        ]
        .map(changed),
    );
    // The order of the entries decides nothing.
    entries.reverse();

    let listing = check_with(&entries, &example_policy())
        .protected_path
        .listing();

    assert_eq!(
        listing.summary,
        [
            "mise.toml (1)",
            "Cargo.toml (2)",
            "xtask/** (3)",
            "crates/** (57)"
        ]
    );
    assert_eq!(
        listing.paths[..7],
        [
            "mise.toml (mise.toml)",
            "Cargo.toml (Cargo.toml)",
            "crates/factory-core/Cargo.toml (Cargo.toml)",
            "xtask/src/check.rs (xtask/**)",
            "xtask/src/main.rs (xtask/**)",
            "xtask/tests/x.rs (xtask/**)",
            "crates/factory-core/Cargo.toml (crates/**)",
        ]
    );
    assert_eq!(
        listing.paths.last().map(String::as_str),
        Some("crates/factory-core/src/f48.rs (crates/**)")
    );
    assert_eq!(listing.paths.len(), 1 + 2 + 3 + 50);
    assert_eq!(listing.left_out, 7);
}

/// A path that two patterns match is counted and named under each (VAL-3b).
#[test]
fn a_path_that_two_patterns_match_is_named_under_each() {
    let report = check_with(
        &[changed("crates/factory-core/Cargo.toml")],
        &example_policy(),
    );
    let listing = report.protected_path.listing();
    assert_eq!(listing.summary, ["Cargo.toml (1)", "crates/** (1)"]);
    assert_eq!(
        listing.paths,
        [
            "crates/factory-core/Cargo.toml (Cargo.toml)",
            "crates/factory-core/Cargo.toml (crates/**)",
        ]
    );
    assert_eq!(listing.left_out, 0);
}

/// The files of the instruction set are one group under `[instruction-set]`,
/// and a file that a pattern matches as well is named under both (VAL-3b).
#[test]
fn the_files_of_the_instruction_set_are_one_group() {
    let policy = policy("[paths]\nprotected_extra = [\"zeta.md\"]\n");
    let report = check_set(
        &[
            changed("GLOSSARY.md"),
            changed("docs/agents/domain.md"),
            changed("zeta.md"),
        ],
        &policy,
        &instruction_set(),
    );
    let listing = report.protected_path.listing();
    assert_eq!(
        listing.summary,
        ["/docs/** (1)", "zeta.md (1)", "[instruction-set] (2)"]
    );
    assert_eq!(
        listing.paths,
        [
            "docs/agents/domain.md (/docs/**)",
            "zeta.md (zeta.md)",
            "GLOSSARY.md ([instruction-set])",
            "docs/agents/domain.md ([instruction-set])",
        ]
    );
}

/// The cap holds for each pattern of the protected-path rule (VAL-3b) and
/// for the rule as a whole elsewhere (VAL-3); the summary is never cut.
#[test]
fn a_pattern_that_matched_more_paths_than_the_cap_is_cut_at_the_cap() {
    let entries: Vec<Entry> = (0..LISTING_CAP + 2)
        .map(|n| changed(&format!("crates/c{n:03}/build.rs")))
        .chain([changed("mise.toml")])
        .collect();
    let report = check_with(&entries, &example_policy());

    let listing = report.protected_path.listing();
    assert_eq!(listing.summary, ["mise.toml (1)", "crates/** (52)"]);
    assert_eq!(listing.paths.len(), 1 + LISTING_CAP);
    assert_eq!(
        listing.paths.last().map(String::as_str),
        Some("crates/c049/build.rs (crates/**)")
    );
    assert_eq!(listing.left_out, 2);

    let build_scripts = report.build_script.listing();
    assert_eq!(build_scripts.summary, Vec::<String>::new());
    assert_eq!(build_scripts.paths.len(), LISTING_CAP);
    assert_eq!(build_scripts.paths[0], "crates/c000/build.rs");
    assert_eq!(build_scripts.left_out, 2);
    // The journal holds every path (VAL-3).
    assert_eq!(report.build_script.findings.len(), LISTING_CAP + 2);
}

/// Patterns of one count stand in the byte order of the patterns as they
/// are written, and every path is written as GH-5c says.
#[test]
fn patterns_of_one_count_stand_in_byte_order_and_paths_in_their_form() {
    let policy = policy(
        "[instructions]\ndirectories = []\n[paths]\nprotected_extra = [\"b/**\", \"a/**\"]\n",
    );
    let report = check_with(&[changed("b/x y.md"), changed("a/new\nline.md")], &policy);
    let listing = report.protected_path.listing();
    assert_eq!(listing.summary, ["a/** (1)", "b/** (1)"]);
    assert_eq!(
        listing.paths,
        [r#""a/new\nline.md" (a/**)"#, r#""b/x y.md" (b/**)"#]
    );
}

/// Each rule has a name of its own, which the journal, the feedback and the
/// listing write (VAL-3, VAL-4).
#[test]
fn each_rule_has_a_name_of_its_own() {
    let names = [
        Rule::Workflow,
        Rule::ProtectedPath,
        Rule::BuildScript,
        Rule::SymbolicLink,
        Rule::DenyList,
    ]
    .map(Rule::name);
    assert_eq!(
        names,
        [
            "workflow",
            "protected path",
            "build script",
            "symbolic link",
            "deny list"
        ]
    );
}

/// Each outcome has a name, which the journal records.
#[test]
fn each_outcome_has_a_name_of_its_own() {
    assert_eq!(
        [Outcome::Pass, Outcome::Flag, Outcome::Fail].map(Outcome::name),
        ["pass", "flag", "fail"]
    );
}

/// The rules to change are those of [`Report::rules`], in its order.
#[test]
fn the_rules_to_change_are_the_rules_in_their_order() {
    let mut report = checked(&[]);
    let names: Vec<Rule> = report.rules().iter().map(|rule| rule.rule).collect();
    let changed: Vec<Rule> = report.rules_mut().iter().map(|rule| rule.rule).collect();
    assert_eq!(names, changed);
}
