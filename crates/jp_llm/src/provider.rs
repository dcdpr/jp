pub(crate) mod api_key_chain;
// pub mod deepseek;
pub mod google;
// pub mod xai;
pub mod anthropic;
pub mod cerebras;
pub mod llamacpp;
pub(crate) mod lookup;
pub mod mock;
pub(crate) mod notices;
pub mod ollama;
pub mod openai;
pub(crate) mod openai_compat;
pub mod openrouter;
pub mod vllm;

use std::sync::atomic::{AtomicU64, Ordering};

use anthropic::Anthropic;
use cerebras::Cerebras;
use futures::future::BoxFuture;
use google::Google;
use jp_config::{
    model::id::{Name, ProviderId},
    providers::llm::LlmProviderConfig,
    types::byte_size::ByteSize,
};
use jp_tool::schema::{Node, has_unconstrained_node};
use llamacpp::Llamacpp;
use ollama::Ollama;
use openai::Openai;
use openrouter::Openrouter;
use serde_json::{Map, Value};
use vllm::Vllm;

use crate::{
    error::Result,
    model::ModelDetails,
    provider::mock::MockProvider,
    query::{ChatQuery, QueryContext, QueryStream, ToolExecution},
    stream::EventStream,
};

/// Synthetic user message appended when a request would otherwise end with
/// assistant content the model cannot continue from directly.
///
/// A conversation ends with assistant content after an interrupt or a retry
/// commits a partial response.
/// Models that accept assistant prefill continue from that content as-is; for
/// the rest, a provider appends this message so the model picks up where it
/// left off.
/// It goes on the wire only and is never recorded in the conversation.
pub(crate) const CONTINUE_MESSAGE: &str = "Continue your response exactly from where you left \
                                           off. Do not repeat content you already produced.";

/// An LLM provider.
///
/// Implement this trait, writing each method as an `async fn`.
/// Code that holds a provider without knowing its type uses [`DynProvider`],
/// which every `Provider` implements.
pub trait Provider: Send + Sync {
    /// Provider-specific hints advertised by the Host on its MCP tool
    /// descriptions.
    fn mcp_tool_metadata(&self, _model: &ModelDetails) -> Map<String, Value> {
        Map::new()
    }

    /// The largest tool response the provider delivers to `model` intact.
    ///
    /// `None` when the provider passes tool responses through whatever their
    /// size.
    /// The Host truncates each tool response to the smaller of this and the
    /// tool's configured `size_threshold`.
    fn tool_response_ceiling(&self, _model: &ModelDetails) -> Option<ByteSize> {
        None
    }

    /// Start a request with Host resources for provider-owned tool
    /// continuation.
    /// API providers use the ordinary response stream and caller-side dispatch.
    fn start_query(
        &self,
        model: &ModelDetails,
        query: ChatQuery,
        _context: QueryContext,
    ) -> impl Future<Output = Result<QueryStream>> + Send {
        async move {
            Ok(QueryStream {
                events: self.chat_completion_stream(model, query).await?,
                execution: ToolExecution::Caller,
            })
        }
    }

    /// Look up capability metadata for `name`.
    ///
    /// Remote metadata queries are advisory: if a lookup fails, times out, or
    /// does not list `name`, the provider falls back to built-in metadata or
    /// [`ModelDetails::empty`].
    /// Returns an error only when a pre-request check fails, such as credential
    /// resolution or a model unsupported by the active credential.
    fn model_details(&self, name: &Name) -> impl Future<Output = Result<ModelDetails>> + Send;

    /// Get a list of available models.
    fn models(&self) -> impl Future<Output = Result<Vec<ModelDetails>>> + Send;

    /// Perform a streaming chat completion.
    fn chat_completion_stream(
        &self,
        model: &ModelDetails,
        query: ChatQuery,
    ) -> impl Future<Output = Result<EventStream>> + Send;
}

/// A [`Provider`] behind a pointer: `Box<dyn DynProvider>`, `Arc<dyn
/// DynProvider>`.
///
/// Every `Provider` implements this trait, and each method does what the
/// `Provider` method of the same name does, returning a boxed future.
/// Implement [`Provider`], not this trait.
pub trait DynProvider: Send + Sync {
    fn mcp_tool_metadata(&self, model: &ModelDetails) -> Map<String, Value>;

    fn tool_response_ceiling(&self, model: &ModelDetails) -> Option<ByteSize>;

    fn start_query<'a>(
        &'a self,
        model: &'a ModelDetails,
        query: ChatQuery,
        context: QueryContext,
    ) -> BoxFuture<'a, Result<QueryStream>>;

    fn model_details<'a>(&'a self, name: &'a Name) -> BoxFuture<'a, Result<ModelDetails>>;

    fn models(&self) -> BoxFuture<'_, Result<Vec<ModelDetails>>>;

    fn chat_completion_stream<'a>(
        &'a self,
        model: &'a ModelDetails,
        query: ChatQuery,
    ) -> BoxFuture<'a, Result<EventStream>>;
}

impl<T: Provider> DynProvider for T {
    fn mcp_tool_metadata(&self, model: &ModelDetails) -> Map<String, Value> {
        Provider::mcp_tool_metadata(self, model)
    }

    fn tool_response_ceiling(&self, model: &ModelDetails) -> Option<ByteSize> {
        Provider::tool_response_ceiling(self, model)
    }

    fn start_query<'a>(
        &'a self,
        model: &'a ModelDetails,
        query: ChatQuery,
        context: QueryContext,
    ) -> BoxFuture<'a, Result<QueryStream>> {
        Box::pin(Provider::start_query(self, model, query, context))
    }

    fn model_details<'a>(&'a self, name: &'a Name) -> BoxFuture<'a, Result<ModelDetails>> {
        Box::pin(Provider::model_details(self, name))
    }

    fn models(&self) -> BoxFuture<'_, Result<Vec<ModelDetails>>> {
        Box::pin(Provider::models(self))
    }

    fn chat_completion_stream<'a>(
        &'a self,
        model: &'a ModelDetails,
        query: ChatQuery,
    ) -> BoxFuture<'a, Result<EventStream>> {
        Box::pin(Provider::chat_completion_stream(self, model, query))
    }
}

/// Get a provider by ID.
///
/// Every provider is constructed from its configuration alone and validates its
/// own credentials during construction: an environment variable read, or a
/// credential-chain preflight against the store.
///
/// # Errors
///
/// Returns an error when the provider cannot possibly authenticate, e.g.
/// [`Error::MissingEnv`] when its API key environment variable is unset.
///
/// [`Error::MissingEnv`]: crate::Error::MissingEnv
pub fn get_provider(id: ProviderId, config: &LlmProviderConfig) -> Result<Box<dyn DynProvider>> {
    let provider: Box<dyn DynProvider> = match id {
        ProviderId::Anthropic => Box::new(Anthropic::new(&config.anthropic)?),
        ProviderId::Cerebras => Box::new(Cerebras::try_from(&config.cerebras)?),
        ProviderId::Google => Box::new(Google::try_from(&config.google)?),
        ProviderId::Llamacpp => Box::new(Llamacpp::try_from(&config.llamacpp)?),
        ProviderId::Ollama => Box::new(Ollama::try_from(&config.ollama)?),
        ProviderId::Openai => Box::new(Openai::new(&config.openai)?),
        ProviderId::Openrouter => Box::new(Openrouter::try_from(&config.openrouter)?),
        ProviderId::Vllm => Box::new(Vllm::try_from(&config.vllm)?),

        ProviderId::Deepseek => todo!(),
        ProviderId::Xai => todo!(),

        ProviderId::Test => Box::new(MockProvider::new(vec![])),
    };

    Ok(provider)
}

/// Validate that a provider is able to accept requests: credentials present,
/// configuration well-formed.
///
/// Synchronous and local: it reads the environment and, for a provider with a
/// credential chain, a store snapshot — never the network.
/// Constructing a provider implies this check passes: this *is*
/// [`get_provider`] with the client thrown away, packaged as an explicit seam
/// so callers can fail fast before starting side-effectful work (spawning
/// background tasks, loading attachments) that is wasted when the request can
/// never be sent.
///
/// # Errors
///
/// Returns the same errors as [`get_provider`], e.g. [`Error::MissingEnv`] when
/// the provider's API key environment variable is unset.
///
/// [`Error::MissingEnv`]: crate::Error::MissingEnv
pub fn preflight(id: ProviderId, config: &LlmProviderConfig) -> Result<()> {
    get_provider(id, config).map(drop)
}

/// Whether a structured-output schema has an object a strict,
/// grammar-constrained mode cannot express: one with no declared properties, or
/// one that allows additional properties.
///
/// The root counts too, since for structured output it is the answer itself.
pub(crate) fn output_schema_is_open(schema: &Map<String, Value>) -> bool {
    let schema = Value::Object(schema.clone());
    Node::root(&schema).is_open_object() || has_unconstrained_node(&schema)
}

/// Serialize a value to a temporary JSON file and return its path as a string.
///
/// Used by `trace!` fields to avoid dumping massive request payloads into the
/// log stream.
/// Each call writes a distinct, sequence-numbered file
/// (`{prefix}-{pid}-{seq}.json`) so successive requests within a single process
/// don't clobber each other's payloads.
pub(crate) fn trace_to_tmpfile(prefix: &str, value: &impl serde::Serialize) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("{prefix}-{}-{seq}.json", std::process::id()));
    match std::fs::write(
        &path,
        serde_json::to_string_pretty(value).unwrap_or_default(),
    ) {
        Ok(()) => path.display().to_string(),
        Err(_) => "<write failed>".to_owned(),
    }
}

#[cfg(test)]
pub(crate) mod tests;
