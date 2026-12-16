//! Rewrites that apply to every node of a schema.
//!
//! [`drop_noise`] removes what tells the model nothing.
//! [`restrict_keywords`] enforces a keyword allowlist, moving every keyword the
//! list does not accept into the node's description as a hint the model still
//! reads.
//! [`const_as_enum`] and [`property_ordering`] are the rewrites a dialect can
//! ask for on top.

use serde_json::{Map, Value};

use super::{Hints, MAX_HINT_CHARS};

/// One keyword a provider accepts on a schema node.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Keyword {
    pub name: &'static str,

    /// Whether the provider accepts this value for the keyword.
    ///
    /// A value it does not accept becomes a hint, the same as a keyword the
    /// provider does not list.
    pub accepts: fn(&Value) -> bool,

    /// The node types the keyword is accepted on, or every type when empty.
    pub types: &'static [&'static str],

    /// Whether the keyword is accepted only on a node with no `type`.
    pub untyped: bool,
}

impl Keyword {
    /// A keyword accepted with any value.
    pub(crate) const fn any(name: &'static str) -> Self {
        Self::when(name, accept_any)
    }

    /// A keyword accepted only with a value `accepts` admits.
    pub(crate) const fn when(name: &'static str, accepts: fn(&Value) -> bool) -> Self {
        Self {
            name,
            accepts,
            types: &[],
            untyped: false,
        }
    }

    /// A keyword accepted only on a node whose `type` is one of `types`.
    pub(crate) const fn on(name: &'static str, types: &'static [&'static str]) -> Self {
        Self {
            types,
            ..Self::any(name)
        }
    }

    /// A keyword accepted only on a node that declares no `type`.
    pub(crate) const fn untyped(name: &'static str) -> Self {
        Self {
            untyped: true,
            ..Self::any(name)
        }
    }

    fn admits(&self, value: &Value, node_types: &[&str]) -> bool {
        let on_type = if self.untyped {
            node_types.is_empty()
        } else {
            self.types.is_empty() || self.types.iter().any(|t| node_types.contains(t))
        };

        on_type && (self.accepts)(value)
    }
}

fn accept_any(_: &Value) -> bool {
    true
}

/// Whether `value` is a string, number, boolean, or `null`.
pub(crate) fn is_primitive(value: &Value) -> bool {
    !value.is_array() && !value.is_object()
}

/// Whether `value` is an array of strings, numbers, booleans, or `null`s.
pub(crate) fn is_primitive_list(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|members| members.iter().all(is_primitive))
}

/// Keywords that tell the model nothing, dropped rather than hinted.
const NOISE: &[&str] = &["$schema", "$comment"];

/// Keywords whose value maps names to schemas.
const SCHEMA_MAPS: &[&str] = &["properties", "$defs", "definitions"];

/// Keywords whose value is a schema, or a list of schemas.
const SCHEMA_SLOTS: &[&str] = &[
    "items",
    "additionalProperties",
    "anyOf",
    "allOf",
    "oneOf",
    "prefixItems",
    "not",
    "if",
    "then",
    "else",
];

/// Remove `$schema` and `$comment` everywhere, and every `title` on a property
/// or definition that only restates its name, such as `"title": "Prep Time"` on
/// `prep_time`.
pub(crate) fn drop_noise(schema: &mut Value) {
    walk_mut(schema, &mut |node| {
        node.retain(|key, _| !NOISE.contains(&key.as_str()));

        for key in SCHEMA_MAPS {
            let Some(Value::Object(schemas)) = node.get_mut(*key) else {
                continue;
            };
            for (name, schema) in schemas {
                let Value::Object(schema) = schema else {
                    continue;
                };
                if schema
                    .get("title")
                    .and_then(Value::as_str)
                    .is_some_and(|title| restates(title, name))
                {
                    schema.remove("title");
                }
            }
        }
    });
}

/// Whether `title` spells `name`, ignoring case and separators.
fn restates(title: &str, name: &str) -> bool {
    let letters = |text: &str| {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };

    letters(title) == letters(name)
}

/// Keep on every node only the keywords in `keywords`, plus `description`.
///
/// Any other keyword is removed and appended to the node's description as
/// `{keyword: value}`, so a constraint the provider cannot enforce still
/// reaches the model.
/// Under [`Hints::Capped`], a keyword whose `keyword: value` is longer than
/// [`MAX_HINT_CHARS`] is named without its value.
pub(crate) fn restrict_keywords(schema: &mut Value, keywords: &[Keyword], hints: Hints) {
    walk_mut(schema, &mut |node| {
        let types = node_types(node);
        let mut entries = vec![];
        node.retain(|key, value| {
            if key == "description"
                || keywords
                    .iter()
                    .any(|keyword| keyword.name == key && keyword.admits(value, &types))
            {
                return true;
            }

            let entry = format!("{key}: {value}");
            if hints == Hints::Capped && entry.chars().count() > MAX_HINT_CHARS {
                entries.push(key.clone());
            } else {
                entries.push(entry);
            }
            false
        });

        if !entries.is_empty() {
            append_hint(node, &format!("{{{}}}", entries.join(", ")));
        }
    });
}

/// The types a node's `type` names, as a string or a list.
fn node_types(node: &Map<String, Value>) -> Vec<&'static str> {
    let names: Vec<&str> = match node.get("type") {
        Some(Value::String(name)) => vec![name.as_str()],
        Some(Value::Array(names)) => names.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    };

    JSON_TYPES
        .iter()
        .copied()
        .filter(|json_type| names.contains(json_type))
        .collect()
}

/// The types JSON Schema's `type` keyword can name.
const JSON_TYPES: &[&str] = &[
    "string", "number", "integer", "boolean", "object", "array", "null",
];

/// Append `hint` to the node's description, as a paragraph of its own.
pub(crate) fn append_hint(node: &mut Map<String, Value>, hint: &str) {
    match node.get_mut("description") {
        Some(Value::String(description)) => {
            description.push_str("\n\n");
            description.push_str(hint);
        }
        _ => {
            node.insert("description".to_owned(), hint.into());
        }
    }
}

/// Rewrite every `const` as an `enum` of that one value.
pub(crate) fn const_as_enum(schema: &mut Value) {
    walk_mut(schema, &mut |node| {
        if let Some(value) = node.remove("const") {
            node.insert("enum".to_owned(), Value::Array(vec![value]));
        }
    });
}

/// Give every object with more than one property a `propertyOrdering` listing
/// them in declaration order, unless it has one.
pub(crate) fn property_ordering(schema: &mut Value) {
    walk_mut(schema, &mut |node| {
        if node.contains_key("propertyOrdering")
            || node.get("type").and_then(Value::as_str) != Some("object")
        {
            return;
        }

        let Some(Value::Object(properties)) = node.get("properties") else {
            return;
        };
        if properties.len() < 2 {
            return;
        }

        let names = properties.keys().cloned().map(Value::String).collect();
        node.insert("propertyOrdering".to_owned(), Value::Array(names));
    });
}

/// Call `visit` on every schema node, the node holding them before its
/// children.
///
/// A subschema `visit` removes from its node is not walked, so a keyword a
/// rewrite moves into a hint keeps its source value.
fn walk_mut<F: FnMut(&mut Map<String, Value>)>(schema: &mut Value, visit: &mut F) {
    let Value::Object(node) = schema else {
        return;
    };
    visit(node);

    for key in SCHEMA_MAPS {
        if let Some(Value::Object(schemas)) = node.get_mut(*key) {
            for schema in schemas.values_mut() {
                walk_mut(schema, visit);
            }
        }
    }

    for key in SCHEMA_SLOTS {
        match node.get_mut(*key) {
            Some(Value::Array(schemas)) => {
                for schema in schemas {
                    walk_mut(schema, visit);
                }
            }
            Some(schema @ Value::Object(_)) => walk_mut(schema, visit),
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "rewrite_tests.rs"]
mod tests;
