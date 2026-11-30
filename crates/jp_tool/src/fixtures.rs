//! Accessors for asserting on an [`Outcome`] in tests: this crate's own, and
//! other crates' tests through the `fixtures` feature.

use crate::{Outcome, Question};

impl Outcome {
    /// The content of a success, or `None` for any other outcome.
    #[must_use]
    pub fn into_content(self) -> Option<String> {
        match self {
            Outcome::Success { content } => Some(content),
            Outcome::NeedsInput { .. } | Outcome::Error { .. } => None,
        }
    }

    /// The content of a success.
    ///
    /// # Panics
    ///
    /// Panics if the outcome is not a success, with the outcome in the panic
    /// message.
    #[expect(
        clippy::must_use_candidate,
        reason = "a test may call it only to assert the variant"
    )]
    #[track_caller]
    // qual:allow(complexity, error_handling) reason: "test fixture: panicking with the outcome it got is the assertion"
    pub fn unwrap_content(self) -> String {
        match self {
            Outcome::Success { content } => content,
            other => panic!("expected a success outcome, got {other:?}"),
        }
    }

    /// The message of an error.
    ///
    /// # Panics
    ///
    /// Panics if the outcome is not an error, with the outcome in the panic
    /// message.
    #[expect(
        clippy::must_use_candidate,
        reason = "a test may call it only to assert the variant"
    )]
    #[track_caller]
    // qual:allow(complexity, error_handling) reason: "test fixture: panicking with the outcome it got is the assertion"
    pub fn unwrap_error_message(self) -> String {
        match self {
            Outcome::Error { message, .. } => message,
            other => panic!("expected an error outcome, got {other:?}"),
        }
    }

    /// The question of an outcome that needs input.
    ///
    /// # Panics
    ///
    /// Panics if the outcome does not need input, with the outcome in the panic
    /// message.
    #[expect(
        clippy::must_use_candidate,
        reason = "a test may call it only to assert the variant"
    )]
    #[track_caller]
    // qual:allow(complexity, error_handling) reason: "test fixture: panicking with the outcome it got is the assertion"
    pub fn unwrap_question(self) -> Question {
        match self {
            Outcome::NeedsInput { question } => question,
            other => panic!("expected a needs_input outcome, got {other:?}"),
        }
    }
}
