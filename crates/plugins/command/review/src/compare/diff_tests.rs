use pretty_assertions::assert_eq;

use super::*;

fn bytes(text: &str) -> Content {
    Content::Bytes(text.as_bytes().to_vec())
}

fn file(path: &str, before: Content, after: Content) -> File {
    File {
        path: path.to_owned(),
        renamed_from: None,
        before,
        after,
        special: false,
    }
}

#[test]
fn a_modified_file_holds_both_sides_whole() {
    let diff = concat!(
        "diff --git a/src/lib.rs b/src/lib.rs\n",
        "index 83db48f84ec878fbfb30b46d16630e944e34f205..bf3c3a6a7e1ab0d4d1d2a5b4a2c5e0d6c8f0e1a2 \
         100644\n",
        "--- a/src/lib.rs\n",
        "+++ b/src/lib.rs\n",
        "@@ -1,3 +1,4 @@ fn main()\n",
        " one\n",
        "-two\n",
        "+TWO\n",
        "+two and a half\n",
        " three\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![file(
            "src/lib.rs",
            bytes("one\ntwo\nthree\n"),
            bytes("one\nTWO\ntwo and a half\nthree\n"),
        )])
    );
}

#[test]
fn an_added_file_has_no_before_and_a_deleted_one_no_after() {
    let diff = concat!(
        "diff --git a/added.txt b/added.txt\n",
        "new file mode 100644\n",
        "index 0000000..5626abf\n",
        "--- /dev/null\n",
        "+++ b/added.txt\n",
        "@@ -0,0 +1 @@\n",
        "+one\n",
        "diff --git a/gone.txt b/gone.txt\n",
        "deleted file mode 100644\n",
        "index 5626abf..0000000\n",
        "--- a/gone.txt\n",
        "+++ /dev/null\n",
        "@@ -1,2 +0,0 @@\n",
        "-one\n",
        "-two\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![
            file("added.txt", Content::Absent, bytes("one\n")),
            file("gone.txt", bytes("one\ntwo\n"), Content::Absent),
        ])
    );
}

/// Git prints no hunk for an empty file, and no `---` line to name it.
#[test]
fn an_empty_file_added_or_deleted_is_empty_on_its_one_side() {
    let diff = concat!(
        "diff --git a/empty new b/empty new\n",
        "new file mode 100644\n",
        "index 0000000..e69de29\n",
        "diff --git a/empty-gone b/empty-gone\n",
        "deleted file mode 100644\n",
        "index e69de29..0000000\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![
            file("empty new", Content::Absent, bytes("")),
            file("empty-gone", bytes(""), Content::Absent),
        ])
    );
}

#[test]
fn a_change_of_mode_alone_leaves_the_content_as_it_is() {
    let diff = concat!(
        "diff --git a/run.sh b/run.sh\n",
        "old mode 100644\n",
        "new mode 100755\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![file("run.sh", Content::Unchanged, Content::Unchanged)])
    );
}

#[test]
fn a_binary_file_is_known_by_the_hash_the_diff_names() {
    let diff = concat!(
        "diff --git a/logo.png b/logo.png\n",
        "index 1b2c3d4..5e6f7a8 100644\n",
        "Binary files a/logo.png and b/logo.png differ\n",
        "diff --git a/new.png b/new.png\n",
        "new file mode 100644\n",
        "index 0000000..5e6f7a8\n",
        "Binary files /dev/null and b/new.png differ\n",
        "diff --git a/old.png b/old.png\n",
        "deleted file mode 100644\n",
        "index 1b2c3d4..0000000\n",
        "Binary files a/old.png and /dev/null differ\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![
            file(
                "logo.png",
                Content::Binary("1b2c3d4".to_owned()),
                Content::Binary(String::new())
            ),
            file("new.png", Content::Absent, Content::Binary(String::new())),
            file(
                "old.png",
                Content::Binary("1b2c3d4".to_owned()),
                Content::Absent
            ),
        ])
    );
}

#[test]
fn a_rename_without_edits_prints_no_content() {
    let diff = concat!(
        "diff --git a/src/old name.rs b/src/new name.rs\n",
        "similarity index 100%\n",
        "rename from src/old name.rs\n",
        "rename to src/new name.rs\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![File {
            renamed_from: Some("src/old name.rs".to_owned()),
            ..file("src/new name.rs", Content::Unchanged, Content::Unchanged)
        }])
    );
}

#[test]
fn a_rename_with_edits_holds_both_sides_under_the_new_path() {
    let diff = concat!(
        "diff --git a/old.rs b/new.rs\n",
        "similarity index 66%\n",
        "rename from old.rs\n",
        "rename to new.rs\n",
        "index 1b2c3d4..5e6f7a8 100644\n",
        "--- a/old.rs\n",
        "+++ b/new.rs\n",
        "@@ -1,2 +1,2 @@\n",
        " one\n",
        "-two\n",
        "+TWO\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![File {
            renamed_from: Some("old.rs".to_owned()),
            ..file("new.rs", bytes("one\ntwo\n"), bytes("one\nTWO\n"))
        }])
    );
}

/// A copy is a new file: the file it was copied from is still there.
#[test]
fn a_copy_is_an_added_file() {
    let diff = concat!(
        "diff --git a/old.rs b/copy.rs\n",
        "similarity index 100%\n",
        "copy from old.rs\n",
        "copy to copy.rs\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![file("copy.rs", Content::Absent, Content::Unchanged)])
    );
}

/// Git quotes a path holding a tab, a quote, or, by default, a byte above
/// ASCII, and escapes those in C's way.
#[test]
fn a_quoted_path_is_unquoted_wherever_the_diff_names_it() {
    let diff = concat!(
        "diff --git \"a/caf\\303\\251 \\\"x\\\"\\t.md\" \"b/caf\\303\\251 \\\"x\\\"\\t.md\"\n",
        "index 1b2c3d4..5e6f7a8 100644\n",
        "--- \"a/caf\\303\\251 \\\"x\\\"\\t.md\"\n",
        "+++ \"b/caf\\303\\251 \\\"x\\\"\\t.md\"\n",
        "@@ -1 +1 @@\n",
        "-one\n",
        "+ONE\n",
        "diff --git \"a/na\\303\\257ve.bin\" \"b/na\\303\\257ve.bin\"\n",
        "new file mode 100644\n",
        "index 0000000..e69de29\n",
        "diff --git \"a/\\303\\240.md\" \"b/\\303\\242.md\"\n",
        "similarity index 100%\n",
        "rename from \"\\303\\240.md\"\n",
        "rename to \"\\303\\242.md\"\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![
            file("café \"x\"\t.md", bytes("one\n"), bytes("ONE\n")),
            file("naïve.bin", Content::Absent, bytes("")),
            File {
                renamed_from: Some("à.md".to_owned()),
                ..file("â.md", Content::Unchanged, Content::Unchanged)
            },
        ])
    );
}

/// Git ends a `---` line naming a path with a space in a tab, which is not part
/// of the path.
#[test]
fn a_path_with_a_space_ends_at_the_tab_after_it() {
    let diff = concat!(
        "diff --git a/my notes.md b/my notes.md\n",
        "index 1b2c3d4..5e6f7a8 100644\n",
        "--- a/my notes.md\t\n",
        "+++ b/my notes.md\t\n",
        "@@ -1 +1 @@\n",
        "-one\n",
        "+ONE\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![file("my notes.md", bytes("one\n"), bytes("ONE\n"))])
    );
}

#[test]
fn a_side_without_a_final_newline_ends_without_one() {
    let diff = concat!(
        "diff --git a/a.txt b/a.txt\n",
        "--- a/a.txt\n",
        "+++ b/a.txt\n",
        "@@ -1,2 +1,2 @@\n",
        " one\n",
        "-two\n",
        "\\ No newline at end of file\n",
        "+TWO\n",
        "diff --git a/b.txt b/b.txt\n",
        "--- a/b.txt\n",
        "+++ b/b.txt\n",
        "@@ -1,2 +1,2 @@\n",
        "-one\n",
        "+ONE\n",
        " two\n",
        "\\ No newline at end of file\n",
        "diff --git a/c.txt b/c.txt\n",
        "--- a/c.txt\n",
        "+++ b/c.txt\n",
        "@@ -1 +1 @@\n",
        "-one\n",
        "+ONE\n",
        "\\ No newline at end of file\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![
            file("a.txt", bytes("one\ntwo"), bytes("one\nTWO\n")),
            file("b.txt", bytes("one\ntwo"), bytes("ONE\ntwo")),
            file("c.txt", bytes("one\n"), bytes("ONE")),
        ])
    );
}

/// A line ends at `\n`, so the `\r` of a `\r\n` line ending is content.
#[test]
fn a_carriage_return_stays_in_the_line_it_ends() {
    let diff = concat!(
        "diff --git a/a.txt b/a.txt\n",
        "--- a/a.txt\n",
        "+++ b/a.txt\n",
        "@@ -1,2 +1,2 @@\n",
        " one\r\n",
        "-two\r\n",
        "+TWO\r\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![file(
            "a.txt",
            bytes("one\r\ntwo\r\n"),
            bytes("one\r\nTWO\r\n")
        )])
    );
}

/// A hunk's lines are counted, so a removed line reading `-- a/x` is not the
/// `---` line of another file.
#[test]
fn content_that_reads_as_a_header_is_content() {
    let diff = concat!(
        "diff --git a/a.txt b/a.txt\n",
        "--- a/a.txt\n",
        "+++ b/a.txt\n",
        "@@ -1,3 +1,3 @@\n",
        "--- a/x\n",
        "+++ b/x\n",
        " diff --git a/y b/y\n",
        " @@ -1 +1 @@\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![file(
            "a.txt",
            bytes("-- a/x\ndiff --git a/y b/y\n@@ -1 +1 @@\n"),
            bytes("++ b/x\ndiff --git a/y b/y\n@@ -1 +1 @@\n")
        )])
    );
}

#[test]
fn content_that_is_not_utf8_is_kept_as_bytes() {
    let mut diff =
        b"diff --git a/latin.txt b/latin.txt\n--- a/latin.txt\n+++ b/latin.txt\n".to_vec();
    diff.extend_from_slice(b"@@ -1 +1 @@\n-caf\xe9\n+CAF\xc9\n");

    assert_eq!(
        parse(&diff),
        Ok(vec![file(
            "latin.txt",
            Content::Bytes(b"caf\xe9\n".to_vec()),
            Content::Bytes(b"CAF\xc9\n".to_vec())
        )])
    );
}

/// The diff has to print every line of a changed file: with fewer context lines
/// than the file has, it prints a file in several hunks, or from a line below
/// the first.
#[test]
fn a_file_printed_in_part_is_refused() {
    let two_hunks = concat!(
        "diff --git a/long.txt b/long.txt\n",
        "--- a/long.txt\n",
        "+++ b/long.txt\n",
        "@@ -1,2 +1,2 @@\n",
        "-one\n",
        "+ONE\n",
        " two\n",
        "@@ -40,2 +40,2 @@\n",
        " forty\n",
        "-forty-one\n",
        "+FORTY-ONE\n",
    );
    let from_line_five = concat!(
        "diff --git a/long.txt b/long.txt\n",
        "--- a/long.txt\n",
        "+++ b/long.txt\n",
        "@@ -5,2 +5,2 @@\n",
        " five\n",
        "-six\n",
        "+SIX\n",
    );

    assert_eq!(
        parse(two_hunks.as_bytes()),
        Err(ParseError::Partial("long.txt".to_owned()))
    );
    assert_eq!(
        parse(from_line_five.as_bytes()),
        Err(ParseError::Partial("long.txt".to_owned()))
    );
}

#[test]
fn a_hunk_shorter_than_it_counts_is_refused() {
    let diff = concat!(
        "diff --git a/a.txt b/a.txt\n",
        "--- a/a.txt\n",
        "+++ b/a.txt\n",
        "@@ -1,3 +1,3 @@\n",
        " one\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Err(ParseError::Malformed(
            "hunk for `a.txt` does not match its declared line counts".to_owned()
        ))
    );
}

/// Git prints a file that became a symbolic link as deleted, then as added.
#[test]
fn a_file_that_became_a_symbolic_link_is_one_file() {
    let diff = concat!(
        "diff --git a/link b/link\n",
        "deleted file mode 100644\n",
        "index 5626abf..0000000\n",
        "--- a/link\n",
        "+++ /dev/null\n",
        "@@ -1 +0,0 @@\n",
        "-one\n",
        "diff --git a/link b/link\n",
        "new file mode 120000\n",
        "index 0000000..1de5659\n",
        "--- /dev/null\n",
        "+++ b/link\n",
        "@@ -0,0 +1 @@\n",
        "+target.txt\n",
        "\\ No newline at end of file\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![File {
            special: true,
            ..file("link", bytes("one\n"), bytes("target.txt"))
        }])
    );
}

/// Output from `jj diff --git --context=1000000` (jj 0.45.1) covering edited,
/// added, deleted, renamed, empty, and binary files.
///
/// Matches git diff format with shorter index hashes and no `similarity index`
/// line on renames.
#[test]
fn parses_jj_git_format_diff() {
    let diff = concat!(
        "diff --git a/empty b/empty\n",
        "new file mode 100644\n",
        "index 0000000000..e69de29bb2\n",
        "diff --git a/gone.rs b/gone.rs\n",
        "deleted file mode 100644\n",
        "index 286c5f5776..0000000000\n",
        "--- a/gone.rs\n",
        "+++ /dev/null\n",
        "@@ -1,1 +0,0 @@\n",
        "-gone\n",
        "diff --git a/lib.rs b/lib.rs\n",
        "index 814f4a4229..879de50b9a 100644\n",
        "--- a/lib.rs\n",
        "+++ b/lib.rs\n",
        "@@ -1,2 +1,2 @@\n",
        " one\n",
        "-two\n",
        "+TWO\n",
        "diff --git a/logo.bin b/logo.bin\n",
        "index f971a5e28b..f8e616ee3a 100644\n",
        "Binary files a/logo.bin and b/logo.bin differ\n",
        "diff --git a/old.rs b/moved.rs\n",
        "rename from old.rs\n",
        "rename to moved.rs\n",
        "diff --git a/new.rs b/new.rs\n",
        "new file mode 100644\n",
        "index 0000000000..3e757656cf\n",
        "--- /dev/null\n",
        "+++ b/new.rs\n",
        "@@ -0,0 +1,1 @@\n",
        "+new\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![
            file("empty", Content::Absent, bytes("")),
            file("gone.rs", bytes("gone\n"), Content::Absent),
            file("lib.rs", bytes("one\ntwo\n"), bytes("one\nTWO\n")),
            file(
                "logo.bin",
                Content::Binary("f971a5e28b".to_owned()),
                Content::Binary(String::new())
            ),
            File {
                renamed_from: Some("old.rs".to_owned()),
                ..file("moved.rs", Content::Unchanged, Content::Unchanged)
            },
            file("new.rs", Content::Absent, bytes("new\n")),
        ])
    );
}

/// Output from macOS `diff -ruN -U 1000000` comparing two directories.
///
/// Paths are followed by a tab and timestamp and prefixed with the compared
/// directory name (stripped like git's `a/` and `b/`).
/// Files present in only one directory appear empty on the other side, and
/// binary files appear without a `diff` command header.
#[test]
fn parses_unified_recursive_diff() {
    let diff = concat!(
        "Binary files base/logo.bin and work/logo.bin differ\n",
        "diff -ruN -U 1000000 base/my notes.md work/my notes.md\n",
        "--- base/my notes.md\t2027-01-01 14:32:03\n",
        "+++ work/my notes.md\t2027-01-01 14:32:03\n",
        "@@ -1 +1 @@\n",
        "-b\n",
        "+a\n",
        "\\ No newline at end of file\n",
        "diff -ruN -U 1000000 base/src/emptied.rs work/src/emptied.rs\n",
        "--- base/src/emptied.rs\t2027-01-01 14:32:03\n",
        "+++ work/src/emptied.rs\t2027-01-01 14:32:03\n",
        "@@ -1 +0,0 @@\n",
        "-was\n",
        "diff -ruN -U 1000000 base/src/gone.rs work/src/gone.rs\n",
        "--- base/src/gone.rs\t2027-01-01 14:32:03\n",
        "+++ work/src/gone.rs\t1970-01-01 01:00:00\n",
        "@@ -1 +0,0 @@\n",
        "-gone\n",
        "diff -ruN -U 1000000 base/src/lib.rs work/src/lib.rs\n",
        "--- base/src/lib.rs\t2027-01-01 14:32:03\n",
        "+++ work/src/lib.rs\t2027-01-01 14:32:03\n",
        "@@ -1,2 +1,2 @@\n",
        " one\n",
        "-two\n",
        "+TWO\n",
        "diff -ruN -U 1000000 base/src/new.rs work/src/new.rs\n",
        "--- base/src/new.rs\t1970-01-01 01:00:00\n",
        "+++ work/src/new.rs\t2027-01-01 14:32:03\n",
        "@@ -0,0 +1 @@\n",
        "+new\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![
            file(
                "logo.bin",
                Content::Binary(String::new()),
                Content::Binary(String::new())
            ),
            file("my notes.md", bytes("b\n"), bytes("a")),
            file("src/emptied.rs", bytes("was\n"), Content::Absent),
            file("src/gone.rs", bytes("gone\n"), Content::Absent),
            file("src/lib.rs", bytes("one\ntwo\n"), bytes("one\nTWO\n")),
            file("src/new.rs", Content::Absent, bytes("new\n")),
        ])
    );
}

/// `diff -r` prints one line for each binary file that differs, with no `diff`
/// line before it, so two such files follow each other directly.
#[test]
fn consecutive_binary_lines_are_separate_files() {
    let diff = concat!(
        "Binary files base/a.png and work/a.png differ\n",
        "Binary files base/b.png and work/b.png differ\n",
        "diff -ruN -U 1000000 base/c.txt work/c.txt\n",
        "--- base/c.txt\t2027-01-01 14:32:03\n",
        "+++ work/c.txt\t2027-01-01 14:32:03\n",
        "@@ -1 +1 @@\n",
        "-one\n",
        "+ONE\n",
    );
    let binary = || Content::Binary(String::new());

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![
            file("a.png", binary(), binary()),
            file("b.png", binary(), binary()),
            file("c.txt", bytes("one\n"), bytes("ONE\n")),
        ])
    );
}

/// `diff -u` of two files prints no `diff` line: the section opens at `---`.
#[test]
fn a_diff_of_two_files_opens_at_its_first_header() {
    let diff = concat!(
        "--- a/notes.md\t2027-01-01 13:47:30\n",
        "+++ b/notes.md\t2027-01-01 13:47:30\n",
        "@@ -1 +1 @@\n",
        "-one\n",
        "+ONE\n",
        "--- a/other.md\t2027-01-01 13:47:30\n",
        "+++ b/other.md\t2027-01-01 13:47:30\n",
        "@@ -1 +1 @@\n",
        "-two\n",
        "+TWO\n",
    );

    assert_eq!(
        parse(diff.as_bytes()),
        Ok(vec![
            file("notes.md", bytes("one\n"), bytes("ONE\n")),
            file("other.md", bytes("two\n"), bytes("TWO\n")),
        ])
    );
}

/// Without `-N`, `diff -r` emits `Only in ...` lines without file content.
#[test]
fn a_file_listed_without_its_content_is_refused() {
    let diff = "Only in work/src: new.rs\n";

    assert_eq!(
        parse(diff.as_bytes()),
        Err(ParseError::Malformed(
            "file listed without content (`Only in work/src: new.rs`); pass `-N` to `diff`"
                .to_owned()
        ))
    );
}

#[test]
fn an_empty_diff_changes_no_file() {
    assert_eq!(parse(b""), Ok(vec![]));
}
