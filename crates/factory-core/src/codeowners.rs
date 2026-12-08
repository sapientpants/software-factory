//! The `CODEOWNERS` entries of SPEC VAL-3a: one for each protected path, with
//! the operator as its owner, as the last lines of the file (D-37).
//!
//! GitHub does not read a pattern as VAL-5b does, so an entry is a
//! translation of its pattern ([`entry`]). [`compare`] makes the check of
//! VAL-3a: the lines that end the file are exactly the entries that the rule
//! of translation gives for the patterns of the three lists, the built-in
//! list, the instruction directories and `protected_extra`. Both are pure
//! functions: the text of the file and the policy in, and what is missing or
//! out of place out. Which file GitHub reads is no part of this (D-37).

use std::collections::BTreeSet;

use crate::integrity::PROTECTED;
use crate::policy::Policy;

/// The entry of VAL-3a for `pattern`, owned by `owner`, or `None` where the
/// pattern holds a line feed or a carriage return, which no line of the file
/// can hold.
///
/// A pattern without a leading `/` is written with `**/` before it: copied
/// as it stands, one that holds a `/` between two components is read from
/// the root alone (P-28). A backslash is written before each space, tab and
/// `#`, which would otherwise end the pattern or begin a comment. Everything
/// else is written as the pattern writes it, `?` and the letter case
/// included.
#[must_use]
pub fn entry(pattern: &str, owner: &str) -> Option<String> {
    if pattern.contains(['\n', '\r']) {
        return None;
    }
    let mut line = String::new();
    if !pattern.starts_with('/') {
        line.push_str("**/");
    }
    for character in pattern.chars() {
        if matches!(character, ' ' | '\t' | '#') {
            line.push('\\');
        }
        line.push(character);
    }
    line.push(' ');
    line.push_str(owner);
    Some(line)
}

/// The patterns of the three lists of VAL-3a for `policy`, each once, in the
/// order of the lists: the built-in list of its ecosystem, the instruction
/// directories and `protected_extra`.
fn protected_patterns(policy: &Policy) -> Vec<&str> {
    let built_in = PROTECTED
        .iter()
        .chain(policy.ecosystem.ecosystem().protected_patterns())
        .copied();
    let of_policy = policy
        .instructions
        .directories
        .iter()
        .chain(&policy.paths.protected_extra)
        .map(|pattern| pattern.as_str());
    let mut seen = BTreeSet::new();
    built_in
        .chain(of_policy)
        .filter(|pattern| seen.insert(*pattern))
        .collect()
}

/// What makes the end of a `CODEOWNERS` file differ from the entries of
/// VAL-3a.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    /// The patterns whose entry is not among the lines that end the file, in
    /// the order of the lists. A pattern that has no entry is
    /// one of them.
    pub missing: Vec<String>,
    /// The lines that end the file and are no entry, in the order of the
    /// file.
    pub unexpected: Vec<String>,
}

/// Compares the last lines of `text`, as many as there are entries, with the
/// entries of the three lists for `policy`, owned by `owner` (VAL-3a). The
/// order among them decides nothing, since every entry names the same owner,
/// and no other line may stand among them.
///
/// # Errors
///
/// Where an entry is not among those lines, or one of them is no entry.
pub fn compare(text: &str, policy: &Policy, owner: &str) -> Result<(), Mismatch> {
    let patterns = protected_patterns(policy);
    let entries: Vec<(&str, Option<String>)> = patterns
        .iter()
        .map(|pattern| (*pattern, entry(pattern, owner)))
        .collect();
    let expected: BTreeSet<&str> = entries
        .iter()
        .filter_map(|(_, line)| line.as_deref())
        .collect();
    let lines: Vec<&str> = text.lines().collect();
    let tail = &lines[lines.len().saturating_sub(expected.len())..];
    let found: BTreeSet<&str> = tail.iter().copied().collect();
    let missing: Vec<String> = entries
        .iter()
        .filter(|(_, line)| line.as_deref().is_none_or(|line| !found.contains(line)))
        .map(|(pattern, _)| (*pattern).to_owned())
        .collect();
    let unexpected: Vec<String> = tail
        .iter()
        .filter(|line| !expected.contains(*line))
        .map(|line| (*line).to_owned())
        .collect();
    if missing.is_empty() && unexpected.is_empty() {
        Ok(())
    } else {
        Err(Mismatch {
            missing,
            unexpected,
        })
    }
}
