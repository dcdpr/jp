use std::path::PathBuf;

use jp_config::{
    meta::{UnknownFieldAction, UnknownFieldOverrides},
    unknown::Source,
};
use jp_printer::OutputFormat;
use pretty_assertions::assert_eq;

use super::*;

fn field(path: &str, source: Source) -> UnknownField {
    UnknownField {
        path: path.split('.').map(str::to_owned).collect(),
        unsplit_tail: false,
        source,
    }
}

fn file() -> Source {
    Source::File(PathBuf::from("/w/.jp/config.toml"))
}

#[test]
fn notify_prints_one_line_per_field_on_stderr() {
    let (printer, out, err) = Printer::memory(OutputFormat::Text);

    UnknownFieldNotices::default().notify(&printer, &[
        field("assistant.nmae", file()),
        field("style.gone", Source::Env("JP_CFG_STYLE_GONE".to_owned())),
        field("editor.cdm", Source::Cfg),
        field("assistant.nmae", Source::QueryDraft),
    ]);
    printer.flush();

    assert_eq!(
        *err.lock(),
        "Ignoring unknown configuration field `assistant.nmae` in /w/.jp/config.toml.\nIgnoring \
         unknown configuration field `style.gone` in `JP_CFG_STYLE_GONE`.\nIgnoring unknown \
         configuration field `editor.cdm` in a `--cfg` argument.\nIgnoring unknown configuration \
         field `assistant.nmae` in the query's configuration block.\n"
    );
    assert_eq!(*out.lock(), "");
}

/// A plugin host reads the configuration again for every request, and the
/// second read finds the same key the first one named.
#[test]
fn notify_names_a_field_once_across_calls() {
    let (printer, _out, err) = Printer::memory(OutputFormat::Text);
    let notices = UnknownFieldNotices::default();

    notices.notify(&printer, &[field("assistant.nmae", file())]);
    notices.notify(&printer, &[
        field("assistant.nmae", file()),
        field("style.gone", file()),
    ]);
    notices.notify(&printer, &[field("style.gone", file())]);
    printer.flush();

    assert_eq!(
        *err.lock(),
        "Ignoring unknown configuration field `assistant.nmae` in /w/.jp/config.toml.\nIgnoring \
         unknown configuration field `style.gone` in /w/.jp/config.toml.\n"
    );
}

/// An `error` override naming nothing this JP knows is named once, however
/// often the configuration is read.
#[test]
fn notify_overrides_names_an_error_entry_covering_no_field_once() {
    let (printer, _out, err) = Printer::memory(OutputFormat::Text);
    let notices = UnknownFieldNotices::default();
    let overrides: UnknownFieldOverrides = [
        ("conversation.tols", UnknownFieldAction::Reject),
        ("conversation.tools", UnknownFieldAction::Reject),
        ("providers.llm.acme", UnknownFieldAction::Ignore),
    ]
    .into_iter()
    .collect();

    notices.notify_overrides(&printer, &overrides);
    notices.notify_overrides(&printer, &overrides);
    printer.flush();

    assert_eq!(
        *err.lock(),
        "Unknown override: config.unknown_fields.overrides.\"conversation.tols\"\n"
    );
}

/// The same key written somewhere else is a different mistake to fix.
#[test]
fn notify_names_the_same_path_again_for_another_source() {
    let (printer, _out, err) = Printer::memory(OutputFormat::Text);
    let notices = UnknownFieldNotices::default();

    notices.notify(&printer, &[field("assistant.nmae", file())]);
    notices.notify(&printer, &[field("assistant.nmae", Source::Cfg)]);
    printer.flush();

    assert_eq!(
        *err.lock(),
        "Ignoring unknown configuration field `assistant.nmae` in /w/.jp/config.toml.\nIgnoring \
         unknown configuration field `assistant.nmae` in a `--cfg` argument.\n"
    );
}
