use jp_review_api::Placed;
use pretty_assertions::assert_eq;

use super::*;

/// The page reads which card a click landed on from the card's id.
#[test]
fn a_cards_id_names_its_comment() {
    assert_eq!(number_of(&id(8)), Some(8));
    assert_eq!(number_of("comment:x"), None);
    assert_eq!(number_of("summary"), None, "a heading's anchor");
}

/// An anchor written on `range` of version `version`, placed at `projected` (a
/// version and the range there) in the version shown, or outdated in it.
fn anchor(version: u32, range: Option<&str>, projected: Option<(u32, &str)>) -> AnchorView {
    AnchorView {
        version,
        path: Some("docs/b.md".to_owned()),
        range: range.map(ToOwned::to_owned),
        projected: projected.map(|(version, range)| Placed {
            version,
            range: Some(range.to_owned()),
            bytes: None,
        }),
        outdated: projected.is_none(),
        resolved: None,
        replaced: None,
    }
}

/// The link of a reply's change or reference leads to its passage as the
/// version shown holds it: that version of the file, and the lines the passage
/// is on there.
#[test]
fn a_replys_site_is_its_lines_in_the_version_shown() {
    let here = ReviewView {
        file: Some("docs/a.md".to_owned()),
        resolved: true,
        ..ReviewView::of("R-1h4k2m9")
    };
    let placed = anchor(2, Some("150:3-150:9"), Some((4, "161:3-161:9")));

    let (to, range, lines) = site_route(&here, "docs/b.md", &placed);

    assert_eq!(range, Some("161:3-161:9"));
    assert_eq!(
        lines.map(|lines| lines.href(&to)).as_deref(),
        Some("/reviews/R-1h4k2m9?file=docs/b.md&version=4&resolved=1#L161")
    );
}

/// A passage outdated in the version shown is linked to where it was written.
#[test]
fn an_outdated_site_is_its_lines_in_the_version_it_was_written_in() {
    let outdated = anchor(2, Some("150-152"), None);

    let (to, range, lines) = site_route(&ReviewView::of("R-1h4k2m9"), "docs/b.md", &outdated);

    assert_eq!(range, Some("150-152"));
    assert_eq!(
        lines.map(|lines| lines.href(&to)).as_deref(),
        Some("/reviews/R-1h4k2m9?file=docs/b.md&version=2#L150-L152")
    );
}

#[test]
fn a_site_on_a_whole_file_names_no_lines() {
    let whole = anchor(2, None, None);

    let (to, range, lines) = site_route(&ReviewView::of("R-1h4k2m9"), "docs/b.md", &whole);

    assert_eq!(to.href(), "/reviews/R-1h4k2m9?file=docs/b.md&version=2");
    assert_eq!((range, lines), (None, None));
}
