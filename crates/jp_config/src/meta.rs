//! Settings for how JP reads its configuration.
//!
//! A key JP does not know is ignored, and named on stderr, so a configuration
//! written for a newer JP still loads.
//! `unknown_fields` changes that for every key, or for the keys below a path:
//!
//! ```toml
//! [config.unknown_fields]
//! default = "error"
//!
//! [config.unknown_fields.overrides]
//! "providers.llm" = "ignore"
//! ```
//!
//! This section is read from the configuration files, `JP_CFG_*` environment
//! variables, and `--cfg` of each run.
//! A conversation's stored configuration does not supply it.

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

/// Settings for how JP reads its configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct MetaConfig {
    /// What to do with a configuration key JP does not know.
    ///
    /// A key is unknown when it is misspelled, or when the configuration was
    /// written for a newer JP than the one reading it.
    #[setting(nested)]
    pub unknown_fields: UnknownFieldsConfig,
}

/// What to do with a configuration key JP does not know.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct UnknownFieldsConfig {
    /// What JP does with an unknown key that no entry in `overrides` covers.
    ///
    /// Defaults to `notify`.
    ///
    /// - `notify`: ignore the key, and name it on stderr with the file, `--cfg`
    ///   argument, or environment variable it came from.
    /// - `ignore`: ignore the key without saying so.
    /// - `error`: refuse to run, naming every such key.
    ///
    /// `error` catches a misspelled key where it is written.
    /// It also gives up compatibility between versions: a configuration that
    /// sets an option added in a newer JP stops loading in an older one, until
    /// `overrides` names that option.
    #[setting(default)]
    pub default: UnknownFieldAction,

    /// What JP does with the unknown keys at or below a path, whatever
    /// `default` says.
    ///
    /// Defaults to no entries.
    /// Each entry maps a dot-delimited path to `error`, `notify`, or `ignore`:
    ///
    /// ```toml
    /// [config.unknown_fields.overrides]
    /// "providers.llm" = "ignore"
    /// "conversation.tools.*.sandbox" = "notify"
    /// ```
    ///
    /// An entry covers the key it names and every key below it, and `*` stands
    /// for any one part of a path, such as a tool's name.
    /// When several entries cover a key, the longest path decides, and a named
    /// part counts for more than a `*`.
    /// Of two entries that are equally specific, the one set last decides,
    /// including an entry a later configuration file sets again.
    ///
    /// Unknown keys in a command plugin's settings (`plugins.command.<name>`)
    /// and in an MCP server's settings (`providers.mcp.<name>`) are an `error`
    /// unless an entry at least as long as those paths says otherwise.
    /// A misspelled `run` or `checksum` there would otherwise run a binary the
    /// configuration meant to refuse or to verify.
    #[setting(default, merge = schematic::merge::merge_iter)]
    pub overrides: UnknownFieldOverrides,
}

/// What JP does with a configuration key it does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ConfigEnum)]
#[config(rename_all = "lowercase", serde_as_string)]
pub enum UnknownFieldAction {
    /// Refuse to run, naming the key.
    #[variant(value = "error")]
    Reject,

    /// Ignore the key, and name it on stderr.
    #[default]
    Notify,

    /// Ignore the key without saying so.
    Ignore,
}

/// What JP does with the unknown keys at or below a path.
///
/// Each entry maps a dot-delimited path, in which `*` stands for any one
/// segment, to an [`UnknownFieldAction`].
///
/// Read from a table whose keys are paths, or from nested tables whose keys are
/// the segments of one: TOML reads the unquoted key `providers.llm` as a table
/// inside a table, and both spellings name the same path.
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

/// Insert `path` at the end of `entries`, replacing an entry for the same path.
///
/// Of two equally specific overrides the one set last decides, so an entry set
/// again moves to the end rather than keeping the place it was first set at.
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

/// An entry replaces the entry already held for the same path, and becomes the
/// one set last, which is how a later config layer merges into an earlier one.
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
        return Err(format!("`{path}`: a path cannot have an empty part"));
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

        // A `_` in an environment variable's name is either a separator or
        // part of a segment, so the path it spells cannot be recovered.
        if kv.is_underscore_delimited() {
            return Err(format!(
                "`{path}`: an environment variable cannot name an override's path in its own \
                 name; set the whole table instead, as in \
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
