use super::*;
use crate::style::{Color, ElementColor, Intensity};

/// Regression test: a 1-byte prefix used to underflow in `write_prefix` because
/// `prefix.len() - 2` wraps to `usize::MAX`.
#[test]
fn write_prefix_single_byte_no_panic() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 80, None, 0);

    w.prefix.push(">", &Style::default(), None);

    // Force a newline so the next output triggers write_prefix.
    w.output("a\nb", true).unwrap();
    w.finish().unwrap();

    assert!(buf.contains('>'), "prefix byte should appear in output");
}

/// Sanity check: empty prefix still works (was already guarded by early
/// return).
#[test]
fn write_prefix_empty() {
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
    w.cr();
    w.write_marker("> ", &dim()).unwrap();
    w.output("b", false).unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "a\n\x1b[2m> \x1b[22mb\n");
}

#[test]
fn a_styled_prefix_run_is_drawn_on_every_line() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 0, None, 0);

    w.prefix.push("| ", &dim(), None);
    w.output("a\nb", false).unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "\x1b[2m| \x1b[22ma\n\x1b[2m| \x1b[22mb\n");
}

#[test]
fn a_styled_prefix_run_is_drawn_on_a_wrapped_line() {
    let mut buf = String::new();
    // Nine columns hold the prefix and two of the three words.
    let mut w = TerminalWriter::new(&mut buf, 9, None, 0);

    w.prefix.push("| ", &dim(), None);
    w.output("aaa bbb ccc", true).unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "\x1b[2m| \x1b[22maaa bbb\n\x1b[2m| \x1b[22mccc\n");
}

#[test]
fn popping_a_prefix_drops_its_styled_run() {
    let mut buf = String::new();
    let mut w = TerminalWriter::new(&mut buf, 0, None, 0);

    w.prefix.push("  ", &Style::default(), None);
    w.prefix.push("| ", &dim(), None);
    w.prefix.pop(2);
    w.output("a", false).unwrap();
    w.finish().unwrap();

    assert_eq!(buf, "  a\n");
}
