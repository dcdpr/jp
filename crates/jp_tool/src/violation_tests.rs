use std::fs;

use camino_tempfile::tempdir;
use serde_json::json;

use super::*;

/// Every violation is reported, each at the place it occurs, so a model
/// correcting a call fixes all of them in one retry.
#[test]
fn every_violation_is_reported_with_its_path() {
    let schema = json!({
        "type": "object",
        "properties": {
            "count": { "type": "integer", "minimum": 1 },
            "tags": { "type": "array", "items": { "type": "string", "pattern": "^[a-z]+$" } }
        }
    });

    let found = violations(&schema, &json!({ "count": 0, "tags": ["ok", "NO"] })).unwrap();

    assert_eq!(
        Violations(found).to_string(),
        "- at `/count`: must be >=1, but got 0\n- at `/tags/1`: 'NO' does not match pattern \
         '^[a-z]+$'"
    );
}

#[test]
fn a_conforming_value_has_no_violations() {
    let schema = json!({ "type": "object", "properties": { "a": { "type": "string" } } });

    assert_eq!(violations(&schema, &json!({ "a": "x" })), Ok(vec![]));
}

/// A `$ref` into the same document is followed.
#[test]
fn a_reference_is_followed() {
    let schema = json!({
        "type": "object",
        "properties": { "kind": { "$ref": "#/$defs/Kind" } },
        "$defs": { "Kind": { "enum": ["a", "b"] } }
    });

    let found = violations(&schema, &json!({ "kind": "c" })).unwrap();

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, "/kind");
}

/// A `oneOf` whose branches both match is a violation, which a strict encoding
/// that sent the union as `anyOf` cannot enforce itself.
#[test]
fn an_overlapping_one_of_match_is_a_violation() {
    let schema = json!({
        "type": "object",
        "properties": { "n": { "oneOf": [{ "type": "number" }, { "type": "integer" }] } }
    });

    assert_eq!(violations(&schema, &json!({ "n": 2 })).unwrap().len(), 1);
    assert_eq!(violations(&schema, &json!({ "n": 2.5 })), Ok(vec![]));
}

/// A format is an annotation: a value is not refused over one.
#[test]
fn formats_are_not_enforced() {
    let schema = json!({ "type": "string", "format": "date-time" });

    assert_eq!(violations(&schema, &json!("yesterday")), Ok(vec![]));
}

/// Draft 7 makes `format` an assertion, and many MCP servers declare it.
#[test]
fn formats_are_not_enforced_under_draft_7() {
    let schema = json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "type": "object",
        "properties": { "at": { "type": "string", "format": "date-time" } }
    });

    assert_eq!(
        violations(&schema, &json!({ "at": "yesterday" })),
        Ok(vec![])
    );
}

/// Only `format` keywords are dropped, not a property that is called `format`.
#[test]
fn a_property_named_format_is_still_checked() {
    let schema = json!({
        "type": "object",
        "properties": { "format": { "enum": ["json", "text"] } }
    });

    let found = violations(&schema, &json!({ "format": "xml" })).unwrap();

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, "/format");
}

/// A union that no branch matches is one failure, not one per branch.
#[test]
fn an_unmatched_union_is_one_violation() {
    let schema = json!({
        "type": "object",
        "properties": { "n": { "anyOf": [{ "type": "string" }, { "type": "integer" }] } }
    });

    let found = violations(&schema, &json!({ "n": true })).unwrap();

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, "/n");
}

/// A message quotes the offending value, so a long one is cut.
#[test]
fn a_long_message_is_shortened() {
    let schema = json!({ "type": "string", "pattern": "^a$" });

    let found = violations(&schema, &json!("x".repeat(500))).unwrap();

    assert_eq!(found[0].message.chars().count(), MAX_MESSAGE_CHARS);
    assert!(found[0].message.ends_with('…'));
}

/// A reference into another document cannot be followed without fetching it,
/// which the checker never does.
#[test]
fn a_schema_with_a_remote_reference_is_uncheckable() {
    let schema = json!({ "$ref": "https://example.com/schema.json" });

    assert!(violations(&schema, &json!(1)).is_err());
}

/// A schema cannot make the checker read the disk, even a file that holds a
/// valid schema.
#[test]
fn a_schema_with_a_file_reference_is_uncheckable() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("string.json");
    fs::write(&path, r#"{ "type": "string" }"#).unwrap();
    let url = format!(
        "file:///{}",
        path.as_str().trim_start_matches('/').replace('\\', "/")
    );
    let schema = json!({ "$ref": url });

    assert!(violations(&schema, &json!(1)).is_err());
}
