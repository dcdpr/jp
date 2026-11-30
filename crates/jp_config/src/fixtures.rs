//! Configurations for tests: this crate's own, and other crates' tests through
//! the `fixtures` feature.

use crate::{
    AppConfig, PartialAppConfig,
    conversation::tool::RunMode,
    model::id::{Name, PartialModelIdConfig, ProviderId},
};

impl AppConfig {
    /// [`PartialAppConfig::new_test`], resolved over every default.
    #[doc(hidden)]
    #[must_use]
    pub fn new_test() -> Self {
        Self::from_partial_with_defaults(PartialAppConfig::new_test()).expect("valid config")
    }
}

impl PartialAppConfig {
    /// A partial configuration with the required fields set, and with nothing
    /// that would reach outside the test: title and turn summary generation are
    /// off, tools ask before running, and the model is `anthropic/test`.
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
