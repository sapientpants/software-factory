//! The advisory database that the host fetches and shows a worker (VAL-1,
//! VAL-1a).
//!
//! - The host keeps one clone of each ecosystem's database in
//!   `<data directory>/advisory-dbs/`, under the name that the check tool
//!   gives its address (9.1), and fetches it with its `git` alone (WS-8). No
//!   worker fetches it (SEC-11).
//! - A foreground `sf run` fetches it before it goes on to a stage, where the
//!   last good fetch is [`DAILY`] old or older, or there is none.
//! - A fetch that fails puts back the time of `FETCH_HEAD`, from which the
//!   check tool reads the time of the last fetch, as the task of DEV-14
//!   does, and removes the file where there was none (P-38). The run goes on:
//!   its instances are shown the clone of the last good fetch, or none where
//!   there is no clone, and the report of `sf run` names the failure. A
//!   fetch that a shutdown cuts off puts the time back too.
//! - A sandbox instance of an implementer session or of verify shows the
//!   clone read-only at the place that the ecosystem names below its home,
//!   whose directories above it are the instance's own and writable.

use std::fs::FileTimes;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use factory_core::ecosystem::AdvisoryDatabase;
use factory_git::{Git, Remote};
use factory_sandbox::{Access, Mount};
use tokio_util::sync::CancellationToken;

use crate::sandbox_exec::HOME;

/// The directory of the data directory that holds the host's clones of the
/// advisory database (9.1).
pub const DIRECTORY: &str = "advisory-dbs";

/// How old the last good fetch may be before a `sf run` fetches again: the
/// daily fetch of VAL-1. *(tunable)*
pub const DAILY: Duration = Duration::from_secs(24 * 60 * 60);

/// The host's clone of `database` in `data_dir` (9.1).
#[must_use]
pub fn clone_dir(data_dir: &Path, database: &AdvisoryDatabase) -> PathBuf {
    data_dir.join(DIRECTORY).join(database.name)
}

/// The file of a clone from whose time the check tool reads the last fetch
/// (P-38).
fn fetch_head(clone: &Path) -> PathBuf {
    clone.join(".git").join("FETCH_HEAD")
}

/// The time of the last good fetch into `clone`: that of its `FETCH_HEAD`,
/// or where it has none, that of its `HEAD`, which the clone wrote. `None`
/// where there is no clone.
#[must_use]
pub fn last_fetch(clone: &Path) -> Option<SystemTime> {
    let modified = |file: PathBuf| std::fs::metadata(file).and_then(|meta| meta.modified());
    modified(fetch_head(clone))
        .or_else(|_| modified(clone.join(".git").join("HEAD")))
        .ok()
}

/// What [`fetch`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    /// The last good fetch is younger than [`DAILY`], so nothing was
    /// fetched.
    Recent,
    /// The clone was created or fetched into.
    Updated,
    /// The shutdown of `sf run` cut the fetch off, and the clone keeps the
    /// time of its last good fetch.
    Interrupted,
    /// The fetch failed, and the clone keeps the time of its last good
    /// fetch.
    Failed(Failure),
}

/// A fetch of the advisory database that failed (VAL-1a).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// What failed.
    pub error: String,
    /// How long before the attempt the last good fetch was, or `None` where
    /// there is no clone, and so nothing to show a worker.
    pub age: Option<Duration>,
}

impl Failure {
    /// The failure `error` of a fetch into `clone` at `now`.
    #[must_use]
    pub fn of(error: String, clone: &Path, now: SystemTime) -> Self {
        Self {
            error,
            age: last_fetch(clone).map(|last| now.duration_since(last).unwrap_or_default()),
        }
    }

    /// The line of the report of `sf run`.
    #[must_use]
    pub fn text(&self) -> String {
        let shown = match self.age {
            Some(age) => format!(
                "an instance is shown the clone of the last good fetch, {} hours old",
                age.as_secs() / 3600
            ),
            None => {
                "there is no clone, so an instance is shown none, and the check tool fails there"
                    .to_owned()
            }
        };
        format!(
            "sf run: the advisory database could not be fetched (VAL-1a): {}; {shown}",
            self.error
        )
    }
}

/// Fetches `remote` into `clone`, where the last good fetch is [`DAILY`] old
/// or older at `now`, or there is none, unless `shutdown` cuts it off. Where
/// the fetch fails or is cut off, the time of `FETCH_HEAD` is put back, or
/// the file removed where there was none.
pub async fn fetch(
    git: &impl Git,
    clone: &Path,
    remote: &Remote,
    now: SystemTime,
    shutdown: &CancellationToken,
) -> Fetched {
    let age = |last: SystemTime| now.duration_since(last).unwrap_or_default();
    if last_fetch(clone).is_some_and(|last| age(last) < DAILY) {
        return Fetched::Recent;
    }
    let before = std::fs::metadata(fetch_head(clone))
        .and_then(|meta| meta.modified())
        .ok();
    // Dropping the fetch kills its process (19.3).
    let fetched = tokio::select! {
        biased;
        () = shutdown.cancelled() => None,
        fetched = git.fetch_database(clone, remote) => Some(fetched),
    };
    let error = match fetched {
        Some(Ok(())) => return Fetched::Updated,
        Some(Err(error)) => error.to_string(),
        None => {
            // Nothing more can be reported of a shutdown.
            let _ = restore(clone, before);
            return Fetched::Interrupted;
        }
    };
    let error = match restore(clone, before) {
        Ok(()) => error,
        Err(restored) => {
            format!("{error}; and the time of the last fetch could not be put back: {restored}")
        }
    };
    Fetched::Failed(Failure::of(error, clone, now))
}

/// Puts the time `before` back on the `FETCH_HEAD` of `clone`, or removes
/// the file where `before` is `None`.
fn restore(clone: &Path, before: Option<SystemTime>) -> std::io::Result<()> {
    let file = fetch_head(clone);
    match before {
        Some(modified) => std::fs::File::options()
            .write(true)
            .open(&file)
            .and_then(|handle| handle.set_times(FileTimes::new().set_modified(modified))),
        None if std::fs::symlink_metadata(&file).is_ok() => std::fs::remove_file(&file),
        None => Ok(()),
    }
}

/// The mount that shows the clone of `database` in `data_dir` read-only to
/// an instance whose home is `home` on the host, at the place that
/// `database` names below the home (VAL-1a). The directories above that
/// place are created in the home, so they stay the instance's own and
/// writable. `None`, and nothing created, where there is no clone.
///
/// # Errors
///
/// Where a directory cannot be created in the home.
pub fn mount(
    data_dir: &Path,
    database: &AdvisoryDatabase,
    home: &Path,
) -> Result<Option<Mount>, String> {
    let clone = clone_dir(data_dir, database);
    if !clone.join(".git").is_dir() {
        return Ok(None);
    }
    let point = home.join(database.shown_at);
    std::fs::create_dir_all(&point)
        .map_err(|error| format!("cannot create {}: {error}", point.display()))?;
    Ok(Some(Mount {
        host: clone,
        sandbox: Path::new(HOME).join(database.shown_at),
        access: Access::ReadOnly,
    }))
}
