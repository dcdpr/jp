//! The printer module.

use std::{
    borrow::Cow,
    collections::VecDeque,
    env,
    fmt::{self, Write},
    io::{self, IsTerminal as _},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use jp_term::{
    background::DefaultBackground,
    osc,
    palette::TerminalPalette,
    sanitize::{OutputFloor, SanitizeMode},
    shade::ShadedWriter,
};
use parking_lot::{Condvar, Mutex};
use tracing::{debug, error};

use crate::{
    ansi::AnsiStripper,
    region::{
        OutputLines, RegionCommand, RegionStack, RegionStyle, StatusRegion, SuspendGuard,
        TerminalCapability, WindowBuffer, next_region_id,
    },
    typewriter::VisibleCharsIterator,
};

/// A shared buffer that can be written to.
pub type SharedBuffer = Arc<Mutex<String>>;

/// The width, in columns, that output is laid out against.
///
/// Where the width came from matters to a renderer choosing between an escape
/// sequence and real characters: a terminal implements the full escape
/// repertoire, while a host that lays out its own output area usually renders
/// plain text only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputWidth {
    /// No width is known, so content keeps its natural width.
    #[default]
    Unknown,

    /// Measured from the controlling terminal.
    Terminal(u16),

    /// Supplied by the caller, for output rendered inside an area the host lays
    /// out itself.
    Declared(u16),
}

impl OutputWidth {
    /// The width in columns, or `None` when it is unknown.
    #[must_use]
    pub const fn columns(self) -> Option<u16> {
        match self {
            Self::Unknown => None,
            Self::Terminal(columns) | Self::Declared(columns) => Some(columns),
        }
    }
}

/// Whether stdout supports OSC 8 hyperlinks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HyperlinkSupport {
    /// Stdout is not a terminal: it is piped, redirected, or a buffer.
    ///
    /// Hyperlinks cannot be opened in non-terminal output, and downstream
    /// consumers may not strip OSC 8 sequences.
    #[default]
    NotTerminal,

    /// Stdout is a terminal not recognized as supporting OSC 8 hyperlinks.
    Unrecognized,

    /// Stdout is a terminal recognized as supporting OSC 8 hyperlinks.
    Recognized,
}

/// Whether chrome reaches the error stream.
///
/// Chrome is the run's commentary on itself: progress indicators, status lines,
/// tool call headers.
/// Silencing it leaves stdout untouched, so a command still emits its data and
/// the assistant still emits its response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Chrome {
    /// Chrome is written to the error stream.
    #[default]
    Shown,

    /// Chrome is discarded.
    Silenced,
}

/// A centralized printer that handles output to out/err/tty via a background
/// thread.
#[derive(Debug)]
pub struct Printer {
    /// The sender channel for print commands.
    tx: Sender<Command>,

    /// The output format.
    format: OutputFormat,

    /// Whether a TTY writer is available for interactive prompts.
    has_tty: bool,

    /// Whether chrome reaches the error stream.
    chrome: Chrome,

    /// The width output is laid out against, when it is known.
    ///
    /// [`OutputWidth::Unknown`] for buffers, sinks, and redirected output,
    /// where there is no width to lay content out against.
    output_width: OutputWidth,

    /// Whether stdout supports OSC 8 hyperlinks.
    hyperlinks: HyperlinkSupport,

    /// What the chrome channel (stderr) can do, which decides whether status
    /// regions render and how wide their rows may be.
    terminal: TerminalCapability,

    /// Detected foreground and background colors of the stdout terminal.
    ///
    /// Shared across clones because detection can finish after the printer is
    /// cloned.
    palette: Arc<OnceLock<TerminalPalette>>,

    /// Whether the terminal supports 24-bit RGB color (as opposed to only
    /// 256-color palette entries).
    true_color: bool,

    /// The worker thread handle.
    worker_handle: Arc<Mutex<Option<JoinHandle<()>>>>,

    /// Shared with the background worker to interrupt typewriter sleeps.
    ///
    /// Set by `flush_instant()` before sending the `FlushInstant` command, so
    /// even a currently-running typewriter task wakes up immediately.
    /// Cleared by the worker after processing `FlushInstant`.
    delay_control: Arc<DelayControl>,

    /// The region background prompts are drawn against, when one is open.
    ///
    /// Shared across clones: whoever owns the region sets it once, and every
    /// prompt taken from any handle picks it up.
    prompt_background: Arc<Mutex<Option<DefaultBackground>>>,
}

impl Clone for Printer {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            format: self.format,
            has_tty: self.has_tty,
            chrome: self.chrome,
            output_width: self.output_width,
            hyperlinks: self.hyperlinks,
            terminal: self.terminal,
            palette: self.palette.clone(),
            true_color: self.true_color,
            worker_handle: self.worker_handle.clone(),
            delay_control: self.delay_control.clone(),
            prompt_background: self.prompt_background.clone(),
        }
    }
}

impl Printer {
    /// Create a new printer with the given writers and format.
    pub fn new<O, E>(
        out: O,
        err: E,
        tty: Option<Box<dyn io::Write + Send>>,
        format: OutputFormat,
    ) -> Self
    where
        O: io::Write + Send + 'static,
        E: io::Write + Send + 'static,
    {
        let has_tty = tty.is_some();
        let (tx, rx) = mpsc::channel();
        let delay_control = Arc::new(DelayControl {
            skip: Mutex::new(false),
            wake: Condvar::new(),
            pending_chars: AtomicUsize::new(0),
            max_latency_nanos: AtomicU64::new(0),
            drain_snapshot: AtomicUsize::new(0),
        });

        let handle = {
            let delay_control = delay_control.clone();
            thread::spawn(move || {
                let mut worker = Worker {
                    out: Sink::new(out, format),
                    err: Sink::new(err, format),
                    tty,
                    floors: format.is_pretty().then(Floors::new),
                    rx,
                    delay_control,
                    regions: RegionStack::new(),
                    held: VecDeque::new(),
                };
                worker.run();
            })
        };

        Self {
            tx,
            format,
            has_tty,
            chrome: Chrome::Shown,
            output_width: OutputWidth::Unknown,
            hyperlinks: HyperlinkSupport::NotTerminal,
            terminal: TerminalCapability::default(),
            palette: Arc::new(OnceLock::new()),
            true_color: true,
            worker_handle: Arc::new(Mutex::new(Some(handle))),
            delay_control,
            prompt_background: Arc::new(Mutex::new(None)),
        }
    }

    /// Set the width output is laid out against.
    ///
    /// Consumers use it to lay out content that can't be soft-wrapped, such as
    /// markdown tables, and to pick a line fill the output device renders.
    /// Pass [`OutputWidth::Unknown`] when the output is consumed by a machine
    /// rather than read by a human, so that content keeps its natural width.
    ///
    /// Call before the printer is shared; clones inherit the value.
    #[must_use]
    pub const fn with_output_width(mut self, width: OutputWidth) -> Self {
        self.output_width = width;
        self
    }

    /// The width output is laid out against.
    #[must_use]
    pub const fn output_width(&self) -> OutputWidth {
        self.output_width
    }

    /// Declare whether stdout supports OSC 8 hyperlinks.
    ///
    /// Defaults to [`HyperlinkSupport::NotTerminal`].
    /// The printer does not filter hyperlinks itself; consumers query
    /// [`Self::hyperlink_support`] to decide whether to emit them.
    ///
    /// Call before the printer is shared; clones inherit the value.
    #[must_use]
    pub const fn with_hyperlinks(mut self, support: HyperlinkSupport) -> Self {
        self.hyperlinks = support;
        self
    }

    /// Whether stdout supports OSC 8 hyperlinks.
    #[must_use]
    pub const fn hyperlink_support(&self) -> HyperlinkSupport {
        self.hyperlinks
    }

    /// Record the detected foreground and background colors of the stdout
    /// terminal.
    ///
    /// Renderers use the palette to derive readable colors (such as a reasoning
    /// background tinted from the terminal's background).
    /// Visible to all clones, including clones created before this call.
    /// Only the first call takes effect; subsequent calls are ignored.
    pub fn set_terminal_palette(&self, palette: TerminalPalette) {
        let _ = self.palette.set(palette);
    }

    /// Return the detected foreground and background colors of the stdout
    /// terminal, if known.
    #[must_use]
    pub fn terminal_palette(&self) -> Option<TerminalPalette> {
        self.palette.get().copied()
    }

    /// Set whether the terminal supports 24-bit RGB color.
    ///
    /// Defaults to `true`.
    /// When `false`, renderers that derive an RGB color map it to the nearest
    /// 256-color palette entry.
    ///
    /// Call before sharing the printer; clones inherit the value.
    #[must_use]
    pub const fn with_true_color(mut self, true_color: bool) -> Self {
        self.true_color = true_color;
        self
    }

    /// Return whether the terminal supports 24-bit RGB color.
    #[must_use]
    pub const fn true_color(&self) -> bool {
        self.true_color
    }

    /// Set whether chrome reaches the error stream.
    ///
    /// [`Chrome::Silenced`] discards everything written to that stream
    /// ([`Self::eprint`], [`Self::eprintln`], and [`Self::err_writer`]) and
    /// leaves stdout and the prompt stream alone.
    ///
    /// Call before the printer is shared; clones inherit the value.
    #[must_use]
    pub const fn with_chrome(mut self, chrome: Chrome) -> Self {
        self.chrome = chrome;
        self
    }

    /// Whether chrome that repaints a line in place has any effect.
    ///
    /// False when the chrome channel is silenced, and false under a JSON
    /// format, where a cursor escape is neither a record nor part of one.
    /// Callers use it to skip the work behind a repaint: a status line nobody
    /// receives is a timer ticking for nothing.
    #[must_use]
    pub const fn chrome_repaints(&self) -> bool {
        matches!(self.chrome, Chrome::Shown) && !self.format.is_json()
    }

    /// Whether a task aimed at `target` reaches it.
    const fn accepts(&self, target: PrintTarget) -> bool {
        !matches!((self.chrome, target), (Chrome::Silenced, PrintTarget::Err))
    }

    /// Declare what the chrome channel (stderr) can do.
    ///
    /// Decides whether [`Self::status_region`] renders anything and how wide
    /// its rows may be.
    /// [`Self::terminal`] measures the real terminal; pass an explicit
    /// capability to model one that isn't there.
    ///
    /// Call before the printer is shared; clones inherit the value.
    #[must_use]
    pub const fn with_terminal(mut self, terminal: TerminalCapability) -> Self {
        self.terminal = terminal;
        self
    }

    /// Record whether a tracing layer writes to stderr.
    ///
    /// Live logs on stderr are a persistent stream the printer does not own, so
    /// it cannot guarantee an ephemeral row is erased before they land: status
    /// regions stay off while this is set.
    ///
    /// Call before the printer is shared; clones inherit the value.
    #[must_use]
    pub const fn with_stderr_logging(mut self, active: bool) -> Self {
        self.terminal = self.terminal.with_stderr_logging(active);
        self
    }

    /// The column count of the chrome channel's terminal, when it is known.
    ///
    /// Status-region rows are bounded to it automatically; a client only needs
    /// this to lay out a row it wants cut somewhere other than the tail.
    /// Distinct from [`Self::output_width`], which describes stdout: chrome
    /// keeps rendering on a terminal stderr even when stdout is redirected.
    #[must_use]
    pub const fn chrome_columns(&self) -> Option<u16> {
        self.terminal.columns()
    }

    /// Claim a status region.
    ///
    /// The worker draws the region's row, ticks its elapsed time, and erases it
    /// before any printer-managed write reaches the terminal.
    /// Dropping the returned handle releases the claim and erases the row.
    ///
    /// Returns an inert handle when regions are disabled: silenced chrome, a
    /// non-pretty format, a stderr that isn't a terminal, or live logs on
    /// stderr.
    #[must_use]
    pub fn status_region(&self, style: RegionStyle) -> StatusRegion {
        if !self.regions_render() {
            return StatusRegion::inert();
        }

        let id = next_region_id();
        let buffer = Arc::new(Mutex::new(WindowBuffer::default()));
        let refresh = Arc::new(AtomicBool::new(false));

        self.send(Command::Region(RegionCommand::Claim {
            id,
            style,
            terminal: self.terminal,
            buffer: Arc::clone(&buffer),
            refresh: Arc::clone(&refresh),
        }));

        StatusRegion::new(id, self.tx.clone(), buffer, refresh)
    }

    /// How many window rows a region claimed with `output` would show at the
    /// terminal's current size.
    ///
    /// Zero wherever [`Self::status_region`] hands out an inert handle, when
    /// the terminal's height is unknown, and when the terminal is too short to
    /// fit a row above the status row.
    #[must_use]
    pub fn window_rows(&self, output: OutputLines) -> usize {
        if !self.regions_render() {
            return 0;
        }

        output.rows(self.terminal.live_size().1)
    }

    /// Whether a claimed status region renders at all.
    const fn regions_render(&self) -> bool {
        self.chrome_repaints() && self.terminal.permits_regions(self.format)
    }

    /// Hand the terminal to a writer outside the printer until the returned
    /// guard drops.
    ///
    /// Blocks until the worker has erased any drawn status region, so a caller
    /// handing the terminal to an external `$EDITOR` knows the rows are gone
    /// before the child paints.
    /// For the guard's lifetime the worker also holds back ordinary output,
    /// writing it once the terminal comes back: whoever holds the terminal owns
    /// the cursor, and JP keeps producing while they have it.
    ///
    /// Handovers nest; the terminal comes back when the outermost guard drops.
    #[must_use]
    pub fn suspend_status(&self) -> SuspendGuard {
        self.suspend_regions()
    }

    /// Enqueue a suspension and wait for the worker to apply it.
    fn suspend_regions(&self) -> SuspendGuard {
        let (ack, rx) = mpsc::channel();

        if self
            .tx
            .send(Command::Region(RegionCommand::Suspend { ack }))
            .is_err()
        {
            return SuspendGuard::inert();
        }

        let _ = rx.recv();

        SuspendGuard::new(self.tx.clone())
    }

    /// Create a new printer that writes to the terminal (stdout/stderr).
    ///
    /// If `/dev/tty` (Unix) or `CONOUT$` (Windows) is available, it is opened
    /// for interactive prompt output.
    /// This allows prompts to render on the terminal even when stdout and
    /// stderr are redirected.
    ///
    /// The chrome channel's capabilities are measured here, stderr's tty-ness
    /// and the terminal's width, so status regions know whether they may
    /// render.
    /// Also detects whether stdout is a terminal and whether the environment
    /// indicates OSC 8 hyperlink support.
    #[must_use]
    pub fn terminal(format: OutputFormat) -> Self {
        let tty = open_tty().map(|f| Box::new(f) as Box<dyn io::Write + Send>);
        let hyperlinks = if !io::stdout().is_terminal() {
            HyperlinkSupport::NotTerminal
        } else if osc::supports_hyperlinks(|name| env::var(name).ok()) {
            HyperlinkSupport::Recognized
        } else {
            HyperlinkSupport::Unrecognized
        };

        Self::new(io::stdout(), io::stderr(), tty, format)
            .with_terminal(TerminalCapability::detect())
            .with_hyperlinks(hyperlinks)
    }

    /// Create a new printer that silently discards all output.
    ///
    /// Useful when output should be suppressed entirely, e.g. when tool call
    /// rendering is disabled.
    /// The printer still spawns a background thread, but writes go to
    /// [`io::sink()`].
    #[must_use]
    pub fn sink() -> Self {
        Self::new(io::sink(), io::sink(), None, OutputFormat::Text)
    }

    /// Create a new printer that writes to memory buffers.
    #[must_use]
    pub fn memory(format: OutputFormat) -> (Self, SharedBuffer, SharedBuffer) {
        let out = Arc::new(Mutex::default());
        let err = Arc::new(Mutex::default());

        let out_w = SharedVec(out.clone());
        let err_w = SharedVec(err.clone());

        (Self::new(out_w, err_w, None, format), out, err)
    }

    /// Returns the output format.
    #[must_use]
    pub const fn format(&self) -> OutputFormat {
        self.format
    }

    /// Returns `true` if pretty printing is enabled (ANSI colors, unicode
    /// decorations, syntax highlighting).
    #[must_use]
    pub const fn pretty_printing_enabled(&self) -> bool {
        self.format.is_pretty()
    }
    /// Print content.
    ///
    /// Under [`OutputFormat::Json`] the content becomes one NDJSON record,
    /// `{"message":"..."}\n`; under [`OutputFormat::JsonPretty`] the same
    /// record is indented across several lines.
    pub fn print<P: Printable>(&self, p: P) {
        let mut task = p.into_task();
        if self.format.is_json() {
            task = self.wrap_json(task);
            task.content.push('\n');
        }

        self.send(Command::Print(task));
    }

    /// Print content followed by a newline.
    ///
    /// Under [`OutputFormat::Json`] the content becomes one NDJSON record,
    /// `{"message":"..."}\n`; under [`OutputFormat::JsonPretty`] the same
    /// record is indented across several lines.
    pub fn println<P: Printable>(&self, p: P) {
        let mut task = p.into_task();
        if self.format.is_json() {
            task = self.wrap_json(task);
        }

        task.content.push('\n');
        self.send(Command::Print(task));
    }

    /// Print pre-formatted content followed by a newline, without JSON
    /// wrapping.
    pub fn println_raw<P: Printable>(&self, p: P) {
        let mut task = p.into_task();
        task.content.push('\n');
        self.send(Command::Print(task));
    }

    /// Print a fragment of chrome, with no trailing newline in text formats.
    ///
    /// In JSON mode the fragment becomes a whole record, as it does on stdout:
    /// `2>&1 | jq` has to parse everything it is given, so a fragment a
    /// consumer does not care about is one they filter out, not one that breaks
    /// the stream.
    /// Under [`OutputFormat::Json`] that record is a single NDJSON line; under
    /// [`OutputFormat::JsonPretty`] it is indented across several lines.
    pub fn eprint<P: Printable>(&self, p: P) {
        let mut task = p.into_task();
        if self.format.is_json() {
            task = self.wrap_json(task);
            task.content.push('\n');
        }

        task.target = PrintTarget::Err;
        self.send(Command::Print(task));
    }

    /// Print a line of chrome.
    ///
    /// Under [`OutputFormat::Json`] the content becomes one NDJSON record,
    /// `{"message":"..."}\n`; under [`OutputFormat::JsonPretty`] the same
    /// record is indented across several lines.
    /// Both streams carry the same record shape, so a merged `2>&1` stream
    /// holds one kind of record.
    pub fn eprintln<P: Printable>(&self, p: P) {
        let mut task = p.into_task();
        if self.format.is_json() {
            task = self.wrap_json(task);
        }

        task.content.push('\n');
        task.target = PrintTarget::Err;
        self.send(Command::Print(task));
    }

    /// Print a line reporting an error to the error stream.
    ///
    /// An error is not chrome: it reaches stderr whether or not the chrome
    /// channel is silenced.
    /// Under [`OutputFormat::Json`] it becomes one `{"message":"..."}` record,
    /// the same shape [`Self::eprintln`] writes.
    pub fn error_println<P: Printable>(&self, p: P) {
        let mut task = p.into_task();
        if self.format.is_json() {
            task = self.wrap_json(task);
        }

        self.send_error(task);
    }

    /// Print a pre-formatted line reporting an error, without JSON wrapping.
    ///
    /// For an error that is already a JSON record of its own.
    /// Like [`Self::error_println`], it reaches stderr whether or not the
    /// chrome channel is silenced.
    pub fn error_println_raw<P: Printable>(&self, p: P) {
        self.send_error(p.into_task());
    }

    /// Send an error line to stderr, past the chrome filter.
    fn send_error(&self, mut task: PrintTask) {
        task.content.push('\n');
        task.target = PrintTarget::Err;

        self.track_pending(&task);
        if let Err(command) = self.tx.send(Command::Print(task)) {
            error!(?command, "Failed to send command");
        }
    }

    /// Wrap a print task's content in an NDJSON envelope.
    ///
    /// ANSI escapes are stripped before serialization.
    /// This must happen here rather than in the worker because `serde_json`
    /// would encode ESC bytes as `\u001b`, making them invisible to the
    /// worker's `strip_ansi_escapes` pass.
    fn wrap_json(&self, mut task: PrintTask) -> PrintTask {
        let stripped = strip_ansi_escapes::strip_str(&task.content);
        let msg = stripped.trim_end_matches('\n');
        let json = serde_json::json!({ "message": msg });

        task.content = if self.format.is_json_pretty() {
            serde_json::to_string_pretty(&json).unwrap_or_else(|_| json.to_string())
        } else {
            serde_json::to_string(&json).unwrap_or_else(|_| json.to_string())
        };

        task
    }

    /// Get a writer that prints to the `err` stream.
    #[must_use]
    pub const fn err_writer(&self) -> PrinterWriter<'_> {
        PrinterWriter {
            printer: self,
            target: PrintTarget::Err,
            origin: PrintOrigin::Content,
        }
    }

    /// The stream interactive prompts render on.
    ///
    /// The TTY (`/dev/tty`) when one is available, so a prompt reaches the user
    /// through any redirection, falling back to `out` so it always renders
    /// somewhere visible.
    const fn prompt_target(&self) -> PrintTarget {
        if self.has_tty {
            PrintTarget::Tty
        } else {
            PrintTarget::Out
        }
    }

    /// Hand the terminal to a widget, and take it back when the guard drops.
    ///
    /// Blocks until the worker has drained every queued task and erased any
    /// drawn region, so the terminal is quiet and clean before the widget
    /// paints.
    ///
    /// A widget is the one writer the printer does not serialize: it puts the
    /// terminal in raw mode and moves the cursor directly, on the calling
    /// thread, while the worker runs on its own.
    /// Anything left in the queue therefore lands on a terminal the widget has
    /// already reconfigured, where a `\n` no longer carries a carriage return
    /// and every row after it steps to the right.
    /// Typewriter delays are skipped rather than waited out: nobody answering a
    /// question wants to watch the text before it type itself out first.
    fn begin_prompt_session(&self) -> SuspendGuard {
        self.flush_instant();
        self.suspend_regions()
    }

    /// Get a writer for interactive prompt output.
    ///
    /// Prefers the TTY (`/dev/tty`) if available, falling back to `out`.
    /// This ensures prompts always render somewhere visible.
    ///
    /// Acquisition blocks until the printer is idle and any status region is
    /// erased, and no region redraws until the writer drops: a prompt session
    /// is a run of small writes with the widget owning the cursor in between,
    /// and anything landing between them corrupts it.
    ///
    /// Writes carry whatever background [`Self::set_prompt_background`] last
    /// named.
    #[must_use]
    pub fn prompt_writer(&self) -> PromptWriter<'_> {
        let writer = PrinterWriter {
            printer: self,
            target: self.prompt_target(),
            origin: PrintOrigin::Widget,
        };
        let suspension = self.begin_prompt_session();

        PromptWriter {
            writer: Canvas::new(writer, self.prompt_background.lock().as_ref()),
            _suspension: suspension,
            _trace: PromptTrace::open(),
        }
    }

    /// Draw prompts against `background` until it is replaced.
    ///
    /// `None` while no shaded region is open, which is the common case.
    /// A prompt drawn inside one is a visual row like any other and shows the
    /// same background to the right edge (RFD 095).
    /// Every prompt the printer hands out picks this up, so no prompt site
    /// takes a background as an argument.
    pub fn set_prompt_background(&self, background: Option<DefaultBackground>) {
        *self.prompt_background.lock() = background;
    }

    /// Print a line on the prompt stream.
    ///
    /// For the context a question needs to be answerable: the identity of a
    /// binary awaiting approval, the details of a conversation about to be
    /// removed.
    /// Such a line travels with its question rather than as chrome, so
    /// silencing chrome cannot leave a run blocking on a question whose subject
    /// it withheld.
    ///
    /// The content is written as-is under every output format: a prompt is not
    /// data, so it is never wrapped in a JSON envelope.
    pub fn prompt_println<P: Printable>(&self, p: P) {
        let mut task = p.into_task();
        task.content.push('\n');
        task.target = self.prompt_target();
        task.origin = PrintOrigin::Prompt;
        self.send(Command::Print(task));
    }

    /// Print a line of chrome that must not wait for a prompt session.
    ///
    /// The same stream and the same record shape as [`Self::eprintln`], so
    /// `--quiet` silences it and `2>` captures it, but the line belongs to the
    /// prompt session and lands while a widget still owns the terminal rather
    /// than queueing behind it.
    /// For a notice about the question itself: held back, it arrives once the
    /// question it explains is already answered.
    ///
    /// The caller owns the timing.
    /// This bypasses the wait that keeps ordinary output off a screen someone
    /// else is drawing on, so it is safe only when the widget has left the
    /// terminal in cooked mode: between two of its frames, not during one.
    pub fn prompt_eprintln<P: Printable>(&self, p: P) {
        let mut task = p.into_task();
        if self.format.is_json() {
            task = self.wrap_json(task);
        }

        task.content.push('\n');
        task.target = PrintTarget::Err;
        task.origin = PrintOrigin::Prompt;
        self.send(Command::Print(task));
    }

    /// Get an **owned** writer for interactive prompt output.
    ///
    /// Like [`Self::prompt_writer`] it targets the TTY (`/dev/tty`) when
    /// available, falling back to `out`.
    /// Unlike `prompt_writer`, the returned writer owns a clone of the
    /// printer's command channel, so it is `'static` and `Send` and can be
    /// handed to components that need to own their output stream (e.g. a line
    /// editor).
    /// Writes still flow through the printer's serialized worker, so they stay
    /// ordered with the printer's other output.
    #[must_use]
    pub fn owned_prompt_writer(&self) -> Box<dyn io::Write + Send> {
        let writer = OwnedPrinterWriter {
            tx: self.tx.clone(),
            target: self.prompt_target(),
        };
        let suspension = self.begin_prompt_session();

        Box::new(OwnedPromptWriter {
            writer: Canvas::new(writer, self.prompt_background.lock().as_ref()),
            _suspension: suspension,
            _trace: PromptTrace::open(),
        })
    }

    /// Configure the bounded-latency controller's budget.
    ///
    /// When `max_latency` is non-zero, the worker shrinks the per-character
    /// typewriter delay below the cap supplied by each `Print` task as the
    /// queue of pending characters grows, keeping printed output within
    /// `max_latency` of what the source has already emitted.
    /// Passing `Duration::ZERO` (the default) disables the controller and
    /// restores the static per-character delay behavior.
    pub fn set_max_latency(&self, max_latency: Duration) {
        let nanos = u64::try_from(max_latency.as_nanos()).unwrap_or(u64::MAX);
        self.delay_control
            .max_latency_nanos
            .store(nanos, Ordering::Relaxed);
    }

    /// Filter text bound for a terminal under `mode` from now on.
    ///
    /// Under a pretty format, every task except a widget's own drawing passes
    /// an [`OutputFloor`] on its way out: it keeps the escape sequences JP's
    /// output is made of and drops the rest the way `mode` says.
    /// Tasks already queued are filtered under the mode they were queued under.
    /// Defaults to [`SanitizeMode::Strip`].
    pub fn set_sanitize_mode(&self, mode: SanitizeMode) {
        self.send(Command::Sanitize(mode));
    }

    /// Signal that the current typewriter producer is done emitting.
    ///
    /// Captures the current pending-character count as a floor on the
    /// controller's denominator so the per-character delay never grows back up
    /// as the queue drains.
    /// Any subsequent typewriter `Print` task clears the snapshot, returning
    /// the controller to live mode.
    ///
    /// No-op when no typewriter content is pending or when the controller is
    /// disabled.
    pub fn mark_typewriter_drained(&self) {
        let pending = self.delay_control.pending_chars.load(Ordering::Relaxed);
        if pending > 0 {
            self.delay_control
                .drain_snapshot
                .store(pending, Ordering::Relaxed);
        }
    }

    /// Track typewriter-visible characters before enqueueing a task.
    ///
    /// Increments the pending counter by the visible-character count of the
    /// task's content, and clears any drain snapshot so the bounded-latency
    /// controller treats the producer as active again.
    /// No-op for non-typewriter tasks.
    fn track_pending(&self, task: &PrintTask) {
        if !matches!(task.mode, PrintMode::Typewriter(_)) {
            return;
        }

        let count = VisibleCharsIterator::new(&task.content)
            .filter(|&(_, visible)| visible)
            .count();
        if count == 0 {
            return;
        }

        self.delay_control
            .pending_chars
            .fetch_add(count, Ordering::Relaxed);
        self.delay_control
            .drain_snapshot
            .store(0, Ordering::Relaxed);
    }

    /// Block until all currently queued print tasks are finished.
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Command::Flush(tx)).is_ok() {
            let _ = rx.recv();
        }
    }

    /// Flush all pending print tasks instantly, ignoring typewriter delays.
    ///
    /// Drains queued `Print` commands and writes their content immediately,
    /// then blocks until complete.
    /// Useful before showing interactive prompts (e.g., interrupt menus) to
    /// ensure all buffered output is visible without typewriter lag.
    pub fn flush_instant(&self) {
        // Set the flag and wake the worker so a currently-running
        // typewriter sleep returns immediately. The worker clears
        // the flag after draining.
        {
            *self.delay_control.skip.lock() = true;
        }
        self.delay_control.wake.notify_all();

        let (tx, rx) = mpsc::channel();
        if self.tx.send(Command::FlushInstant(tx)).is_ok() {
            let _ = rx.recv();
        }
    }

    /// Stop the background thread and wait for it to finish.
    pub fn shutdown(&self) {
        drop(self.tx.send(Command::Shutdown));
        let mut guard = self.worker_handle.lock();
        if let Some(handle) = guard.take() {
            drop(handle.join());
        }
    }

    /// Send a command to the background thread, printing an error if it fails.
    ///
    /// `Print` commands carrying typewriter mode also update the pending-
    /// character counter so the bounded-latency controller has the queue depth
    /// it needs.
    fn send(&self, command: Command) {
        if let Command::Print(task) = &command {
            if !self.accepts(task.target) {
                return;
            }

            self.track_pending(task);
        }

        if let Err(command) = self.tx.send(command) {
            error!(?command, "Failed to send command");
        }
    }
}

/// Stderr-only view over a [`Printer`].
///
/// Chrome renderers (tool call UI, progress, status indicators) write
/// exclusively to the error stream.
/// Handing them an `ErrChannel` rather than the full [`Printer`] turns that
/// convention into a compile-time guarantee: there is no path from here to
/// stdout.
#[derive(Debug, Clone)]
pub struct ErrChannel {
    /// The underlying printer, exposed only through its error stream.
    printer: Arc<Printer>,
}

impl ErrChannel {
    /// Wrap a printer, exposing only its error (stderr) stream.
    #[must_use]
    pub const fn new(printer: Arc<Printer>) -> Self {
        Self { printer }
    }

    /// A writer over the error (stderr) stream.
    #[must_use]
    pub fn writer(&self) -> PrinterWriter<'_> {
        self.printer.err_writer()
    }

    /// Whether pretty printing (ANSI colors, unicode, highlighting) is enabled.
    #[must_use]
    pub fn pretty_printing_enabled(&self) -> bool {
        self.printer.pretty_printing_enabled()
    }

    /// Return the detected terminal palette, if known.
    ///
    /// See [`Printer::terminal_palette`].
    #[must_use]
    pub fn terminal_palette(&self) -> Option<TerminalPalette> {
        self.printer.terminal_palette()
    }

    /// Block until all currently queued print tasks are finished.
    pub fn flush(&self) {
        self.printer.flush();
    }

    /// Claim a status region on the chrome channel.
    ///
    /// The chrome-facing counterpart of [`Printer::status_region`], so a
    /// renderer that must not reach stdout can still own ephemeral rows.
    #[must_use]
    pub fn status_region(&self, style: RegionStyle) -> StatusRegion {
        self.printer.status_region(style)
    }
}

/// A writer wrapper for [`Printer`] that implements [`fmt::Write`].
#[derive(Debug, Clone, Copy)]
pub struct PrinterWriter<'a> {
    /// The printer to write to.
    printer: &'a Printer,

    /// The target output stream.
    target: PrintTarget,

    /// Who the writes belong to.
    origin: PrintOrigin,
}

impl fmt::Write for PrinterWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        // Writes reach the worker without passing `Printer::send`, so the
        // chrome policy is applied here too. Discarding reports success, as
        // writing to `io::sink()` does.
        if !self.printer.accepts(self.target) {
            return Ok(());
        }

        let task = PrintTask {
            content: s.to_owned(),
            mode: PrintMode::Instant,
            target: self.target,
            origin: self.origin,
        };

        self.printer
            .tx
            .send(Command::Print(task))
            .map_err(|_| fmt::Error)?;

        Ok(())
    }
}

impl io::Write for PrinterWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let s = str::from_utf8(buf).map_err(io::Error::other)?;

        self.write_str(s)
            .map_err(io::Error::other)
            .map(|()| s.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let (tx, rx) = mpsc::channel();
        self.printer
            .tx
            .send(Command::Flush(tx))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "printer shutdown"))?;

        rx.recv()
            .map_err(|_| io::Error::other("failed to receive flush signal"))
    }
}

/// Records one prompt session's lifetime on the `prompt` tracing target.
///
/// A prompt writer is held for exactly as long as a widget owns the terminal,
/// so its acquisition and drop bracket the wait.
/// The pair of events tells a reader of the trace how much of a run was spent
/// waiting on the user rather than on itself, which is otherwise invisible: a
/// widget writes to the terminal, never to the log.
///
/// Neither event records what was asked or answered.
/// The reply can be a secret, and the caller already records whatever it does
/// with it.
#[derive(Debug)]
struct PromptTrace {
    /// When the widget took the terminal.
    opened: Instant,
}

impl PromptTrace {
    /// Note that a widget has taken the terminal.
    fn open() -> Self {
        debug!(target: "prompt", "Prompt opened.");

        Self {
            opened: Instant::now(),
        }
    }
}

impl Drop for PromptTrace {
    fn drop(&mut self) {
        debug!(
            target: "prompt",
            waited_ms = %self.opened.elapsed().as_millis(),
            "Prompt closed."
        );
    }
}

/// A prompt's writes, shaded with the open region background if there is one.
///
/// A prompt drawn inside a shaded region shows that region's background like
/// every other row (RFD 095).
/// A widget owns its own cursor: it rewrites its line with `\r\x1b[K` on each
/// keystroke, and that erase fills with whatever background is active.
/// [`ShadedWriter`] is what keeps the fill right across the widget's own
/// escapes, including the resets it emits mid-line.
enum Canvas<W: fmt::Write> {
    /// No region is open; writes pass straight through.
    Plain(W),

    /// Writes are shaded with the open region's background.
    Shaded(Box<ShadedWriter<W>>),
}

impl<W: fmt::Write> Canvas<W> {
    /// Wrap `writer`, shading it when a region is open.
    fn new(writer: W, background: Option<&DefaultBackground>) -> Self {
        match background {
            Some(background) => Self::Shaded(Box::new(ShadedWriter::new(writer, background))),
            None => Self::Plain(writer),
        }
    }

    /// The writer underneath the shading.
    ///
    /// Reached for the operations [`Write`] cannot express, of which flushing
    /// is the only one here.
    fn get_mut(&mut self) -> &mut W {
        match self {
            Self::Plain(writer) => writer,
            Self::Shaded(writer) => writer.get_mut(),
        }
    }

    /// Close the background, if one was opened.
    ///
    /// Called from the prompt writer's `Drop` rather than at the end of each
    /// prompt: a prompt can end by cancellation or by an error, and a
    /// background left open paints everything printed after it.
    fn finish(&mut self) {
        if let Self::Shaded(writer) = self {
            let _err = writer.finish();
        }
    }
}

impl<W: fmt::Write> fmt::Write for Canvas<W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        match self {
            Self::Plain(writer) => writer.write_str(s),
            Self::Shaded(writer) => writer.write_str(s),
        }
    }
}

/// A writer for interactive prompt output.
///
/// From acquisition until it drops, status rows stay erased, ordinary output is
/// held back, and no redraw lands between the widget's own writes.
/// Writes carry the open region background, when there is one.
/// Returned by [`Printer::prompt_writer`].
pub struct PromptWriter<'a> {
    /// The underlying writer, targeting the TTY or `out`, shaded when a region
    /// is open.
    writer: Canvas<PrinterWriter<'a>>,

    /// Keeps status rows erased and ordinary output held back until it drops.
    _suspension: SuspendGuard,

    /// Records the session's lifetime for the trace log.
    _trace: PromptTrace,
}

impl Drop for PromptWriter<'_> {
    fn drop(&mut self) {
        self.writer.finish();
    }
}

impl fmt::Write for PromptWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.writer.write_str(s)
    }
}

impl io::Write for PromptWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let s = str::from_utf8(buf).map_err(io::Error::other)?;
        self.writer.write_str(s).map_err(io::Error::other)?;
        Ok(s.len())
    }

    /// A widget flushes before it reads a key, and on this path a flush is a
    /// barrier rather than a buffer drain: it blocks until the printer's worker
    /// has written everything queued ahead of it.
    fn flush(&mut self) -> io::Result<()> {
        io::Write::flush(self.writer.get_mut())
    }
}

/// An owned channel into one of the [`Printer`]'s streams.
///
/// Owns a clone of the printer's command channel, so it is `'static` and
/// `Send`; writes flow through the printer's serialized worker just like
/// [`PrinterWriter`].
struct OwnedPrinterWriter {
    /// Clone of the printer's command channel.
    tx: Sender<Command>,

    /// The target output stream.
    target: PrintTarget,
}

impl fmt::Write for OwnedPrinterWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let task = PrintTask {
            content: s.to_owned(),
            mode: PrintMode::Instant,
            target: self.target,
            origin: PrintOrigin::Widget,
        };
        self.tx.send(Command::Print(task)).map_err(|_| fmt::Error)
    }
}

impl io::Write for OwnedPrinterWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let s = str::from_utf8(buf).map_err(io::Error::other)?;
        self.write_str(s).map_err(io::Error::other)?;
        Ok(s.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(Command::Flush(tx))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "printer shutdown"))?;
        rx.recv()
            .map_err(|_| io::Error::other("failed to receive flush signal"))
    }
}

/// A writer for interactive prompt output that owns its stream.
///
/// From acquisition until it drops, status rows stay erased, ordinary output is
/// held back, and no redraw lands between the widget's own writes.
/// Writes carry the open region background, when there is one.
/// Returned (boxed) by [`Printer::owned_prompt_writer`] for a component that
/// needs a `'static` stream of its own.
struct OwnedPromptWriter {
    /// The underlying channel, shaded when a region is open.
    writer: Canvas<OwnedPrinterWriter>,

    /// Keeps status rows erased and ordinary output held back until it drops.
    _suspension: SuspendGuard,

    /// Records the session's lifetime for the trace log.
    _trace: PromptTrace,
}

impl Drop for OwnedPromptWriter {
    fn drop(&mut self) {
        self.writer.finish();
    }
}

impl io::Write for OwnedPromptWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let s = str::from_utf8(buf).map_err(io::Error::other)?;
        self.writer.write_str(s).map_err(io::Error::other)?;
        Ok(s.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        io::Write::flush(self.writer.get_mut())
    }
}

/// The worker thread that processes print tasks.
struct Worker<O, E> {
    /// The `out` writer; strips ANSI escapes for non-pretty formats.
    out: Sink<O>,

    /// The `err` writer; strips ANSI escapes for non-pretty formats.
    err: Sink<E>,

    /// The TTY writer for interactive prompts (`/dev/tty`).
    tty: Option<Box<dyn io::Write + Send>>,

    /// What each stream's text is filtered to on its way out, or `None` for a
    /// format that is not pretty, whose sinks strip every escape sequence.
    floors: Option<Floors>,

    /// The receiver for print commands.
    rx: Receiver<Command>,

    /// Shared with the [`Printer`] to interrupt typewriter sleeps.
    delay_control: Arc<DelayControl>,

    /// The claimed status regions and the rows currently painted for them.
    regions: RegionStack,

    /// Ordinary output produced while the terminal is handed to someone else.
    ///
    /// Written, in the order it was produced, once the terminal comes back.
    held: VecDeque<PrintTask>,
}

impl<O: io::Write, E: io::Write> Worker<O, E> {
    /// Run the worker thread.
    ///
    /// Blocks on the command channel while no region is claimed, and wakes on
    /// the active region's tick interval while one is.
    /// Any drawn region is erased before the loop exits, whether it ends on a
    /// `Shutdown` or on a disconnected channel.
    fn run(&mut self) {
        loop {
            let cmd = match self.regions.tick_after() {
                Some(timeout) => match self.rx.recv_timeout(timeout) {
                    Ok(cmd) => cmd,
                    Err(RecvTimeoutError::Timeout) => {
                        self.regions.redraw(&mut self.err);
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => match self.rx.recv() {
                    Ok(cmd) => cmd,
                    Err(_) => break,
                },
            };

            match cmd {
                Command::Print(task) => {
                    if let Some(task) = self.admit(task) {
                        self.process_task(&task);
                    }
                }
                Command::Region(cmd) => {
                    let resuming = matches!(cmd, RegionCommand::Resume);
                    self.regions.apply(cmd, &mut self.err);
                    if resuming {
                        self.release_held();
                    }
                }
                Command::Flush(tx) => {
                    // We don't need to do anything specific to flush out/err
                    // because we flush after every write in `process_task`. We
                    // just need to signal that we processed all messages prior
                    // to this one.
                    let _ = tx.send(());
                }
                Command::FlushInstant(tx) => {
                    self.drain_instant();
                    *self.delay_control.skip.lock() = false;
                    let _ = tx.send(());
                }
                Command::Sanitize(mode) => self.set_sanitize_mode(mode),
                Command::Shutdown => break,
            }
        }

        // A run can end with a widget still holding the terminal: a `Ctrl+C`
        // at a prompt, an error unwinding past one. Nothing is going to give it
        // back, and what is held is the answer the user asked for, so it goes
        // out anyway: a last frame the widget left untidy is a smaller loss
        // than the output.
        self.drain_held();
        self.regions.erase(&mut self.err);
        self.finish_floors();
    }

    /// Close what each stream's floor left open: styling still in effect would
    /// color whatever the terminal shows after JP exits.
    fn finish_floors(&mut self) {
        let Some(floors) = &mut self.floors else {
            return;
        };

        for target in [PrintTarget::Out, PrintTarget::Err, PrintTarget::Tty] {
            let tail = floors.get(target).finish();
            if tail.is_empty() {
                continue;
            }

            let writer: &mut dyn io::Write = match target {
                PrintTarget::Out => &mut self.out,
                PrintTarget::Err => &mut self.err,
                PrintTarget::Tty => match self.tty.as_mut() {
                    Some(tty) => tty.as_mut(),
                    None => continue,
                },
            };

            let _err = writer.write_all(tail.as_bytes());
            let _err = writer.flush();
        }
    }

    /// Decide whether `task` may be written now, holding it back if not.
    ///
    /// Only the prompt session's own writes reach a terminal someone else owns;
    /// everything else waits for it to come back.
    fn admit(&mut self, task: PrintTask) -> Option<PrintTask> {
        if !self.regions.is_suspended() || task.origin != PrintOrigin::Content {
            return Some(task);
        }

        self.held.push_back(task);
        None
    }

    /// Write everything held back, now that the terminal has come back.
    ///
    /// A no-op while it is still away, so the inner close of a nested handover
    /// releases nothing.
    fn release_held(&mut self) {
        if self.regions.is_suspended() {
            return;
        }

        self.drain_held();
    }

    /// Write everything held back, in the order it was produced.
    fn drain_held(&mut self) {
        while let Some(task) = self.held.pop_front() {
            self.process_task(&task);
        }
    }

    /// Drain all pending commands, printing instantly.
    ///
    /// Processes queued `Print` tasks as `Instant` (ignoring typewriter
    /// delays).
    /// Honors `Flush` (signals the sender) and `Shutdown` (stops the worker) if
    /// encountered during the drain.
    fn drain_instant(&mut self) {
        while let Ok(cmd) = self.rx.try_recv() {
            match cmd {
                Command::Print(task) => {
                    if let Some(task) = self.admit(task) {
                        self.process_task_instant(&task);
                    }
                }
                Command::Region(cmd) => {
                    let resuming = matches!(cmd, RegionCommand::Resume);
                    self.regions.apply(cmd, &mut self.err);
                    if resuming {
                        self.release_held();
                    }
                }
                Command::Flush(tx) => {
                    let _ = tx.send(());
                }
                Command::FlushInstant(tx) => {
                    // Nested FlushInstant: we're already draining, just signal.
                    let _ = tx.send(());
                }
                Command::Sanitize(mode) => self.set_sanitize_mode(mode),
                Command::Shutdown => break,
            }
        }
    }

    /// Filter everything printed from now on under `mode`.
    fn set_sanitize_mode(&mut self, mode: SanitizeMode) {
        if let Some(floors) = &mut self.floors {
            floors.set_mode(mode);
        }
    }

    /// `task`'s content as its stream may receive it.
    ///
    /// A widget's own drawing goes out as written: it moves the cursor and
    /// switches terminal modes on purpose.
    fn shown<'t>(&mut self, task: &'t PrintTask) -> Cow<'t, str> {
        match &mut self.floors {
            Some(floors) if task.origin != PrintOrigin::Widget => {
                Cow::Owned(floors.get(task.target).filter(&task.content))
            }
            _ => Cow::Borrowed(&task.content),
        }
    }

    /// Release the pending-counter share of the visible characters filtering
    /// took out of a typewriter task.
    ///
    /// The counter was raised by what the task carried when it was queued, and
    /// writing it releases only what is written.
    fn release_filtered(&self, task: &PrintTask, content: &str) {
        if !matches!(task.mode, PrintMode::Typewriter(_)) {
            return;
        }

        let removed = visible_char_count(&task.content).saturating_sub(visible_char_count(content));
        release_pending(&self.delay_control, removed);
    }

    /// Process a print task instantly, ignoring typewriter delays.
    fn process_task_instant(&mut self, task: &PrintTask) {
        if task.content.is_empty() {
            return;
        }

        let content = self.shown(task);
        self.release_filtered(task, &content);
        if content.is_empty() {
            return;
        }

        self.regions.erase(&mut self.err);
        if self.write_task_instant(task, &content) {
            self.regions.set_content_open(!content.ends_with('\n'));
        }
        self.regions.redraw(&mut self.err);
    }

    /// Write `content`, what is shown of a print task, in one shot.
    ///
    /// Returns whether the content reached a stream, which is what decides
    /// where the cursor now sits.
    fn write_task_instant(&mut self, task: &PrintTask, content: &str) -> bool {
        let writer: &mut dyn io::Write = match task.target {
            PrintTarget::Out => &mut self.out,
            PrintTarget::Err => &mut self.err,
            PrintTarget::Tty => match self.tty.as_mut() {
                Some(w) => w.as_mut(),
                None => return false,
            },
        };

        let _err = writer.write_all(content.as_bytes());
        let _err = writer.flush();

        // A typewriter task drained instantly still contributed to the
        // pending counter at enqueue time; release its share now so the
        // bounded-latency controller doesn't stay biased toward an empty
        // queue.
        if matches!(task.mode, PrintMode::Typewriter(_)) {
            let count = visible_char_count(content);
            release_pending(&self.delay_control, count);
        }

        true
    }

    /// Process a single print task.
    ///
    /// Any drawn region is erased before the content lands and redrawn once it
    /// has, so a stale row can never sit above output.
    /// Empty-content tasks write nothing and leave the region alone.
    ///
    /// Content that stops part-way along a row holds the redraw off until a
    /// later task finishes the line: a region painted there would erase it.
    fn process_task(&mut self, task: &PrintTask) {
        if task.content.is_empty() {
            return;
        }

        let content = self.shown(task);
        self.release_filtered(task, &content);
        if content.is_empty() {
            return;
        }

        self.regions.erase(&mut self.err);
        if self.write_task(task, &content) {
            self.regions.set_content_open(!content.ends_with('\n'));
        }
        self.regions.redraw(&mut self.err);
    }

    /// Write `content`, what is shown of a print task, honoring the task's
    /// typewriter pacing.
    ///
    /// Returns whether the content reached a stream, which is what decides
    /// where the cursor now sits.
    fn write_task(&mut self, task: &PrintTask, content: &str) -> bool {
        let PrintTask { mode, target, .. } = task;

        let writer: &mut dyn io::Write = match target {
            PrintTarget::Out => &mut self.out,
            PrintTarget::Err => &mut self.err,
            PrintTarget::Tty => match self.tty.as_mut() {
                Some(w) => w.as_mut(),
                None => return false,
            },
        };

        match mode {
            PrintMode::Instant => {
                let _err = write!(writer, "{content}");
                let _err = writer.flush();
            }
            PrintMode::Typewriter(delay) => {
                if delay.is_zero() || *self.delay_control.skip.lock() {
                    let _err = write!(writer, "{content}");
                    let _err = writer.flush();
                    // The whole content was emitted in one shot; release
                    // its visible-char share from the pending counter.
                    let count = visible_char_count(content);
                    release_pending(&self.delay_control, count);
                    return true;
                }

                // Accumulate per-character delays into batches before
                // blocking. The bounded-latency controller can request
                // delays well below the OS scheduler's tick (notably
                // ~15.6ms on Windows), and a sub-tick sleep still costs
                // a full tick of wall clock. Without batching, a burst
                // of 200 chars at 1ms each takes ~3.1s on Windows
                // instead of the 200ms the controller asked for,
                // silently violating the configured `max_latency`.
                let mut credit = Duration::ZERO;
                for (c, visible) in VisibleCharsIterator::new(content) {
                    let _err = write!(writer, "{c}");
                    let _err = writer.flush();

                    if !visible {
                        continue;
                    }

                    let effective = self.delay_control.effective_delay(*delay);
                    credit = credit.saturating_add(effective);

                    if credit >= SLEEP_GRANULARITY {
                        let mut skip = self.delay_control.skip.lock();
                        if !*skip {
                            // Interruptible sleep: returns early if
                            // flush_instant() notifies the condvar.
                            self.delay_control.wake.wait_for(&mut skip, credit);
                        }
                        drop(skip);
                        credit = Duration::ZERO;
                    }

                    release_pending(&self.delay_control, 1);
                }
            }
        }

        true
    }
}

/// One [`OutputFloor`] per stream, so a sequence one task leaves unfinished is
/// completed by the next task on its own stream rather than on another.
struct Floors {
    /// Filters `out`.
    out: OutputFloor,

    /// Filters `err`.
    err: OutputFloor,

    /// Filters the TTY.
    tty: OutputFloor,
}

impl Floors {
    /// Floors that strip what they drop, until told otherwise.
    fn new() -> Self {
        Self {
            out: OutputFloor::new(SanitizeMode::Strip),
            err: OutputFloor::new(SanitizeMode::Strip),
            tty: OutputFloor::new(SanitizeMode::Strip),
        }
    }

    /// Filter every stream under `mode` from now on.
    fn set_mode(&mut self, mode: SanitizeMode) {
        self.out.set_mode(mode);
        self.err.set_mode(mode);
        self.tty.set_mode(mode);
    }

    /// The floor for `target`.
    const fn get(&mut self, target: PrintTarget) -> &mut OutputFloor {
        match target {
            PrintTarget::Out => &mut self.out,
            PrintTarget::Err => &mut self.err,
            PrintTarget::Tty => &mut self.tty,
        }
    }
}

/// A per-stream output sink.
///
/// Wraps the underlying writer, stripping ANSI escape sequences for non-pretty
/// formats and passing bytes through untouched for pretty output.
/// Each stream owns its own sink so escape-sequence state never bleeds between
/// `out` and `err`.
enum Sink<W> {
    /// Pass bytes through unchanged; pretty formats keep their ANSI.
    Raw(W),

    /// Strip ANSI escape sequences before writing.
    Strip(Box<AnsiStripper<W>>),
}

impl<W: io::Write> Sink<W> {
    /// Build a sink for `inner`, stripping ANSI unless `format` is pretty.
    fn new(inner: W, format: OutputFormat) -> Self {
        if format.is_pretty() {
            Self::Raw(inner)
        } else {
            Self::Strip(Box::new(AnsiStripper::new(inner)))
        }
    }
}

impl<W: io::Write> io::Write for Sink<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Raw(writer) => writer.write(buf),
            Self::Strip(writer) => writer.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Raw(writer) => writer.flush(),
            Self::Strip(writer) => writer.flush(),
        }
    }
}

/// A shared buffer that can be written to.
struct SharedVec(SharedBuffer);

impl Write for SharedVec {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.lock().write_str(s)
    }
}

impl io::Write for SharedVec {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .write_str(String::from_utf8_lossy(buf).as_ref())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid UTF-8"))?;

        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The output format controls how content is rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputFormat {
    /// Plain text.
    /// No ANSI colors, no unicode decorations.
    #[default]
    Text,

    /// Pretty text.
    /// ANSI colors, unicode decorations, syntax highlighting.
    TextPretty,

    /// Compact JSON.
    /// Each print call becomes an NDJSON line.
    Json,

    /// Pretty-printed JSON.
    /// Indented, but no ANSI colors.
    JsonPretty,
}

impl OutputFormat {
    /// Whether this format uses ANSI colors and unicode decorations.
    #[must_use]
    pub const fn is_pretty(self) -> bool {
        matches!(self, Self::TextPretty)
    }

    /// Whether this format produces JSON output.
    #[must_use]
    pub const fn is_json(self) -> bool {
        matches!(self, Self::Json | Self::JsonPretty)
    }

    /// Whether JSON output should be indented.
    #[must_use]
    pub const fn is_json_pretty(self) -> bool {
        matches!(self, Self::JsonPretty)
    }
}

/// The mode of printing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrintMode {
    /// Print instantly.
    Instant,

    /// Print with a typewriter effect.
    Typewriter(Duration),
}

/// The target output stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrintTarget {
    /// Output stream (stdout): assistant responses, structured data.
    Out,

    /// Error stream (stderr): chrome, progress, status.
    Err,

    /// TTY stream (`/dev/tty`): interactive prompts.
    ///
    /// Bypasses stdout/stderr redirections so prompts always render on the
    /// terminal.
    /// Content is always written with ANSI escapes intact (never stripped) and
    /// is never JSON-wrapped.
    Tty,
}

/// Who a print task belongs to.
///
/// While the terminal is handed to a widget, ordinary output waits and a prompt
/// session's writes go straight through: the widget is drawing the screen the
/// user is answering on, and content landing in the middle of that is what the
/// wait exists to prevent.
///
/// Under a pretty format, everything but a widget's drawing passes an
/// [`OutputFloor`] on its way out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrintOrigin {
    /// Ordinary output: assistant responses, chrome, structured records.
    #[default]
    Content,

    /// A line written to give a question the context it needs to be answerable,
    /// or a notice about the question itself.
    Prompt,

    /// A widget's own drawing, which moves the cursor and switches terminal
    /// modes as it redraws itself.
    Widget,
}

#[derive(Debug, Clone)]
/// A task to be printed.
pub struct PrintTask {
    /// The content to print.
    pub content: String,

    /// The mode of printing.
    pub mode: PrintMode,

    /// The target output stream.
    pub target: PrintTarget,

    /// Who the task belongs to, which decides whether it may land while a
    /// widget owns the terminal, and whether its content is filtered.
    pub origin: PrintOrigin,
}

impl Default for PrintTask {
    fn default() -> Self {
        Self {
            content: String::new(),
            mode: PrintMode::Instant,
            target: PrintTarget::Out,
            origin: PrintOrigin::Content,
        }
    }
}

/// Trait for types that can be converted into a print task.
pub trait Printable {
    /// Convert into a print task.
    fn into_task(self) -> PrintTask;
}

impl Printable for String {
    fn into_task(self) -> PrintTask {
        PrintTask {
            content: self,
            ..Default::default()
        }
    }
}

impl Printable for &String {
    fn into_task(self) -> PrintTask {
        PrintTask {
            content: self.to_owned(),
            ..Default::default()
        }
    }
}

impl Printable for &str {
    fn into_task(self) -> PrintTask {
        PrintTask {
            content: self.to_owned(),
            ..Default::default()
        }
    }
}

impl Printable for PrintTask {
    fn into_task(self) -> PrintTask {
        self
    }
}

/// Wrapper struct to enable `.typewriter(duration)` syntax.
pub struct Typewriter<T>(pub T, pub Duration);

impl<T: Printable> Printable for Typewriter<T> {
    fn into_task(self) -> PrintTask {
        let mut task = self.0.into_task();
        task.mode = PrintMode::Typewriter(self.1);
        task
    }
}

/// Extension trait to add `.typewriter()` to strings and other printables.
pub trait PrintableExt: Sized + Printable {
    /// Print with a typewriter effect.
    fn typewriter(self, delay: Duration) -> Typewriter<Self> {
        Typewriter(self, delay)
    }

    /// Print to `err` instead of `out`.
    fn to_err(self) -> PrintTask {
        let mut task = self.into_task();
        task.target = PrintTarget::Err;
        task
    }
}

impl<T: Printable> PrintableExt for T {}

/// A command to be executed by the printer worker.
#[derive(Debug)]
#[expect(
    clippy::redundant_pub_crate,
    reason = "`pub use printer::*` in lib.rs would re-export a `pub` variant of this"
)]
pub(crate) enum Command {
    /// Print a task.
    Print(PrintTask),

    /// Change the worker's status regions.
    ///
    /// Region updates share the print channel so they stay ordered with the
    /// writes the worker has to erase them around.
    Region(RegionCommand),

    /// Flush the printer.
    ///
    /// The sender is used to signal the flush is complete.
    Flush(mpsc::Sender<()>),

    /// Flush all pending print tasks instantly, ignoring typewriter delays.
    ///
    /// Drains all queued `Print` commands and writes their content immediately
    /// (as `PrintMode::Instant`), then signals completion.
    /// Other commands (`Flush`, `Shutdown`) encountered during the drain are
    /// still honored.
    FlushInstant(mpsc::Sender<()>),

    /// Filter what reaches a terminal under this mode from now on.
    Sanitize(SanitizeMode),

    /// Shutdown the printer.
    Shutdown,
}

/// Shared state for interruptible typewriter delays and bounded-latency pacing.
///
/// Bundles three concerns shared between [`Printer`] and the background worker:
///
/// 1. [`Printer::flush_instant`] interruption: `skip` + `wake` allow a sleeping
///    per-character delay to be cancelled immediately.
/// 2. Bounded-latency pacing: `pending_chars` (typewriter-visible characters
///    still queued or being emitted) plus `max_latency_nanos` (the configured
///    budget) let the worker adapt its per-character delay to queue depth.
/// 3. Drain mode: when the producer signals via
///    [`Printer::mark_typewriter_drained`], `drain_snapshot` captures the
///    pending count at that moment so the controller never slows back up as the
///    queue empties.
///    Any subsequent typewriter enqueue resets the snapshot to `0` (i.e. live
///    mode resumes).
#[derive(Debug)]
struct DelayControl {
    /// When `true`, the worker skips all typewriter delays.
    skip: Mutex<bool>,

    /// Notified when `skip` transitions to `true`.
    wake: Condvar,

    /// Count of typewriter-visible characters queued but not yet emitted.
    ///
    /// Incremented by the printer at enqueue time, decremented by the worker
    /// after each visible character is written.
    pending_chars: AtomicUsize,

    /// Bounded-latency budget in nanoseconds.
    /// `0` disables the controller.
    max_latency_nanos: AtomicU64,

    /// Captured `pending_chars` at the moment
    /// [`Printer::mark_typewriter_drained`] was called.
    /// `0` means "not in drain mode".
    /// When non-zero, the worker uses `max(drain_snapshot, pending_chars)` as
    /// the divisor so the per-char delay never grows as the queue shrinks.
    drain_snapshot: AtomicUsize,
}

impl DelayControl {
    /// Compute the effective per-character delay for the typewriter loop.
    ///
    /// Returns `cap` directly when the controller is disabled or the queue is
    /// empty.
    /// Otherwise returns `min(cap, max_latency / denom)`, where `denom =
    /// max(drain_snapshot, pending_chars)` so that drain mode prevents the
    /// delay from growing as the queue empties.
    fn effective_delay(&self, cap: Duration) -> Duration {
        let max_latency_nanos = self.max_latency_nanos.load(Ordering::Relaxed);
        if max_latency_nanos == 0 {
            return cap;
        }

        let pending = self.pending_chars.load(Ordering::Relaxed);
        let drain = self.drain_snapshot.load(Ordering::Relaxed);
        let denom = drain.max(pending);
        if denom == 0 {
            return cap;
        }

        let computed_nanos = max_latency_nanos / denom as u64;
        cap.min(Duration::from_nanos(computed_nanos))
    }
}

/// Minimum batch size for typewriter per-character delays.
///
/// `Condvar::wait_for` is bounded below by the OS scheduler's timer resolution.
/// On Linux/macOS that's well under 1ms, so per-character sleeps are honored as
/// requested and the typewriter looks smooth.
/// On Windows the default tick is ~15.6ms, so any sub-tick request still parks
/// the worker for a full tick. Without batching, a 200-character burst at 1ms
/// each takes ~3.1s instead of the 200ms the bounded-latency controller asked
/// for, silently violating the configured `max_latency`.
///
/// The worker accumulates effective per-character delays and only parks once
/// the accumulated credit reaches this threshold.
/// Setting it just below the Windows tick lets a single batched sleep cover the
/// same tick the OS was already going to schedule us on.
/// On non-Windows platforms the threshold is small enough that any practical
/// per-character delay hits it on the first character, so the loop behaves
/// identically to the original per-character sleep.
///
/// A better-but-more-complex fix exists for Windows specifically:
/// `std::thread::sleep` has used `CreateWaitableTimerExW` with
/// `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` since Rust 1.75 (Win 10 1803+), so
/// true sub-millisecond per-character pacing is possible.
/// Reaching it from here means dropping the `Condvar`-based wake and polling
/// the `skip` flag between short `thread::sleep` calls, trading immediate
/// `flush_instant` wake-up for up-to-poll-interval wake-up latency, plus extra
/// syscall overhead from re-creating the waitable timer on every sleep.
/// We've taken the simpler batching fix here on the assumption that ~10ms
/// bursts on Windows are acceptable for a typewriter effect.
/// Revisit if real-world output on Windows looks visibly chunkier than the
/// Linux/macOS baseline.
#[cfg(windows)]
const SLEEP_GRANULARITY: Duration = Duration::from_millis(10);

/// See the `cfg(windows)` variant for the rationale.
/// On non-Windows platforms the scheduler's timer resolution is already sub-ms,
/// so the threshold is effectively just "any non-zero delay".
#[cfg(not(windows))]
const SLEEP_GRANULARITY: Duration = Duration::from_nanos(1);

/// Count the visible (non-control, non-ANSI-escape) characters in a string.
///
/// Mirrors what the typewriter loop actually delays on, so the bounded- latency
/// controller's pending counter tracks the same units the worker emits.
fn visible_char_count(s: &str) -> usize {
    VisibleCharsIterator::new(s)
        .filter(|&(_, visible)| visible)
        .count()
}

/// Release `count` characters' worth of pending budget on the controller.
///
/// Saturating subtract so a torn read or an off-by-one between `track_pending`
/// and the worker can never wrap the counter around to `usize::MAX`.
/// Once the queue actually drains, the next typewriter enqueue resets the
/// counter via `track_pending` anyway.
fn release_pending(delay_control: &DelayControl, count: usize) {
    if count == 0 {
        return;
    }
    let _ =
        delay_control
            .pending_chars
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                Some(current.saturating_sub(count))
            });
}

/// Opens the controlling terminal for writing.
///
/// Returns `None` if no controlling terminal is available (e.g., CI, Docker
/// without `-t`, or detached processes).
#[cfg(unix)]
#[must_use]
pub fn open_tty() -> Option<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/tty")
        .ok()
}

/// Opens the console output device for writing.
#[cfg(windows)]
#[must_use]
pub fn open_tty() -> Option<std::fs::File> {
    std::fs::OpenOptions::new().write(true).open("CONOUT$").ok()
}

/// No TTY support on this platform.
#[cfg(not(any(unix, windows)))]
#[must_use]
pub fn open_tty() -> Option<std::fs::File> {
    None
}

#[cfg(test)]
#[path = "printer_tests.rs"]
mod tests;
