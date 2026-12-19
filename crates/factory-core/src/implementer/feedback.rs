//! The feedback that the host writes into `handoff/feedback/` at a return
//! to `implement` (SPEC ORCH-10), and which the handoff block of the next
//! session takes (10.4).
//!
//! Gate feedback is written for a model (AG-10): a short summary, the
//! failing lines, a remediation hint where one is known, and the path of
//! the full log in the read-only handoff view. The failing lines are the
//! last 100 lines of the output *(tunable)* (10.4). The outcomes of a
//! session that returned no result say what ended it (BUD-7, ORCH-10), and
//! those of capture what it rejected or that nothing changed (9.4), and
//! those of the integrity check the rules that failed (VAL-4). A review that
//! requests changes gives its body and its line comments (PR-1).

use crate::input::{CUT_SHORT, end_line};
use crate::outbound::longest_backtick_run;

/// The number of lines of a command's output that gate feedback gives:
/// 100 *(tunable)* (10.4).
pub const TAIL_LINES: usize = 100;

/// How a command of a gate ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// It exited with this code.
    Code(i32),
    /// A signal of this number ended it.
    Signal(i32),
}

/// The feedback of a gate whose command failed (10.4, AG-10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateFeedback {
    command: String,
    exit: Exit,
    lines: usize,
    tail: String,
    hint: Option<String>,
    log: String,
}

impl GateFeedback {
    /// The feedback of `command`, which ended as `exit` with `output`,
    /// whose full log lies at `log` in the read-only handoff view. A line
    /// ends at a line feed, and the last line may have none.
    #[must_use]
    pub fn new(command: &str, exit: Exit, output: &str, hint: Option<&str>, log: &str) -> Self {
        let (lines, tail) = tail(output);
        Self {
            command: command.to_owned(),
            exit,
            lines,
            tail: tail.to_owned(),
            hint: hint.map(str::to_owned),
            log: log.to_owned(),
        }
    }

    /// The last [`TAIL_LINES`] lines of the output, with their endings.
    #[must_use]
    pub fn tail(&self) -> &str {
        &self.tail
    }

    fn render(&self) -> String {
        let ended = match self.exit {
            Exit::Code(code) => format!("exited with code {code}"),
            Exit::Signal(signal) => format!("was ended by signal {signal}"),
        };
        let shown = if self.lines > TAIL_LINES {
            format!("the last {TAIL_LINES} are below")
        } else {
            "all are below".to_owned()
        };
        let mut text = format!(
            "A gate failed. `{}` {ended}. Its output has {} lines, and {shown}.\n\n",
            self.command, self.lines
        );
        text.push_str(&fenced(&self.tail));
        if let Some(hint) = &self.hint {
            text.push_str("\nHint: ");
            text.push_str(hint);
            text.push('\n');
        }
        text.push_str("\nThe full log is `");
        text.push_str(&self.log);
        text.push_str("`.\n");
        text
    }
}

/// The number of lines of `output`, and its last [`TAIL_LINES`] lines with
/// their endings. A line ends at a line feed, and the last line may have
/// none.
fn tail(output: &str) -> (usize, &str) {
    let ends: Vec<usize> = output.match_indices('\n').map(|(at, _)| at + 1).collect();
    let lines = ends.len() + usize::from(!output.is_empty() && !output.ends_with('\n'));
    let start = lines.checked_sub(TAIL_LINES + 1).map_or(0, |cut| ends[cut]);
    (lines, &output[start..])
}

/// The feedback of a required check that is red on the head that the
/// factory published (VAL-8, VAL-9): the tail of the failing step of its
/// job, or why there is no log to take it from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckFeedback {
    check: String,
    conclusion: String,
    head: String,
    found: CheckLog,
}

/// What the log of a red check gave.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CheckLog {
    /// The failing step's lines, of which `tail` is the last.
    Step {
        step: Option<String>,
        exit_code: Option<i32>,
        lines: usize,
        tail: String,
        log: String,
    },
    /// No log could be read, for this reason.
    None(String),
}

impl CheckFeedback {
    /// The feedback of the check `check`, red with `conclusion` on `head`,
    /// whose failing step `step` ended with `exit_code` and wrote `output`,
    /// and whose job's full log lies at `log` in the read-only handoff view.
    #[must_use]
    pub fn new(
        (check, conclusion, head): (&str, &str, &str),
        step: Option<&str>,
        exit_code: Option<i32>,
        output: &str,
        log: &str,
    ) -> Self {
        let (lines, tail) = tail(output);
        Self {
            check: check.to_owned(),
            conclusion: conclusion.to_owned(),
            head: head.to_owned(),
            found: CheckLog::Step {
                step: step.map(str::to_owned),
                exit_code,
                lines,
                tail: tail.to_owned(),
                log: log.to_owned(),
            },
        }
    }

    /// The feedback of the check `check`, red with `conclusion` on `head`,
    /// whose log could not be read, for the reason `why`.
    #[must_use]
    pub fn without_log((check, conclusion, head): (&str, &str, &str), why: &str) -> Self {
        Self {
            check: check.to_owned(),
            conclusion: conclusion.to_owned(),
            head: head.to_owned(),
            found: CheckLog::None(why.to_owned()),
        }
    }

    /// The last [`TAIL_LINES`] lines of the failing step, where there is a
    /// log.
    #[must_use]
    pub fn tail(&self) -> Option<&str> {
        match &self.found {
            CheckLog::Step { tail, .. } => Some(tail),
            CheckLog::None(_) => None,
        }
    }

    fn render(&self) -> String {
        let mut text = format!(
            "A required check is red on the head that was published, `{}`: `{}` concluded \
             with `{}`. The pull request stays open, and the next candidate is published to \
             the same branch, on top of that head.\n\n",
            self.head, self.check, self.conclusion
        );
        match &self.found {
            CheckLog::Step {
                step,
                exit_code,
                lines,
                tail,
                log,
            } => {
                let shown = if *lines > TAIL_LINES {
                    format!("the last {TAIL_LINES} are below")
                } else {
                    "all are below".to_owned()
                };
                let exited = exit_code
                    .map(|code| format!(", which exited with code {code}"))
                    .unwrap_or_default();
                match step {
                    Some(step) => text.push_str(&format!(
                        "Its failing step is `{step}`{exited}. The step's output has {lines} \
                         lines, and {shown}.\n\n"
                    )),
                    None => text.push_str(&format!(
                        "No step of its job is marked as failed, so the log of the whole job \
                         is taken{exited}. It has {lines} lines, and {shown}.\n\n"
                    )),
                }
                text.push_str(&fenced(tail));
                text.push_str("\nThe full log of the job is `");
                text.push_str(log);
                text.push_str("`.\n");
            }
            CheckLog::None(why) => {
                text.push_str("Its log could not be read: ");
                text.push_str(why);
                text.push_str(".\n");
            }
        }
        text
    }
}

/// The feedback of a review by an authorised actor that requests changes
/// (PR-1, ORCH-10): its body and its line comments, those of authorised
/// actors alone, which the host chose before it made this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewFeedback {
    review: u64,
    reviewer: String,
    head: String,
    body: String,
    comments: Vec<LineComment>,
}

/// A line comment of a review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineComment {
    /// The login of its author.
    pub author: String,
    /// The path that it is on.
    pub path: String,
    /// Its line in the current diff, where GitHub gives one: a comment on a
    /// line that a later push changed has none.
    pub line: Option<u64>,
    /// Its text, as the author wrote it.
    pub body: String,
}

impl ReviewFeedback {
    /// The feedback of the review `review` of `reviewer`, submitted on
    /// `head`, with `body` and `comments`.
    #[must_use]
    pub fn new(
        (review, reviewer, head): (u64, &str, &str),
        body: &str,
        comments: Vec<LineComment>,
    ) -> Self {
        Self {
            review,
            reviewer: reviewer.to_owned(),
            head: head.to_owned(),
            body: body.to_owned(),
            comments,
        }
    }

    fn render(&self) -> String {
        let mut text = format!(
            "A review requested changes on the head that was published, `{}`: the review {} \
             of `{}`. The pull request stays open, and the next candidate is published to the \
             same branch, on top of that head. Make the changes that the review asks for.\n\n",
            self.head, self.review, self.reviewer
        );
        if self.body.is_empty() {
            text.push_str("The review has no body.\n");
        } else {
            text.push_str("The body of the review:\n\n");
            text.push_str(&fenced(&self.body));
        }
        if self.comments.is_empty() {
            text.push_str("\nThe review has no line comments.\n");
            return text;
        }
        text.push_str(&format!(
            "\nThe review has {} line comments.\n",
            self.comments.len()
        ));
        for comment in &self.comments {
            let line = comment.line.map_or_else(
                || "on no line of the current diff".to_owned(),
                |line| format!("line {line}"),
            );
            text.push_str(&format!(
                "\n`{}`, {line}, by `{}`:\n\n",
                comment.path, comment.author
            ));
            text.push_str(&fenced(&comment.body));
        }
        text
    }
}

/// A limit of the session that stopped it (BUD-7 to BUD-9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Turns,
    WallClock,
    Spend,
    /// Usage credits were in use (BUD-8).
    UsageCredits,
    /// Usage credits were switched on, or a line did not say that they are
    /// refused, in a session of `sf daemon` (BUD-8, D-14).
    CreditsOn,
    /// The session met the limit of the plan's window (BUD-9).
    PlanWindow,
}

/// A deadline of 8.2 that passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deadline {
    Idle,
    ToolCall,
}

/// The feedback of a return to `implement` (ORCH-10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Feedback {
    /// A command of a gate failed.
    Gate(GateFeedback),
    /// A required check is red on the published head (VAL-9).
    Check(CheckFeedback),
    /// A review by an authorised actor requests changes (PR-1).
    Review(ReviewFeedback),
    /// The reviewer's result failed the gate of VAL-11, as the host wrote
    /// it ([`crate::reviewer::Gate::feedback`]).
    Reviewer { text: String },
    /// The session ended with status `failed`, with no result, or with a
    /// result that the schema rejects (8.6).
    AgentFailure { summary: String },
    /// A deadline of 8.2 passed.
    Stall(Deadline),
    /// A loop was detected in the session (8.7), as the note describes it.
    Loop { note: String },
    /// A limit of the session was reached.
    Limit(Limit),
    /// Capture rejected the round's change set or its subject (9.4): each
    /// rejection with its reason, the paths among them as the host read them.
    CaptureRejected { rejections: Vec<String> },
    /// Capture made the tree that the workspace was last created or captured
    /// from (ORCH-6), with the feedback that the session had been given.
    Unchanged { given: Option<String> },
    /// The integrity check failed (11.3, VAL-4): each rule that failed, by
    /// its name, with the lines of the paths that drew it (GH-5c), and the
    /// request to split where the size budget was one of them.
    IntegrityFailed {
        rules: Vec<(String, Vec<String>)>,
        split: Option<Split>,
    },
}

/// The request to split of a `fail` of the size budget (11.3, ORCH-10):
/// the changed lines that were counted, and the budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Split {
    /// The changed lines, lockfiles and generated files excluded (VAL-5).
    pub changed_lines: u64,
    /// `max_changed_lines` of the policy (16.2).
    pub max_changed_lines: u64,
}

impl Feedback {
    /// The text of the feedback file.
    #[must_use]
    pub fn render(&self) -> String {
        match self {
            Self::Gate(gate) => gate.render(),
            Self::Check(check) => check.render(),
            Self::Review(review) => review.render(),
            Self::Reviewer { text } => text.clone(),
            Self::AgentFailure { summary } => {
                format!("The last session failed: {summary}.\n\n{CUT_SHORT}")
            }
            Self::Stall(deadline) => {
                let deadline = match deadline {
                    Deadline::Idle => "idle deadline: it produced nothing for too long",
                    Deadline::ToolCall => "tool call deadline: one tool call ran too long",
                };
                format!("The last session was interrupted at its {deadline}.\n\n{CUT_SHORT}")
            }
            Self::Loop { note } => format!(
                "The last session was interrupted in a loop of tool calls: {note}.\n\n{CUT_SHORT}"
            ),
            Self::Limit(limit) => {
                let limit = match limit {
                    Limit::Turns => "its limit of turns",
                    Limit::WallClock => "its wall clock limit",
                    Limit::Spend => "its spend limit",
                    Limit::UsageCredits => "the use of usage credits",
                    Limit::CreditsOn => "usage credits that are switched on for the account",
                    Limit::PlanWindow => "the limit of the plan's usage window",
                };
                format!("The last session was stopped at {limit}.\n\n{CUT_SHORT}")
            }
            Self::CaptureRejected { rejections } => {
                let mut text = String::from(
                    "Capture rejected the change set of the last session, so nothing was \
                     committed. The workspace is as it left it. Each rejection, with its \
                     reason:\n\n",
                );
                text.push_str(&fenced(&rejections.join("\n")));
                text
            }
            Self::Unchanged { given } => {
                let mut text = String::from(
                    "The last session changed nothing: capture made the tree that the \
                     workspace was last created or captured from, so there is no candidate.\n\n",
                );
                match given {
                    Some(given) => {
                        text.push_str("It had been given this feedback:\n\n");
                        text.push_str(&fenced(given));
                    }
                    None => text.push_str("It was given no feedback.\n"),
                }
                text
            }
            Self::IntegrityFailed { rules, split } => {
                let mut text = String::from(
                    "The integrity check failed on the candidate of the last session, so it is \
                     not published. The workspace is as it left it. Each rule that failed, with \
                     the paths that drew it:\n",
                );
                for (rule, paths) in rules {
                    text.push_str("\nThe rule `");
                    text.push_str(rule);
                    text.push_str("`:\n\n");
                    text.push_str(&fenced(&paths.join("\n")));
                }
                if let Some(Split {
                    changed_lines,
                    max_changed_lines,
                }) = split
                {
                    text.push_str(&format!(
                        "\nThe change has {changed_lines} changed lines, lockfiles and generated \
                         files excluded, which is more than the size budget of \
                         {max_changed_lines}. Please split the work: make a smaller change that \
                         does a part of the issue within the budget, and leave the rest for a \
                         later change. A change over the budget is not failed a second time; it \
                         is flagged for the reviewer.\n"
                    ));
                }
                text
            }
        }
    }
}

/// `text` in a fenced code block that no run of backticks in it closes.
fn fenced(text: &str) -> String {
    let fence = "`".repeat(longest_backtick_run(text).max(2) + 1);
    let mut block = format!("{fence}text\n{text}");
    end_line(&mut block);
    block.push_str(&fence);
    block.push('\n');
    block
}
