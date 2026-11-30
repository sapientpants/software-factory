//! The store lock: an exclusive lock on a file of the data directory, which
//! admits one `sf` process to a store (SPEC 8.2, CLI-3, ORCH-8).

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;

use crate::StoreError;

/// The name of the lock file in the data directory.
pub(crate) const LOCK_FILE: &str = "lock";

/// The held lock; it is released when the value is dropped, and by the
/// system when the process ends, however it ends.
#[derive(Debug)]
pub(crate) struct DataDirLock {
    _file: File,
}

impl DataDirLock {
    /// Takes the lock of the data directory, without waiting.
    ///
    /// # Errors
    ///
    /// [`StoreError::Locked`] where another process holds it, and
    /// [`StoreError::Io`] where the lock file cannot be opened or locked.
    pub(crate) fn acquire(dir: &Path) -> Result<Self, StoreError> {
        let path = dir.join(LOCK_FILE);
        let io = |source| StoreError::Io {
            path: path.clone(),
            source,
        };
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(io)?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(StoreError::Locked { path }),
            Err(TryLockError::Error(source)) => Err(io(source)),
        }
    }
}
