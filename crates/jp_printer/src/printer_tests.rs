use jp_term::{background::BackgroundFill, color::Color, palette::Rgb};

use super::*;
use crate::region::OutputLines;

const BLACK_ON_WHITE: TerminalPalette = TerminalPalette {
    foreground: Rgb { r: 0, g: 0, b: 0 },
    background: Rgb {
        r: 0xff,
        g: 0xff,
        b: 0xff,
    },
};

/// The terminal answers after the printer is built and handed out, so a
/// renderer holding an earlier clone still has to see the colors.
#[test]
fn a_clone_made_before_the_terminal_answered_sees_its_colors() {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let early = printer.clone();
    assert_eq!(early.terminal_palette(), None);

    printer.set_terminal_palette(BLACK_ON_WHITE);

    assert_eq!(early.terminal_palette(), Some(BLACK_ON_WHITE));
}

fn out_writer(printer: &Printer) -> PrinterWriter<'_> {
    PrinterWriter {
        printer,
        target: PrintTarget::Out,
        origin: PrintOrigin::Content,
    }
}

#[test]
fn test_printer_async_ordering() {
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);

    printer.print("1");
    printer.print("234".typewriter(Duration::from_millis(10)));
    printer.print("5");

    // Wait for all tasks to complete
    printer.flush();

    assert_eq!(*out.lock(), "12345");
}

#[test]
fn test_printer_targets() {
    let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);

    printer.println("Stdout");
    printer.eprintln("Stderr");

    printer.flush();

    assert_eq!(*out.lock(), "Stdout\n");
    assert_eq!(*err.lock(), "Stderr\n");
}

#[test]
fn test_printer_writer() {
    let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);

    writeln!(out_writer(&printer), "Hello Writer").unwrap();
    writeln!(printer.err_writer(), "Error Writer").unwrap();

    printer.flush();

    assert_eq!(*out.lock(), "Hello Writer\n");
    assert_eq!(*err.lock(), "Error Writer\n");
}

#[test]
fn test_flush_instant_skips_typewriter_delay() {
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);

    printer.print("1");
    // Large delay that would take ~10s if not flushed instantly
    printer.print("234".typewriter(Duration::from_secs(10)));
    printer.print("5");

    // Should complete near-instantly despite the typewriter delay
    let start = std::time::Instant::now();
    printer.flush_instant();
    let elapsed = start.elapsed();

    assert_eq!(*out.lock(), "12345");
    assert!(
        elapsed < Duration::from_secs(1),
        "flush_instant should skip typewriter delays, took {elapsed:?}"
    );
}

#[test]
fn test_flush_instant_honors_pending_flush() {
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);

    printer.print("hello");
    // A regular flush is queued but hasn't been waited on
    let (flush_tx, flush_rx) = mpsc::channel();
    printer.send(Command::Flush(flush_tx));
    printer.print(" world");

    printer.flush_instant();

    // The pending Flush should have been signaled during drain
    assert!(
        flush_rx.try_recv().is_ok(),
        "pending Flush should be signaled during flush_instant"
    );
    assert_eq!(*out.lock(), "hello world");
}

#[test]
fn test_flush_instant_with_no_pending_tasks() {
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);

    printer.print("already sent");
    printer.flush();

    // Nothing pending, so this should be a no-op
    printer.flush_instant();

    assert_eq!(*out.lock(), "already sent");
}

#[test]
fn test_pretty_false_strips_ansi() {
    let (printer, out, _) = Printer::memory(OutputFormat::Text);

    printer.print("\x1b[32mgreen\x1b[0m plain");
    printer.flush();

    assert_eq!(*out.lock(), "green plain");
}

#[test]
fn test_pretty_true_preserves_ansi() {
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);

    printer.print("\x1b[32mgreen\x1b[0m plain");
    printer.flush();

    assert_eq!(*out.lock(), "\x1b[32mgreen\x1b[0m plain");
}

#[test]
fn pretty_output_keeps_what_jp_draws_with_and_drops_the_rest() {
    // Whoever printed it, text cannot clear the screen, retitle the window, or
    // return to the start of the row; styling and a background filled to the
    // edge still work.
    let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);

    printer.print("\x1b[31mred\x1b[0m \x1b[2Jcleared");
    printer.eprint("\x1b[48;5;236mstatus\x1b[K\x1b[49m\r\x1b]0;title\x07");
    printer.flush();

    assert_eq!(*out.lock(), "\x1b[31mred\x1b[0m cleared");
    assert_eq!(*err.lock(), "\x1b[48;5;236mstatus\x1b[K\x1b[49m");
}

#[test]
fn styling_left_open_is_closed_when_the_printer_shuts_down() {
    // A stored title or matched line can open a color and never close it.
    // Left open, it would color the shell prompt after JP exits.
    let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);

    printer.print("\x1b[41mred");
    printer.eprint("\x1b[31mclosed\x1b[0m");
    printer.shutdown();

    assert_eq!(*out.lock(), "\x1b[41mred\x1b[0m");
    assert_eq!(*err.lock(), "\x1b[31mclosed\x1b[0m");
}

#[test]
fn a_link_left_open_is_ended_when_the_printer_shuts_down() {
    // Left open, the shell prompt after JP would link to the stored target.
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);

    printer.print("\x1b]8;;http://x\x07link");
    printer.shutdown();

    assert_eq!(*out.lock(), "\x1b]8;;http://x\x07link\x1b]8;;\x07");
}

#[test]
fn a_sequence_split_across_writes_is_dropped_whole() {
    // `write!` reaches the worker one argument at a time.
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);

    write!(out_writer(&printer), "a\x1b[{}Jb", 2).unwrap();
    printer.flush();

    assert_eq!(*out.lock(), "ab");
}

#[test]
fn a_line_printed_for_a_prompt_is_filtered_too() {
    // The line names what the question is about, such as a conversation's
    // title.
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);

    printer.prompt_println("Remove \x1b[2J\"evil\"?");
    printer.flush();

    assert_eq!(*out.lock(), "Remove \"evil\"?\n");
}

#[test]
fn a_widget_draws_with_the_whole_terminal() {
    // A widget moves its own cursor between frames.
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);

    {
        let mut prompt = printer.prompt_writer();
        write!(prompt, "\x1b[1A\x1b[2Kanswer").unwrap();
    }
    printer.flush();

    assert_eq!(*out.lock(), "\x1b[1A\x1b[2Kanswer");
}

#[test]
fn off_lets_pretty_output_through_as_written() {
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);

    printer.set_sanitize_mode(SanitizeMode::Off);
    printer.print("a\x1b[2Jb");
    printer.flush();

    assert_eq!(*out.lock(), "a\x1b[2Jb");
}

#[test]
fn visualize_marks_what_pretty_output_lost() {
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);

    printer.set_sanitize_mode(SanitizeMode::Visualize);
    printer.print("a\x1b[2Jb");
    printer.flush();

    assert_eq!(*out.lock(), "a\u{241b}b");
}

#[test]
fn typewriter_text_the_floor_drops_is_not_left_pending() {
    // A device control string's payload counts as visible when the task is
    // queued, and is never written. Left counted, it slows every task after it.
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);

    printer.print("ab\x1bPpayload\x1b\\".typewriter(Duration::from_millis(1)));
    printer.flush();

    assert_eq!(*out.lock(), "ab");
    assert_eq!(
        printer.delay_control.pending_chars.load(Ordering::Relaxed),
        0
    );
}

#[test]
fn test_pretty_false_strips_typewriter_ansi() {
    let (printer, out, _) = Printer::memory(OutputFormat::Text);

    printer.print("\x1b[1mbold\x1b[0m".typewriter(Duration::ZERO));
    printer.flush();

    assert_eq!(*out.lock(), "bold");
}

#[test]
fn test_default_format_strips_ansi() {
    let (printer, out, _) = Printer::memory(OutputFormat::default());

    printer.print("\x1b[31mred\x1b[0m");
    printer.flush();

    // Default is Text (not pretty), so ANSI is stripped.
    assert_eq!(*out.lock(), "red");
}

#[test]
fn split_ansi_across_tasks_is_stripped() {
    // Regression for issue 683. `writeln!` + crossterm emit a single SGR
    // sequence across several `write_str` calls, and each call becomes its own
    // print task. If stripping doesn't persist parser state across tasks, the
    // CSI introducers get dropped while the parameter bytes survive, producing
    // cruft like `38;5;11m1mgit_diff`.
    let (printer, out, _) = Printer::memory(OutputFormat::Text);

    let pieces = [
        "\x1b[", "38;", "5;11", "m", "\x1b[", "1", "m", "git_diff", "\x1b[0m",
    ];
    for piece in pieces {
        printer.print(piece);
    }
    printer.flush();

    assert_eq!(*out.lock(), "git_diff");
}

#[test]
fn ansi_state_is_independent_per_stream() {
    // A sequence left open on one stream must not consume bytes destined for
    // the other: each stream needs its own parser state.
    let (printer, out, err) = Printer::memory(OutputFormat::Text);

    printer.print("\x1b[");
    printer.eprint("\x1b[");
    printer.print("31mred");
    printer.eprint("32mgreen");
    printer.flush();

    assert_eq!(*out.lock(), "red");
    assert_eq!(*err.lock(), "green");
}

#[test]
fn json_println_wraps_in_ndjson() {
    let (printer, out, _) = Printer::memory(OutputFormat::Json);

    printer.println("hello world");
    printer.flush();

    let output = out.lock().clone();
    let parsed: serde_json::Value = serde_json::from_str(output.trim()).unwrap();
    assert_eq!(parsed["message"], "hello world");
}

// Chrome on stderr is NDJSON too under `--format json` (RFD 048), so a
// consumer merging the streams gets one record shape rather than two.
#[test]
fn json_eprintln_wraps_in_ndjson() {
    let (printer, _, err) = Printer::memory(OutputFormat::Json);

    printer.eprintln("\x1b[33mnote: using workspace `A`\x1b[0m");
    printer.flush();

    assert_eq!(*err.lock(), "{\"message\":\"note: using workspace `A`\"}\n");
}

// The reasoning-progress indicator emits a bare `.` per chunk. Each becomes
// its own record rather than a fragment: noise a consumer can filter beats a
// line that makes `jq` give up on the whole stream.
#[test]
fn json_eprint_wraps_each_fragment_as_a_record() {
    let (printer, _, err) = Printer::memory(OutputFormat::Json);

    printer.eprint(".");
    printer.eprint(".");
    printer.flush();

    assert_eq!(*err.lock(), "{\"message\":\".\"}\n{\"message\":\".\"}\n");
}

#[test]
fn json_print_wraps_in_ndjson() {
    let (printer, out, _) = Printer::memory(OutputFormat::Json);

    printer.print("partial content");
    printer.flush();

    let output = out.lock().clone();
    let parsed: serde_json::Value = serde_json::from_str(output.trim()).unwrap();
    assert_eq!(parsed["message"], "partial content");
}

#[test]
fn json_pretty_println_is_indented() {
    let (printer, out, _) = Printer::memory(OutputFormat::JsonPretty);

    printer.println("test");
    printer.flush();

    let output = out.lock().clone();
    assert!(
        output.contains("\n  "),
        "expected indented JSON, got: {output}"
    );
    let parsed: serde_json::Value = serde_json::from_str(output.trim()).unwrap();
    assert_eq!(parsed["message"], "test");
}

#[test]
fn println_raw_bypasses_json_wrapping() {
    let (printer, out, _) = Printer::memory(OutputFormat::Json);

    printer.println_raw("{\"custom\":true}");
    printer.flush();

    let output = out.lock().clone();
    assert_eq!(output, "{\"custom\":true}\n");
}

#[test]
fn text_println_unchanged() {
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);

    printer.println("just text");
    printer.flush();

    assert_eq!(*out.lock(), "just text\n");
}

#[test]
fn json_println_strips_ansi_before_wrapping() {
    let (printer, out, _) = Printer::memory(OutputFormat::Json);

    printer.println("\x1b[32mgreen\x1b[0m plain");
    printer.flush();

    let output = out.lock().clone();
    let parsed: serde_json::Value = serde_json::from_str(output.trim()).unwrap();
    assert_eq!(parsed["message"], "green plain");
}

#[test]
fn json_print_strips_ansi_before_wrapping() {
    let (printer, out, _) = Printer::memory(OutputFormat::Json);

    printer.print("\x1b[48;5;236m\x1b[1m**Bold**\x1b[22m\x1b[K\x1b[0m");
    printer.flush();

    let output = out.lock().clone();
    let parsed: serde_json::Value = serde_json::from_str(output.trim()).unwrap();
    assert_eq!(parsed["message"], "**Bold**");
}

#[test]
fn effective_delay_returns_cap_when_disabled() {
    let dc = DelayControl {
        skip: Mutex::new(false),
        wake: Condvar::new(),
        pending_chars: AtomicUsize::new(100),
        max_latency_nanos: AtomicU64::new(0),
        drain_snapshot: AtomicUsize::new(0),
    };

    assert_eq!(
        dc.effective_delay(Duration::from_millis(3)),
        Duration::from_millis(3),
    );
}

#[test]
fn effective_delay_returns_cap_when_pending_is_zero() {
    let dc = DelayControl {
        skip: Mutex::new(false),
        wake: Condvar::new(),
        pending_chars: AtomicUsize::new(0),
        max_latency_nanos: AtomicU64::new(500_000_000),
        drain_snapshot: AtomicUsize::new(0),
    };

    assert_eq!(
        dc.effective_delay(Duration::from_millis(3)),
        Duration::from_millis(3),
    );
}

#[test]
fn effective_delay_clamps_to_cap_when_queue_is_small() {
    // 500ms budget / 10 pending = 50ms per char, but cap is 3ms.
    let dc = DelayControl {
        skip: Mutex::new(false),
        wake: Condvar::new(),
        pending_chars: AtomicUsize::new(10),
        max_latency_nanos: AtomicU64::new(500_000_000),
        drain_snapshot: AtomicUsize::new(0),
    };

    assert_eq!(
        dc.effective_delay(Duration::from_millis(3)),
        Duration::from_millis(3),
    );
}

#[test]
fn effective_delay_accelerates_when_queue_is_large() {
    // 500ms budget / 1000 pending = 500us per char, under the 3ms cap.
    let dc = DelayControl {
        skip: Mutex::new(false),
        wake: Condvar::new(),
        pending_chars: AtomicUsize::new(1000),
        max_latency_nanos: AtomicU64::new(500_000_000),
        drain_snapshot: AtomicUsize::new(0),
    };

    assert_eq!(
        dc.effective_delay(Duration::from_millis(3)),
        Duration::from_micros(500),
    );
}

#[test]
fn effective_delay_in_drain_mode_uses_snapshot_floor() {
    // Drain snapshot was taken at 1000 pending. Pending has since dropped
    // to 50, but the controller still divides by 1000 (so delay stays at
    // 500us instead of rising back toward the cap).
    let dc = DelayControl {
        skip: Mutex::new(false),
        wake: Condvar::new(),
        pending_chars: AtomicUsize::new(50),
        max_latency_nanos: AtomicU64::new(500_000_000),
        drain_snapshot: AtomicUsize::new(1000),
    };

    assert_eq!(
        dc.effective_delay(Duration::from_millis(3)),
        Duration::from_micros(500),
    );
}

#[test]
fn effective_delay_in_drain_mode_can_speed_up_further() {
    // Drain snapshot at 100, but in the meantime more typewriter content
    // arrived and pushed pending to 1000. Since denom = max(snapshot,
    // pending), the controller speeds up to the new floor rather than
    // sticking with the old drain pace. This codifies that any new
    // typewriter task is also expected to clear the snapshot via
    // `track_pending`; the max() is just a safety net.
    let dc = DelayControl {
        skip: Mutex::new(false),
        wake: Condvar::new(),
        pending_chars: AtomicUsize::new(1000),
        max_latency_nanos: AtomicU64::new(500_000_000),
        drain_snapshot: AtomicUsize::new(100),
    };

    assert_eq!(
        dc.effective_delay(Duration::from_millis(3)),
        Duration::from_micros(500),
    );
}

#[test]
fn visible_char_count_ignores_ansi_and_control() {
    assert_eq!(visible_char_count("hello"), 5);
    assert_eq!(visible_char_count("\x1b[1mhello\x1b[0m"), 5);
    assert_eq!(visible_char_count("\x1b[1m\x1b[31m\x1b[0m"), 0);
    assert_eq!(visible_char_count("a\nb"), 2);
}

#[test]
fn release_pending_saturates_at_zero() {
    let dc = DelayControl {
        skip: Mutex::new(false),
        wake: Condvar::new(),
        pending_chars: AtomicUsize::new(3),
        max_latency_nanos: AtomicU64::new(0),
        drain_snapshot: AtomicUsize::new(0),
    };

    release_pending(&dc, 10);
    assert_eq!(dc.pending_chars.load(Ordering::Relaxed), 0);
}

#[test]
fn mark_typewriter_drained_snapshots_pending() {
    let printer = Printer::sink();
    printer.set_max_latency(Duration::from_millis(500));

    // Queue typewriter content without letting the worker drain it: use
    // a delay so big the worker would still be on the first character.
    printer.print("hello".typewriter(Duration::from_mins(1)));
    printer.mark_typewriter_drained();

    assert!(
        printer.delay_control.drain_snapshot.load(Ordering::Relaxed) > 0,
        "drain snapshot must capture the pending count",
    );

    // Drain via flush_instant so the test doesn't hang on the 60s sleep.
    printer.flush_instant();
}

#[test]
fn new_typewriter_task_clears_drain_snapshot() {
    let printer = Printer::sink();
    printer.set_max_latency(Duration::from_millis(500));

    printer.print("hello".typewriter(Duration::from_mins(1)));
    printer.mark_typewriter_drained();
    assert!(printer.delay_control.drain_snapshot.load(Ordering::Relaxed) > 0);

    // Any new typewriter enqueue should reset the snapshot: the producer
    // is no longer idle.
    printer.print("more".typewriter(Duration::from_mins(1)));
    assert_eq!(
        printer.delay_control.drain_snapshot.load(Ordering::Relaxed),
        0,
    );

    printer.flush_instant();
}

#[test]
fn track_pending_ignores_instant_tasks() {
    let printer = Printer::sink();
    printer.set_max_latency(Duration::from_millis(500));

    printer.print("no counter for me");
    printer.flush();

    assert_eq!(
        printer.delay_control.pending_chars.load(Ordering::Relaxed),
        0,
    );
}

#[test]
fn bounded_latency_controller_drains_large_queue_quickly() {
    // Without the controller, 200 chars at 50ms cap would take ~10s.
    // With max_latency=200ms and 200 chars: delay = min(50ms, 200ms/200) =
    // 1ms. Total ≈ 200ms. Allow generous slack for slow CI machines.
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);
    printer.set_max_latency(Duration::from_millis(200));

    let content = "x".repeat(200);
    let start = std::time::Instant::now();
    printer.print(content.typewriter(Duration::from_millis(50)));
    printer.flush();
    let elapsed = start.elapsed();

    assert_eq!(out.lock().len(), 200);
    assert!(
        elapsed < Duration::from_secs(2),
        "bounded-latency controller should drain in well under 2s, took {elapsed:?}"
    );
}

/// A memory printer that behaves as if stderr were an 80-column terminal.
fn region_printer() -> (Printer, SharedBuffer, SharedBuffer) {
    let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = printer.with_terminal(TerminalCapability::interactive(Some(80)));

    (printer, out, err)
}

/// A region that is due the moment it is claimed.
fn waiting_style() -> RegionStyle {
    RegionStyle::new(Duration::ZERO, Duration::from_millis(10), |_, detail| {
        detail.map_or_else(|| "waiting".to_owned(), |d| format!("waiting: {d}"))
    })
}

#[test]
fn a_claimed_region_draws_on_the_chrome_channel() {
    let (printer, out, err) = region_printer();

    let region = printer.status_region(waiting_style());
    printer.flush();

    assert!(region.is_active());
    assert_eq!(*err.lock(), "\r\x1b[Kwaiting");
    assert!(out.lock().is_empty(), "a region is chrome, never stdout");
}

#[test]
fn regions_are_inert_without_an_interactive_stderr() {
    // The default capability models a piped stderr, which is what every
    // memory and sink printer gets.
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);

    let region = printer.status_region(waiting_style());
    region.set_detail("still nothing");
    printer.flush();

    assert!(!region.is_active());
    assert!(err.lock().is_empty());
}

#[test]
fn regions_are_inert_in_a_non_pretty_format() {
    let (printer, _out, err) = Printer::memory(OutputFormat::Text);
    let printer = printer.with_terminal(TerminalCapability::interactive(Some(80)));

    let region = printer.status_region(waiting_style());
    printer.flush();

    assert!(!region.is_active());
    assert!(err.lock().is_empty());
}

#[test]
fn regions_are_inert_while_logs_go_to_stderr() {
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = printer
        .with_terminal(TerminalCapability::interactive(Some(80)))
        .with_stderr_logging(true);

    let region = printer.status_region(waiting_style());
    printer.flush();

    assert!(!region.is_active());
    assert!(err.lock().is_empty());
}

#[test]
fn window_rows_follow_the_terminal_height() {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer =
        printer.with_terminal(TerminalCapability::interactive(Some(80)).with_rows(Some(24)));

    assert_eq!(printer.window_rows(OutputLines::Rows(8)), 8);
    // Two rows stay free of the window: the status row, and one of context.
    assert_eq!(printer.window_rows(OutputLines::Rows(40)), 22);
    assert_eq!(printer.window_rows(OutputLines::Auto), 2);
    assert_eq!(printer.window_rows(OutputLines::Off), 0);
}

#[test]
fn an_automatic_window_has_no_rows_below_ten_terminal_rows() {
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let printer =
        printer.with_terminal(TerminalCapability::interactive(Some(80)).with_rows(Some(9)));

    assert_eq!(printer.window_rows(OutputLines::Auto), 0);
}

#[test]
fn a_terminal_of_unknown_height_has_no_window_rows() {
    let (printer, _out, _err) = region_printer();

    assert_eq!(printer.window_rows(OutputLines::Rows(8)), 0);
}

/// Every printer that hands out an inert region has no window rows either.
#[test]
fn window_rows_are_zero_where_regions_cannot_render() {
    let terminal = TerminalCapability::interactive(Some(80)).with_rows(Some(24));

    let (piped, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    assert_eq!(piped.window_rows(OutputLines::Rows(8)), 0);

    let (plain, _out, _err) = Printer::memory(OutputFormat::Text);
    let plain = plain.with_terminal(terminal);
    assert_eq!(plain.window_rows(OutputLines::Rows(8)), 0);

    let (logging, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let logging = logging.with_terminal(terminal).with_stderr_logging(true);
    assert_eq!(logging.window_rows(OutputLines::Rows(8)), 0);

    let (quiet, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let quiet = quiet.with_terminal(terminal).with_chrome(Chrome::Silenced);
    assert_eq!(quiet.window_rows(OutputLines::Rows(8)), 0);
}

#[test]
fn dropping_the_handle_erases_the_row() {
    let (printer, _out, err) = region_printer();

    let region = printer.status_region(waiting_style());
    printer.flush();
    drop(region);
    printer.flush();

    assert_eq!(*err.lock(), "\r\x1b[Kwaiting\r\x1b[K");
}

#[test]
fn chrome_writes_erase_the_region_and_redraw_after_it() {
    let (printer, _out, err) = region_printer();

    let _region = printer.status_region(waiting_style());
    printer.flush();
    printer.eprintln("a persistent line");
    printer.flush();

    assert_eq!(
        *err.lock(),
        "\r\x1b[Kwaiting\r\x1b[Ka persistent line\n\r\x1b[Kwaiting"
    );
}

#[test]
fn stdout_writes_erase_the_region_and_redraw_after_it() {
    let (printer, out, err) = region_printer();

    let _region = printer.status_region(waiting_style());
    printer.flush();
    printer.println("an answer");
    printer.flush();

    assert_eq!(*out.lock(), "an answer\n");
    assert_eq!(*err.lock(), "\r\x1b[Kwaiting\r\x1b[K\r\x1b[Kwaiting");
}

#[test]
fn a_row_is_not_painted_over_an_unfinished_line() {
    // `write!` sends one task per `write_str`, so `writeln!(w, "see: {}", path)`
    // arrives as three. A row painted after the first would start with
    // `\r\x1b[K` and erase the text it was meant to sit below.
    let (printer, _out, err) = region_printer();

    let _region = printer.status_region(waiting_style());
    printer.flush();
    err.lock().clear();

    let mut writer = printer.err_writer();
    write!(writer, "see: ").unwrap();
    printer.flush();
    assert_eq!(
        *err.lock(),
        "\r\x1b[Ksee: ",
        "the row is erased for the write and not redrawn over it"
    );

    write!(writer, "/tmp/result.txt").unwrap();
    printer.flush();
    assert_eq!(*err.lock(), "\r\x1b[Ksee: /tmp/result.txt");

    // The newline finishes the line, so the row is free to come back.
    writeln!(writer).unwrap();
    printer.flush();
    assert_eq!(*err.lock(), "\r\x1b[Ksee: /tmp/result.txt\n\r\x1b[Kwaiting");
}

#[test]
fn an_unfinished_line_stops_the_region_ticking() {
    // Waking on the interval to paint nothing is work for no one; the worker
    // blocks until a later write finishes the line.
    let (printer, _out, err) = region_printer();

    let _region = printer.status_region(RegionStyle::new(
        Duration::ZERO,
        Duration::from_millis(10),
        |secs, _| format!("{secs:.1}s"),
    ));
    printer.flush();

    write!(printer.err_writer(), "mid-line").unwrap();
    printer.flush();
    err.lock().clear();

    thread::sleep(Duration::from_millis(150));
    printer.flush();

    assert!(
        err.lock().is_empty(),
        "no frame may land while the cursor sits mid-row: {:?}",
        *err.lock()
    );
}

#[test]
fn an_empty_print_leaves_the_region_alone() {
    let (printer, _out, err) = region_printer();

    let _region = printer.status_region(waiting_style());
    printer.flush();
    printer.print("");
    printer.flush();

    assert_eq!(*err.lock(), "\r\x1b[Kwaiting");
}

#[test]
fn setting_a_detail_repaints_the_row() {
    let (printer, _out, err) = region_printer();

    let region = printer.status_region(waiting_style());
    printer.flush();
    region.detail().set("bookworm");
    printer.flush();

    assert_eq!(*err.lock(), "\r\x1b[Kwaiting\r\x1b[Kwaiting: bookworm");
}

#[test]
fn releasing_a_shaded_region_leaves_no_paint_behind() {
    let (printer, _out, err) = region_printer();

    let region = printer.status_region(waiting_style());
    region.background().set("48;5;236");
    printer.flush();
    drop(region);
    printer.flush();

    // The row is shaded while the region owns it, and the release clears it to
    // the terminal default. A background on the erase would paint the row to
    // the right edge instead, and whatever wrote there next (including the
    // shell prompt after `jp` exits) would sit in front of that paint.
    assert_eq!(
        *err.lock(),
        "\r\x1b[Kwaiting\r\x1b[48;5;236m\x1b[Kwaiting\x1b[49m\r\x1b[K"
    );
}

#[test]
fn the_region_ticks_on_its_own() {
    let (printer, _out, err) = region_printer();

    let _region = printer.status_region(RegionStyle::new(
        Duration::ZERO,
        Duration::from_millis(10),
        |secs, _| format!("{secs:.1}s"),
    ));
    thread::sleep(Duration::from_millis(150));
    printer.flush();

    let frames = err.lock().matches("\r\x1b[K").count();
    assert!(
        frames >= 2,
        "the worker must redraw without being prompted; saw {frames} frame(s)"
    );
}

#[test]
fn a_delayed_region_stays_hidden() {
    let (printer, _out, err) = region_printer();

    let _region = printer.status_region(RegionStyle::new(
        Duration::from_mins(1),
        Duration::from_millis(10),
        |_, _| "too soon".to_owned(),
    ));
    printer.flush();

    assert!(err.lock().is_empty());
}

#[test]
fn claims_stack_and_releasing_the_top_re_exposes_the_one_below() {
    let (printer, _out, err) = region_printer();

    let _outer = printer.status_region(waiting_style());
    printer.flush();

    let inner = printer.status_region(RegionStyle::new(
        Duration::ZERO,
        Duration::from_millis(10),
        |_, _| "running tool".to_owned(),
    ));
    printer.flush();
    assert_eq!(*err.lock(), "\r\x1b[Kwaiting\r\x1b[K\r\x1b[Krunning tool");

    err.lock().clear();
    drop(inner);
    printer.flush();

    assert_eq!(*err.lock(), "\r\x1b[K\r\x1b[Kwaiting");
}

#[test]
fn acquiring_a_prompt_writer_drains_the_queue_first() {
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);

    // A per-character delay long enough that the worker is certainly still
    // inside the task, standing in for the stream output a tool call's chrome
    // is queued behind.
    printer.print("queued content\n".typewriter(Duration::from_secs(10)));

    // No flush: acquisition is the barrier. A widget changes the terminal mode
    // and takes the cursor directly, neither of which travels through the
    // printer's queue, so anything still in it would land on a terminal the
    // widget has already reconfigured: line feeds with no carriage return,
    // under a cursor the widget believes it owns.
    let start = Instant::now();
    let _prompt = printer.prompt_writer();
    let elapsed = start.elapsed();

    assert_eq!(*out.lock(), "queued content\n");
    assert!(
        elapsed < Duration::from_secs(1),
        "acquisition must skip typewriter delays, took {elapsed:?}"
    );
}

#[test]
fn acquiring_an_owned_prompt_writer_drains_the_queue_first() {
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);

    printer.print("queued content\n".typewriter(Duration::from_secs(10)));

    let _prompt = printer.owned_prompt_writer();

    assert_eq!(*out.lock(), "queued content\n");
}

#[test]
fn a_prompt_writer_erases_the_region_before_it_returns() {
    let (printer, _out, err) = region_printer();

    let _region = printer.status_region(waiting_style());
    printer.flush();
    err.lock().clear();

    // No flush, for the same reason `suspend_status` blocks: the rows have to
    // be gone by the time the widget paints, and the widget does not paint
    // through the printer.
    let _prompt = printer.prompt_writer();
    assert_eq!(*err.lock(), "\r\x1b[K");
}

#[test]
fn a_prompt_writer_suspends_the_region_for_its_lifetime() {
    let (printer, _out, err) = region_printer();

    let region = printer.status_region(waiting_style());
    printer.flush();
    err.lock().clear();

    {
        let _prompt = printer.prompt_writer();
        printer.flush();
        // Nothing repaints while a widget owns the cursor, not even a detail
        // update the client pushes mid-prompt.
        region.detail().set("bookworm");
        printer.flush();
        assert_eq!(*err.lock(), "\r\x1b[K");
    }

    printer.flush();
    assert_eq!(*err.lock(), "\r\x1b[K\r\x1b[Kwaiting: bookworm");
}

#[test]
fn a_prompt_that_ends_mid_line_does_not_hold_the_region_hostage() {
    // A prompt widget owns the cursor and routinely leaves it mid-row. That is
    // the widget's business, not the region's: the suspension is what kept the
    // rows away, and when it lifts the region starts fresh. Treating the
    // prompt's last write as unfinished content keeps the region hidden until
    // something newline-terminated happens by, which may be a whole tool
    // execution later.
    let (printer, _out, err) = region_printer();

    let _region = printer.status_region(waiting_style());
    printer.flush();
    err.lock().clear();

    {
        let mut prompt = printer.prompt_writer();
        write!(prompt, "Deliver result? [y/n] ").unwrap();
        printer.flush();
    }

    printer.flush();
    assert!(
        err.lock().ends_with("waiting"),
        "the row must return when the prompt releases the terminal, got {:?}",
        *err.lock()
    );
}

#[test]
fn output_produced_while_a_prompt_is_open_waits_for_it() {
    let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);

    {
        let mut prompt = printer.prompt_writer();
        write!(prompt, "Run local shell tool? [y/n] ").unwrap();

        // A streaming response, an MCP server's stderr, a title generator: all
        // of them keep producing while the user thinks about the question.
        printer.println("assistant content");
        printer.eprintln("chrome");
        printer.flush();

        assert_eq!(
            *out.lock(),
            "Run local shell tool? [y/n] ",
            "only the widget writes while it owns the terminal"
        );
        assert_eq!(*err.lock(), "");
    }

    printer.flush();
    assert_eq!(
        *out.lock(),
        "Run local shell tool? [y/n] assistant content\n"
    );
    assert_eq!(*err.lock(), "chrome\n");
}

#[test]
fn a_nested_prompt_does_not_release_the_outer_hold() {
    // A permission prompt holds its writer and opens the inline reply widget
    // on top of it, so sessions nest. The terminal comes back when the
    // outermost one gives it back, not the first.
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);

    let outer = printer.prompt_writer();
    {
        let _inner = printer.owned_prompt_writer();
        printer.println("assistant content");
    }

    printer.flush();
    assert_eq!(*out.lock(), "", "the outer session still owns the terminal");

    drop(outer);
    printer.flush();
    assert_eq!(*out.lock(), "assistant content\n");
}

#[test]
fn a_nested_acquisition_does_not_flush_held_output() {
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);

    let _outer = printer.prompt_writer();
    printer.println("assistant content");

    // Acquisition drains the queue instantly, which must not mean pushing held
    // output onto the screen a widget is already drawing on.
    let _inner = printer.owned_prompt_writer();

    assert_eq!(*out.lock(), "");
}

#[test]
fn output_held_by_a_prompt_is_not_lost_at_shutdown() {
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);

    let _prompt = printer.prompt_writer();
    printer.println("assistant content");
    printer.shutdown();

    assert_eq!(
        *out.lock(),
        "assistant content\n",
        "held output is deferred, not discarded"
    );
}

/// A full-width reasoning-region background.
fn shaded_region() -> DefaultBackground {
    DefaultBackground {
        color: Color::Ansi256(236),
        fill: BackgroundFill::Terminal,
    }
}

#[test]
fn a_prompt_inside_a_shaded_region_carries_its_background() {
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    printer.set_prompt_background(Some(shaded_region()));

    {
        let mut prompt = printer.prompt_writer();
        write!(prompt, "Run local shell tool?").unwrap();
    }
    printer.flush();

    // The background is asserted before the text and closed once the widget is
    // done with the terminal, so the row is shaded and nothing after it is.
    assert_eq!(*out.lock(), "\x1b[48;5;236mRun local shell tool?\x1b[49m");
}

#[test]
fn an_owned_prompt_writer_carries_the_background_too() {
    // The inline reply widget owns its output stream, so it takes this writer
    // rather than the borrowed one. Both are prompts and both are inside the
    // region.
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    printer.set_prompt_background(Some(shaded_region()));

    {
        let mut prompt = printer.owned_prompt_writer();
        write!(prompt, "Edit arguments").unwrap();
    }
    printer.flush();

    assert_eq!(*out.lock(), "\x1b[48;5;236mEdit arguments\x1b[49m");
}

#[test]
fn an_owned_prompt_writer_keeps_a_crlf_line_intact() {
    // The inline reply widget paints in raw mode, where a bare `\n` does not
    // return to column zero, so `reedline` coerces every buffer newline to
    // `\r\n` before it reaches this writer. Seeded with pretty-printed tool
    // arguments, that is most of what it writes.
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    printer.set_prompt_background(Some(shaded_region()));

    {
        let mut prompt = printer.owned_prompt_writer();
        write!(prompt, "{{\r\n  \"path\": \"src/lib.rs\"\r\n}}").unwrap();
    }
    printer.flush();

    // Each line is filled from where its own content ends, ahead of the `\r`
    // that puts the cursor back at the margin.
    assert_eq!(
        *out.lock(),
        "\x1b[48;5;236m{\x1b[K\x1b[49m\r\n\x1b[48;5;236m  \"path\": \
         \"src/lib.rs\"\x1b[K\x1b[49m\r\n\x1b[48;5;236m}\x1b[49m"
    );
}

#[test]
fn a_prompt_outside_a_shaded_region_is_unshaded() {
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);

    {
        let mut prompt = printer.prompt_writer();
        write!(prompt, "Run local shell tool?").unwrap();
    }
    printer.flush();

    assert_eq!(*out.lock(), "Run local shell tool?");
}

#[test]
fn clearing_the_background_unshades_later_prompts() {
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);

    printer.set_prompt_background(Some(shaded_region()));
    drop(printer.prompt_writer());
    printer.set_prompt_background(None);

    {
        let mut prompt = printer.prompt_writer();
        write!(prompt, "after").unwrap();
    }
    printer.flush();

    assert_eq!(*out.lock(), "after");
}

#[test]
fn an_abandoned_prompt_still_closes_its_background() {
    // A widget can end by `Ctrl+C` or by an error, neither of which returns
    // through the normal path. The close lives in `Drop` so the background
    // cannot outlive the prompt and paint whatever is printed next.
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    printer.set_prompt_background(Some(shaded_region()));

    {
        let mut prompt = printer.prompt_writer();
        write!(prompt, "Deliver result?").unwrap();
        // No further writes: the prompt is abandoned mid-session.
    }
    printer.set_prompt_background(None);
    printer.println("after");
    printer.flush();

    assert_eq!(*out.lock(), "\x1b[48;5;236mDeliver result?\x1b[49mafter\n");
}

#[test]
fn flushing_a_shaded_prompt_waits_for_the_printer() {
    // A widget flushes its writer before it reads a key, and on this path a
    // flush is a barrier rather than a buffer drain: the bytes have to have
    // landed before the widget takes the cursor and the terminal's mode.
    // Shading decorates that writer and must not swallow it.
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    printer.set_prompt_background(Some(shaded_region()));

    let mut prompt = printer.prompt_writer();

    // Queued after acquisition drained the printer, and slow enough that the
    // worker is certainly still inside it.
    printer.print("slow".typewriter(Duration::from_millis(100)));

    write!(prompt, "Run local shell tool?").unwrap();
    io::Write::flush(&mut prompt).unwrap();

    // Deliberately no `printer.flush()`, which is the assertion.
    assert!(
        out.lock().contains("Run local shell tool?"),
        "flushing the prompt must drain the printer, got {:?}",
        *out.lock()
    );
}

#[test]
fn a_prompt_notice_on_the_chrome_stream_is_not_held() {
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);

    let _prompt = printer.prompt_writer();
    printer.eprintln("chrome");
    printer.prompt_eprintln("⚠ Couldn't open your editor.");
    printer.flush();

    // The notice explains the question the widget is asking, so it goes out
    // while the widget is still asking it. The chrome around it waits.
    assert_eq!(*err.lock(), "⚠ Couldn't open your editor.\n");
}

#[test]
fn suspend_status_erases_before_it_returns() {
    let (printer, _out, err) = region_printer();

    let _region = printer.status_region(waiting_style());
    printer.flush();
    err.lock().clear();

    // No flush: the guard only returns once the worker has applied the
    // suspension, which is what makes it safe to hand the terminal to a child
    // process.
    let guard = printer.suspend_status();
    assert_eq!(*err.lock(), "\r\x1b[K");

    drop(guard);
    printer.flush();
    assert_eq!(*err.lock(), "\r\x1b[K\r\x1b[Kwaiting");
}

#[test]
fn shutdown_erases_the_region() {
    let (printer, _out, err) = region_printer();

    let _region = printer.status_region(waiting_style());
    printer.flush();
    printer.shutdown();

    assert_eq!(*err.lock(), "\r\x1b[Kwaiting\r\x1b[K");
}

#[test]
fn a_burst_of_pushes_shows_only_the_newest_lines() {
    const PUSHES: usize = 500;

    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer =
        printer.with_terminal(TerminalCapability::interactive(Some(80)).with_rows(Some(24)));

    let region = printer.status_region(
        RegionStyle::new(Duration::ZERO, Duration::from_mins(1), |_, _| {
            "* status".to_owned()
        })
        .with_output(OutputLines::Rows(2)),
    );
    printer.flush();
    err.lock().clear();

    let sink = region.source("build");
    for n in 1..=PUSHES {
        sink.push(format!("line {n}"));
    }
    printer.flush();

    // The buffer holds far more than the window shows, and the worker paints
    // whenever it gets scheduled, so `err` accumulates a frame per paint rather
    // than one screen. How many, and which lines each caught mid-burst, is the
    // scheduler's business.
    //
    // What has to hold is the paint that lands last: the window is a tail of
    // the buffer, so it shows the newest two lines and nothing older. The tick
    // interval is a minute out, so that frame came from a refresh.
    //
    // Match from the cursor-up sequence onward: if this frame also grew the
    // block, it prefixes newlines after hiding the cursor, which depends on
    // whether an earlier paint already saw the burst.
    let chrome = err.lock().clone();
    let last = format!(
        "\x1b[2A\r\x1b[Kline {}\n\r\x1b[Kline {PUSHES}\n\r\x1b[K* status\x1b[?25h",
        PUSHES - 1
    );
    assert!(
        chrome.ends_with(&last),
        "the last frame must be {last:?}, got {chrome:?}"
    );
}

#[test]
fn rows_are_bounded_to_the_terminal_width() {
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = printer.with_terminal(TerminalCapability::interactive(Some(8)));

    let _region = printer.status_region(RegionStyle::new(
        Duration::ZERO,
        Duration::from_millis(10),
        |_, _| "far too wide for this terminal".to_owned(),
    ));
    printer.flush();

    assert_eq!(*err.lock(), "\r\x1b[Kfar too ");
}

#[test]
fn static_behavior_preserved_when_max_latency_unset() {
    // Without max_latency, the worker uses the per-task cap directly.
    // 20 chars at 5ms = ~100ms; 0 max_latency (the default) means no speed-up.
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);

    let content = "y".repeat(20);
    let start = std::time::Instant::now();
    printer.print(content.typewriter(Duration::from_millis(5)));
    printer.flush();
    let elapsed = start.elapsed();

    assert_eq!(out.lock().len(), 20);
    assert!(
        elapsed >= Duration::from_millis(50),
        "static-delay behavior must be preserved (no controller speed-up); elapsed {elapsed:?}",
    );
}

// --- chrome ------------------------------------------------------------------

// A silenced channel drops chrome and nothing else: command output and the
// assistant's response are data, and keep their stream.
#[test]
fn silenced_chrome_drops_stderr_and_keeps_stdout() {
    let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = printer.with_chrome(Chrome::Silenced);

    printer.println("data");
    printer.eprintln("a status line");
    printer.eprint(".");
    printer.flush();

    assert_eq!(*out.lock(), "data\n");
    assert_eq!(*err.lock(), "");
}

// Writer output reaches the worker without passing `Printer::send`, so it
// needs its own guard. The retry notice and the status timer both write this
// way.
#[test]
fn silenced_chrome_drops_writer_output() {
    let (printer, _, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = printer.with_chrome(Chrome::Silenced);

    writeln!(printer.err_writer(), "waiting 3s").unwrap();
    printer.flush();

    assert_eq!(*err.lock(), "");
}

// An error is not chrome: `--quiet` removes the run's commentary on itself, not
// the report that it failed.
#[test]
fn silenced_chrome_keeps_errors() {
    let (printer, _, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = printer.with_chrome(Chrome::Silenced);

    printer.eprintln("a status line");
    printer.error_println("the plugin failed");
    printer.flush();

    assert_eq!(*err.lock(), "the plugin failed\n");
}

#[test]
fn an_error_under_json_is_a_message_record() {
    let (printer, _, err) = Printer::memory(OutputFormat::Json);

    printer.error_println("the plugin failed");
    printer.flush();

    assert_eq!(*err.lock(), "{\"message\":\"the plugin failed\"}\n");
}

// An error that is its own record is written as-is, and still survives
// `--quiet`.
#[test]
fn a_raw_error_is_not_wrapped_and_survives_silenced_chrome() {
    let (printer, _, err) = Printer::memory(OutputFormat::Json);
    let printer = printer.with_chrome(Chrome::Silenced);

    printer.error_println_raw("{\"code\":1}");
    printer.flush();

    assert_eq!(*err.lock(), "{\"code\":1}\n");
}

// Renderers hold clones of the printer, and a clone that printed chrome would
// reopen the channel the flag closed.
#[test]
fn silenced_chrome_survives_a_clone() {
    let (printer, _, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = printer.with_chrome(Chrome::Silenced);

    let renderer = printer.clone();
    renderer.eprintln("a status line");
    printer.flush();

    assert_eq!(*err.lock(), "");
}

// Stdout is not chrome, so a silenced channel leaves the writer over it alone.
#[test]
fn silenced_chrome_leaves_the_out_writer_alone() {
    let (printer, out, _) = Printer::memory(OutputFormat::TextPretty);
    let printer = printer.with_chrome(Chrome::Silenced);

    writeln!(out_writer(&printer), "data").unwrap();
    printer.flush();

    assert_eq!(*out.lock(), "data\n");
}

// A question's own context is not chrome. Silencing chrome must not leave a run
// blocking on a question whose subject it withheld, which is what happens when
// the identity of a binary awaiting approval travels as chrome.
// A memory printer has no tty, so the prompt stream falls back to stdout.
#[test]
fn silenced_chrome_leaves_the_prompt_channel_alone() {
    let (printer, out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = printer.with_chrome(Chrome::Silenced);

    printer.prompt_println("  \u{2192} Found jp-serve on $PATH (/usr/local/bin/jp-serve)");
    printer.eprintln("a status line");
    printer.flush();

    assert_eq!(
        *out.lock(),
        "  \u{2192} Found jp-serve on $PATH (/usr/local/bin/jp-serve)\n"
    );
    assert_eq!(*err.lock(), "");
}

// A prompt is not data, so it carries no JSON envelope even when the run's
// output format is JSON.
#[test]
fn a_prompt_line_is_never_wrapped_as_json() {
    let (printer, out, _) = Printer::memory(OutputFormat::Json);

    printer.prompt_println("Install it?");
    printer.flush();

    assert_eq!(*out.lock(), "Install it?\n");
}

// A repaint needs somewhere to land and someone to see it. Callers asking
// whether to do the work behind one get both answers from one question.
#[test]
fn chrome_repaints_only_when_shown_and_not_json() {
    let (text, _, _) = Printer::memory(OutputFormat::TextPretty);
    let (json, _, _) = Printer::memory(OutputFormat::Json);
    let (silenced, _, _) = Printer::memory(OutputFormat::TextPretty);
    let silenced = silenced.with_chrome(Chrome::Silenced);

    assert!(text.chrome_repaints());
    assert!(!json.chrome_repaints());
    assert!(!silenced.chrome_repaints());
}
