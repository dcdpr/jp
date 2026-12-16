//! Adapting JSON schemas to what a provider's API accepts.
//!
//! A schema arrives as its source declared it: a tool's parameters, or the
//! schema a structured response must match.
//! [`adapt`] turns it into the schema a request carries, given the
//! [`JsonSchemaDialect`] a provider declares for the model and the
//! [`SchemaSurface`] at hand.
//! It decides whether the schema goes strict, and returns the
//! [`SchemaDecoding`] that restores what the strict encoding changed.
//!
//! Every provider describes what it accepts as data, in a
//! [`JsonSchemaDialect`], and every one goes through [`adapt`]; no provider
//! rewrites a schema on its own.

mod rewrite;
pub(crate) mod strict;

use jp_tool::schema::{has_unconstrained_node, inline};
pub(crate) use rewrite::{Keyword, is_primitive, is_primitive_list};
use rewrite::{drop_noise, restrict_keywords};
use serde_json::{Map, Value};
use strict::{ensure_strict_schema, flatten_all_of, has_root_one_of};

use crate::{decoding::SchemaDecoding, provider::output_schema_is_open};

/// What a schema constrains in a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SchemaSurface {
    /// A tool's parameters, which the model's tool call arguments must match.
    Tool,

    /// The answer itself, for a structured response.
    Output,
}

/// What one provider accepts for one [`SchemaSurface`] of one model.
#[derive(Debug, Clone, Copy)]
pub(crate) struct JsonSchemaDialect {
    /// How the provider constrains generation to the schema.
    pub strict: StrictMode,

    /// How `$ref` pointers reach the provider.
    pub references: References,

    /// The shape a tool's parameters root takes.
    pub tool_root: ToolRoot,

    /// Whether every `const` is sent as a one-value `enum`.
    pub const_as_enum: bool,

    /// Whether objects carry a `propertyOrdering` listing their properties.
    pub property_ordering: bool,

    /// The keywords the provider reads, strict or not, besides `description`.
    ///
    /// Any other keyword moves into its node's description as a hint, so a
    /// constraint the provider would ignore or drop still reaches the model.
    /// `None` sends every keyword as declared.
    pub keywords: Option<&'static [Keyword]>,
}

impl JsonSchemaDialect {
    /// A dialect that sends a schema as declared, constrained as `strict` says.
    pub(crate) const fn new(strict: StrictMode) -> Self {
        Self {
            strict,
            references: References::Native,
            tool_root: ToolRoot::AsDeclared,
            const_as_enum: false,
            property_ordering: false,
            keywords: None,
        }
    }
}

/// How a provider constrains generation to a schema.
#[derive(Debug, Clone, Copy)]
pub(crate) enum StrictMode {
    /// The provider has no strict mode here, so the schema is a hint.
    Unavailable,

    /// The provider enforces a schema within this subset of JSON Schema.
    Subset(&'static StrictSubset),

    /// The provider enforces whatever schema it is sent, as declared.
    Grammar,
}

/// The part of JSON Schema a provider's strict mode accepts.
#[derive(Debug)]
pub(crate) struct StrictSubset {
    /// The keywords a strict schema node may carry, besides `description`.
    ///
    /// Any other keyword moves into the node's description as a hint, so the
    /// model still reads the constraint the provider cannot enforce.
    pub keywords: &'static [Keyword],

    /// Whether every property must be listed in `required`.
    ///
    /// An optional property then becomes nullable, and the `null` the model
    /// sends for it is decoded back into an omission.
    pub all_required: bool,

    /// Whether a `$ref` must stand alone, so a reference with sibling keywords
    /// is replaced by its definition.
    pub inline_ref_siblings: bool,
}

impl StrictSubset {
    /// Whether the subset accepts `keyword` on some node.
    fn lists(&self, keyword: &str) -> bool {
        self.keywords.iter().any(|listed| listed.name == keyword)
    }
}

/// How `$ref` pointers reach a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum References {
    /// Sent as declared.
    Native,

    /// Replaced by the definitions they point to.
    ///
    /// A recursive reference has no finite expansion and stays.
    Inline,
}

/// The shape a tool's parameters root takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolRoot {
    /// Sent as declared.
    AsDeclared,

    /// An object with `properties` and `required`.
    ///
    /// Unstrict, an `additionalProperties` the source leaves unset is `true`.
    Normalized,

    /// An `additionalProperties` the source leaves unset is `false`.
    Closed,
}

/// How a keyword the provider does not take reaches the model, as a hint in its
/// node's description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hints {
    /// In full, whatever its length.
    ///
    /// For a structured response, sent once per request, which the model cannot
    /// look up anywhere else while answering.
    Full,

    /// In full up to [`MAX_HINT_CHARS`] characters, and a longer one by its
    /// keyword alone.
    ///
    /// For tool schemas, sent once per tool on every request.
    /// The `describe_tools` built-in returns a tool's full schema.
    Capped,
}

/// The longest hint sent in full for a tool, in characters of `key: value`.
pub(crate) const MAX_HINT_CHARS: usize = 100;

/// A schema adapted for one request.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Adapted {
    /// The schema the request carries.
    pub schema: Map<String, Value>,

    /// Whether the request asks the provider to enforce the schema.
    pub strict: bool,

    /// How to turn generated JSON back into what the source schema expects.
    pub decoding: SchemaDecoding,
}

/// Adapt `schema` to `dialect` for `surface`, hinting at what it drops as
/// `hints` says.
pub(crate) fn adapt(
    schema: &Value,
    dialect: JsonSchemaDialect,
    surface: SchemaSurface,
    hints: Hints,
) -> Adapted {
    let mut schema = match dialect.references {
        References::Native => schema.clone(),
        References::Inline => inline(schema),
    };
    drop_noise(&mut schema);

    let tool_root = (surface == SchemaSurface::Tool).then_some(dialect.tool_root);
    if tool_root == Some(ToolRoot::Normalized) {
        normalize_root(&mut schema);
    }

    let (strict, decoding) = match dialect.strict {
        StrictMode::Unavailable => (false, SchemaDecoding::default()),
        StrictMode::Grammar => (true, SchemaDecoding::default()),
        StrictMode::Subset(subset) => to_subset(&mut schema, subset, surface, hints),
    };

    if dialect.const_as_enum {
        rewrite::const_as_enum(&mut schema);
    }
    if let Some(keywords) = dialect.keywords {
        // A provider that ignores `allOf` still reads the constraints an
        // entry carries once merged into its holder.
        if !keywords.iter().any(|keyword| keyword.name == "allOf") {
            flatten_all_of(&mut schema);
        }
        restrict_keywords(&mut schema, keywords, hints);
    }
    if dialect.property_ordering {
        rewrite::property_ordering(&mut schema);
    }

    // Strict mode closes the root itself; unstrict, an unset
    // `additionalProperties` takes the dialect's default.
    let unset_root = match tool_root {
        Some(ToolRoot::Normalized) if !strict => Some(true),
        Some(ToolRoot::Closed) => Some(false),
        _ => None,
    };
    if let (Some(open), Value::Object(root)) = (unset_root, &mut schema) {
        root.entry("additionalProperties")
            .or_insert(Value::Bool(open));
    }

    Adapted {
        schema: match schema {
            Value::Object(schema) => schema,
            _ => Map::new(),
        },
        strict,
        decoding,
    }
}

/// Make `schema` an object schema with `properties` and `required`, which tool
/// APIs require of a parameters schema.
fn normalize_root(schema: &mut Value) {
    if !schema.is_object() {
        *schema = Value::Object(Map::new());
    }
    let Value::Object(root) = schema else {
        return;
    };

    root.insert("type".to_owned(), "object".into());
    root.entry("properties")
        .or_insert_with(|| Value::Object(Map::new()));
    root.entry("required")
        .or_insert_with(|| Value::Array(vec![]));
}

/// Rewrite `schema` into `subset`, or leave it as declared when the subset
/// cannot hold it.
///
/// Returns whether the schema goes strict, and its decoding plan.
fn to_subset(
    schema: &mut Value,
    subset: &StrictSubset,
    surface: SchemaSurface,
    hints: Hints,
) -> (bool, SchemaDecoding) {
    if !fits(schema, subset, surface) {
        return (false, SchemaDecoding::default());
    }

    let decoding = ensure_strict_schema(schema, subset, hints);
    (true, decoding)
}

/// Whether `schema` can go strict in `subset` without rejecting a value the
/// source accepts.
///
/// Strict mode closes every object, so it cannot hold an object or a value left
/// open, a union at the root, or an `allOf` that does not merge into its holder
/// where the subset has no `allOf`: the entries would leave the closed object
/// as a hint, and the properties they declare with them.
/// For structured output the root is the answer itself, so an open root counts
/// too.
///
/// What strict mode can approximate instead, such as a `oneOf` whose branches
/// can overlap, is left to [`ensure_strict_schema`].
fn fits(schema: &Value, subset: &StrictSubset, surface: SchemaSurface) -> bool {
    let open = match (surface, schema) {
        (SchemaSurface::Output, Value::Object(map)) => output_schema_is_open(map),
        _ => has_unconstrained_node(schema),
    };
    let merges = subset.lists("allOf") || flatten_all_of(&mut schema.clone());

    !open && !has_root_one_of(schema) && merges
}

#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
