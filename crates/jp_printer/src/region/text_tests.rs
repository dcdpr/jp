use super::*;

#[test]
fn the_filter_keeps_styling_and_closes_it() {
    assert_eq!(filter_line("\x1b[31mred"), "\x1b[31mred\x1b[0m");
    assert_eq!(filter_line("plain"), "plain");
}

#[test]
fn the_filter_drops_everything_that_is_not_styling() {
    // A child emitting an erase or cursor movement would corrupt the worker's
    // own row accounting; one emitting `\x1b[2J` would wipe the screen.
    assert_eq!(filter_line("\x1b[2Jwiped"), "wiped");
    assert_eq!(filter_line("a\x1b[1Ab"), "ab");
    assert_eq!(filter_line("\x1b]0;title\x07text"), "text");
    assert_eq!(filter_line("tab\there"), "tabhere");
}

#[test]
fn the_filter_keeps_a_colour_operand_that_happens_to_be_eight() {
    // `38`/`48`/`58` carry an operand group, so an `8` inside one is a colour
    // value rather than the conceal attribute. Filtering parameters
    // positionally truncated the indexed form and silently recoloured the RGB
    // one.
    assert_eq!(filter_line("\x1b[38;5;8mgrey"), "\x1b[38;5;8mgrey\x1b[0m");
    assert_eq!(
        filter_line("\x1b[38;2;8;120;200mblue"),
        "\x1b[38;2;8;120;200mblue\x1b[0m"
    );
    // Background and underline colours take the same operand groups.
    assert_eq!(filter_line("\x1b[48;5;8mx"), "\x1b[48;5;8mx\x1b[0m");
    assert_eq!(filter_line("\x1b[58;2;8;8;8mx"), "\x1b[58;2;8;8;8mx\x1b[0m");
}

#[test]
fn the_filter_still_drops_conceal_beside_a_colour() {
    // The conceal here is a standalone attribute, not an operand of the colour
    // that follows it.
    assert_eq!(filter_line("\x1b[8;38;5;8mx"), "\x1b[38;5;8mx\x1b[0m");
}

#[test]
fn the_filter_removes_conceal_but_keeps_its_neighbours() {
    // Text the reader cannot see has no place in a preview, but dropping the
    // whole sequence would take the bold and the colour with it.
    assert_eq!(filter_line("\x1b[1;8;31mx"), "\x1b[1;31mx\x1b[0m");
    assert_eq!(filter_line("\x1b[8mhidden"), "hidden");
}

#[test]
fn the_filter_reads_styling_the_way_a_terminal_does() {
    // `m` behind a private marker sets a keyboard mode rather than styling,
    // and `08` conceals as much as `8` does.
    assert_eq!(filter_line("\x1b[>4;2mkeys"), "keys");
    assert_eq!(filter_line("\x1b[08mhidden"), "hidden");
}

#[test]
fn truncate_row_leaves_a_fitting_row_alone() {
    assert_eq!(truncate_row("⏱ Waiting… 4.2s", 40), "⏱ Waiting… 4.2s");
}

#[test]
fn truncate_row_measures_visible_columns() {
    // The escapes cost no columns, so all ten digits survive a budget of ten.
    assert_eq!(
        truncate_row("\x1b[2m0123456789\x1b[22m", 10),
        "\x1b[2m0123456789\x1b[22m"
    );
}

#[test]
fn truncate_row_keeps_escapes_whole_and_drops_text() {
    // The cut falls inside the styled run: the opening and closing sequences
    // are copied verbatim so the terminal is never left mid-sequence, and the
    // reset still lands.
    assert_eq!(
        truncate_row("\x1b[2m0123456789\x1b[22m", 4),
        "\x1b[2m0123\x1b[22m"
    );
}

#[test]
fn truncate_row_keeps_nothing_after_a_character_that_does_not_fit() {
    // The wide character does not fit in one column, so the trailing `!` is
    // omitted too; otherwise `!` would render in column 0 and shift right once
    // the wide character fits. Escape sequences are still preserved so bold
    // closes cleanly.
    assert_eq!(truncate_row("\x1b[1m界\x1b[0m!", 1), "\x1b[1m\x1b[0m");
}

#[test]
fn truncate_row_cuts_on_grapheme_boundaries() {
    // A budget that lands mid-character drops the character rather than
    // splitting its bytes.
    assert_eq!(truncate_row("aé日", 2), "aé");
}

#[test]
fn escape_end_spans_a_csi_sequence() {
    assert_eq!(escape_end("\x1b[48;5;236mrest"), 11);
    assert_eq!(escape_end("\x1b[Krest"), 3);
}

#[test]
fn escape_end_spans_an_osc_string() {
    assert_eq!(escape_end("\x1b]8;;https://example.com\x07rest"), 25);
    assert_eq!(escape_end("\x1b]0;title\x1b\\rest"), 11);
}

#[test]
fn escape_end_runs_to_the_end_of_an_unterminated_sequence() {
    assert_eq!(escape_end("\x1b[48;5"), 6);
    assert_eq!(escape_end("\x1b"), 1);
}
