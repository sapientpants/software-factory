//! The search of the literal-token scan of SPEC SEC-13 (D-47): bytes and
//! the values in, the places of the hits out.
//!
//! It finds the exact bytes of a value and no encoded form of it: a copy in
//! base64 or in hexadecimal, one in another letter case, and one that any
//! byte divides are no hit (23.3). It uses the substring search of `memchr`
//! (19.2), which searches bytes for bytes and reads no pattern. It is the
//! one search that the integrity stage and `factory-github` are to call.
//!
//! Nothing here holds a value in a form that is shown: the debug form of a
//! [`Scan`] gives the lengths alone, and a [`Hit`] and a [`TooShort`] give
//! places and lengths.

use std::fmt;

use memchr::memmem::Finder;

/// The shortest value that the scan accepts, in bytes *(tunable)* (SEC-13).
/// A short value is found by chance, and an empty one in every text. The
/// read of the token file refuses a value shorter than this, and the checks
/// of `sf run` and `sf doctor` on the token file are to be held to it too.
pub const MIN_VALUE_BYTES: usize = 32;

/// The values to search for, each ready for the search. A command builds it
/// once, from the values that it read when it started (SEC-13).
pub struct Scan {
    finders: Vec<Finder<'static>>,
}

/// A place where the bytes hold a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hit {
    /// The index of the value, in the order that [`Scan::new`] was given.
    pub value: usize,
    /// The offset of the value's first byte in the bytes searched.
    pub at: usize,
}

/// A value shorter than [`MIN_VALUE_BYTES`]. It holds the value's index and
/// length, never the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "value {value} of the literal-token scan is {bytes} bytes, shorter than {MIN_VALUE_BYTES} bytes (SEC-13)"
)]
pub struct TooShort {
    /// The index of the value, in the order that [`Scan::new`] was given.
    pub value: usize,
    /// The length of the value, in bytes.
    pub bytes: usize,
}

impl Scan {
    /// The scan for `values`.
    ///
    /// # Errors
    ///
    /// Where a value is shorter than [`MIN_VALUE_BYTES`]: the first such.
    pub fn new<I, V>(values: I) -> Result<Self, TooShort>
    where
        I: IntoIterator<Item = V>,
        V: AsRef<[u8]>,
    {
        let finders = values
            .into_iter()
            .enumerate()
            .map(|(value, bytes)| {
                let bytes = bytes.as_ref();
                if bytes.len() < MIN_VALUE_BYTES {
                    Err(TooShort {
                        value,
                        bytes: bytes.len(),
                    })
                } else {
                    Ok(Finder::new(bytes).into_owned())
                }
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { finders })
    }

    /// Every place where `bytes` hold one of the values, in the order of
    /// the offsets and then of the values. Copies that overlap are each a
    /// hit.
    #[must_use]
    pub fn search(&self, bytes: &[u8]) -> Vec<Hit> {
        let mut hits = Vec::new();
        for (value, finder) in self.finders.iter().enumerate() {
            let mut rest = bytes;
            while let Some(found) = finder.find(rest) {
                let after = rest.get(found..).unwrap_or_default();
                hits.push(Hit {
                    value,
                    at: bytes.len() - after.len(),
                });
                // The next copy may start at the next byte (overlap).
                rest = after.split_first().map_or(&[], |(_, tail)| tail);
            }
        }
        hits.sort_unstable_by_key(|hit| (hit.at, hit.value));
        hits
    }

    /// `bytes` with [`MARKER`] in the place of every run of bytes that a
    /// copy of a value covers, so that a report can name a path that holds
    /// the value (SEC-13). Copies that overlap or touch are one place.
    #[must_use]
    pub fn redact(&self, bytes: &[u8]) -> Vec<u8> {
        let mut covered: Vec<(usize, usize)> = Vec::new();
        for hit in self.search(bytes) {
            let len = self
                .finders
                .get(hit.value)
                .map_or(0, |finder| finder.needle().len());
            let end = hit.at + len;
            match covered.last_mut() {
                Some((_, last)) if hit.at <= *last => *last = (*last).max(end),
                _ => covered.push((hit.at, end)),
            }
        }
        let mut redacted = Vec::with_capacity(bytes.len());
        let mut from = 0;
        for (start, end) in covered {
            redacted.extend_from_slice(bytes.get(from..start).unwrap_or_default());
            redacted.extend_from_slice(MARKER.as_bytes());
            from = end;
        }
        redacted.extend_from_slice(bytes.get(from..).unwrap_or_default());
        redacted
    }
}

/// What a report writes in the place of a value (SEC-13).
pub const MARKER: &str = "[credential]";

impl Default for Scan {
    /// The scan with no value, of a command that reads no token file: where
    /// the operator configuration names none, no session starts and there
    /// is nothing to search for (SEC-13).
    fn default() -> Self {
        Self {
            finders: Vec::new(),
        }
    }
}

impl fmt::Debug for Scan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lengths: Vec<usize> = self
            .finders
            .iter()
            .map(|finder| finder.needle().len())
            .collect();
        f.debug_struct("Scan").field("lengths", &lengths).finish()
    }
}
