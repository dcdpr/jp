//! Features for assigning key-value pairs to configurations.
//!
//! It uses the [`KvAssignment`] type to parse key-value pairs from CLI
//! arguments or environment variables.
//! The [`AssignKeyValue`] trait is implemented for types that can be assigned a
//! key-value pair.
//!
//! Unrecognized keys are not errors here: [`AssignKeyValue::assign`] records
//! them in [`UnknownKeys`] while still applying the remaining assignments,
//! leaving the caller to decide how to handle unknown keys.

use std::{fmt, str::FromStr, vec};

use indexmap::IndexMap;
use schematic::{MergeResult, PartialConfig, SchemaBuilder, Schematic};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, from_str};

use crate::{
    BoxedError,
    internal::merge::map_with_strategy,
    strip::strip_unknown_fields,
    types::{
        duration::DurationUnit,
        map::MergeableMap,
        vec::{MergeableVec, MergedVec, MergedVecStrategy},
    },
};

/// The result of assigning a key-value pair to a configuration.
pub type AssignResult = Result<(), BoxedError>;

/// A trait for assigning a key-value pair to a configuration.
pub trait AssignKeyValue {
    /// Assign a value to a key in a configuration.
    ///
    /// Unrecognized keys are recorded in `unknown` and skipped; all other keys
    /// in the assignment are still applied.
    /// Implementations report unrecognized keys with [`missing_key`] and pass
    /// `unknown` through to nested assignments.
    ///
    /// # Errors
    ///
    /// Can return any error that implements [`std::error::Error`], when a value
    /// cannot be assigned (e.g. type error, parse error, etc.).
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult;

    /// Assign a value to a key in a configuration, failing on the first
    /// unrecognized key.
    ///
    /// # Errors
    ///
    /// Returns [`UnknownKey`] for the first unrecognized key, or any error
    /// returned by [`Self::assign`].
    /// Recognized keys processed before the error remain applied.
    ///
    /// [`UnknownKey`]: KvAssignmentErrorKind::UnknownKey
    fn assign_strict(&mut self, kv: KvAssignment) -> AssignResult {
        let mut unknown = UnknownKeys::default();
        self.assign(kv, &mut unknown)?;

        match unknown.0.into_iter().next() {
            None => Ok(()),
            Some(key) => Err(KvAssignmentError::new(
                key.path.join("."),
                KvAssignmentErrorKind::UnknownKey,
            )
            .into()),
        }
    }
}

impl<T> AssignKeyValue for Box<T>
where
    T: AssignKeyValue,
{
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        (**self).assign(kv, unknown)
    }
}

impl<T> AssignKeyValue for Option<T>
where
    T: AssignKeyValue + Default + Clone + PartialEq,
{
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        // `null` naming the field itself clears it. A key naming something
        // inside it descends instead, so `checksum.value=null` clears one field
        // rather than the block holding it.
        if kv.is_json_null() && kv.key.is_empty() {
            *self = None;
            return Ok(());
        }

        if let Some(value) = self {
            return value.assign(kv, unknown);
        }

        // A key no field accepts sets nothing, so it must not create the block
        // either: an empty block fails the build for what it lacks, which hides
        // the typo behind an unrelated error.
        if let Some(value) = assign_switching_form(&T::default(), kv, unknown)? {
            *self = Some(value);
        }

        Ok(())
    }
}

/// Unrecognized keys collected during key-value assignment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnknownKeys(Vec<UnknownKey>);

impl UnknownKeys {
    /// Return `true` if no unknown keys were recorded.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Recorded unknown keys in encounter order.
    #[must_use]
    pub fn as_slice(&self) -> &[UnknownKey] {
        &self.0
    }
}

impl IntoIterator for UnknownKeys {
    type IntoIter = vec::IntoIter<UnknownKey>;
    type Item = UnknownKey;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// A single unrecognized key encountered during assignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownKey {
    /// Path segments from the target config down to the unrecognized key.
    ///
    /// Each recognized segment (field name, map key, or list index) is a
    /// separate element.
    pub path: Vec<String>,

    /// Whether the last segment may represent multiple `_`-separated segments.
    ///
    /// Underscore-delimited keys (such as environment variables) can only be
    /// split at recognized field boundaries.
    /// Past the last recognized segment, the remainder is kept whole (e.g.
    /// `style_gone_deeper` becomes `["style", "gone_deeper"]`).
    pub unsplit_tail: bool,
}

/// A key-value pair to set in a configuration.
///
/// The key is a path-like string, separated by a configurable delimiter.
/// The value is a string, or a JSON object, and the strategy determines how the
/// value is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KvAssignment {
    /// The configuration key to set.
    pub(crate) key: KvKey,

    /// The value to set the key to.
    ///
    /// If `raw` is true, the value is used as-is.
    /// Otherwise it is parsed as a string.
    pub(crate) value: KvValue,

    /// Whether the value should be merged with the existing value, or replaced
    /// entirely.
    strategy: Strategy,

    /// Whether the key was written directly with an operator or expanded from a
    /// JSON object.
    source: KeySource,
}

impl FromStr for KvAssignment {
    type Err = KvAssignmentError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        s.split_once('=')
            .ok_or(KvAssignmentError::new(s, KvAssignmentErrorKind::KvParse {
                kv: s.to_string(),
                expected: &[
                    "<key>=<value> (assignment)",
                    "<key>:=<value> (json assignment)",
                    "<key>+=<value> (merge assignment)",
                    "<key>:+=<value> (json merge assignment)",
                ],
            }))
            .and_then(|(key, value)| Self::try_from_cli(key, value))
    }
}

/// An error that occurred while assigning a key-value pair.
#[derive(Debug, thiserror::Error)]
pub struct KvAssignmentError {
    /// The full path of the key that failed to parse.
    pub key: String,

    /// The underlying error.
    #[source]
    pub error: KvAssignmentErrorKind,
}

impl KvAssignmentError {
    /// Create a new error with the given key and error.
    pub fn new<E>(key: impl Into<String>, error: E) -> Self
    where
        E: Into<KvAssignmentErrorKind>,
    {
        Self {
            key: key.into(),
            error: error.into(),
        }
    }
}

impl fmt::Display for KvAssignmentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.key, self.error)
    }
}

/// The underlying error type for a key-value assignment.
#[derive(Debug, thiserror::Error)]
pub enum KvAssignmentErrorKind {
    /// Key-value pair parse error.
    #[error("unable to parse key-value pair")]
    KvParse {
        /// The key-value pair.
        kv: String,

        /// The valid formats.
        expected: &'static [&'static str],
    },

    /// A type error occurred.
    #[error("type error")]
    Type {
        /// The value that failed to parse.
        value: String,
        /// The types that were expected.
        need: Vec<String>,
    },

    /// A parse error occurred.
    #[error("parse error")]
    Parse {
        /// The value that failed to parse.
        value: Value,

        /// The underlying parse error.
        #[source]
        error: BoxedError,
    },

    /// A key no field accepts, met by [`AssignKeyValue::assign_strict`].
    #[error("unknown key")]
    UnknownKey,

    /// A key whose setting has moved to another path.
    #[error("moved to `{to}`")]
    Moved {
        /// New configuration path for the setting.
        to: String,
    },

    /// A key whose setting describes the config file that declares it, which an
    /// assignment cannot supply.
    #[error("can only be set in a config file")]
    FileOnly,

    /// An out of bounds index was encountered.
    #[error("unknown index")]
    UnknownIndex {
        /// The index.
        index: usize,

        /// The number of elements in the array.
        elements_count: usize,
    },

    /// A JSON error occurred.
    #[error(transparent)]
    Json(#[from] serde_json::Error),

    /// A boolean parse error occurred.
    #[error(transparent)]
    ParseBool(#[from] std::str::ParseBoolError),

    /// An integer parse error occurred.
    #[error(transparent)]
    ParseInt(#[from] std::num::ParseIntError),

    /// A float parse error occurred.
    #[error(transparent)]
    ParseFloat(#[from] std::num::ParseFloatError),
}

impl KvAssignment {
    /// The [`KvKey`] of the assignment.
    #[must_use]
    pub(crate) const fn key(&self) -> &KvKey {
        &self.key
    }

    /// The [`KvKey`] of the assignment, as a string.
    #[must_use]
    pub(crate) fn key_string(&self) -> String {
        self.key.path.clone()
    }

    /// Whether the assignment should be merged with the existing value, or
    /// replace it.
    #[must_use]
    pub(crate) const fn is_merge(&self) -> bool {
        matches!(self.strategy, Strategy::Merge)
    }

    /// Whether this assignment replaces a target map or strategy wrapper
    /// instead of merging into it.
    ///
    /// Returns `true` only when `Strategy::Set` (`=` or `:=`) was written
    /// directly on the target key (`KeySource::Written`).
    /// When a map or `{ value, strategy }` wrapper is reached by expanding an
    /// enclosing JSON object (`KeySource::Spelled`), it merges with existing
    /// entries instead of clearing them.
    pub(crate) const fn replaces_collection(&self) -> bool {
        matches!(self.strategy, Strategy::Set) && matches!(self.source, KeySource::Written)
    }

    /// Create an assignment that clears the field at `path`.
    ///
    /// The value is JSON `null`, which every leaf setter already reads as "no
    /// value": a scalar field becomes `None`, a list is emptied, and a map
    /// entry is removed.
    /// Clearing is what a partial config needs to express a change that its
    /// field's merge strategy cannot reach on its own — an appending list
    /// cannot drop an element, but a cleared list followed by a merge lands the
    /// new value verbatim.
    ///
    /// The path is dot-delimited: `providers.mcp.bookworm.arguments`.
    #[must_use]
    pub fn unset(path: &str) -> Self {
        Self {
            key: KvKey {
                path: path.to_owned(),
                delim: KeyDelim::Dot,
                full_path: path.to_owned(),
                consumed: vec![],
            },
            value: KvValue::Json(Value::Null),
            strategy: Strategy::Set,
            source: KeySource::Written,
        }
    }

    /// Create a root-level JSON assignment with an empty key.
    ///
    /// When assigned via [`AssignKeyValue::assign`], the object's top-level
    /// keys are iterated and each is assigned individually via
    /// [`try_merge_object`].
    /// This allows `--cfg '{"assistant": {"name": "dev"}}'` to work like `--cfg
    /// assistant.name=dev`, including merging into existing map entries rather
    /// than replacing the map.
    ///
    /// [`try_merge_object`]: Self::try_merge_object
    #[must_use]
    pub const fn root_json(value: Value) -> Self {
        Self {
            key: KvKey {
                path: String::new(),
                delim: KeyDelim::Dot,
                full_path: String::new(),
                consumed: Vec::new(),
            },
            value: KvValue::Json(value),
            strategy: Strategy::Set,
            source: KeySource::Spelled,
        }
    }

    /// Trim the start of the key, if it matches `segment`.
    ///
    /// See [`KvKey::trim_prefix`].
    pub(crate) fn trim_prefix(&mut self, segment: &str) -> bool {
        self.key.trim_prefix(segment)
    }

    /// Trim the first segment of the key, returning it.
    ///
    /// See [`KvKey::trim_prefix_any`].
    pub(crate) fn trim_prefix_any(&mut self) -> Option<String> {
        self.key.trim_prefix_any()
    }

    /// Convenience method for [`Self::trim_prefix`].
    pub(crate) fn p(&mut self, segment: &str) -> bool {
        self.trim_prefix(segment)
    }

    /// Whether the key separates its segments with `_`, as an environment
    /// variable's does.
    ///
    /// Such a key cannot name a map entry whose own name is a path, because
    /// where one segment of that name ends is not recoverable.
    pub(crate) const fn is_underscore_delimited(&self) -> bool {
        matches!(self.key.delim, KeyDelim::Underscore)
    }

    /// Assign a key-value pair to one or more entries of a map.
    ///
    /// When a key segment remains (`foo.KEY=…`), the value is assigned to that
    /// entry.
    /// When no key segment remains (`foo:={…}`), the JSON object's keys are
    /// distributed across map entries: `:=` (`Strategy::Set`) replaces the map
    /// when written directly on the map's key, while `:+=` (`Strategy::Merge`)
    /// or an object expanded from a parent key (`KeySource::Spelled`) merges
    /// into existing entries.
    ///
    /// Returns a type error if no key segment remains and the value is not a
    /// JSON object.
    pub(crate) fn assign_to_entry<V>(
        mut self,
        map: &mut IndexMap<String, V>,
        unknown: &mut UnknownKeys,
    ) -> AssignResult
    where
        V: AssignKeyValue + Default,
    {
        // `null` clears rather than assigns: with no key segment left the whole
        // map goes, with one segment left that entry goes. Removing the entry —
        // rather than descending and clearing its fields — is what distinguishes
        // "this server is gone" from "this server has no arguments".
        if self.is_json_null() {
            if self.key.is_empty() {
                map.clear();
                return Ok(());
            }

            match self.trim_prefix_any() {
                Some(key) if self.key.is_empty() => {
                    map.shift_remove(&key);
                }
                Some(key) => {
                    if let Some(entry) = map.get_mut(&key) {
                        entry.assign(self, unknown)?;
                    }
                }
                None => map.clear(),
            }

            return Ok(());
        }

        // Whole-collection form, e.g. `aliases:={ ... }`: no map key remains to
        // consume, so distribute the object's top-level keys across entries.
        if self.key.is_empty() {
            let replaces = self.replaces_collection();
            let Self {
                key,
                value,
                strategy,
                ..
            } = self;

            let KvValue::Json(Value::Object(obj)) = value else {
                return type_error(&key, &value, &["object"]).map_err(Into::into);
            };

            if replaces {
                map.clear();
            }

            for (k, v) in obj {
                let full_path = if key.full_path.is_empty() {
                    k.clone()
                } else {
                    format!("{}{}{k}", key.full_path, key.delim.as_str())
                };

                let entry = Self {
                    key: KvKey {
                        path: String::new(),
                        delim: key.delim,
                        full_path,
                        consumed: key.location_of(&k),
                    },
                    value: KvValue::Json(v),
                    strategy,
                    source: KeySource::Spelled,
                };
                map.entry(k).or_default().assign(entry, unknown)?;
            }

            return Ok(());
        }

        let Some(key) = self.trim_prefix_any() else {
            return missing_key(&self, unknown);
        };
        map.entry(key).or_default().assign(self, unknown)?;
        Ok(())
    }

    /// Whether this assignment targets the whole map with a `{ value, strategy
    /// }` merge wrapper.
    ///
    /// Matches [`MergeableMap`]'s serde format: a JSON object at the map root
    /// is treated as a strategy wrapper only when it contains both `"value"`
    /// and `"strategy"` keys, so a map entry named `"value"` remains assignable
    /// on its own.
    pub(crate) fn states_map_strategy(&self) -> bool {
        self.key.is_empty()
            && matches!(&self.value, KvValue::Json(Value::Object(object))
                if object.contains_key("value") && object.contains_key("strategy"))
    }

    /// Assign a key-value pair to a [`MergeableMap`].
    ///
    /// If the assignment is a `{ value, strategy }` wrapper at the map root
    /// (see [`Self::states_map_strategy`]), it is deserialized as a
    /// [`MergeableMap`].
    /// When `:=` is written directly on the map's key, the wrapper replaces the
    /// map; when assigned with `:+=` or expanded from an enclosing JSON object,
    /// it merges into the existing map using the wrapper's strategy.
    ///
    /// All other assignments delegate to [`Self::assign_to_entry`], preserving
    /// the map's existing merge strategy.
    pub(crate) fn assign_to_mergeable_entry<V>(
        self,
        map: &mut MergeableMap<V>,
        unknown: &mut UnknownKeys,
    ) -> AssignResult
    where
        V: AssignKeyValue
            + Default
            + Clone
            + PartialEq
            + Serialize
            + DeserializeOwned
            + Schematic
            + PartialConfig<Context = ()>,
    {
        if !self.states_map_strategy() {
            return self.assign_to_entry(map, unknown);
        }

        let value = self.value.clone().into_value();
        record_unknown_keys::<MergeableMap<V>>(&self.key, &value, unknown);
        let next = serde_json::from_value(value).map_err(|error| kv_error(&self.key, error))?;

        if self.replaces_collection() {
            *map = next;
            return Ok(());
        }

        let merged = map_with_strategy(map.clone(), next, &()).or_else(|error| {
            assignment_error(&self.key, self.value.clone().into_value(), error.into())
        })?;

        // A merge that produces no value leaves the field as it was; the
        // strategies here all produce one.
        if let Some(merged) = merged {
            *map = merged;
        }

        Ok(())
    }

    /// Parse an assignment from an environment variable.
    ///
    /// The environment variable is expected to be in the format
    /// `KEY=[+:]VALUE`, where `KEY` is the key to set, and `VALUE` is the value
    /// to set it to.
    ///
    /// To assign a JSON value, use the `:` prefix:
    ///
    /// ```shell,ignore
    /// FOO=:{"bar":"baz"}
    /// ```
    ///
    /// To merge a value, use the `+` prefix:
    ///
    /// ```shell,ignore
    /// FOO="foo"
    /// FOO="+bar,baz"
    /// ```
    pub(crate) fn try_from_env(
        key: impl Into<String>,
        value: &str,
    ) -> Result<Self, KvAssignmentError> {
        // Are we parsing the prefix?
        let mut prefix = true;
        // Is the value raw JSON?
        let mut raw = false;
        // Does the value need to be merged?
        let mut merge = false;

        let mut chars = value.chars().peekable();
        let mut value = String::new();
        while let Some(c) = chars.next() {
            if prefix && c == '\\' && chars.peek() == Some(&':') {
                prefix = false;
                chars.next();
                value.push(':');
            } else if prefix && c == '\\' && chars.peek() == Some(&'+') {
                prefix = false;
                chars.next();
                value.push('+');
            } else if prefix && !raw && c == ':' {
                raw = true;
            } else if prefix && !merge && c == '+' {
                merge = true;
            } else {
                prefix = false;
                value.push(c);
            }
        }

        let key: String = key.into();
        Ok(Self {
            key: KvKey {
                path: key.clone(),
                delim: KeyDelim::Underscore,
                full_path: key.clone(),
                consumed: vec![],
            },
            value: if raw {
                let json = from_str(&value).map_err(|err| KvAssignmentError::new(key, err))?;
                KvValue::Json(json)
            } else {
                KvValue::String(value.clone())
            },
            strategy: if merge {
                Strategy::Merge
            } else {
                Strategy::Set
            },
            source: KeySource::Written,
        })
    }

    /// Parse an assignment from a CLI argument.
    ///
    /// The argument is expected to be in the format `KEY[+:]=VALUE`, where
    /// `KEY` is the key to set, and `VALUE` is the value to set it to.
    ///
    /// To assign a JSON value, use the `:` prefix:
    ///
    /// ```shell,ignore
    /// $ jp --cfg 'foo:={"bar":"baz"}'
    /// ```
    ///
    /// To merge a value, use the `+` prefix:
    ///
    /// ```shell,ignore
    /// $ jp --cfg 'foo=foo'
    /// $ jp --cfg 'foo+=bar,baz'
    /// ```
    pub(super) fn try_from_cli(
        key: impl AsRef<str>,
        value: &str,
    ) -> Result<Self, KvAssignmentError> {
        // Is the value raw JSON?
        let mut raw = false;
        // Does the value need to be merged?
        let mut merge = false;

        let mut key = key
            .as_ref()
            .chars()
            .rev()
            .skip_while(|&c| {
                if !raw && c == ':' {
                    raw = true;
                    true
                } else if !merge && c == '+' {
                    merge = true;
                    true
                } else {
                    false
                }
            })
            .collect::<Vec<_>>();

        key.reverse();

        let key: String = key.into_iter().collect();
        let key = KvKey {
            path: key.clone(),
            delim: KeyDelim::Dot,
            full_path: key,
            consumed: vec![],
        };
        Ok(Self {
            key: key.clone(),
            value: if raw {
                KvValue::Json(serde_json::from_str(value).map_err(|err| kv_error(&key, err))?)
            } else {
                KvValue::String(value.to_string())
            },
            strategy: if merge {
                Strategy::Merge
            } else {
                Strategy::Set
            },
            source: KeySource::Written,
        })
    }

    /// Returns `true` if the value is JSON `null`.
    pub(crate) const fn is_json_null(&self) -> bool {
        matches!(&self.value, KvValue::Json(Value::Null))
    }

    /// Returns `true` if `null` here clears a whole collection.
    ///
    /// A match arm reaches its field either by consuming the key segment
    /// (leaving nothing) or by matching the whole key literally (leaving the
    /// field's own name); both mean the value names the collection itself.
    /// An index means it names one element, which clearing does not handle.
    fn clears_collection(&self) -> bool {
        self.is_json_null() && !self.key.starts_with_index()
    }

    /// Returns `true` if the value is a JSON object.
    ///
    /// Only the JSON forms (`key:={…}`, `key:+={…}`) can be objects; a plain
    /// `key=…` value is a string, whatever it contains.
    pub(crate) const fn is_json_object(&self) -> bool {
        matches!(&self.value, KvValue::Json(Value::Object(_)))
    }

    /// Try to parse the value as whatever `T` deserializes from.
    ///
    /// The bare form (`key=value`) arrives as a string, so a type that
    /// deserializes from a string accepts both spellings, and a type that needs
    /// a list or an object needs the JSON form (`key:=[…]`).
    ///
    /// A `null` clears the field, which also means a field assigned this way
    /// cannot be set to JSON `null`.
    ///
    /// A key in the value that `T` has no field for is recorded in `unknown`.
    pub(crate) fn try_some_value<T: DeserializeOwned + Schematic>(
        self,
        unknown: &mut UnknownKeys,
    ) -> Result<Option<T>, KvAssignmentError> {
        if self.is_json_null() {
            return Ok(None);
        }

        let Self { key, value, .. } = self;
        let value = value.into_value();

        record_unknown_keys::<T>(&key, &value, unknown);
        serde_json::from_value(value)
            .map(Some)
            .map_err(|err| kv_error(&key, err))
    }

    /// Try to parse the value as a JSON object.
    ///
    /// A key in the object that `T` has no field for is recorded in `unknown`.
    pub(crate) fn try_object<T: DeserializeOwned + Schematic>(
        self,
        unknown: &mut UnknownKeys,
    ) -> Result<T, KvAssignmentError> {
        let Self { key, value, .. } = self;

        match value {
            KvValue::Json(v @ Value::Object(_)) => object_from_value(&key, v, unknown),
            _ => type_error(&key, &value, &["object"]),
        }
    }

    /// Merge a JSON object value into a target, assigning each top-level key
    /// individually.
    ///
    /// Unlike [`try_object`], which deserializes the JSON into a fresh value
    /// (replacing whatever was there), this iterates the object's keys and
    /// calls [`AssignKeyValue::assign`] for each one.
    /// Fields already present in `target` that are *not* mentioned in the JSON
    /// object are left untouched.
    ///
    /// This is the right semantic for partial-config overrides where the caller
    /// only wants to change specific fields (e.g. `enable` and `run`) without
    /// wiping out fields loaded from earlier config layers (e.g. `source`).
    ///
    /// [`try_object`]: Self::try_object
    pub(crate) fn try_merge_object<T: AssignKeyValue + Default>(
        self,
        target: &mut T,
        unknown: &mut UnknownKeys,
    ) -> AssignResult {
        // `null` on a block clears every field in it. Assigning the default
        // rather than walking the fields keeps this working for a block whose
        // own `assign` reaches its fields by a name the block does not carry.
        if self.is_json_null() {
            *target = T::default();
            return Ok(());
        }

        let Self {
            key,
            value,
            strategy,
            ..
        } = self;

        let KvValue::Json(Value::Object(obj)) = value else {
            return type_error(&key, &value, &["object"]).map_err(Into::into);
        };

        for (k, v) in obj {
            let full_path = if key.full_path.is_empty() {
                k.clone()
            } else {
                format!("{}{}{k}", key.full_path, key.delim.as_str())
            };

            target.assign(
                Self {
                    key: KvKey {
                        consumed: key.location(),
                        path: k,
                        delim: key.delim,
                        full_path,
                    },
                    value: KvValue::Json(v),
                    strategy,
                    source: KeySource::Spelled,
                },
                unknown,
            )?;
        }

        Ok(())
    }

    /// Try to parse the value as a JSON object or use [`FromStr`].
    ///
    /// A key in the object that `T` has no field for is recorded in `unknown`.
    pub(crate) fn try_object_or_from_str<T, E>(
        self,
        unknown: &mut UnknownKeys,
    ) -> Result<T, KvAssignmentError>
    where
        T: DeserializeOwned + Schematic + FromStr<Err = E>,
        E: Into<BoxedError>,
    {
        let Self { key, value, .. } = self;

        match value {
            KvValue::Json(v @ Value::Object(_)) => object_from_value(&key, v, unknown),
            KvValue::Json(Value::String(s)) | KvValue::String(s) => T::from_str(&s)
                .map_err(Into::into)
                .or_else(|err| assignment_error(&key, Value::String(s), err)),

            KvValue::Json(_) => type_error(&key, &value, &["object", "string"]),
        }
    }

    /// Convenience method for [`Self::try_object_or_from_str`] that wraps the
    /// `Ok` value into `Some`.
    pub(crate) fn try_some_object_or_from_str<T, E>(
        self,
        unknown: &mut UnknownKeys,
    ) -> Result<Option<T>, KvAssignmentError>
    where
        T: DeserializeOwned + Schematic + FromStr<Err = E>,
        E: Into<BoxedError>,
    {
        if self.is_json_null() {
            return Ok(None);
        }
        self.try_object_or_from_str(unknown).map(Some)
    }

    /// Like [`Self::try_object_or_from_str`], but also accepts JSON booleans
    /// via [`From<bool>`].
    ///
    /// Used for fields like `enable` that accept a bool shorthand, a string, or
    /// a `{ ... }` table.
    ///
    /// A key in the table that `T` has no field for is recorded in `unknown`.
    pub(crate) fn try_object_bool_or_from_str<T, E>(
        self,
        unknown: &mut UnknownKeys,
    ) -> Result<T, KvAssignmentError>
    where
        T: DeserializeOwned + Schematic + From<bool> + FromStr<Err = E>,
        E: Into<BoxedError>,
    {
        let Self { key, value, .. } = self;

        match value {
            KvValue::Json(v @ Value::Object(_)) => object_from_value(&key, v, unknown),
            KvValue::Json(Value::Bool(b)) => Ok(T::from(b)),
            KvValue::Json(Value::String(s)) | KvValue::String(s) => T::from_str(&s)
                .map_err(Into::into)
                .or_else(|err| assignment_error(&key, Value::String(s), err)),
            KvValue::Json(_) => type_error(&key, &value, &["object", "bool", "string"]),
        }
    }

    /// Convenience method for [`Self::try_object_bool_or_from_str`] that wraps
    /// the `Ok` value into `Some`.
    pub(crate) fn try_some_object_bool_or_from_str<T, E>(
        self,
        unknown: &mut UnknownKeys,
    ) -> Result<Option<T>, KvAssignmentError>
    where
        T: DeserializeOwned + Schematic + From<bool> + FromStr<Err = E>,
        E: Into<BoxedError>,
    {
        if self.is_json_null() {
            return Ok(None);
        }
        self.try_object_bool_or_from_str(unknown).map(Some)
    }

    /// Try to parse the value using [`FromStr`].
    pub(crate) fn try_from_str<T, E>(self) -> Result<T, KvAssignmentError>
    where
        T: FromStr<Err = E>,
        E: Into<BoxedError>,
    {
        let Self { key, value, .. } = self;

        match value {
            KvValue::Json(Value::String(s)) | KvValue::String(s) => T::from_str(&s)
                .map_err(Into::into)
                .or_else(|err| assignment_error(&key, Value::String(s), err)),
            KvValue::Json(_) => type_error(&key, &value, &["string"]),
        }
    }

    /// Convenience method for [`Self::try_from_str`] that wraps the `Ok` value
    /// into `Some`.
    pub(crate) fn try_some_from_str<T, E>(self) -> Result<Option<T>, KvAssignmentError>
    where
        T: FromStr<Err = E>,
        E: Into<BoxedError>,
    {
        if self.is_json_null() {
            return Ok(None);
        }
        self.try_from_str().map(Some)
    }

    /// Like [`Self::try_from_str`], but also accepts JSON numbers by converting
    /// them to their string representation first.
    ///
    /// Useful for types like [`Color`] that accept both `236` (integer) and
    /// `"#504945"` (string).
    ///
    /// [`Color`]: crate::types::color::Color
    pub(crate) fn try_number_or_from_str<T, E>(self) -> Result<T, KvAssignmentError>
    where
        T: FromStr<Err = E>,
        E: Into<BoxedError>,
    {
        let Self { key, value, .. } = self;

        match value {
            KvValue::Json(Value::Number(n)) => {
                let s = n.to_string();
                T::from_str(&s)
                    .map_err(Into::into)
                    .or_else(|err| assignment_error(&key, Value::String(s), err))
            }
            KvValue::Json(Value::String(s)) | KvValue::String(s) => T::from_str(&s)
                .map_err(Into::into)
                .or_else(|err| assignment_error(&key, Value::String(s), err)),
            KvValue::Json(_) => type_error(&key, &value, &["number", "string"]),
        }
    }

    /// Convenience method for [`Self::try_number_or_from_str`] that wraps the
    /// `Ok` value into `Some`.
    pub(crate) fn try_some_number_or_from_str<T, E>(self) -> Result<Option<T>, KvAssignmentError>
    where
        T: FromStr<Err = E>,
        E: Into<BoxedError>,
    {
        if self.is_json_null() {
            return Ok(None);
        }
        self.try_number_or_from_str().map(Some)
    }

    /// Try to parse the value as a whole number of `unit`, from an integer or a
    /// duration string such as `"24h"`.
    ///
    /// A JSON `null` produces `None`.
    pub(crate) fn try_some_duration<T>(
        self,
        unit: DurationUnit,
    ) -> Result<Option<T>, KvAssignmentError>
    where
        T: TryFrom<u64>,
    {
        if self.is_json_null() {
            return Ok(None);
        }

        let Self { key, value, .. } = self;
        let text = match value {
            KvValue::Json(Value::Number(n)) => n.to_string(),
            KvValue::Json(Value::String(s)) | KvValue::String(s) => s,
            KvValue::Json(_) => return type_error(&key, &value, &["number", "string"]),
        };

        unit.parse(&text)
            .map(Some)
            .or_else(|err| assignment_error(&key, Value::String(text), err.into()))
    }

    /// Try to parse the value as a string.
    pub(crate) fn try_string(self) -> Result<String, KvAssignmentError> {
        let Self { key, value, .. } = self;

        match value {
            KvValue::Json(Value::String(v)) | KvValue::String(v) => Ok(v),
            KvValue::Json(_) => type_error(&key, &value, &["string"]),
        }
    }

    /// Convenience method for [`Self::try_string`] that wraps the `Ok` value
    /// into `Some`.
    pub(crate) fn try_some_string(self) -> Result<Option<String>, KvAssignmentError> {
        if self.is_json_null() {
            return Ok(None);
        }
        self.try_string().map(Some)
    }

    /// Try to parse the value as a boolean.
    pub(crate) fn try_bool(self) -> Result<bool, KvAssignmentError> {
        let Self { key, value, .. } = self;

        match value {
            KvValue::Json(Value::Bool(v)) => Ok(v),
            KvValue::Json(_) => type_error(&key, &value, &["bool", "string"]),
            KvValue::String(v) => Ok(v
                .parse()
                .map_err(|err| KvAssignmentError::new(key.full_path.clone(), err))?),
        }
    }

    /// Convenience method for [`Self::try_bool`] that wraps the `Ok` value into
    /// `Some`.
    pub(crate) fn try_some_bool(self) -> Result<Option<bool>, KvAssignmentError> {
        if self.is_json_null() {
            return Ok(None);
        }
        self.try_bool().map(Some)
    }

    /// Try to parse the value as a boolean via [`From<bool>`], or as a string
    /// via [`FromStr`].
    pub(crate) fn try_bool_or_from_str<T, E>(self) -> Result<T, KvAssignmentError>
    where
        T: From<bool> + FromStr<Err = E>,
        E: Into<BoxedError>,
    {
        let Self { key, value, .. } = self;

        match value {
            KvValue::Json(Value::Bool(v)) => Ok(T::from(v)),
            KvValue::Json(Value::String(s)) | KvValue::String(s) => T::from_str(&s)
                .map_err(Into::into)
                .or_else(|err| assignment_error(&key, Value::String(s), err)),
            KvValue::Json(_) => type_error(&key, &value, &["bool", "string"]),
        }
    }

    /// Convenience method for [`Self::try_bool_or_from_str`] that wraps the
    /// `Ok` value into `Some`.
    pub(crate) fn try_some_bool_or_from_str<T, E>(self) -> Result<Option<T>, KvAssignmentError>
    where
        T: From<bool> + FromStr<Err = E>,
        E: Into<BoxedError>,
    {
        if self.is_json_null() {
            return Ok(None);
        }
        self.try_bool_or_from_str().map(Some)
    }

    /// Try to parse the value as a boolean via [`From<bool>`], or as a JSON
    /// number or string via [`FromStr`].
    ///
    /// For a type whose accepted values span all three, such as a byte ceiling
    /// that also reads `false` as "no ceiling".
    /// Without the bool arm such a value parses from `KEY=false` (which arrives
    /// as a string) but not from `KEY:=false`, making an advertised spelling
    /// depend on assignment syntax.
    pub(crate) fn try_bool_number_or_from_str<T, E>(self) -> Result<T, KvAssignmentError>
    where
        T: From<bool> + FromStr<Err = E>,
        E: Into<BoxedError>,
    {
        let Self { key, value, .. } = self;

        match value {
            KvValue::Json(Value::Bool(v)) => Ok(T::from(v)),
            KvValue::Json(Value::Number(n)) => {
                let s = n.to_string();
                T::from_str(&s)
                    .map_err(Into::into)
                    .or_else(|err| assignment_error(&key, Value::String(s), err))
            }
            KvValue::Json(Value::String(s)) | KvValue::String(s) => T::from_str(&s)
                .map_err(Into::into)
                .or_else(|err| assignment_error(&key, Value::String(s), err)),
            KvValue::Json(_) => type_error(&key, &value, &["bool", "number", "string"]),
        }
    }

    /// Convenience method for [`Self::try_bool_number_or_from_str`] that wraps
    /// the `Ok` value into `Some`.
    pub(crate) fn try_some_bool_number_or_from_str<T, E>(
        self,
    ) -> Result<Option<T>, KvAssignmentError>
    where
        T: From<bool> + FromStr<Err = E>,
        E: Into<BoxedError>,
    {
        if self.is_json_null() {
            return Ok(None);
        }
        self.try_bool_number_or_from_str().map(Some)
    }

    /// Try to parse the value as an unsigned 32-bit integer.
    pub(crate) fn try_u32(self) -> Result<u32, KvAssignmentError> {
        let Self { key, value, .. } = self;

        match value {
            #[expect(clippy::cast_possible_truncation)]
            KvValue::Json(Value::Number(v)) if v.is_u64() => Ok(v.as_u64().expect("is u64") as u32),
            KvValue::Json(_) => type_error(&key, &value, &["number", "string"]),
            KvValue::String(v) => Ok(v
                .parse()
                .map_err(|err| KvAssignmentError::new(key.full_path.clone(), err))?),
        }
    }

    /// Convenience method for [`Self::try_u32`] that wraps the `Ok` value into
    /// `Some`.
    pub(crate) fn try_some_u32(self) -> Result<Option<u32>, KvAssignmentError> {
        if self.is_json_null() {
            return Ok(None);
        }
        self.try_u32().map(Some)
    }

    /// Try to parse the value as a 32-bit floating point number.
    ///
    /// Any JSON number is accepted, so `1` sets `1.0`, as it does in a config
    /// file.
    pub(crate) fn try_f32(self) -> Result<f32, KvAssignmentError> {
        let Self { key, value, .. } = self;

        match value {
            #[expect(clippy::cast_possible_truncation)]
            KvValue::Json(Value::Number(v)) if v.as_f64().is_some() => {
                Ok(v.as_f64().expect("is a number") as f32)
            }
            KvValue::Json(_) => type_error(&key, &value, &["float", "string"]),
            KvValue::String(v) => Ok(v
                .parse()
                .map_err(|err| KvAssignmentError::new(key.full_path.clone(), err))?),
        }
    }

    /// Convenience method for [`Self::try_f32`] that wraps the `Ok` value into
    /// `Some`.
    pub(crate) fn try_some_f32(self) -> Result<Option<f32>, KvAssignmentError> {
        if self.is_json_null() {
            return Ok(None);
        }
        self.try_f32().map(Some)
    }

    /// Try to parse the value as a signed 32-bit integer.
    pub(crate) fn try_i32(self) -> Result<i32, KvAssignmentError> {
        let Self { key, value, .. } = self;

        match value {
            #[expect(clippy::cast_possible_truncation)]
            KvValue::Json(Value::Number(v)) if v.is_i64() => Ok(v.as_i64().expect("is i64") as i32),
            KvValue::Json(_) => type_error(&key, &value, &["number", "string"]),
            KvValue::String(v) => Ok(v
                .parse()
                .map_err(|err| KvAssignmentError::new(key.full_path.clone(), err))?),
        }
    }

    /// Convenience method for [`Self::try_i32`] that wraps the `Ok` value into
    /// `Some`.
    pub(crate) fn try_some_i32(self) -> Result<Option<i32>, KvAssignmentError> {
        if self.is_json_null() {
            return Ok(None);
        }
        self.try_i32().map(Some)
    }

    /// Try to parse the value as a list, and set or merge the elements.
    ///
    /// Three shapes reach the list: a JSON array is taken element-wise, a JSON
    /// string is one element, and a bare string is split on commas, with each
    /// element trimmed.
    /// An empty element is an error; a value that is empty in its entirety
    /// names no elements at all.
    /// The comma shorthand is confined to the bare form, so `key:="a,b"` names
    /// one element and `key=a,b` names two.
    pub(crate) fn try_vec<T>(
        mut self,
        vec: &mut Vec<T>,
        mut parser: impl FnMut(Self) -> Result<T, BoxedError>,
    ) -> Result<(), KvAssignmentError> {
        if self.clears_collection() {
            vec.clear();
            return Ok(());
        }

        // If the key is an index into the array, assign the value to the
        // element, if it exists.
        if let Some(i) = self.key.trim_index() {
            match vec.get_mut(i) {
                Some(item) => {
                    let mut kv = self.clone();
                    let k = if kv.key.is_empty() {
                        i.to_string()
                    } else {
                        format!("{i}{}", kv.key.delim.as_str())
                    };
                    kv.key.path.insert_str(0, &k);

                    *item = parser(self.clone())
                        .or_else(|err| assignment_error(&self.key, self.value.into_value(), err))?;

                    return Ok(());
                }
                None => return vec_missing_index_error(&self.key, i, vec.len()),
            }
        }

        // The next key segment must either be an index into the array (handled
        // above), or no segment at all (handled below). A regular segment means
        // the key expects a JSON object, which is not an array.
        if !self.key.is_empty() {
            return type_error(&self.key, &self.value, &["array"]);
        }

        let merge = self.is_merge();
        let v = match self.value.clone() {
            KvValue::Json(Value::Array(v)) => v
                .into_iter()
                .enumerate()
                .map(|(i, v)| {
                    let mut kv = self.clone();
                    kv.key.path = i.to_string();
                    kv.value = KvValue::Json(v.clone());

                    parser(kv).or_else(|err| assignment_error(&self.key, v, err))
                })
                .collect::<Result<Vec<_>, _>>()?,
            // A JSON string is one value. The comma shorthand belongs to the
            // bare form, where there is no other way to name a list; the JSON
            // form already says what the value is.
            KvValue::Json(Value::String(s)) => {
                let mut kv = self.clone();
                "0".clone_into(&mut kv.key.path);
                kv.value = KvValue::Json(Value::String(s.clone()));

                vec![parser(kv).or_else(|err| assignment_error(&self.key, Value::String(s), err))?]
            }
            KvValue::String(s) => try_parse_vec(&self.key, &s, |i, s| {
                let mut kv = self.clone();
                kv.key.path = i.to_string();
                kv.value = KvValue::String(s.into());

                parser(kv)
                    .or_else(|err| assignment_error(&self.key, Value::String(s.to_owned()), err))
            })?,
            KvValue::Json(_) => type_error(&self.key, &self.value, &["string", "array"])?,
        };

        if merge {
            vec.extend(v);
        } else {
            *vec = v;
        }

        Ok(())
    }

    /// Convenience method for [`Self::try_vec`] that takes an optional target.
    ///
    /// A `null` value clears the field to `None` rather than to an empty list;
    /// the two merge differently.
    pub(crate) fn try_some_vec<T>(
        self,
        vec: &mut Option<Vec<T>>,
        parser: impl Fn(Self) -> Result<T, BoxedError>,
    ) -> Result<(), KvAssignmentError> {
        if self.clears_collection() {
            *vec = None;
            return Ok(());
        }

        self.try_vec(vec.get_or_insert_default(), parser)
    }

    /// Specialized version of [`Self::try_vec`] for parsing a JSON array of
    /// strings.
    pub(crate) fn try_vec_of_strings<T>(self, vec: &mut Vec<T>) -> Result<(), KvAssignmentError>
    where
        T: From<String>,
    {
        let parser = |kv: Self| match kv.value.clone().into_value() {
            Value::String(v) => Ok(v.into()),
            _ => type_error(kv.key(), &kv.value, &["string"]).map_err(Into::into),
        };

        self.try_vec(vec, parser)
    }

    /// Convenience method for [`Self::try_vec_of_strings`] that wraps the `Ok`
    /// value into `Some`.
    pub(crate) fn try_some_vec_of_strings<T>(
        self,
        vec: &mut Option<Vec<T>>,
    ) -> Result<(), KvAssignmentError>
    where
        T: From<String>,
    {
        // An absent list and an empty one merge differently: `None` lets a later
        // layer's value land verbatim, `Some([])` still runs the field's merge
        // strategy against it.
        if self.clears_collection() {
            *vec = None;
            return Ok(());
        }

        self.try_vec_of_strings(vec.get_or_insert_default())
    }

    /// Assign to a [`MergeableVec`] field.
    ///
    /// Accepts either a list value (JSON array, comma-separated string, or
    /// indexed element) or a `{ value, strategy }` JSON object.
    ///
    /// When given a `{ value, strategy }` object, `:=` written directly on the
    /// field's key replaces the [`MergeableVec`]; `:+=` or an object expanded
    /// from an enclosing JSON object merges into the existing list via `merge`.
    /// Appends (`+=`, `:+=`) and indexed edits modify the elements while
    /// preserving the existing wrapper's merge strategy.
    /// Appending to an unset list records `strategy = "append"`, so it appends
    /// to the list in lower layers when merged.
    ///
    /// A key of the `{ value, strategy }` object that the wrapper has no field
    /// for is recorded in `unknown`.
    pub(crate) fn try_some_mergeable_vec<T>(
        self,
        vec: &mut Option<MergeableVec<T>>,
        parser: impl FnMut(Self) -> Result<T, BoxedError>,
        merge: impl Fn(MergeableVec<T>, MergeableVec<T>, &()) -> MergeResult<MergeableVec<T>>,
        unknown: &mut UnknownKeys,
    ) -> Result<(), KvAssignmentError>
    where
        T: Clone + DeserializeOwned + Schematic,
    {
        // An absent list and an empty one merge differently: `None` lets a
        // later layer's value land verbatim, `Some([])` still runs the field's
        // merge strategy against it.
        if self.clears_collection() {
            *vec = None;
            return Ok(());
        }

        // An object declares a strategy alongside the value, so it is parsed as
        // the wrapper rather than element by element.
        if self.key.is_empty()
            && let KvValue::Json(value @ Value::Object(_)) = self.value.clone()
        {
            record_unknown_keys::<MergeableVec<T>>(&self.key, &value, unknown);
            return self.assign_merged_vec(vec, value, merge);
        }

        // Appending to an unset list records `strategy = "append"` so it
        // appends to lower layers when merged, rather than falling back to the
        // field's default strategy.
        // Appending an empty list leaves the field unset: an empty list with
        // `strategy = "append"` would still run an appending merge and
        // deduplicate lower layers.
        if self.is_merge() && self.key.is_empty() && vec.is_none() {
            let mut elements = Vec::new();
            self.try_vec(&mut elements, parser)?;
            if elements.is_empty() {
                return Ok(());
            }

            *vec = Some(MergeableVec::Merged(MergedVec {
                value: elements,
                strategy: Some(MergedVecStrategy::Append),
                dedup: None,
                discard_when_merged: false,
            }));
            return Ok(());
        }

        // Appends and indexed edits change the value, not its layering policy.
        if self.is_merge() || !self.key.is_empty() {
            return self.try_vec(vec.get_or_insert_default(), parser);
        }

        let mut elements = Vec::new();
        self.try_vec(&mut elements, parser)?;
        *vec = Some(elements.into());

        Ok(())
    }

    /// Assign a `{ value, strategy }` object to a [`MergeableVec`] field.
    ///
    /// `:=` written directly on the field's key replaces the list; any other
    /// assignment merges the object into the existing list via `merge`.
    fn assign_merged_vec<T>(
        self,
        vec: &mut Option<MergeableVec<T>>,
        object: Value,
        merge: impl Fn(MergeableVec<T>, MergeableVec<T>, &()) -> MergeResult<MergeableVec<T>>,
    ) -> Result<(), KvAssignmentError>
    where
        T: Clone + DeserializeOwned,
    {
        let next = serde_json::from_value(object).map_err(|error| kv_error(&self.key, error))?;

        *vec = if !self.replaces_collection()
            && let Some(prev) = vec.as_ref()
        {
            merge(prev.clone(), next, &()).or_else(|error| {
                assignment_error(&self.key, self.value.clone().into_value(), error.into())
            })?
        } else {
            Some(next)
        };

        Ok(())
    }

    /// Convenience method for [`Self::try_some_mergeable_vec`] whose elements
    /// are built from strings.
    pub(crate) fn try_some_mergeable_strings<T>(
        self,
        vec: &mut Option<MergeableVec<T>>,
        merge: impl Fn(MergeableVec<T>, MergeableVec<T>, &()) -> MergeResult<MergeableVec<T>>,
        unknown: &mut UnknownKeys,
    ) -> Result<(), KvAssignmentError>
    where
        T: Clone + From<String> + DeserializeOwned + Schematic,
    {
        let parser = |kv: Self| match kv.value.clone().into_value() {
            Value::String(v) => Ok(v.into()),
            _ => type_error(kv.key(), &kv.value, &["string"]).map_err(Into::into),
        };

        self.try_some_mergeable_vec(vec, parser, merge, unknown)
    }

    /// Try to parse the value as a JSON array of partial configs, and set or
    /// merge the elements.
    ///
    /// An object element is assigned one top-level key at a time, the way
    /// [`Self::try_merge_object`] assigns a block, so each field receives its
    /// value whole: a nested config gets its block as one object, and so does a
    /// field that takes a table as its value.
    ///
    /// A key of an element that the element's type has no field for is recorded
    /// in `unknown`.
    pub(crate) fn try_vec_of_nested<T>(
        mut self,
        vec: &mut Vec<T>,
        unknown: &mut UnknownKeys,
    ) -> Result<(), KvAssignmentError>
    where
        T: PartialConfig + AssignKeyValue + FromStr<Err = BoxedError>,
    {
        // If the key is an index into the array, assign the value to the
        // element, if it exists.
        if let Some(i) = self.key.trim_index() {
            match vec.get_mut(i) {
                // If we have an index into the array, and no more key elements
                // follow, we need to replace the value at the index with the
                // value from the assignment.
                Some(item) if self.key.is_empty() => {
                    match self.value.clone() {
                        KvValue::Json(Value::Object(obj)) => {
                            for (k, v) in obj {
                                let mut kv = self.clone();
                                kv.source = KeySource::Spelled;
                                kv.key.full_path = [self.key.full_path.as_str(), k.as_str()]
                                    .join(kv.key.delim.as_str());
                                kv.key.path = k;
                                kv.value = KvValue::Json(v.clone());

                                item.assign(kv, unknown)
                                    .or_else(|err| assignment_error(&self.key, v, err))?;
                            }
                        }
                        KvValue::Json(Value::String(s)) | KvValue::String(s) => {
                            *item = T::from_str(&s).or_else(|err| {
                                assignment_error(&self.key, Value::String(s), err)
                            })?;
                        }
                        KvValue::Json(_) => {
                            return type_error(&self.key, &self.value, &["string", "object"])?;
                        }
                    }

                    return Ok(());
                }
                // If we have an index into the array, and more key elements
                // follow, we delegate the assignment to the value at the index.
                Some(v) => {
                    return v
                        .assign(self.clone(), unknown)
                        .or_else(|err| assignment_error(&self.key, self.value.into_value(), err));
                }
                None => return vec_missing_index_error(&self.key, i, vec.len()),
            }
        }

        // Use try_vec for the main logic
        self.try_vec(vec, |kv| -> Result<T, BoxedError> {
            match kv.value.clone() {
                KvValue::Json(Value::Object(obj)) => {
                    let mut item = T::default();
                    for (k, v) in obj {
                        let mut nested_kv = kv.clone();
                        nested_kv.source = KeySource::Spelled;
                        nested_kv.key.full_path =
                            [kv.key.full_path.as_str(), k.as_str()].join(kv.key.delim.as_str());
                        // The element's own key holds its index in the list.
                        nested_kv.key.consumed = kv.key.location();
                        nested_kv.key.path = k;
                        nested_kv.value = KvValue::Json(v.clone());

                        item.assign(nested_kv, unknown)
                            .or_else(|err| assignment_error(&kv.key, v, err))?;
                    }
                    Ok(item)
                }
                KvValue::Json(Value::String(s)) | KvValue::String(s) => T::from_str(&s),
                KvValue::Json(_) => {
                    type_error(&kv.key, &kv.value, &["string", "object"]).map_err(Into::into)
                }
            }
        })
    }

    /// Convenience method for [`Self::try_vec_of_nested`] that wraps the `Ok`
    /// value into `Some`.
    #[allow(clippy::allow_attributes, dead_code)]
    pub(crate) fn try_some_vec_of_nested<T>(
        self,
        vec: &mut Option<Vec<T>>,
        unknown: &mut UnknownKeys,
    ) -> Result<(), KvAssignmentError>
    where
        T: PartialConfig + AssignKeyValue + FromStr<Err = BoxedError>,
    {
        self.try_vec_of_nested(vec.get_or_insert_default(), unknown)
    }
}

/// Try to parse a comma-separated list of values, using the given parser.
///
/// Space around a value is ignored.
/// An empty value between commas is an error; to name a value that contains a
/// comma, use the JSON form of the assignment.
fn try_parse_vec<'a, T, E>(
    key: &KvKey,
    s: &'a str,
    mut parser: impl FnMut(usize, &'a str) -> std::result::Result<T, E>,
) -> std::result::Result<Vec<T>, KvAssignmentError>
where
    E: Into<BoxedError>,
{
    // Nothing at all is how a list is cleared, and stays distinct from a value
    // that is missing between two commas.
    if s.trim().is_empty() {
        return Ok(vec![]);
    }

    s.split(',')
        .map(str::trim)
        .enumerate()
        .map(|(i, value)| {
            if value.is_empty() {
                return assignment_error(
                    key,
                    Value::String(s.to_owned()),
                    format!("empty value in '{s}'").into(),
                );
            }

            parser(i, value)
                .or_else(|err| assignment_error(key, Value::String(value.to_owned()), err.into()))
        })
        .collect::<std::result::Result<Vec<_>, _>>()
}

/// Create a [`KvAssignmentError`] error from a boxed error.
pub(crate) fn assignment_error<T>(
    key: &KvKey,
    value: Value,
    error: BoxedError,
) -> Result<T, KvAssignmentError> {
    match error.downcast::<KvAssignmentError>() {
        Ok(error) => Err(*error),
        Err(error) => Err(KvAssignmentError::new(
            key.full_path.clone(),
            KvAssignmentErrorKind::Parse { value, error },
        )),
    }
}

/// Create a [`KvAssignmentError`] JSON error.
fn kv_error(key: &KvKey, err: serde_json::Error) -> KvAssignmentError {
    KvAssignmentError::new(key.full_path.clone(), KvAssignmentErrorKind::Json(err))
}

/// Deserialize a JSON object assigned whole, recording each key `T` has no
/// field for.
fn object_from_value<T: DeserializeOwned + Schematic>(
    key: &KvKey,
    value: Value,
    unknown: &mut UnknownKeys,
) -> Result<T, KvAssignmentError> {
    record_unknown_keys::<T>(key, &value, unknown);
    serde_json::from_value(value).map_err(|err| kv_error(key, err))
}

/// Record each key in `value` that `T` has no field for.
///
/// A value deserialized whole never reaches a key-value arm that could report
/// the key, and `T`'s `Deserialize` ignores it.
/// Walking the value against `T`'s schema finds the keys an arm would have
/// reported.
fn record_unknown_keys<T: Schematic>(key: &KvKey, value: &Value, unknown: &mut UnknownKeys) {
    if !matches!(value, Value::Object(_) | Value::Array(_)) {
        return;
    }

    let schema = SchemaBuilder::build_root::<T>();
    let stripped = strip_unknown_fields(&mut value.clone(), &schema);

    for path in stripped.into_paths() {
        let mut location = key.location();
        location.extend(path);

        unknown.0.push(UnknownKey {
            path: location,
            unsplit_tail: false,
        });
    }
}

/// Create a [`KvAssignmentError`] type error.
pub(crate) fn type_error<T>(
    key: &KvKey,
    value: &KvValue,
    need: &[&'static str],
) -> Result<T, KvAssignmentError> {
    let value = serde_json::to_string(&value)
        .map_err(|err| KvAssignmentError::new(key.full_path.clone(), err))?;

    Err(KvAssignmentError::new(
        key.full_path.clone(),
        KvAssignmentErrorKind::Type {
            value,
            need: need.iter().map(ToString::to_string).collect(),
        },
    ))
}

/// Create a [`KvAssignmentError`] parse error.
fn vec_missing_index_error<T>(
    key: &KvKey,
    index: usize,
    elements_count: usize,
) -> Result<T, KvAssignmentError> {
    Err(KvAssignmentError::new(
        key.full_path.clone(),
        KvAssignmentErrorKind::UnknownIndex {
            index,
            elements_count,
        },
    ))
}

/// The strategy to use for setting a value in a configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Strategy {
    /// The value should be merged with the existing value, if applicable.
    Merge,

    /// The value should be set, overwriting any existing value.
    Set,
}

/// How an assignment's key was specified.
///
/// An assignment operator (`=`, `:=`, `+=`, `:+=`) applies directly only to the
/// key it is written on.
/// When a JSON object is expanded into per-key assignments, child assignments
/// keep the parent's [`Strategy`] (so leaf lists still replace on `Set` and
/// append on `Merge`), but their `KeySource` is [`Spelled`] so maps and `{
/// value, strategy }` wrappers they reach merge into existing entries instead
/// of replacing them.
///
/// [`Spelled`]: Self::Spelled
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeySource {
    /// Written directly with an operator, e.g. `plugins.command:={…}`.
    Written,

    /// Expanded from a JSON object key, or the empty root key of
    /// [`KvAssignment::root_json`].
    Spelled,
}

/// A key in a configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KvKey {
    /// The "path" of the key.
    ///
    /// We cannot split the path by its delimiter before hand, because we don't
    /// know if the delimiter is part of the segment or not.
    /// For example, for the path `foo_bar_baz`, it might be split as `["foo",
    /// "bar", "baz"]`, or `["foo_bar", "baz"]`, or `["foo", "bar_baz"]` or
    /// `["foo_bar_baz"]`.
    ///
    /// Only once the key is used in [`AssignKeyValue::assign`], we know the
    /// shape of the next segment, and can split the path by the delimiter.
    path: String,

    /// The delimiter used to separate the path elements.
    delim: KeyDelim,

    /// The original path when the [`KvKey`] type was initialized, unchanged
    /// even if `path` is mutated through e.g. [`KvKey::trim_prefix`].
    full_path: String,

    /// The segments leading from the config the pair was assigned to down to
    /// `path`: every segment trimmed off `path` so far, and for a key expanded
    /// from a JSON value, the keys and list indices leading to that value.
    consumed: Vec<String>,
}

impl AsRef<str> for KvKey {
    fn as_ref(&self) -> &str {
        self.path.as_ref()
    }
}

impl KvKey {
    /// Whether the key is empty.
    pub(crate) const fn is_empty(&self) -> bool {
        self.path.is_empty()
    }

    /// The segments leading to the value this key names.
    ///
    /// What is left of the path counts as one segment: an arm that reads a
    /// value without trimming the key has matched the whole of it as a field
    /// name.
    fn location(&self) -> Vec<String> {
        let mut location = self.consumed.clone();
        if !self.path.is_empty() {
            location.push(self.path.clone());
        }

        location
    }

    /// The [`location`] of the value under `key` in the JSON object this key
    /// names.
    ///
    /// [`location`]: Self::location
    fn location_of(&self, key: &str) -> Vec<String> {
        let mut location = self.location();
        location.push(key.to_owned());
        location
    }

    /// This key, as one no field accepts.
    fn unknown_key(&self) -> UnknownKey {
        let mut path = self.consumed.clone();

        let unsplit_tail = match self.delim {
            // A `.` always ends a segment, so the first segment left is the
            // unknown key, and the rest names keys inside it.
            KeyDelim::Dot => {
                let segment = self.path.split('.').next().unwrap_or_default();
                if !segment.is_empty() {
                    path.push(segment.to_owned());
                }

                false
            }
            KeyDelim::Underscore => {
                if !self.path.is_empty() {
                    path.push(self.path.clone());
                }

                self.path.contains('_')
            }
        };

        UnknownKey { path, unsplit_tail }
    }

    /// Trim the segment from the start of the key.
    ///
    /// For example, given the key `foo.bar.baz`, calling `trim_prefix("foo")`
    /// will result in `bar.baz`.
    ///
    /// The segment is only trimmed if it is delimited by the key delimiter at
    /// the end (in which case, the delimiter is also trimmed), or if it's the
    /// last segment of the key.
    ///
    /// Returns `true` if the key was trimmed.
    pub(crate) fn trim_prefix(&mut self, segment: &str) -> bool {
        let delimited_segment = format!("{segment}{}", self.delim.as_str());

        if !self.path.starts_with(&delimited_segment) && self.path != segment {
            return false;
        }

        let mut len = segment.len();
        if self.path.len() > len {
            len += 1;
        }

        self.path = self.path[len..].to_owned();
        self.consumed.push(segment.to_owned());
        true
    }

    /// Similar to [`KvKey::trim_prefix`], but trims *any* prefix, if one
    /// exists.
    pub(crate) fn trim_prefix_any(&mut self) -> Option<String> {
        let mut segments = self.path.split(self.delim.as_str());
        if let Some(key) = segments.next().map(str::to_owned) {
            self.path = segments.collect::<Vec<_>>().join(self.delim.as_str());
            if !key.is_empty() {
                self.consumed.push(key.clone());
            }

            return Some(key);
        }

        None
    }

    /// Whether the first segment of the key is an index into a list.
    pub(crate) fn starts_with_index(&self) -> bool {
        self.path
            .split(self.delim.as_str())
            .next()
            .is_some_and(|segment| segment.parse::<usize>().is_ok())
    }

    /// Similar to [`KvKey::trim_prefix`], but only trims the first segment if
    /// it is an integer, pointing into a list.
    /// Returns the index if it was trimmed, or `None` if it was not.
    pub(crate) fn trim_index(&mut self) -> Option<usize> {
        let mut segments = self.path.split(self.delim.as_str());
        if let Some(index) = segments.next().and_then(|v| v.parse::<usize>().ok()) {
            self.path = segments.collect::<Vec<_>>().join(self.delim.as_str());
            self.consumed.push(index.to_string());
            return Some(index);
        }

        None
    }
}

/// The delimiter used to separate the path elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyDelim {
    /// Dot-delimited key, e.g. `foo.bar`.
    Dot,

    /// Underscore-delimited key, e.g. `foo_bar`.
    Underscore,
}

impl KeyDelim {
    /// Return the delimiter as a static string.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Dot => ".",
            Self::Underscore => "_",
        }
    }
}

/// A value to set in a configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub(crate) enum KvValue {
    /// A raw JSON value.
    Json(Value),

    /// A string value.
    String(String),
}

impl KvValue {
    /// Convert the value into a JSON [`Value`].
    pub(crate) fn into_value(self) -> Value {
        match self {
            Self::Json(v) => v,
            Self::String(v) => Value::String(v),
        }
    }
}

/// Record the key of `kv` as one no field accepts.
///
/// What is left of the key is the unknown part: the segments before it were
/// each accepted by a field on the way down.
///
/// Always `Ok`, so an [`AssignKeyValue::assign`] can return it from the arm
/// that matches no field.
#[expect(clippy::unnecessary_wraps)]
pub(crate) fn missing_key(kv: &KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
    unknown.0.push(kv.key.unknown_key());
    Ok(())
}

/// Convenience method to create an error for a key whose setting is configured
/// at `to`.
pub(crate) fn moved_key<T>(kv: &KvAssignment, to: &str) -> Result<T, BoxedError> {
    Err(
        KvAssignmentError::new(kv.key.full_path.clone(), KvAssignmentErrorKind::Moved {
            to: to.to_owned(),
        })
        .into(),
    )
}

/// Convenience method to create an error for a key that only a config file can
/// set.
pub(crate) fn file_only_key<T>(kv: &KvAssignment) -> Result<T, BoxedError> {
    Err(KvAssignmentError::new(kv.key.full_path.clone(), KvAssignmentErrorKind::FileOnly).into())
}

/// Assign `kv` to a shorthand value by promoting it to the full form
/// `promoted`.
///
/// For most types `promoted` is the empty full form, replacing the shorthand
/// just as a table in a later config file would.
///
/// The value is only promoted if the assignment modifies `promoted`.
/// Unrecognized keys are recorded in `unknown` and leave the shorthand
/// unchanged.
///
/// Returns `Some(full)` if the value should switch to the full form, or `None`
/// to keep the shorthand.
///
/// # Errors
///
/// Returns any error produced while assigning `kv` to `promoted`.
pub(crate) fn assign_switching_form<T>(
    promoted: &T,
    kv: KvAssignment,
    unknown: &mut UnknownKeys,
) -> Result<Option<T>, BoxedError>
where
    T: AssignKeyValue + Clone + PartialEq,
{
    let mut full = promoted.clone();
    full.assign(kv, unknown)?;

    Ok((full != *promoted).then_some(full))
}

#[cfg(test)]
#[path = "assignment_tests.rs"]
mod tests;
