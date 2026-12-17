//! LLM model configuration.

pub mod id;
pub mod parameters;

use schematic::Config;

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, missing_key},
    delta::{PartialConfigDelta, path},
    fill::FillDefaults,
    model::{
        id::{OptionalModelIdConfig, PartialOptionalModelIdConfig},
        parameters::{
            ParametersConfig, PartialParametersConfig, deserialize_hoisting_legacy_other,
        },
    },
    partial::ToPartial,
};

/// Assistant-specific configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct ModelConfig {
    /// The model ID.
    ///
    /// The LLM model to use, as a full ID (e.g.
    /// `anthropic/claude-3-opus-20240229`) or an alias.
    ///
    /// Defaults to unset on `assistant.model`; commands that query a model fail
    /// until `assistant.model.id` is set.
    /// Any other model block (such as `conversation.title.generate.model`) must
    /// specify `id` when present.
    #[setting(nested)]
    pub id: OptionalModelIdConfig,

    /// The model parameters.
    ///
    /// Configuration for model parameters such as temperature, max tokens, etc.
    /// Parameters JP does not model are written in the block itself and
    /// forwarded to the provider as given.
    #[setting(nested, deserialize_with = "deserialize_hoisting_legacy_other")]
    pub parameters: ParametersConfig,
}

impl AssignKeyValue for PartialModelConfig {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            _ if kv.p("id") => self.id.assign(kv, unknown)?,
            _ if kv.p("parameters") => self.parameters.assign(kv, unknown)?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialModelConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            id: self.id.delta(next.id),
            parameters: self.parameters.delta(next.parameters),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            id: self
                .id
                .delta_with_unsets(next.id, &path(prefix, "id"), unsets),
            parameters: self.parameters.delta_with_unsets(
                next.parameters,
                &path(prefix, "parameters"),
                unsets,
            ),
        }
    }
}

impl FillDefaults for PartialModelConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            id: self.id.fill_from(defaults.id),
            parameters: self.parameters.fill_from(defaults.parameters),
        }
    }
}

impl ToPartial for ModelConfig {
    fn to_partial(&self) -> Self::Partial {
        Self::Partial {
            id: self.id.to_partial(),
            parameters: self.parameters.to_partial(),
        }
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
