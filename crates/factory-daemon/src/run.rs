//! `sf run <owner/repo#n>` (CLI-3, 8.8), as far as this build has made it:
//! the start of ORCH-8, step 1 of the claim and its run row (8.2). It is the
//! first join of the engine, the store and the GitHub adapter.
//!
//! - Before anything else the value of the subscription token is read, and
//!   a value that is too short ends the command (SEC-13).
//! - The store lock is taken (ORCH-8, step 1), and every other non-terminal
//!   run of the store is named, with its issue and its stage (ORCH-12),
//!   from the store alone.
//! - The labels of the repository are read (GH-3a), which `sf run` does at
//!   its start.
//! - Where the store holds a non-terminal run of the issue, nothing is
//!   claimed anew: this build reports the run and its stage.
//! - Otherwise step 1 of 8.2 is made in its order: the rules on the name of
//!   the work branch (GH-22); the issue as GH-21 reads it, held to rules 1,
//!   2, 6 and 7 of 5.3 under SEC-1; the snapshot, with the tier, the risk
//!   and the type under SEC-1; the head of the default branch, both
//!   `base_sha` and `policy_sha`; the base tree (WS-13); the toolchain and
//!   the check tools that the policy at that commit names (WS-7, WS-7a) and
//!   the row of the price table for the model of each stage that this build
//!   runs a session of (BUD-3); and the sanitisation of the snapshot, with
//!   the rules of WI-4 over the title and the body as
//!   sanitised (SEC-4). A claim that ends there writes nothing, to the store
//!   or to GitHub, and the report names every failed rule and every entry of
//!   a rule list (ORCH-11).
//! - Step 2 inserts the run row with what the claim read, in one transaction
//!   with its event (ORCH-3, ORCH-6). The run's state is the engine's: the row
//!   is made from what [`engine::step`] makes of [`Event::Claim`].
//!
//! The writes of the claim, steps 3 to 5, are not built: `sf run` reports
//! that the claim stops there and exits with a failure. The reaping of step 2
//! of ORCH-8 is not built either.

use std::collections::hash_map::RandomState;
use std::fmt::Write as _;
use std::hash::{BuildHasher as _, Hasher as _};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use factory_agent::session::Token;
use factory_core::base_tree::{self, Fault};
use factory_core::config::OperatorConfig;
use factory_core::ecosystem::HostTriple;
use factory_core::engine::{
    self, Clock, EngineConfig, Event, IdGen, IssueKey, Mode, RunId, Sha, Stage, State, Timestamp,
};
use factory_core::issue::{ClaimRule, IdFault, Reason, claim_rules};
use factory_core::labels::{self, Missing as MissingLabel};
use factory_core::literal_scan::Scan;
use factory_core::policy::SessionStage;
use factory_core::readiness::{
    Account, Authority, Classes, Place, Refusal, Risk, Tier, accounts, approval, classes,
};
use factory_core::snapshot::{Content, Removed, Sanitised, Snapshot, snapshot};
use factory_github::app::{App, Repository};
use factory_github::commit::PolicyFault;
use factory_github::gateway::{Backoff, Gateway};
use factory_github::key::AppKey;
use factory_github::reads::{BranchRule, work_branch};
use factory_github::timer::{SystemTimer, Timer};
use factory_store::{
    NewEvent, RunRow, RunWrite, SqliteStore, Store, StoredSnapshot, Transition, Usage,
};
use serde_json::{Value, json};

use crate::host::{self, Directories};
use crate::sandbox_exec;

/// The issue that `sf run` is given, `owner/repo#n` (17).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub repository: Repository,
    pub number: u64,
}

impl Target {
    /// The target that `text` writes, where it has the form `owner/repo#n`
    /// with a number above 0.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (repository, digits) = text.rsplit_once('#')?;
        if digits.starts_with('0') || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        Some(Self {
            repository: Repository::parse(repository)?,
            number: digits.parse().ok()?,
        })
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}#{}", self.repository, self.number)
    }
}

/// A non-terminal run of the store other than that of the issue named,
/// which `sf run` names at its start (ORCH-12).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherRun {
    pub run: RunId,
    pub issue: IssueKey,
    pub stage: Stage,
}

/// Why step 1 of the claim ended, with no run row and nothing written to
/// GitHub (8.2, ORCH-11).
#[derive(Debug, Clone, PartialEq)]
pub enum Ended {
    /// The repository lacks labels of 5.2 (GH-3a).
    Labels(Vec<MissingLabel>),
    /// GitHub lists rules for the name of the work branch (GH-22).
    BranchRules {
        branch: String,
        rules: Vec<BranchRule>,
    },
    /// The issue fails rules of 5.3 (SEC-1, SEC-2).
    Issue(Vec<Refusal>),
    /// The base tree holds what WS-13 refuses.
    BaseTree { commit: Sha, faults: Vec<Fault> },
    /// The commit holds no valid policy (16.3).
    Policy { commit: Sha, fault: PolicyFault },
    /// The host lacks the toolchain or a check tool (WS-7, WS-7a), or the
    /// price table a row (BUD-3): each thing missing, in that order.
    Host { commit: Sha, missing: Vec<String> },
    /// The issue fails rules of WI-4.
    Rules(Vec<ClaimRule>),
}

/// How `sf run` came out.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The command did nothing: the operator configuration, the token, the
    /// target or the store refused it.
    Refused(String),
    /// A request to GitHub, or the store, failed during the claim.
    Failed(String),
    /// Step 1 of the claim ended (8.2).
    Ended(Ended),
    /// The run row was inserted (step 2 of 8.2). The writes of the claim are
    /// not built.
    Claimed { run: RunId, stage: Stage },
    /// The store holds a non-terminal run of the issue, so nothing was
    /// claimed anew. Going on with it is not built.
    Exists { run: RunId, stage: Stage },
}

/// What `sf run` reports (CLI-3).
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// The issue, `owner/repo#n`.
    pub target: String,
    /// The other non-terminal runs of the store (ORCH-12).
    pub others: Vec<OtherRun>,
    pub outcome: Outcome,
}

impl Report {
    fn refused(target: &Target, text: String) -> Self {
        Self {
            target: target.to_string(),
            others: Vec::new(),
            outcome: Outcome::Refused(text),
        }
    }

    /// The status to exit with. Every outcome of this build is a failure:
    /// no run goes on past its claim (CLI-3).
    pub fn exit_code(&self) -> ExitCode {
        ExitCode::FAILURE
    }

    /// The report for the terminal.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = String::new();
        for other in &self.others {
            let _ = writeln!(
                text,
                "sf run: run {} of issue #{} of repository {} is not terminal; its stage is `{}`",
                run_id_text(other.run),
                other.issue.number,
                other.issue.repo.0,
                other.stage.name(),
            );
        }
        let target = &self.target;
        match &self.outcome {
            Outcome::Refused(why) | Outcome::Failed(why) => {
                let _ = writeln!(text, "sf run: {why}");
            }
            Outcome::Ended(ended) => {
                let _ = writeln!(
                    text,
                    "sf run: {target} is not claimed: {}",
                    ended.headline()
                );
                for item in ended.items() {
                    let _ = writeln!(text, "  - {}", item.text);
                }
                if let Some(way_on) = ended.way_on() {
                    let _ = writeln!(text, "{way_on}");
                }
            }
            Outcome::Claimed { run, stage } => {
                let _ = writeln!(
                    text,
                    "sf run: {target} is claimed as run {}, at the stage `{}`. The writes of the \
                     claim, the ref, the labels and the status comment, are not built, so the \
                     run stops here.",
                    run_id_text(*run),
                    stage.name(),
                );
            }
            Outcome::Exists { run, stage } => {
                let _ = writeln!(
                    text,
                    "sf run: {target} has the non-terminal run {}, at the stage `{}`, so nothing \
                     is claimed anew. Going on with a run is not built.",
                    run_id_text(*run),
                    stage.name(),
                );
            }
        }
        text
    }

    /// The report as data (CLI-3).
    #[must_use]
    pub fn json(&self) -> String {
        let others: Vec<Value> = self
            .others
            .iter()
            .map(|other| {
                json!({
                    "run": run_id_text(other.run),
                    "repository_id": other.issue.repo.0,
                    "issue": other.issue.number,
                    "stage": other.stage.name(),
                })
            })
            .collect();
        let outcome = match &self.outcome {
            Outcome::Refused(why) => json!({ "outcome": "refused", "error": why }),
            Outcome::Failed(why) => json!({ "outcome": "failed", "error": why }),
            Outcome::Ended(ended) => {
                let mut value = json!({
                    "outcome": "claim_ended",
                    "reason": ended.kind(),
                    "text": ended.headline(),
                    "items": ended.items().into_iter().map(Item::json).collect::<Vec<_>>(),
                });
                if let Ended::BaseTree { commit, .. }
                | Ended::Policy { commit, .. }
                | Ended::Host { commit, .. } = ended
                {
                    value["commit"] = json!(commit.0);
                }
                if let Ended::BranchRules { branch, .. } = ended {
                    value["branch"] = json!(branch);
                }
                value
            }
            Outcome::Claimed { run, stage } => json!({
                "outcome": "claimed",
                "run": run_id_text(*run),
                "stage": stage.name(),
                "text": "the writes of the claim are not built, so the run stops here",
            }),
            Outcome::Exists { run, stage } => json!({
                "outcome": "exists",
                "run": run_id_text(*run),
                "stage": stage.name(),
                "text": "the issue has a non-terminal run, so nothing is claimed anew; going on \
                         with a run is not built",
            }),
        };
        let mut report = json!({ "ok": false, "others": others });
        report["target"] = json!(self.target);
        if let (Value::Object(report), Value::Object(outcome)) = (&mut report, outcome) {
            report.extend(outcome);
        }
        report.to_string()
    }
}

/// One entry of a report of a claim that ended: a failed rule, a missing
/// label or thing, or an entry of the rules on the work branch.
#[derive(Debug, Clone, PartialEq)]
struct Item {
    /// What it is, as data.
    data: Value,
    /// What the terminal says of it.
    text: String,
}

impl Item {
    fn new(kind: &str, text: String) -> Self {
        Self {
            data: json!({ "kind": kind }),
            text,
        }
    }

    fn json(self) -> Value {
        let mut data = self.data;
        data["text"] = json!(self.text);
        data
    }
}

impl Ended {
    fn kind(&self) -> &'static str {
        match self {
            Self::Labels(_) => "labels",
            Self::BranchRules { .. } => "branch_rules",
            Self::Issue(_) => "issue",
            Self::BaseTree { .. } => "base_tree",
            Self::Policy { .. } => "policy",
            Self::Host { .. } => "host",
            Self::Rules(_) => "rules",
        }
    }

    fn headline(&self) -> String {
        match self {
            Self::Labels(_) => "the repository lacks labels of 5.2, and the factory adds none \
                                (GH-3a)"
                .to_owned(),
            Self::BranchRules { branch, .. } => {
                format!("GitHub lists rules for the name of the work branch `{branch}` (GH-22)")
            }
            Self::Issue(_) => "the issue fails rules of 5.3".to_owned(),
            Self::BaseTree { commit, .. } => format!(
                "the base tree at {} is one that the claim refuses (WS-13)",
                commit.0
            ),
            Self::Policy { commit, fault } => format!("at {}: {fault}", commit.0),
            Self::Host { commit, .. } => format!(
                "this host lacks what the policy at {} names (WS-7, WS-7a, BUD-3)",
                commit.0
            ),
            Self::Rules(_) => "the issue fails rules of WI-4".to_owned(),
        }
    }

    /// What the operator does about it, where this report says it.
    fn way_on(&self) -> Option<&'static str> {
        match self {
            Self::BranchRules { .. } => Some(
                "Exclude `refs/heads/factory/**` from the target of each ruleset, and run `sf \
                 run` again.",
            ),
            Self::Rules(_) => Some(
                "Edit the issue, remove `state:ready` and apply it again, and run `sf run` \
                 again (WI-4).",
            ),
            _ => None,
        }
    }

    fn items(&self) -> Vec<Item> {
        match self {
            Self::Labels(missing) => missing.iter().map(label_item).collect(),
            Self::BranchRules { rules, .. } => rules.iter().map(rule_item).collect(),
            Self::Issue(refusals) => refusals.iter().map(refusal_item).collect(),
            Self::BaseTree { faults, .. } => faults
                .iter()
                .map(|fault| Item::new("base_tree", fault.to_string()))
                .collect(),
            Self::Policy { .. } => Vec::new(),
            Self::Host { missing, .. } => missing
                .iter()
                .map(|missing| Item::new("missing", missing.clone()))
                .collect(),
            Self::Rules(rules) => rules.iter().map(claim_rule_item).collect(),
        }
    }
}

fn label_item(missing: &MissingLabel) -> Item {
    let text = match &missing.spelled {
        Some(spelled) => format!(
            "`{}` is missing: the repository has `{spelled}`, which differs only in letter case",
            missing.name
        ),
        None => format!("`{}` is missing", missing.name),
    };
    let mut item = Item::new("label", text);
    item.data["name"] = json!(missing.name);
    item.data["spelled"] = json!(missing.spelled);
    item
}

fn rule_item(rule: &BranchRule) -> Item {
    let ruleset = rule.ruleset_id.map_or_else(
        || "a ruleset that it does not name".to_owned(),
        |id| format!("ruleset {id}"),
    );
    let from = match (&rule.ruleset_source_type, &rule.ruleset_source) {
        (Some(kind), Some(source)) => format!(" of the {kind} `{source}`"),
        (None, Some(source)) => format!(" of `{source}`"),
        (Some(kind), None) => format!(" at the level {kind}"),
        (None, None) => String::new(),
    };
    let mut item = Item::new(
        "branch_rule",
        format!("a rule of type `{}`, of {ruleset}{from}", rule.kind),
    );
    item.data["type"] = json!(rule.kind);
    item.data["ruleset_id"] = json!(rule.ruleset_id);
    item.data["ruleset_source_type"] = json!(rule.ruleset_source_type);
    item.data["ruleset_source"] = json!(rule.ruleset_source);
    item
}

fn account(account: Option<&Account>) -> String {
    account.map_or_else(
        || "an account that GitHub does not name".to_owned(),
        |account| format!("`{}`", account.login),
    )
}

fn refusal_item(refusal: &Refusal) -> Item {
    let (kind, text) = match refusal {
        Refusal::Closed => ("closed", "the issue is closed (rule 1 of 5.3)".to_owned()),
        Refusal::NotReady => (
            "not_ready",
            "the issue does not carry `state:ready` (rule 1 of 5.3)".to_owned(),
        ),
        Refusal::Held => (
            "held",
            "the issue carries `factory:hold` (rule 2 of 5.3)".to_owned(),
        ),
        Refusal::NoApprovalEvent => (
            "no_approval_event",
            "no `labeled` event of `state:ready` is in force (SEC-1)".to_owned(),
        ),
        Refusal::ApprovedBy { actor } => (
            "approved_by",
            format!(
                "`state:ready` was applied by {}, who is no authorised actor (SEC-1)",
                account(actor.as_ref())
            ),
        ),
        Refusal::BodyEdited { edited, approved } => (
            "body_edited",
            format!(
                "the body was edited at {edited}, not before the approval at {approved} (rule 6 \
                 of 5.3)"
            ),
        ),
        Refusal::TitleEdited { edited, approved } => (
            "title_edited",
            format!(
                "the title was changed at {edited}, not before the approval at {approved} (rule \
                 6 of 5.3)"
            ),
        ),
        Refusal::NotAdmitted {
            account: who,
            place,
        } => {
            let place = match place {
                Place::Author => "the author of the issue".to_owned(),
                Place::BodyEdit(at) => format!("the editor of the body at {at}"),
                Place::Rename(at) => format!("the actor of the rename at {at}"),
            };
            (
                "not_admitted",
                format!(
                    "{}, {place}, is not admitted (rule 7 of 5.3, SEC-2)",
                    account(who.as_ref())
                ),
            )
        }
        Refusal::EditHistoryNotWhole => (
            "edit_history_not_whole",
            "the edit history of the body is not known to be whole (rule 7 of 5.3, GH-21)"
                .to_owned(),
        ),
    };
    Item::new(kind, text)
}

fn reason(reason: Reason) -> String {
    match reason {
        Reason::Indented => "it starts with a space or a tab".to_owned(),
        Reason::NumberedItem => "it is an item of a numbered list".to_owned(),
        Reason::TaskBox => "it holds a task box".to_owned(),
        Reason::Fence => "it is the fence of a code block".to_owned(),
        Reason::IdNotAtItsPlace => {
            "an id stands on it, but not where a criterion has it, or not as `AC-`".to_owned()
        }
        Reason::Id(IdFault::NoNumber) => "the id has no number".to_owned(),
        Reason::Id(IdFault::LeadingZero) => "the number of the id starts with a zero".to_owned(),
        Reason::Id(IdFault::OutOfRange) => "the number of the id is not from 1 to 9999".to_owned(),
        Reason::NoMethod => "no method in parentheses follows the id".to_owned(),
        Reason::UnknownMethod => "the method is none of the four".to_owned(),
        Reason::NoColon => "no colon follows the method".to_owned(),
        Reason::NoStatement => "nothing follows the colon".to_owned(),
        Reason::RepeatedId { first } => format!("its id stood on line {first} already"),
        Reason::NotACriterion => "it is no criterion".to_owned(),
    }
}

fn claim_rule_item(rule: &ClaimRule) -> Item {
    let (kind, text) = match rule {
        ClaimRule::TitleNotFit { title, skip_token } => (
            "title_not_fit",
            match skip_token {
                Some(token) => format!(
                    "the title of the pull request, `{title}`, holds the skip token `{token}` \
                     (9.4)"
                ),
                None => "the title of the pull request is nothing but white space (9.4)".to_owned(),
            },
        ),
        ClaimRule::BodyTooLarge { bytes } => (
            "body_too_large",
            format!(
                "the body is {bytes} bytes after sanitisation, over the cap of {} (SEC-4)",
                factory_core::snapshot::BODY_CAP
            ),
        ),
        ClaimRule::RepeatedNames(repeated) => (
            "repeated_names",
            format!(
                "a name starts more than one section (WI-1a): {}",
                repeated
                    .names
                    .iter()
                    .map(|(name, count)| format!("`{}` {count} times", name.heading()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ),
        ClaimRule::NoOutcome => (
            "no_outcome",
            "the body has no Outcome section (WI-1)".to_owned(),
        ),
        ClaimRule::EmptyOutcome => (
            "empty_outcome",
            "the Outcome section is empty (WI-1)".to_owned(),
        ),
        ClaimRule::NoAcceptanceCriteria => (
            "no_acceptance_criteria",
            "the body has no Acceptance criteria section (WI-4)".to_owned(),
        ),
        ClaimRule::Criteria(failed) => {
            let mut parts = Vec::new();
            if failed.no_criterion {
                parts.push("it holds no criterion".to_owned());
            }
            for line in &failed.lines {
                parts.push(format!("line {}: {}", line.number, reason(line.reason)));
            }
            (
                "criteria",
                format!(
                    "the Acceptance criteria section fails WI-3: {}",
                    parts.join("; ")
                ),
            )
        }
    };
    Item::new(kind, text)
}

/// A run id as a UUID is written.
#[must_use]
pub fn run_id_text(run: RunId) -> String {
    let hex = format!("{:032x}", run.0);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// The clock of the system (ORCH-1).
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Timestamp(u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
    }
}

/// Run ids as UUIDv7 (`GLOSSARY.md`): the time in milliseconds, then random
/// bits, which the hasher of the standard library draws from the system's
/// randomness. Two ids of one millisecond differ by their random bits.
#[derive(Debug, Default)]
pub struct Uuid7<C> {
    clock: C,
}

impl<C> Uuid7<C> {
    /// Ids whose time `clock` gives.
    pub const fn new(clock: C) -> Self {
        Self { clock }
    }
}

/// 64 random bits.
fn random() -> u64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(0);
    hasher.finish()
}

impl<C: Clock> IdGen for Uuid7<C> {
    fn run_id(&mut self) -> RunId {
        // The fields hold disjoint bits, so they are added.
        let millis = u128::from(self.clock.now().0 & ((1 << 48) - 1));
        let rand_a = u128::from(random() & 0xfff);
        // The variant `0b10` above 62 random bits.
        let rand_b = u128::from((random() >> 2) + (1 << 63));
        RunId((millis << 80) + (0x7 << 76) + (rand_a << 64) + rand_b)
    }
}

/// What `sf run` is given besides the configuration and the target, so that
/// a test gives `fake-github`, a fake timer, a host triple and its own clock
/// and ids.
pub struct Inputs<'a> {
    /// The REST API.
    pub api: &'a str,
    pub timer: Arc<dyn Timer>,
    /// The triple of this host (4.4).
    pub triple: Option<HostTriple>,
    pub clock: &'a dyn Clock,
    pub ids: &'a mut dyn IdGen,
}

/// What step 1 of the claim read, which step 2 inserts.
struct Claim {
    snapshot: Snapshot,
    classes: Classes,
    approver: Account,
    approved_at: String,
    head: Sha,
}

/// `sf run` on `target` with `config` (CLI-3): the report of what it did.
pub async fn run(config: &OperatorConfig, target: &Target, inputs: Inputs<'_>) -> Report {
    let Inputs {
        api,
        timer,
        triple,
        clock,
        ids,
    } = inputs;
    // SEC-13: before anything else, the first step of ORCH-8 among it.
    let token = match &config.credentials.subscription_token_file {
        None => None,
        Some(file) => match Token::read(file.as_path()) {
            Ok(token) => Some(token),
            Err(error) => return Report::refused(target, error.to_string()),
        },
    };
    let Some(github) = &config.github else {
        return Report::refused(
            target,
            "the operator configuration names no `[github]`, and `sf run` needs GitHub (16.4)"
                .to_owned(),
        );
    };
    let name = target.repository.to_string();
    if !config
        .repositories
        .iter()
        .any(|repository| repository.name == name)
    {
        return Report::refused(
            target,
            format!("{name} is not in the repository allowlist, `[[repository]]` (16.4)"),
        );
    }
    let data_dir = config.data_dir.as_path();
    if let Err(error) = std::fs::create_dir_all(data_dir) {
        return Report::refused(
            target,
            format!(
                "cannot create the data directory {}: {error}",
                data_dir.display()
            ),
        );
    }
    // ORCH-8, step 1.
    let store = match SqliteStore::open(data_dir) {
        Ok(store) => store,
        Err(error) => return Report::refused(target, error.to_string()),
    };
    let scan = match &token {
        None => Ok(Scan::default()),
        Some(token) => Scan::new([token.value()]),
    };
    let app = scan.map_err(|error| error.to_string()).and_then(|scan| {
        app(
            github.app_id,
            github.private_key_file.as_path(),
            api,
            timer,
            scan,
        )
    });
    let app = match app {
        Ok(app) => app,
        Err(text) => return Report::refused(target, text),
    };
    let mut others = Vec::new();
    let outcome = claim(
        &app,
        &store,
        config,
        target,
        (triple, clock, ids),
        &mut others,
    )
    .await
    .unwrap_or_else(Outcome::Failed);
    Report {
        target: target.to_string(),
        others,
        outcome,
    }
}

/// The App of `[github]`, through a gateway with the retries of GH-14.
fn app(id: u64, key: &Path, api: &str, timer: Arc<dyn Timer>, scan: Scan) -> Result<App, String> {
    let bytes =
        std::fs::read(key).map_err(|error| format!("cannot read {}: {error}", key.display()))?;
    let key = AppKey::from_pem(&bytes)
        .map_err(|error| format!("{} holds no key of an App: {error}", key.display()))?;
    let gateway = Gateway::new(api, timer, Backoff::DEFAULT).map_err(|error| error.to_string())?;
    Ok(App::new(id, key, Arc::new(gateway), scan))
}

/// The run of the issue as the store holds it, or the claim. The other
/// non-terminal runs go into `others` as soon as they are known, so that a
/// later failure is reported with them.
async fn claim(
    app: &App,
    store: &SqliteStore,
    config: &OperatorConfig,
    target: &Target,
    (triple, clock, ids): (Option<HostTriple>, &dyn Clock, &mut dyn IdGen),
    others: &mut Vec<OtherRun>,
) -> Result<Outcome, String> {
    // ORCH-12: from the store alone, so that they are named whatever GitHub
    // answers. The run of the issue is taken out once its key is known.
    let stored = |error: factory_store::StoreError| error.to_string();
    *others = store
        .active_runs()
        .map_err(stored)?
        .into_iter()
        .map(|row| OtherRun {
            run: row.id,
            issue: row.issue,
            stage: row.stage,
        })
        .collect();
    let repository = &target.repository;
    let repo = app
        .repository_id(repository)
        .await
        .map_err(|error| format!("{repository} cannot be read: {error}"))?;
    let issue = IssueKey {
        repo,
        number: target.number,
    };
    others.retain(|other| other.issue != issue);
    // GH-3a: `sf run` reads the labels at its start, whether it claims or
    // goes on with a run.
    let names = app
        .labels(repository)
        .await
        .map_err(|error| format!("the labels of {repository} cannot be read: {error}"))?;
    let missing = labels::missing(&names);
    if !missing.is_empty() {
        return Ok(Outcome::Ended(Ended::Labels(missing)));
    }
    if let Some(row) = store.active_run(issue).map_err(stored)? {
        return Ok(Outcome::Exists {
            run: row.id,
            stage: row.stage,
        });
    }
    let read = match read(app, config, target, triple).await? {
        Ok(read) => read,
        Err(ended) => return Ok(Outcome::Ended(ended)),
    };
    // Step 2: the engine makes the run, and the row holds it.
    let run = ids.run_id();
    let at = clock.now();
    let engine = EngineConfig {
        caps: engine::RoundCaps::default(),
        merge_strategy: engine::MergeStrategy::Human,
        mode: Mode::Foreground,
    };
    let (state, _writes) = engine::step(
        State::new(engine),
        Event::Claim {
            run,
            issue,
            base_sha: read.head.clone(),
            at,
        },
    );
    let claimed = state
        .runs
        .get(&run)
        .ok_or_else(|| "the engine made no run of the claim".to_owned())?;
    let row = RunRow {
        id: claimed.id,
        issue: claimed.issue,
        claimed_at: claimed.claimed_at,
        stage: claimed.stage,
        status: claimed.status,
        attempt: claimed.attempt,
        rounds: claimed.rounds,
        deadline: None,
        branch: None,
        pull_request: None,
        status_comment: None,
        snapshot: StoredSnapshot {
            bytes: encode(&read).to_string().into_bytes(),
            snapshot_sha256: read.snapshot.snapshot_sha256.clone(),
            title_body_sha256: read.snapshot.title_body_sha256.clone(),
        },
        base_sha: claimed.base_sha.clone(),
        policy_sha: claimed.base_sha.clone(),
        ref_attempted: false,
        candidate: None,
        captured_tree: None,
        pushed_head: None,
        feedback: None,
        hit: None,
        spend: Usage::default(),
    };
    let event = NewEvent {
        run,
        at,
        kind: "claim".to_owned(),
        detail: json!({
            "approver": read.approver.login,
            "approved_at": read.approved_at,
            "base_sha": read.head.0,
            "policy_sha": read.head.0,
            "classes": classes_json(&read.classes),
            "snapshot_sha256": read.snapshot.snapshot_sha256,
            "title_body_sha256": read.snapshot.title_body_sha256,
        })
        .to_string(),
    };
    let stage = row.stage;
    store
        .commit(Transition::event(event).with_run(RunWrite::Insert(row)))
        .map_err(stored)?;
    Ok(Outcome::Claimed { run, stage })
}

/// Step 1 of 8.2, in its order, after the read of the labels of GH-3a:
/// what the claim read, or why it ended.
async fn read(
    app: &App,
    config: &OperatorConfig,
    target: &Target,
    triple: Option<HostTriple>,
) -> Result<Result<Claim, Ended>, String> {
    let repository = &target.repository;
    let number = target.number;
    let failed = |what: &str| {
        let what = what.to_owned();
        move |error: factory_github::gateway::Error| format!("{what} cannot be read: {error}")
    };

    let branch = work_branch(number);
    let rules = app
        .branch_rules(repository, &branch)
        .await
        .map_err(failed("the rules on the name of the work branch"))?;
    if !rules.is_empty() {
        return Ok(Err(Ended::BranchRules { branch, rules }));
    }

    let mut issue = app
        .read_issue(repository, number)
        .await
        .map_err(failed(&format!("issue #{number}")))?;
    let mut authority = Authority::default();
    app.read_authority(repository, accounts(&issue.issue), &mut authority)
        .await
        .map_err(failed("the permissions of the accounts of the issue"))?;
    let bot = app
        .bot_id(repository)
        .await
        .map_err(failed("the bot account of the App"))?;
    let (approver, approved_at) = match approval(&issue.issue, &authority, bot) {
        Ok(approval) => (approval.approver.clone(), approval.at.to_string()),
        Err(refusals) => return Ok(Err(Ended::Issue(refusals))),
    };

    app.read_comments(&mut issue, &mut authority)
        .await
        .map_err(failed(&format!("the comments of issue #{number}")))?;
    let classes = classes(&issue.issue, &authority);

    let head = app
        .default_head(repository)
        .await
        .map_err(failed("the head of the default branch"))?;
    let tree = app
        .base_tree(repository, &head)
        .await
        .map_err(failed(&format!("the base tree at {}", head.0)))?;
    let faults = base_tree::faults(&tree);
    if !faults.is_empty() {
        return Ok(Err(Ended::BaseTree {
            commit: head,
            faults,
        }));
    }

    let at = app
        .policy_at(repository, &head)
        .await
        .map_err(failed(&format!("the policy at {}", head.0)))?;
    let governing = match at.read {
        Ok(governing) => governing,
        Err(fault) => {
            return Ok(Err(Ended::Policy {
                commit: head,
                fault,
            }));
        }
    };
    let missing = held_to_the_host(config, &governing, triple);
    if !missing.is_empty() {
        return Ok(Err(Ended::Host {
            commit: head,
            missing,
        }));
    }

    // The snapshot is sanitised (SEC-4), and the rules of WI-4 read what the
    // sanitisation left.
    let admitted = issue.comments.admitted(&authority);
    let captured = snapshot(&issue.comments.texts(&issue.issue, &admitted));
    let (title, body) = match &captured {
        Ok(snapshot) => (&snapshot.title.text, &snapshot.body.text),
        Err(large) => (&large.title.text, &large.body.text),
    };
    if let Err(rules) = claim_rules(title, body) {
        return Ok(Err(Ended::Rules(rules)));
    }
    let Ok(snapshot) = captured else {
        return Err("the body is over its cap, and WI-4 found no rule that it fails".to_owned());
    };
    Ok(Ok(Claim {
        snapshot,
        classes,
        approver,
        approved_at,
        head,
    }))
}

/// Everything that the host lacks of what `governing` names: the toolchain
/// and the check tools (WS-7, WS-7a), then the row of the price table for
/// the model of each stage that this build runs a session of (BUD-3).
fn held_to_the_host(
    config: &OperatorConfig,
    governing: &factory_github::commit::Governing,
    triple: Option<HostTriple>,
) -> Vec<String> {
    let policy = &governing.policy;
    let mut missing: Vec<String> = match (triple, &governing.toolchain_file) {
        (None, _) => {
            vec!["this build has no host triple of 4.4, so no toolchain is found".to_owned()]
        }
        (Some(_), Err(error)) => vec![host::Missing::ToolchainFile(error.clone()).to_string()],
        (Some(triple), Ok(file)) => host::resolve(
            policy.ecosystem.ecosystem(),
            triple,
            Directories::of(config, policy.ecosystem),
            file.as_deref(),
            &policy.tools,
        )
        .err()
        .unwrap_or_default()
        .iter()
        .map(ToString::to_string)
        .collect(),
    };
    for stage in SessionStage::BUILT {
        if let Some(model) = policy.models.get(*stage)
            && !config.prices.contains_key(&model.id)
        {
            missing.push(format!(
                "the price table has no row for `{}`, the model of `{stage}` (BUD-3)",
                model.id
            ));
        }
    }
    missing
}

fn removed(removed: Removed) -> Value {
    json!({
        "html_comments": removed.html_comments,
        "characters": removed.characters,
    })
}

fn sanitised(text: &Sanitised) -> Value {
    json!({
        "text": text.text,
        "removed": removed(text.removed),
        "unclosed": text.unclosed,
    })
}

fn classes_json(classes: &Classes) -> Value {
    let tier = match classes.tier {
        Tier::Zero => 0,
        Tier::One => 1,
        Tier::Two => 2,
    };
    let risk = match classes.risk {
        Risk::Low => "low",
        Risk::Medium => "medium",
        Risk::High => "high",
    };
    json!({
        "tier": tier,
        "risk": risk,
        "ci": classes.ci,
        "spec_delta": classes.spec_delta,
        "plan_gate": classes.plan_gate,
        "labels": classes.labels,
    })
}

/// The bytes of the snapshot on the run row (ORCH-6): the snapshot, with
/// the tier, the risk and the type that the claim recorded (8.2), which
/// ORCH-9 compares with the labels that the issue carries later.
fn encode(claim: &Claim) -> Value {
    let snapshot = &claim.snapshot;
    let comments: Vec<Value> = snapshot
        .comments
        .iter()
        .map(|comment| {
            let content = match &comment.content {
                Content::Text { text, unclosed } => {
                    json!({ "text": text, "unclosed": unclosed })
                }
                Content::OverCap { bytes } => json!({ "over_cap": bytes }),
            };
            json!({
                "author": comment.author,
                "created_at": comment.created_at,
                "removed": removed(comment.removed),
                "content": content,
            })
        })
        .collect();
    json!({
        "title": sanitised(&snapshot.title),
        "body": sanitised(&snapshot.body),
        "comments": comments,
        "left_out": snapshot.left_out,
        "classes": classes_json(&claim.classes),
    })
}

/// `sf run <target>`: runs the command, writes the report to stdout, as
/// JSON where `json` holds, and exits as CLI-3 says.
pub fn main(target: &str, json: bool) -> ExitCode {
    let fail = |error: String| {
        if json {
            println!(
                "{}",
                json!({ "ok": false, "outcome": "refused", "error": error })
            );
        } else {
            eprintln!("sf run: {error}");
        }
        ExitCode::FAILURE
    };
    let Some(target) = Target::parse(target) else {
        return fail(format!("`{target}` is no issue of the form `owner/repo#n`"));
    };
    let config = match sandbox_exec::operator_config() {
        Ok(config) => config,
        Err(error) => return fail(error.to_string()),
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return fail(format!("cannot start the runtime: {error}")),
    };
    let mut ids = Uuid7::new(SystemClock);
    let report = runtime.block_on(run(
        &config,
        &target,
        Inputs {
            api: factory_github::gateway::API,
            timer: Arc::new(SystemTimer::default()),
            triple: HostTriple::THIS,
            clock: &SystemClock,
            ids: &mut ids,
        },
    ));
    if json {
        println!("{}", report.json());
    } else {
        print!("{}", report.text());
    }
    report.exit_code()
}
