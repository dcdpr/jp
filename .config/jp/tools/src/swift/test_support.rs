//! Reading a failed outcome in the `swift` tools' tests.

use jp_tool::Outcome;

/// The message from a failed outcome.
///
/// Failures come back as `Ok(Outcome::Error { .. })` rather than `Err`, so
/// tests have to reach into the outcome to assert on the message.
///
/// # Panics
///
/// Panics if the outcome is not an error.
pub(crate) fn error_message(outcome: Outcome) -> String {
    match outcome {
        Outcome::Error { message, .. } => message,
        other => panic!("expected an error outcome, got {other:?}"),
    }
}
