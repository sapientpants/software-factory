//! The drives of the runs that the daemon advances beside each other, in
//! its one task (ORCH-2, INV-6), and the catch of a panic in the step of one
//! run (ORCH-5, 19.3).
//!
//! - **One task.** The daemon owns the state of every run in the task that
//!   runs it: no drive is spawned. Each drive is a future that this set
//!   holds and polls whenever the daemon awaits [`Flights::next`], so that
//!   the stage executions of different runs go on beside each other while
//!   the daemon ticks. A run has at most one drive in the set, and so at
//!   most one stage execution at a time (INV-6).
//! - **A panic.** Each poll of a drive, as of any step that [`caught`]
//!   wraps, runs under `catch_unwind`. A panic ends that future alone, with
//!   its message, and every other drive goes on (ORCH-5). What a panic left
//!   of the run is the store's, which recovers it as after a kill (8.4).

use std::collections::HashSet;
use std::future::{Future, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::task::Poll;

use factory_core::engine::RunId;

/// What one drive came to: `Err` with its message where it panicked.
pub(super) type Landed = Result<(), String>;

/// A drive, its panic caught.
type Flight<'f> = Pin<Box<dyn Future<Output = Landed> + 'f>>;

/// The drives that are in flight, each with its run and its issue as the
/// log names it.
#[derive(Default)]
pub(super) struct Flights<'f> {
    flights: Vec<(RunId, String, Flight<'f>)>,
}

impl<'f> Flights<'f> {
    /// The runs whose drive is in flight.
    pub(super) fn runs(&self) -> HashSet<RunId> {
        self.flights.iter().map(|(run, _, _)| *run).collect()
    }

    /// How many drives are in flight.
    pub(super) fn len(&self) -> usize {
        self.flights.len()
    }

    /// Whether no drive is in flight.
    pub(super) fn is_empty(&self) -> bool {
        self.flights.is_empty()
    }

    /// Puts `drive`, of the run `run` of the issue `target`, in flight, its
    /// panic caught. A run whose drive is in flight is given no second one
    /// (INV-6), and `drive` is then dropped unpolled.
    pub(super) fn launch(
        &mut self,
        run: RunId,
        target: String,
        drive: impl Future<Output = ()> + 'f,
    ) {
        if self.flights.iter().any(|(flying, _, _)| *flying == run) {
            return;
        }
        self.flights.push((run, target, Box::pin(caught(drive))));
    }

    /// The next drive that lands, with its run and its issue: pending for as
    /// long as none is in flight.
    pub(super) async fn next(&mut self) -> (RunId, String, Landed) {
        poll_fn(|cx| {
            for index in 0..self.flights.len() {
                if let Poll::Ready(landed) = self.flights[index].2.as_mut().poll(cx) {
                    let (run, target, _) = self.flights.swap_remove(index);
                    return Poll::Ready((run, target, landed));
                }
            }
            Poll::Pending
        })
        .await
    }
}

/// `future`, each poll of it under `catch_unwind`: its output, or the
/// message of the panic that ended it (ORCH-5).
pub(super) async fn caught<F: Future>(future: F) -> Result<F::Output, String> {
    let mut future = Box::pin(future);
    poll_fn(
        |cx| match catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(cx))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Err(payload) => Poll::Ready(Err(panic_text(payload.as_ref()))),
        },
    )
    .await
}

/// The message of a panic, where it carries one as text.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic that carries no text".to_owned())
}
