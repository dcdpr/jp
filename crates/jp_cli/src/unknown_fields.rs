//! Notices for configuration keys that no field accepts.
//!
//! A key whose `config.unknown_fields` action is `notify` is ignored and named
//! on stderr.
//! [`UnknownFieldNotices`] names each such key once per process: a plugin host
//! reads the configuration again for every request, and would otherwise repeat
//! the notice each time.

use std::{
    collections::HashSet,
    sync::{Mutex, PoisonError},
};

use jp_config::unknown::UnknownField;
use jp_printer::Printer;

/// The unknown configuration fields this process has named on stderr.
#[derive(Debug, Default)]
pub(crate) struct UnknownFieldNotices {
    /// The notices printed so far.
    printed: Mutex<HashSet<String>>,
}

impl UnknownFieldNotices {
    /// Print a notice on stderr for each of `fields` that no earlier call
    /// named.
    ///
    /// Two fields are the same field when their path and their source are.
    pub(crate) fn notify(&self, printer: &Printer, fields: &[UnknownField]) {
        let mut printed = self.printed.lock().unwrap_or_else(PoisonError::into_inner);

        for field in fields {
            let notice = format!("Ignoring unknown configuration field {field}.");
            if printed.insert(notice.clone()) {
                printer.eprintln(notice);
            }
        }
    }
}

#[cfg(test)]
#[path = "unknown_fields_tests.rs"]
mod tests;
