use jp_review_api::{AnchorView, Placed, Replaced};
use pretty_assertions::assert_eq;

use super::*;

/// A comment on line 4 of version 1, outdated in version 3, whose text last
/// stood in version 2, and `replaced` by what took its place in version 3.
fn outdated(replaced: Option<Replaced>) -> AnchorView {
    AnchorView {
        version: 1,
        path: Some("docs/a.md".to_owned()),
        range: Some("4".to_owned()),
        projected: None,
        outdated: true,
        resolved: Some(Placed {
            version: 2,
            range: Some("4".to_owned()),
            bytes: Some([20, 32]),
        }),
        replaced,
    }
}

/// A suggestion's diff shows its lines without their line endings, so a
/// replacement that differs from its range in line endings alone says so under
/// them.
#[test]
fn a_suggestion_says_when_it_changes_line_endings() {
    assert_eq!(
        changed("return Ok(())", "return Ok(())"),
        "-return Ok(())\n+return Ok(())\n"
    );
    assert_eq!(
        changed("return Ok(())", "return Ok(())\n"),
        "-return Ok(())\n+return Ok(())\n\\ Adds a line ending at the end\n"
    );
    assert_eq!(
        changed("a\nb", "a\r\nb\r\n"),
        "-a\n-b\n+a\n+b\n\\ Adds a line ending at the end\n\\ Changes line endings from LF to \
         CRLF\n"
    );
}

#[test]
fn an_outdated_comment_names_the_lines_that_took_its_place() {
    let anchor = outdated(Some(Replaced {
        version: 3,
        pass: Some(1),
        range: Some("9-10".to_owned()),
        bytes: [60, 90],
        text: None,
        was: None,
    }));

    assert_eq!(
        place(&anchor, 3),
        "docs/a.md:4 in version 1, outdated since version 3, replaced by docs/a.md:9-10"
    );
}

#[test]
fn an_outdated_comment_whose_text_was_removed_says_so() {
    let anchor = outdated(Some(Replaced {
        version: 3,
        pass: None,
        range: None,
        bytes: [60, 60],
        text: None,
        was: None,
    }));

    assert_eq!(
        place(&anchor, 3),
        "docs/a.md:4 in version 1, outdated since version 3, its text removed"
    );
}
