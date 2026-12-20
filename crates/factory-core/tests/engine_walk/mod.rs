//! The walk of the engine over generated event sequences that the property
//! tests of the row "Engine" of SPEC 19.4 run: the actions, their strategy,
//! and the driver that makes each action an event against what the engine
//! has asked for so far and checks the invariants after every step.
//!
//! It is shared by `engine_properties.rs` and by the round trip of the
//! `runs` row in `factory-store` (ORCH-2), so that the runs that the row is
//! tried with are those that these properties reach.
//!
//! A sequence is generated as abstract actions, and a driver makes each one
//! a concrete event against what the engine has asked for so far: it
//! completes a write that the engine requested, ends an activity that the
//! engine started, and so on. The driver keeps, beside the engine, its own
//! record of what was pushed and approved, which the merge property is
//! checked against.

use factory_core::engine::{
    ActivityId, ActivityOutcome, Actor, ActorKind, BACKOFF_FIRST_MS, CancelCause, CiConclusion,
    Effect, EffectId, EngineConfig, Event, FactoryCheck, IssueKey, Jitter, MergeStrategy, Mode,
    Observation, RepoId, Rest, ReviewId, ReviewVerdict, RoundCaps, RunId, Sha, Stage, State, Stop,
    Timestamp, Write, WriteOutcome, step,
};
use proptest::prelude::*;
use proptest::sample::Index;
use std::collections::{BTreeMap, BTreeSet};

/// What a generated step of the sequence does.
#[derive(Debug, Clone)]
pub enum Action {
    /// Claim one of three issues, with a new run id.
    Claim(u8),
    /// Complete one of the writes that have no result yet.
    Complete(Index, Written),
    /// End one of the live activities.
    End(Index, Outcome),
    /// Abandon one of the live activities.
    Abandon(Index),
    /// Conclude the checks of a run, green, red or missing (0, 1, 2), on its
    /// head or on another commit.
    Checks(Index, u8, bool),
    /// Submit a review on a run.
    Review(Index, ReviewChoice),
    /// Merge a run's pull request.
    Merged(Index),
    /// Cancel a run.
    Cancel(Index),
    /// Deliver a result event that was delivered before, again.
    Redeliver(Index),
    /// Start `sf run` on a run, with the rows that its read found.
    Resume(Index, Vec<Observation>),
    /// A call of a run met a Transient failure (8.6), with the jitter, the
    /// seconds to the end of a rate limit where it met one, and the count of
    /// the call's earlier failures.
    Transient(Index, u32, Option<u16>, u8),
    /// The time moves on by the seconds, and a deadline of a run may fire.
    Timer(Index, u16),
}

#[derive(Debug, Clone, Copy)]
pub enum Written {
    Succeeded,
    Failed,
    ForeignRef,
    ForeignCommit,
    Hit,
}

#[derive(Debug, Clone, Copy)]
pub enum Outcome {
    /// The success of the activity's stage: a candidate for `capture`.
    Passed,
    GateFailed,
    NeedsHuman,
    Failed,
    /// One of the outcomes that no stage of M0 had.
    Other(u8),
    /// The success of another stage, which this one cannot have.
    Mismatched,
}

/// The outcomes that `Outcome::Other` picks from.
const OTHERS: [ActivityOutcome; 9] = [
    ActivityOutcome::Unchanged,
    ActivityOutcome::Flagged,
    ActivityOutcome::Hit,
    ActivityOutcome::WorkflowChange,
    ActivityOutcome::Stalled,
    ActivityOutcome::Looped,
    ActivityOutcome::LimitReached,
    ActivityOutcome::SetupFailed,
    ActivityOutcome::Interrupted,
];

const OBSERVATIONS: [Observation; 11] = [
    Observation::Merged,
    Observation::IssueClosed,
    Observation::TriageApplied,
    Observation::NeedsHumanApplied,
    Observation::ReadyApplied,
    Observation::HoldApplied,
    Observation::RestartApplied,
    Observation::LabelsChanged,
    Observation::TitleOrBodyChanged,
    Observation::PullRequestClosed,
    Observation::ForeignCommit,
];

#[derive(Debug, Clone)]
pub struct ReviewChoice {
    id: u8,
    verdict: ReviewVerdict,
    kind: ActorKind,
    write_permission: bool,
    on_head: bool,
}

pub fn action() -> impl Strategy<Value = Action> {
    let outcome = prop_oneof![
        24 => Just(Outcome::Passed),
        4 => Just(Outcome::GateFailed),
        1 => Just(Outcome::NeedsHuman),
        1 => Just(Outcome::Failed),
        3 => (0u8..9).prop_map(Outcome::Other),
        1 => Just(Outcome::Mismatched),
    ];
    let written = prop_oneof![
        96 => Just(Written::Succeeded),
        2 => Just(Written::Failed),
        1 => Just(Written::ForeignRef),
        1 => Just(Written::ForeignCommit),
        1 => Just(Written::Hit),
    ];
    // Most reads find nothing; a few find one row or more.
    let observed = prop_oneof![
        6 => Just(Vec::new()),
        1 => prop::collection::vec(prop::sample::select(OBSERVATIONS.to_vec()), 1..4),
    ];
    let verdict = prop_oneof![
        Just(ReviewVerdict::Approved),
        Just(ReviewVerdict::ChangesRequested),
        Just(ReviewVerdict::Commented),
    ];
    let kind = prop_oneof![4 => Just(ActorKind::User), 1 => Just(ActorKind::Bot)];
    let review = (
        any::<u8>(),
        verdict,
        kind,
        prop::bool::weighted(0.8),
        prop::bool::weighted(0.8),
    )
        .prop_map(
            |(id, verdict, kind, write_permission, on_head)| ReviewChoice {
                id: id % 16,
                verdict,
                kind,
                write_permission,
                on_head,
            },
        );
    prop_oneof![
        4 => (0u8..3).prop_map(Action::Claim),
        48 => (any::<Index>(), written).prop_map(|(i, w)| Action::Complete(i, w)),
        48 => (any::<Index>(), outcome).prop_map(|(i, o)| Action::End(i, o)),
        2 => any::<Index>().prop_map(Action::Abandon),
        12 => (
            any::<Index>(),
            prop_oneof![7 => Just(0u8), 2 => Just(1u8), 1 => Just(2u8)],
            prop::bool::weighted(0.9)
        )
            .prop_map(|(i, conclusion, on_head)| Action::Checks(i, conclusion, on_head)),
        16 => (any::<Index>(), review).prop_map(|(i, r)| Action::Review(i, r)),
        1 => any::<Index>().prop_map(Action::Merged),
        1 => any::<Index>().prop_map(Action::Cancel),
        8 => any::<Index>().prop_map(Action::Redeliver),
        12 => (any::<Index>(), observed).prop_map(|(i, o)| Action::Resume(i, o)),
        1 => (
            any::<Index>(),
            0u32..1_000_000,
            prop::option::weighted(0.2, any::<u16>()),
            0u8..4
        )
            .prop_map(|(i, jitter, limit, before)| Action::Transient(i, jitter, limit, before)),
        1 => (any::<Index>(), any::<u16>()).prop_map(|(i, seconds)| Action::Timer(i, seconds)),
    ]
}

/// The driver: the engine's state, what it asked for, and the record that
/// the merge property is checked against.
pub struct Driver {
    pub state: State,
    next_run: u128,
    next_candidate: u32,
    /// Writes that have no result yet.
    writes: Vec<(EffectId, Write)>,
    /// Activities that were started and have not ended.
    activities: Vec<ActivityId>,
    /// The stage of every activity that was started.
    stages: BTreeMap<ActivityId, Stage>,
    /// Result events that were delivered.
    delivered: Vec<Event>,
    /// Per run, the SHA of each push whose result was a success, the last
    /// one last.
    pushes: BTreeMap<RunId, Vec<Sha>>,
    /// Per run, the head SHAs on which a review that counts under PR-2
    /// approved, since the last successful push.
    approved: BTreeMap<RunId, BTreeSet<Sha>>,
    /// Per run, the live activity that the effects say it has.
    live: BTreeMap<RunId, ActivityId>,
    /// The time of the walk, in milliseconds, which only a timer moves.
    now: u64,
    /// The conclusions of checks sent so far. Every third is of a run whose
    /// `review` is skipped (VAL-13), chosen so and not drawn, so that the
    /// sequences drawn are those that the walk drew before the skip existed.
    checks: u64,
}

impl Driver {
    pub fn new(merge_strategy: MergeStrategy, mode: Mode) -> Self {
        Self {
            state: State::new(EngineConfig {
                caps: RoundCaps::default(),
                merge_strategy,
                mode,
            }),
            next_run: 1,
            next_candidate: 0,
            writes: Vec::new(),
            activities: Vec::new(),
            stages: BTreeMap::new(),
            delivered: Vec::new(),
            pushes: BTreeMap::new(),
            approved: BTreeMap::new(),
            live: BTreeMap::new(),
            now: 1_764_000_000_000,
            checks: 0,
        }
    }

    /// One of the active runs.
    fn pick_run(&self, index: &Index) -> Option<RunId> {
        let runs: Vec<RunId> = self
            .state
            .runs
            .values()
            .filter(|run| !run.is_terminal())
            .map(|run| run.id)
            .collect();
        (!runs.is_empty()).then(|| runs[index.index(runs.len())])
    }

    fn candidate(&mut self) -> ActivityOutcome {
        self.next_candidate += 1;
        ActivityOutcome::Captured(Sha(format!("c{}", self.next_candidate)))
    }

    /// The event of an action, or `None` where it has nothing to act on.
    fn event(&mut self, action: &Action) -> Option<Event> {
        Some(match action {
            Action::Claim(issue) => {
                let run = RunId(self.next_run);
                self.next_run += 1;
                Event::Claim {
                    run,
                    issue: IssueKey {
                        repo: RepoId(1),
                        number: u64::from(*issue),
                    },
                    base_sha: Sha("base".to_owned()),
                    at: Timestamp(0),
                    plans: issue % 2 == 0,
                }
            }
            Action::Complete(index, written) => {
                if self.writes.is_empty() {
                    return None;
                }
                let (effect, write) = self.writes.remove(index.index(self.writes.len()));
                let outcome = match written {
                    Written::Succeeded => WriteOutcome::Succeeded,
                    Written::Failed => WriteOutcome::Failed,
                    Written::ForeignRef => WriteOutcome::ForeignRef,
                    Written::ForeignCommit => WriteOutcome::ForeignCommit,
                    Written::Hit => WriteOutcome::Hit,
                };
                if outcome == WriteOutcome::Succeeded
                    && let Write::Push { candidate } = write
                    && self.state.runs[&effect.run].awaiting == Some(effect)
                {
                    self.pushes.entry(effect.run).or_default().push(candidate);
                    self.approved.remove(&effect.run);
                }
                Event::WriteCompleted { effect, outcome }
            }
            Action::End(index, outcome) => {
                if self.activities.is_empty() {
                    return None;
                }
                let activity = self.activities.remove(index.index(self.activities.len()));
                let capture = self.stages[&activity] == Stage::Capture;
                let outcome = match outcome {
                    Outcome::Passed if capture => self.candidate(),
                    Outcome::Mismatched if !capture => self.candidate(),
                    Outcome::Passed | Outcome::Mismatched => ActivityOutcome::Succeeded,
                    Outcome::GateFailed => ActivityOutcome::GateFailed,
                    Outcome::NeedsHuman => ActivityOutcome::NeedsHuman,
                    Outcome::Failed => ActivityOutcome::Failed,
                    Outcome::Other(pick) => OTHERS[usize::from(*pick)].clone(),
                };
                Event::ActivityEnded {
                    activity,
                    outcome,
                    chain_digest: None,
                }
            }
            Action::Abandon(index) => {
                if self.activities.is_empty() {
                    return None;
                }
                let activity = self.activities.remove(index.index(self.activities.len()));
                Event::ActivityAbandoned { activity }
            }
            Action::Checks(index, conclusion, on_head) => {
                let run = self.pick_run(index)?;
                Event::ChecksConcluded {
                    run,
                    head: self.head_or_other(run, *on_head),
                    conclusion: match conclusion {
                        0 => CiConclusion::Green,
                        1 => CiConclusion::Red,
                        _ => CiConclusion::Missing,
                    },
                    review: {
                        self.checks += 1;
                        !self.checks.is_multiple_of(3)
                    },
                }
            }
            Action::Review(index, choice) => {
                let run = self.pick_run(index)?;
                let reviewer = Actor {
                    login: "reviewer".to_owned(),
                    kind: choice.kind,
                    write_permission: choice.write_permission,
                };
                let commit = self.head_or_other(run, choice.on_head);
                if choice.verdict == ReviewVerdict::Approved && reviewer.is_authorised() {
                    self.approved.entry(run).or_default().insert(commit.clone());
                }
                Event::ReviewSubmitted {
                    run,
                    review: ReviewId(u64::from(choice.id)),
                    reviewer,
                    commit,
                    verdict: choice.verdict,
                }
            }
            Action::Merged(index) => Event::PullRequestMerged {
                run: self.pick_run(index)?,
            },
            Action::Cancel(index) => Event::CancelObserved {
                run: self.pick_run(index)?,
                cause: CancelCause::IssueClosed,
            },
            Action::Redeliver(index) => {
                if self.delivered.is_empty() {
                    return None;
                }
                self.delivered[index.index(self.delivered.len())].clone()
            }
            Action::Resume(index, observed) => Event::Resume {
                run: self.pick_run(index)?,
                observed: observed.clone(),
            },
            Action::Transient(index, jitter, limit, before) => Event::TransientFailed {
                run: self.pick_run(index)?,
                at: Timestamp(self.now),
                jitter: Jitter(*jitter),
                not_before: limit.map(|seconds| Timestamp(self.now + u64::from(seconds) * 1_000)),
                failed_before: u32::from(*before),
            },
            Action::Timer(index, seconds) => {
                self.now += u64::from(*seconds) * 1_000;
                Event::TimerFired {
                    run: self.pick_run(index)?,
                    at: Timestamp(self.now),
                }
            }
        })
    }

    /// The last SHA pushed for the run, or one that it never had.
    fn head_or_other(&self, run: RunId, on_head: bool) -> Sha {
        match self.pushes.get(&run).and_then(|pushes| pushes.last()) {
            Some(head) if on_head => head.clone(),
            _ => Sha("never-pushed".to_owned()),
        }
    }

    /// Steps the engine and checks the properties that hold after any step.
    pub fn apply(&mut self, action: &Action) -> Result<(), TestCaseError> {
        let Some(event) = self.event(action) else {
            return Ok(());
        };
        let before = self.state.clone();
        let (state, effects) = step(before.clone(), event.clone());

        // ORCH-1: the same state and event give the same answer.
        prop_assert_eq!(
            step(before.clone(), event.clone()),
            (state.clone(), effects.clone())
        );

        // 8.6: a Transient failure and the time change the backoff of the
        // run alone, and ask for nothing: no round and no failure is
        // counted, and the run keeps its stage.
        if let Event::TransientFailed { run, at, .. } | Event::TimerFired { run, at } = &event {
            prop_assert!(effects.is_empty());
            let mut unchanged = state.clone();
            if let (Some(after), Some(earlier)) =
                (unchanged.runs.get_mut(run), before.runs.get(run))
            {
                after.backoff = earlier.backoff;
            }
            prop_assert_eq!(&unchanged, &before);
            let backoff = state.runs[run].backoff;
            if let Event::TransientFailed { .. } = event {
                // Armed from the time of the failure, half the first wait
                // at least, and the count one higher.
                let until = backoff.and_then(|backoff| backoff.until);
                prop_assert!(until >= Some(Timestamp(at.0 + BACKOFF_FIRST_MS / 2)));
                prop_assert!(backoff.is_some_and(|backoff| backoff.failures >= 1));
            } else if let Some(backoff) = backoff {
                prop_assert!(backoff.until.is_none_or(|until| until > *at));
            }
        }
        // A result event that was delivered before leaves the state as it is
        // and asks for nothing.
        if matches!(action, Action::Redeliver(_)) {
            prop_assert_eq!(&state, &before);
            prop_assert!(effects.is_empty());
        }
        if matches!(
            event,
            Event::WriteCompleted { .. }
                | Event::ActivityEnded { .. }
                | Event::ActivityAbandoned { .. }
        ) {
            self.delivered.push(event.clone());
            // Delivered twice in a row, it is the same.
            let again = step(state.clone(), event.clone());
            prop_assert_eq!(&again.0, &state);
            prop_assert!(again.1.is_empty());
        }
        if let Event::ActivityEnded { activity, .. } | Event::ActivityAbandoned { activity } = event
            && self.live.get(&activity.run) == Some(&activity)
        {
            if state.runs[&activity.run].activity == Some(activity) {
                // An outcome that the stage cannot have was ignored, and the
                // activity is live still: it may end again.
                self.activities.push(activity);
            } else {
                self.live.remove(&activity.run);
            }
        }

        for effect in &effects {
            match effect {
                Effect::Write { id, write } => {
                    if let Write::Merge { head } = write {
                        self.check_merge(id.run, head)?;
                    }
                    self.writes.push((*id, write.clone()));
                }
                Effect::StartActivity { id, stage } => {
                    self.stages.insert(*id, *stage);
                    // INV-6: at most one stage execution per run at a time.
                    prop_assert!(
                        !self.live.contains_key(&id.run),
                        "a second activity started for {:?}",
                        id.run
                    );
                    self.live.insert(id.run, *id);
                    self.activities.push(*id);
                }
                Effect::InterruptActivity { id } => {
                    prop_assert_eq!(self.live.remove(&id.run), Some(*id));
                }
            }
        }
        if self.state.config.mode == Mode::Foreground {
            Self::check_foreground(&before, &state, &event, &effects)?;
        }
        self.state = state;
        self.check_state()
    }

    /// The properties of one foreground run (8.8) over one step.
    fn check_foreground(
        before: &State,
        after: &State,
        event: &Event,
        effects: &[Effect],
    ) -> Result<(), TestCaseError> {
        for effect in effects {
            match effect {
                Effect::StartActivity { id, stage } => {
                    let run = &before.runs[&id.run];
                    // A run that a hit stopped starts no stage (SEC-13).
                    prop_assert!(!run.hit, "a stage started after a hit");
                    // A run at `ci` asks for nothing more (ORCH-12).
                    prop_assert!(run.stage != Stage::Ci, "a stage started at ci");
                    prop_assert!(
                        matches!(
                            stage,
                            Stage::Plan
                                | Stage::Implement
                                | Stage::Capture
                                | Stage::Integrity
                                | Stage::Verify
                                | Stage::Review
                        ),
                        "{:?} is no stage of the foreground",
                        stage
                    );
                    // The engine starts no round and restarts no stage: a
                    // stage starts at the operator's command, or as the next
                    // of the stage that passed (ORCH-10), once the status
                    // comment shows the stage that was entered (GH-4).
                    match event {
                        Event::Resume { .. } => {}
                        Event::WriteCompleted { .. } => {
                            prop_assert_eq!(
                                run.awaited.as_ref(),
                                Some(&Write::UpdateStatusComment)
                            );
                            prop_assert_eq!(run.rest, None);
                            prop_assert_eq!(*stage, run.stage);
                        }
                        _ => prop_assert!(
                            *stage != Stage::Implement && *stage != run.stage,
                            "{:?} started by itself on {:?}",
                            stage,
                            event
                        ),
                    }
                }
                Effect::Write { write, .. } => prop_assert!(
                    !matches!(write, Write::PostEscalation(_) | Write::Merge { .. }),
                    "{:?} is no write of M1",
                    write
                ),
                Effect::InterruptActivity { .. } => {}
            }
        }
        for (id, run) in &after.runs {
            prop_assert_eq!(run.escalation, None, "an escalation through M1");
            prop_assert_eq!(run.restarts, 0);
            prop_assert_eq!(run.abandoned, 0, "Poison through M1");
            // A run at rest has nothing live but the write of the status
            // comment that shows its rest, and for a return after a publish
            // the label of 7.2 before it, and for a return from `review` the
            // check that the verdict completes before that (5.5); a run that
            // returned is at `implement` without a candidate, with its
            // feedback named.
            if run.rest.is_some() {
                prop_assert_eq!(run.activity, None);
                if run.awaiting.is_some() {
                    let label = run.rest == Some(Rest::Returned)
                        && matches!(
                            run.awaited,
                            Some(
                                Write::LeaveReview
                                    | Write::ReportCheck {
                                        check: FactoryCheck::Review,
                                        ..
                                    }
                            )
                        );
                    prop_assert!(
                        label || run.awaited.as_ref() == Some(&Write::UpdateStatusComment),
                        "{:?} awaited at rest",
                        run.awaited
                    );
                }
            }
            if run.rest == Some(Rest::Returned) {
                prop_assert_eq!(run.stage, Stage::Implement);
                prop_assert_eq!(run.candidate.as_ref(), None);
                prop_assert!(run.feedback.is_some());
            }
            // A run that finishes, whose final status comment awaits its
            // result, is as good as done (ORCH-7).
            if run.hit && !run.is_terminal() && !run.cancelling && run.stage != Stage::Done {
                prop_assert_eq!(run.rest, Some(Rest::Stopped(Stop::Hit)));
            }
            // A return moves the counter of its gate once, and no other.
            let earlier = before
                .runs
                .get(id)
                .map(|run| run.rounds)
                .unwrap_or_default();
            prop_assert!(run.rounds.verify <= earlier.verify + 1);
            prop_assert!(run.rounds.ci <= earlier.ci + 1);
            prop_assert!(run.rounds.human <= earlier.human + 1);
            prop_assert!(run.rounds.review <= earlier.review + 1);
            prop_assert!(
                run.rounds.verify + run.rounds.ci + run.rounds.human + run.rounds.review
                    <= earlier.verify + earlier.ci + earlier.human + earlier.review + 1,
                "two counters moved"
            );
        }
        Ok(())
    }

    /// No merge effect without a valid approval (PR-2, PR-4): the head is the
    /// SHA the factory last pushed, and an authorised User approved it after
    /// that push.
    fn check_merge(&self, run: RunId, head: &Sha) -> Result<(), TestCaseError> {
        prop_assert_eq!(
            self.state.config.merge_strategy,
            MergeStrategy::FactorySerial
        );
        let last = self.pushes.get(&run).and_then(|pushes| pushes.last());
        prop_assert_eq!(last, Some(head), "merge of a head not last pushed");
        prop_assert!(
            self.approved
                .get(&run)
                .is_some_and(|approved| approved.contains(head)),
            "merge of {:?} without a valid approval",
            head
        );
        Ok(())
    }

    fn check_state(&self) -> Result<(), TestCaseError> {
        let caps = self.state.config.caps;
        let daemon = self.state.config.mode == Mode::Daemon;
        let mut active = BTreeSet::new();
        for run in self.state.runs.values() {
            // INV-6: at most one non-terminal run per issue.
            if !run.is_terminal() {
                prop_assert!(
                    active.insert(run.issue),
                    "two active runs of {:?}",
                    run.issue
                );
            }
            // The round caps of 7.3, which through M1 are not enforced.
            if daemon {
                prop_assert!(run.rounds.verify <= caps.verify);
                prop_assert!(run.rounds.ci <= caps.ci);
                prop_assert!(run.rounds.review <= caps.review);
                prop_assert!(run.rounds.human <= caps.human);
                prop_assert!(run.rounds.plan <= caps.plan);
                prop_assert!(run.rounds.merge_conflict <= caps.merge_conflict);
            }
            // The live activity is the one the effects say.
            prop_assert_eq!(run.activity, self.live.get(&run.id).copied());
            // An approval is on the head (PR-2).
            if let Some(approval) = &run.approval {
                prop_assert_eq!(Some(&approval.commit), run.head.as_ref());
            }
            prop_assert!(run.stage != Stage::Merge || run.approval.is_some());
        }
        Ok(())
    }
}

pub fn strategy() -> impl Strategy<Value = MergeStrategy> {
    prop_oneof![
        Just(MergeStrategy::Human),
        Just(MergeStrategy::FactorySerial)
    ]
}

pub fn mode() -> impl Strategy<Value = Mode> {
    prop_oneof![Just(Mode::Foreground), Just(Mode::Daemon)]
}
