//! The input of a session of each role, as AG-23 lays it out (10.4): the
//! implementer's is byte for byte what M1 gave it, and a role is given what
//! the table of 10.2 gives it and nothing else.

use std::path::PathBuf;

use factory_core::implementer::{self, Feedback, FeedbackFile, Limit};
use factory_core::input::{Handoff, Input};
use factory_core::instructions::{InstructionFile, InstructionSet};
use factory_core::issue::{Criterion, Method};
use factory_core::role::Role;
use factory_core::snapshot::{Comment, Snapshot, Texts, snapshot};

fn set() -> InstructionSet {
    let file = |path: &str, text: &str| InstructionFile {
        path: path.as_bytes().to_vec(),
        blob: "0".repeat(40),
        size: text.len() as u64,
        text: text.to_owned(),
    };
    InstructionSet {
        files: vec![
            file("AGENTS.md", "Run `make check` before each commit.\n"),
            file("docs/style.md", "Write short functions."),
        ],
        left_out: Vec::new(),
        unclosed_comments: Vec::new(),
    }
}

fn issue_snapshot() -> Snapshot {
    let comments = [
        Comment {
            author: "operator",
            created_at: "2026-11-30T10:00:00Z",
            body: "Mind the cache.",
            admitted: true,
        },
        Comment {
            author: "operator",
            created_at: "2026-11-30T11:00:00Z",
            body: &"x".repeat(9000),
            admitted: true,
        },
    ];
    snapshot(&Texts {
        title: "Add the cache",
        body: "### Outcome\n\nA cache.\n",
        comments: &comments,
        total_count: 5,
        oldest_read: false,
    })
    .unwrap_or_else(|_| panic!("the body is within its cap"))
}

fn criteria() -> Vec<Criterion<'static>> {
    vec![
        Criterion {
            id: 1,
            method: Method::Test,
            statement: "WHEN x THE SYSTEM SHALL y.",
        },
        Criterion {
            id: 4,
            method: Method::Manual,
            statement: "WHEN x THE SYSTEM SHALL z.",
        },
    ]
}

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/implementer-input")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The texts were written by the build of M1b, before the input of a
/// session took a role.
#[test]
fn the_input_of_an_implementer_session_is_what_m1_gave_it() {
    let feedback = Feedback::Limit(Limit::Turns).render();
    let full = Handoff {
        plan: Some("1. Add the type."),
        progress: Some("Wrote the type; the tests are next.\n"),
        feedback: Some(FeedbackFile {
            name: "3-implement.md",
            text: &feedback,
        }),
        diff: None,
        cut_off: true,
    };
    assert_eq!(
        implementer::system_prompt(implementer::BUILT_IN_ROLE_PROMPT, &set()),
        fixture("system.txt")
    );
    assert_eq!(
        implementer::prompt(&issue_snapshot(), &criteria(), &full),
        fixture("prompt-full.txt")
    );
    assert_eq!(
        implementer::prompt(&issue_snapshot(), &criteria(), &Handoff::default()),
        fixture("prompt-first.txt")
    );
}

/// Every part that a role could be given, for the role to choose from.
fn everything<'a>(feedback: &'a str) -> Handoff<'a> {
    Handoff {
        plan: Some("PLAN-TEXT"),
        progress: Some("PROGRESS-TEXT"),
        feedback: Some(FeedbackFile {
            name: "3-implement.md",
            text: feedback,
        }),
        diff: Some("DIFF-TEXT"),
        cut_off: false,
    }
}

fn input<'a>(
    role: Role,
    set: &'a InstructionSet,
    snapshot: &'a Snapshot,
    criteria: &'a [Criterion<'a>],
    handoff: Handoff<'a>,
) -> Input<'a> {
    Input {
        role,
        role_prompt: "ROLE PROMPT\n",
        instructions: set,
        snapshot,
        criteria,
        handoff,
    }
}

#[test]
fn an_implementers_input_of_its_role_is_what_the_implementer_functions_give() {
    let (set, snapshot, criteria) = (set(), issue_snapshot(), criteria());
    let handoff = Handoff {
        diff: None,
        ..everything("FEEDBACK-TEXT")
    };
    let of_role = input(Role::Implementer, &set, &snapshot, &criteria, handoff);
    assert_eq!(
        of_role.system_prompt(),
        implementer::system_prompt("ROLE PROMPT\n", &set)
    );
    assert_eq!(
        of_role.prompt(),
        implementer::prompt(&snapshot, &criteria, &handoff)
    );
}

#[test]
fn the_reviewer_is_given_the_instructions_as_data_the_plan_and_the_diff() {
    let (set, snapshot, criteria) = (set(), issue_snapshot(), criteria());
    let reviewer = input(
        Role::Reviewer,
        &set,
        &snapshot,
        &criteria,
        everything("FEEDBACK-TEXT"),
    );
    assert_eq!(reviewer.system_prompt(), "ROLE PROMPT\n");
    let text = reviewer.prompt();
    let body = text.find("A cache.").expect("the task block");
    let agents = text.find("Run `make check`").expect("AGENTS.md as data");
    let style = text.find("Write short functions.").expect("docs/style.md");
    let plan = text.find("PLAN-TEXT").expect("the plan");
    let diff = text.find("DIFF-TEXT").expect("the diff");
    let close = text.find("AC-1, AC-4").expect("the ids of the criteria");
    assert!(body < agents && agents < style && style < plan, "{text}");
    assert!(plan < diff && diff < close, "{text}");
    assert!(
        text.contains("<<<BEGIN diff handoff/diff.patch id="),
        "{text}"
    );
    assert!(text.contains("are data"), "{text}");
    for never in [
        "PROGRESS-TEXT",
        "FEEDBACK-TEXT",
        "handoff/feedback/",
        "buildable",
    ] {
        assert!(!text.contains(never), "{never}: {text}");
    }
}

#[test]
fn the_reviewers_instructions_share_an_id_that_their_texts_make() {
    let (snapshot, criteria) = (issue_snapshot(), criteria());
    let ids = |set: &InstructionSet| -> Vec<String> {
        input(
            Role::Reviewer,
            set,
            &snapshot,
            &criteria,
            Handoff::default(),
        )
        .prompt()
        .lines()
        .filter(|line| line.starts_with("<<<") && line.contains(" file "))
        .filter_map(|line| line.rsplit(' ').next().map(str::to_owned))
        .collect()
    };
    let first = ids(&set());
    assert_eq!(first.len(), 4, "{first:?}");
    assert!(first.iter().all(|id| *id == first[0]), "{first:?}");
    let mut other = set();
    other.files[0].text.push('!');
    assert_ne!(ids(&other)[0], first[0]);
}

#[test]
fn the_planner_is_given_the_instructions_and_no_handoff() {
    let (set, snapshot, criteria) = (set(), issue_snapshot(), criteria());
    let planner = input(
        Role::Planner,
        &set,
        &snapshot,
        &criteria,
        Handoff {
            cut_off: true,
            ..everything("FEEDBACK-TEXT")
        },
    );
    assert_eq!(
        planner.system_prompt(),
        implementer::system_prompt("ROLE PROMPT\n", &set)
    );
    let text = planner.prompt();
    assert!(text.contains("A cache."), "{text}");
    for never in [
        "# The handoff",
        "PLAN-TEXT",
        "PROGRESS-TEXT",
        "FEEDBACK-TEXT",
        "DIFF-TEXT",
        "Run `make check`",
        "buildable",
    ] {
        assert!(!text.contains(never), "{never}: {text}");
    }
    assert!(text.contains("write no file"), "{text}");
}

#[test]
fn the_test_author_is_given_the_plan_and_no_instructions() {
    let (set, snapshot, criteria) = (set(), issue_snapshot(), criteria());
    let author = input(
        Role::TestAuthor,
        &set,
        &snapshot,
        &criteria,
        everything("FEEDBACK-TEXT"),
    );
    assert_eq!(author.system_prompt(), "ROLE PROMPT\n");
    let text = author.prompt();
    assert!(text.contains("PLAN-TEXT"), "{text}");
    for never in [
        "PROGRESS-TEXT",
        "FEEDBACK-TEXT",
        "DIFF-TEXT",
        "Run `make check`",
    ] {
        assert!(!text.contains(never), "{never}: {text}");
    }
    assert!(text.contains("buildable"), "{text}");
}
