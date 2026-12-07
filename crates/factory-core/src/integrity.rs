//! The rules of the integrity check of SPEC 11.3 that read paths and the
//! files that name dependencies, and the listing of VAL-3, VAL-3b and
//! VAL-5g.
//!
//! The rules are pure functions: the entries of a diff, the bytes of the
//! manifests and lockfiles of the two trees and the pattern lists in, and
//! out `pass`, `flag` or `fail` for each rule with the paths that drew it.
//! Which entries a diff holds is said by the host's diff (VAL-5a); the stage
//! that applies the outcomes is the engine's. The rules are the workflow
//! rule, the build script by its name and by the manifest that names it, the
//! dependency rule (VAL-5e, VAL-5g), the protected paths, the link rule
//! (VAL-5f), the attribute rule, the binary rule (VAL-5i) and the deny
//! list, and the size budget (VAL-5). The locked paths join them in M3
//! (22).
//!
//! Every pattern is matched as VAL-5b to VAL-5d say ([`PathPattern`]), and
//! a file of the instruction set as an exact path, which equals a path of
//! the diff when the two have the same fold (VAL-5e).

use std::collections::{BTreeMap, BTreeSet};

use crate::ecosystem::{BuildKey, Content, DependencyFinding, Ecosystem, Reason};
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

/// The attributes of 11.3 that hide or alter the diff of a path, in the
/// order of its table: the names that the host asks git for. `binary` is
/// the macro that sets `-diff`, `-merge` and `-text`; git resolves every
/// macro into the attributes asked for.
pub const ATTRIBUTES: [&str; 7] = [
    "binary",
    "diff",
    "merge",
    "filter",
    "working-tree-encoding",
    "linguist-generated",
    "linguist-vendored",
];

/// The state of an attribute that a tree's `.gitattributes` gives a path,
/// as `git check-attr` reports it. An attribute that the tree leaves
/// unspecified has no state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// `name`.
    Set,
    /// `-name`.
    Unset,
    /// `name=value`, the value as the tree holds it.
    Value(Vec<u8>),
}

/// The attributes of [`ATTRIBUTES`] that one tree gives a path, by name,
/// each that the tree specifies (VAL-5a): read in bare `host.git` from the
/// tree, never from a work tree.
pub type Attributes = BTreeMap<String, State>;

/// Whether the attribute `name` in `state` hides or alters the diff of a
/// path, as the table of 11.3 writes each: `-diff` and `diff=`, and every
/// other name set or given a value. `diff` set asks for a text diff, and an
/// attribute unset asks for nothing that hides one: `-binary`, `-filter`,
/// `-linguist-generated`. `linguist-generated=false` and
/// `linguist-vendored=false` say what the unset form says.
fn hides(name: &str, state: &State) -> bool {
    match (name, state) {
        ("diff", State::Set) => false,
        ("diff", _) => true,
        ("linguist-generated" | "linguist-vendored", State::Value(value)) => value != b"false",
        (_, State::Unset) => false,
        (name, _) => ATTRIBUTES.contains(&name),
    }
}

/// What a path is on one side of the diff: a file, regular or executable,
/// or a symbolic link with its target, mode `120000` (VAL-5f). Capture
/// admits nothing else (9.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blob {
    /// A regular file.
    File {
        /// The name of its blob, which a change of mode alone keeps.
        object: String,
        /// Whether git's content detection takes the blob for binary: a
        /// NUL in its first 8,000 bytes (VAL-5a).
        binary: bool,
    },
    /// A symbolic link, whose blob is its target.
    Link {
        /// The target, as the blob holds it.
        target: Vec<u8>,
    },
}

/// One path of `base_sha..candidate`, with what it is on each side, `None`
/// where that tree does not hold it, and the attributes that each tree
/// gives it, which a tree gives a path that it does not hold too (VAL-5a).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    /// The path relative to the repository root, as the tree spells it.
    pub path: Vec<u8>,
    /// What the base tree holds at the path.
    pub base: Option<Blob>,
    /// What the candidate's tree holds at the path.
    pub candidate: Option<Blob>,
    /// The attributes that the base tree gives the path.
    pub base_attributes: Attributes,
    /// The attributes that the candidate's tree gives the path.
    pub candidate_attributes: Attributes,
    /// The changed lines of the path, its added and its removed lines in
    /// the host's diff (VAL-5a), which the size budget counts. A binary
    /// file has none: the host's diff counts no line of it (VAL-5i).
    pub lines: u64,
    /// The bytes of those lines, each with the character that marks it and
    /// with its line end (VAL-14c).
    pub bytes: u64,
}

/// The changed lines of its own diff from which a file is large (VAL-14c)
/// *(tunable)*.
pub const LARGE_FILE_LINES: u64 = 400;
/// The bytes of its own diff from which a file is large (VAL-14c)
/// *(tunable)*.
pub const LARGE_FILE_BYTES: u64 = 16_000;
/// The changed lines of the whole diff from which the page may collapse
/// the files after that point (VAL-14c) *(tunable)*.
pub const LARGE_DIFF_LINES: u64 = 5_700;
/// The bytes of the whole diff from which the page may collapse the files
/// after that point (VAL-14c) *(tunable)*.
pub const LARGE_DIFF_BYTES: u64 = 200_000;

/// The large files of a diff (VAL-14c): information for the pull request,
/// and no flag.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Large {
    /// Each path whose own diff holds at least [`LARGE_FILE_LINES`] or
    /// [`LARGE_FILE_BYTES`], in the byte order of the paths. A file that
    /// the size budget exempts is one like any other.
    pub paths: Vec<Vec<u8>>,
    /// The changed lines of the whole diff.
    pub lines: u64,
    /// Their bytes.
    pub bytes: u64,
}

impl Large {
    /// Whether the whole diff holds at least [`LARGE_DIFF_LINES`] or
    /// [`LARGE_DIFF_BYTES`], from which the page may collapse the files
    /// after that point.
    #[must_use]
    pub const fn collapses(&self) -> bool {
        self.lines >= LARGE_DIFF_LINES || self.bytes >= LARGE_DIFF_BYTES
    }
}

/// The large files of `entries` and the size of the whole diff (VAL-14c).
#[must_use]
pub fn large<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Large {
    let mut large = Large::default();
    for entry in entries {
        if entry.lines >= LARGE_FILE_LINES || entry.bytes >= LARGE_FILE_BYTES {
            large.paths.push(entry.path.clone());
        }
        large.lines = large.lines.saturating_add(entry.lines);
        large.bytes = large.bytes.saturating_add(entry.bytes);
    }
    large.paths.sort();
    large.paths.dedup();
    large
}

/// The bytes of the files that the build script rule and the dependency
/// rule read (VAL-5e): each regular file of each tree that a manifest or a
/// lockfile pattern of the ecosystem matches ([`reads_content`]), by its
/// path as the tree spells it. A file of the diff whose bytes are missing
/// here is one that the host cannot read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Contents {
    /// The files of the base tree.
    pub base: BTreeMap<Vec<u8>, Vec<u8>>,
    /// The files of the candidate's tree.
    pub candidate: BTreeMap<Vec<u8>, Vec<u8>>,
}

/// Whether the rules read the content of the file at `path`: a manifest or a
/// lockfile of `ecosystem`, at any depth (VAL-5e).
#[must_use]
pub fn reads_content(ecosystem: &dyn Ecosystem, path: &[u8]) -> bool {
    patterns(
        ecosystem
            .manifest_patterns()
            .iter()
            .chain(ecosystem.lockfile_patterns())
            .copied(),
    )
    .iter()
    .any(|pattern| pattern.matches_bytes(path))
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
    /// How many times the size budget has failed the run, `size_strikes`
    /// of its `runs` row: the budget fails at none and flags after
    /// (11.3, ORCH-10).
    pub size_strikes: u32,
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

/// A rule of 11.3 that this module holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// A change under `.github/workflows` at the root: `fail` (VAL-5e).
    Workflow,
    /// A new or changed build script, by its name or by the manifest that
    /// names it, and a change of the key that names it: `flag` (VAL-5e).
    BuildScript,
    /// A new dependency or a changed dependency source in a manifest or a
    /// lockfile: `flag` (VAL-5e, VAL-5g).
    Dependency,
    /// A change under a protected path: `flag` (11.3).
    ProtectedPath,
    /// A symbolic link on either side: `flag` (VAL-5f).
    SymbolicLink,
    /// A changed path that carries an attribute that hides or alters its
    /// diff: `flag`, and `fail` where the diff added or changed it (11.3).
    Attribute,
    /// A path whose blob is binary on either side: `flag` (VAL-5i).
    Binary,
    /// More changed lines than the size budget, lockfiles and generated
    /// files excluded: `fail` the first time, and `flag` after (11.3).
    SizeBudget,
    /// An added path that the built-in deny list matches: `fail` (11.3).
    DenyList,
}

impl Rule {
    /// The outcome of the rule where a path draws it. The attribute rule
    /// draws `flag` here; its report fails where a path that drew it gained
    /// its attribute in the diff ([`Matched::Attribute`]). The size budget
    /// draws `fail` here; its report flags once it has failed the run
    /// ([`Lists::size_strikes`]).
    #[must_use]
    pub const fn outcome(self) -> Outcome {
        match self {
            Self::Workflow | Self::SizeBudget | Self::DenyList => Outcome::Fail,
            Self::BuildScript
            | Self::Dependency
            | Self::ProtectedPath
            | Self::SymbolicLink
            | Self::Attribute
            | Self::Binary => Outcome::Flag,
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
            Self::Dependency => "dependency",
            Self::ProtectedPath => "protected path",
            Self::SymbolicLink => "symbolic link",
            Self::Attribute => "attribute",
            Self::Binary => "binary",
            Self::SizeBudget => "size budget",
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
    /// A file that a manifest names as its build script, an exact path
    /// (VAL-5e).
    NamedBy {
        /// The manifest that names it, at the base or in the candidate.
        manifest: Vec<u8>,
    },
    /// A manifest in which the key that names a build script was added,
    /// removed or given another value (VAL-5e).
    BuildKey,
    /// The attributes of [`ATTRIBUTES`] that hide or alter the diff of the
    /// path in the candidate's tree (11.3).
    Attribute {
        /// Their names, in the order of [`ATTRIBUTES`].
        names: Vec<String>,
        /// Whether the base tree gave one of them another state or none:
        /// the diff added or changed it, and the rule fails.
        changed: bool,
    },
    /// A blob that git's content detection takes for binary, at the base or
    /// in the candidate (VAL-5i).
    Binary,
    /// The changed lines of a path that the size budget counts (11.3).
    Lines(u64),
    /// A reason of the dependency rule (VAL-5g).
    Reason {
        /// The reason.
        reason: Reason,
        /// The entries or packages that drew it, for the journal.
        names: Vec<String>,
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
    /// The build script.
    pub build_script: RuleReport,
    /// The dependency rule.
    pub dependency: RuleReport,
    /// The protected paths.
    pub protected_path: RuleReport,
    /// The link rule.
    pub symbolic_link: RuleReport,
    /// The attribute rule.
    pub attribute: RuleReport,
    /// The binary rule.
    pub binary: RuleReport,
    /// The size budget.
    pub size_budget: RuleReport,
    /// The deny list.
    pub deny_list: RuleReport,
    /// The changed lines that the size budget counted, lockfiles and
    /// generated files excluded (VAL-5).
    pub changed_lines: u64,
    /// The size budget that they were counted against, `max_changed_lines`
    /// of the policy (16.2).
    pub max_changed_lines: u64,
    /// The large files of the diff, which no rule reads (VAL-14c).
    pub large: Large,
}

impl Report {
    /// The report of each rule, in the order of the table of 11.3.
    #[must_use]
    pub fn rules(&self) -> [&RuleReport; 9] {
        [
            &self.workflow,
            &self.protected_path,
            &self.build_script,
            &self.dependency,
            &self.symbolic_link,
            &self.attribute,
            &self.binary,
            &self.size_budget,
            &self.deny_list,
        ]
    }

    /// [`Report::rules`], each to change: the host writes a value that the
    /// literal-token scan found as its marker in every path and target
    /// (SEC-13).
    pub fn rules_mut(&mut self) -> [&mut RuleReport; 9] {
        [
            &mut self.workflow,
            &mut self.protected_path,
            &mut self.build_script,
            &mut self.dependency,
            &mut self.symbolic_link,
            &mut self.attribute,
            &mut self.binary,
            &mut self.size_budget,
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
    /// of the protected-path rule. Empty for the dependency rule.
    pub paths: Vec<String>,
    /// For the dependency rule, each reason that a file drew, in the
    /// host's words, with the paths that drew it, each with the count of
    /// the entries or packages where the reason has one (VAL-5g, GH-5c):
    /// the reasons in the order of [`Reason::ALL`], the paths of one reason
    /// in their byte order. The cap of [`LISTING_CAP`] holds for the rule,
    /// over the paths in their byte order (VAL-3).
    /// Empty for every other rule.
    pub reasons: Vec<(String, Vec<String>)>,
    /// How many lines the cap left out, which the host says after the fence.
    pub left_out: usize,
}

impl RuleReport {
    /// The findings that a `fail` of the rule returns to `implement` as its
    /// offending paths (VAL-4): of the attribute rule, each path whose
    /// attribute the diff added or changed, which is what failed it; of
    /// every other rule, each finding.
    pub fn offending(&self) -> impl Iterator<Item = &Finding> {
        self.findings
            .iter()
            .filter(|finding| !matches!(finding.matched, Matched::Attribute { changed: false, .. }))
    }

    /// The listing of the rule (VAL-3). For the protected-path rule it is
    /// that of VAL-3b: the patterns by rising count, and those of one count
    /// in the byte order of the patterns as they are written, in both
    /// parts; the paths of one pattern together, in their byte order. For
    /// the dependency rule it is that of VAL-5g, by reason. For the others,
    /// the paths in their byte order, a link with its target.
    #[must_use]
    pub fn listing(&self) -> Listing {
        if self.rule == Rule::Dependency {
            return self.listing_by_reason();
        }
        if self.rule != Rule::ProtectedPath {
            return Listing {
                summary: Vec::new(),
                reasons: Vec::new(),
                paths: self
                    .findings
                    .iter()
                    .take(LISTING_CAP)
                    .map(|finding| match &finding.matched {
                        Matched::Link { target } => listing_line(&finding.path, Some(target), None),
                        // GH-5c: what the file counted, after it.
                        Matched::Lines(lines) => listing_line(
                            &finding.path,
                            None,
                            Some(Note::Count(usize::try_from(*lines).unwrap_or(usize::MAX))),
                        ),
                        Matched::Pattern(_)
                        | Matched::NamedBy { .. }
                        | Matched::BuildKey
                        | Matched::Attribute { .. }
                        | Matched::Binary
                        | Matched::Reason { .. } => listing_line(&finding.path, None, None),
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
            reasons: Vec::new(),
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

    /// The listing of the dependency rule (VAL-5g): one group for each
    /// reason, and one cap for the rule over the paths in their byte order
    /// (VAL-3): a path that it names is named under every reason it drew.
    fn listing_by_reason(&self) -> Listing {
        let paths: BTreeSet<&[u8]> = self
            .findings
            .iter()
            .map(|finding| finding.path.as_slice())
            .collect();
        let named: BTreeSet<&[u8]> = paths.iter().copied().take(LISTING_CAP).collect();
        let mut listing = Listing {
            summary: Vec::new(),
            paths: Vec::new(),
            reasons: Vec::new(),
            left_out: paths.len() - named.len(),
        };
        for reason in Reason::ALL {
            let mut lines = Vec::new();
            for finding in &self.findings {
                let Matched::Reason {
                    reason: drawn,
                    names,
                } = &finding.matched
                else {
                    continue;
                };
                if *drawn == reason && named.contains(finding.path.as_slice()) {
                    let count = reason.counted().then_some(Note::Count(names.len()));
                    lines.push(listing_line(&finding.path, None, count));
                }
            }
            if !lines.is_empty() {
                listing.reasons.push((reason.name().to_owned(), lines));
            }
        }
        listing
    }
}

/// The rules of this module, applied to the entries of
/// `base_sha..candidate` with `lists`, and to the manifests and lockfiles
/// of the two trees in `contents`.
#[must_use]
pub fn check(entries: &[Entry], lists: &Lists<'_>, contents: &Contents) -> Report {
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
    let build_script = build_scripts_of(&entries, &build_scripts, lists.ecosystem, contents);
    let dependency = dependencies_of(&entries, lists.ecosystem, contents);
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
    let attribute: Vec<Finding> = entries
        .iter()
        .filter_map(|entry| attribute_of(entry))
        .collect();
    let binary = entries
        .iter()
        .filter(|entry| draws_binary(entry))
        .map(|entry| Finding {
            path: entry.path.clone(),
            matched: Matched::Binary,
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

    let (size_budget, changed_lines) = size_budget_of(&entries, lists.policy);
    let max_changed_lines = lists.policy.limits.max_changed_lines.get();
    let mut size_budget = report(
        Rule::SizeBudget,
        if changed_lines > max_changed_lines {
            size_budget
        } else {
            Vec::new()
        },
    );
    if size_budget.outcome == Outcome::Fail && lists.size_strikes > 0 {
        size_budget.outcome = Outcome::Flag;
    }

    Report {
        workflow: report(Rule::Workflow, workflow),
        build_script: report(Rule::BuildScript, build_script),
        dependency: report(Rule::Dependency, dependency),
        protected_path: report(Rule::ProtectedPath, protected_path),
        symbolic_link: report(Rule::SymbolicLink, symbolic_link),
        attribute: attribute_report(attribute),
        binary: report(Rule::Binary, binary),
        size_budget,
        deny_list: report(Rule::DenyList, deny_list),
        changed_lines,
        max_changed_lines,
        large: large(entries.iter().copied()),
    }
}

/// The paths that the size budget counts, each with its changed lines, and
/// their sum (11.3): every path of the diff with a changed line that no
/// pattern of `generated` or `lockfiles` of the policy at the default
/// branch matches. Those patterns alone say what is generated or a
/// lockfile, never an attribute (VAL-5), and a link is matched by its own
/// path (VAL-5f).
fn size_budget_of(entries: &[&Entry], policy: &Policy) -> (Vec<Finding>, u64) {
    let exempt = |path: &[u8]| {
        policy
            .paths
            .generated
            .iter()
            .chain(&policy.paths.lockfiles)
            .any(|pattern| pattern.matches_bytes(path))
    };
    let counted: Vec<&&Entry> = entries
        .iter()
        .filter(|entry| entry.lines > 0 && !exempt(&entry.path))
        .collect();
    let lines = counted
        .iter()
        .map(|entry| entry.lines)
        .fold(0, u64::saturating_add);
    let findings = counted
        .into_iter()
        .map(|entry| Finding {
            path: entry.path.clone(),
            matched: Matched::Lines(entry.lines),
        })
        .collect();
    (findings, lines)
}

/// The attribute rule (11.3): the attributes of the path in the candidate's
/// tree that hide or alter its diff, and whether the base tree gave one of
/// them another state. An attribute that the diff removed hides nothing in
/// the candidate, and the change to `.gitattributes` that removed it is the
/// protected-path rule's.
fn attribute_of(entry: &Entry) -> Option<Finding> {
    let carried: Vec<&str> = ATTRIBUTES
        .into_iter()
        .filter(|name| {
            entry
                .candidate_attributes
                .get(*name)
                .is_some_and(|state| hides(name, state))
        })
        .collect();
    if carried.is_empty() {
        return None;
    }
    let changed = carried
        .iter()
        .any(|name| entry.base_attributes.get(*name) != entry.candidate_attributes.get(*name));
    Some(Finding {
        path: entry.path.clone(),
        matched: Matched::Attribute {
            names: carried.into_iter().map(str::to_owned).collect(),
            changed,
        },
    })
}

/// The report of the attribute rule: `fail` where a path gained its
/// attribute in the diff, and otherwise `flag` where a path drew it.
fn attribute_report(findings: Vec<Finding>) -> RuleReport {
    let changed = findings
        .iter()
        .any(|finding| matches!(finding.matched, Matched::Attribute { changed: true, .. }));
    let mut report = report(Rule::Attribute, findings);
    if changed {
        report.outcome = Outcome::Fail;
    }
    report
}

/// Whether the binary rule draws `entry` (VAL-5i): the candidate holds the
/// path, the base tree holds another blob there or none, and a side that is
/// a file is binary. The blob of a link is its target, which this rule does
/// not read (VAL-5f).
fn draws_binary(entry: &Entry) -> bool {
    let Some(candidate) = &entry.candidate else {
        return false;
    };
    if let (
        Some(Blob::File { object: base, .. }),
        Blob::File {
            object: candidate, ..
        },
    ) = (&entry.base, candidate)
        && base == candidate
    {
        return false;
    }
    [entry.base.as_ref(), Some(candidate)]
        .into_iter()
        .flatten()
        .any(|blob| matches!(blob, Blob::File { binary: true, .. }))
}

/// The build script rule (VAL-5e): a path that the candidate holds and that
/// a pattern of `by_name` matches, or that a manifest of either tree names
/// as its build script; and a manifest of the diff that the candidate holds
/// and whose key that names a build script differs between the two sides. A
/// removed manifest is not flagged, as a removed build script is not. One
/// finding for each path.
fn build_scripts_of(
    entries: &[&Entry],
    by_name: &[PathPattern],
    ecosystem: &dyn Ecosystem,
    contents: &Contents,
) -> Vec<Finding> {
    let manifests = patterns(ecosystem.manifest_patterns().iter().copied());
    let is_manifest = |path: &[u8]| manifests.iter().any(|pattern| pattern.matches_bytes(path));
    let mut named: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for files in [&contents.base, &contents.candidate] {
        for (manifest, bytes) in files.iter().filter(|(path, _)| is_manifest(path)) {
            if let Some(script) = ecosystem
                .build_key(bytes)
                .file()
                .and_then(|name| named_path(manifest, name))
            {
                named
                    .entry(fold_bytes(&script))
                    .or_insert_with(|| manifest.clone());
            }
        }
    }
    let key = |blob: &Option<Blob>, files: &BTreeMap<Vec<u8>, Vec<u8>>, path: &[u8]| match content(
        blob.as_ref(),
        files,
        path,
    ) {
        Content::Bytes(bytes) => ecosystem.build_key(bytes),
        Content::Absent | Content::Unreadable => BuildKey::Absent,
    };
    entries
        .iter()
        .filter_map(|entry| {
            // A path that the candidate removes is neither new nor changed.
            entry.candidate.as_ref()?;
            let matched = if let Some(pattern) = by_name
                .iter()
                .find(|pattern| pattern.matches_bytes(&entry.path))
            {
                Some(Matched::Pattern(pattern.as_str().to_owned()))
            } else {
                named
                    .get(&fold_bytes(&entry.path))
                    .map(|manifest| Matched::NamedBy {
                        manifest: manifest.clone(),
                    })
            };
            let matched = matched.or_else(|| {
                (is_manifest(&entry.path)
                    && key(&entry.base, &contents.base, &entry.path)
                        != key(&entry.candidate, &contents.candidate, &entry.path))
                .then_some(Matched::BuildKey)
            })?;
            Some(Finding {
                path: entry.path.clone(),
                matched,
            })
        })
        .collect()
}

/// The exact path of the file that the manifest at `manifest` names as
/// `name`, relative to the manifest's directory (VAL-5e). The name is split
/// at each `/`: a component `.` or empty is dropped, and `..` takes away the
/// one before it. A name that begins with `/`, that leaves the repository or
/// whose last component is empty, `.` or `..`, which names a directory,
/// names no file.
fn named_path(manifest: &[u8], name: &str) -> Option<Vec<u8>> {
    let last = name.rsplit('/').next().unwrap_or_default();
    if name.starts_with('/') || matches!(last, "" | "." | "..") {
        return None;
    }
    let mut components: Vec<&[u8]> = manifest.split(|byte| *byte == b'/').collect();
    components.pop();
    for component in name.as_bytes().split(|byte| *byte == b'/') {
        match component {
            b"" | b"." => {}
            b".." => {
                components.pop()?;
            }
            component => components.push(component),
        }
    }
    Some(components.join(&b'/'))
}

/// The dependency rule (VAL-5g): each manifest and each lockfile of the
/// diff, compared with the file at the same path in the base tree. A side
/// that is a symbolic link, or a file whose bytes `contents` does not hold,
/// is one that the host cannot read.
fn dependencies_of(
    entries: &[&Entry],
    ecosystem: &dyn Ecosystem,
    contents: &Contents,
) -> Vec<Finding> {
    let manifests = patterns(ecosystem.manifest_patterns().iter().copied());
    let lockfiles = patterns(ecosystem.lockfile_patterns().iter().copied());
    let matches =
        |list: &[PathPattern], path: &[u8]| list.iter().any(|pattern| pattern.matches_bytes(path));
    let mut findings = Vec::new();
    for entry in entries {
        let read = if matches(&manifests, &entry.path) {
            Ecosystem::manifest_findings
        } else if matches(&lockfiles, &entry.path) {
            Ecosystem::lockfile_findings
        } else {
            continue;
        };
        let drawn: Vec<DependencyFinding> = read(
            ecosystem,
            content(entry.base.as_ref(), &contents.base, &entry.path),
            content(entry.candidate.as_ref(), &contents.candidate, &entry.path),
        );
        findings.extend(drawn.into_iter().map(|finding| Finding {
            path: entry.path.clone(),
            matched: Matched::Reason {
                reason: finding.reason,
                names: finding.names,
            },
        }));
    }
    findings
}

/// What one side of an entry is to the dependency rule.
fn content<'a>(
    blob: Option<&Blob>,
    files: &'a BTreeMap<Vec<u8>, Vec<u8>>,
    path: &[u8],
) -> Content<'a> {
    match blob {
        None => Content::Absent,
        Some(Blob::Link { .. }) => Content::Unreadable,
        Some(Blob::File { .. }) => files
            .get(path)
            .map_or(Content::Unreadable, |bytes| Content::Bytes(bytes)),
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
