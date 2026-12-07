//! The path rules of the integrity check that M1a and M1b build (11.3): the
//! examples of VAL-5e and VAL-5f as tables, the built-in lists, the patterns
//! of policy beside them, and the listing of VAL-3 and VAL-3b with the cases
//! of the row "Outbound text" of 19.4.

use factory_core::ecosystem::{Ecosystem, Rust};
use factory_core::integrity::{
    ATTRIBUTES, Attributes, Blob, Contents, DENIED, Entry, INSTRUCTION_SET, LARGE_DIFF_BYTES,
    LARGE_DIFF_LINES, LARGE_FILE_BYTES, LARGE_FILE_LINES, LISTING_CAP, Lists, Matched, Outcome,
    PROTECTED, Report, Rule, SPECIFICATIONS, State, WORKFLOWS, check,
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
        candidate: Some(text()),
        ..Entry::default()
    }
}

/// A regular file that the candidate changes.
fn changed(path: &str) -> Entry {
    Entry {
        path: path.into(),
        base: Some(text()),
        candidate: Some(text()),
        ..Entry::default()
    }
}

/// A text file, by its blob.
fn text() -> Blob {
    file("t", false)
}

/// A file whose blob is `object`, binary or text by content (VAL-5a).
fn file(object: &str, binary: bool) -> Blob {
    Blob::File {
        object: object.to_owned(),
        binary,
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
            size_strikes: 0,
        },
        &Contents::default(),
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

/// The examples of VAL-5e that match a path alone: the workflow rule and the
/// name of a build script. The rows of `package.build` and of the dependency
/// rule read a file ([`the_examples_of_val_5e_that_read_a_manifest`]), and
/// the locked paths are M3's (22).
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
        base: Some(text()),
        candidate: None,
        ..Entry::default()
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
        ..Entry::default()
    };
    let cases: Vec<(Entry, &[(Rule, Outcome)])> = vec![
        (new_link(".cargo", "tools/cfg"), link_only),
        (new_link("docs", "elsewhere"), link_only),
        (
            Entry {
                path: "clippy.toml".into(),
                base: Some(link("cfg/a.toml")),
                candidate: Some(link("cfg/b.toml")),
                ..Entry::default()
            },
            with_protected,
        ),
        (
            Entry {
                path: "notes.md".into(),
                base: Some(link("other.md")),
                candidate: Some(text()),
                ..Entry::default()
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
            ..Entry::default()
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
            ..Entry::default()
        },
        Entry {
            path: "b".into(),
            base: Some(link("gone")),
            candidate: Some(text()),
            ..Entry::default()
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
                    _ => String::new(),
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
        Rust.manifest_patterns(),
        Rust.lockfile_patterns(),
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
        base: Some(text()),
        candidate: None,
        ..Entry::default()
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
        ..Entry::default()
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
        size_strikes: 0,
    };
    assert_eq!(
        protected(&check(&entries, &lists(false), &Contents::default())),
        [("sub/docs/specs/a.md".to_owned(), "docs/specs/**".to_owned())]
    );
    assert_eq!(
        protected(&check(&entries, &lists(true), &Contents::default())),
        []
    );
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
        Rule::Dependency,
        Rule::SymbolicLink,
        Rule::SizeBudget,
        Rule::DenyList,
    ]
    .map(Rule::name);
    assert_eq!(
        names,
        [
            "workflow",
            "protected path",
            "build script",
            "dependency",
            "symbolic link",
            "size budget",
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

// The build script that a manifest names, and the dependency rule (VAL-5e,
// VAL-5g).

const PACKAGE: &str = "[package]\nname = \"a\"\nversion = \"0.1.0\"\n";

/// The check with the files of each tree in `base` and `candidate`.
fn check_files(entries: &[Entry], base: &[(&str, &str)], candidate: &[(&str, &str)]) -> Report {
    let files = |files: &[(&str, &str)]| {
        files
            .iter()
            .map(|(path, text)| (path.as_bytes().to_vec(), text.as_bytes().to_vec()))
            .collect()
    };
    let policy = policy("");
    check(
        entries,
        &Lists {
            ecosystem: &Rust,
            policy: &policy,
            instruction_set: &[],
            spec_delta: false,
            size_strikes: 0,
        },
        &Contents {
            base: files(base),
            candidate: files(candidate),
        },
    )
}

/// A regular file that the candidate removes.
fn removed(path: &str) -> Entry {
    Entry {
        path: path.into(),
        base: Some(text()),
        candidate: None,
        ..Entry::default()
    }
}

/// The paths of a rule's findings, each with what drew it, in short.
fn drawn(rule: &factory_core::integrity::RuleReport) -> Vec<(String, String)> {
    rule.findings
        .iter()
        .map(|finding| {
            let path = String::from_utf8_lossy(&finding.path).into_owned();
            let what = match &finding.matched {
                Matched::Pattern(pattern) => pattern.clone(),
                Matched::Link { .. } => "link".to_owned(),
                Matched::NamedBy { manifest } => {
                    format!("named by {}", String::from_utf8_lossy(manifest))
                }
                Matched::BuildKey => "key".to_owned(),
                Matched::Reason { reason, names } => format!("{} {}", reason.name(), names.len()),
                Matched::Attribute { names, .. } => names.join(", "),
                Matched::Binary => "binary".to_owned(),
                Matched::Lines(lines) => format!("{lines} lines"),
            };
            (path, what)
        })
        .collect()
}

fn pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect()
}

#[test]
fn the_examples_of_val_5e_that_read_a_manifest() {
    let manifest = format!("{PACKAGE}build = \"gen.rs\"\n");
    // `crates/a/gen.rs`, where `crates/a/Cargo.toml` holds `build = "gen.rs"`.
    let report = check_files(
        &[changed("crates/a/gen.rs")],
        &[("crates/a/Cargo.toml", &manifest)],
        &[("crates/a/Cargo.toml", &manifest)],
    );
    assert_eq!(outcomes(&report), [(Rule::BuildScript, Outcome::Flag)]);
    assert_eq!(
        drawn(&report.build_script),
        pairs(&[("crates/a/gen.rs", "named by crates/a/Cargo.toml")])
    );
    // `fuzz/Cargo.lock`, with a changed dependency source.
    let lock = |commit: &str| {
        format!(
            "version = 4\n[[package]]\nname = \"g\"\nversion = \"0.1.0\"\nsource = \"git+https://example.com/g#{commit}\"\n"
        )
    };
    let report = check_files(
        &[changed("fuzz/Cargo.lock")],
        &[("fuzz/Cargo.lock", &lock("1111"))],
        &[("fuzz/Cargo.lock", &lock("2222"))],
    );
    assert_eq!(outcomes(&report), [(Rule::Dependency, Outcome::Flag)]);
    assert_eq!(
        drawn(&report.dependency),
        pairs(&[("fuzz/Cargo.lock", "changed source 1")])
    );
}

#[test]
fn a_build_script_named_at_the_base_or_in_the_candidate_is_flagged() {
    let names = |name: &str| format!("{PACKAGE}build = {name:?}\n");
    // Named at the base alone: the candidate switched it off and changed it.
    let report = check_files(
        &[changed("a/gen.rs"), changed("a/Cargo.toml")],
        &[("a/Cargo.toml", &names("gen.rs"))],
        &[("a/Cargo.toml", &format!("{PACKAGE}build = false\n"))],
    );
    assert_eq!(
        drawn(&report.build_script),
        pairs(&[
            ("a/Cargo.toml", "key"),
            ("a/gen.rs", "named by a/Cargo.toml")
        ])
    );
    // Named in the candidate alone, which makes an unchanged file of the
    // base the build script: the key is flagged, and a new file is too.
    let report = check_files(
        &[changed("a/Cargo.toml"), added("a/tools/gen.rs")],
        &[("a/Cargo.toml", PACKAGE)],
        &[("a/Cargo.toml", &names("./tools//x/../gen.rs"))],
    );
    assert_eq!(
        drawn(&report.build_script),
        pairs(&[
            ("a/Cargo.toml", "key"),
            ("a/tools/gen.rs", "named by a/Cargo.toml")
        ])
    );
    // An unchanged manifest in another directory, matched under the fold.
    let report = check_files(
        &[changed("B/Gen.RS")],
        &[("b/Cargo.toml", &names("gen.rs"))],
        &[("b/Cargo.toml", &names("gen.rs"))],
    );
    assert_eq!(
        drawn(&report.build_script),
        pairs(&[("B/Gen.RS", "named by b/Cargo.toml")])
    );
    // A removed build script is neither new nor changed.
    let report = check_files(
        &[removed("b/gen.rs")],
        &[("b/Cargo.toml", &names("gen.rs"))],
        &[("b/Cargo.toml", &names("gen.rs"))],
    );
    assert_eq!(drawn(&report.build_script), []);
    // A file that only a lockfile or another file would name.
    let report = check_files(
        &[changed("b/gen.rs")],
        &[
            ("b/Cargo.lock", &names("gen.rs")),
            ("b/other.toml", &names("gen.rs")),
        ],
        &[],
    );
    assert_eq!(drawn(&report.build_script), []);
}

#[test]
fn a_name_is_resolved_against_the_directory_of_the_manifest() {
    let names = |name: &str| format!("{PACKAGE}build = {name:?}\n");
    let flagged = |manifest: &str, name: &str, path: &str| {
        let files = [(manifest, names(name))];
        let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (*p, t.as_str())).collect();
        !check_files(&[changed(path)], &files, &files)
            .build_script
            .findings
            .is_empty()
    };
    assert!(flagged("Cargo.toml", "gen.rs", "gen.rs"));
    assert!(flagged("a/b/Cargo.toml", "../gen.rs", "a/gen.rs"));
    assert!(flagged("a/b/Cargo.toml", "../../gen.rs", "gen.rs"));
    assert!(flagged("a/Cargo.toml", "x/./y.rs", "a/x/y.rs"));
    assert!(flagged("a/Cargo.toml", "x\\y.rs", "a/x\\y.rs"));
    assert!(!flagged("a/Cargo.toml", "x\\y.rs", "a/x/y.rs"));
    assert!(!flagged("a/Cargo.toml", "gen.rs", "gen.rs"));
    // A name that leaves the repository, that begins with `/`, or that
    // names the directory itself names no file.
    assert!(!flagged("a/Cargo.toml", "../../gen.rs", "gen.rs"));
    assert!(!flagged("Cargo.toml", "../gen.rs", "gen.rs"));
    assert!(!flagged("a/Cargo.toml", "/a/gen.rs", "a/gen.rs"));
    assert!(!flagged("a/Cargo.toml", "/gen.rs", "gen.rs"));
    assert!(!flagged("a/Cargo.toml", "..", "a"));
    assert!(!flagged("a/Cargo.toml", ".", "a"));
    assert!(!flagged("a/Cargo.toml", "x/..", "a"));
    assert!(!flagged("a/Cargo.toml", "x/", "a/x"));
    assert!(!flagged("a/Cargo.toml", "", "a"));
}

#[test]
fn a_change_of_the_key_is_flagged_whatever_its_values() {
    let key = |value: &str| format!("{PACKAGE}build = {value}\n");
    let flagged = |base: Option<&str>, candidate: Option<&str>| {
        let entry = Entry {
            path: "a/Cargo.toml".into(),
            base: base.map(|_| text()),
            candidate: candidate.map(|_| text()),
            ..Entry::default()
        };
        let base: Vec<(&str, &str)> = base
            .map(|text| ("a/Cargo.toml", text))
            .into_iter()
            .collect();
        let candidate: Vec<(&str, &str)> = candidate
            .map(|text| ("a/Cargo.toml", text))
            .into_iter()
            .collect();
        drawn(&check_files(&[entry], &base, &candidate).build_script)
            == pairs(&[("a/Cargo.toml", "key")])
    };
    let (none, file, off, other) = (
        PACKAGE.to_owned(),
        key("\"gen.rs\""),
        key("false"),
        key("\"other.rs\""),
    );
    assert!(flagged(Some(&none), Some(&file)));
    assert!(flagged(Some(&file), Some(&none)));
    assert!(flagged(Some(&file), Some(&off)));
    assert!(flagged(Some(&off), Some(&none)));
    assert!(flagged(Some(&file), Some(&other)));
    assert!(flagged(None, Some(&off)));
    // A removed manifest, as a removed build script, is not flagged.
    assert!(!flagged(Some(&file), None));
    // The same value, written in another way, is no change.
    assert!(!flagged(
        Some(&file),
        Some("[package]\nbuild='gen.rs'\nname=\"a\"\nversion=\"0.1.0\"\n")
    ));
    assert!(!flagged(Some(&off), Some(&format!("# off\n{off}"))));
    assert!(!flagged(None, Some(&none)));
    assert!(!flagged(Some(&none), None));
}

#[test]
fn a_manifest_that_is_a_link_or_has_no_bytes_names_no_build_script_and_cannot_be_read() {
    let manifest = format!("{PACKAGE}build = \"gen.rs\"\n");
    let linked = Entry {
        path: "a/Cargo.toml".into(),
        base: None,
        candidate: Some(link("../b/Cargo.toml")),
        ..Entry::default()
    };
    let report = check_files(&[linked, changed("a/gen.rs")], &[], &[]);
    assert_eq!(drawn(&report.build_script), []);
    assert_eq!(
        drawn(&report.dependency),
        pairs(&[("a/Cargo.toml", "cannot be read 0")])
    );
    // A file whose bytes the host was not given.
    let report = check_files(
        &[changed("a/Cargo.toml")],
        &[("a/Cargo.toml", &manifest)],
        &[],
    );
    assert_eq!(
        drawn(&report.dependency),
        pairs(&[("a/Cargo.toml", "cannot be read 0")])
    );
    assert_eq!(
        drawn(&report.build_script),
        pairs(&[("a/Cargo.toml", "key")])
    );
    let report = check_files(
        &[changed("Cargo.lock")],
        &[],
        &[("Cargo.lock", "version = 4\n")],
    );
    assert_eq!(
        drawn(&report.dependency),
        pairs(&[("Cargo.lock", "cannot be read 0")])
    );
}

#[test]
fn every_manifest_and_lockfile_of_the_diff_is_read_at_any_depth() {
    let new = format!("{PACKAGE}[dependencies]\ncfg-if = \"1\"\nlibc = \"0.2\"\n");
    let lock = "version = 4\n[[package]]\nname = \"a\"\nversion = \"0.1.0\"\n";
    let report = check_files(
        &[
            changed("Cargo.toml"),
            added("fuzz/CARGO.toml"),
            removed("x/Cargo.lock"),
            changed("notes/Cargo.toml.md"),
            changed("y/Cargo.lock"),
        ],
        &[
            ("Cargo.toml", PACKAGE),
            ("x/Cargo.lock", lock),
            ("y/Cargo.lock", lock),
        ],
        &[
            ("Cargo.toml", &new),
            ("fuzz/CARGO.toml", &new),
            ("y/Cargo.lock", "version = 4\n"),
        ],
    );
    assert_eq!(
        drawn(&report.dependency),
        pairs(&[
            ("Cargo.toml", "new dependency 2"),
            ("fuzz/CARGO.toml", "new dependency 2"),
            ("x/Cargo.lock", "lockfile removed 0"),
        ])
    );
    assert_eq!(outcomes(&report), [(Rule::Dependency, Outcome::Flag)]);
    // A file at its base draws nothing, and neither does a removed manifest.
    let report = check_files(
        &[removed("Cargo.toml"), changed("y/Cargo.lock")],
        &[("Cargo.toml", &new), ("y/Cargo.lock", lock)],
        &[("y/Cargo.lock", lock)],
    );
    assert_eq!(outcomes(&report), []);
}

#[test]
fn the_listing_names_each_file_under_its_reasons_with_the_count() {
    let base = format!("{PACKAGE}[dependencies]\na = \"1\"\n");
    let candidate = format!(
        "{PACKAGE}[dependencies]\na = {{ version = \"1\", git = \"g\" }}\nb = \"1\"\nc = \"1\"\n"
    );
    let report = check_files(
        &[
            changed("Cargo.toml"),
            removed("Cargo.lock"),
            added("z/Cargo.toml"),
        ],
        &[("Cargo.toml", &base), ("Cargo.lock", "version = 4\n")],
        &[("Cargo.toml", &candidate), ("z/Cargo.toml", "[x\n")],
    );
    let listing = report.dependency.listing();
    let reasons: Vec<(&str, Vec<&str>)> = listing
        .reasons
        .iter()
        .map(|(reason, lines)| (reason.as_str(), lines.iter().map(String::as_str).collect()))
        .collect();
    assert_eq!(
        reasons,
        [
            ("new dependency", vec!["Cargo.toml (2)"]),
            ("changed source", vec!["Cargo.toml (1)"]),
            ("lockfile removed", vec!["Cargo.lock"]),
            ("cannot be read", vec!["z/Cargo.toml"]),
        ]
    );
    assert!(listing.summary.is_empty() && listing.paths.is_empty());
    assert_eq!(listing.left_out, 0);
    // Another rule's listing has no reasons.
    assert!(
        checked(&[changed("AGENTS.md")])
            .protected_path
            .listing()
            .reasons
            .is_empty()
    );
    assert!(
        checked(&[changed("a/build.rs")])
            .build_script
            .listing()
            .reasons
            .is_empty()
    );
}

#[test]
fn the_listing_of_the_dependency_rule_names_at_most_the_cap() {
    let paths: Vec<String> = (0..LISTING_CAP + 3)
        .map(|n| format!("c{n:03}/Cargo.toml"))
        .collect();
    let entries: Vec<Entry> = paths.iter().map(|path| added(path)).collect();
    let new = format!("{PACKAGE}[dependencies]\na = \"1\"\n");
    let candidate: Vec<(&str, &str)> = paths
        .iter()
        .take(LISTING_CAP + 1)
        .map(|path| (path.as_str(), new.as_str()))
        .collect();
    // 51 files with a new dependency, then 2 that cannot be read.
    let report = check_files(&entries, &[], &candidate);
    let listing = report.dependency.listing();
    assert_eq!(listing.reasons.len(), 1);
    assert_eq!(listing.reasons[0].0, "new dependency");
    assert_eq!(listing.reasons[0].1.len(), LISTING_CAP);
    assert_eq!(listing.reasons[0].1[0], "c000/Cargo.toml (1)");
    assert_eq!(listing.left_out, 3);
}

#[test]
fn the_rules_read_the_content_of_manifests_and_lockfiles_alone() {
    use factory_core::integrity::reads_content;
    for path in [
        "Cargo.toml",
        "a/b/cargo.TOML",
        "Cargo.lock",
        "fuzz/Cargo.lock",
    ] {
        assert!(reads_content(&Rust, path.as_bytes()), "{path}");
    }
    for path in ["Cargo.toml.orig", "a/build.rs", "Cargo", "a/Cargo.toml/x"] {
        assert!(!reads_content(&Rust, path.as_bytes()), "{path}");
    }
}

#[test]
fn the_cap_of_the_dependency_rule_keeps_the_first_paths_in_byte_order() {
    // 50 files with a new dependency, after a file that cannot be read and
    // one that draws two reasons, in byte order.
    let mut paths: Vec<String> = (0..LISTING_CAP)
        .map(|n| format!("c{n:03}/Cargo.toml"))
        .collect();
    paths.extend(["a/Cargo.toml".to_owned(), "b/Cargo.toml".to_owned()]);
    let new = format!("{PACKAGE}[dependencies]\na = \"1\"\n");
    let both = format!("{PACKAGE}[dependencies]\na = \"1\"\n[patch.x]\np = \"1\"\n");
    let mut entries: Vec<Entry> = paths.iter().map(|path| added(path)).collect();
    entries.reverse();
    let candidate: Vec<(&str, &str)> = paths
        .iter()
        .filter(|path| path.starts_with('c'))
        .map(|path| (path.as_str(), new.as_str()))
        .chain([("b/Cargo.toml", both.as_str())])
        .collect();
    let listing = check_files(&entries, &[], &candidate).dependency.listing();
    let reasons: Vec<(&str, usize, &str)> = listing
        .reasons
        .iter()
        .map(|(reason, lines)| (reason.as_str(), lines.len(), lines[0].as_str()))
        .collect();
    assert_eq!(
        reasons,
        [
            ("new dependency", LISTING_CAP - 1, "b/Cargo.toml (1)"),
            ("patch or replace changed", 1, "b/Cargo.toml (1)"),
            ("cannot be read", 1, "a/Cargo.toml"),
        ]
    );
    assert_eq!(
        listing.reasons[0].1.last().map(String::as_str),
        Some("c047/Cargo.toml (1)")
    );
    // `c048` and `c049` are left out: two paths.
    assert_eq!(listing.left_out, 2);
}

/// The attributes of one tree for one path, each `(name, state)`.
fn attributes(states: &[(&str, State)]) -> Attributes {
    states
        .iter()
        .map(|(name, state)| ((*name).to_owned(), state.clone()))
        .collect()
}

/// The attribute rule of 11.3: each attribute of the table, in each state
/// that hides or alters a diff, flags a changed path that carries it in
/// both trees, and fails one where the diff added or changed it. A state
/// that the table does not name, and a path that carries nothing, pass.
#[test]
fn the_attribute_rule() {
    let value = |text: &str| State::Value(text.into());
    let carried: &[(&str, State)] = &[
        ("diff", State::Unset),
        ("diff", value("lfs")),
        ("binary", State::Set),
        ("merge", State::Set),
        ("merge", value("ours")),
        ("filter", value("lfs")),
        ("working-tree-encoding", value("UTF-16")),
        ("linguist-generated", State::Set),
        ("linguist-vendored", State::Set),
    ];
    for (name, state) in carried {
        assert!(ATTRIBUTES.contains(name), "{name}");
        let states = attributes(&[(name, state.clone())]);
        let kept = Entry {
            base_attributes: states.clone(),
            candidate_attributes: states.clone(),
            ..changed("src/a.rs")
        };
        let report = checked(&[kept]).attribute;
        assert_eq!(report.outcome, Outcome::Flag, "{name} {state:?}");
        assert_eq!(
            report.findings[0].matched,
            Matched::Attribute {
                names: vec![(*name).to_owned()],
                changed: false,
            }
        );
        for base in [Attributes::new(), attributes(&[(name, value("other"))])] {
            let added = Entry {
                base_attributes: base,
                candidate_attributes: states.clone(),
                ..changed("src/a.rs")
            };
            let report = checked(&[added]).attribute;
            assert_eq!(report.outcome, Outcome::Fail, "{name} {state:?}");
            assert_eq!(
                report.findings[0].matched,
                Matched::Attribute {
                    names: vec![(*name).to_owned()],
                    changed: true,
                }
            );
        }
    }
    // `diff` set asks for a text diff, and an attribute unset, or a
    // `linguist-` attribute that is `false`, asks for nothing that hides
    // one: none is a form of the table.
    for (name, state) in [
        ("diff", State::Set),
        ("binary", State::Unset),
        ("merge", State::Unset),
        ("filter", State::Unset),
        ("working-tree-encoding", State::Unset),
        ("linguist-generated", State::Unset),
        ("linguist-generated", value("false")),
        ("linguist-vendored", State::Unset),
        ("linguist-vendored", value("false")),
    ] {
        let entry = Entry {
            candidate_attributes: attributes(&[(name, state)]),
            ..changed("src/a.rs")
        };
        assert_eq!(checked(&[entry]).attribute.outcome, Outcome::Pass, "{name}");
    }
    assert_eq!(
        checked(&[changed("src/a.rs")]).attribute.outcome,
        Outcome::Pass
    );
    // A path that the candidate adds or removes is a changed path too, and
    // the rule reads the attributes that each tree gives its path.
    let removed_with = Entry {
        path: "a.png".into(),
        base: Some(file("p", true)),
        candidate: None,
        base_attributes: attributes(&[("binary", State::Set)]),
        candidate_attributes: attributes(&[("binary", State::Set)]),
        lines: 0,
        bytes: 0,
    };
    assert_eq!(checked(&[removed_with]).attribute.outcome, Outcome::Flag);
    let added_with = Entry {
        candidate_attributes: attributes(&[("filter", value("lfs"))]),
        ..added("data/a.bin")
    };
    assert_eq!(checked(&[added_with]).attribute.outcome, Outcome::Fail);
    // An attribute that the diff removed hides nothing in the candidate;
    // the change to `.gitattributes` is the protected-path rule's.
    let dropped = Entry {
        base_attributes: attributes(&[("diff", State::Unset)]),
        ..changed("src/a.rs")
    };
    assert_eq!(checked(&[dropped]).attribute.outcome, Outcome::Pass);
}

/// One path that keeps its attribute and one that gained it: the rule
/// fails, lists both, and names the attributes in the order of the table.
#[test]
fn the_attribute_rule_fails_where_any_path_gained_its_attribute() {
    let kept = attributes(&[("merge", State::Set), ("diff", State::Unset)]);
    let entries = [
        Entry {
            base_attributes: kept.clone(),
            candidate_attributes: kept,
            ..changed("a.txt")
        },
        Entry {
            candidate_attributes: attributes(&[("linguist-generated", State::Set)]),
            ..changed("b.txt")
        },
    ];
    let report = checked(&entries).attribute;
    assert_eq!(report.outcome, Outcome::Fail);
    let got: Vec<(&[u8], &Matched)> = report
        .findings
        .iter()
        .map(|finding| (finding.path.as_slice(), &finding.matched))
        .collect();
    assert_eq!(
        got,
        [
            (
                b"a.txt".as_slice(),
                &Matched::Attribute {
                    names: vec!["diff".to_owned(), "merge".to_owned()],
                    changed: false,
                }
            ),
            (
                b"b.txt".as_slice(),
                &Matched::Attribute {
                    names: vec!["linguist-generated".to_owned()],
                    changed: true,
                }
            ),
        ]
    );
    // The listing names the paths alone, in the form of GH-5c (VAL-14c).
    assert_eq!(report.listing().paths, ["a.txt", "b.txt"]);
    // The path that gained its attribute is what failed the rule, and the
    // one that kept it is no offending path (VAL-4).
    let offending: Vec<&[u8]> = report
        .offending()
        .map(|finding| finding.path.as_slice())
        .collect();
    assert_eq!(offending, [b"b.txt".as_slice()]);
    // Of every other rule, each finding offends.
    let workflow = checked(&[changed(".github/workflows/a.yml")]).workflow;
    assert_eq!(workflow.offending().count(), workflow.findings.len());
}

/// The binary rule as the row "Binary and large files" of 19.4 has it
/// (VAL-5i): a blob that is binary at the base alone, in the candidate
/// alone and on both sides, added, changed and removed; a binary file that
/// becomes a symbolic link and a link that becomes a binary file, each
/// flagged; and a link whose target changes, which this rule does not flag.
#[test]
fn the_binary_rule() {
    let bin = |object: &str| Some(file(object, true));
    let txt = |object: &str| Some(file(object, false));
    let cases: &[(&str, Option<Blob>, Option<Blob>, bool)] = &[
        ("binary added", None, bin("b"), true),
        ("text added", None, txt("t"), false),
        ("binary changed", bin("a"), bin("b"), true),
        ("text that is binary", txt("a"), bin("b"), true),
        ("binary that is text", bin("a"), txt("b"), true),
        ("text changed", txt("a"), txt("b"), false),
        ("binary removed", bin("a"), None, false),
        ("text removed", txt("a"), None, false),
        // A change of mode alone holds the same blob on both sides.
        ("binary whose mode changed", bin("a"), bin("a"), false),
        (
            "binary that becomes a link",
            bin("a"),
            Some(link("x")),
            true,
        ),
        (
            "link that becomes a binary file",
            Some(link("x")),
            bin("a"),
            true,
        ),
        ("text that becomes a link", txt("a"), Some(link("x")), false),
        (
            "link that becomes a text file",
            Some(link("x")),
            txt("a"),
            false,
        ),
        (
            "link whose target changes",
            Some(link("x")),
            Some(link("y")),
            false,
        ),
        ("link added", None, Some(link("y")), false),
    ];
    for (case, base, candidate, flagged) in cases {
        let entry = Entry {
            path: "assets/a".into(),
            base: base.clone(),
            candidate: candidate.clone(),
            ..Entry::default()
        };
        let report = checked(&[entry]).binary;
        let expected = if *flagged {
            Outcome::Flag
        } else {
            Outcome::Pass
        };
        assert_eq!(report.outcome, expected, "{case}");
        if *flagged {
            assert_eq!(report.findings[0].matched, Matched::Binary, "{case}");
            // The link rule flags the same path where a side is a link
            // (VAL-5f); the listing of this rule names the path alone.
            assert_eq!(report.listing().paths, ["assets/a"], "{case}");
        }
    }
}

// The size budget (11.3, VAL-5).

/// A text file that the candidate changes with `lines` added and removed
/// lines in the host's diff.
fn sized(path: &str, lines: u64) -> Entry {
    Entry {
        lines,
        ..changed(path)
    }
}

/// The check of `entries` with `policy`, after `strikes` earlier `fail`s of
/// the size budget (ORCH-10).
fn check_strikes(entries: &[Entry], policy: &Policy, strikes: u32) -> Report {
    check(
        entries,
        &Lists {
            ecosystem: &Rust,
            policy,
            instruction_set: &[],
            spec_delta: false,
            size_strikes: strikes,
        },
        &Contents::default(),
    )
}

/// A diff of 600 changed lines is within the default budget, and one of 601
/// fails the first time, with every counted path and its lines, and flags
/// the second time and every time after.
#[test]
fn the_size_budget_fails_the_first_time_and_flags_after() {
    let policy = policy("");
    let within = [sized("src/a.rs", 400), sized("src/b.rs", 200)];
    let report = check_strikes(&within, &policy, 0);
    assert_eq!(report.size_budget.outcome, Outcome::Pass);
    assert!(report.size_budget.findings.is_empty());
    assert_eq!(report.changed_lines, 600);

    let over = [sized("src/b.rs", 201), sized("src/a.rs", 400)];
    let report = check_strikes(&over, &policy, 0);
    assert_eq!(report.changed_lines, 601);
    assert_eq!(outcomes(&report), [(Rule::SizeBudget, Outcome::Fail)]);
    let paths: Vec<(String, Matched)> = report
        .size_budget
        .offending()
        .map(|finding| {
            (
                String::from_utf8_lossy(&finding.path).into_owned(),
                finding.matched.clone(),
            )
        })
        .collect();
    assert_eq!(
        paths,
        [
            ("src/a.rs".to_owned(), Matched::Lines(400)),
            ("src/b.rs".to_owned(), Matched::Lines(201)),
        ]
    );
    for strikes in [1, 2] {
        let report = check_strikes(&over, &policy, strikes);
        assert_eq!(outcomes(&report), [(Rule::SizeBudget, Outcome::Flag)]);
        assert_eq!(
            report.size_budget.listing().paths,
            ["src/a.rs (400)", "src/b.rs (201)"]
        );
    }
}

/// The budget of the policy is read, and the lockfiles and generated files
/// that its patterns name are not counted, a link among them; the built-in
/// lists exempt nothing (VAL-5, VAL-5f).
#[test]
fn the_size_budget_reads_the_policy_and_exempts_its_lockfiles_and_generated_files() {
    let policy = policy(
        "[limits]\nmax_changed_lines = 10\n\
         [paths]\ngenerated = [\"**/*.snap\"]\nlockfiles = [\"/Cargo.lock\"]\n",
    );
    let entries = [
        sized("Cargo.lock", 500),
        sized("cargo.LOCK", 500),
        sized("tests/snapshots/a.snap", 300),
        Entry {
            lines: 1,
            ..Entry {
                path: b"b.snap".to_vec(),
                candidate: Some(link("a.snap")),
                ..Entry::default()
            }
        },
        sized("src/lib.rs", 10),
    ];
    let report = check_strikes(&entries, &policy, 0);
    assert_eq!(report.changed_lines, 10);
    assert_eq!(report.size_budget.outcome, Outcome::Pass);

    let crate_lock = [sized("crates/a/Cargo.lock", 11)];
    let report = check_strikes(&crate_lock, &policy, 0);
    assert_eq!(report.size_budget.outcome, Outcome::Fail);
    let report = check_strikes(&[sized("Cargo.lock", 11)], &self::policy(""), 0);
    assert_eq!(report.changed_lines, 11);
}

/// A path that adds no line is not named: a binary file, whose lines the
/// host's diff does not count, or a change of mode (VAL-5i).
#[test]
fn a_path_without_changed_lines_is_not_named_by_the_size_budget() {
    let policy = policy("[limits]\nmax_changed_lines = 1\n");
    let entries = [
        sized("a.rs", 2),
        Entry {
            candidate: Some(file("b", true)),
            ..changed("image.png")
        },
    ];
    let report = check_strikes(&entries, &policy, 0);
    let named: Vec<&[u8]> = report
        .size_budget
        .findings
        .iter()
        .map(|finding| finding.path.as_slice())
        .collect();
    assert_eq!(named, [b"a.rs".as_slice()]);
}

// The large files of item 5 of 11.6 (VAL-14c), the groups of the row
// "Binary and large files" of 19.4.

/// A changed file whose own diff holds `lines` changed lines of `bytes`.
fn of_size(path: &str, lines: u64, bytes: u64) -> Entry {
    Entry {
        lines,
        bytes,
        ..changed(path)
    }
}

/// A file is large at each of the two limits, and not one below either.
#[test]
fn a_file_is_large_at_each_limit_and_not_one_below() {
    let entries = [
        of_size("at-lines", LARGE_FILE_LINES, 10),
        of_size("below-lines", LARGE_FILE_LINES - 1, 10),
        of_size("at-bytes", 1, LARGE_FILE_BYTES),
        of_size("below-bytes", 1, LARGE_FILE_BYTES - 1),
        of_size("both-below", LARGE_FILE_LINES - 1, LARGE_FILE_BYTES - 1),
    ];
    // A budget that the diff keeps, so that no rule draws.
    let report = check_strikes(
        &entries,
        &policy("[limits]\nmax_changed_lines = 10000\n"),
        0,
    );
    let paths: Vec<&[u8]> = report.large.paths.iter().map(Vec::as_slice).collect();
    assert_eq!(paths, [b"at-bytes".as_slice(), b"at-lines"]);
    // Information, and no flag (VAL-14c).
    assert!(
        report
            .rules()
            .iter()
            .all(|rule| rule.outcome == Outcome::Pass),
        "{:?}",
        outcomes(&report)
    );
}

/// The whole diff may be collapsed at each of the two totals, and not one
/// below either; the totals count every file.
#[test]
fn the_whole_diff_is_named_at_each_total_and_not_one_below() {
    let collapses = |lines: u64, bytes: u64| {
        // Two files share each total, so that the sum is what counts.
        let entries = [
            of_size("a", lines / 2, bytes / 2),
            of_size("b", lines - lines / 2, bytes - bytes / 2),
        ];
        let report = checked(&entries);
        assert_eq!((report.large.lines, report.large.bytes), (lines, bytes));
        report.large.collapses()
    };
    assert!(collapses(LARGE_DIFF_LINES, 0));
    assert!(!collapses(LARGE_DIFF_LINES - 1, 0));
    assert!(collapses(0, LARGE_DIFF_BYTES));
    assert!(!collapses(0, LARGE_DIFF_BYTES - 1));
    assert!(!collapses(LARGE_DIFF_LINES - 1, LARGE_DIFF_BYTES - 1));
}

/// A file that the size budget exempts is large like any other, and counts
/// toward the whole diff (VAL-14c).
#[test]
fn a_file_that_the_size_budget_exempts_is_large_like_any_other() {
    let policy = policy("[paths]\nlockfiles = [\"/Cargo.lock\"]\n");
    let entries = [
        of_size("Cargo.lock", LARGE_FILE_LINES, 20_000),
        of_size("src/lib.rs", 3, 60),
    ];
    let report = check_strikes(&entries, &policy, 0);
    assert_eq!(report.changed_lines, 3);
    assert_eq!(report.large.paths, [b"Cargo.lock".to_vec()]);
    assert_eq!(report.large.lines, LARGE_FILE_LINES + 3);
    assert_eq!(report.large.bytes, 20_060);
}
