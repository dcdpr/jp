//! Test-only support for the Anthropic provider: a constructor that bypasses
//! the credential chain, the request-building seam, the recorded-test routes,
//! and assertions that a request extends the previous one.

use std::{fmt, path::Path, result};

use async_anthropic::types::{CreateMessagesRequest, Message, PrefixMismatchBehavior, System};
use jp_config::{
    model::id::ProviderId,
    providers::llm::{
        LlmProviderConfig,
        anthropic::{AnthropicConfig, AuthEntry},
    },
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    credential::Credential,
    error::Result,
    model::{ModelDetails, ReasoningDetails},
    provider::{
        DynProvider,
        anthropic::{
            Anthropic, BetaFeatures, acp,
            acp::tests::test_support::{Observed, recording_login},
            create_request, http,
        },
        notices::SeenNotices,
        tests::test_support::{
            AgentTestProvider, AgentTestRoute, ApiTestRoute, ProviderTestRoute,
            ProviderTestSupport, TestRoute, replay_credential_env,
        },
    },
    query::ChatQuery,
};

impl Anthropic {
    /// Build a provider around an explicit credential, bypassing the chain.
    ///
    /// Test seam: no environment or store access, no preflight.
    pub(crate) fn with_credential(config: &AnthropicConfig, credential: Credential) -> Self {
        Anthropic {
            config: config.clone(),
            beta: BetaFeatures(config.beta_headers.clone()),
            chain_on_max_tokens: config.chain_on_max_tokens,
            store: None,
            fixed_credential: Some(credential),
            client_cache: http::Clients::default(),
            seen_notices: SeenNotices::default(),
            acp: acp::Runtime::default(),
            check_login: acp::inspect_login,
            prefix_mismatch: PrefixMismatchBehavior::DropBlock,
        }
    }

    /// Override the `prefix_mismatch_behavior` sent in `block_binding`.
    pub(crate) fn with_prefix_mismatch(mut self, behavior: PrefixMismatchBehavior) -> Self {
        self.prefix_mismatch = behavior;
        self
    }

    /// Build the Anthropic wire request for `query` and serialize it to JSON
    /// without sending.
    /// Test-only seam for snapshotting request construction (notably compaction
    /// projection) across providers.
    pub(crate) fn request_value(&self, model: &ModelDetails, query: ChatQuery) -> Result<Value> {
        let (request, ..) = create_request(model, query, true, &self.beta)?;
        Ok(serde_json::to_value(request)?)
    }
}

/// The first difference where a request fails to extend the previous request.
#[derive(Debug, PartialEq)]
pub(crate) struct RequestDifference {
    /// Path in the request body, such as `system[1]`, `tools[0]`,
    /// `messages[2]`, `messages[2].role`, or `messages[2].content[1]`.
    pub path: String,

    /// Value at `path` in the earlier request, or `None` if absent.
    pub earlier: Option<Value>,

    /// Value at `path` in the later request, or `None` if absent.
    pub later: Option<Value>,
}

impl fmt::Display for RequestDifference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let show = |value: &Option<Value>| {
            value
                .as_ref()
                .map_or_else(|| "nothing".to_owned(), Value::to_string)
        };

        write!(
            f,
            "`{}` differs: the earlier request has {}, the later request has {}",
            self.path,
            show(&self.earlier),
            show(&self.later)
        )
    }
}

/// Panic unless `later` extends `earlier`, naming the first difference.
///
/// See [`extension_difference`] for the extension rules.
#[track_caller]
pub(crate) fn assert_extends(earlier: &CreateMessagesRequest, later: &CreateMessagesRequest) {
    if let Some(difference) = extension_difference(earlier, later) {
        panic!("request does not extend the previous request: {difference}");
    }
}

/// Return the first difference where `later` fails to extend `earlier`, or
/// `None` if `later` extends `earlier`.
///
/// Claude models with preserved thinking verify each replayed thinking block
/// against the `system`, `tools`, and messages that preceded it, so each
/// request in a conversation must match the previous request with only new
/// messages appended.
/// `later` extends `earlier` when:
///
/// - its `system` equals `earlier`'s,
/// - its `tools` equal `earlier`'s in the same order, and
/// - its `messages` start with `earlier`'s, where `earlier`'s last message may
///   have additional content blocks appended.
///
/// `system` and `tools` precede every message, so appending a block to `system`
/// or a tool to `tools` is a difference.
/// `cache_control` markers are not compared because they are not content and
/// move between requests.
///
/// The three fields are compared in the order listed.
pub(crate) fn extension_difference(
    earlier: &CreateMessagesRequest,
    later: &CreateMessagesRequest,
) -> Option<RequestDifference> {
    first_difference(
        "system",
        &system_blocks(earlier),
        &system_blocks(later),
        false,
    )
    .or_else(|| {
        first_difference(
            "tools",
            &to_comparable_values(&earlier.tools),
            &to_comparable_values(&later.tools),
            false,
        )
    })
    .or_else(|| message_difference(&earlier.messages, &later.messages))
}

/// Return the first difference between `earlier` and the matching prefix of
/// `later`.
fn message_difference(earlier: &[Message], later: &[Message]) -> Option<RequestDifference> {
    earlier.iter().enumerate().find_map(|(index, message)| {
        let path = format!("messages[{index}]");

        let Some(counterpart) = later.get(index) else {
            return Some(RequestDifference {
                path,
                earlier: Some(json!({
                    "role": message.role,
                    "content": to_comparable_values(&message.content.0),
                })),
                later: None,
            });
        };

        if message.role != counterpart.role {
            return Some(RequestDifference {
                path: format!("{path}.role"),
                earlier: Some(json!(message.role)),
                later: Some(json!(counterpart.role)),
            });
        }

        // Blocks appended to the last message follow everything `earlier`
        // sent. Blocks appended to any other message precede a later message.
        let is_last = index + 1 == earlier.len();

        first_difference(
            &format!("{path}.content"),
            &to_comparable_values(&message.content.0),
            &to_comparable_values(&counterpart.content.0),
            is_last,
        )
    })
}

/// Return the first index where `earlier` and `later` differ.
///
/// When `may_grow` is `true`, extra elements at the end of `later` are ignored.
fn first_difference(
    path: &str,
    earlier: &[Value],
    later: &[Value],
    may_grow: bool,
) -> Option<RequestDifference> {
    let count = if may_grow {
        earlier.len()
    } else {
        earlier.len().max(later.len())
    };

    (0..count).find_map(|index| {
        let (earlier, later) = (earlier.get(index), later.get(index));

        (earlier != later).then(|| RequestDifference {
            path: format!("{path}[{index}]"),
            earlier: earlier.cloned(),
            later: later.cloned(),
        })
    })
}

/// Serialize `request`'s top-level `system` field into comparable JSON values.
///
/// A string `system` becomes a single JSON string, distinct from a text block
/// with the same text, because whether Anthropic's check treats the two forms
/// as equivalent is undocumented.
fn system_blocks(request: &CreateMessagesRequest) -> Vec<Value> {
    match &request.system {
        None => vec![],
        Some(System::Content(blocks)) => to_comparable_values(blocks),
        Some(System::String(text)) => vec![json!(text)],
    }
}

/// Serialize system blocks, tools, or message content blocks to JSON without
/// their `cache_control` markers.
///
/// Removes `cache_control` only where the Messages API defines it: on the block
/// itself and on blocks inside a document's `source.content` array.
/// A `cache_control` key anywhere else, such as a tool parameter of that name,
/// is preserved and compared.
fn to_comparable_values<T: Serialize>(blocks: &[T]) -> Vec<Value> {
    blocks
        .iter()
        .map(|block| {
            let mut value =
                serde_json::to_value(block).expect("a request block serializes to JSON");
            remove_cache_control(&mut value);

            if let Some(nested) = value
                .pointer_mut("/source/content")
                .and_then(Value::as_array_mut)
            {
                nested.iter_mut().for_each(remove_cache_control);
            }

            value
        })
        .collect()
}

fn remove_cache_control(block: &mut Value) {
    if let Some(block) = block.as_object_mut() {
        block.remove("cache_control");
    }
}

/// Anthropic's recorded-test routes: the metered API over HTTP, and the
/// subscription through Claude Code.
pub(crate) static TEST_SUPPORT: AnthropicTestSupport = AnthropicTestSupport;

pub(crate) struct AnthropicTestSupport;

impl ProviderTestSupport for AnthropicTestSupport {
    fn api(&self) -> &'static dyn ProviderTestRoute {
        &API_ROUTE
    }

    fn subscription(&self) -> Option<TestRoute> {
        Some(TestRoute::Agent(&SUBSCRIPTION_ROUTE))
    }
}

/// The name a recording selects its Claude Code login by.
const RECORDING_LOGIN: &str = "recording";

static SUBSCRIPTION_ROUTE: SubscriptionTestRoute = SubscriptionTestRoute;

/// The subscription route, through Claude Code's ACP adapter.
///
/// Requests take the production path, `start_query`, with only the provider's
/// ACP runtime swapped: recording reaches the installed adapter and writes its
/// JSON-RPC traffic into the cassette, and replay answers from that traffic
/// without spawning anything.
/// Replay also skips the login check, which would otherwise run the installed
/// adapter.
struct SubscriptionTestRoute;

impl AgentTestRoute for SubscriptionTestRoute {
    fn provider(
        &self,
        config: &LlmProviderConfig,
        cassette: &Path,
        recording: bool,
    ) -> result::Result<AgentTestProvider, String> {
        let observed = Observed::new(cassette.with_extension("jsonl"));
        let mut config = config.anthropic.clone();

        let runtime = if recording {
            // A registered login is selected by name, the way `--auth
            // sub:<name>` selects one; without one, Claude Code's inherited
            // login is used.
            config.auth = match recording_login() {
                Some(directory) => {
                    config
                        .acp_config_dirs
                        .insert(RECORDING_LOGIN.to_owned(), directory.into_string());
                    vec![AuthEntry::Subscription(Some(RECORDING_LOGIN.to_owned()))]
                }
                None => vec![AuthEntry::Subscription(None)],
            };
            acp::Runtime::recording(&observed)
        } else {
            config.auth = vec![AuthEntry::Subscription(None)];
            acp::Runtime::replaying(&observed)?
        };

        let mut provider = Anthropic::new(&config)
            .map_err(|error| error.to_string())?
            .with_prefix_mismatch(PrefixMismatchBehavior::Error);
        provider.acp = runtime;
        provider.check_login = if recording {
            // A recording made with an unqualified runtime is rejected on
            // replay, so refuse it before spending subscription allowance.
            |directory| {
                Box::pin(async move {
                    let notices = acp::inspect_login(directory).await?;
                    assert!(
                        notices.is_empty(),
                        "recordings need the qualified runtime: {notices:?}"
                    );
                    Ok(notices)
                })
            }
        } else {
            |_| Box::pin(async { Ok(vec![]) })
        };
        Ok(AgentTestProvider {
            provider: Box::new(provider),
            observer: Box::new(observed),
        })
    }

    fn model(&self) -> ModelDetails {
        subscription_model("claude-haiku-5-5")
    }
}

/// Describe `name` as the subscription route sees it, for a recorded test that
/// needs a model other than the route's own.
pub(crate) fn subscription_model(name: &str) -> ModelDetails {
    acp::model_details(&name.parse().expect("a valid model name"))
}

static API_ROUTE: StrictApiTestRoute = StrictApiTestRoute(ApiTestRoute {
    id: ProviderId::Anthropic,
    base_url: |config| config.anthropic.base_url.clone(),
    set_base_url: |config, url| config.anthropic.base_url = url,
    use_replay_credentials: |config| {
        config.anthropic.api_key_env = replay_credential_env().into();
    },
    model: || ModelDetails {
        id: "anthropic/claude-haiku-4-5".parse().unwrap(),
        display_name: None,
        context_window: Some(200_000),
        max_output_tokens: Some(64_000),
        reasoning: Some(ReasoningDetails::budgetted(1024, None)),
        knowledge_cutoff: None,
        deprecated: None,
        structured_output: None,
        prefill: None,
        subscription: None,
        features: vec!["interleaved-thinking", "context-editing"],
    },
});

/// The metered API test route.
///
/// Configures the provider with `prefix_mismatch_behavior = "error"` so that a
/// recorded test modifying `system`, `tools`, or an earlier message fails with
/// HTTP 400 instead of silently dropping thinking blocks.
pub(crate) struct StrictApiTestRoute(ApiTestRoute);

impl ProviderTestRoute for StrictApiTestRoute {
    fn base_url(&self, config: &LlmProviderConfig) -> String {
        self.0.base_url(config)
    }

    fn set_base_url(&self, config: &mut LlmProviderConfig, url: String) {
        self.0.set_base_url(config, url);
    }

    fn use_replay_credentials(&self, config: &mut LlmProviderConfig) {
        self.0.use_replay_credentials(config);
    }

    fn provider(
        &self,
        config: &LlmProviderConfig,
        _recording: bool,
    ) -> result::Result<Box<dyn DynProvider>, String> {
        // `Anthropic::new` is what `get_provider` calls for this provider.
        Anthropic::new(&config.anthropic)
            .map(|provider| {
                Box::new(provider.with_prefix_mismatch(PrefixMismatchBehavior::Error))
                    as Box<dyn DynProvider>
            })
            .map_err(|error| error.to_string())
    }

    fn model(&self) -> ModelDetails {
        self.0.model()
    }
}
