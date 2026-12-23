//! Detection and handling of unknown configuration keys.
//!
//! Config types ignore unrecognized keys during deserialization so
//! configurations written for newer versions of JP still load in older ones.
//! Unknown keys are detected separately: [`unknown_keys`] walks a raw value
//! against the [`AppConfig`] schema, and key-value assignments record
//! unrecognized keys in [`UnknownKeys`].
//!
//! Loaders report these keys as [`UnknownField`] values, and [`check`] applies
//! the `config.unknown_fields` settings to reject, report, or ignore each one.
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

/// Paths in [`AppConfig`] whose types reject unknown keys by default,
/// represented as override path segments.
///
/// An unknown key at or below one of these paths is rejected unless an entry in
/// `config.unknown_fields.overrides` at least as specific relaxes it.
static REJECTING_PATHS: LazyLock<Vec<Vec<String>>> = LazyLock::new(|| rejecting_paths(&SCHEMA));

/// An unknown configuration key and its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownField {
    /// Path segments of the key, such as `["assistant", "model", "nmae"]`.
    ///
    /// A map key or list index is a single segment, regardless of its contents.
    pub path: Vec<String>,

    /// Whether the last segment may represent multiple `_`-separated segments.
    ///
    /// Environment variables delimit path segments with `_`, which segment
    /// names may also contain, so splitting stops at the last recognized field.
    /// The unrecognized remainder is kept as a single segment:
    /// `JP_CFG_STYLE_GONE_DEEPER` becomes `["style", "gone_deeper"]`.
    pub unsplit_tail: bool,

    /// Where the key was defined.
    pub source: Source,
}

impl UnknownField {
    /// Create an [`UnknownField`] from a recorded [`UnknownKey`] and its
    /// source.
    #[must_use]
    pub fn from_key(key: UnknownKey, source: Source) -> Self {
        Self {
            path: key.path,
            unsplit_tail: key.unsplit_tail,
            source,
        }
    }

    /// Return the key's path segments joined by `.`.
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

/// Unknown configuration fields rejected during loading.
///
/// Formats one field per line, followed by remediation instructions.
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

/// Where an unknown configuration key originated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A configuration file.
    File(PathBuf),

    /// A `--cfg` argument.
    Cfg,

    /// A `JP_CFG_*` environment variable name.
    Env(String),

    /// The configuration block of a query draft in the editor.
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

/// Apply `config.unknown_fields` settings to the unknown fields collected
/// during loading.
///
/// Each field takes the action of the most specific matching override (see
/// [`action_for`]), or `default` when no override matches.
/// Every field is logged at `warn`, regardless of its action.
///
/// Returns the fields that should be reported to the user on stderr.
///
/// # Errors
///
/// Returns [`Error::UnknownFields`] containing every field whose action is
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

/// A path pattern and action for unknown keys at or beneath that path.
struct Override<'a> {
    /// Path segments, where `*` matches any single segment.
    path: Vec<&'a str>,

    /// Action applied to matching unknown keys.
    action: UnknownFieldAction,

    /// `true` for entries from `config.unknown_fields.overrides`; `false` for
    /// implicit schema-derived entries.
    configured: bool,
}

impl Override<'_> {
    /// Specificity rank for tie-breaking among matching overrides.
    ///
    /// Longer paths rank higher, then paths with more named (non-`*`) segments,
    /// then user-configured overrides over implicit schema entries.
    fn rank(&self) -> (usize, usize, bool) {
        let named = self.path.iter().filter(|segment| **segment != "*").count();

        (self.path.len(), named, self.configured)
    }
}

/// Determine the action for `field` under `settings`.
///
/// Candidates include user-configured `overrides` and implicit `error` entries
/// for every path in [`AppConfig`] whose type rejects unknown keys.
/// The highest-ranking matching candidate wins (see [`Override::rank`]), with
/// ties broken in favor of the later entry.
/// Falls back to `default` when no candidate matches.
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

/// Return `true` if `path` matches `field` or an ancestor of `field`.
///
/// When `field.unsplit_tail` is set, the tail matches if any `_`-delimited
/// split of it matches the remaining segments of `path`.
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

/// Return `true` if `path` matches `parts` under some grouping of consecutive
/// `_`-delimited parts into path segments.
fn covers_some_split(path: &[&str], parts: &[&str]) -> bool {
    let Some((expected, rest)) = path.split_first() else {
        return true;
    };

    (1..=parts.len()).any(|end| {
        (*expected == "*" || *expected == parts[..end].join("_"))
            && covers_some_split(rest, &parts[end..])
    })
}

/// Collect all paths in `schema` where a struct has `deny_unknown_fields` set.
///
/// Map keys and array indices are represented as `*`.
/// Traversal stops at each marked struct because its path covers all keys
/// beneath it.
fn rejecting_paths(schema: &Schema) -> Vec<Vec<String>> {
    let mut paths = vec![];
    collect_rejecting_paths(schema, &mut vec![], &mut paths);
    paths.sort();
    paths.dedup();

    paths
}

/// Recursively collect paths to structs with `deny_unknown_fields` set.
fn collect_rejecting_paths(schema: &Schema, path: &mut Vec<String>, paths: &mut Vec<Vec<String>>) {
    match &schema.ty {
        SchemaType::Struct(struct_type) if struct_type.deny_unknown_fields => {
            paths.push(path.clone());
        }
        SchemaType::Struct(struct_type) => {
            for (name, field) in &struct_type.fields {
                // Flattened fields share the enclosing struct's path.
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
        // Mergeable collections use their plain collection paths, matching how
        // keys inside a strategy wrapper are reported.
        SchemaType::Union(union) => match strategy_collection(union) {
            Some(collection) => collect_rejecting_paths(collection, path, paths),
            None => {
                for variant in &union.variants_types {
                    collect_rejecting_paths(variant, path, paths);
                }
            }
        },
        // Schema references point to an enclosing type already being traversed.
        _ => {}
    }
}

/// Push `segment` onto `path`, recurse into `schema`, and pop `segment`.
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

/// Return the paths of all keys in `value` that do not exist in [`AppConfig`].
///
/// Each path lists the keys and array indices from the root to the unrecognized
/// key.
#[must_use]
pub fn unknown_keys(value: &Value) -> Vec<Vec<String>> {
    strip_unknown_fields(&mut value.clone(), &SCHEMA).into_paths()
}

/// Return an [`UnknownField`] for each key in `value` absent from
/// [`AppConfig`], tagged with `source`.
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

/// Return the paths of `error` entries in `overrides` that do not match any
/// known path in [`AppConfig`].
///
/// An `error` override protects keys at or below its path, so an unrecognized
/// path is almost always a typo.
/// `notify` and `ignore` entries are skipped because they are intended to match
/// keys unknown to this version of JP.
///
/// Map keys and list indices match any segment, and free-form values (such as
/// tool `options`) match every path beneath them.
#[must_use]
pub fn unknown_overrides(overrides: &UnknownFieldOverrides) -> Vec<String> {
    overrides
        .iter()
        .filter(|(_, action)| *action == UnknownFieldAction::Reject)
        .filter(|(path, _)| {
            let segments: Vec<_> = path.split('.').collect();
            !path_exists_in_schema(&SCHEMA, &segments, &mut Vec::new())
        })
        .map(|(path, _)| path.to_owned())
        .collect()
}

/// Return `true` if `path` resolves to a field, map entry, list item, or
/// free-form value in `schema`.
///
/// `enclosing` tracks the enclosing named schemas so self-referential types can
/// resolve their [`SchemaType::Reference`] targets.
fn path_exists_in_schema<'a>(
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
            // Flattened fields share the enclosing struct's path.
            if field.flatten {
                return path_exists_in_schema(&field.schema, path, enclosing);
            }

            (*segment == "*" || segment == name)
                && path_exists_in_schema(&field.schema, rest, enclosing)
        }),
        SchemaType::Object(object) => path_exists_in_schema(&object.value_type, rest, enclosing),
        SchemaType::Array(array) => path_exists_in_schema(&array.items_type, rest, enclosing),
        // Mergeable collections use their plain collection paths.
        SchemaType::Union(union) => match strategy_collection(union) {
            Some(collection) => path_exists_in_schema(collection, path, enclosing),
            None => union
                .variants_types
                .iter()
                .any(|variant| path_exists_in_schema(variant, path, enclosing)),
        },
        SchemaType::Reference(reference) => {
            let target = enclosing
                .iter()
                .rev()
                .find(|(name, _)| *name == reference.name)
                .map(|&(_, schema)| schema);

            // Resolve the reference against the enclosing schema and match the
            // current segment against its fields so traversal always consumes a
            // segment and terminates.
            target.is_some_and(|target| match &target.ty {
                SchemaType::Struct(struct_type) => {
                    struct_type.fields.iter().any(|(name, field)| {
                        (*segment == "*" || segment == name)
                            && path_exists_in_schema(&field.schema, rest, enclosing)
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
