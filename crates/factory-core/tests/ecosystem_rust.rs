//! The `rust` implementation of `Ecosystem`: what `rust-toolchain.toml` names
//! and what the host looks for (SPEC WS-7, 9.5); the build script that
//! `package.build` names (VAL-5e); and the dependency rule (VAL-5g) with the
//! tables and the properties of its row of 19.4.

use factory_core::ecosystem::{
    AdvisoryDatabase, BuildKey, Content, DependencyFinding, Ecosystem, HostTriple, Part, PartKind,
    Reason, Rust, ToolchainLookup,
};
use proptest::prelude::*;

const LINUX_X86: HostTriple = HostTriple::X86_64UnknownLinuxGnu;

fn lookup(file: &str) -> ToolchainLookup {
    Rust.toolchain(file.as_bytes(), LINUX_X86)
        .unwrap_or_else(|error| panic!("{file:?} is refused: {error}"))
}

#[test]
fn a_full_version_names_rustups_directory_for_the_host() {
    let found = lookup("[toolchain]\nchannel = \"1.100.0\"\n");

    assert_eq!(found.name, "1.100.0");
    assert_eq!(found.directory, "1.100.0-x86_64-unknown-linux-gnu");
    assert_eq!(found.bin, "bin");
    assert_eq!(found.programs, ["bin/rustc", "bin/cargo"]);
    assert_eq!(found.record, "lib/rustlib/components");
    assert_eq!(
        found.parts,
        [Part {
            kind: PartKind::Toolchain,
            name: "rust-std-x86_64-unknown-linux-gnu".to_owned(),
            lines: vec!["rust-std-x86_64-unknown-linux-gnu".to_owned()],
        }]
    );
}

#[test]
fn cargo_keeps_its_home_below_the_home_and_builds_into_the_target_directory() {
    assert_eq!(
        Rust.build_output("/home/worker", "/target"),
        [
            ("CARGO_HOME", "/home/worker/.cargo".to_owned()),
            ("CARGO_TARGET_DIR", "/target".to_owned()),
        ]
    );
}

#[test]
fn the_registry_is_crates_io() {
    assert_eq!(
        Rust.registry_hosts(),
        ["index.crates.io", "static.crates.io"]
    );
}

#[test]
fn the_advisory_database_is_rustsecs_shown_where_cargo_deny_looks_below_the_home() {
    assert_eq!(
        Rust.advisory_database(),
        AdvisoryDatabase {
            source: "https://github.com/RustSec/advisory-db",
            name: "advisory-db-3157b0e258782691",
            shown_at: ".cargo/advisory-dbs/advisory-db-3157b0e258782691",
        }
    );
    // Below the `CARGO_HOME` of the build output (9.3, VAL-1a).
    let cargo_home = Rust
        .build_output("/home/worker", "/target")
        .into_iter()
        .find(|(key, _)| *key == "CARGO_HOME")
        .map(|(_, value)| value)
        .unwrap_or_default();
    assert_eq!(
        format!("/home/worker/{}", Rust.advisory_database().shown_at),
        format!("{cargo_home}/advisory-dbs/advisory-db-3157b0e258782691")
    );
}

#[test]
fn the_file_is_rust_toolchain_toml_at_the_root() {
    assert_eq!(Rust.toolchain_file(), "rust-toolchain.toml");
}

#[test]
fn the_host_triple_names_the_directory_and_the_standard_library() {
    let found = Rust
        .toolchain(
            b"[toolchain]\nchannel = \"1.97.1\"\n",
            HostTriple::Aarch64UnknownLinuxGnu,
        )
        .expect("a valid file");

    assert_eq!(found.directory, "1.97.1-aarch64-unknown-linux-gnu");
    assert_eq!(found.parts[0].lines, ["rust-std-aarch64-unknown-linux-gnu"]);
    assert_eq!(
        HostTriple::Aarch64UnknownLinuxGnu.to_string(),
        "aarch64-unknown-linux-gnu"
    );
}

#[test]
fn a_component_is_found_under_its_four_names_and_a_target_by_its_standard_library() {
    let found = lookup(
        "[toolchain]\nchannel = \"1.100.0\"\nprofile = \"minimal\"\n\
         components = [\"clippy\", \"rust-src\", \"llvm-tools-preview\"]\n\
         targets = [\"wasm32-wasip1\", \"thumbv7em-none-eabihf\", \"x86_64-unknown-linux-musl\"]\n",
    );

    let component = |name: &str, lines: [&str; 4]| Part {
        kind: PartKind::Component,
        name: name.to_owned(),
        lines: lines.map(str::to_owned).to_vec(),
    };
    let target = |name: &str| Part {
        kind: PartKind::Target,
        name: name.to_owned(),
        lines: vec![format!("rust-std-{name}")],
    };
    assert_eq!(
        found.parts[1..],
        [
            component(
                "clippy",
                [
                    "clippy",
                    "clippy-x86_64-unknown-linux-gnu",
                    "clippy-preview",
                    "clippy-preview-x86_64-unknown-linux-gnu",
                ]
            ),
            component(
                "rust-src",
                [
                    "rust-src",
                    "rust-src-x86_64-unknown-linux-gnu",
                    "rust-src-preview",
                    "rust-src-preview-x86_64-unknown-linux-gnu",
                ]
            ),
            component(
                "llvm-tools-preview",
                [
                    "llvm-tools-preview",
                    "llvm-tools-preview-x86_64-unknown-linux-gnu",
                    "llvm-tools-preview-preview",
                    "llvm-tools-preview-preview-x86_64-unknown-linux-gnu",
                ]
            ),
            target("wasm32-wasip1"),
            target("thumbv7em-none-eabihf"),
            target("x86_64-unknown-linux-musl"),
        ]
    );
}

#[test]
fn a_profile_is_tested_for_nothing_and_the_lists_may_be_empty() {
    for (file, directory, parts) in [
        (
            "[toolchain]\nchannel = \"1.100.0\"\nprofile = \"default\"\n",
            "1.100.0",
            1,
        ),
        (
            "[toolchain]\nchannel = \"1.100.0\"\nprofile = 3\n",
            "1.100.0",
            1,
        ),
        (
            "[toolchain]\nchannel = \"1.100.0\"\ncomponents = []\ntargets = []\n",
            "1.100.0",
            1,
        ),
        ("toolchain = { channel = \"1.100.0\" }\n", "1.100.0", 1),
        ("[toolchain]\nchannel = \"0.0.0\"\n", "0.0.0", 1),
        (
            "[toolchain]\nchannel = \"10.200.30\"\ncomponents = [\"a\", \"a1-b2\"]\ntargets = [\"a._-9\"]\n",
            "10.200.30",
            4,
        ),
    ] {
        let found = lookup(file);
        assert_eq!(
            found.directory,
            format!("{directory}-x86_64-unknown-linux-gnu"),
            "{file:?}"
        );
        assert_eq!(found.parts.len(), parts, "{file:?}");
    }
}

/// The problem that the host reports for `file`, which it cannot resolve.
fn refused(file: &[u8]) -> String {
    let Err(error) = Rust.toolchain(file, LINUX_X86) else {
        panic!("{:?} is resolved", String::from_utf8_lossy(file));
    };
    assert_eq!(error.file, "rust-toolchain.toml");
    assert!(
        error
            .to_string()
            .starts_with("`rust-toolchain.toml` names no toolchain that the host can look for: "),
        "{error}"
    );
    error.problem
}

#[test]
fn a_file_that_the_host_cannot_resolve_says_what_is_wrong_with_it() {
    let cases: &[(&[u8], &str)] = &[
        (b"[toolchain\n", "TOML"),
        (b"\xFF", "UTF-8"),
        (b"", "`toolchain`"),
        (b"channel = \"1.100.0\"\n", "`channel`"),
        (b"[toolchain]\n", "`channel`"),
        (b"[toolchain]\ncomponents = [\"clippy\"]\n", "`channel`"),
        (
            b"[toolchain]\nchannel = \"1.100.0\"\npath = \"/opt/rust\"\n",
            "`path`",
        ),
        (b"[toolchain]\nchannel = \"1.100.0\"\n[other]\n", "`other`"),
        (
            b"[toolchain]\nchannel = \"1.100.0\"\nextra = 1\n",
            "`extra`",
        ),
        (b"[toolchain]\nchannel = 1\n", "integer"),
        (
            b"[toolchain]\nchannel = \"1.100.0\"\ncomponents = \"clippy\"\n",
            "sequence",
        ),
        (
            b"[toolchain]\nchannel = \"1.100.0\"\ntargets = [1]\n",
            "integer",
        ),
    ];
    for (file, said) in cases {
        let problem = refused(file);
        assert!(
            problem.contains(said),
            "{:?}: {problem}",
            String::from_utf8_lossy(file)
        );
    }
}

#[test]
fn a_channel_that_is_no_full_version_is_refused() {
    for channel in [
        "stable",
        "beta",
        "nightly",
        "1.100",
        "1",
        "1.100.0.1",
        "1..0",
        ".1.0",
        "1.0.",
        "1.100.x",
        "v1.100.0",
        "1.100.0-x86_64-unknown-linux-gnu",
        "nightly-2026-11-20",
        "1.100.0 ",
        "１.100.0",
        "",
    ] {
        let problem = refused(format!("[toolchain]\nchannel = {channel:?}\n").as_bytes());
        assert!(problem.contains("a full version"), "{channel:?}: {problem}");
        assert!(
            problem.contains(&format!("{channel:?}")),
            "{channel:?}: {problem}"
        );
    }
}

#[test]
fn a_component_or_a_target_of_another_form_is_refused() {
    for component in [
        "", "Clippy", "1clippy", "-clippy", "clip_py", "clip.py", "clip py", "../x", "é",
    ] {
        let problem = refused(
            format!(
                "[toolchain]\nchannel = \"1.100.0\"\ncomponents = [\"clippy\", {component:?}]\n"
            )
            .as_bytes(),
        );
        assert!(problem.contains("a component"), "{component:?}: {problem}");
    }
    for target in ["", "X86_64", "1x", ".x", "_x", "-x", "x/y", "x y", "../x"] {
        let problem = refused(
            format!("[toolchain]\nchannel = \"1.100.0\"\ntargets = [{target:?}]\n").as_bytes(),
        );
        assert!(problem.contains("a target"), "{target:?}: {problem}");
    }
}

// The build script that a manifest names (VAL-5e).

#[test]
fn package_build_names_a_file_and_any_other_value_names_none() {
    let key = |text: &str| Rust.build_key(text.as_bytes());

    assert_eq!(
        key("[package]\nname = \"a\"\nbuild = \"gen.rs\"\n"),
        BuildKey::File("gen.rs".to_owned())
    );
    assert_eq!(
        key("package = { build = 'x/../g.rs' }").file(),
        Some("x/../g.rs")
    );
    assert_eq!(
        key("[package]\nbuild = false\n"),
        BuildKey::Other(toml::Value::Boolean(false))
    );
    assert_eq!(key("[package]\nbuild = false\n").file(), None);
    assert_eq!(key("[package]\nname = \"a\"\n"), BuildKey::Absent);
    assert_eq!(key("[lib]\nbuild = \"gen.rs\"\n"), BuildKey::Absent);
    assert_eq!(key("package = \"build\"\n"), BuildKey::Absent);
    assert_eq!(key("[package\n"), BuildKey::Absent);
    assert_eq!(Rust.build_key(b"build = \"\xFF\"\n"), BuildKey::Absent);
    assert_eq!(BuildKey::Absent.file(), None);
}

#[test]
fn the_dependency_rule_reads_cargo_toml_and_cargo_lock() {
    assert_eq!(Rust.manifest_patterns(), ["Cargo.toml"]);
    assert_eq!(Rust.lockfile_patterns(), ["Cargo.lock"]);
}

// The dependency rule (VAL-5g).

/// The reasons that a manifest draws, each with its count where it has one.
fn manifest(base: Option<&str>, candidate: Option<&str>) -> Vec<(Reason, usize)> {
    counted(&Rust.manifest_findings(content(base), content(candidate)))
}

fn lockfile(base: Option<&str>, candidate: Option<&str>) -> Vec<(Reason, usize)> {
    counted(&Rust.lockfile_findings(content(base), content(candidate)))
}

fn content(text: Option<&str>) -> Content<'_> {
    text.map_or(Content::Absent, |text| Content::Bytes(text.as_bytes()))
}

fn counted(findings: &[DependencyFinding]) -> Vec<(Reason, usize)> {
    findings
        .iter()
        .map(|finding| (finding.reason, finding.names.len()))
        .collect()
}

fn names(findings: &[DependencyFinding]) -> Vec<(Reason, Vec<&str>)> {
    findings
        .iter()
        .map(|finding| {
            (
                finding.reason,
                finding.names.iter().map(String::as_str).collect(),
            )
        })
        .collect()
}

const PACKAGE: &str = "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

/// A manifest of [`PACKAGE`] with `rest` after it.
fn with(rest: &str) -> String {
    format!("{PACKAGE}{rest}")
}

#[test]
fn the_table_of_a_manifest() {
    let base = with("[dependencies]\ncfg-if = \"1\"\n");
    let row = |candidate: &str| manifest(Some(&base), Some(&with(candidate)));

    // `cfg-if = "1"` added to `[dev-dependencies]`.
    assert_eq!(
        row("[dependencies]\ncfg-if = \"1\"\n[dev-dependencies]\ncfg-if = \"1\"\n"),
        [(Reason::NewDependency, 1)]
    );
    // Another version requirement, or features and `optional`.
    assert_eq!(row("[dependencies]\ncfg-if = \"1.0.5\"\n"), []);
    assert_eq!(
        row("[dependencies]\ncfg-if = { version = \"1\", features = [\"x\"], optional = true }\n"),
        []
    );
    // A `git` or a `package` beside the version.
    assert_eq!(
        row("[dependencies]\ncfg-if = { version = \"1\", git = \"https://example.com/c\" }\n"),
        [(Reason::ChangedSource, 1)]
    );
    assert_eq!(
        row("[dependencies]\ncfg-if = { version = \"1\", package = \"other\" }\n"),
        [(Reason::ChangedSource, 1)]
    );
    // An entry moved to another table, or given another key.
    assert_eq!(
        row("[dev-dependencies]\ncfg-if = \"1\"\n"),
        [(Reason::NewDependency, 1)]
    );
    assert_eq!(
        row("[dependencies]\ncfg_if = \"1\"\n"),
        [(Reason::NewDependency, 1)]
    );
    // A crate of the same repository by its path.
    assert_eq!(
        row("[dependencies]\ncfg-if = \"1\"\ncore = { path = \"../core\" }\n"),
        [(Reason::NewDependency, 1)]
    );
    // An entry removed.
    assert_eq!(row(""), []);
    assert_eq!(row("[dependencies]\n"), []);
}

#[test]
fn an_entry_of_patch_added_removed_or_given_another_version_is_flagged() {
    let base = with("[patch.crates-io]\ncfg-if = { path = \"p\" }\n");
    let row = |candidate: &str| manifest(Some(&base), Some(&with(candidate)));
    let patch = |count| vec![(Reason::PatchOrReplaceChanged, count)];

    assert_eq!(
        row("[patch.crates-io]\ncfg-if = { path = \"p\" }\nlibc = { path = \"l\" }\n"),
        patch(1)
    );
    assert_eq!(row("[patch.crates-io]\n"), patch(1));
    assert_eq!(row(""), patch(1));
    assert_eq!(
        row("[patch.crates-io]\ncfg-if = { path = \"p\", version = \"1.0.99\" }\n"),
        patch(1)
    );
    assert_eq!(
        row(
            "[patch.crates-io]\ncfg-if = { path = \"q\" }\n[replace]\n\"libc:0.2.0\" = \"0.2.1\"\n"
        ),
        patch(2)
    );
    // The same table written in another way.
    assert_eq!(row("[patch]\ncrates-io.cfg-if.path = \"p\"\n"), []);
    // A table without entries added or removed.
    assert_eq!(
        manifest(Some(PACKAGE), Some(&with("[patch.crates-io]\n"))),
        patch(1)
    );
    assert_eq!(
        manifest(Some(PACKAGE), Some(&with("[replace]\n"))),
        patch(1)
    );
    assert_eq!(
        manifest(
            Some(&with("[patch.a]\n[patch.b]\n")),
            Some(&with("[patch.a]\n"))
        ),
        patch(1)
    );
    // `[replace]`, an entry changed in its version.
    assert_eq!(
        manifest(
            Some(&with("[replace]\n\"cfg-if:1.0.5\" = { path = \"c\" }\n")),
            Some(&with(
                "[replace]\n\"cfg-if:1.0.5\" = { path = \"c\", version = \"2\" }\n"
            ))
        ),
        patch(1)
    );
}

#[test]
fn every_dependency_table_counts_alike() {
    for table in [
        "dependencies",
        "dev-dependencies",
        "build-dependencies",
        "dev_dependencies",
        "build_dependencies",
        "target.'cfg(unix)'.dependencies",
        "target.'cfg(unix)'.dev-dependencies",
        "target.'cfg(unix)'.build-dependencies",
        "target.'cfg(unix)'.dev_dependencies",
        "target.'cfg(unix)'.build_dependencies",
        "target.x86_64-unknown-linux-gnu.dependencies",
        "workspace.dependencies",
    ] {
        let candidate = with(&format!("[{table}]\ncfg-if = \"1\"\nlibc = \"0.2\"\n"));
        assert_eq!(
            manifest(Some(PACKAGE), Some(&candidate)),
            [(Reason::NewDependency, 2)],
            "{table}"
        );
        // The same file at the base: no flag.
        assert_eq!(manifest(Some(&candidate), Some(&candidate)), [], "{table}");
    }
    // A table that cargo ignores, and the tables that name no package.
    assert_eq!(
        manifest(
            Some(PACKAGE),
            Some(&with(
                "[bogus-dependencies]\nx = \"1\"\n[target.'cfg(unix)'.bogus]\ny = \"1\"\n\
                 [features]\nextra = [\"dep:z\"]\n[profile.dev]\nopt-level = 1\n\
                 [lints.rust]\nunsafe_code = \"forbid\"\n[workspace]\nmembers = [\"m\"]\n"
            ))
        ),
        []
    );
}

#[test]
fn a_move_from_the_underscore_spelling_is_a_new_dependency() {
    assert_eq!(
        manifest(
            Some(&with("[dev_dependencies]\ncfg-if = \"1\"\n")),
            Some(&with("[dev-dependencies]\ncfg-if = \"1\"\n"))
        ),
        [(Reason::NewDependency, 1)]
    );
}

#[test]
fn a_key_that_is_not_one_of_the_six_is_a_changed_source() {
    let base = with("[dependencies]\ncfg-if = \"1\"\n");
    for key in [
        "git = \"g\"",
        "branch = \"b\"",
        "tag = \"t\"",
        "rev = \"r\"",
        "path = \"p\"",
        "registry = \"r\"",
        "registry-index = \"https://example.com/index\"",
        "package = \"p\"",
        "workspace = true",
        "base = \"b\"",
        "artifact = \"bin\"",
        "lib = true",
        "target = \"t\"",
        "bogus-key = 1",
    ] {
        let candidate = with(&format!(
            "[dependencies]\ncfg-if = {{ version = \"1\", {key} }}\n"
        ));
        assert_eq!(
            manifest(Some(&base), Some(&candidate)),
            [(Reason::ChangedSource, 1)],
            "{key}"
        );
        // Removed, too.
        assert_eq!(
            manifest(Some(&candidate), Some(&base)),
            [(Reason::ChangedSource, 1)],
            "{key}"
        );
    }
    for key in [
        "features = [\"x\"]",
        "default-features = false",
        "default_features = false",
        "optional = true",
        "public = true",
    ] {
        let candidate = with(&format!(
            "[dependencies]\ncfg-if = {{ version = \"2\", {key} }}\n"
        ));
        assert_eq!(manifest(Some(&base), Some(&candidate)), [], "{key}");
    }
}

#[test]
fn a_manifest_that_the_base_tree_does_not_hold_is_flagged_for_its_entries_alone() {
    assert_eq!(manifest(None, Some(PACKAGE)), []);
    assert_eq!(
        manifest(
            None,
            Some(&with(
                "[dependencies]\na = \"1\"\nb = \"1\"\n[patch.crates-io]\nc = { path = \"c\" }\n"
            ))
        ),
        [
            (Reason::NewDependency, 2),
            (Reason::PatchOrReplaceChanged, 1)
        ]
    );
    // A removed manifest, and a removed entry, draw nothing.
    assert_eq!(
        manifest(Some(&with("[dependencies]\na = \"1\"\n")), None),
        []
    );
}

#[test]
fn the_journal_names_each_entry_by_its_table_and_its_key() {
    let findings = Rust.manifest_findings(
        Content::Bytes(
            with("[dependencies]\na = \"1\"\n[patch.crates-io]\np = \"1\"\n").as_bytes(),
        ),
        Content::Bytes(
            with(
                "[dependencies]\na = { version = \"1\", git = \"g\" }\n\
                 [target.'cfg(unix)'.dev-dependencies]\nb = \"1\"\n\
                 [patch.crates-io]\np = \"2\"\n",
            )
            .as_bytes(),
        ),
    );
    assert_eq!(
        names(&findings),
        [
            (
                Reason::NewDependency,
                vec!["target.cfg(unix).dev-dependencies.b"]
            ),
            (Reason::ChangedSource, vec!["dependencies.a"]),
            (Reason::PatchOrReplaceChanged, vec!["patch.crates-io.p"]),
        ]
    );
}

#[test]
fn a_manifest_of_another_shape_cannot_be_read() {
    let unreadable = [(Reason::CannotBeRead, 0)];
    for rest in [
        "dependencies = \"x\"",
        "dev-dependencies = 1",
        "build-dependencies = []",
        "dev_dependencies = \"x\"",
        "build_dependencies = \"x\"",
        "target = \"x\"",
        "target.x = \"y\"",
        "[target.x]\ndependencies = \"y\"",
        "[target.x]\nbuild_dependencies = \"y\"",
        "workspace = \"x\"",
        "[workspace]\ndependencies = \"x\"",
        "patch = \"x\"",
        "patch.crates-io = \"x\"",
        "replace = 1",
        "[dependencies]\na = 1",
        "[dependencies]\na = [\"1\"]",
        "[workspace.dependencies]\na = true",
        "[patch.crates-io]\na = 1",
        "[replace]\na = []",
        "[target.x.dependencies]\na = 1",
    ] {
        // Before `[package]`, so that a key stands at the top level.
        let file = format!("{rest}\n{PACKAGE}");
        assert_eq!(manifest(Some(PACKAGE), Some(&file)), unreadable, "{rest}");
        assert_eq!(manifest(None, Some(&file)), unreadable, "{rest}");
        // Readable on one side alone.
        assert_eq!(manifest(Some(&file), Some(PACKAGE)), unreadable, "{rest}");
        // Removed: nothing, as a removed manifest draws nothing.
        assert_eq!(manifest(Some(&file), None), [], "{rest}");
    }
    for file in ["[package\n", "a = \"\u{1}\n"] {
        assert_eq!(manifest(Some(PACKAGE), Some(file)), unreadable, "{file:?}");
    }
    assert_eq!(
        counted(&Rust.manifest_findings(
            Content::Bytes(PACKAGE.as_bytes()),
            Content::Bytes(b"a = \"\xFF\"\n")
        )),
        unreadable
    );
    // A symbolic link, on either side or both.
    let link = Content::Unreadable;
    let file = Content::Bytes(PACKAGE.as_bytes());
    for (base, candidate) in [
        (Content::Absent, link),
        (file, link),
        (link, file),
        (link, link),
    ] {
        assert_eq!(
            counted(&Rust.manifest_findings(base, candidate)),
            unreadable,
            "{base:?} {candidate:?}"
        );
    }
    assert_eq!(counted(&Rust.manifest_findings(link, Content::Absent)), []);
}

const LOCK_HEAD: &str = "# This file is automatically @generated by Cargo.\nversion = 4\n";

/// A lockfile of the packages `packages`, each `(name, version, source,
/// checksum)`.
fn lock(packages: &[(&str, &str, Option<&str>, Option<&str>)]) -> String {
    let mut file = LOCK_HEAD.to_owned();
    for (name, version, source, checksum) in packages {
        file.push_str(&format!(
            "\n[[package]]\nname = {name:?}\nversion = {version:?}\n"
        ));
        if let Some(source) = source {
            file.push_str(&format!("source = {source:?}\n"));
        }
        if let Some(checksum) = checksum {
            file.push_str(&format!("checksum = {checksum:?}\n"));
        }
    }
    file
}

const CRATES_IO: Option<&str> = Some("registry+https://github.com/rust-lang/crates.io-index");
const SUM_A: Option<&str> =
    Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
const SUM_B: Option<&str> =
    Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
const GIT_1: Option<&str> =
    Some("git+file:///d/gitdep?branch=dev#1111111111111111111111111111111111111111");
const GIT_2: Option<&str> =
    Some("git+file:///d/gitdep?branch=dev#2222222222222222222222222222222222222222");

#[test]
fn the_table_of_a_lockfile() {
    let base = lock(&[
        ("a", "0.1.0", None, None),
        ("cfg-if", "1.0.5", CRATES_IO, SUM_A),
        ("gitdep", "0.3.0", GIT_1, None),
    ]);
    let row = |candidate: &[(&str, &str, Option<&str>, Option<&str>)]| {
        lockfile(Some(&base), Some(&lock(candidate)))
    };

    // A package under a name that the file did not hold.
    assert_eq!(
        row(&[
            ("a", "0.1.0", None, None),
            ("cfg-if", "1.0.5", CRATES_IO, SUM_A),
            ("gitdep", "0.3.0", GIT_1, None),
            ("libc", "0.2.0", CRATES_IO, SUM_B),
        ]),
        [(Reason::NewDependency, 1)]
    );
    // The version and the checksum changed, the source the same.
    assert_eq!(
        row(&[
            ("a", "0.1.0", None, None),
            ("cfg-if", "1.0.0", CRATES_IO, SUM_B),
            ("gitdep", "0.3.0", GIT_1, None),
        ]),
        []
    );
    // A second version beside the first.
    assert_eq!(
        row(&[
            ("a", "0.1.0", None, None),
            ("cfg-if", "1.0.5", CRATES_IO, SUM_A),
            ("cfg-if", "0.1.10", CRATES_IO, SUM_B),
            ("gitdep", "0.3.0", GIT_1, None),
        ]),
        []
    );
    // The commit of a git package.
    assert_eq!(
        row(&[
            ("a", "0.1.0", None, None),
            ("cfg-if", "1.0.5", CRATES_IO, SUM_A),
            ("gitdep", "0.3.0", GIT_2, None),
        ]),
        [(Reason::ChangedSource, 1)]
    );
    // The source gone, as a `[patch]` by `path` leaves it.
    assert_eq!(
        row(&[
            ("a", "0.1.0", None, None),
            ("cfg-if", "1.0.99", None, None),
            ("gitdep", "0.3.0", GIT_1, None),
        ]),
        [(Reason::ChangedSource, 1)]
    );
    // The checksum alone changed, taken out, or added.
    for checksum in [SUM_B, None] {
        assert_eq!(
            row(&[
                ("a", "0.1.0", None, None),
                ("cfg-if", "1.0.5", CRATES_IO, checksum),
                ("gitdep", "0.3.0", GIT_1, None),
            ]),
            [(Reason::ChecksumChanged, 1)]
        );
    }
    assert_eq!(
        row(&[
            ("a", "0.1.0", None, None),
            ("cfg-if", "1.0.5", CRATES_IO, SUM_A),
            ("gitdep", "0.3.0", GIT_1, SUM_B),
        ]),
        [(Reason::ChecksumChanged, 1)]
    );
    // The file removed.
    assert_eq!(lockfile(Some(&base), None), [(Reason::LockfileRemoved, 0)]);
    assert_eq!(
        counted(&Rust.lockfile_findings(Content::Unreadable, Content::Absent)),
        [(Reason::LockfileRemoved, 0)]
    );
}

#[test]
fn a_new_crate_of_the_tree_and_a_lockfile_that_the_base_did_not_hold() {
    let base = lock(&[("a", "0.1.0", None, None)]);
    let candidate = lock(&[("a", "0.1.0", None, None), ("b", "0.1.0", None, None)]);
    assert_eq!(
        lockfile(Some(&base), Some(&candidate)),
        [(Reason::NewDependency, 1)]
    );
    // Each package of a new file: two pairs.
    assert_eq!(
        lockfile(None, Some(&candidate)),
        [(Reason::NewDependency, 2)]
    );
    assert_eq!(lockfile(None, Some(LOCK_HEAD)), []);
}

#[test]
fn the_packages_of_patch_unused_count_and_the_rest_is_not_compared() {
    let base = lock(&[("a", "0.1.0", None, None)]);
    let unused = format!("{base}\n[[patch.unused]]\nname = \"cfg-if\"\nversion = \"9.9.9\"\n");
    assert_eq!(
        lockfile(Some(&base), Some(&unused)),
        [(Reason::NewDependency, 1)]
    );
    // `dependencies`, `[metadata]` and `replace` are not compared.
    let dressed = format!(
        "{LOCK_HEAD}\n[[package]]\nname = \"a\"\nversion = \"0.1.0\"\n\
         dependencies = [\"x\"]\nreplace = \"y 1.0.0\"\n\n[metadata]\nk = \"v\"\n"
    );
    assert_eq!(lockfile(Some(&base), Some(&dressed)), []);
}

#[test]
fn the_journal_names_each_pair_and_each_package() {
    let base = lock(&[
        ("cfg-if", "1.0.5", CRATES_IO, SUM_A),
        ("g", "0.3.0", GIT_1, None),
    ]);
    let candidate = lock(&[
        ("cfg-if", "1.0.5", CRATES_IO, SUM_B),
        ("g", "0.3.0", GIT_2, None),
        ("t", "0.1.0", None, None),
    ]);
    let findings = Rust.lockfile_findings(
        Content::Bytes(base.as_bytes()),
        Content::Bytes(candidate.as_bytes()),
    );
    let git_2 = format!("g ({})", GIT_2.unwrap_or_default());
    assert_eq!(
        names(&findings),
        [
            (Reason::NewDependency, vec!["t"]),
            (Reason::ChangedSource, vec![git_2.as_str()]),
            (Reason::ChecksumChanged, vec!["cfg-if 1.0.5"]),
        ]
    );
}

#[test]
fn a_lockfile_of_another_format_or_shape_cannot_be_read() {
    let unreadable = [(Reason::CannotBeRead, 0)];
    let base = lock(&[("a", "0.1.0", None, None)]);
    for file in [
        "[[package]]\nname = \"a\"\nversion = \"0.1.0\"\n".to_owned(),
        "version = 99\n".to_owned(),
        "version = 2\n".to_owned(),
        "version = \"4\"\n".to_owned(),
        "version = 4\npackage = \"x\"\n".to_owned(),
        "version = 4\npackage = [1]\n".to_owned(),
        "version = 4\npatch = 1\n".to_owned(),
        "version = 4\n[patch]\nunused = \"x\"\n".to_owned(),
        "version = 4\n[patch]\nunused = [\"x\"]\n".to_owned(),
        format!("{LOCK_HEAD}[[package]]\nversion = \"1\"\n"),
        format!("{LOCK_HEAD}[[package]]\nname = \"a\"\n"),
        format!("{LOCK_HEAD}[[package]]\nname = 1\nversion = \"1\"\n"),
        format!("{LOCK_HEAD}[[package]]\nname = \"a\"\nversion = 1\n"),
        format!("{LOCK_HEAD}[[package]]\nname = \"a\"\nversion = \"1\"\nsource = 1\n"),
        format!("{LOCK_HEAD}[[package]]\nname = \"a\"\nversion = \"1\"\nchecksum = 1\n"),
        "version = 4\n[[package]\n".to_owned(),
    ] {
        assert_eq!(lockfile(Some(&base), Some(&file)), unreadable, "{file}");
        assert_eq!(lockfile(Some(&file), Some(&base)), unreadable, "{file}");
        assert_eq!(lockfile(None, Some(&file)), unreadable, "{file}");
    }
    assert_eq!(
        counted(&Rust.lockfile_findings(
            Content::Bytes(base.as_bytes()),
            Content::Bytes(b"version = 4\n\xFF")
        )),
        unreadable
    );
    // Version 3 is read as 4 is.
    assert_eq!(
        lockfile(
            Some(&base),
            Some(&base.replace("version = 4", "version = 3"))
        ),
        []
    );
    // A symbolic link on either side.
    let file = Content::Bytes(base.as_bytes());
    for (before, after) in [
        (Content::Absent, Content::Unreadable),
        (file, Content::Unreadable),
        (Content::Unreadable, file),
        (Content::Unreadable, Content::Unreadable),
    ] {
        assert_eq!(counted(&Rust.lockfile_findings(before, after)), unreadable);
    }
}

/// The reasons that a case draws, each with its count.
type Drawn = &'static [(Reason, usize)];

/// The manifests and lockfiles of probe P-34, each with the outcome and
/// the reason: a manifest against the one it was changed from, and a
/// lockfile against the one it was made from (19.4).
#[test]
fn the_cases_of_probe_p_34() {
    let manifest_cases: &[(&str, &str, &str, Drawn)] = &[
        (
            "underscore tables of edition 2021, with `default_features` in an entry",
            "",
            "[dev_dependencies]\na = \"1\"\n[build_dependencies]\nb = \"1\"\n\
             [target.'cfg(unix)'.dev_dependencies]\nc = { version = \"1\", default_features = false }\n\
             [target.'cfg(unix)'.build_dependencies]\nd = \"1\"\n",
            &[(Reason::NewDependency, 4)],
        ),
        (
            "an entry of `workspace.dependencies` that no member inherits",
            "",
            "[workspace.dependencies]\ncfg-if = \"1\"\n",
            &[(Reason::NewDependency, 1)],
        ),
        (
            "an optional dependency that is optional no more",
            "[dependencies]\ncfg-if = { version = \"1\", optional = true }\n",
            "[dependencies]\ncfg-if = { version = \"1\" }\n",
            &[],
        ),
        (
            "a feature added to the entry of `gitopt`",
            "[dependencies]\ngitopt = { git = \"file:///d/gitopt\" }\n",
            "[dependencies]\ngitopt = { git = \"file:///d/gitopt\", features = [\"extra\"] }\n",
            &[],
        ),
        (
            "a renamed dependency",
            "",
            "[dependencies]\nalias = { package = \"cfg-if\", version = \"1\" }\n",
            &[(Reason::NewDependency, 1)],
        ),
        (
            "`registry-index` added to an entry",
            "[dependencies]\ncfg-if = \"1\"\n",
            "[dependencies]\ncfg-if = { version = \"1\", registry-index = \"file:///d/empty\" }\n",
            &[(Reason::ChangedSource, 1)],
        ),
        (
            "a branch, a tag and a rev of a git dependency",
            "[dependencies]\ngitdep = { git = \"file:///d/gitdep\" }\n",
            "[dependencies]\ngitdep = { git = \"file:///d/gitdep\", branch = \"dev\" }\n",
            &[(Reason::ChangedSource, 1)],
        ),
        (
            "`[patch.crates-io]` with an entry that nothing uses, read in any manifest",
            "",
            "[patch.crates-io]\ncfg-if = { path = \"p\" }\nunused = { path = \"u\" }\n",
            &[(Reason::PatchOrReplaceChanged, 2)],
        ),
        (
            "`[replace]` by a path",
            "",
            "[replace]\n\"cfg-if:1.0.5\" = { path = \"c\" }\n",
            &[(Reason::PatchOrReplaceChanged, 1)],
        ),
        (
            "tables that cargo ignores",
            "",
            "[bogus-dependencies]\nx = \"1\"\n[target.'cfg(unix)'.bogus-dependencies]\ny = \"1\"\n",
            &[],
        ),
        (
            "an entry that is an empty table, which cargo did not load, is read",
            "",
            "[dependencies]\ncfg-if = {}\n",
            &[(Reason::NewDependency, 1)],
        ),
    ];
    for (case, base, candidate, expected) in manifest_cases {
        assert_eq!(
            manifest(Some(&with(base)), Some(&with(candidate))),
            *expected,
            "{case}"
        );
    }

    let gitdep = |query: &str, commit: &str| format!("git+file:///d/gitdep{query}#{commit}");
    let (one, two) = ("1".repeat(40), "2".repeat(40));
    let (branch, tag, rev) = (
        gitdep("?branch=dev", &one),
        gitdep("?tag=v0.3.0", &one),
        gitdep(&format!("?rev={one}"), &one),
    );
    let plain = gitdep("", &one);
    let workspace = lock(&[
        ("a", "0.1.0", None, None),
        ("cfg-if", "1.0.5", CRATES_IO, SUM_A),
        ("gitdep", "0.3.0", Some(&plain), None),
        ("gitdep", "0.3.0", Some(&branch), None),
        ("gitdep", "0.3.0", Some(&tag), None),
        ("gitdep", "0.3.0", Some(&rev), None),
    ]);
    let later = gitdep("?branch=dev", &two);
    let replaced = format!(
        "{}replace = \"cfg-if 1.0.5\"\n",
        lock(&[
            ("a", "0.1.0", None, None),
            ("cfg-if", "1.0.5", None, None),
            ("cfg-if", "1.0.5", CRATES_IO, SUM_A),
        ])
    );
    let lockfile_cases: Vec<(&str, String, String, Drawn)> = vec![
        (
            "four sources of one git package, one moved to a later commit",
            workspace.clone(),
            workspace.replace(&branch, &later),
            &[(Reason::ChangedSource, 1)],
        ),
        (
            "`cargo update --precise`: the version and the checksum",
            workspace.clone(),
            workspace
                .replace("\"1.0.5\"", "\"1.0.0\"")
                .replace(SUM_A.unwrap_or_default(), SUM_B.unwrap_or_default()),
            &[],
        ),
        (
            "a `[[package]]` that no manifest leads to",
            workspace.clone(),
            format!("{workspace}\n[[package]]\nname = \"extra\"\nversion = \"1.0.0\"\n"),
            &[(Reason::NewDependency, 1)],
        ),
        (
            "the checksum changed in four digits",
            workspace.clone(),
            workspace.replace("aaaa", "abcd"),
            &[(Reason::ChecksumChanged, 1)],
        ),
        (
            "the source of `cfg-if` replaced by a git repository",
            workspace.clone(),
            workspace.replace(CRATES_IO.unwrap_or_default(), "git+file:///d/gitcfg#3333"),
            &[(Reason::ChangedSource, 1)],
        ),
        (
            "`[replace]` leaves two tables of `cfg-if` 1.0.5",
            lock(&[
                ("a", "0.1.0", None, None),
                ("cfg-if", "1.0.5", CRATES_IO, SUM_A),
            ]),
            replaced,
            &[(Reason::ChangedSource, 1)],
        ),
        (
            "`version = 99`",
            workspace.clone(),
            workspace.replace("version = 4", "version = 99"),
            &[(Reason::CannotBeRead, 0)],
        ),
        (
            "text that is no lockfile",
            workspace.clone(),
            "not a lockfile\n".to_owned(),
            &[(Reason::CannotBeRead, 0)],
        ),
    ];
    for (case, base, candidate, expected) in lockfile_cases {
        assert_eq!(lockfile(Some(&base), Some(&candidate)), expected, "{case}");
    }
}

#[test]
fn the_reasons_are_named_in_the_hosts_words_and_the_first_four_count() {
    assert_eq!(
        Reason::ALL.map(|reason| (reason.name(), reason.counted())),
        [
            ("new dependency", true),
            ("changed source", true),
            ("patch or replace changed", true),
            ("checksum changed", true),
            ("lockfile removed", false),
            ("cannot be read", false),
        ]
    );
}

// The properties of the row "Dependency rule" of 19.4.

/// One entry of a dependency table: a version, and the keys that it holds
/// beside it.
#[derive(Debug, Clone)]
struct Dependency {
    version: String,
    keys: Vec<(&'static str, &'static str)>,
}

/// A manifest as data: each dependency table with its entries, and
/// `[patch.crates-io]`.
#[derive(Debug, Clone)]
struct ManifestData {
    tables: Vec<(&'static str, Vec<(String, Dependency)>)>,
    patch: Vec<(String, Dependency)>,
}

/// How a file is written: the order of its tables and keys, the spacing,
/// comments, and whether an entry with a version alone is a string.
#[derive(Debug, Clone, Copy)]
struct Style {
    reversed: bool,
    spaced: bool,
    commented: bool,
    strings: bool,
}

const TABLES: &[&str] = &[
    "dependencies",
    "dev-dependencies",
    "build_dependencies",
    "target.'cfg(unix)'.dependencies",
    "workspace.dependencies",
];

const KEYS: &[(&str, &str)] = &[
    ("features", "[\"x\"]"),
    ("optional", "true"),
    ("default-features", "false"),
    ("git", "\"https://example.com/g\""),
    ("path", "\"../p\""),
    ("package", "\"other\""),
];

fn version() -> impl Strategy<Value = String> {
    "[0-9]{1,2}(\\.[0-9]{1,2}){0,2}"
}

fn dependency() -> impl Strategy<Value = Dependency> {
    (version(), prop::sample::subsequence(KEYS, 0..=3))
        .prop_map(|(version, keys)| Dependency { version, keys })
}

fn entries() -> impl Strategy<Value = Vec<(String, Dependency)>> {
    prop::collection::btree_map("[a-z][a-z0-9-]{0,5}", dependency(), 0..4)
        .prop_map(|entries| entries.into_iter().collect())
}

fn manifest_data() -> impl Strategy<Value = ManifestData> {
    (
        prop::sample::subsequence(TABLES, 0..=TABLES.len()),
        prop::collection::vec(entries(), TABLES.len()),
        entries(),
    )
        .prop_map(|(names, entries, patch)| ManifestData {
            tables: names.into_iter().zip(entries).collect(),
            patch,
        })
}

fn style() -> impl Strategy<Value = Style> {
    (any::<bool>(), any::<bool>(), any::<bool>(), any::<bool>()).prop_map(
        |(reversed, spaced, commented, strings)| Style {
            reversed,
            spaced,
            commented,
            strings,
        },
    )
}

fn ordered<T: Clone>(items: &[T], reversed: bool) -> Vec<T> {
    let mut items = items.to_vec();
    if reversed {
        items.reverse();
    }
    items
}

fn write_entries(file: &mut String, entries: &[(String, Dependency)], style: Style) {
    let eq = if style.spaced { "   =\t" } else { "=" };
    for (name, dependency) in ordered(entries, style.reversed) {
        if style.commented {
            file.push_str("# an entry\n");
        }
        let version = format!("{:?}", dependency.version);
        if dependency.keys.is_empty() && style.strings {
            file.push_str(&format!("{name}{eq}{version}\n"));
            continue;
        }
        let mut keys = vec![("version", version.as_str())];
        keys.extend(dependency.keys.iter().copied());
        let keys: Vec<String> = ordered(&keys, style.reversed)
            .into_iter()
            .map(|(key, value)| format!("{key}{eq}{value}"))
            .collect();
        file.push_str(&format!("{name}{eq}{{ {} }}\n", keys.join(", ")));
    }
}

fn write_manifest(data: &ManifestData, style: Style) -> String {
    let mut file = PACKAGE.to_owned();
    let mut tables: Vec<(&str, &[(String, Dependency)])> = data
        .tables
        .iter()
        .map(|(table, entries)| (*table, entries.as_slice()))
        .collect();
    tables.push(("patch.crates-io", &data.patch));
    for (table, entries) in ordered(&tables, style.reversed) {
        if style.commented {
            file.push_str("\n# a table  \n");
        }
        file.push_str(&format!("\n[{table}]\n"));
        write_entries(&mut file, entries, style);
    }
    file
}

/// `data` with each version requirement replaced by `versions`, in turn.
fn with_versions(data: &ManifestData, versions: &[String]) -> ManifestData {
    let mut versions = versions.iter().cycle();
    let mut data = data.clone();
    let entries = data
        .tables
        .iter_mut()
        .flat_map(|(_, entries)| entries.iter_mut());
    for (_, dependency) in entries {
        if let Some(version) = versions.next() {
            dependency.version.clone_from(version);
        }
    }
    data
}

#[derive(Debug, Clone)]
struct Package {
    name: String,
    version: String,
    source: Option<&'static str>,
    checksum: Option<String>,
}

const SOURCES: &[Option<&str>] = &[
    None,
    Some("registry+https://github.com/rust-lang/crates.io-index"),
    Some("git+https://example.com/g?branch=dev#0123456789abcdef0123456789abcdef01234567"),
];

fn packages() -> impl Strategy<Value = Vec<Package>> {
    prop::collection::btree_map(
        "[a-z][a-z0-9-]{0,5}",
        (version(), prop::sample::select(SOURCES), "[0-9a-f]{64}"),
        0..6,
    )
    .prop_map(|packages| {
        packages
            .into_iter()
            .map(|(name, (version, source, checksum))| Package {
                checksum: source
                    .filter(|source| source.starts_with("registry"))
                    .map(|_| checksum),
                name,
                version,
                source,
            })
            .collect()
    })
}

fn write_lockfile(packages: &[Package], style: Style) -> String {
    let eq = if style.spaced { " =  " } else { "=" };
    let mut file = format!("version{eq}4\n");
    for package in ordered(packages, style.reversed) {
        if style.commented {
            file.push_str("# a package\n");
        }
        let mut keys = vec![
            ("name", format!("{:?}", package.name)),
            ("version", format!("{:?}", package.version)),
        ];
        if let Some(source) = package.source {
            keys.push(("source", format!("{source:?}")));
        }
        if let Some(checksum) = &package.checksum {
            keys.push(("checksum", format!("'{checksum}'")));
        }
        file.push_str("\n[[package]]\n");
        for (key, value) in ordered(&keys, style.reversed) {
            file.push_str(&format!("{key}{eq}{value}\n"));
        }
    }
    file
}

fn manifest_outcome(base: &str, candidate: &str) -> Vec<DependencyFinding> {
    Rust.manifest_findings(
        Content::Bytes(base.as_bytes()),
        Content::Bytes(candidate.as_bytes()),
    )
}

fn lockfile_outcome(base: &str, candidate: &str) -> Vec<DependencyFinding> {
    Rust.lockfile_findings(
        Content::Bytes(base.as_bytes()),
        Content::Bytes(candidate.as_bytes()),
    )
}

proptest! {
    /// A file equal to its base draws no flag.
    #[test]
    fn a_file_equal_to_its_base_draws_no_flag(
        data in manifest_data(),
        packages in packages(),
        style in style(),
        bytes in prop::collection::vec(any::<u8>(), 0..64),
    ) {
        let manifest = write_manifest(&data, style);
        prop_assert_eq!(manifest_outcome(&manifest, &manifest), []);
        let lockfile = write_lockfile(&packages, style);
        prop_assert_eq!(lockfile_outcome(&lockfile, &lockfile), []);
        // Also a file that the host cannot read.
        prop_assert_eq!(Rust.manifest_findings(Content::Bytes(&bytes), Content::Bytes(&bytes)), []);
        prop_assert_eq!(Rust.lockfile_findings(Content::Bytes(&bytes), Content::Bytes(&bytes)), []);
    }

    /// A file written again with the same data, in another order of keys,
    /// with other spacing and comments, or with an entry as a string in place
    /// of a table that holds `version` alone, draws the outcome it drew
    /// before.
    #[test]
    fn a_manifest_written_again_draws_the_outcome_it_drew_before(
        base in manifest_data(),
        candidate in manifest_data(),
        styles in (style(), style(), style()),
    ) {
        let (first, second, third) = styles;
        let before = manifest_outcome(&write_manifest(&base, first), &write_manifest(&candidate, first));
        prop_assert_eq!(
            &manifest_outcome(&write_manifest(&base, second), &write_manifest(&candidate, third)),
            &before
        );
        // The same data on both sides, however it is written, draws nothing.
        prop_assert_eq!(
            manifest_outcome(&write_manifest(&base, second), &write_manifest(&base, third)),
            []
        );
    }

    #[test]
    fn a_lockfile_written_again_draws_the_outcome_it_drew_before(
        base in packages(),
        candidate in packages(),
        styles in (style(), style(), style()),
    ) {
        let (first, second, third) = styles;
        let before = lockfile_outcome(&write_lockfile(&base, first), &write_lockfile(&candidate, first));
        prop_assert_eq!(
            &lockfile_outcome(&write_lockfile(&base, second), &write_lockfile(&candidate, third)),
            &before
        );
        prop_assert_eq!(
            lockfile_outcome(&write_lockfile(&base, second), &write_lockfile(&base, third)),
            []
        );
    }

    /// A manifest in which nothing changed but version requirements draws
    /// no flag.
    #[test]
    fn a_manifest_with_other_version_requirements_draws_no_flag(
        data in manifest_data(),
        versions in prop::collection::vec(version(), 1..8),
        style in style(),
    ) {
        prop_assert_eq!(
            manifest_outcome(
                &write_manifest(&data, style),
                &write_manifest(&with_versions(&data, &versions), style)
            ),
            []
        );
    }

    /// A lockfile in which nothing changed but the `version` of packages,
    /// each with the `checksum` that goes with it, draws no flag.
    #[test]
    fn a_lockfile_with_other_versions_and_their_checksums_draws_no_flag(
        packages in packages(),
        bumps in prop::collection::vec((version(), "[0-9a-f]{64}"), 6),
        style in style(),
    ) {
        let bumped: Vec<Package> = packages
            .iter()
            .zip(&bumps)
            .map(|(package, (version, checksum))| Package {
                version: version.clone(),
                // The checksum that goes with the version: another one
                // where the version is another.
                checksum: package
                    .checksum
                    .as_ref()
                    .map(|before| if *version == package.version { before.clone() } else { checksum.clone() }),
                ..package.clone()
            })
            .collect();
        prop_assert_eq!(
            lockfile_outcome(&write_lockfile(&packages, style), &write_lockfile(&bumped, style)),
            []
        );
    }
}
