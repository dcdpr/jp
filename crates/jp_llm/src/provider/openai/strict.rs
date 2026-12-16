//! OpenAI's strict-mode JSON Schema subset.
//!
//! [`fits_strict_subset`] decides whether a tool's parameters can go strict,
//! and [`parameters_with_decoding`] rewrites them into the subset, returning
//! the plan that turns the `null`s standing for omitted properties back into
//! omissions.
//! [`ensure_strict_schema`] applies the same rewrite to a structured-output
//! schema.
//!
//! Other providers whose strict mode follows the same subset reuse these.
//!
//! See:
//! <https://platform.openai.com/docs/guides/structured-outputs#supported-schemas>

use jp_tool::schema::has_unconstrained_node;
use serde_json::{Map, Value};
use tracing::warn;

use crate::decoding::ArgumentDecoding;

/// Transforms a JSON schema in place into OpenAI's strict-mode shape.
///
/// At each node of the schema tree:
///
/// - Objects get `additionalProperties: false` and every property listed in
///   `required`.
/// - Properties that were not originally in `required` are made nullable (via
///   [`make_schema_nullable`]) so the model can emit `null` to omit them —
///   preserving the schema author's intent that those fields are optional (per
///   OpenAI's docs: "it is possible to emulate an optional parameter by using a
///   union type with null").
/// - Recursion descends into every property value, into `items`, into each
///   `anyOf` variant, and into `$defs`/`definitions`.
/// - Every `allOf` is first merged into the schema that holds it (see
///   [`flatten_all_of`]), since OpenAI's strict mode doesn't accept composition
///   keywords.
///   One that cannot be merged stays as declared, and the API rejects it;
///   callers that can fall back to unstrict check first.
/// - Every `oneOf` whose branches cannot overlap is rewritten to `anyOf` (see
///   [`disjoint_one_of_as_any_of`]).
///   Any other stays, and the API rejects it.
/// - `null` defaults are stripped (no meaningful distinction in strict mode).
/// - A `$ref` with sibling properties is unravelled by inlining the resolved
///   definition and re-running on the merged result (OpenAI supports standalone
///   `$ref` but not alongside other keys).
///
/// Mirrors the recursion pattern of OpenAI's own SDK helper
/// (`_ensure_strict_json_schema` in `openai-python`), with two intentional
/// differences:
///
/// 1. The Python SDK only sets `additionalProperties: false` if it's missing;
///    we overwrite even if it's `true`.
///    Forgiving rather than rejecting an upstream mistake that OpenAI would
///    otherwise refuse.
/// 2. The Python SDK doesn't inject nullability — Pydantic emits the `anyOf:
///    [..., null]` form upstream.
///    A tool schema states optionality through its `required` list, so the
///    nullable form has to be produced here.
///
/// See: <https://platform.openai.com/docs/guides/structured-outputs>
pub(super) fn ensure_strict_schema(schema: &mut Value) {
    ensure_flattened(schema);
    disjoint_one_of_as_any_of(schema);
    let root = schema.clone();
    process_strict(schema, &root);
}

/// Merge every `allOf` before a strict rewrite.
///
/// One that cannot be merged stays as declared, and the API rejects the schema.
/// Callers that can fall back to unstrict decide with [`flatten_all_of`] or
/// [`fits_strict_subset`] first, so reaching the warning is a caller bug.
fn ensure_flattened(schema: &mut Value) {
    if !flatten_all_of(schema) {
        warn!("Sending a strict schema with an `allOf` that cannot be merged.");
    }
}

/// Annotations an `allOf` entry may disagree on; the schema holding it keeps
/// its own.
const ANNOTATIONS: &[&str] = &["title", "description", "examples", "default", "$comment"];

/// Keywords whose value maps names to schemas.
const SCHEMA_MAPS: &[&str] = &["properties", "$defs", "definitions"];

/// Keywords whose value is a schema, or a list of schemas.
const SCHEMA_SLOTS: &[&str] = &[
    "items",
    "additionalProperties",
    "anyOf",
    "oneOf",
    "prefixItems",
];

/// Merge every `allOf` in the document into the schema that holds it.
///
/// Each entry is read through its `$ref`, then merged keyword by keyword:
/// `properties` combine by name, `required` lists are joined, and annotations
/// the holder already has stay.
/// Any other keyword, or a property declared on both sides, must be the same in
/// both, since one schema cannot hold two different constraints for it.
///
/// Returns `false`, leaving `schema` untouched, when an entry disagrees with
/// its holder, its `$ref` cannot be followed, or it refers back to a schema
/// already being merged.
pub(crate) fn flatten_all_of(schema: &mut Value) -> bool {
    let root = schema.clone();
    let mut flattened = schema.clone();
    if !flatten_node(&mut flattened, &root, &mut vec![]) {
        return false;
    }

    *schema = flattened;
    true
}

/// Whether a tool's parameters fit OpenAI's strict subset once rewritten.
///
/// They do not when an object or a value is left open (see
/// [`has_unconstrained_node`]), when they use a keyword strict mode rejects
/// (see [`has_strict_rejected_keyword`]), or when an `allOf` cannot be merged
/// into its holder (see [`flatten_all_of`]).
pub(crate) fn fits_strict_subset(parameters: &Value) -> bool {
    !has_unconstrained_node(parameters)
        && !has_strict_rejected_keyword(parameters)
        && flatten_all_of(&mut parameters.clone())
}

/// Keywords OpenAI's strict mode rejects, and that no rewrite here removes.
///
/// `oneOf` is rejected too, but one whose branches cannot overlap is rewritten
/// to `anyOf` (see [`is_disjoint_one_of`]).
///
/// See:
/// <https://platform.openai.com/docs/guides/structured-outputs#some-type-specific-keywords-are-not-yet-supported>
const STRICT_REJECTED_KEYWORDS: &[&str] = &[
    "not",
    "dependentRequired",
    "dependentSchemas",
    "if",
    "then",
    "else",
];

/// JSON types a value of one can never also be, except that every `integer` is
/// a `number`.
const PRIMITIVE_TYPES: &[&str] = &["string", "number", "integer", "boolean"];

/// Whether `schema` or any schema nested in it uses a keyword strict mode
/// rejects: one from [`STRICT_REJECTED_KEYWORDS`], or a `oneOf` that
/// [`disjoint_one_of_as_any_of`] leaves in place.
pub(crate) fn has_strict_rejected_keyword(schema: &Value) -> bool {
    any_schema_node(schema, true, &|map, root| {
        STRICT_REJECTED_KEYWORDS
            .iter()
            .any(|key| map.contains_key(*key))
            || keeps_one_of(map, root)
    })
}

/// Whether `schema` holds a `oneOf` that [`disjoint_one_of_as_any_of`] leaves
/// in place.
pub(crate) fn has_unrewritable_one_of(schema: &Value) -> bool {
    any_schema_node(schema, true, &keeps_one_of)
}

/// Rewrite every `oneOf` below the root whose branches cannot overlap (see
/// [`is_disjoint_one_of`]) as `anyOf`, which then accepts the same values.
///
/// A union at the root stays `oneOf`: strict mode rejects a root union of
/// either kind.
pub(crate) fn disjoint_one_of_as_any_of(schema: &mut Value) {
    rewrite_one_of(schema, true);
}

fn rewrite_one_of(schema: &mut Value, root: bool) {
    let Value::Object(map) = schema else {
        return;
    };

    if !root
        && is_disjoint_one_of(map)
        && let Some(branches) = map.remove("oneOf")
    {
        map.insert("anyOf".to_owned(), branches);
    }

    for key in SCHEMA_MAPS {
        if let Some(Value::Object(schemas)) = map.get_mut(*key) {
            schemas
                .values_mut()
                .for_each(|schema| rewrite_one_of(schema, false));
        }
    }

    for key in SCHEMA_SLOTS.iter().chain(&["allOf"]) {
        // An `allOf` entry is merged into its holder, so it shares its place.
        let root = root && *key == "allOf";
        match map.get_mut(*key) {
            Some(Value::Array(schemas)) => schemas
                .iter_mut()
                .for_each(|schema| rewrite_one_of(schema, root)),
            Some(schema) => rewrite_one_of(schema, root),
            None => {}
        }
    }
}

/// Whether the `oneOf` in `map`, if any, stays one after
/// [`disjoint_one_of_as_any_of`].
fn keeps_one_of(map: &Map<String, Value>, root: bool) -> bool {
    map.contains_key("oneOf") && (root || !is_disjoint_one_of(map))
}

/// Whether no value can match two branches of the `oneOf` in `map`, so `anyOf`
/// accepts the same values.
///
/// Holds when each branch names a single primitive type or `null`, no two the
/// same, and not both `number` and `integer`.
/// Object and array branches are excluded: strict mode would stand `null` in
/// for their optional properties, and nothing decodes it inside a union.
/// A `oneOf` beside an `anyOf` has nowhere to go.
fn is_disjoint_one_of(map: &Map<String, Value>) -> bool {
    if map.contains_key("anyOf") {
        return false;
    }

    let Some(Value::Array(branches)) = map.get("oneOf") else {
        return false;
    };
    if branches.is_empty() {
        return false;
    }

    let mut types = vec![];
    for branch in branches {
        let Some(type_) = branch.get("type").and_then(Value::as_str) else {
            return false;
        };
        if !(PRIMITIVE_TYPES.contains(&type_) || type_ == "null") || types.contains(&type_) {
            return false;
        }
        types.push(type_);
    }

    !(types.contains(&"number") && types.contains(&"integer"))
}

/// Whether `visit` holds for `schema` or any schema nested in it.
///
/// Walks properties, definitions, array items, `additionalProperties`, and
/// `anyOf`, `oneOf`, `prefixItems` and `allOf` entries.
/// `$ref` targets are covered by walking the definitions they point into.
/// `visit` is told whether the node sits at the root, which an `allOf` entry of
/// the root does once merged.
fn any_schema_node(
    schema: &Value,
    root: bool,
    visit: &dyn Fn(&Map<String, Value>, bool) -> bool,
) -> bool {
    let Value::Object(map) = schema else {
        return false;
    };

    if visit(map, root) {
        return true;
    }

    let in_maps = SCHEMA_MAPS
        .iter()
        .filter_map(|key| map.get(*key).and_then(Value::as_object))
        .flat_map(Map::values)
        .any(|schema| any_schema_node(schema, false, visit));

    in_maps
        || SCHEMA_SLOTS.iter().chain(&["allOf"]).any(|key| {
            let root = root && *key == "allOf";
            match map.get(*key) {
                Some(Value::Array(schemas)) => schemas
                    .iter()
                    .any(|schema| any_schema_node(schema, root, visit)),
                Some(schema) => any_schema_node(schema, root, visit),
                None => false,
            }
        })
}

/// Flatten `schema` and every schema nested in it, tracking the references
/// being inlined so an entry that points back at its holder stops the walk.
fn flatten_node(schema: &mut Value, root: &Value, inlining: &mut Vec<String>) -> bool {
    let Value::Object(map) = schema else {
        return true;
    };

    if let Some(entries) = map.remove("allOf") {
        let Value::Array(entries) = entries else {
            return false;
        };

        for entry in entries {
            let mark = inlining.len();
            let merged = resolve_entry(entry, root, inlining).is_some_and(|mut entry| {
                if !flatten_node(&mut entry, root, inlining) {
                    return false;
                }

                match entry {
                    Value::Object(entry) => merge_schema(map, entry),
                    _ => false,
                }
            });
            inlining.truncate(mark);

            if !merged {
                return false;
            }
        }
    }

    for key in SCHEMA_MAPS {
        if let Some(Value::Object(schemas)) = map.get_mut(*key)
            && !schemas
                .values_mut()
                .all(|schema| flatten_node(schema, root, inlining))
        {
            return false;
        }
    }

    for key in SCHEMA_SLOTS {
        let flattened = match map.get_mut(*key) {
            Some(Value::Array(schemas)) => schemas
                .iter_mut()
                .all(|schema| flatten_node(schema, root, inlining)),
            Some(schema) => flatten_node(schema, root, inlining),
            None => true,
        };

        if !flattened {
            return false;
        }
    }

    true
}

/// Read an `allOf` entry through its `$ref` chain, merging the keywords written
/// next to each reference over the definition it points to.
///
/// Returns `None` when a reference cannot be followed, the merge disagrees, or
/// the reference is one already being inlined.
fn resolve_entry(mut entry: Value, root: &Value, inlining: &mut Vec<String>) -> Option<Value> {
    while let Some(pointer) = entry.get("$ref").and_then(Value::as_str).map(str::to_owned) {
        if inlining.contains(&pointer) {
            return None;
        }

        let target = resolve_ref(&pointer, root)?;
        inlining.push(pointer);

        let Value::Object(mut siblings) = entry else {
            return None;
        };
        siblings.remove("$ref");
        if !merge_schema(&mut siblings, target) {
            return None;
        }

        entry = Value::Object(siblings);
    }

    Some(entry)
}

/// Merge `entry` into `holder`, returning `false` when they disagree.
fn merge_schema(holder: &mut Map<String, Value>, entry: Map<String, Value>) -> bool {
    for (key, value) in entry {
        if ANNOTATIONS.contains(&key.as_str()) || !holder.contains_key(&key) {
            holder.entry(key).or_insert(value);
            continue;
        }

        let merged = match (key.as_str(), holder.get_mut(&key), value) {
            ("properties", Some(Value::Object(ours)), Value::Object(theirs)) => {
                theirs.into_iter().all(|(name, schema)| {
                    if let Some(existing) = ours.get(&name) {
                        return *existing == schema;
                    }

                    ours.insert(name, schema);
                    true
                })
            }
            ("required", Some(Value::Array(ours)), Value::Array(theirs)) => {
                for name in theirs {
                    if !ours.contains(&name) {
                        ours.push(name);
                    }
                }
                true
            }
            (_, existing, value) => existing.is_some_and(|existing| *existing == value),
        };

        if !merged {
            return false;
        }
    }

    true
}

/// Composition keywords whose branch selection this traversal cannot follow.
const UNFOLLOWABLE_COMPOSITION: &[&str] = &["$ref", "allOf", "oneOf"];

fn process_strict(schema: &mut Value, root: &Value) -> ArgumentDecoding {
    let Value::Object(map) = schema else {
        return ArgumentDecoding::default();
    };
    let mut decoding = ArgumentDecoding::default();
    // Decoding references and general composition needs a branch-aware schema
    // walk (T-0h28vbn). Leave those arguments untouched to avoid deleting nulls
    // accepted by the source schema.
    let skip_decoding = UNFOLLOWABLE_COMPOSITION
        .iter()
        .any(|key| map.contains_key(*key))
        || map.get("anyOf").is_some_and(|v| !is_nullable_pair(v));

    // 1. Recurse into $defs / definitions.
    for key in ["$defs", "definitions"] {
        if let Some(Value::Object(defs)) = map.get_mut(key) {
            for def_schema in defs.values_mut() {
                process_strict(def_schema, root);
            }
        }
    }

    // 2. Strict object treatment + nullability injection for any
    //    previously-optional properties.
    if is_object_type(map.get("type")) {
        map.insert("additionalProperties".to_owned(), false.into());

        if let Some(Value::Object(props)) = map.get("properties") {
            let prev_required: Vec<String> = map
                .get("required")
                .and_then(Value::as_array)
                .map_or_default(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                });

            let newly_required: Vec<String> = props
                .keys()
                .filter(|k| !prev_required.iter().any(|r| r == *k))
                .cloned()
                .collect();

            let all_keys: Vec<Value> = props.keys().map(|k| Value::String(k.clone())).collect();
            map.insert("required".to_owned(), Value::Array(all_keys));

            // Make previously-optional properties nullable *before*
            // recursing into them, so nullability lands on the typed
            // variant inside any resulting `anyOf` wrapper and the
            // recursion then descends into that variant.
            if let Some(Value::Object(props)) = map.get_mut("properties") {
                for key in &newly_required {
                    if let Some(prop_schema) = props.get_mut(key) {
                        // `anyOf` is excluded from the const because a nullable
                        // pair is the wrapper we inject and is safe to descend
                        // into. Here it can mean the source schema declared its
                        // own nullability, so a null is a value the author
                        // accepts. A primitive union cannot accept `null`, so
                        // the `null` branch is ours and stands for omission.
                        let can_decode = UNFOLLOWABLE_COMPOSITION
                            .iter()
                            .all(|key| prop_schema.get(*key).is_none())
                            && (prop_schema.get("anyOf").is_none()
                                || prop_schema.as_object().is_some_and(is_primitive_union));
                        if make_schema_nullable(prop_schema) && can_decode {
                            decoding.omit_null.push(key.clone());
                        }
                    }
                }
            }
        }
    }

    // 3. Recurse into property values, items, and anyOf variants.
    if let Some(Value::Object(props)) = map.get_mut("properties") {
        for (name, prop_schema) in props {
            let plan = process_strict(prop_schema, root);
            if !plan.is_empty() {
                decoding.properties.insert(name.clone(), plan);
            }
        }
    }
    if let Some(items) = map.get_mut("items") {
        let plan = process_strict(items, root);
        if !plan.is_empty() {
            decoding.items = Some(Box::new(plan));
        }
    }
    if let Some(Value::Array(variants)) = map.get_mut("anyOf") {
        for variant in variants.iter_mut() {
            let plan = process_strict(variant, root);
            decoding.omit_null.extend(plan.omit_null);
            decoding.properties.extend(plan.properties);
            decoding.items = decoding.items.or(plan.items);
        }
    }

    // 4. Strip `null` defaults.
    if map.get("default") == Some(&Value::Null) {
        map.remove("default");
    }

    // 5. Unravel `$ref` with siblings. OpenAI supports standalone
    //    `$ref` but not alongside other keys.
    if map.contains_key("$ref")
        && map.len() > 1
        && let Some(Value::String(ref_path)) = map.remove("$ref")
    {
        if let Some(resolved) = resolve_ref(&ref_path, root) {
            // Current schema's keys take priority over the
            // resolved definition's.
            let mut merged = resolved;
            for (k, v) in std::mem::take(map) {
                merged.insert(k, v);
            }
            *map = merged;
            // Re-run on the inlined result.
            process_strict(schema, root);
            return ArgumentDecoding::default();
        }
        // Failed to resolve — put it back.
        map.insert("$ref".to_owned(), Value::String(ref_path));
    }
    if skip_decoding {
        return ArgumentDecoding::default();
    }
    decoding
}

// A schema paired with bare null needs no branch selection for object or array
// values. This includes the wrappers introduced by make_schema_nullable.
fn is_nullable_pair(value: &Value) -> bool {
    let Some(variants) = value.as_array() else {
        return false;
    };
    variants.len() == 2
        && variants.iter().any(|v| {
            v.as_object().is_some_and(|m| {
                m.len() == 1 && m.get("type").and_then(Value::as_str) == Some("null")
            })
        })
}

/// Resolve a JSON pointer against the root schema.
///
/// Handles paths like `#/$defs/MyType` and `#` (root self-reference).
fn resolve_ref(ref_path: &str, root: &Value) -> Option<Map<String, Value>> {
    if ref_path == "#" {
        return root.as_object().cloned();
    }

    let path = ref_path.strip_prefix("#/")?;
    let mut current = root;
    for segment in path.split('/') {
        current = current.get(segment)?;
    }
    current.as_object().cloned()
}

/// Adapt a tool's parameters schema to what the API accepts.
///
/// The document arrives as its source declared it, `$defs` and references
/// included, both of which OpenAI supports natively.
/// In strict mode [`ensure_strict_schema`] then applies the subset's
/// requirements across the whole document: every object closed, every property
/// required, and the ones that were optional emulated with a nullable union.
///
/// See: <https://platform.openai.com/docs/guides/function-calling#strict-mode>
pub(crate) fn parameters_with_strict_mode(parameters: &Value, strict: bool) -> Map<String, Value> {
    parameters_with_decoding(parameters, strict).0
}

/// Encode parameters and retain the instructions for restoring omissions.
pub(crate) fn parameters_with_decoding(
    parameters: &Value,
    strict: bool,
) -> (Map<String, Value>, ArgumentDecoding) {
    let mut document = parameters.as_object().cloned().unwrap_or_default();

    document.insert("type".to_owned(), "object".into());
    document
        .entry("properties")
        .or_insert_with(|| Value::Object(Map::new()));
    document
        .entry("required")
        .or_insert_with(|| Value::Array(vec![]));

    // Unstrict, the source's own `additionalProperties` stands: a value schema
    // for a map type's extra keys, or an explicit `false`. Strict mode closes
    // every object, the root included, in `process_strict`.
    if !strict {
        document
            .entry("additionalProperties")
            .or_insert(Value::Bool(true));
        return (document, ArgumentDecoding::default());
    }

    let mut document = Value::Object(document);
    ensure_flattened(&mut document);
    disjoint_one_of_as_any_of(&mut document);
    let root = document.clone();
    let decoding = process_strict(&mut document, &root);
    (document.as_object().cloned().unwrap_or_default(), decoding)
}

/// Check whether a JSON schema `type` value includes `"object"`.
///
/// Handles both `"object"` (string) and `["object", "null"]` (array) forms that
/// arise after nullable injection.
fn is_object_type(type_value: Option<&Value>) -> bool {
    match type_value {
        Some(Value::String(s)) => s == "object",
        Some(Value::Array(arr)) => arr.iter().any(|v| v.as_str() == Some("object")),
        _ => false,
    }
}

/// Keys that stay at the outer level when wrapping a structured schema in
/// `anyOf` for nullability.
/// Everything else moves into the typed variant alongside
/// `type`/`items`/`properties`.
const NULLABLE_OUTER_KEYS: &[&str] = &["description", "title", "default", "examples"];

/// Injects nullability into a raw JSON schema value.
///
/// The encoding depends on the underlying type:
///
/// - **Primitives** (`string`, `integer`, `number`, `boolean`) extend their
///   `type` field to include `"null"` — `{"type": "string"}` becomes `{"type":
///   ["string", "null"]}`.
///   This matches OpenAI's documented optional-field example for strict mode.
/// - **Structured types** (`array`, `object`) wrap the typed schema in `anyOf`,
///   lifting descriptive metadata out to the outer level — `{"type": "array",
///   "items": ..., "description": "..."}` becomes `{"anyOf": [{"type": "array",
///   "items": ...}, {"type": "null"}], "description": "..."}`.
///   OpenAI's strict validator rejects the `type` array form for structured
///   types because it treats the sibling constraints (`items`, `properties`) as
///   orphaned from the typed variant; Pydantic (OpenAI's own SDK) emits the
///   same `anyOf` shape for `Optional[List[T]]` and `Optional[BaseModel]`.
///
/// Idempotent: a schema that's already nullable (via either encoding) is
/// returned unchanged.
/// Returns whether nullability was injected.
pub(super) fn make_schema_nullable(schema: &mut Value) -> bool {
    let Value::Object(map) = schema else {
        return false;
    };

    let Some(type_val) = map.get("type").cloned() else {
        // A union of primitive types takes `null` as one more branch. Any
        // other untyped schema, a `$ref` or a union that may already accept
        // `null`, gets nothing injected.
        if !is_primitive_union(map) {
            return false;
        }
        if let Some(Value::Array(branches)) = map.get_mut("anyOf") {
            branches.push(Value::Object(Map::from_iter([(
                "type".to_owned(),
                "null".into(),
            )])));
        }
        return true;
    };

    let already_nullable = match &type_val {
        Value::String(t) => t == "null",
        Value::Array(arr) => arr.iter().any(|v| v.as_str() == Some("null")),
        _ => false,
    };
    if already_nullable {
        return false;
    }

    let is_structured = |t: &str| matches!(t, "array" | "object");
    let needs_anyof = match &type_val {
        Value::String(t) => is_structured(t),
        Value::Array(arr) => arr.iter().any(|v| v.as_str().is_some_and(is_structured)),
        _ => false,
    };

    if !needs_anyof {
        match type_val {
            Value::String(t) => {
                map.insert(
                    "type".to_owned(),
                    Value::Array(vec![Value::String(t), "null".into()]),
                );
            }
            Value::Array(mut arr) => {
                arr.push("null".into());
                map.insert("type".to_owned(), Value::Array(arr));
            }
            _ => return false,
        }
        return true;
    }

    // Structured: split the schema into a typed variant (everything
    // that's a constraint on the value) and an outer wrapper carrying
    // descriptive metadata.
    let owned = std::mem::take(map);
    let (outer, inner): (Map<String, Value>, Map<String, Value>) = owned
        .into_iter()
        .partition(|(k, _)| NULLABLE_OUTER_KEYS.contains(&k.as_str()));

    map.extend(outer);
    map.insert(
        "anyOf".to_owned(),
        Value::Array(vec![
            Value::Object(inner),
            Value::Object(Map::from_iter([("type".to_owned(), "null".into())])),
        ]),
    );
    true
}

/// Whether `map` is an untyped `anyOf` whose every branch names a single
/// primitive type, so it accepts no `null`.
fn is_primitive_union(map: &Map<String, Value>) -> bool {
    !map.contains_key("type")
        && map
            .get("anyOf")
            .and_then(Value::as_array)
            .is_some_and(|branches| {
                !branches.is_empty()
                    && branches.iter().all(|branch| {
                        branch
                            .get("type")
                            .and_then(Value::as_str)
                            .is_some_and(|type_| PRIMITIVE_TYPES.contains(&type_))
                    })
            })
}
