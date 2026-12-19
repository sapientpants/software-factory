//! The reads of a default-branch commit (INV-10): the head of the default
//! branch, read once, and the policy, the `AGENTS.md` that its validity
//! rests on (AG-2b, 16.3) and the toolchain file at that commit, read as
//! data from the Git data API, with an installation token. Nothing is read
//! from a work tree. `sf doctor` reads the head as the commit whose
//! policy it holds to the host (CLI-1), and step 1 of the claim is to read it
//! as its `base_sha` and `policy_sha` (8.2), with the same two functions,
//! once the claim is built (D-62).
//!
//! The calls are those that probe P-47 observed: `GET /repos/{o}/{r}` for
//! the name of the default branch, `GET /repos/{o}/{r}/git/ref/heads/{b}`
//! for its head, `GET /repos/{o}/{r}/git/trees/{sha}`, which gives the tree
//! of a commit for the SHA of the commit, and `GET /repos/{o}/{r}/git/blobs/
//! {sha}`, which gives a blob in base64. A file is read where its entry is a
//! blob of mode `100644` or `100755`. A symbolic link is not followed, and an
//! entry of any other kind is no file that the host reads.
//!
//! The workflow audit reads the files of `.github/workflows` at the commit
//! with the same two calls (VAL-6a): the tree of the commit, of `.github`
//! and of `.github/workflows`, and the blob of each file there that GitHub
//! takes for a workflow.
//!
//! The claim also reads the `id` of the repository from `GET /repos/{o}/{r}`,
//! and the whole base tree in one `GET /repos/{o}/{r}/git/trees/{sha}` with
//! `recursive`, for the refusal of WS-13. GitHub documents that parameter,
//! which probe P-50 is to try.

use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use factory_core::base_tree;
use factory_core::ecosystem::ToolchainFileError;
use factory_core::engine::{RepoId, Sha};
use factory_core::instructions::{self, AgentsMdError, BuildError};
use factory_core::policy::{self, Policy, PolicyError};
use factory_core::workflow_audit::{WorkflowFile, is_workflow_path};
use serde::Deserialize;

use crate::app::{App, Repository};
use crate::gateway::Error;

/// Why a commit holds no policy that governs a run (16.3).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PolicyFault {
    /// The tree holds no `.factory/policy.toml`.
    #[error("the commit holds no `{}`", policy::PATH)]
    Missing,
    /// It holds one that is no regular file: a symbolic link, a submodule
    /// or a directory.
    #[error(
        "`{path}` is no regular file at the commit: `{entry}` has the mode {mode}",
        path = policy::PATH
    )]
    NotAFile {
        /// The entry on the path that is not what the path needs: the file
        /// itself, or a directory above it.
        entry: String,
        /// The mode of that entry, as Git writes it.
        mode: String,
    },
    /// The file is no valid policy of version 1.
    #[error("`{path}` is invalid: {0}", path = policy::PATH)]
    Invalid(PolicyError),
    /// The policy is valid, but the instruction set cannot start from the
    /// `AGENTS.md` of the commit, which makes the policy invalid (AG-2b,
    /// 16.3).
    #[error("the policy is invalid: {0} (AG-2b)")]
    AgentsMd(AgentsMdError),
}

/// What a commit holds of the policy and of the toolchain.
#[derive(Debug, Clone, PartialEq)]
pub struct PolicyAt {
    /// The commit.
    pub commit: Sha,
    /// The policy and the toolchain file that its ecosystem names, or why
    /// the commit holds no valid policy.
    pub read: Result<Governing, PolicyFault>,
}

/// A valid policy, with the toolchain file of its ecosystem at the same
/// commit.
#[derive(Debug, Clone, PartialEq)]
pub struct Governing {
    /// The policy.
    pub policy: Policy,
    /// The bytes of the toolchain file, `None` where the tree holds none
    /// (WS-7), or why it names no toolchain that the host reads.
    pub toolchain_file: Result<Option<Vec<u8>>, ToolchainFileError>,
}

/// The answer of `GET /repos/{o}/{r}`, as far as it is read.
#[derive(Deserialize)]
struct RepositoryInfo {
    default_branch: String,
}

/// The answer of `GET /repos/{o}/{r}`, as far as the claim reads its id.
#[derive(Deserialize)]
struct RepositoryKey {
    id: u64,
}

/// The answer of `GET /repos/{o}/{r}/git/ref/{ref}`.
#[derive(Deserialize)]
struct Reference {
    object: Target,
}

#[derive(Deserialize)]
struct Target {
    sha: String,
    #[serde(rename = "type")]
    kind: String,
}

/// The answer of `GET /repos/{o}/{r}/git/trees/{sha}`.
#[derive(Deserialize)]
struct Tree {
    tree: Vec<TreeEntry>,
    truncated: bool,
}

/// An entry of a tree.
#[derive(Debug, Clone, Deserialize)]
struct TreeEntry {
    path: String,
    mode: String,
    #[serde(rename = "type")]
    kind: String,
    sha: String,
    /// The size of a blob, which GitHub gives for an entry of a blob.
    #[serde(default)]
    size: Option<u64>,
}

impl TreeEntry {
    /// Whether the entry is a regular file, executable or not.
    fn is_file(&self) -> bool {
        self.kind == "blob" && matches!(self.mode.as_str(), "100644" | "100755")
    }

    fn is_tree(&self) -> bool {
        self.kind == "tree"
    }

    /// Whether the entry is a symbolic link.
    fn is_link(&self) -> bool {
        self.kind == "blob" && self.mode == "120000"
    }
}

/// The answer of `GET /repos/{o}/{r}/git/blobs/{sha}`.
#[derive(Deserialize)]
struct Blob {
    content: String,
    encoding: String,
}

/// The `AGENTS.md` of a commit's root tree as [`instructions::agents_md`]
/// reads it: its entry, and its bytes once they are read.
struct Root {
    agents_md: Option<instructions::Entry>,
    bytes: Option<Vec<u8>>,
}

/// The blob of `AGENTS.md`, which [`Root`] has not read yet.
struct Unread(String);

impl instructions::Tree for Root {
    type Error = Unread;

    fn entry(&self, path: &[u8]) -> Result<Option<instructions::Entry>, Unread> {
        Ok(if path == instructions::AGENTS_MD {
            self.agents_md.clone()
        } else {
            None
        })
    }

    fn blob(&self, blob: &str) -> Result<Vec<u8>, Unread> {
        self.bytes.clone().ok_or_else(|| Unread(blob.to_owned()))
    }
}

/// What a path names in a tree.
enum Found {
    /// No entry.
    Nothing,
    /// An entry on the path that is no regular file where the path ends, or
    /// no directory above it, with its path and its mode.
    Other(String, String),
    /// A regular file, with the SHA of its blob.
    File(String),
}

/// `text` with every byte that is not unreserved in a path, `/` aside,
/// written as `%XX`.
pub(crate) fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            escaped.push(char::from(byte));
        } else {
            let _ = write!(escaped, "%{byte:02X}");
        }
    }
    escaped
}

impl App {
    /// The id of `repository` on GitHub, by which the store keys its runs
    /// (18.1). The name is no identity.
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn repository_id(&self, repository: &Repository) -> Result<RepoId, Error> {
        let key: RepositoryKey = self.get(repository, repository.path()).await?.json()?;
        Ok(RepoId(key.id))
    }

    /// Every entry of the tree of `commit` and of the trees below it, each
    /// by its path from the root and with its mode, in one request with
    /// `recursive` (WS-13, step 1 of 8.2).
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Invalid`] for a tree that GitHub
    /// truncated, of which an entry cannot be told missing.
    pub async fn base_tree(
        &self,
        repository: &Repository,
        commit: &Sha,
    ) -> Result<Vec<base_tree::Entry>, Error> {
        let path = format!(
            "{}/git/trees/{}?recursive=1",
            repository.path(),
            escape(&commit.0)
        );
        let tree: Tree = self.get(repository, path).await?.json()?;
        if tree.truncated {
            return Err(Error::Invalid(format!(
                "GitHub truncated the tree of {}, so a submodule entry in it cannot be told \
                 missing",
                commit.0
            )));
        }
        Ok(tree
            .tree
            .into_iter()
            .map(|entry| base_tree::Entry {
                path: entry.path,
                mode: entry.mode,
            })
            .collect())
    }

    /// The name of the default branch of `repository`, which the host clones
    /// `host.git` and the workspace of (WS-1, WS-10).
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn default_branch(&self, repository: &Repository) -> Result<String, Error> {
        let info: RepositoryInfo = self.get(repository, repository.path()).await?.json()?;
        Ok(info.default_branch)
    }

    /// The commit at the head of the default branch of `repository`, read
    /// once: the claim's `base_sha` and `policy_sha` (8.2).
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Invalid`] where the ref names no
    /// commit.
    pub async fn default_head(&self, repository: &Repository) -> Result<Sha, Error> {
        let default_branch = self.default_branch(repository).await?;
        let path = format!(
            "{}/git/ref/heads/{}",
            repository.path(),
            escape(&default_branch)
        );
        let reference: Reference = self.get(repository, path).await?.json()?;
        if reference.object.kind != "commit" {
            return Err(Error::Invalid(format!(
                "the head of `{}` is a {}, not a commit",
                default_branch, reference.object.kind
            )));
        }
        Ok(Sha(reference.object.sha))
    }

    /// The policy at `commit` of `repository`, and the toolchain file that
    /// its ecosystem names at the same commit (INV-10, WS-7). A tree
    /// without the policy, a policy that is no regular file, one that is
    /// invalid and one beside an `AGENTS.md` that the instruction set cannot
    /// start from (AG-2b) each hold no policy, and then no toolchain file is
    /// read.
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Invalid`] for a tree that GitHub
    /// truncated or a blob that is not read.
    pub async fn policy_at(
        &self,
        repository: &Repository,
        commit: &Sha,
    ) -> Result<PolicyAt, Error> {
        let root = self.tree(repository, &commit.0).await?;
        let read = match self.find(repository, &root, policy::PATH).await? {
            Found::Nothing => Err(PolicyFault::Missing),
            Found::Other(entry, mode) => Err(PolicyFault::NotAFile { entry, mode }),
            Found::File(sha) => {
                let bytes = self.blob(repository, &sha).await?;
                match Policy::parse(&bytes) {
                    Err(error) => Err(PolicyFault::Invalid(error)),
                    Ok(policy) => 'read: {
                        // AG-2b: an `AGENTS.md` that the instruction set
                        // cannot start from makes the policy invalid.
                        if let Err(error) = self.agents_md(repository, &root).await? {
                            break 'read Err(PolicyFault::AgentsMd(error));
                        }
                        let file = policy.ecosystem.ecosystem().toolchain_file();
                        let refused = |problem: String| ToolchainFileError { file, problem };
                        let toolchain_file = match self.find(repository, &root, file).await? {
                            Found::Nothing => Ok(None),
                            Found::Other(entry, mode) => Err(refused(format!(
                                "it is no regular file: `{entry}` has the mode {mode}"
                            ))),
                            Found::File(sha) => Ok(Some(self.blob(repository, &sha).await?)),
                        };
                        Ok(Governing {
                            policy,
                            toolchain_file,
                        })
                    }
                }
            }
        };
        Ok(PolicyAt {
            commit: commit.clone(),
            read,
        })
    }

    /// The workflows at `commit` of `repository`, which the workflow audit
    /// reads (VAL-6a, INV-10): each entry of `.github/workflows` whose path
    /// GitHub takes for a workflow, a regular file with its bytes and a
    /// symbolic link with none, since a link is not followed. A directory
    /// that is a link, at `.github` or at `.github/workflows`, is one entry of
    /// its own, of the mode of a link, which the audit fails closed. A
    /// commit without the directory holds no workflow.
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Invalid`] for a tree that GitHub
    /// truncated or a blob that is not read.
    pub async fn workflows_at(
        &self,
        repository: &Repository,
        commit: &Sha,
    ) -> Result<Vec<WorkflowFile>, Error> {
        let mut entries = self.tree(repository, &commit.0).await?;
        let mut walked = String::new();
        for name in [".github", "workflows"] {
            let Some(entry) = entries.into_iter().find(|entry| entry.path == name) else {
                return Ok(Vec::new());
            };
            if !walked.is_empty() {
                walked.push('/');
            }
            walked.push_str(name);
            if entry.is_link() {
                return Ok(vec![WorkflowFile {
                    path: walked,
                    mode: entry.mode,
                    blob: entry.sha,
                    content: Vec::new(),
                }]);
            }
            if !entry.is_tree() {
                return Ok(Vec::new());
            }
            entries = self.tree(repository, &entry.sha).await?;
        }
        let mut files = Vec::new();
        for entry in entries {
            let path = format!("{walked}/{}", entry.path);
            if !is_workflow_path(&path) || !(entry.is_file() || entry.is_link()) {
                continue;
            }
            let content = if entry.is_file() {
                self.blob(repository, &entry.sha).await?
            } else {
                Vec::new()
            };
            files.push(WorkflowFile {
                path,
                mode: entry.mode,
                blob: entry.sha,
                content,
            });
        }
        Ok(files)
    }

    /// Whether the instruction set can start from the `AGENTS.md` among the
    /// entries of `root` (AG-2b), whose blob is read only where its entry is
    /// a regular file within the cap, or where GitHub gives no size for it.
    async fn agents_md(
        &self,
        repository: &Repository,
        entries: &[TreeEntry],
    ) -> Result<Result<(), AgentsMdError>, Error> {
        let mut root = Root {
            agents_md: None,
            bytes: None,
        };
        let name = instructions::AGENTS_MD;
        if let Some(entry) = entries.iter().find(|entry| entry.path.as_bytes() == name) {
            root.agents_md = Some(if entry.is_file() {
                let size = match entry.size {
                    Some(size) => size,
                    None => {
                        let bytes = self.blob(repository, &entry.sha).await?;
                        let size = bytes.len() as u64;
                        root.bytes = Some(bytes);
                        size
                    }
                };
                instructions::Entry::File {
                    blob: entry.sha.clone(),
                    size,
                }
            } else {
                // Every entry that is no regular file is refused alike
                // (AG-2b), so its kind is not told apart.
                instructions::Entry::Directory
            });
        }
        loop {
            match instructions::agents_md(&root) {
                Ok(()) => return Ok(Ok(())),
                Err(BuildError::AgentsMd(error)) => return Ok(Err(error)),
                Err(BuildError::Tree(Unread(sha))) => {
                    root.bytes = Some(self.blob(repository, &sha).await?);
                }
            }
        }
    }

    /// The entries of the tree `sha`, or of the tree of the commit `sha`.
    async fn tree(&self, repository: &Repository, sha: &str) -> Result<Vec<TreeEntry>, Error> {
        let path = format!("{}/git/trees/{}", repository.path(), escape(sha));
        let tree: Tree = self.get(repository, path).await?.json()?;
        if tree.truncated {
            return Err(Error::Invalid(format!(
                "GitHub truncated the tree {sha}, so a file in it cannot be told missing"
            )));
        }
        Ok(tree.tree)
    }

    /// What `path`, with `/` between its names, names below the entries of
    /// `root`.
    async fn find(
        &self,
        repository: &Repository,
        root: &[TreeEntry],
        path: &str,
    ) -> Result<Found, Error> {
        let mut entries = root.to_vec();
        let mut walked = String::new();
        let mut names = path.split('/').peekable();
        while let Some(name) = names.next() {
            let Some(entry) = entries.iter().find(|entry| entry.path == name).cloned() else {
                return Ok(Found::Nothing);
            };
            if !walked.is_empty() {
                walked.push('/');
            }
            walked.push_str(name);
            if names.peek().is_none() {
                return Ok(if entry.is_file() {
                    Found::File(entry.sha)
                } else {
                    Found::Other(walked, entry.mode)
                });
            }
            // A link, a submodule or a file above the path is followed by
            // nothing, so the path names no regular file.
            if !entry.is_tree() {
                return Ok(Found::Other(walked, entry.mode));
            }
            entries = self.tree(repository, &entry.sha).await?;
        }
        Ok(Found::Nothing)
    }

    /// The bytes of the blob `sha`.
    async fn blob(&self, repository: &Repository, sha: &str) -> Result<Vec<u8>, Error> {
        let path = format!("{}/git/blobs/{}", repository.path(), escape(sha));
        let blob: Blob = self.get(repository, path).await?.json()?;
        if blob.encoding != "base64" {
            return Err(Error::Invalid(format!(
                "the blob {sha} comes in the encoding `{}`, not base64",
                blob.encoding
            )));
        }
        let content: String = blob
            .content
            .chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect();
        STANDARD
            .decode(content)
            .map_err(|error| Error::Invalid(format!("the blob {sha} is no base64: {error}")))
    }
}
