//! Test accessors for [`Outcome`], enabled in this crate's tests and in other
//! crates via the `fixtures` feature.

use crate::{Outcome, Question};

impl Outcome {
    /// Returns the content of [`Outcome::Success`], or `None` for any other
    /// variant.
    #[must_use]
    pub fn into_content(self) -> Option<String> {
        match self {
            Outcome::Success { content } => Some(content),
            Outcome::NeedsInput { .. } | Outcome::Error { .. } => None,
        }
    }

    /// Returns the content of [`Outcome::Success`].
    ///
    /// # Panics
    ///
    /// Panics with the actual outcome if `self` is not [`Outcome::Success`].
    #[expect(
        clippy::must_use_candidate,
        reason = "a test may call it only to assert the variant"
    )]
    #[track_caller]
    // qual:allow(complexity, error_handling) reason: "test fixture: panicking with the actual outcome is the assertion"
    pub fn unwrap_content(self) -> String {
        match self {
            Outcome::Success { content } => content,
            other => panic!("expected a success outcome, got {other:?}"),
        }
    }

    /// Returns the error message of [`Outcome::Error`].
    ///
    /// # Panics
    ///
    /// Panics with the actual outcome if `self` is not [`Outcome::Error`].
    #[expect(
        clippy::must_use_candidate,
        reason = "a test may call it only to assert the variant"
    )]
    #[track_caller]
    // qual:allow(complexity, error_handling) reason: "test fixture: panicking with the actual outcome is the assertion"
    pub fn unwrap_error_message(self) -> String {
        match self {
            Outcome::Error { message, .. } => message,
            other => panic!("expected an error outcome, got {other:?}"),
        }
    }

    /// Returns the question of [`Outcome::NeedsInput`].
    ///
    /// # Panics
    ///
    /// Panics with the actual outcome if `self` is not [`Outcome::NeedsInput`].
    #[expect(
        clippy::must_use_candidate,
        reason = "a test may call it only to assert the variant"
    )]
    #[track_caller]
    // qual:allow(complexity, error_handling) reason: "test fixture: panicking with the actual outcome is the assertion"
    pub fn unwrap_question(self) -> Question {
        match self {
            Outcome::NeedsInput { question } => question,
            other => panic!("expected a needs_input outcome, got {other:?}"),
        }
    }
}
