//! Backward-compatible deserialization for [`PartialAppConfig`].
//!
//! When the [`AppConfig`] schema evolves (fields added, removed, or renamed),
//! old conversation data may reference fields that no longer exist.
//! A config type that rejects unknown fields fails to deserialize such data
//! entirely, and the ones that ignore them would do so without a trace.
//!
//! Recovery happens in two passes.
//! The first is schema-aware stripping: [`strip_unknown_fields`] walks the JSON
//! value alongside the current `AppConfig` schema and removes any keys that
//! don't exist in the schema.
//! The second catches what a schema walk cannot — a field whose type changed,
//! an enum variant that was renamed, a validator that was tightened — by
//! deserializing repeatedly and dropping the field each failure names, until
//! the value parses.
//!
//! Only a value that cannot be recovered at all falls back to an empty config.
//! That is close to useless as a recovery: `assistant.model.id.provider` and
//! `conversation.tools.'*'.run` are required and have no default, so an empty
//! config cannot be finalized and the conversation still fails to load.
//! Both passes exist to keep that last resort from being reached.

use std::sync::LazyLock;

use jp_config::{AppConfig, PartialAppConfig, Schema, strip::strip_unknown_fields};
use serde_json::{Value, json};
use serde_path_to_error::{Path as ErrorPath, Segment};
use tracing::warn;

/// Cached [`AppConfig`] schema reused across [`deserialize_partial_config`]
/// calls.
static SCHEMA: LazyLock<Schema> = LazyLock::new(AppConfig::schema);

/// Renamed config keys paired with their replacement dotted paths.
///
/// Stored configs can still reference an old key as a field value or as an
/// `unsets` path in a config delta.
/// [`deserialize_partial_config`] moves stored values and
/// [`current_unset_path`] rewrites cleared paths so replayed conversations
/// preserve their settings.
const RENAMED_KEYS: &[(&str, &str)] = &[
    (
        "plugins.shutdown_timeout_secs",
        "plugins.command.*.shutdown_timeout_secs",
    ),
    (
        "style.inline_code.background",
        "style.markdown.elements.inline_code.bg",
    ),
];

/// Deserialize a [`PartialAppConfig`] from a raw JSON value, tolerating schema
/// changes.
///
/// 1. Moves values stored under removed keys to the keys that replaced them,
///    then strips unknown fields using the current [`AppConfig`] schema.
/// 2. Repairs field values whose accepted spelling has changed.
/// 3. Deserializes, dropping each field the failure names and retrying, until
///    the value parses or nothing is left to drop.
/// 4. Falls back to [`PartialAppConfig::empty()`] only when a failure names
///    nothing droppable.
///
/// Every dropped field is reported at warn level with its path.
///
/// Used for both the base config snapshot (`base_config.json`) and config delta
/// events in the event stream.
pub fn deserialize_partial_config(mut value: Value) -> PartialAppConfig {
    // Run before `strip_unknown_fields` so the legacy keys are migrated rather
    // than stripped as unknown.
    migrate_renamed_keys(&mut value);

    let stripped = strip_unknown_fields(&mut value, &SCHEMA);
    if stripped.count() > 0 {
        warn!(
            count = stripped.count(),
            fields = %json!(stripped.by_parent()),
            "Stripped unknown fields from stored config.",
        );
    }

    migrate_legacy_rule_bounds(&mut value);

    // Each pass either succeeds or removes one entry from `value`, so the
    // value shrinks until it parses or has nothing left to give.
    loop {
        let error = match serde_path_to_error::deserialize::<_, PartialAppConfig>(&value) {
            Ok(config) => return config,
            Err(error) => error,
        };

        if !remove_at_path(&mut value, error.path()) {
            warn!(
                error = %error.inner(),
                "Stored config cannot be recovered, replacing with empty config.",
            );
            return PartialAppConfig::empty();
        }

        warn!(
            path = %error.path(),
            error = %error.inner(),
            "Dropped an incompatible field from the stored config.",
        );
    }
}

/// Remove the entry a deserialization failure points at.
///
/// Returns `false` when the path names nothing removable — an empty path (the
/// failure is the value itself), a path that no longer resolves, or one made
/// only of enum and unknown segments.
///
/// A path that *ends* in an enum or unknown segment is truncated to its last
/// map or sequence segment and that entry is removed instead.
/// Dropping the enclosing field discards more than the failure named, but it
/// keeps the rest of the config, which the alternative does not.
fn remove_at_path(value: &mut Value, path: &ErrorPath) -> bool {
    let segments: Vec<&Segment> = path.iter().collect();

    // `Chain::Some`, `NonStringKey` and the like arrive as `Unknown`, and an
    // enum variant is not an addressable entry either.
    let removable = segments
        .iter()
        .rposition(|segment| matches!(segment, Segment::Map { .. } | Segment::Seq { .. }));
    let Some(removable) = removable else {
        return false;
    };
    let (target, parents) = segments[..=removable]
        .split_last()
        .expect("rposition found an index, so the slice is non-empty");

    let mut current = value;
    for segment in parents {
        let child = match segment {
            Segment::Map { key } => current.as_object_mut().and_then(|obj| obj.get_mut(key)),
            Segment::Seq { index } => current
                .as_array_mut()
                .and_then(|items| items.get_mut(*index)),
            Segment::Enum { .. } | Segment::Unknown => None,
        };

        let Some(child) = child else {
            return false;
        };
        current = child;
    }

    match target {
        Segment::Map { key } => current
            .as_object_mut()
            .is_some_and(|obj| obj.remove(key).is_some()),
        Segment::Seq { index } => current.as_array_mut().is_some_and(|items| {
            let in_range = *index < items.len();
            if in_range {
                items.remove(*index);
            }
            in_range
        }),
        Segment::Enum { .. } | Segment::Unknown => false,
    }
}

/// Map a stored `unsets` path to its current config key.
///
/// Paths listed in [`RENAMED_KEYS`] return their replacement key; all other
/// paths are returned unchanged.
pub fn current_unset_path(path: String) -> String {
    RENAMED_KEYS
        .iter()
        .find(|(old, _)| *old == path)
        .map_or(path, |(_, new)| (*new).to_owned())
}

/// Move values stored under keys in [`RENAMED_KEYS`] to their replacement keys.
///
/// Existing values at the replacement key are preserved, and stored `null`
/// values are dropped.
/// Parent objects left empty by the move are removed so the schema walk does
/// not report them as unknown.
fn migrate_renamed_keys(value: &mut Value) {
    for (old, new) in RENAMED_KEYS {
        let old: Vec<&str> = old.split('.').collect();
        let Some(moved) = take_at(value, &old) else {
            continue;
        };
        if moved.is_null() {
            continue;
        }

        let new: Vec<&str> = new.split('.').collect();
        insert_at(value, &new, moved);
    }
}

/// Remove and return the value at `path`, removing the objects that held it if
/// that leaves them empty.
fn take_at(value: &mut Value, path: &[&str]) -> Option<Value> {
    let (first, rest) = path.split_first()?;
    let object = value.as_object_mut()?;
    if rest.is_empty() {
        return object.remove(*first);
    }

    let child = object.get_mut(*first)?;
    let taken = take_at(child, rest)?;
    if child.as_object().is_some_and(serde_json::Map::is_empty) {
        object.remove(*first);
    }

    Some(taken)
}

/// Put `moved` at `path`, creating the objects that hold it, unless a value is
/// already there.
fn insert_at(value: &mut Value, path: &[&str], moved: Value) {
    let Some((leaf, parents)) = path.split_last() else {
        return;
    };

    let mut current = value;
    for segment in parents {
        let Some(object) = current.as_object_mut() else {
            return;
        };
        current = object.entry(*segment).or_insert_with(|| json!({}));
    }

    if let Some(object) = current.as_object_mut() {
        object.entry(*leaf).or_insert(moved);
    }
}

/// Repair compaction rule bounds written in a spelling the current parser no
/// longer accepts.
///
/// `keep_first`/`keep_last` once accepted `"last"` for the last-compaction
/// marker and `"@N"` for an absolute turn, and both forms reached disk.
/// Left as-is they fail typed deserialization, which discards the entire stored
/// config — model, tools, style and all — so they are rewritten here:
///
/// - `"last"` becomes `"last-compaction"`, the same bound under its current
///   name.
/// - A rule carrying an `"@N"` bound is dropped whole.
///   An absolute turn describes one conversation, so a config rule has no way
///   to express it, and removing just the bound would leave the rule running
///   over the default range instead — compacting turns the rule never named.
///   Dropping the rule compacts less than intended rather than more, and the
///   config around it still survives.
fn migrate_legacy_rule_bounds(value: &mut Value) {
    let Some(rules) = value.pointer_mut("/conversation/compaction/rules") else {
        return;
    };

    // Mirrors `MergeableVec::is_empty`, which is what decides whether an
    // item-less list reads as "unset" further down.
    let has_active_metadata = match &*rules {
        Value::Object(obj) => {
            obj.get("strategy").is_some_and(|v| !v.is_null())
                || obj.get("dedup").is_some_and(|v| !v.is_null())
                || obj.get("discard_when_merged") == Some(&Value::Bool(true))
        }
        _ => false,
    };

    // `rules` is a `MergeableVec`: a bare array, or an object whose `value` key
    // holds one (the shape `ConversationStream::to_parts` writes).
    let items = match rules {
        Value::Array(items) => items,
        Value::Object(obj) => match obj.get_mut("value") {
            Some(Value::Array(items)) => items,
            _ => return,
        },
        _ => return,
    };

    let before = items.len();

    items.retain_mut(|rule| {
        let Some(rule) = rule.as_object_mut() else {
            return true;
        };

        let mut keep = true;
        for key in ["keep_first", "keep_last"] {
            let Some(bound) = rule.get(key).and_then(Value::as_str).map(str::to_owned) else {
                continue;
            };

            if bound.eq_ignore_ascii_case("last") {
                warn!(
                    field = key,
                    "Renaming stored `last` bound to `last-compaction`."
                );
                rule.insert(key.to_owned(), Value::String("last-compaction".to_owned()));
            } else if bound.starts_with('@') {
                warn!(
                    field = key,
                    bound = bound,
                    "Dropping stored compaction rule: config rules cannot name an absolute turn, \
                     and running the rule with a substituted bound would compact a range it never \
                     named.",
                );
                keep = false;
            }
        }

        keep
    });

    // A list with no items and no merge metadata reads as "unset" to
    // `PartialCompactionConfig::fill_from`, which then reinstates the built-in
    // default rule — compacting more than the rule just dropped. An explicit
    // strategy makes it read as "no rules" instead.
    //
    // A list that already carries metadata keeps it: its strategy decides how
    // the now-empty list merges, and forcing `replace` here would wipe rules
    // set by a lower layer.
    if before > 0 && items.is_empty() && !has_active_metadata {
        *rules = json!({ "value": [], "strategy": "replace" });
    }
}

#[cfg(test)]
#[path = "compat_tests.rs"]
mod tests;
