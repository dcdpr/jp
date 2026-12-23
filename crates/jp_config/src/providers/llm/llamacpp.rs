//! Llamacpp API configuration.

use schematic::Config;

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, missing_key},
    delta::{PartialConfigDelta, delta_opt},
    fill::FillDefaults,
    partial::{ToPartial, partial_opt},
};

/// Llamacpp API configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct LlamacppConfig {
    /// The base URL to use for API requests.
    ///
    /// The default is `http://127.0.0.1:8080`, which is the default URL for
    /// `llama.cpp` server.
    #[setting(default = "http://127.0.0.1:8080")]
    pub base_url: String,
}

impl AssignKeyValue for PartialLlamacppConfig {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "base_url" => self.base_url = kv.try_some_string()?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialLlamacppConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            base_url: delta_opt(self.base_url.as_ref(), next.base_url),
        }
    }
}

impl FillDefaults for PartialLlamacppConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            base_url: self.base_url.or(defaults.base_url),
        }
    }
}

impl ToPartial for LlamacppConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            base_url: partial_opt(&self.base_url, defaults.base_url),
        }
    }
}
