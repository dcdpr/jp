//! Test configuration fixtures for this crate and for downstream crates via the
//! `fixtures` feature.

use crate::{
    AppConfig, PartialAppConfig,
    conversation::tool::RunMode,
    model::id::{Name, PartialModelIdConfig, ProviderId},
};

impl AppConfig {
    /// Build a resolved [`AppConfig`] from [`PartialAppConfig::new_test`] and
    /// schematic defaults.
    #[doc(hidden)]
    #[must_use]
    pub fn new_test() -> Self {
        Self::from_partial_with_defaults(PartialAppConfig::new_test()).expect("valid config")
    }
}

impl PartialAppConfig {
    /// Build a partial configuration for tests with external side effects
    /// disabled: auto title and turn summary generation are off, tools default
    /// to `ask`, and the model is `anthropic/test`.
    #[doc(hidden)]
    #[must_use]
    pub fn new_test() -> Self {
        let mut partial = Self::empty();
        partial.conversation.title.generate.auto = Some(false);
        partial.conversation.turn_summary.generate.auto = Some(false);
        partial.conversation.tools.defaults.run = Some(RunMode::Ask);
        partial.assistant.model.id = PartialModelIdConfig {
            provider: Some(ProviderId::Anthropic),
            name: Some(Name("test".to_owned())),
        }
        .into();
        partial
    }
}
