//! The release workflow against the rules of SPEC DEV-12 and VAL-7.
//!
//! `cargo-dist` generates `.github/workflows/release.yml` from
//! `dist-workspace.toml`, and the file is then edited by hand where the tool
//! has no setting for a rule (DEV-12). `allow-dirty = ["ci"]` keeps `dist` from
//! generating over the edits; this test is what notices when a regenerated
//! file lost them. No YAML crate is used (19.2): the test reads the few blocks
//! it needs by their indentation, which is all a workflow file of this shape
//! needs. It also holds the workspace `Cargo.toml` to the profile that `dist`
//! builds with.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn workflow() -> String {
    let path = root().join(".github/workflows/release.yml");
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn toml_file(name: &str) -> toml::Table {
    let path = root().join(name);
    let text =
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    text.parse()
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn dist_config() -> toml::Table {
    toml_file("dist-workspace.toml")
}

/// A line of the workflow with its indentation, without comment lines and
/// blank lines.
struct Line<'a> {
    indent: usize,
    text: &'a str,
}

fn lines(text: &str) -> Vec<Line<'_>> {
    text.lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            !trimmed.is_empty() && !trimmed.starts_with('#')
        })
        .map(|line| Line {
            indent: line.len() - line.trim_start().len(),
            text: line.trim(),
        })
        .collect()
}

/// The text without the quotes of YAML around a key or a scalar.
fn unquote(text: &str) -> String {
    text.replace(['"', '\''], "")
}

/// The lines below the line `key:` at `indent`, within `lines`.
fn block<'a>(lines: &'a [Line<'a>], indent: usize, key: &str) -> Option<&'a [Line<'a>]> {
    let start = lines
        .iter()
        .position(|line| line.indent == indent && unquote(line.text) == format!("{key}:"))?;
    let rest = &lines[start + 1..];
    let end = rest
        .iter()
        .position(|line| line.indent <= indent)
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

/// The value of `key: value` at `indent`, within `lines`.
fn scalar(lines: &[Line<'_>], indent: usize, key: &str) -> Option<String> {
    lines.iter().find_map(|line| {
        let text = unquote(line.text);
        let value = text.strip_prefix(&format!("{key}:"))?;
        (line.indent == indent && !value.trim().is_empty()).then(|| value.trim().to_owned())
    })
}

/// The map of a block of `key: value` lines.
fn map(lines: &[Line<'_>]) -> BTreeMap<String, String> {
    lines
        .iter()
        .filter_map(|line| {
            let text = unquote(line.text);
            let (key, value) = text.split_once(':')?;
            Some((key.trim().to_owned(), value.trim().to_owned()))
        })
        .collect()
}

/// Each job by name, with its lines and the indentation of its keys.
fn jobs<'a>(lines: &'a [Line<'a>]) -> Vec<(String, &'a [Line<'a>], usize)> {
    let Some(jobs) = block(lines, 0, "jobs") else {
        panic!("the workflow has no jobs");
    };
    let indent = jobs.first().map_or(2, |line| line.indent);
    jobs.iter()
        .filter(|line| line.indent == indent)
        .filter_map(|line| {
            let name = unquote(line.text).strip_suffix(':')?.to_owned();
            let job = block(jobs, indent, &name)?;
            Some((
                name,
                job,
                job.first().map_or(indent + 2, |line| line.indent),
            ))
        })
        .collect()
}

/// The environment a job runs in, in its short or its long form.
fn environment(job: &[Line<'_>], indent: usize) -> Option<String> {
    scalar(job, indent, "environment").or_else(|| {
        block(job, indent, "environment").and_then(|env| scalar(env, indent + 2, "name"))
    })
}

/// The version of the row "Release" of SPEC 19.2.
const CARGO_AUDITABLE: &str = "0.7.8";

const RELEASE_WRITE_PERMISSIONS: [&str; 3] = ["contents", "id-token", "attestations"];

#[test]
fn the_workflow_runs_on_a_pushed_tag_v_and_on_no_other_event() {
    let text = workflow();
    let lines = lines(&text);
    let on: Vec<String> = block(&lines, 0, "on")
        .unwrap_or_else(|| panic!("the workflow has no `on:` block"))
        .iter()
        .map(|line| unquote(line.text))
        .collect();
    assert_eq!(on, ["push:", "tags:", "- v*"]);
}

#[test]
fn the_top_level_permissions_are_contents_read() {
    let text = workflow();
    let lines = lines(&text);
    let permissions = map(block(&lines, 0, "permissions")
        .unwrap_or_else(|| panic!("the workflow has no top-level `permissions:`")));
    assert_eq!(
        permissions,
        BTreeMap::from([("contents".to_owned(), "read".to_owned())])
    );
}

#[test]
fn every_action_is_pinned_to_a_full_commit_sha() {
    let text = workflow();
    let uses: Vec<String> = lines(&text)
        .iter()
        .filter_map(|line| {
            let text = line.text.strip_prefix("- ").unwrap_or(line.text);
            let action = text.strip_prefix("uses:")?.split_whitespace().next()?;
            Some(action.to_owned())
        })
        .collect();
    assert!(!uses.is_empty(), "the workflow uses no action");
    for action in uses {
        let sha = action.rsplit_once('@').map_or("", |(_, sha)| sha);
        assert!(
            sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "{action} is not pinned to a full commit SHA"
        );
    }
}

#[test]
fn the_write_permissions_are_held_by_the_jobs_of_the_environment_release_alone() {
    let text = workflow();
    let lines = lines(&text);
    let mut holders = Vec::new();
    for (name, job, indent) in jobs(&lines) {
        let permissions = block(job, indent, "permissions")
            .map(map)
            .unwrap_or_default();
        let writes: Vec<&String> = permissions
            .iter()
            .filter(|(_, level)| level.as_str() != "read" && level.as_str() != "none")
            .map(|(scope, _)| scope)
            .collect();
        let environment = environment(job, indent);
        if writes.is_empty() {
            continue;
        }
        assert_eq!(
            environment.as_deref(),
            Some("release"),
            "the job {name} holds {writes:?} outside the environment `release`"
        );
        assert!(
            writes
                .iter()
                .all(|scope| RELEASE_WRITE_PERMISSIONS.contains(&scope.as_str())),
            "the job {name} holds {writes:?}, beyond the three of DEV-12"
        );
        holders.push((name, writes.len()));
    }
    assert!(
        holders
            .iter()
            .any(|(_, count)| *count == RELEASE_WRITE_PERMISSIONS.len()),
        "no job of the environment `release` holds the three write permissions: {holders:?}"
    );
}

#[test]
fn the_job_that_attests_and_publishes_runs_in_the_environment_release() {
    let text = workflow();
    let lines = lines(&text);
    for (name, job, indent) in jobs(&lines) {
        let attests = job
            .iter()
            .any(|line| line.text.contains("uses: actions/attest@"));
        let publishes = job
            .iter()
            .any(|line| line.text.contains("gh release create"));
        if attests || publishes {
            assert_eq!(
                environment(job, indent).as_deref(),
                Some("release"),
                "the job {name} attests or publishes outside the environment `release`"
            );
        }
    }
    assert!(
        text.contains("uses: actions/attest@"),
        "the workflow makes no attestation"
    );
}

#[test]
fn the_release_holds_the_archive_and_the_file_with_its_sha256_alone() {
    let text = workflow();
    let create: Vec<&str> = text
        .lines()
        .filter(|line| line.contains("gh release create"))
        .collect();
    assert_eq!(
        create.len(),
        1,
        "the workflow creates {} releases",
        create.len()
    );
    let files: Vec<&str> = create[0]
        .split_whitespace()
        .filter(|word| word.starts_with("artifacts/"))
        .collect();
    assert_eq!(files, ["artifacts/*.tar.xz", "artifacts/*.tar.xz.sha256"]);
    let attested: Vec<&str> = text
        .lines()
        .skip_while(|line| !line.contains("subject-path:"))
        .skip(1)
        .take_while(|line| line.trim_start().starts_with("artifacts/"))
        .map(str::trim)
        .collect();
    assert_eq!(attested, ["artifacts/*.tar.xz"]);
}

#[test]
fn it_uses_no_cache() {
    let text = workflow();
    for line in lines(&text) {
        let text = unquote(line.text);
        let text = text.strip_prefix("- ").unwrap_or(&text);
        if let Some(action) = text.strip_prefix("uses:") {
            assert!(!action.contains("cache"), "the workflow uses {action}");
        }
        assert!(!text.starts_with("cache:"), "the workflow sets `{text}`");
    }
    let config = dist_config();
    assert_eq!(
        config["dist"]
            .get("cache-builds")
            .and_then(toml::Value::as_bool),
        Some(false)
    );
}

#[test]
fn every_job_runs_on_ubuntu_24_04() {
    let text = workflow();
    let lines = lines(&text);
    for (name, job, indent) in jobs(&lines) {
        let runner = scalar(job, indent, "runs-on");
        assert!(
            matches!(
                runner.as_deref(),
                Some("ubuntu-24.04" | "${{ matrix.runner }}")
            ),
            "the job {name} runs on {runner:?}"
        );
    }
    let config = dist_config();
    let runners = config["dist"]["github-custom-runners"]
        .as_table()
        .cloned()
        .unwrap_or_default();
    assert_eq!(runners.len(), 2, "{runners:?}");
    for (target, runner) in &runners {
        assert_eq!(runner.as_str(), Some("ubuntu-24.04"), "{target}");
    }
}

#[test]
fn it_builds_sf_for_x86_64_linux_alone_with_cargo_auditable() {
    let config = dist_config();
    let dist = &config["dist"];
    assert_eq!(
        dist["targets"].as_array().map(Vec::as_slice),
        Some([toml::Value::from("x86_64-unknown-linux-gnu")].as_slice())
    );
    assert_eq!(dist["cargo-auditable"].as_bool(), Some(true));
    assert_eq!(dist["installers"].as_array().map(Vec::len), Some(0));
    assert_eq!(dist["source-tarball"].as_bool(), Some(false));
    assert_eq!(dist["checksum"].as_str(), Some("sha256"));
    assert_eq!(dist["github-attestations"].as_bool(), Some(true));
    assert_eq!(dist["pr-run-mode"].as_str(), Some("skip"));
}

#[test]
fn the_programs_that_the_workflow_downloads_are_pinned() {
    let text = workflow();
    let config = dist_config();
    let dist_version = config["dist"]["cargo-dist-version"].as_str().unwrap_or("");
    assert!(
        text.contains(&format!(
            "https://github.com/axodotdev/cargo-dist/releases/download/v{dist_version}/cargo-dist-installer.sh"
        )),
        "the workflow does not install cargo-dist {dist_version}"
    );
    assert!(
        !text.contains("install_cargo_auditable"),
        "the workflow installs the cargo-auditable that `dist plan` names, which is the latest"
    );
    assert!(
        text.contains(&format!(
            "https://github.com/rust-secure-code/cargo-auditable/releases/download/v{CARGO_AUDITABLE}/cargo-auditable-installer.sh"
        )),
        "the workflow does not install cargo-auditable {CARGO_AUDITABLE}"
    );
    assert!(
        !text.contains("/releases/latest/"),
        "the workflow downloads a latest release"
    );
}

#[test]
fn the_workspace_defines_the_profile_that_dist_builds_with() {
    // `dist build` passes `--profile dist` to cargo, and a workspace without
    // the profile builds no `sf` (#179).
    let manifest = toml_file("Cargo.toml");
    let profile = manifest
        .get("profile")
        .and_then(|profiles| profiles.get("dist"))
        .unwrap_or_else(|| panic!("Cargo.toml defines no [profile.dist]"));
    let key = |key: &str| profile.get(key).and_then(toml::Value::as_str);
    assert_eq!(key("inherits"), Some("release"), "[profile.dist] inherits");
    assert_eq!(key("lto"), Some("thin"), "[profile.dist] lto");
}

#[test]
fn dist_is_kept_from_generating_over_the_workflow() {
    let config = dist_config();
    assert_eq!(
        config["dist"]["allow-dirty"].as_array().map(Vec::as_slice),
        Some([toml::Value::from("ci")].as_slice())
    );
}
