# Track files changed since a base in a review

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=136
- **Label**: type=feature
- **Parent**: T-2ah7rfk

A review currently tracks a fixed file list (`Review::paths`) chosen at
creation.
Files added during a pass never enter the review, deleted files cannot be
included in a new review (`paths::existing`), and a single non-UTF-8 file fails
the entire snapshot (`snapshot::read`).
The base version is captured once at creation from a per-file command.

This ticket adds **comparison** reviews, which review the difference between an
earlier workspace state and the working tree.
The files that differ form the **change set**.
Reviews of explicit file lists continue to work unchanged.

## Where the difference comes from

The engine queries a single comparison interface that returns each changed file
along with its before and after content.
Versions, comments, passes, and the UI only consume that result.
Nothing outside the interface depends on a specific version control system.

The first implementation runs a configured command that prints a diff.
Git, jj, and Mercurial can all emit git diff format, so one parser covers them:

```toml
[plugins.command.review.options]
# The comparison used when none is named.
compare = "branch"

# Files whose content is omitted from messages and collapsed in the browser.
generated = ["**/Cargo.lock", "**/*.snap"]

[plugins.command.review.options.comparisons.branch]
label = "Changes on this branch"
diff = ["git", "diff", "--merge-base", "{base}", "--unified=1000000",
        "--relative", "--find-renames", "--no-ext-diff", "--no-textconv",
        "--no-color", "--default-prefix"]
new_files = ["git", "ls-files", "--others", "--exclude-standard"]
log = ["git", "log", "--format=%B", "{base}..HEAD"]
args = { base = "main" }
```

- **`diff`** is the only required command.
  With full-file context, the diff contains the complete before and after
  content of every changed file, so one command provides the file list, per-file
  status, and both versions.
- **`new_files`** prints paths omitted from the diff, one per line.
  `git diff` does not show untracked files, such as a test that a pass just
  added.
- **`log`** prints the commit messages or change descriptions for the delegate
  (T-2ah8378).
- **`args`** supplies default values for `{name}` placeholders in the commands,
  which the caller can override when starting a review.
  A value cannot be empty or start with `-`, because an assistant can supply one
  and `--output=file` would make git write a file.
- **Commands** run in the review checkout, without a shell.

These command flags were taken from the git and jj documentation and have not
been tested yet.

### Room for built-in support

The configured command comes first.
Built-in support for git, jj, or other VCS tools can follow if needed later, as
a second implementation of the same interface selected in comparison config.
To keep that possible:

- `review.json` stores the comparison name and arguments, with no VCS-specific
  fields such as a commit hash.
- Running commands and parsing the diff stay in the module behind the interface.

Implement only the command-based backend for now, without adding config options
for a second backend.

### Writing the config

Nobody should have to type those options.
`jp review init DIR --vcs git` writes the `branch` and `uncommitted` comparisons
to a file in `DIR`, for the workspace config to extend.
`git` is the only value at first, and without the flag no comparisons are
written.
If built-in git support is added later, the command stays the same and generates
the built-in config instead.

## Reading the diff

- **Insufficient context.** Return an error naming the missing context flag if a
  text file has multiple hunks or does not start at line 1.
  The "after" side must also match the file on disk; on a mismatch, retry the
  command once in case the file changed while the diff ran.
- **Line endings.** Git can print `\n` for a file that has `\r\n` on disk.
  Normalize the "before" side to match the line endings of the file on disk so
  that line-ending differences do not mark every line as changed.
- **Files without diff content.** Handle empty files, mode-only changes, binary
  files, and pure renames (which keep the on-disk content for both sides).
- **Quoted paths.** Unquote paths that git escapes for special characters.
- **Exit status.** `diff` exits with 1 when it finds differences, which is not a
  failure.

## The review

The comparison runs again every time the working tree is recorded, so files join
and leave as the branch changes.

### Per-version file lists

Each version already stores a `files` map, so the review reads its file list
from the version instead of `Review::paths`.
A path omitted from a version was unchanged at that snapshot and uses its
content from the associated base version.

### Joining and leaving

When a file enters the change set, its base content (if any) is added to the
base version.
When a file stops differing from the base, it is removed from the change set
unless it still has comments.

### Moving base

Merging `main` into the branch changes the base content.
Record the updated base as a new version labelled `base`, and record on each
version which base version it compares against.
Comments anchored on base lines carry over to the new base just as regular
comments carry over between versions.

### Binary files

Non-UTF-8 files (such as images) are tracked by content hash so changes are
detected.
They support file-level comments rather than line-anchored comments.
Apply this to explicit file-list reviews as well.

### Renamed files

Track a renamed file as a single entry showing only its edits, rather than a
deletion and an addition.
The diff supplies the old path (`rename from`), the version records it alongside
the new path, and comments on the old path carry over to the new path.

A pass can rename a file in the middle of a review.
Between two versions, two entries refer to the same file if their current paths
match or their base paths match.
A file added on the branch has no base path, so treat it as renamed only when
its content is unchanged, and as deleted and added otherwise.

RFD 136 states that renames are not tracked; that continues to apply to explicit
file-list reviews.

### Working-tree polling

`api::detail` checks every two seconds whether the working tree changed, which
runs the comparison commands for these reviews.
Measure the polling cost on a large branch.

## Not included

The "after" state is always the working tree, because passes edit files in
place.
Comparing two historical revisions would produce a read-only review without
passes; that and commit-by-commit review can be added to the interface later.

## Tasks

- [x] Try the `diff` command on a real branch with untracked, deleted, renamed,
      empty, and binary files before settling the options
- [x] Implement the comparison interface and the command-based backend
- [x] Parse the diff, with tests for each case above and for output from git,
      jj, and `diff`
- [x] Store the comparison config and link each version to its base version
- [x] Read the file list from versions everywhere `Review::paths` is used
- [x] Track binary files by hash and mark generated files
- [x] Test files joining the change set, files leaving with and without
      comments, and a moving base
- [x] Keep existing `review.json` files readable
- [x] Track renames, with tests for pure renames, renames with edits, and
      renames made during a pass, each carrying a comment
- [x] Add `jp review init DIR --vcs git`
- [x] Update RFD 136

## Comments

-----

- **From**: jp
- **Date**: 2027-01-01T13:35:39Z

The engine is implemented.

**Where the parser's test input comes from**

- The git cases run git 2.51.2 against a temporary repository.
- The jj fixture is what `jj diff --git --context=1000000` printed with jj
  0.45.1.
- The `diff -ruN` fixture is what Apple's `diff` printed.

**Polling cost**

Measured on this ticket's own branch against `main`, with git 2.51.2 and a debug
build: 56 files in the change set, 2.1 MB of text, a 1.1 MB diff.

- Starting the review took 520 ms.
- One poll (`Tree::changed`) took 132 to 151 ms, after a first one of 208 ms.
- Of that, `git diff` took 38 ms and `git ls-files` 31 ms; the rest is reading
  the diff, reading the files, and hashing them.

`git diff` refreshes the index when a file's timestamp changed and its content
did not, which takes the index lock for the time of the write.
`--no-optional-locks` does not prevent that: a probe with git 2.51.2 saw the
index rewritten with the flag given.

**Changes to the proposed options**

The `branch` comparison `jp review init DIR --vcs git` writes differs from the
ticket in two flags, both exercised by the tests:

- `--end-of-options` comes before `{base}`, which moves to the end, so git reads
  the value as a revision whatever it holds.
  Without it, a test shows git writing a file for `--output=stolen`.
- `--full-index` is added, so a binary file's base side is identified by its
  full blob hash.

The commands need git 2.41 or later, for `--default-prefix`.

**Findings**

- A plain `diff` has to name each path under one directory, as `patch -p1`
  expects: the parser strips the first component (`a/`, `b/`, or the directory
  `diff -r` compared).
- `diff -ruN` prints an emptied file the same way as a deleted one, so the
  backend reads the working tree to tell them apart.
- `review_comment`, `review_reply`, `review_move`, and `review_apply` record the
  working tree and so run the comparison, with the options of the conversation
  they are called from.
  A pass does not forward `comparisons` or `generated`, so a conversation
  created before they were configured needs them from a configuration the pass's
  `cfg` names, or from `jp query --cfg WORKSPACE`.
- `jp review start --compare [NAME] [--arg NAME=VALUE]` is implemented here, to
  exercise the engine end to end; it is the first task of T-2ah828s.
