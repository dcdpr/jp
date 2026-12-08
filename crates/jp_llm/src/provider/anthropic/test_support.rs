//! Test-only support for the Anthropic provider: a constructor that bypasses
//! the credential chain, the request-building seam, the recorded-test routes,
//! and assertions that a request extends the previous one.

use std::{fmt, result};

use async_anthropic::types::{CreateMessagesRequest, Message, System};
use jp_config::{
    model::id::ProviderId,
    providers::llm::{
        LlmProviderConfig,
        anthropic::{AnthropicConfig, AuthEntry, SubscriptionFlow},
    },
};
use jp_credentials::PROVIDER_ANTHROPIC;
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    credential::Credential,
    error::Result,
    model::{ModelDetails, ReasoningDetails},
    provider::{
        DynProvider,
        anthropic::{
            Anthropic, BetaFeatures, CLAUDE_CODE_IDENTITY_LINE, IDENTITY_LINE_OVERRIDE, acp,
            create_request, http,
        },
        notices::SeenNotices,
        tests::test_support::{
            ApiTestRoute, ProviderTestRoute, ProviderTestSupport, first_stored_profile, number_ids,
            replay_credential_env,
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
            check_login: acp::inspect_login,
        }
    }

    /// Build the Anthropic wire request for `query` and serialize it to JSON
    /// without sending.
    /// Test-only seam for snapshotting request construction (notably compaction
    /// projection) across providers.
    pub(crate) fn request_value(&self, model: &ModelDetails, query: ChatQuery) -> Result<Value> {
        let bearer = matches!(self.fixed_credential, Some(Credential::Bearer(_)));
        let (request, ..) = create_request(model, query, true, &self.beta, bearer)?;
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

/// Anthropic's recorded-test routes.
///
/// Both reach the same host; a subscription request differs by its bearer
/// token, the Claude Code fingerprint, and the identity line leading its system
/// content.
pub(crate) static TEST_SUPPORT: AnthropicTestSupport = AnthropicTestSupport;

pub(crate) struct AnthropicTestSupport;

impl ProviderTestSupport for AnthropicTestSupport {
    fn api(&self) -> &'static dyn ProviderTestRoute {
        &API_ROUTE
    }

    fn subscription(&self) -> Option<&'static dyn ProviderTestRoute> {
        Some(&SUBSCRIPTION_ROUTE)
    }

    /// Strip the transport-mandated identity line, then erase what the model
    /// authored.
    fn project_request(&self, body: &Value) -> Value {
        let mut body = body.clone();

        strip_identity_line(&mut body);

        // Only an assistant turn holds the model's words. A `text` block in
        // `system` is JP's own prompt and stays compared.
        for message in body
            .get_mut("messages")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if message.get("role").and_then(Value::as_str) != Some("assistant") {
                continue;
            }

            for block in message
                .get_mut("content")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                erase_model_output(block);
            }
        }

        // `id` names a tool call, `tool_use_id` is how its result answers it.
        // Both are minted by the host.
        number_ids(&mut body, &["id", "tool_use_id"]);

        body
    }
}

/// Remove the Claude Code identity line block from `system`, and omit `system`
/// entirely if no blocks remain so the request matches one built without a
/// system prompt.
fn strip_identity_line(body: &mut Value) {
    let Some(system) = body.get_mut("system").and_then(Value::as_array_mut) else {
        return;
    };

    system.retain(|block| {
        let text = block
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default();
        text != CLAUDE_CODE_IDENTITY_LINE && text != IDENTITY_LINE_OVERRIDE
    });

    if system.is_empty()
        && let Some(body) = body.as_object_mut()
    {
        body.remove("system");
    }
}

/// Replace model-generated fields in an assistant content block with fixed
/// placeholders for snapshot comparison.
fn erase_model_output(block: &mut Value) {
    match block
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "text" => replace_string(block, "text", "<model prose>"),

        // The thinking text is the model's; the signature is that text in a
        // form only the host can verify.
        "thinking" => {
            replace_string(block, "thinking", "<model prose>");
            replace_string(block, "signature", "<opaque>");
        }

        "tool_use" => {
            if let Some(input) = block.get_mut("input") {
                *input = Value::from("<model arguments>");
            }
        }

        _ => {}
    }
}

fn replace_string(block: &mut Value, key: &str, placeholder: &str) {
    if let Some(value) = block.get_mut(key)
        && value.is_string()
    {
        *value = Value::from(placeholder);
    }
}

static SUBSCRIPTION_ROUTE: SubscriptionTestRoute = SubscriptionTestRoute;

/// The direct HTTP subscription route.
///
/// Recording authenticates exactly as a user's own machine does: through the
/// credential store, resolved by the same chain a real request walks.
/// Logging in is a one-time `jp provider llm auth login anthropic`, and refresh
/// and rotation are then the production code's problem rather than the
/// harness's.
pub(crate) struct SubscriptionTestRoute;

impl ProviderTestRoute for SubscriptionTestRoute {
    fn base_url(&self, config: &LlmProviderConfig) -> String {
        config.anthropic.base_url.clone()
    }

    fn set_base_url(&self, config: &mut LlmProviderConfig, url: String) {
        config.anthropic.base_url = url;
    }

    fn provider(
        &self,
        config: &LlmProviderConfig,
        recording: bool,
    ) -> result::Result<Box<dyn DynProvider>, String> {
        // A replayed cassette answers without authenticating, so the token only
        // has to exist. Reading the store on replay would make the suite
        // depend on the machine running it.
        if !recording {
            return Ok(Box::new(Anthropic::with_credential(
                &config.anthropic,
                Credential::Bearer("test-token".to_owned()),
            )));
        }

        let profile = first_stored_profile(PROVIDER_ANTHROPIC).ok_or(
            "recording needs a stored Claude subscription; run `jp provider llm auth login \
             anthropic` once",
        )?;

        let mut config = config.anthropic.clone();
        config.auth = vec![AuthEntry::Subscription(Some(profile))];
        config.subscription_flow = SubscriptionFlow::Direct;

        Anthropic::new(&config)
            .map(|provider| Box::new(provider) as Box<dyn DynProvider>)
            .map_err(|error| error.to_string())
    }

    fn model(&self) -> ModelDetails {
        API_ROUTE.model()
    }
}

static API_ROUTE: ApiTestRoute = ApiTestRoute {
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
};
