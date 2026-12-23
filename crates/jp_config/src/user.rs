//! User configuration for conversations.

use schematic::Config;

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, missing_key},
    delta::{PartialConfigDelta, delta_opt, delta_opt_at, path},
    fill::FillDefaults,
    partial::{ToPartial, partial_opts},
};

/// User-specific configuration for conversations.
///
/// Captures display attributes of the human contributing to a conversation,
/// used for per-turn attribution in transcripts.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct UserConfig {
    /// Display name of the user contributing to conversations.
    ///
    /// Stamped onto each `ChatRequest` event at creation time as `author`, so
    /// transcripts attribute each turn correctly even when teammates with
    /// different local configs continue the conversation.
    ///
    /// Typically set in user-global config (run `jp init` for an interactive
    /// setup).
    /// When unset, transcripts fall back to a generic `"user"` label.
    pub name: Option<String>,
}

impl AssignKeyValue for PartialUserConfig {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "name" => self.name = kv.try_some_string()?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialUserConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            name: delta_opt(self.name.as_ref(), next.name),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            name: delta_opt_at(&path(prefix, "name"), self.name.as_ref(), next.name, unsets),
        }
    }
}

impl FillDefaults for PartialUserConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            name: self.name.or(defaults.name),
        }
    }
}

impl ToPartial for UserConfig {
    fn to_partial(&self) -> Self::Partial {
        Self::Partial {
            name: partial_opts(self.name.as_ref(), None),
        }
    }
}
