use jp_conversation::Labels;
use jp_storage::validate::{ConversationPart, StorageLocation, ValidationError};
use jp_term::table::details_markdown;
use serde_json::json;

use super::*;
use crate::{format::label_word_items, tests::test_support::make_id};

#[test]
fn details_show_the_model_beneath_the_title() {
    let details = DetailsFmt::new(make_id(1000))
        .with_title(Some("Rework the config pipeline"))
        .with_model(Some("anthropic/claude-sonnet-4-5"))
        .with_pretty_printing(false);

    assert_eq!(
        details.to_string(),
        "    ID  jp-c10000\n Title  Rework the config pipeline\n Model  \
         anthropic/claude-sonnet-4-5"
    );
    assert_eq!(
        details.json()["model"],
        json!("anthropic/claude-sonnet-4-5")
    );
}

#[test]
fn details_list_the_tools_after_the_attachments() {
    let details = DetailsFmt::new(make_id(1000))
        .with_attachments(vec![DetailItem::plain("file://README.md")])
        .with_tools(vec!["cargo_check".into(), "fs_read_file".into()])
        .with_pretty_printing(false);

    let expected = [
        "          ID  jp-c10000",
        " Attachments",
        "              file://README.md",
        "       Tools",
        "              cargo_check    fs_read_file",
    ];
    assert_eq!(details.to_string(), expected.join("\n"));
    assert_eq!(
        details.json()["tools"],
        json!(["cargo_check", "fs_read_file"])
    );
}

#[test]
fn details_lay_the_labels_out_in_columns() {
    let labels = Labels::from_iter([
        ("branch", vec!["main"]),
        ("crate", vec!["jp_config", "jp_llm"]),
    ]);
    let details = DetailsFmt::new(make_id(1000))
        .with_labels(label_word_items(&labels))
        .with_pretty_printing(false);

    let expected = [
        "     ID  jp-c10000",
        " Labels",
        "         branch=main    crate=jp_config    crate=jp_llm",
    ];
    assert_eq!(details.to_string(), expected.join("\n"));
}

/// The markdown view gives each label value its own row, so no cell spans lines
/// and the table stays one row per line.
#[test]
fn markdown_details_list_one_label_value_per_row() {
    let labels = Labels::from_iter([("crate", vec!["jp_config", "jp_llm"])]);
    let details = DetailsFmt::new(make_id(1000))
        .with_labels(label_word_items(&labels))
        .with_pretty_printing(false);

    assert_eq!(
        details_markdown(None, details.rows()),
        "| ID     | jp-c10000       |
| Labels | crate=jp_config |
|        | crate=jp_llm    |
"
    );
}

#[test]
fn details_without_tools_omit_the_row_but_keep_the_json_key() {
    let details = DetailsFmt::new(make_id(1000)).with_pretty_printing(false);

    assert_eq!(details.to_string(), " ID  jp-c10000");
    assert_eq!(details.json()["tools"], json!([]));
}

fn missing_events() -> ValidationError {
    ValidationError::Missing {
        part: ConversationPart::Events,
        location: StorageLocation::labelled(
            "/ws/.jp/conversations/10000/events.json",
            "events.json",
        ),
    }
}

#[test]
fn details_show_the_status_beneath_the_title_and_the_locations_last() {
    let details = DetailsFmt::new(make_id(1000))
        .with_title(Some("Fix the loader"))
        .with_status(Some(missing_events()))
        .with_locations(vec![
            StorageLocation::new("/ws/.jp/conversations/10000"),
            StorageLocation::new("/user/conversations/10000-fix-the-loader"),
        ])
        .with_pretty_printing(false);

    let expected = [
        "        ID  jp-c10000",
        "     Title  Fix the loader",
        "    Status  unable to load: missing events.json",
        " Locations",
        "            /ws/.jp/conversations/10000",
        "            /user/conversations/10000-fix-the-loader",
    ];
    assert_eq!(details.to_string(), expected.join("\n"));
}

#[test]
fn json_lists_the_locations_and_a_null_status_for_a_conversation_that_loads() {
    let details = DetailsFmt::new(make_id(1000))
        .with_locations(vec![StorageLocation::new("/ws/.jp/conversations/10000")]);

    let json = details.json();

    assert_eq!(json["locations"], json!(["/ws/.jp/conversations/10000"]));
    assert_eq!(json["status"], serde_json::Value::Null);
}

#[test]
fn json_describes_why_a_conversation_does_not_load() {
    let details = DetailsFmt::new(make_id(1000)).with_status(Some(missing_events()));

    assert_eq!(
        details.json()["status"],
        json!({
            "code": "conversation_load_failed",
            "message": "conversation failed to load",
            "causes": [{
                "code": "part_missing",
                "message": "missing conversation part",
                "part": "events",
                "location": "/ws/.jp/conversations/10000/events.json",
            }],
        })
    );
}

/// The payload keeps every key present, so a consumer reads `model: null`
/// rather than a missing key when no model was set.
#[test]
fn json_reports_a_missing_model_as_null() {
    let details = DetailsFmt::new(make_id(1000));

    let json = details.json();

    assert_eq!(json.get("model"), Some(&serde_json::Value::Null));
}
