//! The factory repository's own policy and `CODEOWNERS`, written at its
//! onboarding (SPEC BOOT-6), held to the parsers of this crate: the policy
//! parses with its types (CFG-2), and `CODEOWNERS` ends in the entries of the
//! three lists (VAL-3a). The structural test holds the policy to BOOT-4, to
//! the steps of the check command and to the pins of `mise.toml` (DEV-2).
//! The repository's own role prompt of the implementer is held to the
//! built-in one, which it adds to (BOOT-6, AG-21).

use factory_core::codeowners::compare;
use factory_core::implementer::BUILT_IN_ROLE_PROMPT;
use factory_core::instructions::{Entry, Tree, instruction_set};
use factory_core::policy::{MergeStrategy, Policy};

const POLICY: &str = include_str!("../../../.factory/policy.toml");
const CODEOWNERS: &str = include_str!("../../../.github/CODEOWNERS");
const IMPLEMENT_PROMPT: &str = include_str!("../../../.factory/prompts/implement.md");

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
    // The reviewer's model, another than the implementer's (10.2, D-6),
    // and `[stages]` left out, so that `review` runs (VAL-13).
    let review = policy.models.review.as_ref().expect("a reviewer");
    assert_eq!(
        (review.id.as_str(), review.effort.as_str()),
        ("claude-sonnet-5-5", "high")
    );
    // The planner's model, whose row the implementer's needs already
    // (BUD-3), and `[stages]` left out, so that `plan` runs (7.3, 16.2).
    let plan = policy.models.plan.as_ref().expect("a planner");
    assert_eq!(
        (plan.id.as_str(), plan.effort.as_str()),
        ("claude-opus-5-5", "high")
    );
    // Nothing for a stage that does not exist yet, and no `generated`.
    assert_eq!(policy.stages, Default::default());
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

/// The repository's prompt in three parts: the built-in text before the two
/// sections that the prompt adds, those sections, and the built-in text
/// after them.
fn parts() -> (&'static str, &'static str, &'static str) {
    let added = IMPLEMENT_PROMPT
        .find("## How you work\n")
        .unwrap_or_else(|| panic!("the prompt lacks the first section that the prompt adds"));
    let kept = IMPLEMENT_PROMPT
        .find("## How you finish\n")
        .unwrap_or_else(|| {
            panic!("the prompt lacks the section of the built-in text that follows them")
        });
    assert!(added < kept, "the added sections stand before the last one");
    let (before, rest) = IMPLEMENT_PROMPT.split_at(added);
    let (sections, after) = rest.split_at(kept - added);
    (before, sections, after)
}

/// The repository's prompt less the two sections that it adds is the
/// built-in role prompt, byte for byte. It therefore says what AG-21 asks,
/// and a change to the built-in text is made here as well (BOOT-6).
#[test]
fn the_implementer_prompt_less_its_own_sections_is_the_built_in_one() {
    let (before, _, after) = parts();
    assert_eq!(format!("{before}{after}"), BUILT_IN_ROLE_PROMPT);
}

/// The steps that the two sections add to the built-in text, each by a
/// phrase of them (BOOT-6, D-67).
#[test]
fn the_implementer_prompt_says_the_steps_that_it_adds() {
    let (_, sections, _) = parts();
    for phrase in [
        // Test first, in slices, at seams.
        "one slice at a time",
        "see it fail",
        "a public interface",
        // Where the seams come from, with nobody to agree them with.
        "the seams are the ones that it names",
        "name each in `notes`",
        "none from before them",
        // The tests while working, and the check once, after the reading.
        "the tests that the change touches",
        "once, after the reading of the next section",
        // The read of its own diff, against the issue and the instructions.
        "`SF_BASE_SHA`",
        "Against the issue.",
        "Against the repository's instructions.",
    ] {
        assert!(
            sections.contains(phrase),
            "the sections that the prompt adds lack {phrase:?}"
        );
    }
}

/// What a text names that no session of `implement` has (10.2): a tool that
/// AG-22 gives to no role, a skill called one, or a slash command. A skill
/// that is named without the word is not found, and a sentence that begins
/// with the name of a tool, or a path that begins with a slash, is found too.
fn names_that_a_worker_lacks(text: &str) -> Vec<&str> {
    const TOOLS: [&str; 17] = [
        "WebFetch",
        "WebSearch",
        "CronCreate",
        "CronDelete",
        "CronList",
        "ScheduleWakeup",
        "RemoteTrigger",
        "EnterWorktree",
        "ExitWorktree",
        "Workflow",
        "NotebookEdit",
        "Monitor",
        "TaskStop",
        "ToolSearch",
        "SendMessage",
        "ListAgents",
        "ReportFindings",
    ];
    let words = text
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| {
            TOOLS.contains(word)
                || word.eq_ignore_ascii_case("skill")
                || word.eq_ignore_ascii_case("skills")
        });
    // A slash before a letter and after no letter or digit: `/name`, and
    // not the slash of `handoff/progress.md`.
    let commands = text.split_whitespace().filter(|token| {
        token.match_indices('/').any(|(at, _)| {
            let before = token[..at].chars().next_back();
            let after = token[at + 1..].chars().next();
            before.is_none_or(|character| !character.is_ascii_alphanumeric())
                && after.is_some_and(|character| character.is_ascii_alphabetic())
        })
    });
    words.chain(commands).collect()
}

/// The steps reach a worker as text of its own: the prompt sends it to no
/// tool, skill or command that its session is without (AG-22, AG-3a).
#[test]
fn the_implementer_prompt_names_nothing_that_a_worker_lacks() {
    assert_eq!(
        names_that_a_worker_lacks(
            "Load the `Skill` tool, run `/implement` (/review) and then WebSearch."
        ),
        ["Skill", "WebSearch", "`/implement`", "(/review)"]
    );
    assert_eq!(
        names_that_a_worker_lacks("Read handoff/progress.md and/or a b/c."),
        Vec::<&str>::new()
    );
    assert_eq!(
        names_that_a_worker_lacks(IMPLEMENT_PROMPT),
        Vec::<&str>::new()
    );
}
