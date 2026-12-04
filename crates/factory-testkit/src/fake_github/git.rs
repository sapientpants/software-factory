//! What `fake-github` holds of a repository's Git objects: its branches,
//! with a commit at the head of each, the commit's tree and the blobs of its
//! files, as the Git data API gives them (P-47).

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

/// The default branch of a repository that no test named another for.
pub const DEFAULT_BRANCH: &str = "main";

/// How many characters of base64 a line of a blob's `content` holds, as
/// GitHub broke them in P-47.
const BASE64_LINE: usize = 60;

/// One entry of a tree that a test commits, at its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry<'a> {
    /// A regular file, mode `100644`, with its bytes.
    File(&'a [u8]),
    /// An executable file, mode `100755`, with its bytes.
    Executable(&'a [u8]),
    /// A symbolic link, mode `120000`, to its target.
    Link(&'a str),
    /// A submodule, mode `160000`.
    Submodule,
}

/// A Git object, by its made-up SHA.
enum Object {
    Blob(Vec<u8>),
    Tree(Vec<TreeEntry>),
    Commit { tree: String },
}

/// One entry of a tree as the Git data API lists it.
struct TreeEntry {
    name: String,
    mode: &'static str,
    kind: &'static str,
    sha: String,
}

/// An entry of a tree that is being built: a file where it holds an
/// entry, and otherwise a directory.
#[derive(Default)]
struct Draft<'a> {
    entry: Option<Entry<'a>>,
    children: BTreeMap<&'a str, Draft<'a>>,
}

/// The Git objects of one repository.
#[derive(Default)]
pub(super) struct Git {
    objects: BTreeMap<String, Object>,
    /// The head of each branch, by its name.
    branches: BTreeMap<String, String>,
    /// The default branch, where a test named one.
    default_branch: Option<String>,
    next: u64,
}

impl Git {
    /// The name of the default branch.
    pub(super) fn default_branch(&self) -> &str {
        self.default_branch.as_deref().unwrap_or(DEFAULT_BRANCH)
    }

    /// Makes `name` the default branch.
    pub(super) fn set_default_branch(&mut self, name: &str) {
        self.default_branch = Some(name.to_owned());
    }

    fn sha(&mut self) -> String {
        self.next += 1;
        format!("{:040x}", 0x00fa_4e00_0000_u64 + self.next)
    }

    fn store(&mut self, object: Object) -> String {
        let sha = self.sha();
        self.objects.insert(sha.clone(), object);
        sha
    }

    /// Commits a tree of `files`, each at its path with `/` between the
    /// names, to the head of the default branch, and gives the commit's SHA.
    pub(super) fn commit(&mut self, files: &[(&str, Entry<'_>)]) -> String {
        let mut root = BTreeMap::new();
        for (path, entry) in files {
            let mut directory = &mut root;
            let mut names = path.split('/').peekable();
            while let Some(name) = names.next() {
                let draft: &mut Draft<'_> = directory.entry(name).or_default();
                if names.peek().is_none() {
                    draft.entry = Some(*entry);
                    break;
                }
                draft.entry = None;
                directory = &mut draft.children;
            }
        }
        let tree = self.tree(&root);
        let commit = self.store(Object::Commit { tree });
        let branch = self.default_branch().to_owned();
        self.branches.insert(branch, commit.clone());
        commit
    }

    /// Commits a tree of `files` as [`Git::commit`] does, with the commit
    /// under `sha`.
    pub(super) fn commit_as(&mut self, sha: &str, files: &[(&str, Entry<'_>)]) {
        let made_up = self.commit(files);
        if let Some(commit) = self.objects.remove(&made_up) {
            self.objects.insert(sha.to_owned(), commit);
        }
        let branch = self.default_branch().to_owned();
        self.branches.insert(branch, sha.to_owned());
    }

    fn tree(&mut self, directory: &BTreeMap<&str, Draft<'_>>) -> String {
        let mut entries = Vec::new();
        for (name, draft) in directory {
            let (mode, kind, sha) = match draft.entry {
                None => ("040000", "tree", self.tree(&draft.children)),
                Some(Entry::File(bytes)) => {
                    ("100644", "blob", self.store(Object::Blob(bytes.to_vec())))
                }
                Some(Entry::Executable(bytes)) => {
                    ("100755", "blob", self.store(Object::Blob(bytes.to_vec())))
                }
                Some(Entry::Link(target)) => (
                    "120000",
                    "blob",
                    self.store(Object::Blob(target.as_bytes().to_vec())),
                ),
                // The commit of a submodule lies in another repository.
                Some(Entry::Submodule) => ("160000", "commit", self.sha()),
            };
            entries.push(TreeEntry {
                name: (*name).to_owned(),
                mode,
                kind,
                sha,
            });
        }
        self.store(Object::Tree(entries))
    }

    /// The head of `branch`, where it is there.
    pub(super) fn head(&self, branch: &str) -> Option<&str> {
        self.branches.get(branch).map(String::as_str)
    }

    /// Makes `branch` a branch at `sha`, whatever was there.
    pub(super) fn set_branch(&mut self, branch: &str, sha: &str) {
        self.branches.insert(branch.to_owned(), sha.to_owned());
    }

    /// Removes `branch`.
    pub(super) fn delete_branch(&mut self, branch: &str) {
        self.branches.remove(branch);
    }

    /// What `POST /repos/{o}/{r}/git/refs` makes of a new branch `branch`
    /// at `sha`, as P-1 saw GitHub answer: `Ok` where the branch was made,
    /// and otherwise the `message` of the 422. A SHA of no object is
    /// reported before an existing ref, and a tree or a blob, or a branch
    /// whose name collides with another's, as `Reference update failed`.
    pub(super) fn create_branch(&mut self, branch: &str, sha: &str) -> Result<(), &'static str> {
        match self.objects.get(sha) {
            None => return Err("Object does not exist"),
            Some(Object::Tree(_) | Object::Blob(_)) => return Err("Reference update failed"),
            Some(Object::Commit { .. }) => {}
        }
        if self.branches.contains_key(branch) {
            return Err("Reference already exists");
        }
        let collides = self.branches.keys().any(|known| {
            known.starts_with(&format!("{branch}/")) || branch.starts_with(&format!("{known}/"))
        });
        if collides {
            return Err("Reference update failed");
        }
        self.set_branch(branch, sha);
        Ok(())
    }

    /// Whether `sha` is a commit.
    pub(super) fn is_commit(&self, sha: &str) -> bool {
        matches!(self.objects.get(sha), Some(Object::Commit { .. }))
    }

    /// `GET /repos/{o}/{r}/git/ref/heads/{branch}`: the ref, or `None` for
    /// a branch that is not there.
    pub(super) fn reference(&self, base: &str, branch: &str) -> Option<Value> {
        let sha = self.branches.get(branch)?;
        Some(json!({
            "ref": format!("refs/heads/{branch}"),
            "url": format!("{base}/git/refs/heads/{branch}"),
            "object": {
                "sha": sha,
                "type": "commit",
                "url": format!("{base}/git/commits/{sha}"),
            },
        }))
    }

    /// `GET /repos/{o}/{r}/git/trees/{sha}`: the tree, or that of a commit,
    /// with the SHA that was asked for, as GitHub answered in P-47; `None`
    /// for any other SHA. With `recursive`, every entry below the tree too,
    /// each by its path from the tree, a directory before what it holds, as
    /// GitHub documents the parameter: that answer was not observed.
    pub(super) fn tree_json(&self, base: &str, sha: &str, recursive: bool) -> Option<Value> {
        let tree = match self.objects.get(sha)? {
            Object::Commit { tree } => tree,
            Object::Tree(_) => sha,
            Object::Blob(_) => return None,
        };
        let mut entries = Vec::new();
        self.list(base, tree, "", recursive, &mut entries)?;
        Some(json!({
            "sha": sha,
            "url": format!("{base}/git/trees/{sha}"),
            "tree": entries,
            "truncated": false,
        }))
    }

    /// Appends the entries of the tree `sha` to `listed`, each path after
    /// `prefix`, and with `recursive` those of every tree below it.
    fn list(
        &self,
        base: &str,
        sha: &str,
        prefix: &str,
        recursive: bool,
        listed: &mut Vec<Value>,
    ) -> Option<()> {
        let Some(Object::Tree(entries)) = self.objects.get(sha) else {
            return None;
        };
        for entry in entries {
            let path = format!("{prefix}{}", entry.name);
            let mut value = json!({
                "path": path,
                "mode": entry.mode,
                "type": entry.kind,
                "sha": entry.sha,
            });
            if let Some(Object::Blob(bytes)) = self.objects.get(&entry.sha) {
                value["size"] = json!(bytes.len());
            }
            if entry.kind != "commit" {
                value["url"] = json!(format!("{base}/git/{}s/{}", entry.kind, entry.sha));
            }
            listed.push(value);
            if recursive && entry.kind == "tree" {
                self.list(base, &entry.sha, &format!("{path}/"), true, listed)?;
            }
        }
        Some(())
    }

    /// `GET /repos/{o}/{r}/git/blobs/{sha}`: the blob in base64, a line
    /// break after every [`BASE64_LINE`] characters and after the last, as
    /// GitHub answered in P-47; `None` for any other SHA.
    pub(super) fn blob_json(&self, base: &str, sha: &str) -> Option<Value> {
        let Some(Object::Blob(bytes)) = self.objects.get(sha) else {
            return None;
        };
        let encoded = STANDARD.encode(bytes);
        let mut content = String::new();
        for line in encoded.as_bytes().chunks(BASE64_LINE) {
            content.push_str(&String::from_utf8_lossy(line));
            content.push('\n');
        }
        Some(json!({
            "sha": sha,
            "size": bytes.len(),
            "url": format!("{base}/git/blobs/{sha}"),
            "content": content,
            "encoding": "base64",
        }))
    }
}
