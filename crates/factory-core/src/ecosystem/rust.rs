//! The `rust` implementation of [`Ecosystem`] (9.5). This file and its tests
//! are the one place in the `factory-*` crates that names a Cargo file or a
//! cargo command; the structural test holds the others to that (19.1).

use std::collections::{BTreeMap, BTreeSet};

use super::{
    AdvisoryDatabase, BuildKey, Content, DependencyFinding, Ecosystem, HostTriple, Part, PartKind,
    Reason, ToolchainFileError, ToolchainLookup,
};
use serde::Deserialize;
use serde::de::{self, Deserializer, IgnoredAny, Unexpected};
use toml::de::DeTable;
use toml::{Table, Value};

/// The ecosystem of a repository that Cargo builds, with rustup's layout of a
/// toolchain (WS-7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rust;

/// The file that names the toolchain. The file `rust-toolchain`, which rustup
/// also reads, is not read (WS-7).
const TOOLCHAIN_FILE: &str = "rust-toolchain.toml";

/// The directory name that `cargo deny` gives the address of RustSec's
/// advisory database (VAL-1a, P-38).
const ADVISORY_DB: &str = "advisory-db-3157b0e258782691";

/// Where `cargo deny` looks for [`ADVISORY_DB`], relative to the home.
const SHOWN_AT: &str = ".cargo/advisory-dbs/advisory-db-3157b0e258782691";

impl Ecosystem for Rust {
    fn toolchain_file(&self) -> &'static str {
        TOOLCHAIN_FILE
    }

    /// Reads the table `[toolchain]` and its keys `channel`, `components` and
    /// `targets`; `profile` may stand there and is tested for nothing. The
    /// toolchain lies at `<channel>-<host triple>`, as rustup names its
    /// directory, and is present when it holds `bin/rustc`, `bin/cargo` and
    /// the line `rust-std-<host triple>` in `lib/rustlib/components`. A
    /// component is present when that file holds its name, or its name with
    /// `-preview` after it, each with `-<host triple>` at the end or without;
    /// a target when it holds `rust-std-<target>` (WS-7, P-39).
    ///
    /// ```
    /// use factory_core::ecosystem::{Ecosystem, HostTriple, Rust};
    ///
    /// let file = b"[toolchain]\nchannel = \"1.100.0\"\ncomponents = [\"clippy\"]\n";
    /// let lookup = Rust.toolchain(file, HostTriple::Aarch64UnknownLinuxGnu)?;
    /// assert_eq!(lookup.directory, "1.100.0-aarch64-unknown-linux-gnu");
    ///
    /// assert!(Rust.toolchain(b"[toolchain]\nchannel = \"stable\"\n", HostTriple::Aarch64UnknownLinuxGnu).is_err());
    /// # Ok::<(), factory_core::ecosystem::ToolchainFileError>(())
    /// ```
    fn toolchain(
        &self,
        file: &[u8],
        host: HostTriple,
    ) -> Result<ToolchainLookup, ToolchainFileError> {
        let refused = |problem: String| ToolchainFileError {
            file: TOOLCHAIN_FILE,
            problem,
        };
        let text = std::str::from_utf8(file).map_err(|error| {
            refused(format!(
                "it is not UTF-8: byte {} starts no character",
                error.valid_up_to()
            ))
        })?;
        let table = DeTable::parse(text)
            .map_err(|error| refused(format!("it is not TOML: {}", error.message())))?;
        let File { toolchain } = File::deserialize(toml::de::Deserializer::from(table))
            .map_err(|error| refused(error.message().to_owned()))?;
        let host = host.as_str();
        let std_of = |target: &str| format!("rust-std-{target}");

        let mut parts = vec![Part {
            kind: PartKind::Toolchain,
            name: std_of(host),
            lines: vec![std_of(host)],
        }];
        parts.extend(toolchain.components.into_iter().map(|Name(name)| Part {
            kind: PartKind::Component,
            lines: vec![
                name.clone(),
                format!("{name}-{host}"),
                format!("{name}-preview"),
                format!("{name}-preview-{host}"),
            ],
            name,
        }));
        parts.extend(toolchain.targets.into_iter().map(|Name(name)| Part {
            kind: PartKind::Target,
            lines: vec![std_of(&name)],
            name,
        }));

        let Name(channel) = toolchain.channel;
        Ok(ToolchainLookup {
            directory: format!("{channel}-{host}"),
            name: channel,
            bin: "bin".to_owned(),
            programs: vec!["bin/rustc".to_owned(), "bin/cargo".to_owned()],
            record: "lib/rustlib/components".to_owned(),
            parts,
        })
    }

    /// `CARGO_HOME` at `.cargo` below the home, where Cargo would put it by
    /// itself, and `CARGO_TARGET_DIR` at the target directory, which lies
    /// outside the workspace (9.3).
    fn build_output(&self, home: &str, target: &str) -> Vec<(&'static str, String)> {
        vec![
            ("CARGO_HOME", format!("{home}/.cargo")),
            ("CARGO_TARGET_DIR", target.to_owned()),
        ]
    }

    /// The index and the downloads of crates.io (SEC-11).
    fn registry_hosts(&self) -> &'static [&'static str] {
        &["index.crates.io", "static.crates.io"]
    }

    /// RustSec's database, under the name that `cargo deny` gives its
    /// address, shown where `cargo deny` looks for it when its configuration
    /// names no `db-path`: below `advisory-dbs` of the `CARGO_HOME` of
    /// [`Ecosystem::build_output`] (VAL-1a, P-38).
    fn advisory_database(&self) -> AdvisoryDatabase {
        AdvisoryDatabase {
            source: "https://github.com/RustSec/advisory-db",
            name: ADVISORY_DB,
            shown_at: SHOWN_AT,
        }
    }

    /// The names under which probe P-43 found cargo, rustup, clippy,
    /// rustfmt, `cargo nextest`, `cargo deny` and `cargo mutants` to read
    /// their configuration unasked (VAL-5j, 11.3).
    fn protected_patterns(&self) -> &'static [&'static str] {
        &[
            "deny.toml",
            "clippy.toml",
            "rust-toolchain.toml",
            ".cargo/**",
            ".clippy.toml",
            "rust-toolchain",
            ".deny.toml",
            "deny.exceptions.toml",
            ".deny.exceptions.toml",
            "rustfmt.toml",
            ".rustfmt.toml",
            "nextest.toml",
        ]
    }

    /// Committed build output (11.3).
    fn denied_patterns(&self) -> &'static [&'static str] {
        &["target/**"]
    }

    /// Cargo takes `build.rs` in the root of a package for its build script
    /// (VAL-5e). The pattern matches at any depth, with no look at whether a
    /// manifest lies beside the file. The file that `package.build` names is
    /// read from the manifests ([`Ecosystem::build_key`]).
    fn build_script_patterns(&self) -> &'static [&'static str] {
        &["build.rs"]
    }

    /// `Cargo.toml` at any depth (VAL-5e).
    fn manifest_patterns(&self) -> &'static [&'static str] {
        &["Cargo.toml"]
    }

    /// `Cargo.lock` at any depth (VAL-5e).
    fn lockfile_patterns(&self) -> &'static [&'static str] {
        &["Cargo.lock"]
    }

    /// `package.build`: a string names a file, `false` or any other value
    /// names none (VAL-5e). A manifest that is not TOML in UTF-8, or whose
    /// `package` is no table, holds no key.
    ///
    /// ```
    /// use factory_core::ecosystem::{BuildKey, Ecosystem, Rust};
    ///
    /// let key = Rust.build_key(b"[package]\nname = \"a\"\nbuild = \"gen.rs\"\n");
    /// assert_eq!(key.file(), Some("gen.rs"));
    /// assert_eq!(Rust.build_key(b"[package]\nname = \"a\"\n"), BuildKey::Absent);
    /// ```
    fn build_key(&self, manifest: &[u8]) -> BuildKey {
        let build = toml_table(manifest).and_then(|mut file| match file.remove("package") {
            Some(Value::Table(mut package)) => package.remove("build"),
            _ => None,
        });
        match build {
            None => BuildKey::Absent,
            Some(Value::String(name)) => BuildKey::File(name),
            Some(other) => BuildKey::Other(other),
        }
    }

    /// The manifest rules of VAL-5g: a new entry of a dependency table, an
    /// entry changed in a key that is not one of `SAME_SOURCE`, and any
    /// change to `[patch]` or `[replace]`. A removed manifest draws nothing.
    fn manifest_findings(
        &self,
        base: Content<'_>,
        candidate: Content<'_>,
    ) -> Vec<DependencyFinding> {
        let (base, candidate) = match sides(base, candidate, Manifest::read) {
            Sides::Same | Sides::Removed => return Vec::new(),
            Sides::Unreadable => return cannot_be_read(),
            Sides::Read(base, candidate) => (base.unwrap_or_default(), candidate),
        };
        let mut new = Vec::new();
        let mut changed = Vec::new();
        for (name, entry) in &candidate.dependencies {
            match base.dependencies.get(name) {
                None => new.push(name.join(".")),
                Some(before) if !same_source(before, entry) => changed.push(name.join(".")),
                Some(_) => {}
            }
        }
        let mut overridden: Vec<String> = candidate
            .overrides
            .keys()
            .chain(base.overrides.keys())
            .filter(|name| base.overrides.get(*name) != candidate.overrides.get(*name))
            .map(|name| name.join("."))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        // A table without entries, added or removed, changes no entry and
        // is a change all the same: it counts as one.
        if overridden.is_empty() && base.override_tables != candidate.override_tables {
            overridden = base
                .override_tables
                .symmetric_difference(&candidate.override_tables)
                .cloned()
                .collect();
        }
        findings([
            (Reason::NewDependency, new),
            (Reason::ChangedSource, changed),
            (Reason::PatchOrReplaceChanged, overridden),
        ])
    }

    /// The lockfile rules of VAL-5g: each pair of `name` and `source` that
    /// the base file does not hold, a new dependency where its name is new
    /// and a changed source otherwise; a changed checksum under the same
    /// name, version and source; and the file removed.
    fn lockfile_findings(
        &self,
        base: Content<'_>,
        candidate: Content<'_>,
    ) -> Vec<DependencyFinding> {
        let (base, candidate) = match sides(base, candidate, Lockfile::read) {
            Sides::Same => return Vec::new(),
            Sides::Removed => return findings([(Reason::LockfileRemoved, Vec::new())]),
            Sides::Unreadable => return cannot_be_read(),
            Sides::Read(base, candidate) => (base.unwrap_or_default(), candidate),
        };
        let names: BTreeSet<&str> = base
            .packages
            .keys()
            .map(|(name, ..)| name.as_str())
            .collect();
        let pairs = |file: &Lockfile| -> BTreeSet<(String, Option<String>)> {
            file.packages
                .keys()
                .map(|(name, _, source)| (name.clone(), source.clone()))
                .collect()
        };
        let base_pairs = pairs(&base);
        let mut new = Vec::new();
        let mut changed = Vec::new();
        for (name, source) in pairs(&candidate).difference(&base_pairs) {
            let line = match source {
                Some(source) => format!("{name} ({source})"),
                None => name.clone(),
            };
            if names.contains(name.as_str()) {
                changed.push(line);
            } else {
                new.push(line);
            }
        }
        let checksums = candidate
            .packages
            .iter()
            .filter(|(package, checksums)| {
                base.packages
                    .get(*package)
                    .is_some_and(|before| before != *checksums)
            })
            .map(|((name, version, _), _)| format!("{name} {version}"))
            .collect();
        findings([
            (Reason::NewDependency, new),
            (Reason::ChangedSource, changed),
            (Reason::ChecksumChanged, checksums),
        ])
    }
}

/// The keys of a dependency entry whose change is not a changed source
/// (VAL-5g). A key that is not one of them draws the flag.
const SAME_SOURCE: &[&str] = &[
    "version",
    "features",
    "default-features",
    "default_features",
    "optional",
    "public",
];

/// The dependency tables of a manifest, at the top level and under each
/// table of `target` (VAL-5g, P-34).
const DEPENDENCY_TABLES: &[&str] = &[
    "dependencies",
    "dev-dependencies",
    "build-dependencies",
    "dev_dependencies",
    "build_dependencies",
];

/// The file as TOML data, where it is TOML in UTF-8.
fn toml_table(bytes: &[u8]) -> Option<Table> {
    toml::from_str(std::str::from_utf8(bytes).ok()?).ok()
}

/// What the two sides of a file are to the dependency rule.
enum Sides<T> {
    /// The two are the same bytes.
    Same,
    /// The candidate does not hold the file.
    Removed,
    /// A side that is there cannot be read.
    Unreadable,
    /// Both are read: the base's where it holds the file, and the
    /// candidate's.
    Read(Option<T>, T),
}

/// Reads both sides of a file with `read`, which says `None` for a file that
/// the host cannot read (VAL-5g).
fn sides<T>(base: Content<'_>, candidate: Content<'_>, read: fn(&[u8]) -> Option<T>) -> Sides<T> {
    let side = |content: Content<'_>| match content {
        Content::Absent => Some(None),
        Content::Unreadable => None,
        Content::Bytes(bytes) => read(bytes).map(Some),
    };
    match (base, candidate) {
        (Content::Bytes(before), Content::Bytes(after)) if before == after => Sides::Same,
        (_, Content::Absent) => Sides::Removed,
        _ => match (side(base), side(candidate)) {
            (Some(base), Some(Some(candidate))) => Sides::Read(base, candidate),
            _ => Sides::Unreadable,
        },
    }
}

fn cannot_be_read() -> Vec<DependencyFinding> {
    findings([(Reason::CannotBeRead, Vec::new())])
}

/// The reasons that drew something, each with the names that drew it. A
/// reason that counts nothing is drawn by being given.
fn findings<const N: usize>(reasons: [(Reason, Vec<String>); N]) -> Vec<DependencyFinding> {
    reasons
        .into_iter()
        .filter(|(reason, names)| !reason.counted() || !names.is_empty())
        .map(|(reason, names)| DependencyFinding { reason, names })
        .collect()
}

/// An entry, as a table: a string is read as a table with that string as
/// its `version` (VAL-5g).
fn entry(value: Value) -> Option<Table> {
    match value {
        Value::String(version) => Some(Table::from_iter([(
            "version".to_owned(),
            Value::String(version),
        )])),
        Value::Table(table) => Some(table),
        _ => None,
    }
}

/// Whether two entries name the same source: they differ in no key but
/// those of [`SAME_SOURCE`].
fn same_source(before: &Table, after: &Table) -> bool {
    let sourced = |table: &Table| -> BTreeMap<String, Value> {
        table
            .iter()
            .filter(|(key, _)| !SAME_SOURCE.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    };
    sourced(before) == sourced(after)
}

/// What the dependency rule reads of a manifest (VAL-5g). Each entry is
/// named by the keys of its table and its own key.
#[derive(Default)]
struct Manifest {
    /// The entries of every dependency table.
    dependencies: BTreeMap<Vec<String>, Table>,
    /// The entries of `[patch.<source>]` and `[replace]`.
    overrides: BTreeMap<Vec<String>, Table>,
    /// The tables `patch.<source>` and `replace` that the file holds, and
    /// `patch` where it holds none of the first, so that an empty one added
    /// or removed is a change too.
    override_tables: BTreeSet<String>,
}

impl Manifest {
    /// The manifest, or `None` where a part that the rule reads has another
    /// shape (VAL-5g).
    fn read(bytes: &[u8]) -> Option<Self> {
        let mut file = toml_table(bytes)?;
        let mut manifest = Self::default();
        manifest.dependency_tables(&[], &mut file)?;
        if let Some(target) = file.remove("target") {
            for (platform, value) in as_table(target)? {
                let mut platform_table = as_table(value)?;
                manifest
                    .dependency_tables(&["target".to_owned(), platform], &mut platform_table)?;
            }
        }
        if let Some(workspace) = file.remove("workspace")
            && let Some(dependencies) = as_table(workspace)?.remove("dependencies")
        {
            manifest.entries(
                false,
                vec!["workspace".to_owned(), "dependencies".to_owned()],
                dependencies,
            )?;
        }
        if let Some(patch) = file.remove("patch") {
            let patch = as_table(patch)?;
            if patch.is_empty() {
                manifest.override_tables.insert("patch".to_owned());
            }
            for (source, table) in patch {
                manifest.override_tables.insert(format!("patch.{source}"));
                manifest.entries(true, vec!["patch".to_owned(), source], table)?;
            }
        }
        if let Some(replace) = file.remove("replace") {
            manifest.override_tables.insert("replace".to_owned());
            manifest.entries(true, vec!["replace".to_owned()], replace)?;
        }
        Some(manifest)
    }

    /// The dependency tables of `table`, at the keys `prefix`.
    fn dependency_tables(&mut self, prefix: &[String], table: &mut Table) -> Option<()> {
        for name in DEPENDENCY_TABLES {
            if let Some(dependencies) = table.remove(*name) {
                let mut keys = prefix.to_vec();
                keys.push((*name).to_owned());
                self.entries(false, keys, dependencies)?;
            }
        }
        Some(())
    }

    /// The entries of the table `value` at `keys`, into the overrides or
    /// the dependencies.
    fn entries(&mut self, overrides: bool, keys: Vec<String>, value: Value) -> Option<()> {
        for (key, value) in as_table(value)? {
            let mut name = keys.clone();
            name.push(key);
            let entry = entry(value)?;
            if overrides {
                self.overrides.insert(name, entry);
            } else {
                self.dependencies.insert(name, entry);
            }
        }
        Some(())
    }
}

fn as_table(value: Value) -> Option<Table> {
    match value {
        Value::Table(table) => Some(table),
        _ => None,
    }
}

/// What the dependency rule reads of a lockfile (VAL-5g): each package by
/// its name, its version and its source, with the checksums that the file
/// holds for it.
#[derive(Default)]
struct Lockfile {
    packages: BTreeMap<(String, String, Option<String>), BTreeSet<Option<String>>>,
}

impl Lockfile {
    /// The lockfile, or `None` where it is not of the format 3 or 4, or a
    /// part that the rule reads has another shape (VAL-5g).
    fn read(bytes: &[u8]) -> Option<Self> {
        let mut file = toml_table(bytes)?;
        if !matches!(file.get("version"), Some(Value::Integer(3 | 4))) {
            return None;
        }
        let mut tables = Vec::new();
        if let Some(packages) = file.remove("package") {
            tables.extend(array_of_tables(packages)?);
        }
        if let Some(patch) = file.remove("patch")
            && let Some(unused) = as_table(patch)?.remove("unused")
        {
            tables.extend(array_of_tables(unused)?);
        }
        let mut lockfile = Self::default();
        for mut table in tables {
            let mut string = |key: &str| match table.remove(key) {
                None => Some(None),
                Some(Value::String(value)) => Some(Some(value)),
                Some(_) => None,
            };
            let (name, version) = (string("name")??, string("version")??);
            let (source, checksum) = (string("source")?, string("checksum")?);
            lockfile
                .packages
                .entry((name, version, source))
                .or_default()
                .insert(checksum);
        }
        Some(lockfile)
    }
}

fn array_of_tables(value: Value) -> Option<Vec<Table>> {
    match value {
        Value::Array(values) => values.into_iter().map(as_table).collect(),
        _ => None,
    }
}

/// The file: the table `[toolchain]` and nothing else.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    toolchain: Toolchain,
}

/// `[toolchain]`. A `path`, or any key that is not one of these four, makes
/// the file one that the host cannot resolve (WS-7).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Toolchain {
    #[serde(deserialize_with = "channel")]
    channel: Name,
    #[serde(default, deserialize_with = "components")]
    components: Vec<Name>,
    #[serde(default, deserialize_with = "targets")]
    targets: Vec<Name>,
    // It names what rustup would install, and the host installs nothing.
    #[serde(default, rename = "profile")]
    _profile: Option<IgnoredAny>,
}

/// A name that has been held to its form.
struct Name(String);

/// A full version: three numbers written in digits, with a dot between them.
fn is_full_version(channel: &str) -> bool {
    let numbers: Vec<&str> = channel.split('.').collect();
    numbers.len() == 3
        && numbers
            .iter()
            .all(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Lowercase letters, digits and hyphens, beginning with a letter.
fn is_component(name: &str) -> bool {
    starts_with_a_letter(name)
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// As a component, with a dot and an underscore as well.
fn is_target(name: &str) -> bool {
    starts_with_a_letter(name)
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'.' | b'_')
        })
}

fn starts_with_a_letter(name: &str) -> bool {
    name.bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_lowercase())
}

fn of_form<E: de::Error>(value: String, form: fn(&str) -> bool, expected: &str) -> Result<Name, E> {
    if form(&value) {
        Ok(Name(value))
    } else {
        Err(E::invalid_value(Unexpected::Str(&value), &expected))
    }
}

fn channel<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Name, D::Error> {
    of_form(
        String::deserialize(deserializer)?,
        is_full_version,
        "a full version, three numbers with a dot between them, as `1.100.0`",
    )
}

fn components<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Name>, D::Error> {
    names(
        deserializer,
        is_component,
        "a component: lowercase letters, digits and hyphens, beginning with a letter",
    )
}

fn targets<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Name>, D::Error> {
    names(
        deserializer,
        is_target,
        "a target: lowercase letters, digits, hyphens, dots and underscores, beginning with a letter",
    )
}

/// A list of names, each of which is held to `form`.
fn names<'de, D: Deserializer<'de>>(
    deserializer: D,
    form: fn(&str) -> bool,
    expected: &str,
) -> Result<Vec<Name>, D::Error> {
    Vec::<String>::deserialize(deserializer)?
        .into_iter()
        .map(|name| of_form(name, form, expected))
        .collect()
}
