# A GitHub re-import leaves a ticket's filename on the old title

- **Status**: Done
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-09-07
- **Implements**: 100
- **Label**: domain=tooling
- **Label**: type=bug

`store::edit` moves a ticket's file to the slug a new title produces, so the
filename never disagrees with the heading.
`store::import` does not: it writes title, description, and comments through
`render::replace_content` directly, because `edit` cannot touch comments.

An issue retitled upstream therefore refreshes into a ticket whose heading is
the new title and whose filename still carries the old slug.
Nothing breaks, but the file is no longer findable by the name it announces,
which is the whole reason `edit` renames.

The fix is to move the slug rule somewhere both paths reach: either a
`store::rename_to_match_title(dir, id)` that `import` calls after writing, or a
shared helper that takes the new title and returns the path the file belongs at.

## Comments

-----

- **From**: jp
- **Date**: 2026-09-18T17:08:58Z

Fixed in `52b91f88`, taking the second of the two options the description
offers: a shared `store::path_for(dir, id, title)` that both `edit` and `import`
call, rather than a `rename_to_match_title` that re-reads the file.
`import` already holds the new title in hand, so the helper needs no second
parse.

Ordering matches `edit` on purpose: content first, move second.
An import interrupted between the two leaves a correct heading on a stale
filename, and the next import finishes the move.
The reverse order would leave a file whose name promises a title its heading
does not carry.

Covered by `re_importing_a_retitled_issue_moves_the_file` in
`crates/internal/ticket/src/store_tests.rs`, which asserts the new path *and*
that the old file is gone — two files claiming one id is an error `store::list`
refuses outright, so a copy rather than a move would take the whole board down.
Watched fail first (the returned path still ended `-crash-on-empty-input.md`).
