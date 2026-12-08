//! The feedback that the host writes into `handoff/feedback/` for the next
//! implementer session (SPEC 10.4, AG-10, ORCH-10, BUD-7, VAL-9).

use factory_core::implementer::{
    CheckFeedback, Deadline, Exit, Feedback, GateFeedback, Limit, LineComment, ReviewFeedback,
    Split,
};

fn output(lines: usize) -> String {
    (1..=lines).map(|n| format!("line {n}\n")).collect()
}

#[test]
fn gate_feedback_gives_the_command_the_exit_code_the_tail_and_the_log() {
    let gate = GateFeedback::new(
        "make test",
        Exit::Code(101),
        &output(250),
        Some("Run the failing test alone with `make test ONLY=it_works`."),
        "handoff/logs/verify-2.log",
    );
    let text = Feedback::Gate(gate).render();
    assert!(text.contains("`make test` exited with code 101"), "{text}");
    assert!(text.contains("250 lines"), "{text}");
    assert!(text.contains("line 151\n"), "{text}");
    assert!(text.contains("line 250\n"), "{text}");
    assert!(!text.contains("line 150\n"), "{text}");
    assert!(
        text.contains("Run the failing test alone with `make test ONLY=it_works`."),
        "{text}"
    );
    assert!(text.contains("handoff/logs/verify-2.log"), "{text}");
}

#[test]
fn a_short_output_is_given_whole_and_a_signal_is_named() {
    let gate = GateFeedback::new("make", Exit::Signal(9), "one\ntwo", None, "log");
    assert_eq!(gate.tail(), "one\ntwo");
    let text = Feedback::Gate(gate).render();
    assert!(text.contains("`make` was ended by signal 9"), "{text}");
    assert!(!text.contains("Hint"), "{text}");
}

#[test]
fn the_tail_counts_lines_by_line_feed_and_keeps_their_endings() {
    let gate = GateFeedback::new("x", Exit::Code(1), &output(100), None, "log");
    assert_eq!(gate.tail(), output(100));
    let gate = GateFeedback::new("x", Exit::Code(1), &output(101), None, "log");
    assert!(gate.tail().starts_with("line 2\n"));
}

/// VAL-9: a red check gives the check, the head, the failing step with its
/// exit code, the tail of its lines and the path of the job's log.
#[test]
fn check_feedback_gives_the_check_the_step_the_tail_and_the_log() {
    let named = ("test", "failure", "c0ffee");
    let check = CheckFeedback::new(
        named,
        Some("Test"),
        Some(101),
        &output(150),
        "/logs/4-ci.log",
    );
    assert!(
        check
            .tail()
            .is_some_and(|tail| tail.starts_with("line 51\n"))
    );
    let text = Feedback::Check(check).render();
    assert!(
        text.contains("published, `c0ffee`: `test` concluded with `failure`"),
        "{text}"
    );
    assert!(text.contains("same branch"), "{text}");
    assert!(
        text.contains("Its failing step is `Test`, which exited with code 101."),
        "{text}"
    );
    assert!(
        text.contains("150 lines, and the last 100 are below"),
        "{text}"
    );
    assert!(
        text.contains("line 150\n") && !text.contains("line 50\n"),
        "{text}"
    );
    assert!(
        text.contains("The full log of the job is `/logs/4-ci.log`."),
        "{text}"
    );

    let whole = CheckFeedback::new(named, None, None, "one\n", "/logs/4-ci.log");
    let text = Feedback::Check(whole).render();
    assert!(
        text.contains("No step of its job is marked as failed"),
        "{text}"
    );
    assert!(text.contains("1 lines, and all are below"), "{text}");
    assert!(!text.contains("exited"), "{text}");

    // A last line without a line feed counts, and exactly 100 lines are
    // all given.
    let text = Feedback::Check(CheckFeedback::new(named, None, None, "a\nb", "log")).render();
    assert!(text.contains("It has 2 lines"), "{text}");
    let hundred = CheckFeedback::new(named, Some("Test"), None, &output(100), "log");
    let text = Feedback::Check(hundred).render();
    assert!(text.contains("100 lines, and all are below"), "{text}");

    let none = CheckFeedback::without_log(named, "no job");
    assert_eq!(none.tail(), None);
    let text = Feedback::Check(none).render();
    assert!(
        text.contains("Its log could not be read: no job."),
        "{text}"
    );
}

/// A fence of the output that the output cannot close.
#[test]
fn output_that_holds_a_fence_cannot_close_its_own() {
    let gate = GateFeedback::new("x", Exit::Code(1), "````\nafter", None, "log");
    let text = Feedback::Gate(gate).render();
    assert!(text.contains("`````text\n````\nafter\n`````"), "{text}");
}

#[test]
fn each_limit_and_deadline_is_named() {
    let cases = [
        (Feedback::Limit(Limit::Turns), "turns"),
        (Feedback::Limit(Limit::WallClock), "wall clock"),
        (Feedback::Limit(Limit::Spend), "spend"),
        (Feedback::Limit(Limit::UsageCredits), "usage credits"),
        (Feedback::Limit(Limit::PlanWindow), "plan"),
        (Feedback::Stall(Deadline::Idle), "idle"),
        (Feedback::Stall(Deadline::ToolCall), "tool call"),
    ];
    for (feedback, word) in cases {
        let text = feedback.render();
        assert!(text.contains(word), "{word}: {text}");
        assert!(text.contains("cut short"), "{word}: {text}");
    }
}

#[test]
fn an_agent_failure_and_a_loop_carry_their_text() {
    let text = Feedback::AgentFailure {
        summary: "the criteria leave out AC-3".into(),
    }
    .render();
    assert!(text.contains("the criteria leave out AC-3"), "{text}");
    let text = Feedback::Loop {
        note: "`Read src/a.rs` three times".into(),
    }
    .render();
    assert!(text.contains("`Read src/a.rs` three times"), "{text}");
}

#[test]
fn the_summary_says_whether_the_output_is_given_whole() {
    let long = Feedback::Gate(GateFeedback::new(
        "x",
        Exit::Code(1),
        &output(101),
        None,
        "log",
    ));
    assert!(
        long.render()
            .contains("101 lines, and the last 100 are below")
    );
    let whole = Feedback::Gate(GateFeedback::new(
        "x",
        Exit::Code(1),
        &output(100),
        None,
        "log",
    ));
    assert!(whole.render().contains("100 lines, and all are below"));
}

#[test]
fn the_fence_closes_on_the_line_after_the_output() {
    let text = Feedback::Gate(GateFeedback::new(
        "x",
        Exit::Code(1),
        &output(2),
        None,
        "log",
    ))
    .render();
    assert!(text.contains("```text\nline 1\nline 2\n```\n"), "{text}");
    let text = Feedback::Gate(GateFeedback::new("x", Exit::Code(1), "", None, "log")).render();
    assert!(text.contains("```text\n```\n"), "{text}");
}

/// ORCH-10: a capture that rejects gives each rejection, in a fence that no
/// path can close, and says that nothing was committed.
#[test]
fn a_rejected_capture_lists_each_rejection_in_a_fence() {
    let text = Feedback::CaptureRejected {
        rejections: vec![
            "big.bin: 6000000 bytes, over the limit of a file".into(),
            "a```b: not a regular file or symbolic link".into(),
        ],
    }
    .render();
    assert!(text.contains("big.bin: 6000000 bytes"), "{text}");
    assert!(text.contains("````text\n"), "{text}");
    assert!(text.contains("nothing was committed"), "{text}");
    assert!(!text.contains("cut short"), "{text}");
    assert!(!text.contains("split"), "{text}");
}

/// 11.3, ORCH-10: a `fail` of the size budget asks for a smaller change,
/// with the lines that were counted and the budget, after the paths.
#[test]
fn a_size_budget_fail_asks_the_session_to_split_the_change() {
    let text = Feedback::IntegrityFailed {
        rules: vec![("size budget".into(), vec!["src/a.rs (601)".into()])],
        split: Some(Split {
            changed_lines: 601,
            max_changed_lines: 600,
        }),
    }
    .render();
    assert!(text.contains("src/a.rs (601)\n```\n"), "{text}");
    assert!(
        text.contains("601 changed lines") && text.contains("size budget of 600"),
        "{text}"
    );
    assert!(text.contains("split"), "{text}");
    assert!(text.contains("smaller change"), "{text}");
    assert!(
        text.find("src/a.rs") < text.find("smaller change"),
        "{text}"
    );
}

/// ORCH-10: a capture that made the tree it started from says that the
/// session changed nothing, and gives the feedback that it had been given.
#[test]
fn an_unchanged_capture_says_so_with_the_feedback_that_was_given() {
    let text = Feedback::Unchanged {
        given: Some("A gate failed.\n".into()),
    }
    .render();
    assert!(text.contains("changed nothing"), "{text}");
    assert!(text.contains("A gate failed."), "{text}");
    let text = Feedback::Unchanged { given: None }.render();
    assert!(text.contains("changed nothing"), "{text}");
    assert!(text.contains("was given no feedback"), "{text}");
}

/// ORCH-10, VAL-4: an integrity `fail` gives each rule that failed, each
/// with its paths in a fence, and says that the candidate is not published.
#[test]
fn an_integrity_fail_names_each_rule_that_failed_with_its_paths() {
    let text = Feedback::IntegrityFailed {
        rules: vec![
            (
                "workflow".into(),
                vec![".github/workflows/ci.yml (/.github/workflows/**)".into()],
            ),
            (
                "deny list".into(),
                vec![
                    "CLAUDE.local.md (CLAUDE.local.md)".into(),
                    "target/x (target/**)".into(),
                ],
            ),
        ],
        split: None,
    }
    .render();
    assert!(text.contains("The integrity check failed"), "{text}");
    assert!(text.contains("workflow"), "{text}");
    assert!(
        text.contains("```text\n.github/workflows/ci.yml (/.github/workflows/**)\n```\n"),
        "{text}"
    );
    assert!(
        text.contains("CLAUDE.local.md (CLAUDE.local.md)\ntarget/x (target/**)\n"),
        "{text}"
    );
    assert!(text.find("workflow") < text.find("deny list"), "{text}");
    assert!(!text.contains("cut short"), "{text}");
}

/// PR-1, ORCH-10: a review that requests changes gives the head, the
/// review and its author, its body and each line comment with its path, its
/// line and its author, each text fenced so that none closes its block.
#[test]
fn review_feedback_gives_the_body_and_each_line_comment() {
    let review = ReviewFeedback::new(
        (77, "operator", "c0ffee"),
        "Please rename `x`.\n```\nnot a fence end\n",
        vec![
            LineComment {
                author: "operator".to_owned(),
                path: "src/lib.rs".to_owned(),
                line: Some(12),
                body: "Too long.".to_owned(),
            },
            LineComment {
                author: "operator".to_owned(),
                path: "README.md".to_owned(),
                line: None,
                body: "Outdated.".to_owned(),
            },
        ],
    );
    let text = Feedback::Review(review).render();
    for part in [
        "on the head that was published, `c0ffee`: the review 77 of `operator`",
        "same branch",
        "````text\nPlease rename `x`.\n```\nnot a fence end\n````\n",
        "`src/lib.rs`, line 12, by `operator`:",
        "Too long.",
        "`README.md`, on no line of the current diff, by `operator`:",
        "Outdated.",
    ] {
        assert!(text.contains(part), "{part}\n{text}");
    }
}

#[test]
fn review_feedback_without_a_body_or_comments_says_so() {
    let text = Feedback::Review(ReviewFeedback::new((1, "op", "abc"), "", Vec::new())).render();
    assert!(text.contains("The review has no body."), "{text}");
    assert!(text.contains("no line comments"), "{text}");
}
