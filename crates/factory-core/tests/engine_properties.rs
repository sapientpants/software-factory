//! Property tests of the engine over event sequences, for the invariants of
//! SPEC 3.1 that the row "Engine" of 19.4 lists: one active run per issue,
//! round caps respected, no merge effect without a valid approval, and a
//! duplicated or re-delivered result event leaves the state unchanged. The
//! sequences run in both modes. The caps hold in `Mode::Daemon`; in
//! `Mode::Foreground` no cap is enforced, and the properties of 8.8 hold
//! instead: the engine starts no round and escalates nothing, a run that a
//! hit stopped starts no stage, a run at `ci` asks for no stage, and a
//! return moves one counter once (ORCH-10 to ORCH-12, SEC-13).
//!
//! The walk itself is `engine_walk`, which the store's round trip of the
//! `runs` row shares.

mod engine_walk;

use engine_walk::{Action, Driver, action, mode, strategy};
use factory_core::engine::{MergeStrategy, Mode, Rest, RunStatus, Stage};
use proptest::prelude::*;
use proptest::sample::Index;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Every invariant of the row "Engine" of 19.4 holds after every step of
    /// a sequence.
    #[test]
    fn the_invariants_hold_over_event_sequences(
        merge_strategy in strategy(),
        mode in mode(),
        actions in prop::collection::vec(action(), 1..300),
    ) {
        let mut driver = Driver::new(merge_strategy, mode);
        for action in &actions {
            driver.apply(action)?;
        }
    }

    /// A result event delivered again later, after other events, leaves the
    /// state unchanged wherever in the sequence it comes.
    #[test]
    fn a_result_delivered_again_later_changes_nothing(
        merge_strategy in strategy(),
        mode in mode(),
        actions in prop::collection::vec(action(), 1..200),
        picks in prop::collection::vec(any::<Index>(), 1..20),
    ) {
        let mut driver = Driver::new(merge_strategy, mode);
        for action in &actions {
            driver.apply(action)?;
        }
        for pick in &picks {
            driver.apply(&Action::Redeliver(*pick))?;
        }
    }
}

/// The generated sequences reach the end of the pipeline: without it the
/// merge property would hold for want of a merge.
#[test]
fn generated_sequences_reach_a_merge() {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;

    let mut runner = TestRunner::deterministic();
    let sequences = prop::collection::vec(action(), 300);
    let mut merges = 0;
    for _ in 0..200 {
        let actions = sequences
            .new_tree(&mut runner)
            .expect("a sequence")
            .current();
        let mut driver = Driver::new(MergeStrategy::FactorySerial, Mode::Daemon);
        for action in &actions {
            driver.apply(action).expect("the properties hold");
        }
        merges += driver
            .state
            .runs
            .values()
            .filter(|run| run.stage == Stage::Done && run.approval.is_some())
            .count();
    }
    // 80 runs merged in the 200 sequences when this was written.
    assert!(
        merges >= 20,
        "{merges} runs merged in 200 generated sequences"
    );
}

/// The generated foreground sequences reach `ci` and `human_review`, return to
/// `implement`, a human round among the returns, stop and record a hit: without them the properties of 8.8 would hold for
/// want of a case.
#[test]
fn generated_foreground_sequences_reach_each_rest() {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;

    let mut runner = TestRunner::deterministic();
    let sequences = prop::collection::vec(action(), 300);
    let (mut published, mut returned, mut stopped, mut hits, mut cancelled) = (0, 0, 0, 0, 0);
    let (mut ready, mut human) = (0, 0);
    for _ in 0..200 {
        let actions = sequences
            .new_tree(&mut runner)
            .expect("a sequence")
            .current();
        let mut driver = Driver::new(MergeStrategy::Human, Mode::Foreground);
        for action in &actions {
            driver.apply(action).expect("the properties hold");
            for run in driver.state.runs.values() {
                match run.rest {
                    Some(Rest::Returned) => returned += 1,
                    Some(Rest::Stopped(_)) => stopped += 1,
                    Some(Rest::InReview) => ready += 1,
                    _ => {}
                }
            }
        }
        for run in driver.state.runs.values() {
            published += usize::from(run.pull_request);
            hits += usize::from(run.hit);
            cancelled += usize::from(run.status == RunStatus::Cancelled);
            human += run.rounds.human;
        }
    }
    // 4 human rounds in the 200 sequences when this was written (ORCH-10).
    assert!(human >= 1, "no review started a round");
    assert!(
        published >= 20
            && ready >= 5
            && returned >= 20
            && stopped >= 20
            && hits >= 5
            && cancelled >= 5,
        "{published} published, {ready} ready, {returned} returned, {stopped} stopped, \
         {hits} hits, {cancelled} cancelled"
    );
}
