//! The mutations that wait in the serial queue of GH-13, and which of them
//! is sent next (GH-15). The gateway keeps one [`Waiting`], and sends what
//! [`Waiting::pop`] gives it, one at a time.
//!
//! - **Between runs (GH-15).** Of each run, only the earliest mutation that
//!   waits may go: the writes of one run are sent in the order in which they
//!   came, whatever their priority. A mutation that belongs to no run waits
//!   for none. Of those that may go, the one of the highest priority goes,
//!   and of one priority the one that came first.
//! - **A bounded wait (GH-15).** A mutation that has waited while
//!   [`AGED_AFTER`] others were sent goes before every one that came after
//!   it; of two such, the one that came first. A check run that the claims
//!   and merges of other runs keep passing is so sent at last.
//! - **The supersede (GH-13).** A write that names its [`Object`], a comment
//!   or a check run, supersedes the one of its run to the same object that
//!   waits: that
//!   one is no longer sent, and the newer one waits in its own place in the
//!   order of its run, with the time that the older one has waited. The
//!   older one's [`Supersede::absorb`] hands what it carried to the newer one.

use factory_core::engine::RunId;

use crate::gateway::Priority;

/// How many mutations are sent while one waits, at most, before it goes
/// before every one that came after it (GH-15) *(tunable)*. With the spacing
/// of GH-13 it is half a minute at least.
pub const AGED_AFTER: u64 = 30;

/// The object that a write to a comment or to a check run writes whole, so
/// that a newer write to it supersedes one that waits (GH-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Object {
    /// A comment: the status comment of 5.4, edited.
    Comment,
    /// A check run of the factory's own (5.5), updated.
    CheckRun,
}

/// What the queue reads of a mutation: its run, its priority (GH-15) and the
/// object that it writes whole, by its kind and the path of the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mutation {
    /// The run, or `None` for a mutation that belongs to none.
    pub run: Option<RunId>,
    /// The priority.
    pub priority: Priority,
    /// The object that a newer write supersedes it for, where there is one.
    pub object: Option<(Object, String)>,
}

/// What a waiting mutation carries for its sender, which a newer write that
/// supersedes it takes over.
pub trait Supersede {
    /// Takes what `older`, which `self` supersedes, carried.
    fn absorb(&mut self, older: Self);
}

/// Where a mutation that may go stands, first to last: those that waited
/// long by the count of sends when they came, and then the others by
/// priority. Of one rank, the first in the queue goes, which is the one
/// that came first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Aged { since: u64 },
    Fresh(Priority),
}

/// One mutation that waits.
#[derive(Debug)]
struct Slot<T> {
    mutation: Mutation,
    /// How many mutations had been sent when it, or the first of the writes
    /// that it superseded, arrived.
    since: u64,
    payload: T,
}

/// The mutations that wait, in the order in which they came.
#[derive(Debug)]
pub struct Waiting<T> {
    slots: Vec<Slot<T>>,
    sent: u64,
}

impl<T> Default for Waiting<T> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            sent: 0,
        }
    }
}

impl<T: Supersede> Waiting<T> {
    /// Puts `mutation` in the queue with `payload`, in the place of the
    /// write to the same object that waits, where there is one.
    pub fn push(&mut self, mutation: Mutation, mut payload: T) {
        let mut since = self.sent;
        if mutation.object.is_some()
            && let Some(position) = self.slots.iter().position(|slot| {
                slot.mutation.object == mutation.object && slot.mutation.run == mutation.run
            })
        {
            let older = self.slots.remove(position);
            since = older.since;
            payload.absorb(older.payload);
        }
        self.slots.push(Slot {
            mutation,
            since,
            payload,
        });
    }

    /// The mutation to send next, taken from the queue, or `None` where none
    /// waits. It counts as sent once [`Waiting::sent`] says so: one that
    /// nobody waits for any longer is not sent, and ages no other.
    pub fn pop(&mut self) -> Option<T> {
        let mut runs = Vec::new();
        let mut best: Option<(usize, Rank)> = None;
        for (index, slot) in self.slots.iter().enumerate() {
            if let Some(run) = slot.mutation.run {
                if runs.contains(&run) {
                    continue;
                }
                runs.push(run);
            }
            let waited = self.sent - slot.since;
            let rank = if waited >= AGED_AFTER {
                Rank::Aged { since: slot.since }
            } else {
                Rank::Fresh(slot.mutation.priority)
            };
            if best.is_none_or(|(_, held)| rank < held) {
                best = Some((index, rank));
            }
        }
        let (index, _) = best?;
        Some(self.slots.remove(index).payload)
    }

    /// Counts a mutation that [`Waiting::pop`] gave as sent, for the wait of
    /// those that still wait (GH-15).
    pub fn sent(&mut self) {
        self.sent += 1;
    }

    /// How many mutations wait.
    #[must_use]
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Whether none waits.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
}
