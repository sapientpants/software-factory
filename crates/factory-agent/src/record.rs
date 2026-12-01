//! The record of a session's raw stream in `events.jsonl` (AG-6, 9.1), which
//! is hash-chained (ORCH-4, 13.8).
//!
//! An entry is one line of the file: a JSON object with the line of the
//! stream as a text, so that a line that is no JSON leaves the file one of
//! JSON lines, or null for a line that was not kept; the id of the session; and the digest of the entry before it
//! in the session, or [`START`]. The digest of an entry is the SHA-256 of its
//! bytes without the line break, in lowercase hexadecimal. The file holds the
//! sessions of a run one after the other, each with a chain of its own.

use std::fs::{File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::Path;

use sha2::{Digest as _, Sha256};

use crate::session::SessionId;

/// What the first entry of a session holds in the place of a digest, and the
/// digest of a session without an entry.
pub const START: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// The record of one session.
#[derive(Debug)]
pub struct Record {
    file: File,
    session_id: String,
    digest: String,
}

impl Record {
    /// Opens the file at `path` for the entries of the session `session_id`,
    /// and creates it where there is none. An entry that a killed control
    /// plane left half written gets its line break first, so that it spoils
    /// no entry of this session.
    ///
    /// # Errors
    ///
    /// Where the file cannot be opened, read or written.
    pub fn open(path: &Path, session_id: SessionId) -> std::io::Result<Self> {
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(path)?;
        if file.seek(SeekFrom::End(0))? > 0 {
            let mut last = [0];
            file.seek(SeekFrom::End(-1))?;
            file.read_exact(&mut last)?;
            if last != *b"\n" {
                file.write_all(b"\n")?;
            }
        }
        Ok(Self {
            file,
            session_id: session_id.to_string(),
            digest: START.to_owned(),
        })
    }

    /// Appends `line`, which the file holds once this returns, or the entry
    /// of a line whose bytes were not kept.
    ///
    /// # Errors
    ///
    /// Where the file cannot be written.
    pub fn append(&mut self, line: Option<&str>) -> std::io::Result<()> {
        use std::fmt::Write as _;

        let mut entry = serde_json::json!({
            "line": line,
            "prev": self.digest,
            "session_id": self.session_id,
        })
        .to_string();
        let mut digest = String::with_capacity(START.len());
        for byte in Sha256::digest(&entry) {
            let _ = write!(digest, "{byte:02x}");
        }
        entry.push('\n');
        self.file.write_all(entry.as_bytes())?;
        self.digest = digest;
        Ok(())
    }

    /// The digest of the last entry, which the journal takes as the chain
    /// digest of the activity (ORCH-6).
    #[must_use]
    pub fn digest(&self) -> &str {
        &self.digest
    }
}
