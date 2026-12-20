//! The engine of SPEC 8.1 in `Mode::Daemon`, the skeleton of M0 that M2
//! builds on, by example: each transition that it makes, and each event that
//! it leaves without effect (19.4). `engine_foreground.rs` holds the engine
//! that `sf run` drives (8.8).

use factory_core::engine::{
    ActivityId, ActivityOutcome, Actor, ActorKind, Backoff, CancelCause, CiConclusion, Effect,
    EffectId, EngineConfig, EscalationCategory, Event, FactoryCheck, IssueKey, Jitter,
    MergeStrategy, Mode, Observation, PublicState, RepoId, ReviewId, ReviewVerdict, RoundCaps,
    Rounds, Run, RunId, RunStatus, Sha, Stage, State, Timestamp, Write, WriteOutcome, backoff_ms,
    step,
};
use factory_core::implementer::Limit;
use factory_core::usage::UsageBatch;

const RUN: RunId = RunId(7);
const ISSUE: IssueKey = IssueKey {
    repo: RepoId(1),
    number: 42,
};

fn sha(name: &str) -> Sha {
    Sha(name.to_owned())
}

fn operator() -> Actor {
    Actor {
        login: "operator".to_owned(),
        kind: ActorKind::User,
        write_permission: true,
    }
}

/// One state, the effects of its last step and every effect so far.
struct Harness {
    state: State,
    last: Vec<Effect>,
    reviews: u64,
}

impl Harness {
    fn new(merge_strategy: MergeStrategy) -> Self {
        Self {
            state: State::new(EngineConfig {
                caps: RoundCaps::default(),
                merge_strategy,
                mode: Mode::Daemon,
            }),
            last: Vec::new(),
            reviews: 0,
        }
    }

    /// A harness whose run is claimed and whose claim writes succeeded.
    fn planning(merge_strategy: MergeStrategy) -> Self {
        let mut h = Self::new(merge_strategy);
        h.claim();
        h.complete_writes();
        h
    }

    fn send(&mut self, event: Event) -> &[Effect] {
        let (state, effects) = step(self.state.clone(), event);
        self.state = state;
        self.last = effects;
        &self.last
    }

    /// Sends an event and asserts that it changes nothing.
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
            plans: true,
        })
    }

    /// Completes every awaited write with success, in order, and returns
    /// the effects that came after the first.
    fn complete_writes(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        for _ in 0..10 {
            let Some(effect) = self.run().awaiting else {
                return effects;
            };
            effects.extend(
                self.send(Event::WriteCompleted {
                    effect,
                    outcome: WriteOutcome::Succeeded,
                })
                .to_vec()
                .into_iter()
                .filter(|effect| !self.awaited(effect)),
            );
        }
        panic!("the writes of the stage do not end");
    }

    /// Whether the effect is the write that the run now awaits.
    fn awaited(&self, effect: &Effect) -> bool {
        matches!(effect, Effect::Write { id, .. } if self.run().awaiting == Some(*id))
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

    fn checks(&mut self, conclusion: CiConclusion) -> &[Effect] {
        let head = self.head();
        self.send(Event::ChecksConcluded {
            run: RUN,
            head,
            conclusion,
            review: true,
        })
    }

    fn review(&mut self, reviewer: Actor, commit: Sha, verdict: ReviewVerdict) -> &[Effect] {
        self.reviews += 1;
        let review = ReviewId(self.reviews);
        self.send(Event::ReviewSubmitted {
            run: RUN,
            review,
            reviewer,
            commit,
            verdict,
        })
    }

    fn head(&self) -> Sha {
        let Some(head) = self.run().head.clone() else {
            panic!("no head");
        };
        head
    }

    /// From `implement` to `ci`, with this candidate.
    fn reach_ci(&mut self, candidate: &str) {
        assert_eq!(self.run().stage, Stage::Implement);
        self.end(ActivityOutcome::Succeeded);
        self.end(ActivityOutcome::Captured(sha(candidate)));
        self.end(ActivityOutcome::Succeeded);
        self.end(ActivityOutcome::Succeeded);
        self.complete_writes();
        assert_eq!(self.run().stage, Stage::Ci);
    }

    /// From `ci` to `human_review`.
    fn reach_human_review(&mut self) {
        self.checks(CiConclusion::Green);
        self.end(ActivityOutcome::Succeeded);
        self.complete_writes();
        assert_eq!(self.run().stage, Stage::HumanReview);
    }

    /// A harness whose run waits in `human_review` on head `c1`.
    fn in_human_review(merge_strategy: MergeStrategy) -> Self {
        let mut h = Self::planning(merge_strategy);
        h.end(ActivityOutcome::Succeeded);
        h.reach_ci("c1");
        h.reach_human_review();
        h
    }

    fn assert_escalated(&self, category: EscalationCategory) {
        assert_eq!(self.run().escalation, Some(category));
        assert_eq!(self.run().status, RunStatus::Active);
        assert_eq!(self.run().activity, None);
        assert_eq!(self.run().awaiting, None);
        assert!(self.run().queued.is_empty());
        assert_eq!(
            writes(&self.last),
            [
                Write::SetState(PublicState::NeedsHuman),
                Write::PostEscalation(category)
            ]
        );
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
fn the_caps_are_those_of_7_3() {
    let caps = RoundCaps::default();
    assert_eq!(
        (
            caps.plan,
            caps.verify,
            caps.ci,
            caps.review,
            caps.human,
            caps.merge_conflict
        ),
        (2, 3, 2, 2, 3, 2)
    );
}

#[test]
fn an_authorised_actor_is_a_user_with_write_permission() {
    let cases = [
        (ActorKind::User, true, true),
        (ActorKind::User, false, false),
        (ActorKind::Bot, true, false),
        (ActorKind::Bot, false, false),
    ];
    for (kind, write_permission, authorised) in cases {
        let actor = Actor {
            login: "a".to_owned(),
            kind,
            write_permission,
        };
        assert_eq!(
            actor.is_authorised(),
            authorised,
            "{kind:?} {write_permission}"
        );
    }
}

#[test]
fn a_claim_creates_the_run_and_asks_for_its_three_writes_in_turn() {
    let mut h = Harness::new(MergeStrategy::Human);
    let effects = h.claim().to_vec();
    assert_eq!(
        effects,
        [Effect::Write {
            id: EffectId { run: RUN, seq: 0 },
            write: Write::CreateBranch {
                base_sha: sha("base")
            }
        }]
    );
    let run = h.run();
    assert_eq!(run.issue, ISSUE);
    assert_eq!(run.claimed_at, Timestamp(1_000));
    assert_eq!(run.base_sha, sha("base"));
    assert_eq!(run.attempt, 1);
    assert_eq!(run.stage, Stage::Claim);
    assert_eq!(run.status, RunStatus::Active);
    assert_eq!(run.awaiting, Some(EffectId { run: RUN, seq: 0 }));
    assert_eq!(
        run.queued,
        [
            Write::SetState(PublicState::InProgress),
            Write::CreateStatusComment
        ]
    );
    assert_eq!(h.state.active_run(ISSUE).map(|run| run.id), Some(RUN));
}

#[test]
fn the_claim_ends_when_its_last_write_succeeds() {
    let mut h = Harness::new(MergeStrategy::Human);
    h.claim();
    let complete = |h: &mut Harness| {
        let effect = h.run().awaiting.expect("an awaited write");
        h.send(Event::WriteCompleted {
            effect,
            outcome: WriteOutcome::Succeeded,
        })
        .to_vec()
    };
    assert_eq!(
        complete(&mut h),
        [Effect::Write {
            id: EffectId { run: RUN, seq: 1 },
            write: Write::SetState(PublicState::InProgress)
        }]
    );
    assert_eq!(
        complete(&mut h),
        [Effect::Write {
            id: EffectId { run: RUN, seq: 2 },
            write: Write::CreateStatusComment
        }]
    );
    assert_eq!(h.run().stage, Stage::Claim);
    assert_eq!(
        complete(&mut h),
        [Effect::StartActivity {
            id: ActivityId { run: RUN, seq: 3 },
            stage: Stage::Plan
        }]
    );
    assert_eq!(h.run().stage, Stage::Plan);
}

#[test]
fn a_second_claim_of_an_issue_with_an_active_run_is_ignored() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.ignored(Event::Claim {
        run: RunId(8),
        issue: ISSUE,
        base_sha: sha("other"),
        at: Timestamp(2_000),
        plans: true,
    });
    // The same run id, even for another issue.
    h.ignored(Event::Claim {
        run: RUN,
        issue: IssueKey {
            repo: RepoId(1),
            number: 43,
        },
        base_sha: sha("other"),
        at: Timestamp(2_000),
        plans: true,
    });
}

#[test]
fn an_escalated_run_is_active_and_blocks_a_claim() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::NeedsHuman);
    h.ignored(Event::Claim {
        run: RunId(8),
        issue: ISSUE,
        base_sha: sha("other"),
        at: Timestamp(2_000),
        plans: true,
    });
}

#[test]
fn a_claim_of_another_issue_or_after_a_terminal_run_creates_a_run() {
    let mut h = Harness::planning(MergeStrategy::Human);
    let other = IssueKey {
        repo: RepoId(2),
        number: 42,
    };
    h.send(Event::Claim {
        run: RunId(8),
        issue: other,
        base_sha: sha("b"),
        at: Timestamp(2_000),
        plans: true,
    });
    assert_eq!(h.state.active_run(other).map(|run| run.id), Some(RunId(8)));
    h.send(Event::CancelObserved {
        run: RUN,
        cause: CancelCause::TriageApplied,
    });
    assert!(h.state.active_run(ISSUE).is_none());
    h.send(Event::Claim {
        run: RunId(9),
        issue: ISSUE,
        base_sha: sha("b"),
        at: Timestamp(3_000),
        plans: true,
    });
    assert_eq!(h.state.active_run(ISSUE).map(|run| run.id), Some(RunId(9)));
    assert_eq!(h.state.runs.len(), 3);
}

#[test]
fn the_pipeline_runs_to_human_review_and_the_human_merges() {
    let mut h = Harness::planning(MergeStrategy::Human);
    assert_eq!(
        started(h.end(ActivityOutcome::Succeeded)),
        [Stage::Implement]
    );
    assert_eq!(started(h.end(ActivityOutcome::Succeeded)), [Stage::Capture]);
    assert_eq!(
        started(h.end(ActivityOutcome::Captured(sha("c1")))),
        [Stage::Integrity]
    );
    assert_eq!(h.run().candidate, Some(sha("c1")));
    assert_eq!(started(h.end(ActivityOutcome::Flagged)), [Stage::Verify]);
    let publish = h.end(ActivityOutcome::Succeeded).to_vec();
    assert_eq!(
        writes(&publish),
        [Write::Push {
            candidate: sha("c1")
        }]
    );
    assert_eq!(
        h.run().queued,
        [
            Write::FileFollowUps,
            Write::UpsertPullRequest,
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
            }
        ]
    );
    assert_eq!(h.run().stage, Stage::Publish);
    assert!(h.complete_writes().is_empty());
    assert_eq!(h.run().stage, Stage::Ci);
    assert_eq!(
        h.run().rest,
        None,
        "the daemon waits at ci, and rests nowhere"
    );
    assert_eq!(h.run().head, Some(sha("c1")));
    assert!(h.run().pushed.contains(&sha("c1")));
    assert!(h.run().pull_request);
    assert_eq!(started(h.checks(CiConclusion::Green)), [Stage::Review]);
    let ready = h.end(ActivityOutcome::Succeeded).to_vec();
    // 5.5: the verdict completes `factory/review` first; 7.3: then the
    // manifest, the mark of ready, the label and the request.
    assert_eq!(
        writes(&ready),
        [Write::ReportCheck {
            check: FactoryCheck::Review,
            head: sha("c1")
        }]
    );
    assert_eq!(
        h.run().queued,
        [
            Write::UpsertPullRequest,
            Write::MarkReady,
            Write::SetState(PublicState::InReview),
            Write::RequestReview
        ]
    );
    assert_eq!(h.run().stage, Stage::Ready);
    assert!(h.complete_writes().is_empty());
    assert_eq!(h.run().stage, Stage::HumanReview);

    // Under `human` a valid approval is recorded and merges nothing.
    assert!(
        h.review(operator(), sha("c1"), ReviewVerdict::Approved)
            .is_empty()
    );
    let approval = h.run().approval.clone().expect("an approval");
    assert_eq!(
        (approval.by.as_str(), approval.commit),
        ("operator", sha("c1"))
    );
    assert_eq!(h.run().stage, Stage::HumanReview);

    let done = h.send(Event::PullRequestMerged { run: RUN }).to_vec();
    assert_eq!(writes(&done), [Write::UpdateStatusComment]);
    assert_eq!(h.run().stage, Stage::Done);
    assert_eq!(h.run().status, RunStatus::Done);
    assert!(h.run().is_terminal());
}

#[test]
fn under_factory_serial_a_valid_approval_merges_the_head() {
    let mut h = Harness::in_human_review(MergeStrategy::FactorySerial);
    let effects = h
        .review(operator(), sha("c1"), ReviewVerdict::Approved)
        .to_vec();
    assert_eq!(writes(&effects), [Write::Merge { head: sha("c1") }]);
    assert_eq!(h.run().stage, Stage::Merge);
    let done = h.complete_writes();
    assert_eq!(writes(&done), [Write::UpdateStatusComment]);
    assert_eq!(h.run().status, RunStatus::Done);
}

#[test]
fn an_approval_that_does_not_count_merges_nothing() {
    let bot = Actor {
        kind: ActorKind::Bot,
        ..operator()
    };
    let reader = Actor {
        write_permission: false,
        ..operator()
    };
    let cases = [
        (bot, sha("c1"), ReviewVerdict::Approved),
        (reader, sha("c1"), ReviewVerdict::Approved),
        (operator(), sha("c0"), ReviewVerdict::Approved),
        (operator(), sha("c1"), ReviewVerdict::Commented),
    ];
    for (reviewer, commit, verdict) in cases {
        let mut h = Harness::in_human_review(MergeStrategy::FactorySerial);
        assert!(h.review(reviewer, commit, verdict).is_empty());
        assert_eq!(h.run().stage, Stage::HumanReview);
        assert_eq!(h.run().approval, None);
    }
}

#[test]
fn a_review_outside_human_review_is_ignored() {
    let mut h = Harness::planning(MergeStrategy::FactorySerial);
    h.end(ActivityOutcome::Succeeded);
    h.reach_ci("c1");
    h.ignored(Event::ReviewSubmitted {
        run: RUN,
        review: ReviewId(1),
        reviewer: operator(),
        commit: sha("c1"),
        verdict: ReviewVerdict::Approved,
    });
}

#[test]
fn a_review_starts_one_round_and_the_push_after_it_voids_the_approval() {
    let mut h = Harness::in_human_review(MergeStrategy::Human);
    h.review(operator(), sha("c1"), ReviewVerdict::Approved);
    assert!(h.run().approval.is_some());
    let event = Event::ReviewSubmitted {
        run: RUN,
        review: ReviewId(100),
        reviewer: operator(),
        commit: sha("c1"),
        verdict: ReviewVerdict::ChangesRequested,
    };
    let effects = h.send(event.clone()).to_vec();
    assert_eq!(writes(&effects), [Write::SetState(PublicState::InProgress)]);
    assert_eq!(started(&effects), [Stage::Implement]);
    assert_eq!(h.run().rounds.human, 1);
    assert_eq!(h.run().candidate, None);
    h.reach_ci("c2");
    assert_eq!(h.run().approval, None);
    assert_eq!(h.head(), sha("c2"));
    assert!(h.run().pushed.contains(&sha("c1")));
    h.reach_human_review();
    // The same review again starts no second round.
    h.ignored(event);
    assert_eq!(h.run().rounds.human, 1);
}

#[test]
fn verify_rounds_are_capped_at_three() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::Succeeded);
    for round in 1..=3 {
        h.end(ActivityOutcome::Succeeded);
        if round == 2 {
            // A rejected capture is a verify round too.
            assert_eq!(h.run().stage, Stage::Capture);
            let effects = h.end(ActivityOutcome::GateFailed).to_vec();
            assert!(writes(&effects).is_empty());
            assert_eq!(started(&effects), [Stage::Implement]);
        } else {
            h.end(ActivityOutcome::Captured(sha("c")));
            h.end(ActivityOutcome::Succeeded);
            assert_eq!(h.run().stage, Stage::Verify);
            let effects = h.end(ActivityOutcome::GateFailed).to_vec();
            assert_eq!(started(&effects), [Stage::Implement]);
        }
        assert_eq!(h.run().rounds.verify, round);
        assert_eq!(h.run().candidate, None);
    }
    h.end(ActivityOutcome::Succeeded);
    h.end(ActivityOutcome::Captured(sha("c")));
    h.end(ActivityOutcome::Succeeded);
    h.end(ActivityOutcome::GateFailed);
    h.assert_escalated(EscalationCategory::Verification);
    assert_eq!(h.run().rounds.verify, 3);
    assert_eq!(h.run().stage, Stage::Verify);
}

#[test]
fn ci_rounds_are_capped_at_two() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::Succeeded);
    for round in 1..=2 {
        h.reach_ci("c");
        let effects = h.checks(CiConclusion::Red).to_vec();
        assert_eq!(started(&effects), [Stage::Implement]);
        assert!(writes(&effects).is_empty());
        assert_eq!(h.run().rounds.ci, round);
    }
    h.reach_ci("c");
    h.checks(CiConclusion::Red);
    h.assert_escalated(EscalationCategory::Verification);
    assert_eq!(h.run().rounds.ci, 2);
}

#[test]
fn a_check_missing_at_the_timeout_escalates_with_no_ci_round() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::Succeeded);
    h.reach_ci("c");
    h.checks(CiConclusion::Missing);
    // VAL-8: not a CI round, and no return to `implement`.
    h.assert_escalated(EscalationCategory::Infrastructure);
    assert_eq!(h.run().rounds.ci, 0);
    assert_eq!(h.run().stage, Stage::Ci);
}

/// VAL-13: where `review` is skipped for the run, satisfied checks lead to
/// `ready`, which reports no verdict.
#[test]
fn satisfied_checks_where_review_is_skipped_lead_to_ready() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::Succeeded);
    h.reach_ci("c");
    let head = h.head();
    let effects = h
        .send(Event::ChecksConcluded {
            run: RUN,
            head,
            conclusion: CiConclusion::Green,
            review: false,
        })
        .to_vec();
    assert!(started(&effects).is_empty(), "{effects:?}");
    assert_eq!(h.run().stage, Stage::Ready);
    assert_eq!(writes(&effects), [Write::UpsertPullRequest]);
}

#[test]
fn review_rounds_are_capped_at_two() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::Succeeded);
    for round in 1..=2 {
        h.reach_ci("c");
        h.checks(CiConclusion::Green);
        let effects = h.end(ActivityOutcome::GateFailed).to_vec();
        assert_eq!(started(&effects), [Stage::Implement]);
        assert_eq!(h.run().rounds.review, round);
        // 5.5: the verdict completes `factory/review` as a failure.
        assert!(
            writes(&effects).iter().any(|write| matches!(
                write,
                Write::ReportCheck {
                    check: FactoryCheck::Review,
                    ..
                }
            )),
            "{effects:?}"
        );
    }
    h.reach_ci("c");
    h.checks(CiConclusion::Green);
    let effects = h.end(ActivityOutcome::GateFailed).to_vec();
    // 5.5: the head that failed the gate has its check completed, and then
    // the run escalates.
    assert_eq!(
        writes(&effects),
        [
            Write::ReportCheck {
                check: FactoryCheck::Review,
                head: sha("c")
            },
            Write::SetState(PublicState::NeedsHuman),
            Write::PostEscalation(EscalationCategory::Review),
        ]
    );
    assert_eq!(h.run().escalation, Some(EscalationCategory::Review));
    assert_eq!(h.run().rounds.review, 2);
}

#[test]
fn human_rounds_are_capped_at_three() {
    let mut h = Harness::in_human_review(MergeStrategy::Human);
    for round in 1..=3 {
        let head = h.head();
        h.review(operator(), head, ReviewVerdict::ChangesRequested);
        assert_eq!(h.run().rounds.human, round);
        h.reach_ci("c");
        h.reach_human_review();
    }
    let head = h.head();
    h.review(operator(), head, ReviewVerdict::ChangesRequested);
    h.assert_escalated(EscalationCategory::Review);
    assert_eq!(h.run().rounds.human, 3);
}

#[test]
fn changes_requested_by_someone_unauthorised_start_no_round() {
    let mut h = Harness::in_human_review(MergeStrategy::Human);
    let reader = Actor {
        write_permission: false,
        ..operator()
    };
    assert!(
        h.review(reader, sha("c1"), ReviewVerdict::ChangesRequested)
            .is_empty()
    );
    assert_eq!(h.run().rounds.human, 0);
    assert_eq!(h.run().stage, Stage::HumanReview);
}

#[test]
fn an_agent_failure_restarts_the_stage_once_with_a_new_id() {
    let mut h = Harness::planning(MergeStrategy::Human);
    let first = h.activity();
    let effects = h.end(ActivityOutcome::Failed).to_vec();
    let second = h.activity();
    assert_ne!(first, second);
    assert_eq!(
        effects,
        [Effect::StartActivity {
            id: second,
            stage: Stage::Plan
        }]
    );
    assert_eq!(h.run().restarts, 1);
    // The restart is counted per stage: implement may restart once too.
    h.end(ActivityOutcome::Succeeded);
    assert_eq!(h.run().restarts, 0);
    assert_eq!(started(h.end(ActivityOutcome::Failed)), [Stage::Implement]);
    h.end(ActivityOutcome::Failed);
    h.assert_escalated(EscalationCategory::Verification);
    assert_eq!(h.run().stage, Stage::Implement);
}

#[test]
fn a_reviewer_failure_restarts_and_then_escalates() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::Succeeded);
    h.reach_ci("c1");
    h.checks(CiConclusion::Green);
    assert_eq!(started(h.end(ActivityOutcome::Failed)), [Stage::Review]);
    h.end(ActivityOutcome::Failed);
    h.assert_escalated(EscalationCategory::Verification);
}

#[test]
fn needs_human_from_an_agent_escalates_with_clarification() {
    for stage in [Stage::Plan, Stage::Implement] {
        let mut h = Harness::planning(MergeStrategy::Human);
        if stage == Stage::Implement {
            h.end(ActivityOutcome::Succeeded);
        }
        h.end(ActivityOutcome::NeedsHuman);
        h.assert_escalated(EscalationCategory::Clarification);
        assert_eq!(h.run().stage, stage);
    }
}

#[test]
fn a_capture_integrity_or_verify_that_cannot_run_escalates_with_infrastructure() {
    for stage in [Stage::Capture, Stage::Integrity, Stage::Verify] {
        let mut h = Harness::planning(MergeStrategy::Human);
        h.end(ActivityOutcome::Succeeded);
        h.end(ActivityOutcome::Succeeded);
        if stage != Stage::Capture {
            h.end(ActivityOutcome::Captured(sha("c1")));
        }
        if stage == Stage::Verify {
            h.end(ActivityOutcome::Succeeded);
        }
        assert_eq!(h.run().stage, stage);
        h.end(ActivityOutcome::Failed);
        h.assert_escalated(EscalationCategory::Infrastructure);
    }
}

#[test]
fn an_outcome_that_the_stage_cannot_have_is_ignored() {
    let mut h = Harness::planning(MergeStrategy::Human);
    let activity = h.activity();
    for outcome in [
        ActivityOutcome::Captured(sha("c")),
        ActivityOutcome::GateFailed,
    ] {
        h.ignored(Event::ActivityEnded {
            activity,
            outcome,
            chain_digest: None,
        });
    }
    h.end(ActivityOutcome::Succeeded);
    h.end(ActivityOutcome::Succeeded);
    let activity = h.activity();
    for outcome in [ActivityOutcome::Succeeded, ActivityOutcome::NeedsHuman] {
        h.ignored(Event::ActivityEnded {
            activity,
            outcome,
            chain_digest: None,
        });
    }
}

#[test]
fn the_third_abandoned_activity_of_a_stage_escalates() {
    let mut h = Harness::planning(MergeStrategy::Human);
    for abandoned in 1..=2 {
        let activity = h.activity();
        let effects = h.send(Event::ActivityAbandoned { activity }).to_vec();
        assert_eq!(started(&effects), [Stage::Plan]);
        assert_ne!(h.activity(), activity);
        assert_eq!(h.run().abandoned, abandoned);
    }
    // A new stage counts anew.
    h.end(ActivityOutcome::Succeeded);
    assert_eq!(h.run().abandoned, 0);
    for _ in 1..=2 {
        let activity = h.activity();
        h.send(Event::ActivityAbandoned { activity });
    }
    let activity = h.activity();
    h.send(Event::ActivityAbandoned { activity });
    h.assert_escalated(EscalationCategory::Infrastructure);
    assert_eq!(h.run().abandoned, 3);
}

#[test]
fn a_failed_write_escalates_with_infrastructure() {
    let mut h = Harness::new(MergeStrategy::Human);
    h.claim();
    let first = h.run().awaiting.expect("a write");
    h.send(Event::WriteCompleted {
        effect: first,
        outcome: WriteOutcome::Failed,
    });
    h.assert_escalated(EscalationCategory::Infrastructure);
    assert_eq!(h.run().stage, Stage::Claim);
}

#[test]
fn an_escalated_run_ignores_its_pipeline_events() {
    let mut h = Harness::in_human_review(MergeStrategy::FactorySerial);
    let head = h.head();
    // Exceed the human cap to escalate in `human_review`.
    let caps = RoundCaps {
        human: 0,
        ..RoundCaps::default()
    };
    h.state.config.caps = caps;
    h.review(operator(), head.clone(), ReviewVerdict::ChangesRequested);
    h.assert_escalated(EscalationCategory::Review);
    h.ignored(Event::ReviewSubmitted {
        run: RUN,
        review: ReviewId(999),
        reviewer: operator(),
        commit: head.clone(),
        verdict: ReviewVerdict::Approved,
    });
    h.ignored(Event::ChecksConcluded {
        run: RUN,
        head,
        conclusion: CiConclusion::Red,
        review: true,
    });
    h.ignored(Event::WriteCompleted {
        effect: EffectId { run: RUN, seq: 0 },
        outcome: WriteOutcome::Succeeded,
    });
}

#[test]
fn an_escalated_run_takes_its_merge() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::Succeeded);
    h.reach_ci("c1");
    h.checks(CiConclusion::Green);
    h.end(ActivityOutcome::NeedsHuman);
    let effects = h.send(Event::PullRequestMerged { run: RUN }).to_vec();
    assert_eq!(writes(&effects), [Write::UpdateStatusComment]);
    assert_eq!(h.run().escalation, None);
    assert_eq!(h.run().status, RunStatus::Done);
}

#[test]
fn a_merge_interrupts_a_live_activity() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::Succeeded);
    h.reach_ci("c1");
    h.checks(CiConclusion::Green);
    let activity = h.activity();
    let effects = h.send(Event::PullRequestMerged { run: RUN }).to_vec();
    assert_eq!(effects[0], Effect::InterruptActivity { id: activity });
    assert_eq!(h.run().activity, None);
    assert_eq!(h.run().stage, Stage::Done);
}

#[test]
fn a_merge_clears_the_awaited_writes_of_the_stage() {
    let mut h = Harness::in_human_review(MergeStrategy::Human);
    let head = h.head();
    h.review(operator(), head, ReviewVerdict::ChangesRequested);
    h.end(ActivityOutcome::Succeeded);
    h.end(ActivityOutcome::Captured(sha("c2")));
    h.end(ActivityOutcome::Succeeded);
    h.end(ActivityOutcome::Succeeded);
    assert_eq!(h.run().stage, Stage::Publish);
    h.send(Event::PullRequestMerged { run: RUN });
    assert_eq!(h.run().awaiting, None);
    assert!(h.run().queued.is_empty());
    assert_eq!(h.run().status, RunStatus::Done);
}

#[test]
fn a_merge_without_a_pull_request_is_ignored() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.ignored(Event::PullRequestMerged { run: RUN });
}

#[test]
fn a_cancel_interrupts_the_activity_and_closes_the_pull_request() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::Succeeded);
    h.reach_ci("c1");
    h.checks(CiConclusion::Green);
    let activity = h.activity();
    let effects = h
        .send(Event::CancelObserved {
            run: RUN,
            cause: CancelCause::IssueClosed,
        })
        .to_vec();
    assert_eq!(effects[0], Effect::InterruptActivity { id: activity });
    assert_eq!(writes(&effects), [Write::ClosePullRequest]);
    assert_eq!(h.run().status, RunStatus::Cancelled);
    assert_eq!(h.run().activity, None);
}

#[test]
fn a_cancel_before_a_pull_request_closes_none() {
    let mut h = Harness::new(MergeStrategy::Human);
    h.claim();
    assert!(
        h.send(Event::CancelObserved {
            run: RUN,
            cause: CancelCause::TriageApplied,
        })
        .is_empty()
    );
    assert_eq!(h.run().status, RunStatus::Cancelled);
    assert_eq!(h.run().awaiting, None);
}

#[test]
fn an_escalated_run_can_be_cancelled() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::NeedsHuman);
    h.send(Event::CancelObserved {
        run: RUN,
        cause: CancelCause::TriageApplied,
    });
    assert_eq!(h.run().status, RunStatus::Cancelled);
}

#[test]
fn a_terminal_run_ignores_every_event() {
    let mut h = Harness::in_human_review(MergeStrategy::Human);
    h.send(Event::PullRequestMerged { run: RUN });
    let head = h.head();
    h.ignored(Event::PullRequestMerged { run: RUN });
    h.ignored(Event::CancelObserved {
        run: RUN,
        cause: CancelCause::IssueClosed,
    });
    h.ignored(Event::ReviewSubmitted {
        run: RUN,
        review: ReviewId(50),
        reviewer: operator(),
        commit: head,
        verdict: ReviewVerdict::ChangesRequested,
    });
}

#[test]
fn stale_and_unknown_events_are_ignored() {
    let mut h = Harness::planning(MergeStrategy::Human);
    let old = h.activity();
    h.end(ActivityOutcome::Failed);
    // The activity that the restart replaced.
    h.ignored(Event::ActivityEnded {
        activity: old,
        outcome: ActivityOutcome::Succeeded,
        chain_digest: None,
    });
    h.ignored(Event::ActivityAbandoned { activity: old });
    h.ignored(Event::ActivityStarted {
        activity: h.activity(),
    });
    // A write that was applied already.
    h.ignored(Event::WriteCompleted {
        effect: EffectId { run: RUN, seq: 0 },
        outcome: WriteOutcome::Failed,
    });
    // Checks outside `ci`.
    h.ignored(Event::ChecksConcluded {
        run: RUN,
        head: sha("base"),
        conclusion: CiConclusion::Red,
        review: true,
    });
    // Events of a run that does not exist.
    let ghost = RunId(99);
    for event in [
        Event::WriteCompleted {
            effect: EffectId { run: ghost, seq: 0 },
            outcome: WriteOutcome::Succeeded,
        },
        Event::ActivityEnded {
            activity: ActivityId { run: ghost, seq: 0 },
            outcome: ActivityOutcome::Succeeded,
            chain_digest: None,
        },
        Event::ActivityAbandoned {
            activity: ActivityId { run: ghost, seq: 0 },
        },
        Event::ChecksConcluded {
            run: ghost,
            head: sha("c"),
            conclusion: CiConclusion::Green,
            review: true,
        },
        Event::ReviewSubmitted {
            run: ghost,
            review: ReviewId(1),
            reviewer: operator(),
            commit: sha("c"),
            verdict: ReviewVerdict::Approved,
        },
        Event::PullRequestMerged { run: ghost },
        Event::CancelObserved {
            run: ghost,
            cause: CancelCause::IssueClosed,
        },
    ] {
        h.ignored(event);
    }
}

#[test]
fn checks_on_a_head_that_is_not_the_runs_are_ignored() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::Succeeded);
    h.reach_ci("c1");
    h.ignored(Event::ChecksConcluded {
        run: RUN,
        head: sha("c0"),
        conclusion: CiConclusion::Red,
        review: true,
    });
}

#[test]
fn an_integrity_fail_is_a_verify_round_and_a_flag_goes_on() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::Succeeded);
    h.end(ActivityOutcome::Succeeded);
    h.end(ActivityOutcome::Captured(sha("c1")));
    assert_eq!(h.run().stage, Stage::Integrity);
    assert_eq!(
        started(h.end(ActivityOutcome::GateFailed)),
        [Stage::Implement]
    );
    assert_eq!(h.run().rounds.verify, 1);
    assert_eq!(h.run().candidate, None);
    h.end(ActivityOutcome::Succeeded);
    h.end(ActivityOutcome::Captured(sha("c2")));
    assert_eq!(started(h.end(ActivityOutcome::Flagged)), [Stage::Verify]);
}

#[test]
fn a_hit_or_a_workflow_change_escalates_with_policy_denial() {
    for outcome in [ActivityOutcome::Hit, ActivityOutcome::WorkflowChange] {
        let mut h = Harness::planning(MergeStrategy::Human);
        h.end(ActivityOutcome::Succeeded);
        h.end(ActivityOutcome::Succeeded);
        h.end(ActivityOutcome::Captured(sha("c1")));
        let hit = outcome == ActivityOutcome::Hit;
        h.end(outcome);
        h.assert_escalated(EscalationCategory::PolicyDenial);
        assert_eq!(h.run().hit, hit);
    }
}

#[test]
fn a_session_that_changed_nothing_escalates_with_verification() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::Succeeded);
    h.end(ActivityOutcome::Succeeded);
    h.end(ActivityOutcome::Unchanged);
    h.assert_escalated(EscalationCategory::Verification);
}

#[test]
fn a_stall_or_a_loop_restarts_once_and_a_limit_escalates_with_budget() {
    for outcome in [ActivityOutcome::Stalled, ActivityOutcome::Looped] {
        let mut h = Harness::planning(MergeStrategy::Human);
        assert_eq!(started(h.end(outcome.clone())), [Stage::Plan]);
        h.end(outcome);
        h.assert_escalated(EscalationCategory::Infrastructure);
    }
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::LimitReached);
    h.assert_escalated(EscalationCategory::Budget);
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::SetupFailed);
    h.assert_escalated(EscalationCategory::Infrastructure);
}

#[test]
fn a_foreign_ref_cancels_the_claim_and_escalates_with_policy_denial() {
    let mut h = Harness::new(MergeStrategy::Human);
    h.claim();
    let effects = h
        .send(Event::WriteCompleted {
            effect: EffectId { run: RUN, seq: 0 },
            outcome: WriteOutcome::ForeignRef,
        })
        .to_vec();
    assert_eq!(
        writes(&effects),
        [
            Write::SetState(PublicState::NeedsHuman),
            Write::PostEscalation(EscalationCategory::PolicyDenial)
        ]
    );
    assert_eq!(h.run().status, RunStatus::Cancelled);
    assert!(h.run().queued.is_empty());
}

#[test]
fn the_start_of_sf_run_is_no_event_of_the_daemon() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.end(ActivityOutcome::NeedsHuman);
    h.ignored(Event::Resume {
        run: RUN,
        observed: vec![Observation::IssueClosed],
    });
}

#[test]
fn what_a_session_reports_before_its_end_changes_no_state() {
    let mut h = Harness::planning(MergeStrategy::Human);
    let activity = h.activity();
    for event in [
        Event::UsageBatch {
            activity,
            batch: UsageBatch::default(),
        },
        Event::LimitReached {
            activity,
            limit: Limit::Turns,
        },
        Event::LoopDetected { activity },
        Event::Stalled { activity },
    ] {
        h.ignored(event);
    }
}

#[test]
fn each_stage_has_its_name_of_7_3() {
    use factory_core::engine::Stage;
    let names = [
        (Stage::Claim, "claim"),
        (Stage::Plan, "plan"),
        (Stage::PlanGate, "plan_gate"),
        (Stage::AuthorTests, "author_tests"),
        (Stage::Implement, "implement"),
        (Stage::Capture, "capture"),
        (Stage::Integrity, "integrity"),
        (Stage::Verify, "verify"),
        (Stage::Publish, "publish"),
        (Stage::Ci, "ci"),
        (Stage::Review, "review"),
        (Stage::Ready, "ready"),
        (Stage::HumanReview, "human_review"),
        (Stage::Merge, "merge"),
        (Stage::Done, "done"),
        (Stage::Decompose, "decompose"),
        (Stage::AwaitChildren, "await_children"),
    ];
    for (stage, name) in names {
        assert_eq!(stage.name(), name);
    }
}

#[test]
fn each_write_and_each_outcome_of_a_write_has_the_name_the_journal_records() {
    let sha = Sha("1".repeat(40));
    let writes = [
        (
            Write::CreateBranch {
                base_sha: sha.clone(),
            },
            "create_branch",
        ),
        (Write::SetState(PublicState::InProgress), "set_state"),
        (Write::RemoveReady, "remove_ready"),
        (Write::RemoveState, "remove_state"),
        (Write::CreateStatusComment, "create_status_comment"),
        (Write::UpdateStatusComment, "update_status_comment"),
        (
            Write::PostEscalation(EscalationCategory::Infrastructure),
            "post_escalation",
        ),
        (
            Write::Push {
                candidate: sha.clone(),
            },
            "push",
        ),
        (
            Write::ReportCheck {
                check: FactoryCheck::Verify,
                head: sha.clone(),
            },
            "report_check",
        ),
        (Write::FileFollowUps, "file_follow_ups"),
        (Write::UpsertPullRequest, "upsert_pull_request"),
        (Write::MarkReady, "mark_ready"),
        (Write::RequestReview, "request_review"),
        (Write::Merge { head: sha }, "merge"),
        (Write::ClosePullRequest, "close_pull_request"),
    ];
    for (write, name) in writes {
        assert_eq!(write.name(), name);
    }
    let outcomes = [
        (WriteOutcome::Succeeded, "succeeded"),
        (WriteOutcome::Failed, "failed"),
        (WriteOutcome::ForeignRef, "foreign_ref"),
        (WriteOutcome::ForeignCommit, "foreign_commit"),
        (WriteOutcome::Hit, "hit"),
    ];
    for (outcome, name) in outcomes {
        assert_eq!(outcome.name(), name);
    }
}

/// 7.3, "Slots": a run holds a slot from `claim` through `review`, `ci`
/// and `ready` among them, and releases it at the plan gate, in
/// `human_review` and after it, and in `await_children`.
#[test]
fn a_run_holds_a_slot_from_claim_through_review() {
    let holding = [
        Stage::Claim,
        Stage::Plan,
        Stage::AuthorTests,
        Stage::Implement,
        Stage::Capture,
        Stage::Integrity,
        Stage::Verify,
        Stage::Publish,
        Stage::Ci,
        Stage::Review,
        Stage::Ready,
        Stage::Decompose,
    ];
    let releasing = [
        Stage::PlanGate,
        Stage::HumanReview,
        Stage::Merge,
        Stage::Done,
        Stage::AwaitChildren,
    ];
    for stage in holding {
        assert!(stage.holds_slot(), "{}", stage.name());
    }
    for stage in releasing {
        assert!(!stage.holds_slot(), "{}", stage.name());
    }
}

/// BUD-2: the stages that run an agent session, which a daily limit holds
/// back, and those that the host runs alone, which go on (7.3, 7.4).
#[test]
fn a_session_is_run_by_plan_author_tests_implement_and_review_alone() {
    let sessions = [
        Stage::Plan,
        Stage::AuthorTests,
        Stage::Implement,
        Stage::Review,
    ];
    let host = [
        Stage::Claim,
        Stage::PlanGate,
        Stage::Capture,
        Stage::Integrity,
        Stage::Verify,
        Stage::Publish,
        Stage::Ci,
        Stage::Ready,
        Stage::HumanReview,
        Stage::Merge,
        Stage::Done,
        Stage::Decompose,
        Stage::AwaitChildren,
    ];
    for stage in sessions {
        assert!(stage.runs_session(), "{}", stage.name());
    }
    for stage in host {
        assert!(!stage.runs_session(), "{}", stage.name());
    }
}

/// 8.3, the review queue: a run awaits human review from `ready`, in which
/// its pull request is marked ready, through `human_review` and `merge`,
/// and while a human round or a base update takes it back through the
/// pipeline; before its first `ready` it awaits none, whatever its other
/// rounds. A run on hold or in `needs-human` keeps its stage, so its stage
/// and rounds say it too.
#[test]
fn a_run_awaits_human_review_from_ready_until_it_ends() {
    let before = [
        Stage::Claim,
        Stage::Plan,
        Stage::PlanGate,
        Stage::AuthorTests,
        Stage::Implement,
        Stage::Capture,
        Stage::Integrity,
        Stage::Verify,
        Stage::Publish,
        Stage::Ci,
        Stage::Review,
        Stage::Decompose,
        Stage::AwaitChildren,
    ];
    let after = [Stage::Ready, Stage::HumanReview, Stage::Merge];
    let gate = Rounds {
        verify: 2,
        ci: 1,
        review: 1,
        ..Rounds::default()
    };
    for stage in before {
        assert!(
            !stage.awaits_human_review(&Rounds::default()),
            "{}",
            stage.name()
        );
        assert!(!stage.awaits_human_review(&gate), "{}", stage.name());
    }
    for stage in after {
        assert!(
            stage.awaits_human_review(&Rounds::default()),
            "{}",
            stage.name()
        );
    }
    // A human round (PR-1) or a base update (12.4) took it back.
    let human = Rounds {
        human: 1,
        ..Rounds::default()
    };
    let conflict = Rounds {
        merge_conflict: 1,
        ..Rounds::default()
    };
    for stage in before {
        assert!(stage.awaits_human_review(&human), "{}", stage.name());
        assert!(stage.awaits_human_review(&conflict), "{}", stage.name());
    }
    assert!(!Stage::Done.awaits_human_review(&human));
}

fn transient(at: u64, jitter: u32, not_before: Option<u64>, failed_before: u32) -> Event {
    Event::TransientFailed {
        run: RUN,
        at: Timestamp(at),
        jitter: Jitter(jitter),
        not_before: not_before.map(Timestamp),
        failed_before,
    }
}

/// 8.6: the wait of the backoff goes on from the gateway's own attempts,
/// 32 s doubled and capped at 5 minutes, of which the second half is
/// spread by the jitter.
#[test]
fn the_backoff_doubles_from_32_s_to_5_minutes_with_jitter() {
    let seconds: Vec<u64> = (1..=7)
        .map(|failures| backoff_ms(failures, Jitter(999_999)) / 1_000)
        .collect();
    assert_eq!(seconds, [31, 63, 127, 255, 299, 299, 299]);
    assert_eq!(backoff_ms(1, Jitter(0)), 16_000);
    assert_eq!(backoff_ms(1, Jitter(500_000)), 24_000);
    assert_eq!(backoff_ms(40, Jitter(0)), 150_000);
    assert_eq!(Jitter::of(0.5), Jitter(500_000));
    assert_eq!(Jitter::of(1.0), Jitter(999_999));
    assert_eq!(Jitter::of(-1.0), Jitter(0));
}

/// 8.6: a Transient failure arms the backoff and changes nothing else of
/// the run: no round, no failure, the same stage, nothing asked for. A
/// second one waits longer, and the time fires the backoff only once it
/// passed, which keeps the count.
#[test]
fn a_transient_failure_arms_a_backoff_and_the_time_fires_it() {
    let mut h = Harness::planning(MergeStrategy::Human);
    let before = h.run().clone();
    assert!(h.send(transient(10_000, 0, None, 0)).is_empty());
    let mut expected = before.clone();
    expected.backoff = Some(Backoff {
        failures: 1,
        until: Some(Timestamp(26_000)),
    });
    assert_eq!(h.run(), &expected);
    h.ignored(Event::TimerFired {
        run: RUN,
        at: Timestamp(25_999),
    });
    assert!(
        h.send(Event::TimerFired {
            run: RUN,
            at: Timestamp(26_000),
        })
        .is_empty()
    );
    assert_eq!(
        h.run().backoff,
        Some(Backoff {
            failures: 1,
            until: None
        })
    );
    h.send(transient(30_000, 0, None, 0));
    assert_eq!(
        h.run().backoff,
        Some(Backoff {
            failures: 2,
            until: Some(Timestamp(62_000)),
        })
    );
    assert_eq!(h.run().rounds, before.rounds);
    assert_eq!(h.run().stage, before.stage);
}

/// 8.6, 18.1: the count of a write's own failures that the outbox kept
/// goes on, and a rate limit is waited for to its end.
#[test]
fn a_backoff_counts_on_from_the_write_and_waits_for_a_rate_limit() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.send(transient(0, 0, None, 2));
    assert_eq!(h.run().backoff.map(|backoff| backoff.failures), Some(3));
    assert_eq!(
        h.run().backoff.and_then(|backoff| backoff.until),
        Some(Timestamp(64_000))
    );
    h.send(transient(0, 0, Some(1_000_000), 0));
    assert_eq!(
        h.run().backoff.and_then(|backoff| backoff.until),
        Some(Timestamp(1_000_000))
    );
}

/// 8.6: the backoff is of the step that failed. A run that moves to
/// another stage made it, and the backoff ends; a terminal run makes no
/// call, and none is armed.
#[test]
fn a_run_that_moves_on_ends_its_backoff_and_a_terminal_run_arms_none() {
    let mut h = Harness::planning(MergeStrategy::Human);
    h.send(transient(0, 0, None, 0));
    assert!(h.run().backoff.is_some());
    h.end(ActivityOutcome::Succeeded);
    assert_ne!(h.run().stage, Stage::Plan);
    assert_eq!(h.run().backoff, None);
    h.send(Event::CancelObserved {
        run: RUN,
        cause: CancelCause::IssueClosed,
    });
    h.complete_writes();
    assert!(h.run().is_terminal());
    h.ignored(transient(0, 0, None, 0));
}
