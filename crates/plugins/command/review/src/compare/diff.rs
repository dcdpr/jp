//! Parser for git and unified diffs into per-file before/after content.
//!
//! [`parse`] handles output from `git diff`, `jj diff --git`, `hg diff --git`,
//! and unified `diff -u` (whose sections open at `---` without a `diff --git`
//! header).
//! Each changed file must be emitted with full file context in a single hunk
//! starting at line 1; multi-hunk or mid-file diffs return
//! [`ParseError::Partial`].
//!
//! Paths on `---`, `+++`, and `diff --git` lines have their leading directory
//! component stripped (matching `patch -p1`, such as `a/` and `b/`).
//! Paths on `rename from` and `rename to` lines have no prefix directory.
//!
//! File content is kept as raw bytes to support non-UTF-8 files, and lines
//! split on `\n` alone so `\r` bytes in CRLF files are preserved.

use std::str;

/// File entry parsed from a diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct File {
    /// Post-change path (or pre-change path for a deleted file), with any
    /// leading diff prefix directory stripped.
    pub path: String,

    /// Pre-change path when the diff reports a rename.
    pub renamed_from: Option<String>,

    pub before: Content,
    pub after: Content,

    /// Whether the entry is a symlink or submodule after the change (mode
    /// `120000` or `160000`), so no regular file is read from the working tree.
    pub special: bool,
}

/// Content state for one side of a file in a diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Content {
    /// File does not exist on this side.
    Absent,

    /// Raw file bytes reconstructed from the diff hunk.
    Bytes(Vec<u8>),

    /// Diff omitted file content because the change left bytes untouched (pure
    /// rename or mode change).
    Unchanged,

    /// Binary file, carrying the diff-reported hash or an empty string if none
    /// was reported.
    Binary(String),
}

/// Reason a diff could not be parsed into full-file changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ParseError {
    /// Diff only emitted partial context for the file at this path.
    Partial(String),

    /// Diff output violated the expected format.
    Malformed(String),
}

/// File path parsed from a `---` or `+++` header line.
#[derive(Debug, Clone, PartialEq, Eq)]
enum HeaderPath {
    /// `/dev/null` (absent file).
    Null,
    Path(String),
}

/// Metadata lines parsed from a file section before its hunks.
#[derive(Debug, Default)]
struct Header {
    /// Remainder of the `diff --git ` header line, if present.
    git: Option<Vec<u8>>,
    old: Option<HeaderPath>,
    new: Option<HeaderPath>,
    rename_from: Option<String>,
    rename_to: Option<String>,
    copied: bool,
    new_file: bool,
    deleted: bool,

    /// Remainder of the `Binary files ` line, if present.
    binary: Option<Vec<u8>>,

    /// Pre-change object hash from the `index <old>..<new>` line.
    old_id: String,

    /// Post-change file mode bytes.
    mode: Vec<u8>,
}

/// Parsed unified diff hunk with declared ranges and reconstructed side bytes.
#[derive(Debug, Default)]
struct Hunk {
    old_start: usize,
    old_count: usize,
    new_start: usize,
    new_count: usize,
    old: Vec<u8>,
    new: Vec<u8>,
}

/// Parse `diff` into changed files in output order.
///
/// Merges consecutive delete-then-add sections for the same path (which git
/// emits for type changes, such as regular file to symlink) into one [`File`].
pub(super) fn parse(diff: &[u8]) -> Result<Vec<File>, ParseError> {
    let mut lines: Vec<&[u8]> = diff.split(|byte| *byte == b'\n').collect();
    if lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }

    let mut files: Vec<File> = vec![];
    let mut index = 0;
    while let Some(line) = lines.get(index) {
        if line.starts_with(b"Only in ") {
            return Err(ParseError::Malformed(format!(
                "file listed without content (`{}`); pass `-N` to `diff`",
                String::from_utf8_lossy(line)
            )));
        }
        if !starts_section(&lines, index) {
            index += 1;
            continue;
        }

        let (file, next) = parse_section(&lines, index)?;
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

/// Return `true` if `lines[index]` opens a new file section (`diff `, `Binary
/// files `, or a `--- ` line followed by `+++ `).
fn starts_section(lines: &[&[u8]], index: usize) -> bool {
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

/// Parse one file section starting at `start`, returning the [`File`] and the
/// next line index.
fn parse_section(lines: &[&[u8]], start: usize) -> Result<(File, usize), ParseError> {
    let (header, mut index) = parse_header(lines, start)?;
    let path = header.resolve_path()?;

    let mut hunks = vec![];
    while lines
        .get(index)
        .is_some_and(|line| line.starts_with(b"@@ "))
    {
        let (hunk, next) = parse_hunk(lines, index, &path)?;
        hunks.push(hunk);
        index = next;
    }

    let (before, after) = header.resolve_sides(&path, hunks)?;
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

/// Parse header lines starting at `start` up to the first hunk or next section,
/// returning the [`Header`] and the next line index.
fn parse_header(lines: &[&[u8]], start: usize) -> Result<(Header, usize), ParseError> {
    let mut header = Header::default();
    let mut index = start;
    if let Some(command) = lines[start].strip_prefix(b"diff ") {
        header.git = command.strip_prefix(b"--git ").map(<[u8]>::to_vec);
        index += 1;
    }

    while let Some(line) = lines.get(index) {
        if header.ends_before(lines, index) {
            break;
        }
        // Git diff headers may include unrecognized extended header lines before `---`.
        if !header.parse_line(line)? && header.git.is_none() {
            break;
        }
        index += 1;
        if header.is_standalone_binary() {
            break;
        }
    }

    Ok((header, index))
}

/// Recognized prefixes for diff header lines.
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
    /// Return `true` if `lines[index]` follows the header: it opens a hunk or
    /// the next file section.
    fn ends_before(&self, lines: &[&[u8]], index: usize) -> bool {
        let line = lines[index];
        let named = self.old.is_some() && self.new.is_some();

        line.starts_with(b"@@ ")
            || line.starts_with(b"diff ")
            || (named && starts_section(lines, index))
    }

    /// Return `true` if the header is a `Binary files` line outside a git
    /// section, which is a whole file section: `diff -r` prints one such line
    /// per binary file, with nothing before or after it.
    fn is_standalone_binary(&self) -> bool {
        self.git.is_none() && self.binary.is_some()
    }

    /// Parse a single header line, returning `false` if the line does not match
    /// any recognized header prefix.
    fn parse_line(&mut self, line: &[u8]) -> Result<bool, ParseError> {
        let keyed = HEADER_KEYS
            .iter()
            .find_map(|key| Some((*key, line.strip_prefix(key.as_bytes())?)));
        let Some((key, rest)) = keyed else {
            return Ok(false);
        };
        if !self.parse_path_line(key, rest)? {
            self.parse_metadata_line(key, rest);
        }

        Ok(true)
    }

    /// Parse a path-bearing header line, returning `false` for non-path keys.
    fn parse_path_line(&mut self, key: &str, rest: &[u8]) -> Result<bool, ParseError> {
        match key {
            "--- " => self.old = Some(parse_header_path(rest)?),
            "+++ " => self.new = Some(parse_header_path(rest)?),
            "rename from " => self.rename_from = Some(parse_path(rest)?),
            "rename to " | "copy to " => self.rename_to = Some(parse_path(rest)?),
            _ => return Ok(false),
        }

        Ok(true)
    }

    /// Record non-path metadata from a header line.
    ///
    /// Ignores `old mode` and similarity percentages because they do not affect
    /// content reconstruction.
    fn parse_metadata_line(&mut self, key: &str, rest: &[u8]) {
        match key {
            "copy from " => self.copied = true,
            "new file mode " => {
                self.new_file = true;
                self.mode = rest.to_vec();
            }
            "deleted file mode " => self.deleted = true,
            "new mode " => self.mode = rest.to_vec(),
            "index " => self.parse_index(rest),
            "Binary files " => self.binary = Some(rest.to_vec()),
            "GIT binary patch" => self.binary = Some(vec![]),
            _ => {}
        }
    }

    /// Parse an `index <old>..<new> [mode]` line, recording the pre-change hash
    /// and optional file mode.
    fn parse_index(&mut self, rest: &[u8]) {
        let mut words = rest.split(|byte| *byte == b' ');
        let ids = words.next().unwrap_or_default();
        let old = ids.split(|byte| *byte == b'.').next().unwrap_or_default();
        self.old_id = String::from_utf8_lossy(old).into_owned();
        if let Some(mode) = words.next() {
            self.mode = mode.to_vec();
        }
    }

    /// Resolve the post-change path (or pre-change path for a deleted file).
    fn resolve_path(&self) -> Result<String, ParseError> {
        let side = |named: &Option<HeaderPath>| match named {
            Some(HeaderPath::Path(path)) => Some(path.clone()),
            Some(HeaderPath::Null) | None => None,
        };
        let listed = || match (&self.git, &self.binary) {
            (Some(names), _) => parse_git_diff_path(names),
            (None, Some(names)) => parse_binary_diff_path(names),
            (None, None) => None,
        };

        self.rename_to
            .clone()
            .or_else(|| side(&self.new))
            .or_else(|| side(&self.old))
            .or_else(listed)
            .ok_or_else(|| ParseError::Malformed("missing file path in diff header".to_owned()))
    }

    /// Reconstruct before/after [`Content`] for `path` from parsed `hunks` or
    /// header metadata.
    fn resolve_sides(
        &self,
        path: &str,
        mut hunks: Vec<Hunk>,
    ) -> Result<(Content, Content), ParseError> {
        if self.binary.is_some() {
            let before = Content::Binary(self.old_id.clone());
            return Ok(self.mask_absent_sides(before, Content::Binary(String::new())));
        }
        if hunks.len() > 1 {
            return Err(ParseError::Partial(path.to_owned()));
        }
        let Some(hunk) = hunks.pop() else {
            return Ok(self.sides_without_hunks());
        };
        if !hunk.starts_at_beginning() {
            return Err(ParseError::Partial(path.to_owned()));
        }

        // Plain `diff -N` formats absent files as 0-line ranges without `/dev/null`.
        let plain = self.git.is_none();
        let side = |count: usize, lines: Vec<u8>| {
            if plain && count == 0 {
                Content::Absent
            } else {
                Content::Bytes(lines)
            }
        };

        Ok(self.mask_absent_sides(
            side(hunk.old_count, hunk.old),
            side(hunk.new_count, hunk.new),
        ))
    }

    /// Return `true` if the file was newly created or copied.
    fn is_added(&self) -> bool {
        self.new_file || self.copied || self.old == Some(HeaderPath::Null)
    }

    /// Return `true` if the file was deleted.
    fn is_deleted(&self) -> bool {
        self.deleted || self.new == Some(HeaderPath::Null)
    }

    /// Replace `before` or `after` with [`Content::Absent`] when header
    /// metadata indicates the file does not exist on that side.
    fn mask_absent_sides(&self, before: Content, after: Content) -> (Content, Content) {
        (
            if self.is_added() {
                Content::Absent
            } else {
                before
            },
            if self.is_deleted() {
                Content::Absent
            } else {
                after
            },
        )
    }

    /// Infer before/after content for a section with no hunks: empty bytes for
    /// added or deleted empty files, or [`Content::Unchanged`] otherwise.
    fn sides_without_hunks(&self) -> (Content, Content) {
        let empty = |is: bool| {
            if is {
                Content::Bytes(vec![])
            } else {
                Content::Unchanged
            }
        };

        self.mask_absent_sides(
            empty(self.is_deleted()),
            empty(self.is_added() && !self.copied),
        )
    }
}

impl Hunk {
    /// Return `true` if both sides start at line 1 (or line 0 with 0 lines).
    fn starts_at_beginning(&self) -> bool {
        let starts = |start: usize, count: usize| start == 1 || (start == 0 && count == 0);

        starts(self.old_start, self.old_count) && starts(self.new_start, self.new_count)
    }
}

/// Parse the hunk starting at the `@@` header at `lines[start]`, returning the
/// [`Hunk`] and the next line index.
fn parse_hunk(lines: &[&[u8]], start: usize, path: &str) -> Result<(Hunk, usize), ParseError> {
    let malformed = || {
        ParseError::Malformed(format!(
            "hunk for `{path}` does not match its declared line counts"
        ))
    };
    let mut hunk = parse_hunk_header(lines[start]).ok_or_else(malformed)?;
    let (mut old_left, mut new_left) = (hunk.old_count, hunk.new_count);
    let mut last = b' ';
    let mut index = start + 1;

    while old_left > 0 || new_left > 0 {
        let line = lines.get(index).ok_or_else(malformed)?;
        index += 1;
        // Empty context lines may omit their leading space prefix.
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
            b'\\' => hunk.strip_trailing_newline(last),
            _ => return Err(malformed()),
        }
        if kind != b'\\' {
            last = kind;
        }
    }
    if lines.get(index).is_some_and(|line| line.starts_with(b"\\")) {
        hunk.strip_trailing_newline(last);
        index += 1;
    }

    Ok((hunk, index))
}

impl Hunk {
    /// Remove the trailing `\n` from the side(s) matching `last` when followed
    /// by a `\ No newline at end of file` marker.
    fn strip_trailing_newline(&mut self, last: u8) {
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

/// Parse an `@@ -old_start,old_count +new_start,new_count @@` header line.
fn parse_hunk_header(line: &[u8]) -> Option<Hunk> {
    let text = str::from_utf8(line).ok()?;
    let mut words = text.strip_prefix("@@ ")?.split(' ');
    let (old_start, old_count) = parse_hunk_range(words.next()?.strip_prefix('-')?)?;
    let (new_start, new_count) = parse_hunk_range(words.next()?.strip_prefix('+')?)?;

    Some(Hunk {
        old_start,
        old_count,
        new_start,
        new_count,
        ..Hunk::default()
    })
}

/// Parse a hunk range (`start,count` or `start` for a 1-line range).
fn parse_hunk_range(text: &str) -> Option<(usize, usize)> {
    match text.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

/// Parse the path after `--- ` or `+++ `, stripping any trailing tab/timestamp
/// and leading prefix directory.
fn parse_header_path(rest: &[u8]) -> Result<HeaderPath, ParseError> {
    let path = if rest.starts_with(b"\"") {
        unquote_path(rest)?.0
    } else {
        let end = rest
            .iter()
            .position(|byte| *byte == b'\t')
            .unwrap_or(rest.len());
        decode_utf8_path(&rest[..end])?
    };
    if path == "/dev/null" {
        return Ok(HeaderPath::Null);
    }

    Ok(HeaderPath::Path(strip_prefix_dir(&path).to_owned()))
}

/// Parse a whole-line path (quoted or raw), as used on `rename from` / `rename
/// to` lines.
fn parse_path(rest: &[u8]) -> Result<String, ParseError> {
    if rest.starts_with(b"\"") {
        return Ok(unquote_path(rest)?.0);
    }

    decode_utf8_path(rest)
}

/// Strip the leading prefix directory component (`a/`, `b/`, or a `diff -r`
/// directory name), matching `patch -p1`.
fn strip_prefix_dir(path: &str) -> &str {
    path.split_once('/').map_or(path, |(_, rest)| rest)
}

/// Extract the path from a `diff --git a/P b/P` line where both sides refer to
/// the same path.
fn parse_git_diff_path(names: &[u8]) -> Option<String> {
    if names.contains(&b'"') {
        let (first, rest) = parse_path_token(names)?;
        let (second, _) = parse_path_token(rest.strip_prefix(b" ")?)?;
        return (strip_prefix_dir(&first) == strip_prefix_dir(&second))
            .then(|| strip_prefix_dir(&second).to_owned());
    }

    let text = str::from_utf8(names).ok()?;
    text.match_indices(' ').find_map(|(index, _)| {
        let (old, new) = (
            strip_prefix_dir(&text[..index]),
            strip_prefix_dir(&text[index + 1..]),
        );
        (old == new).then(|| new.to_owned())
    })
}

/// Extract the path from a `Binary files A and B differ` line (`B`, or `A` when
/// `B` is `/dev/null`).
fn parse_binary_diff_path(names: &[u8]) -> Option<String> {
    const AND: &str = " and ";

    let text = str::from_utf8(names).ok()?.strip_suffix(" differ")?;
    let split = |(index, _): (usize, &str)| (&text[..index], &text[index + AND.len()..]);
    let same = text
        .match_indices(AND)
        .map(split)
        .find(|(old, new)| strip_prefix_dir(old) == strip_prefix_dir(new));
    let (old, new) = same.or_else(|| text.rmatch_indices(AND).next().map(split))?;
    let path = if new == "/dev/null" { old } else { new };

    Some(strip_prefix_dir(path).to_owned())
}

/// Parse the leading path token (quoted or space-delimited) and return it with
/// the remaining bytes.
fn parse_path_token(text: &[u8]) -> Option<(String, &[u8])> {
    if text.starts_with(b"\"") {
        let (path, end) = unquote_path(text).ok()?;
        return Some((path, &text[end..]));
    }

    let end = text
        .iter()
        .position(|byte| *byte == b' ')
        .unwrap_or(text.len());
    Some((decode_utf8_path(&text[..end]).ok()?, &text[end..]))
}

/// Unquote a C-quoted path as emitted by git, returning the decoded path and
/// the byte offset immediately after the closing quote.
///
/// Supports `\"`, `\\`, standard single-letter control escapes, and 3-digit
/// octal byte escapes.
pub(super) fn unquote_path(text: &[u8]) -> Result<(String, usize), ParseError> {
    let malformed = || {
        ParseError::Malformed(format!(
            "malformed quoted path `{}`",
            String::from_utf8_lossy(text)
        ))
    };
    let mut bytes = vec![];
    let mut index = 1;
    loop {
        match *text.get(index).ok_or_else(malformed)? {
            b'"' => break,
            b'\\' => {
                let (byte, consumed) = parse_escape(&text[index + 1..]).ok_or_else(malformed)?;
                bytes.push(byte);
                index += 1 + consumed;
            }
            byte => {
                bytes.push(byte);
                index += 1;
            }
        }
    }

    Ok((decode_utf8_path(&bytes)?, index + 1))
}

const OCTAL_DIGITS: usize = 3;
const OCTAL_RADIX: u32 = 8;

/// Decode a single escape sequence following `\`, returning the decoded byte
/// and the number of input bytes consumed.
fn parse_escape(text: &[u8]) -> Option<(u8, usize)> {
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
            return Some((u8::from_str_radix(digits, OCTAL_RADIX).ok()?, OCTAL_DIGITS));
        }
        _ => return None,
    };

    Some((byte, 1))
}

/// Decode `bytes` as a UTF-8 path string.
fn decode_utf8_path(bytes: &[u8]) -> Result<String, ParseError> {
    String::from_utf8(bytes.to_vec()).map_err(|_| {
        ParseError::Malformed(format!(
            "non-UTF-8 path `{}`",
            String::from_utf8_lossy(bytes)
        ))
    })
}

#[cfg(test)]
#[path = "diff_tests.rs"]
mod tests;
