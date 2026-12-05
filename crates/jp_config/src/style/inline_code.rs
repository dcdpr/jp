//! Inline code span styling configuration.
//!
//! Deprecated: inline code is styled under
//! `style.markdown.elements.inline_code`.

use std::sync::Once;

use schematic::Config;
use tracing::warn;

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, missing_key},
    delta::{PartialConfigDelta, delta_opt, delta_opt_at, path},
    fill::FillDefaults,
    partial::ToPartial,
    types::color::Color,
};

/// Inline code span style configuration.
///
/// Deprecated: inline code (`` `like this` ``) is styled under
/// `style.markdown.elements.inline_code`.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct InlineCodeConfig {
    /// Background color for inline code spans.
    ///
    /// Deprecated: set `style.markdown.elements.inline_code.bg` instead.
    /// Values set here map to `style.markdown.elements.inline_code.bg`; when
    /// both keys are set, the new key takes precedence.
    ///
    /// Accepts either an ANSI 256-color index (e.g. `236`) or a hex RGB string
    /// (e.g. `"#504945"`).
    pub background: Option<Color>,
}

/// Log that `style.inline_code.background` is deprecated.
///
/// Logged once per process: one run can read the key from many stored
/// conversations, and repeating the warning for each says nothing new.
pub(crate) fn warn_background_deprecated() {
    static WARNED: Once = Once::new();

    WARNED.call_once(|| {
        warn!(
            key = "style.inline_code.background",
            replacement = "style.markdown.elements.inline_code.bg",
            "A deprecated config key is set. Use its replacement instead."
        );
    });
}

impl AssignKeyValue for PartialInlineCodeConfig {
    fn assign(&mut self, kv: KvAssignment) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self)?,
            "background" => self.background = kv.try_some_number_or_from_str()?,
            _ => return missing_key(&kv),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialInlineCodeConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            background: delta_opt(self.background.as_ref(), next.background),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            background: delta_opt_at(
                &path(prefix, "background"),
                self.background.as_ref(),
                next.background,
                unsets,
            ),
        }
    }
}

impl FillDefaults for PartialInlineCodeConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            background: self.background.or(defaults.background),
        }
    }
}

impl ToPartial for InlineCodeConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            background: delta_opt(defaults.background.as_ref(), self.background),
        }
    }
}
