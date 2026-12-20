//! The repository policy of version 1 (SPEC 16.2, CFG-2, CFG-5, CFG-7).
//!
//! The types hold every key of 16.2, and [`Policy::parse`] reads a policy
//! from the bytes of `.factory/policy.toml`. Nothing here opens a file or
//! reads a commit: the crate that reads the policy at a default-branch commit
//! hands the bytes over (INV-10, 19.1). A policy is invalid where it holds a
//! key that version 1 does not have, where its `schema_version` is not one
//! this build knows (CFG-2), where a path pattern cannot be read (VAL-5c),
//! where a check tool's name or version is of no form of WS-7a, and in each
//! case of CFG-7; the error names the key. [`json_schema`] generates the JSON
//! Schema of the file for editor support (CFG-2).

use crate::check_tool::{self, CheckTool, CheckToolError};
use crate::config::{Limit, RequiredCheck};
use crate::ecosystem::{self, Ecosystem};
use crate::path_pattern::PathPattern;
use crate::toml_file::{self, Failure, SchemaVersion, at_position};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema as schema};
use serde::de::{self, Deserializer, Unexpected, Visitor};
use serde::{Deserialize, Serialize, Serializer};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

pub use crate::toml_file::{Position, SCHEMA_VERSION};

/// The path of the policy, from the root of a tree (16.1). It is read at a
/// default-branch commit and never from a workspace (INV-10).
pub const PATH: &str = ".factory/policy.toml";

/// A policy of version 1, every key of 16.2.
///
/// A key that the policy may leave out holds what the table of 16.2 says for
/// it: `None`, an empty list or a default of the specification.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Repository policy, version 1 (SPEC 16.2)")]
pub struct Policy {
    /// The version of the file; this build knows 1 alone (CFG-2).
    schema_version: SchemaVersion,
    /// The ecosystem of the repository (9.5).
    pub ecosystem: EcosystemName,
    /// The optional stages (7.1, CFG-1).
    #[serde(default)]
    pub stages: Stages,
    /// The model and effort of each stage that runs a session (BUD-3).
    #[serde(default)]
    pub models: Models,
    /// The round caps, the size budget and the tool-call deadline.
    #[serde(default)]
    pub limits: Limits,
    /// The setup commands (WS-4).
    #[serde(default)]
    pub setup: Setup,
    /// The verify commands (11.2).
    pub verify: Verify,
    /// The check tools, each at one exact version, in order of name (WS-7a).
    #[serde(default, deserialize_with = "check_tools")]
    #[schemars(schema_with = "tools_schema")]
    pub tools: Vec<CheckTool>,
    /// The CI wait and the checks that the policy adds (VAL-8).
    #[serde(default)]
    pub ci: Ci,
    /// The merge settings (12.3, D-9).
    #[serde(default)]
    pub merge: Merge,
    /// The patterns that admit a file to the instruction set (AG-2a).
    #[serde(default)]
    pub instructions: Instructions,
    /// The lists of path patterns of the integrity stage (11.3, VAL-5).
    #[serde(default)]
    pub paths: Paths,
}

// The tables with a default derive `Serialize` only so that `schemars` can
// write that default into the JSON Schema; nothing writes the file.

/// `ecosystem`. Version 1 knows one (9.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EcosystemName {
    /// The `rust` implementation of `Ecosystem`.
    Rust,
}

impl EcosystemName {
    /// The implementation of `Ecosystem` that the name names (9.5).
    #[must_use]
    pub fn ecosystem(self) -> &'static dyn Ecosystem {
        match self {
            Self::Rust => &ecosystem::Rust,
        }
    }
}

/// `[stages]`. The change that builds a stage says what a key left out
/// means for it (BOOT-6): `plan` and `review` run where it is left out
/// (16.2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Stages {
    /// `plan`: `"auto"`, by tier and risk, or `false`, which never removes
    /// the plan gate (7.4, CFG-1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<PlanStage>,
    /// `author_tests` (M3).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author_tests: Option<bool>,
    /// `review` (M2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<bool>,
}

/// `[stages] plan`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanStage {
    /// `"auto"`: by tier and risk.
    Auto,
    /// `false`: only where the plan gate of 7.4 asks for it.
    Off,
}

impl<'de> Deserialize<'de> for PlanStage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct AutoOrFalse;

        impl Visitor<'_> for AutoOrFalse {
            type Value = PlanStage;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("`\"auto\"` or `false`")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<PlanStage, E> {
                if value == "auto" {
                    Ok(PlanStage::Auto)
                } else {
                    Err(E::invalid_value(Unexpected::Str(value), &self))
                }
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<PlanStage, E> {
                if value {
                    Err(E::invalid_value(Unexpected::Bool(value), &self))
                } else {
                    Ok(PlanStage::Off)
                }
            }
        }

        deserializer.deserialize_any(AutoOrFalse)
    }
}

impl Serialize for PlanStage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Auto => serializer.serialize_str("auto"),
            Self::Off => serializer.serialize_bool(false),
        }
    }
}

impl JsonSchema for PlanStage {
    fn schema_name() -> Cow<'static, str> {
        "PlanStage".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        schema!({ "enum": ["auto", false] })
    }
}

/// `[models]`: the stages that run a session, each with its model (BUD-3).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Models {
    /// `plan`. Without it no `plan` session starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<Model>,
    /// `implement`. Without it no `implement` session starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub implement: Option<Model>,
    /// `review` (M2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<Model>,
}

impl Models {
    /// The model that `[models]` names for `stage`, where it names one.
    #[must_use]
    pub fn get(&self, stage: SessionStage) -> Option<&Model> {
        match stage {
            SessionStage::Plan => self.plan.as_ref(),
            SessionStage::Implement => self.implement.as_ref(),
            SessionStage::Review => self.review.as_ref(),
        }
    }
}

/// A stage that runs an agent session, by its key of `[models]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SessionStage {
    /// `plan`.
    Plan,
    /// `implement`.
    Implement,
    /// `review` (M2).
    Review,
}

impl SessionStage {
    /// The stages that this build runs a session of, for which the host
    /// needs a row of the price table (BUD-3): `implement`, and `plan` and
    /// `review` where each runs for the issue (7.3, VAL-13).
    pub const BUILT: &[Self] = &[Self::Plan, Self::Implement, Self::Review];

    /// The stage's key of `[models]`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Implement => "implement",
            Self::Review => "review",
        }
    }
}

impl fmt::Display for SessionStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

/// The model of one stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Model {
    /// The model id, which the price table of the operator configuration
    /// prices (BUD-3).
    #[serde(deserialize_with = "not_blank_model_id")]
    pub id: String,
    /// The effort, as the agent CLI is given it.
    #[serde(deserialize_with = "not_blank_effort")]
    pub effort: String,
}

/// `[limits]`: the round caps of 7.3, the size budget of 11.3 and the
/// tool-call deadline of 8.2, whose numbers are the defaults, and the limits
/// of 8.3 on the runs of the repository that hold a slot and that await
/// human review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Plan rounds.
    pub plan_rounds: Limit,
    /// Verify rounds.
    pub verify_rounds: Limit,
    /// CI rounds.
    pub ci_rounds: Limit,
    /// Review rounds.
    pub review_rounds: Limit,
    /// Changed lines of a diff, lockfiles and generated files excluded.
    pub max_changed_lines: Limit,
    /// Seconds that one tool call of a session may stay outstanding (AG-8).
    pub tool_call_timeout_secs: Limit,
    /// Runs that hold a slot in this repository (8.3, 7.3), where the policy
    /// lowers the operator's limit (CFG-1): the lower of the two holds, and
    /// the operator's where the policy names none.
    pub slots: Option<Limit>,
    /// Runs of this repository that await human review (8.3), where the
    /// policy lowers the operator's limit (CFG-1): the lower of the two
    /// holds, and the operator's where the policy names none.
    pub review_queue: Option<Limit>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            plan_rounds: Limit::new(2),
            verify_rounds: Limit::new(3),
            ci_rounds: Limit::new(2),
            review_rounds: Limit::new(2),
            max_changed_lines: Limit::new(600),
            tool_call_timeout_secs: Limit::new(1800),
            slots: None,
            review_queue: None,
        }
    }
}

/// `[setup]` (WS-4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Setup {
    /// The command lines, run in order at the start of each activity that
    /// builds.
    #[serde(deserialize_with = "command_lines")]
    #[schemars(with = "Vec<CommandLine>")]
    pub commands: Vec<String>,
    /// The timeout of the setup step, in seconds (WS-4).
    pub timeout_secs: Limit,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            commands: Vec::new(),
            timeout_secs: Limit::new(600),
        }
    }
}

/// `[verify]` (11.2).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Verify {
    /// The command lines, at least one, run in order on the candidate export.
    #[serde(deserialize_with = "verify_commands")]
    #[schemars(with = "Vec<CommandLine>", length(min = 1))]
    pub commands: Vec<String>,
    /// The command timeout of verify, in seconds (8.2).
    #[serde(default = "verify_timeout")]
    pub timeout_secs: Limit,
}

fn verify_timeout() -> Limit {
    Limit::new(1800)
}

/// `[ci]` (8.2, VAL-8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Ci {
    /// Seconds from the push of the head that the `ci` wait lasts.
    pub timeout_secs: Limit,
    /// The checks that join the operator's list of the repository; the base
    /// list is operator configuration (VAL-8).
    pub extra_required_checks: Vec<RequiredCheck>,
}

impl Default for Ci {
    fn default() -> Self {
        Self {
            timeout_secs: Limit::new(3600),
            extra_required_checks: Vec::new(),
        }
    }
}

/// `[merge]` (12.3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Merge {
    /// Who merges.
    pub strategy: MergeStrategy,
    /// When a branch is brought up to date before a merge (D-9).
    pub update_when_behind: UpdateWhenBehind,
}

/// `[merge] strategy`. `native_queue` is not scheduled and is no value of
/// version 1 (12.3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MergeStrategy {
    /// The human merges, and the factory observes the merge (7.7).
    Human,
    /// The factory's merge coordinator, the default from M2.
    #[default]
    FactorySerial,
}

/// `[merge] update_when_behind` (D-9).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpdateWhenBehind {
    /// Only where the test-merge conflicts.
    #[default]
    OnConflict,
    /// Whenever the branch is behind.
    Always,
}

/// `[instructions]` (AG-2a).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Instructions {
    /// A match admits a file that an instruction reference names (AG-2a,
    /// AG-2b).
    #[serde(deserialize_with = "toml_file::entries")]
    pub directories: Vec<PathPattern>,
}

impl Default for Instructions {
    fn default() -> Self {
        Self {
            // A readable pattern; a test holds the default to it.
            directories: PathPattern::new("/docs/**").into_iter().collect(),
        }
    }
}

/// `[paths]`: path patterns, each matched as VAL-5b says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Paths {
    /// Protected paths beside the built-in list (11.3, CFG-1).
    #[serde(deserialize_with = "toml_file::entries")]
    pub protected_extra: Vec<PathPattern>,
    /// Generated files, which the size budget exempts (VAL-5).
    #[serde(deserialize_with = "toml_file::entries")]
    pub generated: Vec<PathPattern>,
    /// Lockfiles, which the size budget exempts (VAL-5).
    #[serde(deserialize_with = "toml_file::entries")]
    pub lockfiles: Vec<PathPattern>,
}

impl<'de> Deserialize<'de> for PathPattern {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let pattern = String::deserialize(deserializer)?;
        Self::new(&pattern).map_err(de::Error::custom)
    }
}

impl Serialize for PathPattern {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl JsonSchema for PathPattern {
    fn schema_name() -> Cow<'static, str> {
        "PathPattern".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        schema!({
            "type": "string",
            "minLength": 1,
            "not": { "pattern": "[\\[\\]{}\\\\]|/$" },
            "description": "A path pattern of VAL-5c: `*`, `**` and `?`; any depth unless it starts with `/`"
        })
    }
}

/// A key of `[tools]`: a name of WS-7a's form.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct ToolName(String);

impl<'de> Deserialize<'de> for ToolName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        if check_tool::is_name(&name) {
            Ok(Self(name))
        } else {
            Err(de::Error::custom(CheckToolError::Name(name)))
        }
    }
}

/// A value of `[tools]`: a version of WS-7a's form.
struct ToolVersion(String);

impl<'de> Deserialize<'de> for ToolVersion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let version = String::deserialize(deserializer)?;
        if check_tool::is_version(&version) {
            Ok(Self(version))
        } else {
            Err(de::Error::custom(format_args!(
                "the version `{version}` is of no form of WS-7a: letters, digits, dots, hyphens and `+`, beginning with a letter or a digit"
            )))
        }
    }
}

/// The schema of `[tools]`: a name of WS-7a's form for each key, and one
/// exact version for each value.
fn tools_schema(_: &mut SchemaGenerator) -> Schema {
    schema!({
        "type": "object",
        "propertyNames": { "pattern": "^[a-z][a-z0-9-]*$" },
        "additionalProperties": {
            "type": "string",
            "pattern": "^[A-Za-z0-9][A-Za-z0-9.+-]*$",
            "description": "One exact version: no range and no \"latest\""
        },
        "default": {}
    })
}

fn check_tools<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<CheckTool>, D::Error> {
    BTreeMap::<ToolName, ToolVersion>::deserialize(deserializer)?
        .into_iter()
        .map(|(name, version)| CheckTool::new(&name.0, &version.0).map_err(de::Error::custom))
        .collect()
}

/// A command line, run as a setup or a verify command is run. It is not
/// blank.
struct CommandLine(String);

impl<'de> Deserialize<'de> for CommandLine {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let line = String::deserialize(deserializer)?;
        if line.trim().is_empty() {
            Err(de::Error::invalid_value(
                Unexpected::Str(&line),
                &"a command line that is not blank",
            ))
        } else {
            Ok(Self(line))
        }
    }
}

impl JsonSchema for CommandLine {
    fn schema_name() -> Cow<'static, str> {
        "CommandLine".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        schema!({ "type": "string", "pattern": "\\S" })
    }
}

fn command_lines<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let lines: Vec<CommandLine> = toml_file::entries(deserializer)?;
    Ok(lines.into_iter().map(|line| line.0).collect())
}

fn verify_commands<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let lines = command_lines(deserializer)?;
    if lines.is_empty() {
        Err(de::Error::invalid_length(0, &"at least one command"))
    } else {
        Ok(lines)
    }
}

fn not_blank_model_id<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let id = String::deserialize(deserializer)?;
    if id.trim().is_empty() {
        Err(de::Error::invalid_value(
            Unexpected::Str(&id),
            &"a model id that is not blank",
        ))
    } else {
        Ok(id)
    }
}

fn not_blank_effort<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let effort = String::deserialize(deserializer)?;
    if effort.trim().is_empty() {
        Err(de::Error::invalid_value(
            Unexpected::Str(&effort),
            &"an effort that is not blank",
        ))
    } else {
        Ok(effort)
    }
}

/// The JSON Schema of a policy of version 1 (CFG-2).
#[must_use]
pub fn json_schema() -> Schema {
    schemars::schema_for!(Policy)
}

/// Why a file is not a valid policy of version 1. Any of them makes the
/// policy invalid (16.3).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PolicyError {
    /// The bytes are not UTF-8, as a TOML file is.
    #[error("the policy is not UTF-8: byte {offset} starts no character")]
    NotUtf8 {
        /// The offset of the first byte that starts no character.
        offset: usize,
    },
    /// The text is not TOML.
    #[error("the policy is not TOML{}: {message}", at_position(*.at))]
    Syntax {
        /// What the TOML parser reports.
        message: String,
        /// Where it lies.
        at: Option<Position>,
    },
    /// A key is wrong: unknown, missing, or with a value that it may not have.
    #[error("`{key}`{}: {problem}", at_position(*.at))]
    Key {
        /// The key, as a dotted path from the top of the file, with `[i]` for
        /// the entry of an array.
        key: String,
        /// What is wrong with it.
        problem: String,
        /// Where it lies, where the file holds it.
        at: Option<Position>,
    },
}

impl PolicyError {
    /// The key that the error names, where it names one.
    #[must_use]
    pub fn key(&self) -> Option<&str> {
        match self {
            Self::Key { key, .. } => Some(key),
            Self::NotUtf8 { .. } | Self::Syntax { .. } => None,
        }
    }
}

impl From<Failure> for PolicyError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::NotUtf8 { offset } => Self::NotUtf8 { offset },
            Failure::Syntax { message, at } => Self::Syntax { message, at },
            Failure::Key { key, problem, at } => Self::Key { key, problem, at },
        }
    }
}

impl Policy {
    /// Parses a policy of version 1 from the bytes of `.factory/policy.toml`
    /// (16.2). The policy is invalid in each case that the module names.
    ///
    /// # Errors
    ///
    /// The first thing wrong with the policy, which names the key where there
    /// is one.
    ///
    /// ```
    /// use factory_core::policy::Policy;
    ///
    /// let file = b"schema_version = 1\necosystem = \"rust\"\n[verify]\ncommands = [\"make test\"]\n";
    /// let policy = Policy::parse(file)?;
    /// assert_eq!(policy.limits.verify_rounds.get(), 3);
    ///
    /// let error = Policy::parse(b"schema_version = 1\necosystem = \"rust\"\n[paths]\ngenerated = [\"x/\"]\n")
    ///     .unwrap_err();
    /// assert_eq!(error.key(), Some("paths.generated[0]"));
    /// # Ok::<(), factory_core::policy::PolicyError>(())
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<Self, PolicyError> {
        toml_file::parse(bytes, "the policy").map_err(PolicyError::from)
    }
}
