use pretty_assertions::assert_eq;

use super::*;

fn mention(range: Range<usize>, label: &str, section: Option<&str>) -> Mention {
    Mention {
        range,
        label: label.to_owned(),
        section: section.map(str::to_owned),
    }
}

#[test]
fn finds_all_mention_formats() {
    let found = mentions("RFD 042, RFD D12, W-0a1b2c3, T-005zd00, T005zd01, 005zd02.");

    assert_eq!(found, [
        mention(0..7, "042", None),
        mention(9..16, "D12", None),
        mention(18..27, "W-0a1b2c3", None),
        mention(29..38, "T-005zd00", None),
        mention(40..48, "T-005zd01", None),
        mention(50..57, "T-005zd02", None),
    ]);
}

#[test]
fn captures_optional_section_fragment() {
    let found = mentions("See W-0a1b2c3#pinned-conversation and RFD 100#labels.");

    assert_eq!(found, [
        mention(4..33, "W-0a1b2c3", Some("pinned-conversation")),
        mention(38..52, "100", Some("labels")),
    ]);
}

#[test]
fn ignores_mentions_embedded_in_longer_tokens() {
    let found = mentions("RFD 0420, XRFD 042, W-0a1b2c3d, 0123456789");

    assert_eq!(found, []);
}

#[test]
fn matches_rfd_mention_across_line_break() {
    let found = mentions("RFD\n042");

    assert_eq!(found, [mention(0..7, "042", None)]);
}
