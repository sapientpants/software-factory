//! The matcher of SPEC VAL-5b and VAL-5c: how a path pattern is read and
//! which paths it matches, over the fold of VAL-5d.
//!
//! Every path pattern of the factory is read and matched here (D-25, D-29):
//! the built-in protected-path list and deny list, the lists of repository
//! policy and the path allowlist of a class predicate. A path is chosen by an
//! agent, so the work of a match is bounded by the product of the lengths of
//! the pattern and the path, with no search that grows faster (VAL-5c).

use std::fmt;
use std::str::FromStr;

use crate::fold::{fold, fold_bytes};

/// A path pattern read by the grammar of VAL-5c.
///
/// ```
/// use factory_core::path_pattern::PathPattern;
///
/// let pattern = PathPattern::new("crates/**").unwrap();
/// assert!(pattern.matches("vendor/crates/a.rs"));
/// assert!(!pattern.matches("crates"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathPattern {
    /// The pattern as its author wrote it.
    text: String,
    /// Whether it began with the anchor `/` (VAL-5b).
    anchored: bool,
    /// The components of the folded pattern, after the anchor.
    components: Vec<Component>,
}

/// A component of a folded pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Component {
    /// `**`, which stands for whole components.
    AnyComponents,
    /// Any other component: its code points, of which `*` and `?` are
    /// wildcards and every other stands for itself.
    Name(Vec<char>),
}

/// What makes a pattern unreadable (VAL-5c).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreadable {
    /// The pattern is empty or a lone `/`.
    NamesNothing,
    /// It ends in `/`, which would name a directory.
    EndsInSlash,
    /// A component is empty, as in `a//b`.
    EmptyComponent,
    /// A component is `.` or `..`.
    DotComponent,
    /// It holds a reserved character: `[`, `]`, `{`, `}` or `\`.
    Reserved(char),
    /// `**` is part of a component, as in `a**b`.
    DoubleStarInComponent,
}

/// A pattern that VAL-5c says cannot be read: the pattern and what is wrong
/// with it. The policy or the configuration that holds it names the list
/// (VAL-5c).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the path pattern `{pattern}` cannot be read: {}", Reason(self))]
pub struct PathPatternError {
    pattern: String,
    reason: Unreadable,
}

/// The words for what is wrong with a pattern, which need the pattern for
/// the form that names a directory's files.
struct Reason<'a>(&'a PathPatternError);

impl fmt::Display for Reason<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let PathPatternError { pattern, reason } = self.0;
        match reason {
            Unreadable::NamesNothing => f.write_str("it names no file"),
            Unreadable::EndsInSlash => write!(
                f,
                "it ends in `/`; everything below a directory is written `{pattern}**`"
            ),
            Unreadable::EmptyComponent => f.write_str("it has an empty component"),
            Unreadable::DotComponent => f.write_str("it has a component `.` or `..`"),
            Unreadable::Reserved(character) => write!(
                f,
                "it holds `{character}`, which is reserved; a path that holds it is named with `?` in its place"
            ),
            Unreadable::DoubleStarInComponent => {
                f.write_str("`**` is part of a component, where it must be the whole of one")
            }
        }
    }
}

impl PathPatternError {
    /// The pattern as its author wrote it.
    #[must_use]
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// What is wrong with it.
    #[must_use]
    pub fn reason(&self) -> Unreadable {
        self.reason
    }
}

const RESERVED: [char; 5] = ['[', ']', '{', '}', '\\'];

impl PathPattern {
    /// Reads `pattern` by the grammar of VAL-5c, after the fold of VAL-5d.
    ///
    /// # Errors
    ///
    /// Where VAL-5c says that the pattern cannot be read, with what is wrong
    /// with it.
    pub fn new(pattern: &str) -> Result<Self, PathPatternError> {
        let error = |reason| PathPatternError {
            pattern: pattern.to_owned(),
            reason,
        };
        let folded = fold(pattern);
        let (anchored, rest) = match folded.strip_prefix('/') {
            Some(rest) => (true, rest),
            None => (false, folded.as_str()),
        };
        if rest.is_empty() {
            return Err(error(Unreadable::NamesNothing));
        }
        // A trailing `/` is reported after the components, so that the form
        // with `/**` which its error names is a readable pattern.
        let (rest, ends_in_slash) = match rest.strip_suffix('/') {
            Some(rest) => (rest, true),
            None => (rest, false),
        };
        let mut components = Vec::new();
        for component in rest.split('/') {
            if component.is_empty() {
                return Err(error(Unreadable::EmptyComponent));
            }
            if component == "." || component == ".." {
                return Err(error(Unreadable::DotComponent));
            }
            if let Some(character) = component.chars().find(|c| RESERVED.contains(c)) {
                return Err(error(Unreadable::Reserved(character)));
            }
            if component == "**" {
                components.push(Component::AnyComponents);
            } else if component.contains("**") {
                return Err(error(Unreadable::DoubleStarInComponent));
            } else {
                components.push(Component::Name(component.chars().collect()));
            }
        }
        if ends_in_slash {
            return Err(error(Unreadable::EndsInSlash));
        }
        Ok(Self {
            text: pattern.to_owned(),
            anchored,
            components,
        })
    }

    /// The pattern as its author wrote it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether the pattern matches `path`, a path relative to the repository
    /// root with `/` between its components, after the fold of VAL-5d. A
    /// path of a diff is never empty and has no empty component; what the
    /// answer is for one that does is not said.
    ///
    /// ```
    /// use factory_core::path_pattern::PathPattern;
    ///
    /// let pattern = PathPattern::new("AGENTS.md").unwrap();
    /// assert!(pattern.matches("sub/AGENT\u{17F}.md"));
    /// ```
    #[must_use]
    pub fn matches(&self, path: &str) -> bool {
        self.matches_folded(&fold(path))
    }

    /// Whether the pattern matches `path`, which may not be valid UTF-8: each
    /// ill-formed sequence stands as U+FFFD (VAL-5d).
    #[must_use]
    pub fn matches_bytes(&self, path: &[u8]) -> bool {
        self.matches_folded(&fold_bytes(path))
    }

    /// The match over components (VAL-5b, VAL-5c). `reached[i]` says whether
    /// the first `i` components of the pattern match the components of the
    /// path read so far. An unanchored pattern behaves as one that begins
    /// with a `**` for none or more components, which is "the whole path, or
    /// the part of it that follows any `/`". Each pair of a component of the
    /// pattern and one of the path is compared once at most, so the work is
    /// bounded by the product of the lengths.
    fn matches_folded(&self, path: &str) -> bool {
        let count = self.components.len();
        let mut reached = vec![false; count + 1];
        let mut before = vec![false; count + 1];
        // No component of the path read yet: a run of `**` stands for none.
        // A last `**` stands for at least one, but this row only feeds the
        // step of the first component, which a path always has, and there a
        // last `**` reads the row before it as well, so it needs no case.
        reached[0] = true;
        for (index, component) in self.components.iter().enumerate() {
            reached[index + 1] = reached[index] && *component == Component::AnyComponents;
        }
        for name in path.split('/') {
            let name: Vec<char> = name.chars().collect();
            std::mem::swap(&mut reached, &mut before);
            reached[0] = !self.anchored;
            for (index, component) in self.components.iter().enumerate() {
                reached[index + 1] = match component {
                    Component::AnyComponents if index + 1 < count => {
                        reached[index] || before[index + 1]
                    }
                    Component::AnyComponents => before[index] || before[index + 1],
                    Component::Name(pattern) => before[index] && name_matches(pattern, &name),
                };
            }
        }
        reached[count]
    }
}

/// Whether a component of a pattern matches a component of a path, both
/// folded: `*` stands for any run of code points and `?` for exactly one
/// (VAL-5c). `reached[k]` says whether the part of the pattern read so far
/// matches the first `k` code points of the name; the work is the product of
/// the two lengths.
fn name_matches(pattern: &[char], name: &[char]) -> bool {
    let mut reached = vec![false; name.len() + 1];
    reached[0] = true;
    for &wildcard in pattern {
        match wildcard {
            '*' => {
                for k in 1..=name.len() {
                    reached[k] = reached[k] || reached[k - 1];
                }
            }
            character => {
                for k in (1..=name.len()).rev() {
                    reached[k] = reached[k - 1] && (character == '?' || name[k - 1] == character);
                }
                reached[0] = false;
            }
        }
    }
    reached[name.len()]
}

impl FromStr for PathPattern {
    type Err = PathPatternError;

    fn from_str(pattern: &str) -> Result<Self, Self::Err> {
        Self::new(pattern)
    }
}

impl fmt::Display for PathPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}
