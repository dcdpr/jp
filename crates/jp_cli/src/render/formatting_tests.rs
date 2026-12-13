use jp_printer::{OutputFormat, SharedBuffer, TerminalCapability};

use super::*;

/// An indicator on an 80-column terminal, showing the moment a block is held
/// and ticking too rarely to add a frame during a test.
fn indicator(show: bool) -> (FormattingIndicator, Arc<Printer>, SharedBuffer) {
    let (printer, _out, err) = Printer::memory(OutputFormat::TextPretty);
    let printer = Arc::new(printer.with_terminal(TerminalCapability::interactive(Some(80))));
    let config = ProgressConfig {
        show,
        delay_secs: 0,
        interval_ms: 60_000,
    };

    (
        FormattingIndicator::new(printer.clone(), config),
        printer,
        err,
    )
}

#[test]
fn a_held_table_shows_its_rows_and_is_erased_once_printed() {
    let (mut indicator, printer, err) = indicator(true);

    indicator.update(Some(HeldBlock::Table { rows: 3 }));
    printer.flush();
    assert_eq!(
        *err.lock(),
        "\r\x1b[K⏱ Formatting… 0.0s\r\x1b[K⏱ Formatting… 0.0s (table, 3 rows)"
    );

    err.lock().clear();
    indicator.update(None);
    printer.flush();
    assert_eq!(*err.lock(), "\r\x1b[K");
    assert!(!indicator.is_active());
}

#[test]
fn an_unchanged_block_keeps_its_row_and_clock() {
    let (mut indicator, printer, err) = indicator(true);
    indicator.update(Some(HeldBlock::ListItem));
    printer.flush();
    err.lock().clear();

    // The same block held after another chunk sends nothing: no new claim
    // restarting the clock, no repeated detail.
    indicator.update(Some(HeldBlock::ListItem));
    printer.flush();

    assert_eq!(*err.lock(), "");
}

#[test]
fn each_held_block_kind_is_described() {
    assert_eq!(
        describe(HeldBlock::Table { rows: 1 }).as_deref(),
        Some("table, 1 row")
    );
    assert_eq!(
        describe(HeldBlock::Table { rows: 20 }).as_deref(),
        Some("table, 20 rows")
    );
    assert_eq!(describe(HeldBlock::ListItem).as_deref(), Some("list item"));
    assert_eq!(
        describe(HeldBlock::IndentedCode).as_deref(),
        Some("code block")
    );
    assert_eq!(describe(HeldBlock::Html).as_deref(), Some("HTML block"));
}

#[test]
fn a_disabled_indicator_claims_nothing() {
    let (mut indicator, printer, err) = indicator(false);

    indicator.update(Some(HeldBlock::Html));
    printer.flush();

    assert!(!indicator.is_active());
    assert_eq!(*err.lock(), "");
}
