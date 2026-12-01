//! The host's diff of two trees (SPEC VAL-5a): against bare `host.git`, with
//! no work tree, no external diff, no textconv, no in-tree attribute, and no
//! rename or copy detected. A file that moved is a deletion at its old path
//! and an addition at its new one, whatever the configuration of `host.git`
//! says (P-40).

use std::ffi::OsStr;
use std::path::Path;

use factory_core::integrity::{Blob, Entry};

use crate::Error;
use crate::capture::{LISTING_CAP, TreePath};
use crate::cli::{EMPTY_TREE, GitCli, option};
use crate::names::{Oid, absolute};

/// The mode of a path on one side of a diff. A tree is no side: the diff
/// names the files below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// `100644`.
    Regular,
    /// `100755`.
    Executable,
    /// `120000`: a symbolic link, whose blob is its target.
    Link,
    /// `160000`: a submodule entry, which a base tree may hold and no
    /// candidate does (9.4 step 3).
    Gitlink,
}

impl Mode {
    /// The mode of git's six digits, `None` for `000000`, where the side
    /// holds nothing.
    fn parse(digits: &[u8]) -> Result<Option<Self>, String> {
        match digits {
            b"000000" => Ok(None),
            b"100644" => Ok(Some(Self::Regular)),
            b"100755" => Ok(Some(Self::Executable)),
            b"120000" => Ok(Some(Self::Link)),
            b"160000" => Ok(Some(Self::Gitlink)),
            other => Err(format!("the mode {}", String::from_utf8_lossy(other))),
        }
    }
}

/// What one side of a diff holds at a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    /// Its mode.
    pub mode: Mode,
    /// Its object.
    pub object: Oid,
}

/// One path in which two trees differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The path, relative to the root, as the trees spell it.
    pub path: TreePath,
    /// What the first tree holds there, `None` where it holds nothing.
    pub old: Option<Side>,
    /// What the second tree holds there, `None` where it holds nothing.
    pub new: Option<Side>,
}

/// The output of `diff-tree -z --raw`: a record of modes, objects and
/// status, then the path, for each entry.
pub(crate) fn parse_raw(bytes: &[u8]) -> Result<Vec<Change>, Error> {
    let unread = |reason: String| Error::Output {
        command: "git diff-tree".to_owned(),
        reason,
    };
    let body = bytes.strip_suffix(b"\0").unwrap_or(bytes);
    let mut fields = body.split(|byte| *byte == 0).filter(|f| !f.is_empty());
    let mut changes = Vec::new();
    while let Some(meta) = fields.next() {
        let parts: Vec<&[u8]> = meta
            .strip_prefix(b":")
            .unwrap_or_default()
            .split(|byte| *byte == b' ')
            .collect();
        let (Some(path), [old_mode, new_mode, old_object, new_object, _status]) =
            (fields.next(), parts.as_slice())
        else {
            return Err(unread("a record that is no raw diff entry".to_owned()));
        };
        let side = |mode: &[u8], object: &[u8]| -> Result<Option<Side>, Error> {
            let Some(mode) = Mode::parse(mode).map_err(unread)? else {
                return Ok(None);
            };
            let object = std::str::from_utf8(object)
                .ok()
                .and_then(|text| Oid::parse(text).ok())
                .ok_or_else(|| unread("an object name that it does not read".to_owned()))?;
            Ok(Some(Side { mode, object }))
        };
        changes.push(Change {
            path: TreePath::from(path),
            old: side(old_mode, old_object)?,
            new: side(new_mode, new_object)?,
        });
    }
    Ok(changes)
}

impl GitCli {
    /// The paths in which `to` differs from `from`, two commits or trees of
    /// `host_git`, in the byte order of the paths (VAL-5a).
    pub(crate) async fn diff(
        &self,
        host_git: &Path,
        from: &Oid,
        to: &Oid,
    ) -> Result<Vec<Change>, Error> {
        let dir = option("--git-dir=", absolute(host_git)?);
        let attributes = option("--attr-source=", EMPTY_TREE);
        // Detection is turned off by an option on the command, and not left
        // to what `diff-tree` does without one (VAL-5a).
        let output = self
            .raw(
                &[
                    dir.as_os_str(),
                    attributes.as_os_str(),
                    "diff-tree".as_ref(),
                    "-r".as_ref(),
                    "-z".as_ref(),
                    "--raw".as_ref(),
                    "--no-abbrev".as_ref(),
                    "--no-renames".as_ref(),
                    "--no-ext-diff".as_ref(),
                    "--no-textconv".as_ref(),
                    "--end-of-options".as_ref(),
                    from.as_str().as_ref(),
                    to.as_str().as_ref(),
                ],
                &[],
                None,
                LISTING_CAP,
            )
            .await?
            .checked()?;
        parse_raw(&output.stdout)
    }

    /// The entries of `base..candidate` as the path rules of 11.3 read them
    /// (VAL-5f): for each path of [`GitCli::diff`], whether each side is a
    /// file or a link, with the link's target.
    pub(crate) async fn integrity_entries(
        &self,
        host_git: &Path,
        base: &Oid,
        candidate: &Oid,
    ) -> Result<Vec<Entry>, Error> {
        let changes = self.diff(host_git, base, candidate).await?;
        let mut entries = Vec::with_capacity(changes.len());
        for change in changes {
            entries.push(Entry {
                path: change.path.as_bytes().to_vec(),
                base: self.blob(host_git, change.old.as_ref()).await?,
                candidate: self.blob(host_git, change.new.as_ref()).await?,
            });
        }
        Ok(entries)
    }

    /// What a side is to the path rules: a file, or a link with its target.
    async fn blob(&self, host_git: &Path, side: Option<&Side>) -> Result<Option<Blob>, Error> {
        let Some(side) = side else {
            return Ok(None);
        };
        match side.mode {
            Mode::Regular | Mode::Executable => Ok(Some(Blob::File)),
            Mode::Link => {
                let dir = option("--git-dir=", host_git);
                let args: [&OsStr; 4] = [
                    dir.as_os_str(),
                    "cat-file".as_ref(),
                    "blob".as_ref(),
                    side.object.as_str().as_ref(),
                ];
                let target = self.raw(&args, &[], None, LISTING_CAP).await?.checked()?;
                Ok(Some(Blob::Link {
                    target: target.stdout,
                }))
            }
            Mode::Gitlink => Err(Error::Output {
                command: "git diff-tree".to_owned(),
                reason: "a submodule entry, which the path rules do not read".to_owned(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, parse_raw};

    #[test]
    fn a_raw_diff_is_read_with_both_sides_of_each_path() {
        let a = "a".repeat(40);
        let z = "0".repeat(40);
        let output = format!(
            ":000000 120000 {z} {a} A\0.tool\0:100644 000000 {a} {z} D\0tab\there\0\
             :120000 100644 {a} {a} T\0notes.md\0:160000 100755 {a} {a} T\0sub\0"
        );
        let changes = parse_raw(output.as_bytes()).unwrap();
        assert_eq!(changes.len(), 4);
        assert_eq!(changes[0].path.as_bytes(), b".tool");
        assert!(changes[0].old.is_none());
        assert_eq!(changes[0].new.as_ref().unwrap().mode, Mode::Link);
        assert_eq!(changes[1].path.as_bytes(), b"tab\there");
        assert_eq!(changes[1].old.as_ref().unwrap().mode, Mode::Regular);
        assert!(changes[1].new.is_none());
        assert_eq!(changes[2].old.as_ref().unwrap().mode, Mode::Link);
        assert_eq!(changes[2].new.as_ref().unwrap().mode, Mode::Regular);
        assert_eq!(changes[3].old.as_ref().unwrap().mode, Mode::Gitlink);
        assert_eq!(changes[3].new.as_ref().unwrap().mode, Mode::Executable);
        assert!(parse_raw(b"").unwrap().is_empty());
    }

    #[test]
    fn a_raw_diff_that_it_does_not_read_is_an_error() {
        let a = "a".repeat(40);
        for output in [
            format!(":100644 100644 {a} {a} M\0"),
            format!(":100644 {a} {a} M\0path\0"),
            format!(":040000 100644 {a} {a} M\0path\0"),
            format!(":100644 100644 {a} ABC M\0path\0"),
        ] {
            assert!(parse_raw(output.as_bytes()).is_err(), "{output:?}");
        }
    }
}
