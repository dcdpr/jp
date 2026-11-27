use camino_tempfile::tempdir;
use jp_clock::ManualClock;
use jp_config::style::Sanitization;
use jp_printer::{OutputFormat, SharedBuffer};

use super::*;

#[path = "test_support.rs"]
pub(crate) mod test_support;

/// A context under `config`, printing pretty output to the returned buffer.
fn setup(config: AppConfig) -> (Ctx, SharedBuffer) {
    let tmp = tempdir().unwrap();
    let workspace = Workspace::in_memory(tmp.path());
    let (printer, out, _err) = Printer::memory(OutputFormat::TextPretty);
    let ctx = Ctx::new(
        ExecutionContext::for_workspace(&workspace),
        workspace,
        None,
        Runtime::new().unwrap(),
        Globals::default(),
        config,
        None,
        printer,
        Arc::new(ManualClock::default()),
    );

    (ctx, out)
}

/// The test config with `style.sanitize` set to `sanitize`.
fn config_with(sanitize: Sanitization) -> AppConfig {
    let mut config = AppConfig::new_test();
    config.style.sanitize = sanitize;
    config
}

#[test]
fn the_printer_filters_the_way_style_sanitize_asks() {
    // Every command prints through this printer, including the ones that never
    // filter their own output.
    let (ctx, out) = setup(config_with(Sanitization::Visualize));

    ctx.printer.print("a\x1b[2Jb");
    ctx.printer.flush();

    assert_eq!(*out.lock(), "a\u{241b}b");
}

#[test]
fn a_swapped_config_changes_how_the_printer_filters() {
    let (mut ctx, out) = setup(config_with(Sanitization::Strip));

    ctx.swap_config(Arc::new(config_with(Sanitization::Off)));
    ctx.printer.print("a\x1b[2Jb");
    ctx.printer.flush();

    assert_eq!(*out.lock(), "a\x1b[2Jb");
}

#[test]
fn the_context_reads_the_time_from_its_clock() {
    let tmp = tempdir().unwrap();
    let workspace = Workspace::in_memory(tmp.path());
    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let clock = Arc::new(ManualClock::default());
    let ctx = Ctx::new(
        ExecutionContext::for_workspace(&workspace),
        workspace,
        None,
        Runtime::new().unwrap(),
        Globals::default(),
        AppConfig::new_test(),
        None,
        printer,
        clock.clone(),
    );

    clock.set("2025-06-15T12:00:00.25Z".parse().unwrap());

    assert_eq!(ctx.now().to_rfc3339(), "2025-06-15T12:00:00.250+00:00");
}

/// jiff gives an instant a quarter second before the epoch as -0s and -0.25s;
/// chrono wants it as -1s and +0.75s.
#[test]
fn a_reading_before_the_epoch_converts_to_the_same_instant() {
    let now: Timestamp = "1969-12-31T23:59:59.75Z".parse().unwrap();

    assert_eq!(to_chrono(now).to_rfc3339(), "1969-12-31T23:59:59.750+00:00");
}
