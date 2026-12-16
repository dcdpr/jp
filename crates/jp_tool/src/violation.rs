//! Checking a value against the JSON schema that describes it.
//!
//! [`violations`] reports every place a value breaks its schema, such as a tool
//! call's arguments or a structured response, so whoever fixes it sees all of
//! them at once.
//! `format` is read as an annotation, as JSON Schema 2020-12 defines it, for
//! every draft: a value is never refused over a format the validator reads
//! differently from the tool that declared it.
//! A `$ref` is only followed within the schema; one into another document makes
//! the schema uncheckable.

use std::{error::Error, fmt};

use boon::{Compiler, ErrorKind, Schemas, UrlLoader, ValidationError};
use serde_json::Value;

/// The longest message a violation keeps, in characters.
///
/// A message quotes the offending value, which can be a whole document.
const MAX_MESSAGE_CHARS: usize = 200;

/// One place a value breaks its schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// The JSON pointer to the offending value, empty for the whole value.
    pub path: String,

    /// What is wrong with it.
    pub message: String,
}

/// Every place a value breaks its schema, in the order the check found them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violations(pub Vec<Violation>);

impl fmt::Display for Violations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, violation) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str("\n")?;
            }
            if violation.path.is_empty() {
                write!(f, "- {}", violation.message)?;
            } else {
                write!(f, "- at `{}`: {}", violation.path, violation.message)?;
            }
        }
        Ok(())
    }
}

/// A schema the validator cannot compile, such as one with a `$ref` into
/// another document.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the schema cannot be checked: {0}")]
pub struct UncheckableSchema(String);

/// The URL the schema is compiled under.
///
/// Its host is reserved, and [`NoRetrieval`] fetches nothing, so a reference
/// relative to it cannot reach anything outside the schema.
const LOCATION: &str = "https://jp.invalid/schema.json";

/// Keywords whose value maps names to subschemas.
const SUBSCHEMA_MAPS: &[&str] = &[
    "properties",
    "patternProperties",
    "$defs",
    "definitions",
    "dependentSchemas",
];

/// Keywords whose value is a subschema, or a list of them.
const SUBSCHEMAS: &[&str] = &[
    "items",
    "additionalItems",
    "prefixItems",
    "contains",
    "additionalProperties",
    "propertyNames",
    "unevaluatedItems",
    "unevaluatedProperties",
    "allOf",
    "anyOf",
    "oneOf",
    "not",
    "if",
    "then",
    "else",
];

/// Every place `value` breaks `schema`; empty when it conforms.
///
/// # Errors
///
/// Returns [`UncheckableSchema`] when `schema` cannot be compiled: it is not a
/// valid schema, or it refers to another document.
pub fn violations(schema: &Value, value: &Value) -> Result<Vec<Violation>, UncheckableSchema> {
    // The validator asserts `format` for draft 7 and earlier, with no option to
    // turn that off.
    let mut schema = schema.clone();
    drop_formats(&mut schema);

    let mut compiler = Compiler::new();
    compiler.use_loader(Box::new(NoRetrieval));
    let mut schemas = Schemas::new();
    let index = compiler
        .add_resource(LOCATION, schema)
        .and_then(|()| compiler.compile(LOCATION, &mut schemas))
        .map_err(|error| UncheckableSchema(format!("{error:#}")))?;

    let mut found = vec![];
    if let Err(error) = schemas.validate(value, index) {
        collect(&error, &mut found);
    }
    Ok(found)
}

/// Push the failures `error` holds onto `found`.
///
/// The schema root, a group of failures, a `$ref`, and an `allOf` only wrap the
/// failures beneath them.
/// Any other node is one failure, reported as itself: an `anyOf` that matched
/// no branch is one failure, not one per branch.
fn collect(error: &ValidationError<'_, '_>, found: &mut Vec<Violation>) {
    match error.kind {
        ErrorKind::Schema { .. }
        | ErrorKind::Group
        | ErrorKind::Reference { .. }
        | ErrorKind::AllOf
            if !error.causes.is_empty() =>
        {
            for cause in &error.causes {
                collect(cause, found);
            }
        }
        _ => found.push(Violation {
            path: error.instance_location.to_string(),
            message: shorten(&error.kind.to_string()),
        }),
    }
}

/// Remove `format` from every subschema of `schema`.
fn drop_formats(schema: &mut Value) {
    let Value::Object(node) = schema else {
        return;
    };
    node.shift_remove("format");

    for key in SUBSCHEMA_MAPS {
        if let Some(Value::Object(subschemas)) = node.get_mut(*key) {
            subschemas.values_mut().for_each(drop_formats);
        }
    }
    for key in SUBSCHEMAS {
        match node.get_mut(*key) {
            Some(Value::Array(subschemas)) => subschemas.iter_mut().for_each(drop_formats),
            Some(subschema) => drop_formats(subschema),
            None => {}
        }
    }
}

/// Refuses every document, so a schema is checked only against itself and the
/// metaschemas the validator bundles.
struct NoRetrieval;

impl UrlLoader for NoRetrieval {
    fn load(&self, url: &str) -> Result<Value, Box<dyn Error>> {
        Err(format!("refusing to load {url}").into())
    }
}

/// `message`, cut to [`MAX_MESSAGE_CHARS`] characters.
fn shorten(message: &str) -> String {
    if message.chars().count() <= MAX_MESSAGE_CHARS {
        return message.to_owned();
    }

    let mut short: String = message.chars().take(MAX_MESSAGE_CHARS - 1).collect();
    short.push('…');
    short
}

#[cfg(test)]
#[path = "violation_tests.rs"]
mod tests;
