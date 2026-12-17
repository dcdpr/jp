//! Remove the keys of a JSON value that a schema has no field for.
//!
//! A config type ignores an input key it has no field for, so the typed value
//! says nothing about what was written and dropped.
//! [`strip_unknown_fields`] finds those keys by walking the raw value alongside
//! the type's [`Schema`], and removes them.

use std::collections::BTreeMap;

use schematic::{
    Schema, SchemaType,
    schema::{LiteralValue, ReferenceType, SchemaField, StructType, UnionType},
};
use serde_json::Value;

/// Recursively strip JSON object keys that don't exist in the schema.
///
/// Walks structs, arrays, and maps, removing object keys that the matching
/// [`SchemaType::Struct`] has no field for.
/// A [`SchemaType::Reference`] is followed to the type it names, so a
/// self-referential type is walked to whatever depth the value goes.
/// Values the schema describes as none of those (leaves, enums, and anything
/// typed [`SchemaType::Unknown`], such as a tool's free-form `options`) are
/// left untouched.
///
/// A union is walked as the one variant that could hold the value in hand.
/// When two variants could, the union is left alone: the value could belong to
/// either, and stripping it against the wrong one deletes valid data.
///
/// Returns the removed keys.
pub fn strip_unknown_fields(value: &mut Value, schema: &Schema) -> Stripped {
    let mut stripped = Stripped::default();
    strip_schema(value, schema, &mut Vec::new(), &mut stripped);
    stripped
}

/// The keys a strip removed, and where the walk currently is.
#[derive(Debug, Default)]
pub struct Stripped {
    /// The keys and array indices leading from the root to the value being
    /// walked.
    path: Vec<String>,

    /// The path of each removed key, in the order the walk met them.
    paths: Vec<Vec<String>>,
}

impl Stripped {
    /// How many keys were removed.
    #[must_use]
    pub const fn count(&self) -> usize {
        self.paths.len()
    }

    /// The path of each removed key, in the order the walk met them.
    ///
    /// A path holds the keys and array indices leading from the root to the
    /// removed key, ending in the key itself.
    #[must_use]
    pub fn paths(&self) -> &[Vec<String>] {
        &self.paths
    }

    /// The path of each removed key; see [`Self::paths`].
    #[must_use]
    pub fn into_paths(self) -> Vec<Vec<String>> {
        self.paths
    }

    /// Removed keys, by the dotted path of the object that held them.
    ///
    /// Keys removed from the root object are listed under `.`.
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

/// The named schemas enclosing the current position, innermost last.
///
/// A schema builder that meets a type it is already describing emits a
/// [`SchemaType::Reference`] to that type's name instead of expanding it again,
/// so a reference always names one of these.
type Enclosing<'a> = Vec<(&'a str, &'a Schema)>;

/// Walk a value against a schema, recording the schema's name for any reference
/// below it to resolve against.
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

/// Walk a value against a schema's shape.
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
        // A recursive type (`conversation.tools.<name>.parameters.<name>` is
        // the one that reaches disk, through `items` and `properties`) is
        // described once and referred to by name below that.
        //
        // Resolving to the named schema's shape rather than back through
        // [`strip_schema`] keeps a reference from resolving to another
        // reference, so this cannot cycle without descending into the value.
        SchemaType::Reference(reference) => {
            if let Some(target) = resolve(reference, enclosing) {
                strip_schema_type(value, target, enclosing, stripped);
            }
        }
        _ => {}
    }
}

/// The shape of the innermost enclosing schema a reference names.
///
/// `None` for a name that is not enclosing, which no schema this walks should
/// produce; the value is left untouched rather than guessed at.
fn resolve<'a>(reference: &ReferenceType, enclosing: &Enclosing<'a>) -> Option<&'a SchemaType> {
    enclosing
        .iter()
        .rev()
        .find(|(name, _)| *name == reference.name)
        .map(|&(_, schema)| &schema.ty)
}

/// The one variant of a union to walk `value` against, if there is one.
///
/// A union of one type and null is an `Option`, and the value selects that type
/// by being present at all, whatever shape it arrived in.
///
/// An internally tagged enum, such as an MCP server's transport, is told apart
/// by its tag: the table's `type` names the one variant whose tag field holds
/// that literal.
///
/// Any other union with several real variants is separated by shape.
/// A table written at `conversation.tools.<name>.enable` can only be the `{
/// state, allow_toggle }` struct, never the bool or the legacy strings beside
/// it.
/// Ambiguity there yields `None` rather than a guess, so a union of two
/// untagged tables is left untouched.
///
/// A collection that can state its merge strategy is not chosen here; see
/// [`StrategyPair`].
fn sole_matching_variant<'a>(union_type: &'a UnionType, value: &Value) -> Option<&'a Schema> {
    let variants = || union_type.variants_types.iter().map(Box::as_ref);

    sole(variants().filter(|variant| !variant.is_null()))
        .or_else(|| sole(variants().filter(|variant| names_its_tag(&variant.ty, value))))
        .or_else(|| sole(variants().filter(|variant| accepts(&variant.ty, value))))
}

/// Whether `ty` is a tagged struct whose tag `value` carries.
///
/// A struct is tagged when a field holds a string literal, which is how the
/// schema describes the tag of an internally tagged enum's variant.
/// `value` carries the tag when every such field of it holds that literal.
fn names_its_tag(ty: &SchemaType, value: &Value) -> bool {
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

/// The collection of a union that pairs a map or a list with the wrapper
/// stating how it merges, if `union_type` is one.
///
/// The collection is where the wrapper's entries sit: a path through the
/// wrapper is the path through the plain collection.
#[must_use]
pub(crate) fn strategy_collection(union_type: &UnionType) -> Option<&Schema> {
    StrategyPair::of(union_type).map(|pair| pair.collection)
}

/// A union of a collection and the wrapper that holds it under `value`, beside
/// the strategy it merges by: a `MergeableMap` or a `MergeableVec`.
///
/// The pair is recognised by one side being a map or a list rather than by the
/// wrapper's own fields: the wrapper type is described once and referred to by
/// name wherever it appears again, so most of its uses are a reference with no
/// fields to inspect.
struct StrategyPair<'a> {
    /// The plain map or list.
    collection: &'a Schema,

    /// The struct holding the collection under `value`.
    wrapper: &'a Schema,
}

impl<'a> StrategyPair<'a> {
    /// The pair `union_type` is, if it is one.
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

        let collection = sole(variants().filter(|variant| is_collection(variant)))?;
        let wrapper = sole(variants().filter(|variant| !is_collection(variant)))?;

        matches!(wrapper.ty, SchemaType::Struct(_) | SchemaType::Reference(_)).then_some(Self {
            collection,
            wrapper,
        })
    }

    /// Whether `value` is the wrapper rather than the plain collection.
    ///
    /// A list's wrapper is any table, since a list is never one.
    /// A map and its wrapper are both tables, so the keys decide, the way the
    /// wrapper's own deserializer decides (see [`states_a_strategy`]).
    fn wraps(&self, value: &Value) -> bool {
        match self.collection.ty {
            SchemaType::Array(_) => value.is_object(),
            _ => value.as_object().is_some_and(states_a_strategy),
        }
    }

    /// Walk `value` as the collection, or as the wrapper holding it.
    fn strip(&self, value: &mut Value, enclosing: &mut Enclosing<'a>, stripped: &mut Stripped) {
        if !self.wraps(value) {
            strip_schema(value, self.collection, enclosing, stripped);
            return;
        }

        // The wrapper's own keys are walked against the wrapper, and the
        // collection under `value` against the collection, at the wrapper's
        // path: `value` is how the strategy is written, not a part of the path
        // a key inside it is named by.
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

/// Whether an object is a collection that states its own merge strategy, rather
/// than the collection itself.
///
/// Both reach disk as a table, so the keys decide: the wrapper carries `value`
/// beside `strategy`, which is how its own deserializer tells them apart.
/// An entry named `value` needs the sibling `strategy` before it reads as the
/// wrapper, so a tool called `value` stays addressable.
fn states_a_strategy(obj: &serde_json::Map<String, Value>) -> bool {
    obj.contains_key("value") && obj.contains_key("strategy")
}

/// The only item an iterator yields, if it yields exactly one.
fn sole<'a>(mut variants: impl Iterator<Item = &'a Schema>) -> Option<&'a Schema> {
    match (variants.next(), variants.next()) {
        (Some(variant), None) => Some(variant),
        _ => None,
    }
}

/// Whether a schema could describe a JSON value of this shape.
///
/// Only consulted for a union with more than one variant that isn't null, so a
/// value whose shape matches nothing leaves that union alone rather than
/// selecting badly.
///
/// Shape only: a string schema accepts every string, whatever its constraints.
/// A union and an unknown could hold anything, so they accept everything, which
/// makes them count as candidates and pushes the enclosing union towards being
/// left alone.
///
/// A reference counts for the same reason without being resolved: the shape it
/// names matters only once a variant has been chosen, and resolving one here
/// would need the enclosing schemas that [`strip_schema_type`] carries.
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

/// Remove the keys of an object that a struct schema has no field for, then
/// recurse into the rest.
///
/// A struct with a [`flatten`]ed map field absorbs every key its explicit field
/// map doesn't claim (per-tool overrides in `ToolsConfig` are the case in
/// point), so at that level nothing is unknown and the leftover keys are walked
/// against the map's value schema instead.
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

    // A flattened map stating a strategy puts the wrapper's own keys where
    // entries otherwise sit: `value` holds the map, and the metadata beside it
    // says how it merges rather than naming an entry. Walking those keys as
    // entries would take the map for a single one and delete every key in it.
    let wrapped = has_flatten && states_a_strategy(obj);

    for (key, child) in obj.iter_mut() {
        // The entries are named at the struct's own path: `value` is how the
        // strategy is written, not a part of the path.
        if wrapped && key == "value" {
            if let Some(entry_schema) = entry_schema {
                strip_map_values(child, entry_schema, enclosing, stripped);
            }
            continue;
        }

        // The flattened field's own name is not a key in the serialized form,
        // so a key matching it is an entry of the map it flattens, not that
        // field. The struct's own fields, such as the `"*"` defaults, still sit
        // beside a wrapper, where any other key is the wrapper's metadata.
        let field = struct_type
            .fields
            .get(key)
            .filter(|field| !field.flatten)
            .map(|field| &field.schema);
        let schema = if wrapped {
            field
        } else {
            field.or(entry_schema)
        };
        let Some(schema) = schema else {
            continue;
        };

        stripped.path.push(key.clone());
        strip_schema(child, schema, enclosing, stripped);
        stripped.path.pop();
    }
}

/// The value schema of a struct's single flattened map field, if it has one.
///
/// `None` for a struct that flattens nothing, flattens more than one field, or
/// flattens something other than a map.
/// In each of those cases the shape of a leftover key is not knowable, and
/// walking it against the wrong schema would delete valid data.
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

/// The schema of a map's values, for a map written either plainly or with a
/// stated merge strategy.
///
/// A map that can state one is a union of the plain map and the wrapper holding
/// it under `value`.
/// Flattened, its entries are sibling keys of the struct around it, which is
/// the plain map's shape, so that is the variant their values are walked
/// against.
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
