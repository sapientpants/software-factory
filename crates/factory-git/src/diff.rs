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

    /// The bytes of the changed lines of each of `changes`, the paths in
    /// which `to` differs from `from` as [`GitCli::diff`] lists them: the
    /// added and the removed lines of the host's diff (VAL-5a), each with
    /// the character that marks it and with its line end (VAL-14c). The
    /// patch is read as git writes it and none of it is kept, so a diff of
    /// any size is counted.
    pub(crate) async fn changed_bytes(
        &self,
        host_git: &Path,
        from: &Oid,
        to: &Oid,
        changes: &[Change],
    ) -> Result<BTreeMap<Vec<u8>, u64>, Error> {
        let dir = option("--git-dir=", absolute(host_git)?);
        let attributes = option("--attr-source=", EMPTY_TREE);
        let mut counter = PatchBytes::default();
        self.streamed(
            &[
                dir.as_os_str(),
                attributes.as_os_str(),
                "diff-tree".as_ref(),
                "-r".as_ref(),
                "-p".as_ref(),
                "--unified=0".as_ref(),
                "--no-color".as_ref(),
                "--no-renames".as_ref(),
                "--no-ext-diff".as_ref(),
                "--no-textconv".as_ref(),
                "--end-of-options".as_ref(),
                from.as_str().as_ref(),
                to.as_str().as_ref(),
            ],
            |chunk| counter.feed(chunk),
        )
        .await?;
        let unread = |reason| Error::Output {
            command: "git diff-tree -p".to_owned(),
            reason,
        };
        let blocks = counter.finish().map_err(unread)?;
        bytes_of_changes(changes, &blocks).map_err(unread)
    }

    /// The unified diff of `to` from `from`, two commits of `host_git`, as
    /// VAL-5a makes the host's diff: no rename detected, no filter, no
    /// attribute of the trees applied. It is the diff that the reviewer is
    /// given in `handoff/diff.patch` (10.2), capped at [`LISTING_CAP`].
    pub(crate) async fn patch(
        &self,
        host_git: &Path,
        from: &Oid,
        to: &Oid,
    ) -> Result<Vec<u8>, Error> {
        let dir = option("--git-dir=", absolute(host_git)?);
        let attributes = option("--attr-source=", EMPTY_TREE);
        let output = self
            .raw(
                &[
                    dir.as_os_str(),
                    attributes.as_os_str(),
                    "diff-tree".as_ref(),
                    "-r".as_ref(),
                    "-p".as_ref(),
                    "--no-color".as_ref(),
                    "--full-index".as_ref(),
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
        let mut bytes = self
            .changed_bytes(host_git, base, candidate, &changes)
            .await?;
        let mut entries = Vec::with_capacity(changes.len());
        for change in changes {
            let path = change.path.as_bytes().to_vec();
            entries.push(Entry {
                base: self.blob(host_git, change.old.as_ref()).await?,
                candidate: self.blob(host_git, change.new.as_ref()).await?,
                base_attributes: base_attributes.remove(&path).unwrap_or_default(),
                candidate_attributes: candidate_attributes.remove(&path).unwrap_or_default(),
                lines: lines.remove(&path).unwrap_or_default(),
                bytes: bytes.remove(&path).unwrap_or_default(),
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

/// Whether a change from `old` to `new` is one of kind, which git's patch
/// writes as a removal and an addition, two blocks for one path: a file, a
/// link and a submodule entry are each a kind, whatever a file's mode.
fn kind_changes(old: Mode, new: Mode) -> bool {
    let file = |mode| matches!(mode, Mode::Regular | Mode::Executable);
    !(old == new || file(old) && file(new))
}

/// The bytes of each of `changes` from `blocks`, the bytes of each block of
/// the patch in the order that git wrote them, which is that of the raw
/// diff: one block for each path, and two for a path whose kind changed.
pub(crate) fn bytes_of_changes(
    changes: &[Change],
    blocks: &[u64],
) -> Result<BTreeMap<Vec<u8>, u64>, String> {
    let mut bytes = BTreeMap::new();
    let mut blocks = blocks.iter();
    for change in changes {
        let count = match (&change.old, &change.new) {
            (Some(old), Some(new)) if kind_changes(old.mode, new.mode) => 2,
            _ => 1,
        };
        let mut sum = 0_u64;
        for _ in 0..count {
            let block = blocks
                .next()
                .ok_or("the patch holds fewer blocks than the diff holds paths")?;
            sum = sum.saturating_add(*block);
        }
        bytes.insert(change.path.as_bytes().to_vec(), sum);
    }
    if blocks.next().is_some() {
        return Err("the patch holds more blocks than the diff holds paths".to_owned());
    }
    Ok(bytes)
}

/// How many bytes of a line [`PatchBytes`] keeps: enough for a header of a
/// hunk, whose numbers are each at most 20 digits.
const LINE_HEAD: usize = 128;

/// Where [`PatchBytes`] stands in the patch.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum InPatch {
    /// Before the first block, or among the header lines of a block.
    #[default]
    Header,
    /// In a hunk, with the old and the new lines that it has still to name.
    Hunk { old: u64, new: u64 },
}

/// A count of the bytes of the changed lines of each block of a patch of
/// `diff-tree -p` (VAL-14c), read in chunks as git writes it. A block
/// starts at a line `diff --git `; the lines of a hunk are counted by the
/// numbers of its header, so that a line of content is never read as a
/// header. An added or a removed line counts its mark, its text and its
/// line end, and a line that `\` follows has none.
#[derive(Debug, Default)]
pub(crate) struct PatchBytes {
    blocks: Vec<u64>,
    state: InPatch,
    /// The first bytes of the line being read, and its length so far.
    head: Vec<u8>,
    length: u64,
    /// Whether the last line ended was an added or a removed line.
    counted: bool,
    error: Option<String>,
}

impl PatchBytes {
    /// Reads `chunk`, the next bytes of the patch.
    pub(crate) fn feed(&mut self, mut chunk: &[u8]) {
        while !chunk.is_empty() {
            let (part, ended) = match chunk.iter().position(|byte| *byte == b'\n') {
                Some(at) => (&chunk[..at], true),
                None => (chunk, false),
            };
            let room = LINE_HEAD.saturating_sub(self.head.len());
            self.head
                .extend_from_slice(part.get(..room).unwrap_or(part));
            self.length = self
                .length
                .saturating_add(u64::try_from(part.len()).unwrap_or(u64::MAX));
            chunk = &chunk[part.len()..];
            if ended {
                chunk = &chunk[1..];
                self.line();
            }
        }
    }

    /// The bytes of each block, in the order of the patch.
    pub(crate) fn finish(mut self) -> Result<Vec<u64>, String> {
        // A last line without a line end; its first byte is kept.
        if !self.head.is_empty() {
            self.line();
        }
        if let Some(error) = self.error {
            return Err(error);
        }
        if self.state != InPatch::Header {
            return Err("the patch ends inside a hunk".to_owned());
        }
        Ok(self.blocks)
    }

    /// Reads the line that just ended.
    fn line(&mut self) {
        let head = std::mem::take(&mut self.head);
        // With its line end.
        let length = std::mem::take(&mut self.length).saturating_add(1);
        if self.error.is_some() {
            return;
        }
        let first = head.first().copied();
        // `\ No newline at end of file`: the line before it has no line end.
        if first == Some(b'\\') {
            if self.counted
                && let Some(block) = self.blocks.last_mut()
            {
                *block = block.saturating_sub(1);
            }
            self.counted = false;
            return;
        }
        self.counted = false;
        match self.state {
            InPatch::Hunk { old, new } => {
                let (old, new) = match first {
                    Some(b'-') if old > 0 => (old - 1, new),
                    Some(b'+') if new > 0 => (old, new - 1),
                    Some(b' ') if old > 0 && new > 0 => (old - 1, new - 1),
                    _ => {
                        self.error =
                            Some("a line of a hunk that its header does not count".to_owned());
                        return;
                    }
                };
                if first != Some(b' ')
                    && let Some(block) = self.blocks.last_mut()
                {
                    *block = block.saturating_add(length);
                    self.counted = true;
                }
                self.state = if old == 0 && new == 0 {
                    InPatch::Header
                } else {
                    InPatch::Hunk { old, new }
                };
            }
            InPatch::Header => {
                if head.starts_with(b"diff --git ") {
                    self.blocks.push(0);
                } else if head.starts_with(b"@@ ") {
                    match hunk_counts(&head) {
                        Some((0, 0)) => {}
                        Some((old, new)) if !self.blocks.is_empty() => {
                            self.state = InPatch::Hunk { old, new };
                        }
                        _ => self.error = Some("a header of a hunk that is not read".to_owned()),
                    }
                }
            }
        }
    }
}

/// The old and the new count of lines of a header of a hunk,
/// `@@ -<start>[,<count>] +<start>[,<count>] @@`; a count left out is 1.
fn hunk_counts(head: &[u8]) -> Option<(u64, u64)> {
    let text = std::str::from_utf8(head.strip_prefix(b"@@ ")?).ok()?;
    let mut parts = text.split(' ');
    let count = |part: Option<&str>, sign: char| -> Option<u64> {
        let range = part?.strip_prefix(sign)?;
        match range.split_once(',') {
            Some((start, count)) => {
                start.parse::<u64>().ok()?;
                count.parse().ok()
            }
            None => range.parse::<u64>().ok().map(|_| 1),
        }
    };
    let old = count(parts.next(), '-')?;
    let new = count(parts.next(), '+')?;
    (parts.next()? == "@@").then_some((old, new))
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

    use super::{Mode, PatchBytes, hunk_counts, parse_attributes, parse_numstat, parse_raw};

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

    /// A patch as `diff-tree -p --unified=0` writes it: a change, a block
    /// with no hunk, and an addition whose last line has no line end.
    const PATCH: &[u8] = b"diff --git a/a b/a\nindex 1..2 100644\n--- a/a\n+++ b/a\n\
        @@ -2 +2,2 @@ fn x\n-two\n+2\n+++ not a header\n\
        diff --git a/m b/m\nold mode 100644\nnew mode 100755\n\
        diff --git a/t b/t\nnew file mode 100644\n--- /dev/null\n+++ b/t\n\
        @@ -0,0 +1 @@\n+end\n\\ No newline at end of file\n";

    #[test]
    fn a_patch_is_counted_by_block_whatever_its_chunks() {
        let whole = {
            let mut counter = PatchBytes::default();
            counter.feed(PATCH);
            counter.finish().unwrap()
        };
        assert_eq!(whole, [5 + 3 + 17, 0, 4]);
        for size in [1, 2, 7, 64] {
            let mut counter = PatchBytes::default();
            for chunk in PATCH.chunks(size) {
                counter.feed(chunk);
            }
            assert_eq!(counter.finish().unwrap(), whole, "{size}");
        }
    }

    #[test]
    fn a_patch_that_its_hunks_do_not_count_is_an_error() {
        for patch in [
            &b"diff --git a/a b/a\n@@ -1 +1 @@\n-x\n"[..],
            b"diff --git a/a b/a\n@@ -x +1 @@\n",
            b"@@ -1 +1 @@\n-x\n+y\n",
        ] {
            let mut counter = PatchBytes::default();
            counter.feed(patch);
            assert!(
                counter.finish().is_err(),
                "{}",
                String::from_utf8_lossy(patch)
            );
        }
    }

    /// Context lines count no byte and are counted against both sides; a
    /// hunk that names no line holds none; a last line without a line end
    /// is read.
    #[test]
    fn a_hunk_is_read_by_its_counts() {
        let mut counter = PatchBytes::default();
        counter.feed(
            b"diff --git a/a b/a\n@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n\
              diff --git a/z b/z\n@@ -0,0 +0,0 @@\n\
              diff --git a/e b/e\n@@ -0,0 +1 @@\n+end",
        );
        assert_eq!(counter.finish().unwrap(), [3 + 3, 0, 5]);
    }

    #[test]
    fn a_line_beyond_the_counts_of_its_hunk_is_an_error() {
        for patch in [
            &b"diff --git a/a b/a\n@@ -1 +2 @@\n-x\n-y\n"[..],
            b"diff --git a/a b/a\n@@ -2 +1 @@\n+x\n+y\n",
            b"diff --git a/a b/a\n@@ -0,0 +1 @@\n x\n",
            b"diff --git a/a b/a\n@@ -1 +0,0 @@\n x\n",
        ] {
            let mut counter = PatchBytes::default();
            counter.feed(patch);
            assert!(
                counter.finish().is_err(),
                "{}",
                String::from_utf8_lossy(patch)
            );
        }
    }

    #[test]
    fn the_header_of_a_hunk_gives_its_counts() {
        assert_eq!(hunk_counts(b"@@ -1,2 +3,4 @@"), Some((2, 4)));
        assert_eq!(hunk_counts(b"@@ -1 +3 @@ fn x"), Some((1, 1)));
        assert_eq!(hunk_counts(b"@@ -0,0 +1 @@"), Some((0, 1)));
        assert_eq!(hunk_counts(b"@@ -1,2 +3,4"), None);
        assert_eq!(hunk_counts(b"@@ +1 -1 @@"), None);
    }
}
