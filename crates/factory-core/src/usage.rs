//! What a session used, as the supervisor hands it to the engine (SPEC
//! ORCH-4): the records of BUD-4 and BUD-10, and what BUD-9 records of the
//! plan's window.

use crate::implementer::Limit;

/// The usage of model calls (BUD-4): tokens of each kind, and the dollars in
/// millionths of a dollar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub micro_usd: u64,
}

impl Usage {
    /// Both together.
    #[must_use]
    pub fn plus(self, other: Self) -> Self {
        self.each(other, u64::saturating_add)
    }

    /// This one less `other`, and nothing below zero.
    #[must_use]
    pub fn less(self, other: Self) -> Self {
        self.each(other, u64::saturating_sub)
    }

    fn each(self, other: Self, with: impl Fn(u64, u64) -> u64) -> Self {
        Self {
            input_tokens: with(self.input_tokens, other.input_tokens),
            output_tokens: with(self.output_tokens, other.output_tokens),
            cache_read_tokens: with(self.cache_read_tokens, other.cache_read_tokens),
            cache_write_tokens: with(self.cache_write_tokens, other.cache_write_tokens),
            micro_usd: with(self.micro_usd, other.micro_usd),
        }
    }
}

/// What a record of usage holds (BUD-4, BUD-10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpendKind {
    /// One model call of a main loop.
    Call,
    /// What a session's subagents spent on one model: the session's totals
    /// less its main-loop calls.
    SubagentRemainder,
}

/// One record of usage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageRecord {
    pub model: String,
    pub kind: SpendKind,
    pub usage: Usage,
}

/// What one `rate_limit_event` shows (BUD-9). A field that the line lacks is
/// none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimit {
    /// Its `status`.
    pub status: Option<String>,
    /// The window that it is about, its `rateLimitType`.
    pub window: Option<String>,
    /// When that window resets, in Unix seconds.
    pub resets_at: Option<u64>,
    /// Each window that it gives figures of.
    pub windows: Vec<PlanWindow>,
    /// The `overageStatus` of the account.
    pub credits: Option<String>,
    /// Whether usage credits are in use (BUD-8).
    pub credits_in_use: bool,
}

impl RateLimit {
    /// The limit that it shows was reached: usage credits in use, which come
    /// first (BUD-8), or the limit of the plan (BUD-9).
    #[must_use]
    pub fn reached(&self) -> Option<Limit> {
        if self.credits_in_use {
            Some(Limit::UsageCredits)
        } else if self.status.as_deref() == Some("rejected") {
            Some(Limit::PlanWindow)
        } else {
            None
        }
    }

    /// Whether it shows usage credits refused, the one state that draws no
    /// warning (BUD-8).
    #[must_use]
    pub fn credits_refused(&self) -> bool {
        !self.credits_in_use && self.credits.as_deref() == Some("rejected")
    }
}

/// A window of the plan (BUD-9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanWindow {
    /// Its name, `seven_day` for one.
    pub name: String,
    /// The share of it that is used, in millionths.
    pub utilisation_millionths: Option<u64>,
    /// When it resets, in Unix seconds.
    pub resets_at: Option<u64>,
}

/// What a session used since its last batch (ORCH-4).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UsageBatch {
    pub records: Vec<UsageRecord>,
    pub rate_limits: Vec<RateLimit>,
}

impl UsageBatch {
    /// Whether it holds nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty() && self.rate_limits.is_empty()
    }
}
