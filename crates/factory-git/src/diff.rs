//! The host's diff of two trees (SPEC VAL-5a): against bare `host.git`, with
//! no work tree, no external diff, no textconv, no in-tree attribute, and no
//! rename or copy detected. A file that moved is a deletion at its old path
//! and an addition at its new one, whatever the configuration of `host.git`
//! says (P-40).

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;

use factory_core::integrity::{ATTRIBUTES, Attributes, Blob, Entry, State};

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
        let output = self.diff_tree(host_git, from, to, "--raw").await?;
        parse_raw(&output)
    }

    /// The changed lines of each path in which `to` differs from `from`:
    /// its added and its removed lines in the host's diff (VAL-5a), as
    /// `diff-tree --numstat` counts them. A path whose blob is binary on
    /// either side by content has none.
    pub(crate) async fn changed_lines(
        &self,
        host_git: &Path,
        from: &Oid,
        to: &Oid,
    ) -> Result<BTreeMap<Vec<u8>, u64>, Error> {
        let output = self.diff_tree(host_git, from, to, "--numstat").await?;
        parse_numstat(&output)
    }

    /// The output of `diff-tree` in `format` for the paths in which `to`
    /// differs from `from`, made as VAL-5a says.
    async fn diff_tree(
        &self,
        host_git: &Path,
        from: &Oid,
        to: &Oid,
        format: &str,
    ) -> Result<Vec<u8>, Error> {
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
                    format.as_ref(),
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
        Ok(output.stdout)
    }

    /// The entries of `base..candidate` as the rules of 11.3 read them
    /// (VAL-5f, VAL-5i): for each path of [`GitCli::diff`], whether each side
    /// is a file, binary or text, or a link with its target, the attributes
    /// that each of the two trees gives the path, and its changed lines,
    /// which the size budget counts.
    pub(crate) async fn integrity_entries(
        &self,
        host_git: &Path,
        base: &Oid,
        candidate: &Oid,
    ) -> Result<Vec<Entry>, Error> {
        let changes = self.diff(host_git, base, candidate).await?;
        let paths: Vec<&[u8]> = changes
            .iter()
            .map(|change| change.path.as_bytes())
            .collect();
        let mut base_attributes = self.attributes(host_git, base, &paths).await?;
        let mut candidate_attributes = self.attributes(host_git, candidate, &paths).await?;
        let mut lines = self.changed_lines(host_git, base, candidate).await?;
        let mut entries = Vec::with_capacity(changes.len());
        for change in changes {
            let path = change.path.as_bytes().to_vec();
            entries.push(Entry {
                base: self.blob(host_git, change.old.as_ref()).await?,
                candidate: self.blob(host_git, change.new.as_ref()).await?,
                base_attributes: base_attributes.remove(&path).unwrap_or_default(),
                candidate_attributes: candidate_attributes.remove(&path).unwrap_or_default(),
                lines: lines.remove(&path).unwrap_or_default(),
                path,
            });
        }
        Ok(entries)
    }

    /// The attributes of [`ATTRIBUTES`] that the tree of `commit` gives each
    /// of `paths`, read in bare `host_git` from that tree with
    /// `check-attr --source`, and from no work tree (VAL-5a). A path that the
    /// tree does not hold is given what its `.gitattributes` files say of its
    /// name. Besides the tree, git reads only `info/attributes` of
    /// `host_git`, which the host never writes; the environment of every
    /// command shuts out the system and the global file.
    async fn attributes(
        &self,
        host_git: &Path,
        commit: &Oid,
        paths: &[&[u8]],
    ) -> Result<BTreeMap<Vec<u8>, Attributes>, Error> {
        let mut attributes: BTreeMap<Vec<u8>, Attributes> = BTreeMap::new();
        if paths.is_empty() {
            return Ok(attributes);
        }
        let dir = option("--git-dir=", absolute(host_git)?);
        let source = option("--source=", commit.as_str());
        let mut args: Vec<&OsStr> = vec![
            dir.as_os_str(),
            "check-attr".as_ref(),
            source.as_os_str(),
            "-z".as_ref(),
            "--stdin".as_ref(),
        ];
        args.extend(ATTRIBUTES.iter().map(|name| OsStr::new(*name)));
        let mut stdin = Vec::new();
        for path in paths {
            stdin.extend_from_slice(path);
            stdin.push(0);
        }
        let output = self
            .raw(&args, &[], Some(&stdin), LISTING_CAP)
            .await?
            .checked()?;
        for (path, name, state) in parse_attributes(&output.stdout)? {
            if let Some(state) = state {
                attributes.entry(path).or_default().insert(name, state);
            }
        }
        Ok(attributes)
    }

    /// What a side is to the path rules: a file, binary or text, or a link
    /// with its target.
    async fn blob(&self, host_git: &Path, side: Option<&Side>) -> Result<Option<Blob>, Error> {
        let Some(side) = side else {
            return Ok(None);
        };
        match side.mode {
            Mode::Regular | Mode::Executable => Ok(Some(Blob::File {
                object: side.object.as_str().to_owned(),
                binary: self.is_binary(host_git, &side.object).await?,
            })),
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

    /// Whether git's content detection takes the blob `object` for binary
    /// (VAL-5a): a NUL in its first [`FIRST_FEW_BYTES`], as `buffer_is_binary`
    /// of git's diff reads it. No attribute and no name is read. Git takes a
    /// blob above `core.bigFileThreshold`, 512 MiB, for binary too, and
    /// capture admits no file of that size (9.4).
    async fn is_binary(&self, host_git: &Path, object: &Oid) -> Result<bool, Error> {
        let dir = option("--git-dir=", absolute(host_git)?);
        let args: [&OsStr; 4] = [
            dir.as_os_str(),
            "cat-file".as_ref(),
            "blob".as_ref(),
            object.as_str().as_ref(),
        ];
        // The first bytes are kept and the rest read and discarded, so the
        // cap is no failure here.
        let output = self
            .raw(&args, &[], None, FIRST_FEW_BYTES)
            .await?
            .succeeded()?;
        Ok(output.stdout.contains(&0))
    }
}

/// The output of `diff-tree -z --numstat` without renames: the added
/// lines, the removed lines and the path of each entry, `-` for both counts
/// where a side is binary, which counts no line.
pub(crate) fn parse_numstat(bytes: &[u8]) -> Result<BTreeMap<Vec<u8>, u64>, Error> {
    let unread = || Error::Output {
        command: "git diff-tree --numstat".to_owned(),
        reason: "a record that is no count of lines".to_owned(),
    };
    let body = bytes.strip_suffix(b"\0").unwrap_or(bytes);
    let mut lines = BTreeMap::new();
    if body.is_empty() {
        return Ok(lines);
    }
    for record in body.split(|byte| *byte == 0) {
        let mut fields = record.splitn(3, |byte| *byte == b'\t');
        let (Some(added), Some(removed), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            return Err(unread());
        };
        let count = |field: &[u8]| -> Result<Option<u64>, Error> {
            if field == b"-" {
                return Ok(None);
            }
            std::str::from_utf8(field)
                .ok()
                .and_then(|text| text.parse().ok())
                .map(Some)
                .ok_or_else(unread)
        };
        let changed = match (count(added)?, count(removed)?) {
            (Some(added), Some(removed)) => added.saturating_add(removed),
            (None, None) => 0,
            _ => return Err(unread()),
        };
        lines.insert(path.to_vec(), changed);
    }
    Ok(lines)
}

/// How many bytes of a blob git's content detection reads (VAL-5a).
const FIRST_FEW_BYTES: usize = 8_000;

/// One attribute of one path as `check-attr -z` reports it.
type Reported = (Vec<u8>, String, Option<State>);

/// The output of `check-attr -z`: a path, an attribute and its state for
/// each record, the state `None` where it is `unspecified`.
pub(crate) fn parse_attributes(bytes: &[u8]) -> Result<Vec<Reported>, Error> {
    let unread = |reason: &str| Error::Output {
        command: "git check-attr".to_owned(),
        reason: reason.to_owned(),
    };
    let body = bytes.strip_suffix(b"\0").unwrap_or(bytes);
    if body.is_empty() {
        return Ok(Vec::new());
    }
    let fields: Vec<&[u8]> = body.split(|byte| *byte == 0).collect();
    let mut reported = Vec::with_capacity(fields.len() / 3);
    for record in fields.chunks(3) {
        let [path, name, info] = record else {
            return Err(unread(
                "a record that is not a path, an attribute and a state",
            ));
        };
        let name = std::str::from_utf8(name)
            .ok()
            .filter(|name| ATTRIBUTES.contains(name))
            .ok_or_else(|| unread("an attribute that it was not asked for"))?;
        let state = match *info {
            b"unspecified" => None,
            b"set" => Some(State::Set),
            b"unset" => Some(State::Unset),
            value => Some(State::Value(value.to_vec())),
        };
        reported.push((path.to_vec(), name.to_owned(), state));
    }
    Ok(reported)
}

#[cfg(test)]
mod tests {
    use factory_core::integrity::State;

    use super::{Mode, parse_attributes, parse_numstat, parse_raw};

    #[test]
    fn the_attributes_of_check_attr_are_read_with_their_states() {
        let output = b"a b\0diff\0unset\0a b\0filter\0lfs\0c\0binary\0set\0c\0merge\0unspecified\0";
        let reported = parse_attributes(output).unwrap();
        assert_eq!(
            reported,
            [
                (b"a b".to_vec(), "diff".to_owned(), Some(State::Unset)),
                (
                    b"a b".to_vec(),
                    "filter".to_owned(),
                    Some(State::Value(b"lfs".to_vec()))
                ),
                (b"c".to_vec(), "binary".to_owned(), Some(State::Set)),
                (b"c".to_vec(), "merge".to_owned(), None),
            ]
        );
        assert!(parse_attributes(b"").unwrap().is_empty());
        for output in [&b"a\0diff\0"[..], b"a\0text\0set\0"] {
            assert!(parse_attributes(output).is_err(), "{output:?}");
        }
    }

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

    #[test]
    fn a_numstat_is_read_with_the_lines_of_each_path() {
        let lines = parse_numstat(b"3\t1\ta b\x00-\t-\tx.bin\x000\t0\tm\x00").unwrap();
        assert_eq!(
            lines.into_iter().collect::<Vec<_>>(),
            [
                (b"a b".to_vec(), 4),
                (b"m".to_vec(), 0),
                (b"x.bin".to_vec(), 0)
            ]
        );
        assert!(parse_numstat(b"").unwrap().is_empty());
        for output in [&b"1\t2\0"[..], b"a\t1\tp\0", b"-\t1\tp\0"] {
            assert!(parse_numstat(output).is_err(), "{output:?}");
        }
    }
}
