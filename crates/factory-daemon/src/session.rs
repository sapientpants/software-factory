//! The supervision of an agent session (SPEC ORCH-4): it enforces the
//! session limits of section 14 and the deadlines of an agent stage (8.2),
//! detects a loop (8.7) and hands the engine the coarse events. Nothing finer
//! leaves it. Raw events go to `events.jsonl` alone (AG-6).

mod meter;
mod watch;

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use factory_agent::driver::{Cap, Error, Limits, Outcome, SessionHandle, SessionOutcome};
use factory_agent::event::AgentEvent;
use factory_core::config::SessionLimits;
use factory_core::engine::{ActivityId, ActivityOutcome, Event, Stage};
use factory_core::implementer::{Deadline, Feedback, Limit};
use factory_core::policy;
use factory_core::usage::Usage;
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::{Instant, timeout_at};
use tokio_util::sync::CancellationToken;

pub use meter::Prices;

use meter::{Meter, rate_limit, whole};
use watch::{Calls, Deadlines, after};

/// The shortest time between two batches of usage, but for the one before
/// the end (ORCH-4).
pub const BATCH_INTERVAL: Duration = Duration::from_secs(5);

/// The idle deadline of a session *(tunable)* (8.2).
pub const IDLE: Duration = Duration::from_secs(300);

/// The limits of the session of `stage` (section 14, 8.2): the turns and the
/// wall clock of every session, the spend limit of the stage and the time of
/// one tool call of the policy. A stage whose spend limit this build does not
/// know has none, and no session of it starts (BUD-11).
#[must_use]
pub fn limits_of(stage: Stage, session: &SessionLimits, policy: &policy::Limits) -> Option<Limits> {
    let usd = match stage {
        Stage::Plan => session.plan_usd.get(),
        Stage::Implement => session.implement_usd.get(),
        Stage::Review => session.review_usd.get(),
        _ => return None,
    };
    Some(Limits {
        turns: u32::try_from(session.turns.get()).unwrap_or(u32::MAX),
        usd,
        wall_clock: Duration::from_secs(session.minutes.get().saturating_mul(60)),
        idle: IDLE,
        tool_call: Duration::from_secs(policy.tool_call_timeout_secs.get()),
    })
}

/// How one session is supervised.
#[derive(Debug, Clone, Copy)]
pub struct Supervision<'a> {
    /// The stage execution of the session.
    pub activity: ActivityId,
    /// When the session started, from which its wall clock runs (BUD-6).
    pub started: Instant,
    /// Its limits, as the session spec has them.
    pub limits: Limits,
    /// What its calls cost.
    pub prices: Prices<'a>,
    /// [`BATCH_INTERVAL`], but in a test.
    pub batch_interval: Duration,
    /// Cancelled when SIGINT or SIGTERM reaches `sf`: the session is then
    /// interrupted through the stop sequence and ends as
    /// [`ActivityOutcome::Interrupted`] (19.3, ORCH-8).
    pub shutdown: &'a CancellationToken,
    /// The plan-limit pause that the sessions of `sf daemon` share (8.3),
    /// or `None` for `sf run`, whose session meets the plan's limit as BUD-9
    /// says. With it, a session that meets the plan's limit reports it here
    /// and is interrupted, as is every other session that shares it while
    /// the pause holds; and usage credits that are switched on stop the
    /// session as a limit, in use or not (BUD-8, D-14).
    pub plan: Option<&'a PlanLimit>,
}

/// Whether a session that is to start is interrupted before it starts: a
/// shutdown has begun (19.3), or the plan-limit pause of the daemon holds
/// (8.3).
#[must_use]
pub fn interrupts(shutdown: &CancellationToken, plan: Option<&PlanLimit>) -> bool {
    shutdown.is_cancelled() || plan.is_some_and(PlanLimit::is_met)
}

/// The report of the plan's limit that a session read (8.3, BUD-9): a
/// `rate_limit_event` whose `status` is `rejected`.
#[derive(Debug, Clone, PartialEq)]
pub struct Rejection {
    /// The stage execution of the session.
    pub activity: ActivityId,
    /// The reset time that it names, in Unix seconds, where it names one.
    pub resets_at: Option<u64>,
    /// Its `rate_limit_info`, as it was read: no probe has observed a
    /// rejection, so it is kept whole (BUD-9, P-22).
    pub info: Value,
}

/// The plan-limit pause of `sf daemon` (8.3), which every session that it
/// supervises shares: whether it holds, and the reports that came since the
/// daemon last took them. While it holds, each session that shares it is
/// interrupted through the stop sequence (AG-12).
#[derive(Debug, Default)]
pub struct PlanLimit {
    inner: Mutex<Held>,
}

#[derive(Debug, Default)]
struct Held {
    /// Cancelled while the pause holds.
    met: CancellationToken,
    /// The reports not yet taken.
    reports: Vec<Rejection>,
}

impl PlanLimit {
    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the pause holds.
    #[must_use]
    pub fn is_met(&self) -> bool {
        self.held().met.is_cancelled()
    }

    /// The token that is cancelled while the pause holds, as it stands now.
    fn token(&self) -> CancellationToken {
        self.held().met.clone()
    }

    /// Takes in `rejection`, and holds the pause from now.
    pub(crate) fn report(&self, rejection: Rejection) {
        let mut held = self.held();
        held.reports.push(rejection);
        held.met.cancel();
    }

    /// Holds the pause from now with no report: a daemon that starts while
    /// the store records one that holds (8.3).
    pub fn hold(&self) {
        self.held().met.cancel();
    }

    /// The reports that came since the last call.
    pub fn take(&self) -> Vec<Rejection> {
        std::mem::take(&mut self.held().reports)
    }

    /// Lifts the pause, where it holds and no report waits to be taken, so
    /// that the sessions that start from now run: whether it lifted it.
    pub fn lift(&self) -> bool {
        let mut held = self.held();
        if !held.met.is_cancelled() || !held.reports.is_empty() {
            return false;
        }
        held.met = CancellationToken::new();
        true
    }
}

/// How a supervised session ended.
#[derive(Debug)]
pub struct Supervised {
    /// The outcome that the engine was handed.
    pub outcome: ActivityOutcome,
    /// The feedback of a session that returned no result (ORCH-10).
    pub feedback: Option<Feedback>,
    /// What the session used, for its `activities` row (ORCH-6): the figures
    /// of its last `result` line (BUD-4), or the sum of its records where it
    /// has none.
    pub usage: Usage,
    /// What the driver gave.
    pub session: SessionOutcome,
}

/// Why a session that returned no result was cut short.
enum Cut {
    Limit(Limit),
    Stall(Deadline),
    /// A loop, with the note that describes it.
    Loop(String),
    /// SIGINT or SIGTERM reached `sf` (19.3), or the plan-limit pause
    /// holds (8.3).
    Interrupted,
    /// The session read the report of the plan's limit, which starts the
    /// plan-limit pause of the daemon (8.3) once the cut is taken: the
    /// session is interrupted as every other is.
    PlanLimit(Rejection),
}

impl Cut {
    /// What the engine is told as soon as it is known, what the session then
    /// comes to, and what the next one is told. A shutdown is told nothing
    /// before the end, and leaves no feedback: the next session is told that
    /// this one was cut off (ORCH-8).
    fn parts(self, activity: ActivityId) -> (Option<Event>, ActivityOutcome, Option<Feedback>) {
        match self {
            Self::Limit(limit) => (
                Some(Event::LimitReached { activity, limit }),
                ActivityOutcome::LimitReached,
                Some(Feedback::Limit(limit)),
            ),
            Self::Stall(deadline) => (
                Some(Event::Stalled { activity }),
                ActivityOutcome::Stalled,
                Some(Feedback::Stall(deadline)),
            ),
            Self::Loop(note) => (
                Some(Event::LoopDetected { activity }),
                ActivityOutcome::Looped,
                Some(Feedback::Loop { note }),
            ),
            Self::Interrupted | Self::PlanLimit(_) => (None, ActivityOutcome::Interrupted, None),
        }
    }
}

/// The part of a limit that is its headroom: one in this many (BUD-1).
const HEADROOM: u32 = 10;

/// What a session is stopped at: each limit less its headroom, which is
/// rounded up.
struct Thresholds {
    turns: u64,
    micro_usd: u64,
    wall_clock: Instant,
}

/// `limit` less its headroom.
fn below(limit: u64) -> u64 {
    limit - limit.div_ceil(HEADROOM.into())
}

/// The threshold of a limit of `usd` dollars, in millionths of a dollar:
/// the limit less its headroom, rounded up (BUD-1).
pub(crate) fn micro_usd_threshold(usd: f64) -> u64 {
    below(micro_usd(usd))
}

/// `usd` dollars in millionths of a dollar, the nearest whole number.
pub(crate) fn micro_usd(usd: f64) -> u64 {
    whole(usd * 1e6)
}

impl Thresholds {
    fn new(limits: &Limits, started: Instant) -> Self {
        Self {
            // A session makes one call before it can be stopped.
            turns: below(limits.turns.into()).max(1),
            micro_usd: micro_usd_threshold(limits.usd),
            wall_clock: after(started, limits.wall_clock - limits.wall_clock / HEADROOM),
        }
    }

    /// The limit whose threshold `meter` has reached, if any.
    fn reached(&self, meter: &Meter<'_>) -> Option<Limit> {
        if meter.turns() >= self.turns {
            Some(Limit::Turns)
        } else if meter.micro_usd() >= self.micro_usd {
            Some(Limit::Spend)
        } else {
            None
        }
    }
}

impl Supervision<'_> {
    /// Supervises `session` to its end and hands `engine` its events, the
    /// last of which is [`Event::ActivityEnded`]. `judge` says what the
    /// structured result of a completed session comes to (10.5). The channel
    /// has no bound, so reading the session never waits for the engine.
    ///
    /// # Errors
    ///
    /// An error of the host, which is no outcome (10.1). The engine then has
    /// every record of the usage, and no end.
    pub async fn run(
        &self,
        mut session: SessionHandle<'_>,
        engine: &UnboundedSender<Event>,
        judge: impl FnOnce(&Value) -> ActivityOutcome,
    ) -> Result<Supervised, Error> {
        let activity = self.activity;
        // An engine that is gone takes no event, and the session ends as it
        // would.
        let send = |event| drop(engine.send(event));
        let announce = |cut: Cut| {
            if let (Cut::PlanLimit(rejection), Some(plan)) = (&cut, self.plan) {
                plan.report(rejection.clone());
            }
            let (event, outcome, feedback) = cut.parts(activity);
            if let Some(event) = event {
                send(event);
            }
            (outcome, feedback)
        };
        let mut meter = Meter::new(self.prices);
        let mut cut = None;
        let paused = self.plan.map(PlanLimit::token).unwrap_or_default();
        if let Some(why) = self.watch(&mut session, &mut meter, &send, &paused).await {
            session.interrupt();
            cut = Some(announce(why));
        }
        // What a line after the `result` shows of the plan says why a session
        // failed (BUD-9).
        let mut shown = None;
        let ended = session
            .wait(|event| {
                meter.read(&event);
                if shown.is_none() {
                    shown = self.shown(&event);
                }
            })
            .await;
        let late = match ended.as_ref().map(|session| &session.outcome) {
            Ok(Outcome::Capped(Cap::Turns)) => Some(Cut::Limit(Limit::Turns)),
            Ok(Outcome::Capped(Cap::Budget)) => Some(Cut::Limit(Limit::Spend)),
            Ok(Outcome::Failed(_)) => shown,
            _ => None,
        };
        // A session that the shutdown or the pause stopped keeps that
        // outcome.
        let interrupted = matches!(&cut, Some((ActivityOutcome::Interrupted, _)));
        if let Some(late) = late.filter(|_| !interrupted) {
            cut = Some(announce(late));
        }
        let usage = meter.finish();
        let batch = meter.batch();
        send(Event::UsageBatch { activity, batch });
        let session = ended?;
        let (outcome, feedback) = match (cut, &session.outcome) {
            (Some(cut), _) => cut,
            (None, Outcome::Completed(output)) => (judge(output), None),
            (None, Outcome::Failed(failure)) => failed(failure.to_string()),
            // Nothing but a cut stops it, and a cap is one.
            (None, Outcome::Stopped(_) | Outcome::Capped(_)) => failed("it was stopped".to_owned()),
        };
        send(Event::ActivityEnded {
            activity,
            outcome: outcome.clone(),
            chain_digest: Some(session.chain_digest.clone()),
        });
        Ok(Supervised {
            outcome,
            feedback,
            usage,
            session,
        })
    }

    /// Reads `session` until it is to be ended, or until it has to be cut
    /// short, and says why.
    async fn watch(
        &self,
        session: &mut SessionHandle<'_>,
        meter: &mut Meter<'_>,
        send: &impl Fn(Event),
        paused: &CancellationToken,
    ) -> Option<Cut> {
        let activity = self.activity;
        let thresholds = Thresholds::new(&self.limits, self.started);
        let Limits {
            idle, tool_call, ..
        } = self.limits;
        let mut deadlines = Deadlines::new(idle, tool_call, Instant::now());
        let mut calls = Calls::default();
        let mut next_batch = Instant::now();
        loop {
            // Between the events too, since a timeout does not end a read
            // that has one ready.
            let now = Instant::now();
            if now >= thresholds.wall_clock {
                return Some(Cut::Limit(Limit::WallClock));
            }
            let (stalls_at, deadline) = deadlines.next();
            if now >= stalls_at {
                return Some(Cut::Stall(deadline));
            }
            let mut wake = thresholds.wall_clock.min(stalls_at);
            if meter.has_batch() {
                if now >= next_batch {
                    let batch = meter.batch();
                    send(Event::UsageBatch { activity, batch });
                    next_batch = after(now, self.batch_interval);
                } else {
                    wake = wake.min(next_batch);
                }
            }
            let read = tokio::select! {
                biased;
                () = self.shutdown.cancelled() => return Some(Cut::Interrupted),
                () = paused.cancelled() => return Some(Cut::Interrupted),
                read = timeout_at(wake, session.next_event()) => read,
            };
            let Ok(event) = read else {
                continue;
            };
            let event = event?;
            deadlines.read(&event, Instant::now());
            meter.read(&event);
            // The session is to be ended already and keeps its outcome, so
            // no deadline is checked any more.
            if matches!(event, AgentEvent::Result(_)) {
                return None;
            }
            if let Some(cut) = self.shown(&event) {
                return Some(cut);
            }
            if let Some(limit) = thresholds.reached(meter) {
                return Some(Cut::Limit(limit));
            }
            if let Some(note) = calls.read(&event) {
                return Some(Cut::Loop(note));
            }
        }
    }
}

impl Supervision<'_> {
    /// What `event` shows of the plan and of its credits that cuts the
    /// session short (BUD-8, BUD-9). Credits in use come first. For
    /// `sf run` the plan's limit is a limit that was reached. For the
    /// daemon it is the report of the pause, made when the cut is taken, and
    /// the session is interrupted as every other is (8.3); credits switched
    /// on, or a line that does not say that they are refused, are then a
    /// limit as well (BUD-8, D-14).
    fn shown(&self, event: &AgentEvent) -> Option<Cut> {
        let AgentEvent::RateLimited { info } = event else {
            return None;
        };
        let shown = rate_limit(info);
        if self.plan.is_none() {
            return shown.reached().map(Cut::Limit);
        }
        match shown.reached() {
            Some(Limit::PlanWindow) => Some(Cut::PlanLimit(Rejection {
                activity: self.activity,
                resets_at: shown.resets_at,
                info: info.clone(),
            })),
            Some(limit) => Some(Cut::Limit(limit)),
            None if !shown.credits_refused() => Some(Cut::Limit(Limit::CreditsOn)),
            None => None,
        }
    }
}

/// What an agent failure comes to, with its summary (8.6, ORCH-10).
fn failed(summary: String) -> (ActivityOutcome, Option<Feedback>) {
    let feedback = Feedback::AgentFailure { summary };
    (ActivityOutcome::Failed, Some(feedback))
}
