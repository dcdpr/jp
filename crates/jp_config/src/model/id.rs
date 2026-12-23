//! LLM model ID configuration.

mod alias;

use std::{fmt, str::FromStr};

use indexmap::IndexMap;
use jp_id::{
    Id,
    parts::{TargetId, Variant},
};
use schematic::{Config, ConfigEnum, PartialConfig as _, Schematic};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, MapAccess, Visitor},
};

use crate::{
    assignment::{
        AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, assign_switching_form, missing_key,
    },
    delta::{PartialConfigDelta, delta_opt},
    fill::FillDefaults,
    partial::{ToPartial, partial_opt},
};

/// Either a [`ModelIdConfig`] or a named alias for one.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(serde(untagged), skip_custom_untagged_enum_deserialize_impl)]
pub enum ModelIdOrAliasConfig {
    /// A model ID configuration.
    #[setting(nested, empty)]
    Id(ModelIdConfig),

    /// A named alias for a model ID configuration.
    ///
    /// The matching [`ModelIdConfig`] can be fetched using
    /// [`LlmProviderConfig::aliases`].
    ///
    /// [`LlmProviderConfig::aliases`]: crate::providers::llm::LlmProviderConfig::aliases
    #[setting(with = "alias")]
    Alias(String),
}

impl AssignKeyValue for PartialModelIdOrAliasConfig {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            // Clearing replaces the whole id: it is one value spelled across two
            // fields, and half an id takes its missing half from whatever model
            // the layer below names.
            "" if kv.is_json_null() => *self = Self::empty(),
            "" => *self = kv.try_object_or_from_str(unknown)?,
            "provider" | "name" => match self {
                Self::Id(id) => id.assign(kv, unknown)?,
                // Assigning `provider` or `name` replaces the alias with a
                // `ModelIdConfig`, matching config-file layering. An incomplete
                // pair fails at build time unless a later layer supplies the
                // missing field.
                Self::Alias(_) => {
                    let promoted = PartialModelIdConfig::default();
                    if let Some(id) = assign_switching_form(&promoted, kv, unknown)? {
                        *self = Self::Id(id);
                    }
                }
            },
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialModelIdOrAliasConfig {
    fn delta(&self, next: Self) -> Self {
        match (self, next) {
            // A model id is one value spelled across two fields, so a changed id
            // is recorded whole. Keeping only the field that differs leaves a
            // half id, which takes its missing half from whatever model the
            // layer below happens to name.
            (Self::Id(prev), Self::Id(next)) => {
                if prev.delta(next.clone()).is_empty() {
                    Self::empty()
                } else {
                    Self::Id(next)
                }
            }
            (Self::Alias(prev), Self::Alias(next)) if prev == &next => Self::empty(),
            (_, next) => next,
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        // Record an explicit unset when a model ID is cleared, since an empty
        // partial otherwise merges as no change.
        if !self.is_empty() && next.is_empty() {
            unsets.push(prefix.to_owned());
            return Self::empty();
        }

        self.delta(next)
    }
}

impl FillDefaults for PartialModelIdOrAliasConfig {
    fn fill_from(self, defaults: Self) -> Self {
        match (self, defaults) {
            (Self::Id(s), Self::Id(d)) => Self::Id(s.fill_from(d)),
            // A value carrying no information takes the default whole, even
            // across variants: an unset id filling from a config that names its
            // model by alias has to end up with that alias.
            (s, d) if s.is_empty() => d,
            (s, _) => s,
        }
    }
}

impl ToPartial for ModelIdOrAliasConfig {
    fn to_partial(&self) -> Self::Partial {
        match self {
            Self::Id(id) => Self::Partial::Id(id.to_partial()),
            Self::Alias(alias) => Self::Partial::Alias(alias.clone()),
        }
    }
}

impl FromStr for ModelIdOrAliasConfig {
    type Err = ModelIdConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ModelIdConfig::from_str(s)
            .map(Self::Id)
            .or_else(|_| Ok(Self::Alias(s.to_owned())))
    }
}

impl From<&str> for PartialModelIdOrAliasConfig {
    fn from(s: &str) -> Self {
        PartialModelIdConfig::from_str(s).map_or_else(|_| Self::Alias(s.to_owned()), Self::Id)
    }
}

impl FromStr for PartialModelIdOrAliasConfig {
    type Err = ModelIdConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        PartialModelIdConfig::from_str(s)
            .map(Self::Id)
            .or_else(|_| Ok(Self::Alias(s.to_owned())))
    }
}

impl fmt::Display for ModelIdOrAliasConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Id(id) => id.fmt(f),
            Self::Alias(alias) => f.write_str(alias),
        }
    }
}

impl fmt::Display for PartialModelIdOrAliasConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Id(id) => id.fmt(f),
            Self::Alias(alias) => f.write_str(alias),
        }
    }
}

impl ModelIdOrAliasConfig {
    /// Returns the resolved model ID.
    ///
    /// # Panics
    ///
    /// Panics if the model ID is an unresolved alias.
    /// After [`AppConfig::resolve_aliases()`] has been called, all model IDs
    /// are guaranteed to be the `Id` variant.
    ///
    /// [`AppConfig::resolve_aliases()`]: crate::AppConfig::resolve_aliases
    #[must_use]
    pub fn resolved(&self) -> &ModelIdConfig {
        match self {
            Self::Id(id) => id,
            Self::Alias(alias) => panic!(
                "unresolved model alias '{alias}' — AppConfig::resolve_aliases() was not called"
            ),
        }
    }

    /// Resolve to a [`ModelIdConfig`] using the alias map.
    ///
    /// Prefer [`resolved()`] when working with an already-resolved `AppConfig`.
    /// This method is for the resolution step itself and for code paths that
    /// work with partial/unresolved configs.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration cannot be resolved.
    ///
    /// [`resolved()`]: Self::resolved
    pub fn finalize(
        &self,
        aliases: &IndexMap<String, Self>,
    ) -> Result<ModelIdConfig, ModelIdConfigError> {
        match self {
            Self::Id(id) => Ok(id.clone()),
            Self::Alias(alias) => resolve_alias_chain(alias, aliases),
        }
    }

    /// Resolve an `Alias` variant in place using the alias map.
    ///
    /// If this is already `Id`, this is a no-op.
    ///
    /// # Errors
    ///
    /// Returns an error if the alias cannot be resolved.
    pub fn resolve_in_place(
        &mut self,
        aliases: &IndexMap<String, Self>,
    ) -> Result<(), ModelIdConfigError> {
        if let Self::Alias(_) = self {
            *self = Self::Id(self.finalize(aliases)?);
        }
        Ok(())
    }
}

/// A model ID or alias that may be left unset in configuration.
///
/// Uses [`PartialModelIdOrAliasConfig`] as its partial form, finalizing an
/// empty partial to `None` instead of failing validation.
/// Callers that require a model call [`Self::resolved`], which returns
/// [`MissingModelError`] when unset.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OptionalModelIdConfig(Option<ModelIdOrAliasConfig>);

/// Partial form of [`OptionalModelIdConfig`], aliased under the name expected
/// by `#[derive(Config)]` on parent structs.
pub type PartialOptionalModelIdConfig = PartialModelIdOrAliasConfig;

impl OptionalModelIdConfig {
    /// The configured model ID or alias, if one is set.
    #[must_use]
    pub const fn get(&self) -> Option<&ModelIdOrAliasConfig> {
        self.0.as_ref()
    }

    /// The resolved model ID.
    ///
    /// # Errors
    ///
    /// Returns [`MissingModelError`] when no model is set.
    ///
    /// # Panics
    ///
    /// Panics if the model ID is an unresolved alias, as
    /// [`ModelIdOrAliasConfig::resolved`] does.
    pub fn resolved(&self) -> Result<&ModelIdConfig, MissingModelError> {
        self.0
            .as_ref()
            .map(ModelIdOrAliasConfig::resolved)
            .ok_or(MissingModelError)
    }

    /// Resolve an alias in place using the alias map.
    ///
    /// A no-op for an unset model and for a model ID.
    ///
    /// # Errors
    ///
    /// Returns an error if the alias cannot be resolved.
    pub fn resolve_in_place(
        &mut self,
        aliases: &IndexMap<String, ModelIdOrAliasConfig>,
    ) -> Result<(), ModelIdConfigError> {
        self.0
            .as_mut()
            .map_or(Ok(()), |id| id.resolve_in_place(aliases))
    }
}

impl From<ModelIdOrAliasConfig> for OptionalModelIdConfig {
    fn from(id: ModelIdOrAliasConfig) -> Self {
        Self(Some(id))
    }
}

impl From<ModelIdConfig> for OptionalModelIdConfig {
    fn from(id: ModelIdConfig) -> Self {
        Self(Some(ModelIdOrAliasConfig::Id(id)))
    }
}

impl Config for OptionalModelIdConfig {
    type Partial = PartialModelIdOrAliasConfig;

    fn from_partial(
        partial: Self::Partial,
        fields: Vec<String>,
    ) -> Result<Self, schematic::ConfigError> {
        if partial.is_empty() {
            return Ok(Self(None));
        }

        ModelIdOrAliasConfig::from_partial(partial, fields).map(|id| Self(Some(id)))
    }

    fn settings() -> schematic::ConfigSettingMap {
        ModelIdOrAliasConfig::settings()
    }
}

impl Schematic for OptionalModelIdConfig {
    fn schema_name() -> Option<String> {
        ModelIdOrAliasConfig::schema_name()
    }

    fn build_schema(schema: schematic::SchemaBuilder) -> schematic::Schema {
        ModelIdOrAliasConfig::build_schema(schema)
    }
}

impl ToPartial for OptionalModelIdConfig {
    fn to_partial(&self) -> Self::Partial {
        self.0
            .as_ref()
            .map_or_else(Self::Partial::empty, ToPartial::to_partial)
    }
}

/// Error returned when no configuration layer sets `assistant.model.id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("no model is configured: set `assistant.model.id`")]
pub struct MissingModelError;

impl PartialModelIdOrAliasConfig {
    /// Resolve to a [`PartialModelIdConfig`] using a partial alias map.
    ///
    /// Operates entirely on partial values, following alias-to-alias chains.
    /// Used where only a partial config (and its partial alias map) is
    /// available, such as reconstructing a model's provider from a
    /// conversation-stream event.
    ///
    /// # Errors
    ///
    /// Returns an error if the alias chain contains a cycle, or ends in a name
    /// that is neither a known alias nor a valid `provider/name` model ID.
    pub fn finalize(
        &self,
        aliases: &IndexMap<String, Self>,
    ) -> Result<PartialModelIdConfig, ModelIdConfigError> {
        match self {
            Self::Id(id) => Ok(id.clone()),
            Self::Alias(alias) => resolve_partial_alias_chain(alias, aliases),
        }
    }

    /// Replace an `Alias` variant with the partial model ID it names, following
    /// the chain through a partial alias map.
    ///
    /// A no-op for an `Id`, and for an alias the map cannot resolve — an
    /// unresolvable alias is left in place to be reported when the config is
    /// finalized.
    pub fn finalize_in_place(&mut self, aliases: &IndexMap<String, Self>) {
        let Self::Alias(alias) = self else {
            return;
        };

        if let Ok(resolved) = resolve_partial_alias_chain(alias, aliases) {
            *self = Self::Id(resolved);
        }
    }

    /// Resolve to a concrete [`ModelIdConfig`] using the alias map.
    ///
    /// This bridges partial config types (from e.g.
    /// `QuestionTarget::Assistant`) with the alias map in
    /// [`LlmProviderConfig::aliases`].
    /// Alias values may point at other aliases; the chain is followed to a
    /// concrete model ID.
    ///
    /// # Errors
    ///
    /// Returns an error if the alias chain contains a cycle, if it ends in a
    /// name that is neither a known alias nor a valid `provider/name` model ID,
    /// or if a direct ID is missing the provider or name fields.
    ///
    /// [`LlmProviderConfig::aliases`]: crate::providers::llm::LlmProviderConfig::aliases
    pub fn resolve(
        &self,
        aliases: &IndexMap<String, ModelIdOrAliasConfig>,
    ) -> Result<ModelIdConfig, ModelIdConfigError> {
        match self {
            Self::Alias(alias) => resolve_alias_chain(alias, aliases),
            Self::Id(partial) => {
                let provider = partial.provider.ok_or(ModelIdConfigError::StrParse)?;
                let name = partial.name.clone().ok_or(ModelIdConfigError::StrParse)?;
                Ok(ModelIdConfig { provider, name })
            }
        }
    }

    /// Resolve an `Alias` variant in place using the alias map.
    ///
    /// If this is already an `Id`, this is a no-op.
    /// If it's an `Alias`, it's replaced with `Id(resolved.to_partial())`.
    ///
    /// Used to sanitize `PartialAppConfig` values before storing them as
    /// `ConfigDelta`s in the conversation stream.
    pub fn resolve_in_place(&mut self, aliases: &IndexMap<String, ModelIdOrAliasConfig>) {
        if let Self::Alias(_) = self
            && let Ok(resolved) = self.resolve(aliases)
        {
            *self = Self::Id(resolved.to_partial());
        }
    }
}

/// Resolve an alias name to a concrete [`ModelIdConfig`] by following the alias
/// chain.
///
/// Each hop looks the current name up in `aliases`: an `Id` ends the walk, an
/// `Alias` continues it, and a name absent from the map is parsed as a literal
/// `provider/name` model ID.
/// A name visited twice closes a cycle and errors.
pub(crate) fn resolve_alias_chain(
    name: &str,
    aliases: &IndexMap<String, ModelIdOrAliasConfig>,
) -> Result<ModelIdConfig, ModelIdConfigError> {
    let mut chain: Vec<String> = Vec::new();
    let mut current = name.to_owned();

    loop {
        if chain.contains(&current) {
            chain.push(current);
            return Err(ModelIdConfigError::AliasCycle { chain });
        }
        chain.push(current.clone());

        match aliases.get(&current) {
            Some(ModelIdOrAliasConfig::Id(id)) => return Ok(id.clone()),
            Some(ModelIdOrAliasConfig::Alias(next)) => current.clone_from(next),
            None => return ModelIdConfig::from_str(&current),
        }
    }
}

/// Partial-config counterpart of [`resolve_alias_chain`].
///
/// Walks a partial alias map, returning the [`PartialModelIdConfig`] the chain
/// resolves to.
/// A name visited twice closes a cycle and errors.
pub(crate) fn resolve_partial_alias_chain(
    name: &str,
    aliases: &IndexMap<String, PartialModelIdOrAliasConfig>,
) -> Result<PartialModelIdConfig, ModelIdConfigError> {
    let mut chain: Vec<String> = Vec::new();
    let mut current = name.to_owned();

    loop {
        if chain.contains(&current) {
            chain.push(current);
            return Err(ModelIdConfigError::AliasCycle { chain });
        }
        chain.push(current.clone());

        match aliases.get(&current) {
            Some(PartialModelIdOrAliasConfig::Id(id)) => return Ok(id.clone()),
            Some(PartialModelIdOrAliasConfig::Alias(next)) => current.clone_from(next),
            None => return PartialModelIdConfig::from_str(&current),
        }
    }
}

/// Assistant-specific configuration.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Config)]
#[config(rename_all = "snake_case", no_deserialize_derive)]
pub struct ModelIdConfig {
    /// The provider to supply the model.
    ///
    /// e.g. `anthropic`, `openai`, `ollama`, etc.
    #[setting(required)]
    pub provider: ProviderId,

    /// The actual model name.
    ///
    /// e.g. `claude-3-opus-20240229`, `gpt-4-turbo`, `llama3`, etc.
    #[setting(required)]
    pub name: Name,
}

impl AssignKeyValue for PartialModelIdConfig {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => *self = kv.try_object_or_from_str(unknown)?,
            "provider" => self.provider = kv.try_some_from_str()?,
            "name" => self.name = kv.try_some_from_str()?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialModelIdConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            provider: delta_opt(self.provider.as_ref(), next.provider),
            name: delta_opt(self.name.as_ref(), next.name),
        }
    }
}

impl FillDefaults for PartialModelIdConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            provider: self.provider.or(defaults.provider),
            name: self.name.or(defaults.name),
        }
    }
}

impl ToPartial for ModelIdConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            provider: partial_opt(&self.provider, defaults.provider),
            name: partial_opt(&self.name, defaults.name),
        }
    }
}

impl fmt::Display for ModelIdConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.provider, self.name)
    }
}

impl fmt::Display for PartialModelIdConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.provider, &self.name) {
            (Some(provider), Some(name)) => write!(f, "{provider}/{name}"),
            (Some(provider), None) => write!(f, "{provider}"),
            (None, Some(name)) => write!(f, "{name}"),
            (None, None) => Ok(()),
        }
    }
}

impl<'de> Deserialize<'de> for PartialModelIdConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ModelIdConfigVisitor;

        impl<'de> Visitor<'de> for ModelIdConfigVisitor {
            type Value = PartialModelIdConfig;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("string or map")
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                v.parse::<PartialModelIdConfig>().map_err(E::custom)
            }

            fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
            where
                M: MapAccess<'de>,
            {
                let mut provider: Option<ProviderId> = None;
                let mut name: Option<Name> = None;

                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "provider" => {
                            if provider.is_some() {
                                return Err(de::Error::duplicate_field("provider"));
                            }
                            provider = Some(map.next_value()?);
                        }
                        "name" => {
                            if name.is_some() {
                                return Err(de::Error::duplicate_field("name"));
                            }
                            name = Some(map.next_value()?);
                        }
                        _ => {
                            map.next_value::<de::IgnoredAny>()?;
                        }
                    }
                }

                Ok(PartialModelIdConfig { provider, name })
            }
        }

        deserializer.deserialize_any(ModelIdConfigVisitor)
    }
}

impl From<PartialModelIdConfig> for PartialModelIdOrAliasConfig {
    fn from(v: PartialModelIdConfig) -> Self {
        Self::Id(v)
    }
}

impl TryFrom<(ProviderId, String)> for ModelIdConfig {
    type Error = ModelIdConfigError;

    fn try_from((provider, name): (ProviderId, String)) -> Result<Self, Self::Error> {
        (provider, &name).try_into()
    }
}

impl TryFrom<(ProviderId, &String)> for ModelIdConfig {
    type Error = ModelIdConfigError;

    fn try_from((provider, name): (ProviderId, &String)) -> Result<Self, Self::Error> {
        (provider, name.as_str()).try_into()
    }
}

impl TryFrom<(ProviderId, &str)> for ModelIdConfig {
    type Error = ModelIdConfigError;

    fn try_from((provider, name): (ProviderId, &str)) -> Result<Self, Self::Error> {
        Ok(Self {
            provider,
            name: name.parse()?,
        })
    }
}

/// Error when parsing `ModelIdConfig`.
#[derive(Debug, thiserror::Error)]
pub enum ModelIdConfigError {
    /// Error when parsing `ModelIdConfig` from a string.
    #[error(
        "model ID does not match a known alias nor matches the full ID format <provider>/<model>"
    )]
    StrParse,

    /// Error when parsing `ProviderId`.
    #[error(transparent)]
    ProviderId(#[from] schematic::ConfigError),

    /// Error when parsing `ModelId`.
    #[error(transparent)]
    ModelId(#[from] ModelIdError),

    /// An alias chain refers back to itself.
    #[error("model alias cycle detected: {}", .chain.join(" -> "))]
    AliasCycle {
        /// The alias names visited, ending with the name that closed the loop.
        chain: Vec<String>,
    },
}

impl FromStr for ModelIdConfig {
    type Err = ModelIdConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (provider, id) = s
            .split_once('/')
            .map(|(p, n)| (p.trim(), n.trim()))
            .ok_or(ModelIdConfigError::StrParse)?;

        Ok(Self {
            provider: ProviderId::from_str(provider)?,
            name: Name::from_str(id)?,
        })
    }
}

impl FromStr for PartialModelIdConfig {
    type Err = ModelIdConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (provider, name) = s
            .split_once('/')
            .map(|(p, n)| (p.trim(), n.trim()))
            .ok_or(ModelIdConfigError::StrParse)?;

        Ok(Self {
            provider: Some(ProviderId::from_str(provider)?),
            name: Some(Name::from_str(name)?),
        })
    }
}

/// The list of supported providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, ConfigEnum)]
#[config(rename_all = "lowercase", serde_as_string)]
pub enum ProviderId {
    #[default]
    /// Anthropic provider.
    /// See: <https://www.anthropic.com/api>.
    Anthropic,
    /// Cerebras provider.
    /// See: <https://cerebras.ai>.
    Cerebras,
    /// Deepseek provider.
    /// See: <https://api-docs.deepseek.com>.
    /// UNIMPLEMENTED.
    Deepseek,
    /// Google Gemini provider.
    /// See: <https://ai.google.dev/gemini-api/docs>.
    Google,
    /// Llama.cpp provider.
    /// See: <https://github.com/ggml-org/llama.cpp>.
    Llamacpp,
    /// Ollama provider.
    /// See: <https://ollama.com>.
    Ollama,
    /// Openai provider.
    /// See: <https://openai.com/api/>.
    Openai,
    /// Openrouter provider.
    /// See: <https://openrouter.io>.
    Openrouter,
    /// vLLM provider: a self-hosted vLLM server with an OpenAI-compatible API.
    /// See: <https://docs.vllm.ai>.
    Vllm,
    /// xAI provider.
    /// See: <https://x.ai/api>.
    /// UNIMPLEMENTED.
    Xai,

    /// Test provider for unit and integration tests.
    /// Not a real provider.
    #[variant(hidden)]
    Test,
}

impl ProviderId {
    /// Get the provider ID as a &str.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::Cerebras => "cerebras",
            Self::Deepseek => "deepseek",
            Self::Google => "google",
            Self::Llamacpp => "llamacpp",
            Self::Ollama => "ollama",
            Self::Openai => "openai",
            Self::Openrouter => "openrouter",
            Self::Vllm => "vllm",
            Self::Xai => "xai",

            Self::Test => "test",
        }
    }
}

impl Id for ProviderId {
    fn variant() -> Variant {
        'p'.into()
    }

    fn target_id(&self) -> TargetId {
        self.to_string().into()
    }
}

/// A model ID.
///
/// Must match `[a-zA-Z0-9_.:/~-]+`.
/// The `~` is required by Openrouter, which prefixes its latest-alias catalog
/// entries with it (e.g. `~anthropic/claude-fable-latest`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Schematic)]
#[serde(try_from = "String")]
pub struct Name(pub String);

impl std::ops::Deref for Name {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<str> for Name {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl TryFrom<String> for Name {
    type Error = ModelIdError;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        Self::from_str(id.as_str())
    }
}

impl TryFrom<&str> for Name {
    type Error = ModelIdError;

    fn try_from(id: &str) -> Result<Self, Self::Error> {
        Self::from_str(id)
    }
}

impl FromStr for Name {
    type Err = ModelIdError;

    fn from_str(id: &str) -> Result<Self, Self::Err> {
        if id.is_empty()
            || id.chars().any(|c| {
                !(c.is_ascii_alphanumeric()
                    || c == '-'
                    || c == '_'
                    || c == '.'
                    || c == ':'
                    || c == '/'
                    || c == '~')
            })
        {
            return Err(ModelIdError(id.to_owned()));
        }

        Ok(Self(id.to_owned()))
    }
}

impl From<Name> for String {
    fn from(id: Name) -> Self {
        id.to_string()
    }
}

/// Error when parsing `ModelId`.
#[derive(Debug, thiserror::Error)]
#[error("Model ID must be [a-zA-Z0-9_.:/~-]+, got: {0:?}")]
pub struct ModelIdError(pub String);

#[cfg(test)]
#[path = "id_tests.rs"]
mod tests;
