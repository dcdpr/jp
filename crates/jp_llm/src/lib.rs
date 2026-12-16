pub mod credential;
pub mod decoding;
pub mod error;
pub mod event;
pub mod event_builder;
pub mod model;
pub mod provider;
pub mod query;
pub mod retry;
pub(crate) mod schema;
mod stream;
pub mod title;
pub mod turn_summary;
pub mod window;

pub use credential::{
    AccountIdentity, Credential, DynExternalAuth, DynProviderAuth, ExternalAuth, ProviderAuth,
    provider_auth,
};
pub use error::{Error, StreamError, StreamErrorKind};
pub use provider::{DynProvider, Provider};
pub use retry::{exponential_backoff, retry_delay};
pub use stream::{
    EventStream, chain::EventChain, with_idle_timeout, with_output_limit, with_tool_call_keepalive,
};

#[cfg(test)]
#[path = "lib/tests.rs"]
mod tests;
