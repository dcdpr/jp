use super::*;
use crate::{
    display::{DisplayMode, DisplayOverrides, Hyperlinks, Markup},
    format::{Formatter, HrStyle},
    style::{Color, ElementColor, Intensity, MarkdownStyleSheet, Stripe, Style, TableStyles},
};

/// The characters of markdown shown as source.
fn source_markup() -> Markup {
    Markup::resolve(DisplayMode::Source, &DisplayOverrides::default())
}

/// Tifinagh consonant, consonant joiner, consonant: a ligature that renders in
/// one column, having cost two before the final consonant closed it.
const TIFINAGH_LIGATURE: &str = "\u{2D4F}\u{2D7F}\u{2D3E}";

/// Arabic Lam followed by Alef: two grapheme clusters that ligate into a single
/// column.
const LAM_ALEF: &str = "\u{0644}\u{0627}";

/// Character positions of the column edges on a rendered line.
fn column_edges(line: &str) -> Vec<usize> {
    line.chars()
        .enumerate()
        .filter(|(_, c)| *c == '|')
        .map(|(i, _)| i)
        .collect()
}

/// Format the first table in `input` with columns of at most `max_column_width`
/// on `markup`, styled by `sheet`, on `default_background`, in a terminal whose
/// own background is unknown.
fn format_styled_table(
    input: &str,
    max_column_width: usize,
    markup: &Markup,
    sheet: &MarkdownStyleSheet,
    default_background: Option<&DefaultBackground>,
) -> Vec<TableLine> {
    format_table_in_terminal(
        input,
        max_column_width,
        markup,
        sheet,
        default_background,
        None,
    )
}

/// [`format_styled_table`] in a terminal whose own background is
/// `terminal_background`.
fn format_table_in_terminal(
    input: &str,
    max_column_width: usize,
    markup: &Markup,
    sheet: &MarkdownStyleSheet,
    default_background: Option<&DefaultBackground>,
    terminal_background: Option<Color>,
) -> Vec<TableLine> {
    let arena = comrak::Arena::new();
    let options = comrak::Options {
        extension: comrak::options::Extension {
            table: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let root = comrak::parse_document(&arena, input, &options);
    let table_node = root.first_child().expect("should have table");
    let theme = crate::theme::resolve(Some("gruvbox-dark"));
    let opts = TableOptions::new(max_column_width);
    let hr_opts = crate::render::HrOptions {
        style: HrStyle::Markdown,
    };

    format_table(
        table_node,
        RenderOptions {
            width: 0,
            terminal_width: None,
            table_options: &opts,
            hr_options: &hr_opts,
            theme: &theme,
            default_background,
            terminal_background,
            markup,
            hyperlinks: Hyperlinks::Off,
            code_background: None,
            style_sheet: sheet,
            indent: 0,
            content: None,
        },
        None,
    )
    .expect("should format")
}

/// The text of a table without striped rows, a line break after each line.
fn unstriped_text(lines: Vec<TableLine>) -> String {
    lines
        .into_iter()
        .map(|line| {
            assert_eq!(line.row_style, None, "{:?}", line.text);
            line.text + "\n"
        })
        .collect()
}

/// A line drawn on the background under the table.
fn plain(text: &str) -> TableLine {
    TableLine {
        text: text.to_owned(),
        row_style: None,
    }
}

/// A line of a striped row on `background`.
fn striped(text: &str, background: ElementColor) -> TableLine {
    TableLine {
        text: text.to_owned(),
        row_style: Some(Style {
            bg: Some(background),
            ..Style::default()
        }),
    }
}

/// Palette entry `236`, the stripe of [`striped_sheet`].
const STRIPE: ElementColor = ElementColor::Color(Color::Ansi256(236));

/// A sheet that stripes tables as `stripe` says, on palette entry `236`.
fn striped_sheet(stripe: Stripe) -> MarkdownStyleSheet {
    MarkdownStyleSheet {
        table: TableStyles {
            stripe: Some(stripe),
            stripe_background: Some(Color::Ansi256(236).into()),
            ..TableStyles::default()
        },
        ..MarkdownStyleSheet::default()
    }
}

/// Three body rows, the first of which wraps at a column width of 9.
const WRAPPING_TABLE: &str =
    "| Name | Desc |\n| --- | --- |\n| a | one two three |\n| b | x |\n| c | y |\n";

/// Three body rows that each fit a column width of 9.
const FITTING_TABLE: &str = "| Name | Desc |\n| --- | --- |\n| a | one |\n| b | x |\n| c | y |\n";

#[test]
fn test_pad_cell_left() {
    assert_eq!(pad_cell("hi", 10, TableAlignment::Left), "hi        ");
}

#[test]
fn test_pad_cell_right() {
    assert_eq!(pad_cell("hi", 10, TableAlignment::Right), "        hi");
}

#[test]
fn test_pad_cell_center() {
    assert_eq!(pad_cell("hi", 10, TableAlignment::Center), "    hi    ");
}

#[test]
fn test_wrap_fits_no_wrap() {
    let lines = wrap_to_visual_width("hello", 10);
    assert_eq!(lines, vec!["hello"]);
}

#[test]
fn test_wrap_unlimited() {
    let lines = wrap_to_visual_width("hello world", 0);
    assert_eq!(lines, vec!["hello world"]);
}

#[test]
fn test_wrap_word_boundary() {
    let lines = wrap_to_visual_width("hello world", 7);
    assert_eq!(lines, vec!["hello", "world"]);
}

#[test]
fn test_wrap_multiple_lines() {
    let lines = wrap_to_visual_width("aa bb cc dd", 5);
    assert_eq!(lines, vec!["aa bb", "cc dd"]);
}

#[test]
fn test_wrap_keeps_leading_space() {
    // Keep a leading space (such as inline code padding); drop spaces at line
    // breaks.
    let lines = wrap_to_visual_width("\x1b[48;5;1m ab \x1b[49m cd", 4);
    assert_eq!(lines, vec!["\x1b[48;5;1m ab \x1b[49m", "cd"]);
}

#[test]
fn test_wrap_drops_trailing_escape_only_line() {
    // The closing pad triggers a line break and only closing escapes follow it;
    // those escapes were already emitted at the break.
    let lines = wrap_to_visual_width("\x1b[48;5;1m ab \x1b[49m", 3);
    assert_eq!(lines, vec!["\x1b[48;5;1m ab\x1b[0m"]);
}

#[test]
fn test_wrap_drops_leading_space_when_first_word_fills_width() {
    let lines = wrap_to_visual_width(" abcd ef", 4);
    assert_eq!(lines, vec!["abcd", "ef"]);
}

#[test]
fn test_wrap_hard_break() {
    let lines = wrap_to_visual_width("abcdefghij", 4);
    assert_eq!(lines, vec!["abcd", "efgh", "ij"]);
}

#[test]
fn test_wrap_preserves_ansi() {
    // Bold word that fits on one line — no wrapping needed.
    let input = "\x1b[1m**bold**\x1b[22m rest";
    let lines = wrap_to_visual_width(input, 40);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0], input);
}

#[test]
fn test_wrap_ansi_across_lines() {
    // Bold spans a word boundary that forces a wrap.
    // "aaaa " is 5 chars, then "\x1b[1m**bb**\x1b[22m" is 6 visible.
    // With max_width=8, "aaaa " + 6 > 8, so bold word goes to next line.
    let input = "aaaa \x1b[1m**bb**\x1b[22m";
    let lines = wrap_to_visual_width(input, 8);
    assert_eq!(lines.len(), 2);
    // First line should just be "aaaa" (trailing space trimmed or not).
    assert_eq!(ansi::visual_width(&lines[0]), 4);
    // Second line should contain the bold word.
    assert!(lines[1].contains("**bb**"));
}

#[test]
fn a_hyperlink_wrapped_in_a_cell_is_ended_and_started_on_each_line() {
    // Closing the hyperlink at each line break prevents it from covering cell
    // padding and borders.
    let input = "\x1b]8;;https://e.example\x07\x1b[4malpha beta\x1b[24m\x1b]8;;\x07";

    assert_eq!(wrap_to_visual_width(input, 5), vec![
        "\x1b]8;;https://e.example\x07\x1b[4malpha\x1b]8;;\x07\x1b[0m",
        "\x1b[4m\x1b]8;;https://e.example\x07beta\x1b[24m\x1b]8;;\x07",
    ]);
}

#[test]
fn test_wrap_ansi_state_continues() {
    // A bold span wraps across lines — the continuation line should
    // re-open the bold escape and the first line should reset it.
    let input = "\x1b[1m**aa bb**\x1b[22m";
    let lines = wrap_to_visual_width(input, 6);
    assert_eq!(lines.len(), 2);
    // First line ends with reset.
    assert!(
        lines[0].contains("\x1b[0m"),
        "first line should reset ANSI: {:?}",
        lines[0]
    );
    // Second line re-opens bold.
    assert!(
        lines[1].starts_with("\x1b[1m"),
        "second line should reopen bold: {:?}",
        lines[1]
    );
}

#[test]
fn test_truncate_fits_unchanged() {
    assert_eq!(truncate_to_visual_width("hello", 10), "hello");
    assert_eq!(truncate_to_visual_width("hello", 5), "hello");
}

#[test]
fn test_truncate_unlimited() {
    assert_eq!(truncate_to_visual_width("hello world", 0), "hello world");
}

#[test]
fn test_truncate_marks_the_cut() {
    // The marker takes the last column, so the result still fits the width.
    assert_eq!(truncate_to_visual_width("abcdefghij", 5), "abcd…");
}

#[test]
fn test_truncate_drops_the_space_before_the_marker() {
    assert_eq!(truncate_to_visual_width("ab cdef", 4), "ab…");
}

#[test]
fn test_tifinagh_ligature_narrows_once_completed() {
    // The premise the prefix scan depends on. The joiner extends the first
    // consonant's cluster and costs a column there, and completing the ligature
    // drops the total to one, so prefix width is not monotonic. If this changes
    // upstream, the test below stops testing what it claims to.
    assert_eq!(TIFINAGH_LIGATURE.graphemes(true).collect::<Vec<_>>(), [
        "\u{2D4F}\u{2D7F}",
        "\u{2D3E}"
    ]);
    assert_eq!(ansi::visual_width("\u{2D4F}\u{2D7F}"), 2);
    assert_eq!(ansi::visual_width(TIFINAGH_LIGATURE), 1);
}

#[test]
fn test_truncate_keeps_a_narrowing_sequence_that_fits() {
    // The ligature's first cluster is two columns and the completed ligature is
    // one, so the prefix dips back under the budget as the sequence closes.
    // Stopping at the first overshoot keeps `A` alone and drops content the
    // column had room for.
    let input = format!("A{TIFINAGH_LIGATURE}xy");
    assert_eq!(ansi::visual_width(&input), 4);

    let truncated = truncate_to_visual_width(&input, 3);
    assert_eq!(truncated, format!("A{TIFINAGH_LIGATURE}\u{2026}"));
    assert_eq!(ansi::visual_width(&truncated), 3);
}

#[test]
fn test_prefix_scan_measures_the_limit_not_the_input() {
    // Measuring is the expensive step, so its count has to follow the limit
    // rather than the size of the cell. ASCII never narrows, so every probe past
    // the overshoot is wasted and the cap is what ends the scan.
    let (_, short) = longest_fitting_prefix(&"x".repeat(500), 0, 9);
    let (_, long) = longest_fitting_prefix(&"x".repeat(100_000), 0, 9);

    assert_eq!(short, long, "measurement count grew with the input");
    assert!(
        long <= MAX_LIGATURE_PROBES,
        "{long} measurements for a 9-column limit"
    );
}

#[test]
fn test_prefix_scan_measurements_stay_bounded_across_ligatures() {
    // Ligatures are why the exact measurement exists at all, so the bound has to
    // hold for an input made entirely of them, where a probe that finds a
    // fitting prefix starts a fresh run.
    let (_, short) = longest_fitting_prefix(&LAM_ALEF.repeat(250), 0, 2);
    let (_, long) = longest_fitting_prefix(&LAM_ALEF.repeat(50_000), 0, 2);

    assert_eq!(short, long, "measurement count grew with the input");
}

#[test]
fn truncation_closes_an_unterminated_hyperlink() {
    // OSC 8 is not an SGR sequence, so `RESET` cannot close it. Without an
    // explicit close, the hyperlink would cover the truncation marker and all
    // subsequent output.
    let input = "\x1b]8;;url\x1b\\abcdef\x1b]8;;\x1b\\";
    assert_eq!(
        truncate_to_visual_width(input, 4),
        "\x1b]8;;url\x1b\\abc\x1b]8;;\x07…"
    );
}

#[test]
fn truncation_keeps_a_hyperlink_closed_before_truncation() {
    // Dropping a closed hyperlink while keeping its underline would leave the
    // label looking clickable without a target.
    let input = "\x1b[4m\x1b]8;;u\x07ab\x1b[24m\x1b]8;;\x07 cdef";
    assert_eq!(
        truncate_to_visual_width(input, 4),
        "\x1b[4m\x1b]8;;u\x07ab\x1b[24m\x1b]8;;\x07…\x1b[0m"
    );
}

#[test]
fn test_truncate_measures_a_cluster_split_across_an_escape() {
    // The escape hides the variation selector from the run it would have been
    // segmented with, but the visible text is a two-column emoji heart, not a
    // one-column text heart plus a zero-width selector. Trusting the runs kept
    // `A` plus the heart at three columns and then added the marker: four
    // against a `max_width` of three, which pushed the header row out of
    // alignment with the rest of the table.
    let truncated = truncate_to_visual_width("A\u{2764}\x1b[31m\u{FE0F}xyz", 3);
    assert_eq!(truncated, "A…");
    assert_eq!(ansi::visual_width(&truncated), 2);
}

#[test]
fn test_truncate_closes_an_untracked_sgr_attribute() {
    // `AnsiState` tracks neither inverse video nor its `27` closer, so whether a
    // reset is owed cannot depend on what it recognized: the closer here is in
    // the dropped suffix, and without the reset the attribute runs on through
    // every following cell.
    let input = "\x1b[7mabcdefghij\x1b[27m";
    assert_eq!(truncate_to_visual_width(input, 6), "\x1b[7mabcde…\x1b[0m");
}

#[test]
fn test_truncate_keeps_grapheme_clusters_whole() {
    // U+2764 is one column alone and two with the U+FE0F that follows it, so
    // cutting between the two would render a different character than the input
    // asked for. Written as escapes because the selector is invisible.
    assert_eq!(truncate_to_visual_width("A\u{2764}\u{FE0F}x", 3), "A…");
}

#[test]
fn test_hard_break_keeps_grapheme_clusters_whole() {
    // The cluster does not fit the tail of the first line, so it moves whole to
    // the second rather than leaving its selector orphaned.
    let lines = wrap_to_visual_width("ab\u{2764}\u{FE0F}cd", 3);
    assert_eq!(lines, vec!["ab", "\u{2764}\u{FE0F}c", "d"]);
}

#[test]
fn test_hard_break_lets_an_oversized_cluster_overflow() {
    // A cluster wider than the whole column cannot be split without changing
    // what it renders as, so each one takes a line and overflows it.
    let lines = wrap_to_visual_width("\u{2764}\u{FE0F}\u{2764}\u{FE0F}", 1);
    assert_eq!(lines, vec!["\u{2764}\u{FE0F}", "\u{2764}\u{FE0F}"]);
}

#[test]
fn test_truncate_closes_open_ansi_state() {
    // Bold opens before the cut, so it has to be closed or it bleeds into the
    // rest of the line.
    let input = "\x1b[1m**bold text**\x1b[22m";
    assert_eq!(truncate_to_visual_width(input, 6), "\x1b[1m**bol…\x1b[0m");
}

#[test]
fn test_fit_columns_unbounded_keeps_natural_widths() {
    assert_eq!(fit_columns(&[5, 10], 0, None), vec![5, 10]);
}

#[test]
fn test_fit_columns_applies_cap_without_budget() {
    assert_eq!(fit_columns(&[50, 10], 40, None), vec![40, 10]);
}

#[test]
fn test_fit_columns_raises_narrow_columns_to_minimum() {
    // The separator row needs three dashes to read as one.
    assert_eq!(fit_columns(&[1, 0], 0, None), vec![3, 3]);
}

#[test]
fn test_fit_columns_leaves_fitting_table_alone() {
    // 7 columns of chrome + 30 of content fits in 80.
    assert_eq!(fit_columns(&[10, 20], 0, Some(80)), vec![10, 20]);
}

#[test]
fn test_fit_columns_spends_surplus_on_the_wide_column() {
    // The three short columns keep their natural width and donate the rest of
    // the 47-column content budget to the prose column, rather than all four
    // being narrowed to an equal share.
    assert_eq!(fit_columns(&[5, 5, 5, 60], 0, Some(60)), vec![5, 5, 5, 32]);
}

#[test]
fn test_fit_columns_splits_evenly_when_every_column_is_wide() {
    assert_eq!(fit_columns(&[40, 40, 40], 0, Some(40)), vec![10, 10, 10]);
}

#[test]
fn test_fit_columns_gives_remainder_to_leftmost_columns() {
    // 32 columns of content across 3 columns: 11, 11, 10.
    assert_eq!(fit_columns(&[40, 40, 40], 0, Some(42)), vec![11, 11, 10]);
}

#[test]
fn test_fit_columns_shrinks_below_the_cap() {
    // The cap takes the first column to 40, then the budget takes it to 19.
    assert_eq!(fit_columns(&[100, 4], 40, Some(30)), vec![19, 4]);
}

#[test]
fn test_fit_columns_overflows_rather_than_going_below_the_minimum() {
    // Six columns cannot fit in 20 at any width; a 3-column minimum is more
    // useful than a single character each.
    assert_eq!(fit_columns(&[20; 6], 0, Some(20)), vec![3; 6]);
}

#[test]
fn test_fit_columns_treats_an_exhausted_budget_as_the_minimum_layout() {
    // A known budget with nothing left over is not the same as an unknown one:
    // the columns collapse to the minimum instead of springing back to their
    // natural widths.
    assert_eq!(fit_columns(&[20, 30], 0, Some(0)), vec![3, 3]);
}

fn rendered_table(formatter: Formatter, input: &str) -> String {
    formatter
        .display_mode(DisplayMode::Rendered)
        .format_terminal(input)
        .unwrap()
}

/// Both grids put a delimiter and a space on either side of every cell, so a
/// table narrowed to fit the terminal wraps its cells at the same place in
/// either.
#[test]
fn test_a_cell_wraps_at_the_same_place_in_a_box_and_a_markdown_table() {
    let input = "| a | b |\n|---|---|\n| x | one two three four |\n";
    let narrow = || Formatter::with_width(0).terminal_width(20);

    assert_eq!(
        ansi::visible_text(&narrow().format_terminal(input).unwrap()),
        concat!(
            "| a   | b          |\n",
            "|-----|------------|\n",
            "| x   | one two    |\n",
            "|     | three four |\n",
        )
    );
    assert_eq!(
        ansi::visible_text(&rendered_table(narrow(), input)),
        concat!(
            "┌─────┬────────────┐\n",
            "│ a   │ b          │\n",
            "├─────┼────────────┤\n",
            "│ x   │ one two    │\n",
            "│     │ three four │\n",
            "└─────┴────────────┘\n",
        )
    );
}

#[test]
fn test_a_box_fits_the_budget() {
    let input = "| Alpha heading | Beta heading | Gamma heading |\n| --- | --- | --- |\n| first \
                 cell content | second cell content | third cell content |\n";
    let rendered = rendered_table(Formatter::with_width(0).terminal_width(40), input);

    // The top line spans the table, so it fills the budget; no line exceeds it.
    let widths: Vec<usize> = rendered.lines().map(ansi::visual_width).collect();
    assert_eq!(widths.first(), Some(&40), "{rendered}");
    assert_eq!(widths.iter().max(), Some(&40), "{rendered}");
}

#[test]
fn test_a_box_draws_a_line_between_rows_and_none_inside_a_wrapped_one() {
    let input =
        "| Name | Desc | N |\n| --- | --- | --- |\n| a | one two three | 1 |\n| b | x | 2 |\n";
    let rendered = rendered_table(Formatter::with_width(0).table_max_column_width(9), input);

    assert_eq!(
        ansi::visible_text(&rendered),
        concat!(
            "┌──────┬───────────┬─────┐\n",
            "│ Name │ Desc      │ N   │\n",
            "├──────┼───────────┼─────┤\n",
            "│ a    │ one two   │ 1   │\n",
            "│      │ three     │     │\n",
            "├──────┼───────────┼─────┤\n",
            "│ b    │ x         │ 2   │\n",
            "└──────┴───────────┴─────┘\n",
        )
    );
}

#[test]
fn test_a_box_wraps_its_header_instead_of_truncating_it() {
    let input = "| Alpha heading | N |\n| --- | --- |\n| a | 1 |\n";
    let rendered = rendered_table(Formatter::with_width(0).table_max_column_width(8), input);

    assert_eq!(
        ansi::visible_text(&rendered),
        concat!(
            "┌──────────┬─────┐\n",
            "│ Alpha    │ N   │\n",
            "│ heading  │     │\n",
            "├──────────┼─────┤\n",
            "│ a        │ 1   │\n",
            "└──────────┴─────┘\n",
        )
    );
}

#[test]
fn test_a_box_aligns_cells_without_alignment_markers() {
    let input = "| Left | Center | Right |\n| :--- | :---: | ---: |\n| a | b | c |\n";
    let rendered = rendered_table(Formatter::with_width(0), input);

    assert_eq!(
        ansi::visible_text(&rendered),
        concat!(
            "┌──────┬────────┬───────┐\n",
            "│ Left │ Center │ Right │\n",
            "├──────┼────────┼───────┤\n",
            "│ a    │   b    │     c │\n",
            "└──────┴────────┴───────┘\n",
        )
    );
}

#[test]
fn test_a_box_of_one_column() {
    let rendered = rendered_table(Formatter::with_width(0), "| Name |\n| --- |\n| a |\n");

    assert_eq!(
        ansi::visible_text(&rendered),
        "┌──────┐\n│ Name │\n├──────┤\n│ a    │\n└──────┘\n"
    );
}

#[test]
fn test_border_and_header_styles_apply_to_a_markdown_table() {
    let colored = |index| Style {
        fg: Some(Color::Ansi256(index).into()),
        ..Style::default()
    };
    let formatter = Formatter::with_width(0).style_sheet(MarkdownStyleSheet {
        table: TableStyles {
            border: colored(8),
            header: colored(3),
            ..TableStyles::default()
        },
        ..MarkdownStyleSheet::default()
    });

    // The colors are laid over the default dim border and bold header.
    assert_eq!(
        formatter
            .format_terminal("| a | b |\n|---|---|\n| c | d |\n")
            .unwrap(),
        concat!(
            "\x1b[2m\x1b[38;5;8m|\x1b[22m\x1b[39m \x1b[1m\x1b[38;5;3ma\x1b[22m\x1b[39m   ",
            "\x1b[2m\x1b[38;5;8m|\x1b[22m\x1b[39m \x1b[1m\x1b[38;5;3mb\x1b[22m\x1b[39m   ",
            "\x1b[2m\x1b[38;5;8m|\x1b[22m\x1b[39m\n",
            "\x1b[2m\x1b[38;5;8m|-----|-----|\x1b[22m\x1b[39m\n",
            "\x1b[2m\x1b[38;5;8m|\x1b[22m\x1b[39m c   ",
            "\x1b[2m\x1b[38;5;8m|\x1b[22m\x1b[39m d   ",
            "\x1b[2m\x1b[38;5;8m|\x1b[22m\x1b[39m\n",
        )
    );
}

#[test]
fn test_format_table_fits_the_budget() {
    let arena = comrak::Arena::new();
    let options = comrak::Options {
        extension: comrak::options::Extension {
            table: true,
            ..Default::default()
        },
        ..Default::default()
    };
    // Every column wants more than its share of a 40-column budget.
    let input = "| Alpha heading | Beta heading | Gamma heading |\n| --- | --- | --- |\n| first \
                 cell content | second cell content | third cell content |\n";
    let root = comrak::parse_document(&arena, input, &options);
    let table_node = root.first_child().expect("should have table");
    let theme = crate::theme::resolve(None);
    let opts = TableOptions::new(40);
    let hr_opts = crate::render::HrOptions {
        style: HrStyle::Markdown,
    };
    let result = format_table(
        table_node,
        RenderOptions {
            width: 0,
            terminal_width: Some(40),
            table_options: &opts,
            hr_options: &hr_opts,
            theme: &theme,
            default_background: None,
            terminal_background: None,
            markup: &source_markup(),
            hyperlinks: Hyperlinks::Off,
            code_background: None,
            style_sheet: &MarkdownStyleSheet::default(),
            indent: 0,
            content: None,
        },
        Some(40),
    )
    .map(unstriped_text)
    .expect("should format");

    // Three columns of 10 plus chrome is exactly the budget, so every line
    // fills it: a narrower line would mean a mis-padded cell.
    for line in result.lines() {
        assert_eq!(
            ansi::visual_width(line),
            40,
            "line should fill the budget: {line:?}"
        );
    }
}

#[test]
fn test_format_simple_table() {
    let arena = comrak::Arena::new();
    let options = comrak::Options {
        extension: comrak::options::Extension {
            table: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let input = "| A | B | C |\n| --- | --- | --- |\n| 1 | 22 | 333 |\n| xx | y | zzzz |\n";
    let root = comrak::parse_document(&arena, input, &options);

    // Find the table node.
    let table_node = root.first_child().expect("should have table");
    let theme = crate::theme::resolve(None);
    let opts = TableOptions::new(0);
    let hr_opts = crate::render::HrOptions {
        style: HrStyle::Markdown,
    };
    let result = format_table(
        table_node,
        RenderOptions {
            width: 0,
            terminal_width: None,
            table_options: &opts,
            hr_options: &hr_opts,
            theme: &theme,
            default_background: None,
            terminal_background: None,
            markup: &source_markup(),
            hyperlinks: Hyperlinks::Off,
            code_background: None,
            style_sheet: &MarkdownStyleSheet::default(),
            indent: 0,
            content: None,
        },
        None,
    )
    .map(unstriped_text)
    .expect("should format");

    // Verify alignment: all columns should have consistent pipe positions.
    let lines: Vec<&str> = result.trim().lines().collect();
    assert!(lines.len() >= 3, "should have header + sep + rows");

    // All lines should start and end with |.
    for line in &lines {
        assert!(line.starts_with('|'), "line should start with |: {line}");
        assert!(line.ends_with('|'), "line should end with |: {line}");
    }

    // Column edges should be consistent across all content rows.
    let edges: Vec<Vec<usize>> = lines
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != 1) // skip separator
        .map(|(_, line)| column_edges(line))
        .collect();
    for (i, row_edges) in edges.iter().enumerate().skip(1) {
        assert_eq!(*row_edges, edges[0], "column edges differ at row {i}");
    }
}

#[test]
fn test_format_table_with_wrapping() {
    let arena = comrak::Arena::new();
    let options = comrak::Options {
        extension: comrak::options::Extension {
            table: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let input = "| Name | Description |\n| --- | --- |\n| short | brief |\n| long | This is a \
                 very long description that should be wrapped at the max column width |\n";
    let root = comrak::parse_document(&arena, input, &options);
    let table_node = root.first_child().expect("should have table");
    let theme = crate::theme::resolve(None);
    let opts = TableOptions::new(20);
    let hr_opts = crate::render::HrOptions {
        style: HrStyle::Markdown,
    };
    let result = format_table(
        table_node,
        RenderOptions {
            width: 0,
            terminal_width: None,
            table_options: &opts,
            hr_options: &hr_opts,
            theme: &theme,
            default_background: None,
            terminal_background: None,
            markup: &source_markup(),
            hyperlinks: Hyperlinks::Off,
            code_background: None,
            style_sheet: &MarkdownStyleSheet::default(),
            indent: 0,
            content: None,
        },
        None,
    )
    .map(unstriped_text)
    .expect("should format");

    // Every line must respect the width cap.
    for line in result.lines() {
        let vw = ansi::visual_width(line);
        // | + sp + col1(20) + sp + | + sp + col2(20) + sp + | = 49
        assert!(vw <= 49, "line too wide ({vw} chars): {line:?}");
    }

    // The long cell should have produced extra visual rows.
    // header + separator + short row + long row (multiple lines)
    let line_count = result.lines().count();
    assert!(
        line_count > 4,
        "expected wrapped rows, got {line_count} lines:\n{result}"
    );

    // The full text must still be present (no truncation).
    // Normalize whitespace since padding spaces break up the content.
    let plain: String = result
        .lines()
        .flat_map(|l| l.chars())
        .filter(|c| !c.is_control() && *c != '|')
        .collect();
    let normalized: String = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        normalized.contains("should be wrapped at the max column width"),
        "full cell text should be preserved:\n{result}"
    );
}

#[test]
fn test_format_table_wrapping_respects_alignment() {
    let arena = comrak::Arena::new();
    let options = comrak::Options {
        extension: comrak::options::Extension {
            table: true,
            ..Default::default()
        },
        ..Default::default()
    };
    // Right-aligned second column.
    let input = "| H1 | H2 |\n| --- | ---: |\n| a | short |\n| b | wrap me here please |\n";
    let root = comrak::parse_document(&arena, input, &options);
    let table_node = root.first_child().expect("should have table");
    let theme = crate::theme::resolve(None);
    let opts = TableOptions::new(10);
    let hr_opts = crate::render::HrOptions {
        style: HrStyle::Markdown,
    };
    let result = format_table(
        table_node,
        RenderOptions {
            width: 0,
            terminal_width: None,
            table_options: &opts,
            hr_options: &hr_opts,
            theme: &theme,
            default_background: None,
            terminal_background: None,
            markup: &source_markup(),
            hyperlinks: Hyperlinks::Off,
            code_background: None,
            style_sheet: &MarkdownStyleSheet::default(),
            indent: 0,
            content: None,
        },
        None,
    )
    .map(unstriped_text)
    .expect("should format");

    // All data lines should have consistent column edge positions.
    let data_lines: Vec<&str> = result
        .lines()
        .enumerate()
        .filter(|(i, _)| *i != 1) // skip separator
        .map(|(_, l)| l)
        .collect();
    let first_edges = column_edges(data_lines[0]);
    for (i, line) in data_lines.iter().enumerate().skip(1) {
        assert_eq!(
            column_edges(line),
            first_edges,
            "column edges differ at data line {i}: {line:?}"
        );
    }

    // The wrapped continuation line for the right-aligned column
    // should have leading spaces (right-padding).
    let continuation = result
        .lines()
        .find(|l| l.contains("please"))
        .expect("should find continuation line with 'please'");
    // Extract the right-aligned cell content (between last two pipes).
    let segments: Vec<&str> = continuation.split('|').collect();
    let right_cell = segments[segments.len() - 2]; // last cell before trailing empty
    // Right-aligned: content should be right-justified (leading spaces).
    assert!(
        right_cell.starts_with("  "),
        "right-aligned continuation should have leading spaces: {right_cell:?}"
    );
}

/// A wrapped row reads as one row because the row after it is on another
/// background, and every line keeps its `|` so the table copies out as
/// markdown.
#[test]
fn auto_stripes_every_second_body_row_of_a_wrapped_markdown_table() {
    let lines = format_styled_table(
        WRAPPING_TABLE,
        9,
        &source_markup(),
        &striped_sheet(Stripe::Auto),
        None,
    );

    assert_eq!(lines, vec![
        plain("| Name | Desc      |"),
        plain("|------|-----------|"),
        plain("| a    | one two   |"),
        plain("|      | three     |"),
        striped("| b    | x         |", STRIPE),
        plain("| c    | y         |"),
    ]);
}

/// With one body row there is no second row to stripe, so the lone row takes
/// the stripe: its wrapped lines otherwise read as several rows.
#[test]
fn auto_stripes_the_lone_body_row_of_a_wrapped_markdown_table() {
    let lines = format_styled_table(
        "| Name | Desc |\n| --- | --- |\n| a | one two three |\n",
        9,
        &source_markup(),
        &striped_sheet(Stripe::Auto),
        None,
    );

    assert_eq!(lines, vec![
        plain("| Name | Desc      |"),
        plain("|------|-----------|"),
        striped("| a    | one two   |", STRIPE),
        striped("|      | three     |", STRIPE),
    ]);
}

#[test]
fn auto_leaves_a_markdown_table_whose_rows_fit_unstriped() {
    let lines = format_styled_table(
        FITTING_TABLE,
        9,
        &source_markup(),
        &striped_sheet(Stripe::Auto),
        None,
    );

    assert_eq!(
        unstriped_text(lines),
        concat!(
            "| Name | Desc |\n",
            "|------|------|\n",
            "| a    | one  |\n",
            "| b    | x    |\n",
            "| c    | y    |\n",
        )
    );
}

/// A box already draws a line between its rows.
#[test]
fn auto_leaves_a_wrapped_box_unstriped() {
    let rendered = Markup::resolve(DisplayMode::Rendered, &DisplayOverrides::default());
    let lines = format_styled_table(
        WRAPPING_TABLE,
        9,
        &rendered,
        &striped_sheet(Stripe::Auto),
        None,
    );

    assert!(
        lines.iter().all(|line| line.row_style.is_none()),
        "{lines:?}"
    );
}

#[test]
fn always_stripes_a_markdown_table_whose_rows_fit() {
    let lines = format_styled_table(
        FITTING_TABLE,
        9,
        &source_markup(),
        &striped_sheet(Stripe::Always),
        None,
    );

    assert_eq!(lines, vec![
        plain("| Name | Desc |"),
        plain("|------|------|"),
        plain("| a    | one  |"),
        striped("| b    | x    |", STRIPE),
        plain("| c    | y    |"),
    ]);
}

/// Only the line of a striped row is striped, not the edges above and below it.
#[test]
fn always_stripes_a_box() {
    let rendered = Markup::resolve(DisplayMode::Rendered, &DisplayOverrides::default());
    let lines = format_styled_table(
        FITTING_TABLE,
        9,
        &rendered,
        &striped_sheet(Stripe::Always),
        None,
    );

    assert_eq!(lines, vec![
        plain("┌──────┬──────┐"),
        plain("│ Name │ Desc │"),
        plain("├──────┼──────┤"),
        plain("│ a    │ one  │"),
        plain("├──────┼──────┤"),
        striped("│ b    │ x    │", STRIPE),
        plain("├──────┼──────┤"),
        plain("│ c    │ y    │"),
        plain("└──────┴──────┘"),
    ]);
}

#[test]
fn off_leaves_a_wrapped_markdown_table_unstriped() {
    let lines = format_styled_table(
        WRAPPING_TABLE,
        9,
        &source_markup(),
        &striped_sheet(Stripe::Off),
        None,
    );

    assert!(
        lines.iter().all(|line| line.row_style.is_none()),
        "{lines:?}"
    );
}

/// With the stripe background inherited, the border alone tells the rows apart.
#[test]
fn a_striped_row_draws_its_border_in_the_stripe_border_style() {
    let colored = |index| Style {
        fg: Some(Color::Ansi256(index).into()),
        ..Style::default()
    };
    let sheet = MarkdownStyleSheet {
        table: TableStyles {
            border: colored(4),
            stripe: Some(Stripe::Always),
            stripe_background: Some(ElementColor::Inherit),
            stripe_border: colored(6),
            ..TableStyles::default()
        },
        ..MarkdownStyleSheet::default()
    };

    let lines = format_styled_table(FITTING_TABLE, 9, &source_markup(), &sheet, None);

    assert_eq!(lines, vec![
        plain("\x1b[38;5;4m|\x1b[39m Name \x1b[38;5;4m|\x1b[39m Desc \x1b[38;5;4m|\x1b[39m"),
        plain("\x1b[38;5;4m|------|------|\x1b[39m"),
        plain("\x1b[38;5;4m|\x1b[39m a    \x1b[38;5;4m|\x1b[39m one  \x1b[38;5;4m|\x1b[39m"),
        striped(
            "\x1b[38;5;6m|\x1b[39m b    \x1b[38;5;6m|\x1b[39m x    \x1b[38;5;6m|\x1b[39m",
            ElementColor::Default,
        ),
        plain("\x1b[38;5;4m|\x1b[39m c    \x1b[38;5;4m|\x1b[39m y    \x1b[38;5;4m|\x1b[39m"),
    ]);
}

/// A sheet that stripes every table, with no stripe color or border of its own.
fn auto_colored_sheet() -> MarkdownStyleSheet {
    MarkdownStyleSheet {
        table: TableStyles {
            stripe: Some(Stripe::Always),
            ..TableStyles::default()
        },
        ..MarkdownStyleSheet::default()
    }
}

/// A dark shaded region, such as reasoning.
const DARK_REGION: DefaultBackground = DefaultBackground {
    color: Color::Rgb {
        r: 0x28,
        g: 0x28,
        b: 0x28,
    },
    fill: BackgroundFill::Content,
};

/// gruvbox-light's background, as a light terminal's own.
const LIGHT_TERMINAL: Color = Color::Rgb {
    r: 0xfb,
    g: 0xf1,
    b: 0xc7,
};

/// The stripe is the background under the table, moved 5% toward white:
/// `#282828` becomes `#333333`.
#[test]
fn a_stripe_without_a_color_shades_the_background_under_the_table() {
    let lines = format_styled_table(
        FITTING_TABLE,
        9,
        &source_markup(),
        &auto_colored_sheet(),
        Some(&DARK_REGION),
    );

    assert_eq!(
        lines[3],
        striped(
            "| b    | x    |",
            ElementColor::Color(Color::Rgb {
                r: 0x33,
                g: 0x33,
                b: 0x33,
            }),
        )
    );
}

/// Outside a shaded region the table sits on the terminal's own background, so
/// the stripe is a shade of that, moved toward black because it is light:
/// `#fbf1c7` becomes `#eee5bd`.
#[test]
fn a_stripe_outside_a_region_shades_the_terminal_background() {
    let lines = format_table_in_terminal(
        FITTING_TABLE,
        9,
        &source_markup(),
        &auto_colored_sheet(),
        None,
        Some(LIGHT_TERMINAL),
    );

    assert_eq!(
        lines[3],
        striped(
            "| b    | x    |",
            ElementColor::Color(Color::Rgb {
                r: 0xee,
                g: 0xe5,
                b: 0xbd,
            }),
        )
    );
}

/// A shaded region covers the terminal's background, so the stripe is a shade
/// of the region.
#[test]
fn a_stripe_in_a_region_shades_the_region_not_the_terminal() {
    let lines = format_table_in_terminal(
        FITTING_TABLE,
        9,
        &source_markup(),
        &auto_colored_sheet(),
        Some(&DARK_REGION),
        Some(LIGHT_TERMINAL),
    );

    assert_eq!(
        lines[3].row_style.and_then(|style| style.bg),
        Some(ElementColor::Color(Color::Rgb {
            r: 0x33,
            g: 0x33,
            b: 0x33,
        }))
    );
}

/// A palette background, as reasoning has on a terminal without 24-bit color,
/// is shaded within the palette: entry 235, `#262626`, moved 5% toward white is
/// `#313131`, nearest entry 236.
#[test]
fn a_stripe_without_a_color_on_a_palette_background_is_a_palette_shade() {
    let under = DefaultBackground {
        color: Color::Ansi256(235),
        fill: BackgroundFill::Content,
    };

    let lines = format_styled_table(
        FITTING_TABLE,
        9,
        &source_markup(),
        &auto_colored_sheet(),
        Some(&under),
    );

    assert_eq!(
        lines[3],
        striped("| b    | x    |", ElementColor::Color(Color::Ansi256(236)))
    );
}

/// A sheet that stripes every table with a dim border, as the default sheet
/// draws it, and no stripe color or border of its own.
fn dim_bordered_sheet() -> MarkdownStyleSheet {
    MarkdownStyleSheet {
        table: TableStyles {
            border: Style {
                intensity: Some(Intensity::Dim),
                ..Style::default()
            },
            stripe: Some(Stripe::Always),
            ..TableStyles::default()
        },
        ..MarkdownStyleSheet::default()
    }
}

/// With no known background to shade, a striped row keeps the terminal's own
/// background, and its border is drawn at normal intensity against the dim
/// border of the other rows.
#[test]
fn a_stripe_on_an_unknown_background_is_a_normal_intensity_border() {
    let lines = format_styled_table(
        FITTING_TABLE,
        9,
        &source_markup(),
        &dim_bordered_sheet(),
        None,
    );

    assert_eq!(lines, vec![
        plain("\x1b[2m|\x1b[22m Name \x1b[2m|\x1b[22m Desc \x1b[2m|\x1b[22m"),
        plain("\x1b[2m|------|------|\x1b[22m"),
        plain("\x1b[2m|\x1b[22m a    \x1b[2m|\x1b[22m one  \x1b[2m|\x1b[22m"),
        striped("| b    | x    |", ElementColor::Default),
        plain("\x1b[2m|\x1b[22m c    \x1b[2m|\x1b[22m y    \x1b[2m|\x1b[22m"),
    ]);
}

/// The terminal's own 16 colors have no known RGB value to shade, so the row
/// keeps the background under the table and takes the normal intensity border.
#[test]
fn a_stripe_on_a_terminal_color_keeps_that_background_with_a_normal_border() {
    let under = DefaultBackground {
        color: Color::Ansi256(0),
        fill: BackgroundFill::Content,
    };

    let lines = format_styled_table(
        FITTING_TABLE,
        9,
        &source_markup(),
        &dim_bordered_sheet(),
        Some(&under),
    );

    assert_eq!(
        lines[3],
        striped("| b    | x    |", ElementColor::Color(Color::Ansi256(0)))
    );
    assert_eq!(
        lines[4].text,
        "\x1b[2m|\x1b[22m c    \x1b[2m|\x1b[22m y    \x1b[2m|\x1b[22m"
    );
}

/// A palette background whose shade maps back to itself cannot be told apart
/// from its stripe, so the row takes the normal intensity border instead.
#[test]
fn a_stripe_whose_palette_shade_collapses_takes_the_normal_border() {
    let under = DefaultBackground {
        color: Color::Ansi256(24),
        fill: BackgroundFill::Content,
    };

    let lines = format_styled_table(
        FITTING_TABLE,
        9,
        &source_markup(),
        &dim_bordered_sheet(),
        Some(&under),
    );

    assert_eq!(
        lines[3],
        striped("| b    | x    |", ElementColor::Color(Color::Ansi256(24)))
    );
}

/// A configured stripe border replaces the fallback one.
#[test]
fn a_configured_stripe_border_replaces_the_fallback() {
    let sheet = MarkdownStyleSheet {
        table: TableStyles {
            stripe: Some(Stripe::Always),
            stripe_border: Style {
                fg: Some(Color::Ansi256(5).into()),
                ..Style::default()
            },
            ..TableStyles::default()
        },
        ..MarkdownStyleSheet::default()
    };

    let lines = format_styled_table(FITTING_TABLE, 9, &source_markup(), &sheet, None);

    assert_eq!(
        lines[3].text,
        "\x1b[38;5;5m|\x1b[39m b    \x1b[38;5;5m|\x1b[39m x    \x1b[38;5;5m|\x1b[39m"
    );
}

/// A configured stripe color never falls back to the border.
#[test]
fn a_configured_stripe_color_keeps_the_border_plain() {
    let lines = format_styled_table(
        FITTING_TABLE,
        9,
        &source_markup(),
        &striped_sheet(Stripe::Always),
        None,
    );

    assert_eq!(lines[3], striped("| b    | x    |", STRIPE));
}

/// Inline code in a striped row returns to the stripe when it ends, rather than
/// to the background under the table, which would leave a gap in the stripe.
#[test]
fn inline_code_in_a_striped_row_returns_to_the_stripe() {
    let sheet = MarkdownStyleSheet {
        inline_code: Style {
            bg: Some(Color::Ansi256(100).into()),
            ..Style::default()
        },
        ..striped_sheet(Stripe::Always)
    };
    let under = DefaultBackground {
        color: Color::Ansi256(235),
        fill: BackgroundFill::Content,
    };
    let input = "| Name | Desc |\n| --- | --- |\n| a | `k` x |\n| b | `k` x |\n";

    let lines = format_styled_table(input, 9, &source_markup(), &sheet, Some(&under));

    assert_eq!(
        lines[2],
        plain("| a    | \x1b[48;5;100m`k`\x1b[48;5;235m x |")
    );
    assert_eq!(
        lines[3],
        striped("| b    | \x1b[48;5;100m`k`\x1b[48;5;236m x |", STRIPE)
    );
}

/// A header cell wider than its column is truncated, not wrapped, so the
/// separator stays on the second line.
/// A wrapped header pushes the separator down, and a markdown parser reading
/// that output promotes the header's own tail to the header row.
#[test]
fn test_wide_header_is_truncated_not_wrapped() {
    let arena = comrak::Arena::new();
    let options = comrak::Options {
        extension: comrak::options::Extension {
            table: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let input = "| Alpha heading | Beta |\n| --- | --- |\n| a | b |\n";
    let root = comrak::parse_document(&arena, input, &options);
    let table_node = root.first_child().expect("should have table");
    let theme = crate::theme::resolve(None);
    let opts = TableOptions::new(9);
    let hr_opts = crate::render::HrOptions {
        style: HrStyle::Markdown,
    };
    let result = format_table(
        table_node,
        RenderOptions {
            width: 0,
            terminal_width: None,
            table_options: &opts,
            hr_options: &hr_opts,
            theme: &theme,
            default_background: None,
            terminal_background: None,
            markup: &source_markup(),
            hyperlinks: Hyperlinks::Off,
            code_background: None,
            style_sheet: &MarkdownStyleSheet::default(),
            indent: 0,
            content: None,
        },
        None,
    )
    .map(unstriped_text)
    .expect("should format");

    assert_eq!(
        result,
        "| Alpha he… | Beta |\n|-----------|------|\n| a         | b    |\n"
    );
}

#[test]
fn test_format_aligned_table() {
    let arena = comrak::Arena::new();
    let options = comrak::Options {
        extension: comrak::options::Extension {
            table: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let input =
        "| Left | Center | Right |\n| :--- | :---: | ---: |\n| a | b | c |\n| dd | ee | ff |\n";
    let root = comrak::parse_document(&arena, input, &options);
    let table_node = root.first_child().expect("should have table");
    let theme = crate::theme::resolve(None);
    let opts = TableOptions::new(0);
    let hr_opts = crate::render::HrOptions {
        style: HrStyle::Markdown,
    };
    let result = format_table(
        table_node,
        RenderOptions {
            width: 0,
            terminal_width: None,
            table_options: &opts,
            hr_options: &hr_opts,
            theme: &theme,
            default_background: None,
            terminal_background: None,
            markup: &source_markup(),
            hyperlinks: Hyperlinks::Off,
            code_background: None,
            style_sheet: &MarkdownStyleSheet::default(),
            indent: 0,
            content: None,
        },
        None,
    )
    .map(unstriped_text)
    .expect("should format");

    // Separator should contain alignment markers.
    let lines: Vec<&str> = result.trim().lines().collect();
    let sep = lines[1];
    assert!(sep.contains(":--"), "should have left align marker: {sep}");
    assert!(sep.contains(":-"), "should have center left marker: {sep}");
    assert!(sep.contains("-:"), "should have right marker: {sep}");
}
