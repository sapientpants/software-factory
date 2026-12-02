//! What the scratch repository is given for the one real issue of M1a (SPEC
//! BOOT-6), held to the parsers of this crate: the policy that `sf` reads
//! there first, its `AGENTS.md` (AG-2b), the operator configuration that
//! `xtask/dev-vm/setup.sh` writes in the development VM (16.4, DEV-4), and the
//! labels of 5.2 that `xtask/dev-vm/scratch.sh` creates there (GH-3a).

use factory_core::config::OperatorConfig;
use factory_core::instructions::FILE_CAP;
use factory_core::labels::LABELS;
use factory_core::policy::{MergeStrategy, Policy, PolicyError};

const POLICY: &str = include_str!("../../../xtask/dev-vm/scratch/.factory/policy.toml");
const AGENTS_MD: &[u8] = include_bytes!("../../../xtask/dev-vm/scratch/AGENTS.md");
const SETUP: &str = include_str!("../../../xtask/dev-vm/setup.sh");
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

#[test]
fn no_command_of_the_policy_needs_what_m1a_does_not_show_a_worker() {
    let policy = policy().expect("the scratch policy is valid");
    // The advisory database is shown from M1b (VAL-1a), and no setup command
    // runs, so nothing needs the registry.
    assert!(
        policy.setup.commands.is_empty(),
        "{:?}",
        policy.setup.commands
    );
    for command in &policy.verify.commands {
        assert!(!command.contains("deny"), "{command}");
    }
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
