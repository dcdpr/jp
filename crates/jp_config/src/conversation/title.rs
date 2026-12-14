//! Title configuration for conversations.

pub mod generate;

use schematic::Config;

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, missing_key},
    conversation::title::generate::{GenerateConfig, PartialGenerateConfig},
    delta::{PartialConfigDelta, delta_opt, path},
    fill::FillDefaults,
    partial::{ToPartial, partial_opt},
};

/// Title configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct TitleConfig {
    /// Title generation configuration.
    ///
    /// Configures how and when titles are automatically generated for new
    /// conversations.
    #[setting(nested)]
    pub generate: GenerateConfig,

    /// Whether to use a leading markdown heading as the conversation title.
    ///
    /// Defaults to `true`.
    /// When the first message of a new conversation starts with a markdown
    /// heading (`# Title`, or a setext `Title` underlined with `===`), that
    /// heading becomes the title and no title is generated.
    /// Set to `false` to always rely on title generation instead.
    ///
    /// An explicit `--title` or `--no-title` flag takes precedence over both.
    #[setting(default = true)]
    pub from_heading: bool,
}

impl AssignKeyValue for PartialTitleConfig {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "from_heading" => self.from_heading = kv.try_some_bool()?,
            _ if kv.p("generate") => self.generate.assign(kv, unknown)?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialTitleConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            generate: self.generate.delta(next.generate),
            from_heading: delta_opt(self.from_heading.as_ref(), next.from_heading),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            generate: self.generate.delta_with_unsets(
                next.generate,
                &path(prefix, "generate"),
                unsets,
            ),
            from_heading: delta_opt(self.from_heading.as_ref(), next.from_heading),
        }
    }
}

impl FillDefaults for PartialTitleConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            generate: self.generate.fill_from(defaults.generate),
            from_heading: self.from_heading.or(defaults.from_heading),
        }
    }
}

impl ToPartial for TitleConfig {
    fn to_partial(&self) -> Self::Partial {
        Self::Partial {
            generate: self.generate.to_partial(),
            from_heading: partial_opt(&self.from_heading, None),
        }
    }
}
