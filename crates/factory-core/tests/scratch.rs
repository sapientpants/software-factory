//! What the scratch repository is given for the runs of M1a and M1b (SPEC
//! BOOT-6), held to the parsers of this crate: the policy that `sf` reads
//! there, its `AGENTS.md` (AG-2b), its CI workflow, whose check the operator
//! configuration that `xtask/dev-vm/setup.sh` writes in the development VM
//! requires (16.4, DEV-4, VAL-8), and the labels of 5.2 that
//! `xtask/dev-vm/scratch.sh` creates there (GH-3a).

use factory_core::config::OperatorConfig;
use factory_core::instructions::FILE_CAP;
use factory_core::labels::LABELS;
use factory_core::policy::{MergeStrategy, Policy, PolicyError};

const POLICY: &str = include_str!("../../../xtask/dev-vm/scratch/.factory/policy.toml");
const AGENTS_MD: &[u8] = include_bytes!("../../../xtask/dev-vm/scratch/AGENTS.md");
const SETUP: &str = include_str!("../../../xtask/dev-vm/setup.sh");
const WORKFLOW: &str = include_str!("../../../xtask/dev-vm/scratch/.github/workflows/ci.yml");
const LABEL_ROWS: &str = include_str!("../../../xtask/dev-vm/labels.tsv");
const PINS: &str = include_str!("../../../mise.toml");

fn policy() -> Result<Policy, PolicyError> {
    Policy::parse(POLICY.as_bytes())
}

/// The operator configuration that `setup.sh config` writes: the text of the
/// here-document of its function `config`.
fn config_text() -> Option<&'static str> {
    let (_, rest) = SETUP.split_once("cat <<'TOML'\n")?;
    let (text, _) = rest.split_once("\nTOML\n")?;
    Some(text)
}

#[test]
fn the_policy_parses_and_names_a_model_for_the_implementer() {
    let policy = policy().expect("the scratch policy is valid");
    let implement = policy
        .models
        .implement
        .expect("the run of M1a starts an implementer session");
    assert_eq!(implement.id, "claude-opus-5-5");
    assert_eq!(policy.merge.strategy, MergeStrategy::Human);
}

/// The commands of the one `sh` block of `AGENTS.md`, in its order.
fn checks_of_agents_md() -> Option<Vec<&'static str>> {
    let text = std::str::from_utf8(AGENTS_MD).ok()?;
    let (_, rest) = text.split_once("```sh\n")?;
    let (block, _) = rest.split_once("```")?;
    Some(
        block
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect(),
    )
}

/// The `name` of each job of the workflow: the check-run names that GitHub
/// gives its check runs.
fn job_names() -> Option<Vec<&'static str>> {
    let (_, jobs) = WORKFLOW.split_once("\njobs:\n")?;
    Some(
        jobs.lines()
            .filter_map(|line| line.strip_prefix("    name: "))
            .collect(),
    )
}

#[test]
fn no_command_of_the_policy_needs_the_registry() {
    // The crate has no dependency, so no setup command runs.
    let policy = policy().expect("the scratch policy is valid");
    assert!(
        policy.setup.commands.is_empty(),
        "{:?}",
        policy.setup.commands
    );
}

#[test]
fn verify_runs_the_first_checks_of_agents_md_and_ci_runs_them_all() {
    let policy = policy().expect("the scratch policy is valid");
    let checks = checks_of_agents_md().expect("AGENTS.md lists its checks");
    let verify: Vec<&str> = policy.verify.commands.iter().map(String::as_str).collect();
    assert_eq!(verify, checks[..verify.len()]);
    // CI runs each command in the namespace without network access.
    for check in &checks {
        assert!(
            WORKFLOW
                .lines()
                .any(|line| line.trim() == format!("run: offline {check}")),
            "the workflow does not run `{check}`"
        );
    }
}

#[test]
fn the_policy_names_a_check_tool_for_each_check_outside_the_toolchain() {
    // The advisory check reads the database that the host shows a worker from
    // M1b (VAL-1a). Each check that is no component of the toolchain needs a
    // check tool, named by its subcommand (WS-7a).
    let policy = policy().expect("the scratch policy is valid");
    for check in checks_of_agents_md().expect("AGENTS.md lists its checks") {
        let subcommand = check.split_whitespace().nth(1).unwrap_or_default();
        if ["fmt", "clippy", "test"].contains(&subcommand) {
            continue;
        }
        assert!(
            policy
                .tools
                .iter()
                .any(|tool| tool.name().ends_with(&format!("-{subcommand}"))),
            "the policy names no check tool for `{check}`"
        );
    }
}

#[test]
fn ci_installs_each_check_tool_at_the_version_of_the_policy() {
    let policy = policy().expect("the scratch policy is valid");
    for tool in &policy.tools {
        let archive = format!("/{}-{}-", tool.name(), tool.version());
        assert!(
            WORKFLOW.contains(&archive),
            "the workflow downloads no archive of {} {}",
            tool.name(),
            tool.version()
        );
    }
}

#[test]
fn the_workflow_runs_on_the_events_of_val_6_and_reads_the_contents_alone() {
    assert!(
        WORKFLOW
            .contains("\non:\n  pull_request:\n  merge_group:\n  push:\n    branches: [main]\n\n")
    );
    assert!(WORKFLOW.contains("\npermissions:\n  contents: read\n\n"));
    assert!(!WORKFLOW.contains("secrets."));
    // Every action is pinned to a full commit SHA.
    for line in WORKFLOW.lines().filter(|line| line.contains("uses: ")) {
        let (_, action) = line.split_once("uses: ").expect("an action");
        let (_, sha) = action.split_once('@').expect("a pinned action");
        let sha = sha.split_whitespace().next().unwrap_or_default();
        assert!(
            sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()),
            "{line}"
        );
    }
}

#[test]
fn the_vm_requires_the_check_of_the_workflow_from_github_actions() {
    // The check runs of GitHub Actions carry the App id 15368.
    let text = config_text().expect("setup.sh writes the configuration from a here-document");
    let config =
        OperatorConfig::parse(text.as_bytes()).expect("the configuration of the VM is valid");
    let scratch = config
        .repositories
        .iter()
        .find(|repository| repository.name == "sapientpants/sf-scratch")
        .expect("the VM names the scratch repository");
    let required: Vec<(&str, u64)> = scratch
        .required_checks
        .iter()
        .map(|check| (check.name.as_str(), check.app_id))
        .collect();
    assert_eq!(required, [("check", 15368)]);
    assert_eq!(job_names().expect("the workflow has jobs"), ["check"]);
}

#[test]
fn each_check_tool_is_at_the_version_that_the_factory_pins() {
    // The development VM takes its check tools from what mise installed there
    // for the factory repository (DEV-4).
    let policy = policy().expect("the scratch policy is valid");
    assert!(!policy.tools.is_empty());
    for tool in &policy.tools {
        let pin = format!("{} = \"{}\"", tool.name(), tool.version());
        assert!(
            PINS.lines().any(|line| line == pin),
            "mise.toml has no line `{pin}`"
        );
    }
}

#[test]
fn agents_md_is_utf_8_and_within_the_cap_of_a_file() {
    assert!(std::str::from_utf8(AGENTS_MD).is_ok());
    assert!(u64::try_from(AGENTS_MD.len()).expect("a length") <= FILE_CAP);
}

#[test]
fn the_vm_names_the_repository_and_prices_the_model_of_the_policy() {
    let text = config_text().expect("setup.sh writes the configuration from a here-document");
    let config =
        OperatorConfig::parse(text.as_bytes()).expect("the configuration of the VM is valid");
    assert!(
        config
            .repositories
            .iter()
            .any(|repository| repository.name == "sapientpants/sf-scratch")
    );
    let model = policy()
        .expect("the scratch policy is valid")
        .models
        .implement
        .expect("a model")
        .id;
    assert!(
        config.prices.contains_key(&model),
        "no price row for {model}"
    );
    assert!(config.tools_dir.is_some());
    assert!(config.ecosystem.rust.toolchains_dir.is_some());
}

#[test]
fn the_labels_that_the_script_creates_are_those_of_5_2() {
    let names: Vec<&str> = LABEL_ROWS
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| line.split('\t').next().unwrap_or_default())
        .collect();
    assert_eq!(names, LABELS);
    for line in LABEL_ROWS
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(fields.len(), 3, "name, colour and description: {line}");
        assert!(
            fields[1].len() == 6 && fields[1].chars().all(|c| c.is_ascii_hexdigit()),
            "{line}"
        );
    }
}
