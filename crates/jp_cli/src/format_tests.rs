use std::str::FromStr as _;

use jp_conversation::{
    ByteSize, Compaction, ConversationId, Labels, PolicySpec, ReasoningPolicy, SummaryPolicy,
    ToolCallPolicy,
};
use jp_term::table::{Details, details};

use super::*;

/// The two `jp c show` views are one thing rendered two ways: the rows are
/// prose, the payload is the machine-readable contract.
/// A label the rows show and the payload omits leaves a script no way to read
/// what a reader can see.
#[test]
fn the_details_payload_carries_the_labels_the_rows_render() {
    let id = ConversationId::from_str("jp-c17636257521").expect("valid conversation id");
    let labels = Labels::from_iter([("crate", vec!["jp_config", "jp_llm"]), ("draft", vec![""])]);

    let details = conversation::DetailsFmt::new(id)
        .with_labels(label_detail_items(&labels))
        .with_pretty_printing(false);

    // The rows half, asserted first: without it a failure below could be the
    // labels never having reached the formatter at all. Written a line at a
    // time because the indentation is the assertion, and a `\`-continued
    // string literal drops the leading spaces of each continued line.
    assert_eq!(details.to_string().lines().collect::<Vec<_>>(), [
        "     ID  jp-c17636257521",
        " Labels",
        "         1. crate",
        "             jp_config",
        "             jp_llm",
        "         2. draft",
    ]);

    assert_eq!(
        details.json(),
        serde_json::json!({
            "id": "jp-c17636257521",
            "title": null,
            "assistant": null,
            "active": null,
            "pinned": null,
            "local": null,
            "events": 0,
            "turns": 0,
            "last_message_at": null,
            "last_activated_at": null,
            "expires_at": null,
            "labels": [
                { "key": "crate", "values": ["jp_config", "jp_llm"] },
                { "key": "draft", "values": [] },
            ],
            "attachments": [],
            "compactions": [],
        })
    );
}

/// Values are listed beneath their key rather than comma-separated, because a
/// value may contain a comma itself.
#[test]
fn label_detail_item_lists_the_values_beneath_the_key() {
    let values = IndexSet::from(["jp_config".to_owned(), "jp_llm".to_owned()]);
    let item = label_detail_item("crate", &values);

    assert_eq!(item.text, "crate\n    jp_config\n    jp_llm");
    assert_eq!(
        item.json,
        serde_json::json!({ "key": "crate", "values": ["jp_config", "jp_llm"] })
    );
}

/// A bare label is stored as the empty value, which encodes the key's presence
/// rather than saying anything: the key alone is the whole of it.
#[test]
fn label_detail_item_renders_a_bare_label_as_the_key_alone() {
    let values = IndexSet::from([String::new()]);
    let item = label_detail_item("draft", &values);

    assert_eq!(item.text, "draft");
    assert_eq!(
        item.json,
        serde_json::json!({ "key": "draft", "values": [] })
    );
}

/// The empty value stays invisible even where the key holds real ones too.
#[test]
fn label_detail_item_skips_the_empty_value_among_others() {
    let values = IndexSet::from([String::new(), "urgent".to_owned()]);
    let item = label_detail_item("draft", &values);

    assert_eq!(item.text, "draft\n    urgent");
    assert_eq!(
        item.json,
        serde_json::json!({ "key": "draft", "values": ["urgent"] })
    );
}

/// A listing carries the same marker column a mutation's diff does, with a
/// space, so a reader strips one character either way.
#[test]
fn label_lines_carry_a_space_in_the_marker_column() {
    let labels = Labels::from_iter([("crate", vec!["jp_config", "jp_llm"]), ("draft", vec![""])]);

    assert_eq!(label_lines(&labels), [
        " crate=jp_config",
        " crate=jp_llm",
        " draft"
    ]);
}

/// Rendered into a listing, each key stands on its own line with its values
/// beneath it.
#[test]
fn label_items_render_as_a_key_with_its_values_beneath() {
    let labels = Labels::from_iter([("crate", vec!["jp_config", "jp_llm"]), ("draft", vec![""])]);

    let rendered = details(None, Details::Items(label_detail_items(&labels)));

    assert_eq!(rendered, " crate\n     jp_config\n     jp_llm\n draft");
}

#[test]
fn compaction_detail_item_summary_takes_precedence_over_mechanical_label() {
    // A compaction can carry a summary alongside stale reasoning/tool_calls
    // fields (e.g. from an older DSL rule); summary must still win the label.
    let compaction = Compaction::new(0, 4)
        .with_reasoning(ReasoningPolicy::Strip)
        .with_summary(SummaryPolicy::generated("the gist of it"));

    let item = compaction_detail_item(&compaction);

    assert_eq!(item.text, "turns 1..5 (5 total, summary)");
    assert_eq!(item.json["from_turn"], 1);
    assert_eq!(item.json["to_turn"], 5);
    assert_eq!(item.json["summary"], "the gist of it");
}

#[test]
fn compaction_detail_item_reports_reasoning_and_tools_policy() {
    let compaction = Compaction::new(2, 2)
        .with_reasoning(ReasoningPolicy::Strip)
        .with_tool_calls(ToolCallPolicy::Strip {
            request: true,
            response: true,
        });

    let item = compaction_detail_item(&compaction);

    // 0-based turn 2 is displayed as turn 3; a single-turn range still reads
    // as an inclusive range for consistency with multi-turn ranges.
    assert_eq!(item.text, "turns 3..3 (1 total, reasoning + tools)");
    assert_eq!(item.json["reasoning"], "strip");
    assert_eq!(item.json["tool_calls"]["policy"], "strip");
    assert!(item.json["summary"].is_null());
}

#[test]
fn compaction_detail_item_with_no_policy_omits_the_label() {
    let compaction = Compaction::new(0, 1);

    let item = compaction_detail_item(&compaction);

    assert_eq!(item.text, "turns 1..2 (2 total)");
}

#[test]
fn compaction_policy_label_describes_partial_tool_call_strip() {
    let request_only = Compaction::new(0, 0).with_tool_calls(ToolCallPolicy::Strip {
        request: true,
        response: false,
    });
    assert_eq!(
        compaction_policy_label(&request_only),
        Some("tool requests".to_owned())
    );

    let response_only = Compaction::new(0, 0).with_tool_calls(ToolCallPolicy::Strip {
        request: false,
        response: true,
    });
    assert_eq!(
        compaction_policy_label(&response_only),
        Some("tool responses".to_owned())
    );

    let omit = Compaction::new(0, 0).with_tool_calls(ToolCallPolicy::Omit);
    assert_eq!(
        compaction_policy_label(&omit),
        Some("tools omitted".to_owned())
    );
}

#[test]
fn compaction_policy_label_is_none_without_any_policy() {
    let compaction = Compaction::new(0, 0);
    assert_eq!(compaction_policy_label(&compaction), None);
}

#[test]
fn compaction_policy_label_names_a_size_threshold() {
    // A rule that only reached the large items must not read the same as one
    // that compacted everything in its range.
    let compaction = Compaction::new(0, 0)
        .with_reasoning(PolicySpec::over(
            ReasoningPolicy::Strip,
            ByteSize::from_bytes(16 * 1024),
        ))
        .with_tool_calls(PolicySpec::over(
            ToolCallPolicy::Strip {
                request: false,
                response: true,
            },
            ByteSize::from_bytes(1024 * 1024),
        ));

    assert_eq!(
        compaction_policy_label(&compaction),
        Some("reasoning over 16KB + tool responses over 1MB".to_owned())
    );
}

#[test]
fn compaction_detail_item_reports_a_size_threshold() {
    let compaction = Compaction::new(0, 0).with_tool_calls(PolicySpec::over(
        ToolCallPolicy::Strip {
            request: false,
            response: true,
        },
        ByteSize::from_bytes(1024 * 1024),
    ));

    let item = compaction_detail_item(&compaction);

    assert_eq!(item.text, "turns 1..1 (1 total, tool responses over 1MB)");
    assert_eq!(item.json["tool_calls"]["policy"], "strip");
    assert_eq!(item.json["tool_calls"]["response"], true);
    assert_eq!(item.json["tool_calls"]["over"], "1MB");
}
