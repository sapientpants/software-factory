//! What `fake-github` holds of a repository's Git objects: its branches,
//! with a commit at the head of each, the commit's tree and the blobs of its
//! files, as the Git data API gives them (P-47).
//!
//! A test may give a repository a local bare repository that its branches
//! live in ([`Git::attach`]): the one that a push of the host reaches, by
//! its path or through the Git transport of the fake (19.4). The REST API
//! then reads and writes the heads of that repository's branches, so that a
//! push and a write of the API see each other. The refs are read and
//! written as git keeps them, as files below `refs/heads/` and the lines of
//! `packed-refs`, so the fake starts no process under its lock.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
    /// The bare repository that the branches live in, where a test gave
    /// one.
    bare: Option<PathBuf>,
    /// Every commit that the default branch was set to, the oldest first:
    /// the history that `compare` reads, since the fake's commits hold no
    /// parents.
    history: Vec<String>,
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

    /// Stores a blob of `bytes` under the SHA that Git gives it, so that a
    /// file that two commits hold alike has one blob, as on GitHub, where
    /// the workflow audit compares a blob with the one that the operator
    /// acknowledged (VAL-6a).
    fn store_blob(&mut self, bytes: &[u8]) -> String {
        let sha = blob_sha(bytes);
        self.objects
            .insert(sha.clone(), Object::Blob(bytes.to_vec()));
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
        self.set_branch(&branch, &commit);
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
        self.set_branch(&branch, sha);
    }

    /// Has the branches live in the bare repository `bare` from now on.
    pub(super) fn attach(&mut self, bare: &Path) {
        self.bare = Some(bare.to_owned());
    }

    /// The bare repository that the branches live in, where there is one.
    pub(super) fn bare(&self) -> Option<&Path> {
        self.bare.as_deref()
    }

    fn tree(&mut self, directory: &BTreeMap<&str, Draft<'_>>) -> String {
        let mut entries = Vec::new();
        for (name, draft) in directory {
            let (mode, kind, sha) = match draft.entry {
                None => ("040000", "tree", self.tree(&draft.children)),
                Some(Entry::File(bytes)) => ("100644", "blob", self.store_blob(bytes)),
                Some(Entry::Executable(bytes)) => ("100755", "blob", self.store_blob(bytes)),
                Some(Entry::Link(target)) => ("120000", "blob", self.store_blob(target.as_bytes())),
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
    pub(super) fn head(&self, branch: &str) -> Option<String> {
        match &self.bare {
            None => self.branches.get(branch).cloned(),
            Some(bare) => bare_head(bare, branch),
        }
    }

    /// Makes `branch` a branch at `sha`, whatever was there.
    pub(super) fn set_branch(&mut self, branch: &str, sha: &str) {
        if branch == self.default_branch() {
            self.history.push(sha.to_owned());
        }
        self.branches.insert(branch.to_owned(), sha.to_owned());
        if let Some(bare) = &self.bare {
            let file = bare.join("refs/heads").join(branch);
            if let Some(parent) = file.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(file, format!("{sha}\n"));
        }
    }

    /// Removes `branch`.
    pub(super) fn delete_branch(&mut self, branch: &str) {
        self.branches.remove(branch);
        if let Some(bare) = &self.bare {
            let _ = std::fs::remove_file(bare.join("refs/heads").join(branch));
        }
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
        if self.head(branch).is_some() {
            return Err("Reference already exists");
        }
        let collides = match &self.bare {
            None => self.branches.keys().any(|known| {
                known.starts_with(&format!("{branch}/")) || branch.starts_with(&format!("{known}/"))
            }),
            Some(bare) => {
                let heads = bare.join("refs/heads");
                let below = heads.join(branch).is_dir();
                let above = Path::new(branch)
                    .ancestors()
                    .skip(1)
                    .filter(|ancestor| !ancestor.as_os_str().is_empty())
                    .any(|ancestor| heads.join(ancestor).is_file());
                below || above
            }
        };
        if collides {
            return Err("Reference update failed");
        }
        self.set_branch(branch, sha);
        Ok(())
    }

    /// `GET /repos/{o}/{r}/git/matching-refs/heads/{prefix}`: each branch
    /// whose name starts with `prefix`, with its head, in the order of the
    /// names, as P-1 saw GitHub list a branch of the prefix.
    pub(super) fn matching(&self, base: &str, prefix: &str) -> Vec<Value> {
        let mut heads: BTreeMap<String, String> = match &self.bare {
            None => self.branches.clone(),
            Some(bare) => bare_heads(bare),
        };
        heads.retain(|name, _| name.starts_with(prefix));
        heads
            .keys()
            .filter_map(|name| self.reference(base, name))
            .collect()
    }

    /// The `status` of `GET /repos/{o}/{r}/compare/{base}...{head}`, as
    /// GitHub documents it, which was not observed. The fake's commits hold
    /// no parents, and each was the head of the default branch once, so
    /// their order there stands for their ancestry: `ahead` where the
    /// branch was at `base` before it was at `head`, `behind` for the other
    /// way, and `identical` for one commit. GitHub's `diverged` is never
    /// answered. `None` where either was never the head of the default
    /// branch, which GitHub answers with a `404` for a commit it lacks.
    pub(super) fn compare(&self, base: &str, head: &str) -> Option<&'static str> {
        let at = |sha: &str| self.history.iter().position(|seen| seen == sha);
        Some(match at(base)?.cmp(&at(head)?) {
            std::cmp::Ordering::Less => "ahead",
            std::cmp::Ordering::Equal => "identical",
            std::cmp::Ordering::Greater => "behind",
        })
    }

    /// Whether `sha` is a commit.
    pub(super) fn is_commit(&self, sha: &str) -> bool {
        matches!(self.objects.get(sha), Some(Object::Commit { .. }))
    }

    /// `GET /repos/{o}/{r}/git/ref/heads/{branch}`: the ref, or `None` for
    /// a branch that is not there.
    pub(super) fn reference(&self, base: &str, branch: &str) -> Option<Value> {
        let sha = self.head(branch)?;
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

/// Every branch of the bare repository `bare` with its head: the files
/// below `refs/heads/`, and the lines of `packed-refs` that no file
/// overrides.
fn bare_heads(bare: &Path) -> BTreeMap<String, String> {
    let mut heads = BTreeMap::new();
    if let Ok(packed) = std::fs::read_to_string(bare.join("packed-refs")) {
        for line in packed.lines() {
            if let Some((sha, name)) = line.split_once(' ')
                && let Some(name) = name.strip_prefix("refs/heads/")
            {
                heads.insert(name.to_owned(), sha.to_owned());
            }
        }
    }
    let root = bare.join("refs/heads");
    let mut directories = vec![root.clone()];
    while let Some(directory) = directories.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                directories.push(path);
            } else if let (Ok(name), Ok(text)) =
                (path.strip_prefix(&root), std::fs::read_to_string(&path))
                && let Some(name) = name.to_str()
            {
                heads.insert(name.to_owned(), text.trim().to_owned());
            }
        }
    }
    heads
}

/// The head of `branch` in the bare repository `bare`: its file below
/// `refs/heads/`, or else its line in `packed-refs`.
fn bare_head(bare: &Path, branch: &str) -> Option<String> {
    let loose = bare.join("refs/heads").join(branch);
    if let Ok(text) = std::fs::read_to_string(&loose) {
        return Some(text.trim().to_owned());
    }
    let packed = std::fs::read_to_string(bare.join("packed-refs")).ok()?;
    let full = format!("refs/heads/{branch}");
    packed.lines().find_map(|line| {
        let (sha, name) = line.split_once(' ')?;
        (name == full).then(|| sha.to_owned())
    })
}

/// The SHA that Git gives a blob of `bytes`: SHA-1 of its header and its
/// bytes.
#[must_use]
pub fn blob_sha(bytes: &[u8]) -> String {
    let mut context = ring::digest::Context::new(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY);
    context.update(format!("blob {}\0", bytes.len()).as_bytes());
    context.update(bytes);
    context
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
