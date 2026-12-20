//! The operator configuration of version 1 (SPEC 16.4, CFG-2, CFG-5, CFG-6).
//!
//! The types hold every key of 16.4, and [`OperatorConfig::parse`] reads a
//! file of them from its bytes. Nothing here opens a file: the crate that
//! reads it hands the bytes over (19.1). A file is invalid where it holds a key
//! that version 1 does not have, where its `schema_version` is not one this
//! build knows (CFG-2), and in each case of CFG-6; the error names the key.
//! [`json_schema`] generates the JSON Schema of the file for editor support
//! (CFG-2).

use crate::toml_file::{self, Failure, SchemaVersion, at_position};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema as schema};
use serde::de::{self, Deserializer, Unexpected, Visitor};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

pub use crate::toml_file::{Position, SCHEMA_VERSION};

/// The operator configuration of version 1, every key of 16.4.
///
/// A key that the file may leave out holds what the table of 16.4 says for
/// it: `None`, an empty collection or the default of 9.4 and section 14.
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Operator configuration, version 1 (SPEC 16.4)")]
pub struct OperatorConfig {
    /// The version of the file; this build knows 1 alone (CFG-2).
    schema_version: SchemaVersion,
    /// The data directory (9.1).
    pub data_dir: AbsolutePath,
    /// The tools directory (WS-7a). Without it no check tool is present.
    pub tools_dir: Option<AbsolutePath>,
    /// The credential mode and the subscription token's file (13.5).
    #[serde(default)]
    pub credentials: Credentials,
    /// The GitHub App that this build authenticates as (5.7). Without it a
    /// command that needs GitHub refuses.
    #[serde(default, deserialize_with = "github")]
    #[schemars(with = "Option<GitHubTable>")]
    pub github: Option<GitHubApp>,
    /// The sandbox level (13.3).
    pub sandbox: Sandbox,
    /// The agent CLI (10.3).
    #[serde(default)]
    pub agent: Agent,
    /// The directories of each ecosystem (WS-7).
    #[serde(default)]
    pub ecosystem: Ecosystems,
    /// The names that join the egress list (SEC-11).
    #[serde(default)]
    pub egress: Egress,
    /// The session and capture limits (section 14, 9.4).
    #[serde(default)]
    pub limits: Limits,
    /// The price table, one row for each model id (BUD-3). A model without a
    /// row starts no session.
    #[serde(default)]
    pub prices: BTreeMap<String, PriceRow>,
    /// The repository allowlist, the table `[[repository]]`. Without an entry
    /// the factory works on no repository.
    #[serde(default, rename = "repository")]
    pub repositories: Vec<Repository>,
}

// The tables with a default derive `Serialize` only so that `schemars` can
// write that default into the JSON Schema; nothing writes the file.

/// `[credentials]` (13.5).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Credentials {
    /// The credential mode; `subscription` where the file leaves it out.
    #[serde(default)]
    pub mode: CredentialMode,
    /// The file that holds the subscription token and nothing else, with mode
    /// 0600. Without it no agent session starts.
    pub subscription_token_file: Option<AbsolutePath>,
}

/// `[credentials] mode`. Version 1 has one value: the API-key modes of 13.5
/// are not scheduled (22).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CredentialMode {
    /// The agent CLI's subscription login, the default of 13.5.
    #[default]
    Subscription,
}

/// `[github]` with both of its keys (5.7, 13.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubApp {
    /// The id of the GitHub App.
    pub app_id: u64,
    /// The file of its private key, with mode 0600.
    pub private_key_file: AbsolutePath,
}

/// `[github]` as the file writes it: both keys or neither (CFG-6).
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("dependentRequired" = {
    "app_id": ["private_key_file"],
    "private_key_file": ["app_id"]
}))]
struct GitHubTable {
    /// The id of the GitHub App that this build authenticates as (5.7).
    app_id: Option<u64>,
    /// The file of the App's private key, with mode 0600 (13.5).
    private_key_file: Option<AbsolutePath>,
}

fn github<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<GitHubApp>, D::Error> {
    let table = GitHubTable::deserialize(deserializer)?;
    match (table.app_id, table.private_key_file) {
        (Some(app_id), Some(private_key_file)) => Ok(Some(GitHubApp {
            app_id,
            private_key_file,
        })),
        (None, None) => Ok(None),
        (Some(_), None) => Err(de::Error::missing_field("private_key_file")),
        (None, Some(_)) => Err(de::Error::missing_field("app_id")),
    }
}

/// `[sandbox]` (13.3).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sandbox {
    /// The level; SEC-7 says which command accepts which.
    pub level: SandboxLevel,
}

/// `[sandbox] level`. `none` is no value of the file: a test sets it in code,
/// with the fake agent (SEC-7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SandboxLevel {
    /// The passthrough, with the fake agent alone: no value of the file,
    /// which a test sets in code (SEC-7).
    #[serde(skip)]
    #[schemars(skip)]
    None,
    /// The bubblewrap backend.
    Process,
    /// The microVM backend (M2).
    Hardened,
}

/// `[agent]` (10.3).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    /// The executable of the agent CLI. Without it no agent session starts.
    pub cli: Option<AbsolutePath>,
}

/// `[ecosystem]`: one table for each ecosystem, of which version 1 knows
/// `rust` alone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ecosystems {
    /// `[ecosystem.rust]`.
    #[serde(default)]
    pub rust: RustEcosystem,
}

/// `[ecosystem.rust]` (WS-7).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RustEcosystem {
    /// The toolchains directory. Without it no toolchain is present.
    pub toolchains_dir: Option<AbsolutePath>,
}

/// `[egress]` (SEC-11).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Egress {
    /// Names that join the list of SEC-11 for every sandbox instance, each
    /// compared as SEC-10b says.
    #[serde(default)]
    pub extra_hosts: Vec<String>,
}

/// `[limits]`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// `[limits.session]` (section 14).
    #[serde(default)]
    pub session: SessionLimits,
    /// `[limits.capture]` (9.4).
    #[serde(default)]
    pub capture: CaptureLimits,
    /// `[limits.slots]` (8.3, 7.3).
    #[serde(default)]
    pub slots: SlotLimits,
    /// `[limits.review_queue]` (8.3).
    #[serde(default)]
    pub review_queue: ReviewQueueLimits,
    /// `[limits.daily]` (section 14, BUD-2).
    #[serde(default)]
    pub daily: DailyLimits,
}

/// `[limits.session]`: the session limits of section 14, whose numbers are
/// the defaults (D-22).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SessionLimits {
    /// Turns of a session.
    pub turns: Limit,
    /// Minutes of wall clock of a session.
    pub minutes: Limit,
    /// Dollars of an `implement` session.
    pub implement_usd: PositiveAmount,
    /// Dollars of a `review` session.
    pub review_usd: PositiveAmount,
    /// Dollars of a `plan` session.
    pub plan_usd: PositiveAmount,
}

impl Default for SessionLimits {
    fn default() -> Self {
        Self {
            turns: Limit::new(200),
            minutes: Limit::new(90),
            implement_usd: PositiveAmount(20.0),
            review_usd: PositiveAmount(3.0),
            plan_usd: PositiveAmount(3.0),
        }
    }
}

/// `[limits.capture]`: the capture limits of 9.4, whose numbers are the
/// defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CaptureLimits {
    /// Bytes of one file.
    pub file_bytes: Limit,
    /// New or changed bytes of a candidate.
    pub candidate_bytes: Limit,
    /// Seconds of the sandboxed staging step.
    pub timeout_secs: Limit,
}

impl Default for CaptureLimits {
    fn default() -> Self {
        Self {
            file_bytes: Limit::new(5 * 1024 * 1024),
            candidate_bytes: Limit::new(50 * 1024 * 1024),
            timeout_secs: Limit::new(300),
        }
    }
}

/// `[limits.slots]`: the limits of 8.3 on the runs that hold a slot (7.3),
/// whose numbers are the defaults. A policy may lower the limit of its own
/// repository (CFG-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SlotLimits {
    /// Runs that hold a slot, over every repository.
    pub global: Limit,
    /// Runs that hold a slot in one repository.
    pub per_repository: Limit,
}

impl Default for SlotLimits {
    fn default() -> Self {
        Self {
            global: Limit::new(4),
            per_repository: Limit::new(2),
        }
    }
}

/// `[limits.review_queue]`: the limit of 8.3 on the runs of a repository
/// that await human review, at which its dispatch pauses, whose number is
/// the default. A policy may lower the limit of its own repository (CFG-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ReviewQueueLimits {
    /// Runs of one repository that await human review.
    pub per_repository: Limit,
}

impl Default for ReviewQueueLimits {
    fn default() -> Self {
        Self {
            per_repository: Limit::new(3),
        }
    }
}

/// `[limits.daily]`: the daily limits of section 14, in dollars of a UTC
/// day, whose numbers are the defaults and stay assumed (D-14). At either,
/// less its headroom, dispatch pauses until the next UTC day (BUD-2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DailyLimits {
    /// Dollars that one repository spends in a day.
    pub per_repository_usd: PositiveAmount,
    /// Dollars that every repository spends in a day, together.
    pub global_usd: PositiveAmount,
}

impl Default for DailyLimits {
    fn default() -> Self {
        Self {
            per_repository_usd: PositiveAmount(100.0),
            global_usd: PositiveAmount(150.0),
        }
    }
}

/// `[prices."<model id>"]`: one row of the price table (BUD-3).
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PriceRow {
    /// Input tokens.
    pub input: Price,
    /// Output tokens.
    pub output: Price,
    /// Tokens read from the cache.
    pub cache_read: Price,
    /// Tokens written to the cache for five minutes.
    pub cache_write_5m: Price,
    /// Tokens written to the cache for one hour.
    pub cache_write_1h: Price,
}

/// One entry of `[[repository]]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Repository {
    /// The repository, as `owner/repo`.
    pub name: String,
    /// The required CI checks of the repository (VAL-8).
    #[serde(default)]
    pub required_checks: Vec<RequiredCheck>,
    /// Whether the stage `review` runs on the repository's issues: `false`
    /// turns it off for every tier, which only the operator configuration
    /// may do for a tier above 0 (VAL-13, CFG-1).
    #[serde(default = "runs")]
    #[schemars(default = "runs")]
    pub review: bool,
    /// The blobs of the base-context workflows that the operator
    /// acknowledged, each by its SHA (VAL-6a). A workflow whose blob is not
    /// among them fails the workflow audit, so a changed blob pauses the
    /// dispatch until the operator names the new one.
    #[serde(default)]
    pub acknowledged_workflows: Vec<BlobSha>,
}

/// `[[repository]] review` where the file leaves it out: the stage runs.
const fn runs() -> bool {
    true
}

/// The SHA of a Git blob, as Git writes it: 40 lowercase hexadecimal digits
/// (CFG-6).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct BlobSha(String);

impl BlobSha {
    /// The SHA.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for BlobSha {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let sha = String::deserialize(deserializer)?;
        if sha.len() == 40 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            Ok(Self(sha))
        } else {
            Err(de::Error::invalid_value(
                Unexpected::Str(&sha),
                &"the SHA of a blob, 40 lowercase hexadecimal digits as Git writes it",
            ))
        }
    }
}

impl JsonSchema for BlobSha {
    fn schema_name() -> Cow<'static, str> {
        "BlobSha".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        schema!({
            "type": "string",
            "pattern": "^[0-9a-f]{40}$",
            "description": "The SHA of a Git blob, 40 lowercase hexadecimal digits"
        })
    }
}

/// One required CI check (VAL-8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RequiredCheck {
    /// The check-run name, as the API returns it.
    pub name: String,
    /// The App that runs the check.
    pub app_id: u64,
}

/// A path that the file names. It is absolute: the file expands neither `~`
/// nor a variable (CFG-6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AbsolutePath(PathBuf);

impl AbsolutePath {
    /// The path.
    #[must_use]
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

impl<'de> Deserialize<'de> for AbsolutePath {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let path = String::deserialize(deserializer)?;
        if path.starts_with('/') {
            Ok(Self(PathBuf::from(path)))
        } else {
            Err(de::Error::invalid_value(
                Unexpected::Str(&path),
                &"an absolute path, since the file expands neither `~` nor a variable",
            ))
        }
    }
}

impl JsonSchema for AbsolutePath {
    fn schema_name() -> Cow<'static, str> {
        "AbsolutePath".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        schema!({
            "type": "string",
            "pattern": "^/",
            "description": "An absolute path; the file expands neither `~` nor a variable"
        })
    }
}

/// A limit: a whole number greater than zero (CFG-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Limit(NonZeroU64);

impl Limit {
    /// A limit of the build's defaults, which is never zero.
    pub(crate) const fn new(value: u64) -> Self {
        match NonZeroU64::new(value) {
            Some(value) => Self(value),
            None => panic!("a default limit is zero"),
        }
    }

    /// The number.
    #[must_use]
    pub fn get(self) -> u64 {
        self.0.get()
    }
}

impl<'de> Deserialize<'de> for Limit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct WholeNumber;

        impl Visitor<'_> for WholeNumber {
            type Value = Limit;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a whole number greater than zero")
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Limit, E> {
                u64::try_from(value)
                    .ok()
                    .and_then(NonZeroU64::new)
                    .map(Limit)
                    .ok_or_else(|| E::invalid_value(Unexpected::Signed(value), &self))
            }
        }

        deserializer.deserialize_i64(WholeNumber)
    }
}

impl JsonSchema for Limit {
    fn schema_name() -> Cow<'static, str> {
        "Limit".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        schema!({ "type": "integer", "minimum": 1 })
    }
}

/// A number of dollars greater than zero, as `implement_usd` is (CFG-6).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PositiveAmount(f64);

impl PositiveAmount {
    /// The number.
    #[must_use]
    pub fn get(self) -> f64 {
        self.0
    }
}

impl<'de> Deserialize<'de> for PositiveAmount {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_f64(Amount { zero: false })
            .map(Self)
    }
}

impl JsonSchema for PositiveAmount {
    fn schema_name() -> Cow<'static, str> {
        "PositiveAmount".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        schema!({ "type": "number", "exclusiveMinimum": 0 })
    }
}

/// A price: a number that is not negative (CFG-6).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price(f64);

impl Price {
    /// The number.
    #[must_use]
    pub fn get(self) -> f64 {
        self.0
    }
}

impl<'de> Deserialize<'de> for Price {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_f64(Amount { zero: true })
            .map(Self)
    }
}

impl JsonSchema for Price {
    fn schema_name() -> Cow<'static, str> {
        "Price".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        schema!({ "type": "number", "minimum": 0 })
    }
}

/// Reads a finite number, written as an integer or a float, that is greater
/// than zero, or not negative where `zero` is allowed.
struct Amount {
    zero: bool,
}

impl Visitor<'_> for Amount {
    type Value = f64;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.zero {
            "a number that is not negative"
        } else {
            "a number greater than zero"
        })
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<f64, E> {
        if self.accepts(value) {
            Ok(value)
        } else {
            Err(E::invalid_value(Unexpected::Float(value), &self))
        }
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<f64, E> {
        // A price or a limit in dollars is far below 2^53, where an integer
        // would lose precision as a float.
        #[allow(clippy::cast_precision_loss)]
        let float = value as f64;
        if self.accepts(float) {
            Ok(float)
        } else {
            Err(E::invalid_value(Unexpected::Signed(value), &self))
        }
    }
}

impl Amount {
    fn accepts(&self, value: f64) -> bool {
        value.is_finite() && if self.zero { value >= 0.0 } else { value > 0.0 }
    }
}

/// The JSON Schema of the operator configuration of version 1 (CFG-2).
#[must_use]
pub fn json_schema() -> Schema {
    schemars::schema_for!(OperatorConfig)
}

/// Why a file is not a valid operator configuration of version 1.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// The bytes are not UTF-8, as a TOML file is.
    #[error("the operator configuration is not UTF-8: byte {offset} starts no character")]
    NotUtf8 {
        /// The offset of the first byte that starts no character.
        offset: usize,
    },
    /// The text is not TOML.
    #[error("the operator configuration is not TOML{}: {message}", at_position(*.at))]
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

impl ConfigError {
    /// The key that the error names, where it names one.
    #[must_use]
    pub fn key(&self) -> Option<&str> {
        match self {
            Self::Key { key, .. } => Some(key),
            Self::NotUtf8 { .. } | Self::Syntax { .. } => None,
        }
    }
}

impl OperatorConfig {
    /// Parses an operator configuration of version 1 from the bytes of its
    /// file (16.4). The file is invalid where it is not TOML, where its
    /// `schema_version` is missing or not [`SCHEMA_VERSION`], where it holds a
    /// key that version 1 does not have (CFG-2), and in each case of CFG-6.
    ///
    /// # Errors
    ///
    /// The first thing wrong with the file, which names the key where there
    /// is one.
    ///
    /// ```
    /// use factory_core::config::OperatorConfig;
    ///
    /// let file = b"schema_version = 1\ndata_dir = \"/srv/sf/data\"\n[sandbox]\nlevel = \"process\"\n";
    /// let config = OperatorConfig::parse(file)?;
    /// assert_eq!(config.limits.session.turns.get(), 200);
    ///
    /// let error = OperatorConfig::parse(b"schema_version = 2\n").unwrap_err();
    /// assert_eq!(error.key(), Some("schema_version"));
    /// # Ok::<(), factory_core::config::ConfigError>(())
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<Self, ConfigError> {
        toml_file::parse(bytes, "the operator configuration").map_err(ConfigError::from)
    }
}

impl From<Failure> for ConfigError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::NotUtf8 { offset } => Self::NotUtf8 { offset },
            Failure::Syntax { message, at } => Self::Syntax { message, at },
            Failure::Key { key, problem, at } => Self::Key { key, problem, at },
        }
    }
}
