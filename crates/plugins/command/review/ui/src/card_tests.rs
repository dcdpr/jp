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

fn anchor(version: u32, range: Option<&str>, projected: Option<(u32, &str)>) -> AnchorView {
    AnchorView {
        version,
        path: Some("docs/b.md".to_owned()),
        range: range.map(ToOwned::to_owned),
        projected: projected.map(|(version, range)| Placed {
            version,
            path: None,
            range: Some(range.to_owned()),
            bytes: None,
        }),
        outdated: projected.is_none(),
        resolved: None,
        replaced: None,
    }
}

#[test]
fn reply_link_uses_projected_version_and_lines() {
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

#[test]
fn outdated_reply_link_uses_original_version_and_lines() {
    let outdated = anchor(2, Some("150-152"), None);

    let (to, range, lines) = site_route(&ReviewView::of("R-1h4k2m9"), "docs/b.md", &outdated);

    assert_eq!(range, Some("150-152"));
    assert_eq!(
        lines.map(|lines| lines.href(&to)).as_deref(),
        Some("/reviews/R-1h4k2m9?file=docs/b.md&version=2#L150-L152")
    );
}

#[test]
fn whole_file_reply_link_omits_line_fragment() {
    let whole = anchor(2, None, None);

    let (to, range, lines) = site_route(&ReviewView::of("R-1h4k2m9"), "docs/b.md", &whole);

    assert_eq!(to.href(), "/reviews/R-1h4k2m9?file=docs/b.md&version=2");
    assert_eq!((range, lines), (None, None));
}
