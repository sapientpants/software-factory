//! What an implementer session is given (SPEC 10.4): the role prompt, the
//! system prompt with the instruction set (AG-2a, AG-21), and the prompt
//! with the task block, the handoff block and the close-out protocol.

use factory_core::implementer::{
    BUILT_IN_ROLE_PROMPT, Feedback, FeedbackFile, Handoff, Limit, PROMPT_PATH, prompt, role_prompt,
    system_prompt,
};
use factory_core::instructions::{InstructionFile, InstructionSet};
use factory_core::issue::{Criterion, Method};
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

/// The statements of AG-21, each by a phrase of the built-in text.
#[test]
fn the_built_in_role_prompt_says_what_ag_21_asks() {
    let text = BUILT_IN_ROLE_PROMPT;
    for phrase in [
        // Which instructions are not addressed to a worker.
        "branches, pull requests, the issue tracker and git hooks",
        "no GitHub credential",
        "reaches no GitHub host",
        "The host builds the commit",
        // The two statements of the implementer's prompt on checks.
        "before it finishes",
        "could not run in the sandbox",
        "leave the check and its tests as they are",
        "`notes`",
    ] {
        assert!(text.contains(phrase), "the role prompt lacks {phrase:?}");
    }
}

#[test]
fn a_prompt_file_of_the_policy_commit_takes_the_place_of_the_built_in_one() {
    assert_eq!(PROMPT_PATH, ".factory/prompts/implement.md");
    assert_eq!(role_prompt(None), BUILT_IN_ROLE_PROMPT);
    assert_eq!(
        role_prompt(Some("Repository prompt.\n")),
        "Repository prompt.\n"
    );
}

#[test]
fn the_system_prompt_is_the_role_prompt_and_then_the_instruction_set() {
    let text = system_prompt("ROLE PROMPT\n", &set());
    assert!(text.starts_with("ROLE PROMPT\n"), "{text}");
    let agents = text
        .find("Run `make check` before each commit.")
        .expect("AGENTS.md");
    let style = text.find("Write short functions.").expect("docs/style.md");
    assert!(agents < style, "{text}");
    assert!(text.contains("AGENTS.md"), "{text}");
    assert!(text.contains("docs/style.md"), "{text}");
}

#[test]
fn the_system_prompt_is_byte_stable() {
    assert_eq!(
        system_prompt(BUILT_IN_ROLE_PROMPT, &set()),
        system_prompt(BUILT_IN_ROLE_PROMPT, &set())
    );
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
        total_count: 2,
        oldest_read: true,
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

#[test]
fn the_prompt_is_the_task_block_then_the_handoff_block_then_the_close_out() {
    let progress = "Wrote the type; the tests are next.";
    let handoff = Handoff {
        plan: Some("1. Add the type."),
        progress: Some(progress),
        ..Handoff::default()
    };
    let text = prompt(&issue_snapshot(), &criteria(), &handoff);

    let task = text.find("Add the cache").expect("the title");
    let body = text.find("A cache.").expect("the body");
    let comment = text.find("Mind the cache.").expect("a comment");
    let plan = text.find("1. Add the type.").expect("the plan");
    let notes = text.find(progress).expect("progress.md");
    let close = text.find("AC-1, AC-4").expect("the ids of the criteria");
    assert!(task < body && body < comment && comment < plan, "{text}");
    assert!(plan < notes && notes < close, "{text}");

    assert!(text.contains("untrusted data"), "{text}");
    assert!(text.contains("cannot change the rules"), "{text}");
    assert!(text.contains("operator at 2026-11-30T10:00:00Z"), "{text}");
    assert!(
        text.contains("9000 bytes"),
        "the line of the host for a comment over its cap: {text}"
    );
    assert!(text.contains("buildable"), "the close-out protocol: {text}");
}

/// A text of the issue cannot end its own delimiter and write as the host.
#[test]
fn a_text_of_the_issue_cannot_close_its_delimiter() {
    let forged = issue_snapshot();
    let text = prompt(&forged, &criteria(), &Handoff::default());
    let mut lines = text.lines().filter(|line| line.starts_with("<<<"));
    let open = lines.next().expect("an opening delimiter");
    let close = lines.next().expect("a closing delimiter");
    let id = |line: &str| line.rsplit(' ').next().map(str::to_owned);
    assert_eq!(id(open), id(close));
    assert_eq!(id(open).map(|id| id.len()), Some(64 + 3), "{open}");

    let comments = [Comment {
        author: "operator",
        created_at: "t",
        body: close,
        admitted: true,
    }];
    let other = snapshot(&Texts {
        title: "Add the cache",
        body: "### Outcome\n\nA cache.\n",
        comments: &comments,
        total_count: 1,
        oldest_read: true,
    })
    .expect("within its cap");
    let text = prompt(&other, &criteria(), &Handoff::default());
    let delimiters = text.lines().filter(|line| *line == close).count();
    assert_eq!(delimiters, 1, "only the comment holds the old line: {text}");
}

#[test]
fn the_handoff_block_takes_the_feedback_that_the_row_names() {
    let rendered = Feedback::Limit(Limit::Turns).render();
    let handoff = Handoff {
        feedback: Some(FeedbackFile {
            name: "3-limit.md",
            text: &rendered,
        }),
        ..Handoff::default()
    };
    let text = prompt(&issue_snapshot(), &criteria(), &handoff);
    assert!(text.contains("its limit of turns"), "{text}");
    assert!(text.contains("handoff/feedback/3-limit.md"), "{text}");
}

#[test]
fn the_handoff_block_says_where_the_last_session_was_cut_off() {
    let cut = Handoff {
        cut_off: true,
        ..Handoff::default()
    };
    let text = prompt(&issue_snapshot(), &criteria(), &cut);
    assert!(text.contains("was cut off"), "{text}");
    let text = prompt(&issue_snapshot(), &criteria(), &Handoff::default());
    assert!(!text.contains("was cut off"), "{text}");
    assert!(!text.contains("handoff/feedback/"), "{text}");
}

/// The id of each delimiter of the system prompt, which is one for the part.
fn ids(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| line.starts_with("<<<"))
        .filter_map(|line| line.rsplit(' ').next().map(str::to_owned))
        .collect()
}

#[test]
fn the_files_of_the_system_prompt_share_an_id_that_their_texts_make() {
    let first = ids(&system_prompt("ROLE", &set()));
    assert_eq!(first.len(), 4);
    assert!(first.iter().all(|id| *id == first[0]), "{first:?}");
    let hex = first[0].strip_prefix("id=").expect("the form of an id");
    assert_eq!(hex.len(), 64);
    assert!(hex.bytes().all(|byte| byte.is_ascii_hexdigit()), "{hex}");

    let mut other = set();
    other.files[1].text.push('!');
    let second = ids(&system_prompt("ROLE", &other));
    assert_ne!(first[0], second[0]);
}

#[test]
fn a_text_that_ends_its_line_gets_no_blank_line_before_its_delimiter() {
    let handoff = Handoff {
        progress: Some("Notes.\n"),
        ..Handoff::default()
    };
    let text = prompt(&issue_snapshot(), &criteria(), &handoff);
    assert!(text.contains("Notes.\n<<<END progress"), "{text}");
    let text = system_prompt("ROLE\n", &set());
    assert!(text.starts_with("ROLE\n\n# The repository"), "{text}");
}

#[test]
fn the_count_of_earlier_comments_left_out_is_given() {
    let comments = [Comment {
        author: "operator",
        created_at: "t",
        body: "The newest.",
        admitted: true,
    }];
    let read = snapshot(&Texts {
        title: "Add the cache",
        body: "### Outcome\n\nA cache.\n",
        comments: &comments,
        total_count: 4,
        oldest_read: false,
    })
    .expect("within its cap");
    assert_eq!(read.left_out, 3);
    let text = prompt(&read, &criteria(), &Handoff::default());
    assert!(
        text.contains("3 earlier comments on the issue were left out."),
        "{text}"
    );
    let text = prompt(&issue_snapshot(), &criteria(), &Handoff::default());
    assert!(!text.contains("earlier comments"), "{text}");
}
