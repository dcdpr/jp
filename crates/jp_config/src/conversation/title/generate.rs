//! Title generation configuration.

use schematic::Config;

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, missing_key},
    delta::{PartialConfigDelta, delta_opt, delta_opt_partial, delta_opt_partial_at, path},
    fill::{self, FillDefaults},
    model::{ModelConfig, PartialModelConfig},
    partial::{ToPartial, partial_opt, partial_opt_config},
};

/// Title generation configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct GenerateConfig {
    /// Whether to generate conversation titles with the LLM.
    ///
    /// Defaults to `true`.
    /// When enabled, a title is generated from the first prompt of a new
    /// conversation via a background model request.
    ///
    /// This controls only LLM-based generation.
    /// A title derived from a leading markdown heading
    /// (`conversation.title.from_heading`) is set independently and is not
    /// affected by this setting.
    #[setting(default = true)]
    pub auto: bool,

    /// Model configuration specific to title generation.
    ///
    /// By default, the main assistant model is used.
    /// You can override this to use a faster or cheaper model specifically for
    /// title generation.
    #[setting(nested)]
    pub model: Option<ModelConfig>,
}

impl AssignKeyValue for PartialGenerateConfig {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "auto" => self.auto = kv.try_some_bool()?,
            _ if kv.p("model") => self.model.assign(kv, unknown)?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialGenerateConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            auto: delta_opt(self.auto.as_ref(), next.auto),
            model: delta_opt_partial(self.model.as_ref(), next.model),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            auto: delta_opt(self.auto.as_ref(), next.auto),
            model: delta_opt_partial_at(
                &path(prefix, "model"),
                self.model.as_ref(),
                next.model,
                unsets,
            ),
        }
    }
}

impl FillDefaults for PartialGenerateConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            auto: self.auto.or(defaults.auto),
            model: fill::fill_opt(self.model, defaults.model),
        }
    }
}

impl ToPartial for GenerateConfig {
    fn to_partial(&self) -> Self::Partial {
        Self::Partial {
            auto: partial_opt(&self.auto, None),
            model: partial_opt_config(self.model.as_ref(), None),
        }
    }
}
