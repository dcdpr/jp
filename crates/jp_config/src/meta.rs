//! Configuration loading settings.
//!
//! By default, unknown configuration keys are ignored and reported on stderr so
//! configurations written for newer versions of JP still load.
//! Use `unknown_fields` to change this behavior globally or for specific paths:
//!
//! ```toml
//! [config.unknown_fields]
//! default = "error"
//!
//! [config.unknown_fields.overrides]
//! "providers.llm" = "ignore"
//! ```
//!
//! This section is read from configuration files, `JP_CFG_*` environment
//! variables, and `--cfg` arguments on each run.
//! Stored conversation configurations do not supply it.

use indexmap::IndexMap;
use schematic::{
    Config, ConfigEnum, Schema, SchemaBuilder, Schematic,
    schema::{ObjectType, UnionType},
};
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use serde_json::Value;

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, missing_key},
    fill::FillDefaults,
    partial::{ToPartial, partial_opt},
};

/// Configuration loading settings.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct MetaConfig {
    /// How to handle unknown configuration keys.
    ///
    /// A key is unknown when it is misspelled or when the configuration targets
    /// a newer version of JP.
    #[setting(nested)]
    pub unknown_fields: UnknownFieldsConfig,
}

/// How to handle unknown configuration keys.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct UnknownFieldsConfig {
    /// Default action for unknown keys not matched by `overrides`.
    ///
    /// Defaults to `notify`.
    ///
    /// - `notify`: Ignore the key and report it on stderr with the file,
    ///   `--cfg` argument, or environment variable it came from.
    /// - `ignore`: Ignore the key silently.
    /// - `error`: Fail to load and list every rejected key.
    ///
    /// `error` catches typos immediately, at the cost of forward compatibility:
    /// a configuration using options from a newer version of JP fails to load
    /// in an older version unless `overrides` relaxes those paths.
    #[setting(default)]
    pub default: UnknownFieldAction,

    /// Per-path actions for unknown keys, overriding `default`.
    ///
    /// Defaults to an empty map.
    /// Each entry maps a dot-delimited path to `error`, `notify`, or `ignore`:
    ///
    /// ```toml
    /// [config.unknown_fields.overrides]
    /// "providers.llm" = "ignore"
    /// "conversation.tools.*.sandbox" = "notify"
    /// ```
    ///
    /// An entry matches the named key and all keys beneath it.
    /// `*` matches any single path segment, such as a tool name.
    /// When multiple entries match a key, the longest path wins, with named
    /// segments preferred over `*`.
    /// When two entries have equal specificity, the later entry wins (including
    /// when a later configuration file re-sets the same path).
    ///
    /// Unknown keys under command plugin settings (`plugins.command.<name>`)
    /// and MCP server settings (`providers.mcp.<name>`) default to `error`
    /// unless an override at least as specific relaxes them.
    /// A misspelled `run` or `checksum` there could otherwise run a binary the
    /// configuration meant to deny or verify.
    #[setting(default, merge = schematic::merge::merge_iter)]
    pub overrides: UnknownFieldOverrides,
}

/// Action to take for an unknown configuration key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ConfigEnum)]
#[config(rename_all = "lowercase", serde_as_string)]
pub enum UnknownFieldAction {
    /// Fail to load and list the unknown key.
    #[variant(value = "error")]
    Reject,

    /// Ignore the key and report it on stderr.
    #[default]
    Notify,

    /// Ignore the key silently.
    Ignore,
}

/// Per-path overrides for unknown configuration keys.
///
/// Each entry maps a dot-delimited path (`*` matches any single segment) to an
/// [`UnknownFieldAction`].
///
/// Accepts either a flat table of dotted string keys or nested tables: TOML
/// parses unquoted `providers.llm` as nested tables, and both spellings produce
/// the same path.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct UnknownFieldOverrides(IndexMap<String, UnknownFieldAction>);

impl UnknownFieldOverrides {
    /// The entries, in the order they were set.
    pub fn iter(&self) -> impl Iterator<Item = (&str, UnknownFieldAction)> {
        self.0.iter().map(|(path, action)| (path.as_str(), *action))
    }

    /// Set the action for `path`, as the entry set last.
    fn set(&mut self, path: String, action: UnknownFieldAction) {
        set_last(&mut self.0, path, action);
    }
}

/// Insert `path` at the end of `entries`, moving any existing entry to the end.
///
/// Ties between equally specific overrides are broken in favor of the later
/// entry, so re-setting a path in a later layer must update its position.
fn set_last(
    entries: &mut IndexMap<String, UnknownFieldAction>,
    path: String,
    action: UnknownFieldAction,
) {
    entries.shift_remove(&path);
    entries.insert(path, action);
}

impl IntoIterator for UnknownFieldOverrides {
    type IntoIter = indexmap::map::IntoIter<String, UnknownFieldAction>;
    type Item = (String, UnknownFieldAction);

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// Replaces any existing entry for the same path and moves it to the end so
/// later configuration layers win ties.
impl Extend<(String, UnknownFieldAction)> for UnknownFieldOverrides {
    fn extend<I: IntoIterator<Item = (String, UnknownFieldAction)>>(&mut self, iter: I) {
        for (path, action) in iter {
            self.set(path, action);
        }
    }
}

impl<S: Into<String>> FromIterator<(S, UnknownFieldAction)> for UnknownFieldOverrides {
    fn from_iter<I: IntoIterator<Item = (S, UnknownFieldAction)>>(iter: I) -> Self {
        Self(
            iter.into_iter()
                .map(|(path, action)| (path.into(), action))
                .collect(),
        )
    }
}

impl<'de> Deserialize<'de> for UnknownFieldOverrides {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        if !value.is_object() {
            return Err(D::Error::custom("expected a table of paths"));
        }

        let mut entries = IndexMap::new();
        collect_overrides(&mut Vec::new(), value, &mut entries).map_err(D::Error::custom)?;

        Ok(Self(entries))
    }
}

/// Collect the entries of an override table into `entries`, joining the keys of
/// nested tables into one path.
fn collect_overrides(
    path: &mut Vec<String>,
    value: Value,
    entries: &mut IndexMap<String, UnknownFieldAction>,
) -> Result<(), String> {
    match value {
        Value::Object(table) => {
            for (key, value) in table {
                validate_path(&key)?;

                path.push(key);
                collect_overrides(path, value, entries)?;
                path.pop();
            }
        }
        Value::String(action) => {
            let action = action.parse().map_err(|_| {
                format!(
                    "`{}`: unknown action `{action}`, expected `error`, `notify`, or `ignore`",
                    path.join(".")
                )
            })?;

            set_last(entries, path.join("."), action);
        }
        other => {
            return Err(format!(
                "`{}`: expected `error`, `notify`, `ignore`, or a table of paths, got {other}",
                path.join(".")
            ));
        }
    }

    Ok(())
}

/// Reject a path with an empty segment, which no key can match.
fn validate_path(path: &str) -> Result<(), String> {
    if path.split('.').any(str::is_empty) {
        return Err(format!("`{path}`: path cannot contain an empty segment"));
    }

    Ok(())
}

impl Schematic for UnknownFieldOverrides {
    fn schema_name() -> Option<String> {
        Some("UnknownFieldOverrides".to_owned())
    }

    /// A table from a path to an action, or to the table holding the rest of
    /// the path.
    fn build_schema(mut schema: SchemaBuilder) -> Schema {
        let value = schema.nest().union(UnionType::new_any([
            schema.infer::<UnknownFieldAction>(),
            schema.infer::<Self>(),
        ]));

        schema.object(ObjectType::new(schema.infer::<String>(), value))
    }
}

impl AssignKeyValue for PartialMetaConfig {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            _ if kv.p("unknown_fields") => self.unknown_fields.assign(kv, unknown)?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl AssignKeyValue for PartialUnknownFieldsConfig {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "default" => self.default = kv.try_some_from_str()?,
            _ if kv.p("overrides") => self.overrides.assign(kv, unknown)?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl AssignKeyValue for UnknownFieldOverrides {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        // Past `overrides`, the rest of the key is the path of one entry.
        let path = kv.key_string();

        if path.is_empty() {
            let replaces = kv.replaces_collection();
            let next: Self = kv.try_object(unknown)?;

            if replaces {
                *self = next;
            } else {
                self.extend(next);
            }

            return Ok(());
        }

        // Environment variable names use `_` as both separator and identifier
        // character, so an arbitrary override path cannot be encoded in the name.
        if kv.is_underscore_delimited() {
            return Err(format!(
                "`{path}`: environment variables cannot encode override paths in the variable \
                 name; set the whole table instead, e.g. \
                 `JP_CFG_CONFIG_UNKNOWN_FIELDS_OVERRIDES=:{{\"providers.llm\":\"error\"}}`"
            )
            .into());
        }

        if kv.is_json_null() {
            self.0.shift_remove(&path);
            return Ok(());
        }

        validate_path(&path)?;
        self.set(path, kv.try_from_str()?);

        Ok(())
    }
}

impl FillDefaults for PartialMetaConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            unknown_fields: self.unknown_fields.fill_from(defaults.unknown_fields),
        }
    }
}

impl FillDefaults for PartialUnknownFieldsConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            default: self.default.or(defaults.default),
            overrides: self.overrides.or(defaults.overrides),
        }
    }
}

impl ToPartial for MetaConfig {
    fn to_partial(&self) -> Self::Partial {
        Self::Partial {
            unknown_fields: self.unknown_fields.to_partial(),
        }
    }
}

impl ToPartial for UnknownFieldsConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            default: partial_opt(&self.default, defaults.default),
            overrides: partial_opt(&self.overrides, defaults.overrides),
        }
    }
}

#[cfg(test)]
#[path = "meta_tests.rs"]
mod tests;
