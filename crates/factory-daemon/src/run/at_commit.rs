//! What a session of `implement` is given of the policy commit, read as data
//! from the object database of `host.git` (INV-2, INV-10): the policy, the
//! toolchain file that its ecosystem names, the role prompt and the
//! instruction set (AG-2a, AG-2b, 10.4).

use std::collections::BTreeMap;
use std::path::Path;

use factory_core::instructions::{self, BuildError, Entry, InstructionSet, Tree};
use factory_core::policy::{self, Policy};
use factory_git::{Git, Listing, Oid, TreeEntry};

/// What the policy commit gives a session.
#[derive(Debug, Clone)]
pub(crate) struct Governing {
    pub(crate) policy: Policy,
    /// The bytes of the toolchain file, where the tree holds one (WS-7).
    pub(crate) toolchain_file: Option<Vec<u8>>,
    /// The role prompt of the policy commit, where it has one (10.4).
    pub(crate) role_prompt: Option<String>,
    pub(crate) instructions: InstructionSet,
}

/// Reads what `commit` of `host_git` gives a session whose role prompt the
/// policy keeps at `prompt_path` (10.4): `implement`'s or `review`'s.
///
/// # Errors
///
/// Where git fails, or the commit holds no valid policy, a role prompt or a
/// toolchain file that is no regular UTF-8 file, or an `AGENTS.md` that the
/// policy is invalid for (AG-2b). Each is a Deterministic failure (8.6): the
/// claim read the same commit and found none of it.
pub(crate) async fn read(
    git: &impl Git,
    host_git: &Path,
    commit: &Oid,
    prompt_path: &str,
) -> Result<Governing, String> {
    let failed =
        |error: factory_git::Error| format!("the policy commit {commit} cannot be read: {error}");
    let listing = git.listing(host_git, commit).await.map_err(failed)?;
    let mut tree = AtCommit {
        listing,
        blobs: BTreeMap::new(),
    };
    let policy_bytes = tree
        .file(git, host_git, policy::PATH)
        .await?
        .ok_or_else(|| format!("the policy commit {commit} holds no `{}`", policy::PATH))?;
    let policy = Policy::parse(&policy_bytes)
        .map_err(|error| format!("`{}` at {commit} is invalid: {error}", policy::PATH))?;
    let toolchain_file = tree
        .file(git, host_git, policy.ecosystem.ecosystem().toolchain_file())
        .await?;
    let role_prompt = match tree.file(git, host_git, prompt_path).await? {
        None => None,
        Some(bytes) => Some(
            String::from_utf8(bytes)
                .map_err(|_| format!("`{prompt_path}` at {commit} is not valid UTF-8"))?,
        ),
    };
    // The set is built again for each blob that it asks for and the tree
    // has not read: the walk reads a blob only once a file passed the tests
    // before it (AG-2b), so no other blob is read.
    let instructions = loop {
        match instructions::instruction_set(&tree, &policy.instructions.directories) {
            Ok(set) => break set,
            Err(BuildError::AgentsMd(error)) => {
                return Err(format!("the policy at {commit} is invalid: {error}"));
            }
            Err(BuildError::Tree(Unread(blob))) => tree.read(git, host_git, &blob).await?,
        }
    };
    Ok(Governing {
        policy,
        toolchain_file,
        role_prompt,
        instructions,
    })
}

/// A blob that the tree has not read yet.
#[derive(Debug)]
pub(crate) struct Unread(String);

/// The tree of a commit: its entries, and the blobs read so far.
struct AtCommit {
    listing: Listing,
    blobs: BTreeMap<String, Vec<u8>>,
}

impl AtCommit {
    /// Reads the blob `blob` into the tree.
    async fn read(&mut self, git: &impl Git, host_git: &Path, blob: &str) -> Result<(), String> {
        let oid = Oid::parse(blob).map_err(|error| error.to_string())?;
        let bytes = git
            .read_blob(host_git, &oid)
            .await
            .map_err(|error| format!("the blob {blob} cannot be read: {error}"))?;
        self.blobs.insert(blob.to_owned(), bytes);
        Ok(())
    }

    /// The bytes of the regular file at `path`, or `None` where the tree
    /// holds none there. A symbolic link is not followed, and a file that
    /// stands at a link, a submodule or a directory is none (D-62).
    async fn file(
        &mut self,
        git: &impl Git,
        host_git: &Path,
        path: &str,
    ) -> Result<Option<Vec<u8>>, String> {
        let Ok(Some(Entry::File { blob, .. })) = self.entry(path.as_bytes()) else {
            return Ok(None);
        };
        if !self.blobs.contains_key(&blob) {
            self.read(git, host_git, &blob).await?;
        }
        Ok(self.blobs.get(&blob).cloned())
    }
}

/// The entry of a listing, as the instruction set reads one.
fn entry(listed: &TreeEntry) -> Entry {
    match listed.mode.as_str() {
        "100644" | "100755" => Entry::File {
            blob: listed.oid.clone(),
            size: listed.size,
        },
        "120000" => Entry::SymbolicLink,
        "160000" => Entry::Submodule,
        _ => Entry::Directory,
    }
}

impl Tree for AtCommit {
    type Error = Unread;

    fn entry(&self, path: &[u8]) -> Result<Option<Entry>, Unread> {
        // `ls-tree` lists the entries of the commit's tree alone, so a path
        // through a symbolic link is the path of no entry.
        Ok(self.listing.get(path).map(entry))
    }

    fn blob(&self, blob: &str) -> Result<Vec<u8>, Unread> {
        self.blobs
            .get(blob)
            .cloned()
            .ok_or_else(|| Unread(blob.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use factory_core::instructions::Entry;
    use factory_git::TreeEntry;

    use super::entry;

    fn listed(mode: &str) -> TreeEntry {
        TreeEntry {
            mode: mode.to_owned(),
            oid: "b".repeat(40),
            size: 7,
        }
    }

    #[test]
    fn each_mode_of_a_listing_is_the_entry_that_the_instruction_set_reads() {
        let file = Entry::File {
            blob: "b".repeat(40),
            size: 7,
        };
        assert_eq!(entry(&listed("100644")), file);
        assert_eq!(entry(&listed("100755")), file);
        assert_eq!(entry(&listed("120000")), Entry::SymbolicLink);
        assert_eq!(entry(&listed("160000")), Entry::Submodule);
        assert_eq!(entry(&listed("040000")), Entry::Directory);
    }
}
