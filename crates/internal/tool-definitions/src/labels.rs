//! The schema of a parameter taking labels: the labels the vocabulary offers,
//! and, where a list can't say it, the same in words.
//!
//! A tool writing an item's labels is offered the labels it may add, and told
//! what the vocabulary asks of an item: the keys it bounds with `min` or `max`,
//! and the keys one item holds on its own.
//! A tool filtering by labels is also offered retired values and a bare key per
//! facet, which is how a filter asks for any value under it.
//!
//! A vocabulary with an open key (`values = []`) cannot use a JSON Schema
//! `enum`, which would reject unlisted values for that key, and one with a key
//! declaring a `values_hint` asks not to list that key's values.
//! Either describes the accepted labels in prose instead, grouped by key: each
//! key's values, its `values_hint`, or its [`ValueType`], with the key's bounds
//! and uniqueness beside it, and for filters the date comparison operators.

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

    if !listable(vocabulary) {
        let summary = described(vocabulary, item, filter);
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

/// Whether every label of `vocabulary` can be listed in an `enum`: no key takes
/// any value, and no key asks to be described by its `values_hint` instead.
fn listable(vocabulary: &Vocabulary) -> bool {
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

/// The labels of `vocabulary` in words, for a schema that can't list them.
///
/// Each key is named once, followed by what it takes: its values, its
/// `values_hint`, its [`ValueType`], or any value.
/// A write is also told each key's bounds and uniqueness, beside the key; a
/// `filter` is told how to compare dates instead.
fn described(vocabulary: &Vocabulary, item: &str, filter: bool) -> String {
    let keys: Vec<String> = vocabulary
        .facets()
        .filter_map(|(key, facet)| key_summary(key, facet, item, filter))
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

/// One key and what it takes, as `key (rules): values`, or `None` for a key a
/// write can add no value of, because every value it lists is retired.
///
/// A `filter` is offered retired values too, and is held to no rules.
fn key_summary(key: &str, facet: &Facet, item: &str, filter: bool) -> Option<String> {
    let values = values_in_words(key, facet, filter)?;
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

/// What `key` takes: no value, its `values_hint`, its [`ValueType`], any value,
/// or its values listed, with retired ones for a `filter`.
///
/// `None` for a key listing no value to offer, even when it has a
/// `values_hint`.
fn values_in_words(key: &str, facet: &Facet, filter: bool) -> Option<String> {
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

/// What one key asks of an `item`: how many of its values the item carries, and
/// whether other items may carry them too.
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

/// How a filter compares the values of each typed key, one sentence per key.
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
