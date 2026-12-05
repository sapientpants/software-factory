//! The engine of SPEC 8.1 in `Mode::Foreground`, the one that `sf run`
//! drives through M1 (8.8), by example: the pipeline from the claim to `ci`
//! (ORCH-12), each return to `implement` of ORCH-10, each stop of ORCH-11,
//! the rows of 7.7 as ORCH-9 answers them, and a hit of SEC-13.

use factory_core::engine::{
    ActivityId, ActivityOutcome, CancelCause, CiConclusion, Effect, EffectId, EngineConfig, Event,
    Feedback, IssueKey, MergeStrategy, Mode, Observation, PublicState, RepoId, Rest, Return,
    RoundCaps, Run, RunId, RunStatus, Sha, Stage, State, Stop, Timestamp, Write, WriteOutcome,
    step,
};

const RUN: RunId = RunId(7);
const ISSUE: IssueKey = IssueKey {
    repo: RepoId(1),
    number: 42,
};

fn sha(name: &str) -> Sha {
    Sha(name.to_owned())
}

struct Harness {
    state: State,
    last: Vec<Effect>,
}

impl Harness {
    fn new() -> Self {
        Self {
            state: State::new(EngineConfig {
                caps: RoundCaps::default(),
                merge_strategy: MergeStrategy::Human,
                mode: Mode::Foreground,
            }),
            last: Vec::new(),
        }
    }

    fn send(&mut self, event: Event) -> &[Effect] {
        let (state, effects) = step(self.state.clone(), event);
        self.state = state;
        self.last = effects;
        &self.last
    }

    fn ignored(&mut self, event: Event) {
        let before = self.state.clone();
        assert!(self.send(event).is_empty());
        assert_eq!(self.state, before);
    }

    fn run(&self) -> &Run {
        &self.state.runs[&RUN]
    }

    fn claim(&mut self) -> &[Effect] {
        self.send(Event::Claim {
            run: RUN,
            issue: ISSUE,
            base_sha: sha("base"),
            at: Timestamp(1_000),
        })
    }

    /// Completes the awaited write with this outcome.
    fn complete(&mut self, outcome: WriteOutcome) -> &[Effect] {
        let Some(effect) = self.run().awaiting else {
            panic!("no awaited write");
        };
        self.send(Event::WriteCompleted { effect, outcome })
    }

    /// Completes every awaited write with success, and returns every write
    /// that was asked for on the way, the first included.
    fn complete_writes(&mut self) -> Vec<Write> {
        let mut asked = writes(&self.last);
        // A stage has a few writes: a run that asks for more never ends.
        for _ in 0..10 {
            if self.run().awaiting.is_none() {
                return asked;
            }
            let effects = self.complete(WriteOutcome::Succeeded).to_vec();
            asked.extend(writes(&effects));
        }
        panic!("the writes of the stage do not end");
    }

    fn resume(&mut self, observed: &[Observation]) -> &[Effect] {
        self.send(Event::Resume {
            run: RUN,
            observed: observed.to_vec(),
        })
    }

    fn activity(&self) -> ActivityId {
        let Some(activity) = self.run().activity else {
            panic!("no live activity");
        };
        activity
    }

    fn end(&mut self, outcome: ActivityOutcome) -> &[Effect] {
        let activity = self.activity();
        self.send(Event::ActivityEnded {
            activity,
            outcome,
            chain_digest: None,
        })
    }

    /// A harness whose run is claimed and whose session is live.
    fn implementing() -> Self {
        let mut h = Self::new();
        h.claim();
        h.complete_writes();
        h.resume(&[]);
        assert_eq!(h.run().stage, Stage::Implement);
        h
    }

    /// From a live session to the stage given, every stage before passing.
    fn reach(&mut self, stage: Stage) {
        let path = [
            (Stage::Implement, ActivityOutcome::Succeeded),
            (Stage::Capture, ActivityOutcome::Captured(sha("c1"))),
            (Stage::Integrity, ActivityOutcome::Succeeded),
            (Stage::Verify, ActivityOutcome::Succeeded),
        ];
        for (at, outcome) in path {
            if at == stage {
                return;
            }
            assert_eq!(self.run().stage, at);
            self.end(outcome);
        }
        assert_eq!(self.run().stage, stage);
    }

    /// A harness whose run has published and rests at `ci`.
    fn published() -> Self {
        let mut h = Self::implementing();
        h.reach(Stage::Publish);
        h.complete_writes();
        assert_eq!(h.run().stage, Stage::Ci);
        h
    }

    fn assert_stopped(&self, stop: Stop, stage: Stage) {
        assert_eq!(self.run().rest, Some(Rest::Stopped(stop)));
        assert_eq!(self.run().stage, stage);
        assert_eq!(self.run().status, RunStatus::Active);
        assert_eq!(self.run().activity, None);
        assert_eq!(self.run().awaiting, None);
        assert_eq!(self.run().escalation, None);
        assert!(started(&self.last).is_empty());
    }
}

fn writes(effects: &[Effect]) -> Vec<Write> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Write { write, .. } => Some(write.clone()),
            _ => None,
        })
        .collect()
}

fn started(effects: &[Effect]) -> Vec<Stage> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::StartActivity { stage, .. } => Some(*stage),
            _ => None,
        })
        .collect()
}

#[test]
fn the_claim_asks_for_the_ref_and_then_the_label_and_no_status_comment() {
    let mut h = Harness::new();
    assert_eq!(
        h.claim(),
        [Effect::Write {
            id: EffectId { run: RUN, seq: 0 },
            write: Write::CreateBranch {
                base_sha: sha("base")
            }
        }]
    );
    assert_eq!(
        h.complete(WriteOutcome::Succeeded),
        [Effect::Write {
            id: EffectId { run: RUN, seq: 1 },
            write: Write::SetState(PublicState::InProgress)
        }]
    );
    // The claim is complete: the run rests at `implement`, with no session.
    assert!(h.complete(WriteOutcome::Succeeded).is_empty());
    assert_eq!(h.run().stage, Stage::Implement);
    assert_eq!(h.run().rest, Some(Rest::Claimed));
    assert_eq!(h.run().activity, None);
    // The next step of `sf run` starts the session.
    assert_eq!(started(h.resume(&[])), [Stage::Implement]);
    assert_eq!(h.run().rest, None);
}

#[test]
fn a_claim_that_meets_a_ref_it_did_not_make_is_cancelled_with_no_label() {
    let mut h = Harness::new();
    h.claim();
    assert!(h.complete(WriteOutcome::ForeignRef).is_empty());
    assert_eq!(h.run().status, RunStatus::Cancelled);
    assert_eq!(h.run().rest, Some(Rest::Stopped(Stop::ForeignRef)));
    assert!(h.run().queued.is_empty());
    // A ref that this run did not make blocks no new claim of the issue.
    assert!(h.state.active_run(ISSUE).is_none());
}

#[test]
fn a_claim_cut_off_in_its_writes_is_completed_at_the_next_start() {
    let mut h = Harness::new();
    h.claim();
    h.complete(WriteOutcome::Succeeded);
    assert_eq!(h.run().awaiting.map(|id| id.seq), Some(1));
    // `sf run` was killed: the result of the label never came. The next one
    // starts the recorded stage over, and the replay rule of each key finds
    // what is there already (ORCH-7). It reads no row before the claim is
    // complete: `state:triage` may still stand beside `state:in-progress`
    // (ORCH-8).
    let mut restarted = Harness {
        state: h.state.clone(),
        last: Vec::new(),
    };
    assert_eq!(
        writes(restarted.resume(&[Observation::TriageApplied, Observation::ReadyApplied])),
        [Write::CreateBranch {
            base_sha: sha("base")
        }]
    );
    assert_eq!(
        restarted.complete_writes(),
        [
            Write::CreateBranch {
                base_sha: sha("base")
            },
            Write::SetState(PublicState::InProgress)
        ]
    );
    assert_eq!(restarted.run().rest, Some(Rest::Claimed));
    assert_eq!(restarted.run().status, RunStatus::Active);
    // The start after the claim carries the read.
    restarted.resume(&[Observation::HoldApplied]);
    restarted.assert_stopped(Stop::Hold, Stage::Implement);
}

#[test]
fn the_pipeline_runs_through_integrity_to_publish_and_rests_at_ci() {
    let mut h = Harness::implementing();
    assert_eq!(started(h.end(ActivityOutcome::Succeeded)), [Stage::Capture]);
    assert_eq!(
        started(h.end(ActivityOutcome::Captured(sha("c1")))),
        [Stage::Integrity]
    );
    assert_eq!(h.run().candidate, Some(sha("c1")));
    assert_eq!(started(h.end(ActivityOutcome::Succeeded)), [Stage::Verify]);
    h.end(ActivityOutcome::Succeeded);
    assert_eq!(h.run().stage, Stage::Publish);
    assert_eq!(
        h.complete_writes(),
        [
            Write::Push {
                candidate: sha("c1")
            },
            Write::UpsertPullRequest
        ]
    );
    assert_eq!(h.run().stage, Stage::Ci);
    assert_eq!(h.run().rest, Some(Rest::Published));
    assert_eq!(h.run().head, Some(sha("c1")));
    assert!(h.run().pull_request);
    assert!(
        h.last.is_empty(),
        "publish asks for nothing after its writes"
    );
}

#[test]
fn a_flag_of_integrity_goes_on_to_verify() {
    let mut h = Harness::implementing();
    h.reach(Stage::Integrity);
    assert_eq!(started(h.end(ActivityOutcome::Flagged)), [Stage::Verify]);
}

#[test]
fn a_run_at_ci_asks_for_nothing_more() {
    let mut h = Harness::published();
    // Run again on the issue, `sf run` reads GitHub and reports (ORCH-12).
    assert!(h.resume(&[]).is_empty());
    assert_eq!(h.run().rest, Some(Rest::Published));
    assert_eq!(h.run().stage, Stage::Ci);
    // The waits of M1b are not built.
    h.ignored(Event::ChecksConcluded {
        run: RUN,
        head: sha("c1"),
        conclusion: CiConclusion::Red,
    });
}

/// Each outcome of the table of ORCH-10 that M1a has, from the stage it
/// arises in.
#[test]
fn each_return_of_orch_10_rests_at_implement_with_its_feedback_and_counter() {
    let cases = [
        (
            Stage::Capture,
            ActivityOutcome::GateFailed,
            Return::CaptureRejected,
            1,
        ),
        (
            Stage::Capture,
            ActivityOutcome::Unchanged,
            Return::Unchanged,
            0,
        ),
        (
            Stage::Integrity,
            ActivityOutcome::GateFailed,
            Return::IntegrityFailed,
            1,
        ),
        (
            Stage::Verify,
            ActivityOutcome::GateFailed,
            Return::VerifyFailed,
            1,
        ),
        (
            Stage::Implement,
            ActivityOutcome::Failed,
            Return::AgentFailed,
            0,
        ),
        (
            Stage::Implement,
            ActivityOutcome::Stalled,
            Return::Stalled,
            0,
        ),
        (Stage::Implement, ActivityOutcome::Looped, Return::Looped, 0),
        (
            Stage::Implement,
            ActivityOutcome::LimitReached,
            Return::LimitReached,
            0,
        ),
    ];
    for (stage, outcome, cause, verify) in cases {
        let mut h = Harness::implementing();
        h.reach(stage);
        let activity = h.activity();
        let effects = h.end(outcome).to_vec();
        assert!(effects.is_empty(), "{cause:?}: no round is started");
        let run = h.run();
        assert_eq!(run.stage, Stage::Implement, "{cause:?}");
        assert_eq!(run.rest, Some(Rest::Returned), "{cause:?}");
        assert_eq!(run.feedback, Some(Feedback { activity, cause }));
        assert_eq!(run.candidate, None, "{cause:?}");
        assert_eq!(run.rounds.verify, verify, "{cause:?}");
        assert_eq!(run.activity, None);
        assert_eq!(run.escalation, None);
        // The next `sf run` starts a fresh session, and the feedback stays
        // named for its handoff block.
        assert_eq!(started(h.resume(&[])), [Stage::Implement], "{cause:?}");
        assert_eq!(h.run().feedback, Some(Feedback { activity, cause }));
        assert_eq!(h.run().rest, None);
    }
}

#[test]
fn no_cap_is_enforced_and_each_round_moves_the_counter_once() {
    let mut h = Harness::implementing();
    for round in 1..=5 {
        h.reach(Stage::Verify);
        h.end(ActivityOutcome::GateFailed);
        assert_eq!(h.run().rounds.verify, round);
        assert_eq!(h.run().escalation, None);
        h.resume(&[]);
    }
    assert!(h.run().rounds.verify > RoundCaps::default().verify);
}

/// Each outcome of a stage that ORCH-11 answers with a stop.
#[test]
fn each_stop_of_orch_11_leaves_the_stage_and_starts_none() {
    let cases = [
        (
            Stage::Implement,
            ActivityOutcome::NeedsHuman,
            Stop::NeedsHuman,
        ),
        (
            Stage::Implement,
            ActivityOutcome::SetupFailed,
            Stop::SetupFailed,
        ),
        (Stage::Capture, ActivityOutcome::Failed, Stop::CouldNotRun),
        (Stage::Integrity, ActivityOutcome::Failed, Stop::CouldNotRun),
        (
            Stage::Integrity,
            ActivityOutcome::WorkflowChange,
            Stop::WorkflowChange,
        ),
        (
            Stage::Verify,
            ActivityOutcome::SetupFailed,
            Stop::SetupFailed,
        ),
        (Stage::Verify, ActivityOutcome::Failed, Stop::CouldNotRun),
    ];
    for (stage, outcome, stop) in cases {
        let mut h = Harness::implementing();
        h.reach(stage);
        h.end(outcome);
        h.assert_stopped(stop, stage);
        // Run again, the stage starts over (ORCH-8).
        assert_eq!(started(h.resume(&[])), [stage], "{stop:?}");
    }
}

#[test]
fn an_abandoned_stage_execution_stops_and_starts_over_at_the_next_start() {
    for stage in [
        Stage::Implement,
        Stage::Capture,
        Stage::Integrity,
        Stage::Verify,
    ] {
        let mut h = Harness::implementing();
        h.reach(stage);
        let activity = h.activity();
        h.send(Event::ActivityAbandoned { activity });
        h.assert_stopped(Stop::Abandoned, stage);
        let effects = h.resume(&[]).to_vec();
        assert_eq!(started(&effects), [stage]);
        assert_ne!(h.activity(), activity, "a new stage execution");
        assert_eq!(h.run().abandoned, 0, "no Poison through M1");
    }
}

#[test]
fn an_interrupted_stage_execution_stops_and_starts_over_with_nothing_counted() {
    for stage in [
        Stage::Implement,
        Stage::Capture,
        Stage::Integrity,
        Stage::Verify,
    ] {
        let mut h = Harness::implementing();
        h.reach(stage);
        let before = h.run().clone();
        let activity = h.activity();
        h.end(ActivityOutcome::Interrupted);
        h.assert_stopped(Stop::Interrupted, stage);
        // No round, no restart and no feedback: the shutdown is no failure
        // (19.3, ORCH-8).
        assert_eq!(h.run().rounds, before.rounds, "{stage:?}");
        assert_eq!(h.run().restarts, before.restarts, "{stage:?}");
        assert_eq!(h.run().feedback, before.feedback, "{stage:?}");
        assert_eq!(h.run().candidate, before.candidate, "{stage:?}");
        let effects = h.resume(&[]).to_vec();
        assert_eq!(started(&effects), [stage]);
        assert_ne!(h.activity(), activity, "a new stage execution");
    }
}

#[test]
fn a_failed_write_stops_the_stage_and_the_next_start_asks_again() {
    let mut h = Harness::implementing();
    h.reach(Stage::Publish);
    assert!(h.complete(WriteOutcome::Failed).is_empty());
    h.assert_stopped(Stop::WriteFailed, Stage::Publish);
    assert!(h.run().queued.is_empty());
    assert_eq!(
        writes(h.resume(&[])),
        [Write::Push {
            candidate: sha("c1")
        }]
    );
}

#[test]
fn a_hit_stops_the_run_and_no_later_start_starts_a_stage() {
    let mut h = Harness::implementing();
    h.reach(Stage::Integrity);
    let effects = h.end(ActivityOutcome::Hit).to_vec();
    assert!(effects.is_empty(), "no feedback, no session, no push");
    h.assert_stopped(Stop::Hit, Stage::Integrity);
    assert!(h.run().hit);
    assert_eq!(h.run().feedback, None);
    for observed in [
        vec![],
        vec![Observation::HoldApplied],
        vec![Observation::ForeignCommit],
    ] {
        assert!(h.resume(&observed).is_empty());
        h.assert_stopped(Stop::Hit, Stage::Integrity);
    }
    // A cancel still ends it.
    assert_eq!(
        writes(h.resume(&[Observation::IssueClosed])),
        [Write::RemoveState]
    );
    h.complete_writes();
    assert_eq!(h.run().status, RunStatus::Cancelled);
}

/// The rows of 7.7 that stop the run, and the stop each gives (ORCH-9).
#[test]
fn each_row_that_stops_leaves_the_stage_and_starts_none() {
    let cases = [
        (Observation::NeedsHumanApplied, Stop::NeedsHumanApplied),
        (Observation::HoldApplied, Stop::Hold),
        (Observation::RestartApplied, Stop::Restart),
        (Observation::LabelsChanged, Stop::SpecChanged),
        (Observation::TitleOrBodyChanged, Stop::SpecChanged),
        (Observation::ForeignCommit, Stop::ForeignCommit),
    ];
    for (observation, stop) in cases {
        let mut h = Harness::implementing();
        h.end(ActivityOutcome::Failed);
        assert!(h.resume(&[observation]).is_empty(), "{observation:?}");
        h.assert_stopped(stop, Stage::Implement);
        // The cause removed, the next start goes on.
        assert_eq!(started(h.resume(&[])), [Stage::Implement]);
    }
    let mut h = Harness::published();
    h.resume(&[Observation::PullRequestClosed]);
    h.assert_stopped(Stop::PullRequestClosed, Stage::Ci);
}

#[test]
fn the_rows_are_read_in_the_order_of_7_7_and_end_at_the_first_that_stops() {
    let mut h = Harness::published();
    // Written in another order: the merge, the first row, wins.
    h.resume(&[
        Observation::ForeignCommit,
        Observation::HoldApplied,
        Observation::Merged,
    ]);
    assert_eq!(h.run().status, RunStatus::Done);
    assert_eq!(h.run().stage, Stage::Done);
    assert!(h.last.is_empty(), "the final status comment is M1b's");

    // `state:ready` before a stop is removed; nothing after the stop is read.
    let mut h = Harness::implementing();
    h.end(ActivityOutcome::Failed);
    h.resume(&[
        Observation::RestartApplied,
        Observation::ReadyApplied,
        Observation::NeedsHumanApplied,
    ]);
    assert_eq!(writes(&h.last), [] as [Write; 0]);
    h.assert_stopped(Stop::NeedsHumanApplied, Stage::Implement);
    h.resume(&[Observation::ReadyApplied, Observation::HoldApplied]);
    assert_eq!(writes(&h.last), [Write::RemoveReady]);
    h.assert_stopped(Stop::Hold, Stage::Implement);
}

#[test]
fn state_ready_on_an_active_run_is_removed_and_ignored() {
    let mut h = Harness::implementing();
    h.end(ActivityOutcome::Failed);
    let effects = h.resume(&[Observation::ReadyApplied]).to_vec();
    assert_eq!(writes(&effects), [Write::RemoveReady]);
    assert_eq!(started(&effects), [Stage::Implement]);
}

#[test]
fn rows_that_need_a_pull_request_are_passed_over_without_one() {
    let mut h = Harness::implementing();
    h.end(ActivityOutcome::Failed);
    let effects = h
        .resume(&[Observation::Merged, Observation::PullRequestClosed])
        .to_vec();
    assert_eq!(started(&effects), [Stage::Implement]);
    assert_eq!(h.run().status, RunStatus::Active);
}

#[test]
fn a_cancel_closes_the_pull_request_and_takes_the_label_before_it_ends() {
    for observation in [Observation::IssueClosed, Observation::TriageApplied] {
        let mut h = Harness::published();
        assert_eq!(writes(h.resume(&[observation])), [Write::ClosePullRequest]);
        assert_eq!(h.run().status, RunStatus::Active, "awaiting its writes");
        assert!(h.run().cancelling);
        assert_eq!(
            h.complete_writes(),
            [Write::ClosePullRequest, Write::RemoveState]
        );
        assert_eq!(h.run().status, RunStatus::Cancelled);
        assert!(!h.run().cancelling);
    }
}

#[test]
fn a_cancel_cut_off_in_its_writes_is_made_again_at_the_next_start() {
    let mut h = Harness::published();
    h.resume(&[Observation::IssueClosed]);
    assert!(h.run().awaiting.is_some());
    // `sf run` was killed before the result came, and the issue was reopened
    // in the meantime: the cancel still goes on.
    assert_eq!(writes(h.resume(&[])), [Write::ClosePullRequest]);
    h.complete_writes();
    assert_eq!(h.run().status, RunStatus::Cancelled);
}

#[test]
fn a_cancel_before_a_pull_request_takes_the_label_alone() {
    let mut h = Harness::implementing();
    let activity = h.activity();
    let effects = h
        .send(Event::CancelObserved {
            run: RUN,
            cause: CancelCause::TriageApplied,
        })
        .to_vec();
    assert_eq!(
        effects,
        [
            Effect::InterruptActivity { id: activity },
            Effect::Write {
                id: EffectId {
                    run: RUN,
                    seq: activity.seq + 1
                },
                write: Write::RemoveState
            }
        ]
    );
    h.complete_writes();
    assert_eq!(h.run().status, RunStatus::Cancelled);
}

#[test]
fn a_resume_is_ignored_while_an_activity_is_live_or_after_the_end() {
    let mut h = Harness::implementing();
    h.ignored(Event::Resume {
        run: RUN,
        observed: vec![],
    });
    let mut h = Harness::published();
    h.resume(&[Observation::Merged]);
    h.ignored(Event::Resume {
        run: RUN,
        observed: vec![Observation::IssueClosed],
    });
}

#[test]
fn a_result_applied_once_is_ignored_after() {
    let mut h = Harness::implementing();
    let activity = h.activity();
    h.end(ActivityOutcome::Succeeded);
    h.ignored(Event::ActivityEnded {
        activity,
        outcome: ActivityOutcome::Failed,
        chain_digest: None,
    });
    h.ignored(Event::WriteCompleted {
        effect: EffectId { run: RUN, seq: 0 },
        outcome: WriteOutcome::Failed,
    });
}

#[test]
fn a_hit_in_a_text_for_github_stops_the_run_as_a_hit_in_a_candidate() {
    let mut h = Harness::implementing();
    h.reach(Stage::Publish);
    h.complete(WriteOutcome::Succeeded);
    assert!(h.complete(WriteOutcome::Hit).is_empty());
    h.assert_stopped(Stop::Hit, Stage::Publish);
    assert!(h.run().hit);
    assert!(h.resume(&[]).is_empty());
    h.assert_stopped(Stop::Hit, Stage::Publish);
}

#[test]
fn a_foreign_commit_at_the_push_stops_the_run_for_it() {
    let mut h = Harness::implementing();
    h.reach(Stage::Publish);
    h.complete(WriteOutcome::ForeignCommit);
    h.assert_stopped(Stop::ForeignCommit, Stage::Publish);
    // Of another write it is a failed write: of the pull request,
    let mut h = Harness::implementing();
    h.reach(Stage::Publish);
    h.complete(WriteOutcome::Succeeded);
    h.complete(WriteOutcome::ForeignCommit);
    h.assert_stopped(Stop::WriteFailed, Stage::Publish);
    // and of the claim's.
    let mut h = Harness::new();
    h.claim();
    h.complete(WriteOutcome::ForeignCommit);
    h.assert_stopped(Stop::WriteFailed, Stage::Claim);
}

#[test]
fn a_foreign_ref_of_a_write_other_than_the_claims_is_a_failed_write() {
    let mut h = Harness::implementing();
    h.reach(Stage::Publish);
    h.complete(WriteOutcome::ForeignRef);
    h.assert_stopped(Stop::WriteFailed, Stage::Publish);
    let mut h = Harness::new();
    h.claim();
    h.complete(WriteOutcome::Succeeded);
    h.complete(WriteOutcome::ForeignRef);
    h.assert_stopped(Stop::WriteFailed, Stage::Claim);
}

#[test]
fn a_flag_is_recorded_until_the_next_candidate() {
    let mut h = Harness::implementing();
    h.reach(Stage::Integrity);
    h.end(ActivityOutcome::Flagged);
    assert!(h.run().flagged);
    h.end(ActivityOutcome::GateFailed);
    h.resume(&[]);
    h.reach(Stage::Integrity);
    assert!(!h.run().flagged);
}

#[test]
fn each_cause_of_a_cancel_has_its_name_in_the_journal() {
    assert_eq!(CancelCause::IssueClosed.name(), "issue_closed");
    assert_eq!(CancelCause::TriageApplied.name(), "triage_applied");
}
