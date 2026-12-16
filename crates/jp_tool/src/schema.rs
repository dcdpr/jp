//! Reading and validating a tool's parameter schema.
//!
//! A tool's parameters are one JSON Schema object, held as its source declared
//! it.
//! For an MCP tool, that is the server's `inputSchema` with configured
//! overrides applied and boolean `true` subschemas normalized to `{}`; for a
//! local or built-in tool, it is generated from configuration.
//! Nothing else rewrites it: adapting a schema to what a given API accepts is
//! the responsibility of that provider.
//!
//! [`Node`] is the read-only view used by argument handling and validation.
//! It follows same-document `$ref` pointers while reading, so a referenced enum
//! or nested object answers questions the same way an inline one does.
//!
//! Building a schema from configuration lives with the configuration types;
//! this module only reads and checks one that already exists.

use std::borrow::Cow;

use serde_json::{Map, Value};

use crate::Error;

/// JSON types a tool parameter may declare.
const SUPPORTED_TYPES: &[&str] = &[
    "array", "boolean", "integer", "null", "number", "object", "string",
];

/// Bound on `$ref` expansion while reading, so a self-referential schema
/// terminates.
const MAX_REF_HOPS: usize = 32;

/// Validate a tool's parameters schema.
///
/// Rejects the shapes that no provider can act on, and the ones that contradict
/// themselves: unusable types, arrays with no item schema, `items` or
/// `properties` on a type that cannot carry them, duplicate or ill-typed enum
/// values, and defaults the schema itself forbids.
///
/// # Errors
///
/// Returns [`Error::InvalidSchema`], naming the offending path.
pub fn validate(path: &str, schema: &Value) -> Result<(), Error> {
    let root = Node::root(schema);
    for (name, property) in root.properties() {
        validate_node(&format!("{path}.{name}"), &property, &mut vec![])?;
    }

    Ok(())
}

/// Validate one node, tracking which definitions the walk is already inside.
///
/// A recursive schema is legal, and providers that reject it say so themselves.
/// Re-entering a definition already on the path adds nothing, so the walk stops
/// there instead of expanding forever.
fn validate_node(path: &str, node: &Node<'_>, visiting: &mut Vec<String>) -> Result<(), Error> {
    if let Some(origin) = node.origin() {
        if visiting.iter().any(|seen| seen == origin) {
            return Ok(());
        }
        visiting.push(origin.to_owned());
    }

    let result = validate_node_inner(path, node, visiting);

    if node.origin().is_some() {
        visiting.pop();
    }

    result
}

fn validate_node_inner(
    path: &str,
    node: &Node<'_>,
    visiting: &mut Vec<String>,
) -> Result<(), Error> {
    let types = node.types();
    // A schema with no `type` keyword accepts any value, and constrains
    // nothing that could contradict its `items`, `properties`, `enum` or
    // `default`. A `type` that is present but empty or unrecognised, and a
    // `$ref` that could not be followed, remain malformed.
    let unconstrained = node.is_unconstrained();
    if !unconstrained {
        validate_types(path, &types)?;
    }

    let items = node.items();
    if types.iter().any(|type_| type_ == "array") && items.is_none() {
        return Err(Error::InvalidSchema {
            path: format!("{path}.items"),
            message: "array schemas must declare an item schema".to_owned(),
        });
    }

    if let Some(items) = &items {
        if !unconstrained && !types.iter().any(|type_| type_ == "array") {
            return Err(Error::InvalidSchema {
                path: format!("{path}.items"),
                message: format!(
                    "`items` requires an array type, but the schema requires {}",
                    format_types(&types)
                ),
            });
        }
        validate_node(&format!("{path}.items"), items, visiting)?;
    }

    let properties = node.properties();
    if !unconstrained && !properties.is_empty() && !types.iter().any(|type_| type_ == "object") {
        return Err(Error::InvalidSchema {
            path: format!("{path}.properties"),
            message: format!(
                "`properties` requires an object type, but the schema requires {}",
                format_types(&types)
            ),
        });
    }
    for (name, property) in properties {
        validate_node(&format!("{path}.properties.{name}"), &property, visiting)?;
    }

    let enumeration = node.enumeration();
    for (index, value) in enumeration.iter().enumerate() {
        if enumeration[..index].contains(value) {
            return Err(Error::InvalidSchema {
                path: format!("{path}.enum"),
                message: format!("enum values must be unique; duplicate value {value}"),
            });
        }

        if node.accepts_type(value) {
            validate_value(&format!("{path}.enum[{index}]"), value, node, "enum value")?;
            continue;
        }

        let hint = if types.iter().any(|type_| type_ == "array") && !value.is_array() {
            format!("; use `{path}.items.enum` to constrain array elements")
        } else {
            String::new()
        };
        return Err(Error::InvalidSchema {
            path: format!("{path}.enum"),
            message: format!(
                "enum value {value} has type {}, but the schema requires {}{hint}",
                value_type(value),
                format_types(&types),
            ),
        });
    }

    if let Some(default) = node.default() {
        validate_value(&format!("{path}.default"), default, node, "default value")?;
    }

    Ok(())
}

/// Validate a schema-declared value against the node it appears in.
///
/// Applies the node's type and `enum`, then recurses into array elements and
/// object properties so nested constraints are enforced at every depth.
/// `subject` names what is being checked (`default value`, `enum value`) for
/// the error message.
fn validate_value(path: &str, value: &Value, node: &Node<'_>, subject: &str) -> Result<(), Error> {
    if !node.accepts_type(value) {
        return Err(Error::InvalidSchema {
            path: path.to_owned(),
            message: format!(
                "{subject} {value} has type {}, but the schema requires {}",
                value_type(value),
                format_types(&node.types())
            ),
        });
    }

    let enumeration = node.enumeration();
    if !enumeration.is_empty() && !enumeration.contains(value) {
        return Err(Error::InvalidSchema {
            path: path.to_owned(),
            message: format!("{subject} {value} is not allowed by the enum"),
        });
    }

    if let (Value::Array(values), Some(items)) = (value, node.items()) {
        for (index, value) in values.iter().enumerate() {
            validate_value(&format!("{path}[{index}]"), value, &items, subject)?;
        }
    }

    if let Value::Object(values) = value {
        for (name, property) in node.properties() {
            let Some(value) = values.get(&name) else {
                if node.is_required(&name) {
                    return Err(Error::InvalidSchema {
                        path: format!("{path}.{name}"),
                        message: format!("{subject} is missing required property `{name}`"),
                    });
                }
                continue;
            };
            validate_value(&format!("{path}.{name}"), value, &property, subject)?;
        }
    }

    Ok(())
}

/// Check that a type declaration names usable, non-repeating JSON types.
///
/// # Errors
///
/// Returns [`Error::InvalidSchema`] for an empty, unsupported, or duplicated
/// type.
pub fn validate_types(path: &str, types: &[String]) -> Result<(), Error> {
    if types.is_empty() {
        return Err(Error::InvalidSchema {
            path: format!("{path}.type"),
            message: "schema does not declare a supported type".to_owned(),
        });
    }

    for (index, type_) in types.iter().enumerate() {
        if !SUPPORTED_TYPES.contains(&type_.as_str()) {
            return Err(Error::InvalidSchema {
                path: format!("{path}.type"),
                message: format!("unsupported JSON type `{type_}`"),
            });
        }
        if types[..index].contains(type_) {
            return Err(Error::InvalidSchema {
                path: format!("{path}.type"),
                message: format!("type values must be unique; duplicate type `{type_}`"),
            });
        }
    }

    Ok(())
}

/// Whether the schema leaves a value open: either the JSON type, or the keys of
/// an object (see [`Node::is_open_object`]).
///
/// The root counts when it admits keys beyond its declared ones, and its
/// composition branches are walked like its properties.
/// A root that declares no properties does not count on that ground alone, so a
/// tool with no parameters stays closed.
///
/// Walks properties, array items, and `anyOf`, `oneOf` and `allOf` branches,
/// reading through `$ref` the way [`Node`] does, and stops at a definition
/// already on the path so a recursive schema terminates.
/// A node that composes branches is open when one of its branches is, not
/// merely because it declares no `type` of its own.
#[must_use]
pub fn has_unconstrained_node(schema: &Value) -> bool {
    let root = Node::root(schema);
    let mut visiting = vec![];

    root.admits_extra_keys()
        || root
            .branches()
            .iter()
            .any(|branch| is_open(branch, &mut visiting))
        || root
            .properties()
            .iter()
            .any(|(_, property)| is_open(property, &mut visiting))
}

fn is_open(node: &Node<'_>, visiting: &mut Vec<String>) -> bool {
    if let Some(origin) = node.origin() {
        if visiting.iter().any(|seen| seen == origin) {
            return false;
        }
        visiting.push(origin.to_owned());
    }

    let branches = node.branches();
    let open = (branches.is_empty() && node.is_unconstrained())
        || node.is_open_object()
        || branches.iter().any(|branch| is_open(branch, visiting))
        || node.items().is_some_and(|items| is_open(&items, visiting))
        || node
            .properties()
            .iter()
            .any(|(_, property)| is_open(property, visiting));

    if node.origin().is_some() {
        visiting.pop();
    }

    open
}

/// Expand every same-document `$ref` and drop the definitions block.
///
/// For providers that cannot follow references.
/// A reference that cannot be resolved, or one that revisits a definition
/// already being expanded, is left in place: a recursive type has no finite
/// expansion, and dropping the node would be worse than forwarding something
/// the API can reject.
#[must_use]
pub fn inline(schema: &Value) -> Value {
    let mut inlined = inline_node(schema, schema, &mut vec![]);
    if let Some(object) = inlined.as_object_mut() {
        object.remove("$defs");
        object.remove("definitions");
    }

    inlined
}

fn inline_node(node: &Value, root: &Value, expanding: &mut Vec<String>) -> Value {
    let pointer = pointer_of(node);
    if let Some(pointer) = &pointer {
        if expanding.contains(pointer) {
            return node.clone();
        }
        expanding.push(pointer.clone());
    }

    let resolved = resolve(node, root);
    let expanded = match resolved.as_object() {
        Some(object) => Value::Object(
            object
                .iter()
                .map(|(key, value)| {
                    let value = match value {
                        Value::Object(_) => inline_node(value, root, expanding),
                        Value::Array(values) => Value::Array(
                            values
                                .iter()
                                .map(|value| inline_node(value, root, expanding))
                                .collect(),
                        ),
                        other => other.clone(),
                    };
                    (key.clone(), value)
                })
                .collect(),
        ),
        None => resolved.into_owned(),
    };

    if pointer.is_some() {
        expanding.pop();
    }

    expanded
}

/// A read-only view of one schema node, resolving `$ref` as it reads.
#[derive(Debug, Clone)]
pub struct Node<'a> {
    root: &'a Value,
    node: Cow<'a, Value>,
    origin: Option<String>,
}

impl<'a> Node<'a> {
    /// View a whole parameters schema, where `$ref` pointers resolve against
    /// the same document.
    #[must_use]
    pub fn root(schema: &'a Value) -> Self {
        Self {
            root: schema,
            node: resolve(schema, schema),
            origin: pointer_of(schema),
        }
    }

    /// The `$ref` pointer this node was reached through, when it was one.
    #[must_use]
    pub fn origin(&self) -> Option<&str> {
        self.origin.as_deref()
    }

    /// View a nested node, resolving it against the same document.
    ///
    /// The node is cloned because resolving a `$ref` produces a new value that
    /// cannot borrow from the parent.
    #[must_use]
    pub fn child(&self, node: &Value) -> Node<'a> {
        Node {
            root: self.root,
            node: Cow::Owned(resolve(node, self.root).into_owned()),
            origin: pointer_of(node),
        }
    }

    /// JSON types this node accepts.
    #[must_use]
    pub fn types(&self) -> Vec<String> {
        match self.node.get("type") {
            Some(Value::String(type_)) => vec![type_.clone()],
            Some(Value::Array(types)) => types
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            _ => vec![],
        }
    }

    /// Whether this node leaves the JSON type of its value open.
    ///
    /// A schema object with no `type` keyword accepts any value, which is how a
    /// server declares a free-form parameter.
    /// Anything else that reads as declaring no type is not open, because what
    /// it declares is unknown rather than unrestricted: a `$ref` that could not
    /// be followed, a boolean schema, or a non-schema value such as a `null`
    /// left in a `properties` map.
    #[must_use]
    pub fn is_unconstrained(&self) -> bool {
        self.node.is_object() && self.node.get("type").is_none() && self.node.get("$ref").is_none()
    }

    /// Whether this node is an object schema without a fixed, non-empty set of
    /// keys.
    ///
    /// That is an object that declares no properties (the `properties` keyword
    /// is missing or empty), which is how a schema declares a free-form JSON
    /// object, or one whose `additionalProperties` is anything other than
    /// `false`, which admits keys beyond the declared ones, as a map type does.
    ///
    /// An object declaring no properties counts even when it sets
    /// `additionalProperties: false`.
    /// The only value it accepts is `{}`, so a strict schema adds nothing, and
    /// OpenAI's strict mode rejects the form without a `properties` keyword.
    /// An object that lists properties and says nothing about
    /// `additionalProperties` does not count: its declared keys are its shape.
    #[must_use]
    pub fn is_open_object(&self) -> bool {
        if !self.types().iter().any(|type_| type_ == "object") {
            return false;
        }

        !self.has_properties() || self.admits_extra_keys()
    }

    /// Whether `additionalProperties` is set to anything other than `false`.
    fn admits_extra_keys(&self) -> bool {
        self.node
            .get("additionalProperties")
            .is_some_and(|additional| additional != &Value::Bool(false))
    }

    /// Whether a value satisfies this node's declared types.
    ///
    /// Ignores every other constraint the node carries; [`permits`] applies
    /// those too.
    /// A node that declares no type accepts every value.
    ///
    /// [`permits`]: Self::permits
    #[must_use]
    pub fn accepts_type(&self, value: &Value) -> bool {
        if self.is_unconstrained() {
            return true;
        }

        let types = self.types();
        let has = |type_: &str| types.iter().any(|candidate| candidate == type_);

        match value {
            Value::Null => has("null"),
            Value::Bool(_) => has("boolean"),
            Value::Number(number) => {
                has("number") || (has("integer") && (number.is_i64() || number.is_u64()))
            }
            Value::String(_) => has("string"),
            Value::Array(_) => has("array"),
            Value::Object(_) => has("object"),
        }
    }

    /// Whether a value satisfies every constraint this node declares.
    ///
    /// A value must match the declared types, and appear in the `enum` when
    /// there is one.
    #[must_use]
    pub fn permits(&self, value: &Value) -> bool {
        if !self.accepts_type(value) {
            return false;
        }

        let enumeration = self.enumeration();
        enumeration.is_empty() || enumeration.contains(value)
    }

    /// The value inserted when the argument is omitted.
    #[must_use]
    pub fn default(&self) -> Option<&Value> {
        // The borrow has to come from the node itself, which `Cow` owns when a
        // `$ref` was inlined, so match rather than returning through the Cow.
        match &self.node {
            Cow::Borrowed(node) => node.get("default"),
            Cow::Owned(node) => node.get("default"),
        }
    }

    /// Values this node accepts, empty when unconstrained.
    #[must_use]
    pub fn enumeration(&self) -> Vec<Value> {
        self.node
            .get("enum")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    /// The schema applied to each array element.
    #[must_use]
    pub fn items(&self) -> Option<Node<'a>> {
        self.node.get("items").map(|items| self.child(items))
    }

    /// The `anyOf`, `oneOf` and `allOf` branches of this node, in that order.
    fn branches(&self) -> Vec<Node<'a>> {
        ["anyOf", "oneOf", "allOf"]
            .iter()
            .filter_map(|key| self.node.get(*key).and_then(Value::as_array))
            .flatten()
            .map(|branch| self.child(branch))
            .collect()
    }

    /// The schemas for this node's object properties, in declaration order.
    #[must_use]
    pub fn properties(&self) -> Vec<(String, Node<'a>)> {
        self.node
            .get("properties")
            .and_then(Value::as_object)
            .map_or_default(|properties| {
                properties
                    .iter()
                    .map(|(name, node)| (name.clone(), self.child(node)))
                    .collect()
            })
    }

    /// Whether this node lists `name` among its required properties.
    #[must_use]
    pub fn is_required(&self, name: &str) -> bool {
        required_names(&self.node).contains(&name)
    }

    /// The description sent to the model for this node.
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        match &self.node {
            Cow::Borrowed(node) => node.get("description"),
            Cow::Owned(node) => node.get("description"),
        }
        .and_then(Value::as_str)
    }

    /// Whether this node declares any property.
    #[must_use]
    pub fn has_properties(&self) -> bool {
        self.node
            .get("properties")
            .and_then(Value::as_object)
            .is_some_and(|properties| !properties.is_empty())
    }
}

impl PartialEq for Node<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.node == other.node
    }
}

/// Follow same-document `$ref` pointers, merging sibling keys over the target.
///
/// Sibling keys win, per JSON Schema 2020-12.
/// A pointer that leaves the document or revisits one already followed is left
/// in place, so reading degrades to "this node declares nothing" rather than
/// looping.
fn resolve<'a>(node: &'a Value, root: &Value) -> Cow<'a, Value> {
    let mut current = Cow::Borrowed(node);
    let mut seen: Vec<String> = vec![];

    while let Some(pointer) = current.get("$ref").and_then(Value::as_str) {
        let pointer = pointer.to_owned();
        if seen.len() >= MAX_REF_HOPS || seen.contains(&pointer) {
            break;
        }

        let Some(target) = follow_pointer(&pointer, root) else {
            break;
        };

        let mut merged = target;
        for (key, value) in current.as_object().into_iter().flatten() {
            if key != "$ref" {
                merged.insert(key.clone(), value.clone());
            }
        }

        seen.push(pointer);
        current = Cow::Owned(Value::Object(merged));
    }

    current
}

fn pointer_of(node: &Value) -> Option<String> {
    node.get("$ref").and_then(Value::as_str).map(str::to_owned)
}

/// Look up a same-document JSON pointer, such as `#/$defs/EntryType`.
///
/// Returns `None` for a pointer that leaves the document, does not parse, or
/// names no schema object.
#[must_use]
pub fn follow_pointer(pointer: &str, root: &Value) -> Option<Map<String, Value>> {
    let mut current = root;
    for segment in pointer_segments(pointer)? {
        current = current.get(segment.as_str())?;
    }

    current.as_object().cloned()
}

/// The keys a same-document `$ref` pointer walks, unescaped: `#` walks none,
/// and `#/$defs/a~1b` walks `$defs`, then `a/b`.
///
/// The fragment is percent-decoded before its `~1` and `~0` escapes are, as RFC
/// 6901 orders it for a pointer inside a URI.
/// Returns `None` for a pointer into another document, or one that does not
/// decode.
#[must_use]
pub fn pointer_segments(pointer: &str) -> Option<Vec<String>> {
    let fragment = percent_decode(pointer.strip_prefix('#')?)?;
    if fragment.is_empty() {
        return Some(vec![]);
    }

    let segments = fragment
        .strip_prefix('/')?
        .split('/')
        .map(|segment| segment.replace("~1", "/").replace("~0", "~"))
        .collect();

    Some(segments)
}

/// The base of the two digits in a `%XX` escape.
const PERCENT_ESCAPE_RADIX: u32 = 16;

/// Decode `%XX` escapes, or `None` when an escape is malformed or the result is
/// not UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'%' {
            let hex = str::from_utf8(tail.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(hex, PERCENT_ESCAPE_RADIX).ok()?);
            rest = tail.get(2..)?;
        } else {
            bytes.push(byte);
            rest = tail;
        }
    }

    String::from_utf8(bytes).ok()
}

/// The property names a schema object lists as required.
#[must_use]
pub fn required_names(schema: &Value) -> Vec<&str> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// Merge a user-provided description with the one the source declared.
///
/// A user description containing `{{description}}` has the source's text
/// substituted in; otherwise the user's text wins outright.
/// With no user description the source's is kept as-is.
#[must_use]
pub fn merge_description(user: Option<String>, source: Option<&str>) -> Option<String> {
    match (user, source) {
        (None, Some(source)) => Some(source.to_owned()),
        // TODO: should use `minijinja` instead of raw string replacement.
        (Some(user), Some(source)) => Some(user.replace("{{description}}", source)),
        (Some(user), None) => Some(user),
        (None, None) => None,
    }
}

fn value_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_i64() || number.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Render a type declaration for a diagnostic, as `string or null`.
#[must_use]
pub fn format_types(types: &[String]) -> String {
    types.join(" or ")
}

#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
