//! The engine of SPEC 8.1 in `Mode::Foreground`, the one that `sf run`
//! drives through M1 (8.8), by example: the pipeline from the claim to `ci`
//! (ORCH-12), each return to `implement` of ORCH-10, each stop of ORCH-11,
//! the rows of 7.7 as ORCH-9 answers them, a hit of SEC-13, and the writes
//! of the status comment (5.4, GH-4).

use factory_core::engine::{
    ActivityId, ActivityOutcome, Actor, ActorKind, CancelCause, CiConclusion, Effect, EffectId,
    EngineConfig, Event, FactoryCheck, Feedback, IssueKey, MergeStrategy, Mode, Observation,
    PublicState, RepoId, Rest, Return, ReviewId, ReviewVerdict, RoundCaps, Run, RunId, RunStatus,
    Sha, Stage, State, Stop, Timestamp, Write, WriteOutcome, step,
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

    /// Sends `event`, then completes with success each awaited write of the
    /// status comment that follows, and gives every effect on the way.
    fn settle(&mut self, event: Event) -> Vec<Effect> {
        let mut effects = self.send(event).to_vec();
        while self.run().awaited == Some(Write::UpdateStatusComment) {
            effects.extend(self.complete(WriteOutcome::Succeeded).to_vec());
        }
        self.last.clone_from(&effects);
        effects
    }

    /// Completes the awaited write with `outcome`, and then as [`Self::settle`].
    fn complete_settled(&mut self, outcome: WriteOutcome) -> Vec<Effect> {
        let Some(effect) = self.run().awaiting else {
            panic!("no awaited write");
        };
        self.settle(Event::WriteCompleted { effect, outcome })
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
            plans: false,
        })
    }

    /// Claims the issue for a run that plans (7.3).
    fn claim_planned(&mut self) -> &[Effect] {
        self.send(Event::Claim {
            run: RUN,
            issue: ISSUE,
            base_sha: sha("base"),
            at: Timestamp(1_000),
            plans: true,
        })
    }

    /// A harness whose run plans, is claimed and whose planner's session is
    /// live.
    fn planning() -> Self {
        let mut h = Self::new();
        h.claim_planned();
        h.complete_writes();
        assert_eq!(h.run().rest, Some(Rest::Claimed));
        assert_eq!(h.run().stage, Stage::Plan);
        assert_eq!(started(&h.resume(&[])), [Stage::Plan]);
        h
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

    fn resume(&mut self, observed: &[Observation]) -> Vec<Effect> {
        self.settle(Event::Resume {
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

    fn end(&mut self, outcome: ActivityOutcome) -> Vec<Effect> {
        let activity = self.activity();
        self.settle(Event::ActivityEnded {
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

    /// A harness whose run has published and waits at `ci`.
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
fn the_claim_asks_for_the_ref_then_the_label_then_the_status_comment() {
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
    assert_eq!(
        h.complete(WriteOutcome::Succeeded),
        [Effect::Write {
            id: EffectId { run: RUN, seq: 2 },
            write: Write::CreateStatusComment
        }]
    );
    // The run leaves `claim` only once the comment has its result (ORCH-7).
    assert_eq!(h.run().stage, Stage::Claim);
    assert!(!h.run().status_comment);
    // The claim is complete: the run rests at `implement`, with no session.
    assert!(h.complete(WriteOutcome::Succeeded).is_empty());
    assert!(h.run().status_comment);
    assert_eq!(h.run().stage, Stage::Implement);
    assert_eq!(h.run().rest, Some(Rest::Claimed));
    assert_eq!(h.run().activity, None);
    // The next step of `sf run` shows the stage in the comment, and then
    // starts the session.
    let effects = h.resume(&[]);
    assert_eq!(writes(&effects), [Write::UpdateStatusComment]);
    assert_eq!(started(&effects), [Stage::Implement]);
    assert_eq!(h.run().rest, None);
}

#[test]
fn a_failed_create_of_the_status_comment_stops_the_claim() {
    for (outcome, stop) in [
        (WriteOutcome::Failed, Stop::WriteFailed),
        (WriteOutcome::Hit, Stop::Hit),
    ] {
        let mut h = Harness::new();
        h.claim();
        h.complete(WriteOutcome::Succeeded);
        h.complete(WriteOutcome::Succeeded);
        assert!(h.complete(outcome).is_empty(), "no second write of it");
        h.assert_stopped(stop, Stage::Claim);
        assert!(!h.run().status_comment);
    }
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
        writes(&restarted.resume(&[Observation::TriageApplied, Observation::ReadyApplied])),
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
            Write::SetState(PublicState::InProgress),
            Write::CreateStatusComment
        ]
    );
    assert_eq!(restarted.run().rest, Some(Rest::Claimed));
    assert_eq!(restarted.run().status, RunStatus::Active);
    // The start after the claim carries the read.
    restarted.resume(&[Observation::HoldApplied]);
    restarted.assert_stopped(Stop::Hold, Stage::Implement);
}

#[test]
fn the_pipeline_runs_through_integrity_to_publish_and_waits_at_ci() {
    let mut h = Harness::implementing();
    assert_eq!(
        started(&h.end(ActivityOutcome::Succeeded)),
        [Stage::Capture]
    );
    assert_eq!(
        started(&h.end(ActivityOutcome::Captured(sha("c1")))),
        [Stage::Integrity]
    );
    assert_eq!(h.run().candidate, Some(sha("c1")));
    assert_eq!(started(&h.end(ActivityOutcome::Succeeded)), [Stage::Verify]);
    h.end(ActivityOutcome::Succeeded);
    assert_eq!(h.run().stage, Stage::Publish);
    assert_eq!(
        h.complete_writes(),
        [
            Write::UpdateStatusComment,
            Write::Push {
                candidate: sha("c1")
            },
            // 6.5: the follow-ups, before the pull request names them.
            Write::FileFollowUps,
            Write::UpsertPullRequest,
            // 9.4, 5.5, GH-9: the three checks, on the head just pushed.
            Write::ReportCheck {
                check: FactoryCheck::Integrity,
                head: sha("c1")
            },
            Write::ReportCheck {
                check: FactoryCheck::Verify,
                head: sha("c1")
            },
            Write::ReportCheck {
                check: FactoryCheck::Review,
                head: sha("c1")
            },
            // The marker of `ci`, with the head and the pull request (5.4).
            Write::UpdateStatusComment
        ]
    );
    // The run waits at `ci` (ORCH-12).
    assert_eq!(h.run().stage, Stage::Ci);
    assert_eq!(h.run().rest, None);
    assert_eq!(h.run().awaiting, None);
    assert_eq!(h.run().activity, None);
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
    assert_eq!(started(&h.end(ActivityOutcome::Flagged)), [Stage::Verify]);
}

#[test]
fn each_stage_execution_starts_once_the_status_comment_shows_its_stage() {
    let mut h = Harness::implementing();
    for (outcome, next) in [
        (ActivityOutcome::Succeeded, Stage::Capture),
        (ActivityOutcome::Captured(sha("c1")), Stage::Integrity),
        (ActivityOutcome::Succeeded, Stage::Verify),
    ] {
        let activity = h.activity();
        let effects = h
            .send(Event::ActivityEnded {
                activity,
                outcome,
                chain_digest: None,
            })
            .to_vec();
        assert_eq!(writes(&effects), [Write::UpdateStatusComment], "{next:?}");
        assert!(started(&effects).is_empty(), "{next:?}");
        assert_eq!(h.run().stage, next);
        assert_eq!(h.run().activity, None);
        assert_eq!(
            started(&h.complete_settled(WriteOutcome::Succeeded)),
            [next]
        );
    }
}

#[test]
fn a_failed_write_of_the_status_comment_stops_the_stage_before_it_starts() {
    let mut h = Harness::implementing();
    let activity = h.activity();
    h.send(Event::ActivityEnded {
        activity,
        outcome: ActivityOutcome::Succeeded,
        chain_digest: None,
    });
    assert!(h.complete(WriteOutcome::Failed).is_empty());
    h.assert_stopped(Stop::WriteFailed, Stage::Capture);
    // Run again, the stage starts over with the write.
    let effects = h.resume(&[]);
    assert_eq!(writes(&effects), [Write::UpdateStatusComment]);
    assert_eq!(started(&effects), [Stage::Capture]);
}

#[test]
fn a_run_with_no_status_comment_asks_for_none() {
    // A run that a build of M1a claimed holds no comment (ORCH-7).
    let mut h = Harness::implementing();
    let mut run = h.run().clone();
    run.status_comment = false;
    h.state.runs.insert(RUN, run);
    let effects = h.end(ActivityOutcome::Succeeded);
    assert_eq!(writes(&effects), [] as [Write; 0]);
    assert_eq!(started(&effects), [Stage::Capture]);
    h.end(ActivityOutcome::Failed);
    assert_eq!(writes(&h.last), [] as [Write; 0]);
    assert_eq!(h.run().rest, Some(Rest::Stopped(Stop::CouldNotRun)));
    // Such a run that is merged is done with the other writes of `done`,
    // and no comment.
    let mut h = Harness::published();
    let mut run = h.run().clone();
    run.status_comment = false;
    h.state.runs.insert(RUN, run);
    h.resume(&[Observation::Merged]);
    assert_eq!(
        h.complete_writes(),
        [Write::CloseIssue, Write::DeleteBranch]
    );
    assert_eq!(h.run().status, RunStatus::Done);
    assert_eq!(h.run().awaiting, None);
}

#[test]
fn a_merged_run_is_done_once_its_final_status_comment_has_its_result() {
    let mut h = Harness::published();
    let effects = h.send(Event::Resume {
        run: RUN,
        observed: vec![Observation::Merged],
    });
    // 12.3, step 4: the issue, the branch, and the final status comment as
    // the last write (GH-4), each awaited (ORCH-7).
    assert_eq!(writes(effects), [Write::CloseIssue]);
    assert_eq!(h.run().stage, Stage::Done);
    assert_eq!(h.run().status, RunStatus::Active);
    assert_eq!(
        writes(h.complete(WriteOutcome::Succeeded)),
        [Write::DeleteBranch]
    );
    assert_eq!(
        writes(h.complete(WriteOutcome::Succeeded)),
        [Write::UpdateStatusComment]
    );
    assert_eq!(h.run().status, RunStatus::Active);
    h.complete(WriteOutcome::Succeeded);
    assert_eq!(h.run().status, RunStatus::Done);
}

#[test]
fn a_write_of_done_that_fails_stops_the_run_at_done_and_the_next_start_makes_them_again() {
    let mut h = Harness::published();
    h.resume(&[Observation::Merged]);
    h.complete(WriteOutcome::Succeeded);
    h.complete(WriteOutcome::Failed);
    assert_eq!(h.run().stage, Stage::Done);
    assert_eq!(h.run().status, RunStatus::Active);
    // The merged pull request is read again, and `done` starts over.
    let effects = h.resume(&[Observation::Merged]);
    assert_eq!(writes(&effects), [Write::CloseIssue]);
    h.complete_writes();
    assert_eq!(h.run().status, RunStatus::Done);
}

#[test]
fn a_run_at_ci_waits_and_asks_for_nothing_but_its_status_comment() {
    let mut h = Harness::published();
    // Run again on the issue, `sf run` reads GitHub and waits again
    // (ORCH-12).
    assert_eq!(writes(&h.resume(&[])), [Write::UpdateStatusComment]);
    assert!(started(&h.last).is_empty());
    assert_eq!(h.run().rest, None);
    assert_eq!(h.run().awaiting, None);
    assert_eq!(h.run().stage, Stage::Ci);
}

fn checks(conclusion: CiConclusion, head: &str) -> Event {
    Event::ChecksConcluded {
        run: RUN,
        head: sha(head),
        conclusion,
        review: false,
    }
}

/// The writes of `ready`, in the order of 7.3, after the status comment
/// that shows the stage (GH-4).
const READY_WRITES: [Write; 5] = [
    Write::UpdateStatusComment,
    Write::UpsertPullRequest,
    Write::MarkReady,
    Write::SetState(PublicState::InReview),
    Write::RequestReview,
];

/// 7.3, ORCH-7, ORCH-12: satisfied checks move the run to `ready`, whose
/// writes are asked for one at a time; once each has its result the run
/// enters `human_review`, whose status comment is written, and rests there.
#[test]
fn satisfied_checks_make_the_writes_of_ready_and_rest_at_human_review() {
    let mut h = Harness::published();
    assert_eq!(
        writes(h.send(checks(CiConclusion::Green, "c1"))),
        [Write::UpdateStatusComment]
    );
    assert_eq!(h.run().stage, Stage::Ready);
    let mut asked = vec![Write::UpdateStatusComment];
    for expected in &READY_WRITES[1..] {
        // The stage is left only once every write has its result.
        assert_eq!(h.run().stage, Stage::Ready);
        let next = writes(h.complete(WriteOutcome::Succeeded));
        assert_eq!(next, std::slice::from_ref(expected));
        asked.extend(next);
    }
    assert_eq!(asked, READY_WRITES);
    // GH-4: the status comment shows `human_review`.
    assert_eq!(
        writes(h.complete(WriteOutcome::Succeeded)),
        [Write::UpdateStatusComment]
    );
    assert_eq!(h.run().stage, Stage::HumanReview);
    assert_eq!(h.run().rest, Some(Rest::InReview));
    assert!(h.complete(WriteOutcome::Succeeded).is_empty());
    assert_eq!(h.run().stage, Stage::HumanReview);
    assert_eq!(h.run().rest, Some(Rest::InReview));
    assert_eq!(h.run().awaiting, None);
    assert!(started(&h.last).is_empty());
}

/// ORCH-7: a `sf run` that ended before every write of `ready` had its
/// result leaves the run at `ready`, and the next one asks for each again,
/// whose key of 8.5 finds what is there already.
#[test]
fn a_run_cut_off_at_ready_asks_for_every_write_of_ready_again() {
    let mut h = Harness::published();
    h.send(checks(CiConclusion::Green, "c1"));
    h.complete(WriteOutcome::Succeeded);
    h.complete(WriteOutcome::Succeeded);
    assert_eq!(h.run().awaited, Some(Write::MarkReady));
    h.send(Event::Resume {
        run: RUN,
        observed: Vec::new(),
    });
    // Then the status comment of `human_review` (GH-4).
    let mut expected = READY_WRITES.to_vec();
    expected.push(Write::UpdateStatusComment);
    assert_eq!(h.complete_writes(), expected);
    assert_eq!(h.run().stage, Stage::HumanReview);
    assert_eq!(h.run().rest, Some(Rest::InReview));
}

/// ORCH-11: a write of `ready` that fails stops the run at `ready`, with
/// the report in the status comment, and the next `sf run` starts the
/// stage over.
#[test]
fn a_write_of_ready_that_fails_stops_the_run_at_ready() {
    let mut h = Harness::published();
    h.send(checks(CiConclusion::Green, "c1"));
    h.complete(WriteOutcome::Succeeded);
    h.complete(WriteOutcome::Succeeded);
    assert_eq!(h.run().awaited, Some(Write::MarkReady));
    assert_eq!(
        writes(&h.complete_settled(WriteOutcome::Failed)),
        [Write::UpdateStatusComment]
    );
    h.assert_stopped(Stop::WriteFailed, Stage::Ready);
    h.send(Event::Resume {
        run: RUN,
        observed: Vec::new(),
    });
    // Then the status comment of `human_review` (GH-4).
    let mut expected = READY_WRITES.to_vec();
    expected.push(Write::UpdateStatusComment);
    assert_eq!(h.complete_writes(), expected);
    assert_eq!(h.run().stage, Stage::HumanReview);
}

/// ORCH-12: run again on a run in `human_review`, `sf run` rests there
/// again and makes no write of `ready` a second time.
#[test]
fn a_run_in_human_review_rests_there_again() {
    let mut h = Harness::published();
    h.send(checks(CiConclusion::Green, "c1"));
    h.complete_writes();
    assert_eq!(writes(&h.resume(&[])), [Write::UpdateStatusComment]);
    assert!(started(&h.last).is_empty());
    assert_eq!(h.run().stage, Stage::HumanReview);
    assert_eq!(h.run().rest, Some(Rest::InReview));
}

/// A harness whose run rests at `human_review`, after the writes of
/// `ready`.
fn in_review() -> Harness {
    let mut h = Harness::published();
    h.send(checks(CiConclusion::Green, "c1"));
    h.complete_writes();
    assert_eq!(h.run().rest, Some(Rest::InReview));
    h
}

/// 12.3, ORCH-11, ORCH-12: a test-merge that conflicts stops the run in
/// `human_review`, with the report in the status comment, and the next
/// `sf run` rests there again.
#[test]
fn a_test_merge_that_conflicts_stops_the_run_in_human_review() {
    let mut h = in_review();
    h.resume(&[]);
    let effects = h.settle(Event::MergeConflicted { run: RUN });
    assert_eq!(writes(&effects), [Write::UpdateStatusComment]);
    h.assert_stopped(Stop::MergeConflict, Stage::HumanReview);
    assert_eq!(writes(&h.resume(&[])), [Write::UpdateStatusComment]);
    assert_eq!(h.run().rest, Some(Rest::InReview));
}

/// The test-merge is made on a run at rest in `human_review` alone.
#[test]
fn a_conflict_outside_human_review_is_ignored() {
    let mut h = Harness::published();
    h.ignored(Event::MergeConflicted { run: RUN });
    let mut h = in_review();
    h.resume(&[]);
    h.settle(Event::MergeConflicted { run: RUN });
    // A run already stopped is not stopped again.
    h.ignored(Event::MergeConflicted { run: RUN });
}

fn operator() -> Actor {
    Actor {
        login: "operator".to_owned(),
        kind: ActorKind::User,
        write_permission: true,
    }
}

fn review(id: u64, reviewer: Actor, commit: &str, verdict: ReviewVerdict) -> Event {
    Event::ReviewSubmitted {
        run: RUN,
        review: ReviewId(id),
        reviewer,
        commit: sha(commit),
        verdict,
    }
}

/// ORCH-10, ORCH-12, PR-1, 7.2, 7.6: the `sf run` that finds a review by an
/// authorised actor that requests changes returns the run to `implement`
/// with a human round. The label of 7.2 comes first, then the report in the
/// status comment; the review's id is held, and the next resume starts the
/// session, whose round publishes to the same pull request.
#[test]
fn a_review_that_requests_changes_returns_to_implement_with_a_human_round() {
    let mut h = in_review();
    h.resume(&[]);
    let seq = h.run().next_seq;
    assert_eq!(
        writes(h.send(review(9, operator(), "c1", ReviewVerdict::ChangesRequested))),
        [Write::LeaveReview]
    );
    let run = h.run();
    assert_eq!(run.stage, Stage::Implement);
    assert_eq!(run.rest, Some(Rest::Returned));
    assert_eq!(run.rounds.human, 1);
    assert_eq!(run.rounds.ci, 0);
    assert_eq!(run.candidate, None);
    assert!(run.reviews.contains(&ReviewId(9)));
    assert_eq!(
        run.feedback,
        Some(Feedback {
            activity: ActivityId { run: RUN, seq },
            cause: Return::ChangesRequested,
        })
    );
    assert_eq!(
        writes(h.complete(WriteOutcome::Succeeded)),
        [Write::UpdateStatusComment]
    );
    assert!(h.complete(WriteOutcome::Succeeded).is_empty());
    assert_eq!(h.run().returned_from, None);

    // `sf run` goes on: the session starts, and the round publishes on top
    // of the head to the same pull request (7.6).
    assert_eq!(started(&h.resume(&[])), [Stage::Implement]);
    h.reach(Stage::Publish);
    let asked = h.complete_writes();
    assert!(asked.contains(&Write::Push {
        candidate: sha("c1")
    }));
    assert!(asked.contains(&Write::UpsertPullRequest));
    assert_eq!(h.run().stage, Stage::Ci);
    // A review whose id the run holds starts no second round.
    h.send(checks(CiConclusion::Green, "c1"));
    h.complete_writes();
    h.resume(&[]);
    h.ignored(review(9, operator(), "c1", ReviewVerdict::ChangesRequested));
    // A later one does.
    h.send(review(
        10,
        operator(),
        "c1",
        ReviewVerdict::ChangesRequested,
    ));
    assert_eq!(h.run().rounds.human, 2);
}

/// PR-1, PR-2: a review starts a round only where it requests changes, is
/// an authorised actor's, and finds the run at rest in `human_review` with
/// its status comment written.
#[test]
fn a_review_that_starts_no_round_is_ignored() {
    let bot = Actor {
        kind: ActorKind::Bot,
        ..operator()
    };
    let reader = Actor {
        write_permission: false,
        ..operator()
    };
    for event in [
        review(1, bot, "c1", ReviewVerdict::ChangesRequested),
        review(2, reader, "c1", ReviewVerdict::ChangesRequested),
        review(3, operator(), "c1", ReviewVerdict::Approved),
        review(4, operator(), "c1", ReviewVerdict::Commented),
    ] {
        let mut h = in_review();
        h.resume(&[]);
        h.ignored(event);
    }
    let changes = || review(5, operator(), "c1", ReviewVerdict::ChangesRequested);
    // At `ci`.
    let mut h = Harness::published();
    h.ignored(changes());
    // While the status comment of the stage has no result.
    let mut h = in_review();
    h.send(Event::Resume {
        run: RUN,
        observed: Vec::new(),
    });
    assert!(h.run().awaiting.is_some());
    h.ignored(changes());
    // A run that a conflict stopped.
    let mut h = in_review();
    h.resume(&[]);
    h.settle(Event::MergeConflicted { run: RUN });
    h.ignored(changes());
}

/// SEC-13, ORCH-11: a review whose text holds a value of the scan stops the
/// run in `human_review`, with the report in the status comment, and starts
/// no round; the stop is no hit, so the next `sf run` rests there again.
#[test]
fn a_review_that_holds_a_value_of_the_scan_stops_the_run() {
    let mut h = in_review();
    h.resume(&[]);
    let effects = h.settle(Event::ReviewWithheld { run: RUN });
    assert_eq!(writes(&effects), [Write::UpdateStatusComment]);
    h.assert_stopped(Stop::ReviewHit, Stage::HumanReview);
    assert!(!h.run().hit);
    assert_eq!(h.run().rounds.human, 0);
    assert_eq!(writes(&h.resume(&[])), [Write::UpdateStatusComment]);
    assert_eq!(h.run().rest, Some(Rest::InReview));
    let mut h = Harness::published();
    h.ignored(Event::ReviewWithheld { run: RUN });
}

/// ORCH-10: a return whose label or report fails is undone: the run stops
/// in `human_review` with its counter, and holds no id of the review, so
/// that the next `sf run` comes to the return again.
#[test]
fn a_review_return_whose_writes_fail_keeps_human_review() {
    for failed_at in 0..2 {
        let mut h = in_review();
        h.resume(&[]);
        h.send(review(9, operator(), "c1", ReviewVerdict::ChangesRequested));
        if failed_at == 1 {
            h.complete(WriteOutcome::Succeeded);
        }
        h.complete(WriteOutcome::Failed);
        assert_eq!(h.run().stage, Stage::HumanReview);
        assert_eq!(h.run().rounds.human, 0);
        assert_eq!(h.run().candidate, Some(sha("c1")));
        assert!(h.run().reviews.is_empty());
        assert_eq!(h.run().rest, Some(Rest::Stopped(Stop::WriteFailed)));
    }
}

/// ORCH-9: a title or a body changed after the pull request is ready is
/// noted, and the run goes on; before `ready` it stops the run.
#[test]
fn a_changed_title_or_body_is_noted_after_ready_and_stops_before() {
    let mut h = in_review();
    assert!(!h.run().edited);
    assert_eq!(
        writes(&h.resume(&[Observation::TitleOrBodyChanged])),
        [Write::UpdateStatusComment]
    );
    assert!(h.run().edited);
    assert_eq!(h.run().rest, Some(Rest::InReview));
    // The other rows are still evaluated after it.
    h.resume(&[Observation::TitleOrBodyChanged, Observation::HoldApplied]);
    h.assert_stopped(Stop::Hold, Stage::HumanReview);
    // A merged pull request finishes the run whose edit is noted.
    h.resume(&[Observation::Merged, Observation::TitleOrBodyChanged]);
    assert_eq!(h.run().stage, Stage::Done);
    assert!(h.run().edited);
    let mut h = Harness::published();
    h.resume(&[Observation::TitleOrBodyChanged]);
    h.assert_stopped(Stop::SpecChanged, Stage::Ci);
    assert!(!h.run().edited);
}

#[test]
fn checks_of_another_head_or_of_a_run_not_waiting_are_ignored() {
    let mut h = Harness::published();
    h.ignored(checks(CiConclusion::Green, "c0"));
    h.ignored(checks(CiConclusion::Missing, "c0"));
    // While the status comment of `ci` has no result, nothing is concluded.
    h.send(Event::Resume {
        run: RUN,
        observed: Vec::new(),
    });
    assert!(h.run().awaiting.is_some());
    h.ignored(checks(CiConclusion::Green, "c1"));
    // Before `ci`.
    let mut h = Harness::implementing();
    h.reach(Stage::Verify);
    h.ignored(checks(CiConclusion::Green, "c1"));
}

#[test]
fn a_check_missing_at_the_end_of_the_wait_stops_the_run_at_ci() {
    let mut h = Harness::published();
    // ORCH-11: the report goes into the status comment.
    assert_eq!(
        writes(&h.settle(checks(CiConclusion::Missing, "c1"))),
        [Write::UpdateStatusComment]
    );
    h.assert_stopped(Stop::ChecksMissing, Stage::Ci);
    assert_eq!(h.run().rounds, Default::default());
    // Run again, it waits again (ORCH-11).
    assert_eq!(writes(&h.resume(&[])), [Write::UpdateStatusComment]);
    assert_eq!(h.run().rest, None);
    assert_eq!(h.run().stage, Stage::Ci);
}

/// ORCH-10, 7.2, 7.6: a red check returns the run to `implement` with a CI
/// round. The label of 7.2 is asked for first, then the report in the
/// status comment, and `ci` is left once both have their results. The next
/// round publishes to the same pull request, and the wait follows it.
#[test]
fn a_red_check_returns_to_implement_with_the_label_the_report_and_a_ci_round() {
    let mut h = Harness::published();
    let seq = h.run().next_seq;
    assert_eq!(
        writes(h.send(checks(CiConclusion::Red, "c1"))),
        [Write::LeaveReview]
    );
    let run = h.run();
    assert_eq!(run.stage, Stage::Implement);
    assert_eq!(run.rest, Some(Rest::Returned));
    assert_eq!(run.rounds.ci, 1);
    assert_eq!(run.rounds.verify, 0);
    assert_eq!(run.candidate, None);
    // The wait is no stage execution: the return takes the next sequence
    // number, which names its feedback.
    assert_eq!(
        run.feedback,
        Some(Feedback {
            activity: ActivityId { run: RUN, seq },
            cause: Return::ChecksRed,
        })
    );
    assert!(run.returned_from.is_some());
    assert_eq!(
        writes(h.complete(WriteOutcome::Succeeded)),
        [Write::UpdateStatusComment]
    );
    assert!(h.complete(WriteOutcome::Succeeded).is_empty());
    assert_eq!(h.run().returned_from, None);
    assert_eq!(h.run().awaiting, None);
    // The head and the pull request stay.
    assert_eq!(h.run().head, Some(sha("c1")));
    assert!(h.run().pull_request);

    // Run again: a fresh session, and the next round publishes on top of
    // the head to the same pull request (7.6), and waits at `ci` again.
    assert_eq!(started(&h.resume(&[])), [Stage::Implement]);
    h.end(ActivityOutcome::Succeeded);
    h.end(ActivityOutcome::Captured(sha("c2")));
    h.end(ActivityOutcome::Succeeded);
    h.end(ActivityOutcome::Succeeded);
    assert_eq!(h.run().stage, Stage::Publish);
    let asked = h.complete_writes();
    assert!(asked.contains(&Write::Push {
        candidate: sha("c2")
    }));
    assert!(asked.contains(&Write::UpsertPullRequest));
    assert!(asked.contains(&Write::ReportCheck {
        check: FactoryCheck::Verify,
        head: sha("c2")
    }));
    assert_eq!(h.run().stage, Stage::Ci);
    assert_eq!(h.run().head, Some(sha("c2")));
    // The checks of the earlier head count for nothing now.
    h.ignored(checks(CiConclusion::Red, "c1"));
    h.settle(checks(CiConclusion::Red, "c2"));
    assert_eq!(h.run().rounds.ci, 2);
    assert_eq!(h.run().rest, Some(Rest::Returned));
}

/// ORCH-10: a write of the return that fails undoes it. The run stops at
/// `ci` with its counter and its candidate, and run again it waits again
/// and comes to the return again, whose counter then moves once.
#[test]
fn a_red_check_whose_label_or_report_fails_keeps_ci() {
    for failed_at in 0..2 {
        let mut h = Harness::published();
        let before = h.run().clone();
        h.send(checks(CiConclusion::Red, "c1"));
        if failed_at == 1 {
            assert_eq!(
                writes(h.complete(WriteOutcome::Succeeded)),
                [Write::UpdateStatusComment]
            );
            assert!(h.complete(WriteOutcome::Failed).is_empty());
        } else {
            // The report of the stop goes into the status comment.
            assert_eq!(
                writes(&h.complete_settled(WriteOutcome::Failed)),
                [Write::UpdateStatusComment]
            );
        }
        h.assert_stopped(Stop::WriteFailed, Stage::Ci);
        assert_eq!(h.run().rounds, before.rounds, "{failed_at}");
        assert_eq!(h.run().candidate, before.candidate, "{failed_at}");
        assert_eq!(h.run().feedback, before.feedback, "{failed_at}");
        assert_eq!(writes(&h.resume(&[])), [Write::UpdateStatusComment]);
        assert_eq!(h.run().stage, Stage::Ci);
        assert_eq!(h.run().rest, None);
        h.send(checks(CiConclusion::Red, "c1"));
        h.complete_writes();
        assert_eq!(h.run().rest, Some(Rest::Returned));
        assert_eq!(h.run().rounds.ci, 1, "{failed_at}");
    }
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
        let effects = h.end(outcome);
        assert!(
            started(&effects).is_empty(),
            "{cause:?}: no round is started"
        );
        // ORCH-10, step 2: the report goes into the status comment.
        assert_eq!(writes(&effects), [Write::UpdateStatusComment], "{cause:?}");
        let run = h.run();
        assert_eq!(run.stage, Stage::Implement, "{cause:?}");
        assert_eq!(run.rest, Some(Rest::Returned), "{cause:?}");
        assert_eq!(run.feedback, Some(Feedback { activity, cause }));
        assert_eq!(run.candidate, None, "{cause:?}");
        assert_eq!(run.rounds.verify, verify, "{cause:?}");
        assert_eq!(run.activity, None);
        assert_eq!(run.escalation, None);
        assert_eq!(run.returned_from, None);
        // The next `sf run` starts a fresh session, and the feedback stays
        // named for its handoff block.
        assert_eq!(started(&h.resume(&[])), [Stage::Implement], "{cause:?}");
        assert_eq!(h.run().feedback, Some(Feedback { activity, cause }));
        assert_eq!(h.run().rest, None);
    }
}

#[test]
fn a_return_whose_status_comment_fails_keeps_the_stage_of_the_failed_gate() {
    for (outcome, stop) in [
        (WriteOutcome::Failed, Stop::WriteFailed),
        (WriteOutcome::Hit, Stop::Hit),
    ] {
        let mut h = Harness::implementing();
        h.reach(Stage::Verify);
        let before = h.run().clone();
        let activity = h.activity();
        h.send(Event::ActivityEnded {
            activity,
            outcome: ActivityOutcome::GateFailed,
            chain_digest: None,
        });
        // The return waits for the result of the comment.
        assert_eq!(h.run().stage, Stage::Implement);
        assert_eq!(h.run().rounds.verify, 1);
        assert!(h.run().returned_from.is_some());
        assert!(h.complete(outcome).is_empty(), "no second write of it");
        // The stage of the failed gate is left only once the comment has its
        // result (ORCH-10): it stands, with its counter and its candidate.
        h.assert_stopped(stop, Stage::Verify);
        assert_eq!(h.run().rounds, before.rounds);
        assert_eq!(h.run().candidate, before.candidate);
        assert_eq!(h.run().feedback, before.feedback);
        assert_eq!(h.run().hit, outcome == WriteOutcome::Hit);
    }
    // Run again, verify starts over, and the return comes again: its
    // counter then moved once.
    let mut h = Harness::implementing();
    h.reach(Stage::Verify);
    let activity = h.activity();
    h.send(Event::ActivityEnded {
        activity,
        outcome: ActivityOutcome::GateFailed,
        chain_digest: None,
    });
    h.complete(WriteOutcome::Failed);
    assert_eq!(started(&h.resume(&[])), [Stage::Verify]);
    h.end(ActivityOutcome::GateFailed);
    assert_eq!(h.run().rest, Some(Rest::Returned));
    assert_eq!(h.run().rounds.verify, 1);
}

#[test]
fn a_stop_whose_status_comment_fails_keeps_its_stop_but_for_a_hit() {
    let mut h = Harness::implementing();
    h.reach(Stage::Verify);
    let activity = h.activity();
    h.send(Event::ActivityEnded {
        activity,
        outcome: ActivityOutcome::SetupFailed,
        chain_digest: None,
    });
    assert_eq!(h.run().awaited, Some(Write::UpdateStatusComment));
    assert!(h.complete(WriteOutcome::Failed).is_empty());
    h.assert_stopped(Stop::SetupFailed, Stage::Verify);
    // A hit in the text of the comment is a hit (SEC-13).
    let mut h = Harness::implementing();
    h.end(ActivityOutcome::NeedsHuman);
    let mut run = h.run().clone();
    // The report of the stop asks for a write again at the next start.
    h.resume(&[Observation::HoldApplied]);
    run.rest = h.run().rest;
    h.assert_stopped(Stop::Hold, Stage::Implement);
    h.send(Event::Resume {
        run: RUN,
        observed: vec![Observation::HoldApplied],
    });
    assert!(h.complete(WriteOutcome::Hit).is_empty());
    h.assert_stopped(Stop::Hit, Stage::Implement);
    assert!(h.run().hit);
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
        assert_eq!(started(&h.resume(&[])), [stage], "{stop:?}");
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
        let effects = h.settle(Event::ActivityAbandoned { activity });
        assert_eq!(writes(&effects), [Write::UpdateStatusComment]);
        h.assert_stopped(Stop::Abandoned, stage);
        let effects = h.resume(&[]);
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
        // A shutdown writes no status comment: it is no failure (ORCH-8).
        assert_eq!(
            writes(&h.end(ActivityOutcome::Interrupted)),
            [] as [Write; 0]
        );
        h.assert_stopped(Stop::Interrupted, stage);
        // No round, no restart and no feedback: the shutdown is no failure
        // (19.3, ORCH-8).
        assert_eq!(h.run().rounds, before.rounds, "{stage:?}");
        assert_eq!(h.run().restarts, before.restarts, "{stage:?}");
        assert_eq!(h.run().feedback, before.feedback, "{stage:?}");
        assert_eq!(h.run().candidate, before.candidate, "{stage:?}");
        let effects = h.resume(&[]);
        assert_eq!(started(&effects), [stage]);
        assert_ne!(h.activity(), activity, "a new stage execution");
    }
}

#[test]
fn a_failed_write_stops_the_stage_and_the_next_start_asks_again() {
    let mut h = Harness::implementing();
    h.reach(Stage::Publish);
    let effects = h.complete_settled(WriteOutcome::Failed);
    // ORCH-11: the report goes into the status comment.
    assert_eq!(writes(&effects), [Write::UpdateStatusComment]);
    h.assert_stopped(Stop::WriteFailed, Stage::Publish);
    assert!(h.run().queued.is_empty());
    assert_eq!(
        writes(&h.resume(&[])),
        [
            Write::UpdateStatusComment,
            Write::Push {
                candidate: sha("c1")
            }
        ]
    );
}

#[test]
fn a_hit_stops_the_run_and_no_later_start_starts_a_stage() {
    let mut h = Harness::implementing();
    h.reach(Stage::Integrity);
    let effects = h.end(ActivityOutcome::Hit);
    assert_eq!(
        writes(&effects),
        [Write::UpdateStatusComment],
        "no feedback, no session, no push: the report alone"
    );
    assert!(started(&effects).is_empty());
    h.assert_stopped(Stop::Hit, Stage::Integrity);
    assert!(h.run().hit);
    assert_eq!(h.run().feedback, None);
    for observed in [
        vec![],
        vec![Observation::HoldApplied],
        vec![Observation::ForeignCommit],
    ] {
        // The comment holds the report since the stop: no write again.
        assert!(h.resume(&observed).is_empty());
        h.assert_stopped(Stop::Hit, Stage::Integrity);
    }
    // A cancel still ends it.
    assert_eq!(
        writes(&h.resume(&[Observation::IssueClosed])),
        [Write::RemoveState]
    );
    assert_eq!(
        h.complete_writes(),
        [Write::RemoveState, Write::UpdateStatusComment]
    );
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
        let effects = h.resume(&[observation]);
        assert_eq!(
            writes(&effects),
            [Write::UpdateStatusComment],
            "{observation:?}"
        );
        h.assert_stopped(stop, Stage::Implement);
        // The cause removed, the next start goes on.
        assert_eq!(started(&h.resume(&[])), [Stage::Implement]);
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
    assert_eq!(h.run().stage, Stage::Done);
    assert_eq!(
        h.complete_writes(),
        [
            Write::CloseIssue,
            Write::DeleteBranch,
            Write::UpdateStatusComment
        ],
        "the writes of `done`, the final status comment last"
    );
    assert_eq!(h.run().status, RunStatus::Done);

    // `state:ready` before a stop is removed; nothing after the stop is read.
    let mut h = Harness::implementing();
    h.end(ActivityOutcome::Failed);
    h.resume(&[
        Observation::RestartApplied,
        Observation::ReadyApplied,
        Observation::NeedsHumanApplied,
    ]);
    assert_eq!(writes(&h.last), [Write::UpdateStatusComment]);
    h.assert_stopped(Stop::NeedsHumanApplied, Stage::Implement);
    h.resume(&[Observation::ReadyApplied, Observation::HoldApplied]);
    assert_eq!(
        writes(&h.last),
        [Write::RemoveReady, Write::UpdateStatusComment]
    );
    h.assert_stopped(Stop::Hold, Stage::Implement);
}

#[test]
fn state_ready_on_an_active_run_is_removed_and_ignored() {
    let mut h = Harness::implementing();
    h.end(ActivityOutcome::Failed);
    let effects = h.resume(&[Observation::ReadyApplied]);
    assert_eq!(
        writes(&effects),
        [Write::RemoveReady, Write::UpdateStatusComment]
    );
    assert_eq!(started(&effects), [Stage::Implement]);
}

#[test]
fn rows_that_need_a_pull_request_are_passed_over_without_one() {
    let mut h = Harness::implementing();
    h.end(ActivityOutcome::Failed);
    let effects = h.resume(&[Observation::Merged, Observation::PullRequestClosed]);
    assert_eq!(started(&effects), [Stage::Implement]);
    assert_eq!(h.run().status, RunStatus::Active);
}

#[test]
fn a_cancel_closes_the_pull_request_and_takes_the_label_before_it_ends() {
    for observation in [Observation::IssueClosed, Observation::TriageApplied] {
        let mut h = Harness::published();
        assert_eq!(writes(&h.resume(&[observation])), [Write::ClosePullRequest]);
        assert_eq!(h.run().status, RunStatus::Active, "awaiting its writes");
        assert!(h.run().cancelling);
        // The last is the final status comment, whose marker is `cancelled`.
        assert_eq!(
            h.complete_writes(),
            [
                Write::ClosePullRequest,
                Write::RemoveState,
                Write::UpdateStatusComment
            ]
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
    assert_eq!(writes(&h.resume(&[])), [Write::ClosePullRequest]);
    h.complete_writes();
    assert_eq!(h.run().status, RunStatus::Cancelled);
}

#[test]
fn a_cancel_whose_write_fails_stops_and_goes_on_at_the_next_start() {
    let mut h = Harness::published();
    h.resume(&[Observation::TriageApplied]);
    h.complete(WriteOutcome::Succeeded);
    // The label is refused: the report goes into the status comment, and
    // the cancel stays under way.
    let effects = h.complete_settled(WriteOutcome::Failed);
    assert_eq!(writes(&effects), [Write::UpdateStatusComment]);
    h.assert_stopped(Stop::WriteFailed, Stage::Ci);
    assert!(h.run().cancelling);
    assert_eq!(writes(&h.resume(&[])), [Write::ClosePullRequest]);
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
            // The write of the status comment that showed the stage took
            // the number after the session's.
            Effect::Write {
                id: EffectId {
                    run: RUN,
                    seq: activity.seq + 2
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
    h.complete_writes();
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
    assert_eq!(
        writes(&h.complete_settled(WriteOutcome::Hit)),
        [Write::UpdateStatusComment]
    );
    h.assert_stopped(Stop::Hit, Stage::Publish);
    assert!(h.run().hit);
    assert!(h.resume(&[]).is_empty());
    h.assert_stopped(Stop::Hit, Stage::Publish);
}

#[test]
fn a_foreign_commit_at_the_push_stops_the_run_for_it() {
    let mut h = Harness::implementing();
    h.reach(Stage::Publish);
    h.complete_settled(WriteOutcome::ForeignCommit);
    h.assert_stopped(Stop::ForeignCommit, Stage::Publish);
    // Of another write it is a failed write: of the pull request,
    let mut h = Harness::implementing();
    h.reach(Stage::Publish);
    h.complete(WriteOutcome::Succeeded);
    h.complete_settled(WriteOutcome::ForeignCommit);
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
    h.complete_settled(WriteOutcome::ForeignRef);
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

/// A harness whose run's checks were satisfied on `c1`, with `review`
/// running for it (VAL-13), and whose reviewer session is live.
fn reviewing() -> Harness {
    let mut h = Harness::published();
    let effects = h.settle(Event::ChecksConcluded {
        run: RUN,
        head: sha("c1"),
        conclusion: CiConclusion::Green,
        review: true,
    });
    // GH-4: the session starts once the status comment shows `review`.
    assert_eq!(started(&effects), [Stage::Review]);
    assert_eq!(h.run().stage, Stage::Review);
    h
}

/// The check that the reviewer's verdict completes on the head (5.5).
fn review_check() -> Write {
    Write::ReportCheck {
        check: FactoryCheck::Review,
        head: sha("c1"),
    }
}

/// 7.3, 5.5, VAL-14: a verdict that passes the gate leads to `ready`, whose
/// first write after its status comment completes `factory/review` on the
/// head, before the pull request is marked ready.
#[test]
fn a_verdict_that_passes_the_gate_reports_the_check_before_the_writes_of_ready() {
    let mut h = reviewing();
    h.send(Event::ActivityEnded {
        activity: h.activity(),
        outcome: ActivityOutcome::Succeeded,
        chain_digest: Some("d".repeat(64)),
    });
    assert_eq!(h.run().stage, Stage::Ready);
    assert!(h.run().reviewed);
    assert_eq!(
        h.complete_writes(),
        [
            Write::UpdateStatusComment,
            review_check(),
            Write::UpsertPullRequest,
            Write::MarkReady,
            Write::SetState(PublicState::InReview),
            Write::RequestReview,
            Write::UpdateStatusComment,
        ]
    );
    assert_eq!(h.run().stage, Stage::HumanReview);
    assert_eq!(h.run().rest, Some(Rest::InReview));
    assert_eq!(h.run().rounds.review, 0);
}

/// ORCH-7: a `sf run` cut off in the writes of `ready` asks for the check
/// again at the next start, whose key of 8.5 finds the check run.
#[test]
fn a_run_cut_off_at_ready_after_a_verdict_reports_the_check_again() {
    let mut h = reviewing();
    h.end(ActivityOutcome::Succeeded);
    assert_eq!(h.run().awaited, Some(review_check()));
    h.send(Event::Resume {
        run: RUN,
        observed: Vec::new(),
    });
    assert_eq!(
        h.complete_writes()[..2],
        [Write::UpdateStatusComment, review_check()]
    );
    assert_eq!(h.run().stage, Stage::HumanReview);
}

/// 8.6, 5.5: a verdict that fails the gate completes the check as a failure
/// first, then makes the writes of a return, and the run rests at
/// `implement` with its feedback and a review round. The round that follows
/// is the engine's from #360; until then the operator starts it.
#[test]
fn a_verdict_that_fails_the_gate_reports_the_check_and_returns_with_a_review_round() {
    let mut h = reviewing();
    let activity = h.activity();
    h.send(Event::ActivityEnded {
        activity,
        outcome: ActivityOutcome::GateFailed,
        chain_digest: None,
    });
    let run = h.run();
    assert_eq!(run.stage, Stage::Implement);
    assert_eq!(run.rest, Some(Rest::Returned));
    assert_eq!(run.rounds.review, 1);
    assert_eq!(run.rounds.verify + run.rounds.ci + run.rounds.human, 0);
    assert_eq!(
        run.feedback,
        Some(Feedback {
            activity,
            cause: Return::ReviewFailed,
        })
    );
    assert!(!run.reviewed);
    assert_eq!(
        h.complete_writes(),
        [
            review_check(),
            Write::LeaveReview,
            Write::UpdateStatusComment
        ]
    );
    assert_eq!(h.run().returned_from, None);
    assert_eq!(h.run().head, Some(sha("c1")));
}

/// ORCH-10: a write of the return that fails undoes it, the check among
/// them: the run stops at `review` with no round, and the next start runs
/// the stage again, on a new export (WS-14).
#[test]
fn a_review_return_whose_check_fails_keeps_review() {
    let mut h = reviewing();
    h.end(ActivityOutcome::GateFailed);
    assert_eq!(h.run().awaited, Some(review_check()));
    h.complete(WriteOutcome::Failed);
    assert_eq!(h.run().stage, Stage::Review);
    assert_eq!(h.run().rounds.review, 0);
    assert_eq!(h.run().rest, Some(Rest::Stopped(Stop::WriteFailed)));
    assert_eq!(started(&h.resume(&[])), [Stage::Review]);
}

/// ORCH-11: a reviewer's session that gives no verdict stops the run at
/// `review`, since the full pipeline restarts a stage other than
/// `implement` or escalates; no counter moves, and the next start runs the
/// stage again.
#[test]
fn a_reviewer_session_without_a_verdict_stops_the_run_at_review() {
    for (outcome, cause) in [
        (ActivityOutcome::Failed, Return::AgentFailed),
        (ActivityOutcome::Stalled, Return::Stalled),
        (ActivityOutcome::Looped, Return::Looped),
        (ActivityOutcome::LimitReached, Return::LimitReached),
    ] {
        let mut h = reviewing();
        h.end(outcome);
        h.assert_stopped(Stop::Reviewer(cause), Stage::Review);
        assert_eq!(h.run().rounds, Default::default());
        assert_eq!(started(&h.resume(&[])), [Stage::Review]);
    }
}

/// VAL-13: where `review` is skipped, satisfied checks lead to `ready`,
/// which reports no check of the reviewer: `publish` reported it skipped.
#[test]
fn a_skipped_review_leads_to_ready_with_no_check_of_the_reviewer() {
    let mut h = Harness::published();
    h.send(checks(CiConclusion::Green, "c1"));
    assert_eq!(h.run().stage, Stage::Ready);
    assert!(!h.complete_writes().contains(&review_check()));
}

/// PR-2, 5.5: a push ends the verdict, so a later head has had no reviewer.
#[test]
fn a_push_ends_the_verdict_of_the_head_before() {
    let mut h = reviewing();
    h.end(ActivityOutcome::GateFailed);
    h.complete_writes();
    h.resume(&[]);
    h.end(ActivityOutcome::Succeeded);
    h.end(ActivityOutcome::Captured(sha("c2")));
    h.end(ActivityOutcome::Succeeded);
    h.end(ActivityOutcome::Succeeded);
    h.complete_writes();
    assert_eq!(h.run().stage, Stage::Ci);
    assert!(!h.run().reviewed);
}

/// 7.3: a run that plans enters `plan` once its claim is complete, and a
/// plan leads to `implement`, whose session starts within the same start of
/// `sf run`, with no write of the claim again.
#[test]
fn a_run_that_plans_goes_from_the_claim_to_plan_and_then_to_implement() {
    let mut h = Harness::planning();
    assert!(h.run().plans);
    let effects = h.end(ActivityOutcome::Succeeded);
    assert_eq!(h.run().stage, Stage::Implement);
    assert_eq!(h.run().rest, None);
    assert_eq!(started(&effects), [Stage::Implement]);
    assert_eq!(writes(&effects), [Write::UpdateStatusComment]);
}

/// 7.3: a run that does not plan, of tier 0 or of a policy that turns the
/// stage off, goes from the claim to `implement`.
#[test]
fn a_run_that_does_not_plan_goes_from_the_claim_to_implement() {
    let h = Harness::implementing();
    assert!(!h.run().plans);
    assert_eq!(h.run().rounds.plan, 0);
}

/// ORCH-11: a planner's session that gives no plan stops the run at `plan`,
/// since the full pipeline restarts a stage other than `implement` (8.6);
/// no counter moves, and the next start runs the stage again.
#[test]
fn a_planner_session_without_a_plan_stops_the_run_at_plan() {
    for (outcome, cause) in [
        (ActivityOutcome::Failed, Return::AgentFailed),
        (ActivityOutcome::Stalled, Return::Stalled),
        (ActivityOutcome::Looped, Return::Looped),
        (ActivityOutcome::LimitReached, Return::LimitReached),
    ] {
        let mut h = Harness::planning();
        h.end(outcome);
        h.assert_stopped(Stop::Planner(cause), Stage::Plan);
        assert_eq!(h.run().rounds, Default::default());
        assert_eq!(started(&h.resume(&[])), [Stage::Plan]);
    }
}

/// 7.5, ORCH-11: a plan with the status `needs_human` stops the run at
/// `plan`.
#[test]
fn a_plan_that_needs_a_human_stops_the_run_at_plan() {
    let mut h = Harness::planning();
    h.end(ActivityOutcome::NeedsHuman);
    h.assert_stopped(Stop::NeedsHuman, Stage::Plan);
}
