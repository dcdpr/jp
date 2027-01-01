//! Reading a diff in git's format into the files it changes, each with the
//! content it had before and has after.
//!
//! [`parse`] reads what `git diff`, `jj diff --git`, and `hg diff --git` print,
//! and the unified format of `diff -u`, whose sections open at `---` with no
//! `diff --git` line before it.
//! The diff has to carry every line of a changed file as context, so a file's
//! one hunk holds both sides of it whole; a file in several hunks, or in one
//! that starts below line 1, is refused as [`Unread::Partial`].
//!
//! Each path in a `---`, `+++`, or `diff --git` line sits under one directory,
//! which is stripped, as `patch -p1` strips it: git's `a/` and `b/`, or the two
//! directories `diff -r` compared.
//! A `rename from` or `rename to` line names its path without one.
//!
//! Content is read as bytes, because a diff can carry text in any encoding, and
//! a line ends at `\n` alone, so a `\r` before it stays part of the line.

use std::str;

/// A file a diff changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct File {
    /// The file's path after the change, or before it for a deleted file,
    /// without the `a/` or `b/` the diff puts before it.
    pub path: String,

    /// The path the file had before the change, when the diff says it was
    /// renamed.
    pub renamed_from: Option<String>,

    pub before: Content,
    pub after: Content,

    /// Whether the file is a symbolic link or a submodule after the change, so
    /// the working tree holds no regular file to read in its place.
    pub special: bool,
}

/// One side of a file in a diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Content {
    /// No file on this side.
    Absent,

    /// The file's content, as the diff prints it.
    Bytes(Vec<u8>),

    /// The diff prints no content, because the change leaves it as it is: a
    /// rename without edits, or a change of mode.
    Unchanged,

    /// A file the diff calls binary, with the hash the diff identifies its
    /// content by, which is empty when the diff names none.
    Binary(String),
}

/// Why a diff couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Unread {
    /// The diff shows only part of the file at this path.
    Partial(String),

    /// The diff isn't in a format [`parse`] reads, for the reason given.
    Malformed(String),
}

/// The name a `---` or `+++` line gives one side of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Named {
    /// `/dev/null`: no file on this side.
    Null,
    Path(String),
}

/// What the lines of a file's section say before its hunks.
#[derive(Debug, Default)]
struct Header {
    /// What follows `diff --git ` on the section's first line.
    git: Option<Vec<u8>>,
    old: Option<Named>,
    new: Option<Named>,
    rename_from: Option<String>,
    rename_to: Option<String>,
    copied: bool,
    new_file: bool,
    deleted: bool,

    /// What follows `Binary files ` on the line calling the file binary.
    binary: Option<Vec<u8>>,

    /// The hash before `..` on the `index` line.
    old_id: String,

    /// The file's mode after the change.
    mode: Vec<u8>,
}

/// One hunk: the line each side starts at, and the lines of each side.
#[derive(Debug, Default)]
struct Hunk {
    old_start: usize,
    old_count: usize,
    new_start: usize,
    new_count: usize,
    old: Vec<u8>,
    new: Vec<u8>,
}

/// The files `diff` changes, in the order it lists them.
///
/// A path the diff lists as deleted and then as added, as git does when a file
/// becomes a symbolic link, is one file.
pub(super) fn parse(diff: &[u8]) -> Result<Vec<File>, Unread> {
    let mut lines: Vec<&[u8]> = diff.split(|byte| *byte == b'\n').collect();
    if lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }

    let mut files: Vec<File> = vec![];
    let mut index = 0;
    while let Some(line) = lines.get(index) {
        if line.starts_with(b"Only in ") {
            return Err(Unread::Malformed(format!(
                "it lists a file without its content, `{}`; `diff` prints it with `-N`",
                String::from_utf8_lossy(line)
            )));
        }
        if !opens_section(&lines, index) {
            index += 1;
            continue;
        }

        let (file, next) = section(&lines, index)?;
        match files.last_mut() {
            Some(last)
                if last.path == file.path
                    && last.after == Content::Absent
                    && file.before == Content::Absent =>
            {
                last.after = file.after;
                last.special = file.special;
            }
            _ => files.push(file),
        }
        index = next;
    }

    Ok(files)
}

/// Whether the line at `index` opens a file's section: a `diff` command line, a
/// `---` line with its `+++` line after it, or a line calling a file binary.
fn opens_section(lines: &[&[u8]], index: usize) -> bool {
    let line = lines[index];
    let paired = || {
        lines
            .get(index + 1)
            .is_some_and(|next| next.starts_with(b"+++ "))
    };

    line.starts_with(b"diff ")
        || line.starts_with(b"Binary files ")
        || (line.starts_with(b"--- ") && paired())
}

/// Read the section opening at `start`, returning its file and the index of the
/// line after it.
fn section(lines: &[&[u8]], start: usize) -> Result<(File, usize), Unread> {
    let (header, mut index) = header(lines, start)?;
    let path = header.path()?;

    let mut hunks = vec![];
    while lines
        .get(index)
        .is_some_and(|line| line.starts_with(b"@@ "))
    {
        let (hunk, next) = hunk(lines, index, &path)?;
        hunks.push(hunk);
        index = next;
    }

    let (before, after) = header.sides(&path, hunks)?;
    let renamed_from = header.rename_from.filter(|from| *from != path);
    let special = header.mode.starts_with(b"12") || header.mode.starts_with(b"16");

    Ok((
        File {
            path,
            renamed_from,
            before,
            after,
            special,
        },
        index,
    ))
}

/// Read the lines of the section opening at `start` up to its first hunk,
/// returning what they say and the index of the line after them.
fn header(lines: &[&[u8]], start: usize) -> Result<(Header, usize), Unread> {
    let mut header = Header::default();
    let mut index = start;
    if let Some(command) = lines[start].strip_prefix(b"diff ") {
        header.git = command.strip_prefix(b"--git ").map(<[u8]>::to_vec);
        index += 1;
    }

    while let Some(line) = lines.get(index) {
        let named = header.old.is_some() && header.new.is_some();
        if line.starts_with(b"@@ ")
            || line.starts_with(b"diff ")
            || (named && opens_section(lines, index))
        {
            break;
        }
        // A section git opens may hold lines this doesn't know, before its
        // `---` line.
        if !header.read(line)? && header.git.is_none() {
            break;
        }
        index += 1;
    }

    Ok((header, index))
}

/// What a line of a header can open with, each up to where its value starts.
const HEADER_KEYS: &[&str] = &[
    "--- ",
    "+++ ",
    "rename from ",
    "rename to ",
    "copy from ",
    "copy to ",
    "new file mode ",
    "deleted file mode ",
    "old mode ",
    "new mode ",
    "similarity index ",
    "dissimilarity index ",
    "index ",
    "Binary files ",
    "GIT binary patch",
];

impl Header {
    /// Read one line of the header, returning `false` for a line that isn't
    /// part of one.
    fn read(&mut self, line: &[u8]) -> Result<bool, Unread> {
        let keyed = HEADER_KEYS
            .iter()
            .find_map(|key| Some((*key, line.strip_prefix(key.as_bytes())?)));
        let Some((key, rest)) = keyed else {
            return Ok(false);
        };
        if !self.read_path(key, rest)? {
            self.read_change(key, rest);
        }

        Ok(true)
    }

    /// Read the value `rest` of a line opening with `key` that names a path,
    /// returning `false` for a line that names none.
    fn read_path(&mut self, key: &str, rest: &[u8]) -> Result<bool, Unread> {
        match key {
            "--- " => self.old = Some(side_name(rest)?),
            "+++ " => self.new = Some(side_name(rest)?),
            "rename from " => self.rename_from = Some(name(rest)?),
            "rename to " | "copy to " => self.rename_to = Some(name(rest)?),
            _ => return Ok(false),
        }

        Ok(true)
    }

    /// Read the value `rest` of a line opening with `key` that says how the
    /// file changed.
    ///
    /// The file's mode before the change and how similar its two sides are say
    /// nothing of its content.
    fn read_change(&mut self, key: &str, rest: &[u8]) {
        match key {
            "copy from " => self.copied = true,
            "new file mode " => {
                self.new_file = true;
                self.mode = rest.to_vec();
            }
            "deleted file mode " => self.deleted = true,
            "new mode " => self.mode = rest.to_vec(),
            "index " => self.index(rest),
            "Binary files " => self.binary = Some(rest.to_vec()),
            "GIT binary patch" => self.binary = Some(vec![]),
            _ => {}
        }
    }

    /// Read what follows `index `: `<old>..<new>`, and the file's mode when it
    /// didn't change.
    fn index(&mut self, rest: &[u8]) {
        let mut words = rest.split(|byte| *byte == b' ');
        let ids = words.next().unwrap_or_default();
        let old = ids.split(|byte| *byte == b'.').next().unwrap_or_default();
        self.old_id = String::from_utf8_lossy(old).into_owned();
        if let Some(mode) = words.next() {
            self.mode = mode.to_vec();
        }
    }

    /// The file's path after the change, or before it for a deleted file.
    fn path(&self) -> Result<String, Unread> {
        let side = |named: &Option<Named>| match named {
            Some(Named::Path(path)) => Some(path.clone()),
            Some(Named::Null) | None => None,
        };
        let listed = || match (&self.git, &self.binary) {
            (Some(names), _) => git_path(names),
            (None, Some(names)) => binary_path(names),
            (None, None) => None,
        };

        self.rename_to
            .clone()
            .or_else(|| side(&self.new))
            .or_else(|| side(&self.old))
            .or_else(listed)
            .ok_or_else(|| Unread::Malformed("it names no path for one of its files".to_owned()))
    }

    /// The two sides of the file at `path`, from `hunks` or, without any, from
    /// what the header says of the change.
    fn sides(&self, path: &str, mut hunks: Vec<Hunk>) -> Result<(Content, Content), Unread> {
        if self.binary.is_some() {
            let before = Content::Binary(self.old_id.clone());
            return Ok(self.existing(before, Content::Binary(String::new())));
        }
        if hunks.len() > 1 {
            return Err(Unread::Partial(path.to_owned()));
        }
        let Some(hunk) = hunks.pop() else {
            return Ok(self.unprinted());
        };
        if !hunk.whole() {
            return Err(Unread::Partial(path.to_owned()));
        }

        // `diff -N` prints an absent file as an empty one, without saying so.
        let plain = self.git.is_none();
        let side = |count: usize, lines: Vec<u8>| {
            if plain && count == 0 {
                Content::Absent
            } else {
                Content::Bytes(lines)
            }
        };

        Ok(self.existing(
            side(hunk.old_count, hunk.old),
            side(hunk.new_count, hunk.new),
        ))
    }

    /// Whether the file is new after the change: added, or copied from another.
    fn added(&self) -> bool {
        self.new_file || self.copied || self.old == Some(Named::Null)
    }

    /// Whether the change deletes the file.
    fn gone(&self) -> bool {
        self.deleted || self.new == Some(Named::Null)
    }

    /// `before` and `after`, each absent on the side the header says the file
    /// isn't on.
    fn existing(&self, before: Content, after: Content) -> (Content, Content) {
        (
            if self.added() {
                Content::Absent
            } else {
                before
            },
            if self.gone() { Content::Absent } else { after },
        )
    }

    /// The two sides of a file the diff prints no lines of: an added or deleted
    /// file is empty, and any other holds what it held.
    fn unprinted(&self) -> (Content, Content) {
        let empty = |is: bool| {
            if is {
                Content::Bytes(vec![])
            } else {
                Content::Unchanged
            }
        };

        self.existing(empty(self.gone()), empty(self.added() && !self.copied))
    }
}

impl Hunk {
    /// Whether the hunk starts at the first line of each side, as the one hunk
    /// of a file printed whole does.
    fn whole(&self) -> bool {
        let starts = |start: usize, count: usize| start == 1 || (start == 0 && count == 0);

        starts(self.old_start, self.old_count) && starts(self.new_start, self.new_count)
    }
}

/// Read the hunk whose `@@` line is at `start`, in the diff of the file at
/// `path`, returning it and the index of the line after it.
fn hunk(lines: &[&[u8]], start: usize, path: &str) -> Result<(Hunk, usize), Unread> {
    let malformed =
        || Unread::Malformed(format!("a hunk of {path} doesn't hold the lines it counts"));
    let mut hunk = ranges(lines[start]).ok_or_else(malformed)?;
    let (mut old_left, mut new_left) = (hunk.old_count, hunk.new_count);
    let mut last = b' ';
    let mut index = start + 1;

    while old_left > 0 || new_left > 0 {
        let line = lines.get(index).ok_or_else(malformed)?;
        index += 1;
        // A context line that is empty may come without the space before it.
        let (kind, text) = line
            .split_first()
            .map_or((b' ', &b""[..]), |(kind, text)| (*kind, text));
        match kind {
            b' ' if old_left > 0 && new_left > 0 => {
                push_line(&mut hunk.old, text);
                push_line(&mut hunk.new, text);
                old_left -= 1;
                new_left -= 1;
            }
            b'-' if old_left > 0 => {
                push_line(&mut hunk.old, text);
                old_left -= 1;
            }
            b'+' if new_left > 0 => {
                push_line(&mut hunk.new, text);
                new_left -= 1;
            }
            b'\\' => hunk.unterminate(last),
            _ => return Err(malformed()),
        }
        if kind != b'\\' {
            last = kind;
        }
    }
    if lines.get(index).is_some_and(|line| line.starts_with(b"\\")) {
        hunk.unterminate(last);
        index += 1;
    }

    Ok((hunk, index))
}

impl Hunk {
    /// Take the line ending off the last line of the side a line of kind `last`
    /// is on, which a `\ No newline at end of file` line follows.
    fn unterminate(&mut self, last: u8) {
        if last != b'+' {
            self.old.pop();
        }
        if last != b'-' {
            self.new.pop();
        }
    }
}

fn push_line(side: &mut Vec<u8>, text: &[u8]) {
    side.extend_from_slice(text);
    side.push(b'\n');
}

/// The ranges a hunk's `@@ -1,3 +1,4 @@` line names, with no lines read yet.
fn ranges(line: &[u8]) -> Option<Hunk> {
    let text = str::from_utf8(line).ok()?;
    let mut words = text.strip_prefix("@@ ")?.split(' ');
    let (old_start, old_count) = range(words.next()?.strip_prefix('-')?)?;
    let (new_start, new_count) = range(words.next()?.strip_prefix('+')?)?;

    Some(Hunk {
        old_start,
        old_count,
        new_start,
        new_count,
        ..Hunk::default()
    })
}

/// A hunk range, `12,3`, or `12` for one line: its first line and line count.
fn range(text: &str) -> Option<(usize, usize)> {
    match text.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

/// The name after `--- ` or `+++ `: quoted, or up to the tab that a timestamp
/// or nothing follows, without the directory the diff puts before the path.
fn side_name(rest: &[u8]) -> Result<Named, Unread> {
    let path = if rest.starts_with(b"\"") {
        unquoted(rest)?.0
    } else {
        let end = rest
            .iter()
            .position(|byte| *byte == b'\t')
            .unwrap_or(rest.len());
        utf8(&rest[..end])?
    };
    if path == "/dev/null" {
        return Ok(Named::Null);
    }

    Ok(Named::Path(stripped(&path).to_owned()))
}

/// A path that takes up the rest of a line, as `rename from` gives it: quoted
/// or as it is.
fn name(rest: &[u8]) -> Result<String, Unread> {
    if rest.starts_with(b"\"") {
        return Ok(unquoted(rest)?.0);
    }

    utf8(rest)
}

/// `path` without its first directory: the `a/` or `b/` git puts before a path,
/// or the directory `diff -r` compared.
fn stripped(path: &str) -> &str {
    path.split_once('/').map_or(path, |(_, rest)| rest)
}

/// The path of a file whose section names it only on its `diff --git a/P b/P`
/// line, which `names` is the rest of: the same path twice.
fn git_path(names: &[u8]) -> Option<String> {
    if names.contains(&b'"') {
        let (first, rest) = token(names)?;
        let (second, _) = token(rest.strip_prefix(b" ")?)?;
        return (stripped(&first) == stripped(&second)).then(|| stripped(&second).to_owned());
    }

    let text = str::from_utf8(names).ok()?;
    text.match_indices(' ').find_map(|(index, _)| {
        let (old, new) = (stripped(&text[..index]), stripped(&text[index + 1..]));
        (old == new).then(|| new.to_owned())
    })
}

/// The path of a file named only on its `Binary files A and B differ` line,
/// which `names` is the rest of: `B`, unless it is `/dev/null`.
fn binary_path(names: &[u8]) -> Option<String> {
    const AND: &str = " and ";

    let text = str::from_utf8(names).ok()?.strip_suffix(" differ")?;
    let split = |(index, _): (usize, &str)| (&text[..index], &text[index + AND.len()..]);
    let same = text
        .match_indices(AND)
        .map(split)
        .find(|(old, new)| stripped(old) == stripped(new));
    let (old, new) = same.or_else(|| text.rmatch_indices(AND).next().map(split))?;
    let path = if new == "/dev/null" { old } else { new };

    Some(stripped(path).to_owned())
}

/// The first path in `text`, quoted or up to the next space, and what follows
/// it.
fn token(text: &[u8]) -> Option<(String, &[u8])> {
    if text.starts_with(b"\"") {
        let (path, end) = unquoted(text).ok()?;
        return Some((path, &text[end..]));
    }

    let end = text
        .iter()
        .position(|byte| *byte == b' ')
        .unwrap_or(text.len());
    Some((utf8(&text[..end]).ok()?, &text[end..]))
}

/// The path `text` opens with in quotes, as git quotes a path holding special
/// characters, and the index of the byte after the closing quote.
///
/// Inside the quotes, `\` escapes a quote, a backslash, a control character by
/// its letter, or a byte by three octal digits.
pub(super) fn unquoted(text: &[u8]) -> Result<(String, usize), Unread> {
    let malformed = || {
        Unread::Malformed(format!(
            "it quotes a path it doesn't close or escapes wrongly, `{}`",
            String::from_utf8_lossy(text)
        ))
    };
    let mut bytes = vec![];
    let mut index = 1;
    loop {
        match *text.get(index).ok_or_else(malformed)? {
            b'"' => break,
            b'\\' => {
                let (byte, length) = escaped(&text[index + 1..]).ok_or_else(malformed)?;
                bytes.push(byte);
                index += 1 + length;
            }
            byte => {
                bytes.push(byte);
                index += 1;
            }
        }
    }

    Ok((utf8(&bytes)?, index + 1))
}

/// How many octal digits an escape names a byte by: `\303`.
const OCTAL_DIGITS: usize = 3;

/// The base of the digits an escape names a byte by.
const OCTAL: u32 = 8;

/// The byte the escape opening `text`, after its backslash, stands for, and how
/// many bytes the escape takes.
fn escaped(text: &[u8]) -> Option<(u8, usize)> {
    let byte = match *text.first()? {
        b'a' => b'\x07',
        b'b' => b'\x08',
        b'f' => b'\x0c',
        b'n' => b'\n',
        b'r' => b'\r',
        b't' => b'\t',
        b'v' => b'\x0b',
        quoted @ (b'"' | b'\\') => quoted,
        b'0'..=b'3' => {
            let digits = str::from_utf8(text.get(..OCTAL_DIGITS)?).ok()?;
            return Some((u8::from_str_radix(digits, OCTAL).ok()?, OCTAL_DIGITS));
        }
        _ => return None,
    };

    Some((byte, 1))
}

/// `bytes` as the UTF-8 path they are.
fn utf8(bytes: &[u8]) -> Result<String, Unread> {
    String::from_utf8(bytes.to_vec()).map_err(|_| {
        Unread::Malformed(format!(
            "it names a path that isn't UTF-8, `{}`",
            String::from_utf8_lossy(bytes)
        ))
    })
}

#[cfg(test)]
#[path = "diff_tests.rs"]
mod tests;
