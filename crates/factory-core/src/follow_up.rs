//! The follow-up issues of a run (SPEC 6.5, 8.5): what an implementer
//! reported in the `follow_ups` of its result (10.5), filed as issues that
//! the operator approves or closes.
//!
//! Each is a pure function. The control plane files the follow-ups of the
//! result of the session that the candidate of `publish` was captured from,
//! at that `publish`, before the pull request is written, so that its body
//! names them (11.6). A run files at most [`CAP`] of them, over all its
//! rounds. A follow-up whose title, as it is written, is that of an issue
//! that the run filed already is not filed again: a later session that
//! reports what an earlier one did files nothing twice.
//!
//! The body of a follow-up issue starts with its marker on its first line,
//! `<!-- factory:followup <run>/<index> -->` (8.5), by which a delivery that
//! was cut off finds what it filed. The index counts the follow-ups of the
//! run from 0, over all its rounds.

use crate::implementer::FollowUp;
use crate::outbound::neutralise;

/// The follow-ups that a run files at most (6.5) *(tunable)*.
pub const CAP: usize = 3;

/// The characters of an issue title that GitHub takes at most, as it
/// documents the limit of 256 for a title.
pub const TITLE_CAP: usize = 256;

/// The cap of the fenced block of a follow-up's body, with its fence
/// *(tunable)*: 32 KiB. GitHub takes a body of 65,536 characters.
pub const BODY_CAP: usize = 32_768;

/// The title of a follow-up whose title holds nothing but white space.
pub const UNTITLED: &str = "A follow-up with no title";

/// The marker that opens the body of the follow-up `index` of the run
/// `run` (8.5), the run as `sf run` writes its id.
#[must_use]
pub fn marker(run: &str, index: usize) -> String {
    format!("<!-- factory:followup {run}/{index} -->")
}

/// The run and the index of the marker on the first line of `body`, where
/// the line is one.
#[must_use]
pub fn read_marker(body: &str) -> Option<(&str, usize)> {
    let line = body.lines().next()?;
    let inner = line
        .strip_prefix("<!-- factory:followup ")?
        .strip_suffix(" -->")?;
    let (run, index) = inner.rsplit_once('/')?;
    // `parse` alone would take a sign.
    let digits = index.bytes().all(|byte| byte.is_ascii_digit());
    let plain = !run.is_empty() && !run.contains(char::is_whitespace);
    (digits && plain).then_some((run, index.parse().ok()?))
}

/// The title of an issue that a follow-up titled `text` is filed with: its
/// white space, line breaks among it, made single spaces and trimmed, then
/// neutralised (GH-5a) and cut to [`TITLE_CAP`] characters. A title of no
/// other character is [`UNTITLED`].
#[must_use]
pub fn title(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return UNTITLED.to_owned();
    }
    neutralise(&words.join(" "))
        .chars()
        .take(TITLE_CAP)
        .collect()
}

/// A follow-up issue that the run filed, as the lookup of 8.5 found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filed {
    /// The index of its marker.
    pub index: usize,
    /// The number of the issue.
    pub number: u64,
    /// Its title, as GitHub gives it.
    pub title: String,
}

/// A follow-up to file, with the index of its marker and its title as it
/// is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToFile<'a> {
    pub index: usize,
    pub title: String,
    pub follow_up: &'a FollowUp,
}

/// What a delivery files of the follow-ups of a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan<'a> {
    /// Those to file, in the order of the result.
    pub to_file: Vec<ToFile<'a>>,
    /// Those that the run filed already, by their titles.
    pub repeated: usize,
    /// Those that the cap of [`CAP`] leaves out.
    pub left_out: usize,
}

/// What of `follow_ups`, those of a result, the run files, where it filed
/// `filed` already: each whose written title is that of no follow-up filed
/// or to file before it, at the next index, while the run has filed fewer
/// than [`CAP`].
#[must_use]
pub fn plan<'a>(follow_ups: &'a [FollowUp], filed: &[Filed]) -> Plan<'a> {
    let mut next = filed.iter().map(|filed| filed.index + 1).max().unwrap_or(0);
    let mut titles: Vec<String> = filed.iter().map(|filed| filed.title.clone()).collect();
    let mut plan = Plan {
        to_file: Vec::new(),
        repeated: 0,
        left_out: 0,
    };
    for follow_up in follow_ups {
        let title = title(&follow_up.title);
        if titles.contains(&title) {
            plan.repeated += 1;
            continue;
        }
        if filed.len() + plan.to_file.len() >= CAP {
            plan.left_out += 1;
            continue;
        }
        titles.push(title.clone());
        plan.to_file.push(ToFile {
            index: next,
            title,
            follow_up,
        });
        next += 1;
    }
    plan
}
