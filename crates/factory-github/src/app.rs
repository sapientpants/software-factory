//! The GitHub App as the factory authenticates as it (5.7, GH-12).
//!
//! A call of the App's own is made with a JSON Web Token that its key signs
//! ([`crate::key`]). A call on a repository is made with an installation
//! token: minted in the control plane, restricted to that one repository,
//! cached until [`TOKEN_MARGIN`] before it expires, and held as an opaque
//! string of whatever length GitHub gave it (GH-12). Every call goes through
//! the [`Gateway`].
//!
//! The calls are those that probe P-5 and `docs/research/17-scratch-app.md`
//! made as the scratch App: `GET /app`, `GET /repos/{o}/{r}/installation` and
//! `POST /app/installations/{id}/access_tokens` with `repositories`.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use factory_core::literal_scan::Scan;
use http::StatusCode;
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::gateway::{Auth, Class, Content, Error, Gateway, Priority, Request, Scope};
use crate::key::AppKey;
use crate::permissions::Permissions;

/// How long before it expires a cached token is minted again *(tunable)*.
pub const TOKEN_MARGIN: Duration = Duration::from_secs(300);

/// The class of the mint of an installation token: it belongs to no run, as
/// every run of the repository uses the token, and it goes first, as every
/// write waits for it (GH-15). It creates no content (GH-16).
pub const MINT: Class = Scope::none(Priority::ClaimMerge).class(Content::None);

/// A repository, `owner/repo`, as `[[repository]] name` writes it (16.4).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Repository {
    owner: String,
    name: String,
}

impl Repository {
    /// The repository that `text` names as `owner/repo`, each part of
    /// ASCII letters, digits, `-`, `_` and `.`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (owner, name) = text.split_once('/')?;
        let part = |part: &str| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        };
        (part(owner) && part(name)).then(|| Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    /// The owner.
    #[must_use]
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// The name, without the owner.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The path of the repository.
    pub(crate) fn path(&self) -> String {
        format!("/repos/{}/{}", self.owner, self.name)
    }

    /// The path of the App's installation on the repository.
    fn installation_path(&self) -> String {
        format!("{}/installation", self.path())
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.owner, self.name)
    }
}

/// What `GET /app` says of the App.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AppInfo {
    /// The App id.
    pub id: u64,
    /// The slug.
    pub slug: String,
    /// The permissions that the App asks for.
    pub permissions: Permissions,
}

/// An installation of the App on a repository.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Installation {
    /// The installation id.
    pub id: u64,
    /// The permissions that the installation grants.
    pub permissions: Permissions,
}

/// An installation token (GH-12).
#[derive(Clone)]
pub struct InstallationToken {
    value: String,
    /// The id of the installation that it is a token of.
    pub installation: u64,
    /// When it expires.
    pub expires_at: SystemTime,
    /// The permissions that it holds.
    pub permissions: Permissions,
}

impl fmt::Debug for InstallationToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InstallationToken")
            .field("value", &"<secret>")
            .field("installation", &self.installation)
            .field("expires_at", &self.expires_at)
            .field("permissions", &self.permissions)
            .finish()
    }
}

impl InstallationToken {
    /// The credential of a request made with the token.
    #[must_use]
    pub fn auth(&self) -> Auth {
        Auth::Installation {
            token: self.value.clone(),
            installation: self.installation,
        }
    }

    /// The token itself, for the credential helper of `git push` alone,
    /// which takes it over an inherited pipe (13.5).
    #[must_use]
    pub fn secret(&self) -> &str {
        &self.value
    }
}

/// The body of `POST /app/installations/{id}/access_tokens`.
#[derive(Deserialize)]
struct Minted {
    token: String,
    expires_at: String,
    #[serde(default)]
    permissions: Permissions,
}

/// The GitHub App that this build authenticates as.
pub struct App {
    id: u64,
    key: AppKey,
    gateway: Arc<Gateway>,
    /// The search of the literal-token scan that every text written takes
    /// (SEC-13, [`crate::text`]).
    scan: Scan,
    tokens: Mutex<HashMap<Repository, InstallationToken>>,
    /// The installation of each repository that the App has read, which
    /// does not change while the App is installed.
    installations: std::sync::Mutex<HashMap<Repository, u64>>,
    /// The App's slug, once read, which does not change.
    slug: std::sync::Mutex<Option<String>>,
}

impl fmt::Debug for App {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("App")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl App {
    /// The App `id`, with its key, through `gateway`. Every text that it
    /// writes is searched with `scan` first (SEC-13): the scan of the values
    /// that the command read when it started, or [`Scan::default`] for one
    /// that reads no token file.
    #[must_use]
    pub fn new(id: u64, key: AppKey, gateway: Arc<Gateway>, scan: Scan) -> Self {
        Self {
            id,
            key,
            gateway,
            scan,
            tokens: Mutex::new(HashMap::new()),
            installations: std::sync::Mutex::new(HashMap::new()),
            slug: std::sync::Mutex::new(None),
        }
    }

    /// The App id.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The calls of the App that ended in a Transient failure or a rate
    /// limit after the gateway's last attempt (GH-14, 8.6).
    #[must_use]
    pub fn exhausted(&self) -> crate::gateway::Exhausted {
        self.gateway.exhausted()
    }

    /// The gateway that every call goes through.
    pub(crate) fn gateway(&self) -> &Gateway {
        &self.gateway
    }

    /// The search that every text written takes (SEC-13).
    pub(crate) fn scan(&self) -> &Scan {
        &self.scan
    }

    /// A JSON Web Token of the App, made now.
    fn jwt(&self) -> Result<Auth, Error> {
        self.key
            .jwt(self.id, self.gateway.timer().wall())
            .map(Auth::Bearer)
            .map_err(|error| Error::Invalid(format!("the App's key signs no token: {error}")))
    }

    /// The App, as `GET /app` says.
    ///
    /// # Errors
    ///
    /// As [`Gateway::send`], and [`Error::Status`] for a status that is no
    /// success.
    pub async fn info(&self) -> Result<AppInfo, Error> {
        self.gateway
            .send(&Request::get("/app", self.jwt()?))
            .await?
            .json()
    }

    /// The App's slug, as `GET /app` says, read once.
    ///
    /// # Errors
    ///
    /// As [`App::info`].
    pub async fn slug(&self) -> Result<String, Error> {
        let known = self
            .slug
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(slug) = known {
            return Ok(slug);
        }
        let slug = self.info().await?.slug;
        *self
            .slug
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(slug.clone());
        Ok(slug)
    }

    /// The installation of the App on `repository`, or `None` where GitHub
    /// answers 404: the App is not installed on it.
    ///
    /// # Errors
    ///
    /// As [`App::info`].
    pub async fn installation(
        &self,
        repository: &Repository,
    ) -> Result<Option<Installation>, Error> {
        let request = Request::get(repository.installation_path(), self.jwt()?);
        let response = self.gateway.send(&request).await?;
        if response.status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        response.json().map(Some)
    }

    /// The installation of the App on `repository`.
    ///
    /// # Errors
    ///
    /// As [`App::info`], and [`Error::Status`] with 404 where the App is not
    /// installed on `repository`.
    async fn installed(&self, repository: &Repository) -> Result<Installation, Error> {
        self.installation(repository)
            .await?
            .ok_or_else(|| Error::Status {
                method: http::Method::GET,
                path: repository.installation_path(),
                status: StatusCode::NOT_FOUND,
                message: format!("the App is not installed on {repository}"),
            })
    }

    /// An installation token restricted to `repository` (GH-12): the cached
    /// one where it is valid for [`TOKEN_MARGIN`] more, and otherwise a new
    /// one.
    ///
    /// # Errors
    ///
    /// As [`App::info`], and [`Error::Status`] with 404 where the App is not
    /// installed on `repository`.
    pub async fn token(&self, repository: &Repository) -> Result<InstallationToken, Error> {
        let mut tokens = self.tokens.lock().await;
        let now = self.gateway.timer().wall();
        if let Some(token) = tokens.get(repository)
            && token.expires_at > now + TOKEN_MARGIN
        {
            return Ok(token.clone());
        }
        let installation = self.installed(repository).await?;
        let path = format!("/app/installations/{}/access_tokens", installation.id);
        let body = serde_json::json!({ "repositories": [repository.name] });
        let minted: Minted = self
            .gateway
            .send(&Request::post(path, self.jwt()?, body, MINT))
            .await?
            .json()?;
        let expires_at = timestamp(&minted.expires_at).ok_or_else(|| {
            Error::Invalid(format!(
                "the token's `expires_at` is no time: {:?}",
                minted.expires_at
            ))
        })?;
        let token = InstallationToken {
            value: minted.token,
            installation: installation.id,
            expires_at,
            permissions: minted.permissions,
        };
        tokens.insert(repository.clone(), token.clone());
        Ok(token)
    }
}

impl App {
    /// Whether the content budget of the installation on `repository` is
    /// nearly used, so that the daemon claims no new issue of it (GH-16,
    /// 8.3). The installation is read, once for each repository, and no
    /// token is minted: a mint is a mutation, which could wait behind a
    /// write that waits for the budget.
    ///
    /// # Errors
    ///
    /// As [`App::info`], and [`Error::Status`] with 404 where the App is not
    /// installed on `repository`.
    pub async fn content_nearly_used(&self, repository: &Repository) -> Result<bool, Error> {
        let known = self
            .installations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(repository)
            .copied();
        let installation = match known {
            Some(installation) => installation,
            None => {
                let installation = self.installed(repository).await?.id;
                self.installations
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(repository.clone(), installation);
                installation
            }
        };
        Ok(self.gateway.nearly_used(installation))
    }
}

/// `time` as GitHub writes a time, `2026-11-25T22:16:05Z`: in UTC, to the
/// whole second, which it is cut down to.
#[must_use]
pub fn iso(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    let rest = seconds % 86_400;
    // Days to the date, by Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// The time of an HTTP date in the form that RFC 9110 has a server send,
/// `Sat, 12 Dec 2026 15:22:04 GMT`, as the `Date` of an answer has it.
#[must_use]
pub fn http_date(text: &str) -> Option<SystemTime> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (_, rest) = text.split_once(", ")?;
    let mut parts = rest.split(' ');
    let (day, month, year, time, zone) = (
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
    );
    // A day or a year of another length makes no time of `timestamp`.
    if parts.next().is_some() || zone != "GMT" {
        return None;
    }
    let month = MONTHS.iter().position(|name| *name == month)? + 1;
    timestamp(&format!("{year}-{month:02}-{day}T{time}Z"))
}

/// The time of an ISO 8601 timestamp in UTC as GitHub writes it,
/// `2026-11-25T22:16:05Z`.
#[must_use]
pub fn timestamp(text: &str) -> Option<SystemTime> {
    let bytes = text.as_bytes();
    if bytes.len() != 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || bytes[19] != b'Z'
    {
        return None;
    }
    let field = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = text.get(range)?;
        part.bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let (year, month, day) = (field(0..4)?, field(5..7)?, field(8..10)?);
    let (hour, minute, second) = (field(11..13)?, field(14..16)?, field(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    if second > 60 {
        return None;
    }
    // Days from 1970-01-01 to the date, by Howard Hinnant's `days_from_civil`.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second;
    let seconds = u64::try_from(seconds).ok()?;
    Some(UNIX_EPOCH + Duration::from_secs(seconds))
}
