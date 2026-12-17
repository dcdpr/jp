//! Operating System Command (OSC) sequences: hyperlinks and window titles.
//!
//! [`hyperlink`] wraps text in an OSC 8 hyperlink.
//! [`hyperlink_start`] and [`HYPERLINK_END`] are its two halves, for a writer
//! that closes a hyperlink before a line break and reopens it on the next line,
//! and [`hyperlink_after`] tracks which hyperlink a stream of escapes leaves
//! open.
//! [`supports_hyperlinks`] detects from environment variables whether the
//! terminal supports OSC 8 hyperlinks.

use crate::sanitize::strip_controls;

/// OSC 8 sequence that closes a hyperlink.
pub const HYPERLINK_END: &str = "\x1b]8;;\x07";

/// Prefix of every OSC 8 escape sequence (start or end).
pub const HYPERLINK_PREFIX: &str = "\x1b]8;";

/// Wrap `text` in an OSC 8 hyperlink to `uri`.
///
/// Every control character is removed from `uri` first, so it cannot end the
/// sequence early and write the rest of itself to the terminal as raw input.
/// `text` is written as given: it is displayed between the two sequences rather
/// than embedded in one, and may carry styling.
pub fn hyperlink(uri: impl AsRef<str>, text: impl AsRef<str>) -> String {
    format!(
        "{}{}{HYPERLINK_END}",
        hyperlink_start(uri.as_ref()),
        text.as_ref()
    )
}

/// The OSC 8 sequence that starts a hyperlink to `uri`.
///
/// Every control character is removed from `uri`, as [`hyperlink`] does.
#[must_use]
pub fn hyperlink_start(uri: &str) -> String {
    format!("{HYPERLINK_PREFIX};{}\x07", strip_controls(uri, &[]))
}

/// Return the active OSC 8 hyperlink start sequence after processing `escape`,
/// given the previously `open` hyperlink.
///
/// An OSC 8 sequence with a non-empty URI starts a hyperlink and returns that
/// sequence so callers can re-emit it to reopen the link.
/// An OSC 8 sequence with an empty URI closes the hyperlink and returns `None`.
/// Any other escape sequence returns `open` unchanged.
#[must_use]
pub fn hyperlink_after(escape: &str, open: Option<String>) -> Option<String> {
    let Some(body) = escape.strip_prefix(HYPERLINK_PREFIX) else {
        return open;
    };

    let body = body
        .strip_suffix('\x07')
        .or_else(|| body.strip_suffix("\x1b\\"))
        .unwrap_or(body);
    let target = body.split_once(';').map_or("", |(_, target)| target);

    (!target.is_empty()).then(|| escape.to_owned())
}

/// `$TERM_PROGRAM` values for terminals known to support OSC 8 hyperlinks.
const HYPERLINK_PROGRAMS: &[&str] = &[
    "ghostty",
    "Hyper",
    "iTerm.app",
    "terminology",
    "vscode",
    "WezTerm",
    "zed",
];

/// `$TERM` values for terminals known to support OSC 8 hyperlinks.
const HYPERLINK_TERMS: &[&str] = &[
    "alacritty",
    "alacritty-direct",
    "xterm-ghostty",
    "xterm-kitty",
];

/// Minimum VTE version (0.50, encoded as `5000`) that supports OSC 8
/// hyperlinks.
const VTE_HYPERLINK_VERSION: u32 = 5000;

/// Return `true` if the environment variables looked up via `var` identify a
/// terminal known to support OSC 8 hyperlinks.
///
/// Checks `$TERM_PROGRAM`, `$TERM`, `$VTE_VERSION`, `$WT_SESSION` (Windows
/// Terminal), `$KONSOLE_VERSION`, and `$DOMTERM`.
/// Inside tmux or screen (`$TMUX` or `$STY`), this returns `false` because
/// those variables describe the outer terminal, and the multiplexer may not
/// pass hyperlinks through.
/// Terminals that support OSC 8 without setting any of these variables are not
/// recognized.
pub fn supports_hyperlinks(var: impl Fn(&str) -> Option<String>) -> bool {
    let set = |name: &str| var(name).is_some_and(|value| !value.is_empty());
    let is_one_of =
        |name: &str, names: &[&str]| var(name).is_some_and(|value| names.contains(&value.as_str()));

    if set("TMUX") || set("STY") {
        return false;
    }

    is_one_of("TERM_PROGRAM", HYPERLINK_PROGRAMS)
        || is_one_of("TERM", HYPERLINK_TERMS)
        || var("VTE_VERSION")
            .and_then(|version| version.parse::<u32>().ok())
            .is_some_and(|version| version >= VTE_HYPERLINK_VERSION)
        || set("WT_SESSION")
        || set("KONSOLE_VERSION")
        || set("DOMTERM")
}

/// Write a terminal title using the OSC 2 escape sequence.
///
/// Terminals that don't support OSC 2 ignore the sequence.
/// The title appears in the terminal's tab or title bar.
/// Every control character is removed from `title` first, so it cannot end the
/// sequence early and write the rest of itself to the terminal as raw input.
///
/// Callers are responsible for checking whether they're connected to a terminal
/// before invoking this function.
/// Emitting OSC bytes into a non-TTY stderr (a captured pipe, a CI log, a
/// subprocess wrapper) pollutes the captured output without any visible effect.
pub fn set_title(title: impl AsRef<str>) {
    eprint!("{}", title_sequence(title.as_ref()));
}

/// The OSC 2 sequence that sets the window title to `title`, with every control
/// character removed from it.
fn title_sequence(title: &str) -> String {
    format!("\x1b]2;{}\x07", strip_controls(title, &[]))
}

#[cfg(test)]
#[path = "osc_tests.rs"]
mod tests;
