pub(crate) mod conversation;
pub(crate) mod datetime;
pub(crate) mod markdown;
pub(crate) mod workspace;

use std::borrow::Cow;

use crossterm::style::Stylize as _;
use indexmap::IndexSet;
use jp_config::style::Sanitization;
use jp_conversation::{ByteSize, Compaction, Labels, ToolCallPolicy};
use jp_term::{sanitize::SanitizeMode, table::DetailItem};
use serde_json::json;
use url::Url;

/// Build a list item for an attachment URL.
///
/// The terminal text reads as `scheme (description): url` when the attachment
/// carries a `description` query parameter, and as the bare URL otherwise.
/// The JSON form is always an object with `scheme`, `description` (null when
/// absent), and the canonical `url`.
pub(crate) fn attachment_detail_item(url: &Url) -> DetailItem {
    let scheme = url.scheme();
    let description = url
        .query_pairs()
        .find(|(key, _)| key == "description")
        .map(|(_, value)| value.into_owned());
    let url_str = url.to_string();

    let text = match &description {
        Some(description) => format!("{scheme} ({description}): {url_str}"),
        None => url_str.clone(),
    };

    DetailItem::new(
        text,
        json!({
            "scheme": scheme,
            "description": description,
            "url": url_str,
        }),
    )
}

/// Render a label the way the user writes it: `key=value`, or the bare key when
/// the value is empty.
pub(crate) fn label_text(key: &str, value: &str) -> String {
    if value.is_empty() {
        key.to_owned()
    } else {
        format!("{key}={value}")
    }
}

/// Render a label as a single shell word accepted by `--label`: `key=value`, or
/// the bare key when `value` is empty.
///
/// Shell-quotes `value` when it contains characters a shell would interpret
/// (such as spaces, `$`, or quotes), so the output can be pasted directly into
/// a command line.
/// The key never needs quoting because its grammar allows only ASCII letters,
/// digits, `_`, and `-`.
pub(crate) fn label_word(key: &str, value: &str) -> String {
    if value.is_empty() {
        return key.to_owned();
    }

    // `shlex::try_quote` only fails on NUL bytes, which label values cannot contain.
    let value = shlex::try_quote(value).unwrap_or(Cow::Borrowed(value));
    format!("{key}={value}")
}

/// Yield every `(key, value)` pair in `labels`, sorted by key.
///
/// A key with multiple values yields one pair per value.
/// A bare label yields `(key, "")`.
fn label_pairs(labels: &Labels) -> impl Iterator<Item = (&str, &str)> {
    labels.iter().flat_map(|(key, values)| {
        values
            .iter()
            .map(move |value| (key.as_str(), value.as_str()))
    })
}

/// Build one [`DetailItem`] per label value, sorted by key.
///
/// Each item's display text is formatted with [`label_word`].
/// Its JSON form is `{"key": ..., "value": ...}`, with an empty `value` for a
/// bare label.
pub(crate) fn label_word_items(labels: &Labels) -> Vec<DetailItem> {
    label_pairs(labels)
        .map(|(key, value)| {
            DetailItem::new(
                label_word(key, value),
                json!({ "key": key, "value": value }),
            )
        })
        .collect()
}

/// Render one label as a diff line: `marker` followed by [`label_word`].
///
/// Because a label key starts with a letter, the marker is never ambiguous with
/// the key.
pub(crate) fn label_line(marker: char, key: &str, value: &str) -> String {
    format!("{marker}{}", label_word(key, value))
}

/// Build a list item for one label key and the values it holds.
///
/// The terminal text is the key, with one value per line beneath it, and the
/// bare key alone when it holds none.
/// Values are listed rather than comma-separated because a value may itself
/// contain a comma, which would make one value indistinguishable from two.
/// The JSON form is always an object with `key` and `values`.
pub(crate) fn label_detail_item(key: &str, values: &IndexSet<String>) -> DetailItem {
    let values = shown_values(values);
    let json = json!({ "key": key, "values": values });

    if values.is_empty() {
        return DetailItem::new(key, json);
    }

    let listed = values
        .iter()
        .map(|value| format!("    {value}"))
        .collect::<Vec<_>>()
        .join("\n");

    DetailItem::new(format!("{key}\n{listed}"), json)
}

/// The values of a label key that a reader can see.
///
/// A bare label is stored as the empty value, which is an encoding of the key's
/// presence rather than something to show: the key itself already says it.
pub(crate) fn shown_values(values: &IndexSet<String>) -> Vec<&str> {
    values
        .iter()
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .collect()
}

/// Build one list item per label key, sorted by key.
pub(crate) fn label_detail_items(labels: &Labels) -> Vec<DetailItem> {
    labels
        .iter()
        .map(|(key, values)| label_detail_item(key, values))
        .collect()
}

/// Render labels as one line per value, sorted by key, using [`label_word`].
///
/// Each line stands alone: a bare label renders as the key alone, and a key
/// with multiple values repeats once per value.
pub(crate) fn label_lines(labels: &Labels) -> Vec<String> {
    label_pairs(labels)
        .map(|(key, value)| label_word(key, value))
        .collect()
}

/// Build a list item for a persisted compaction.
///
/// The terminal text reads as `turns X..Y (N total, POLICY)`, where `POLICY` is
/// `summary` when the range was replaced by a generated summary, or a
/// description of the applied reasoning/tool-call policies (e.g. `reasoning +
/// tools`) otherwise.
/// The JSON form is always an object with `from_turn`, `to_turn` (1-based,
/// inclusive), `reasoning`, `tool_calls`, and `summary` (the full generated
/// text, or `null`).
///
/// `reasoning` and `tool_calls` mirror their own serialized shapes (e.g.
/// `{"policy": "strip", "request": true, "response": true}`) rather than the
/// `--tools` flag vocabulary, since a policy can carry `request`/`response`
/// combinations the flag can't express, plus an `over` size threshold.
pub(crate) fn compaction_detail_item(compaction: &Compaction) -> DetailItem {
    let from = compaction.from_turn + 1;
    let to = compaction.to_turn + 1;
    let count = compaction.to_turn - compaction.from_turn + 1;

    let label = if compaction.summary.is_some() {
        Some("summary".to_owned())
    } else {
        compaction_policy_label(compaction)
    };

    let text = match &label {
        Some(label) => format!("turns {from}..{to} ({count} total, {label})"),
        None => format!("turns {from}..{to} ({count} total)"),
    };

    DetailItem::new(
        text,
        json!({
            "from_turn": from,
            "to_turn": to,
            "reasoning": compaction.reasoning.as_ref(),
            "tool_calls": compaction.tool_calls.as_ref(),
            "summary": compaction.summary.as_ref().map(|s| &s.summary),
        }),
    )
}

/// Describe a compaction's mechanical policies (reasoning / tool calls), e.g.
/// `reasoning + tools`.
///
/// A policy narrowed by a size threshold reads as `tool responses over 1MB`, so
/// the label distinguishes a rule that compacted everything in its range from
/// one that only reached the large items.
///
/// Summaries take precedence over mechanical policies and are labeled
/// separately by the caller.
/// Returns `None` when the compaction carries no mechanical policy.
pub(crate) fn compaction_policy_label(compaction: &Compaction) -> Option<String> {
    /// Append a policy's threshold, when it has one.
    fn qualified(name: &str, over: Option<ByteSize>) -> String {
        over.map_or_else(|| name.to_owned(), |size| format!("{name} over {size}"))
    }

    let mut parts = Vec::new();
    if let Some(spec) = &compaction.reasoning {
        parts.push(qualified("reasoning", spec.over));
    }
    if let Some(spec) = &compaction.tool_calls {
        let name = match spec.policy {
            ToolCallPolicy::Strip {
                request: true,
                response: true,
            } => Some("tools"),
            ToolCallPolicy::Strip {
                request: true,
                response: false,
            } => Some("tool requests"),
            ToolCallPolicy::Strip {
                request: false,
                response: true,
            } => Some("tool responses"),
            ToolCallPolicy::Strip {
                request: false,
                response: false,
            } => None,
            ToolCallPolicy::Omit => Some("tools omitted"),
        };
        if let Some(name) = name {
            parts.push(qualified(name, spec.over));
        }
    }

    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" + "))
    }
}

/// The note that ends the output of a command that ran under `--no-persist`.
pub(crate) fn no_persist_note() -> String {
    format!(
        "This command ran under `--no-persist`, {}.",
        "no files on disk were modified or removed".bold()
    )
}

/// The sanitizer mode the `style.sanitize` setting names.
pub(crate) const fn sanitize_mode(setting: Sanitization) -> SanitizeMode {
    match setting {
        Sanitization::Strip => SanitizeMode::Strip,
        Sanitization::Visualize => SanitizeMode::Visualize,
        Sanitization::Off => SanitizeMode::Off,
    }
}

#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;
