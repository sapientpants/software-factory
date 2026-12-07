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
//! those of the integrity check the rules that failed (VAL-4).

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
        let ends: Vec<usize> = output.match_indices('\n').map(|(at, _)| at + 1).collect();
        let lines = ends.len() + usize::from(!output.is_empty() && !output.ends_with('\n'));
        let start = lines.checked_sub(TAIL_LINES + 1).map_or(0, |cut| ends[cut]);
        Self {
            command: command.to_owned(),
            exit,
            lines,
            tail: output[start..].to_owned(),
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

/// A limit of the session that stopped it (BUD-7 to BUD-9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Turns,
    WallClock,
    Spend,
    /// Usage credits were in use (BUD-8).
    UsageCredits,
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

/// What tells the next session that the work of the last was not captured.
pub(super) const CUT_SHORT: &str = "Nothing of that session was captured, and the workspace is as it \
left it. This session continues work that was cut short.\n";

impl Feedback {
    /// The text of the feedback file.
    #[must_use]
    pub fn render(&self) -> String {
        match self {
            Self::Gate(gate) => gate.render(),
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

/// Ends the last line of `text` with a line feed where it has none.
pub(super) fn end_line(text: &mut String) {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
}
