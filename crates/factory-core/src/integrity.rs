//! The path rules of the integrity check of SPEC 11.3 that M1a builds, and
//! the listing of VAL-3 and VAL-3b.
//!
//! The rules are pure functions: the entries of a diff and the pattern
//! lists in, and out `pass`, `flag` or `fail` for each rule with the paths
//! that drew it. Which entries a diff holds is said by the host's diff
//! (VAL-5a); the stage that applies the outcomes is the engine's. The rules
//! are the workflow rule and the build script by its name (VAL-5e), the
//! protected paths, the link rule (VAL-5f) and the deny list. The dependency
//! rule, the build script that a manifest names, the attribute rule, the
//! binary rule and the size budget are M1b's, and the locked paths M3's
//! (22).
//!
//! Every pattern is matched as VAL-5b to VAL-5d say ([`PathPattern`]), and
//! a file of the instruction set as an exact path, which equals a path of
//! the diff when the two have the same fold (VAL-5e).

use std::collections::{BTreeMap, BTreeSet};

use crate::ecosystem::Ecosystem;
use crate::fold::fold_bytes;
use crate::path_form::{Note, listing_line};
use crate::path_pattern::PathPattern;
use crate::policy::Policy;

/// The patterns of the built-in protected-path list that every ecosystem
/// shares (11.3): the files that an agent CLI loads unasked (VAL-5h), the
/// factory's own, GitHub's and git's, and the specifications. The names
/// under which a tool reads its configuration are the ecosystem's
/// ([`Ecosystem::protected_patterns`], VAL-5j). Every pattern is unanchored
/// (VAL-5b).
pub const PROTECTED: &[&str] = &[
    ".factory/**",
    "AGENTS.md",
    "CLAUDE.md",
    "CLAUDE.local.md",
    ".claude/**",
    ".mcp.json",
    ".github/**",
    "CODEOWNERS",
    ".gitattributes",
    ".gitignore",
    SPECIFICATIONS,
];

/// The pattern of the built-in list that a `type:spec-delta` issue may
/// change without a flag (11.3).
pub const SPECIFICATIONS: &str = "docs/specs/**";

/// The patterns of the built-in deny list that every ecosystem shares
/// (VAL-5h). Build output is the ecosystem's
/// ([`Ecosystem::denied_patterns`]).
pub const DENIED: &[&str] = &["CLAUDE.local.md"];

/// The pattern of the workflow rule, anchored to the root as no pattern of
/// the built-in lists is (VAL-5e).
pub const WORKFLOWS: &str = "/.github/workflows/**";

/// What the listing writes in the place of a pattern for a file of the
/// computed instruction set (VAL-3b). No pattern can be this text, since
/// `[` is reserved (VAL-5c).
pub const INSTRUCTION_SET: &str = "[instruction-set]";

/// The most paths that a listing names for one flagged rule, and for one
/// pattern of the protected-path rule *(tunable)* (VAL-3, VAL-3b).
pub const LISTING_CAP: usize = 50;

/// What a path is on one side of the diff: a file, regular or executable,
/// or a symbolic link with its target, mode `120000` (VAL-5f). Capture
/// admits nothing else (9.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blob {
    /// A regular file.
    File,
    /// A symbolic link, whose blob is its target.
    Link {
        /// The target, as the blob holds it.
        target: Vec<u8>,
    },
}

/// One path of `base_sha..candidate`, with what it is on each side, `None`
/// where that tree does not hold it (VAL-5a).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The path relative to the repository root, as the tree spells it.
    pub path: Vec<u8>,
    /// What the base tree holds at the path.
    pub base: Option<Blob>,
    /// What the candidate's tree holds at the path.
    pub candidate: Option<Blob>,
}

/// The lists that the rules read beside the entries.
#[derive(Clone, Copy)]
pub struct Lists<'a> {
    /// The ecosystem of the repository, which names its part of the built-in
    /// lists and its build scripts (9.5).
    pub ecosystem: &'a dyn Ecosystem,
    /// The policy at the default branch: its instruction directories and
    /// its `protected_extra` are protected beside the built-in list (11.3,
    /// VAL-3b).
    pub policy: &'a Policy,
    /// The files of the computed instruction set, exact paths (AG-2a).
    pub instruction_set: &'a [Vec<u8>],
    /// Whether the issue is a `type:spec-delta` issue, in which
    /// [`SPECIFICATIONS`] is not protected (11.3).
    pub spec_delta: bool,
}

/// The outcome of one rule (11.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing of the diff drew the rule.
    Pass,
    /// The pull request is marked and listed (VAL-3).
    Flag,
    /// The run returns to `implement` (VAL-4).
    Fail,
}

impl Outcome {
    /// The name of the outcome, as the journal records it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Flag => "flag",
            Self::Fail => "fail",
        }
    }
}

/// A path rule of 11.3 that M1a builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// A change under `.github/workflows` at the root: `fail` (VAL-5e).
    Workflow,
    /// A new or changed build script by its name: `flag` (VAL-5e).
    BuildScript,
    /// A change under a protected path: `flag` (11.3).
    ProtectedPath,
    /// A symbolic link on either side: `flag` (VAL-5f).
    SymbolicLink,
    /// An added path that the built-in deny list matches: `fail` (11.3).
    DenyList,
}

impl Rule {
    /// The outcome of the rule where a path draws it.
    #[must_use]
    pub const fn outcome(self) -> Outcome {
        match self {
            Self::Workflow | Self::DenyList => Outcome::Fail,
            Self::BuildScript | Self::ProtectedPath | Self::SymbolicLink => Outcome::Flag,
        }
    }

    /// The name of the rule, in the host's words, as the journal, the
    /// feedback of a `fail` and the listing of a flag write it (VAL-3,
    /// VAL-4).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Workflow => "workflow",
            Self::BuildScript => "build script",
            Self::ProtectedPath => "protected path",
            Self::SymbolicLink => "symbolic link",
            Self::DenyList => "deny list",
        }
    }
}

/// A path that drew a rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The path, as the tree spells it.
    pub path: Vec<u8>,
    /// What in the path drew the rule.
    pub matched: Matched,
}

/// What in a path drew a rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Matched {
    /// The pattern that the path matched, as its author wrote it, or
    /// [`INSTRUCTION_SET`] for a file of the instruction set.
    Pattern(String),
    /// A symbolic link on either side, which the link rule reads by its
    /// mode and no pattern (VAL-5f).
    Link {
        /// The target that the candidate holds, or the one at the base for
        /// a link that the candidate no longer holds (VAL-5f).
        target: Vec<u8>,
    },
}

/// What one rule made of the diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleReport {
    /// The rule.
    pub rule: Rule,
    /// `pass` where nothing drew it, and otherwise its outcome.
    pub outcome: Outcome,
    /// Every path that drew it, in the byte order of the paths and then of
    /// the patterns: all of them, for the journal (VAL-3). A path that two
    /// patterns of the protected-path rule match is a finding under each.
    pub findings: Vec<Finding>,
}

/// What the rules made of the diff, one report for each rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The workflow rule.
    pub workflow: RuleReport,
    /// The build script by its name.
    pub build_script: RuleReport,
    /// The protected paths.
    pub protected_path: RuleReport,
    /// The link rule.
    pub symbolic_link: RuleReport,
    /// The deny list.
    pub deny_list: RuleReport,
}

impl Report {
    /// The report of each rule, in the order of the table of 11.3.
    #[must_use]
    pub fn rules(&self) -> [&RuleReport; 5] {
        [
            &self.workflow,
            &self.protected_path,
            &self.build_script,
            &self.symbolic_link,
            &self.deny_list,
        ]
    }

    /// [`Report::rules`], each to change: the host writes a value that the
    /// literal-token scan found as its marker in every path and target
    /// (SEC-13).
    pub fn rules_mut(&mut self) -> [&mut RuleReport; 5] {
        [
            &mut self.workflow,
            &mut self.protected_path,
            &mut self.build_script,
            &mut self.symbolic_link,
            &mut self.deny_list,
        ]
    }
}

/// The lines that the pull request names for a flagged rule (VAL-3), each
/// in the form of GH-5c, for the host to put under its captions in fenced
/// blocks and through the encoder (GH-5a).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// For the protected-path rule, one line for each pattern with the
    /// number of paths that it matched, never cut (VAL-3b). Empty for every
    /// other rule.
    pub summary: Vec<String>,
    /// The paths, at most [`LISTING_CAP`] for the rule, or for each pattern
    /// of the protected-path rule.
    pub paths: Vec<String>,
    /// How many lines the cap left out, which the host says after the fence.
    pub left_out: usize,
}

impl RuleReport {
    /// The listing of the rule (VAL-3). For the protected-path rule it is
    /// that of VAL-3b: the patterns by rising count, and those of one count
    /// in the byte order of the patterns as they are written, in both
    /// parts; the paths of one pattern together, in their byte order. For
    /// the others, the paths in their byte order, a link with its target.
    #[must_use]
    pub fn listing(&self) -> Listing {
        if self.rule != Rule::ProtectedPath {
            return Listing {
                summary: Vec::new(),
                paths: self
                    .findings
                    .iter()
                    .take(LISTING_CAP)
                    .map(|finding| {
                        let target = match &finding.matched {
                            Matched::Link { target } => Some(target.as_slice()),
                            Matched::Pattern(_) => None,
                        };
                        listing_line(&finding.path, target, None)
                    })
                    .collect(),
                left_out: self.findings.len().saturating_sub(LISTING_CAP),
            };
        }
        let mut groups: BTreeMap<&str, Vec<&[u8]>> = BTreeMap::new();
        for finding in &self.findings {
            if let Matched::Pattern(pattern) = &finding.matched {
                groups.entry(pattern).or_default().push(&finding.path);
            }
        }
        let mut groups: Vec<(&str, Vec<&[u8]>)> = groups.into_iter().collect();
        // The map gives the byte order of the patterns; a stable sort by
        // count keeps it among the patterns of one count.
        groups.sort_by_key(|(_, paths)| paths.len());
        let mut listing = Listing {
            summary: Vec::new(),
            paths: Vec::new(),
            left_out: 0,
        };
        for (pattern, paths) in groups {
            let note = Note::Pattern(pattern.as_bytes());
            listing.summary.push(listing_line(
                pattern.as_bytes(),
                None,
                Some(Note::Count(paths.len())),
            ));
            listing.left_out += paths.len().saturating_sub(LISTING_CAP);
            listing.paths.extend(
                paths
                    .into_iter()
                    .take(LISTING_CAP)
                    .map(|path| listing_line(path, None, Some(note))),
            );
        }
        listing
    }
}

/// The path rules of 11.3 that M1a builds, applied to the entries of
/// `base_sha..candidate` with `lists`.
#[must_use]
pub fn check(entries: &[Entry], lists: &Lists<'_>) -> Report {
    let mut entries: Vec<&Entry> = entries.iter().collect();
    entries.sort_by(|a, b| a.path.cmp(&b.path));

    let workflows = patterns([WORKFLOWS]);
    let build_scripts = patterns(lists.ecosystem.build_script_patterns().iter().copied());
    let denied = patterns(
        DENIED
            .iter()
            .chain(lists.ecosystem.denied_patterns())
            .copied(),
    );
    let mut protected = patterns(
        PROTECTED
            .iter()
            .chain(lists.ecosystem.protected_patterns())
            .copied()
            .filter(|pattern| !(lists.spec_delta && *pattern == SPECIFICATIONS)),
    );
    protected.extend(lists.policy.instructions.directories.iter().cloned());
    protected.extend(lists.policy.paths.protected_extra.iter().cloned());
    // A pattern that two lists name is one pattern of the listing.
    let mut seen = BTreeSet::new();
    protected.retain(|pattern| seen.insert(pattern.as_str().to_owned()));
    let instruction_set: Vec<String> = lists
        .instruction_set
        .iter()
        .map(|path| fold_bytes(path))
        .collect();

    let first_match = |list: &[PathPattern], entry: &Entry| {
        list.iter()
            .find(|pattern| pattern.matches_bytes(&entry.path))
            .map(|pattern| Finding {
                path: entry.path.clone(),
                matched: Matched::Pattern(pattern.as_str().to_owned()),
            })
    };

    let workflow = entries
        .iter()
        .filter_map(|entry| first_match(&workflows, entry))
        .collect();
    // A new or changed build script: a path that the candidate holds (11.3).
    let build_script = entries
        .iter()
        .filter(|entry| entry.candidate.is_some())
        .filter_map(|entry| first_match(&build_scripts, entry))
        .collect();
    let deny_list = entries
        .iter()
        .filter(|entry| entry.base.is_none())
        .filter_map(|entry| first_match(&denied, entry))
        .collect();
    let symbolic_link = entries
        .iter()
        .filter_map(|entry| {
            let target =
                [&entry.candidate, &entry.base]
                    .into_iter()
                    .find_map(|blob| match blob {
                        Some(Blob::Link { target }) => Some(target.clone()),
                        _ => None,
                    })?;
            Some(Finding {
                path: entry.path.clone(),
                matched: Matched::Link { target },
            })
        })
        .collect();
    let mut protected_path = Vec::new();
    for entry in &entries {
        let mut matched: Vec<String> = protected
            .iter()
            .filter(|pattern| pattern.matches_bytes(&entry.path))
            .map(|pattern| pattern.as_str().to_owned())
            .collect();
        let folded = fold_bytes(&entry.path);
        if instruction_set.contains(&folded) {
            matched.push(INSTRUCTION_SET.to_owned());
        }
        matched.sort();
        protected_path.extend(matched.into_iter().map(|pattern| Finding {
            path: entry.path.clone(),
            matched: Matched::Pattern(pattern),
        }));
    }

    Report {
        workflow: report(Rule::Workflow, workflow),
        build_script: report(Rule::BuildScript, build_script),
        protected_path: report(Rule::ProtectedPath, protected_path),
        symbolic_link: report(Rule::SymbolicLink, symbolic_link),
        deny_list: report(Rule::DenyList, deny_list),
    }
}

/// The patterns of a built-in list, each readable: a test holds every
/// built-in pattern to the grammar of VAL-5c.
fn patterns<'a>(list: impl IntoIterator<Item = &'a str>) -> Vec<PathPattern> {
    list.into_iter()
        .filter_map(|pattern| PathPattern::new(pattern).ok())
        .collect()
}

fn report(rule: Rule, findings: Vec<Finding>) -> RuleReport {
    RuleReport {
        rule,
        outcome: if findings.is_empty() {
            Outcome::Pass
        } else {
            rule.outcome()
        },
        findings,
    }
}
