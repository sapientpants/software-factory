//! The instruction set of SPEC AG-2a and AG-2b (D-34): the instruction
//! references of a text, and the set that the host builds from them, as
//! pure functions.
//!
//! A text is read as CommonMark without extensions, by `pulldown-cmark`
//! (19.2), after its HTML comments are stripped by the function that a
//! snapshot shares (SEC-4, D-35). The set is built from a tree given as a
//! lookup from a path to an entry ([`Tree`]), which `factory-git` answers
//! from the object database, so nothing here reads a repository.

use std::collections::BTreeSet;

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};

use crate::html_comment::html_comments;
use crate::path_pattern::PathPattern;

/// The path of the file that the set starts from, in that letter case and
/// at the repository root (AG-2b).
pub const AGENTS_MD: &[u8] = b"AGENTS.md";

/// The cap of one file of the set: 32 KiB *(tunable)*, in bytes of the blob
/// as stored (AG-2b).
pub const FILE_CAP: u64 = 32 * 1024;

/// The cap of the whole set, `AGENTS.md` included: 64 KiB *(tunable)*
/// (AG-2b).
pub const SET_CAP: u64 = 64 * 1024;

/// An instruction reference as a text writes it, before it is looked up
/// (AG-2b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reference {
    /// The whole text of a code span.
    CodeSpan(String),
    /// The destination of an inline or a reference-style link, as written.
    Link(String),
}

/// The instruction references of a text, in the order in which they appear:
/// each code span and the destination of each inline or reference-style
/// link, read as CommonMark without extensions (AG-2b). An image and an
/// autolink are not links here, and nothing inside a code block is either
/// form. The text is read as it is given: the HTML comments are stripped by
/// [`instruction_set`] before it reads them.
///
/// ```
/// use factory_core::instructions::{Reference, references};
///
/// let found = references("See `GLOSSARY.md`, [the spec](SPEC.md) and docs/x.md.");
/// assert_eq!(
///     found,
///     [
///         Reference::CodeSpan("GLOSSARY.md".to_owned()),
///         Reference::Link("SPEC.md".to_owned()),
///     ]
/// );
/// ```
#[must_use]
pub fn references(text: &str) -> Vec<Reference> {
    Parser::new_ext(text, Options::empty())
        .filter_map(|event| match event {
            Event::Code(code) => Some(Reference::CodeSpan(code.into_string())),
            Event::Start(Tag::Link {
                link_type:
                    LinkType::Inline | LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut,
                dest_url,
                ..
            }) => Some(Reference::Link(dest_url.into_string())),
            _ => None,
        })
        .collect()
}

/// What a reference names, read from the file that holds it (AG-2b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Name {
    /// A path from the repository root, to be looked up by its exact bytes.
    Path(Vec<u8>),
    /// A name with a `..` component, which is not looked up (AG-2a). It is
    /// the name as written, after a destination was cut and decoded.
    DotDot(Vec<u8>),
}

impl Reference {
    /// What the reference names when the file at `holder`, a path from the
    /// root, holds it, or `None` where it is no instruction reference
    /// whatever the tree holds (AG-2b).
    ///
    /// A code span is a path from the root, with or without a leading `/`.
    /// A link destination with a scheme or that begins with `//` names
    /// nothing; it then loses everything from its first `#` or `?`, its
    /// percent-escapes are decoded, and it is relative to the directory of
    /// `holder`, or from the root where it begins with `/`. In either form a
    /// `.` component is dropped.
    ///
    /// ```
    /// use factory_core::instructions::{Name, Reference};
    ///
    /// let link = Reference::Link("b%20c.md#part".to_owned());
    /// assert_eq!(link.name(b"docs/a.md"), Some(Name::Path(b"docs/b c.md".to_vec())));
    /// let span = Reference::CodeSpan("b.md".to_owned());
    /// assert_eq!(span.name(b"docs/a.md"), Some(Name::Path(b"b.md".to_vec())));
    /// ```
    #[must_use]
    pub fn name(&self, holder: &[u8]) -> Option<Name> {
        match self {
            Self::CodeSpan(text) => {
                let from_root = text.strip_prefix('/').unwrap_or(text);
                resolve(&[], from_root.as_bytes(), text.as_bytes())
            }
            Self::Link(destination) => {
                if destination.starts_with("//") || has_scheme(destination) {
                    return None;
                }
                let cut = destination
                    .find(['#', '?'])
                    .map_or(destination.as_str(), |at| &destination[..at]);
                if cut.is_empty() {
                    return None;
                }
                // A destination is from the root where it begins with `/` as
                // written; a `%2F` that the decoding makes is no such `/`.
                let decoded = percent_decoded(cut);
                match cut.strip_prefix('/') {
                    Some(from_root) => resolve(&[], &percent_decoded(from_root), &decoded),
                    None => resolve(directory_of(holder), &decoded, &decoded),
                }
            }
        }
    }
}

/// The directory components of a path from the root: all but the last.
fn directory_of(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|&byte| byte == b'/') {
        Some(at) => &path[..at],
        None => &[],
    }
}

/// `name` read in `directory`: its components after those of the directory,
/// with each `.` dropped, or `written` where a component is `..`. A name
/// that is left empty, as `.` is at the root, names no file.
fn resolve(directory: &[u8], name: &[u8], written: &[u8]) -> Option<Name> {
    let components: Vec<&[u8]> = name.split(|&byte| byte == b'/').collect();
    if components.contains(&&b".."[..]) {
        return Some(Name::DotDot(written.to_vec()));
    }
    // An empty component stays, so that `a//b` and `//b` name no entry.
    let kept: Vec<&[u8]> = (!directory.is_empty())
        .then_some(directory)
        .into_iter()
        .chain(components.into_iter().filter(|&c| c != b"."))
        .collect();
    let path = kept.join(&b'/');
    (!path.is_empty()).then_some(Name::Path(path))
}

/// Whether a destination begins with a scheme and its `:`, as RFC 3986
/// writes one: a letter, then letters, digits, `+`, `-` and `.`.
fn has_scheme(destination: &str) -> bool {
    let Some((scheme, _)) = destination.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// The bytes of a text with each `%` and two hexadecimal digits decoded. A
/// `%` that two such digits do not follow stands for itself.
fn percent_decoded(text: &str) -> Vec<u8> {
    let mut decoded = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        rest = match (byte, tail) {
            (b'%', [high, low, after @ ..]) => match (hex(*high), hex(*low)) {
                (Some(high), Some(low)) => {
                    decoded.push(16 * high + low);
                    after
                }
                _ => {
                    decoded.push(byte);
                    tail
                }
            },
            _ => {
                decoded.push(byte);
                tail
            }
        };
    }
    decoded
}

fn hex(digit: u8) -> Option<u8> {
    char::from(digit)
        .to_digit(16)
        .and_then(|value| u8::try_from(value).ok())
}

/// An entry of the tree at the policy commit, as the lookup gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A regular file, executable or not, with its blob.
    File {
        /// The blob's id, which the journal records.
        blob: String,
        /// The size of the blob as stored.
        size: u64,
    },
    /// A symbolic link, which the host never follows.
    SymbolicLink,
    /// A directory.
    Directory,
    /// A submodule.
    Submodule,
}

/// The tree at the policy commit, as a lookup from a path to an entry
/// (AG-2b). `factory-git` answers it from the object database.
pub trait Tree {
    /// What a lookup or a read that failed reports.
    type Error;

    /// The entry whose path is `path`, by its exact bytes, or `None` where
    /// there is none. A path that leads through a symbolic link is the path
    /// of no entry.
    ///
    /// # Errors
    ///
    /// Where the tree cannot be read.
    fn entry(&self, path: &[u8]) -> Result<Option<Entry>, Self::Error>;

    /// The bytes of a blob that [`Tree::entry`] gave.
    ///
    /// # Errors
    ///
    /// Where the blob cannot be read.
    fn blob(&self, blob: &str) -> Result<Vec<u8>, Self::Error>;
}

/// A file of the instruction set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstructionFile {
    /// Its path from the root.
    pub path: Vec<u8>,
    /// Its blob's id.
    pub blob: String,
    /// The size of the blob as stored, which the set's cap counts.
    pub size: u64,
    /// Its text without its HTML comments, which a session is given.
    pub text: String,
}

/// Why a file that an instruction reference names was left out of the set:
/// the first test of admission that it failed, or a name with `..`
/// (AG-2b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// No pattern of `[instructions] directories` admits it.
    NoPattern,
    /// It is a symbolic link.
    SymbolicLink,
    /// It is over the cap for a file.
    OverFileCap,
    /// Its bytes are not valid UTF-8.
    NotUtf8,
    /// It does not fit into what is left of the cap for the set.
    DoesNotFit,
    /// The name has a `..` component, so it was not looked up.
    DotDot,
}

impl Reason {
    /// The words for the reason, as a listing writes them.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NoPattern => "no pattern admits it",
            Self::SymbolicLink => "it is a symbolic link",
            Self::OverFileCap => "it is over the cap for a file",
            Self::NotUtf8 => "it is not valid UTF-8",
            Self::DoesNotFit => "it does not fit the set",
            Self::DotDot => "the name has a `..` component",
        }
    }
}

/// An instruction reference whose file was left out, with the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    /// The path from the root, or for [`Reason::DotDot`] the name as
    /// written.
    pub path: Vec<u8>,
    /// The first test of admission that failed.
    pub reason: Reason,
}

/// The instruction set and what was left out of it (AG-2b, "What is
/// reported").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstructionSet {
    /// The files of the set, `AGENTS.md` first, in the order in which they
    /// joined it.
    pub files: Vec<InstructionFile>,
    /// What was left out, in the order in which it was tried.
    pub left_out: Vec<LeftOut>,
    /// The files of the set in which a comment is closed by nothing within
    /// its HTML block (SEC-4), each of which draws a warning.
    pub unclosed_comments: Vec<Vec<u8>>,
}

impl InstructionSet {
    /// The paths of the files of the set, in order.
    pub fn paths(&self) -> impl Iterator<Item = &[u8]> {
        self.files.iter().map(|file| file.path.as_slice())
    }
}

/// What is wrong with `AGENTS.md` at the policy commit, each of which makes
/// the policy invalid (16.3) and blocks onboarding (20.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AgentsMdError {
    /// The tree holds no `AGENTS.md` at its root.
    #[error("the tree holds no `AGENTS.md` at its root")]
    Missing,
    /// It is a symbolic link, a directory or a submodule. The host follows
    /// no link, so a link to `CLAUDE.md` is one of these.
    #[error("`AGENTS.md` is not a regular file")]
    NotRegularFile,
    /// Its blob is over the cap for a file.
    #[error("`AGENTS.md` is {size} bytes, over the cap of {FILE_CAP} for a file")]
    OverCap {
        /// The size of the blob as stored.
        size: u64,
    },
    /// Its bytes are not valid UTF-8.
    #[error("`AGENTS.md` is not valid UTF-8: byte {offset} starts no character")]
    NotUtf8 {
        /// The offset of the first byte that starts no character.
        offset: usize,
    },
}

/// Why the set was not built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BuildError<E> {
    /// `AGENTS.md` makes the policy invalid.
    #[error(transparent)]
    AgentsMd(AgentsMdError),
    /// The tree could not be read.
    #[error("the tree could not be read")]
    Tree(#[source] E),
}

/// `AGENTS.md` of a tree that the instruction set can start from.
struct Start {
    blob: String,
    size: u64,
    text: String,
}

/// Whether the instruction set of `tree` can start from its `AGENTS.md`
/// (AG-2b): the tree holds it at its root as a regular file, within
/// [`FILE_CAP`], whose bytes are UTF-8. Where it cannot, the policy at that
/// commit is invalid (16.3). Only the blob of `AGENTS.md` is read, and only
/// where its entry passes the tests before the read.
///
/// # Errors
///
/// As [`instruction_set`] for `AGENTS.md` itself.
pub fn agents_md<T: Tree>(tree: &T) -> Result<(), BuildError<T::Error>> {
    start(tree).map(|_| ())
}

fn start<T: Tree>(tree: &T) -> Result<Start, BuildError<T::Error>> {
    let (blob, size) = match tree.entry(AGENTS_MD).map_err(BuildError::Tree)? {
        None => return Err(BuildError::AgentsMd(AgentsMdError::Missing)),
        Some(Entry::File { blob, size }) => (blob, size),
        Some(_) => return Err(BuildError::AgentsMd(AgentsMdError::NotRegularFile)),
    };
    if size > FILE_CAP {
        return Err(BuildError::AgentsMd(AgentsMdError::OverCap { size }));
    }
    let bytes = tree.blob(&blob).map_err(BuildError::Tree)?;
    let text = String::from_utf8(bytes).map_err(|error| {
        BuildError::AgentsMd(AgentsMdError::NotUtf8 {
            offset: error.utf8_error().valid_up_to(),
        })
    })?;
    Ok(Start { blob, size, text })
}

/// The instruction set of the tree at the policy commit, admitted by the
/// patterns of `[instructions] directories` (AG-2a, AG-2b).
///
/// It is `AGENTS.md`, then the files that its instruction references name
/// (level 1), tried in the order in which the references first appear, then
/// those that each level 1 file of the set names (level 2), in the order in
/// which the level 1 files joined. Nothing is followed from a level 2 file
/// or from a file that was left out, and a file is tried once, at the first
/// place it is named. A file joins when a pattern matches its path, it is a
/// regular file, it is within [`FILE_CAP`], its bytes are UTF-8 and it fits
/// into what is left of [`SET_CAP`], tried in that order.
///
/// # Errors
///
/// [`BuildError::AgentsMd`] in each case of `AGENTS.md` itself that AG-2b
/// names, and [`BuildError::Tree`] where the tree cannot be read.
pub fn instruction_set<T: Tree>(
    tree: &T,
    directories: &[PathPattern],
) -> Result<InstructionSet, BuildError<T::Error>> {
    let Start { blob, size, text } = start(tree)?;
    let mut walk = Walk {
        tree,
        directories,
        set: InstructionSet {
            files: Vec::new(),
            left_out: Vec::new(),
            unclosed_comments: Vec::new(),
        },
        tried: BTreeSet::from([AGENTS_MD.to_vec()]),
        dot_dot: BTreeSet::new(),
        used: 0,
    };
    walk.join(AGENTS_MD.to_vec(), blob, size, &text);
    // Level 1 is what `AGENTS.md` names, and level 2 what the level 1 files
    // of the set name; nothing is followed from a level 2 file.
    walk.follow_from(0..1)?;
    let level_1 = 1..walk.set.files.len();
    walk.follow_from(level_1)?;
    Ok(walk.set)
}

struct Walk<'a, T> {
    tree: &'a T,
    directories: &'a [PathPattern],
    set: InstructionSet,
    /// The paths tried so far.
    tried: BTreeSet<Vec<u8>>,
    /// The `..` names listed so far, each with the file that holds it,
    /// since a link's name means another file in another directory.
    dot_dot: BTreeSet<(Vec<u8>, Vec<u8>)>,
    /// The sizes of the files in the set.
    used: u64,
}

impl<T: Tree> Walk<'_, T> {
    fn join(&mut self, path: Vec<u8>, blob: String, size: u64, text: &str) {
        let comments = html_comments(text);
        if comments.unclosed {
            self.set.unclosed_comments.push(path.clone());
        }
        self.used += size;
        self.set.files.push(InstructionFile {
            path,
            blob,
            size,
            text: comments.strip(text),
        });
    }

    /// Tries the files that the files of the set at `holders` name, in
    /// order.
    fn follow_from(&mut self, holders: std::ops::Range<usize>) -> Result<(), BuildError<T::Error>> {
        for holder in holders {
            let file = &self.set.files[holder];
            let holder_path = file.path.clone();
            let names: Vec<Name> = references(&file.text)
                .iter()
                .filter_map(|reference| reference.name(&holder_path))
                .collect();
            for name in names {
                self.try_name(&holder_path, name)?;
            }
        }
        Ok(())
    }

    fn try_name(&mut self, holder: &[u8], name: Name) -> Result<(), BuildError<T::Error>> {
        let path = match name {
            Name::DotDot(name) => {
                if self.dot_dot.insert((holder.to_vec(), name.clone())) {
                    self.left_out(name, Reason::DotDot);
                }
                return Ok(());
            }
            Name::Path(path) => path,
        };
        if self.tried.contains(&path) {
            return Ok(());
        }
        let entry = match self.tree.entry(&path).map_err(BuildError::Tree)? {
            // A name that is no file, or a directory or a submodule, is no
            // instruction reference and is not reported.
            None | Some(Entry::Directory | Entry::Submodule) => return Ok(()),
            Some(entry) => entry,
        };
        self.tried.insert(path.clone());
        if !self.directories.iter().any(|p| p.matches_bytes(&path)) {
            self.left_out(path, Reason::NoPattern);
            return Ok(());
        }
        let Entry::File { blob, size } = entry else {
            self.left_out(path, Reason::SymbolicLink);
            return Ok(());
        };
        if size > FILE_CAP {
            self.left_out(path, Reason::OverFileCap);
            return Ok(());
        }
        let bytes = self.tree.blob(&blob).map_err(BuildError::Tree)?;
        let Ok(text) = String::from_utf8(bytes) else {
            self.left_out(path, Reason::NotUtf8);
            return Ok(());
        };
        if size > SET_CAP - self.used {
            self.left_out(path, Reason::DoesNotFit);
            return Ok(());
        }
        self.join(path, blob, size, &text);
        Ok(())
    }

    fn left_out(&mut self, path: Vec<u8>, reason: Reason) {
        self.set.left_out.push(LeftOut { path, reason });
    }
}
