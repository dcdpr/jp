//! Chat rendering for both the live-stream query pipeline and conversation
//! replay.
//!
//! The [`ChatRenderer`] handles rendering of both `ChatRequest` (user messages)
//! and `ChatResponse` events (reasoning and message content) to the terminal.
//!
//! # Rendering Pipeline
//!
//! ```text
//! ChatResponse          Valid markdown blocks        Formatted output
//!     │                         │                          │
//!     ▼                         ▼                          ▼
//! ┌────────┐               ┌───────────┐            ┌──────────┐
//! │ Buffer │ ────────────▶ │ Formatter │ ─────────▶ │ Printer  │
//! └────────┘               └───────────┘            └──────────┘
//! ```
//!
//! Model output is filtered as `style.sanitize` asks before it reaches the
//! buffer, and a user message before it is formatted.
//! The formatter filters text it decodes from character references (`&#27;`)
//! again.
//! A user message keeps its styling and ends with a reset, so that styling
//! stops where the message does.
//!
//! # Display Modes
//!
//! Reasoning content can be displayed in different modes:
//!
//! | Mode          | Behavior                                 |
//! | ------------- | ---------------------------------------- |
//! | `Hidden`      | Don't render reasoning (still persisted) |
//! | `Full`        | Render all reasoning tokens              |
//! | `Truncate(N)` | Render first N characters, then "..."    |
//! | `Progress`    | Show "reasoning..." then dots            |
//! | `Static`      | Show "reasoning..." once                 |
//! | `Timer`       | Show a running timer, erase when done    |
//!
//! With `style.reasoning.window` set, `Full` and `Truncate(N)` render into a
//! status-region window at the bottom of the terminal instead, erased when the
//! reasoning block ends.
//! Where no window fits, they render as the table says.

use std::{
    fmt::Write as _,
    mem,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use crossterm::style::Stylize as _;
use jp_config::style::{
    StyleConfig,
    reasoning::{ReasoningBackground, ReasoningDisplayConfig, TruncateChars},
};
use jp_conversation::event::ChatResponse;
use jp_md::{
    buffer::{Buffer, Event, Fixups},
    display::{DisplayMode, DisplayOverrides, Hyperlinks},
    format::{CodeBlockState, Formatter, TerminalOptions, render_separator},
};
use jp_printer::{
    LineSink, OutputLines, OutputWidth, PacingLimits, PrintableExt as _, Printer, RegionStyle,
    StatusRegion,
};
use jp_term::{
    ansi::RESET,
    background::{BackgroundFill, DefaultBackground},
    color::Color,
    sanitize::{ContentClass, ContentWriter, SanitizeMode, sanitize_str},
};

use super::{formatting::FormattingIndicator, tool::output_lines};
use crate::format::{markdown, sanitize_mode};

/// The kind of content last pushed into the renderer.
///
/// Used to detect content-type transitions so that the markdown buffer can be
/// force-flushed before a different kind of content is rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContentKind {
    Reasoning,
    Message,
    ToolCall,

    /// A provider notice: a line of chrome that is not part of the response.
    Notice,
}

/// What raised the blank-line separator owed before the next rendered content.
///
/// The debt itself is the same either way; the origin decides how a following
/// tool call resolves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeparatorOrigin {
    /// A rendered reasoning block, which defers its trailing separator.
    Content,

    /// A tool-call boundary the reasoning region continues across.
    ///
    /// Dropped when the next thing rendered is more tool chrome: the reasoning
    /// that raised it put nothing on screen, so the two tool headers sit
    /// adjacent with no gap between them.
    ToolCall,
}

/// Which of the two rendering flows a renderer belongs to.
///
/// The flows disagree about where a turn's framing belongs: the role header
/// naming who speaks next, and the echo of the user's own request.
/// A live run narrates itself, so its framing is chrome and stdout carries the
/// assistant's answer alone.
/// A replay builds a document out of stored events, where the same header
/// delimits one turn from the next and belongs with the content it introduces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenderFlow {
    /// A turn as it happens, from the streaming-query pipeline.
    Live,

    /// A stored turn, replayed by `jp conversation print`.
    Replay,
}

/// How long reasoning chrome stays off screen after it is claimed.
///
/// Reasoning shorter than this never flashes a status row or a window, and
/// longer reasoning appears with its window rows already buffered.
const REASONING_REGION_DELAY: Duration = Duration::from_millis(300);

/// Percentage to blend the terminal's background toward its foreground for an
/// `auto` reasoning background.
///
/// For example, `#282828` with `#ebdbb2` text becomes `#32312f`, and white with
/// black text becomes `#f2f2f2`.
/// This is half the 10% shift `jp_md` uses for code backgrounds, so inline code
/// remains distinct inside reasoning blocks.
const AUTO_REASONING_TINT_PERCENT: u8 = 5;

/// Where the reasoning block being rendered goes.
///
/// Decided on the block's first chunk and held until the block ends, so a
/// terminal resized part-way through cannot move the rest of the block
/// somewhere else.
enum ReasoningBlock {
    /// Into the transcript, as `style.reasoning.display` says.
    Inline,

    /// Into the reasoning window, which is erased when the block ends.
    Window(WindowBlock),
}

/// A reasoning block rendering into the status-region window.
struct WindowBlock {
    /// Pushes the block's rows into the window.
    ///
    /// `None` once the window is released, after which whatever the block still
    /// renders is discarded.
    sink: Option<LineSink>,

    /// Output after the last newline, held until a later emission completes its
    /// row.
    held: String,

    /// The content kind before the block opened, restored when it ends.
    ///
    /// The window leaves nothing in the transcript, so the content after it is
    /// spaced from the content before it.
    prior_kind: Option<ContentKind>,
}

impl WindowBlock {
    /// Push each completed row in `output` with a per-column reveal `delay`,
    /// buffering any trailing partial line.
    fn push(&mut self, output: &str, delay: Duration) {
        let Some(sink) = &self.sink else {
            return;
        };

        self.held.push_str(output);
        let Some(end) = self.held.rfind('\n') else {
            return;
        };

        let rest = self.held.split_off(end + 1);
        let rows = mem::replace(&mut self.held, rest);
        for row in rows[..end].split('\n') {
            sink.push_typed(row, delay);
        }
    }
}

/// Renders chat events to the terminal.
///
/// Handles user messages, assistant reasoning, and assistant message content,
/// applying the configured display mode for reasoning.
/// Reasoning goes into a status-region window instead when
/// `style.reasoning.window` asks for one and the terminal has room for it.
/// Tracks content-kind transitions to insert appropriate spacing between
/// different content types (e.g. blank lines between tool calls and message
/// text).
pub struct ChatRenderer {
    buffer: Buffer,
    /// Formatter for transcript output.
    ///
    /// Boxed because `Formatter` owns a syntax theme and full element
    /// stylesheet, keeping `ChatRenderer` small on the stack.
    formatter: Box<Formatter>,
    printer: Arc<Printer>,
    /// Which flow this renderer belongs to, deciding the channel its turn
    /// framing goes out on.
    flow: RenderFlow,
    config: StyleConfig,
    last_content_kind: Option<ContentKind>,
    /// The kind of the last *chat response* (reasoning or message), preserved
    /// across tool-call interludes.
    ///
    /// [`Self::last_content_kind`] is overwritten with
    /// [`ContentKind::ToolCall`] when a tool call is entered, losing the memory
    /// of whether the surrounding region is reasoning.
    /// This field keeps that memory so the tool-call boundary can decide
    /// whether a tool call continues a reasoning region (and shade its chrome
    /// to match).
    /// Cleared at role headers and user requests, since a reasoning region
    /// never crosses a turn boundary or survives a user message.
    /// Only reasoning that stays in the transcript sets it; ephemeral reasoning
    /// chrome (`progress`/`static`/`timer`, and reasoning in the window) never
    /// does, so it never marks a non-shaded region as continuable.
    last_response_kind: Option<ContentKind>,
    reasoning_chars_count: usize,
    /// State for the current streaming fenced code block, if any.
    code_block: Option<CodeBlockState>,
    /// Status region claimed for reasoning: the `timer` display's row, or the
    /// reasoning window.
    reasoning_region: StatusRegion,
    /// The reasoning block being rendered and where it goes; `None` between
    /// blocks.
    reasoning_block: Option<ReasoningBlock>,
    /// Lays out reasoning placed in the window, which wraps to the chrome
    /// channel's width rather than stdout's.
    ///
    /// `None` when this renderer never opens a window: in a replay, or with
    /// `style.reasoning.window.rows` off.
    window_formatter: Option<Box<Formatter>>,
    /// How long reasoning chrome stays off screen after it is claimed.
    region_delay: Duration,
    /// The blank-line separator owed before the next rendered content, if any.
    ///
    /// Raised by a rendered reasoning block and by the tool-call boundary a
    /// reasoning region continues across, both of which defer the separator so
    /// its fate can be settled once the following content is known: shaded when
    /// more reasoning follows (the gap stays inside the reasoning region),
    /// unstyled when reasoning gives way to a message or end of stream, and
    /// dropped when nothing rendered between two tool calls.
    pending_separator: Option<SeparatorOrigin>,
    /// Post-processing fixups for LLM quirks in the event stream.
    fixups: Fixups,
    /// Accumulated source of the top-level paragraph currently streaming.
    ///
    /// Empty when no paragraph is mid-stream.
    /// The renderer re-renders this whole buffer on each
    /// [`Event::ParagraphChunk`] and prints only the newly committed delta, so
    /// streamed output is byte-identical to rendering the finished paragraph in
    /// one shot.
    para_source: String,
    /// Bytes of `para_source`'s render already printed (the stable prefix).
    para_emitted: usize,
    /// Whether tool chrome reached the screen since the last tool-call region
    /// was entered from other content, shared with the tool renderer.
    ///
    /// Content after a tool-call region is spaced from it only when the region
    /// drew something: a call settled before it drew, such as one whose
    /// formatter failed, leaves nothing to be spaced from.
    /// `None` until wired, in which case every region counts as drawn.
    tool_drawn: Option<Arc<AtomicBool>>,
    /// How `style.sanitize` has untrusted content shown.
    sanitize: SanitizeMode,
    /// Filters reasoning text before it reaches the markdown buffer.
    ///
    /// Reasoning and message text interleave within a turn, so each has a
    /// filter of its own: a sequence one of them leaves unfinished never joins
    /// the other's text.
    reasoning_filter: ContentWriter<String>,
    /// Filters message text before it reaches the markdown buffer.
    message_filter: ContentWriter<String>,
    /// The status row shown while the markdown buffer holds a block back for
    /// formatting.
    formatting: FormattingIndicator,
}

impl ChatRenderer {
    pub fn new(printer: Arc<Printer>, config: StyleConfig, flow: RenderFlow) -> Self {
        let formatter = transcript_formatter(&config, &printer);
        // The window shades each of its rows to the edge itself, so the
        // formatter colors only the text. Its rows are erased when the block
        // ends, before a link in them could be followed.
        let window_formatter =
            (flow == RenderFlow::Live && config.reasoning.window.rows.is_enabled()).then(|| {
                formatter_from_config(
                    &config,
                    &printer,
                    printer.chrome_columns(),
                    BackgroundFill::Content,
                    Hyperlinks::Off,
                )
            });
        printer.set_pacing(PacingLimits {
            max_latency: config.typewriter.max_latency.into(),
            max_block_duration: config.typewriter.max_block_duration(),
        });
        // A turn renders under its own config, which can ask for a different
        // `style.sanitize` than the one the run started with; the printer's
        // floor follows it, or `off` could not show content as written.
        let sanitize = sanitize_mode(config.sanitize);
        printer.set_sanitize_mode(sanitize);
        let formatting =
            FormattingIndicator::new(printer.clone(), config.streaming.formatting.clone());
        Self {
            buffer: Buffer::new(),
            formatter,
            printer,
            flow,
            config,
            last_content_kind: None,
            last_response_kind: None,
            reasoning_chars_count: 0,
            code_block: None,
            reasoning_region: StatusRegion::inert(),
            reasoning_block: None,
            window_formatter,
            region_delay: REASONING_REGION_DELAY,
            pending_separator: None,
            fixups: Fixups::llm_quirks(),
            para_source: String::new(),
            para_emitted: 0,
            tool_drawn: None,
            sanitize,
            reasoning_filter: model_output_filter(sanitize),
            message_filter: model_output_filter(sanitize),
            formatting,
        }
    }

    /// Wire the flag the tool renderer raises when it draws.
    pub(crate) fn set_tool_drawn(&mut self, flag: Arc<AtomicBool>) {
        self.tool_drawn = Some(flag);
    }

    /// Render a `ChatResponse` (assistant output).
    ///
    /// Structured responses are ignored, being handled by the
    /// `StructuredRenderer` in the live-stream path and inline in print.
    pub fn render_response(&mut self, response: &ChatResponse) {
        match response {
            ChatResponse::Reasoning { reasoning } => self.render_reasoning(reasoning),
            ChatResponse::Message { message } => self.render_message(message),
            ChatResponse::Structured { .. } => {}
        }
        self.update_formatting();
    }

    /// Whether the renderer has a status row claimed that tells the user the
    /// response is still coming, shown within `within` of its claim: the
    /// reasoning timer or window, or a formatting row with no longer a delay.
    pub fn shows_status(&self, within: Duration) -> bool {
        self.reasoning_region.is_active() || self.formatting.covers(within)
    }

    /// Show or release the formatting indicator for what the markdown buffer
    /// holds now.
    ///
    /// Reasoning chrome takes precedence: the indicator stays off while the
    /// reasoning timer or window is up.
    /// A replay renders everything at once and never shows it.
    fn update_formatting(&mut self) {
        let shown = self.flow == RenderFlow::Live && !self.reasoning_region.is_active();
        let held = shown.then(|| self.buffer.held()).flatten();
        self.formatting.update(held);
    }

    /// Render a user message (`ChatRequest` content).
    ///
    /// Formats the content as a complete markdown block.
    /// Callers are responsible for emitting any preceding role header via
    /// [`Self::render_role_header`]; the renderer emits no trailing separator
    /// on its own.
    pub fn render_request(&mut self, content: &str) {
        self.flush_on_transition(ContentKind::Message);
        self.flush();

        let source = sanitize_str(content, ContentClass::UserMessage, self.sanitize);
        let source = source.trim_end();
        let options = TerminalOptions {
            // The message is one block, with no separator after it.
            suppress_trailing_separator: true,
            content: Some((ContentClass::UserMessage, self.sanitize)),
            ..TerminalOptions::default()
        };
        let mut formatted = self
            .formatter
            .format_terminal_with(source, &options)
            .unwrap_or_else(|_| source.to_owned());
        close_span(&mut formatted);
        self.print_framing(&formatted);

        self.last_content_kind = Some(ContentKind::Message);
        // A user message ends any reasoning region; a tool call that follows
        // must not continue the previous response's reasoning.
        self.set_response_kind(None);
    }

    /// Render a labeled role-boundary header.
    ///
    /// Draws a single line with the label embedded near the left and an
    /// optional dimmed suffix appended after it, with `─` characters filling
    /// the remaining width.
    /// An optional `detail` is appended dimmed at the right edge, after the
    /// fill, e.g. `── alice ──…── turn 2, 12 minutes ago ──`.
    /// Used by [`TurnRenderer`] to mark which participant is speaking next:
    /// e.g. `── alice ──…` before a user turn, `── jp
    /// (anthropic/claude-opus-4-8) ──…` before an assistant turn.
    ///
    /// Replaces the old plain `---` HR separator and disambiguates JP's turn
    /// boundaries from any HR markdown the assistant itself emits.
    ///
    /// [`TurnRenderer`]: super::TurnRenderer
    pub fn render_role_header(&mut self, label: &str, suffix: Option<&str>, detail: Option<&str>) {
        self.flush();

        let pretty = self.printer.pretty_printing_enabled();
        let line = build_role_header_line(
            label,
            suffix,
            detail,
            wrap_width(&self.config, self.printer.output_width().columns()),
            pretty,
        );

        self.print_framing("");
        self.print_framing(&line);
        self.print_framing("");

        self.last_content_kind = None;
        // A role boundary ends any reasoning region: a region never spans a
        // turn boundary or survives a user message.
        self.set_response_kind(None);
    }

    /// Print a line of turn framing on the channel this flow puts it on.
    ///
    /// Both streams are serialized through the same printer worker, so framing
    /// on the chrome channel still lands in order with the content it
    /// introduces.
    fn print_framing(&self, content: &str) {
        match self.flow {
            RenderFlow::Live => self.printer.eprintln(content),
            RenderFlow::Replay => self.printer.println(content),
        }
    }

    /// Flush the markdown buffer if the content kind is changing.
    ///
    /// When the LLM switches from one content type to another (e.g. reasoning
    /// → message, or message → tool call), any partial markdown sitting in
    /// the buffer must be emitted immediately.
    /// Without this, content before the transition would only appear after the
    /// next block boundary, which may not arrive until much later (or never, if
    /// a tool call follows).
    ///
    /// Always cancels any active ephemeral reasoning chrome (e.g. the `Timer`
    /// display): persistent content arriving, even of the same `ContentKind` as
    /// before, must stop the running timer, since the timer line and the
    /// upcoming content share the terminal row.
    /// A reasoning window is the exception: it stays claimed while reasoning
    /// continues, and ends with its block once other content arrives.
    fn flush_on_transition(&mut self, next: ContentKind) {
        // Ending a window puts back the kind it opened over, which is the kind
        // this transition is from.
        if next != ContentKind::Reasoning {
            self.end_reasoning_block();
        }
        self.cancel_reasoning_timer();
        if let Some(prev) = self.last_content_kind
            && prev != next
        {
            self.flush();
            if prev == ContentKind::ToolCall {
                self.blank_line_after_tool_call(next);
            } else if prev == ContentKind::Notice {
                // A notice ends the reasoning region, so the gap below it is
                // never shaded.
                self.printer.eprintln("");
            }
        }

        self.last_content_kind = Some(next);
    }

    /// Emit the blank line separating tool chrome from the content that follows
    /// it.
    ///
    /// When the next content is reasoning that continues a shaded reasoning
    /// region across the tool call, the gap is deferred like a reasoning
    /// block's own trailing separator: the reasoning chunk that triggered the
    /// transition may render nothing at all (it is whitespace-only, or
    /// truncation has already consumed its budget), in which case the gap ends
    /// up before whatever renders next and its shading has to follow that
    /// content.
    /// Otherwise the region ends at the tool call and the gap is a plain blank
    /// line on the chrome channel, where the chrome it spaces from lives.
    /// The content above the tool call has already ended with a blank line of
    /// its own, so a reader taking stdout alone gets one blank line between the
    /// two blocks rather than two with nothing between them.
    /// A deferred gap goes out with the content instead: the reasoning it ends
    /// up in front of is on stdout, and so is the reasoning above it.
    /// No gap at all when the region drew nothing.
    fn blank_line_after_tool_call(&mut self, next: ContentKind) {
        if let Some(drawn) = &self.tool_drawn
            && !drawn.swap(false, Ordering::Relaxed)
        {
            return;
        }
        if next == ContentKind::Reasoning && self.reasoning_region_continues() {
            self.pending_separator = Some(SeparatorOrigin::ToolCall);
        } else {
            self.printer.eprintln("");
        }
    }

    fn render_reasoning(&mut self, content: &str) {
        // A thinking block can carry no text at all: a redacted one, or one whose
        // text the provider withheld and streamed only a signature for. There is
        // nothing to show and nothing to time, and opening a reasoning region on
        // it would shade every tool call that followed without a word of
        // reasoning on screen to account for the shading.
        //
        // Doing nothing also leaves an already-open region open, so a redacted
        // block between two thinking blocks splits the text without splitting
        // the region.
        //
        // Only the display is skipped. The event still reaches the event
        // builder, so the signature it carries is recorded and replayed to the
        // provider on the next request.
        if content.is_empty() {
            return;
        }

        match self.config.reasoning.display {
            // Even though reasoning is hidden, a reasoning block is a
            // semantic boundary: flush any buffered message content so that
            // surrounding message chunks render as distinct paragraphs
            // rather than being glued together by the markdown buffer.
            ReasoningDisplayConfig::Hidden => self.flush(),

            ReasoningDisplayConfig::Full => {
                self.enter_reasoning();
                let text = self.filter(ContentKind::Reasoning, content);
                self.render_content(&text);
            }

            ReasoningDisplayConfig::Truncate(TruncateChars { characters }) => {
                self.enter_reasoning();

                // Filtered first, so an escape sequence neither spends the
                // budget nor gets cut in half by it.
                let text = self.filter(ContentKind::Reasoning, content);
                if let Some(data) = self.truncated_reasoning(&text, characters) {
                    self.render_content(&data);
                }

                self.reasoning_chars_count += text.chars().count();
            }

            ReasoningDisplayConfig::Progress => {
                if self.last_content_kind == Some(ContentKind::Reasoning) {
                    self.printer.eprint(".");
                } else {
                    self.flush_on_transition(ContentKind::Reasoning);
                    self.printer.eprint("reasoning...");
                }
            }

            ReasoningDisplayConfig::Static => {
                if self.last_content_kind != Some(ContentKind::Reasoning) {
                    self.flush_on_transition(ContentKind::Reasoning);
                    self.printer.eprintln("reasoning...\n");
                }
            }

            ReasoningDisplayConfig::Timer => {
                // Timer is ephemeral chrome on stderr: it writes a line
                // that's erased again on cancel, leaving no persistent
                // stdout output. Like `Hidden`, it must not go through
                // `flush_on_transition`, which would commit a blank-line
                // separator on stdout (when leaving a `ToolCall` block)
                // that no later content ever "earns" back. Use the timer
                // token itself for re-entry detection instead of
                // `last_content_kind`.
                if !self.reasoning_region.is_active() {
                    self.flush();
                    self.reasoning_region = self.claim_reasoning_region(true, OutputLines::Off);
                }
            }

            ReasoningDisplayConfig::Summary => {
                // Summary mode requires an async LLM call to summarize
                // reasoning. This is not yet implemented.
                todo!("Summary mode requires async LLM summarization")
            }
        }
    }

    /// The text a `Truncate` display renders for `content`, or `None` once the
    /// budget is spent.
    ///
    /// The `...` elision marker is appended whenever the taken text fills the
    /// remaining budget, whitespace included, so the cut is still marked when
    /// the chunk that exhausts the budget holds nothing else.
    ///
    /// Reads `reasoning_chars_count` without advancing it, so callers deciding
    /// what a chunk *would* render get the same answer as the render itself.
    fn truncated_reasoning(&self, content: &str, characters: usize) -> Option<String> {
        let remaining = characters.saturating_sub(self.reasoning_chars_count);
        if remaining == 0 {
            return None;
        }

        let mut data: String = content.chars().take(remaining).collect();
        if data.chars().count() == remaining {
            data.push_str("...\n\n");
        }

        Some(data)
    }

    /// Start or continue the reasoning block a chunk belongs to.
    ///
    /// The block's first chunk decides where the whole block goes: into the
    /// window when the terminal has room for one, into the transcript
    /// otherwise.
    fn enter_reasoning(&mut self) {
        if self.is_windowed() {
            return;
        }

        if self.reasoning_block.is_none() && self.window_rows() > 0 {
            self.open_window();
            return;
        }

        self.flush_on_transition(ContentKind::Reasoning);
        // Recorded after the transition, whose flush ends the block before it.
        self.reasoning_block = Some(ReasoningBlock::Inline);
    }

    /// Open a reasoning block in the window.
    ///
    /// Opens the way the `timer` display does: what is still buffered belongs
    /// to the content before the window and is committed first, and no gap is
    /// drawn after a tool call, since the window leaves nothing on screen for a
    /// gap to separate.
    /// Whatever follows the window settles the gap instead.
    fn open_window(&mut self) {
        self.flush();

        let window = &self.config.reasoning.window;
        let region = self.claim_reasoning_region(window.timer, output_lines(window.rows));
        if let Some(background) = self.reasoning_background() {
            region.background().set(background.param());
        }

        self.reasoning_block = Some(ReasoningBlock::Window(WindowBlock {
            sink: Some(region.source("reasoning")),
            held: String::new(),
            prior_kind: self.last_content_kind.replace(ContentKind::Reasoning),
        }));
        self.reasoning_region = region;
    }

    /// End the reasoning block being rendered.
    ///
    /// A window is released before the rest of its block is drained, and what
    /// the drain renders is discarded: the window would erase it a moment
    /// later, and the event builder has already recorded it.
    /// The separator owed inside the window ends with it, and the content kind
    /// it opened over is put back.
    fn end_reasoning_block(&mut self) {
        let Some(ReasoningBlock::Window(window)) = &mut self.reasoning_block else {
            self.reasoning_block = None;
            return;
        };

        window.sink = None;
        let prior_kind = window.prior_kind;
        self.reasoning_region.release();
        self.drain_buffer();

        self.reasoning_block = None;
        self.pending_separator = None;
        self.last_content_kind = prior_kind;
    }

    /// Claim the status region reasoning chrome is drawn in, with `output`
    /// window rows.
    ///
    /// With `timer`, a status row below the window counts the seconds reasoning
    /// has taken; without it, the region is the window alone.
    fn claim_reasoning_region(&self, timer: bool, output: OutputLines) -> StatusRegion {
        let interval = Duration::from_millis(100);
        let style = if timer {
            RegionStyle::new(self.region_delay, interval, |secs, _detail| {
                reasoning_status(secs)
            })
        } else {
            RegionStyle::window_only(self.region_delay, interval)
        };

        self.printer.status_region(style.with_output(output))
    }

    /// The window rows a reasoning block opened now would get; zero when it
    /// would go into the transcript.
    ///
    /// A replay builds a document, and never opens a window.
    fn window_rows(&self) -> usize {
        let rows = self.config.reasoning.window.rows;
        if self.flow != RenderFlow::Live || !rows.is_enabled() {
            return 0;
        }

        self.printer.window_rows(output_lines(rows))
    }

    /// Whether the reasoning block being rendered goes into the window.
    const fn is_windowed(&self) -> bool {
        matches!(self.reasoning_block, Some(ReasoningBlock::Window(_)))
    }

    /// Whether a reasoning chunk rendered now would go into the window.
    ///
    /// The open block's placement when there is one; otherwise, whether the
    /// block the chunk would open gets window rows.
    fn reasoning_goes_to_window(&self) -> bool {
        match self.reasoning_block {
            Some(ReasoningBlock::Window(_)) => true,
            Some(ReasoningBlock::Inline) => false,
            None => {
                matches!(
                    self.config.reasoning.display,
                    ReasoningDisplayConfig::Full | ReasoningDisplayConfig::Truncate(_)
                ) && self.window_rows() > 0
            }
        }
    }

    /// The formatter for the content being rendered: the window's while a block
    /// is placed there.
    fn active_formatter(&self) -> &Formatter {
        match (&self.reasoning_block, &self.window_formatter) {
            (Some(ReasoningBlock::Window(_)), Some(formatter)) => formatter,
            _ => &self.formatter,
        }
    }

    /// Write rendered output to the active reasoning window, or to stdout when
    /// no reasoning window is open, using `delay` as the typewriter pace.
    fn emit(&mut self, output: String, delay: Duration) {
        match &mut self.reasoning_block {
            Some(ReasoningBlock::Window(window)) => window.push(&output, delay),
            _ => self.printer.print(output.typewriter(delay)),
        }
    }

    fn render_message(&mut self, content: &str) {
        self.flush_on_transition(ContentKind::Message);
        let text = self.filter(ContentKind::Message, content);
        self.render_content(&text);
    }

    /// `content` with what model output may not show removed.
    ///
    /// Each kind keeps its own filter across chunks, so a sequence split
    /// between two chunks is recognized whole.
    fn filter(&mut self, kind: ContentKind, content: &str) -> String {
        let Some(filter) = self.model_filter(kind) else {
            return content.to_owned();
        };

        // Writing to a `String` is infallible.
        let _ = filter.write_str(content);
        std::mem::take(filter.get_mut())
    }

    /// The filter model output of `kind` passes through, or `None` for tool
    /// chrome, which is not model output.
    fn model_filter(&mut self, kind: ContentKind) -> Option<&mut ContentWriter<String>> {
        match kind {
            ContentKind::Reasoning => Some(&mut self.reasoning_filter),
            ContentKind::Message => Some(&mut self.message_filter),
            ContentKind::ToolCall | ContentKind::Notice => None,
        }
    }

    /// Resolve a sequence the current kind's filter still holds, ahead of the
    /// end of its region.
    ///
    /// A sequence the stream cut short is dropped there rather than completed
    /// by the next region's text.
    /// Under `visualize` its `␛` stays in the region it started in, and a
    /// truncated reasoning display spends budget on it like on any other text.
    fn settle_filter(&mut self) {
        let Some(kind) = self.last_content_kind else {
            return;
        };
        let Some(filter) = self.model_filter(kind) else {
            return;
        };

        // Writing to a `String` is infallible.
        let _ = filter.finish();
        let tail = std::mem::take(filter.get_mut());
        if tail.is_empty() {
            return;
        }

        let tail = match (kind, self.config.reasoning.display) {
            (
                ContentKind::Reasoning,
                ReasoningDisplayConfig::Truncate(TruncateChars { characters }),
            ) => {
                let shown = self.truncated_reasoning(&tail, characters);
                self.reasoning_chars_count += tail.chars().count();
                let Some(shown) = shown else {
                    return;
                };
                shown
            }
            _ => tail,
        };

        self.buffer.push(&tail);
    }

    fn render_content(&mut self, content: &str) {
        // Chat-response content (full/truncate reasoning, messages) flows
        // through here; remember its kind so the tool-call boundary can tell
        // whether a following tool call continues a reasoning region.
        // Reasoning in the window is erased again, leaving no region to
        // continue, and ephemeral reasoning chrome never reaches this path.
        if !self.is_windowed() {
            self.set_response_kind(self.last_content_kind);
        }
        self.buffer.push(content);
        self.flush_buffer_blocks();
    }

    /// Flush any complete markdown blocks in the buffer.
    fn flush_buffer_blocks(&mut self) {
        while let Some(raw_event) = self.buffer.next() {
            // Output went out, so a block held after it is held from now: the
            // formatting row starts over rather than carrying the old clock.
            self.formatting.release();

            // Apply fixups (LLM quirk corrections) to the raw event.
            if let Some(event) = self.fixups.apply(raw_event) {
                self.handle_event(event);
            }
        }
    }

    /// Render a single (post-fixup) buffer event to the printer.
    ///
    /// Shared by the steady-state streaming loop and the end-of-region flush so
    /// both paths treat fenced-code events identically: escalated fences,
    /// syntax-highlighted lines, and a trailing separator at the top level.
    fn handle_event(&mut self, event: Event) {
        match event {
            // `Event::Flush` is the terminal block of a content region (the
            // buffer's end-of-region drain); `Event::Block` is a mid-stream
            // block. Only the terminal block forces its trailing separator, so
            // a region ending in a tight list still gets a blank line before
            // whatever follows.
            Event::Block { content, indent } => self.print_block(&content, indent, false),
            Event::Flush { content, indent } => self.print_block(&content, indent, true),
            Event::FencedCodeStart {
                ref language,
                indent,
                ..
            } => {
                // A code block inside reasoning consumes the deferred
                // separator the same way another reasoning block would.
                if self.last_content_kind == Some(ContentKind::Reasoning) {
                    self.emit_pending_separator(true);
                }
                self.code_block = Some(self.active_formatter().begin_code_block(language));
                let bg = self.terminal_options(0).default_background;
                let rendered = self.active_formatter().render_code_block_start(
                    &event.to_string(),
                    language,
                    bg.as_ref(),
                    indent,
                );
                self.print_code(&rendered);
            }
            Event::FencedCodeLine { content, indent } => {
                let bg = self.terminal_options(0).default_background;
                let rendered = match self.code_block.take() {
                    Some(mut state) => {
                        let line = self.active_formatter().render_code_line(
                            &content,
                            &mut state,
                            bg.as_ref(),
                            indent,
                        );
                        self.code_block = Some(state);
                        line
                    }
                    None => content,
                };
                self.print_code(&rendered);
            }
            Event::FencedCodeEnd { fence, indent } => {
                let bg = self.terminal_options(0).default_background;
                // At top level (indent == 0), append a blank-line
                // separator to keep the conventional gap between a
                // closing fence and the next block. Inside a list
                // item (indent > 0) the separator would break the
                // visual flow of the list, so we emit the fence on
                // its own and let the next event handle its own
                // separation.
                let mut rendered =
                    self.active_formatter()
                        .render_code_block_end(&fence, bg.as_ref(), indent);
                if indent == 0 {
                    rendered.push_str(&render_separator(bg.as_ref()));
                }
                self.print_code(&rendered);
                self.code_block = None;
            }
            Event::ParagraphChunk {
                content,
                indent,
                last,
            } => self.handle_paragraph_chunk(&content, indent, last),
            // Every `Event` variant is handled above; this arm exists only
            // because `Event` is `#[non_exhaustive]`. Fail loudly if a future
            // variant reaches here rather than silently dropping its output.
            other => unreachable!("unhandled buffer event: {other:?}"),
        }
    }

    /// Emit a raw code string, paced by the code typewriter delay on stdout.
    ///
    /// The content comes from the formatter's streaming code block API, which
    /// has highlighted it, applied its backgrounds, and indented it to the
    /// column of the list item it sits in.
    fn print_code(&mut self, content: &str) {
        let delay = self.config.typewriter.code_delay;
        self.emit(content.to_owned(), delay.into());
    }

    /// Format `source` with the reasoning-aware terminal options for the
    /// current content kind.
    ///
    /// Shared by `print_block` and `handle_paragraph_chunk` so the options
    /// derivation and the `format_terminal_with` call have one home; the two
    /// callers differ only in their emission strategy (a whole block vs. a
    /// stable streamed delta) and in the separator flags they pass here.
    fn format_styled(
        &self,
        source: &str,
        indent: usize,
        suppress_trailing: bool,
        force_trailing: bool,
    ) -> String {
        let mut opts = self.terminal_options(indent);
        opts.suppress_trailing_separator = suppress_trailing;
        opts.force_trailing_separator = force_trailing;
        self.active_formatter()
            .format_terminal_with(source, &opts)
            .unwrap_or_else(|_| source.to_string())
    }

    fn print_block(&mut self, block: &str, indent: usize, terminal: bool) {
        // A whitespace-only block has nothing to print, and emitting it would
        // add a stray line to the region's spacing.
        if block.trim().is_empty() {
            return;
        }

        let is_reasoning = self.last_content_kind == Some(ContentKind::Reasoning);

        // A reasoning block following another reasoning block: emit the
        // deferred separator shaded so the gap stays inside the reasoning
        // region.
        if is_reasoning {
            self.emit_pending_separator(true);
        }

        // Defer a reasoning block's trailing separator (its shading depends on
        // what follows, unknown until the next event). A terminal (flushed)
        // message block ends its region, so a tight list here keeps its trailing
        // separator; reasoning never forces, since it defers via
        // `suppress_trailing_separator`.
        let formatted = self.format_styled(block, indent, is_reasoning, terminal && !is_reasoning);

        let delay = self.config.typewriter.text_delay;
        self.emit(formatted, delay.into());

        if is_reasoning {
            self.pending_separator = Some(SeparatorOrigin::Content);
        }
    }

    /// Render a streamed slice of a top-level paragraph.
    ///
    /// Accumulates the paragraph's source, re-renders the whole paragraph with
    /// the same options [`print_block`] uses, and prints only the newly
    /// committed prefix delta, holding the in-progress visual line until a
    /// later chunk (or `last`) commits it.
    /// The concatenation of all deltas equals the one-shot block render, so
    /// streamed output is byte-identical to non-streaming.
    ///
    /// [`print_block`]: Self::print_block
    fn handle_paragraph_chunk(&mut self, content: &str, indent: usize, last: bool) {
        let is_reasoning = self.last_content_kind == Some(ContentKind::Reasoning);

        // First chunk of this paragraph: a reasoning paragraph consumes the
        // deferred separator shaded, exactly as `print_block` does for a Block.
        if self.para_source.is_empty() && is_reasoning {
            self.emit_pending_separator(true);
        }

        self.para_source.push_str(content);

        // Intermediate chunks suppress the trailing separator (it sits past the
        // held in-progress line anyway); the final chunk suppresses it only for
        // reasoning, exactly as `print_block` does. A paragraph is never a tight
        // list, so `force_trailing_separator` stays false.
        let rendered = self.format_styled(&self.para_source, indent, is_reasoning || !last, false);

        // Cut at the last committed newline, holding the in-progress visual
        // line. `format_terminal_with` always finalizes with a trailing newline,
        // so the last line of a non-final render is never a real wrap commit;
        // drop it before searching. At `last` the whole render is committed.
        let cut = if last {
            rendered.len()
        } else {
            match rendered.trim_end_matches('\n').rfind('\n') {
                Some(i) => i + 1,
                None => 0,
            }
        };

        if cut > self.para_emitted {
            let delta = rendered[self.para_emitted..cut].to_string();
            let delay = self.config.typewriter.text_delay;
            self.emit(delta, delay.into());
            self.para_emitted = cut;
        }

        if last {
            if is_reasoning {
                self.pending_separator = Some(SeparatorOrigin::Content);
            }
            self.para_source.clear();
            self.para_emitted = 0;
        }
    }

    /// Build per-block terminal options based on the current content kind and
    /// visual indent.
    fn terminal_options(&self, indent: usize) -> TerminalOptions {
        TerminalOptions {
            default_background: if self.last_content_kind == Some(ContentKind::Reasoning) {
                self.formatted_background()
            } else {
                None
            },
            indent,
            suppress_trailing_separator: false,
            force_trailing_separator: false,
            content: Some((ContentClass::ModelOutput, self.sanitize)),
        }
    }

    /// Resolve the background fill for reasoning content, if any.
    ///
    /// `auto` blends the terminal's background toward its foreground so
    /// reasoning text remains readable on both light and dark terminals; when
    /// terminal colors are unknown, reasoning is left unshaded.
    /// When the terminal does not support 24-bit color, RGB backgrounds are
    /// mapped to the nearest 256-color palette entry.
    fn reasoning_background(&self) -> Option<DefaultBackground> {
        let color = match self.config.reasoning.background {
            ReasoningBackground::None => return None,
            ReasoningBackground::Auto => self
                .printer
                .terminal_palette()?
                .tint(AUTO_REASONING_TINT_PERCENT),
            ReasoningBackground::Color(color) => markdown::color(color),
        };
        let color = if self.printer.true_color() {
            color
        } else {
            color.to_ansi256()
        };

        Some(DefaultBackground {
            color,
            fill: region_fill(self.printer.output_width()),
        })
    }

    /// The background reasoning is formatted against.
    ///
    /// In the window the region shades each row to its edge, so the formatter
    /// colours only the text: the fill it would otherwise emit, `\x1b[K` on a
    /// terminal, is filtered out of a window row anyway.
    fn formatted_background(&self) -> Option<DefaultBackground> {
        let mut background = self.reasoning_background()?;
        if self.is_windowed() {
            background.fill = BackgroundFill::Content;
        }
        Some(background)
    }

    /// Emit the deferred blank-line separator, if one is owed.
    ///
    /// Reasoning blocks and the tool-call boundaries a reasoning region
    /// continues across render without their separator so its background can be
    /// decided once the following content is known.
    /// When `shaded`, the separator carries the reasoning background (the gap
    /// sits inside the region); otherwise it is unstyled (reasoning is giving
    /// way to other content).
    fn emit_pending_separator(&mut self, shaded: bool) {
        if self.pending_separator.take().is_none() {
            return;
        }

        let background = if shaded {
            self.formatted_background()
        } else {
            None
        };
        let separator = render_separator(background.as_ref());
        let delay = self.config.typewriter.text_delay;
        self.emit(separator, delay.into());
    }

    pub fn flush(&mut self) {
        // Leaving the region ends any ephemeral chrome: the timer line and the
        // content about to be committed share the terminal row.
        self.end_reasoning_block();
        self.cancel_reasoning_timer();
        self.drain_buffer();
        // A plain flush leaves the current content region (a content-kind
        // transition, a role header, or end of stream), so the deferred
        // separator is emitted unshaded.
        self.emit_pending_separator(false);
    }

    /// Commit buffered content at a streaming-cycle boundary the same response
    /// continues across, leaving the deferred separator unresolved.
    ///
    /// A stream error commits what was streamed and resends the request, with
    /// nothing persistent rendered in between.
    /// A separator owed by reasoning therefore stays pending and the
    /// continuation's first content decides its shading, exactly as the next
    /// block would inside one streaming cycle.
    /// Pair with [`reset_preserving_region`], which carries the pending
    /// separator across the reset the continuation performs.
    /// Reasoning in the window owes none: the window ends here, as it does at
    /// every boundary.
    ///
    /// [`reset_preserving_region`]: Self::reset_preserving_region
    pub fn flush_for_continuation(&mut self) {
        self.end_reasoning_block();
        self.cancel_reasoning_timer();
        self.drain_buffer();
    }

    /// Drain the buffer's end-of-region events to the printer, committing
    /// buffered blocks and closing any open code block.
    ///
    /// A code block left open by the stream is closed here with a matched,
    /// escalated fence (recognized or synthesized by `flush_events`) instead of
    /// leaking its body as re-parsed markdown.
    /// The deferred separator is left untouched; callers resolve it via
    /// [`emit_pending_separator`] or leave it pending.
    ///
    /// [`emit_pending_separator`]: Self::emit_pending_separator
    fn drain_buffer(&mut self) {
        self.formatting.release();
        self.settle_filter();

        // Drain the buffer's end-of-region events through the same fixup +
        // render path as streaming.
        for raw_event in self.buffer.flush_events() {
            if let Some(event) = self.fixups.apply(raw_event) {
                self.handle_event(event);
            }
        }
        self.code_block = None;
    }

    /// Cancel the reasoning timer if one is running.
    ///
    /// Releasing the region erases its row; the printer also erases it ahead of
    /// whatever the caller renders next, so no ordering is owed here.
    /// A window is left alone: it is released when its block ends.
    fn cancel_reasoning_timer(&mut self) {
        if !self.is_windowed() {
            self.reasoning_region.release();
        }
    }

    /// Whether rendering `content` as reasoning supplies its own separation
    /// before the content that follows it.
    ///
    /// True only when the chunk leaves terminated visible output on screen: a
    /// caller coordinating inter-block spacing keeps its owed separator across
    /// every chunk for which this is false.
    ///
    /// `Static` writes its `reasoning...` line at the transition, even for a
    /// whitespace-only chunk.
    /// `Full` renders the chunk as-is, so a whitespace-only one puts nothing on
    /// screen.
    /// `Truncate` answers for the text it would actually render, elision marker
    /// included, so whitespace that fills the remaining budget still shows a
    /// `...`, while everything past the budget shows nothing.
    /// `Hidden` renders nothing, `Timer` writes a stderr line it erases again
    /// on completion, and `Progress` writes `reasoning...` plus dots with no
    /// trailing newline.
    ///
    /// A textless chunk (a redacted block, or one whose text was withheld)
    /// renders nothing in any mode, so it never supplies separation.
    ///
    /// A chunk still sitting in the markdown buffer counts as rendered: the
    /// buffer is drained ahead of the next tool header, so its content lands
    /// first and separates the header.
    ///
    /// Reasoning bound for the window supplies none: the window is erased
    /// before anything that follows it renders.
    pub(crate) fn reasoning_supplies_separation(&self, content: &str) -> bool {
        // Mirrors the guard at the top of `render_reasoning`.
        if content.is_empty() {
            return false;
        }

        if self.reasoning_goes_to_window() {
            return false;
        }

        // A filter of its own, so a sequence split across chunks is judged per
        // chunk; the render carries it over to the next one.
        let shown = || sanitize_str(content, ContentClass::ModelOutput, self.sanitize);

        match self.config.reasoning.display {
            ReasoningDisplayConfig::Static => true,
            ReasoningDisplayConfig::Full => !shown().trim().is_empty(),
            ReasoningDisplayConfig::Truncate(TruncateChars { characters }) => self
                .truncated_reasoning(&shown(), characters)
                .is_some_and(|data| !data.trim().is_empty()),
            // `Summary` is unimplemented; `render_reasoning` panics on it.
            ReasoningDisplayConfig::Hidden
            | ReasoningDisplayConfig::Timer
            | ReasoningDisplayConfig::Progress
            | ReasoningDisplayConfig::Summary => false,
        }
    }

    /// Render a provider notice as a line of chrome outside the response.
    ///
    /// Flushes any buffered content first so a notice that arrives mid-stream
    /// appears after the current paragraph, and ends any active reasoning
    /// region.
    ///
    /// Ensures a single blank line above the notice (response content and the
    /// role header already end with a blank line; tool chrome and prior notices
    /// do not).
    /// The blank line below the notice is emitted by the next rendered element,
    /// or by [`close_notice`] when the notice is the last output of the
    /// response.
    ///
    /// [`close_notice`]: Self::close_notice
    pub fn render_notice(&mut self, line: &str) {
        // Flush before ending the reasoning region so any pending separator is
        // emitted unshaded.
        self.flush();

        let below_chrome = match self.last_content_kind {
            Some(ContentKind::ToolCall) => self
                .tool_drawn
                .as_ref()
                .is_none_or(|drawn| drawn.load(Ordering::Relaxed)),
            Some(ContentKind::Notice) => true,
            Some(ContentKind::Reasoning | ContentKind::Message) | None => false,
        };
        let gap = if below_chrome { "\n" } else { "" };
        self.printer.eprintln(format!("{gap}{line}"));

        self.last_content_kind = Some(ContentKind::Notice);
        self.set_response_kind(None);
    }

    /// Emit a trailing blank line if the last rendered element was a notice.
    ///
    /// Returns `true` if a trailing notice was closed.
    pub fn close_notice(&mut self) -> bool {
        if self.last_content_kind != Some(ContentKind::Notice) {
            return false;
        }

        self.printer.eprintln("");
        self.last_content_kind = None;
        true
    }

    /// Transition renderer state to tool call mode.
    pub fn transition_to_tool_call(&mut self) {
        self.last_content_kind = Some(ContentKind::ToolCall);
    }

    /// End the chat-response region without rendering into it.
    ///
    /// Call this when content this renderer did not draw has reached the
    /// screen.
    /// It cannot see that content, so it would otherwise go on reporting the
    /// region it last rendered: a prompt taken afterwards would carry a
    /// background that is no longer on screen, and a tool call would continue a
    /// region that has ended.
    pub(crate) fn leave_response_region(&mut self) {
        self.set_response_kind(None);
    }

    /// Record which kind of chat response last rendered, and publish the region
    /// a prompt taken now would sit inside.
    ///
    /// A reasoning region is open exactly while the last response was
    /// reasoning, so the two move together, and a prompt drawn inside one
    /// carries its background like every other row (RFD 095).
    /// Every change is published, so a prompt taken once the region has ended
    /// is drawn without it.
    fn set_response_kind(&mut self, kind: Option<ContentKind>) {
        self.last_response_kind = kind;

        // A replay builds a document out of stored events and is never
        // prompted against; only the live renderer's region governs what a
        // prompt shows.
        if self.flow == RenderFlow::Live {
            self.printer.set_prompt_background(self.open_region());
        }
    }

    /// The shaded region a prompt taken right now would sit inside.
    ///
    /// `None` outside a reasoning region, and `None` when no background is
    /// configured for one.
    /// A tool call resolves its own region, which can be narrower: its chrome
    /// may leave the reasoning region
    /// (`style.reasoning.extend_across_tool_calls`) or opt out per tool
    /// (`conversation.tools.<name>.style.joins_reasoning`).
    /// That answer is published over this one.
    fn open_region(&self) -> Option<DefaultBackground> {
        if self.last_response_kind != Some(ContentKind::Reasoning) {
            return None;
        }

        self.reasoning_background()
    }

    /// Whether a tool call at the current point continues a reasoning region.
    ///
    /// True when the last chat response was reasoning and
    /// `style.reasoning.extend_across_tool_calls` is enabled: the tool call is
    /// then part of the surrounding reasoning rather than a break in it.
    fn reasoning_region_continues(&self) -> bool {
        self.config.reasoning.extend_across_tool_calls
            && self.last_response_kind == Some(ContentKind::Reasoning)
    }

    /// Resolve the tool-call boundary against the reasoning region.
    ///
    /// Drains the markdown buffer so buffered content lands before the tool
    /// header, resolves the deferred separator, and transitions into tool-call
    /// mode.
    ///
    /// A separator owed by rendered content is emitted, shaded when the tool
    /// call continues the reasoning region and unstyled otherwise.
    /// One owed by an earlier tool-call boundary is dropped instead: the
    /// reasoning between the two tool calls rendered nothing, so their headers
    /// belong on consecutive lines, exactly as back-to-back tool calls with no
    /// reasoning between them do.
    ///
    /// The tool call continues the region when the last chat response was
    /// reasoning and `style.reasoning.extend_across_tool_calls` is enabled.
    /// With the flag disabled the region ends at the tool call (an unshaded
    /// separator, no chrome background), restoring the per-block behaviour.
    ///
    /// Returns the background to fill the tool chrome with so a reasoning
    /// region stays continuous across the tool call, or `None` when the tool
    /// call does not extend a shaded reasoning region.
    pub fn enter_tool_call(&mut self) -> Option<DefaultBackground> {
        let continues = self.reasoning_region_continues();
        // The tool header takes over the rows the timer line or the window
        // occupy.
        self.end_reasoning_block();
        self.cancel_reasoning_timer();
        self.drain_buffer();
        if self.pending_separator == Some(SeparatorOrigin::ToolCall) {
            self.pending_separator = None;
        } else {
            self.emit_pending_separator(continues);
        }
        // A region entered from other content starts with nothing drawn; one
        // entered from another tool call keeps what that call drew.
        if self.last_content_kind != Some(ContentKind::ToolCall)
            && let Some(drawn) = &self.tool_drawn
        {
            drawn.store(false, Ordering::Relaxed);
        }
        self.transition_to_tool_call();
        if continues {
            self.reasoning_background()
        } else {
            None
        }
    }

    /// Resolve the boundary for a tool call that shows no chrome.
    ///
    /// Drains buffered content so blocks before the tool commit (a complete
    /// message keeps its trailing separator, so messages stay separated), but
    /// leaves any deferred reasoning separator pending so the next visible
    /// content decides its shading, so a reasoning region stays continuous
    /// across the invisible tool.
    /// Does not transition into tool-call mode: with no chrome there is no
    /// boundary for the next content to react to.
    pub fn skip_tool_call(&mut self) {
        self.end_reasoning_block();
        self.cancel_reasoning_timer();
        self.drain_buffer();
    }

    /// Reset the renderer state, discarding any buffered content.
    ///
    /// Used when the current streaming cycle is being interrupted and a new one
    /// will start (e.g., after a Reply or Continue action).
    /// The partial content in the buffer has already been captured by the event
    /// builder, so it's safe to discard.
    pub fn reset(&mut self) {
        self.end_reasoning_block();
        self.cancel_reasoning_timer();
        self.formatting.release();
        self.buffer = Buffer::new();
        self.formatter = transcript_formatter(&self.config, &self.printer);
        self.last_content_kind = None;
        self.set_response_kind(None);
        self.pending_separator = None;
        self.reasoning_chars_count = 0;
        self.code_block = None;
        self.fixups = Fixups::llm_quirks();
        // Drop any held in-progress paragraph line; the buffered source was
        // captured by the event builder, so it is safe to discard.
        self.para_source.clear();
        self.para_emitted = 0;
        // A sequence the interrupted stream left unfinished is discarded with
        // it, rather than completed by the next stream's text.
        self.reasoning_filter = model_output_filter(self.sanitize);
        self.message_filter = model_output_filter(self.sanitize);
    }

    /// Reset the renderer state, keeping the content region open.
    ///
    /// Used at a streaming-cycle boundary the same response continues across:
    /// the deferred separator survives, along with the content kinds that
    /// decide its shading, so the continuation's first content resolves the gap
    /// the interrupted block owed.
    pub fn reset_preserving_region(&mut self) {
        // A window leaves nothing on screen, so the region kept open is the one
        // it opened over.
        self.end_reasoning_block();
        let last_content_kind = self.last_content_kind;
        let last_response_kind = self.last_response_kind;
        let pending_separator = self.pending_separator;

        self.reset();

        self.last_content_kind = last_content_kind;
        self.set_response_kind(last_response_kind);
        self.pending_separator = pending_separator;
    }
}

/// The status row shown while the assistant reasons, counting the seconds it
/// has spent.
fn reasoning_status(secs: f64) -> String {
    format!("\x1b[2m\u{23f1} Reasoning\u{2026} {secs:.1}s\x1b[22m")
}

/// Build a labeled horizontal rule used as a role-boundary marker.
///
/// Layout: `── <label> [(<suffix>)] ──… [<detail> ──]` filling `width`
/// columns.
/// In `pretty` mode, the label is bold and the optional suffix and detail are
/// dimmed.
/// Plain mode emits the same characters without ANSI styling so it survives
/// ANSI-stripping pipes (e.g. `jp c print | grep`).
fn build_role_header_line(
    label: &str,
    suffix: Option<&str>,
    detail: Option<&str>,
    width: usize,
    pretty: bool,
) -> String {
    let suffix_part = suffix.map_or_default(|s| format!(" ({s})"));
    let detail_part = detail.map_or_default(|d| format!(" {d} ──"));

    // Compute fill against the unstyled width so ANSI escapes don't throw
    // off the column count.
    let left = format!("── {label}{suffix_part} ");
    let fill = width
        .saturating_sub(left.chars().count() + detail_part.chars().count())
        .max(3);
    let dashes = "─".repeat(fill);

    if pretty {
        let label_styled = label.bold();
        let suffix_styled = if suffix.is_some() {
            format!(" {}", suffix_part.trim_start().dim())
        } else {
            String::new()
        };
        let detail_styled = detail.map_or_default(|d| format!(" {} ──", d.dim()));
        format!("── {label_styled}{suffix_styled} {dashes}{detail_styled}")
    } else {
        format!("{left}{dashes}{detail_part}")
    }
}

/// A fresh filter for model output shown under `mode`.
fn model_output_filter(mode: SanitizeMode) -> ContentWriter<String> {
    ContentWriter::new(String::new(), ContentClass::ModelOutput, mode)
}

/// Close a user message's content span on its formatted output.
///
/// The reset goes before the trailing line breaks: a line break written under a
/// background the message left open paints the row below it.
fn close_span(formatted: &mut String) {
    let end = formatted.trim_end_matches('\n').len();
    formatted.insert_str(end, RESET);
}

/// Columns prose wraps at: the configured width, capped by the space available.
///
/// `style.markdown.wrap_width` is a reading-comfort preference, so a wider
/// output area doesn't widen it.
/// A *narrower* one has to win, though: wrapping past the available width
/// leaves the host to wrap again on top, which double-wraps in a terminal and
/// silently truncates in a pane that clips.
fn wrap_width(config: &StyleConfig, terminal_width: Option<u16>) -> usize {
    let configured = config.markdown.wrap_width;
    match terminal_width {
        Some(available) => configured.min(usize::from(available)),
        None => configured,
    }
}

/// How far a background that shades whole lines extends on each of them.
///
/// A terminal gets the erase-to-end-of-line escape: it follows the real edge,
/// so a window resized part-way through a response still shades whole lines,
/// and it leaves no trailing spaces in a copied selection.
/// A width declared by the caller pads with real spaces instead, because a host
/// that lays out its own sub-window (an `fzf` preview pane) drops the erase,
/// leaving the shading to stop at the last character.
fn region_fill(width: OutputWidth) -> BackgroundFill {
    match width {
        OutputWidth::Declared(width) => BackgroundFill::Column(usize::from(width)),
        OutputWidth::Terminal(_) | OutputWidth::Unknown => BackgroundFill::Terminal,
    }
}

/// Build the formatter for content written to the transcript on stdout.
fn transcript_formatter(config: &StyleConfig, printer: &Printer) -> Box<Formatter> {
    let width = printer.output_width();

    formatter_from_config(
        config,
        printer,
        width.columns(),
        region_fill(width),
        markdown::hyperlinks(&config.markdown, printer.hyperlink_support()),
    )
}

/// Build a markdown formatter from `config` for output through `printer`.
///
/// `terminal_width` bounds blocks that can't be soft-wrapped (tables); `None`
/// leaves them at their natural width.
/// `code_fill` is how far the background of a code block extends on each line,
/// when code blocks are shown on one.
/// `hyperlinks` is ignored when `printer` does not pretty-print: unstyled
/// output carries no escape sequences.
fn formatter_from_config(
    config: &StyleConfig,
    printer: &Printer,
    terminal_width: Option<u16>,
    code_fill: BackgroundFill,
    hyperlinks: Hyperlinks,
) -> Box<Formatter> {
    let pretty = printer.pretty_printing_enabled();
    let theme_name =
        pretty.then(|| markdown::theme_name(&config.markdown, printer.terminal_palette()));

    // Rendered mode relies on ANSI styling to replace markdown syntax.
    // Unstyled output (piped or redirected) always uses `Source`, ignoring
    // display overrides.
    let (display_mode, display_overrides) = if pretty {
        (
            markdown::display_mode(config.markdown.display),
            markdown::display_overrides(&config.markdown),
        )
    } else {
        (DisplayMode::Source, DisplayOverrides::default())
    };

    // A table stripe is a shade of the terminal's background, and is drawn in
    // the palette when the terminal cannot draw RGB, as the reasoning
    // background is.
    let terminal_background = printer.terminal_palette().map(|palette| {
        let color = Color::from(palette.background);
        if printer.true_color() {
            color
        } else {
            color.to_ansi256()
        }
    });

    let formatter = Formatter::with_width(wrap_width(config, terminal_width))
        .terminal_width(terminal_width.map_or(0, usize::from))
        .terminal_background(terminal_background)
        .table_max_column_width(config.markdown.table_max_column_width)
        .theme(theme_name)
        .pretty_hr(pretty && config.markdown.hr_style.is_line())
        .display_mode(display_mode)
        .display_overrides(display_overrides)
        .hyperlinks(if pretty { hyperlinks } else { Hyperlinks::Off })
        .code_fill(code_fill)
        .style_sheet(markdown::style_sheet(&config.markdown));

    Box::new(formatter)
}

#[cfg(test)]
#[path = "chat_tests.rs"]
mod tests;
