use super::*;

#[test]
fn the_largest_request_is_kept() {
    let mut breaks = LineBreaks::default();
    breaks.blankline();
    breaks.cr();

    assert_eq!(breaks.take(), 2);
}

#[test]
fn take_clears_the_request() {
    let mut breaks = LineBreaks::default();
    breaks.cr();

    assert_eq!(breaks.take(), 1);
    assert_eq!(breaks.take(), 0);
}

#[test]
fn a_blank_line_in_a_tight_list_item_is_one_line_break() {
    let mut breaks = LineBreaks {
        in_tight_list_item: true,
        ..LineBreaks::default()
    };
    breaks.blankline();

    assert_eq!(breaks.take(), 1);
}
