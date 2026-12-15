//! Config keys that no field accepts, and what becomes of them.
//!
//! A config type ignores a key it has no field for.
//! Ignoring is what lets a configuration written for a newer JP load in an
//! older one, and it is also how a misspelled key goes unnoticed, so the keys
//! are found separately: [`unknown_keys`] walks a raw value alongside the
//! [`AppConfig`] schema, and an assignment records the ones it meets in
//! [`UnknownKeys`].
//!
//! A loader reports what it found as [`UnknownField`]s, and [`check`] applies
//! the `config.unknown_fields` settings to the report: each field is refused,
//! named in a notice, or ignored.
//!
//! [`UnknownKeys`]: crate::assignment::UnknownKeys

use std::{fmt, path::PathBuf, sync::LazyLock};

use schematic::{Schema, SchemaType};
use serde_json::Value;
use tracing::warn;

use crate::{
    AppConfig, Error,
    assignment::UnknownKey,
    meta::{PartialUnknownFieldsConfig, UnknownFieldAction, UnknownFieldOverrides},
    strip::{strategy_collection, strip_unknown_fields},
};

/// Cached [`AppConfig`] schema reused across [`unknown_keys`] calls.
static SCHEMA: LazyLock<Schema> = LazyLock::new(AppConfig::schema);

/// The paths in [`AppConfig`] at which a type that rejects unknown keys sits,
/// each as the segments of an override path.
///
/// An unknown key at or below one of them is an error unless an entry in
/// `config.unknown_fields.overrides` at least as specific says otherwise.
static REJECTING_PATHS: LazyLock<Vec<Vec<String>>> = LazyLock::new(|| rejecting_paths(&SCHEMA));

/// A config key that no field accepts, and where it was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownField {
    /// The segments of the key's path, such as `assistant`, `model`, `nmae`.
    ///
    /// A map key or a list index is one segment, whatever it contains.
    pub path: Vec<String>,

    /// Whether the last segment may span several.
    ///
    /// An environment variable separates the segments of its key with `_`,
    /// which a segment may also contain, so its key splits only where a field
    /// name says a segment ends.
    /// Past the last recognized segment the remainder is kept whole:
    /// `JP_CFG_STYLE_GONE_DEEPER` is `style` followed by `gone_deeper`.
    pub unsplit_tail: bool,

    /// Where the key was written.
    pub source: Source,
}

impl UnknownField {
    /// The field for a key that an assignment written in `source` recorded.
    #[must_use]
    pub fn from_key(key: UnknownKey, source: Source) -> Self {
        Self {
            path: key.path,
            unsplit_tail: key.unsplit_tail,
            source,
        }
    }

    /// The key's path, with its segments joined by `.`.
    #[must_use]
    pub fn dotted_path(&self) -> String {
        self.path.join(".")
    }
}

impl fmt::Display for UnknownField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` in {}", self.dotted_path(), self.source)
    }
}

/// The unknown fields a load rejects.
///
/// Displays one field per line, followed by what to do about them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected(pub Vec<UnknownField>);

impl fmt::Display for Rejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unknown configuration fields:")?;

        for field in &self.0 {
            write!(f, "\n- {field}")?;
        }

        f.write_str(
            "\nFix or remove them. To load a configuration that needs them, give each one an \
             entry in `config.unknown_fields.overrides` set to `notify` or `ignore`.",
        )
    }
}

/// Where an unknown config key was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A configuration file.
    File(PathBuf),

    /// A `--cfg` argument.
    Cfg,

    /// A `JP_CFG_*` environment variable, by name.
    Env(String),

    /// The configuration block of a query written in the editor.
    QueryDraft,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(path) => write!(f, "{}", path.display()),
            Self::Cfg => f.write_str("a `--cfg` argument"),
            Self::Env(name) => write!(f, "`{name}`"),
            Self::QueryDraft => f.write_str("the query's configuration block"),
        }
    }
}

/// Apply the `config.unknown_fields` settings to the unknown fields a load
/// found.
///
/// Each field takes the action of the most specific entry that covers it (see
/// [`action_for`]), or `default` when none does.
/// Every field is logged at `warn`, whatever its action.
///
/// Returns the fields to notify the user about.
///
/// # Errors
///
/// Returns [`Error::UnknownFields`] holding every field whose action is
/// [`UnknownFieldAction::Reject`].
pub fn check(
    fields: Vec<UnknownField>,
    settings: &PartialUnknownFieldsConfig,
) -> Result<Vec<UnknownField>, Error> {
    let mut rejected = vec![];
    let mut notify = vec![];

    for field in fields {
        let action = action_for(&field, settings);
        warn!(
            field = %field.dotted_path(),
            source = %field.source,
            %action,
            "Unknown configuration field."
        );

        match action {
            UnknownFieldAction::Reject => rejected.push(field),
            UnknownFieldAction::Notify => notify.push(field),
            UnknownFieldAction::Ignore => {}
        }
    }

    if rejected.is_empty() {
        return Ok(notify);
    }

    Err(Error::UnknownFields(Rejected(rejected)))
}

/// A path and the action for the unknown keys at or below it.
struct Override<'a> {
    /// The segments of the path, in which `*` stands for any one segment.
    path: Vec<&'a str>,

    /// What to do with a key the path covers.
    action: UnknownFieldAction,

    /// Whether the entry comes from `config.unknown_fields.overrides`, as
    /// opposed to a type that rejects unknown keys.
    configured: bool,
}

impl Override<'_> {
    /// How this entry ranks among the ones covering the same key.
    ///
    /// A longer path ranks higher, then a path with more named segments, then
    /// an entry the user configured.
    fn rank(&self) -> (usize, usize, bool) {
        let named = self.path.iter().filter(|segment| **segment != "*").count();

        (self.path.len(), named, self.configured)
    }
}

/// The action `settings` gives `field`.
///
/// The candidates are the entries of `overrides`, and an `error` entry at every
/// path where [`AppConfig`] holds a type that rejects unknown keys.
/// The highest-ranking candidate covering the field decides (see
/// [`Override::rank`]), and of two equal ones the entry written last.
/// `default` applies when no candidate covers the field.
fn action_for(field: &UnknownField, settings: &PartialUnknownFieldsConfig) -> UnknownFieldAction {
    let rejecting = REJECTING_PATHS.iter().map(|path| Override {
        path: path.iter().map(String::as_str).collect(),
        action: UnknownFieldAction::Reject,
        configured: false,
    });

    let configured = settings
        .overrides
        .iter()
        .flat_map(UnknownFieldOverrides::iter)
        .map(|(path, action)| Override {
            path: path.split('.').collect(),
            action,
            configured: true,
        });

    rejecting
        .chain(configured)
        .filter(|entry| covers(&entry.path, field))
        .max_by_key(Override::rank)
        .map_or_else(
            || settings.default.unwrap_or_default(),
            |entry| entry.action,
        )
}

/// Whether `path` names the path of `field`, or a path above it.
///
/// A field whose last segment is an unsplit tail is covered when some way of
/// splitting that tail on `_` is.
fn covers(path: &[&str], field: &UnknownField) -> bool {
    let (split, tail) = match field.path.split_last() {
        Some((tail, split)) if field.unsplit_tail => (split, Some(tail)),
        _ => (field.path.as_slice(), None),
    };

    let matches = path
        .iter()
        .zip(split)
        .all(|(expected, segment)| *expected == "*" || expected == segment);
    if !matches {
        return false;
    }

    let Some(rest) = path.get(split.len()..).filter(|rest| !rest.is_empty()) else {
        return true;
    };

    tail.is_some_and(|tail| {
        let parts: Vec<_> = tail.split('_').collect();
        covers_some_split(rest, &parts)
    })
}

/// Whether `path` covers `parts` under some grouping of consecutive parts into
/// segments, each group joined by `_`.
fn covers_some_split(path: &[&str], parts: &[&str]) -> bool {
    let Some((expected, rest)) = path.split_first() else {
        return true;
    };

    (1..=parts.len()).any(|end| {
        (*expected == "*" || *expected == parts[..end].join("_"))
            && covers_some_split(rest, &parts[end..])
    })
}

/// The paths in `schema` at which a struct that rejects unknown keys sits.
///
/// A map key and a list index are written as `*`.
/// The walk stops at such a struct: a path covers everything below it.
fn rejecting_paths(schema: &Schema) -> Vec<Vec<String>> {
    let mut paths = vec![];
    collect_rejecting_paths(schema, &mut vec![], &mut paths);
    paths.sort();
    paths.dedup();

    paths
}

/// Append to `paths` the path of each struct in `schema` that rejects unknown
/// keys, with `path` leading to `schema`.
fn collect_rejecting_paths(schema: &Schema, path: &mut Vec<String>, paths: &mut Vec<Vec<String>>) {
    match &schema.ty {
        SchemaType::Struct(struct_type) if struct_type.deny_unknown_fields => {
            paths.push(path.clone());
        }
        SchemaType::Struct(struct_type) => {
            for (name, field) in &struct_type.fields {
                // A flattened field's keys sit beside the struct's own.
                if field.flatten {
                    collect_rejecting_paths(&field.schema, path, paths);
                } else {
                    collect_rejecting_paths_below(name, &field.schema, path, paths);
                }
            }
        }
        SchemaType::Array(array) => {
            collect_rejecting_paths_below("*", &array.items_type, path, paths);
        }
        SchemaType::Object(object) => {
            collect_rejecting_paths_below("*", &object.value_type, path, paths);
        }
        // A collection that can state its merge strategy is named by the plain
        // collection's paths, which is how a key inside its wrapper is
        // reported too.
        SchemaType::Union(union) => match strategy_collection(union) {
            Some(collection) => collect_rejecting_paths(collection, path, paths),
            None => {
                for variant in &union.variants_types {
                    collect_rejecting_paths(variant, path, paths);
                }
            }
        },
        // A reference names a type that is already being walked.
        _ => {}
    }
}

/// [`collect_rejecting_paths`] for the schema found under `segment` of `path`.
fn collect_rejecting_paths_below(
    segment: &str,
    schema: &Schema,
    path: &mut Vec<String>,
    paths: &mut Vec<Vec<String>>,
) {
    path.push(segment.to_owned());
    collect_rejecting_paths(schema, path, paths);
    path.pop();
}

/// The path of each key in `value` that [`AppConfig`] has no field for.
///
/// `value` is one config layer as written: a parsed file, or the configuration
/// block of a query.
/// A path holds the keys and list indices leading from the root to the unknown
/// key, ending in the key itself.
#[must_use]
pub fn unknown_keys(value: &Value) -> Vec<Vec<String>> {
    strip_unknown_fields(&mut value.clone(), &SCHEMA).into_paths()
}

/// The keys in `value` that [`AppConfig`] has no field for, as written in
/// `source`.
///
/// See [`unknown_keys`].
#[must_use]
pub fn unknown_fields(value: &Value, source: &Source) -> Vec<UnknownField> {
    unknown_keys(value)
        .into_iter()
        .map(|path| UnknownField {
            path,
            unsplit_tail: false,
            source: source.clone(),
        })
        .collect()
}

/// The paths of the `error` entries in `overrides` that name nothing in
/// [`AppConfig`].
///
/// An `error` entry exists to protect the keys at and below its path, so one
/// whose path no field of this JP's configuration sits at is almost always a
/// typo.
/// `notify` and `ignore` entries are left out: naming a key this JP does not
/// know is what they are for.
///
/// A map key and a list index match any segment, and a free-form value, such as
/// a tool's `options`, matches every path below it.
#[must_use]
pub fn unknown_overrides(overrides: &UnknownFieldOverrides) -> Vec<String> {
    overrides
        .iter()
        .filter(|(_, action)| *action == UnknownFieldAction::Reject)
        .filter(|(path, _)| {
            let segments: Vec<_> = path.split('.').collect();
            !names_a_field(&SCHEMA, &segments, &mut Vec::new())
        })
        .map(|(path, _)| path.to_owned())
        .collect()
}

/// Whether `path` leads from `schema` to a field, a map entry, a list item, or
/// somewhere inside a free-form value.
///
/// `enclosing` holds the named schemas `schema` sits inside, for a
/// self-referential type to resolve against.
fn names_a_field<'a>(
    schema: &'a Schema,
    path: &[&str],
    enclosing: &mut Vec<(&'a str, &'a Schema)>,
) -> bool {
    let Some((segment, rest)) = path.split_first() else {
        return true;
    };

    let named = schema.name.as_deref();
    if let Some(name) = named {
        enclosing.push((name, schema));
    }

    let found = match &schema.ty {
        SchemaType::Struct(struct_type) => struct_type.fields.iter().any(|(name, field)| {
            // A flattened field's keys sit beside the struct's own.
            if field.flatten {
                return names_a_field(&field.schema, path, enclosing);
            }

            (*segment == "*" || segment == name) && names_a_field(&field.schema, rest, enclosing)
        }),
        SchemaType::Object(object) => names_a_field(&object.value_type, rest, enclosing),
        SchemaType::Array(array) => names_a_field(&array.items_type, rest, enclosing),
        // A collection stating its merge strategy is named by the plain
        // collection's paths.
        SchemaType::Union(union) => match strategy_collection(union) {
            Some(collection) => names_a_field(collection, path, enclosing),
            None => union
                .variants_types
                .iter()
                .any(|variant| names_a_field(variant, path, enclosing)),
        },
        SchemaType::Reference(reference) => {
            let target = enclosing
                .iter()
                .rev()
                .find(|(name, _)| *name == reference.name)
                .map(|&(_, schema)| schema);

            // The target is enclosing, and walking it again names its own
            // fields: only a path into one of them goes any deeper.
            target.is_some_and(|target| match &target.ty {
                SchemaType::Struct(struct_type) => {
                    struct_type.fields.iter().any(|(name, field)| {
                        (*segment == "*" || segment == name)
                            && names_a_field(&field.schema, rest, enclosing)
                    })
                }
                _ => false,
            })
        }
        SchemaType::Unknown => true,
        _ => false,
    };

    if named.is_some() {
        enclosing.pop();
    }

    found
}

#[cfg(test)]
#[path = "unknown_tests.rs"]
mod tests;
