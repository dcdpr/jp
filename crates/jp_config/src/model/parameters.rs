//! LLM model parameters configuration.

use std::{fmt, str::FromStr};

use indexmap::IndexMap;
use schematic::{Config, ConfigEnum, PartialConfig as _};
use serde::{Deserialize, Deserializer, Serialize, de::Error as DeError};

use crate::{
    BoxedError,
    assignment::{
        AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, assign_switching_form, missing_key,
    },
    delta::{
        PartialConfigDelta, delta_opt, delta_opt_at, delta_opt_mergeable_vec, delta_opt_partial,
        delta_opt_partial_at, path,
    },
    fill::{FillDefaults, fill_opt},
    internal::merge::vec_with_strategy,
    partial::{ToPartial, partial_opt, partial_opt_config, partial_opts},
    types::{json_value::JsonValue, vec::MergeableVec},
};

/// Assistant-specific configuration.
///
/// Parameters JP does not model are collected into [`Self::other`], so a
/// provider-specific key can be written directly in the parameter block.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(default, rename_all = "snake_case")]
pub struct ParametersConfig {
    /// Maximum number of tokens to generate.
    ///
    /// This can usually be left unset, in which case the model will be allowed
    /// to generate as many tokens as it supports.
    /// However, some providers, especially local ones such as `Ollama`, may set
    /// a very low token limit based on the local machine's resources, in such
    /// cases, it might be necessary to set a higher limit if your conversation
    /// is long or has more context attached.
    ///
    /// If unset, some providers may use "request chaining" to allow the model
    /// to generate more tokens than the maximum token limit of the model, if
    /// the model had not finished its complete response after the first
    /// request.
    /// You can either set `chain_on_max_tokens` to `false` for a given
    /// provider, or explicitly set this `max_tokens` parameter to a specific
    /// value to avoid request chaining.
    /// While request chaining is generally useful, sometimes you might want to
    /// have more tighter cost controls.
    pub max_tokens: Option<u32>,

    /// Reasoning configuration.
    ///
    /// - `off`: Reasoning is disabled.
    /// - `auto`: Reasoning is enabled with defaults (if supported).
    /// - `<effort>`: Reasoning is enabled with the specified effort.
    #[setting(nested)]
    pub reasoning: Option<ReasoningConfig>,

    /// Capacity tier to request from the provider.
    ///
    /// If unset, no tier is sent and the provider's own default applies.
    ///
    /// - `off`: Send no tier, taking whatever the account is set up for.
    /// - `flex`: Slower and best-effort, priced at a discount where the
    ///   provider offers one.
    /// - `standard`: Regular priority and regular pricing.
    /// - `priority`: Faster and served from prioritized capacity, priced above
    ///   the regular rate where the provider charges for it.
    ///
    /// `off` puts the same request on the wire as leaving this unset, but as a
    /// value rather than an absence, so it overrides a tier set by a
    /// lower-precedence layer.
    /// It is also not the same as `standard`, which names a rung and is sent as
    /// one.
    ///
    /// Which tiers are available depends on the provider, the model, and the
    /// account.
    /// A provider that sells no equivalent of the requested tier refuses the
    /// query and says so, rather than quietly falling back to a rung that costs
    /// something else: `anthropic` has no `flex`, for instance.
    ///
    /// That refusal is per provider, not per model.
    /// A provider that sells the tier but cannot serve the chosen model with it
    /// may still serve the request from another tier and bill accordingly,
    /// which is what `openrouter` does for a model with no flex endpoints.
    /// Local providers (`ollama`, `llamacpp`) have no tiers at all and ignore
    /// this setting rather than refusing.
    ///
    /// Providers serve each tier from separate capacity, so changing this value
    /// discards the prompt cache built up by earlier turns.
    ///
    /// Setting `flex` here does not change request timeouts.
    /// Because a flex request can wait in the provider's queue for several
    /// minutes before the response starts, raise
    /// `assistant.request.stream_idle_timeout_secs` to match (for example to
    /// `"15m"`).
    /// Otherwise JP times out and retries the request while it is still queued.
    pub service_tier: Option<ServiceTier>,

    /// Temperature of the model.
    ///
    /// Controls the randomness of the output.
    /// Higher values (e.g. 0.8) make the output more random, while lower values
    /// (e.g. 0.2) make it more deterministic.
    pub temperature: Option<f32>,

    /// Control the randomness and diversity of the generated text.
    /// Also known as *nucleus sampling*.
    ///
    /// For example, if `top_p` is set to 0.8, the model will consider the top
    /// tokens whose cumulative probability just exceeds 0.8.
    /// This means the model will focus on the most probable options, making the
    /// output more controlled and less random.
    ///
    /// As opposed to `top_k`, this is a dynamic approach that considers tokens
    /// until their cumulative probability reaches a threshold P.
    pub top_p: Option<f32>,

    /// Control the diversity and focus of the model's output.
    /// It determines how many of the most likely tokens (words or subwords) the
    /// model should consider when generating a response.
    ///
    /// As opposed to `top_p`, it is a fixed-size approach that considers the
    /// top K most probable tokens, discarding the rest.
    pub top_k: Option<u32>,

    /// The `stop_words` parameter can be set to specific sequences, such as a
    /// period or specific word, to stop the model from generating text when it
    /// encounters these sequences.
    #[setting(
        default,
        partial_via = MergeableVec::<String>,
        merge = vec_with_strategy,
    )]
    pub stop_words: Vec<String>,

    /// Where the parameters JP does not model are collected.
    ///
    /// Not a key to write.
    /// A parameter JP does not recognize is written in the block itself and
    /// forwarded to the provider as given:
    ///
    /// ```toml
    /// [assistant.model.parameters]
    /// presence_penalty = 0.5
    /// ```
    ///
    /// Flattened, so the parameters reach the wire under their own names and
    /// this field is never a key anyone writes.
    /// That is also what keeps them: the compat layer strips whatever the
    /// schema does not name, and skips a struct holding a flattened field for
    /// exactly this reason.
    ///
    /// A parameter may itself be called `other`, with one exception: a *table*
    /// by that name is read as the form earlier versions nested parameters
    /// under, and its entries become parameters of the block.
    #[setting(flatten, default, merge = schematic::merge::merge_iter)]
    pub other: IndexMap<String, JsonValue>,
}

/// Deserialize a parameter block, hoisting a legacy `other` table into it.
///
/// A provider parameter is written in the block itself and collected by the
/// flattened [`ParametersConfig::other`].
/// Config files and stored conversation configs written before that nested them
/// under an explicit `other` table, and left alone those entries would land in
/// a parameter *named* `other` and reach the provider as one.
///
/// A nested entry loses to a parameter of the same name written in the block,
/// and a value named `other` that is not a table is a parameter rather than the
/// legacy collector.
///
/// Applied through `#[setting(deserialize_with = ...)]` on the field holding
/// this config, so the generated field-by-field deserializer still does the
/// collecting.
///
/// # Errors
///
/// Returns an error if the block is not a map, or if any field in it fails to
/// deserialize.
pub(crate) fn deserialize_hoisting_legacy_other<'de, D>(
    deserializer: D,
) -> Result<PartialParametersConfig, D::Error>
where
    D: Deserializer<'de>,
{
    let mut map = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;

    if let Some(value) = map.remove("other") {
        match value {
            // Hoisted beneath the block's own parameters rather than over them:
            // the nested form is input being migrated, so a writer that knows
            // only the current spelling has to be able to override it.
            serde_json::Value::Object(legacy) => {
                for (key, value) in legacy {
                    map.entry(key).or_insert(value);
                }
            }

            // Only a table can be the collector, so a value of any other type
            // is a parameter that happens to be called `other`.
            value => {
                map.insert("other".to_owned(), value);
            }
        }
    }

    let mut partial: PartialParametersConfig =
        serde_json::from_value(serde_json::Value::Object(map)).map_err(DeError::custom)?;

    // A block naming no provider parameter has said nothing about them, which
    // is what an absent field means everywhere it is read: an inquiry block
    // inherits one, and a delta records no change to one. Collecting into an
    // empty map would instead pin the field to "no parameters" and stop the
    // assistant's from arriving.
    if partial.other.as_ref().is_some_and(IndexMap::is_empty) {
        partial.other = None;
    }

    Ok(partial)
}

impl ParametersConfig {
    /// Returns an unmodeled provider parameter from [`Self::other`] by name.
    ///
    /// Returns `None` when the parameter is absent or set to `null`, so a
    /// parameter cleared in a later layer reads the same as one that was never
    /// set.
    #[must_use]
    pub fn parameter(&self, name: &str) -> Option<&JsonValue> {
        self.other.get(name).filter(|value| !value.is_null())
    }

    /// Iterates over unmodeled provider parameters in [`Self::other`], skipping
    /// any set to `null`.
    pub fn parameters(&self) -> impl Iterator<Item = (&str, &JsonValue)> {
        self.other
            .iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(name, value)| (name.as_str(), value))
    }
}

impl AssignKeyValue for PartialParametersConfig {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "max_tokens" => self.max_tokens = kv.try_some_u32()?,
            "service_tier" => self.service_tier = kv.try_some_from_str()?,
            "temperature" => self.temperature = kv.try_some_f32()?,
            "top_p" => self.top_p = kv.try_some_f32()?,
            "top_k" => self.top_k = kv.try_some_u32()?,
            _ if kv.p("stop_words") => {
                kv.try_some_mergeable_strings(&mut self.stop_words, vec_with_strategy, unknown)?;
            }
            _ if kv.p("reasoning") => self.reasoning.assign(kv, unknown)?,

            // Anything else is a provider parameter JP does not model, named
            // as it reaches the provider. `other` holds them but is flattened,
            // so it is not a name to trim here: a parameter called `other`
            // is addressed like any other.
            _ => kv.assign_to_entry(self.other.get_or_insert_default(), unknown)?,
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialParametersConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            max_tokens: delta_opt(self.max_tokens.as_ref(), next.max_tokens),
            reasoning: delta_opt_partial(self.reasoning.as_ref(), next.reasoning),
            service_tier: delta_opt(self.service_tier.as_ref(), next.service_tier),
            temperature: delta_opt(self.temperature.as_ref(), next.temperature),
            top_p: delta_opt(self.top_p.as_ref(), next.top_p),
            top_k: delta_opt(self.top_k.as_ref(), next.top_k),
            stop_words: delta_opt_mergeable_vec(self.stop_words.as_ref(), next.stop_words),
            other: delta_opt(self.other.as_ref(), next.other),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            max_tokens: delta_opt_at(
                &path(prefix, "max_tokens"),
                self.max_tokens.as_ref(),
                next.max_tokens,
                unsets,
            ),
            reasoning: delta_opt_partial_at(
                &path(prefix, "reasoning"),
                self.reasoning.as_ref(),
                next.reasoning,
                unsets,
            ),
            service_tier: delta_opt_at(
                &path(prefix, "service_tier"),
                self.service_tier.as_ref(),
                next.service_tier,
                unsets,
            ),
            temperature: delta_opt_at(
                &path(prefix, "temperature"),
                self.temperature.as_ref(),
                next.temperature,
                unsets,
            ),
            top_p: delta_opt_at(
                &path(prefix, "top_p"),
                self.top_p.as_ref(),
                next.top_p,
                unsets,
            ),
            top_k: delta_opt_at(
                &path(prefix, "top_k"),
                self.top_k.as_ref(),
                next.top_k,
                unsets,
            ),
            stop_words: delta_opt_mergeable_vec(self.stop_words.as_ref(), next.stop_words),
            other: delta_opt_at(
                &path(prefix, "other"),
                self.other.as_ref(),
                next.other,
                unsets,
            ),
        }
    }
}

impl FillDefaults for PartialParametersConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            max_tokens: self.max_tokens.or(defaults.max_tokens),
            reasoning: fill_opt(self.reasoning, defaults.reasoning),
            service_tier: self.service_tier.or(defaults.service_tier),
            temperature: self.temperature.or(defaults.temperature),
            top_p: self.top_p.or(defaults.top_p),
            top_k: self.top_k.or(defaults.top_k),
            stop_words: self.stop_words.or(defaults.stop_words),
            other: self.other.or(defaults.other),
        }
    }
}

impl ToPartial for ParametersConfig {
    fn to_partial(&self) -> Self::Partial {
        Self::Partial {
            max_tokens: partial_opts(self.max_tokens.as_ref(), None),
            reasoning: partial_opt_config(self.reasoning.as_ref(), None),
            service_tier: partial_opts(self.service_tier.as_ref(), None),
            temperature: partial_opts(self.temperature.as_ref(), None),
            top_p: partial_opts(self.top_p.as_ref(), None),
            top_k: partial_opts(self.top_k.as_ref(), None),
            stop_words: partial_opt(&MergeableVec::from(self.stop_words.clone()), None),
            other: partial_opt(&self.other, None),
        }
    }
}

/// Capacity tier to request from the provider.
///
/// Providers sell more than one grade of capacity for the same model, trading
/// price against latency and availability.
/// The variants name the rungs JP understands; each provider maps them onto its
/// own wire vocabulary, and refuses the request when it sells no equivalent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ConfigEnum)]
#[serde(rename_all = "lowercase")]
pub enum ServiceTier {
    /// Take no part in tier selection, leaving the account's own default to
    /// decide.
    ///
    /// Every provider expresses this by sending no tier at all, which is what
    /// an unset tier does too.
    /// The difference is precedence: this is a value, so it overrides a tier a
    /// lower layer asked for.
    Off,

    /// Cheaper and slower, with best-effort availability.
    Flex,

    /// Regular priority and regular pricing.
    Standard,

    /// Faster and more expensive, served from prioritized capacity.
    Priority,
}

/// Define the name to serialize and deserialize for a unit variant.
mod strings {
    use crate::named_unit_variant;

    named_unit_variant!(off);
    named_unit_variant!(auto);
}

/// Reasoning configuration.
#[derive(Debug, Clone, Copy, PartialEq, Config)]
#[config(serde(untagged), skip_custom_untagged_enum_deserialize_impl)]
pub enum ReasoningConfig {
    /// Reasoning is disabled, regardless of the model's capabilities.
    #[setting(with = "strings::off", literal = "off")]
    Off,

    /// Reasoning is enabled with reasonable defaults if the model supports it,
    /// otherwise disabled.
    #[setting(default, with = "strings::auto", literal = "auto")]
    Auto,

    /// Reasoning is enabled with custom configuration, unless the model is
    /// known to not support reasoning.
    #[setting(nested)]
    Custom(CustomReasoningConfig),
}

impl AssignKeyValue for PartialReasoningConfig {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" if kv.is_json_null() => *self = Self::empty(),
            "" => *self = kv.try_object_or_from_str(unknown)?,
            _ => {
                if let Self::Custom(custom) = self {
                    return custom.assign(kv, unknown);
                }

                // A field of the custom form switches to it, unless the
                // assignment set nothing: a key no field accepts leaves `off`
                // or `auto` as it was.
                let promoted = PartialCustomReasoningConfig::default();
                if let Some(custom) = assign_switching_form(&promoted, kv, unknown)? {
                    *self = Self::Custom(custom);
                }
            }
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialReasoningConfig {
    fn delta(&self, next: Self) -> Self {
        match (self, next) {
            (Self::Custom(prev), Self::Custom(next)) => Self::Custom(prev.delta(next)),
            (_, next) => next,
        }
    }
}

impl FillDefaults for PartialReasoningConfig {
    fn fill_from(self, defaults: Self) -> Self {
        match (self, defaults) {
            (Self::Custom(s), Self::Custom(d)) => Self::Custom(s.fill_from(d)),
            (s, _) => s,
        }
    }
}

impl ToPartial for ReasoningConfig {
    fn to_partial(&self) -> Self::Partial {
        match self {
            Self::Off => Self::Partial::Off,
            Self::Auto => Self::Partial::Auto,
            Self::Custom(v) => Self::Partial::Custom(v.to_partial()),
        }
    }
}

impl FromStr for PartialReasoningConfig {
    type Err = BoxedError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "off" => Self::Off,
            "auto" => Self::Auto,
            _ => Self::Custom(PartialCustomReasoningConfig::from_str(s)?),
        })
    }
}

impl FromStr for ReasoningConfig {
    type Err = BoxedError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let partial = PartialReasoningConfig::from_str(s)?;
        Self::from_partial(partial, vec![]).map_err(Into::into)
    }
}

/// Custom reasoning configuration.
#[derive(Debug, Clone, Copy, PartialEq, Config)]
pub struct CustomReasoningConfig {
    /// Effort to use for reasoning.
    #[setting(default)]
    pub effort: ReasoningEffort,

    /// Whether to exclude reasoning tokens from the response.
    /// The model will still generate reasoning tokens, but they will not be
    /// included in the response.
    #[setting(default)]
    pub exclude: bool,
}

impl AssignKeyValue for PartialCustomReasoningConfig {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "effort" => self.effort = kv.try_some_from_str()?,
            "exclude" => self.exclude = kv.try_some_bool()?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialCustomReasoningConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            effort: delta_opt(self.effort.as_ref(), next.effort),
            exclude: delta_opt(self.exclude.as_ref(), next.exclude),
        }
    }
}

impl FillDefaults for PartialCustomReasoningConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            effort: self.effort.or(defaults.effort),
            exclude: self.exclude.or(defaults.exclude),
        }
    }
}

impl ToPartial for CustomReasoningConfig {
    fn to_partial(&self) -> Self::Partial {
        Self::Partial {
            effort: partial_opt(&self.effort, None),
            exclude: partial_opt(&self.exclude, None),
        }
    }
}

impl FromStr for PartialCustomReasoningConfig {
    type Err = BoxedError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Self {
            effort: Some(s.parse()?),
            exclude: None,
        })
    }
}

impl From<CustomReasoningConfig> for ReasoningConfig {
    fn from(config: CustomReasoningConfig) -> Self {
        Self::Custom(config)
    }
}

impl From<PartialCustomReasoningConfig> for PartialReasoningConfig {
    fn from(config: PartialCustomReasoningConfig) -> Self {
        Self::Custom(config)
    }
}

/// Effort to use for reasoning.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, ConfigEnum)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    /// Disable reasoning entirely.
    ///
    /// Providers map this to their native "off" mechanism (e.g. OpenAI `none`).
    /// If a provider doesn't support fully disabling reasoning, it uses the
    /// lowest available effort level.
    /// Set `reasoning = "off"` to disable reasoning on every model that allows
    /// it.
    None,

    /// Allows the model to decide the effort to use.
    /// If the model does not support auto-mode, it will fall back to `Medium`.
    Auto,

    /// Maximum effort with no constraints on token spending.
    ///
    /// Only supported by certain models (e.g., Claude Opus 4.6).
    /// For models that don't support this level, it falls back to `XHigh`.
    Max,

    /// Allocates an extremely large portion of tokens for reasoning
    /// (approximately 90% of `max_tokens`)
    XHigh,

    /// Allocates a large portion of tokens for reasoning (approximately 80% of
    /// `max_tokens`)
    High,

    /// Allocates a moderate portion of tokens (approximately 50% of
    /// `max_tokens`)
    #[default]
    Medium,

    /// Allocates a smaller portion of tokens (approximately 20% of
    /// `max_tokens`)
    Low,

    /// Allocates an extremely small portion of tokens (approximately 10% of
    /// `max_tokens`)
    ///
    /// Also accepted as `minimal`, the name OpenAI and Google use for this
    /// level.
    /// Models without this level fall back to the nearest supported level,
    /// usually `low`.
    #[serde(alias = "minimal")]
    Xlow,

    /// Allocate a specific number of tokens for reasoning.
    #[variant(fallback)]
    Absolute(Tokens),
}

impl ReasoningEffort {
    /// Convert the effort to the absolute number of tokens to use.
    #[must_use]
    pub const fn to_tokens(self, max_tokens: u32) -> u32 {
        match self {
            Self::None => 0,
            Self::Max => max_tokens,
            Self::XHigh => max_tokens.saturating_mul(90) / 100,
            Self::High => max_tokens.saturating_mul(80) / 100,
            Self::Auto | Self::Medium => max_tokens.saturating_mul(50) / 100,
            Self::Low => max_tokens.saturating_mul(20) / 100,
            Self::Xlow => max_tokens.saturating_mul(10) / 100,
            Self::Absolute(Tokens(tokens)) => tokens,
        }
    }

    /// Convert the effort to a relative effort, based on the given maximum
    /// number of tokens.
    #[must_use]
    pub const fn abs_to_rel(&self, max_tokens: Option<u32>) -> Option<Self> {
        match (self, max_tokens) {
            (Self::Absolute(Tokens(tokens)), Some(max)) => Some(if *tokens > (max * 90) / 100 {
                Self::Max
            } else if *tokens > (max * 80) / 100 {
                Self::XHigh
            } else if *tokens > (max * 50) / 100 {
                Self::High
            } else if *tokens > (max * 20) / 100 {
                Self::Medium
            } else {
                Self::Low
            }),
            (Self::Absolute(_), None) => None,
            (_, _) => Some(*self),
        }
    }
}

/// Wrapper around a number of tokens.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Tokens(u32);

impl fmt::Display for Tokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for Tokens {
    type Err = BoxedError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Self(s.parse()?))
    }
}

impl TryFrom<&str> for Tokens {
    type Error = BoxedError;

    fn try_from(s: &str) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<u32> for Tokens {
    fn from(v: u32) -> Self {
        Self(v)
    }
}

#[cfg(test)]
#[path = "parameters_tests.rs"]
mod tests;
