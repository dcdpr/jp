use jp_term::{
    ansi::{Segment, segments, visible_text, visual_width},
    background::{BackgroundFill, DefaultBackground},
    osc::hyperlink_after,
    sanitize::{ContentClass, SanitizeMode},
};

use crate::{
    display::{DisplayMode, DisplayOverrides, HeadingMarkers, Hyperlinks},
    format::{Formatter, TerminalOptions},
    style::{
        BlockquoteStyles, CodeBlockStyles, Color, ElementColor, HeadingStyles, Intensity,
        LinkStyles, MarkdownStyleSheet, Stripe, Style, TableStyles, TaskCheckboxStyles,
    },
};

/// Foreground of quoted text under the default theme.
const QUOTE_FG: &str = "\x1b[38;2;146;131;116m";

/// Foreground of code quoted in prose under the default theme: its color for
/// inline raw markup.
const CODE_FG: &str = "\x1b[38;2;250;189;47m";

/// Background of code under the default theme, gruvbox-dark: its background
/// `#282828`, moved 10% of the way toward its foreground `#ebdbb2`.
const CODE_BG: &str = "\x1b[48;2;60;58;54m";

/// Foreground of code without highlighting under the default theme: the color
/// its highlighter gives a token it has no rule for, `#89816d`.
const PLAIN_FG: &str = "\x1b[38;2;137;129;109m";

/// Opens the dim style syntax characters are drawn in.
const DIM: &str = "\x1b[2m";

/// Closes it again.
const UNDIM: &str = "\x1b[22m";

/// A code fence of three backticks, dim.
const FENCE: &str = "\x1b[2m```\x1b[22m";

fn rendered_formatter() -> Formatter {
    Formatter::new().display_mode(DisplayMode::Rendered)
}

fn render(input: &str) -> String {
    rendered_formatter().format_terminal(input).unwrap()
}

fn render_with_theme(theme: &str, input: &str) -> String {
    Formatter::new()
        .theme(Some(theme))
        .display_mode(DisplayMode::Rendered)
        .format_terminal(input)
        .unwrap()
}

fn source_with_theme(theme: &str, input: &str) -> String {
    Formatter::new()
        .theme(Some(theme))
        .format_terminal(input)
        .unwrap()
}

// The `ansi`, `base16` and `base16-256` themes name colors through the
// terminal's palette: `ansi` uses the terminal's default foreground and
// background, the other two palette entries 7 and 0. Their color for inline raw
// markup is palette entry 2.

#[test]
fn rendered_inline_code_takes_palette_colors_from_a_palette_theme() {
    // `base16-256` has palette entry 18 as its gutter background.
    assert_eq!(
        render_with_theme("base16-256", "`x`"),
        "\x1b[38;5;2m\x1b[48;5;18m x \x1b[39m\x1b[49m\n"
    );
}

#[test]
fn rendered_inline_code_without_a_background_is_not_padded() {
    // `ansi` has no background but the terminal's own, so the span is marked
    // by its color alone, and padding it would leave stray spaces.
    assert_eq!(
        render_with_theme("ansi", "Run `x` now."),
        "Run \x1b[38;5;2mx\x1b[39m now.\n"
    );
}

#[test]
fn rendered_code_block_takes_the_gutter_background_of_a_palette_theme() {
    // `base16` has palette entry 10 as its gutter background, and writes code
    // without highlighting in its plain foreground, palette entry 7.
    assert_eq!(
        render_with_theme("base16", "```\nplain\n```\n"),
        "\x1b[48;5;10m\x1b[0m\n\x1b[48;5;10m\x1b[38;5;7mplain\x1b[0m\n\x1b[48;5;10m\x1b[0m\n"
    );
}

#[test]
fn rendered_code_block_keeps_its_fences_without_a_background_to_replace_them() {
    assert_eq!(
        render_with_theme("ansi", "```\nplain\n```\n"),
        format!("{FENCE}\nplain\n{FENCE}\n")
    );
}

#[test]
fn source_inline_code_takes_palette_colors_from_a_palette_theme() {
    // `base16` has palette entry 10 as its gutter background.
    assert_eq!(
        source_with_theme("base16", "`x`"),
        format!("{DIM}\x1b[38;5;2m\x1b[48;5;10m`{UNDIM}x{DIM}`{UNDIM}\x1b[39m\x1b[49m\n")
    );
}

#[test]
fn source_inline_code_is_marked_by_its_color_under_a_theme_on_the_default_background() {
    assert_eq!(
        source_with_theme("ansi", "`x`"),
        format!("{DIM}\x1b[38;5;2m`{UNDIM}x{DIM}`{UNDIM}\x1b[39m\n")
    );
}

#[test]
fn source_quote_takes_the_palette_foreground_of_a_palette_theme() {
    // `base16` has palette entry 8 as its gutter foreground. The marker is dim
    // in the terminal's own color.
    assert_eq!(
        source_with_theme("base16", "> hi"),
        format!("\x1b[38;5;8m{DIM}\x1b[39m> {UNDIM}\x1b[38;5;8mhi\x1b[39m\n")
    );
}

#[test]
fn source_quote_has_no_color_under_a_theme_on_the_default_foreground() {
    assert_eq!(
        source_with_theme("ansi", "> hi"),
        format!("{DIM}> {UNDIM}hi\n")
    );
}

// Under `ansi`, `let` and `=` are palette entry 5 and a number palette entry 3.
// The other tokens are in the terminal's default color, which ends the color
// of the token before them.

#[test]
fn highlighted_code_takes_palette_colors_from_a_palette_theme() {
    assert_eq!(
        source_with_theme("ansi", "```rust\nlet x = 1;\n```\n"),
        format!(
            "{FENCE}\x1b[38;5;2mrust\x1b[39m\n\x1b[38;5;5mlet\x1b[39m x \x1b[38;5;5m=\x1b[39m \
             \x1b[38;5;3m1\x1b[39m;\x1b[39m\n\x1b[0m{FENCE}\n"
        )
    );
}

#[test]
fn streamed_code_line_takes_palette_colors_from_a_palette_theme() {
    let formatter = Formatter::new().theme(Some("ansi"));
    let mut state = formatter.begin_code_block("rust");

    assert_eq!(
        formatter.render_code_line("let x = 1;\n", &mut state, None, 0),
        "\x1b[38;5;5mlet\x1b[39m x \x1b[38;5;5m=\x1b[39m \x1b[38;5;3m1\x1b[39m;\x1b[39m\n\x1b[0m"
    );
}

#[test]
fn streamed_code_block_keeps_its_fences_without_a_background_to_replace_them() {
    let formatter = Formatter::new()
        .theme(Some("ansi"))
        .display_mode(DisplayMode::Rendered);

    assert_eq!(
        formatter.render_code_block_start("```rust", "rust", None, 0),
        format!("{FENCE}{DIM}\x1b[38;5;2mrust{UNDIM}\x1b[39m\n")
    );
    assert_eq!(
        formatter.render_code_block_end("```", None, 0),
        format!("{FENCE}\n")
    );
}

#[test]
fn an_ordered_item_gives_back_the_indent_it_took() {
    // Item 9 indents its text by three columns and item 10 by four. Leaving
    // item 9 has to take three off again, or the quote marker goes with it.
    assert_eq!(
        visible_text(
            &Formatter::with_width(0)
                .format_terminal("> 9. nine\n> 10. ten\n")
                .unwrap()
        ),
        "> 9. nine\n> 10. ten\n"
    );
}

#[test]
fn rendered_emphasis_keeps_the_style_and_drops_the_delimiters() {
    assert_eq!(render("Hello **World**!"), "Hello \x1b[1mWorld\x1b[22m!\n");
    assert_eq!(render("Hello *World*!"), "Hello \x1b[3mWorld\x1b[23m!\n");
    assert_eq!(render("Hello ~~World~~!"), "Hello \x1b[9mWorld\x1b[29m!\n");
    assert_eq!(render("Hello __World__!"), "Hello \x1b[4mWorld\x1b[24m!\n");
    assert_eq!(
        render("***Hello***!"),
        "\x1b[1m\x1b[3mHello\x1b[22m\x1b[23m!\n"
    );
}

#[test]
fn rendered_inline_code_is_a_padded_span_in_the_theme_colors() {
    assert_eq!(
        render("Run `cargo test` now."),
        format!("Run {CODE_FG}{CODE_BG} cargo test \x1b[39m\x1b[49m now.\n")
    );
}

#[test]
fn rendered_inline_code_stands_out_inside_bold_text() {
    assert_eq!(
        render("**Run `x` now.**"),
        format!("\x1b[1mRun {CODE_FG}{CODE_BG} x \x1b[39m\x1b[49m now.\x1b[22m\n")
    );
}

#[test]
fn rendered_inline_code_takes_the_string_color_of_a_theme_without_one_for_raw_markup() {
    // Solarized colors strings `#2aa198` and has no rule for raw markup. Its
    // background is `#002b36` and its foreground `#839496`.
    let rendered = Formatter::new()
        .theme(Some("Solarized (dark)"))
        .display_mode(DisplayMode::Rendered)
        .format_terminal("`x`")
        .unwrap();

    assert_eq!(
        rendered,
        "\x1b[38;2;42;161;152m\x1b[48;2;13;54;64m x \x1b[39m\x1b[49m\n"
    );
}

#[test]
fn source_inline_code_is_in_the_code_colors_with_dim_backticks() {
    assert_eq!(
        Formatter::new().format_terminal("`x`").unwrap(),
        format!("{DIM}{CODE_FG}{CODE_BG}`{UNDIM}x{DIM}`{UNDIM}\x1b[39m\x1b[49m\n")
    );
}

#[test]
fn rendered_inline_code_takes_a_configured_background() {
    let formatter = rendered_formatter().style_sheet(MarkdownStyleSheet {
        inline_code: Style {
            bg: Some(Color::Ansi256(236).into()),
            ..Style::default()
        },
        ..MarkdownStyleSheet::default()
    });

    assert_eq!(
        formatter.format_terminal("Run `x`.").unwrap(),
        format!("Run {CODE_FG}\x1b[48;5;236m x \x1b[39m\x1b[49m.\n")
    );
}

#[test]
fn rendered_inline_code_returns_to_the_default_background() {
    let options = TerminalOptions {
        default_background: Some(DefaultBackground {
            color: Color::Ansi256(236),
            fill: BackgroundFill::Content,
        }),
        suppress_trailing_separator: true,
        ..TerminalOptions::default()
    };

    assert_eq!(
        Formatter::with_width(0)
            .display_mode(DisplayMode::Rendered)
            .format_terminal_with("a `b` c\n", &options)
            .unwrap(),
        format!("\x1b[48;5;236ma {CODE_FG}{CODE_BG} b \x1b[39m\x1b[48;5;236m c\x1b[0m\n")
    );
}

#[test]
fn rendered_top_level_heading_has_no_marker() {
    assert_eq!(
        render("# Title"),
        "\x1b[1m\x1b[38;5;5mTitle\x1b[22m\x1b[39m\n"
    );
}

#[test]
fn rendered_lower_headings_keep_a_dim_marker() {
    assert_eq!(
        render("## Sub"),
        "\x1b[2m## \x1b[22m\x1b[1m\x1b[38;5;6mSub\x1b[22m\x1b[39m\n"
    );
    assert_eq!(
        render("### Third"),
        "\x1b[2m### \x1b[22m\x1b[1m\x1b[38;5;2mThird\x1b[22m\x1b[39m\n"
    );
    // Levels four to six have no color of their own.
    assert_eq!(
        render("#### Deep"),
        "\x1b[2m#### \x1b[22m\x1b[1mDeep\x1b[22m\n"
    );
}

#[test]
fn rendered_bullets_are_dim_dots() {
    assert_eq!(
        render("- one\n- two\n"),
        "\x1b[2m• \x1b[22mone\n\x1b[2m• \x1b[22mtwo\n"
    );
}

#[test]
fn rendered_nested_bullets_indent_under_their_parent() {
    assert_eq!(
        render("- one\n  - two\n"),
        "\x1b[2m• \x1b[22mone\n  \x1b[2m• \x1b[22mtwo\n"
    );
}

#[test]
fn rendered_loose_items_keep_a_blank_line_between_them() {
    assert_eq!(
        render("- one\n\n- two\n"),
        format!("{DIM}• {UNDIM}one\n\n{DIM}• {UNDIM}two\n")
    );
}

#[test]
fn a_tight_list_nested_in_a_loose_one_stays_tight() {
    // The outer items are separated by blank lines, the inner ones are not, and
    // the outer list is loose again once the inner one ends.
    assert_eq!(
        render("- one\n\n- two\n  - a\n  - b\n\n- three\n"),
        format!(
            concat!(
                "{DIM}• {UNDIM}one\n",
                "\n",
                "{DIM}• {UNDIM}two\n",
                "  \n",
                "  {DIM}• {UNDIM}a\n",
                "  {DIM}• {UNDIM}b\n",
                "\n",
                "{DIM}• {UNDIM}three\n",
            ),
            DIM = DIM,
            UNDIM = UNDIM,
        )
    );
}

#[test]
fn a_paragraph_after_a_tight_list_is_set_off_by_a_blank_line() {
    assert_eq!(
        render("- one\n- two\n\nafter\n"),
        format!("{DIM}• {UNDIM}one\n{DIM}• {UNDIM}two\n\nafter\n")
    );
}

#[test]
fn rendered_ordered_items_keep_their_numbers() {
    assert_eq!(render("1. one\n2. two\n"), "1. one\n2. two\n");
}

#[test]
fn rendered_quote_opens_with_a_dim_bar() {
    assert_eq!(
        render("> Hello World!"),
        format!("{QUOTE_FG}\x1b[2m\x1b[39m│ \x1b[22m{QUOTE_FG}Hello World!\x1b[39m\n")
    );
}

#[test]
fn rendered_quote_bar_repeats_on_wrapped_lines() {
    let rendered = Formatter::with_width(20)
        .display_mode(DisplayMode::Rendered)
        .format_terminal("> one two three four five six")
        .unwrap();

    assert_eq!(
        rendered,
        format!(
            "{QUOTE_FG}\x1b[2m\x1b[39m│ \x1b[22m{QUOTE_FG}one two three \
             four\x1b[0m\n{QUOTE_FG}\x1b[2m\x1b[39m│ \x1b[22m{QUOTE_FG}five six\x1b[39m\n"
        )
    );
}

#[test]
fn rendered_quote_bar_does_not_take_the_style_of_the_text_it_precedes() {
    // The second line opens inside bold text. Its bar is dim and nothing
    // else, and the bold is back in effect for the text after it.
    let rendered = Formatter::with_width(20)
        .display_mode(DisplayMode::Rendered)
        .format_terminal("> **one two three four five six**")
        .unwrap();
    let second_line = rendered.lines().nth(1).unwrap();

    assert_eq!(
        second_line,
        format!("{QUOTE_FG}\x1b[2m\x1b[39m│ \x1b[22m{QUOTE_FG}\x1b[1mfive six\x1b[22m\x1b[39m")
    );
}

/// A quote whose body has a background of its own draws every marker on it, on
/// wrapped lines as on the first.
#[test]
fn a_quote_marker_keeps_the_body_background_on_wrapped_lines() {
    let rendered = Formatter::with_width(12)
        .style_sheet(MarkdownStyleSheet {
            blockquote: BlockquoteStyles {
                body: Style {
                    bg: Some(Color::Ansi256(52).into()),
                    ..Style::default()
                },
                ..BlockquoteStyles::default()
            },
            ..MarkdownStyleSheet::default()
        })
        .format_terminal("> one two three")
        .unwrap();

    assert_eq!(
        rendered,
        format!(
            "{QUOTE_FG}\x1b[48;5;52m{DIM}\x1b[39m> {UNDIM}{QUOTE_FG}one \
             two\x1b[0m\n{QUOTE_FG}\x1b[48;5;52m{DIM}\x1b[39m> \
             {UNDIM}{QUOTE_FG}three\x1b[39m\x1b[49m\n"
        )
    );
}

#[test]
fn rendered_quote_bar_repeats_on_the_blank_line_between_paragraphs() {
    let rendered = Formatter::with_width(0)
        .display_mode(DisplayMode::Rendered)
        .format_terminal("> one\n>\n> two\n")
        .unwrap();

    assert_eq!(visible_text(&rendered), "│ one\n│ \n│ two\n");
}

#[test]
fn rendered_link_shows_its_label_and_then_its_destination() {
    assert_eq!(
        render("See [the docs](https://example.com/docs) now."),
        "See \x1b[38;5;4mthe docs\x1b[39m \x1b[2m(https://example.com/docs)\x1b[22m now.\n"
    );
}

/// A label that opens with its destination and goes on is a link like any
/// other: every part of the label is shown.
#[test]
fn a_link_whose_label_starts_with_its_destination_keeps_its_whole_label() {
    let input = "[Makefile`:42`](Makefile)";

    // Rendered inline code is padded on its background.
    assert_eq!(visible_text(&render(input)), "Makefile :42  (Makefile)\n");
    assert_eq!(
        visible_text(&Formatter::new().format_terminal(input).unwrap()),
        "[Makefile`:42`](Makefile)\n"
    );
}

/// `<...>` reads back as a link only around a URL with a scheme or an email
/// address, so a destination without one is written as an inline link.
#[test]
fn a_link_to_a_path_is_written_as_an_inline_link_in_source() {
    let source = Formatter::new();

    assert_eq!(
        visible_text(&source.format_terminal("[Makefile](Makefile)").unwrap()),
        "[Makefile](Makefile)\n"
    );
    assert_eq!(
        visible_text(&source.format_terminal("<https://example.com>").unwrap()),
        "<https://example.com>\n"
    );
    assert_eq!(
        visible_text(&source.format_terminal("<me@example.com>").unwrap()),
        "<me@example.com>\n"
    );

    // Rendered, the label is the destination, so it is shown once.
    assert_eq!(visible_text(&render("[Makefile](Makefile)")), "Makefile\n");
}

#[test]
fn rendered_link_shows_its_destination_once_when_the_label_is_the_destination() {
    let expected = "\x1b[38;5;4mhttps://example.com\x1b[39m\n";

    assert_eq!(render("<https://example.com>"), expected);
    assert_eq!(
        render("[https://example.com](https://example.com)"),
        expected
    );
    assert_eq!(
        render("[https://example.com](https://example.com \"title\")"),
        expected
    );
}

/// Replace OSC 8 start/end sequences with `{link:<uri>}` and `{/link}` and
/// strip all other escape sequences.
fn link_markers(rendered: &str) -> String {
    segments(rendered)
        .map(|segment| match segment {
            Segment::Text(text) => text.to_owned(),
            Segment::Escape(escape) => match hyperlink_after(escape, None) {
                Some(start) => format!(
                    "{{link:{}}}",
                    start
                        .trim_start_matches("\x1b]8;;")
                        .trim_end_matches('\x07')
                ),
                None if escape.starts_with("\x1b]8;") => "{/link}".to_owned(),
                None => String::new(),
            },
        })
        .collect()
}

fn render_linked(hyperlinks: Hyperlinks, width: usize, input: &str) -> String {
    Formatter::with_width(width)
        .display_mode(DisplayMode::Rendered)
        .hyperlinks(hyperlinks)
        .format_terminal(input)
        .unwrap()
}

#[test]
fn a_rendered_link_label_is_an_underlined_hyperlink_followed_by_its_url() {
    assert_eq!(
        render_linked(
            Hyperlinks::ShowUrl,
            80,
            "See [the docs](https://example.com/docs) now."
        ),
        "See \x1b[4m\x1b[38;5;4m\x1b]8;;https://example.com/docs\x07the docs\x1b[24m\x1b[39m\
         \x1b]8;;\x07 \x1b[2m(https://example.com/docs)\x1b[22m now.\n"
    );
}

#[test]
fn hide_url_omits_the_url_after_a_linked_label() {
    let rendered = render_linked(
        Hyperlinks::HideUrl,
        80,
        "See [the docs](https://example.com/docs) now.",
    );

    assert_eq!(
        link_markers(&rendered),
        "See {link:https://example.com/docs}the docs{/link} now.\n"
    );
}

#[test]
fn a_link_without_a_scheme_is_never_a_hyperlink() {
    // A relative path gives the terminal nothing to open, so the label stays
    // plain, keeps its URL, and is not underlined.
    let rendered = render_linked(Hyperlinks::HideUrl, 80, "[the file](src/lib.rs)");

    assert_eq!(
        rendered,
        "\x1b[38;5;4mthe file\x1b[39m \x1b[2m(src/lib.rs)\x1b[22m\n"
    );
}

#[test]
fn hide_url_keeps_the_url_of_a_link_with_an_empty_label() {
    // An empty label has no clickable text, so the URL stays visible.
    let rendered = render_linked(
        Hyperlinks::HideUrl,
        80,
        "Release notes: [](https://e.example/notes)",
    );

    assert_eq!(
        rendered,
        "Release notes: \x1b[4m\x1b[38;5;4m\x1b[24m\x1b[39m \x1b[2m(https://e.example/notes)\x1b[22m\n"
    );
}

#[test]
fn a_link_with_any_scheme_is_a_hyperlink() {
    // The terminal, not the renderer, decides which schemes it opens.
    let rendered = render_linked(Hyperlinks::HideUrl, 80, "[open](vscode://file/a.rs)");

    assert_eq!(
        link_markers(&rendered),
        "{link:vscode://file/a.rs}open{/link}\n"
    );
}

#[test]
fn a_linked_autolink_and_email_keep_their_full_target() {
    assert_eq!(
        link_markers(&render_linked(
            Hyperlinks::ShowUrl,
            80,
            "<https://example.com> and <me@example.com>"
        )),
        "{link:https://example.com}https://example.com{/link} and \
         {link:mailto:me@example.com}me@example.com{/link}\n"
    );
}

#[test]
fn a_configured_underline_overrides_the_hyperlink_underline() {
    let sheet = |underline| MarkdownStyleSheet {
        link: LinkStyles {
            label: Style {
                underline: Some(underline),
                ..Style::default()
            },
            ..LinkStyles::default()
        },
        ..MarkdownStyleSheet::default()
    };
    let linked = |underline, hyperlinks| {
        Formatter::new()
            .display_mode(DisplayMode::Rendered)
            .hyperlinks(hyperlinks)
            .style_sheet(sheet(underline))
            .format_terminal("[a](https://b.example)")
            .unwrap()
    };

    assert_eq!(
        linked(false, Hyperlinks::ShowUrl),
        "\x1b[38;5;4m\x1b]8;;https://b.example\x07a\x1b[39m\x1b]8;;\x07 \
         \x1b[2m(https://b.example)\x1b[22m\n"
    );
    assert_eq!(
        linked(true, Hyperlinks::Off),
        "\x1b[4m\x1b[38;5;4ma\x1b[24m\x1b[39m \x1b[2m(https://b.example)\x1b[22m\n"
    );
}

#[test]
fn a_wrapped_label_is_linked_on_each_line_without_its_prefix() {
    // The quote bar opens every line, and is not part of the link; neither is
    // the line break.
    let rendered = render_linked(
        Hyperlinks::ShowUrl,
        14,
        "> see [alpha beta gamma](https://e.example)",
    );

    assert_eq!(
        link_markers(&rendered),
        "│ see {link:https://e.example}alpha{/link}\n\
         │ {link:https://e.example}beta gamma{/link}\n\
         │ (https://e.example)\n"
    );
}

// The list indent that opens a continuation line belongs to the list item, not
// to the inline span interrupted by the line break, so it is drawn without the
// span's underline or strikethrough.

#[test]
fn a_link_label_wrapped_in_a_list_item_leaves_the_indent_plain() {
    let rendered = render_linked(
        Hyperlinks::ShowUrl,
        20,
        "3. see the [events docs](https://e.example) now",
    );

    assert_eq!(
        rendered,
        "3. see the \x1b[4m\x1b[38;5;4m\x1b]8;;https://e.example\x07events\x1b]8;;\x07\x1b[0m\n   \
         \x1b[4m\x1b[38;5;4m\x1b]8;;https://e.example\x07docs\x1b[24m\x1b[39m\x1b]8;;\x07\n   \
         \x1b[2m(https://e.example)\x1b[22m\n   now\n"
    );
}

#[test]
fn a_link_label_across_a_line_break_in_a_list_item_leaves_the_indent_plain() {
    // With wrapping off, the soft break inside the label is a line break, which
    // closes the label's attributes as a wrap does.
    let rendered = render_linked(
        Hyperlinks::ShowUrl,
        0,
        "3. see the [events\n   docs](https://e.example) now",
    );

    assert_eq!(
        rendered,
        "3. see the \x1b[4m\x1b[38;5;4m\x1b]8;;https://e.example\x07events\x1b]8;;\x07\x1b[0m\n   \
         \x1b[4m\x1b[38;5;4m\x1b]8;;https://e.example\x07docs\x1b[24m\x1b[39m\x1b]8;;\x07 \
         \x1b[2m(https://e.example)\x1b[22m now\n"
    );
}

#[test]
fn strikethrough_wrapped_in_a_list_item_leaves_the_indent_plain() {
    let rendered = render_linked(Hyperlinks::Off, 14, "3. see ~~alpha beta gamma~~ x");

    assert_eq!(
        rendered,
        "3. see \x1b[9malpha\x1b[0m\n   \x1b[9mbeta gamma\x1b[29m\n   x\n"
    );
}

#[test]
fn a_label_across_a_line_break_is_linked_on_each_line() {
    // With wrapping off, the soft break inside the label is a line break.
    let rendered = render_linked(Hyperlinks::ShowUrl, 0, "[alpha\nbeta](https://e.example)");

    assert_eq!(
        link_markers(&rendered),
        "{link:https://e.example}alpha{/link}\n\
         {link:https://e.example}beta{/link} (https://e.example)\n"
    );
}

#[test]
fn a_label_wrapped_in_a_table_cell_is_linked_on_each_line_without_the_border() {
    let rendered = Formatter::new()
        .display_mode(DisplayMode::Rendered)
        .hyperlinks(Hyperlinks::HideUrl)
        .table_max_column_width(5)
        .format_terminal("| h |\n|---|\n| [alpha beta](https://e.example) |\n")
        .unwrap();

    assert_eq!(
        link_markers(&rendered),
        "┌───────┐\n\
         │ h     │\n\
         ├───────┤\n\
         │ {link:https://e.example}alpha{/link} │\n\
         │ {link:https://e.example}beta{/link}  │\n\
         └───────┘\n"
    );
}

#[test]
fn a_truncated_source_table_header_keeps_its_hyperlink() {
    let rendered = Formatter::new()
        .hyperlinks(Hyperlinks::ShowUrl)
        .table_max_column_width(14)
        .format_terminal("| [Docs](https://e.example/long/path) |\n|---|\n| x |\n")
        .unwrap();

    // The hyperlink closes before the truncation point, so it survives
    // truncation without covering the ellipsis.
    assert_eq!(
        link_markers(&rendered),
        "| [{link:https://e.example/long/path}Docs{/link}](https:… |\n\
         |----------------|\n\
         | x              |\n"
    );
}

#[test]
fn a_link_in_source_markdown_is_a_hyperlink_and_keeps_its_url() {
    let rendered = Formatter::new()
        .hyperlinks(Hyperlinks::HideUrl)
        .format_terminal("[a](https://b.example) <https://c.example>")
        .unwrap();

    assert_eq!(
        link_markers(&rendered),
        "[{link:https://b.example}a{/link}](https://b.example) \
         <{link:https://c.example}https://c.example{/link}>\n"
    );
}

#[test]
fn a_hyperlink_target_is_filtered_like_the_url_shown() {
    // `&#7;` decodes to BEL, which would end the OSC 8 sequence early.
    let rendered = Formatter::new()
        .display_mode(DisplayMode::Rendered)
        .hyperlinks(Hyperlinks::ShowUrl)
        .format_terminal_with("[a](https://x.example/&#7;z)", &TerminalOptions {
            content: Some((ContentClass::ModelOutput, SanitizeMode::Strip)),
            ..TerminalOptions::default()
        })
        .unwrap();

    assert_eq!(
        link_markers(&rendered),
        "{link:https://x.example/z}a{/link} (https://x.example/z)\n\n"
    );
}

#[test]
fn rendered_link_destination_stays_visible_for_a_misleading_label() {
    // A label that reads like one address over a link to another.
    assert_eq!(
        visible_text(&render("[https://good.example](https://evil.example)")),
        "https://good.example (https://evil.example)\n"
    );
}

#[test]
fn rendered_link_destination_wraps_onto_the_next_line_as_a_whole() {
    let rendered = Formatter::with_width(20)
        .display_mode(DisplayMode::Rendered)
        .format_terminal("[the docs](https://example.com/docs)")
        .unwrap();

    assert_eq!(
        visible_text(&rendered),
        "the docs\n(https://example.com/docs)\n"
    );
}

#[test]
fn rendered_hard_line_break_has_no_backslash() {
    assert_eq!(render("one\\\ntwo"), "one\ntwo\n");
}

#[test]
fn rendered_thematic_break_is_dim() {
    let rendered = Formatter::with_width(10)
        .display_mode(DisplayMode::Rendered)
        .format_terminal("---")
        .unwrap();

    assert_eq!(rendered, "\x1b[2m──────────\x1b[22m\n");
}

// A code block has as many lines rendered as it has as source: a line on the
// code background stands in for each fence.

#[test]
fn rendered_code_block_has_an_empty_line_on_its_background_for_each_fence() {
    assert_eq!(
        render("```\nplain\n```\n"),
        format!("{CODE_BG}\x1b[0m\n{CODE_BG}{PLAIN_FG}plain\x1b[0m\n{CODE_BG}\x1b[0m\n")
    );
}

// Code on the code background takes its foreground from the theme as well, so
// the two are readable together whatever the terminal's own colors are.

#[test]
fn every_line_of_rendered_code_without_a_language_takes_the_plain_foreground() {
    let expected = [
        format!("{CODE_BG}\x1b[0m\n"),
        format!("{CODE_BG}{PLAIN_FG}one\x1b[0m\n"),
        format!("{CODE_BG}{PLAIN_FG}two\x1b[0m\n"),
        format!("{CODE_BG}\x1b[0m\n"),
    ]
    .concat();

    assert_eq!(render("```\none\ntwo\n```\n"), expected);
}

#[test]
fn rendered_code_in_an_unknown_language_takes_the_plain_foreground() {
    let expected = [
        format!("{CODE_BG}\x1b[2m{CODE_FG}nosuchlanguage\x1b[22m\x1b[39m\x1b[0m\n"),
        format!("{CODE_BG}{PLAIN_FG}plain\x1b[0m\n"),
        format!("{CODE_BG}\x1b[0m\n"),
    ]
    .concat();

    assert_eq!(render("```nosuchlanguage\nplain\n```\n"), expected);
}

#[test]
fn streamed_code_without_highlighting_takes_the_plain_foreground() {
    let formatter = rendered_formatter();

    let mut state = formatter.begin_code_block("");
    assert_eq!(
        formatter.render_code_line("plain\n", &mut state, None, 0),
        format!("{CODE_BG}{PLAIN_FG}plain\x1b[0m\n")
    );

    let mut state = formatter.begin_code_block("nosuchlanguage");
    assert_eq!(
        formatter.render_code_line("plain\n", &mut state, None, 0),
        format!("{CODE_BG}{PLAIN_FG}plain\x1b[0m\n")
    );
}

#[test]
fn rendered_code_block_without_code_is_the_two_lines_of_its_fences() {
    assert_eq!(
        render("```\n```\n"),
        format!("{CODE_BG}\x1b[0m\n{CODE_BG}\x1b[0m\n")
    );
}

#[test]
fn rendered_indented_code_block_gets_the_lines_its_fences_take_as_source() {
    // Shown as source, an indented code block is written between fences.
    assert_eq!(
        Formatter::new().format_terminal("    plain\n").unwrap(),
        format!("{FENCE}\nplain\n{FENCE}\n")
    );
    assert_eq!(
        render("    plain\n"),
        format!("{CODE_BG}\x1b[0m\n{CODE_BG}{PLAIN_FG}plain\x1b[0m\n{CODE_BG}\x1b[0m\n")
    );
}

#[test]
fn rendered_code_block_background_is_closed_before_the_text_after_it() {
    assert_eq!(
        render("```\nplain\n```\n\nafter\n"),
        format!("{CODE_BG}\x1b[0m\n{CODE_BG}{PLAIN_FG}plain\x1b[0m\n{CODE_BG}\x1b[0m\n\nafter\n")
    );
}

#[test]
fn rendered_code_block_fills_to_the_configured_column() {
    let rendered = rendered_formatter()
        .code_fill(BackgroundFill::Column(10))
        .format_terminal("```\nplain\n```\n")
        .unwrap();

    assert_eq!(
        rendered,
        format!(
            "{CODE_BG}          \x1b[0m\n{CODE_BG}{PLAIN_FG}plain     \x1b[0m\n{CODE_BG}          \
             \x1b[0m\n"
        )
    );
}

#[test]
fn rendered_code_block_shows_its_language_on_a_dim_first_line() {
    let rendered = render("```rust\nlet x = 1;\n```\n");

    assert_eq!(visible_text(&rendered), "rust\nlet x = 1;\n\n");
    assert!(
        rendered.starts_with(&format!(
            "{CODE_BG}\x1b[2m{CODE_FG}rust\x1b[22m\x1b[39m\x1b[0m\n{CODE_BG}"
        )),
        "language line, then code, both on the code background: {rendered:?}"
    );
    // The highlighter's own reset lands on the last line, ahead of the one
    // that closes the background.
    assert!(
        rendered.ends_with(&format!("\x1b[0m\n{CODE_BG}\x1b[0m\x1b[0m\n")),
        "an empty last line on the code background: {rendered:?}"
    );
}

#[test]
fn rendered_code_block_in_a_list_item_is_indented_under_it() {
    let rendered = render("- item\n\n  ```\n  plain\n  ```\n");

    // Every line of the block, the empty ones standing in for its fences too,
    // opens with the item's indent, and the band starts after it.
    assert_eq!(
        rendered,
        format!(
            "{DIM}• {UNDIM}item\n  \n  {CODE_BG}\x1b[0m\n  {CODE_BG}{PLAIN_FG}plain\x1b[0m\n  \
             {CODE_BG}\x1b[0m\n"
        )
    );
}

/// The rows standing in for the fences of a quoted code block keep the quote's
/// bar, as the fences do in source.
/// The code rows keep only its columns, so copied code has no bar, and the band
/// starts after the bar on every row.
#[test]
fn rendered_code_block_in_a_quote_keeps_the_bar_on_its_fence_rows() {
    let rendered = Formatter::with_width(0)
        .display_mode(DisplayMode::Rendered)
        .format_terminal("> Some text\n>\n> ```rust\n> fn main() {}\n> ```\n>\n> More text\n")
        .unwrap();

    assert_eq!(
        visible_text(&rendered),
        "│ Some text\n│ \n│ rust\n  fn main() {}\n│ \n│ \n│ More text\n"
    );

    // The band opens after the prefix on each row of the block.
    let block: Vec<&str> = rendered.lines().skip(2).take(3).collect();
    for row in block {
        let band = row.find(CODE_BG).expect("each row of the block is shaded");
        assert_eq!(
            visual_width(&row[..band]),
            2,
            "the band starts after the prefix: {row:?}"
        );
    }
}

#[test]
fn rendered_table_is_a_dim_box_around_a_bold_header() {
    let rendered = render("| a | b |\n|---|---|\n| **x** | `y` |\n");

    assert_eq!(
        rendered,
        format!(
            concat!(
                "{DIM}┌─────┬─────┐{UNDIM}\n",
                "{DIM}│{UNDIM} \x1b[1ma\x1b[22m   {DIM}│{UNDIM} \x1b[1mb\x1b[22m   {DIM}│{UNDIM}\n",
                "{DIM}├─────┼─────┤{UNDIM}\n",
                "{DIM}│{UNDIM} \x1b[1mx\x1b[22m   {DIM}│{UNDIM} {CODE_FG}{CODE_BG} y \
                 \x1b[39m\x1b[49m {DIM}│{UNDIM}\n",
                "{DIM}└─────┴─────┘{UNDIM}\n",
            ),
            DIM = DIM,
            UNDIM = UNDIM,
            CODE_FG = CODE_FG,
            CODE_BG = CODE_BG,
        )
    );
}

/// The escapes of a table's borders and header take no columns, so a region
/// filled to a fixed column fills every row of the table to it.
#[test]
fn a_table_in_a_region_filled_to_a_column_fills_every_row_to_it() {
    let options = TerminalOptions {
        default_background: Some(DefaultBackground {
            color: Color::Ansi256(236),
            fill: BackgroundFill::Column(20),
        }),
        suppress_trailing_separator: true,
        ..TerminalOptions::default()
    };

    for formatter in [
        Formatter::with_width(0),
        Formatter::with_width(0).display_mode(DisplayMode::Rendered),
    ] {
        let output = formatter
            .format_terminal_with("| a | b |\n|---|---|\n| c | d |\n", &options)
            .unwrap();
        let widths: Vec<usize> = output.lines().map(visual_width).collect();

        assert!(
            widths.iter().all(|&width| width == 20),
            "every row is filled to column 20, got {widths:?}: {output:?}"
        );
    }

    // Each row keeps the region's background from its first column to the
    // fill: no cell resets it, and no cell pads itself to the fill column.
    let output = Formatter::with_width(0)
        .format_terminal_with("| a | b |\n|---|---|\n| c | d |\n", &options)
        .unwrap();
    assert_eq!(
        output,
        format!(
            concat!(
                "\x1b[48;5;236m{DIM}|{UNDIM} \x1b[1ma\x1b[22m   {DIM}|{UNDIM} \x1b[1mb\x1b[22m   ",
                "{DIM}|{UNDIM}\x1b[48;5;236m       \x1b[0m\n",
                "\x1b[48;5;236m{DIM}|-----|-----|{UNDIM}\x1b[48;5;236m       \x1b[0m\n",
                "\x1b[48;5;236m{DIM}|{UNDIM} c   {DIM}|{UNDIM} d   ",
                "{DIM}|{UNDIM}\x1b[48;5;236m       \x1b[0m\n",
                "\x1b[48;5;236m                    \x1b[0m",
            ),
            DIM = DIM,
            UNDIM = UNDIM,
        )
    );
}

#[test]
fn a_paragraph_after_a_table_is_set_off_by_a_blank_line() {
    assert_eq!(
        render("| a |\n|---|\n| b |\n\nafter\n"),
        format!(
            concat!(
                "{DIM}┌─────┐{UNDIM}\n",
                "{DIM}│{UNDIM} \x1b[1ma\x1b[22m   {DIM}│{UNDIM}\n",
                "{DIM}├─────┤{UNDIM}\n",
                "{DIM}│{UNDIM} b   {DIM}│{UNDIM}\n",
                "{DIM}└─────┘{UNDIM}\n",
                "\n",
                "after\n",
            ),
            DIM = DIM,
            UNDIM = UNDIM,
        )
    );
}

// A block whose output ends with its own newline (such as a table) leaves the
// next line unopened. Any style opened by the following block before its first
// character must be emitted on that block's line after the quote bar or indent,
// and the blank line between blocks carries no inline style.

#[test]
fn a_link_after_a_table_in_a_quote_leaves_the_bar_plain() {
    let bar = format!("{QUOTE_FG}{DIM}\x1b[39m│ {UNDIM}{QUOTE_FG}");

    assert_eq!(
        render_linked(
            Hyperlinks::ShowUrl,
            80,
            "> x\n>\n> | a |\n> |---|\n> | b |\n>\n> [docs](https://e.example)\n",
        ),
        format!(
            concat!(
                "{bar}x\x1b[0m\n",
                "{bar}\x1b[0m\n",
                "{bar}{DIM}┌─────┐{UNDIM}\x1b[0m\n",
                "{bar}{DIM}│{UNDIM} \x1b[1ma\x1b[22m   {DIM}│{UNDIM}\x1b[0m\n",
                "{bar}{DIM}├─────┤{UNDIM}\x1b[0m\n",
                "{bar}{DIM}│{UNDIM} b   {DIM}│{UNDIM}\x1b[0m\n",
                "{bar}{DIM}└─────┘{UNDIM}\x1b[0m\n",
                "{bar}\x1b[0m\n",
                "{bar}\x1b[4m\x1b[38;5;4m\x1b]8;;https://e.example\x07docs\x1b[24m{QUOTE_FG}",
                "\x1b]8;;\x07 \x1b[2m(https://e.example)\x1b[22m\x1b[39m\n",
            ),
            bar = bar,
            DIM = DIM,
            UNDIM = UNDIM,
            QUOTE_FG = QUOTE_FG,
        )
    );
}

#[test]
fn strikethrough_after_a_table_in_a_list_item_leaves_the_indent_plain() {
    // With wrapping off, escapes are written directly to output rather than
    // buffered, exercising the unbuffered path when a style opens before the
    // line.
    assert_eq!(
        render_linked(
            Hyperlinks::Off,
            0,
            "- x\n\n  | a |\n  |---|\n  | b |\n\n  ~~gone~~\n",
        ),
        format!(
            concat!(
                "{DIM}• {UNDIM}x\n",
                "  \n",
                "  {DIM}┌─────┐{UNDIM}\n",
                "  {DIM}│{UNDIM} \x1b[1ma\x1b[22m   {DIM}│{UNDIM}\n",
                "  {DIM}├─────┤{UNDIM}\n",
                "  {DIM}│{UNDIM} b   {DIM}│{UNDIM}\n",
                "  {DIM}└─────┘{UNDIM}\n",
                "  \x1b[0m\n",
                "  \x1b[9mgone\x1b[29m\n",
            ),
            DIM = DIM,
            UNDIM = UNDIM,
        )
    );
}

#[test]
fn inline_code_pads_in_a_link_label_are_neither_underlined_nor_linked() {
    // The pads stand in for the backticks, which are drawn without the
    // label's underline. They keep the code background, but only the code
    // itself is clickable.
    let rendered = render_linked(
        Hyperlinks::HideUrl,
        60,
        "see [`pull_request`](https://e.example) now",
    );

    assert_eq!(
        rendered,
        format!(
            concat!(
                "see \x1b[4m\x1b[38;5;4m{CODE_FG}{CODE_BG}\x1b[24m \x1b[4m",
                "\x1b]8;;https://e.example\x07pull_request\x1b]8;;\x07",
                "\x1b[24m \x1b[4m\x1b[38;5;4m\x1b[49m\x1b[24m\x1b[39m now\n",
            ),
            CODE_FG = CODE_FG,
            CODE_BG = CODE_BG,
        )
    );
}

#[test]
fn inline_code_pads_in_strikethrough_are_not_struck() {
    assert_eq!(
        render("~~`x`~~"),
        format!("{CODE_FG}{CODE_BG} \x1b[9mx\x1b[29m \x1b[9m\x1b[39m\x1b[49m\x1b[29m\n")
    );
}

#[test]
fn a_wrapped_table_cell_keeps_its_leading_pad() {
    let rendered = render_linked(
        Hyperlinks::ShowUrl,
        60,
        "| E |\n|---|\n| [`pull_request`](https://e.example/a-long-enough-path-to-wrap) |\n",
    );

    assert_eq!(
        link_markers(&rendered),
        concat!(
            "┌──────────────────────────────────────────┐\n",
            "│ E                                        │\n",
            "├──────────────────────────────────────────┤\n",
            "│  {link:https://e.example/a-long-enough-path-to-wrap}pull_request{/link}                            │\n",
            "│ (https://e.example/a-long-enough-path-to │\n",
            "│ -wrap)                                   │\n",
            "└──────────────────────────────────────────┘\n",
        )
    );
}

#[test]
fn inline_code_that_fills_its_cell_adds_no_blank_row() {
    // The opening pad and `abc` fill the four columns, so the closing pad
    // breaks the line with nothing visible after it.
    let rendered = Formatter::new()
        .display_mode(DisplayMode::Rendered)
        .table_max_column_width(4)
        .format_terminal("| h |\n|---|\n| `abc` |\n")
        .unwrap();

    assert_eq!(
        visible_text(&rendered),
        concat!(
            "┌──────┐\n",
            "│ h    │\n",
            "├──────┤\n",
            "│  abc │\n",
            "└──────┘\n",
        )
    );
}

#[test]
fn a_table_opening_a_blockquote_starts_on_the_marker_line() {
    let bar = format!("{QUOTE_FG}{DIM}\x1b[39m│ {UNDIM}{QUOTE_FG}");

    assert_eq!(
        render("> | a | b |\n> |---|---|\n> | c | d |\n"),
        format!(
            concat!(
                "{bar}{DIM}┌─────┬─────┐{UNDIM}\x1b[0m\n",
                "{bar}{DIM}│{UNDIM} \x1b[1ma\x1b[22m   {DIM}│{UNDIM} \x1b[1mb\x1b[22m   \
                 {DIM}│{UNDIM}\x1b[0m\n",
                "{bar}{DIM}├─────┼─────┤{UNDIM}\x1b[0m\n",
                "{bar}{DIM}│{UNDIM} c   {DIM}│{UNDIM} d   {DIM}│{UNDIM}\x1b[0m\n",
                "{bar}{DIM}└─────┴─────┘{UNDIM}\x1b[0m\n",
            ),
            bar = bar,
            DIM = DIM,
            UNDIM = UNDIM,
        )
    );
}

#[test]
fn a_rule_opening_a_blockquote_starts_on_the_marker_line() {
    let rendered = Formatter::with_width(8)
        .display_mode(DisplayMode::Rendered)
        .format_terminal("> ---\n")
        .unwrap();

    assert_eq!(visible_text(&rendered), "│ ──────\n");
}

#[test]
fn a_fenced_code_block_opening_a_blockquote_starts_on_the_marker_line() {
    let rendered = Formatter::new()
        .format_terminal("> ```\n> x\n> ```\n")
        .unwrap();

    assert_eq!(visible_text(&rendered), "> ```\n> x\n> ```\n");
}

#[test]
fn a_table_in_a_list_item_styles_its_rows_after_the_indent() {
    // The table's own escapes style its rows: none of them reaches the line
    // before the table, the blank line, or the item's indent.
    assert_eq!(
        render("- x\n\n  | a |\n  |---|\n  | b |\n"),
        format!(
            concat!(
                "{DIM}• {UNDIM}x\n",
                "  \n",
                "  {DIM}┌─────┐{UNDIM}\n",
                "  {DIM}│{UNDIM} \x1b[1ma\x1b[22m   {DIM}│{UNDIM}\n",
                "  {DIM}├─────┤{UNDIM}\n",
                "  {DIM}│{UNDIM} b   {DIM}│{UNDIM}\n",
                "  {DIM}└─────┘{UNDIM}\n",
            ),
            DIM = DIM,
            UNDIM = UNDIM,
        )
    );
}

/// A cell that closes its styling with a full reset, as a truncated header and
/// a wrapped styled cell do, leaves the rest of the row on its background: the
/// region's for the header, and the stripe the lone body row takes.
#[test]
fn a_table_cell_cut_or_wrapped_keeps_the_row_shaded() {
    let options = TerminalOptions {
        default_background: Some(DefaultBackground {
            color: Color::Ansi256(236),
            fill: BackgroundFill::Content,
        }),
        suppress_trailing_separator: true,
        ..TerminalOptions::default()
    };
    let output = Formatter::with_width(0)
        .table_max_column_width(5)
        .format_terminal_with(
            "| abcdefgh | b |\n|---|---|\n| **one two** | c |\n",
            &options,
        )
        .unwrap();

    assert_eq!(
        output,
        format!(
            concat!(
                "\x1b[48;5;236m{DIM}|{UNDIM} \x1b[1mabcd…\x1b[0m\x1b[48;5;236m {DIM}|{UNDIM} ",
                "\x1b[1mb\x1b[22m   {DIM}|{UNDIM}\x1b[0m\n",
                "\x1b[48;5;236m{DIM}|-------|-----|{UNDIM}\x1b[0m\n",
                "{STRIPE}{DIM}|{UNDIM} {DIM}**{UNDIM}\x1b[1mone\x1b[0m",
                "{STRIPE} {DIM}|{UNDIM} c   {DIM}|{UNDIM}\x1b[48;5;236m\x1b[0m\n",
                "{STRIPE}{DIM}|{UNDIM} \x1b[1mtwo\x1b[22m{DIM}**{UNDIM} ",
                "{DIM}|{UNDIM}     {DIM}|{UNDIM}\x1b[48;5;236m\x1b[0m\n",
                "\x1b[0m",
            ),
            STRIPE = "\x1b[48;5;237m",
            DIM = DIM,
            UNDIM = UNDIM,
        )
    );
}

/// A striped row in a shaded region is shaded to its last border, and the
/// region's background fills the line past it.
#[test]
fn a_striped_row_in_a_shaded_region_returns_to_the_region_past_the_table() {
    let options = TerminalOptions {
        default_background: Some(DefaultBackground {
            color: Color::Rgb {
                r: 0x28,
                g: 0x28,
                b: 0x28,
            },
            fill: BackgroundFill::Column(20),
        }),
        suppress_trailing_separator: true,
        ..TerminalOptions::default()
    };
    let output = Formatter::with_width(0)
        .theme(Some("gruvbox-dark"))
        .table_max_column_width(5)
        .format_terminal_with(
            "| a | b |\n|---|---|\n| c | one two |\n| d | e |\n",
            &options,
        )
        .unwrap();

    assert_eq!(
        output,
        format!(
            concat!(
                "{BG}{DIM}|{UNDIM} \x1b[1ma\x1b[22m   {DIM}|{UNDIM} \x1b[1mb\x1b[22m     ",
                "{DIM}|{UNDIM}{BG}     \x1b[0m\n",
                "{BG}{DIM}|-----|-------|{UNDIM}{BG}     \x1b[0m\n",
                "{BG}{DIM}|{UNDIM} c   {DIM}|{UNDIM} one   {DIM}|{UNDIM}{BG}     \x1b[0m\n",
                "{BG}{DIM}|{UNDIM}     {DIM}|{UNDIM} two   {DIM}|{UNDIM}{BG}     \x1b[0m\n",
                "{STRIPE}{DIM}|{UNDIM} d   {DIM}|{UNDIM} e     {DIM}|{UNDIM}",
                "{BG}{BG}     \x1b[0m\n",
                "{BG}                    \x1b[0m",
            ),
            BG = "\x1b[48;2;40;40;40m",
            STRIPE = "\x1b[48;2;51;51;51m",
            DIM = DIM,
            UNDIM = UNDIM,
        )
    );
}

/// The border that opens a row in a quote keeps the border's dim style: the
/// quote marker is drawn in its own style and hands the line back to the dim
/// border, rather than ending it just before the `|`.
#[test]
fn a_table_in_a_quote_keeps_its_opening_border_dim() {
    let output = Formatter::with_width(80)
        .format_terminal("> | a |\n> |---|\n> | c |\n")
        .unwrap();

    let row = output
        .lines()
        .find(|line| line.contains(" c "))
        .expect("the body row");
    assert_eq!(
        row,
        format!("{QUOTE_FG}{DIM}\x1b[39m> {UNDIM}{QUOTE_FG}{DIM}|{UNDIM} c   {DIM}|{UNDIM}\x1b[0m")
    );
}

/// In a quote, the quote marker stays on the region's background and the stripe
/// starts at the row's first border.
#[test]
fn a_striped_row_in_a_quote_leaves_the_marker_unshaded() {
    let options = TerminalOptions {
        default_background: Some(DefaultBackground {
            color: Color::Rgb {
                r: 0x28,
                g: 0x28,
                b: 0x28,
            },
            fill: BackgroundFill::Content,
        }),
        suppress_trailing_separator: true,
        ..TerminalOptions::default()
    };
    let sheet = MarkdownStyleSheet {
        table: TableStyles {
            stripe: Some(Stripe::Always),
            stripe_background: Some(Color::Ansi256(236).into()),
            ..TableStyles::default()
        },
        ..MarkdownStyleSheet::default()
    };
    let output = Formatter::with_width(80)
        .style_sheet(sheet)
        .format_terminal_with("> | a |\n> |---|\n> | c |\n> | e |\n", &options)
        .unwrap();

    let striped = output
        .lines()
        .find(|line| line.contains(" e "))
        .expect("the second body row");
    assert_eq!(
        striped,
        format!(
            "{QUOTE_FG}{REGION}{DIM}\x1b[39m> {UNDIM}{QUOTE_FG}{STRIPE}{DIM}|{UNDIM} e   \
             {DIM}|{UNDIM}{REGION}\x1b[0m",
            STRIPE = "\x1b[48;5;236m",
            REGION = "\x1b[48;2;40;40;40m",
            DIM = DIM,
            UNDIM = UNDIM,
        )
    );
}

#[test]
fn a_table_is_a_markdown_table_as_source_and_a_box_rendered() {
    let input = "| a | b |\n|---|---|\n| c | d |\n| e | f |\n";

    assert_eq!(
        visible_text(&Formatter::new().format_terminal(input).unwrap()),
        "| a   | b   |\n|-----|-----|\n| c   | d   |\n| e   | f   |\n"
    );
    assert_eq!(
        visible_text(&render(input)),
        concat!(
            "┌─────┬─────┐\n",
            "│ a   │ b   │\n",
            "├─────┼─────┤\n",
            "│ c   │ d   │\n",
            "├─────┼─────┤\n",
            "│ e   │ f   │\n",
            "└─────┴─────┘\n",
        )
    );
}

#[test]
fn source_task_items_keep_their_bullet_and_their_checkbox_as_written() {
    assert_eq!(
        Formatter::new()
            .format_terminal("- [ ] todo\n- [x] done\n- [X] DONE\n")
            .unwrap(),
        format!("{DIM}- {UNDIM}[ ] todo\n{DIM}- {UNDIM}[x] done\n{DIM}- {UNDIM}[X] DONE\n")
    );
}

#[test]
fn rendered_task_items_open_with_a_checkbox_in_place_of_the_bullet() {
    assert_eq!(
        render("- [ ] todo\n- [x] done\n- plain\n"),
        "☐ todo\n☑ done\n\x1b[2m• \x1b[22mplain\n"
    );
}

#[test]
fn rendered_task_items_of_an_ordered_list_keep_their_number() {
    assert_eq!(
        render("1. [ ] todo\n2. [x] done\n"),
        "1. ☐ todo\n2. ☑ done\n"
    );
}

#[test]
fn a_task_item_wraps_under_its_text() {
    let input = "- [ ] one two three four five six";

    // Rendered, the checkbox is the marker the text hangs from.
    assert_eq!(
        Formatter::with_width(20)
            .display_mode(DisplayMode::Rendered)
            .format_terminal(input)
            .unwrap(),
        "☐ one two three four\n  five six\n"
    );
    // As source, the text hangs from the bullet.
    assert_eq!(
        Formatter::with_width(20).format_terminal(input).unwrap(),
        format!("{DIM}- {UNDIM}[ ] one two three\n  four five six\n")
    );
}

#[test]
fn a_checkbox_takes_its_style() {
    let formatter = rendered_formatter().style_sheet(MarkdownStyleSheet {
        task_checkbox: TaskCheckboxStyles {
            checked: Style {
                fg: Some(Color::Ansi256(2).into()),
                ..Style::default()
            },
            ..TaskCheckboxStyles::default()
        },
        ..MarkdownStyleSheet::default()
    });

    assert_eq!(
        formatter
            .format_terminal("- [ ] todo\n- [x] done\n")
            .unwrap(),
        "☐ todo\n\x1b[38;5;2m☑ \x1b[39mdone\n"
    );
}

fn render_with(mode: DisplayMode, overrides: DisplayOverrides, input: &str) -> String {
    Formatter::new()
        .display_mode(mode)
        .display_overrides(overrides)
        .format_terminal(input)
        .unwrap()
}

#[test]
fn a_bullet_marker_override_replaces_the_marker_and_keeps_its_style() {
    let overrides = DisplayOverrides {
        bullet_marker: Some("-".into()),
        ..DisplayOverrides::default()
    };

    assert_eq!(
        render_with(DisplayMode::Rendered, overrides, "- one\n"),
        "\x1b[2m- \x1b[22mone\n"
    );
}

#[test]
fn an_empty_bullet_marker_leaves_the_marker_and_its_indent_out() {
    let overrides = DisplayOverrides {
        bullet_marker: Some(String::new()),
        ..DisplayOverrides::default()
    };

    assert_eq!(
        render_with(DisplayMode::Rendered, overrides, "- one\n- two\n"),
        "one\ntwo\n"
    );
}

#[test]
fn text_wraps_under_a_marker_by_the_columns_the_marker_takes() {
    // The marker is two columns wide, so the text hangs three columns in.
    let overrides = DisplayOverrides {
        bullet_marker: Some("👉".into()),
        ..DisplayOverrides::default()
    };
    let rendered = Formatter::with_width(10)
        .display_overrides(overrides)
        .format_terminal("- one two three")
        .unwrap();

    assert_eq!(rendered, format!("{DIM}👉 {UNDIM}one two\n   three\n"));
}

#[test]
fn a_quote_marker_override_opens_every_quoted_line() {
    let overrides = DisplayOverrides {
        quote_marker: Some("▌".into()),
        ..DisplayOverrides::default()
    };
    let rendered = Formatter::with_width(0)
        .display_mode(DisplayMode::Rendered)
        .display_overrides(overrides)
        .format_terminal("> one\n>\n> two\n")
        .unwrap();

    assert_eq!(visible_text(&rendered), "▌ one\n▌ \n▌ two\n");
}

#[test]
fn an_empty_quote_marker_leaves_the_marker_and_its_style_out() {
    let overrides = DisplayOverrides {
        quote_marker: Some(String::new()),
        ..DisplayOverrides::default()
    };
    let rendered = Formatter::with_width(0)
        .display_mode(DisplayMode::Rendered)
        .display_overrides(overrides)
        .format_terminal("> one\n> two\n")
        .unwrap();

    // The quoted text keeps its color, with nothing in front of either line:
    // no marker, and none of the escapes that would style one.
    assert_eq!(
        rendered,
        format!("{QUOTE_FG}one\x1b[0m\n{QUOTE_FG}two\x1b[39m\n")
    );
}

#[test]
fn heading_marker_overrides_apply_per_level() {
    let overrides = DisplayOverrides {
        heading_marker: HeadingMarkers {
            h1: Some("#".into()),
            h2: Some(String::new()),
            ..HeadingMarkers::default()
        },
        ..DisplayOverrides::default()
    };

    assert_eq!(
        visible_text(&render_with(
            DisplayMode::Rendered,
            overrides,
            "# One\n\n## Two\n\n### Three\n"
        )),
        "# One\n\nTwo\n\n### Three\n"
    );
}

#[test]
fn checkbox_overrides_replace_the_checkboxes() {
    let overrides = DisplayOverrides {
        checked: Some("✔".into()),
        unchecked: Some("·".into()),
        ..DisplayOverrides::default()
    };

    assert_eq!(
        render_with(
            DisplayMode::Rendered,
            overrides.clone(),
            "- [ ] todo\n- [x] done\n"
        ),
        "· todo\n✔ done\n"
    );
    // As source, the bullet stays ahead of the checkbox.
    assert_eq!(
        render_with(DisplayMode::Source, overrides, "- [ ] todo\n- [x] done\n"),
        format!("{DIM}- {UNDIM}· todo\n{DIM}- {UNDIM}✔ done\n")
    );
}

#[test]
fn an_element_shown_as_source_in_rendered_markdown_looks_as_it_does_in_source() {
    // Strong emphasis keeps its delimiters.
    assert_eq!(
        render_with(
            DisplayMode::Rendered,
            DisplayOverrides {
                strong: Some(DisplayMode::Source),
                ..DisplayOverrides::default()
            },
            "**x** and *y*"
        ),
        format!("{DIM}**{UNDIM}\x1b[1mx\x1b[22m{DIM}**{UNDIM} and \x1b[3my\x1b[23m\n")
    );

    // Inline code keeps its backticks, dim, without the padding rendered code
    // gets.
    assert_eq!(
        render_with(
            DisplayMode::Rendered,
            DisplayOverrides {
                inline_code: Some(DisplayMode::Source),
                ..DisplayOverrides::default()
            },
            "`x`"
        ),
        format!("{DIM}{CODE_FG}{CODE_BG}`{UNDIM}x{DIM}`{UNDIM}\x1b[39m\x1b[49m\n")
    );

    // A code block keeps its fences, dim, and has no background.
    assert_eq!(
        render_with(
            DisplayMode::Rendered,
            DisplayOverrides {
                code_block: Some(DisplayMode::Source),
                ..DisplayOverrides::default()
            },
            "```\nplain\n```\n"
        ),
        format!("{FENCE}\nplain\n{FENCE}\n")
    );

    // A link is written out as markdown: its label blue, the rest dim.
    assert_eq!(
        render_with(
            DisplayMode::Rendered,
            DisplayOverrides {
                link: Some(DisplayMode::Source),
                ..DisplayOverrides::default()
            },
            "[a](https://b.example)"
        ),
        format!(
            "{DIM}[{UNDIM}\x1b[38;5;4ma\x1b[39m{DIM}]({UNDIM}{DIM}https://b.example{UNDIM}\
             {DIM}){UNDIM}\n"
        )
    );

    // A table is a markdown table, with dim pipes and a bold header.
    assert_eq!(
        render_with(
            DisplayMode::Rendered,
            DisplayOverrides {
                table: Some(DisplayMode::Source),
                ..DisplayOverrides::default()
            },
            "| a | b |\n|---|---|\n| c | d |\n"
        ),
        format!(
            "{DIM}|{UNDIM} \x1b[1ma\x1b[22m   {DIM}|{UNDIM} \x1b[1mb\x1b[22m   \
             {DIM}|{UNDIM}\n{DIM}|-----|-----|{UNDIM}\n{DIM}|{UNDIM} c   {DIM}|{UNDIM} d   \
             {DIM}|{UNDIM}\n"
        )
    );
}

#[test]
fn an_element_shown_rendered_in_source_markdown_looks_as_it_does_rendered() {
    assert_eq!(
        render_with(
            DisplayMode::Source,
            DisplayOverrides {
                inline_code: Some(DisplayMode::Rendered),
                ..DisplayOverrides::default()
            },
            "**a** `x`"
        ),
        format!(
            "{DIM}**{UNDIM}\x1b[1ma\x1b[22m{DIM}**{UNDIM} {CODE_FG}{CODE_BG} x \x1b[39m\x1b[49m\n"
        )
    );

    assert_eq!(
        render_with(
            DisplayMode::Source,
            DisplayOverrides {
                code_block: Some(DisplayMode::Rendered),
                ..DisplayOverrides::default()
            },
            "```\nplain\n```\n"
        ),
        format!("{CODE_BG}\x1b[0m\n{CODE_BG}{PLAIN_FG}plain\x1b[0m\n{CODE_BG}\x1b[0m\n")
    );
}

#[test]
fn a_streamed_code_block_follows_its_own_display_mode() {
    let formatter = rendered_formatter().display_overrides(DisplayOverrides {
        code_block: Some(DisplayMode::Source),
        ..DisplayOverrides::default()
    });
    let mut state = formatter.begin_code_block("");

    assert_eq!(
        formatter.render_code_block_start("```", "", None, 0),
        format!("{FENCE}\n")
    );
    assert_eq!(
        formatter.render_code_line("plain\n", &mut state, None, 0),
        "plain\n"
    );
    assert_eq!(
        formatter.render_code_block_end("```", None, 0),
        format!("{FENCE}\n")
    );
}

#[test]
fn a_code_block_background_override_replaces_the_one_from_the_theme() {
    let formatter = rendered_formatter().style_sheet(MarkdownStyleSheet {
        code_block: CodeBlockStyles {
            background: Some(Color::Ansi256(236).into()),
            ..CodeBlockStyles::default()
        },
        ..MarkdownStyleSheet::default()
    });

    assert_eq!(
        formatter.format_terminal("```\nplain\n```\n").unwrap(),
        format!(
            "\x1b[48;5;236m\x1b[0m\n\x1b[48;5;236m{PLAIN_FG}plain\x1b[0m\n\x1b[48;5;236m\x1b[0m\n"
        )
    );
}

#[test]
fn an_override_adds_to_the_style_of_the_display_mode() {
    let formatter = rendered_formatter().style_sheet(MarkdownStyleSheet {
        strong: Style {
            fg: Some(Color::Ansi256(1).into()),
            ..Style::default()
        },
        ..MarkdownStyleSheet::default()
    });

    assert_eq!(
        formatter.format_terminal("Hello **World**!").unwrap(),
        "Hello \x1b[1m\x1b[38;5;1mWorld\x1b[22m\x1b[39m!\n"
    );
}

#[test]
fn bold_inside_a_heading_leaves_the_rest_of_the_heading_bold() {
    // The heading is already bold, so the span changes nothing. Its dim `**`
    // set the heading's bold aside, which is back for the text after them.
    assert_eq!(
        Formatter::new().format_terminal("# a **b** c").unwrap(),
        format!(
            "{DIM}# {UNDIM}\x1b[1m\x1b[38;5;5ma \
             {UNDIM}{DIM}**{UNDIM}\x1b[1mb{UNDIM}{DIM}**{UNDIM}\x1b[1m c\x1b[22m\x1b[39m\n"
        )
    );
}

#[test]
fn streamed_code_block_lines_match_the_display_mode() {
    let source = Formatter::new();
    assert_eq!(
        source.render_code_block_start("```rust", "rust", None, 0),
        format!("{FENCE}{CODE_FG}rust\x1b[39m\n")
    );
    assert_eq!(
        source.render_code_block_end("```", None, 0),
        format!("{FENCE}\n")
    );

    let formatter = rendered_formatter();
    assert_eq!(
        formatter.render_code_block_start("```rust", "rust", None, 0),
        format!("{CODE_BG}\x1b[2m{CODE_FG}rust\x1b[22m\x1b[39m\x1b[0m\n")
    );
    assert_eq!(
        formatter.render_code_block_start("```", "", None, 0),
        format!("{CODE_BG}\x1b[0m\n")
    );
    assert_eq!(
        formatter.render_code_block_end("```", None, 0),
        format!("{CODE_BG}\x1b[0m\n")
    );
}

/// A code block's language with `bg` set to `default` or `inherit`, rendered in
/// one call and streamed.
fn label_on_the_code_band(bg: ElementColor) -> (String, String) {
    let formatter = rendered_formatter().style_sheet(MarkdownStyleSheet {
        code_block: CodeBlockStyles {
            label: Style {
                bg: Some(bg),
                ..Style::default()
            },
            ..CodeBlockStyles::default()
        },
        ..MarkdownStyleSheet::default()
    });
    let whole = formatter.format_terminal("```sh\nx\n```\n").unwrap();
    let streamed = formatter.render_code_block_start("```sh", "sh", None, 0);

    (whole.lines().next().unwrap().to_owned(), streamed)
}

#[test]
fn a_label_on_the_default_background_leaves_the_code_band() {
    // The label is written on the terminal's own background and returns to
    // the band after it.
    let (whole, streamed) = label_on_the_code_band(ElementColor::Default);

    assert_eq!(
        whole,
        format!("{CODE_BG}{DIM}{CODE_FG}\x1b[49msh{UNDIM}\x1b[39m{CODE_BG}\x1b[0m")
    );
    assert_eq!(
        streamed,
        format!("{CODE_BG}{DIM}{CODE_FG}\x1b[49msh{UNDIM}\x1b[39m{CODE_BG}\x1b[0m\n")
    );
}

#[test]
fn a_label_that_inherits_its_background_stays_on_the_code_band() {
    let (whole, streamed) = label_on_the_code_band(ElementColor::Inherit);

    assert_eq!(
        whole,
        format!("{CODE_BG}{DIM}{CODE_FG}sh{UNDIM}\x1b[39m\x1b[0m")
    );
    assert_eq!(
        streamed,
        format!("{CODE_BG}{DIM}{CODE_FG}sh{UNDIM}\x1b[39m\x1b[0m\n")
    );
}

#[test]
fn streamed_code_line_takes_the_code_background_over_the_region_background() {
    let region = DefaultBackground {
        color: Color::Ansi256(236),
        fill: BackgroundFill::Terminal,
    };
    let formatter = rendered_formatter().code_fill(BackgroundFill::Terminal);
    let mut state = formatter.begin_code_block("");

    assert_eq!(
        formatter.render_code_line("plain\n", &mut state, Some(&region), 0),
        format!("{CODE_BG}{PLAIN_FG}plain\x1b[K\x1b[0m\n")
    );
}

// A color or an intensity set to inherit drops what the display mode gives the
// element, so the text around it shows through. The default color is the
// terminal's own, whatever the text around the element has.

#[test]
fn an_inherited_color_drops_the_color_of_the_display_mode() {
    let formatter = rendered_formatter().style_sheet(MarkdownStyleSheet {
        heading: HeadingStyles {
            h1: Style {
                fg: Some(ElementColor::Inherit),
                ..Style::default()
            },
            ..HeadingStyles::default()
        },
        ..MarkdownStyleSheet::default()
    });

    assert_eq!(
        formatter.format_terminal("# Title").unwrap(),
        "\x1b[1mTitle\x1b[22m\n"
    );
}

#[test]
fn an_inherited_intensity_drops_the_intensity_of_the_display_mode() {
    let formatter = rendered_formatter().style_sheet(MarkdownStyleSheet {
        strong: Style {
            intensity: Some(Intensity::Inherit),
            ..Style::default()
        },
        ..MarkdownStyleSheet::default()
    });

    assert_eq!(
        formatter.format_terminal("Hello **World**!").unwrap(),
        "Hello World!\n"
    );
}

#[test]
fn the_default_color_is_the_terminal_color_inside_colored_text() {
    let formatter = rendered_formatter().style_sheet(MarkdownStyleSheet {
        strong: Style {
            fg: Some(ElementColor::Default),
            ..Style::default()
        },
        ..MarkdownStyleSheet::default()
    });

    // The heading is magenta. The strong text inside it is not, and the
    // heading's color is back for the text after it.
    assert_eq!(
        formatter.format_terminal("# a **b** c").unwrap(),
        "\x1b[1m\x1b[38;5;5ma \x1b[39mb\x1b[38;5;5m c\x1b[22m\x1b[39m\n"
    );
}

/// A formatter that shows inline code on the terminal's own background.
fn inline_code_on_the_terminal_background(width: usize) -> Formatter {
    Formatter::with_width(width)
        .display_mode(DisplayMode::Rendered)
        .style_sheet(MarkdownStyleSheet {
            inline_code: Style {
                bg: Some(ElementColor::Default),
                ..Style::default()
            },
            ..MarkdownStyleSheet::default()
        })
}

fn shaded_region() -> TerminalOptions {
    TerminalOptions {
        default_background: Some(DefaultBackground {
            color: Color::Ansi256(236),
            fill: BackgroundFill::Content,
        }),
        suppress_trailing_separator: true,
        ..TerminalOptions::default()
    }
}

#[test]
fn the_default_background_is_the_terminal_background_inside_a_shaded_region() {
    // The span leaves the region's background and returns to it. It has no
    // background color of its own, so it is not padded.
    assert_eq!(
        inline_code_on_the_terminal_background(0)
            .format_terminal_with("a `b` c\n", &shaded_region())
            .unwrap(),
        format!("\x1b[48;5;236ma {CODE_FG}\x1b[49mb\x1b[39m\x1b[48;5;236m c\x1b[0m\n")
    );
}

#[test]
fn the_default_background_is_kept_on_a_wrapped_line() {
    // The span wraps after `bbbb`. The line it continues on opens on the
    // region's background, and the span's text leaves it again.
    let expected = [
        format!("\x1b[48;5;236maaaa {CODE_FG}\x1b[49mbbbb\x1b[0m\n"),
        format!("\x1b[48;5;236m{CODE_FG}\x1b[49mcccc dddd\x1b[39m\x1b[48;5;236m\x1b[0m\n"),
        "\x1b[48;5;236meeee\x1b[0m\n".to_owned(),
    ]
    .concat();

    assert_eq!(
        inline_code_on_the_terminal_background(12)
            .format_terminal_with("aaaa `bbbb cccc dddd` eeee\n", &shaded_region())
            .unwrap(),
        expected
    );
}

#[test]
fn rendered_inline_code_that_inherits_its_background_is_not_padded() {
    let formatter = rendered_formatter().style_sheet(MarkdownStyleSheet {
        inline_code: Style {
            bg: Some(ElementColor::Inherit),
            ..Style::default()
        },
        ..MarkdownStyleSheet::default()
    });

    assert_eq!(
        formatter.format_terminal("Run `x` now.").unwrap(),
        format!("Run {CODE_FG}x\x1b[39m now.\n")
    );
}

#[test]
fn a_code_block_without_a_background_color_keeps_its_fences() {
    let render = |background| {
        rendered_formatter()
            .style_sheet(MarkdownStyleSheet {
                code_block: CodeBlockStyles {
                    background: Some(background),
                    ..CodeBlockStyles::default()
                },
                ..MarkdownStyleSheet::default()
            })
            .format_terminal("```\nplain\n```\n")
            .unwrap()
    };

    let fenced = format!("{FENCE}\nplain\n{FENCE}\n");
    assert_eq!(render(ElementColor::Inherit), fenced);
    assert_eq!(render(ElementColor::Default), fenced);
}

fn render_quote_with_marker(marker: Style) -> String {
    rendered_formatter()
        .style_sheet(MarkdownStyleSheet {
            blockquote: BlockquoteStyles {
                marker,
                ..BlockquoteStyles::default()
            },
            ..MarkdownStyleSheet::default()
        })
        .format_terminal("> Hello World!")
        .unwrap()
}

#[test]
fn a_quote_bar_that_inherits_its_intensity_is_drawn_like_the_quoted_text() {
    // Dim is all the bar has when rendered, so without it the bar has no style
    // left of its own.
    let rendered = render_quote_with_marker(Style {
        intensity: Some(Intensity::Inherit),
        ..Style::default()
    });

    assert_eq!(rendered, format!("{QUOTE_FG}│ Hello World!\x1b[39m\n"));
}

#[test]
fn a_quote_bar_that_inherits_its_color_is_dim_in_the_color_of_the_quoted_text() {
    let rendered = render_quote_with_marker(Style {
        fg: Some(ElementColor::Inherit),
        ..Style::default()
    });

    assert_eq!(
        rendered,
        format!("{QUOTE_FG}\x1b[2m│ \x1b[22mHello World!\x1b[39m\n")
    );
}
