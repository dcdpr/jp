//! Deduplicated stderr notices for unknown configuration keys.
//!
//! Keys whose `config.unknown_fields` action is `notify` are ignored and
//! reported on stderr.
//! [`UnknownFieldNotices`] prints each notice at most once per process, since a
//! plugin host reloads configuration on every request.
//! It also deduplicates warnings for `error` overrides in
//! `config.unknown_fields.overrides` whose paths do not match any known
//! configuration key.

use std::{
    collections::HashSet,
    sync::{Mutex, PoisonError},
};

use jp_config::{
    meta::UnknownFieldOverrides,
    unknown::{UnknownField, unknown_overrides},
};
use jp_printer::Printer;
use tracing::warn;

/// Deduplicates unknown configuration field notices printed on stderr during a
/// process.
#[derive(Debug, Default)]
pub(crate) struct UnknownFieldNotices {
    printed: Mutex<HashSet<String>>,
}

impl UnknownFieldNotices {
    /// Print a stderr notice for each unknown field not yet reported in this
    /// process.
    ///
    /// Deduplication is keyed by the formatted notice (path and source).
    pub(crate) fn notify(&self, printer: &Printer, fields: &[UnknownField]) {
        let mut printed = self.printed.lock().unwrap_or_else(PoisonError::into_inner);

        for field in fields {
            let notice = format!("Ignoring unknown configuration field {field}.");
            if printed.insert(notice.clone()) {
                printer.eprintln(notice);
            }
        }
    }

    /// Print a stderr warning for each `error` override whose path does not
    /// match any known configuration key, deduplicated per process.
    pub(crate) fn notify_overrides(&self, printer: &Printer, overrides: &UnknownFieldOverrides) {
        let mut printed = self.printed.lock().unwrap_or_else(PoisonError::into_inner);

        for path in unknown_overrides(overrides) {
            warn!(%path, "An `error` override does not match any known configuration field.");

            let notice = format!("Unknown override: config.unknown_fields.overrides.\"{path}\"");
            if printed.insert(notice.clone()) {
                printer.eprintln(notice);
            }
        }
    }
}

#[cfg(test)]
#[path = "unknown_fields_tests.rs"]
mod tests;
