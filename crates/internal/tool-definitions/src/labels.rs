//! The schema of a parameter taking labels: the labels the vocabulary offers,
//! and, where a list can't say it, the same in words.
//!
//! A tool writing an item's labels is offered the labels it may add, and told
//! what the vocabulary asks of an item: the keys it bounds with `min` or `max`,
//! and the keys one item holds on its own.
//! A tool filtering by labels is also offered retired values and a bare key per
//! facet, which is how a filter asks for any value under it.
//!
//! A vocabulary cannot use a JSON Schema `enum` when any key is open (`values =
//! []`), because an `enum` would reject unlisted values, or when any key
//! declares a `values_hint`, which suppresses enumerating that key's values.
//! In either case, accepted labels are described in prose, grouped by key: each
//! key's values, `values_hint`, or [`ValueType`], alongside its bounds and
//! uniqueness constraints, plus date comparison operators for filters.

use jp_label::{Unique, ValueType, Vocabulary, vocabulary::Facet};

use crate::toml_string;

/// How a tool uses the labels a parameter takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The labels a new item carries; the parameter is required when the
    /// vocabulary needs an item to carry one.
    Create,

    /// Labels added to an item.
    Add,

    /// Labels a listing is narrowed by, which an item doesn't carry, so the
    /// vocabulary's rules don't apply.
    Filter,
}

/// The schema of `parameter`, of the tool keyed `key` (already a TOML key),
/// taking labels of `vocabulary` that an `item` carries.
///
/// Empty for a vocabulary that defines no labels: an empty `enum` accepts
/// nothing, which some providers refuse outright.
pub(crate) fn render(
    key: &str,
    parameter: &str,
    vocabulary: &Vocabulary,
    item: &str,
    role: Role,
) -> String {
    if vocabulary.is_empty() {
        return String::new();
    }

    let filter = role == Role::Filter;

    let mut out = String::new();
    if role == Role::Create && vocabulary.facets().any(|(_, facet)| facet.min() > 0) {
        out.push_str(&format!(
            "\n[conversation.tools.{key}.parameters.{parameter}]\nrequired = true\n"
        ));
    }
    out.push_str(&format!(
        "\n[conversation.tools.{key}.parameters.{parameter}.items]\n"
    ));

    if !can_use_enum(vocabulary) {
        let summary = describe_vocabulary(vocabulary, item, filter);
        out.push_str(&format!("summary = {}\n", toml_string(&summary)));
        return out;
    }

    if !filter && let Some(rules) = rules(vocabulary, item) {
        let summary = format!("One `key=value` label. {rules}");
        out.push_str(&format!("summary = {}\n", toml_string(&summary)));
    }
    out.push_str("enum = [\n");
    for token in tokens(vocabulary, filter) {
        out.push_str(&format!("  {},\n", toml_string(&token)));
    }
    out.push_str("]\n");

    out
}

/// Return whether `vocabulary` can be represented as a JSON Schema `enum`.
///
/// Returns `false` if any key is open (`values = []`) or declares a
/// `values_hint`.
fn can_use_enum(vocabulary: &Vocabulary) -> bool {
    vocabulary
        .facets()
        .all(|(_, facet)| !facet.is_open() && facet.values_hint().is_none())
}

/// The labels a parameter is offered: what a write may add, or for a `filter`,
/// also retired values and a bare key per facet.
fn tokens(vocabulary: &Vocabulary, filter: bool) -> Vec<String> {
    if !filter {
        return vocabulary.tokens();
    }

    let mut tokens = vocabulary.tokens_including_retired();
    tokens.extend(vocabulary.keys().map(ToOwned::to_owned));
    tokens.sort();
    tokens.dedup();

    tokens
}

/// Format the accepted labels of `vocabulary` as prose when an `enum` cannot be
/// emitted.
///
/// Lists each key once, followed by its accepted values, `values_hint`,
/// [`ValueType`], or `any value`.
/// Write parameters include per-key bounds and uniqueness constraints; filter
/// parameters include date comparison operators instead.
fn describe_vocabulary(vocabulary: &Vocabulary, item: &str, filter: bool) -> String {
    let keys: Vec<String> = vocabulary
        .facets()
        .filter_map(|(key, facet)| describe_key(key, facet, item, filter))
        .collect();

    let mut sentences = vec![if filter {
        "One `key=value` label, or a bare `key` for any value under it.".to_owned()
    } else {
        "One `key=value` label.".to_owned()
    }];
    if !keys.is_empty() {
        sentences.push(format!("{}.", keys.join("; ")));
    }
    if filter {
        sentences.extend(comparisons(vocabulary));
    }

    sentences.join(" ")
}

/// Format a single key as `key (rules): values`, or `None` when a write
/// parameter has no active values for the key (for example, all values are
/// retired).
///
/// Filter parameters include retired values and omit write constraints.
fn describe_key(key: &str, facet: &Facet, item: &str, filter: bool) -> Option<String> {
    let values = describe_values(key, facet, filter)?;
    let rules = if filter {
        vec![]
    } else {
        key_rules(facet, item)
    };

    Some(if rules.is_empty() {
        format!("{key}: {values}")
    } else {
        format!("{key} ({}): {values}", rules.join(", "))
    })
}

/// Format the accepted values for `key`: bare-key syntax, `values_hint`,
/// [`ValueType`], `any value`, or a comma-separated list of values (including
/// retired values when `filter` is `true`).
///
/// Returns `None` when a closed key has no available values, even if
/// `values_hint` is set.
fn describe_values(key: &str, facet: &Facet, filter: bool) -> Option<String> {
    if facet.is_bare() {
        return Some(format!("no value, written as `{key}`"));
    }
    if facet.is_open() {
        let kind = facet
            .values_hint()
            .or_else(|| facet.value_type().map(ValueType::describe))
            .unwrap_or("any value");
        return Some(kind.to_owned());
    }

    let mut values: Vec<&str> = facet.values().collect();
    if filter {
        values.extend(facet.retired());
        values.sort_unstable();
    }
    if values.is_empty() {
        return None;
    }

    Some(
        facet
            .values_hint()
            .map_or_else(|| values.join(", "), ToOwned::to_owned),
    )
}

/// Format a key's cardinality bounds and uniqueness constraints for `item`.
fn key_rules(facet: &Facet, item: &str) -> Vec<String> {
    let mut rules: Vec<String> = facet.bound().into_iter().collect();
    match facet.unique() {
        Some(Unique::KeyValue) if !facet.is_bare() => {
            rules.push(format!("each value on only one {item}"));
        }
        Some(_) => rules.push(format!("on only one {item}")),
        None => {}
    }

    rules
}

/// Return one comparison-operator hint sentence for each typed key in
/// `vocabulary`.
fn comparisons(vocabulary: &Vocabulary) -> impl Iterator<Item = String> {
    vocabulary.facets().filter_map(|(key, facet)| {
        facet.value_type().map(|kind| match kind {
            ValueType::Date => {
                format!("Compare `{key}` with `<`, `<=`, `>`, or `>=`, as in `{key}<2026-12-01`.")
            }
        })
    })
}

/// What the vocabulary's bounded and unique keys ask of an `item`, as
/// sentences, or `None` when no key asks anything.
fn rules(vocabulary: &Vocabulary, item: &str) -> Option<String> {
    let bounds: Vec<String> = vocabulary
        .facets()
        .filter_map(|(key, facet)| facet.bound().map(|bound| format!("{bound} under `{key}`")))
        .collect();

    let mut sentences = vec![];
    if let Some((last, rest)) = bounds.split_last() {
        let all = if rest.is_empty() {
            last.clone()
        } else {
            format!("{} and {last}", rest.join(", "))
        };
        sentences.push(format!("A {item} carries {all}."));
    }
    for (key, facet) in vocabulary.facets() {
        match facet.unique() {
            Some(Unique::KeyValue) if !facet.is_bare() => {
                sentences.push(format!("Only one {item} carries each `{key}` value."));
            }
            Some(_) => sentences.push(format!("Only one {item} carries `{key}`.")),
            None => {}
        }
    }

    (!sentences.is_empty()).then(|| sentences.join(" "))
}

#[cfg(test)]
#[path = "labels_tests.rs"]
mod tests;
