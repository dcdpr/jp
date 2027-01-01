use indoc::indoc;

use super::*;
use crate::Status;

/// A ticket with a description and no comments.
const PLAIN: &str = indoc! {"
    # Tool call header misaligned

    - **Status**: Todo
    - **Authors**: Bart Simpson
    - **Date**: 2026-08-05

    The header renders one column left of the body below 80 columns.
"};

/// The same ticket after two comments.
const WITH_COMMENTS: &str = indoc! {"
    # Tool call header misaligned

    - **Status**: In Progress
    - **Authors**: Bart Simpson
    - **Date**: 2026-08-05
    - **Promoted to**: 095

    The header renders one column left of the body below 80 columns.

    ## Comments

    -----

    - **From**: jean
    - **Date**: 2026-08-05T14:03:11Z

    Reproduced at 72 columns. Not at 80.

    -----

    - **From**: jp
    - **Date**: 2026-08-05T14:31:02Z
    - **Re**: #1

    The wrap calculation uses the pre-indent width.
"};

#[test]
fn reads_title_metadata_and_description() {
    let ticket = document(PLAIN).unwrap();

    assert_eq!(ticket.title, "Tool call header misaligned");
    assert_eq!(ticket.metadata.status, Status::Todo);
    assert_eq!(ticket.metadata.authors, "Bart Simpson");
    assert_eq!(ticket.metadata.date, "2026-08-05");
    assert_eq!(
        ticket.description,
        "The header renders one column left of the body below 80 columns."
    );
    assert_eq!(ticket.comments, [] as [Comment; 0]);
}

#[test]
fn reads_optional_metadata_fields() {
    let ticket = document(WITH_COMMENTS).unwrap();

    assert_eq!(ticket.metadata.status, Status::InProgress);
    assert_eq!(ticket.metadata.promoted_to.as_deref(), Some("095"));
    assert_eq!(ticket.metadata.github, None);
    assert!(ticket.metadata.labels.is_empty());
}

/// Labels are read as written, without checking them against the vocabulary: a
/// listing that hid a label the file carries would disagree with the file.
/// The field repeats once per pair, so every line contributes.
#[test]
fn reads_every_label_line() {
    let source = indoc! {"
        # Labelled

        - **Status**: Todo
        - **Authors**: john
        - **Date**: 2026-08-05
        - **Label**: package=jp_config
        - **Label**:  client = cli
        - **Label**: package=jp_retired

        Description.
    "};

    let ticket = document(source).unwrap();

    assert_eq!(ticket.metadata.labels.to_tokens(), [
        "client=cli",
        "package=jp_config",
        "package=jp_retired"
    ]);
    assert_eq!(ticket.description, "Description.");
}

/// An empty label line is no label rather than a blank one.
#[test]
fn reads_an_empty_label_line_as_no_label() {
    let source = indoc! {"
        # Labelled

        - **Status**: Todo
        - **Authors**: john
        - **Date**: 2026-08-05
        - **Label**:

        Description.
    "};

    assert!(document(source).unwrap().metadata.labels.is_empty());
}

/// The block is a markdown list, so the formatter escapes what would otherwise
/// be emphasis.
/// Reading has to undo it or `jp_config` comes back as `jp\_config` and matches
/// nothing.
#[test]
fn reads_a_label_the_formatter_escaped() {
    let source = indoc! {r"
        # Labelled

        - **Status**: Todo
        - **Authors**: john
        - **Date**: 2026-08-05
        - **Label**: package=jp\_config

        Description.
    "};

    assert_eq!(document(source).unwrap().metadata.labels.to_tokens(), [
        "package=jp_config"
    ]);
}

/// A hand-edited ticket keeps the labels that parse rather than losing the lot.
#[test]
fn a_malformed_label_line_does_not_take_the_others_with_it() {
    let source = indoc! {"
        # Labelled

        - **Status**: Todo
        - **Authors**: john
        - **Date**: 2026-08-05
        - **Label**: client=cli
        - **Label**: 1nope=x

        Description.
    "};

    assert_eq!(document(source).unwrap().metadata.labels.to_tokens(), [
        "client=cli"
    ]);
}

/// `comfort` wraps a long value onto an indented line; the fields after it
/// still belong to the block, and the value reads whole.
#[test]
fn a_wrapped_value_keeps_the_fields_after_it() {
    let source = indoc! {"
        # Wrapped

        - **Status**: Todo
        - **Authors**: Jane Doe <jane@example.com>, John Doe
          <john@example.com>
        - **Date**: 2026-08-05
        - **Label**: client=cli

        Description.
    "};

    let ticket = document(source).unwrap();

    assert_eq!(
        ticket.metadata.authors,
        "Jane Doe <jane@example.com>, John Doe <john@example.com>"
    );
    assert_eq!(ticket.metadata.date, "2026-08-05");
    assert_eq!(ticket.metadata.labels.to_tokens(), ["client=cli"]);
    assert_eq!(ticket.description, "Description.");
    assert_eq!(label_tokens(source), ["client=cli"]);
}

/// A key spelled in another case still names its field.
#[test]
fn keys_read_without_case() {
    let source = "# Lower\n\n- **status**: Done\n- **AUTHORS**: jean\n- **date**: 2026-08-05\n";

    let ticket = document(source).unwrap();

    assert_eq!(ticket.metadata.status, Status::Done);
    assert_eq!(ticket.metadata.authors, "jean");
}

#[test]
fn reads_comments_in_order() {
    let ticket = document(WITH_COMMENTS).unwrap();

    assert_eq!(ticket.comments.len(), 2);
    assert_eq!(ticket.comments[0].from, "jean");
    assert_eq!(ticket.comments[0].date, "2026-08-05T14:03:11Z");
    assert_eq!(ticket.comments[0].re, None);
    assert_eq!(
        ticket.comments[0].body,
        "Reproduced at 72 columns. Not at 80."
    );
    assert_eq!(ticket.comments[1].from, "jp");
    assert_eq!(ticket.comments[1].re.as_deref(), Some("#1"));
    assert_eq!(
        ticket.comments[1].body,
        "The wrap calculation uses the pre-indent width."
    );
}

#[test]
fn description_stops_at_the_first_comment() {
    let ticket = document(WITH_COMMENTS).unwrap();

    assert!(!ticket.description.contains("## Comments"));
    assert!(ticket.description.ends_with("below 80 columns."));
}

/// A comment quoting a ticket file must not split the ticket it lives in.
#[test]
fn separators_inside_fenced_blocks_are_not_boundaries() {
    let source = indoc! {"
        # Quoting a ticket

        - **Status**: Todo
        - **Authors**: jean
        - **Date**: 2026-08-05

        Description.

        ## Comments

        -----

        - **From**: jp
        - **Date**: 2026-08-05T14:31:02Z

        The format looks like this:

        ```markdown
        -----

        - **From**: someone
        - **Date**: 2026-08-05T00:00:00Z

        Not a real comment.
        ```
    "};

    let ticket = document(source).unwrap();

    assert_eq!(ticket.comments.len(), 1);
    assert!(ticket.comments[0].body.contains("Not a real comment."));
}

/// A body that opens a four-backtick fence to quote three-backtick code stays
/// one comment.
#[test]
fn longer_fences_contain_shorter_ones() {
    let source = indoc! {"
        # Nested fences

        - **Status**: Todo
        - **Authors**: jean
        - **Date**: 2026-08-05

        Description.

        ## Comments

        -----

        - **From**: jp
        - **Date**: 2026-08-05T14:31:02Z

        ````markdown
        ```rust
        let x = 1;
        ```

        -----

        - **From**: nobody
        - **Date**: never

        Quoted.
        ````
    "};

    let ticket = document(source).unwrap();

    assert_eq!(ticket.comments.len(), 1);
    assert!(ticket.comments[0].body.contains("Quoted."));
}

#[test]
fn separator_without_a_metadata_block_is_not_a_boundary() {
    let source = indoc! {"
        # Horizontal rules

        - **Status**: Todo
        - **Authors**: jean
        - **Date**: 2026-08-05

        Above the rule.

        -----

        Below the rule.
    "};

    let ticket = document(source).unwrap();

    assert_eq!(ticket.comments, [] as [Comment; 0]);
    assert!(ticket.description.contains("Below the rule."));
}

/// The heading is decorative: the parser never consults it, so one written by
/// hand in a description is harmless.
#[test]
fn comments_heading_alone_creates_no_comments() {
    let source = indoc! {"
        # Decorative heading

        - **Status**: Todo
        - **Authors**: jean
        - **Date**: 2026-08-05

        ## Comments

        Still the description.
    "};

    let ticket = document(source).unwrap();

    assert_eq!(ticket.comments, [] as [Comment; 0]);
    assert!(ticket.description.contains("Still the description."));
}

// The opening comment separator (`-----`) is at 0-based line 8.
#[test]
fn description_ends_at_first_comment_separator() {
    let source = "# T\n\n- **Status**: Todo\n\nText.\n\n## Comments\n\n-----\n\n- **From**: jp\n- \
                  **Date**: 2026-01-01T00:00:00Z\n\nBody.\n";

    assert_eq!(description_end(source), 8);
}

#[test]
fn description_end_returns_line_count_without_comments() {
    assert_eq!(description_end("# T\n\nText.\n"), 3);
}

#[test]
fn counts_comments_without_validating_the_header() {
    assert_eq!(comment_count(PLAIN), 0);
    assert_eq!(comment_count(WITH_COMMENTS), 2);
    assert_eq!(comment_count("no ticket here"), 0);
}

/// A ticket whose metadata block is missing a field still has a readable title,
/// and an append never needs the rest of the header.
#[test]
fn reads_the_title_without_validating_the_header() {
    let headerless = indoc! {"
        # Tool call header misaligned

        - **Status**: Todo
        - **Date**: 2026-08-05

        The header renders one column left of the body.
    "};

    assert_eq!(
        document(headerless),
        Err(ParseError::MissingField("Authors"))
    );
    assert_eq!(
        title(headerless).as_deref(),
        Some("Tool call header misaligned")
    );
    assert_eq!(title(PLAIN).as_deref(), Some("Tool call header misaligned"));
    assert_eq!(title("no ticket here"), None);
}

#[test]
fn rejects_a_document_without_a_title() {
    let source = "- **Status**: Todo\n";

    assert_eq!(document(source), Err(ParseError::MissingTitle));
}

#[test]
fn rejects_a_title_without_a_metadata_block() {
    let source = "# Bare\n\nJust prose.\n";

    assert_eq!(document(source), Err(ParseError::MissingMetadata));
}

#[test]
fn rejects_a_missing_required_field() {
    let source = indoc! {"
        # No status

        - **Authors**: jean
        - **Date**: 2026-08-05
    "};

    assert_eq!(document(source), Err(ParseError::MissingField("Status")));
}

/// A field the format doesn't define is skipped rather than refused, so a
/// ticket carrying a `Kind`, `Blocked by`, or `Implements` line still reads.
#[test]
fn ignores_a_field_the_format_does_not_define() {
    let source = indoc! {"
        # Old fields

        - **Status**: Todo
        - **Kind**: Enhancement
        - **Authors**: jean
        - **Date**: 2026-08-05
        - **Implements**: 095
        - **Blocked by**: T-02wt0kx
    "};

    let ticket = document(source).unwrap();

    assert_eq!(ticket.metadata.status, Status::Todo);
    assert_eq!(ticket.metadata.authors, "jean");
}

#[test]
fn rejects_an_unknown_status() {
    let source = indoc! {"
        # Bad status

        - **Status**: Blocked
        - **Authors**: jean
        - **Date**: 2026-08-05
    "};

    assert_eq!(
        document(source),
        Err(ParseError::InvalidValue {
            field: "Status",
            value: "Blocked".to_owned(),
        })
    );
}

#[test]
fn locates_the_metadata_block() {
    assert_eq!(metadata_range(PLAIN), Some(2..5));
    assert_eq!(metadata_range("# No metadata\n"), None);
}

#[test]
fn recognizes_separators() {
    assert!(is_separator("-----"));
    assert!(is_separator("----------"));
    assert!(is_separator("-----   "));
    assert!(!is_separator("----"));
    assert!(!is_separator(" -----"));
    assert!(!is_separator("--- x"));
}
