//! Markdown formatting utilities.

use std::{fmt, sync::LazyLock};

use comrak::{
    Arena,
    nodes::{NodeList, NodeValue},
    options::{Extension, ListStyleType, Render},
};
use jp_term::{
    ansi::{self, AnsiState, FG_END, RESET, Segment},
    background::{BackgroundFill, DefaultBackground, line_fill},
    sanitize::{ContentClass, SanitizeMode},
};
use syntect::{
    highlighting::{Highlighter, Style as TokenStyle, Theme},
    parsing::SyntaxSet,
    util::{LinesWithEndings, as_24_bit_terminal_escaped},
};
use two_face::syntax;

use crate::{
    display::{DisplayMode, DisplayOverrides, Hyperlinks, Markup},
    preset, references,
    render::{self, HrOptions, RenderOptions},
    style::{Color, ElementColor, MarkdownStyleSheet},
    table::TableOptions,
    theme::{self, terminal_color},
};

/// Process-wide syntax set, deserialized once and shared across all code
/// highlighting.
///
/// `two_face::syntax::extra_newlines` rebuilds the whole `SyntaxSet` from its
/// embedded dump on each call and returns it with cold, lazily-compiled regex
/// caches.
/// Sharing a single instance keeps syntect's grammar regexes compiled once for
/// the life of the process instead of recompiling them for every code line.
pub(crate) static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(syntax::extra_newlines);

/// Default wrap width for terminal output.
const DEFAULT_WIDTH: usize = 80;

/// Default maximum column width for tables.
const DEFAULT_TABLE_MAX_COL_WIDTH: usize = 40;

/// Controls how horizontal rules (`---`) are rendered in terminal output.
#[derive(Debug, Clone, Copy, Default)]
pub enum HrStyle {
    /// Render the original markdown (`---`).
    Markdown,

    /// Render a continuous unicode horizontal line (`─`) spanning the full
    /// line width (based on `wrap_width`).
    #[default]
    Line,
}

/// Per-call options for [`Formatter::format_terminal_with`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TerminalOptions {
    /// Default background color applied to all content in this block.
    ///
    /// When set, the renderer applies this background and restores it after
    /// inline elements (like code spans) that set their own background.
    pub default_background: Option<DefaultBackground>,

    /// Visual indent (in spaces) applied to wrap-routed rendered content.
    ///
    /// The streaming buffer sets this when emitting events from inside a nested
    /// list item, so the renderer puts paragraphs, headers, list items,
    /// blockquotes, inline-code wrap continuations, and code-block bodies at
    /// the correct visual column.
    /// `0` (the default) means no indent — content renders at column 0.
    pub indent: usize,

    /// When `true`, omit the trailing inter-block separator that this call
    /// would otherwise append after the rendered content.
    ///
    /// The separator is the blank line that visually divides consecutive
    /// blocks.
    /// Suppressing it lets a streaming caller emit the separation itself once
    /// it knows what follows — for instance, to decide whether the gap between
    /// two blocks carries a background.
    pub suppress_trailing_separator: bool,

    /// When `true`, emit the trailing separator even after a tight list.
    ///
    /// The tight-list suppression keeps streamed mid-list items visually tight.
    /// A caller flushing the *final* block of a region — the list is over —
    /// sets this so the terminal item still gets its separator, instead of
    /// gluing the next content directly onto the last item.
    pub force_trailing_separator: bool,

    /// Where the markdown comes from, and the sanitizer mode it is shown under.
    ///
    /// The parser decodes character references after the caller filtered the
    /// source, so `&#27;` becomes a real `ESC` the source filter never saw.
    /// With a policy set, text nodes, link and image destinations and titles,
    /// and code block info strings are filtered again before they are written.
    /// `None` writes decoded text as it is, for markdown JP composes itself.
    pub content: Option<(ContentClass, SanitizeMode)>,
}

/// A formatter for markdown text.
pub struct Formatter {
    /// Target line width for wrapping.
    /// `0` disables wrapping.
    width: usize,

    /// Maximum visual width for a single table column.
    /// `0` = unlimited.
    table_max_column_width: usize,

    /// Resolved syntax highlighting theme.
    theme: Theme,

    /// How horizontal rules are rendered in terminal output.
    hr_style: HrStyle,

    /// Width of the output terminal in columns, if known.
    ///
    /// Bounds blocks that are laid out rather than wrapped, so they don't run
    /// into the terminal's own line wrapping.
    /// Tables are fitted to it; when `None` they keep their natural widths,
    /// which is what piped and redirected output wants.
    terminal_width: Option<usize>,

    /// The terminal's own background color, if known.
    terminal_background: Option<Color>,

    /// Display mode for terminal output.
    display_mode: DisplayMode,

    /// Per-element overrides on top of `display_mode`.
    display_overrides: DisplayOverrides,

    /// Whether link labels are written as hyperlinks.
    hyperlinks: Hyperlinks,

    /// How far the background of a rendered code block extends on each line.
    code_fill: BackgroundFill,

    /// Per-element style overrides.
    style_sheet: MarkdownStyleSheet,

    /// Resolved markup characters from `display_mode` and `display_overrides`.
    markup: Markup,

    /// Resolved stylesheet from `markup`, `theme`, and `style_sheet`.
    sheet: MarkdownStyleSheet,
}

impl fmt::Debug for Formatter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Formatter")
            .field("width", &self.width)
            .field("table_max_column_width", &self.table_max_column_width)
            .field("theme", &"<syntect::Theme>")
            .field("hr_style", &self.hr_style)
            .field("terminal_width", &self.terminal_width)
            .field("terminal_background", &self.terminal_background)
            .field("display_mode", &self.display_mode)
            .field("display_overrides", &self.display_overrides)
            .field("hyperlinks", &self.hyperlinks)
            .field("code_fill", &self.code_fill)
            .field("style_sheet", &self.style_sheet)
            .finish_non_exhaustive()
    }
}

impl Default for Formatter {
    fn default() -> Self {
        Self::new()
    }
}

impl Formatter {
    /// Create a new formatter with the default wrap width (80 columns).
    #[must_use]
    pub fn new() -> Self {
        Self::with_width(DEFAULT_WIDTH)
    }

    /// Create a new formatter with the given wrap width.
    ///
    /// A width of `0` disables wrapping entirely.
    #[must_use]
    pub fn with_width(width: usize) -> Self {
        let theme = theme::resolve(None);
        let display_mode = DisplayMode::default();
        let display_overrides = DisplayOverrides::default();
        let style_sheet = MarkdownStyleSheet::default();
        let markup = Markup::resolve(display_mode, &display_overrides);
        let sheet = preset::sheet(&markup, &theme, &style_sheet);

        Self {
            width,
            table_max_column_width: DEFAULT_TABLE_MAX_COL_WIDTH,
            theme,
            hr_style: HrStyle::default(),
            terminal_width: None,
            terminal_background: None,
            display_mode,
            display_overrides,
            hyperlinks: Hyperlinks::Off,
            code_fill: BackgroundFill::Content,
            style_sheet,
            markup,
            sheet,
        }
    }

    /// Recompute `markup` and `sheet` after changing display mode, theme, or
    /// overrides.
    fn resolved(mut self) -> Self {
        self.markup = Markup::resolve(self.display_mode, &self.display_overrides);
        self.sheet = preset::sheet(&self.markup, &self.theme, &self.style_sheet);
        self
    }

    /// Set the maximum table column width.
    #[must_use]
    pub const fn table_max_column_width(mut self, width: usize) -> Self {
        self.table_max_column_width = width;
        self
    }

    /// Set the terminal's own background color, when known.
    ///
    /// Every second body row of a striped table outside a shaded region is
    /// drawn on a shade of it.
    /// Without it, those rows are marked by their border color instead.
    #[must_use]
    pub const fn terminal_background(mut self, color: Option<Color>) -> Self {
        self.terminal_background = color;
        self
    }

    /// Set the theme.
    #[must_use]
    pub fn theme(mut self, theme: Option<&str>) -> Self {
        self.theme = theme::resolve(theme);
        self.resolved()
    }

    /// Set the HR style.
    #[must_use]
    pub const fn pretty_hr(mut self, pretty: bool) -> Self {
        self.hr_style = if pretty {
            HrStyle::Line
        } else {
            HrStyle::Markdown
        };
        self
    }

    /// Set the width of the output terminal in columns.
    ///
    /// Tables are laid out to fit this width, narrowing their widest columns
    /// when the natural layout would be wider.
    /// A width of `0` is treated as unknown, leaving tables unbounded.
    #[must_use]
    pub const fn terminal_width(mut self, width: usize) -> Self {
        self.terminal_width = if width > 0 { Some(width) } else { None };
        self
    }

    /// Set how markdown is shown.
    ///
    /// Applies to terminal output only: [`format`] always writes markdown
    /// source.
    ///
    /// [`format`]: Self::format
    #[must_use]
    pub fn display_mode(mut self, mode: DisplayMode) -> Self {
        self.display_mode = mode;
        self.resolved()
    }

    /// Set per-element overrides on top of the active display mode.
    ///
    /// Elements given an explicit display mode also adopt that mode's default
    /// styles.
    #[must_use]
    pub fn display_overrides(mut self, overrides: DisplayOverrides) -> Self {
        self.display_overrides = overrides;
        self.resolved()
    }

    /// Set whether link labels are written as OSC 8 hyperlinks.
    ///
    /// Defaults to [`Hyperlinks::Off`].
    #[must_use]
    pub const fn hyperlinks(mut self, hyperlinks: Hyperlinks) -> Self {
        self.hyperlinks = hyperlinks;
        self
    }

    /// Set how far the background of a code block extends on each line, for
    /// code blocks shown without their fences.
    ///
    /// Defaults to [`BackgroundFill::Content`], which shades the code itself
    /// and nothing past the end of each line.
    #[must_use]
    pub const fn code_fill(mut self, fill: BackgroundFill) -> Self {
        self.code_fill = fill;
        self
    }

    /// Set the markdown element override stylesheet.
    #[must_use]
    pub fn style_sheet(mut self, sheet: MarkdownStyleSheet) -> Self {
        self.style_sheet = sheet;
        self.resolved()
    }

    /// Format the markdown into a consistent style.
    ///
    /// # Errors
    ///
    /// Returns an error if `fmt::Error` is returned when formatting the
    /// markdown.
    pub fn format(&self, text: &str) -> Result<String, fmt::Error> {
        self.format_commonmark(text)
    }

    /// Similar to [`Self::format`], but for terminal output.
    ///
    /// This injects ANSI escape codes into the text, to make certain markdown
    /// elements reflect their style (strong, italics, code, color, etc.).
    ///
    /// Link reference definitions remain visible as literal Markdown, including
    /// unused definitions.
    /// Only references defined within `text` are resolved.
    ///
    /// # Errors
    ///
    /// Returns an error if `fmt::Error` is returned when formatting the
    /// markdown.
    pub fn format_terminal(&self, text: &str) -> Result<String, fmt::Error> {
        self.render_terminal(text, &TerminalOptions::default(), false)
    }

    /// Like [`format_terminal`], but with per-call options that control
    /// rendering behaviour for this specific block.
    ///
    /// # Errors
    ///
    /// Returns an error if `fmt::Error` is returned when formatting the
    /// markdown.
    ///
    /// [`format_terminal`]: Self::format_terminal
    pub fn format_terminal_with(
        &self,
        text: &str,
        options: &TerminalOptions,
    ) -> Result<String, fmt::Error> {
        self.render_terminal(text, options, true)
    }

    /// Core terminal rendering.
    /// When `auto_separator` is true, appends an inter-block blank line unless
    /// the AST ends with a tight list.
    fn render_terminal(
        &self,
        text: &str,
        options: &TerminalOptions,
        auto_separator: bool,
    ) -> Result<String, fmt::Error> {
        let comrak_options = self.parse_options();
        let arena = Arena::new();
        let ast = comrak::parse_document(&arena, text, &comrak_options);
        references::restore(&arena, ast, text, &comrak_options);
        let table_options = TableOptions::new(self.table_max_column_width);
        let hr_options = HrOptions {
            style: self.hr_style,
        };
        let code_background = self.code_background();
        let render_options = RenderOptions {
            width: self.width,
            terminal_width: self.terminal_width,
            table_options: &table_options,
            hr_options: &hr_options,
            theme: &self.theme,
            default_background: options.default_background.as_ref(),
            terminal_background: self.terminal_background,
            markup: &self.markup,
            hyperlinks: self.hyperlinks,
            code_background: code_background.as_ref(),
            style_sheet: &self.sheet,
            indent: options.indent,
            content: options.content,
        };

        let mut buf = String::new();
        render::format_terminal(ast, render_options, &mut buf)?;

        // In streaming mode, append inter-block separator. Suppress
        // only for mid-list items: tight list AND no trailing blank
        // line in the source (the buffer ends terminal items with
        // "\n\n" but mid-list items with just "\n").
        let is_mid_list = ends_with_tight_list(ast)
            && !text.ends_with("\n\n")
            && !options.force_trailing_separator;
        if auto_separator && !is_mid_list && !options.suppress_trailing_separator {
            buf.push_str(&render_separator(options.default_background.as_ref()));
        }

        Ok(buf)
    }

    /// Format the markdown into a consistent style (non-terminal).
    ///
    /// # Errors
    ///
    /// Returns an error if `fmt::Error` is returned when formatting the
    /// markdown.
    fn format_commonmark(&self, text: &str) -> Result<String, fmt::Error> {
        let options = self.parse_options();
        let arena = Arena::new();
        let ast = comrak::parse_document(&arena, text, &options);

        let mut buf = String::new();
        comrak::format_commonmark(ast, &options, &mut buf)?;

        Ok(buf)
    }

    /// Returns the comrak parse/render options used by the formatter.
    fn parse_options(&self) -> comrak::Options<'static> {
        comrak::Options {
            extension: Extension {
                strikethrough: true,
                table: true,
                tasklist: true,
                superscript: true,
                underline: true,
                subscript: true,
                math_dollars: true,
                greentext: false,
                ..Default::default()
            },
            render: Render {
                width: self.width,
                list_style: ListStyleType::Dash,
                prefer_fenced: true,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// Begin a streaming code block for the given language.
    ///
    /// Returns a [`CodeBlockState`] that tracks syntax highlighting across
    /// lines.
    /// Pass it to [`render_code_line`] for each line.
    ///
    /// [`render_code_line`]: Self::render_code_line
    #[must_use]
    pub fn begin_code_block(&self, language: &str) -> CodeBlockState {
        let highlight = self
            .new_code_highlighter(language)
            .map(CodeHighlighter::save);
        CodeBlockState { highlight }
    }

    /// Render a single code line with syntax highlighting and optional
    /// background.
    ///
    /// Where the code block is shown on a background of its own, a line without
    /// highlighting is written in the theme's plain foreground.
    ///
    /// `start_column` is the visual column the line's first character sits at.
    /// The line is indented to it with spaces on `background`, and a background
    /// that fills to a fixed column stops in the right place.
    /// Pass `0` for a line rendered at the left margin.
    pub fn render_code_line(
        &self,
        line: &str,
        state: &mut CodeBlockState,
        background: Option<&DefaultBackground>,
        start_column: usize,
    ) -> String {
        let code_background = self.code_background();
        let highlighted = match state.highlight.take() {
            Some(saved) => {
                let mut hl = self.resume_code_highlighter(saved);
                let result = hl.highlight(line).unwrap_or_else(|_| line.to_string());
                state.highlight = Some(hl.save());
                result
            }
            None if code_background.is_some() => plain_code(line, &self.theme),
            None => line.to_string(),
        };

        let (line, shaded) = code_background.map_or_else(
            || {
                let line = apply_line_background(&highlighted, background, start_column);
                (line, false)
            },
            |code_background| {
                let line = shade_code(&highlighted, &code_background, start_column);
                (line, true)
            },
        );

        indent_streamed(&line, start_column, background, shaded)
    }

    /// Render the opening line of a streamed code block.
    ///
    /// `opening` is the raw opening fence line (fence plus info string), and
    /// `language` is the info string alone.
    /// When rendered on a shaded background, the line displays `language` in
    /// place of the fence (or is blank when `language` is empty).
    /// `start_column` is the visual column the line starts at; see
    /// [`render_code_line`].
    ///
    /// [`render_code_line`]: Self::render_code_line
    #[must_use]
    pub fn render_code_block_start(
        &self,
        opening: &str,
        language: &str,
        background: Option<&DefaultBackground>,
        start_column: usize,
    ) -> String {
        let Some(code_background) = self.code_background() else {
            return indent_streamed(
                &self.render_code_fence(
                    &self.styled_fence(opening, background),
                    background,
                    start_column,
                ),
                start_column,
                background,
                false,
            );
        };

        let label = if language.is_empty() {
            String::new()
        } else {
            self.sheet
                .code_block
                .label
                .wrap(language, &state_with_background(Some(&code_background)))
        };
        indent_streamed(
            &shade_code(&format!("{label}\n"), &code_background, start_column),
            start_column,
            background,
            true,
        )
    }

    /// Render the line that closes a streamed code block.
    ///
    /// Where the code block is shown on a background of its own, the line is on
    /// that background too, and empty in place of the fence.
    /// `start_column` is the visual column the line sits at; see
    /// [`render_code_line`].
    ///
    /// [`render_code_line`]: Self::render_code_line
    #[must_use]
    pub fn render_code_block_end(
        &self,
        fence: &str,
        background: Option<&DefaultBackground>,
        start_column: usize,
    ) -> String {
        let (line, shaded) = self.code_background().map_or_else(
            || {
                let fence = self.styled_fence(fence, background);
                (
                    self.render_code_fence(&fence, background, start_column),
                    false,
                )
            },
            |code_background| (shade_code("\n", &code_background, start_column), true),
        );

        indent_streamed(&line, start_column, background, shaded)
    }

    /// Format a `source`-mode code fence line (with trailing newline), styling
    /// the fence with `delimiter` and any info string with `code_block.label`.
    fn styled_fence(&self, line: &str, background: Option<&DefaultBackground>) -> String {
        let info = line.trim_start_matches(['`', '~']);
        let fence = &line[..line.len() - info.len()];
        let base = state_with_background(background);

        let mut out = self.sheet.delimiter.wrap(fence, &base);
        if !info.is_empty() {
            out.push_str(&self.sheet.code_block.label.wrap(info, &base));
        }
        out.push('\n');
        out
    }

    /// Return the code block background when blocks are rendered without
    /// fences, or `None` when fences are kept (in `source` mode or when no
    /// background color is configured).
    fn code_background(&self) -> Option<DefaultBackground> {
        if self.markup.code_block.is_source() {
            return None;
        }

        let color = self
            .sheet
            .code_block
            .background
            .and_then(ElementColor::color)?;
        Some(DefaultBackground {
            color,
            fill: self.code_fill,
        })
    }

    /// Apply optional background to a code fence line.
    ///
    /// `start_column` is the visual column the fence sits at; see
    /// [`render_code_line`].
    ///
    /// [`render_code_line`]: Self::render_code_line
    #[must_use]
    pub fn render_code_fence(
        &self,
        fence: &str,
        background: Option<&DefaultBackground>,
        start_column: usize,
    ) -> String {
        apply_line_background(fence, background, start_column)
    }

    /// Render a closing code fence with a trailing blank separator line.
    ///
    /// `start_column` is the visual column the fence sits at; see
    /// [`render_code_line`].
    /// The separator line that follows always starts at column 0.
    ///
    /// [`render_code_line`]: Self::render_code_line
    #[must_use]
    pub fn render_closing_fence(
        &self,
        fence: &str,
        background: Option<&DefaultBackground>,
        start_column: usize,
    ) -> String {
        let mut out = apply_line_background(fence, background, start_column);
        out.push_str(&render_separator(background));
        out
    }

    /// Creates a new code highlighter for the given language.
    fn new_code_highlighter(&self, language: &str) -> Option<CodeHighlighter<'_>> {
        let syntax = SYNTAXES.find_syntax_by_token(language)?;
        Some(CodeHighlighter {
            hl: syntect::easy::HighlightLines::new(syntax, &self.theme),
        })
    }

    /// Reconstruct a [`CodeHighlighter`] from previously saved state.
    fn resume_code_highlighter(&self, saved: SavedHighlightState) -> CodeHighlighter<'_> {
        CodeHighlighter::from_saved(&self.theme, saved)
    }
}

/// Opaque state for a streaming code block.
///
/// Created by [`Formatter::begin_code_block`], passed to
/// [`Formatter::render_code_line`] for each line.
/// Tracks syntax highlighting across lines without exposing internal types.
pub struct CodeBlockState {
    /// Saved highlighting state, if the language was recognized.
    highlight: Option<SavedHighlightState>,
}

/// Check if the last top-level node in a comrak AST is a tight list.
///
/// Used to suppress the inter-block separator for streaming mid-list items,
/// which are each rendered as standalone single-item lists.
fn ends_with_tight_list<'a>(root: &'a comrak::nodes::AstNode<'a>) -> bool {
    let Some(last) = root.last_child() else {
        return false;
    };
    matches!(
        last.data().value,
        NodeValue::List(NodeList { tight: true, .. })
    )
}

/// Prepend `indent` spaces (shaded with `background` if set) to each line of
/// `content`.
///
/// Spaces are inserted before all line content so a shaded code block begins
/// after the indent.
/// Blank lines are left unindented unless `shaded` or `background` is set,
/// avoiding trailing whitespace.
/// Any trailing escape sequences after the final newline are left unindented.
fn indent_streamed(
    content: &str,
    indent: usize,
    background: Option<&DefaultBackground>,
    shaded: bool,
) -> String {
    if indent == 0 {
        return content.to_owned();
    }

    let prefix = background.map_or_else(
        || " ".repeat(indent),
        |background| format!("\x1b[{}m{}", background.param(), " ".repeat(indent)),
    );

    let mut out = String::with_capacity(content.len() + indent);
    for line in content.split_inclusive('\n') {
        let blank = ansi::visible_text(line).trim_end_matches('\n').is_empty();
        let is_line = line.ends_with('\n') || !blank;
        if is_line && (!blank || shaded || background.is_some()) {
            out.push_str(&prefix);
        }
        out.push_str(line);
    }
    out
}

/// Build an [`AnsiState`] with only `background` active.
fn state_with_background(background: Option<&DefaultBackground>) -> AnsiState {
    AnsiState {
        background: background.map(DefaultBackground::param),
        ..AnsiState::default()
    }
}

/// Render an inter-block separator (blank line) with optional background fill.
/// Used between blocks and after closing code fences.
///
/// The separator carries no content and is emitted at the left margin, so a
/// background that fills to a fixed column fills the whole line.
#[must_use]
pub fn render_separator(background: Option<&DefaultBackground>) -> String {
    let Some(bg) = background else {
        return "\n".to_string();
    };

    // The separator line holds no content, so the fill starts at column 0.
    let fill = line_fill(bg.fill, 0);
    if fill.is_empty() {
        return "\n".to_string();
    }

    format!("\x1b[{}m{fill}\x1b[49m\n", bg.param())
}

/// Apply an optional default background to content, injecting the background
/// escape at the start of each line and line-fill before each newline.
///
/// `start_column` is the visual column each line's first character sits at.
/// A caller that indents the result afterwards passes the indent here, so the
/// fill accounts for columns it does not itself emit.
#[must_use]
pub fn apply_line_background(
    content: &str,
    background: Option<&DefaultBackground>,
    start_column: usize,
) -> String {
    let Some(bg) = background else {
        return content.to_string();
    };
    let param = bg.param();
    let bg_esc = format!("\x1b[{param}m");

    let lines: Vec<&str> = content.split('\n').collect();
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push_str("\x1b[0m\n");
        }

        // Only a line that a newline completes gets a fill; the trailing
        // segment after the final newline isn't a line.
        let completes_line = i + 1 < lines.len();

        // A CRLF line's `\r` puts the cursor back at column 0, so a fill written
        // after it overwrites the content instead of extending it. The newline
        // below terminates the line on its own.
        let line = if completes_line {
            line.strip_suffix('\r').unwrap_or(line)
        } else {
            line
        };

        out.push_str(&bg_esc);
        out.push_str(line);

        if !completes_line {
            continue;
        }

        // The column is measured per line rather than tracked across the whole
        // content, because the content arrives already syntax-highlighted and
        // its escapes must not count toward the column the fill starts from.
        let fill = line_fill(bg.fill, ansi::advance_column(start_column, line));
        if fill.is_empty() {
            continue;
        }

        // A line that dropped the background leaves the fill running under
        // whatever the line left active, so re-assert it first.
        if !background_survives(line, &param) {
            out.push_str(&bg_esc);
        }
        out.push_str(&fill);
    }
    out
}

/// Shade whole lines of code with `background`, leaving it closed after the
/// last of them.
///
/// `start_column` is the visual column each line's first character sits at.
pub(crate) fn shade_code(
    content: &str,
    background: &DefaultBackground,
    start_column: usize,
) -> String {
    if content.is_empty() {
        return String::new();
    }

    let mut out = apply_line_background(content, Some(background), start_column);

    // Content that ends on a line break is followed by escapes alone: the
    // background, opened for a line the content does not have, and whatever
    // closes the content's own colors. Every attribute is closed ahead of the
    // line break already, so they go: left in, the background would shade
    // whatever is written next.
    if let Some(end) = out.rfind('\n')
        && ansi::visible_text(&out[end + 1..]).is_empty()
    {
        out.truncate(end + 1);
        return out;
    }

    if !out.ends_with(RESET) {
        out.push_str(RESET);
    }

    out
}

/// Whether `line`'s own escapes leave `param` the active background.
///
/// The background is asserted before the line, but the line can take it away
/// again: syntect ends every highlighted line with `\x1b[0m`, and tool output
/// carries whatever escapes it likes.
fn background_survives(line: &str, param: &str) -> bool {
    let mut state = AnsiState {
        background: Some(param.to_owned()),
        ..AnsiState::default()
    };

    for segment in ansi::segments(line) {
        if let Segment::Escape(esc) = segment {
            state.update(esc);
        }
    }

    state.background.as_deref() == Some(param)
}

/// Wrap unhighlighted code lines in the theme's default foreground color.
///
/// Rendered code blocks sit on the theme's background, so unhighlighted code
/// uses the theme's foreground to preserve contrast.
/// Each line opens the foreground without closing it because [`shade_code`]
/// resets attributes at the end of every line.
/// Returns `code` unchanged when the theme uses the terminal's default
/// foreground.
pub(crate) fn plain_code(code: &str, theme: &Theme) -> String {
    let style = Highlighter::new(theme).get_default();
    if terminal_color(style.foreground).is_none() {
        return code.to_owned();
    }

    LinesWithEndings::from(code)
        .map(|line| escape_tokens(&[(style, line)]))
        .collect()
}

/// Format highlighted syntect tokens with ANSI foreground escape sequences.
///
/// Tokens using the terminal's default foreground emit [`FG_END`] to close any
/// preceding token's color.
pub(crate) fn escape_tokens(tokens: &[(TokenStyle, &str)]) -> String {
    let mut out = String::new();
    for &(style, text) in tokens {
        match terminal_color(style.foreground) {
            // An RGB color goes through syntect, which blends a translucent
            // foreground with the token's background.
            Some(Color::Rgb { .. }) => {
                out.push_str(&as_24_bit_terminal_escaped(&[(style, text)], false));
            }
            Some(color) => {
                out.push_str("\x1b[");
                out.push_str(&color.fg_param());
                out.push('m');
                out.push_str(text);
            }
            None => {
                out.push_str(FG_END);
                out.push_str(text);
            }
        }
    }
    out
}

/// Saved state from a [`CodeHighlighter`], allowing it to be suspended and
/// resumed across borrow boundaries.
struct SavedHighlightState {
    /// The syntect highlight state (styling context).
    highlight_state: syntect::highlighting::HighlightState,
    /// The syntect parse state (grammar context).
    parse_state: syntect::parsing::ParseState,
}

/// A stateful syntax highlighter for code blocks.
struct CodeHighlighter<'a> {
    /// The syntect highlighter.
    hl: syntect::easy::HighlightLines<'a>,
}

impl<'a> CodeHighlighter<'a> {
    /// Highlight a single line of code.
    fn highlight(&mut self, line: &str) -> Result<String, syntect::Error> {
        let ranges = self.hl.highlight_line(line, &SYNTAXES)?;
        let mut escaped = escape_tokens(&ranges);
        escaped.push_str("\x1b[0m");
        Ok(escaped)
    }

    /// Decompose into owned state that can be stored without borrowing.
    fn save(self) -> SavedHighlightState {
        let (highlight_state, parse_state) = self.hl.state();
        SavedHighlightState {
            highlight_state,
            parse_state,
        }
    }

    /// Reconstruct from previously saved state.
    fn from_saved(theme: &'a Theme, saved: SavedHighlightState) -> Self {
        Self {
            hl: syntect::easy::HighlightLines::from_state(
                theme,
                saved.highlight_state,
                saved.parse_state,
            ),
        }
    }
}

#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;
