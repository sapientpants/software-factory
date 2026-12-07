//! The test-merge of SPEC 12.3, step 2: the head of a pull request merged
//! into the head of the default branch in bare `host.git`, with
//! `git merge-tree --write-tree` and no in-tree attribute applied (WS-11),
//! and the tests of WS-12 and WS-13 on the tree of a clean merge, with the
//! tree of the default-branch head as the base tree. Nothing is committed
//! and no ref moves: the merge writes its trees and blobs and no more.

use std::ffi::OsStr;
use std::path::Path;

use crate::capture::{LISTING_CAP, Rejection, TreePath};
use crate::cli::{EMPTY_TREE, GitCli, option};
use crate::names::absolute;
use crate::{Error, Oid, tree};

/// What the test-merge found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestMerge {
    /// The merge is clean and no test rejected a path: the tree of the
    /// merge.
    Clean(Oid),
    /// The merge conflicts: the paths that conflict, each once, in the
    /// order that git names them.
    Conflicted(Vec<TreePath>),
    /// The merge is clean, and its tree fails a test of WS-12 or WS-13,
    /// which counts as a conflict (12.3): the tree, and each rejection.
    Rejected {
        tree: Oid,
        rejections: Vec<Rejection>,
    },
}

impl GitCli {
    /// Merges `head` into `onto`, two commits of `host_git`, as 12.3 says.
    pub(crate) async fn test_merge(
        &self,
        host_git: &Path,
        head: &Oid,
        onto: &Oid,
    ) -> Result<TestMerge, Error> {
        let dir = option("--git-dir=", absolute(host_git)?);
        let attributes = format!("--attr-source={EMPTY_TREE}");
        let args: [&OsStr; 9] = [
            dir.as_os_str(),
            attributes.as_ref(),
            "merge-tree".as_ref(),
            "--write-tree".as_ref(),
            "-z".as_ref(),
            "--name-only".as_ref(),
            "--no-messages".as_ref(),
            onto.as_str().as_ref(),
            head.as_str().as_ref(),
        ];
        let output = self.raw(&args, &[], None, LISTING_CAP).await?;
        // 0 is a clean merge and 1 one that conflicts. Git exits with 1 for
        // a name that is no commit too, but then writes no tree.
        let conflicted = match output.status.code() {
            Some(0) => false,
            Some(1) => true,
            _ => {
                return Err(Error::Failed {
                    command: output.command,
                    status: output.status,
                    stderr: output.stderr,
                });
            }
        };
        let unread = |reason: &str| Error::Output {
            command: "git merge-tree".to_owned(),
            reason: reason.to_owned(),
        };
        if output.overflow {
            return Err(unread("more output than the cap"));
        }
        let mut records = output.stdout.split(|byte| *byte == 0);
        let tree = records
            .next()
            .and_then(|name| std::str::from_utf8(name).ok())
            .and_then(|name| Oid::parse(name).ok());
        let Some(tree) = tree else {
            return Err(Error::Failed {
                command: output.command,
                status: output.status,
                stderr: output.stderr,
            });
        };
        if conflicted {
            let mut paths: Vec<TreePath> = Vec::new();
            for record in records.filter(|record| !record.is_empty()) {
                let path = TreePath::from(record);
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
            return Ok(TestMerge::Conflicted(paths));
        }
        let merged = self.entries(&dir, &[], &tree).await?;
        let base = self.entries(&dir, &[], onto).await?;
        let mut rejections = tree::same_folds(&merged, &base);
        rejections.extend(tree::below_layouts(&merged, &base));
        if rejections.is_empty() {
            Ok(TestMerge::Clean(tree))
        } else {
            Ok(TestMerge::Rejected { tree, rejections })
        }
    }
}
