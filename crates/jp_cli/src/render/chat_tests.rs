use std::{io, thread};

use jp_config::{
    AppConfig,
    style::{
        Sanitization,
        markdown::{
            MarkdownDisplay,
            elements::{Hyperlink, TableStripe},
        },
        typewriter::DelayDuration,
        window_rows::{RowCount, WindowRows},
    },
    types::color::{Color, ElementColor},
};
use jp_printer::{HyperlinkSupport, OutputFormat, OutputWidth, SharedBuffer, TerminalCapability};
use jp_pty::{Screen, Size, Terminal};
use jp_term::{
    color::Color as MdColor,
    palette::{Rgb, TerminalPalette},
};

use super::*;

/// Strip ANSI escape codes from a string for assertion comparisons.
fn strip_ansi(s: &str) -> String {
    let bytes = strip_ansi_escapes::strip(s);
    String::from_utf8(bytes).expect("valid utf-8 after stripping ANSI")
}

fn create_renderer_with_config(config: AppConfig) -> (ChatRenderer, SharedBuffer, SharedBuffer) {
    let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
    let renderer = ChatRenderer::new(Arc::new(printer), config.style, RenderFlow::Replay);
    (renderer, out, err)
}

fn create_renderer() -> (ChatRenderer, SharedBuffer, SharedBuffer) {
    create_renderer_with_config(AppConfig::new_test())
}

/// A renderer that shows markdown as source, for tests of how its syntax
/// characters are written.
fn create_renderer_with_source_display() -> (ChatRenderer, SharedBuffer, SharedBuffer) {
    let mut config = AppConfig::new_test();
    config.style.markdown.display = MarkdownDisplay::Source;
    create_renderer_with_config(config)
}

/// A test config that shows markdown rendered.
fn rendered_config() -> AppConfig {
    let mut config = AppConfig::new_test();
    config.style.markdown.display = MarkdownDisplay::Rendered;
    config
}

/// A renderer that shows markdown rendered.
fn create_renderer_with_rendered_display() -> (ChatRenderer, SharedBuffer, SharedBuffer) {
    create_renderer_with_config(rendered_config())
}

#[test]
fn reference_definition_remains_visible_after_its_paragraph_streams() {
    let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
    let mut renderer = ChatRenderer::new(
        Arc::new(printer.clone()),
        AppConfig::new_test().style,
        RenderFlow::Live,
    );

    renderer.render_response(&ChatResponse::Message {
        message: "Read [the documentation][docs].\n\n".into(),
    });
    printer.flush();
    assert_eq!(*out.lock(), "Read [the documentation][docs].\n\n");

    renderer.render_response(&ChatResponse::Message {
        message: "[docs]: https://example.com/documentation\n".into(),
    });
    renderer.flush();
    printer.flush();

    assert_eq!(
        *out.lock(),
        "Read [the documentation][docs].\n\n[docs]: https://example.com/documentation\n\n"
    );
    assert_eq!(*err.lock(), "");
}

#[test]
fn reference_definitions_render_identically_whole_or_fragmented() {
    let source = "Read [the documentation][docs].\n\n[docs]:\n  <https://example.com/a_b>\n  \"A \
                  *literal* title\"\n[other]: /other";
    let expected = "Read [the documentation][docs].\n\n[docs]:\n  <https://example.com/a_b>\n  \
                    \"A *literal* title\"\n[other]: /other\n\n";

    let (mut renderer, out, _) = create_renderer();
    renderer.render_response(&ChatResponse::Message {
        message: source.into(),
    });
    renderer.flush();
    renderer.printer.flush();
    assert_eq!(*out.lock(), expected);

    let (mut renderer, out, _) = create_renderer();
    for ch in source.chars() {
        renderer.render_response(&ChatResponse::Message {
            message: ch.to_string(),
        });
    }
    renderer.flush();
    renderer.printer.flush();
    assert_eq!(*out.lock(), expected);
}

#[test]
fn reference_definition_waits_for_its_multiline_title() {
    let (mut renderer, out, _) = create_renderer();
    renderer.render_response(&ChatResponse::Message {
        message: "[docs]: https://example.com\n  \"A title that continues\n".into(),
    });
    renderer.printer.flush();
    assert_eq!(*out.lock(), "");

    renderer.render_response(&ChatResponse::Message {
        message: "  on another line\"\n\nAfter.\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();
    assert_eq!(
        *out.lock(),
        "[docs]: https://example.com\n  \"A title that continues\n  on another \
         line\"\n\nAfter.\n\n"
    );
}

// The gap that spaces a tool call's chrome from the content after it is chrome
// itself: the chrome is on the error stream, so a stdout captured on its own
// must not carry a blank line standing in for something that never landed
// there.
#[test]
fn the_gap_around_tool_chrome_is_not_left_on_stdout() {
    let (printer, out, _err) = Printer::memory(OutputFormat::Text);
    let mut renderer = ChatRenderer::new(
        Arc::new(printer.clone()),
        AppConfig::new_test().style,
        RenderFlow::Live,
    );

    renderer.render_response(&ChatResponse::Message {
        message: "Let me check the README title.".into(),
    });
    renderer.enter_tool_call();
    renderer.render_response(&ChatResponse::Message {
        message: "`# Jean-Pierre`".into(),
    });
    renderer.flush();
    printer.flush();

    assert_eq!(
        *out.lock(),
        "Let me check the README title.\n\n`# Jean-Pierre`\n\n"
    );
}

/// A renderer whose printer believes stderr is a terminal, so the `Timer`
/// reasoning display can claim a status region.
///
/// Live rather than replay: the timer only runs while a response streams.
fn create_timer_renderer(config: AppConfig) -> (ChatRenderer, SharedBuffer, SharedBuffer) {
    let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = printer.with_terminal(TerminalCapability::interactive(Some(80)));
    let renderer = ChatRenderer::new(Arc::new(printer), config.style, RenderFlow::Live);

    (renderer, out, err)
}

#[test]
fn wrap_width_is_capped_by_the_available_columns() {
    // Prose wrapped wider than the output area leaves the host to wrap again on
    // top of it, which double-wraps in a terminal and silently truncates in a
    // pane that clips.
    let mut config = AppConfig::new_test();
    config.style.markdown.wrap_width = 80;

    assert_eq!(wrap_width(&config.style, Some(30)), 30);
}

#[test]
fn wrap_width_keeps_the_configured_preference_on_a_wider_output() {
    // The configured width is a reading-comfort choice, not a limitation: extra
    // columns don't widen it.
    let mut config = AppConfig::new_test();
    config.style.markdown.wrap_width = 80;

    assert_eq!(wrap_width(&config.style, Some(200)), 80);
    assert_eq!(wrap_width(&config.style, None), 80);
}

#[test]
fn reasoning_fill_defers_to_the_terminal_for_a_measured_width() {
    // `\x1b[K` follows the real edge, so a window resized part-way through a
    // response still shades whole lines. Padding to the width sampled at startup
    // would bake that width into the output.
    let mut config = AppConfig::new_test();
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let renderer = ChatRenderer::new(
        Arc::new(printer.with_output_width(OutputWidth::Terminal(40))),
        config.style,
        RenderFlow::Replay,
    );

    assert_eq!(
        renderer.reasoning_background().map(|bg| bg.fill),
        Some(BackgroundFill::Terminal)
    );
}

/// A gruvbox-dark terminal: text `#ebdbb2` on `#282828`.
const DARK_TERMINAL: TerminalPalette = TerminalPalette {
    foreground: Rgb {
        r: 0xeb,
        g: 0xdb,
        b: 0xb2,
    },
    background: Rgb {
        r: 0x28,
        g: 0x28,
        b: 0x28,
    },
};

fn reasoning_background_color(
    background: ReasoningBackground,
    palette: Option<TerminalPalette>,
) -> Option<MdColor> {
    let mut config = AppConfig::new_test();
    config.style.reasoning.background = background;

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    if let Some(palette) = palette {
        printer.set_terminal_palette(palette);
    }
    let renderer = ChatRenderer::new(Arc::new(printer), config.style, RenderFlow::Replay);

    renderer.reasoning_background().map(|bg| bg.color)
}

#[test]
fn an_auto_reasoning_background_is_a_shade_off_the_terminal_background() {
    // 5% of the way from `#282828` toward `#ebdbb2`.
    assert_eq!(
        reasoning_background_color(ReasoningBackground::Auto, Some(DARK_TERMINAL)),
        Some(MdColor::Rgb {
            r: 0x32,
            g: 0x31,
            b: 0x2f,
        })
    );
}

/// A terminal without 24-bit color misreads an RGB background escape, so the
/// shade is the nearest palette entry: `#32312f` is nearest gray 236.
#[test]
fn an_rgb_reasoning_background_is_a_palette_color_without_true_color() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.background = ReasoningBackground::Auto;

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = printer.with_true_color(false);
    printer.set_terminal_palette(DARK_TERMINAL);
    let renderer = ChatRenderer::new(Arc::new(printer), config.style, RenderFlow::Replay);

    assert_eq!(
        renderer.reasoning_background().map(|bg| bg.color),
        Some(MdColor::Ansi256(236))
    );
}

#[test]
fn an_auto_reasoning_background_is_off_when_the_terminal_colors_are_unknown() {
    // A guessed shade would be dark text on a dark band on a light terminal.
    assert_eq!(
        reasoning_background_color(ReasoningBackground::Auto, None),
        None
    );
}

#[test]
fn a_reasoning_background_of_none_is_off_whatever_the_terminal() {
    assert_eq!(
        reasoning_background_color(ReasoningBackground::None, Some(DARK_TERMINAL)),
        None
    );
}

#[test]
fn a_configured_reasoning_background_ignores_the_terminal_colors() {
    assert_eq!(
        reasoning_background_color(
            ReasoningBackground::Color(Color::Ansi256(236)),
            Some(DARK_TERMINAL)
        ),
        Some(MdColor::Ansi256(236))
    );
}

#[test]
fn reasoning_fill_pads_with_spaces_for_a_declared_width() {
    // A declared width describes an area some other program lays out, and such a
    // host does not implement the erase, so the fill has to be real characters.
    let mut config = AppConfig::new_test();
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let renderer = ChatRenderer::new(
        Arc::new(printer.with_output_width(OutputWidth::Declared(40))),
        config.style,
        RenderFlow::Replay,
    );

    assert_eq!(
        renderer.reasoning_background().map(|bg| bg.fill),
        Some(BackgroundFill::Column(40))
    );
}

#[test]
fn reasoning_code_block_in_a_list_stays_within_the_declared_width() {
    // A fenced block inside a list item is indented after its background fill is
    // applied, so the fill has to account for the indent the renderer adds
    // afterwards. Padding to the full width first produced `indent + width`
    // columns, which wraps in a terminal and is clipped in a pane that doesn't.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let mut renderer = ChatRenderer::new(
        Arc::new(printer.with_output_width(OutputWidth::Declared(40))),
        config.style,
        RenderFlow::Replay,
    );

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: indoc::indoc! {"
            - item

              ```rust
              let x = 1;
              ```
        "}
        .into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let rendered = strip_ansi(&out.lock());
    for line in rendered.lines() {
        assert!(
            line.chars().count() <= 40,
            "line runs past the declared width: {line:?}\nfull output:\n{rendered}"
        );
    }

    let code = rendered
        .lines()
        .find(|line| line.contains("let x = 1;"))
        .expect("the code line should be rendered");
    assert_eq!(
        code.chars().count(),
        40,
        "the code line should be shaded across the full declared width: {code:?}"
    );
}

/// A table is laid out rather than soft-wrapped, so the renderer has to fit it
/// to the terminal width the printer reports.
#[test]
fn test_table_is_fitted_to_the_printers_terminal_width() {
    let mut config = AppConfig::new_test();
    config.style.markdown.wrap_width = 80;
    config.style.markdown.table_max_column_width = 40;

    let (printer, out, _err) = Printer::memory(OutputFormat::Text);
    let mut renderer = ChatRenderer::new(
        Arc::new(printer.with_output_width(OutputWidth::Terminal(30))),
        config.style,
        RenderFlow::Replay,
    );

    renderer.render_response(&ChatResponse::Message {
        message: "| Alpha heading | Beta heading |\n| --- | --- |\n| first cell content | second \
                  cell content |\n\n"
            .into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let rendered = strip_ansi(&out.lock());
    let rows: Vec<&str> = rendered.lines().filter(|l| l.starts_with('|')).collect();
    assert!(rows.len() > 3, "expected wrapped rows:\n{rendered}");
    for row in rows {
        assert_eq!(
            row.chars().count(),
            30,
            "row should fit the reported terminal width: {row:?}"
        );
    }
}

/// Every line of a wrapped row keeps its `|`, so a table copied out of the
/// terminal is still markdown.
#[test]
fn test_a_wrapped_table_row_keeps_its_pipes() {
    let mut config = AppConfig::new_test();
    config.style.markdown.wrap_width = 80;
    config.style.markdown.table_max_column_width = 40;

    let (printer, out, _err) = Printer::memory(OutputFormat::Text);
    let mut renderer = ChatRenderer::new(
        Arc::new(printer.with_output_width(OutputWidth::Terminal(30))),
        config.style,
        RenderFlow::Replay,
    );

    renderer.render_response(&ChatResponse::Message {
        message: "| Alpha heading | Beta heading |\n| --- | --- |\n| first cell content | second \
                  cell content |\n\n"
            .into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let rendered = strip_ansi(&out.lock());
    let rows: Vec<&str> = rendered.lines().filter(|l| l.contains('|')).collect();
    assert_eq!(rows, vec![
        "| Alpha headi… | Beta headi… |",
        "|--------------|-------------|",
        "| first cell   | second cell |",
        "| content      | content     |",
    ]);
}

/// The stripe settings reach the renderer rather than its defaults: `always`
/// stripes a table whose rows fit, on the configured background, with the
/// configured border color.
#[test]
fn test_table_stripes_follow_the_config() {
    let mut config = AppConfig::new_test();
    let table = &mut config.style.markdown.elements.table;
    table.stripe = Some(TableStripe::Always);
    table.stripe_bg = Some(Color::Ansi256(236).into());
    table.stripe_border.fg = Some(Color::Ansi256(6).into());

    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let mut renderer = ChatRenderer::new(Arc::new(printer), config.style, RenderFlow::Replay);

    renderer.render_response(&ChatResponse::Message {
        message: "| a | b |\n| --- | --- |\n| c | d |\n| e | f |\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let rendered = out.lock().clone();
    let rows: Vec<&str> = rendered.lines().filter(|l| l.contains('|')).collect();
    assert_eq!(rows, vec![
        "\x1b[2m|\x1b[22m \x1b[1ma\x1b[22m   \x1b[2m|\x1b[22m \x1b[1mb\x1b[22m   \x1b[2m|\x1b[22m",
        "\x1b[2m|-----|-----|\x1b[22m",
        "\x1b[2m|\x1b[22m c   \x1b[2m|\x1b[22m d   \x1b[2m|\x1b[22m",
        concat!(
            "\x1b[48;5;236m\x1b[2m\x1b[38;5;6m|\x1b[22m\x1b[39m e   ",
            "\x1b[2m\x1b[38;5;6m|\x1b[22m\x1b[39m f   ",
            "\x1b[2m\x1b[38;5;6m|\x1b[22m\x1b[39m\x1b[49m",
        ),
    ]);
}

/// Render a table whose second body row is striped, with a printer that has
/// `palette` and draws RGB when `true_color` is set, and return that row.
fn striped_table_row(palette: Option<TerminalPalette>, true_color: bool) -> String {
    let mut config = AppConfig::new_test();
    config.style.markdown.elements.table.stripe = Some(TableStripe::Always);

    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = printer.with_true_color(true_color);
    if let Some(palette) = palette {
        printer.set_terminal_palette(palette);
    }
    let mut renderer = ChatRenderer::new(Arc::new(printer), config.style, RenderFlow::Replay);

    renderer.render_response(&ChatResponse::Message {
        message: "| a | b |\n| --- | --- |\n| c | d |\n| e | f |\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let rendered = out.lock().clone();
    rendered
        .lines()
        .find(|line| line.contains(" e "))
        .expect("the second body row")
        .to_owned()
}

/// The stripe is a shade of the terminal's detected background, `#282828`,
/// moved 5% toward white.
#[test]
fn test_table_stripes_shade_the_detected_terminal_background() {
    assert_eq!(
        striped_table_row(Some(DARK_TERMINAL), true),
        "\x1b[48;2;51;51;51m\x1b[2m|\x1b[22m e   \x1b[2m|\x1b[22m f   \x1b[2m|\x1b[22m\x1b[49m"
    );
}

/// Without 24-bit color the terminal's background is the nearest palette entry,
/// 235, and the stripe is the palette entry above it.
#[test]
fn test_table_stripes_are_a_palette_color_without_true_color() {
    assert_eq!(
        striped_table_row(Some(DARK_TERMINAL), false),
        "\x1b[48;5;236m\x1b[2m|\x1b[22m e   \x1b[2m|\x1b[22m f   \x1b[2m|\x1b[22m\x1b[49m"
    );
}

/// A terminal that did not report its colors gets a border at normal intensity
/// on striped rows, against the dim border of the other rows, instead of a
/// background.
#[test]
fn test_table_stripes_are_a_normal_border_without_terminal_colors() {
    assert_eq!(striped_table_row(None, true), "| e   | f   |");
}

#[test]
fn test_renders_message() {
    let (mut renderer, out, _err) = create_renderer();

    renderer.render_response(&ChatResponse::Message {
        message: "Hello world\n\n".into(),
    });

    renderer.printer.flush();
    assert_eq!(*out.lock(), "Hello world\n\n");
}

/// A streamed message ending in a tight list, then flushed (e.g. because a tool
/// call follows), must still emit its trailing blank-line separator.
/// The "Calling tool" header is chrome on stderr and emits no leading blank
/// line of its own, so the gap has to come from the flushed markdown.
#[test]
fn test_terminal_list_flush_emits_trailing_separator() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.background = ReasoningBackground::None;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Message {
        message: "- first\n- second\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let rendered = strip_ansi(&out.lock());
    assert!(
        rendered.ends_with("\n\n"),
        "list-terminated message should end with a blank-line separator, got: {rendered:?}"
    );
}

#[test]
fn test_renders_reasoning_full_mode() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::None;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Let me think\n\n".into(),
    });

    renderer.flush();
    renderer.printer.flush();
    assert_eq!(*out.lock(), "Let me think\n\n");
}

#[test]
fn test_hidden_reasoning_produces_no_output() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Hidden;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Secret thoughts\n\n".into(),
    });

    renderer.printer.flush();
    assert_eq!(*out.lock(), "");
}

#[test]
fn test_static_reasoning_shows_once() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Static;
    let (mut renderer, out, err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "First chunk\n\n".into(),
    });
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Second chunk\n\n".into(),
    });

    renderer.printer.flush();
    assert_eq!(
        *out.lock(),
        "",
        "static reasoning is chrome, not assistant output"
    );
    assert_eq!(*err.lock(), "reasoning...\n\n");
}

#[test]
fn test_progress_reasoning_shows_dots() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Progress;
    let (mut renderer, out, err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "First\n\n".into(),
    });
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Second\n\n".into(),
    });
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Third\n\n".into(),
    });

    renderer.printer.flush();
    assert_eq!(
        *out.lock(),
        "",
        "progress dots are chrome, not assistant output"
    );
    assert_eq!(*err.lock(), "reasoning.....");
}

#[tokio::test]
async fn test_timer_reasoning_suppresses_output() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Timer;
    let (mut renderer, out, _err) = create_timer_renderer(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "First chunk\n\n".into(),
    });
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Second chunk\n\n".into(),
    });

    renderer.printer.flush();
    assert_eq!(
        *out.lock(),
        "",
        "timer reasoning should not produce stdout output"
    );
}

/// The timer row and the tool chrome share the terminal row, so entering a tool
/// call must release the timer region, which is what erases the row.
/// Nothing else pins this: the region is drawn on stderr, so a leaked row is
/// invisible to assertions on rendered stdout.
#[tokio::test]
async fn test_timer_reasoning_released_when_entering_tool_call() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Timer;
    let (mut renderer, _out, _err) = create_timer_renderer(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking hard\n\n".into(),
    });
    assert!(
        renderer.reasoning_region.is_active(),
        "reasoning should have claimed the timer region"
    );

    renderer.enter_tool_call();
    assert!(
        !renderer.reasoning_region.is_active(),
        "the tool-call boundary must release the timer region"
    );
}

#[tokio::test]
async fn test_timer_reasoning_then_message() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Timer;
    let (mut renderer, out, _err) = create_timer_renderer(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking hard\n\n".into(),
    });
    renderer.render_response(&ChatResponse::Message {
        message: "Answer\n\n".into(),
    });

    renderer.printer.flush();
    assert_eq!(
        *out.lock(),
        "Answer\n\n",
        "message content should render after timer reasoning"
    );
}

/// Regression: tool call → Timer reasoning → tool call must not leave a stray
/// blank line on stdout.
///
/// Timer reasoning is ephemeral chrome on stderr; it produces no persistent
/// stdout output.
/// The previous implementation routed Timer through `flush_on_transition`,
/// which eagerly committed a blank-line separator on stdout when leaving a
/// `ToolCall` block.
/// Subsequent tool calls (or other ephemeral content) never "earned" that
/// separator back, leaving an orphan blank line between consecutive tool calls.
#[tokio::test]
async fn test_no_separator_for_tool_call_timer_reasoning_tool_call() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Timer;
    let (mut renderer, out, _err) = create_timer_renderer(config);

    // Tool call 1: chat renderer enters ToolCall mode. (The tool
    // renderer itself writes "Calling tool …" to stderr; nothing on
    // stdout from this side.)
    renderer.transition_to_tool_call();

    // Reasoning chunk under Timer style, so no persistent stdout output.
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking hard\n\n".into(),
    });

    // Tool call 2: the real flow flushes (cancelling the timer) before
    // re-entering ToolCall mode, so mirror that here.
    renderer.flush();
    renderer.transition_to_tool_call();

    renderer.printer.flush();
    assert_eq!(
        *out.lock(),
        "",
        "ephemeral Timer reasoning between tool calls must not emit a stray separator"
    );
}

#[test]
fn test_truncate_reasoning() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display =
        ReasoningDisplayConfig::Truncate(TruncateChars { characters: 10 });
    config.style.reasoning.background = ReasoningBackground::None;

    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "This is a very long reasoning that should be truncated\n\n".into(),
    });

    renderer.flush();
    renderer.printer.flush();
    assert_eq!(*out.lock(), "This is a ...\n\n");
}

#[test]
fn test_no_separator_between_reasoning_and_message() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::None;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking\n\n".into(),
    });
    renderer.render_response(&ChatResponse::Message {
        message: "Answer\n\n".into(),
    });

    renderer.printer.flush();
    // No separator: background color distinguishes reasoning from message.
    assert_eq!(*out.lock(), "Thinking\n\nAnswer\n\n");
}

#[test]
fn test_reasoning_buffer_flushed_on_message_transition() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::None;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    // Reasoning without a trailing block boundary (no double newline)
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Partial reasoning".into(),
    });

    renderer.printer.flush();
    assert_eq!(*out.lock(), "", "Should not flush incomplete block yet");

    // Message arrives, which should force-flush the buffered reasoning first
    renderer.render_response(&ChatResponse::Message {
        message: "Answer\n\n".into(),
    });

    renderer.printer.flush();
    let output = out.lock().clone();
    assert!(
        output.starts_with("Partial reasoning"),
        "Buffered reasoning should be flushed before message, got: {output:?}"
    );
    assert!(output.contains("Answer"), "Message content should follow");
}

/// Consecutive reasoning events form one markdown region: text that ends
/// mid-word in one event and resumes in the next joins into a single word.
///
/// This is what a provider relies on when it splits one region of reasoning
/// across several events: Anthropic interrupts a thinking block with an opaque
/// `redacted_thinking` block, which reaches the renderer as a reasoning event
/// holding no text.
#[test]
fn test_consecutive_reasoning_events_form_one_region() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::None;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "I can test this directly by ver".into(),
    });
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: String::new(),
    });
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "ifying the return value.".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(
        strip_ansi(&out.lock()),
        "I can test this directly by verifying the return value.\n\n"
    );
}

#[test]
fn reasoning_terminator_does_not_add_spacing_at_end_of_stream() {
    for (terminator, background) in [
        ("", ReasoningBackground::None),
        ("\n\n", ReasoningBackground::None),
        ("", ReasoningBackground::Color(Color::Ansi256(236))),
        ("\n\n", ReasoningBackground::Color(Color::Ansi256(236))),
    ] {
        let mut config = AppConfig::new_test();
        config.style.reasoning.display = ReasoningDisplayConfig::Full;
        config.style.reasoning.background = background;
        let (mut renderer, out, err) = create_renderer_with_config(config);

        renderer.render_response(&ChatResponse::reasoning("**Heading**\n\nBody."));
        renderer.render_response(&ChatResponse::reasoning(terminator));
        renderer.flush();
        renderer.printer.flush();

        assert_eq!(strip_ansi(&out.lock()), "**Heading**\n\nBody.\n\n");
        assert_eq!(*err.lock(), "");
    }
}

#[test]
fn reasoning_terminator_does_not_add_spacing_before_message() {
    for (terminator, background) in [
        ("", ReasoningBackground::None),
        ("\n\n", ReasoningBackground::None),
        ("", ReasoningBackground::Color(Color::Ansi256(236))),
        ("\n\n", ReasoningBackground::Color(Color::Ansi256(236))),
    ] {
        let mut config = AppConfig::new_test();
        config.style.reasoning.display = ReasoningDisplayConfig::Full;
        config.style.reasoning.background = background;
        let (mut renderer, out, err) = create_renderer_with_config(config);

        renderer.render_response(&ChatResponse::reasoning("**Heading**\n\nBody."));
        renderer.render_response(&ChatResponse::reasoning(terminator));
        renderer.render_response(&ChatResponse::message("Answer."));
        renderer.flush();
        renderer.printer.flush();

        assert_eq!(
            strip_ansi(&out.lock()),
            "**Heading**\n\nBody.\n\nAnswer.\n\n"
        );
        assert_eq!(*err.lock(), "");
    }
}

#[test]
fn reasoning_terminator_does_not_add_spacing_at_tool_boundary() {
    for (terminator, background) in [
        ("", ReasoningBackground::None),
        ("\n\n", ReasoningBackground::None),
        ("", ReasoningBackground::Color(Color::Ansi256(236))),
        ("\n\n", ReasoningBackground::Color(Color::Ansi256(236))),
    ] {
        let mut config = AppConfig::new_test();
        config.style.reasoning.display = ReasoningDisplayConfig::Full;
        config.style.reasoning.background = background;
        let (mut renderer, out, err) = create_renderer_with_config(config);

        renderer.render_response(&ChatResponse::reasoning("**Heading**\n\nBody."));
        renderer.render_response(&ChatResponse::reasoning(terminator));
        renderer.enter_tool_call();
        renderer.flush();
        renderer.printer.flush();

        assert_eq!(strip_ansi(&out.lock()), "**Heading**\n\nBody.\n\n");
        assert_eq!(*err.lock(), "");
    }
}

#[test]
fn reasoning_terminator_consumes_truncation_budget() {
    // The renderer counts all input characters, including provider-inserted
    // newlines. Adding a terminator can exhaust the budget even when the
    // visible text fits; the renderer cannot distinguish it from model text.
    for (terminator, expected) in [
        ("", "Think\n\nAnswer.\n\n"),
        ("\n\n", "Think ...\n\nAnswer.\n\n"),
    ] {
        let mut config = AppConfig::new_test();
        config.style.reasoning.display =
            ReasoningDisplayConfig::Truncate(TruncateChars { characters: 6 });
        config.style.reasoning.background = ReasoningBackground::None;
        let (mut renderer, out, err) = create_renderer_with_config(config);

        renderer.render_response(&ChatResponse::reasoning("Think"));
        renderer.render_response(&ChatResponse::reasoning(terminator));
        renderer.render_response(&ChatResponse::message("Answer."));
        renderer.flush();
        renderer.printer.flush();

        assert_eq!(
            strip_ansi(&out.lock()),
            expected,
            "terminator: {terminator:?}"
        );
        assert_eq!(*err.lock(), "");
    }
}

/// A provider-supplied blank line splits one reasoning region into two blocks.
///
/// This is the channel a provider uses to segment reasoning it delivers as one
/// continuous text stream: without the blank line, the next part's leading
/// `**Header**` parses as bold continuing the previous part's last sentence
/// instead of opening a block of its own.
#[test]
fn test_provider_supplied_separator_splits_reasoning_blocks() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::None;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "First section.".into(),
    });
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "\n\n".into(),
    });
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "**Second section**".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(
        strip_ansi(&out.lock()),
        "First section.\n\n**Second section**\n\n"
    );
}

/// The gap between two reasoning blocks stays inside the reasoning region and
/// carries its background; the gap where reasoning gives way to a message does
/// not.
#[test]
fn test_reasoning_block_gap_is_shaded() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "First section.\n\nSecond section.".into(),
    });
    renderer.render_response(&ChatResponse::Message {
        message: "Answer\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let output = out.lock().clone();
    assert_eq!(
        output.matches("\x1b[48;5;236m\x1b[K\x1b[49m").count(),
        1,
        "expected one shaded separator between the reasoning blocks and an unshaded one before \
         the message, got: {output:?}"
    );
}

/// A stream error mid-reasoning commits what was streamed and resets the
/// renderer before the continuation request goes out.
/// The reasoning region spans that boundary, so the gap the interrupted block
/// owes stays inside the region and keeps its background.
#[test]
fn test_reasoning_gap_across_a_continuation_is_shaded() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "First section.\n\n".into(),
    });
    renderer.flush_for_continuation();
    renderer.reset_preserving_region();
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Second section.\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let output = out.lock().clone();
    assert_eq!(
        output,
        "\u{1b}[48;5;236mFirst \
         section.\u{1b}[48;5;236m\u{1b}[K\u{1b}[0m\n\u{1b}[48;5;236m\u{1b}[K\u{1b}[49m\n\u{1b}[48;\
         5;236mSecond section.\u{1b}[48;5;236m\u{1b}[K\u{1b}[0m\n\n"
    );
}

/// The provider is free to resume an interrupted reasoning block with the
/// answer instead of more reasoning.
/// The gap then leaves the reasoning region, so it is unshaded, the same output
/// the reasoning-to-answer transition produces without a retry in between.
#[test]
fn test_reasoning_gap_across_a_continuation_into_a_message_is_unshaded() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "First section.\n\n".into(),
    });
    renderer.flush_for_continuation();
    renderer.reset_preserving_region();
    renderer.render_response(&ChatResponse::Message {
        message: "Answer.\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let output = out.lock().clone();
    assert_eq!(
        output,
        "\u{1b}[48;5;236mFirst section.\u{1b}[48;5;236m\u{1b}[K\u{1b}[0m\n\nAnswer.\n\n"
    );
}

#[test]
fn test_message_buffer_flushed_on_explicit_flush() {
    let (mut renderer, out, _err) = create_renderer();

    // Partial message with no block boundary
    renderer.render_response(&ChatResponse::Message {
        message: "Incomplete line".into(),
    });

    renderer.printer.flush();
    assert_eq!(*out.lock(), "");

    // Explicit flush forces remaining content out
    renderer.flush();
    renderer.printer.flush();
    assert!(
        out.lock().contains("Incomplete line"),
        "flush() should emit buffered content"
    );
}

#[test]
fn test_whitespace_only_block_not_printed() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    // Simulate Anthropic emitting "\n\n" before a thinking block
    renderer.render_response(&ChatResponse::Message {
        message: "\n\n".into(),
    });
    // Transition to reasoning triggers flush of the buffered "\n\n"
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking about it\n\n".into(),
    });

    renderer.printer.flush();
    let output = out.lock().clone();
    // The "\n\n" should not produce any output; only reasoning appears
    assert!(
        !output.starts_with('\n'),
        "Whitespace-only block should be suppressed, got: {output:?}"
    );
    assert!(
        output.contains("Thinking about it"),
        "Reasoning content should still render"
    );
}

#[test]
fn test_reasoning_background_color_applied() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Deep thought\n\n".into(),
    });

    renderer.printer.flush();
    let output = out.lock().clone();
    assert!(
        output.contains("\x1b[48;5;236m"),
        "Reasoning should have background color set, got: {output:?}"
    );
    assert!(
        output.contains("\x1b[K"),
        "Lines should use erase-to-EOL for full-width background, got: {output:?}"
    );
    assert!(
        output.contains("Deep thought"),
        "Content should still be present"
    );
}

/// A provider can return a thinking block with no text in it: a redacted block,
/// or one whose text was withheld and only its signature streamed.
/// Such a block renders nothing, so it must not open a reasoning region --
/// otherwise every tool call that follows is shaded by reasoning the reader
/// never saw.
#[test]
fn a_textless_reasoning_chunk_does_not_open_a_reasoning_region() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: String::new(),
    });
    let background = renderer.enter_tool_call();

    assert!(
        background.is_none(),
        "a textless thinking block must leave the tool chrome unshaded"
    );
    renderer.printer.flush();
    assert_eq!(out.lock().clone(), "");
}

/// The region a textless block sits inside stays open: a redacted block between
/// two thinking blocks splits the text, not the region.
#[test]
fn a_textless_reasoning_chunk_does_not_close_an_open_region() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, _out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking about it.\n\n".into(),
    });
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: String::new(),
    });
    let background = renderer.enter_tool_call();

    assert!(
        background.is_some(),
        "reasoning already on screen must keep shading the tool chrome"
    );
}

#[test]
fn test_reasoning_background_not_applied_to_messages() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Message {
        message: "Plain answer\n\n".into(),
    });

    renderer.printer.flush();
    let output = out.lock().clone();
    assert!(
        !output.contains("\x1b[48;5;236m"),
        "Message should not have reasoning background, got: {output:?}"
    );
}

/// A prompt taken while a reasoning region is open carries its background, and
/// one taken after the region has ended does not.
///
/// The interrupt menu is what bites: it takes its writer from the same printer
/// a tool decision last named a region on, at a point where the assistant has
/// moved on to an ordinary message.
/// Nothing about that menu knows a region ever existed, so the region has to
/// stop claiming it.
#[test]
fn a_message_after_reasoning_closes_the_region_for_later_prompts() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));

    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut renderer = ChatRenderer::new(printer.clone(), config.style, RenderFlow::Live);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Checking the README.\n\n".into(),
    });
    printer.flush();
    out.lock().clear();

    {
        let mut prompt = printer.prompt_writer();
        write!(prompt, "Interrupted").unwrap();
    }
    printer.flush();
    assert_eq!(
        *out.lock(),
        "\x1b[48;5;236mInterrupted\x1b[49m",
        "a prompt inside the region is a visual row like any other"
    );

    renderer.render_response(&ChatResponse::Message {
        message: "The title is `# Jean-Pierre`.\n\n".into(),
    });
    printer.flush();
    out.lock().clear();

    {
        let mut prompt = printer.prompt_writer();
        write!(prompt, "Interrupted").unwrap();
    }
    printer.flush();
    assert_eq!(*out.lock(), "Interrupted");
}

/// The clear covers a background the tool-call path named, not just one this
/// renderer opened.
///
/// A tool decision resolves the per-tool region itself, which can leave the
/// reasoning region or opt out of it per tool, and sets it on the printer
/// directly.
/// The message that ends the reasoning has to take that back, or the last tool
/// of the turn keeps colouring every prompt after it.
#[test]
fn a_tool_calls_region_does_not_outlive_the_reasoning_it_came_from() {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));

    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer);
    let mut renderer = ChatRenderer::new(printer.clone(), config.style, RenderFlow::Live);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Checking the README.\n\n".into(),
    });
    renderer.enter_tool_call();

    // Stands in for the tool coordinator, which names the region when a call's
    // prompt opens.
    printer.set_prompt_background(Some(DefaultBackground {
        color: markdown::color(Color::Ansi256(236)),
        fill: BackgroundFill::Terminal,
    }));

    renderer.render_response(&ChatResponse::Message {
        message: "The title is `# Jean-Pierre`.\n\n".into(),
    });
    printer.flush();
    out.lock().clear();

    {
        let mut prompt = printer.prompt_writer();
        write!(prompt, "Interrupted").unwrap();
    }
    printer.flush();
    assert_eq!(*out.lock(), "Interrupted");
}

#[test]
fn test_reasoning_background_separator_unshaded_before_message() {
    // Regression: the blank line between reasoning and the following message
    // must not carry the reasoning background. The shading ends at the last
    // line with actual reasoning content.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking\n\n".into(),
    });
    renderer.render_response(&ChatResponse::Message {
        message: "Answer\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let output = out.lock().clone();
    assert!(
        output.contains("\x1b[48;5;236m"),
        "reasoning content should still be shaded, got: {output:?}"
    );
    // A shaded blank separator is `<bg><erase-to-EOL><reset-bg>`. With a single
    // reasoning paragraph the only gap is the one before the message, so none
    // should appear.
    assert!(
        !output.contains("\x1b[48;5;236m\x1b[K\x1b[49m"),
        "the separator before the message must be unshaded, got: {output:?}"
    );
}

#[test]
fn test_reasoning_background_shades_gap_between_paragraphs() {
    // Multi-paragraph reasoning stays a contiguous shaded region: the blank
    // line between two reasoning paragraphs keeps the background, while the gap
    // to the following message does not.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "First paragraph\n\nSecond paragraph\n\n".into(),
    });
    renderer.render_response(&ChatResponse::Message {
        message: "Answer\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let output = out.lock().clone();
    // Exactly one shaded separator: between the two reasoning paragraphs, not
    // after the last one.
    assert_eq!(
        output.matches("\x1b[48;5;236m\x1b[K\x1b[49m").count(),
        1,
        "expected one shaded inter-paragraph separator, got: {output:?}"
    );
    assert!(output.contains("First paragraph"), "got: {output:?}");
    assert!(output.contains("Second paragraph"), "got: {output:?}");
    assert!(output.contains("Answer"), "got: {output:?}");
}

#[test]
fn test_fenced_code_block_streams_without_double_fence() {
    let (mut renderer, out, _err) = create_renderer_with_source_display();

    // Simulate a fenced code block arriving in chunks
    renderer.render_response(&ChatResponse::Message {
        message: "```json\n".into(),
    });
    renderer.render_response(&ChatResponse::Message {
        message: "{\"key\": \"value\"}\n".into(),
    });
    renderer.render_response(&ChatResponse::Message {
        message: "```\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let output = out.lock().clone();
    let plain = strip_ansi(&output);
    // The opening fence should appear exactly once.
    assert_eq!(
        plain.matches("```").count(),
        2,
        "Should have exactly one opening and one closing fence, got: {plain:?}"
    );
    assert!(
        plain.contains("{\"key\": \"value\"}"),
        "Code content should be present, got: {plain:?}"
    );
}

#[test]
fn test_fenced_code_block_with_language_tag() {
    let (mut renderer, out, _err) = create_renderer_with_source_display();

    renderer.render_response(&ChatResponse::Message {
        message: "```rust\nfn main() {}\n```\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let output = out.lock().clone();
    let plain = strip_ansi(&output);
    assert!(
        plain.contains("```rust"),
        "Opening fence with language should be present, got: {plain:?}"
    );
    assert!(
        plain.contains("fn main()"),
        "Code content should be present, got: {plain:?}"
    );
}

#[test]
fn test_code_block_without_trailing_newline_is_balanced() {
    let (mut renderer, out, _err) = create_renderer_with_source_display();

    // The common LLM shape: a message ending on its closing fence with no
    // trailing newline. The close previously fell into the flush path, got
    // re-parsed by comrak into a stray fence pair, and left the escalated
    // opening fence unmatched.
    renderer.render_response(&ChatResponse::Message {
        message: "```sh\necho hi\n```".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let plain = strip_ansi(&out.lock());
    assert!(
        plain.contains("echo hi"),
        "code content should render, got: {plain:?}"
    );
    // One escalated opening fence and one matching escalated closing fence.
    assert_eq!(
        plain.matches("`````").count(),
        2,
        "expected a matched pair of escalated fences, got: {plain:?}"
    );
    // No leftover comrak-generated bare fence pair.
    assert!(
        !plain.contains("```\n```"),
        "should not emit a duplicated 3-backtick fence pair, got: {plain:?}"
    );
}

#[test]
fn test_text_before_and_after_code_block() {
    let (mut renderer, out, _err) = create_renderer();

    renderer.render_response(&ChatResponse::Message {
        message: "Before\n\n```\ncode\n```\nAfter\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let output = out.lock().clone();
    assert!(
        output.contains("Before"),
        "Text before code block should render, got: {output:?}"
    );
    assert!(
        output.contains("code"),
        "Code content should render, got: {output:?}"
    );
    assert!(
        output.contains("After"),
        "Text after code block should render, got: {output:?}"
    );
}

/// Regression for two bugs in the fence-inside-list-item render path:
///
/// 1. Visible content in syntax-highlighted code lines was indented N columns
///    too far right, because the syntect-appended `\x1b[0m` (reset emitted
///    *after* the trailing `\n`) was treated as the start of a new line and
///    given an indent of its own.
/// 2. The closing fence inside a list item was followed by a spurious blank
///    line, breaking the visual flow of the surrounding list.
#[test]
fn test_fence_inside_list_item_indents_correctly_and_no_trailing_blank() {
    let mut config = AppConfig::new_test();
    config.style.markdown.theme = None;
    config.style.markdown.display = MarkdownDisplay::Source;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Message {
        message: "\
1. Workspace config grants:
   ```toml
   [[conversation.tools.fs_modify_file.access.fs]]
      path = \".\"
      read = true
   ```
2. Conversation adds a mount.
"
        .into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let plain = strip_ansi(&out.lock());
    let lines: Vec<&str> = plain.lines().collect();

    // Code content lines inside the list item stay at the list's
    // content_column (3) + their own intra-block indent. The TOML
    // table content was at column 6 in the source; it must render at
    // column 6, not 9.
    assert!(
        lines.contains(&"      path = \".\""),
        "`path = \".\"` should render at column 6. Got:\n{plain}"
    );
    assert!(
        lines.contains(&"      read = true"),
        "`read = true` should render at column 6. Got:\n{plain}"
    );

    // Closing fence sits at the opening fence's column (3).
    assert!(
        lines.contains(&"   `````"),
        "closing fence should render at column 3. Got:\n{plain}"
    );

    // No blank line between the closing fence and the next list item.
    let fence_idx = lines
        .iter()
        .position(|l| *l == "   `````")
        .expect("closing fence missing");
    assert_eq!(
        lines.get(fence_idx + 1),
        Some(&"2. Conversation adds a mount."),
        "next list item should sit directly under the closing fence. Got:\n{plain}"
    );
}

#[test]
fn test_fenced_code_block_syntax_highlighting() {
    let mut config = AppConfig::new_test();
    config.style.markdown.theme = None;
    config.style.markdown.display = MarkdownDisplay::Source;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Message {
        message: indoc::indoc! {"
            ```rust
            fn main() {
                println!(\"test\");
            }
            ```
        "}
        .into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let output = out.lock().clone();
    // gruvbox-dark highlighting for the Rust snippet.
    //
    // Each line is highlighted individually by the streaming code path,
    // so each line ends with a \x1b[0m reset before the next line's
    // escape sequences begin.
    let expected = concat!(
        // A dim fence, and the language in the theme's inline-code color.
        "\x1b[2m`````\x1b[22m\x1b[38;2;250;189;47mrust\x1b[39m\n",
        "\x1b[38;2;142;192;124mfn",
        "\x1b[38;2;251;241;199m ",
        "\x1b[38;2;184;187;38mmain",
        "\x1b[38;2;251;241;199m(",
        "\x1b[38;2;251;241;199m)",
        "\x1b[38;2;251;241;199m ",
        "\x1b[38;2;251;241;199m{",
        "\x1b[38;2;251;241;199m\n",
        "\x1b[0m",
        "\x1b[38;2;251;241;199m    ",
        "\x1b[38;2;251;241;199mprintln!",
        "\x1b[38;2;251;241;199m(",
        "\x1b[38;2;251;241;199m\"",
        "\x1b[38;2;184;187;38mtest",
        "\x1b[38;2;251;241;199m\"",
        "\x1b[38;2;251;241;199m)",
        "\x1b[38;2;251;241;199m;",
        "\x1b[38;2;251;241;199m\n",
        "\x1b[0m",
        "\x1b[38;2;251;241;199m}",
        "\x1b[38;2;251;241;199m\n",
        "\x1b[0m",
        "\x1b[2m`````\x1b[22m\n",
        // render_closing_fence appends a block separator after the fence
        "\n",
    );
    assert_eq!(output, expected);
}

#[test]
fn rendered_display_streams_a_code_block_on_a_background_with_a_line_for_each_fence() {
    let mut config = rendered_config();
    config.style.markdown.theme = None;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Message {
        message: "```\necho hi\n```\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    // Three shaded lines, each closed before its line break: an empty one for
    // the opening fence, the code, and an empty one for the closing fence.
    // The code has no language to highlight it by, so it is written in the
    // theme's plain foreground.
    // The blank line after them separates the block from what follows.
    assert_eq!(
        *out.lock(),
        "\x1b[48;2;60;58;54m\x1b[K\x1b[0m\n\x1b[48;2;60;58;54m\x1b[38;2;137;129;109mecho \
         hi\x1b[K\x1b[0m\n\x1b[48;2;60;58;54m\x1b[K\x1b[0m\n\n"
    );
}

#[test]
fn rendered_display_shows_the_language_of_a_streamed_code_block() {
    let mut config = rendered_config();
    config.style.markdown.theme = None;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Message {
        message: "```sh\necho hi\n```\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let output = out.lock().clone();
    assert_eq!(strip_ansi(&output), "sh\necho hi\n\n\n");
    assert!(
        output.starts_with(
            "\x1b[48;2;60;58;54m\x1b[2m\x1b[38;2;250;189;47msh\x1b[22m\x1b[39m\x1b[K\x1b[0m\n"
        ),
        "a dim, colored language line on the code background, got: {output:?}"
    );
}

#[test]
fn rendered_display_keeps_a_code_block_in_a_list_item_under_the_item() {
    let mut config = rendered_config();
    config.style.markdown.theme = None;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Message {
        message: "1. Run:\n   ```\n   echo hi\n   ```\n2. Done.\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    // Every line of the block opens with the item's indent and the band starts
    // after it, the empty lines standing in for the fences included, as in a
    // block rendered in one call.
    assert_eq!(
        *out.lock(),
        concat!(
            "1. Run:\n",
            "   \x1b[48;2;60;58;54m\x1b[K\x1b[0m\n",
            "   \x1b[48;2;60;58;54m\x1b[38;2;137;129;109mecho hi\x1b[K\x1b[0m\n",
            "   \x1b[48;2;60;58;54m\x1b[K\x1b[0m\n",
            "2. Done.\n\n",
        )
    );
}

/// In a shaded region, the indent in front of a streamed code block is on the
/// region's background and the band starts after it.
#[test]
fn rendered_display_puts_the_indent_of_a_streamed_code_block_on_the_region() {
    let mut config = rendered_config();
    config.style.markdown.theme = None;
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::reasoning(
        "1. Run:\n   ```\n   echo hi\n   ```\n2. Done.\n",
    ));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(
        *out.lock(),
        concat!(
            "\x1b[48;5;236m1. Run:\x1b[48;5;236m\x1b[K\x1b[0m\n",
            "\x1b[48;5;236m\x1b[K\x1b[49m\n",
            "\x1b[48;5;236m   \x1b[48;2;60;58;54m\x1b[K\x1b[0m\n",
            "\x1b[48;5;236m   \x1b[48;2;60;58;54m\x1b[38;2;137;129;109mecho hi\x1b[K\x1b[0m\n",
            "\x1b[48;5;236m   \x1b[48;2;60;58;54m\x1b[K\x1b[0m\n",
            "\x1b[48;5;236m2. Done.\x1b[48;5;236m\x1b[K\x1b[0m\n\n",
        )
    );
}

/// A code block takes the same lines in both display modes: a line on the code
/// background stands in for each fence, whether or not it names a language.
#[test]
fn a_code_block_takes_the_same_lines_rendered_and_as_source() {
    let message = "```sh\ncat foo.txt\n```\n\n```\nplain\n```\n";

    let (mut renderer, out, _err) = create_renderer_with_source_display();
    renderer.render_response(&ChatResponse::Message {
        message: message.into(),
    });
    renderer.flush();
    renderer.printer.flush();
    assert_eq!(
        strip_ansi(&out.lock()),
        "`````sh\ncat foo.txt\n`````\n\n`````\nplain\n`````\n\n"
    );

    let (mut renderer, out, _err) = create_renderer_with_rendered_display();
    renderer.render_response(&ChatResponse::Message {
        message: message.into(),
    });
    renderer.flush();
    renderer.printer.flush();
    assert_eq!(
        strip_ansi(&out.lock()),
        "sh\ncat foo.txt\n\n\n\nplain\n\n\n"
    );
}

/// The `ansi` theme uses the terminal's own background and has no other to
/// offer, so a code block keeps its fences.
#[test]
fn rendered_display_keeps_the_fences_of_a_code_block_under_the_ansi_theme() {
    let mut config = rendered_config();
    config.style.markdown.theme = Some("ansi".into());
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Message {
        message: "```\necho hi\n```\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(
        *out.lock(),
        "\x1b[2m`````\x1b[22m\necho hi\n\x1b[2m`````\x1b[22m\n\n"
    );
}

/// Under the default theme, gruvbox-dark, whose background is `#282828`.
/// A terminal set to the same colors shows that background as none at all, so
/// the span is drawn on a different one, in a color other than plain text's.
#[test]
fn rendered_display_marks_inline_code_under_the_default_theme() {
    let (mut renderer, out, _err) = create_renderer_with_rendered_display();

    renderer.render_response(&ChatResponse::Message {
        message: "Run `x`.\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(
        *out.lock(),
        "Run \x1b[38;2;250;189;47m\x1b[48;2;60;58;54m x \x1b[39m\x1b[49m.\n\n"
    );
}

/// On a light terminal the default theme is gruvbox-light, whose background is
/// `#fbf1c7` and foreground `#3c3836`: inline code is its dark yellow `#b57614`
/// on a band 10% darker than that background (`#e8dfb9`), not the dark band of
/// gruvbox-dark.
#[test]
fn rendered_display_marks_inline_code_in_light_colors_on_a_light_terminal() {
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    printer.set_terminal_palette(TerminalPalette {
        foreground: Rgb {
            r: 0x3c,
            g: 0x38,
            b: 0x36,
        },
        background: Rgb {
            r: 0xfb,
            g: 0xf1,
            b: 0xc7,
        },
    });
    let mut renderer = ChatRenderer::new(
        Arc::new(printer),
        rendered_config().style,
        RenderFlow::Replay,
    );

    renderer.render_response(&ChatResponse::Message {
        message: "Run `x`.\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(
        *out.lock(),
        "Run \x1b[38;2;181;118;20m\x1b[48;2;232;223;185m x \x1b[39m\x1b[49m.\n\n"
    );
}

/// Styled output keeps its markdown unless told otherwise, so what is copied
/// out of the terminal is still markdown.
#[test]
fn source_display_is_the_default_for_styled_output() {
    let (mut renderer, out, _err) = create_renderer();

    renderer.render_response(&ChatResponse::Message {
        message: "A **bold** word.\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(
        *out.lock(),
        "A \x1b[2m**\x1b[22m\x1b[1mbold\x1b[22m\x1b[2m**\x1b[22m word.\n\n"
    );
}

#[test]
fn rendered_display_drops_the_delimiters() {
    let (mut renderer, out, _err) = create_renderer_with_rendered_display();

    renderer.render_response(&ChatResponse::Message {
        message: "A **bold** word.\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "A \x1b[1mbold\x1b[22m word.\n\n");
}

#[test]
fn rendered_display_streams_task_items_with_checkboxes() {
    let (mut renderer, out, _err) = create_renderer_with_rendered_display();

    renderer.render_response(&ChatResponse::Message {
        message: "- [ ] todo\n- [x] done\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "☐ todo\n☑ done\n\n");
}

#[test]
fn rendered_display_draws_a_table_as_a_box() {
    let (mut renderer, out, _err) = create_renderer_with_rendered_display();

    renderer.render_response(&ChatResponse::Message {
        message: "| a | b |\n|---|---|\n| c | d |\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(
        strip_ansi(&out.lock()),
        "┌─────┬─────┐\n│ a   │ b   │\n├─────┼─────┤\n│ c   │ d   │\n└─────┴─────┘\n\n"
    );
}

/// An element with a display of its own is shown that way inside rendered
/// markdown, in the colors it has when everything is shown as source.
#[test]
fn an_element_shown_as_source_keeps_its_markdown_in_rendered_output() {
    let mut config = rendered_config();
    config.style.markdown.elements.strong.display = Some(MarkdownDisplay::Source);
    config.style.markdown.elements.inline_code.display = Some(MarkdownDisplay::Source);
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Message {
        message: "A **b** and *c* and `d`.\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(
        *out.lock(),
        concat!(
            "A \x1b[2m**\x1b[22m\x1b[1mb\x1b[22m\x1b[2m**\x1b[22m and \x1b[3mc\x1b[23m and ",
            "\x1b[38;2;250;189;47m\x1b[48;2;60;58;54m\x1b[2m`\x1b[22md\x1b[2m`\x1b[22m",
            "\x1b[39m\x1b[49m.\n\n",
        )
    );
}

#[test]
fn marker_text_from_the_config_replaces_the_markers() {
    let mut config = rendered_config();
    config.style.markdown.elements.bullet_marker.text = Some("-".into());
    config.style.markdown.elements.heading_marker.h2.text = Some(String::new());
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Message {
        message: "## Title\n\n- item\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(strip_ansi(&out.lock()), "Title\n\n- item\n\n");
}

/// Output without styling is always source, so what the elements are set to is
/// left out of it as well.
#[test]
fn unstyled_output_ignores_what_the_elements_are_set_to() {
    let mut config = AppConfig::new_test();
    config.style.markdown.elements.bullet_marker.text = Some("•".into());
    config.style.markdown.elements.heading_marker.h2.text = Some(String::new());
    config.style.markdown.elements.inline_code.display = Some(MarkdownDisplay::Rendered);
    let (printer, out, _err) = Printer::memory(OutputFormat::Text);
    let mut renderer =
        ChatRenderer::new(Arc::new(printer.clone()), config.style, RenderFlow::Replay);

    renderer.render_response(&ChatResponse::Message {
        message: "## Title\n\n- item `x`\n\n".into(),
    });
    renderer.flush();
    printer.flush();

    assert_eq!(*out.lock(), "## Title\n\n- item `x`\n\n");
}

/// A color set to `inherit` drops the one rendered markdown gives the element,
/// and `default` is the terminal's own.
#[test]
fn inherited_and_default_colors_from_the_config_reach_the_output() {
    let mut config = rendered_config();
    config.style.markdown.elements.heading.h1.fg = Some(ElementColor::Inherit);
    config.style.markdown.elements.inline_code.bg = Some(ElementColor::Default);
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Message {
        message: "# Title\n\nRun `x`.\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    // The heading is bold without its magenta. The code keeps its color and
    // has no background, nor the padding that comes with one.
    assert_eq!(
        *out.lock(),
        "\x1b[1mTitle\x1b[22m\n\nRun \x1b[38;2;250;189;47mx\x1b[39m.\n\n"
    );
}

#[test]
fn source_display_keeps_the_delimiters_in_styled_output() {
    let (mut renderer, out, _err) = create_renderer_with_source_display();

    renderer.render_response(&ChatResponse::Message {
        message: "A **bold** word.\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    // The delimiters are dim and outside the bold.
    assert_eq!(
        *out.lock(),
        "A \x1b[2m**\x1b[22m\x1b[1mbold\x1b[22m\x1b[2m**\x1b[22m word.\n\n"
    );
}

/// Output without styling has nothing to show in place of the syntax
/// characters, so it keeps them whatever the setting says.
#[test]
fn unstyled_output_is_shown_as_source_under_rendered() {
    let (printer, out, _err) = Printer::memory(OutputFormat::Text);
    let mut renderer = ChatRenderer::new(
        Arc::new(printer.clone()),
        rendered_config().style,
        RenderFlow::Replay,
    );

    renderer.render_response(&ChatResponse::Message {
        message: "A **bold** word and `code`.\n\n```sh\necho hi\n```\n".into(),
    });
    renderer.flush();
    printer.flush();

    assert_eq!(
        *out.lock(),
        "A **bold** word and `code`.\n\n`````sh\necho hi\n`````\n\n"
    );
}

#[test]
fn test_no_separator_for_consecutive_messages() {
    let mut config = AppConfig::new_test();
    config.style.markdown.wrap_width = 0;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Message {
        message: "First ".into(),
    });

    // Flush does not print anything, until a "block" is complete
    renderer.printer.flush();
    assert_eq!(*out.lock(), "");

    renderer.render_response(&ChatResponse::Message {
        message: " Second\n\n".into(),
    });

    // Flush prints the paragraph "block".
    // The double space between "First" and "Second" is preserved from
    // the source ("First " + " Second"); CommonMark doesn't collapse
    // interior spaces.
    renderer.printer.flush();
    assert_eq!(*out.lock(), "First  Second\n\n");
}

#[test]
fn test_blank_line_after_tool_calls_before_message() {
    let (mut renderer, out, err) = create_renderer();

    renderer.render_response(&ChatResponse::Message {
        message: "Before tools\n\n".into(),
    });
    renderer.printer.flush();

    // Simulate tool calls being rendered between message chunks.
    // The turn loop calls set_tool_call_kind() when tool calls arrive.
    renderer.transition_to_tool_call();

    // Next message content should be separated by a blank line.
    renderer.render_response(&ChatResponse::Message {
        message: "After tools\n\n".into(),
    });
    renderer.printer.flush();

    // The gap goes out with the chrome it spaces from, leaving the two message
    // blocks separated by the first one's own trailing blank line.
    assert_eq!(*err.lock(), "\n");
    assert_eq!(*out.lock(), "Before tools\n\nAfter tools\n\n");
}

#[test]
fn test_no_blank_line_for_consecutive_messages_without_tool_calls() {
    let (mut renderer, out, _err) = create_renderer();

    renderer.render_response(&ChatResponse::Message {
        message: "First paragraph\n\n".into(),
    });
    renderer.render_response(&ChatResponse::Message {
        message: "Second paragraph\n\n".into(),
    });
    renderer.printer.flush();

    let output = out.lock().clone();
    // No extra blank line between consecutive messages.
    assert_eq!(output, "First paragraph\n\nSecond paragraph\n\n");
}

/// Latency shape a streamed paragraph must exhibit, asserted alongside
/// byte-identity (which alone would pass a paragraph that never streams).
#[derive(Clone, Copy)]
enum Latency {
    /// Word-wrapped prose with an unambiguous lead: at least one committed line
    /// is printed before the terminator.
    Streams,
    /// Nothing is printed before the first source newline: an unbreakable run
    /// or non-wrapping paragraph the renderer cannot commit, or a single-line
    /// ambiguous-lead paragraph the buffer does not classify until its newline.
    Holds,
}

struct StreamingFixture {
    name: &'static str,
    /// The streaming part, fed before the terminator.
    body: &'static str,
    /// Everything fed after `body`: the terminator and any trailing blocks.
    rest: &'static str,
    wrap_width: usize,
    reasoning: bool,
    latency: Latency,
}

fn streaming_config(fx: &StreamingFixture) -> AppConfig {
    let mut config = AppConfig::new_test();
    config.style.markdown.wrap_width = fx.wrap_width;
    // Disable typewriter pacing: per-character feeding stays fast and output is
    // deterministic. Pacing only affects timing, never the emitted bytes.
    config.style.typewriter.text_delay = DelayDuration::instant();
    config.style.typewriter.code_delay = DelayDuration::instant();
    if fx.reasoning {
        config.style.reasoning.display = ReasoningDisplayConfig::Full;
        config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    } else {
        config.style.reasoning.background = ReasoningBackground::None;
    }
    config
}

/// Feed `text` one character at a time, maximally fragmenting inline constructs
/// across input chunks.
fn feed_chars(renderer: &mut ChatRenderer, reasoning: bool, text: &str) {
    for ch in text.chars() {
        let piece = ch.to_string();
        if reasoning {
            renderer.render_response(&ChatResponse::Reasoning { reasoning: piece });
        } else {
            renderer.render_response(&ChatResponse::Message { message: piece });
        }
    }
}

/// Render `body + rest` in a single push.
/// With the terminator present the buffer emits a `Block`, never a
/// `ParagraphChunk`, so this is the non-streaming reference output.
fn render_whole(fx: &StreamingFixture) -> String {
    let (mut r, out, _e) = create_renderer_with_config(streaming_config(fx));
    let full = format!("{}{}", fx.body, fx.rest);
    if fx.reasoning {
        r.render_response(&ChatResponse::Reasoning { reasoning: full });
    } else {
        r.render_response(&ChatResponse::Message { message: full });
    }
    r.flush();
    r.printer.flush();
    out.lock().clone()
}

#[test]
#[expect(clippy::too_many_lines, reason = "flat fixture table")]
fn test_streaming_byte_identity_corpus() {
    let fixtures = [
        StreamingFixture {
            name: "plain_wrap",
            wrap_width: 40,
            reasoning: false,
            latency: Latency::Streams,
            rest: "\n\n",
            body: "This is a generously long paragraph of ordinary prose that comfortably crosses \
                   the streaming threshold and then keeps right on going so the renderer commits \
                   several wrapped lines well before the terminator ever arrives.",
        },
        StreamingFixture {
            name: "no_wrap",
            wrap_width: 0,
            reasoning: false,
            latency: Latency::Holds,
            rest: "\n\n",
            body: "This is a generously long paragraph of ordinary prose that comfortably crosses \
                   the streaming threshold but renders with wrapping disabled, so no visual line \
                   is ever committed before the terminator.",
        },
        StreamingFixture {
            name: "inline_code",
            wrap_width: 40,
            reasoning: false,
            latency: Latency::Streams,
            rest: "\n\n",
            body: "Here is a fair amount of leading prose to cross the threshold and then an \
                   `inline code span` followed by a good deal more trailing prose so the lines \
                   keep wrapping along.",
        },
        StreamingFixture {
            name: "math_span",
            wrap_width: 40,
            reasoning: false,
            latency: Latency::Streams,
            rest: "\n\n",
            body: "Here is a fair amount of leading prose to cross the threshold and then a \
                   $a_1 * b_2 + c_3$ formula followed by a good deal more trailing prose so the \
                   lines keep wrapping.",
        },
        StreamingFixture {
            name: "strong",
            wrap_width: 40,
            reasoning: false,
            latency: Latency::Streams,
            rest: "\n\n",
            body: "Here is a fair amount of leading prose to cross the threshold and then a \
                   **strongly emphasized phrase** followed by a good deal more trailing prose so \
                   the lines keep wrapping.",
        },
        StreamingFixture {
            name: "link",
            wrap_width: 40,
            reasoning: false,
            latency: Latency::Streams,
            rest: "\n\n",
            body: "Here is a fair amount of leading prose to cross the threshold and then a \
                   [labelled link](https://example.com/path) followed by a good deal more \
                   trailing prose to keep going.",
        },
        StreamingFixture {
            name: "image",
            wrap_width: 40,
            reasoning: false,
            latency: Latency::Streams,
            rest: "\n\n",
            body: "Here is a fair amount of leading prose to cross the threshold and then an \
                   ![image alt](https://example.com/i.png) followed by a good deal more trailing \
                   prose to keep going.",
        },
        StreamingFixture {
            name: "superscript",
            wrap_width: 40,
            reasoning: false,
            latency: Latency::Streams,
            rest: "\n\n",
            body: "Here is a fair amount of leading prose to cross the threshold and then a \
                   superscript such as x^2^ sitting mid sentence followed by more trailing prose \
                   to keep wrapping.",
        },
        StreamingFixture {
            name: "subscript",
            wrap_width: 40,
            reasoning: false,
            latency: Latency::Streams,
            rest: "\n\n",
            body: "Here is a fair amount of leading prose to cross the threshold and then a \
                   subscript such as H~2~O sitting mid sentence followed by more trailing prose \
                   to keep wrapping.",
        },
        StreamingFixture {
            name: "orphaned_fence",
            wrap_width: 40,
            reasoning: false,
            latency: Latency::Streams,
            rest: "\n\n```\n\n",
            body: "Let me very carefully re-read the entire file from top to bottom before making \
                   any edit at all, here is exactly the command snippet that I am about to run \
                   for you:```rust",
        },
        StreamingFixture {
            name: "reasoning_bg",
            wrap_width: 40,
            reasoning: true,
            latency: Latency::Streams,
            rest: "\n\n",
            body: "Let me reason at some length about this particular problem in one long \
                   paragraph that runs well past the streaming threshold so the renderer must \
                   commit it line by line.",
        },
        StreamingFixture {
            name: "unbreakable_token",
            wrap_width: 40,
            reasoning: false,
            latency: Latency::Holds,
            rest: "\n\n",
            body: "Supercalifragilisticexpialidocioussupercalifragilisticexpialidocioussupercalif\
                   ragilisticexpialidocioussupercalifragilisticexpialidociousextrapaddinghere",
        },
        StreamingFixture {
            name: "long_url",
            wrap_width: 40,
            reasoning: false,
            latency: Latency::Holds,
            rest: "\n\n",
            body: "https://example.com/a/very/long/path/that/just/keeps/going/segment/after/segme\
                   nt/with/no/spaces/at/all/until/it/passes/both/the/threshold/and/the/width",
        },
        StreamingFixture {
            name: "lead_bracket",
            wrap_width: 40,
            reasoning: false,
            latency: Latency::Holds,
            rest: "\n\n",
            body: "[some-label] followed by a good amount of ordinary prose text that continues \
                   well past the streaming threshold on a single line so it is never classified \
                   early.",
        },
        StreamingFixture {
            name: "lead_angle",
            wrap_width: 40,
            reasoning: false,
            latency: Latency::Holds,
            rest: "\n\n",
            body: "<3 is the little symbol that opens this single long line of prose which then \
                   runs on well past the streaming threshold without ever wrapping or streaming \
                   early.",
        },
        StreamingFixture {
            name: "lead_digit",
            wrap_width: 40,
            reasoning: false,
            latency: Latency::Holds,
            rest: "\n\n",
            body: "100 distinct reasons are spread across this single long line of prose that runs \
                   on well past the streaming threshold so the buffer simply waits for its \
                   newline.",
        },
        StreamingFixture {
            name: "table_wide_later_row",
            wrap_width: 80,
            reasoning: false,
            latency: Latency::Holds,
            rest: "\n\n",
            // A GFM table is not prefix-stable: the wide cell on the fifth row
            // re-pads the columns of the header and earlier rows. It must stay
            // on the whole-block path, never streaming, or byte-identity breaks.
            body: concat!(
                "| Name | Value |\n",
                "| ---- | ----- |\n",
                "| a | 1 |\n",
                "| bb | 22 |\n",
                "| a very wide cell that widens this column well beyond the header | 333 |\n",
                "| c | 4 |",
            ),
        },
    ];

    for fx in &fixtures {
        let whole = render_whole(fx);

        let (mut streamed, out, _e) = create_renderer_with_config(streaming_config(fx));
        feed_chars(&mut streamed, fx.reasoning, fx.body);
        streamed.printer.flush();
        let before_terminator = out.lock().clone();
        match fx.latency {
            Latency::Streams => assert!(
                !before_terminator.is_empty(),
                "{}: expected committed output before the terminator, got nothing",
                fx.name
            ),
            Latency::Holds => assert!(
                before_terminator.is_empty(),
                "{}: expected nothing before the first source newline, got: {before_terminator:?}",
                fx.name
            ),
        }

        feed_chars(&mut streamed, fx.reasoning, fx.rest);
        streamed.flush();
        streamed.printer.flush();

        assert_eq!(*out.lock(), whole, "byte-identity failed for {}", fx.name);
    }
}

#[test]
fn test_streaming_ambiguous_lead_streams_after_first_newline() {
    // An ambiguous block-start lead (`[`) is not classified as a paragraph
    // until its first source newline: nothing streams before that newline, but
    // the paragraph streams normally afterward. This pins the precise boundary
    // of the documented limitation: it is the first newline, not a wholesale
    // failure to stream.
    let mut config = AppConfig::new_test();
    config.style.reasoning.background = ReasoningBackground::None;
    config.style.markdown.wrap_width = 40;
    config.style.typewriter.text_delay = DelayDuration::instant();
    config.style.typewriter.code_delay = DelayDuration::instant();

    let first_line = "[ref] this opening line begins with an ambiguous bracket lead and runs long \
                      enough to comfortably exceed the streaming threshold all by itself here";
    let rest = "and this continues the very same paragraph across a second line of prose that \
                itself wraps several times before the paragraph finally ends.";

    let (mut r, out, _e) = create_renderer_with_config(config.clone());

    feed_chars(&mut r, false, first_line);
    r.printer.flush();
    let before_newline = out.lock().clone();
    assert!(
        before_newline.is_empty(),
        "nothing should stream before the first source newline, got: {before_newline:?}"
    );

    feed_chars(&mut r, false, &format!("\n{rest}"));
    r.printer.flush();
    let after_newline = out.lock().clone();
    assert!(
        !after_newline.is_empty(),
        "the paragraph should stream after its first source newline"
    );

    feed_chars(&mut r, false, "\n\n");
    r.flush();
    r.printer.flush();
    let streamed = out.lock().clone();

    let (mut w, out_w, _e) = create_renderer_with_config(config);
    w.render_response(&ChatResponse::Message {
        message: format!("{first_line}\n{rest}\n\n"),
    });
    w.flush();
    w.printer.flush();

    assert_eq!(streamed, *out_w.lock());
}

#[test]
fn test_streaming_byte_identity_documents() {
    // Whole multi-block documents: long paragraphs (which stream) interspersed
    // with headings, lists, and fenced code (which do not). Streaming a document
    // character by character must produce the same bytes as rendering it whole.
    let documents = [
        (
            "heading_para_list_para",
            concat!(
                "# Section Heading\n",
                "\n",
                "This is the first long paragraph of the document and it runs comfortably ",
                "past the streaming threshold so it streams as chunks while it is fed in.\n",
                "\n",
                "- first list item\n",
                "- second list item\n",
                "- third list item\n",
                "\n",
                "And here is a second long paragraph that also exceeds the threshold so it ",
                "likewise streams in pieces rather than waiting for its terminator to arrive.\n",
                "\n",
            ),
        ),
        (
            "para_code_para",
            concat!(
                "Here is a long introductory paragraph that comfortably exceeds the streaming ",
                "threshold and therefore streams in chunks before the fenced code block below.\n",
                "\n",
                "```rust\n",
                "fn main() {\n",
                "    println!(\"hello\");\n",
                "}\n",
                "```\n",
                "\n",
                "And a closing long paragraph after the code block that also exceeds the ",
                "threshold so it streams in pieces just like the introduction did up above.\n",
                "\n",
            ),
        ),
    ];

    for (name, doc) in documents {
        let mut config = AppConfig::new_test();
        config.style.reasoning.background = ReasoningBackground::None;
        config.style.markdown.wrap_width = 40;
        config.style.typewriter.text_delay = DelayDuration::instant();
        config.style.typewriter.code_delay = DelayDuration::instant();

        let (mut whole, out_whole, _e) = create_renderer_with_config(config.clone());
        whole.render_response(&ChatResponse::Message {
            message: doc.to_string(),
        });
        whole.flush();
        whole.printer.flush();

        let (mut streamed, out_streamed, _e) = create_renderer_with_config(config);
        feed_chars(&mut streamed, false, doc);
        streamed.flush();
        streamed.printer.flush();

        assert_eq!(
            *out_streamed.lock(),
            *out_whole.lock(),
            "byte-identity failed for document {name}"
        );
    }
}

#[test]
fn test_enter_tool_call_after_reasoning_shades_separator_and_returns_background() {
    // A tool call whose immediately preceding chat response was reasoning
    // continues the reasoning region: the deferred separator before it is
    // shaded, and the region background is returned for the chrome to extend.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking\n\n".into(),
    });
    let background = renderer.enter_tool_call();
    renderer.printer.flush();

    assert!(
        background.is_some(),
        "a tool call after reasoning continues the shaded region"
    );
    let output = out.lock().clone();
    assert_eq!(
        output.matches("\x1b[48;5;236m\x1b[K\x1b[49m").count(),
        1,
        "the deferred separator before the tool call should be shaded, got: {output:?}"
    );
}

#[test]
fn test_enter_tool_call_after_message_returns_none_and_stays_unshaded() {
    // A tool call after ordinary message content does not continue a reasoning
    // region, so there is nothing to shade and no background to extend.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Message {
        message: "Answer\n\n".into(),
    });
    let background = renderer.enter_tool_call();
    renderer.printer.flush();

    assert!(
        background.is_none(),
        "a tool call after a message does not continue a reasoning region"
    );
    let output = out.lock().clone();
    assert!(
        !output.contains("\x1b[48;5;236m"),
        "a message and the following tool boundary must not be shaded, got: {output:?}"
    );
}

#[test]
fn test_reasoning_region_survives_tool_call_for_following_tool() {
    // Entering tool-call mode must not erase the memory that the region is
    // reasoning: a second back-to-back tool call still continues the region.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, _out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking\n\n".into(),
    });
    let first = renderer.enter_tool_call();
    let second = renderer.enter_tool_call();

    assert!(
        first.is_some(),
        "first tool call continues the reasoning region"
    );
    assert!(
        second.is_some(),
        "a second tool call still continues the region; the transition into tool-call mode must \
         not clobber the last chat-response kind"
    );
}

#[test]
fn test_enter_tool_call_after_reasoning_without_background_returns_none() {
    // With no reasoning background configured there is no fill to extend, even
    // though the tool call follows reasoning.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::None;
    let (mut renderer, _out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking\n\n".into(),
    });

    assert!(
        renderer.enter_tool_call().is_none(),
        "no reasoning background means no region fill to extend"
    );
}

#[test]
fn test_gap_between_tool_call_and_next_reasoning_is_shaded() {
    // Reasoning → tool call → reasoning: the blank line separating the tool
    // chrome from the resumed reasoning sits inside the region, so it must
    // carry the reasoning background just like the separator before the tool
    // call.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking\n\n".into(),
    });
    renderer.enter_tool_call();
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "More\n\n".into(),
    });
    renderer.printer.flush();

    let output = out.lock().clone();
    assert_eq!(
        output.matches("\x1b[48;5;236m\x1b[K\x1b[49m").count(),
        2,
        "both the separator before the tool call and the gap after it stay inside the region, \
         got: {output:?}"
    );
}

#[test]
fn test_truncate_marks_the_cut_when_whitespace_fills_the_budget() {
    // The chunk carries no text of its own, but it consumes the last of the
    // budget, so the elision marker still lands. This is the render the
    // separation predicate has to agree with.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display =
        ReasoningDisplayConfig::Truncate(TruncateChars { characters: 2 });
    config.style.reasoning.background = ReasoningBackground::None;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "...\n\n");
}

#[test]
fn test_gap_after_tool_call_without_background_is_a_plain_blank_line() {
    // With no reasoning background configured there is nothing to shade, so the
    // deferred gap resolves to a plain blank line and the tool chrome stays
    // separated from the resumed reasoning by exactly one empty line.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::None;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking\n\n".into(),
    });
    renderer.enter_tool_call();
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "More\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "Thinking\n\n\nMore\n\n");
}

#[test]
fn test_gap_after_tool_call_is_unshaded_when_reasoning_renders_nothing() {
    // Reasoning → tool call → a whitespace-only reasoning chunk → message.
    // Interleaved thinking routinely emits such a chunk, which renders nothing,
    // so the gap after the tool chrome ends up between the chrome and the
    // message: it sits outside the reasoning region and must not be shaded.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking\n\n".into(),
    });
    renderer.enter_tool_call();
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "\n\n".into(),
    });
    renderer.render_response(&ChatResponse::Message {
        message: "Answer\n\n".into(),
    });
    renderer.flush();
    renderer.printer.flush();

    let output = out.lock().clone();
    assert_eq!(
        strip_ansi(&output),
        "Thinking\n\n\nAnswer\n\n",
        "the gap after the tool chrome must survive as a plain blank line, got: {output:?}"
    );
    assert_eq!(
        output.matches("\x1b[48;5;236m\x1b[K\x1b[49m").count(),
        1,
        "only the separator before the tool call is shaded; the gap before the message is not, \
         got: {output:?}"
    );
}

#[test]
fn test_tool_calls_stay_adjacent_when_reasoning_between_them_renders_nothing() {
    // A whitespace-only interleaved-thinking chunk between two tool calls marks
    // the region as reasoning but puts nothing on screen, so the two headers are
    // adjacent and the chat renderer contributes no gap between them. (The
    // headers themselves are chrome on stderr, written by the `ToolRenderer`.)
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "\n\n".into(),
    });
    renderer.enter_tool_call();
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "\n\n".into(),
    });
    renderer.enter_tool_call();
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "");
}

#[test]
fn test_gap_between_tool_calls_survives_when_reasoning_between_them_renders() {
    // The counterpart: reasoning that does render between two tool calls keeps
    // its gaps on both sides, all three inside the shaded region.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking\n\n".into(),
    });
    renderer.enter_tool_call();
    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "More\n\n".into(),
    });
    renderer.enter_tool_call();
    renderer.printer.flush();

    let output = out.lock().clone();
    assert_eq!(
        strip_ansi(&output),
        "Thinking\n\n\nMore\n\n",
        "got: {output:?}"
    );
    assert_eq!(
        output.matches("\x1b[48;5;236m\x1b[K\x1b[49m").count(),
        3,
        "the gaps before, after, and following the resumed reasoning all stay inside the region, \
         got: {output:?}"
    );
}

#[test]
fn test_role_header_ends_the_reasoning_region() {
    // A role boundary (a new turn's header, or a user header) ends any
    // reasoning region: a tool call at the start of the next turn must not
    // continue the previous turn's reasoning.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, _out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking\n\n".into(),
    });
    renderer.render_role_header("alice", None, None);

    assert!(
        renderer.enter_tool_call().is_none(),
        "a reasoning region must not survive a role boundary"
    );
}

#[test]
fn test_user_request_ends_the_reasoning_region() {
    // A user message ends any reasoning region, even on the headerless echo
    // path that renders the request without a preceding role header.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    let (mut renderer, _out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking\n\n".into(),
    });
    renderer.render_request("now act");

    assert!(
        renderer.enter_tool_call().is_none(),
        "a reasoning region must not survive a user request"
    );
}

#[test]
fn test_extend_across_tool_calls_disabled_ends_the_region_at_the_tool_call() {
    // With the flag off, a tool call after reasoning does not continue the
    // region: the separator before it is unshaded and no chrome background is
    // returned, restoring the per-block behaviour. The reasoning content itself
    // stays shaded; only the *extension* is gated.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    config.style.reasoning.extend_across_tool_calls = false;
    let (mut renderer, out, _err) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::Reasoning {
        reasoning: "Thinking\n\n".into(),
    });
    let background = renderer.enter_tool_call();
    renderer.printer.flush();

    assert!(
        background.is_none(),
        "with the extension disabled the tool call does not continue the region"
    );
    let output = out.lock().clone();
    assert!(
        output.contains("\x1b[48;5;236m"),
        "the reasoning content itself is still shaded, got: {output:?}"
    );
    assert!(
        !output.contains("\x1b[48;5;236m\x1b[K\x1b[49m"),
        "the separator before the tool call must be unshaded, got: {output:?}"
    );
}

/// A replay renderer showing untrusted content under `sanitize`, with reasoning
/// rendered in full and unshaded.
fn create_sanitizing_renderer(
    sanitize: Sanitization,
) -> (ChatRenderer, SharedBuffer, SharedBuffer) {
    let mut config = AppConfig::new_test();
    config.style.sanitize = sanitize;
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.background = ReasoningBackground::None;
    create_renderer_with_config(config)
}

/// Build a replay renderer with rendered markdown, stripped sanitization, and
/// the given hyperlink config and terminal support.
fn create_linking_renderer(
    hyperlink: Option<Hyperlink>,
    support: HyperlinkSupport,
) -> (ChatRenderer, SharedBuffer) {
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let mut config = rendered_config();
    config.style.sanitize = Sanitization::Strip;
    config.style.markdown.elements.link.hyperlink = hyperlink;
    let renderer = ChatRenderer::new(
        Arc::new(printer.with_hyperlinks(support)),
        config.style,
        RenderFlow::Replay,
    );

    (renderer, out)
}

#[test]
fn a_link_label_is_a_hyperlink_on_a_terminal_that_shows_them() {
    // The message's own OSC 8 sequence is dropped by the sanitizer; the one the
    // renderer writes for the label reaches the terminal.
    let (mut renderer, out) = create_linking_renderer(None, HyperlinkSupport::Recognized);

    renderer.render_response(&ChatResponse::message(
        "[PR #1](https://e.example/1) \x1b]8;;https://evil.example\x07x\x1b]8;;\x07\n\n",
    ));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(
        *out.lock(),
        "\x1b[4m\x1b[38;5;4m\x1b]8;;https://e.example/1\x07PR #1\x1b[24m\x1b[39m\x1b]8;;\x07 \
         \x1b[2m(https://e.example/1)\x1b[22m x\n\n"
    );
}

#[test]
fn a_link_label_is_plain_text_on_a_terminal_not_known_to_show_hyperlinks() {
    let (mut renderer, out) = create_linking_renderer(None, HyperlinkSupport::Unrecognized);

    renderer.render_response(&ChatResponse::message("[PR #1](https://e.example/1)\n\n"));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(
        *out.lock(),
        "\x1b[38;5;4mPR #1\x1b[39m \x1b[2m(https://e.example/1)\x1b[22m\n\n"
    );
}

#[test]
fn redirected_output_keeps_the_url_even_with_osc8() {
    // Redirected output cannot open hyperlinks, so the URL stays visible even
    // under `hyperlink = "osc8"`.
    let (mut renderer, out) =
        create_linking_renderer(Some(Hyperlink::Osc8), HyperlinkSupport::NotTerminal);

    renderer.render_response(&ChatResponse::message("[PR #1](https://e.example/1)\n\n"));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(
        *out.lock(),
        "\x1b[38;5;4mPR #1\x1b[39m \x1b[2m(https://e.example/1)\x1b[22m\n\n"
    );
}

#[test]
fn a_model_message_cannot_move_the_cursor_or_color_its_text() {
    let (mut renderer, out, _) = create_sanitizing_renderer(Sanitization::Strip);

    renderer.render_response(&ChatResponse::message(
        "Hello \x1b[31mred\x1b[0m \x1b[2Jworld\r\n\n",
    ));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "Hello red world\n\n");
}

#[test]
fn a_character_reference_in_a_model_message_cannot_clear_the_screen() {
    let (mut renderer, out, _) = create_sanitizing_renderer(Sanitization::Strip);

    renderer.render_response(&ChatResponse::message("Clear &#27;[2J done\n\n"));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "Clear [2J done\n\n");
}

#[test]
fn a_sequence_split_across_chunks_is_recognized_whole() {
    let (mut renderer, out, _) = create_sanitizing_renderer(Sanitization::Strip);

    renderer.render_response(&ChatResponse::message("Hello \x1b["));
    renderer.render_response(&ChatResponse::message("2Jworld\n\n"));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "Hello world\n\n");
}

#[test]
fn a_sequence_cut_short_by_a_kind_change_does_not_swallow_the_next_kind() {
    // The reasoning ends mid-sequence. The message that follows is filtered on
    // its own, so its opening `2J` is text rather than the end of a sequence the
    // reasoning started.
    let (mut renderer, out, _) = create_sanitizing_renderer(Sanitization::Strip);

    renderer.render_response(&ChatResponse::reasoning("Think \x1b["));
    renderer.render_response(&ChatResponse::message("2Jhello\n\n"));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "Think\n\n2Jhello\n\n");
}

#[test]
fn visualize_marks_a_sequence_left_unfinished_where_its_region_ends() {
    let (mut renderer, out, _) = create_sanitizing_renderer(Sanitization::Visualize);

    renderer.render_response(&ChatResponse::reasoning("Think \x1b["));
    renderer.render_response(&ChatResponse::message("2Jhello\n\n"));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "Think \u{241b}\n\n2Jhello\n\n");
}

#[test]
fn visualize_marks_what_a_model_message_lost() {
    let (mut renderer, out, _) = create_sanitizing_renderer(Sanitization::Visualize);

    renderer.render_response(&ChatResponse::message("a\x1b[2Jb &#27;c\n\n"));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "a\u{241b}b \u{241b}c\n\n");
}

#[test]
fn off_shows_a_model_message_as_written() {
    let (mut renderer, out, _) = create_sanitizing_renderer(Sanitization::Off);

    renderer.render_response(&ChatResponse::message("a\x1b[31mb\n\n"));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "a\x1b[31mb\n\n");
}

#[test]
fn reasoning_is_filtered_like_a_message() {
    let (mut renderer, out, _) = create_sanitizing_renderer(Sanitization::Strip);

    renderer.render_response(&ChatResponse::reasoning(
        "Think \x1b[31mred\x1b]0;title\x07 &#27;[1A\n\n",
    ));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "Think red [1A\n\n");
}

#[test]
fn escape_sequences_do_not_spend_the_reasoning_budget() {
    // The budget counts what is shown: an escape the filter drops neither uses
    // up characters nor gets cut in half by the truncation.
    let mut config = AppConfig::new_test();
    config.style.reasoning.display =
        ReasoningDisplayConfig::Truncate(TruncateChars { characters: 10 });
    config.style.reasoning.background = ReasoningBackground::None;
    let (mut renderer, out, _) = create_renderer_with_config(config);

    renderer.render_response(&ChatResponse::reasoning("\x1b[31mABCDEFGHIJKLMN\n\n"));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "ABCDEFGHIJ...\n\n");
}

#[test]
fn reasoning_the_filter_removes_entirely_supplies_no_separation() {
    let (renderer, _, _) = create_sanitizing_renderer(Sanitization::Strip);

    assert!(!renderer.reasoning_supplies_separation("\x1b[2J"));
    assert!(renderer.reasoning_supplies_separation("\x1b[2Jtext"));
}

#[test]
fn a_user_message_keeps_its_colors_and_closes_them_before_its_line_break() {
    // A pasted colored log should look like the log, but nothing it leaves
    // open may color what JP writes next, and the line break must not be
    // written under a background it left open.
    let (mut renderer, out, _) = create_sanitizing_renderer(Sanitization::Strip);

    renderer.render_request("\x1b[41mfailed\x1b[2J build\r\n");
    renderer.printer.flush();

    assert_eq!(*out.lock(), "\x1b[41mfailed build\x1b[0m\n\n");
}

#[test]
fn a_character_reference_in_a_user_message_cannot_clear_the_screen() {
    // It can still color the text: it is the user's own message.
    let (mut renderer, out, _) = create_sanitizing_renderer(Sanitization::Strip);

    renderer.render_request("Clear&#27;[2J now &#27;[31mred");
    renderer.printer.flush();

    assert_eq!(*out.lock(), "Clear now \x1b[31mred\x1b[0m\n\n");
}

#[test]
fn a_user_message_closes_its_span_under_off() {
    // `off` shows the message as written, and the reset still ends it.
    let (mut renderer, out, _) = create_sanitizing_renderer(Sanitization::Off);

    renderer.render_request("\x1b[2Jcleared");
    renderer.printer.flush();

    assert_eq!(*out.lock(), "\x1b[2Jcleared\x1b[0m\n\n");
}

/// Reasoning rendered in full into a window of `rows` rows above its status
/// row.
///
/// Sets `text_delay` to instant so tests see a complete frame as soon as the
/// printer flushes.
fn window_config(rows: u16) -> AppConfig {
    let mut config = AppConfig::new_test();
    config.style.reasoning.display = ReasoningDisplayConfig::Full;
    config.style.reasoning.window.rows = WindowRows::Fixed(RowCount { rows });
    config.style.typewriter.text_delay = DelayDuration::instant();
    config
}

/// A table is printed only once it is complete; while its rows stream in, a
/// status row says what is being held, and it is erased once the table prints.
#[test]
fn a_held_table_shows_the_formatting_row_until_it_prints() {
    let mut config = rendered_config();
    config.style.typewriter.text_delay = DelayDuration::instant();
    config.style.streaming.formatting.delay_secs = 0;
    let (mut renderer, out, err) = create_window_renderer(config, 24);

    renderer.render_response(&ChatResponse::message("| a | b |\n| - | - |\n| 1 | 2 |\n"));
    renderer.printer.flush();

    assert_eq!(*out.lock(), "");
    let screen = chrome_screen(&err);
    assert_eq!(
        screen.used(),
        ["⏱ Formatting… 0.0s (table, 1 row)"],
        "{screen}"
    );

    renderer.render_response(&ChatResponse::message("\n"));
    renderer.printer.flush();

    let screen = chrome_screen(&err);
    assert!(screen.used().is_empty(), "{screen}");
    assert_eq!(
        strip_ansi(&out.lock()),
        "┌─────┬─────┐\n│ a   │ b   │\n├─────┼─────┤\n│ 1   │ 2   │\n└─────┴─────┘\n\n"
    );
}

/// A list item that prints ends its hold: the next item is held from then on,
/// and the row's clock starts over rather than counting across both items.
#[test]
fn the_formatting_row_starts_over_once_a_held_block_prints() {
    let mut config = rendered_config();
    config.style.typewriter.text_delay = DelayDuration::instant();
    config.style.streaming.formatting.delay_secs = 0;
    config.style.streaming.formatting.interval_ms = 60_000;
    let (mut renderer, out, err) = create_window_renderer(config, 24);

    renderer.render_response(&ChatResponse::message("- one"));
    renderer.printer.flush();
    thread::sleep(Duration::from_millis(200));

    renderer.render_response(&ChatResponse::message("\n- two\n- th"));
    renderer.printer.flush();

    assert_eq!(strip_ansi(&out.lock()), "• one\n");
    let screen = chrome_screen(&err);
    assert_eq!(
        screen.used(),
        ["⏱ Formatting… 0.0s (list item)"],
        "{screen}"
    );
}

/// The reasoning window already shows the response is coming, and keeps the
/// screen while a table in the reasoning is held.
#[test]
fn reasoning_chrome_takes_precedence_over_the_formatting_row() {
    let mut config = window_config(4);
    config.style.streaming.formatting.delay_secs = 0;
    let (mut renderer, _out, err) = create_window_renderer(config, 24);

    renderer.render_response(&ChatResponse::reasoning("| a | b |\n| - | - |\n"));
    renderer.printer.flush();

    let screen = chrome_screen(&err);
    assert_eq!(screen.used(), ["⏱ Reasoning… 0.0s"], "{screen}");
}

/// With a 1-minute `text_delay`, no columns are revealed yet when the status
/// row is drawn.
#[test]
fn the_window_types_reasoning_at_the_text_delay() {
    let mut config = window_config(4);
    config.style.typewriter.text_delay = "1m".parse().unwrap();
    let (mut renderer, _out, err) = create_window_renderer(config, 24);

    renderer.render_response(&ChatResponse::reasoning("Checking the README.\n\n"));
    renderer.printer.flush();

    // Match the timer prefix only: the worker keeps redrawing while the row is
    // being revealed, so slow runners may advance past `0.0s`.
    let screen = chrome_screen(&err);
    assert_eq!(screen.row(0), "", "{screen}");
    assert!(screen.row(1).starts_with("⏱ Reasoning… "), "{screen}");
    assert_eq!(screen.used().len(), 2, "{screen}");
}

/// A live renderer whose printer draws status regions on a terminal 80 columns
/// wide and `rows` rows tall.
///
/// The reasoning window appears the moment it is claimed rather than after the
/// delay that keeps short reasoning from flashing one, so a test can read it as
/// soon as the printer has flushed.
fn create_window_renderer(
    config: AppConfig,
    rows: u16,
) -> (ChatRenderer, SharedBuffer, SharedBuffer) {
    let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer =
        printer.with_terminal(TerminalCapability::interactive(Some(80)).with_rows(Some(rows)));
    let mut renderer = ChatRenderer::new(Arc::new(printer), config.style, RenderFlow::Live);
    renderer.region_delay = Duration::ZERO;

    (renderer, out, err)
}

/// What a terminal shows once it has been sent everything written to `err`.
fn chrome_screen(err: &SharedBuffer) -> Screen {
    let terminal = Terminal::modelled(Size::new(24, 80));
    let mut writer = terminal.writer().expect("a modelled terminal is writable");
    io::Write::write_all(&mut writer, err.lock().as_bytes()).expect("the model takes every byte");

    terminal.screen()
}

/// A live renderer drawing stdout and stderr into one terminal, the way they
/// share a screen when neither is redirected.
///
/// Like [`create_window_renderer`], the window appears the moment it is
/// claimed.
fn create_screen_renderer(config: AppConfig, rows: u16, columns: u16) -> (ChatRenderer, Terminal) {
    let terminal = Terminal::open(Size::new(rows, columns));
    let out = terminal.writer().expect("an open terminal is writable");
    let err = terminal.writer().expect("an open terminal is writable");
    let printer = Printer::new(out, err, None, OutputFormat::TextPretty)
        .with_terminal(TerminalCapability::interactive(Some(columns)).with_rows(Some(rows)));
    let mut renderer = ChatRenderer::new(Arc::new(printer), config.style, RenderFlow::Live);
    renderer.region_delay = Duration::ZERO;

    (renderer, terminal)
}

/// Wait for `predicate`, failing with the screen when it does not hold.
///
/// On a pty the printer's bytes reach the screen on another thread, so reading
/// it without waiting can catch a half-drawn frame.
fn wait(terminal: &Terminal, what: &str, predicate: impl Fn(&Screen) -> bool) -> Screen {
    match terminal.wait_for(what, predicate) {
        Ok(screen) => screen,
        Err(error) => panic!("{error}"),
    }
}

/// Reasoning in the window is chrome: its rows are drawn on stderr in the order
/// they render, the blank line between two paragraphs is an empty row, and none
/// of it reaches stdout, where the transcript is.
#[test]
fn the_window_shows_reasoning_rows_in_order_and_none_on_stdout() {
    let (mut renderer, out, err) = create_window_renderer(window_config(4), 24);

    renderer.render_response(&ChatResponse::reasoning(
        "First paragraph.\n\nSecond paragraph.\n\n",
    ));
    renderer.printer.flush();

    let screen = chrome_screen(&err);
    assert_eq!(
        screen.rows()[..3],
        ["First paragraph.", "", "Second paragraph."],
        "{screen}"
    );
    assert!(screen.row(3).starts_with("⏱ Reasoning… "), "{screen}");
    assert_eq!(*out.lock(), "");
}

/// Consecutive reasoning chunks render into one window: the second chunk's rows
/// join the first's instead of replacing them.
#[test]
fn the_window_survives_consecutive_reasoning_chunks() {
    let (mut renderer, _out, err) = create_window_renderer(window_config(4), 24);

    renderer.render_response(&ChatResponse::reasoning("First paragraph.\n\n"));
    renderer.render_response(&ChatResponse::reasoning("Second paragraph.\n\n"));
    renderer.printer.flush();

    let screen = chrome_screen(&err);
    assert_eq!(
        screen.rows()[..3],
        ["First paragraph.", "", "Second paragraph."],
        "{screen}"
    );
}

/// A tool call takes over the screen: the window is released, reasoning still
/// buffered when the call arrives goes with it rather than onto stdout, and the
/// call's chrome is not shaded, since no reasoning is left on screen for it to
/// continue.
#[test]
fn a_tool_call_releases_the_window_and_the_reasoning_still_buffered() {
    let (mut renderer, out, err) = create_window_renderer(window_config(4), 24);

    renderer.render_response(&ChatResponse::reasoning(
        "Checking the README.\n\nStill thinking",
    ));
    let background = renderer.enter_tool_call();
    renderer.printer.flush();

    assert!(
        !renderer.reasoning_region.is_active(),
        "the tool call released the window"
    );
    assert_eq!(background, None);
    assert_eq!(*out.lock(), "");
    let screen = chrome_screen(&err);
    assert!(screen.used().is_empty(), "{screen}");
}

/// The answer starts on a clear screen: the window is released before the
/// message renders, and reasoning still buffered at that point never reaches
/// stdout.
#[test]
fn the_message_releases_the_window_and_the_reasoning_still_buffered() {
    let (mut renderer, out, err) = create_window_renderer(window_config(4), 24);

    renderer.render_response(&ChatResponse::reasoning(
        "Checking the README.\n\nStill thinking",
    ));
    renderer.render_response(&ChatResponse::message("Answer.\n\n"));
    renderer.printer.flush();

    assert!(
        !renderer.reasoning_region.is_active(),
        "the message released the window"
    );
    assert_eq!(*out.lock(), "Answer.\n\n");
    let screen = chrome_screen(&err);
    assert!(screen.used().is_empty(), "{screen}");
}

/// Ending the turn, or interrupting it, releases the window, and the reasoning
/// still buffered goes with it rather than onto stdout.
#[test]
fn a_flush_releases_the_window_and_the_reasoning_still_buffered() {
    let (mut renderer, out, err) = create_window_renderer(window_config(4), 24);

    renderer.render_response(&ChatResponse::reasoning(
        "Checking the README.\n\nStill thinking",
    ));
    renderer.flush();
    renderer.printer.flush();

    assert!(
        !renderer.reasoning_region.is_active(),
        "the flush released the window"
    );
    assert_eq!(*out.lock(), "");
    let screen = chrome_screen(&err);
    assert!(screen.used().is_empty(), "{screen}");
}

/// A stream retry erases the window, and the reasoning that resumes after it
/// opens a fresh one rather than adding to rows that were already erased.
#[test]
fn reasoning_resumed_after_a_stream_retry_opens_a_fresh_window() {
    let (mut renderer, out, err) = create_window_renderer(window_config(4), 24);

    renderer.render_response(&ChatResponse::reasoning("First paragraph.\n\n"));
    renderer.flush_for_continuation();
    renderer.reset_preserving_region();
    assert!(
        !renderer.reasoning_region.is_active(),
        "the retry released the window"
    );

    renderer.render_response(&ChatResponse::reasoning("Second paragraph.\n\n"));
    renderer.printer.flush();

    let screen = chrome_screen(&err);
    assert_eq!(screen.row(0), "Second paragraph.", "{screen}");
    assert!(!screen.contains("First paragraph."), "{screen}");
    assert_eq!(*out.lock(), "");
}

/// The window keeps the reasoning background behind each row's text, and an
/// inline code span that sets a background of its own hands it back.
#[test]
fn the_window_keeps_the_reasoning_background_after_inline_code() {
    let mut config = window_config(4);
    config.style.markdown.display = MarkdownDisplay::Rendered;
    config.style.reasoning.background = ReasoningBackground::Color(Color::Ansi256(236));
    config.style.markdown.elements.inline_code.bg = Some(Color::Ansi256(240).into());
    let (mut renderer, _out, err) = create_window_renderer(config, 24);

    renderer.render_response(&ChatResponse::reasoning("Run `cargo test` first.\n\n"));
    renderer.printer.flush();

    let drawn = err.lock().clone();
    assert!(
        drawn.contains("\x1b[48;5;240m cargo test \x1b[39m\x1b[48;5;236m first."),
        "the span closes back onto the reasoning background, got: {drawn:?}"
    );
}

/// A replay builds a document, which has no screen for a window to sit on:
/// reasoning renders as `display` says, whatever `window` says.
#[test]
fn a_replay_renders_reasoning_inline_whatever_the_window_says() {
    let mut config = window_config(4);
    config.style.reasoning.background = ReasoningBackground::None;
    let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer =
        printer.with_terminal(TerminalCapability::interactive(Some(80)).with_rows(Some(24)));
    let mut renderer = ChatRenderer::new(Arc::new(printer), config.style, RenderFlow::Replay);

    renderer.render_response(&ChatResponse::reasoning("Checking the README.\n\n"));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "Checking the README.\n\n");
    assert_eq!(*err.lock(), "");
}

/// Where no status region can render, as when stderr is not a terminal,
/// reasoning renders inline exactly as it would with no window configured.
#[test]
fn reasoning_renders_inline_where_no_region_can_render() {
    let mut config = window_config(4);
    config.style.reasoning.background = ReasoningBackground::None;
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let mut renderer = ChatRenderer::new(Arc::new(printer), config.style, RenderFlow::Live);

    renderer.render_response(&ChatResponse::reasoning("Checking the README.\n\n"));
    renderer.flush();
    renderer.printer.flush();

    assert_eq!(*out.lock(), "Checking the README.\n\n");
}

/// A terminal with no room for a single window row gets the reasoning inline,
/// rather than a window holding nothing but its status row.
#[test]
fn reasoning_renders_inline_when_the_window_would_have_no_rows() {
    let cases = [
        // A terminal whose height is unknown cannot size a window.
        (
            WindowRows::Fixed(RowCount { rows: 4 }),
            TerminalCapability::interactive(Some(80)),
        ),
        // A tenth of nine rows is none.
        (
            WindowRows::Auto,
            TerminalCapability::interactive(Some(80)).with_rows(Some(9)),
        ),
    ];

    for (rows, terminal) in cases {
        let mut config = window_config(4);
        config.style.reasoning.window.rows = rows;
        config.style.reasoning.background = ReasoningBackground::None;
        let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
        let mut renderer = ChatRenderer::new(
            Arc::new(printer.with_terminal(terminal)),
            config.style,
            RenderFlow::Live,
        );

        renderer.render_response(&ChatResponse::reasoning("Checking the README.\n\n"));
        renderer.flush();
        renderer.printer.flush();

        assert_eq!(*out.lock(), "Checking the README.\n\n", "rows = {rows:?}");
    }
}

/// Reasoning in the window leaves nothing on screen to space a following tool
/// call from, so a separator a tool result owes stays owed.
#[test]
fn reasoning_in_the_window_supplies_no_separation() {
    let (mut renderer, _out, _err) = create_window_renderer(window_config(4), 24);

    assert!(
        !renderer.reasoning_supplies_separation("Checking the README.\n\n"),
        "a chunk that opens the window"
    );

    renderer.render_response(&ChatResponse::reasoning("Checking the README.\n\n"));

    assert!(
        !renderer.reasoning_supplies_separation("Still thinking.\n\n"),
        "a chunk for the window already open"
    );
}

/// The window is drawn on stderr, so its prose wraps to stderr's width, even
/// when stdout has no width to offer, as when it is redirected.
#[test]
fn the_window_wraps_at_the_width_of_stderr() {
    let mut config = window_config(4);
    config.style.markdown.wrap_width = 80;
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer =
        printer.with_terminal(TerminalCapability::interactive(Some(30)).with_rows(Some(24)));
    let mut renderer = ChatRenderer::new(Arc::new(printer), config.style, RenderFlow::Live);
    renderer.region_delay = Duration::ZERO;

    renderer.render_response(&ChatResponse::reasoning(
        "The loader already handles the empty case, so what is left is the glob.\n\n",
    ));
    renderer.printer.flush();

    // A row wider than the terminal is cut at its edge, so every word survives
    // only when the paragraph was wrapped to fit.
    let screen = chrome_screen(&err);
    let (_status, rows) = screen.used().split_last().expect("the window is drawn");
    assert_eq!(
        rows.join(" "),
        "The loader already handles the empty case, so what is left is the glob.",
        "{screen}"
    );
}

/// With `timer` off, the window is the reasoning rows alone, with no status row
/// below them.
#[test]
fn the_window_has_no_status_row_when_the_timer_is_off() {
    let mut config = window_config(4);
    config.style.reasoning.window.timer = false;
    let (mut renderer, _out, err) = create_window_renderer(config, 24);

    renderer.render_response(&ChatResponse::reasoning("Checking the README.\n\n"));
    renderer.printer.flush();

    let screen = chrome_screen(&err);
    assert_eq!(screen.used(), ["Checking the README."], "{screen}");
}

/// A character budget applies in the window as it does inline: the first
/// characters, then the elision marker.
#[test]
fn a_truncated_display_fills_the_window_with_its_first_characters() {
    let mut config = window_config(4);
    config.style.reasoning.display =
        ReasoningDisplayConfig::Truncate(TruncateChars { characters: 10 });
    let (mut renderer, out, err) = create_window_renderer(config, 24);

    renderer.render_response(&ChatResponse::reasoning(
        "This is a very long reasoning that should be truncated\n\n",
    ));
    renderer.printer.flush();

    let screen = chrome_screen(&err);
    assert_eq!(screen.row(0), "This is a ...", "{screen}");
    assert_eq!(*out.lock(), "");
}

/// The window is on screen while the assistant reasons and gone once the answer
/// starts, which renders where the window was.
#[test]
fn the_window_is_on_screen_while_reasoning_and_gone_once_the_answer_starts() {
    let (mut renderer, terminal) = create_screen_renderer(window_config(3), 12, 40);

    renderer.render_response(&ChatResponse::reasoning(
        "Checking the README.\n\nIts first line is the title.\n\n",
    ));
    renderer.printer.flush();

    let screen = wait(&terminal, "the window to show the reasoning", |screen| {
        screen.row(2) == "Its first line is the title."
            && screen.row(3).starts_with("⏱ Reasoning… ")
    });
    assert_eq!(
        screen.rows()[..3],
        ["Checking the README.", "", "Its first line is the title."],
        "{screen}"
    );

    renderer.render_response(&ChatResponse::message("The title is Jean-Pierre.\n\n"));
    renderer.flush();
    renderer.printer.flush();

    wait(&terminal, "the answer where the window was", |screen| {
        screen.used() == ["The title is Jean-Pierre."]
    });
}

/// The content after the window is spaced from the content before it as if the
/// window had never opened: the answer after a tool call's chrome gets the one
/// blank line it would get without a window between them.
#[test]
fn the_answer_after_a_window_keeps_its_gap_from_the_tool_call_before_it() {
    let (mut renderer, terminal) = create_screen_renderer(window_config(3), 12, 40);

    renderer.enter_tool_call();
    // Stands in for the tool renderer, which writes the call's chrome.
    renderer.printer.eprintln("Calling tool fs_read_file");
    renderer.render_response(&ChatResponse::reasoning("Checking the README.\n\n"));
    renderer.render_response(&ChatResponse::message("The title is Jean-Pierre.\n\n"));
    renderer.flush();
    renderer.printer.flush();

    wait(
        &terminal,
        "one blank line between the call and the answer",
        |screen| screen.used() == ["Calling tool fs_read_file", "", "The title is Jean-Pierre."],
    );
}

/// Between two tool calls the window leaves their chrome as it found it: the
/// chat renderer adds no gap for reasoning that is no longer on screen.
/// A gap a tool result owes is the tool renderer's to draw.
#[test]
fn the_window_between_two_tool_calls_adds_no_gap() {
    let (mut renderer, terminal) = create_screen_renderer(window_config(3), 12, 40);

    renderer.enter_tool_call();
    renderer.printer.eprintln("Calling tool fs_read_file");
    renderer.render_response(&ChatResponse::reasoning("Checking the README.\n\n"));
    renderer.enter_tool_call();
    renderer.printer.eprintln("Calling tool fs_grep_files");
    renderer.flush();
    renderer.printer.flush();

    wait(&terminal, "the two calls on consecutive rows", |screen| {
        screen.used() == ["Calling tool fs_read_file", "Calling tool fs_grep_files"]
    });
}
