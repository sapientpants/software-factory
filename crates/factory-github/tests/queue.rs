//! Property tests of the ranking of the mutations that wait in the queue of
//! GH-13, over arrivals from several runs (19.4, row "GitHub"): the order of
//! GH-15 between runs, the order of arrival within one, that every mutation
//! is sent or superseded, and that nothing but a pending write to a comment
//! or a check run is superseded, by a newer write of its run to the same
//! object. A
//! mutation waits a bounded time: while it is the earliest of its run, no
//! more than [`AGED_AFTER`] mutations that came after it are sent before it.

use std::collections::BTreeMap;

use factory_core::engine::RunId;
use factory_github::gateway::Priority;
use factory_github::queue::{AGED_AFTER, Mutation, Object, Supersede, Waiting};
use proptest::prelude::*;

/// What a test puts in the queue: the id of each mutation that it stands
/// for, its own first and then those that it superseded.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ids(Vec<usize>);

impl Supersede for Ids {
    fn absorb(&mut self, older: Self) {
        self.0.extend(older.0);
    }
}

/// One arrival, or one send.
#[derive(Debug, Clone)]
enum Step {
    Arrive {
        run: Option<u128>,
        priority: Priority,
        object: Option<(Object, u8)>,
    },
    Send,
}

fn priority() -> impl Strategy<Value = Priority> {
    prop_oneof![
        Just(Priority::ClaimMerge),
        Just(Priority::Transition),
        Just(Priority::CheckRun),
    ]
}

fn object() -> impl Strategy<Value = Option<(Object, u8)>> {
    prop_oneof![
        3 => Just(None),
        1 => (prop_oneof![Just(Object::Comment), Just(Object::CheckRun)], 0..3_u8).prop_map(Some),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => (prop::option::weighted(0.85, 0..4_u128), priority(), object())
            .prop_map(|(run, priority, object)| Step::Arrive { run, priority, object }),
        2 => Just(Step::Send),
    ]
}

/// What the test knows of a mutation that arrived.
#[derive(Debug, Clone)]
struct Arrived {
    run: Option<u128>,
    priority: Priority,
    object: Option<(Object, u8)>,
    /// How many mutations had been sent when it, or the first of the writes
    /// that it superseded, arrived.
    since: u64,
}

/// The test's own account of the queue, kept from the arrivals and sends
/// alone, against which each send of the queue is held.
#[derive(Default)]
struct Model {
    arrived: Vec<Arrived>,
    /// The ids that wait, in the order they came.
    waiting: Vec<usize>,
    sent: u64,
    /// The ids sent, in order, and the ids that each superseded.
    sends: Vec<usize>,
    superseded: BTreeMap<usize, usize>,
    /// For each id that waits, how many mutations that came after it were
    /// sent while it was the earliest of its run.
    passed: BTreeMap<usize, u64>,
}

impl Model {
    fn path(object: (Object, u8)) -> String {
        format!("/repos/o/r/objects/{}", object.1)
    }

    fn arrive(&mut self, queue: &mut Waiting<Ids>, step: &Step) {
        let Step::Arrive {
            run,
            priority,
            object,
        } = step
        else {
            return;
        };
        let id = self.arrived.len();
        let mut since = self.sent;
        if let Some(object) = object
            && let Some(position) = self.waiting.iter().position(|older| {
                self.arrived[*older].object == Some(*object) && self.arrived[*older].run == *run
            })
        {
            let older = self.waiting.remove(position);
            since = self.arrived[older].since;
            self.passed.remove(&older);
        }
        self.arrived.push(Arrived {
            run: *run,
            priority: *priority,
            object: *object,
            since,
        });
        self.waiting.push(id);
        self.passed.insert(id, 0);
        let mutation = Mutation {
            run: run.map(RunId),
            priority: *priority,
            object: object.map(|object| (object.0, Self::path(object))),
        };
        queue.push(mutation, Ids(vec![id]));
    }

    /// Whether `id` is the earliest of its run that waits.
    fn is_head(&self, id: usize) -> bool {
        let run = self.arrived[id].run;
        run.is_none()
            || self
                .waiting
                .iter()
                .find(|other| self.arrived[**other].run == run)
                == Some(&id)
    }

    fn aged(&self, id: usize) -> bool {
        self.sent - self.arrived[id].since >= AGED_AFTER
    }

    fn send(&mut self, queue: &mut Waiting<Ids>) -> Result<(), TestCaseError> {
        let popped = queue.pop();
        let Some(Ids(ids)) = popped else {
            prop_assert!(
                self.waiting.is_empty(),
                "the queue gave nothing while some wait"
            );
            return Ok(());
        };
        let sent = ids[0];
        let heads: Vec<usize> = self
            .waiting
            .iter()
            .copied()
            .filter(|id| self.is_head(*id))
            .collect();
        prop_assert!(
            heads.contains(&sent),
            "{sent} is not the earliest of its run"
        );
        let it = &self.arrived[sent];
        let aged: Vec<usize> = heads.iter().copied().filter(|id| self.aged(*id)).collect();
        if aged.is_empty() {
            // GH-15: the highest priority that waits, and of one priority the
            // first that came.
            for other in &heads {
                let other_arrived = &self.arrived[*other];
                prop_assert!(
                    (it.priority, sent) <= (other_arrived.priority, *other),
                    "{sent} ({:?}) went before {other} ({:?})",
                    it.priority,
                    other_arrived.priority
                );
            }
        } else {
            // A mutation that waited while AGED_AFTER others were sent goes
            // before every one that came after it.
            prop_assert!(aged.contains(&sent));
            for other in &aged {
                prop_assert!((it.since, sent) <= (self.arrived[*other].since, *other));
            }
        }
        // Within a run, in the order they came.
        if let Some(run) = it.run {
            let earlier = self
                .sends
                .iter()
                .rev()
                .find(|id| self.arrived[**id].run == Some(run));
            if let Some(earlier) = earlier {
                prop_assert!(*earlier < sent);
            }
        }
        prop_assert!(*self.passed.get(&sent).unwrap_or(&0) <= AGED_AFTER);
        for superseded in &ids[1..] {
            prop_assert!(*superseded < sent);
            prop_assert!(self.arrived[*superseded].object.is_some());
            prop_assert_eq!(self.arrived[*superseded].object, it.object);
            prop_assert_eq!(self.arrived[*superseded].run, it.run);
            self.superseded.insert(*superseded, sent);
        }
        self.waiting.retain(|id| *id != sent);
        self.passed.remove(&sent);
        for head in heads {
            if head != sent && self.arrived[head].since < it.since {
                *self.passed.entry(head).or_default() += 1;
            }
        }
        self.sends.push(sent);
        self.sent += 1;
        queue.sent();
        Ok(())
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Each property of the ranking holds at each send, and once the queue
    /// is drained every mutation was sent or superseded, and each once.
    #[test]
    fn the_ranking_holds_over_arrivals_from_several_runs(
        steps in prop::collection::vec(step(), 1..400),
    ) {
        let mut queue = Waiting::default();
        let mut model = Model::default();
        for step in &steps {
            match step {
                Step::Arrive { .. } => model.arrive(&mut queue, step),
                Step::Send => model.send(&mut queue)?,
            }
            prop_assert_eq!(queue.len(), model.waiting.len());
        }
        for _ in 0..steps.len() {
            if queue.is_empty() {
                break;
            }
            model.send(&mut queue)?;
        }
        prop_assert!(queue.is_empty());
        prop_assert!(queue.pop().is_none());
        for id in 0..model.arrived.len() {
            let sent = model.sends.contains(&id);
            let superseded = model.superseded.contains_key(&id);
            prop_assert!(sent != superseded, "{id}: sent {sent}, superseded {superseded}");
        }
    }
}

/// A run's later mutation of the first priority waits for its earlier one of
/// the last, while another run's state transition goes first.
#[test]
fn priority_applies_between_runs_and_never_within_one() {
    let mut queue = Waiting::default();
    let of = |run: u128, priority| Mutation {
        run: Some(RunId(run)),
        priority,
        object: None,
    };
    queue.push(of(1, Priority::CheckRun), Ids(vec![0]));
    queue.push(of(1, Priority::ClaimMerge), Ids(vec![1]));
    queue.push(of(2, Priority::Transition), Ids(vec![2]));
    queue.push(of(3, Priority::ClaimMerge), Ids(vec![3]));
    let order: Vec<_> = std::iter::from_fn(|| {
        let next = queue.pop();
        queue.sent();
        next
    })
    .collect();
    assert_eq!(
        order,
        [Ids(vec![3]), Ids(vec![2]), Ids(vec![0]), Ids(vec![1])]
    );
}

/// A newer write to the same comment takes the older one's turn of aging
/// and its caller, and waits in its own place in the order of its run.
#[test]
fn a_newer_write_to_the_same_object_supersedes_the_one_that_waits() {
    let mut queue = Waiting::default();
    let comment = |run: u128| Mutation {
        run: Some(RunId(run)),
        priority: Priority::Transition,
        object: Some((Object::Comment, "/repos/o/r/issues/comments/9".to_owned())),
    };
    let label = Mutation {
        run: Some(RunId(1)),
        priority: Priority::Transition,
        object: None,
    };
    queue.push(comment(1), Ids(vec![0]));
    queue.push(label, Ids(vec![1]));
    queue.push(comment(1), Ids(vec![2]));
    assert_eq!(queue.len(), 2);
    assert_eq!(queue.pop(), Some(Ids(vec![1])));
    assert_eq!(queue.pop(), Some(Ids(vec![2, 0])));
    assert_eq!(queue.pop(), None);
}

/// A check run of one run, passed by a stream of claims of others, goes
/// once it has waited while [`AGED_AFTER`] others were sent.
#[test]
fn the_last_priority_waits_a_bounded_time() {
    let mut queue = Waiting::default();
    let claim = |run: u128| Mutation {
        run: Some(RunId(run)),
        priority: Priority::ClaimMerge,
        object: None,
    };
    queue.push(
        Mutation {
            run: Some(RunId(0)),
            priority: Priority::CheckRun,
            object: None,
        },
        Ids(vec![0]),
    );
    let mut sent = 0;
    for id in 1.. {
        queue.push(claim(id), Ids(vec![usize::try_from(id).unwrap()]));
        let next = queue.pop().unwrap();
        queue.sent();
        if next == Ids(vec![0]) {
            break;
        }
        sent += 1;
    }
    assert_eq!(sent, AGED_AFTER);
}
