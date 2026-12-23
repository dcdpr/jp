//! Remove JSON object keys that are not present in a [`Schema`].
//!
//! Config types ignore unrecognized keys during deserialization, so the
//! deserialized value preserves no record of dropped keys.
//! [`strip_unknown_fields`] walks the raw JSON value against the type's
//! [`Schema`] to detect and remove them.

use std::collections::BTreeMap;

use schematic::{
    Schema, SchemaType,
    schema::{LiteralValue, ReferenceType, SchemaField, StructType, UnionType},
};
use serde_json::{Map, Value};

/// Recursively strip JSON object keys that are not present in `schema`.
///
/// Walks structs, arrays, and maps, removing object keys absent from the
/// matching [`SchemaType::Struct`].
/// Follows [`SchemaType::Reference`] to its enclosing named schema so
/// self-referential types are walked to any depth.
/// Skips scalar leaves, enums, and [`SchemaType::Unknown`] values (such as
/// free-form tool `options`).
///
/// Unions are walked only when a single variant unambiguously matches the
/// value; ambiguous unions are left untouched to avoid stripping valid data.
///
/// Returns the removed keys.
pub fn strip_unknown_fields(value: &mut Value, schema: &Schema) -> Stripped {
    let mut stripped = Stripped::default();
    strip_schema(value, schema, &mut Vec::new(), &mut stripped);
    stripped
}

/// Tracks the current traversal path and records keys removed by
/// [`strip_unknown_fields`].
#[derive(Debug, Default)]
pub struct Stripped {
    /// Keys and array indices from the root to the current node.
    path: Vec<String>,

    /// Paths of removed keys in traversal order.
    paths: Vec<Vec<String>>,
}

impl Stripped {
    /// Number of removed keys.
    #[must_use]
    pub const fn count(&self) -> usize {
        self.paths.len()
    }

    /// Paths of removed keys in traversal order.
    ///
    /// Each path contains the keys and array indices from the root to the
    /// removed key, ending with the key itself.
    #[must_use]
    pub fn paths(&self) -> &[Vec<String>] {
        &self.paths
    }

    /// Consume `self` and return the paths of removed keys; see
    /// [`Self::paths`].
    #[must_use]
    pub fn into_paths(self) -> Vec<Vec<String>> {
        self.paths
    }

    /// Group removed keys by the dotted path of their enclosing object.
    ///
    /// Keys removed from the root object are grouped under `.`.
    #[must_use]
    pub fn by_parent(&self) -> BTreeMap<String, Vec<String>> {
        let mut by_parent: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for path in &self.paths {
            let Some((name, parent)) = path.split_last() else {
                continue;
            };
            let parent = if parent.is_empty() {
                ".".to_owned()
            } else {
                parent.join(".")
            };

            by_parent.entry(parent).or_default().push(name.clone());
        }

        by_parent
    }

    /// Record `key` as removed from the object at the current path.
    fn record(&mut self, key: &str) {
        let mut path = self.path.clone();
        path.push(key.to_owned());

        self.paths.push(path);
    }
}

/// Enclosing named schemas on the current traversal stack, innermost last.
///
/// When a schema builder encounters a recursive type, it emits a
/// [`SchemaType::Reference`] naming an enclosing schema instead of expanding it
/// again.
type Enclosing<'a> = Vec<(&'a str, &'a Schema)>;

/// Walk `value` against `schema`, pushing named schemas onto `enclosing` for
/// reference resolution.
fn strip_schema<'a>(
    value: &mut Value,
    schema: &'a Schema,
    enclosing: &mut Enclosing<'a>,
    stripped: &mut Stripped,
) {
    let name = schema.name.as_deref();
    if let Some(name) = name {
        enclosing.push((name, schema));
    }

    strip_schema_type(value, &schema.ty, enclosing, stripped);

    if name.is_some() {
        enclosing.pop();
    }
}

/// Walk `value` against `ty`.
fn strip_schema_type<'a>(
    value: &mut Value,
    ty: &'a SchemaType,
    enclosing: &mut Enclosing<'a>,
    stripped: &mut Stripped,
) {
    match ty {
        SchemaType::Struct(struct_type) => {
            strip_struct_fields(value, struct_type, enclosing, stripped);
        }
        SchemaType::Array(array_type) => {
            strip_items(value, &array_type.items_type, enclosing, stripped);
        }
        SchemaType::Object(object_type) => {
            strip_map_values(value, &object_type.value_type, enclosing, stripped);
        }
        SchemaType::Union(union_type) => {
            if let Some(pair) = StrategyPair::of(union_type) {
                pair.strip(value, enclosing, stripped);
            } else if let Some(inner) = sole_matching_variant(union_type, value) {
                strip_schema(value, inner, enclosing, stripped);
            }
        }
        // Recursive types (such as `conversation.tools.<name>.parameters.<name>`
        // via `items` and `properties`) are described once and referenced by
        // name. Dispatching directly to `strip_schema_type` avoids re-resolving
        // the same reference and guarantees termination on finite JSON values.
        SchemaType::Reference(reference) => {
            if let Some(target) = resolve(reference, enclosing) {
                strip_schema_type(value, target, enclosing, stripped);
            }
        }
        _ => {}
    }
}

/// Resolve `reference` against the innermost matching schema in `enclosing`.
///
/// Returns `None` if no enclosing schema matches, leaving the value untouched.
fn resolve<'a>(reference: &ReferenceType, enclosing: &Enclosing<'a>) -> Option<&'a SchemaType> {
    enclosing
        .iter()
        .rev()
        .find(|(name, _)| *name == reference.name)
        .map(|&(_, schema)| &schema.ty)
}

/// Select the unique union variant that matches `value`, if unambiguous.
///
/// A union of one non-null type and `null` represents an `Option`, so any
/// non-null value selects that variant.
///
/// Internally tagged enums (such as an MCP server's transport) are matched by
/// their tag field literal.
///
/// Other multi-variant unions are disambiguated by JSON value shape.
/// For example, an object at `conversation.tools.<name>.enable` can only match
/// the `{ state, allow_toggle }` struct, not the boolean or string shorthands.
/// Ambiguous unions (such as two untagged structs) return `None` so valid data
/// is not stripped against the wrong variant.
///
/// Collections that support a `{ value, strategy }` wrapper are handled
/// separately by [`StrategyPair`].
fn sole_matching_variant<'a>(union_type: &'a UnionType, value: &Value) -> Option<&'a Schema> {
    let variants = || union_type.variants_types.iter().map(Box::as_ref);

    single(variants().filter(|variant| !variant.is_null()))
        .or_else(|| single(variants().filter(|variant| matches_struct_tag(&variant.ty, value))))
        .or_else(|| single(variants().filter(|variant| accepts(&variant.ty, value))))
}

/// Return `true` if `ty` is an internally tagged struct whose tag literal
/// matches `value`.
///
/// A struct is treated as tagged when it has at least one string-literal field,
/// and `value` matches when every such field in the object equals that literal.
fn matches_struct_tag(ty: &SchemaType, value: &Value) -> bool {
    let (SchemaType::Struct(struct_type), Value::Object(obj)) = (ty, value) else {
        return false;
    };

    let mut tags = struct_type
        .fields
        .iter()
        .filter_map(|(name, field)| match &field.schema.ty {
            SchemaType::Literal(literal) => match &literal.value {
                LiteralValue::String(tag) => Some((name, tag)),
                _ => None,
            },
            _ => None,
        })
        .peekable();

    tags.peek().is_some()
        && tags.all(|(name, tag)| obj.get(name).and_then(Value::as_str) == Some(tag.as_str()))
}

/// Return the underlying collection schema if `union_type` pairs a map or array
/// with a `{ value, strategy }` wrapper.
#[must_use]
pub(crate) fn strategy_collection(union_type: &UnionType) -> Option<&Schema> {
    StrategyPair::of(union_type).map(|pair| pair.collection)
}

/// A union pairing a plain map or array with its `{ value, strategy }` wrapper
/// (`MergeableMap` or `MergeableVec`).
///
/// Identified by having one collection variant and one struct or reference
/// variant, because repeated wrapper types appear as schema references without
/// inline fields.
struct StrategyPair<'a> {
    /// Plain map or array schema.
    collection: &'a Schema,

    /// `{ value, strategy }` wrapper struct or reference schema.
    wrapper: &'a Schema,
}

impl<'a> StrategyPair<'a> {
    /// Match `union_type` as a collection/wrapper pair, if applicable.
    fn of(union_type: &'a UnionType) -> Option<Self> {
        let variants = || {
            union_type
                .variants_types
                .iter()
                .map(Box::as_ref)
                .filter(|variant| !variant.is_null())
        };
        let is_collection =
            |schema: &Schema| matches!(schema.ty, SchemaType::Object(_) | SchemaType::Array(_));

        let collection = single(variants().filter(|variant| is_collection(variant)))?;
        let wrapper = single(variants().filter(|variant| !is_collection(variant)))?;

        matches!(wrapper.ty, SchemaType::Struct(_) | SchemaType::Reference(_)).then_some(Self {
            collection,
            wrapper,
        })
    }

    /// Return `true` if `value` uses the `{ value, strategy }` wrapper form
    /// rather than the plain collection form.
    ///
    /// Any JSON object wraps an array.
    /// Both a map and its wrapper serialize as objects, so the presence of both
    /// `value` and `strategy` keys distinguishes them (matching the wrapper's
    /// deserializer; see [`is_strategy_wrapper`]).
    fn wraps(&self, value: &Value) -> bool {
        match self.collection.ty {
            SchemaType::Array(_) => value.is_object(),
            _ => value.as_object().is_some_and(is_strategy_wrapper),
        }
    }

    /// Strip unknown keys from `value`, handling both the plain collection and
    /// the `{ value, strategy }` wrapper.
    fn strip(&self, value: &mut Value, enclosing: &mut Enclosing<'a>, stripped: &mut Stripped) {
        if !self.wraps(value) {
            strip_schema(value, self.collection, enclosing, stripped);
            return;
        }

        // Validate the wrapper's own fields against `self.wrapper`, then walk
        // the inner collection under `value` against `self.collection` at the
        // same path (omitting the `value` segment from reported paths).
        let entries = value.as_object_mut().and_then(|obj| obj.remove("value"));
        strip_schema(value, self.wrapper, enclosing, stripped);

        let Some(mut entries) = entries else {
            return;
        };
        strip_schema(&mut entries, self.collection, enclosing, stripped);
        if let Some(obj) = value.as_object_mut() {
            obj.insert("value".to_owned(), entries);
        }
    }
}

/// Return `true` if `obj` is a `{ value, strategy }` merge-strategy wrapper
/// rather than a plain map.
///
/// Requiring both `value` and `strategy` (matching the wrapper's deserializer)
/// ensures a plain map entry named `value` remains addressable.
fn is_strategy_wrapper(obj: &serde_json::Map<String, Value>) -> bool {
    obj.contains_key("value") && obj.contains_key("strategy")
}

/// Return the sole item from `variants` if the iterator yields exactly one.
fn single<'a>(mut variants: impl Iterator<Item = &'a Schema>) -> Option<&'a Schema> {
    match (variants.next(), variants.next()) {
        (Some(variant), None) => Some(variant),
        _ => None,
    }
}

/// Return `true` if `ty` can match the JSON shape of `value`.
///
/// Checks JSON shape only, ignoring string or numeric constraints.
/// `Union`, `Reference`, and `Unknown` match any value so they remain
/// candidates and prevent ambiguous unions from stripping valid data.
const fn accepts(ty: &SchemaType, value: &Value) -> bool {
    matches!(
        (ty, value),
        (SchemaType::Null, Value::Null)
            | (SchemaType::Boolean(_), Value::Bool(_))
            | (
                SchemaType::Integer(_) | SchemaType::Float(_),
                Value::Number(_)
            )
            | (
                SchemaType::String(_) | SchemaType::Enum(_) | SchemaType::Literal(_),
                Value::String(_),
            )
            | (SchemaType::Array(_) | SchemaType::Tuple(_), Value::Array(_))
            | (
                SchemaType::Struct(_) | SchemaType::Object(_),
                Value::Object(_)
            )
            | (
                SchemaType::Union(_) | SchemaType::Reference(_) | SchemaType::Unknown,
                _
            )
    )
}

/// Remove keys absent from `struct_type` and recurse into remaining fields.
///
/// Structs with a [`flatten`]ed map field absorb keys not claimed by explicit
/// fields (such as per-tool entries in `ToolsConfig`) and validate those
/// entries against the map's value schema.
///
/// [`flatten`]: schematic::schema::SchemaField::flatten
fn strip_struct_fields<'a>(
    value: &mut Value,
    struct_type: &'a StructType,
    enclosing: &mut Enclosing<'a>,
    stripped: &mut Stripped,
) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };

    let flattened = flattened_field_schema(struct_type);
    let entry_schema = flattened.and_then(map_value_schema);
    let has_flatten = struct_type.fields.values().any(|f| f.flatten);

    if !has_flatten {
        obj.retain(|key, _| {
            let known = struct_type.fields.contains_key(key);
            if !known {
                stripped.record(key);
            }
            known
        });
    }

    // When a flattened map uses a `{ value, strategy }` wrapper, `value` holds
    // the map entries and sibling wrapper keys (`strategy`, `dedup`, etc.) are
    // metadata rather than map entries.
    if has_flatten && is_strategy_wrapper(obj) {
        let wrapper = flattened.and_then(|schema| wrapper_struct(schema, enclosing));
        strip_flattened_wrapper(obj, struct_type, wrapper, entry_schema, enclosing, stripped);
        return;
    }

    for (key, child) in obj.iter_mut() {
        // A flattened field's Rust name is not a key in the serialized form, so
        // a JSON key matching that name is a map entry rather than the field.
        let schema = own_field_schema(struct_type, key).or(entry_schema);
        let Some(schema) = schema else {
            continue;
        };

        stripped.path.push(key.clone());
        strip_schema(child, schema, enclosing, stripped);
        stripped.path.pop();
    }
}

/// Walk a struct whose flattened map uses a `{ value, strategy }` wrapper.
///
/// Entries under `value` are walked at the struct's path (omitting `value` from
/// reported paths).
/// Other keys are matched against the struct's own non-flattened fields (such
/// as `"*"` defaults) and then against `wrapper`; any remaining keys are
/// removed and recorded.
fn strip_flattened_wrapper<'a>(
    obj: &mut Map<String, Value>,
    struct_type: &'a StructType,
    wrapper: Option<&'a StructType>,
    entry_schema: Option<&'a Schema>,
    enclosing: &mut Enclosing<'a>,
    stripped: &mut Stripped,
) {
    let mut unknown = vec![];

    for (key, child) in obj.iter_mut() {
        if key == "value" {
            if let Some(entry_schema) = entry_schema {
                strip_map_values(child, entry_schema, enclosing, stripped);
            }
            continue;
        }

        let schema = own_field_schema(struct_type, key).or_else(|| {
            let schema = wrapper?.fields.get(key).map(|field| &field.schema);
            if schema.is_none() {
                unknown.push(key.clone());
            }
            schema
        });
        let Some(schema) = schema else {
            continue;
        };

        stripped.path.push(key.clone());
        strip_schema(child, schema, enclosing, stripped);
        stripped.path.pop();
    }

    for key in unknown {
        stripped.record(&key);
        obj.remove(&key);
    }
}

/// Return the schema for non-flattened field `key` on `struct_type`.
fn own_field_schema<'a>(struct_type: &'a StructType, key: &str) -> Option<&'a Schema> {
    struct_type
        .fields
        .get(key)
        .filter(|field| !field.flatten)
        .map(|field| &field.schema)
}

/// Return the resolved [`StructType`] of the `{ value, strategy }` wrapper for
/// a mergeable map schema, resolving schema references via `enclosing`.
fn wrapper_struct<'a>(schema: &'a Schema, enclosing: &Enclosing<'a>) -> Option<&'a StructType> {
    let SchemaType::Union(union_type) = &schema.ty else {
        return None;
    };
    let wrapper = StrategyPair::of(union_type)?.wrapper;

    let ty = match &wrapper.ty {
        SchemaType::Reference(reference) => resolve(reference, enclosing)?,
        ty => ty,
    };

    match ty {
        SchemaType::Struct(struct_type) => Some(struct_type),
        _ => None,
    }
}

/// Return the schema of a struct's sole flattened field, if it has exactly one.
///
/// Returns `None` when a struct flattens zero or multiple fields, because
/// leftover keys cannot be unambiguously attributed to one schema.
fn flattened_field_schema(struct_type: &StructType) -> Option<&Schema> {
    let mut flattened = struct_type
        .fields
        .values()
        .filter(|field| field.flatten)
        .map(Box::as_ref);

    match (flattened.next(), flattened.next()) {
        (Some(SchemaField { schema, .. }), None) => Some(schema),
        _ => None,
    }
}

/// Return the value schema of a plain or mergeable map.
///
/// For a union pairing a plain map with a strategy wrapper, selects the plain
/// map variant's value schema.
fn map_value_schema(schema: &Schema) -> Option<&Schema> {
    /// The value schema of a map type.
    fn value_type(ty: &SchemaType) -> Option<&Schema> {
        match ty {
            SchemaType::Object(object_type) => Some(&object_type.value_type),
            _ => None,
        }
    }

    match &schema.ty {
        SchemaType::Union(union_type) => union_type
            .variants_types
            .iter()
            .find_map(|variant| value_type(&variant.ty)),
        ty => value_type(ty),
    }
}

/// Walk each element of an array against the item schema.
fn strip_items<'a>(
    value: &mut Value,
    items_schema: &'a Schema,
    enclosing: &mut Enclosing<'a>,
    stripped: &mut Stripped,
) {
    let Some(items) = value.as_array_mut() else {
        return;
    };

    for (index, item) in items.iter_mut().enumerate() {
        stripped.path.push(index.to_string());
        strip_schema(item, items_schema, enclosing, stripped);
        stripped.path.pop();
    }
}

/// Walk each value of a map against the map's value schema.
///
/// Keys are entries, not fields, so none of them are stripped.
fn strip_map_values<'a>(
    value: &mut Value,
    value_schema: &'a Schema,
    enclosing: &mut Enclosing<'a>,
    stripped: &mut Stripped,
) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };

    for (key, child) in obj.iter_mut() {
        stripped.path.push(key.clone());
        strip_schema(child, value_schema, enclosing, stripped);
        stripped.path.pop();
    }
}

#[cfg(test)]
#[path = "strip_tests.rs"]
mod tests;
