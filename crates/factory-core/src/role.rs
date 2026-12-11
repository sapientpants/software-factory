//! The roles of an agent session (SPEC 10.2), and what the table there gives
//! a session of each: whether it writes in what it works in, the view of the
//! handoff that it is given (9.1) and where the repository instructions reach
//! it (AG-2a). Its tools are named by the driver (AG-22), and the mount mode
//! that holds a read-only role is the sandbox's (10.2).

/// The role of a session (10.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The planner.
    Planner,
    /// The test author (M3).
    TestAuthor,
    /// The implementer.
    Implementer,
    /// The reviewer.
    Reviewer,
}

/// What of the run's handoff and logs a role is given, in its handoff block
/// (AG-23) and in its read-only handoff view (9.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct View {
    /// `handoff/plan.md`.
    pub plan: bool,
    /// `handoff/progress.md`.
    pub progress: bool,
    /// The feedback file that the `runs` row names (ORCH-10).
    pub feedback: bool,
    /// `handoff/diff.patch`, the diff `base_sha..head` (10.2).
    pub diff: bool,
    /// The run's `logs/`, whose full logs gate feedback names (10.4).
    pub logs: bool,
}

impl View {
    /// Whether the view holds a part of the handoff, and the role is given a
    /// handoff block (AG-23). The logs are no part of it.
    #[must_use]
    pub const fn holds_handoff(self) -> bool {
        self.plan || self.progress || self.feedback || self.diff
    }
}

/// Where the repository instructions of AG-2a reach a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instructions {
    /// In the system prompt file, after the role prompt (10.4).
    SystemPrompt,
    /// In a delimited data block of the prompt, and not in the system prompt
    /// file (AG-2a).
    Data,
    /// Nowhere: the table of 10.2 gives the role none.
    NotGiven,
}

impl Role {
    /// Whether a session of the role writes in what it works in. A role that
    /// does not is held to that by the mount mode, and not by its tools alone
    /// (10.2).
    #[must_use]
    pub const fn writes(self) -> bool {
        matches!(self, Self::Implementer | Self::TestAuthor)
    }

    /// The view of the handoff that the role is given (9.1, 10.2). The
    /// reviewer's holds neither `progress.md` nor feedback.
    #[must_use]
    pub const fn view(self) -> View {
        match self {
            Self::Planner => View {
                plan: false,
                progress: false,
                feedback: false,
                diff: false,
                logs: false,
            },
            Self::TestAuthor => View {
                plan: true,
                progress: false,
                feedback: false,
                diff: false,
                logs: false,
            },
            Self::Implementer => View {
                plan: true,
                progress: true,
                feedback: true,
                diff: false,
                logs: true,
            },
            Self::Reviewer => View {
                plan: true,
                progress: false,
                feedback: false,
                diff: true,
                logs: false,
            },
        }
    }

    /// Where the repository instructions reach a session of the role
    /// (AG-2a, 10.2).
    #[must_use]
    pub const fn instructions(self) -> Instructions {
        match self {
            Self::Planner | Self::Implementer => Instructions::SystemPrompt,
            Self::Reviewer => Instructions::Data,
            Self::TestAuthor => Instructions::NotGiven,
        }
    }
}
