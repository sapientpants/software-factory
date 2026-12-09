//! The factory repository's own policy and `CODEOWNERS`, written at its
//! onboarding (SPEC BOOT-6), held to the parsers of this crate: the policy
//! parses with its types (CFG-2), and `CODEOWNERS` ends in the entries of the
//! three lists (VAL-3a). The structural test holds the policy to BOOT-4, to
//! the steps of the check command and to the pins of `mise.toml` (DEV-2).

use factory_core::codeowners::compare;
use factory_core::instructions::{Entry, Tree, instruction_set};
use factory_core::policy::{MergeStrategy, Policy};

const POLICY: &str = include_str!("../../../.factory/policy.toml");
const CODEOWNERS: &str = include_str!("../../../.github/CODEOWNERS");

/// The operator, the one owner of every entry (VAL-3a).
const OPERATOR: &str = "@sapientpants";

fn policy() -> Policy {
    Policy::parse(POLICY.as_bytes()).unwrap_or_else(|error| panic!("{error}"))
}

#[test]
fn the_policy_parses_and_holds_what_the_pipeline_of_m1b_reads() {
    let policy = policy();
    let implement = policy.models.implement.as_ref().expect("an implementer");
    assert_eq!(
        (implement.id.as_str(), implement.effort.as_str()),
        ("claude-opus-5-5", "medium")
    );
    // Each sandbox instance starts with an empty home (WS-4).
    assert_eq!(policy.setup.commands.len(), 1);
    assert_eq!(policy.merge.strategy, MergeStrategy::Human);
    let directories: Vec<&str> = policy
        .instructions
        .directories
        .iter()
        .map(|pattern| pattern.as_str())
        .collect();
    assert_eq!(directories, ["/GLOSSARY.md"]);
    // One lockfile, anchored, since a match exempts a file from the size
    // budget (VAL-5b).
    let lockfiles = &policy.paths.lockfiles;
    assert_eq!(lockfiles.len(), 1);
    assert!(lockfiles[0].as_str().starts_with('/'));
    // Nothing for a stage that does not exist yet, and no `generated`.
    assert_eq!(policy.stages, Default::default());
    assert!(policy.models.plan.is_none() && policy.models.review.is_none());
    assert!(policy.paths.generated.is_empty());
}

#[test]
fn codeowners_ends_in_the_entries_of_the_three_lists() {
    if let Err(mismatch) = compare(CODEOWNERS, &policy(), OPERATOR) {
        panic!(
            "`.github/CODEOWNERS` does not end in the entries of VAL-3a: \
             no entry for {:?}; lines that are no entry: {:?}",
            mismatch.missing, mismatch.unexpected
        );
    }
}

/// The work tree as the tree of AG-2b. A verify export holds no repository
/// (AG-11a), so the entries are read from the file system: the blob of a
/// file is its path.
struct WorkTree(std::path::PathBuf);

impl Tree for WorkTree {
    type Error = std::io::Error;

    fn entry(&self, path: &[u8]) -> Result<Option<Entry>, Self::Error> {
        let Ok(path) = std::str::from_utf8(path) else {
            return Ok(None);
        };
        let Ok(metadata) = std::fs::symlink_metadata(self.0.join(path)) else {
            return Ok(None);
        };
        Ok(Some(if metadata.is_symlink() {
            Entry::SymbolicLink
        } else if metadata.is_dir() {
            Entry::Directory
        } else {
            Entry::File {
                blob: path.to_owned(),
                size: metadata.len(),
            }
        }))
    }

    fn blob(&self, blob: &str) -> Result<Vec<u8>, Self::Error> {
        std::fs::read(self.0.join(blob))
    }
}

#[test]
fn the_instruction_set_is_agents_md_and_the_glossary_and_draws_no_warning() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let policy = policy();
    let set = instruction_set(&WorkTree(root), &policy.instructions.directories)
        .unwrap_or_else(|error| panic!("{error}"));
    let paths: Vec<&str> = set
        .paths()
        .map(|path| std::str::from_utf8(path).expect("a UTF-8 path"))
        .collect();
    assert_eq!(paths, ["AGENTS.md", "GLOSSARY.md"]);
    assert!(set.unclosed_comments.is_empty(), "{set:?}");
    // What the body of the onboarding pull request lists (20.1).
    for left_out in &set.left_out {
        println!(
            "left out: {} ({})",
            String::from_utf8_lossy(&left_out.path),
            left_out.reason.as_str()
        );
    }
}
