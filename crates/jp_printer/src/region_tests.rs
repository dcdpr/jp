use std::{io::Write as _, sync::mpsc};

use jp_pty::{Screen, Size, Terminal, Writer};

use super::{
    window::{WINDOW_CAPACITY, WindowLine},
    *,
};
use crate::printer::OutputFormat;

impl RegionStack {
    /// Fill a claim's window the way a [`LineSink`] does, without repainting.
    ///
    /// The production path writes into the shared buffer and raises a coalesced
    /// refresh separately; keeping the two apart lets a test stage a window and
    /// then assert on exactly one frame.
    fn push(&self, id: RegionId, label: Arc<str>, line: &str) {
        if let Some(entry) = self.entries.iter().find(|entry| entry.id == id) {
            entry
                .buffer
                .lock()
                .push(Instant::now(), label, line, Duration::ZERO);
        }
    }

    /// Claim with a buffer and refresh flag of its own, for tests that never
    /// hand a sink out.
    fn claim_test(
        &mut self,
        id: RegionId,
        style: RegionStyle,
        terminal: TerminalCapability,
        writer: &mut dyn io::Write,
    ) {
        self.claim(
            id,
            style,
            terminal,
            Arc::new(Mutex::new(WindowBuffer::default())),
            Arc::new(AtomicBool::new(false)),
            writer,
        );
    }
}

/// A terminal of unknown size: rows are neither truncated nor windowed.
fn unsized_terminal() -> TerminalCapability {
    TerminalCapability::interactive(None)
}

/// A stack holding one immediately-visible region, plus its id.
fn visible_stack(terminal: TerminalCapability) -> (RegionStack, RegionId, Vec<u8>) {
    let mut stack = RegionStack::new();
    let mut out = Vec::new();
    let style = RegionStyle::new(Duration::ZERO, Duration::from_millis(50), |_, detail| {
        detail.unwrap_or("waiting").to_owned()
    });

    stack.claim_test(1, style, terminal, &mut out);
    (stack, 1, out)
}

#[test]
fn a_burst_of_pushes_raises_one_refresh() {
    // The coalescing invariant is queue depth, not frame count: however many
    // lines a producer writes while the worker is busy elsewhere, at most one
    // refresh sits in front of the next persistent write. Nothing drains the
    // channel here, which is what "the worker is busy" looks like.
    let (tx, rx) = mpsc::channel();
    let buffer = Arc::new(Mutex::new(WindowBuffer::default()));
    let sink = LineSink {
        buffer: Some(Arc::clone(&buffer)),
        refresh: Arc::new(AtomicBool::new(false)),
        region: Some(RegionRef { id: 1, tx }),
        label: Arc::from("build"),
    };

    for n in 1..=500 {
        sink.push(format!("line {n}"));
    }

    let commands: Vec<_> = rx.try_iter().collect();
    assert_eq!(
        commands.len(),
        1,
        "500 pushes raised {} commands; one per line is the design this replaced",
        commands.len()
    );
    assert!(matches!(
        commands[0],
        Command::Region(RegionCommand::Refresh { .. })
    ));

    // The lines are bounded rather than queued, so a flooding producer costs a
    // fixed amount of memory whatever the worker is doing.
    assert_eq!(buffer.lock().lines.len(), WINDOW_CAPACITY);
}

#[test]
fn a_refresh_is_raised_again_once_the_worker_clears_the_flag() {
    let (tx, rx) = mpsc::channel();
    let refresh = Arc::new(AtomicBool::new(false));
    let sink = LineSink {
        buffer: Some(Arc::new(Mutex::new(WindowBuffer::default()))),
        refresh: Arc::clone(&refresh),
        region: Some(RegionRef { id: 1, tx }),
        label: Arc::from("build"),
    };

    sink.push("one");
    sink.push("two");
    assert_eq!(rx.try_iter().count(), 1);

    // What the worker does when it repaints. The next push has to reach it, or
    // a line pushed during a paint would never be drawn.
    refresh.store(false, Ordering::Release);

    sink.push("three");
    assert_eq!(rx.try_iter().count(), 1);
}

#[test]
fn regions_need_a_pretty_format() {
    let capability = TerminalCapability::interactive(Some(80));

    assert!(capability.permits_regions(OutputFormat::TextPretty));
    assert!(!capability.permits_regions(OutputFormat::Text));
    assert!(!capability.permits_regions(OutputFormat::Json));
    assert!(!capability.permits_regions(OutputFormat::JsonPretty));
}

#[test]
fn regions_need_an_interactive_stderr() {
    assert!(!TerminalCapability::default().permits_regions(OutputFormat::TextPretty));
}

#[test]
fn regions_are_off_while_logs_go_to_stderr() {
    let capability = TerminalCapability::interactive(Some(80)).with_stderr_logging(true);

    assert!(!capability.permits_regions(OutputFormat::TextPretty));
}

#[test]
fn claiming_a_due_region_paints_it_immediately() {
    let (_stack, _id, out) = visible_stack(unsized_terminal());

    assert_eq!(String::from_utf8(out).unwrap(), "\r\x1b[Kwaiting");
}

#[test]
fn a_delayed_region_paints_nothing_until_its_delay_passes() {
    let mut stack = RegionStack::new();
    let mut out = Vec::new();
    let style = RegionStyle::new(Duration::from_mins(1), Duration::from_millis(50), |_, _| {
        "waiting".to_owned()
    });

    stack.claim_test(1, style, unsized_terminal(), &mut out);
    stack.redraw(&mut out);

    assert_eq!(out, [] as [u8; 0]);
}

#[test]
fn releasing_the_top_region_erases_its_row() {
    let (mut stack, id, mut out) = visible_stack(unsized_terminal());
    out.clear();

    stack.release(id, &mut out);

    assert_eq!(String::from_utf8(out).unwrap(), "\r\x1b[K");
}

#[test]
fn setting_a_detail_repaints_the_row() {
    let (mut stack, id, mut out) = visible_stack(unsized_terminal());
    out.clear();

    stack.set_detail(id, "starting bookworm".to_owned(), &mut out);

    assert_eq!(String::from_utf8(out).unwrap(), "\r\x1b[Kstarting bookworm");
}

#[test]
fn a_background_paints_the_row_and_the_erase_gives_it_back() {
    let (mut stack, id, mut out) = visible_stack(unsized_terminal());
    out.clear();

    stack.set_background(id, Some("\x1b[48;5;236m".to_owned()), &mut out);
    stack.erase(&mut out);

    // The drawn row asserts the background before its own `\x1b[K`, so the fill
    // reaches the right edge and the whole row is shaded (RFD 095).
    //
    // The erase asserts nothing. `\x1b[K` fills with whatever is active, so a
    // background here would paint the row to the edge rather than clear it —
    // and with no redraw behind an erase, that paint is what the next writer
    // finds. It showed up as a shaded tail on the shell prompt after `jp`
    // exited.
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "\r\x1b[48;5;236m\x1b[Kwaiting\x1b[49m\r\x1b[K"
    );
}

#[test]
fn the_newest_claim_renders_and_release_re_exposes_the_one_below() {
    let (mut stack, first, mut out) = visible_stack(unsized_terminal());

    let style = RegionStyle::new(Duration::ZERO, Duration::from_millis(50), |_, _| {
        "running tool".to_owned()
    });
    stack.claim_test(2, style, unsized_terminal(), &mut out);
    out.clear();

    stack.release(2, &mut out);

    assert_eq!(
        String::from_utf8(out).unwrap(),
        // Erase the tool row, then repaint the region underneath it.
        "\r\x1b[K\r\x1b[Kwaiting"
    );
    assert_eq!(first, 1);
}

#[test]
fn releasing_a_buried_claim_leaves_the_screen_alone() {
    let (mut stack, buried, mut out) = visible_stack(unsized_terminal());

    let style = RegionStyle::new(Duration::ZERO, Duration::from_millis(50), |_, _| {
        "running tool".to_owned()
    });
    stack.claim_test(2, style, unsized_terminal(), &mut out);
    out.clear();

    stack.release(buried, &mut out);

    assert_eq!(out, [] as [u8; 0]);
}

#[test]
fn suspension_erases_the_row_and_blocks_redraws() {
    let (mut stack, id, mut out) = visible_stack(unsized_terminal());
    out.clear();

    stack.suspend(&mut out);
    assert_eq!(String::from_utf8(out.clone()).unwrap(), "\r\x1b[K");
    assert!(
        stack.tick_after().is_none(),
        "a suspended region must not tick"
    );

    // Nothing lands while suspended, including a detail update.
    out.clear();
    stack.redraw(&mut out);
    stack.set_detail(id, "still here".to_owned(), &mut out);
    assert_eq!(out, [] as [u8; 0]);

    stack.resume(&mut out);
    assert_eq!(String::from_utf8(out).unwrap(), "\r\x1b[Kstill here");
}

#[test]
fn nested_suspensions_resume_only_on_the_last_release() {
    let (mut stack, _id, mut out) = visible_stack(unsized_terminal());

    stack.suspend(&mut out);
    stack.suspend(&mut out);
    out.clear();

    stack.resume(&mut out);
    assert!(out.is_empty(), "one suspension is still held");

    stack.resume(&mut out);
    assert_eq!(String::from_utf8(out).unwrap(), "\r\x1b[Kwaiting");
}

#[test]
fn an_empty_stack_never_ticks() {
    assert!(RegionStack::new().tick_after().is_none());
}

#[test]
fn a_pending_region_ticks_at_its_remaining_delay() {
    let mut stack = RegionStack::new();
    let mut out = Vec::new();
    let style = RegionStyle::new(Duration::from_mins(1), Duration::from_millis(50), |_, _| {
        String::new()
    });

    stack.claim_test(1, style, unsized_terminal(), &mut out);

    let tick = stack.tick_after().expect("a claimed region ticks");
    assert!(
        tick > Duration::from_secs(59) && tick <= Duration::from_mins(1),
        "a region waiting out its delay wakes when the delay ends, not on its interval; got \
         {tick:?}"
    );
}

#[test]
fn a_claim_waiting_out_its_delay_leaves_the_region_below_on_screen() {
    let (mut stack, _id, mut out) = visible_stack(unsized_terminal());
    out.clear();

    let pending = RegionStyle::new(Duration::from_mins(1), Duration::from_millis(50), |_, _| {
        "stalled".to_owned()
    });
    stack.claim_test(2, pending, unsized_terminal(), &mut out);
    assert_eq!(
        out,
        [] as [u8; 0],
        "claiming a pending region draws nothing"
    );

    // A detail is painted only for the claim on screen, so the row below
    // repainting proves the pending claim did not take its place.
    stack.set_detail(1, "still waiting".to_owned(), &mut out);
    assert_eq!(
        String::from_utf8(out.clone()).unwrap(),
        "\r\x1b[Kstill waiting"
    );

    // Releasing the pending claim before its delay expires leaves the row below
    // untouched.
    out.clear();
    stack.release(2, &mut out);
    assert_eq!(out, [] as [u8; 0]);
}

#[test]
fn a_pending_claim_wakes_the_worker_when_it_is_due_to_take_over() {
    let (mut stack, _id, mut out) = visible_stack(unsized_terminal());
    let pending = RegionStyle::new(
        Duration::from_millis(30),
        Duration::from_millis(50),
        |_, _| String::new(),
    );
    stack.claim_test(2, pending, unsized_terminal(), &mut out);

    let tick = stack.tick_after().expect("a visible region ticks");
    assert!(
        tick <= Duration::from_millis(30),
        "the worker wakes for the pending claim before the visible one's 50ms tick, got {tick:?}"
    );
}

#[test]
fn a_visible_region_ticks_at_its_interval() {
    let (stack, _id, _out) = visible_stack(unsized_terminal());

    assert_eq!(stack.tick_after(), Some(Duration::from_millis(50)));
}

#[test]
fn intervals_below_the_floor_are_raised() {
    let style = RegionStyle::new(Duration::ZERO, Duration::ZERO, |_, _| String::new());

    assert_eq!(style.interval, MIN_INTERVAL);
}

#[test]
fn rows_are_bounded_to_the_captured_column_count() {
    let mut stack = RegionStack::new();
    let mut out = Vec::new();
    let style = RegionStyle::new(Duration::ZERO, Duration::from_millis(50), |_, _| {
        "0123456789".to_owned()
    });

    stack.claim_test(1, style, TerminalCapability::interactive(Some(6)), &mut out);

    assert_eq!(String::from_utf8(out).unwrap(), "\r\x1b[K012345");
}

/// A region with a three-row window on a terminal tall enough to allow it.
fn windowed_stack(rows: u16) -> (RegionStack, RegionId, Vec<u8>) {
    let mut stack = RegionStack::new();
    let mut out = Vec::new();
    let style = RegionStyle::new(Duration::ZERO, Duration::from_millis(50), |_, _| {
        "* status".to_owned()
    })
    .with_output(OutputLines::Rows(3));

    let terminal = TerminalCapability::interactive(None).with_rows(Some(rows));
    stack.claim_test(1, style, terminal, &mut out);
    out.clear();

    (stack, 1, out)
}

#[test]
fn a_full_window_drops_its_oldest_line() {
    let (mut stack, id, mut out) = windowed_stack(40);

    for n in 1..=5 {
        stack.push(id, Arc::from("build"), &format!("line {n}"));
    }
    out.clear();
    stack.redraw(&mut out);

    let frame = String::from_utf8(out).unwrap();
    assert!(!frame.contains("line 1"), "oldest lines evict: {frame:?}");
    assert!(!frame.contains("line 2"));
    for kept in ["line 3", "line 4", "line 5"] {
        assert!(
            frame.contains(kept),
            "{kept} should still be shown: {frame:?}"
        );
    }
}

/// A window-only region with a three-row window, on a terminal tall enough to
/// allow it.
fn window_only_stack() -> (RegionStack, RegionId, Vec<u8>) {
    let mut stack = RegionStack::new();
    let mut out = Vec::new();
    let style = RegionStyle::window_only(Duration::ZERO, Duration::from_millis(50))
        .with_output(OutputLines::Rows(3));

    let terminal = TerminalCapability::interactive(None).with_rows(Some(40));
    stack.claim_test(1, style, terminal, &mut out);

    (stack, 1, out)
}

#[test]
fn a_window_only_region_draws_nothing_while_its_window_is_empty() {
    let (mut stack, _id, mut out) = window_only_stack();

    stack.redraw(&mut out);

    assert_eq!(String::from_utf8(out).unwrap(), "");
}

#[test]
fn a_window_only_region_draws_its_window_rows_alone() {
    let (mut stack, id, mut out) = window_only_stack();

    stack.push(id, Arc::from("reasoning"), "one");
    stack.push(id, Arc::from("reasoning"), "two");
    stack.redraw(&mut out);

    // The last window row is the last row drawn: there is no status row below
    // it.
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "\x1b[?25l\n\x1b[1A\r\x1b[Kone\n\r\x1b[Ktwo\x1b[?25h"
    );
}

#[test]
fn a_tick_that_changes_nothing_writes_nothing() {
    let (mut stack, id, mut out) = window_only_stack();
    stack.push(id, Arc::from("reasoning"), "one");
    stack.push(id, Arc::from("reasoning"), "two");
    stack.redraw(&mut out);
    out.clear();

    stack.redraw(&mut out);

    assert_eq!(String::from_utf8(out).unwrap(), "");
}

#[test]
fn a_changed_status_row_is_repainted_without_leaving_its_row() {
    // The cursor rests on the status row, so a timer tick rewrites that row in
    // place. Walking up to repaint the window rows above it would show the
    // cursor in the middle of the block on a terminal that renders mid-frame.
    let mut stack = RegionStack::new();
    let mut out = Vec::new();
    let style = RegionStyle::new(Duration::ZERO, Duration::from_millis(50), |_, detail| {
        detail.unwrap_or("0.1s").to_owned()
    })
    .with_output(OutputLines::Rows(3));
    let terminal = TerminalCapability::interactive(None).with_rows(Some(40));
    stack.claim_test(1, style, terminal, &mut out);
    stack.push(1, Arc::from("reasoning"), "one");
    stack.push(1, Arc::from("reasoning"), "two");
    stack.redraw(&mut out);
    out.clear();

    stack.set_detail(1, "1.2s".to_owned(), &mut out);

    assert_eq!(String::from_utf8(out).unwrap(), "\r\x1b[K1.2s");
}

#[test]
fn a_scrolling_window_repaints_the_block_with_the_cursor_hidden() {
    let (mut stack, id, mut out) = window_only_stack();
    for line in ["one", "two", "three"] {
        stack.push(id, Arc::from("reasoning"), line);
    }
    stack.redraw(&mut out);
    out.clear();

    stack.push(id, Arc::from("reasoning"), "four");
    stack.redraw(&mut out);

    assert_eq!(
        String::from_utf8(out).unwrap(),
        "\x1b[?25l\x1b[2A\r\x1b[Ktwo\n\r\x1b[Kthree\n\r\x1b[Kfour\x1b[?25h"
    );
}

#[test]
fn a_redraw_after_an_erase_repaints_every_row() {
    // Erasing clears the region for subsequent output, so the previously
    // painted frame is discarded and the next redraw must paint every row.
    let (mut stack, id, mut out) = window_only_stack();
    stack.push(id, Arc::from("reasoning"), "one");
    stack.push(id, Arc::from("reasoning"), "two");
    stack.redraw(&mut out);
    stack.erase(&mut out);
    out.clear();

    stack.redraw(&mut out);

    assert_eq!(
        String::from_utf8(out).unwrap(),
        "\x1b[?25l\n\x1b[1A\r\x1b[Kone\n\r\x1b[Ktwo\x1b[?25h"
    );
}

#[test]
fn a_resize_repaints_every_row() {
    // A resized terminal may have reflowed existing rows, so matching the
    // previous frame does not guarantee the screen still matches.
    let (mut stack, id, mut out) = window_only_stack();
    stack.push(id, Arc::from("reasoning"), "one");
    stack.push(id, Arc::from("reasoning"), "two");
    stack.redraw(&mut out);
    out.clear();

    stack.entries[0].terminal = TerminalCapability::interactive(Some(80)).with_rows(Some(40));
    stack.redraw(&mut out);

    assert_eq!(
        String::from_utf8(out).unwrap(),
        "\x1b[?25l\x1b[1A\r\x1b[Kone\n\r\x1b[Ktwo\x1b[?25h"
    );
}

#[test]
fn a_background_change_repaints_every_row() {
    let (mut stack, id, mut out) = window_only_stack();
    stack.push(id, Arc::from("reasoning"), "one");
    stack.push(id, Arc::from("reasoning"), "two");
    stack.redraw(&mut out);
    out.clear();

    stack.set_background(id, Some("\x1b[48;5;236m".to_owned()), &mut out);

    assert_eq!(
        String::from_utf8(out).unwrap(),
        concat!(
            "\x1b[?25l\x1b[1A",
            "\r\x1b[48;5;236m\x1b[Kone\x1b[49m\n",
            "\r\x1b[48;5;236m\x1b[Ktwo\x1b[49m",
            "\x1b[?25h",
        )
    );
}

#[test]
fn a_typed_row_is_drawn_as_far_as_it_is_revealed_and_hides_the_rows_after_it() {
    let (mut stack, _id, mut out) = window_only_stack();
    let label = Arc::<str>::from("reasoning");

    // A minute per column: the row just pushed has revealed nothing yet, so it
    // is drawn empty, and the row queued behind it is not drawn at all.
    let now = Instant::now();
    let mut buffer = stack.entries[0].buffer.lock();
    buffer.push(now, Arc::clone(&label), "one", Duration::ZERO);
    buffer.push(now, Arc::clone(&label), "two", Duration::from_mins(1));
    buffer.push(now, label, "three", Duration::from_mins(1));
    drop(buffer);
    stack.redraw(&mut out);

    assert_eq!(
        String::from_utf8(out).unwrap(),
        "\x1b[?25l\n\x1b[1A\r\x1b[Kone\n\r\x1b[K\x1b[?25h"
    );
    assert_eq!(stack.tick_after(), Some(REVEAL_INTERVAL));
}

#[test]
fn a_typed_row_is_drawn_to_the_columns_its_elapsed_time_has_revealed() {
    let (stack, _id, _out) = window_only_stack();
    let label = Arc::<str>::from("reasoning");

    // Two and a half minutes into a row typed at a minute per column: two
    // columns are shown, and the row queued behind it is still not drawn.
    let pushed = Instant::now();
    let mut buffer = stack.entries[0].buffer.lock();
    buffer.push(pushed, Arc::clone(&label), "one", Duration::ZERO);
    buffer.push(pushed, Arc::clone(&label), "two", Duration::from_mins(1));
    buffer.push(pushed, label, "three", Duration::from_mins(1));
    drop(buffer);

    let rows = stack.entries[0].rows((None, Some(40)), pushed + Duration::from_secs(150));

    assert_eq!(rows, ["one", "tw"]);
}

#[test]
fn a_typed_line_reveals_one_column_per_delay() {
    let line = WindowLine {
        label: Arc::from("reasoning"),
        text: "\x1b[1mhello\x1b[0m".to_owned(),
        delay: Duration::from_millis(10),
    };

    // Escape sequences take no time: five columns, five delays.
    assert_eq!(line.duration(), Duration::from_millis(50));
    assert_eq!(line.columns_after(Duration::from_millis(25)), 2);
}

#[test]
fn a_window_only_region_left_with_no_rows_erases_the_rows_it_drew() {
    let (mut stack, id, mut out) = window_only_stack();
    stack.push(id, Arc::from("reasoning"), "one");
    stack.push(id, Arc::from("reasoning"), "two");
    stack.redraw(&mut out);
    out.clear();

    // A terminal two rows tall has no room for a window row, so the next frame
    // has nothing in it; the rows already on screen still have to go.
    stack.entries[0].terminal = TerminalCapability::interactive(None).with_rows(Some(2));
    stack.redraw(&mut out);

    assert_eq!(
        String::from_utf8(out).unwrap(),
        "\x1b[?25l\r\x1b[K\x1b[1A\r\x1b[K\x1b[?25h"
    );
}

#[test]
fn releasing_a_window_only_region_erases_every_row_it_drew() {
    let (mut stack, id, mut out) = window_only_stack();
    stack.push(id, Arc::from("reasoning"), "one");
    stack.push(id, Arc::from("reasoning"), "two");
    stack.redraw(&mut out);
    out.clear();

    stack.release(id, &mut out);

    assert_eq!(
        String::from_utf8(out).unwrap(),
        "\x1b[?25l\r\x1b[K\x1b[1A\r\x1b[K\x1b[?25h"
    );
}

#[test]
fn one_source_renders_verbatim() {
    let (mut stack, id, mut out) = windowed_stack(40);

    stack.push(id, Arc::from("bookworm"), "compiling serde");
    out.clear();
    stack.redraw(&mut out);

    let frame = String::from_utf8(out).unwrap();
    assert!(frame.contains("\r\x1b[Kcompiling serde"), "{frame:?}");
    assert!(
        !frame.contains("[bookworm]"),
        "no label for a single source: {frame:?}"
    );
}

#[test]
fn two_sources_label_every_line() {
    let (mut stack, id, mut out) = windowed_stack(40);

    stack.push(id, Arc::from("bookworm"), "compiling serde");
    stack.push(id, Arc::from("grizzly"), "compiling tantivy");
    out.clear();
    stack.redraw(&mut out);

    let frame = String::from_utf8(out).unwrap();
    // Padded to the widest label so the output lines up, and coloured so two
    // interleaved sources stay apart at a glance. Only the label is coloured;
    // the line keeps whatever styling the source gave it.
    assert!(
        frame.contains("\x1b[96m[bookworm]\x1b[39m compiling serde"),
        "{frame:?}"
    );
    assert!(
        frame.contains("\x1b[34m[grizzly ]\x1b[39m compiling tantivy"),
        "{frame:?}"
    );
}

#[test]
fn a_label_keeps_its_colour_across_runs() {
    // The point of hashing the name rather than counting sources: a server is
    // the same colour in every run, on every machine. Pinned so a change to the
    // hash or the palette has to be a deliberate one.
    assert_eq!(label_colour("bookworm"), 96);
    assert_eq!(label_colour("grizzly"), 34);
}

#[test]
fn two_labels_can_share_a_colour() {
    // Ten colours and a hash means collisions, and this pair is one: they cost
    // legibility when both are in the window at once, nothing more. Avoiding
    // them entirely would mean assigning by position, which is what makes a
    // colour change between runs.
    assert_eq!(label_colour("bookworm"), label_colour("kagi"));
}

#[test]
fn every_label_colour_comes_from_the_palette() {
    let long = "x".repeat(50);
    for name in ["", "a", "bb", "server-1", "server-2", "ééé", long.as_str()] {
        assert!(
            LABEL_COLOURS.contains(&label_colour(name)),
            "{name:?} produced a colour outside the palette"
        );
    }
}

#[test]
fn a_label_colour_closes_without_disturbing_the_row_background() {
    // `\x1b[0m` would clear the row background a reasoning region asserted
    // (RFD 095), so the label closes its foreground alone.
    let (mut stack, id, mut out) = windowed_stack(40);

    stack.set_background(id, Some("\x1b[48;5;236m".to_owned()), &mut out);
    stack.push(id, Arc::from("alpha"), "one");
    stack.push(id, Arc::from("beta"), "two");
    out.clear();
    stack.redraw(&mut out);

    let frame = String::from_utf8(out).unwrap();
    assert!(
        !frame.contains("\x1b[0m"),
        "a full reset would drop the row background: {frame:?}"
    );
    assert!(frame.contains("\x1b[39m"), "{frame:?}");
}

#[test]
fn a_label_survives_its_source_falling_out_of_the_window() {
    // Labelling keys on what is in the window, not on which sources are still
    // pushing: a finished server's output must not be handed to the one still
    // running.
    let (mut stack, id, mut out) = windowed_stack(40);

    stack.push(id, Arc::from("bookworm"), "compiling serde");
    stack.push(id, Arc::from("grizzly"), "compiling tantivy");
    stack.push(id, Arc::from("grizzly"), "compiling tantivy-query");
    out.clear();
    stack.redraw(&mut out);
    assert!(
        String::from_utf8(out.clone())
            .unwrap()
            .contains("[bookworm]"),
        "both sources are still in the window"
    );

    // Pushing past bookworm's only line leaves grizzly alone in the window.
    stack.push(id, Arc::from("grizzly"), "linking");
    out.clear();
    stack.redraw(&mut out);

    let frame = String::from_utf8(out).unwrap();
    assert!(
        !frame.contains("[grizzly"),
        "one source left, so no labels: {frame:?}"
    );
}

#[test]
fn an_unknown_height_leaves_the_region_a_bare_status_row() {
    let mut stack = RegionStack::new();
    let mut out = Vec::new();
    let style = RegionStyle::new(Duration::ZERO, Duration::from_millis(50), |_, _| {
        "* status".to_owned()
    })
    .with_output(OutputLines::Rows(3));

    stack.claim_test(1, style, unsized_terminal(), &mut out);
    stack.push(1, Arc::from("build"), "compiling serde");
    stack.redraw(&mut out);

    // The claim paints the status row, and the push changes no row on screen,
    // so the redraw after it writes nothing.
    assert_eq!(String::from_utf8(out).unwrap(), "\r\x1b[K* status");
}

#[test]
fn auto_takes_a_tenth_of_the_terminal() {
    assert_eq!(OutputLines::Auto.rows(Some(40)), 4);
    assert_eq!(OutputLines::Auto.rows(Some(24)), 2);
    assert_eq!(OutputLines::Off.rows(Some(40)), 0);
    assert_eq!(OutputLines::Rows(6).rows(Some(40)), 6);
}

#[test]
fn a_window_never_claims_the_whole_terminal() {
    // The status row plus a row of context stay free, so the erase always has
    // somewhere to walk back to.
    assert_eq!(OutputLines::Rows(100).rows(Some(10)), 8);
    assert_eq!(OutputLines::Rows(100).rows(Some(2)), 0);
    assert_eq!(OutputLines::Auto.rows(None), 0);
    assert_eq!(OutputLines::Rows(3).rows(None), 0);
}

// --- Screen-level cases -----------------------------------------------------
//
// A byte assertion says what JP emitted. It cannot say what the terminal did
// with it, and scrolling, deferred wrap, and cursor clamping only exist on the
// far side of that boundary — which is where multi-row erasure goes wrong. The
// cases below drive a terminal instead — a real pty where the platform has one
// — and assert on the rendered result.

/// A terminal `rows` tall and `columns` wide, and a handle to draw into it.
fn terminal(rows: u16, columns: u16) -> (Terminal, Writer) {
    let terminal = Terminal::open(Size::new(rows, columns));
    let writer = terminal.writer().expect("an open terminal is writable");

    (terminal, writer)
}

/// Write `count` numbered content lines, standing in for earlier output.
///
/// One write per line: `writeln!` emits each piece of the format string
/// separately, which puts the newline in a write of its own and lets a reader
/// thread see the row before the cursor has left it.
fn content(writer: &mut Writer, count: usize) {
    for n in 1..=count {
        writer
            .write_all(format!("content {n:02}\n").as_bytes())
            .unwrap();
    }
}

/// Leave the cursor on the last row with `count` content lines above it.
fn fill_to_bottom(writer: &mut Writer, rows: u16, count: usize) {
    for _ in 0..rows {
        writeln!(writer).unwrap();
    }
    content(writer, count);
}

/// Wait until the screen's last rows are exactly `rows`, and return it.
///
/// For a block anchored to the bottom of the screen.
fn wait_for_tail(terminal: &Terminal, rows: &[&str]) -> Screen {
    wait(
        terminal,
        &format!("the screen to end with {rows:?}"),
        |screen| screen.tail(rows.len()) == rows,
    )
}

/// Wait until every row with content on it is exactly `rows`, and return it.
///
/// For a block with blank screen below it, where [`wait_for_tail`] would have
/// to name the empty rows underneath.
fn wait_for_used(terminal: &Terminal, rows: &[&str]) -> Screen {
    wait(
        terminal,
        &format!("the screen to show {rows:?}"),
        |screen| screen.used() == rows,
    )
}

/// Wait for `predicate`, failing with the screen when it does not hold.
///
/// The wait carries the assertion: on a pty the region's bytes arrive on
/// another thread, so reading the screen without one can catch a half-drawn
/// frame.
fn wait(terminal: &Terminal, what: &str, predicate: impl Fn(&Screen) -> bool) -> Screen {
    match terminal.wait_for(what, predicate) {
        Ok(screen) => screen,
        Err(error) => panic!("{error}"),
    }
}

/// An empty stack, plus the style and capability for a region with `window`
/// output rows on a terminal of the given size.
fn windowed(
    window: u16,
    columns: u16,
    rows: u16,
) -> (RegionStack, RegionStyle, TerminalCapability) {
    let style = RegionStyle::new(Duration::ZERO, Duration::from_millis(50), |_, _| {
        "* status".to_owned()
    })
    .with_output(OutputLines::Rows(window));

    (
        RegionStack::new(),
        style,
        TerminalCapability::interactive(Some(columns)).with_rows(Some(rows)),
    )
}

#[test]
fn a_block_claimed_at_the_bottom_ends_on_the_last_row() {
    // The reserve step emits one line break per row *below* the cursor's own.
    // One per row leaves the block a row short of the bottom, which is what the
    // RFD's wording would have produced and what the terminal spike measured.
    let (term, mut tty) = terminal(8, 40);
    fill_to_bottom(&mut tty, 8, 3);

    let (mut stack, style, cap) = windowed(2, 40, 8);
    stack.claim_test(1, style, cap, &mut tty);
    stack.push(1, Arc::from("build"), "one");
    stack.push(1, Arc::from("build"), "two");
    stack.redraw(&mut tty);

    let screen = wait_for_tail(&term, &["content 03", "one", "two", "* status"]);
    assert_eq!(
        screen.cursor().0,
        7,
        "the block ends flush against the bottom"
    );
}

#[test]
fn a_block_released_at_the_bottom_leaves_no_row_behind() {
    // The block grows a row at a time as its sources push, rather than arriving
    // at full height in one redraw, and a persistent write follows the release.
    // That is the order a live client produces and the order the pty probe
    // reproduces.
    let (term, mut tty) = terminal(8, 40);
    fill_to_bottom(&mut tty, 8, 3);

    let (mut stack, style, cap) = windowed(2, 40, 8);
    stack.claim_test(1, style, cap, &mut tty);
    // Both pushes coalesce into one repaint, so the block grows from one row to
    // three in a single frame. That is the live path: a burst raises at most one
    // refresh, and the worker sees the window already full.
    stack.push(1, Arc::from("build"), "one");
    stack.push(1, Arc::from("build"), "two");
    stack.redraw(&mut tty);
    wait_for_tail(&term, &["content 03", "one", "two", "* status"]);

    stack.release(1, &mut tty);
    writeln!(tty, "released").unwrap();

    let screen = wait(&term, "the release to land", |screen| {
        screen.contains("released")
    });
    assert!(
        !screen.contains("* status") && !screen.contains("one") && !screen.contains("two"),
        "every block row is erased:\n{screen}"
    );
    assert!(
        screen.contains("content 03"),
        "the content above the block survived:\n{screen}"
    );
}

#[test]
fn claiming_at_the_bottom_scrolls_content_up_rather_than_over_it() {
    let (term, mut tty) = terminal(8, 40);
    fill_to_bottom(&mut tty, 8, 3);

    let (mut stack, style, cap) = windowed(2, 40, 8);
    stack.claim_test(1, style, cap, &mut tty);
    stack.push(1, Arc::from("build"), "one");
    stack.push(1, Arc::from("build"), "two");
    stack.redraw(&mut tty);

    let screen = wait_for_tail(&term, &["content 03", "one", "two", "* status"]);
    for line in ["content 01", "content 02"] {
        assert!(screen.contains(line), "{line} was overwritten:\n{screen}");
    }
}

#[test]
fn releasing_a_block_puts_the_screen_back() {
    let (term, mut tty) = terminal(10, 40);
    content(&mut tty, 3);

    // The cursor is part of what the release has to restore, so it is part of
    // what this waits for: a snapshot taken before the last newline lands would
    // record a cursor the erase is never going to reproduce.
    let before = wait(
        &term,
        "three content rows with the cursor on the row below them",
        |screen| {
            screen.used() == ["content 01", "content 02", "content 03"] && screen.cursor() == (3, 0)
        },
    );

    let (mut stack, style, cap) = windowed(3, 40, 10);
    stack.claim_test(1, style, cap, &mut tty);
    for line in ["one", "two", "three"] {
        stack.push(1, Arc::from("build"), line);
    }
    stack.redraw(&mut tty);
    wait_for_used(&term, &[
        "content 01",
        "content 02",
        "content 03",
        "one",
        "two",
        "three",
        "* status",
    ]);

    stack.release(1, &mut tty);

    // Rows and cursor both: a screen equal to the one before the claim is an
    // erase that left no trace and put the cursor back where it found it.
    wait(&term, "the screen the block was drawn over", |screen| {
        *screen == before
    });
}

#[test]
fn a_persistent_write_lands_above_the_block() {
    let (term, mut tty) = terminal(10, 40);
    content(&mut tty, 2);

    let (mut stack, style, cap) = windowed(2, 40, 10);
    stack.claim_test(1, style, cap, &mut tty);
    stack.push(1, Arc::from("build"), "one");
    stack.redraw(&mut tty);

    // What the worker does around a `Print`: erase, let the content land,
    // paint again.
    stack.erase(&mut tty);
    writeln!(tty, "written 01").unwrap();
    stack.redraw(&mut tty);

    wait_for_used(&term, &[
        "content 01",
        "content 02",
        "written 01",
        "one",
        "* status",
    ]);
}

#[test]
fn a_window_that_shrinks_clears_the_rows_it_gives_back() {
    let (term, mut tty) = terminal(10, 40);
    content(&mut tty, 2);

    let (mut stack, style, cap) = windowed(3, 40, 10);
    stack.claim_test(1, style, cap, &mut tty);
    stack.push(1, Arc::from("build"), "one");
    stack.push(1, Arc::from("build"), "two");
    stack.redraw(&mut tty);
    wait_for_used(&term, &[
        "content 01",
        "content 02",
        "one",
        "two",
        "* status",
    ]);

    // The window empties and the block drops to a bare status row. Nothing will
    // overwrite the two rows it gave back, so it has to clear them itself.
    stack.entries[0].buffer.lock().lines.clear();
    stack.redraw(&mut tty);

    // The cursor walks back up after the rows below are cleared, so waiting on
    // the rows alone can snapshot a frame with two writes still to come.
    wait(
        &term,
        "a bare status row with the cursor back on it",
        |screen| {
            screen.used() == ["content 01", "content 02", "* status"] && screen.cursor().0 == 2
        },
    );
}

#[test]
fn an_erase_after_a_shrink_stops_at_the_top_of_the_viewport() {
    // A terminal shrunk below the drawn row count cannot reach the rows it lost;
    // the erase walks no further than the viewport has, clearing what it can and
    // leaving the rest.
    //
    // Which rows survive a shrink is the terminal's reflow policy — whether it
    // truncates from the bottom or scrolls the top into scrollback — and the
    // screen model imitates neither, so that half is not what this pins.
    let (term, mut tty) = terminal(12, 40);
    content(&mut tty, 2);

    let (mut stack, style, cap) = windowed(5, 40, 12);
    stack.claim_test(1, style, cap, &mut tty);
    for n in 1..=5 {
        stack.push(1, Arc::from("build"), &format!("line {n}"));
    }
    stack.redraw(&mut tty);
    wait_for_used(&term, &[
        "content 01",
        "content 02",
        "line 1",
        "line 2",
        "line 3",
        "line 4",
        "line 5",
        "* status",
    ]);
    assert_eq!(stack.drawn_rows, 6);

    // The user drags the window down to fewer rows than the block occupies.
    term.resize(Size::new(4, 40)).unwrap();
    stack.entries[0].terminal = TerminalCapability::interactive(Some(40)).with_rows(Some(4));

    stack.erase(&mut tty);

    let screen = wait(
        &term,
        "the erase to reach the top of the viewport",
        |screen| screen.cursor() == (0, 0),
    );
    assert!(
        screen.used().is_empty(),
        "every reachable row was cleared:\n{screen}"
    );
}

#[test]
fn a_redraw_after_a_shrink_keeps_its_row_accounting() {
    // `redraw` sizes the new block from the live height but used to rewind by
    // the old drawn count. The cursor-up then clamped at the top of the
    // viewport, the paint landed rows below where the code believed, and the
    // surplus loop scrolled the fresh rows away — leaving `drawn_rows`
    // describing a screen that no longer existed, so every later erase and
    // persistent write was positioned from a wrong count.
    let (term, mut tty) = terminal(12, 40);
    content(&mut tty, 2);

    let (mut stack, style, cap) = windowed(5, 40, 12);
    stack.claim_test(1, style, cap, &mut tty);
    for n in 1..=5 {
        stack.push(1, Arc::from("build"), &format!("line {n}"));
    }
    stack.redraw(&mut tty);
    wait_for_used(&term, &[
        "content 01",
        "content 02",
        "line 1",
        "line 2",
        "line 3",
        "line 4",
        "line 5",
        "* status",
    ]);
    assert_eq!(stack.drawn_rows, 6);

    // Shrink to fewer rows than the block occupies, then let a tick repaint.
    term.resize(Size::new(4, 40)).unwrap();
    stack.entries[0].terminal = TerminalCapability::interactive(Some(40)).with_rows(Some(4));
    stack.redraw(&mut tty);

    // A 4-row terminal leaves two window rows plus the status row, and every
    // one of them is painted whole with the newest lines.
    //
    // The block sits one row short of the bottom, because the shrink clamped
    // the cursor and re-anchoring would need the cursor position the worker
    // deliberately never queries. Cosmetic, and it does not drift further: the
    // count on record matches the rows on screen, which is what later writes
    // are positioned from.
    wait(
        &term,
        "the repainted block with the cursor on its status row",
        |screen| screen.used() == ["line 4", "line 5", "* status"] && screen.cursor().0 == 2,
    );
    assert_eq!(stack.drawn_rows, 3);

    // That is the property worth pinning — a wrong count shows up here, as
    // eaten or duplicated content around the next persistent write. The write
    // also re-anchors the block to the bottom.
    stack.erase(&mut tty);
    writeln!(tty, "after").unwrap();
    stack.redraw(&mut tty);

    wait_for_tail(&term, &["after", "line 4", "line 5", "* status"]);
}

#[test]
fn a_row_exactly_the_terminal_width_does_not_wrap() {
    // A wrapped row is one physical row the erase does not know about, so the
    // boundary case has to stay unwrapped for the row accounting to hold.
    let (term, mut tty) = terminal(8, 20);
    content(&mut tty, 2);

    let (mut stack, style, cap) = windowed(1, 20, 8);
    stack.claim_test(1, style, cap, &mut tty);
    stack.push(1, Arc::from("build"), &"x".repeat(20));
    stack.redraw(&mut tty);

    let screen = wait_for_used(&term, &[
        "content 01",
        "content 02",
        &"x".repeat(20),
        "* status",
    ]);
    assert!(
        !screen.wrapped(2),
        "a full-width row must not spill onto the next"
    );
    assert_eq!(stack.drawn_rows, 2, "still two physical rows");
}

#[test]
fn an_over_wide_row_is_cut_to_the_width() {
    let (term, mut tty) = terminal(8, 20);
    content(&mut tty, 2);

    let (mut stack, style, cap) = windowed(1, 20, 8);
    stack.claim_test(1, style, cap, &mut tty);
    stack.push(1, Arc::from("build"), &"y".repeat(60));
    stack.redraw(&mut tty);

    let screen = wait_for_used(&term, &[
        "content 01",
        "content 02",
        &"y".repeat(20),
        "* status",
    ]);
    assert!(!screen.wrapped(2));
    assert_eq!(stack.drawn_rows, 2);
}
