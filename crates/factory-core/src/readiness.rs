//! What the claim decides from its read of an issue (SPEC 5.3, GH-21, step 1
//! of 8.2): SEC-1 on `state:ready`, rules 1, 2, 6 and 7 of 5.3, the tier, the
//! risk and the type under SEC-1, and the comments that SEC-3 admits. Each
//! is a pure function of what was read and of the permissions of the
//! accounts that [`accounts`] names.
//!
//! An [`Issue`] holds its events to their end, and its edit history as the
//! one page that GitHub returns (GH-21).

use std::collections::BTreeMap;
use std::fmt;

use serde::Deserialize;

use crate::labels::{CI, HOLD, READY, SPEC_DELTA};
use crate::snapshot::{Comment, Texts};

/// The entries at which GitHub ends an edit history (GH-21, P-8). A list of
/// so many is not known to be whole.
pub const EDIT_HISTORY_END: usize = 100;

/// A time as GitHub gives it, `2026-11-20T20:10:25Z`: to the whole second,
/// in UTC. All have one form, so their text orders as their time does.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "String")]
pub struct Timestamp(String);

impl Timestamp {
    /// The time that `text` is, where it has the form of one.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        const FORM: &[u8] = b"0000-00-00T00:00:00Z";
        let fits = text.len() == FORM.len()
            && text.bytes().zip(FORM).all(|(byte, form)| match form {
                b'0' => byte.is_ascii_digit(),
                _ => byte == *form,
            });
        fits.then(|| Self(text.to_owned()))
    }

    /// The text that GitHub gave.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The priority labels of 5.2, the highest first.
const PRIORITIES: [&str; 4] = ["priority:p0", "priority:p1", "priority:p2", "priority:p3"];

/// Where an issue stands in the dispatch order of 5.3: priority, then
/// creation date, the oldest first. Of the labels of 5.2 `priority:p0` is
/// the highest; an issue that carries several has the highest of them, and
/// one that carries none comes after `priority:p3`. A key that orders before
/// another is dispatched first; two issues of one priority opened in the
/// same second have equal keys, and the caller keeps them in its own order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DispatchKey {
    /// The index of the priority in [`PRIORITIES`], or their number for an
    /// issue without one.
    priority: usize,
    created: Timestamp,
}

impl DispatchKey {
    /// The key of an issue that carries `labels` and was opened at
    /// `created`.
    #[must_use]
    pub fn of(labels: &[String], created: Timestamp) -> Self {
        let priority = PRIORITIES
            .iter()
            .position(|priority| labels.iter().any(|label| label == priority))
            .unwrap_or(PRIORITIES.len());
        Self { priority, created }
    }
}

impl TryFrom<String> for Timestamp {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text).ok_or_else(|| format!("{text:?} is no time of GitHub's"))
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// The type of an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountKind {
    /// `User`, the one type that an authorised actor has.
    User,
    /// `Bot`, the account of an App.
    Bot,
    /// Any other.
    Other,
}

/// An account as GraphQL names it, a bot without the `[bot]` that REST
/// appends to its login (P-8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub kind: AccountKind,
    pub login: String,
    /// Its `databaseId`, which is its `id` in REST. The login is no
    /// identity.
    pub id: Option<u64>,
}

impl Account {
    /// The id by which its permission is asked for and recorded, where it
    /// is a User. No other account is asked for: GraphQL's login of a bot
    /// can be the login of a User, whose permission GitHub would answer
    /// with.
    #[must_use]
    pub fn user_id(&self) -> Option<u64> {
        self.id.filter(|_| self.kind == AccountKind::User)
    }
}

/// Which Users are authorised actors, by their ids, as the permission
/// endpoint answered (SEC-1). One that was not asked for is none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Authority(BTreeMap<u64, bool>);

impl Authority {
    /// Records whether the User `id` is an authorised actor.
    pub fn record(&mut self, id: u64, authorised: bool) {
        self.0.insert(id, authorised);
    }

    /// Whether the User `id` was recorded.
    #[must_use]
    pub fn holds(&self, id: u64) -> bool {
        self.0.contains_key(&id)
    }

    /// Whether `account` is an authorised actor. One that GitHub does not
    /// name is none.
    #[must_use]
    pub fn authorises(&self, account: Option<&Account>) -> bool {
        account
            .and_then(Account::user_id)
            .and_then(|id| self.0.get(&id))
            .is_some_and(|authorised| *authorised)
    }
}

/// An entry of an issue's edit history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub at: Timestamp,
    pub editor: Option<Account>,
}

/// An event of an issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub at: Timestamp,
    pub actor: Option<Account>,
    pub change: Change,
}

impl Event {
    /// Whether it added a label.
    fn adds(&self) -> bool {
        matches!(self.change, Change::Labeled(_))
    }
}

/// What an event changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The title.
    Renamed,
    /// It added the label.
    Labeled(String),
    /// It removed the label.
    Unlabeled(String),
    /// It closed the issue. `closer` is whether a pull request or a commit
    /// closed it, which GitHub names as the event's `closer` (P-15).
    Closed { closer: bool },
    /// It reopened the issue.
    Reopened,
}

/// An issue as the claim reads it, without its comments (GH-21).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub open: bool,
    /// When it was opened, where the read took it: the time of the
    /// `labeled` events of the labels that its author applied when it
    /// created it (PLAN-6).
    pub created_at: Option<Timestamp>,
    pub title: String,
    pub body: String,
    /// The time of the last edit of the body.
    pub last_edited_at: Option<Timestamp>,
    pub author: Option<Account>,
    /// The names of its labels.
    pub labels: Vec<String>,
    /// The edit history of the body, the newest entry first.
    pub edits: Vec<Edit>,
    /// Whether the edit history reports a further page.
    pub more_edits: bool,
    /// Every rename, `labeled`, `unlabeled`, `closed` and `reopened` event,
    /// the oldest first.
    pub events: Vec<Event>,
}

impl Issue {
    /// Whether the issue carries `label` now.
    #[must_use]
    pub fn carries(&self, label: &str) -> bool {
        self.labels.iter().any(|name| name == label)
    }

    /// The `labeled` and `unlabeled` events of `label`, the newest first.
    fn label_events(&self, label: &str) -> impl Iterator<Item = &Event> {
        self.events.iter().rev().filter(move |event| {
            matches!(&event.change,
                Change::Labeled(name) | Change::Unlabeled(name) if name == label)
        })
    }

    /// The most recent `labeled` event of `label`, where no `unlabeled`
    /// event of it is later (SEC-1).
    pub(crate) fn labeled(&self, label: &str) -> Option<&Event> {
        self.label_events(label).next().filter(|event| event.adds())
    }

    fn renames(&self) -> impl DoubleEndedIterator<Item = &Event> {
        self.events
            .iter()
            .filter(|event| event.change == Change::Renamed)
    }
}

/// The Users whose permission SEC-1 and rule 7 of 5.3 ask for, each once:
/// the author, the editors, the actors of the renames, of the event that
/// applied `state:ready`, and of each event of a tier, risk or type label.
#[must_use]
pub fn accounts(issue: &Issue) -> Vec<&Account> {
    let classes = issue.events.iter().filter(|event| match &event.change {
        Change::Labeled(name) | Change::Unlabeled(name) => is_class(name),
        Change::Renamed | Change::Closed { .. } | Change::Reopened => false,
    });
    let asked = std::iter::once(issue.author.as_ref())
        .chain(issue.edits.iter().map(|edit| edit.editor.as_ref()))
        .chain(
            issue
                .renames()
                .chain(issue.labeled(READY))
                .chain(classes)
                .map(|event| event.actor.as_ref()),
        );
    distinct_users(asked.flatten())
}

/// The Users among `accounts`, each once, in the order first named.
pub(crate) fn distinct_users<'a>(accounts: impl Iterator<Item = &'a Account>) -> Vec<&'a Account> {
    let mut users: Vec<&Account> = Vec::new();
    for account in accounts {
        let id = account.user_id();
        if id.is_some() && !users.iter().any(|known| known.user_id() == id) {
            users.push(account);
        }
    }
    users
}

/// Where an account stands that rule 7 of 5.3 does not admit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// The author of the issue.
    Author,
    /// The editor of the body edit of this time.
    BodyEdit(Timestamp),
    /// The actor of the rename of this time.
    Rename(Timestamp),
}

/// Why an issue is not claimed. An account that GitHub does not name is
/// none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// It is closed (rule 1).
    Closed,
    /// It does not carry `state:ready` (rule 1).
    NotReady,
    /// It carries `factory:hold`, whoever applied it (rule 2).
    Held,
    /// No `labeled` event of `state:ready` is in force (SEC-1).
    NoApprovalEvent,
    /// No authorised actor applied `state:ready` (SEC-1).
    ApprovedBy { actor: Option<Account> },
    /// The body was edited in the second of the approval or later (rule 6).
    BodyEdited {
        edited: Timestamp,
        approved: Timestamp,
    },
    /// The title was, as rule 6 has it for the body.
    TitleEdited {
        edited: Timestamp,
        approved: Timestamp,
    },
    /// SEC-2 does not admit the account (rule 7).
    NotAdmitted {
        account: Option<Account>,
        place: Place,
    },
    /// The edit history is not known to be whole (rule 7, GH-21).
    EditHistoryNotWhole,
}

/// The approval of an issue that the claim may go on with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Approval<'a> {
    /// Who applied `state:ready`.
    pub approver: &'a Account,
    /// When they did.
    pub at: &'a Timestamp,
}

/// The approval of `issue` under SEC-1 and rules 1, 2, 6 and 7 of 5.3.
/// `bot` is the id of the bot account of the App that the build
/// authenticates as, which SEC-2 admits on an issue that it filed.
///
/// # Errors
///
/// Everything that refuses the issue, in the order of the rules, and not
/// the first alone.
pub fn approval<'a>(
    issue: &'a Issue,
    authority: &Authority,
    bot: u64,
) -> Result<Approval<'a>, Vec<Refusal>> {
    let mut refusals = Vec::new();
    if !issue.open {
        refusals.push(Refusal::Closed);
    }
    let mut approved = None;
    if issue.carries(READY) {
        match issue.labeled(READY) {
            None => refusals.push(Refusal::NoApprovalEvent),
            Some(event) => {
                refusals.extend(edited_since(issue, &event.at));
                match &event.actor {
                    Some(approver) if authority.authorises(Some(approver)) => {
                        approved = Some(Approval {
                            approver,
                            at: &event.at,
                        });
                    }
                    actor => refusals.push(Refusal::ApprovedBy {
                        actor: actor.clone(),
                    }),
                }
            }
        }
    } else {
        refusals.push(Refusal::NotReady);
    }
    if issue.carries(HOLD) {
        refusals.push(Refusal::Held);
    }
    refusals.extend(not_admitted(issue, authority, bot));
    match approved {
        Some(approval) if refusals.is_empty() => Ok(approval),
        _ => Err(refusals),
    }
}

/// The approval of a run that `sf rebuild` finds (8.4, step 4): the latest
/// `labeled` event of `state:ready`, whatever `unlabeled` event follows it,
/// since the claim removes the label (8.2, step 4), where SEC-1 authorises
/// its actor. `None` where the issue has no such event, or its actor is no
/// authorised one.
#[must_use]
pub fn rebuilt_approval<'a>(issue: &'a Issue, authority: &Authority) -> Option<Approval<'a>> {
    let event = issue.label_events(READY).find(|event| event.adds())?;
    let approver = event.actor.as_ref()?;
    authority.authorises(Some(approver)).then_some(Approval {
        approver,
        at: &event.at,
    })
}

/// Rule 6 of 5.3, for an approval at `approved`. An edit in its second
/// counts as made since it.
fn edited_since(issue: &Issue, approved: &Timestamp) -> Vec<Refusal> {
    let since = |edited: &&Timestamp| *edited >= approved;
    let body = issue.last_edited_at.as_ref().filter(since);
    let title = issue.renames().next_back().map(|event| &event.at);
    body.map(|edited| Refusal::BodyEdited {
        edited: edited.clone(),
        approved: approved.clone(),
    })
    .into_iter()
    .chain(title.filter(since).map(|edited| Refusal::TitleEdited {
        edited: edited.clone(),
        approved: approved.clone(),
    }))
    .collect()
}

/// Rule 7 of 5.3 (SEC-2).
fn not_admitted(issue: &Issue, authority: &Authority, bot: u64) -> Vec<Refusal> {
    let is_app = |account: &Account| account.kind == AccountKind::Bot && account.id == Some(bot);
    let filed_by_app = issue.author.as_ref().is_some_and(is_app);
    let stands = std::iter::once((issue.author.as_ref(), Place::Author))
        .chain(
            issue
                .edits
                .iter()
                .map(|edit| (edit.editor.as_ref(), Place::BodyEdit(edit.at.clone()))),
        )
        .chain(
            issue
                .renames()
                .map(|event| (event.actor.as_ref(), Place::Rename(event.at.clone()))),
        );
    let mut refusals: Vec<Refusal> = stands
        .filter(|(account, _)| {
            let app = filed_by_app && account.is_some_and(is_app);
            !app && !authority.authorises(*account)
        })
        .map(|(account, place)| Refusal::NotAdmitted {
            account: account.cloned(),
            place,
        })
        .collect();
    if issue.more_edits || issue.edits.len() >= EDIT_HISTORY_END {
        refusals.push(Refusal::EditHistoryNotWhole);
    }
    refusals
}

/// The tier of a work item (6.1), in the order of restriction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Zero,
    One,
    Two,
}

/// The risk of a work item (5.2), in the order of restriction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    Low,
    Medium,
    High,
}

pub(crate) const TIERS: [(&str, Tier); 3] = [
    ("tier:0", Tier::Zero),
    ("tier:1", Tier::One),
    ("tier:2", Tier::Two),
];

pub(crate) const RISKS: [(&str, Risk); 3] = [
    ("risk:low", Risk::Low),
    ("risk:medium", Risk::Medium),
    ("risk:high", Risk::High),
];

/// Whether `label` is a tier, risk or type label of 5.2, a set of which
/// ORCH-9 compares with the one that the claim recorded.
#[must_use]
pub fn is_class(label: &str) -> bool {
    TIERS.iter().any(|(name, _)| *name == label)
        || RISKS.iter().any(|(name, _)| *name == label)
        || label == CI
        || label == SPEC_DELTA
}

/// What the claim records of the tier, the risk and the type (8.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classes {
    pub tier: Tier,
    pub risk: Risk,
    /// Whether the issue is `type:ci`.
    pub ci: bool,
    /// Whether it is `type:spec-delta`.
    pub spec_delta: bool,
    /// Whether the plan gate is required whatever the tier and the risk,
    /// because a tier label failed the check of SEC-1.
    pub plan_gate: bool,
    /// The tier, risk and type labels that the issue carried, which ORCH-9
    /// compares with those that it carries later.
    pub labels: Vec<String>,
}

/// The event of the last change of `label` by an authorised actor, where
/// it added the label: the label is then in force by it. A change by anyone
/// else is ignored, also where they removed the label and added it again
/// (SEC-1).
pub(crate) fn kept_by<'a>(
    issue: &'a Issue,
    label: &str,
    authority: &Authority,
    app: Option<u64>,
) -> Option<&'a Event> {
    issue
        .label_events(label)
        .find(|event| honoured(issue, event, authority, app))
        .filter(|event| event.adds())
}

/// Whether SEC-1 takes the change `event` of a label of `issue` for one by
/// an authorised actor: its actor is one, or it is a label that PLAN-6
/// covers.
pub(crate) fn honoured(
    issue: &Issue,
    event: &Event,
    authority: &Authority,
    app: Option<u64>,
) -> bool {
    authority.authorises(event.actor.as_ref()) || applied_at_creation(issue, event, authority, app)
}

/// PLAN-6: whether `event` added a label that the App whose bot account
/// `app` names applied when it created `issue`, which it authored, and that
/// has not changed since, on an issue to which an authorised actor applied
/// `state:ready`. The operator's approval covers such a label. Its `labeled`
/// event is at the time of the issue's creation; any later change of the
/// label, by anyone, ends the exception, and SEC-1 then reads the label as
/// it reads any other. `state:ready` is never one: the factory never
/// applies it (6.5).
fn applied_at_creation(
    issue: &Issue,
    event: &Event,
    authority: &Authority,
    app: Option<u64>,
) -> bool {
    let Change::Labeled(label) = &event.change else {
        return false;
    };
    let approved = issue
        .label_events(READY)
        .any(|ready| ready.adds() && authority.authorises(ready.actor.as_ref()));
    label != READY
        && approved
        && is_app(issue.author.as_ref(), app)
        && is_app(event.actor.as_ref(), app)
        && issue.created_at.as_ref() == Some(&event.at)
        && issue.label_events(label).count() == 1
}

/// Whether `label` is in force by its last change by an authorised actor.
fn in_force(issue: &Issue, label: &str, authority: &Authority, app: Option<u64>) -> bool {
    kept_by(issue, label, authority, app).is_some()
}

/// Whether `issue` carries `label` and the label fails the check of SEC-1.
/// Where `app` names the bot account of the App, a `labeled` event of it
/// passes where the label is in force: the App applies a label again only
/// where an authorised actor's change keeps it in force (SEC-1).
fn fails(issue: &Issue, label: &str, authority: &Authority, app: Option<u64>) -> bool {
    let valid = issue.labeled(label).is_some_and(|event| {
        honoured(issue, event, authority, app)
            || (is_app(event.actor.as_ref(), app) && in_force(issue, label, authority, app))
    });
    issue.carries(label) && !valid
}

/// Whether `account` is the bot account whose id `app` names.
fn is_app(account: Option<&Account>, app: Option<u64>) -> bool {
    account.is_some_and(|account| {
        account.kind == AccountKind::Bot && account.id.is_some() && account.id == app
    })
}

/// The tier, the risk and the type of `issue` under SEC-1. Of several labels
/// of one class in force the most restrictive counts. A label that fails the
/// check is read as the most restrictive value of its class: `risk:high`,
/// the plan gate and at least tier 1, and neither type. `app` is the id of
/// the bot account of the App that the build authenticates as: a label that
/// it applied again passes the check as long as it is in force, and so does
/// one that it applied when it created the issue, as PLAN-6 says.
#[must_use]
pub fn classes(issue: &Issue, authority: &Authority, app: u64) -> Classes {
    classes_of(issue, authority, Some(app))
}

/// [`classes`], with the App's bot account where `app` names one.
pub(crate) fn classes_of(issue: &Issue, authority: &Authority, app: Option<u64>) -> Classes {
    let in_force = |label: &str| in_force(issue, label, authority, app);
    let fails = |label: &str| fails(issue, label, authority, app);

    let plan_gate = TIERS.iter().any(|(label, _)| fails(label));
    let tier = TIERS
        .into_iter()
        .filter(|(label, _)| in_force(label))
        .map(|(_, tier)| tier)
        .chain(plan_gate.then_some(Tier::One))
        .max()
        .unwrap_or(Tier::One);
    let risk_fails = RISKS.iter().any(|(label, _)| fails(label));
    let risk = RISKS
        .into_iter()
        .filter(|(label, _)| in_force(label))
        .map(|(_, risk)| risk)
        .chain(risk_fails.then_some(Risk::High))
        .max()
        .unwrap_or(Risk::Medium);
    Classes {
        tier,
        risk,
        ci: in_force(CI) && !fails(CI),
        spec_delta: in_force(SPEC_DELTA) && !fails(SPEC_DELTA),
        plan_gate,
        labels: issue
            .labels
            .iter()
            .filter(|label| is_class(label))
            .cloned()
            .collect(),
    }
}

/// A comment on an issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueComment {
    pub author: Option<Account>,
    pub created_at: Timestamp,
    pub body: String,
    /// Whether it is minimised, by whomever.
    pub minimised: bool,
}

/// The comments that the claim read (GH-21).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comments {
    /// Those on the pages that were read, the oldest first.
    pub read: Vec<IssueComment>,
    /// The `totalCount` of the first read.
    pub total_count: usize,
    /// Whether the pages reach the oldest comment of the issue.
    pub oldest_read: bool,
}

impl Comments {
    /// The comments as a snapshot takes them, each with whether SEC-3 admits
    /// it: an authorised actor wrote it, and it is not minimised.
    #[must_use]
    pub fn admitted(&self, authority: &Authority) -> Vec<Comment<'_>> {
        self.read
            .iter()
            .map(|comment| Comment {
                author: comment
                    .author
                    .as_ref()
                    .map_or("", |author| author.login.as_str()),
                created_at: comment.created_at.as_str(),
                body: &comment.body,
                admitted: !comment.minimised && authority.authorises(comment.author.as_ref()),
            })
            .collect()
    }

    /// The texts of the snapshot of `issue` (SEC-4), with what
    /// [`Comments::admitted`] gave.
    #[must_use]
    pub fn texts<'a>(&self, issue: &'a Issue, admitted: &'a [Comment<'a>]) -> Texts<'a> {
        Texts {
            title: &issue.title,
            body: &issue.body,
            comments: admitted,
            total_count: self.total_count,
            oldest_read: self.oldest_read,
        }
    }
}
