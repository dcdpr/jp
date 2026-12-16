//! Rewriting a schema into a provider's strict subset.
//!
//! [`ensure_strict_schema`] merges `allOf` entries, rewrites `oneOf` as `anyOf`
//! where it can, closes every object, requires every property where the subset
//! says so, and restricts every node to the subset's keywords.
//! It returns the plan that turns the `null`s standing for omitted properties
//! back into omissions.
//!
//! Providers reach this through [`adapt`].
//!
//! [`adapt`]: super::adapt

use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
};

use jp_tool::schema::{follow_pointer, pointer_segments};
use serde_json::{Map, Value};
use tracing::warn;

use super::{
    Hints, StrictSubset,
    rewrite::{append_hint, restrict_keywords},
};
use crate::decoding::{Branch, Plan, SchemaDecoding, Shape};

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
///   One that cannot be merged stays as declared, for a subset that lists
///   `allOf`; [`adapt`] sends the schema unstrict for any other.
/// - Every `oneOf` below the root is rewritten to `anyOf` (see
///   [`one_of_as_any_of`]), with a hint when its branches can overlap.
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
///
/// [`adapt`]: super::adapt
pub(crate) fn ensure_strict_schema(
    schema: &mut Value,
    subset: &StrictSubset,
    hints: Hints,
) -> SchemaDecoding {
    // A subset without `allOf` is only reached once the schema is known to
    // merge, so an `allOf` left here is a caller bug.
    if !flatten_all_of(schema) && !subset.lists("allOf") {
        warn!("Sending a strict schema with an `allOf` that cannot be merged.");
    }
    one_of_as_any_of(schema);

    let root = schema.clone();
    let mut referenced = BTreeSet::new();
    references(&root, &mut referenced);
    let mut encoder = Encoder {
        root: &root,
        subset,
        referenced,
        definitions: BTreeMap::new(),
    };
    let plan = encoder.encode(schema, &mut vec![]);
    let decoding = SchemaDecoding::new(plan, encoder.definitions);

    restrict_keywords(schema, subset.keywords, hints);
    decoding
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

/// JSON types a value of one can never also be, except that every `integer` is
/// a `number`.
const PRIMITIVE_TYPES: &[&str] = &["string", "number", "integer", "boolean"];

/// Whether `schema` holds a `oneOf` at its root, which [`one_of_as_any_of`]
/// leaves in place.
///
/// An entry of the root's `allOf` counts, since it merges into the root.
pub(crate) fn has_root_one_of(schema: &Value) -> bool {
    any_schema_node(schema, true, &|map, root| root && map.contains_key("oneOf"))
}

/// The hint a `oneOf` rewritten as `anyOf` carries when its branches can
/// overlap, since `anyOf` no longer says that only one may match.
const ONE_OF_HINT: &str = "Exactly one of the `anyOf` alternatives must match.";

/// Rewrite every `oneOf` below the root as `anyOf`.
///
/// One whose branches cannot overlap (see [`is_disjoint_one_of`]) then accepts
/// the same values; any other also accepts a value matching two branches, so
/// its description says that exactly one must match.
/// A `oneOf` beside an `anyOf` has nowhere to go and stays, as does a union at
/// the root, which strict mode rejects of either kind.
pub(crate) fn one_of_as_any_of(schema: &mut Value) {
    rewrite_one_of(schema, true);
}

fn rewrite_one_of(schema: &mut Value, root: bool) {
    let Value::Object(map) = schema else {
        return;
    };

    if !root {
        rewrite_node_one_of(map);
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

/// Rewrite the `oneOf` held by one node, below the root, as `anyOf`.
fn rewrite_node_one_of(map: &mut Map<String, Value>) {
    if map.contains_key("anyOf") {
        return;
    }

    let disjoint = is_disjoint_one_of(map);
    let Some(branches) = map.remove("oneOf") else {
        return;
    };
    map.insert("anyOf".to_owned(), branches);
    if !disjoint {
        append_hint(map, ONE_OF_HINT);
    }
}

/// Whether no value can match two branches of the `oneOf` in `map`, so `anyOf`
/// accepts the same values.
///
/// Holds when each branch names a single primitive type or `null`, no two the
/// same, and not both `number` and `integer`.
/// Object and array branches count as overlapping: one value can match two
/// object schemas.
fn is_disjoint_one_of(map: &Map<String, Value>) -> bool {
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

        let target = follow_pointer(&pointer, root)?;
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

/// Builds the strict form of a schema in place, and the plan that decodes the
/// JSON a model generates for it.
struct Encoder<'a> {
    /// The schema before encoding, which `$ref` pointers resolve against.
    root: &'a Value,

    subset: &'a StrictSubset,

    /// The nodes some `$ref` in the document points to.
    referenced: BTreeSet<Vec<String>>,

    /// The plans of the nodes in `referenced`, by pointer.
    definitions: BTreeMap<Vec<String>, Plan>,
}

impl Encoder<'_> {
    /// Encode the node at `path`, returning its plan.
    fn encode(&mut self, schema: &mut Value, path: &mut Vec<String>) -> Plan {
        let Value::Object(map) = schema else {
            return Plan::default();
        };

        if self.subset.inline_ref_siblings {
            inline_ref_siblings(map, self.root);
        }
        self.encode_definitions(map, path);

        let mut plan = Plan::default();
        if is_object_type(map.get("type")) {
            map.insert("additionalProperties".to_owned(), false.into());
            if self.subset.all_required {
                plan.omit_null = require_all(map, self.root);
            }
        }

        plan.properties = self.encode_properties(map, path);
        if let Some(items) = map.get_mut("items") {
            let items_plan = self.encode_at(items, path, &["items"]);
            plan.items = (!items_plan.is_empty()).then(|| Box::new(items_plan));
        }
        plan.branches = self.encode_union(map, path);

        // A `null` default says nothing a strict schema can use.
        if map.get("default") == Some(&Value::Null) {
            map.remove("default");
        }

        plan.reference = map
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(pointer_segments);

        if self.referenced.contains(path.as_slice()) {
            self.definitions.insert(path.clone(), plan.clone());
        }

        plan
    }

    /// Encode `schema`, found at `path` followed by `keys`.
    fn encode_at(&mut self, schema: &mut Value, path: &mut Vec<String>, keys: &[&str]) -> Plan {
        let depth = path.len();
        path.extend(keys.iter().map(|key| (*key).to_owned()));
        let plan = self.encode(schema, path);
        path.truncate(depth);
        plan
    }

    /// Encode the definitions `map` holds, recording the plans of the ones a
    /// `$ref` points to.
    fn encode_definitions(&mut self, map: &mut Map<String, Value>, path: &mut Vec<String>) {
        for key in ["$defs", "definitions"] {
            let Some(Value::Object(definitions)) = map.get_mut(key) else {
                continue;
            };
            for (name, definition) in definitions.iter_mut() {
                self.encode_at(definition, path, &[key, name]);
            }
        }
    }

    /// Encode the properties of `map`, returning the plans of the ones that
    /// decode something.
    fn encode_properties(
        &mut self,
        map: &mut Map<String, Value>,
        path: &mut Vec<String>,
    ) -> BTreeMap<String, Plan> {
        let Some(Value::Object(properties)) = map.get_mut("properties") else {
            return BTreeMap::new();
        };

        properties
            .iter_mut()
            .map(|(name, property)| {
                let plan = self.encode_at(property, path, &["properties", name]);
                (name.clone(), plan)
            })
            .filter(|(_, plan)| !plan.is_empty())
            .collect()
    }

    /// Encode the `anyOf` branches of `map`, returning them with their shapes
    /// when any of them decodes something.
    fn encode_union(
        &mut self,
        map: &mut Map<String, Value>,
        path: &mut Vec<String>,
    ) -> Vec<Branch> {
        let Some(Value::Array(variants)) = map.get_mut("anyOf") else {
            return vec![];
        };

        let branches: Vec<Branch> = variants
            .iter_mut()
            .enumerate()
            .map(|(index, variant)| Branch {
                plan: self.encode_at(variant, path, &["anyOf", &index.to_string()]),
                shape: shape_of(variant, self.root),
            })
            .collect();

        if branches.iter().all(|branch| branch.plan.is_empty()) {
            return vec![];
        }
        branches
    }
}

/// Require every property of the object `map`, making the ones that were
/// optional nullable.
///
/// Returns the properties whose `null` stands for leaving them out: those made
/// nullable here whose source schema rejects `null`.
/// A property whose source accepts `null` keeps it as a value.
fn require_all(map: &mut Map<String, Value>, root: &Value) -> Vec<String> {
    let required: Vec<String> = map
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let Some(Value::Object(properties)) = map.get_mut("properties") else {
        return vec![];
    };

    let mut omit_null = vec![];
    for (name, property) in properties.iter_mut() {
        if required.contains(name) || accepts_null(property, root, &mut vec![]) {
            continue;
        }
        if make_schema_nullable(property) {
            omit_null.push(name.clone());
        }
    }

    let names = properties.keys().cloned().map(Value::String).collect();
    map.insert("required".to_owned(), Value::Array(names));

    omit_null
}

/// Replace a `$ref` that has sibling keywords with its definition, the siblings
/// written over it, for a subset that takes a `$ref` only alone.
///
/// A definition that is itself a reference is followed too, up to a cycle or a
/// pointer that does not resolve, where the `$ref` is left as it is.
fn inline_ref_siblings(map: &mut Map<String, Value>, root: &Value) {
    let mut followed = vec![];
    while map.len() > 1
        && let Some(pointer) = map.get("$ref").and_then(Value::as_str).map(str::to_owned)
        && !followed.contains(&pointer)
        && let Some(mut definition) = follow_pointer(&pointer, root)
    {
        map.remove("$ref");
        definition.extend(mem::take(map));
        *map = definition;
        followed.push(pointer);
    }
}

/// The pointers every `$ref` in `schema` names.
fn references(schema: &Value, into: &mut BTreeSet<Vec<String>>) {
    match schema {
        Value::Object(map) => {
            if let Some(pointer) = map.get("$ref").and_then(Value::as_str)
                && let Some(segments) = pointer_segments(pointer)
            {
                into.insert(segments);
            }
            map.values().for_each(|value| references(value, into));
        }
        Value::Array(values) => values.iter().for_each(|value| references(value, into)),
        _ => {}
    }
}

/// Whether the source `schema` accepts `null`, as far as can be told.
///
/// Answers `true` when unsure, such as for a reference that cannot be followed
/// or one already being followed, so a `null` the source might accept is kept
/// rather than decoded away.
fn accepts_null(schema: &Value, root: &Value, following: &mut Vec<String>) -> bool {
    let Value::Object(map) = schema else {
        return *schema != Value::Bool(false);
    };

    if let Some(pointer) = map.get("$ref").and_then(Value::as_str) {
        if following.iter().any(|seen| seen == pointer) {
            return true;
        }
        let Some(definition) = follow_pointer(pointer, root) else {
            return true;
        };
        following.push(pointer.to_owned());
        let definition_accepts = accepts_null(&Value::Object(definition), root, following);
        following.pop();
        if !definition_accepts {
            return false;
        }
    }

    let type_accepts = match map.get("type") {
        Some(Value::String(type_)) => type_ == "null",
        Some(Value::Array(types)) => types.iter().any(|type_| type_ == "null"),
        _ => true,
    };
    let enum_accepts = map
        .get("enum")
        .and_then(Value::as_array)
        .is_none_or(|values| values.contains(&Value::Null));
    let const_accepts = map.get("const").is_none_or(Value::is_null);
    if !(type_accepts && enum_accepts && const_accepts) {
        return false;
    }

    for key in ["anyOf", "oneOf"] {
        if let Some(Value::Array(branches)) = map.get(key)
            && !branches
                .iter()
                .any(|branch| accepts_null(branch, root, following))
        {
            return false;
        }
    }

    map.get("allOf")
        .and_then(Value::as_array)
        .is_none_or(|entries| {
            entries
                .iter()
                .all(|entry| accepts_null(entry, root, following))
        })
}

/// The shape of the JSON a strict union branch generates, read through its
/// `$ref`.
fn shape_of(branch: &Value, root: &Value) -> Shape {
    let resolved = match branch.get("$ref").and_then(Value::as_str) {
        Some(pointer) => follow_pointer(pointer, root),
        None => branch.as_object().cloned(),
    };
    let Some(node) = resolved else {
        return Shape::Any;
    };

    let types: Vec<&str> = match node.get("type") {
        Some(Value::String(type_)) => vec![type_.as_str()],
        Some(Value::Array(types)) => types.iter().filter_map(Value::as_str).collect(),
        _ => return Shape::Any,
    };

    if types.contains(&"object") {
        let keys = node
            .get("properties")
            .and_then(Value::as_object)
            .map_or_default(|properties| properties.keys().cloned().collect());
        Shape::Object(keys)
    } else if types.contains(&"array") {
        Shape::Array
    } else {
        Shape::Scalar
    }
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

/// Keys that stay at the outer level when wrapping a schema in `anyOf` for
/// nullability.
/// Everything else moves into the wrapped branch alongside
/// `type`/`items`/`properties`.
const NULLABLE_OUTER_KEYS: &[&str] = &["description", "title", "default", "examples"];

/// Make a schema that rejects `null` accept it too.
///
/// The encoding depends on the schema:
///
/// - **Primitives** (`string`, `integer`, `number`, `boolean`) extend their
///   `type` field to include `"null"`: `{"type": "string"}` becomes `{"type":
///   ["string", "null"]}`.
///   This matches OpenAI's documented optional-field example for strict mode.
/// - **Structured types** (`array`, `object`), and a typed `enum` or `const`,
///   wrap the schema in `anyOf`, lifting descriptive metadata out to the outer
///   level: `{"type": "array", "items": ..., "description": "..."}` becomes
///   `{"anyOf": [{"type": "array", "items": ...}, {"type": "null"}],
///   "description": "..."}`.
///   OpenAI's strict validator rejects the `type` array form for structured
///   types because it treats the sibling constraints (`items`, `properties`) as
///   orphaned from the typed variant, and an `enum` without `null` would reject
///   it whatever the `type` says; Pydantic (OpenAI's own SDK) emits the same
///   `anyOf` shape for `Optional[List[T]]` and `Optional[BaseModel]`.
/// - **A `$ref`** is wrapped the same way, as Pydantic does for an optional
///   model.
/// - **An untyped union** takes `{"type": "null"}` as one more branch, and an
///   untyped `enum` or `const` takes `null` as one more value.
///
/// A schema that already accepts `null` through its `type`, a `null` union
/// branch, or a `null` `enum` value is returned unchanged.
/// Returns whether nullability was injected.
pub(crate) fn make_schema_nullable(schema: &mut Value) -> bool {
    let Value::Object(map) = schema else {
        return false;
    };

    let Some(type_val) = map.get("type").cloned() else {
        return make_untyped_nullable(map);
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
    let needs_anyof = map.contains_key("enum")
        || map.contains_key("const")
        || match &type_val {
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

    wrap_nullable(map);
    true
}

/// Make an untyped schema that rejects `null` accept it too, returning whether
/// it could.
fn make_untyped_nullable(map: &mut Map<String, Value>) -> bool {
    if map.contains_key("$ref") {
        wrap_nullable(map);
        return true;
    }
    let null = Value::Object(Map::from_iter([("type".to_owned(), "null".into())]));
    if let Some(Value::Array(branches)) = map.get_mut("anyOf") {
        if branches.contains(&null) {
            return false;
        }
        branches.push(null);
        return true;
    }
    if let Some(Value::Array(values)) = map.get_mut("enum") {
        if values.contains(&Value::Null) {
            return false;
        }
        values.push(Value::Null);
        return true;
    }
    if let Some(value) = map.remove("const") {
        map.insert("enum".to_owned(), Value::Array(vec![value, Value::Null]));
        return true;
    }

    false
}

/// Wrap the schema in `map` as `anyOf` its constraints or `null`, keeping its
/// descriptive metadata on the outside.
fn wrap_nullable(map: &mut Map<String, Value>) {
    let (outer, inner): (Map<String, Value>, Map<String, Value>) = mem::take(map)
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
}
