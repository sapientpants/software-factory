//! Step 2 of the start of `sf run` (ORCH-8, step 2 of 8.4): every activity
//! that the store records as live, of whichever run, was left by a `sf run`
//! that ended without recording its end. Whoever holds the store lock is the
//! one `sf` process on the store, so nothing supervises such an activity.
//!
//! For each, in the order of the store: its sandbox instance is destroyed
//! from the record that its row holds (AG-15), the host is swept for what
//! survived it (AG-18), and the row is marked abandoned, with its event, in
//! one transaction (ORCH-3). The first that cannot be reaped ends the step,
//! and its row stays live: no stage starts until the sweep is empty.

use std::path::PathBuf;

use factory_core::engine::{ActivityId, Clock, IssueKey, Stage};
use factory_proc::sweep::{self, Journalled};
use factory_sandbox::{Level, Sandbox, SandboxRecord};
use factory_store::{ActivityRow, ActivityWrite, NewEvent, SqliteStore, Store as _, Transition};
use serde_json::{Value, json};

use super::implement::RunDir;
use super::run_id_text;

/// An activity that the start of `sf run` reaped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reaped {
    pub activity: ActivityId,
    /// The stage that it executed.
    pub stage: Stage,
    /// The issue of its run, where the store holds the run.
    pub issue: Option<IssueKey>,
    /// The processes that the sweep found and killed (AG-18).
    pub survivors: Vec<u32>,
}

impl Reaped {
    /// The line that `sf run` prints of it.
    #[must_use]
    pub fn text(&self) -> String {
        let issue = self.issue.map_or_else(String::new, |issue| {
            format!(" of issue #{} of repository {}", issue.number, issue.repo.0)
        });
        format!(
            "sf run: reaped stage execution {} (`{}`) of run {}{issue}, which an `sf run` that \
             ended without recording its end left live: its sandbox instance is destroyed, the \
             sweep killed {} surviving process(es) and found none left, and the activity is \
             marked abandoned (ORCH-8)",
            self.activity.seq,
            self.stage.name(),
            run_id_text(self.activity.run),
            self.survivors.len(),
        )
    }

    /// It as data.
    #[must_use]
    pub fn json(&self) -> Value {
        json!({
            "run": run_id_text(self.activity.run),
            "seq": self.activity.seq,
            "stage": self.stage.name(),
            "repository_id": self.issue.map(|issue| issue.repo.0),
            "issue": self.issue.map(|issue| issue.number),
            "survivors": self.survivors,
        })
    }
}

/// Why the step ended before the sweep was empty, with what it had reaped.
#[derive(Debug)]
pub struct NotReaped {
    pub reaped: Vec<Reaped>,
    pub error: String,
}

/// Reaps every live activity of `store`, with `sandbox` as the backend that
/// destroys an instance, and the run directories below `data_dir`.
///
/// # Errors
///
/// Where the store cannot be read or written, a row's sandbox record cannot
/// be read, there is no backend, or the instance or the sweep leaves a
/// process. The activity that failed stays live.
pub async fn reap(
    store: &SqliteStore,
    sandbox: Result<&dyn Sandbox, &str>,
    data_dir: &std::path::Path,
    clock: &dyn Clock,
) -> Result<Vec<Reaped>, NotReaped> {
    let mut reaped = Vec::new();
    let live = match store.live_activities() {
        Ok(live) => live,
        Err(error) => {
            return Err(NotReaped {
                reaped,
                error: error.to_string(),
            });
        }
    };
    for row in live {
        match reap_one(store, sandbox, data_dir, clock, &row).await {
            Ok(done) => reaped.push(done),
            Err(error) => {
                let error = format!(
                    "stage execution {} (`{}`) of run {} is recorded as live and cannot be \
                     reaped: {error}. Its row stays live, and no stage starts until the sweep is \
                     empty (ORCH-8)",
                    row.id.seq,
                    row.kind.name(),
                    run_id_text(row.id.run),
                );
                return Err(NotReaped { reaped, error });
            }
        }
    }
    Ok(reaped)
}

/// Reaps the live activity of `row`.
async fn reap_one(
    store: &SqliteStore,
    sandbox: Result<&dyn Sandbox, &str>,
    data_dir: &std::path::Path,
    clock: &dyn Clock,
    row: &ActivityRow,
) -> Result<Reaped, String> {
    let id = row.id;
    let record = record(row)?;
    let sandbox = sandbox.map_err(|why| format!("this host has no sandbox to reap with: {why}"))?;
    sandbox
        .reap(&record)
        .await
        .map_err(|error| format!("its sandbox instance cannot be destroyed: {error}"))?;
    let journalled = row.process.map(|process| Journalled {
        pid: process.pid,
        pgid: process.pgid,
        start_time: process.start_time,
    });
    let under = RunDir::new(data_dir, id.run).root;
    let survivors = sweep::sweep(journalled, &under)
        .await
        .map_err(|error| format!("the sweep for survivors failed (AG-18): {error}"))?;
    let issue = store
        .run(id.run)
        .map_err(|error| error.to_string())?
        .map(|run| run.issue);
    let at = clock.now();
    store
        .commit(
            Transition::event(NewEvent {
                run: id.run,
                at,
                kind: "activity_abandoned".to_owned(),
                detail: json!({
                    "seq": id.seq,
                    "stage": row.kind.name(),
                    "reaped": true,
                    "survivors": survivors,
                })
                .to_string(),
            })
            .with_activity(ActivityWrite::Abandon { id, at }),
        )
        .map_err(|error| error.to_string())?;
    Ok(Reaped {
        activity: id,
        stage: row.kind,
        issue,
        survivors,
    })
}

/// The sandbox record that the row journals (AG-15): its level and its
/// temporary directory.
fn record(row: &ActivityRow) -> Result<SandboxRecord, String> {
    let unreadable = || format!("its sandbox record {:?} cannot be read", row.sandbox);
    let value: Value = serde_json::from_str(&row.sandbox).map_err(|_| unreadable())?;
    let level = value["level"]
        .as_str()
        .and_then(Level::parse)
        .ok_or_else(unreadable)?;
    let tmp = value["tmp"].as_str().ok_or_else(unreadable)?;
    Ok(SandboxRecord {
        run: row.id.run,
        level,
        tmp: PathBuf::from(tmp),
    })
}
