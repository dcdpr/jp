use pretty_assertions::assert_eq;

use super::*;

fn edit(number: u32, bytes: ops::Range<usize>, replacement: &str) -> Edit {
    Edit {
        number,
        bytes,
        replacement: replacement.to_owned(),
    }
}

/// Edits apply in order of where they start, whatever order they are given in,
/// and each reports where its replacement landed.
#[test]
fn edits_apply_in_order_and_report_where_they_land() {
    let text = "one two three four";

    let spliced = splice(text, vec![
        edit(2, 14..18, "4"),
        edit(1, 0..3, "ONE"),
        edit(3, 8..14, ""),
    ]);

    assert_eq!(spliced, Spliced {
        text: "ONE two 4".to_owned(),
        applied: vec![(1, 0..3), (3, 8..8), (2, 8..9)],
        overlapping: vec![],
    });
}

/// An edit inside one applied before it is skipped; the rest still apply.
#[test]
fn an_overlapping_edit_is_skipped() {
    let text = "every interface here";

    let spliced = splice(text, vec![
        edit(1, 0..15, "loopback"),
        edit(2, 6..15, "network"),
        edit(3, 16..20, "there"),
    ]);

    assert_eq!(spliced, Spliced {
        text: "loopback there".to_owned(),
        applied: vec![(1, 0..8), (3, 9..14)],
        overlapping: vec![(2, 1)],
    });
}

/// An insertion where another edit ends touches it without overlapping.
#[test]
fn an_insertion_where_an_edit_ends_applies() {
    let spliced = splice("ab", vec![edit(1, 0..1, "A"), edit(2, 1..1, "-")]);

    assert_eq!(spliced.text, "A-b");
    assert_eq!(spliced.overlapping, vec![]);
}
