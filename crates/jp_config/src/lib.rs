//! The configuration types for Jean-Pierre.

#![warn(
    clippy::all,
    clippy::allow_attributes,
    clippy::cargo,
    clippy::missing_docs_in_private_items,
    clippy::nursery,
    clippy::pedantic,
    clippy::renamed_function_params,
    clippy::tests_outside_test_module,
    clippy::todo,
    clippy::try_err,
    clippy::unimplemented,
    clippy::unneeded_field_pattern,
    clippy::unseparated_literal_suffix,
    clippy::unused_result_ok,
    clippy::unused_trait_names,
    clippy::use_debug,
    clippy::unwrap_used,
    missing_docs,
    rustdoc::all,
    unused_doc_comments
)]
#![expect(
    clippy::derive_partial_eq_without_eq,
    reason = "schematic derives PartialEq but not Eq. We *could* do \
              `#[config(partial(derive(Eq))]`, but it's not worth it."
)]
#![expect(
    rustdoc::private_intra_doc_links,
    reason = "we don't host the docs, and use them mainly for LSP integration"
)]

pub mod assignment;
pub mod assistant;
pub mod conversation;
mod delta;
pub mod editor;
pub mod error;
pub(crate) mod fill;
#[cfg(any(test, feature = "fixtures"))]
mod fixtures;
pub mod fs;
pub(crate) mod internal;
pub mod interrupt;
pub mod meta;
pub mod model;
mod partial;
pub mod plugins;
pub mod providers;
pub mod strip;
pub mod style;
pub mod template;
pub mod types;
pub mod unknown;
pub mod user;
pub mod util; // TODO: Rename
pub(crate) mod validate;

use std::sync::Arc;

pub use delta::{LOAD_TIME_ONLY, PartialConfigDelta};
pub use error::Error;
pub use fill::FillDefaults;
use indexmap::IndexMap;
pub use partial::ToPartial;
use relative_path::RelativePathBuf;
use schematic::HandlerError;
pub use schematic::{
    Config, ConfigEnum, ConfigError, PartialConfig, Schema, SchemaBuilder, SchemaType, Schematic,
    schema,
};
use serde_json::Value;
pub use validate::Validator;

use crate::{
    assignment::{
        AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, file_only_key, missing_key,
        type_error,
    },
    assistant::{AssistantConfig, PartialAssistantConfig},
    conversation::{ConversationConfig, PartialConversationConfig},
    delta::{delta_opt_mergeable_vec, path as delta_path},
    editor::{EditorConfig, PartialEditorConfig},
    internal::merge::vec_with_strategy,
    interrupt::{InterruptConfig, PartialInterruptConfig},
    meta::{MetaConfig, PartialMetaConfig},
    partial::partial_opt,
    plugins::{PartialPluginsConfig, PluginsConfig},
    providers::{PartialProviderConfig, ProviderConfig},
    style::{PartialStyleConfig, StyleConfig},
    template::{PartialTemplateConfig, TemplateConfig},
    types::{extending_path::ExtendingRelativePath, vec::MergeableVec},
    unknown::{Source, UnknownField},
    user::{PartialUserConfig, UserConfig},
};

/// The prefix to use for environment variables that set configuration options.
///
/// The prefix contains the `CFG_` part to allow jp-related non-configuration
/// environment variables to be set, e.g. `JP_EDITOR` or `JP_GITHUB_TOKEN`, etc.
pub const ENV_PREFIX: &str = "JP_CFG_";

/// Convenience type for boxed errors.
type BoxedError = Box<dyn std::error::Error + Send + Sync>;

/// What a user can write at a config path.
///
/// A path takes a value, names the keys of a nested block, or both when a block
/// also accepts a shorthand value.
enum Addressable {
    /// A value at this path, with nothing nested under it.
    Value,

    /// Keys under this path, with no value at the path itself.
    Keys(Schema),

    /// Either a shorthand value at this path, or the keys of the form it
    /// abbreviates.
    ValueOrKeys(Schema),
}

/// The global configuration for Jean Pierre.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct AppConfig {
    /// Inherit from a local ancestor or global configuration file.
    pub inherit: bool,

    /// Directories to search for additional configuration files.
    ///
    /// Files in these directories can be loaded on demand using the `--cfg`
    /// flag.
    /// Use this to organize reusable configurations, such as personas or tool
    /// sets.
    ///
    /// For example, to load `.jp/agents/dev.toml`, add `.jp/agents` to this
    /// list and run `jp query --cfg dev`.
    #[setting(
        partial_via = MergeableVec::<RelativePathBuf>,
        merge = internal::merge::vec_with_strategy,
    )]
    pub config_load_paths: Vec<RelativePathBuf>,

    /// Extends the configuration from the given files.
    ///
    /// Paths are resolved relative to the directory of the file declaring them,
    /// and may contain glob patterns.
    /// Resolution is strictly file-relative: neither `config_load_paths` nor
    /// the other configuration roots searched by `--cfg <name>` are consulted.
    ///
    /// Extended files are loaded unconditionally, unlike files in
    /// `config_load_paths`, which load only when requested with `--cfg`.
    #[setting(default = vec!["config.d/**/*".into()], merge = schematic::merge::preserve)]
    pub extends: Vec<ExtendingRelativePath>,

    /// Configuration loading settings.
    ///
    /// Controls whether unknown configuration keys are ignored, reported on
    /// stderr, or rejected with an error.
    #[setting(nested)]
    pub config: MetaConfig,

    /// Assistant configuration.
    ///
    /// The assistant is the component that takes user input, and uses an LLM to
    /// generate a response.
    /// This configuration allows you to tweak the assistant, such as the name
    /// of the assistant, which LLM model the assistant should use, the system
    /// prompt to use, or specific instructions for the assistant.
    #[setting(nested)]
    pub assistant: AssistantConfig,

    /// Conversation configuration.
    ///
    /// Contains configuration specific to conversation management, such as
    /// (automated) title generation.
    #[setting(nested)]
    pub conversation: ConversationConfig,

    /// Style configuration.
    ///
    /// Contains configuration specific to output formatting, such as code
    /// blocks, reasoning, tool calls, etc.
    #[setting(nested)]
    pub style: StyleConfig,

    /// Interrupt (Ctrl-C) behavior.
    ///
    /// Controls what pressing Ctrl-C does during a query: show the interrupt
    /// menu (default) or take a fixed action without prompting.
    #[setting(nested)]
    pub interrupt: InterruptConfig,

    /// Editor configuration.
    ///
    /// Tweak how Jean-Pierre opens files for editing, for example when editing
    /// a message to send to the assistant.
    /// This allows you to use your own editor of choice, optionally with custom
    /// startup options, etc.
    #[setting(nested)]
    pub editor: EditorConfig,

    /// Template configuration.
    #[setting(nested)]
    pub template: TemplateConfig,

    /// Providers configuration.
    ///
    /// Providers are used to provide functionality to Jean-Pierre, such as
    /// different llm providers that are used by the assistant, or context
    /// providers used to augment assistant queries with additional context
    /// (e.g. file attachments, or tool call results).
    #[setting(nested)]
    pub providers: ProviderConfig,

    /// Plugin configuration.
    ///
    /// Controls plugin installation, execution policy, and per-plugin options
    /// for command plugins (standalone binaries).
    #[setting(nested)]
    pub plugins: PluginsConfig,

    /// User configuration.
    ///
    /// Captures display attributes of whoever is running JP, used for per-turn
    /// attribution in transcripts.
    /// Symmetric with [`AssistantConfig`] — the human side of the
    /// user/assistant pair.
    #[setting(nested)]
    pub user: UserConfig,
}

impl AssignKeyValue for PartialAppConfig {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            // Root-level JSON object: merge each top-level key individually.
            "" => return kv.try_merge_object(self, unknown),
            // Each describes the file that declares it, and is acted on while
            // that file loads. An assignment has no file, so the value would be
            // set where nothing reads it. `FileAssignment` takes them.
            //
            // `config_load_paths` before `config`: an environment variable
            // delimits its key with `_`, so `config` is a prefix of that name.
            _ if kv.p("extends") || kv.p("inherit") || kv.p("config_load_paths") => {
                return file_only_key(&kv);
            }
            _ if kv.p("config") => self.config.assign(kv, unknown)?,
            _ if kv.p("assistant") => self.assistant.assign(kv, unknown)?,
            _ if kv.p("conversation") => self.conversation.assign(kv, unknown)?,
            _ if kv.p("style") => self.style.assign(kv, unknown)?,
            _ if kv.p("interrupt") => self.interrupt.assign(kv, unknown)?,
            _ if kv.p("editor") => self.editor.assign(kv, unknown)?,
            _ if kv.p("template") => self.template.assign(kv, unknown)?,
            _ if kv.p("providers") => self.providers.assign(kv, unknown)?,
            _ if kv.p("plugins") => self.plugins.assign(kv, unknown)?,
            _ if kv.p("user") => self.user.assign(kv, unknown)?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

/// Append the keys an assignment written in `source` recorded as unknown.
fn extend_unknown(unknown: &mut Vec<UnknownField>, keys: UnknownKeys, source: &Source) {
    unknown.extend(
        keys.into_iter()
            .map(|key| UnknownField::from_key(key, source.clone())),
    );
}

/// A configuration that is written to a config file.
///
/// A file can hold the keys that describe the file itself, which no other
/// assignment may set: `extends`, `inherit`, and `config_load_paths`.
/// Every other key is assigned as [`PartialAppConfig::assign`] does.
struct FileAssignment<'a>(&'a mut PartialAppConfig);

impl AssignKeyValue for FileAssignment<'_> {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" if kv.is_json_null() => return self.0.assign(kv, unknown),
            "" => return kv.try_merge_object_keys(self, unknown),
            _ if kv.p("extends") => {
                kv.try_some_vec(&mut self.0.extends, |kv| match kv.value.into_value() {
                    Value::String(path) => Ok(ExtendingRelativePath::from(path.as_str())),
                    value => serde_json::from_value(value).map_err(Into::into),
                })?;
            }
            "inherit" => self.0.inherit = kv.try_some_bool()?,
            _ if kv.p("config_load_paths") => {
                let parser = |kv: KvAssignment| match kv.value.clone().into_value() {
                    Value::String(v) => Ok(RelativePathBuf::from(v)),
                    _ => type_error(kv.key(), &kv.value, &["string"]).map_err(Into::into),
                };

                kv.try_some_mergeable_vec(
                    &mut self.0.config_load_paths,
                    parser,
                    vec_with_strategy,
                    unknown,
                )?;
            }
            _ => return self.0.assign(kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialAppConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            // See `delta::LOAD_TIME_ONLY` for why these are dropped.
            extends: None,
            inherit: None,
            config: PartialMetaConfig::default(),

            config_load_paths: delta_opt_mergeable_vec(
                self.config_load_paths.as_ref(),
                next.config_load_paths,
            ),

            assistant: self.assistant.delta(next.assistant),
            conversation: self.conversation.delta(next.conversation),
            style: self.style.delta(next.style),
            interrupt: self.interrupt.delta(next.interrupt),
            editor: self.editor.delta(next.editor),
            template: self.template.delta(next.template),
            providers: self.providers.delta(next.providers),
            plugins: self.plugins.delta(next.plugins),
            user: self.user.delta(next.user),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            // See `delta::LOAD_TIME_ONLY`.
            extends: None,
            inherit: None,
            config: PartialMetaConfig::default(),

            config_load_paths: delta_opt_mergeable_vec(
                self.config_load_paths.as_ref(),
                next.config_load_paths,
            ),

            assistant: self.assistant.delta_with_unsets(
                next.assistant,
                &delta_path(prefix, "assistant"),
                unsets,
            ),
            conversation: self.conversation.delta_with_unsets(
                next.conversation,
                &delta_path(prefix, "conversation"),
                unsets,
            ),
            style: self
                .style
                .delta_with_unsets(next.style, &delta_path(prefix, "style"), unsets),
            interrupt: self.interrupt.delta(next.interrupt),
            editor: self.editor.delta_with_unsets(
                next.editor,
                &delta_path(prefix, "editor"),
                unsets,
            ),
            template: self.template.delta_with_unsets(
                next.template,
                &delta_path(prefix, "template"),
                unsets,
            ),
            providers: self.providers.delta_with_unsets(
                next.providers,
                &delta_path(prefix, "providers"),
                unsets,
            ),
            plugins: self.plugins.delta_with_unsets(
                next.plugins,
                &delta_path(prefix, "plugins"),
                unsets,
            ),
            user: self
                .user
                .delta_with_unsets(next.user, &delta_path(prefix, "user"), unsets),
        }
    }
}

impl FillDefaults for PartialAppConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            inherit: self.inherit.or(defaults.inherit),
            config_load_paths: self.config_load_paths.or(defaults.config_load_paths),
            extends: self.extends.or(defaults.extends),
            config: self.config.fill_from(defaults.config),
            assistant: self.assistant.fill_from(defaults.assistant),
            conversation: self.conversation.fill_from(defaults.conversation),
            style: self.style.fill_from(defaults.style),
            interrupt: self.interrupt.fill_from(defaults.interrupt),
            editor: self.editor.fill_from(defaults.editor),
            template: self.template.fill_from(defaults.template),
            providers: self.providers.fill_from(defaults.providers),
            plugins: self.plugins.fill_from(defaults.plugins),
            user: self.user.fill_from(defaults.user),
        }
    }
}

impl ToPartial for AppConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        let mut partial = Self::Partial {
            inherit: partial_opt(&self.inherit, defaults.inherit),
            config_load_paths: partial_opt(
                &MergeableVec::from(self.config_load_paths.clone()),
                defaults.config_load_paths,
            ),
            extends: partial_opt(&self.extends, defaults.extends),
            config: self.config.to_partial(),
            assistant: self.assistant.to_partial(),
            conversation: self.conversation.to_partial(),
            style: self.style.to_partial(),
            interrupt: self.interrupt.to_partial(),
            editor: self.editor.to_partial(),
            template: self.template.to_partial(),
            providers: self.providers.to_partial(),
            plugins: self.plugins.to_partial(),
            user: self.user.to_partial(),
        };

        // Inquiry settings are resolved by inheriting from the top-level
        // assistant, so a field that merely equals the assistant's value holds
        // no choice of the user's. Keeping only the differences is what lets a
        // later layer that changes `assistant` still reach the inquiry: a
        // recorded copy of the inherited value would pin it instead.
        //
        // Equality is the only signal available here. A resolved `AppConfig`
        // records values, not whether the user wrote them, so an inquiry field
        // deliberately set to the same value as the assistant's is
        // indistinguishable from an inherited one and is dropped. It then
        // follows a later assistant-only change instead of holding its pinned
        // value. Telling the two apart needs per-field presence to survive
        // resolution, which the resolved tree does not carry.
        partial.conversation.inquiry.assistant = self
            .assistant
            .to_partial()
            .delta(partial.conversation.inquiry.assistant);

        partial
    }
}

impl AppConfig {
    /// Convert a partial configuration into a full configuration, applying
    /// `#[setting(default)]` values for any fields that are `None`.
    ///
    /// Schematic's [`Config::from_partial`] does **not** apply
    /// `#[setting(default)]` values — those are only injected by
    /// [`PartialConfig::finalize`].
    /// Calling `from_partial` directly on a partial that hasn't been finalized
    /// will silently fall back to the Rust `Default` trait (e.g. `""` for
    /// `String`, `0` for `u16`).
    ///
    /// This method merges [`PartialConfig::default_values`] as a base layer
    /// before converting, so callers don't need to manage the finalize step
    /// themselves.
    ///
    /// # Errors
    ///
    /// Returns an error if `default_values` fails, if the partial is missing
    /// required fields, or if the resolved configuration fails validation.
    pub(crate) fn from_partial_with_defaults(
        mut partial: PartialAppConfig,
    ) -> Result<Self, ConfigError> {
        // Inheritance fills the inquiry field by field, so the assistant's
        // model id has to be spelled out for the inquiry to take anything from
        // it: an id the user half-wrote (`...inquiry.assistant.model.id.name`)
        // needs the provider from here, and an alias carries no fields.
        let aliases = &partial.providers.llm.aliases;
        partial.assistant.model.id.finalize_in_place(aliases);

        // Inquiry settings inherit from the top-level assistant. This runs
        // before the `#[setting(default)]` layer below, so an unset inquiry
        // field takes the user's configured assistant value rather than the
        // type's default.
        partial.conversation.inquiry.assistant = partial
            .conversation
            .inquiry
            .assistant
            .inherit_from(partial.assistant.clone());

        let partial = match PartialAppConfig::default_values(&())? {
            Some(defaults) => partial.fill_from(defaults),
            None => partial,
        };

        let config = Self::from_partial(partial, vec![])?;
        config.validate()?;
        Ok(config)
    }

    /// Build the schema for the configuration.
    ///
    /// Returns a [`Schema`] tree describing what a config document may contain,
    /// with [`SchemaType::Struct`] at each nested level containing a `fields`
    /// map of valid field names.
    /// A field written through a merge wrapper is described as accepting both
    /// the bare value and the wrapper, matching what a file may write rather
    /// than what the field resolves to.
    ///
    /// Every field is described as though it were set.
    /// Use [`PartialAppConfig::schema`] for the form that also marks each one
    /// optional and nullable, which is how a single layer arrives before
    /// merging.
    #[must_use]
    pub fn schema() -> Schema {
        Self::build_schema(SchemaBuilder::default())
    }

    /// Return a list of all fields in the configuration.
    ///
    /// The fields are returned in alphabetical order, with nested fields
    /// separated by a dot.
    ///
    /// ```rust
    /// # use jp_config::AppConfig;
    ///
    /// assert_eq!(&AppConfig::fields()[0..5], [
    ///     "config_load_paths",
    ///     "extends",
    ///     "inherit",
    ///     "user.name",
    ///     "template.values",
    /// ]);
    /// ```
    #[must_use]
    pub fn fields() -> Vec<String> {
        let mut output = Vec::new();
        let mut stack = vec![(Self::schema(), String::new())];

        while let Some((schema, prefix)) = stack.pop() {
            let fields = match schema.ty {
                SchemaType::Struct(v) => v.fields,
                _ => break,
            };

            for (name, field) in fields {
                // Flattened nested structs contribute their sub-fields at
                // the parent path (matches `#[setting(flatten)]` semantics
                // on the wire). Without this, the field list would diverge
                // from the TOML/JSON shape users actually write.
                let path = if field.flatten {
                    prefix.clone()
                } else if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}.{name}")
                };

                match Self::addressable(field.schema) {
                    Addressable::Value => output.push(path),
                    Addressable::Keys(inner) => stack.push((inner, path)),
                    Addressable::ValueOrKeys(inner) => {
                        output.push(path.clone());
                        stack.push((inner, path));
                    }
                }
            }
        }

        output
    }

    /// What a schema lets a user write at its own path.
    ///
    /// `Option<T>` wraps a named union in a second union rather than merging
    /// into it, so this recurses through both levels.
    fn addressable(schema: Schema) -> Addressable {
        let SchemaType::Union(union) = schema.ty else {
            return match schema.ty {
                SchemaType::Struct(_) => Addressable::Keys(schema),
                _ => Addressable::Value,
            };
        };

        // A union naming an expanded form describes one value written several
        // ways: the shorthand goes at this path, and the expanded form names the
        // keys. Both are writable, so both are reported.
        if let Some(expanded) = union.expanded_variant() {
            return match Self::addressable(expanded.clone()) {
                Addressable::Keys(inner) | Addressable::ValueOrKeys(inner) => {
                    Addressable::ValueOrKeys(inner)
                }
                Addressable::Value => Addressable::Value,
            };
        }

        // Otherwise the variants are distinct values. Only `Option<T>` resolves
        // to something addressable, since dropping null leaves one shape; a union
        // of several real shapes has no single set of keys, and which keys apply
        // depends on what the user wrote (`editor.cmd = "code"` has no `args`).
        let mut variants = union
            .variants_types
            .into_iter()
            .filter(|variant| !matches!(variant.ty, SchemaType::Null));

        match (variants.next(), variants.next()) {
            (Some(only), None) => Self::addressable(*only),
            _ => Addressable::Value,
        }
    }

    /// Return a list of all environment variable names in the configuration.
    ///
    /// ```rust
    /// # use jp_config::AppConfig;
    ///
    /// assert_eq!(AppConfig::envs()[0..5], [
    ///     (
    ///         "config_load_paths".to_owned(),
    ///         "JP_CFG_CONFIG_LOAD_PATHS".to_owned()
    ///     ),
    ///     ("extends".to_owned(), "JP_CFG_EXTENDS".to_owned()),
    ///     ("inherit".to_owned(), "JP_CFG_INHERIT".to_owned()),
    ///     ("user.name".to_owned(), "JP_CFG_USER_NAME".to_owned()),
    ///     (
    ///         "template.values".to_owned(),
    ///         "JP_CFG_TEMPLATE_VALUES".to_owned()
    ///     ),
    /// ]);
    /// ```
    #[must_use]
    pub fn envs() -> IndexMap<String, String> {
        Self::fields()
            .into_iter()
            .map(|k| (format!("JP_CFG_{}", k.to_uppercase().replace('.', "_")), k))
            .map(|(k, v)| (v, k))
            .collect()
    }

    /// Convert this configuration to a partial configuration containing only
    /// values that differ from the default configuration.
    ///
    /// This is useful for serializing only the user-specified configuration
    /// values, excluding any defaults.
    #[must_use]
    pub fn to_partial(&self) -> PartialAppConfig {
        <Self as ToPartial>::to_partial(self)
    }

    /// Resolve all model ID aliases in the configuration.
    ///
    /// Converts every `ModelIdOrAliasConfig::Alias` to
    /// `ModelIdOrAliasConfig::Id` using `providers.llm.aliases`.
    /// After this call, no `Alias` variants remain in the configuration.
    ///
    /// This should be called once after `from_partial`, before the config is
    /// shared via `Arc`.
    ///
    /// # Errors
    ///
    /// Returns an error if an alias cannot be resolved.
    pub fn resolve_aliases(&mut self) -> Result<(), Error> {
        // Flatten the alias map to concrete model IDs, following alias-to-alias
        // chains. This validates the whole map up front, so cycles and unknown
        // targets surface during config load even for aliases that no field
        // references, and leaves every entry as a concrete `Id`.
        let resolved = self
            .providers
            .llm
            .resolved_aliases()
            .map_err(|e| Error::Custom(format!("providers.llm.aliases: {e}").into()))?;
        self.providers.llm.aliases = resolved
            .into_iter()
            .map(|(name, id)| (name, model::id::ModelIdOrAliasConfig::Id(id)))
            .collect();

        let aliases = &self.providers.llm.aliases;

        self.assistant
            .model
            .id
            .resolve_in_place(aliases)
            .map_err(|e| Error::Custom(format!("assistant.model.id: {e}").into()))?;

        self.conversation
            .inquiry
            .assistant
            .model
            .id
            .resolve_in_place(aliases)
            .map_err(|e| {
                Error::Custom(format!("conversation.inquiry.assistant.model.id: {e}").into())
            })?;

        if let Some(ref mut model) = self.conversation.title.generate.model {
            model.id.resolve_in_place(aliases).map_err(|e| {
                Error::Custom(format!("conversation.title.generate.model.id: {e}").into())
            })?;
        }

        if let Some(ref mut model) = self.conversation.turn_summary.generate.model {
            model.id.resolve_in_place(aliases).map_err(|e| {
                Error::Custom(format!("conversation.turn_summary.generate.model.id: {e}").into())
            })?;
        }

        for rule in &mut self.conversation.compaction.rules {
            if let Some(summary) = rule.summary.as_mut()
                && let Some(model) = summary.model.as_mut()
            {
                model.id.resolve_in_place(aliases).map_err(|e| {
                    Error::Custom(
                        format!("conversation.compaction.rules[].summary.model.id: {e}").into(),
                    )
                })?;
            }
        }

        if let Some(ref mut model) = self.style.reasoning.summary_model {
            model.id.resolve_in_place(aliases).map_err(|e| {
                Error::Custom(format!("style.reasoning.summary_model.id: {e}").into())
            })?;
        }

        Ok(())
    }
}

impl Validator for AppConfig {
    fn validate(&self) -> Result<(), ConfigError> {
        self.assistant.validate()?;
        self.conversation.validate()?;
        self.providers.validate()?;
        reject_model_blocks_without_id(self)?;
        reject_locked_off_tool_choice(self)
    }
}

/// Reject any non-assistant model block that does not specify a model ID.
///
/// `assistant.model.id` may remain unset until a query needs it, but auxiliary
/// model blocks (such as `conversation.title.generate.model`) must specify an
/// `id` whenever they are configured.
fn reject_model_blocks_without_id(config: &AppConfig) -> Result<(), ConfigError> {
    let compaction = config
        .conversation
        .compaction
        .rules
        .iter()
        .filter_map(|rule| rule.summary.as_ref()?.model.as_ref())
        .map(|model| ("conversation.compaction.rules[].summary.model", model));

    let blocks = [
        (
            "conversation.title.generate.model",
            config.conversation.title.generate.model.as_ref(),
        ),
        (
            "conversation.turn_summary.generate.model",
            config.conversation.turn_summary.generate.model.as_ref(),
        ),
        (
            "style.reasoning.summary_model",
            config.style.reasoning.summary_model.as_ref(),
        ),
    ]
    .into_iter()
    .filter_map(|(key, model)| Some((key, model?)));

    match blocks
        .chain(compaction)
        .find(|(_, model)| model.id.get().is_none())
    {
        Some((key, _)) => {
            Err(HandlerError::new(format!("{key} has no model configured: set `{key}.id`")).into())
        }
        None => Ok(()),
    }
}

/// Reject `assistant.tool_choice = "<tool>"` when `<tool>` resolves to a
/// locked-off tool (`state = false`, `allow_toggle = never`).
///
/// A locked-off tool is dropped from the assistant-visible tool list regardless
/// of `tool_choice`, so forcing it would reference a tool that is never sent.
/// This is the only validator that sees both `assistant.tool_choice` and
/// `conversation.tools`, so the cross-section check lives here.
fn reject_locked_off_tool_choice(config: &AppConfig) -> Result<(), ConfigError> {
    let Some(name) = config.assistant.tool_choice.function_name() else {
        return Ok(());
    };

    let Some(tool) = config.conversation.tools.get(name) else {
        return Ok(());
    };

    let enable = tool.effective_enable();
    if !enable.state && enable.is_locked() {
        return Err(HandlerError::new(format!(
            "assistant.tool_choice forces `{name}`, but conversation.tools.{name}.enable is \
             locked off (state = false, allow_toggle = never); a locked-off tool is never sent to \
             the assistant"
        ))
        .into());
    }

    Ok(())
}

impl PartialAppConfig {
    /// Create a new empty partial configuration.
    #[must_use]
    pub fn empty() -> Self {
        <Self as PartialConfig>::empty()
    }

    /// Build the schema for one config layer.
    ///
    /// Describes the same field tree as [`AppConfig::schema`], with every field
    /// marked optional and nullable: a single file, environment layer or stored
    /// delta carries only what it states, and merging is what fills the rest.
    #[must_use]
    pub fn schema() -> Schema {
        <Self as Schematic>::build_schema(SchemaBuilder::default())
    }

    /// Clear the field at `path`, leaving it unset.
    ///
    /// `path` is dot-delimited and names a field the way a `--cfg` key does:
    /// `assistant.name`, `providers.mcp.bookworm.arguments`.
    /// A path naming a map entry removes the entry.
    ///
    /// Clearing matters because merging is per-field: a field that merges by
    /// appending combines the two layers' values, so it cannot reach a value
    /// that drops an element.
    /// Clearing first and merging second lands the new value verbatim, since a
    /// merge strategy only runs when both layers hold a value.
    ///
    /// # Errors
    ///
    /// Returns an error if `path` does not name a field.
    pub fn unset(&mut self, path: &str) -> Result<(), BoxedError> {
        self.assign_strict(KvAssignment::unset(path))
    }

    /// Return a copy of this partial with all [`LOAD_TIME_ONLY`] fields
    /// cleared.
    ///
    /// Used when persisting a workspace layer to a conversation stream so
    /// per-run loading settings are not stored on the conversation.
    #[must_use]
    pub fn without_load_time_only(self) -> Self {
        Self {
            extends: None,
            inherit: None,
            config: PartialMetaConfig::default(),
            ..self
        }
    }

    /// Assign a key-value pair from `source`.
    ///
    /// Unrecognized keys are skipped and appended to `unknown` for the caller
    /// to pass to [`unknown::check`].
    /// All recognized keys in the assignment are applied.
    ///
    /// # Errors
    ///
    /// Returns an error if a value is invalid for its field, or if the
    /// assignment targets `extends`, `inherit`, or `config_load_paths` (which
    /// can only be set in a config file).
    /// Fields assigned before the failing key retain their new values.
    pub fn assign_from(
        &mut self,
        kv: KvAssignment,
        source: &Source,
        unknown: &mut Vec<UnknownField>,
    ) -> Result<(), BoxedError> {
        let mut keys = UnknownKeys::default();
        self.assign(kv, &mut keys)?;
        extend_unknown(unknown, keys, source);

        Ok(())
    }

    /// Assign a key-value pair written in `source`, for writing to a config
    /// file.
    ///
    /// The same as [`Self::assign_from`], except that the keys describing the
    /// file itself, `extends`, `inherit`, and `config_load_paths`, are assigned
    /// rather than refused.
    ///
    /// # Errors
    ///
    /// Returns an error if a value is not valid for its field.
    /// The fields assigned before the invalid one keep their new values.
    pub fn assign_to_file(
        &mut self,
        kv: KvAssignment,
        source: &Source,
        unknown: &mut Vec<UnknownField>,
    ) -> Result<(), BoxedError> {
        let mut keys = UnknownKeys::default();
        FileAssignment(self).assign(kv, &mut keys)?;
        extend_unknown(unknown, keys, source);

        Ok(())
    }

    /// Create a new partial configuration from environment variables.
    ///
    /// Variables are applied in lexicographical order by name, regardless of
    /// environment iteration order.
    /// Shorter prefixes sort before longer keys (e.g. `JP_CFG_STYLE` before
    /// `JP_CFG_STYLE_MARKDOWN_THEME`), so more specific keys override broader
    /// table assignments.
    ///
    /// Unrecognized keys are skipped and appended to `unknown`; see
    /// [`Self::assign_from`].
    ///
    /// # Errors
    ///
    /// Returns an error if an environment variable's value is invalid for its
    /// field, or if a variable targets a file-only key (`extends`, `inherit`,
    /// or `config_load_paths`).
    pub fn from_envs(unknown: &mut Vec<UnknownField>) -> Result<Self, BoxedError> {
        let mut partial = Self::empty();

        let mut envs: Vec<_> = std::env::vars_os()
            .filter_map(|(k, v)| k.into_string().ok().map(|k| (k, v)))
            .filter_map(|(k, v)| v.into_string().ok().map(|v| (k, v)))
            .filter_map(|(k, v)| {
                let key = k.strip_prefix(ENV_PREFIX)?.to_ascii_lowercase();
                Some((key, k, v))
            })
            .collect();
        envs.sort();

        for (key, name, value) in envs {
            let assignment = KvAssignment::try_from_env(&key, &value)?;
            partial.assign_from(assignment, &Source::Env(name), unknown)?;
        }

        Ok(partial)
    }

    /// See [`PartialConfigDelta::delta`].
    #[must_use]
    pub fn delta(&self, next: Self) -> Self {
        <Self as PartialConfigDelta>::delta(self, next)
    }

    /// Resolve any model ID aliases in this partial config.
    ///
    /// Converts `PartialModelIdOrAliasConfig::Alias` variants to `Id` using the
    /// given alias map.
    /// Unresolvable aliases are left as-is (they'll produce errors when
    /// finalized into an `AppConfig`).
    ///
    /// Call this before storing a `PartialAppConfig` as a `ConfigDelta` in a
    /// conversation stream to maintain the invariant that stream configs
    /// contain only resolved model IDs.
    pub fn resolve_model_aliases(
        &mut self,
        aliases: &indexmap::IndexMap<String, model::id::ModelIdOrAliasConfig>,
    ) {
        self.assistant.model.id.resolve_in_place(aliases);
        self.conversation
            .inquiry
            .assistant
            .model
            .id
            .resolve_in_place(aliases);

        for rule in self.conversation.compaction.rules.iter_mut() {
            if let Some(summary) = rule.summary.as_mut()
                && let Some(model) = summary.model.as_mut()
            {
                model.id.resolve_in_place(aliases);
            }
        }

        if let Some(ref mut model) = self.style.reasoning.summary_model {
            model.id.resolve_in_place(aliases);
        }

        if let Some(ref mut model) = self.conversation.title.generate.model {
            model.id.resolve_in_place(aliases);
        }

        if let Some(ref mut model) = self.conversation.turn_summary.generate.model {
            model.id.resolve_in_place(aliases);
        }
    }
}

impl From<AppConfig> for PartialAppConfig {
    fn from(config: AppConfig) -> Self {
        config.to_partial()
    }
}

impl From<Arc<AppConfig>> for PartialAppConfig {
    fn from(config: Arc<AppConfig>) -> Self {
        config.to_partial()
    }
}

impl From<Arc<Self>> for AppConfig {
    fn from(config: Arc<Self>) -> Self {
        Arc::unwrap_or_clone(config)
    }
}

#[cfg(test)]
#[path = "lib/tests.rs"]
mod tests;
