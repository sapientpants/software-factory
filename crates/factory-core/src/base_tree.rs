//! What the claim refuses of a base tree (step 1 of 8.2, WS-13): a tree
//! that holds a submodule entry, wherever it lies, or that has the layout of
//! a git repository at its root. A pure function of the tree's entries, as
//! the Git data API lists them.

use std::collections::HashSet;
use std::fmt;

use crate::fold::fold;

/// The mode of a submodule entry, as Git writes it.
const SUBMODULE: &str = "160000";

/// An entry of a tree: its path from the root, with `/` between the names,
/// and its mode as Git writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub mode: String,
}

/// Why the claim refuses a base tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// A submodule entry, at this path.
    Submodule(String),
    /// The root has the layout of a repository (WS-13).
    RootLayout,
}

impl fmt::Display for Fault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Submodule(path) => write!(formatter, "`{path}` is a submodule entry"),
            Self::RootLayout => formatter.write_str(
                "the root has the layout of a git repository: an entry `HEAD` with `objects` \
                 and `refs`, or with `commondir` (WS-13)",
            ),
        }
    }
}

/// Every fault of the tree of `entries`: each submodule entry in the order
/// listed, and then the layout of the root. An entry of the root counts
/// toward the layout whatever it is, and its name is compared by the fold of
/// VAL-5d.
#[must_use]
pub fn faults(entries: &[Entry]) -> Vec<Fault> {
    let mut faults: Vec<Fault> = entries
        .iter()
        .filter(|entry| entry.mode == SUBMODULE)
        .map(|entry| Fault::Submodule(entry.path.clone()))
        .collect();
    let root: HashSet<String> = entries
        .iter()
        .filter(|entry| !entry.path.contains('/'))
        .map(|entry| fold(&entry.path))
        .collect();
    let has = |name: &str| root.contains(name);
    if has("head") && ((has("objects") && has("refs")) || has("commondir")) {
        faults.push(Fault::RootLayout);
    }
    faults
}
