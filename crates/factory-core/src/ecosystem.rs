//! `Ecosystem`, the interface behind which everything specific to a
//! language's toolchain sits (SPEC 9.5), with `rust` as its one
//! implementation.
//!
//! Each function is pure: it is given bytes that another crate read and
//! returns data. Where the answer lies on the host's disk, as for the
//! toolchain, it returns what to look for, and `factory-daemon` looks (WS-7,
//! 19.1). What this build holds of the interface is the toolchain, the
//! environment for build output, the registry's hosts, the paths of the
//! integrity check that the ecosystem names (11.3, VAL-5e, VAL-5j), the build
//! script that a manifest names, what the dependency rule finds in a
//! manifest and a lockfile (VAL-5e, VAL-5g) and the advisory database with
//! where a worker is shown it (VAL-1a); the other concerns of 9.5 join
//! it in the change that builds each.

mod rust;

pub use rust::Rust;

use std::fmt;

/// The ecosystem of one repository, which its policy names (9.5).
pub trait Ecosystem {
    /// The path, from the root of a tree, of the file that names the
    /// toolchain. A tree without it names no toolchain (WS-7).
    fn toolchain_file(&self) -> &'static str;

    /// What the host looks for, below the toolchains directory, to find the
    /// toolchain that `file` names on a host of `host` (WS-7).
    ///
    /// # Errors
    ///
    /// What is wrong with the file where it names no toolchain that the host
    /// can look for. It counts as a missing toolchain (WS-7).
    fn toolchain(
        &self,
        file: &[u8],
        host: HostTriple,
    ) -> Result<ToolchainLookup, ToolchainFileError>;

    /// The variables of the environment for build output and caches (9.3),
    /// for a command whose home is `home` and whose target directory is
    /// `target`, both as the worker sees them. The caches lie below the home,
    /// so a new home is new caches too.
    fn build_output(&self, home: &str, target: &str) -> Vec<(&'static str, String)>;

    /// The hosts of the package registry, which join the egress allowlist
    /// of every sandbox instance (SEC-11).
    fn registry_hosts(&self) -> &'static [&'static str];

    /// The advisory database that the host fetches and shows a worker
    /// (VAL-1, VAL-1a).
    fn advisory_database(&self) -> AdvisoryDatabase;

    /// The patterns of the built-in protected-path list that name a file
    /// under which the toolchain or a check tool reads its configuration
    /// (VAL-5j). They join the patterns of the list that every ecosystem
    /// shares ([`crate::integrity::PROTECTED`]).
    fn protected_patterns(&self) -> &'static [&'static str];

    /// The patterns of the built-in deny list that name build output (11.3).
    /// They join the patterns that every ecosystem shares
    /// ([`crate::integrity::DENIED`]).
    fn denied_patterns(&self) -> &'static [&'static str];

    /// The patterns that name a build script by its name alone (VAL-5e).
    fn build_script_patterns(&self) -> &'static [&'static str];

    /// The patterns that name a manifest: a file that can name a build
    /// script and that the dependency rule reads (VAL-5e).
    fn manifest_patterns(&self) -> &'static [&'static str];

    /// The patterns that name a lockfile, which the dependency rule reads
    /// (VAL-5e).
    fn lockfile_patterns(&self) -> &'static [&'static str];

    /// The key of `manifest` that names its build script, as data (VAL-5e).
    /// A manifest that the host cannot read names none.
    fn build_key(&self, manifest: &[u8]) -> BuildKey;

    /// What the dependency rule finds in a manifest at the base and in the
    /// candidate (VAL-5g): each reason that the file draws, with the
    /// entries that drew it.
    fn manifest_findings(
        &self,
        base: Content<'_>,
        candidate: Content<'_>,
    ) -> Vec<DependencyFinding>;

    /// What the dependency rule finds in a lockfile at the base and in the
    /// candidate (VAL-5g).
    fn lockfile_findings(
        &self,
        base: Content<'_>,
        candidate: Content<'_>,
    ) -> Vec<DependencyFinding>;
}

/// The advisory database of an ecosystem (VAL-1, VAL-1a).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdvisoryDatabase {
    /// The address that the host's `git` fetches it from.
    pub source: &'static str,
    /// The name of the directory of the host's clone, below
    /// `advisory-dbs/` of the data directory (9.1): the name under which the
    /// check tool looks for it.
    pub name: &'static str,
    /// Where a sandbox instance shows the clone read-only, relative to the
    /// home of the instance. The directory above it is the instance's own.
    pub shown_at: &'static str,
}

/// The key of a manifest that names its build script (VAL-5e), compared as
/// data: a change of it is flagged whatever the old and the new value.
#[derive(Debug, Clone, PartialEq)]
pub enum BuildKey {
    /// The manifest does not hold the key, or cannot be read.
    Absent,
    /// A string, which names a file relative to the manifest's directory.
    File(String),
    /// Another value, which names no file.
    Other(toml::Value),
}

impl BuildKey {
    /// The name of the file that the key names, as the manifest writes it.
    #[must_use]
    pub fn file(&self) -> Option<&str> {
        match self {
            Self::File(name) => Some(name),
            Self::Absent | Self::Other(_) => None,
        }
    }
}

/// What a file is on one side of the diff, to a rule that reads its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content<'a> {
    /// The tree holds nothing at the path.
    Absent,
    /// The tree holds something that the host does not read as a file: a
    /// symbolic link (VAL-5f), or a file whose bytes it was not given.
    Unreadable,
    /// The bytes of a regular file.
    Bytes(&'a [u8]),
}

/// Why the dependency rule flagged a file (VAL-5g). The order is that in
/// which the listing names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reason {
    /// An entry or a package that the base file did not hold.
    NewDependency,
    /// An entry that changed in a key that names a source, or a package
    /// from another place.
    ChangedSource,
    /// A change to `[patch]` or `[replace]`.
    PatchOrReplaceChanged,
    /// A checksum that changed under the same package.
    ChecksumChanged,
    /// A lockfile that the candidate removes.
    LockfileRemoved,
    /// A file that the host cannot read as a manifest or a lockfile.
    CannotBeRead,
}

impl Reason {
    /// Every reason, in the order of the listing.
    pub const ALL: [Self; 6] = [
        Self::NewDependency,
        Self::ChangedSource,
        Self::PatchOrReplaceChanged,
        Self::ChecksumChanged,
        Self::LockfileRemoved,
        Self::CannotBeRead,
    ];

    /// The reason in the host's words, as the listing writes it outside the
    /// fence (VAL-5g).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::NewDependency => "new dependency",
            Self::ChangedSource => "changed source",
            Self::PatchOrReplaceChanged => "patch or replace changed",
            Self::ChecksumChanged => "checksum changed",
            Self::LockfileRemoved => "lockfile removed",
            Self::CannotBeRead => "cannot be read",
        }
    }

    /// Whether a line of the listing counts the entries or packages that
    /// drew the reason: the first four do (VAL-5g, GH-5c).
    #[must_use]
    pub const fn counted(self) -> bool {
        !matches!(self, Self::LockfileRemoved | Self::CannotBeRead)
    }
}

/// One reason for which the dependency rule flagged a file (VAL-5g).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyFinding {
    /// The reason.
    pub reason: Reason,
    /// The entries or packages that drew it, as the file names them, for the
    /// journal: text that an agent chose. Empty for a reason that counts
    /// nothing.
    pub names: Vec<String>,
}

/// The host triple of the architecture that `sf` was built for (WS-7, 4.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostTriple {
    /// `x86_64-unknown-linux-gnu`.
    X86_64UnknownLinuxGnu,
    /// `aarch64-unknown-linux-gnu`.
    Aarch64UnknownLinuxGnu,
}

impl HostTriple {
    /// The triple of this build, where it is one of a Linux host (4.4).
    pub const THIS: Option<Self> = if cfg!(not(target_os = "linux")) {
        None
    } else if cfg!(target_arch = "x86_64") {
        Some(Self::X86_64UnknownLinuxGnu)
    } else if cfg!(target_arch = "aarch64") {
        Some(Self::Aarch64UnknownLinuxGnu)
    } else {
        None
    };

    /// The triple as it is written.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::X86_64UnknownLinuxGnu => "x86_64-unknown-linux-gnu",
            Self::Aarch64UnknownLinuxGnu => "aarch64-unknown-linux-gnu",
        }
    }
}

impl fmt::Display for HostTriple {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What the host looks for to find one toolchain (WS-7). Every path is
/// relative and uses `/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolchainLookup {
    /// The toolchain as the file names it, for a report.
    pub name: String,
    /// The toolchain's directory, below the toolchains directory.
    pub directory: String,
    /// The directory, below the toolchain's, that goes first on the worker
    /// `PATH`.
    pub bin: String,
    /// The programs, below the toolchain's directory, each of which is a
    /// regular file that the factory's user may execute.
    pub programs: Vec<String>,
    /// The file, below the toolchain's directory, that records what the
    /// toolchain holds, one name to a line.
    pub record: String,
    /// What the record holds: each part is present when the record holds one
    /// of its lines.
    pub parts: Vec<Part>,
}

/// One thing that the record of a toolchain holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// What it is to the toolchain.
    pub kind: PartKind,
    /// Its name, as a report gives it.
    pub name: String,
    /// The lines of the record, any one of which makes it present.
    pub lines: Vec<String>,
}

/// What a part of a toolchain is, by which a missing one is reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartKind {
    /// A part of the toolchain itself: without it the toolchain is missing.
    Toolchain,
    /// A component that the file names.
    Component,
    /// A target that the file names.
    Target,
}

/// What is wrong with the file that names the toolchain (WS-7).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{file}` names no toolchain that the host can look for: {problem}")]
pub struct ToolchainFileError {
    /// The file, as [`Ecosystem::toolchain_file`] names it.
    pub file: &'static str,
    /// What is wrong with it.
    pub problem: String,
}
