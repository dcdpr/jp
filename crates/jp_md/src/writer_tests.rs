use super::*;
use crate::style::{Color, ElementColor, Intensity};

/// Opening a line keeps the last two bytes of the prefix, which underflows a
/// 1-byte prefix if computed as `prefix.len() - 2`.
#[test]
fn a_single_byte_prefix_does_not_panic() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 80, None, 0);

    w.prefix.push(">", &Style::default(), AnsiState::default());

    // Force a newline so the next output opens a line behind the prefix.
    w.output("a\nb", true).unwrap();
    w.finish().unwrap();

    assert!(buf.contains('>'), "prefix byte should appear in output");
}

#[test]
fn an_empty_prefix_writes_nothing() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 80, None, 0);

    w.output("hello\nworld", true).unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "hello\nworld\n");
}

/// Characterizes the writer's default-background handling, which is driven by
/// `AnsiState`'s tracking and restore.
/// Locks the behaviour in so the compound-SGR parsing change to `AnsiState`
/// cannot silently regress the markdown path's full-width shading.
#[test]
fn default_background_is_restored_across_a_line_break() {
    let mut buf = String::new();
    let bg = DefaultBackground {
        color: Color::Ansi256(236),
        fill: BackgroundFill::Terminal,
    };
    let mut w = TerminalWriter::new(&mut buf, 0, Some(&bg), 0);

    w.output("one\ntwo", true).unwrap();
    w.finish().unwrap();

    assert!(
        buf.contains("\x1b[K"),
        "lines are erased to the edge: {buf:?}"
    );
    assert!(
        buf.contains("one") && buf.contains("two"),
        "content present: {buf:?}"
    );
    // The background must be re-established after the newline, so the second
    // line still renders shaded.
    let after_newline = buf.split_once('\n').map_or("", |(_, rest)| rest);
    assert!(
        after_newline.contains("48;5;236"),
        "background restored on the next line: {buf:?}"
    );
}

fn dim() -> Style {
    Style {
        intensity: Some(Intensity::Dim),
        ..Style::default()
    }
}

fn bold() -> Style {
    Style {
        intensity: Some(Intensity::Bold),
        ..Style::default()
    }
}

#[test]
fn pop_style_returns_to_the_style_underneath() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 0, None, 0);

    w.push_style(&bold()).unwrap();
    w.output("a", false).unwrap();
    w.push_style(&dim()).unwrap();
    w.output("b", false).unwrap();
    w.pop_style().unwrap();
    w.output("c", false).unwrap();
    w.pop_style().unwrap();
    w.finish().unwrap();

    // Closing dim also closes bold on the terminal, so bold is opened again.
    assert_eq!(buf, "\x1b[1ma\x1b[22m\x1b[2mb\x1b[22m\x1b[1mc\x1b[22m\n");
}

#[test]
fn a_style_that_changes_nothing_writes_nothing() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 0, None, 0);

    w.push_style(&bold()).unwrap();
    w.push_style(&bold()).unwrap();
    w.output("a", false).unwrap();
    w.pop_style().unwrap();
    w.output("b", false).unwrap();
    w.pop_style().unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "\x1b[1mab\x1b[22m\n");
}

#[test]
fn an_unstyled_marker_is_drawn_like_the_text_around_it() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 0, None, 0);

    w.push_style(&bold()).unwrap();
    w.write_marker("> ", &Style::default()).unwrap();
    w.output("a", false).unwrap();
    w.pop_style().unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "\x1b[1m> a\x1b[22m\n");
}

#[test]
fn a_styled_marker_sets_the_surrounding_style_aside() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 0, None, 0);

    w.push_style(&bold()).unwrap();
    w.write_marker("> ", &dim()).unwrap();
    w.output("a", false).unwrap();
    w.pop_style().unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "\x1b[1m\x1b[22m\x1b[2m> \x1b[22m\x1b[1ma\x1b[22m\n");
}

#[test]
fn a_marker_takes_the_attributes_it_inherits_from_the_text_around_it() {
    let colored_bold = Style {
        fg: Some(Color::Ansi256(4).into()),
        intensity: Some(Intensity::Bold),
        ..Style::default()
    };

    // The marker asks for the color of the text around it and for an underline
    // of its own. It gets both, and not the bold it did not ask for.
    let marker = Style {
        fg: Some(ElementColor::Inherit),
        underline: Some(true),
        ..Style::default()
    };

    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 0, None, 0);
    w.push_style(&colored_bold).unwrap();
    w.write_marker("> ", &marker).unwrap();
    w.output("a", false).unwrap();
    w.pop_style().unwrap();
    w.finish().unwrap();

    assert_eq!(
        buf,
        "\x1b[1m\x1b[38;5;4m\x1b[22m\x1b[4m> \x1b[1m\x1b[24ma\x1b[22m\x1b[39m\n"
    );

    // Inheriting the intensity keeps the bold, and leaves the color out.
    let marker = Style {
        intensity: Some(Intensity::Inherit),
        underline: Some(true),
        ..Style::default()
    };

    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 0, None, 0);
    w.push_style(&colored_bold).unwrap();
    w.write_marker("> ", &marker).unwrap();
    w.output("a", false).unwrap();
    w.pop_style().unwrap();
    w.finish().unwrap();

    assert_eq!(
        buf,
        "\x1b[1m\x1b[38;5;4m\x1b[4m\x1b[39m> \x1b[24m\x1b[38;5;4ma\x1b[22m\x1b[39m\n"
    );
}

#[test]
fn a_marker_that_only_inherits_is_drawn_like_the_text_around_it() {
    let marker = Style {
        fg: Some(ElementColor::Inherit),
        intensity: Some(Intensity::Inherit),
        ..Style::default()
    };

    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 0, None, 0);
    w.push_style(&bold()).unwrap();
    w.write_marker("> ", &marker).unwrap();
    w.output("a", false).unwrap();
    w.pop_style().unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "\x1b[1m> a\x1b[22m\n");
}

#[test]
fn a_styled_marker_keeps_the_background() {
    let mut buf = String::new();
    let bg = DefaultBackground {
        color: Color::Ansi256(236),
        fill: BackgroundFill::Content,
    };
    let mut w = TerminalWriter::new(&mut buf, 0, Some(&bg), 0);

    w.write_marker("> ", &dim()).unwrap();
    w.output("a", false).unwrap();
    w.finish().unwrap();

    // No background escape is written around the marker: it was never left.
    assert_eq!(buf, "\x1b[2m> \x1b[22ma\x1b[0m\n");
}

#[test]
fn a_styled_marker_after_a_line_break_is_styled_on_its_own_line() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 80, None, 0);

    w.output("a", false).unwrap();
    w.breaks.cr();
    w.write_marker("> ", &dim()).unwrap();
    w.output("b", false).unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "a\n\x1b[2m> \x1b[22mb\n");
}

#[test]
fn a_styled_prefix_run_is_drawn_on_every_line() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 0, None, 0);

    w.prefix.push("| ", &dim(), AnsiState::default());
    w.output("a\nb", false).unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "\x1b[2m| \x1b[22ma\n\x1b[2m| \x1b[22mb\n");
}

#[test]
fn a_styled_prefix_run_is_drawn_on_a_wrapped_line() {
    let mut buf = String::new();
    // Nine columns hold the prefix and two of the three words.
    let mut w = TerminalWriter::new(&mut buf, 9, None, 0);

    w.prefix.push("| ", &dim(), AnsiState::default());
    w.output("aaa bbb ccc", true).unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "\x1b[2m| \x1b[22maaa bbb\n\x1b[2m| \x1b[22mccc\n");
}

#[test]
fn popping_a_prefix_drops_its_styled_run() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 0, None, 0);

    w.prefix.push("  ", &Style::default(), AnsiState::default());
    w.prefix.push("| ", &dim(), AnsiState::default());
    w.prefix.pop(2);
    w.output("a", false).unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "  a\n");
}

fn underline() -> Style {
    Style {
        underline: Some(true),
        ..Style::default()
    }
}

#[test]
fn an_escape_after_the_last_space_moves_to_the_wrapped_line() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 10, None, 0);

    w.output("abcdef ghi", true).unwrap();
    w.push_style(&bold()).unwrap();
    w.output("bold", true).unwrap();
    w.pop_style().unwrap();
    w.finish().unwrap();

    // Bold opens after the breakable space, so it moves with `ghi` and never
    // reaches the first line.
    assert_eq!(buf, "abcdef\nghi\x1b[1mbold\x1b[22m\n");
}

#[test]
fn an_escape_at_the_break_stays_on_the_first_line() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 8, None, 0);

    w.push_style(&bold()).unwrap();
    w.output("aaa", true).unwrap();
    w.pop_style().unwrap();
    w.output(" bbbbbb", true).unwrap();
    w.finish().unwrap();

    // Bold closes exactly where the line breaks, so the first line closes it
    // and the second line opens with nothing to restore.
    assert_eq!(buf, "\x1b[1maaa\x1b[22m\nbbbbbb\n");
}

#[test]
fn styles_open_across_two_wraps_are_restored_on_each_line() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 5, None, 0);

    w.push_style(&bold()).unwrap();
    w.push_style(&underline()).unwrap();
    w.output("aaaa bbbb cccc", true).unwrap();
    w.pop_style().unwrap();
    w.pop_style().unwrap();
    w.finish().unwrap();

    // The second wrap must reconstruct both attributes from the compound
    // restore sequence emitted by the first wrap.
    assert_eq!(
        buf,
        concat!(
            "\x1b[1m\x1b[4maaaa\x1b[0m\n",
            "\x1b[1m\x1b[4mbbbb\x1b[0m\n",
            "\x1b[1m\x1b[4mcccc\x1b[24m\x1b[22m\n",
        )
    );
}

#[test]
fn a_hyperlink_open_across_two_wraps_is_linked_on_each_line() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 5, None, 0);

    let end = w.link.set(Some("https://e.example"));
    w.write_escape(end).unwrap();
    w.output("aaaa bbbb cccc", true).unwrap();
    let end = w.link.set(None);
    w.write_escape(end).unwrap();
    w.finish().unwrap();

    assert_eq!(
        buf,
        "\x1b]8;;https://e.example\x07aaaa\x1b]8;;\x07\n\
         \x1b]8;;https://e.example\x07bbbb\x1b]8;;\x07\n\
         \x1b]8;;https://e.example\x07cccc\x1b]8;;\x07\n"
    );
}

#[test]
fn a_blank_line_holds_no_inline_style_open_for_the_next_line() {
    let mut buf = String::new();
    let bg = DefaultBackground {
        color: Color::Ansi256(236),
        fill: BackgroundFill::Column(6),
    };
    let mut w = TerminalWriter::new(&mut buf, 20, Some(&bg), 0);

    w.write_escape("\x1b[48;5;236m").unwrap();
    w.output("a\n", true).unwrap();
    w.breaks.blankline();
    w.push_style(&underline()).unwrap();
    w.output("b", true).unwrap();
    w.pop_style().unwrap();
    w.finish().unwrap();

    // The underline opens on the line it styles. The blank line before it is
    // padded on the background alone, so its padding is not underlined.
    assert_eq!(
        buf,
        concat!(
            "\x1b[48;5;236ma\x1b[48;5;236m     \x1b[0m\n",
            "\x1b[48;5;236m\x1b[48;5;236m      \x1b[0m\n",
            "\x1b[4m\x1b[48;5;236mb\x1b[24m\x1b[48;5;236m     \x1b[0m\n",
        )
    );
}

#[test]
fn a_style_opened_before_a_pending_line_break_opens_on_the_next_line() {
    let mut buf = String::new();
    let bg = DefaultBackground {
        color: Color::Ansi256(236),
        fill: BackgroundFill::Column(6),
    };
    let mut w = TerminalWriter::new(&mut buf, 20, Some(&bg), 0);

    w.write_escape("\x1b[48;5;236m").unwrap();
    w.output("a", true).unwrap();
    w.breaks.cr();
    w.push_style(&underline()).unwrap();
    w.output("b", true).unwrap();
    w.pop_style().unwrap();
    w.finish().unwrap();

    // The underline applies to `b`; emitting it before the line break would
    // underline the background fill padding on `a`'s line.
    assert_eq!(
        buf,
        concat!(
            "\x1b[48;5;236ma\x1b[48;5;236m     \x1b[0m\n",
            "\x1b[4m\x1b[48;5;236mb\x1b[24m\x1b[48;5;236m     \x1b[0m\n",
        )
    );
}

#[test]
fn a_style_closed_before_a_pending_line_break_closes_on_its_own_line() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 20, None, 0);

    w.push_style(&underline()).unwrap();
    w.output("a", true).unwrap();
    w.breaks.cr();
    w.pop_style().unwrap();
    w.output("b", true).unwrap();
    w.finish().unwrap();

    // The line break only resets attributes active in `attrs`, so `pop_style`
    // must emit the closing escape on `a`'s line rather than deferring it.
    assert_eq!(buf, "\x1b[4ma\x1b[24m\nb\n");
}

#[test]
fn a_column_fill_pads_every_wrapped_line() {
    let mut buf = String::new();
    let bg = DefaultBackground {
        color: Color::Ansi256(236),
        fill: BackgroundFill::Column(8),
    };
    let mut w = TerminalWriter::new(&mut buf, 5, Some(&bg), 0);

    w.write_escape("\x1b[48;5;236m").unwrap();
    w.output("aaaa bbbb cccc", true).unwrap();
    w.finish().unwrap();

    assert_eq!(
        buf,
        "\x1b[48;5;236maaaa\x1b[48;5;236m    \x1b[0m\n\x1b[48;5;236mbbbb\x1b[48;5;236m    \
         \x1b[0m\n\x1b[48;5;236mcccc\x1b[48;5;236m    \x1b[0m\n"
    );
}

#[test]
fn raw_output_after_a_blank_line_request_starts_after_a_blank_line() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 20, None, 0);

    w.output("a", true).unwrap();
    w.breaks.blankline();
    w.write_raw("code\n", None).unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "a\n\ncode\n");
}

#[test]
fn raw_output_in_a_tight_list_item_starts_on_the_next_line() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 20, None, 0);

    w.breaks.in_tight_list_item = true;
    w.output("a", true).unwrap();
    w.breaks.blankline();
    w.write_raw("code\n", None).unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "a\ncode\n");
}

#[test]
fn raw_output_flushes_the_pending_line_first() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 20, None, 0);

    w.push_style(&bold()).unwrap();
    w.output("aaa bbb", true).unwrap();
    w.pop_style().unwrap();
    w.breaks.cr();
    w.write_raw("code\n", None).unwrap();
    w.output("ccc", true).unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "\x1b[1maaa bbb\x1b[22m\ncode\nccc\n");
}
