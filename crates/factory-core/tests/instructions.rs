//! The instruction set of SPEC AG-2b as tables: the row "Instruction set"
//! of 19.4. Each form that is an instruction reference and each that is
//! none, then the walk over a tree: a link in a file below the root, a name
//! with `..`, a symbolic link, a file over each cap, a file that names
//! `AGENTS.md`, a third level, a comment that nothing closes, and each case
//! of `AGENTS.md` itself. Last, this repository's own `AGENTS.md` and
//! `GLOSSARY.md` as a fixture, with the set of BOOT-6 as the answer.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::convert::Infallible;

use factory_core::instructions::{
    AgentsMdError, BuildError, Entry, FILE_CAP, InstructionSet, LeftOut, Name, Reason, Reference,
    SET_CAP, Tree, agents_md, instruction_set, references,
};
use factory_core::path_pattern::PathPattern;
use factory_core::policy::Policy;

/// What a path of a test tree holds.
#[derive(Clone)]
enum Node {
    File(Vec<u8>),
    Link,
    Directory,
    Submodule,
}

/// A tree as a map from a path to what it holds, which notes each blob that
/// is read. A blob's id is its path.
#[derive(Default)]
struct MapTree(BTreeMap<Vec<u8>, Node>, RefCell<Vec<String>>);

impl MapTree {
    fn file(mut self, path: &str, text: impl Into<Vec<u8>>) -> Self {
        self.0
            .insert(path.as_bytes().to_vec(), Node::File(text.into()));
        self
    }

    fn node(mut self, path: &str, node: Node) -> Self {
        self.0.insert(path.as_bytes().to_vec(), node);
        self
    }
}

impl Tree for MapTree {
    type Error = Infallible;

    fn entry(&self, path: &[u8]) -> Result<Option<Entry>, Infallible> {
        Ok(self.0.get(path).map(|node| match node {
            Node::File(bytes) => Entry::File {
                blob: String::from_utf8_lossy(path).into_owned(),
                size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            },
            Node::Link => Entry::SymbolicLink,
            Node::Directory => Entry::Directory,
            Node::Submodule => Entry::Submodule,
        }))
    }

    fn blob(&self, blob: &str) -> Result<Vec<u8>, Infallible> {
        self.1.borrow_mut().push(blob.to_owned());
        match self.0.get(blob.as_bytes()) {
            Some(Node::File(bytes)) => Ok(bytes.clone()),
            _ => panic!("no blob {blob}"),
        }
    }
}

fn patterns(patterns: &[&str]) -> Vec<PathPattern> {
    patterns
        .iter()
        .map(|p| PathPattern::new(p).unwrap_or_else(|e| panic!("{e}")))
        .collect()
}

fn build(tree: &MapTree, admit: &[&str]) -> InstructionSet {
    instruction_set(tree, &patterns(admit)).unwrap_or_else(|e| panic!("{e}"))
}

fn paths(set: &InstructionSet) -> Vec<String> {
    set.paths()
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect()
}

fn left_out(set: &InstructionSet) -> Vec<(String, Reason)> {
    set.left_out
        .iter()
        .map(|LeftOut { path, reason }| (String::from_utf8_lossy(path).into_owned(), *reason))
        .collect()
}

/// What a reference names from the file at `holder`, as text.
fn named(reference: &Reference, holder: &str) -> Option<String> {
    reference.name(holder.as_bytes()).map(|name| match name {
        Name::Path(path) => String::from_utf8_lossy(&path).into_owned(),
        Name::DotDot(name) => format!("dotdot:{}", String::from_utf8_lossy(&name)),
    })
}

/// The names that a text in `AGENTS.md` yields, in order.
fn names(text: &str) -> Vec<String> {
    references(text)
        .iter()
        .filter_map(|reference| named(reference, "AGENTS.md"))
        .collect()
}

#[test]
fn each_form_that_is_an_instruction_reference_and_each_that_is_none() {
    // (text, the names that it yields).
    let table: &[(&str, &[&str])] = &[
        ("`docs/a.md`", &["docs/a.md"]),
        ("``docs/tick`s.md``", &["docs/tick`s.md"]),
        ("`/GLOSSARY.md`", &["GLOSSARY.md"]),
        ("`./docs/./a.md`", &["docs/a.md"]),
        // An empty component stays, and names no entry of a tree.
        ("`//x.md`", &["/x.md"]),
        ("`docs//a.md`", &["docs//a.md"]),
        ("[x](docs/b.md)", &["docs/b.md"]),
        ("[x](/docs/b.md)", &["docs/b.md"]),
        ("[x](docs/b.md#frag)", &["docs/b.md"]),
        ("[x](docs/b.md?q=1#frag)", &["docs/b.md"]),
        ("[x](docs/my%20file.md)", &["docs/my file.md"]),
        ("[x](docs%2Fslash.md)", &["docs/slash.md"]),
        ("[x](docs/100%.md)", &["docs/100%.md"]),
        ("[x](docs/%zz%4.md)", &["docs/%zz%4.md"]),
        ("[x](docs/%c3%a9.md)", &["docs/\u{e9}.md"]),
        // A scheme begins with a letter and holds no space.
        ("[x](1a:b.md)", &["1a:b.md"]),
        ("[x](<a b:c.md>)", &["a b:c.md"]),
        ("[x](git+ssh:x.md)", &[]),
        ("[x](<docs/with space.md>)", &["docs/with space.md"]),
        ("[x][r]\n\n[r]: docs/r.md", &["docs/r.md"]),
        ("[c][]\n\n[c]: docs/c.md \"title\"", &["docs/c.md"]),
        ("[s]\n\n[s]: docs/s.md", &["docs/s.md"]),
        ("[`docs/a.md`](docs/b.md)", &["docs/b.md", "docs/a.md"]),
        ("[u](../GLOSSARY.md)", &["dotdot:../GLOSSARY.md"]),
        ("`docs/../SPEC.md`", &["dotdot:docs/../SPEC.md"]),
        // None of these is an instruction reference.
        ("![alt](docs/img.png)", &[]),
        ("<https://example.com/x.md>", &[]),
        ("<someone@example.com>", &[]),
        ("[x](https://example.com/x.md)", &[]),
        ("[x](mailto:a@b.c)", &[]),
        ("[x](//example.com/x.md)", &[]),
        ("[x](#section)", &[]),
        ("[x](?query)", &[]),
        ("[x](.)", &[]),
        ("a bare docs/bare.md.", &[]),
        ("```sh\ncat `docs/fenced.md` [f](docs/fenced2.md)\n```", &[]),
        (
            "Text.\n\n    indented `docs/indented.md` [i](docs/i.md)",
            &[],
        ),
        // A definition that no link uses is no link.
        ("[unused]: docs/unused.md", &[]),
        // Without the table extension a table row is a paragraph.
        (
            "| a | b |\n|---|---|\n| `docs/cell.md` | [c](docs/cell2.md) |",
            &["docs/cell.md", "docs/cell2.md"],
        ),
    ];
    for (text, expected) in table {
        assert_eq!(names(text), *expected, "for {text:?}");
    }
}

#[test]
fn a_link_is_relative_to_its_file_and_a_code_span_to_the_root() {
    let holder = "docs/a.md";
    let table: &[(Reference, Option<&str>)] = &[
        (Reference::Link("b.md".into()), Some("docs/b.md")),
        (Reference::Link("./b.md".into()), Some("docs/b.md")),
        (Reference::Link("sub/c.md".into()), Some("docs/sub/c.md")),
        (Reference::Link("/GLOSSARY.md".into()), Some("GLOSSARY.md")),
        // A `/` that the decoding makes does not lead to the root.
        (
            Reference::Link("%2FGLOSSARY.md".into()),
            Some("docs//GLOSSARY.md"),
        ),
        (
            Reference::Link("../GLOSSARY.md".into()),
            Some("dotdot:../GLOSSARY.md"),
        ),
        (Reference::CodeSpan("b.md".into()), Some("b.md")),
        (
            Reference::CodeSpan("GLOSSARY.md".into()),
            Some("GLOSSARY.md"),
        ),
        (
            Reference::CodeSpan("/GLOSSARY.md".into()),
            Some("GLOSSARY.md"),
        ),
        // A code span is a path, not a destination: nothing is cut from it.
        (Reference::CodeSpan("b.md#x".into()), Some("b.md#x")),
        (Reference::CodeSpan("a%20b.md".into()), Some("a%20b.md")),
    ];
    for (reference, expected) in table {
        assert_eq!(
            named(reference, holder).as_deref(),
            *expected,
            "for {reference:?}"
        );
    }
}

#[test]
fn a_link_in_a_file_below_the_root_names_a_file_beside_it() {
    let tree = MapTree::default()
        .file("AGENTS.md", "See [a](docs/a.md).")
        .file("docs/a.md", "[b](b.md), `c.md`, [g](/GLOSSARY.md).")
        .file("docs/b.md", "beside")
        .file("b.md", "at the root")
        .file("c.md", "at the root")
        .file("GLOSSARY.md", "terms");
    let set = build(&tree, &["/docs/**", "/GLOSSARY.md", "/c.md"]);
    assert_eq!(
        paths(&set),
        ["AGENTS.md", "docs/a.md", "docs/b.md", "c.md", "GLOSSARY.md"]
    );
    assert!(set.left_out.is_empty());
}

#[test]
fn a_name_with_dot_dot_is_listed_and_not_looked_up() {
    let tree = MapTree::default()
        .file(
            "AGENTS.md",
            "`docs/../GLOSSARY.md`, [a](docs/a.md), [b](b/b.md)",
        )
        .file("docs/a.md", "[up](../GLOSSARY.md) and [up](../GLOSSARY.md)")
        .file("b/b.md", "[up](../GLOSSARY.md)")
        .file("GLOSSARY.md", "terms");
    let set = build(&tree, &["**"]);
    assert_eq!(paths(&set), ["AGENTS.md", "docs/a.md", "b/b.md"]);
    // Listed once for each file that holds it.
    assert_eq!(
        left_out(&set),
        [
            ("docs/../GLOSSARY.md".to_owned(), Reason::DotDot),
            ("../GLOSSARY.md".to_owned(), Reason::DotDot),
            ("../GLOSSARY.md".to_owned(), Reason::DotDot),
        ]
    );
}

#[test]
fn a_symbolic_link_is_never_admitted_and_nothing_leads_through_one() {
    let tree = MapTree::default()
        .file(
            "AGENTS.md",
            "`docs/link.md`, `other.md` and `docs/dir/x.md`",
        )
        .node("docs/link.md", Node::Link)
        .node("other.md", Node::Link)
        // `docs/dir` is a link, so `docs/dir/x.md` is the path of no entry.
        .node("docs/dir", Node::Link);
    let set = build(&tree, &["/docs/**"]);
    assert_eq!(paths(&set), ["AGENTS.md"]);
    // The pattern is tried first, so the link outside it is left out for
    // that.
    assert_eq!(
        left_out(&set),
        [
            ("docs/link.md".to_owned(), Reason::SymbolicLink),
            ("other.md".to_owned(), Reason::NoPattern),
        ]
    );
    // Neither the link nor a file that no pattern admits is read.
    assert_eq!(*tree.1.borrow(), ["AGENTS.md"]);
}

#[test]
fn a_directory_a_submodule_a_pattern_and_a_missing_name_are_none() {
    let tree = MapTree::default()
        .file(
            "AGENTS.md",
            "`docs/`, `docs`, `vendor/lib`, `docs/research/NN-*.md`, `make check`, `docs/A.md`",
        )
        .node("docs", Node::Directory)
        .node("vendor/lib", Node::Submodule)
        .file("docs/research/01-a.md", "a record")
        // Looked up by its exact bytes: the pattern folds, the lookup does not.
        .file("docs/a.md", "lower case");
    let set = build(&tree, &["**"]);
    assert_eq!(paths(&set), ["AGENTS.md"]);
    assert!(set.left_out.is_empty());
}

#[test]
fn a_pattern_admits_by_the_fold() {
    let tree = MapTree::default()
        .file("AGENTS.md", "`Docs/A.md`")
        .file("Docs/A.md", "upper case");
    assert_eq!(
        paths(&build(&tree, &["/docs/**"])),
        ["AGENTS.md", "Docs/A.md"]
    );
}

#[test]
fn a_file_over_the_cap_for_a_file_is_left_out_unread() {
    let tree = MapTree::default()
        .file("AGENTS.md", "`docs/big.md` `docs/exact.md`")
        .file(
            "docs/big.md",
            vec![b'a'; usize::try_from(FILE_CAP).unwrap() + 1],
        )
        .file(
            "docs/exact.md",
            vec![b'a'; usize::try_from(FILE_CAP).unwrap()],
        );
    let set = build(&tree, &["/docs/**"]);
    assert_eq!(paths(&set), ["AGENTS.md", "docs/exact.md"]);
    assert_eq!(
        left_out(&set),
        [("docs/big.md".to_owned(), Reason::OverFileCap)]
    );
    assert_eq!(*tree.1.borrow(), ["AGENTS.md", "docs/exact.md"]);
}

#[test]
fn a_file_over_what_is_left_of_the_set_is_left_out_and_a_smaller_one_still_joins() {
    let cap = usize::try_from(FILE_CAP).unwrap();
    let agents = "`docs/a.md` `docs/b.md` `docs/c.md` `docs/d.md`";
    // AGENTS.md and a file at the cap leave less than a cap; a file that
    // fills the rest exactly joins, after one that is a byte too large.
    let left = usize::try_from(SET_CAP).unwrap() - agents.len() - cap;
    let tree = MapTree::default()
        .file("AGENTS.md", agents)
        .file("docs/a.md", vec![b'a'; cap])
        .file("docs/b.md", vec![b'b'; left + 1])
        .file("docs/c.md", vec![b'c'; left])
        .file("docs/d.md", "x");
    let set = build(&tree, &["/docs/**"]);
    assert_eq!(paths(&set), ["AGENTS.md", "docs/a.md", "docs/c.md"]);
    assert_eq!(
        left_out(&set),
        [
            ("docs/b.md".to_owned(), Reason::DoesNotFit),
            ("docs/d.md".to_owned(), Reason::DoesNotFit),
        ]
    );
    let total: u64 = set.files.iter().map(|f| f.size).sum();
    assert_eq!(total, SET_CAP);
}

#[test]
fn a_file_that_is_not_utf8_is_left_out_and_nothing_is_followed_from_it() {
    let mut bytes = b"`docs/after.md` ".to_vec();
    bytes.push(0xFF);
    let tree = MapTree::default()
        .file("AGENTS.md", "`docs/bad.md` `docs/none.md`")
        .file("docs/bad.md", bytes)
        .file("docs/none.md", "no pattern")
        .file("docs/after.md", "never named");
    let set = build(&tree, &["/docs/bad.md", "/docs/after.md"]);
    assert_eq!(paths(&set), ["AGENTS.md"]);
    assert_eq!(
        left_out(&set),
        [
            ("docs/bad.md".to_owned(), Reason::NotUtf8),
            ("docs/none.md".to_owned(), Reason::NoPattern),
        ]
    );
}

#[test]
fn a_file_that_names_agents_md_adds_nothing() {
    let tree = MapTree::default()
        .file("AGENTS.md", "`docs/a.md` and `AGENTS.md`")
        .file("docs/a.md", "[back](/AGENTS.md), `AGENTS.md`, `docs/a.md`");
    let set = build(&tree, &["**"]);
    assert_eq!(paths(&set), ["AGENTS.md", "docs/a.md"]);
    assert!(set.left_out.is_empty());
}

#[test]
fn the_walk_ends_at_the_second_level_in_order_of_first_appearance() {
    let tree = MapTree::default()
        .file("AGENTS.md", "`docs/1b.md` `docs/1a.md` `docs/1b.md`")
        .file("docs/1a.md", "`docs/2a.md`")
        .file("docs/1b.md", "`docs/2b.md` `docs/1a.md`")
        .file("docs/2a.md", "`docs/3.md`")
        .file("docs/2b.md", "`docs/3.md`")
        .file("docs/3.md", "a third level");
    let set = build(&tree, &["/docs/**"]);
    assert_eq!(
        paths(&set),
        [
            "AGENTS.md",
            "docs/1b.md",
            "docs/1a.md",
            "docs/2b.md",
            "docs/2a.md"
        ]
    );
    assert!(set.left_out.is_empty());
}

#[test]
fn a_file_is_tried_once_at_the_first_place_it_is_named() {
    // Left out at level 1, it is not tried again from level 2 when the set
    // would by then have room.
    let tree = MapTree::default()
        .file("AGENTS.md", "`docs/a.md` `docs/x.md`")
        .file("docs/a.md", "`docs/x.md`")
        .file("docs/x.md", "x");
    let set = build(&tree, &["/docs/a.md"]);
    assert_eq!(
        left_out(&set),
        [("docs/x.md".to_owned(), Reason::NoPattern)]
    );
}

#[test]
fn html_comments_are_stripped_before_the_references_are_read() {
    let agents = "Kept `docs/a.md`.\n\n<!-- hidden `docs/h.md` -->\n\nInline <!-- `docs/i.md` --> text.\n\nA span `<!--` stays, and `docs/b.md` after it.\n";
    let tree = MapTree::default()
        .file("AGENTS.md", agents)
        .file("docs/a.md", "a")
        .file("docs/b.md", "b")
        .file("docs/h.md", "h")
        .file("docs/i.md", "i");
    let set = build(&tree, &["/docs/**"]);
    assert_eq!(paths(&set), ["AGENTS.md", "docs/a.md", "docs/b.md"]);
    assert_eq!(
        set.files[0].text,
        "Kept `docs/a.md`.\n\n\n\nInline  text.\n\nA span `<!--` stays, and `docs/b.md` after it.\n"
    );
    // The size counted is that of the blob, before the stripping.
    assert_eq!(usize::try_from(set.files[0].size), Ok(agents.len()));
    assert!(set.unclosed_comments.is_empty());
}

#[test]
fn a_comment_that_nothing_closes_takes_the_rest_and_draws_a_warning() {
    let tree = MapTree::default()
        .file("AGENTS.md", "`docs/a.md`\n\n<!-- stray\n\n`docs/b.md`\n")
        .file(
            "docs/a.md",
            "Mid-paragraph <!-- never closed, then `docs/c.md`.",
        )
        .file("docs/b.md", "b")
        .file("docs/c.md", "c");
    let set = build(&tree, &["/docs/**"]);
    assert_eq!(paths(&set), ["AGENTS.md", "docs/a.md", "docs/c.md"]);
    assert_eq!(set.files[0].text, "`docs/a.md`\n\n");
    // A `<!--` inside a paragraph is text, and draws nothing.
    assert_eq!(set.unclosed_comments, [b"AGENTS.md".to_vec()]);
}

#[test]
fn each_case_of_agents_md_itself_makes_the_policy_invalid() {
    let cap = usize::try_from(FILE_CAP).unwrap();
    let table: Vec<(MapTree, AgentsMdError)> = vec![
        (MapTree::default(), AgentsMdError::Missing),
        // In that letter case, at the root.
        (
            MapTree::default()
                .file("agents.md", "x")
                .file("docs/AGENTS.md", "x"),
            AgentsMdError::Missing,
        ),
        (
            MapTree::default()
                .node("AGENTS.md", Node::Link)
                .file("CLAUDE.md", "x"),
            AgentsMdError::NotRegularFile,
        ),
        (
            MapTree::default().node("AGENTS.md", Node::Directory),
            AgentsMdError::NotRegularFile,
        ),
        (
            MapTree::default().node("AGENTS.md", Node::Submodule),
            AgentsMdError::NotRegularFile,
        ),
        (
            MapTree::default().file("AGENTS.md", vec![b'a'; cap + 1]),
            AgentsMdError::OverCap { size: FILE_CAP + 1 },
        ),
        (
            MapTree::default().file("AGENTS.md", b"ok \xC3(".to_vec()),
            AgentsMdError::NotUtf8 { offset: 3 },
        ),
    ];
    for (tree, expected) in table {
        assert_eq!(
            instruction_set(&tree, &patterns(&["/docs/**"])),
            Err(BuildError::AgentsMd(expected))
        );
        // 16.3: the start alone, as the daemon and the claim read it.
        assert_eq!(agents_md(&tree), Err(BuildError::AgentsMd(expected)));
    }
    // At the cap exactly it is valid, and the start reads its blob alone.
    let tree = MapTree::default()
        .file("AGENTS.md", vec![b'a'; cap])
        .file("docs/guide.md", "x");
    assert_eq!(agents_md(&tree), Ok(()));
    assert_eq!(*tree.1.borrow(), ["AGENTS.md"]);
    assert_eq!(paths(&build(&tree, &["/docs/**"])), ["AGENTS.md"]);
}

#[test]
fn each_reason_has_its_words() {
    let errors = [
        (
            AgentsMdError::Missing,
            "the tree holds no `AGENTS.md` at its root",
        ),
        (
            AgentsMdError::NotRegularFile,
            "`AGENTS.md` is not a regular file",
        ),
        (
            AgentsMdError::OverCap { size: 40_000 },
            "`AGENTS.md` is 40000 bytes, over the cap of 32768 for a file",
        ),
        (
            AgentsMdError::NotUtf8 { offset: 3 },
            "`AGENTS.md` is not valid UTF-8: byte 3 starts no character",
        ),
    ];
    for (error, words) in errors {
        assert_eq!(error.to_string(), words);
    }
    let reasons = [
        (Reason::NoPattern, "no pattern admits it"),
        (Reason::SymbolicLink, "it is a symbolic link"),
        (Reason::OverFileCap, "it is over the cap for a file"),
        (Reason::NotUtf8, "it is not valid UTF-8"),
        (Reason::DoesNotFit, "it does not fit the set"),
        (Reason::DotDot, "the name has a `..` component"),
    ];
    for (reason, words) in reasons {
        assert_eq!(reason.as_str(), words);
    }
}

/// The tracked files, beside the two, that a code span of this
/// repository's `AGENTS.md` or `GLOSSARY.md` names (`git ls-files`,
/// 2026-11-30), in the order of first appearance: those of `AGENTS.md`,
/// then those of `GLOSSARY.md`. The list is a fixture of its own because two
/// of its names are files of the build tool, which no source of the crates
/// names (9.5).
/// A file that either names later and that it lacks is read as no file.
const NAMED_FILES: &str = include_str!("fixtures/boot-6/left-out.txt");

/// This repository's own `AGENTS.md` and `GLOSSARY.md`, in a tree that
/// holds every tracked file that either names, and the policy of BOOT-6.
#[test]
fn the_set_of_boot_6() {
    let policy = Policy::parse(include_bytes!("fixtures/policy-boot-6.toml")).unwrap();
    let mut tree = MapTree::default()
        .file("AGENTS.md", include_str!("../../../AGENTS.md"))
        .file("GLOSSARY.md", include_str!("../../../GLOSSARY.md"));
    for path in NAMED_FILES.lines() {
        tree = tree.file(path, "a tracked file");
    }
    for path in ["docs", "docs/research", "docs/agents", "crates", "xtask"] {
        tree = tree.node(path, Node::Directory);
    }
    let set = instruction_set(&tree, &policy.instructions.directories).unwrap();
    assert_eq!(paths(&set), ["AGENTS.md", "GLOSSARY.md"]);
    assert!(set.unclosed_comments.is_empty());
    // Every other file that either names is left out, `SPEC.md` among them,
    // since the pattern admits none: the intended state (AG-2b).
    let left: Vec<String> = left_out(&set)
        .into_iter()
        .map(|(path, reason)| {
            assert_eq!(reason, Reason::NoPattern, "for {path}");
            path
        })
        .collect();
    assert_eq!(left, NAMED_FILES.lines().collect::<Vec<_>>());
    assert!(left.contains(&"SPEC.md".to_owned()));
}
