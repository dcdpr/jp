use serde_json::json;

use super::*;

fn parameter_schema(tool: &str, name: &str) -> Value {
    let service = GrizzlyService::new(ServerConfig {
        jp_protocol: false,
        note_create: true,
    });
    let tool = service.tool_router.get(tool).expect("the tool is routed");

    tool.input_schema["properties"][name].clone()
}

/// Strict schema validators (such as JP) reject untyped array items.
#[test]
fn note_get_lines_are_integers_or_ranges() {
    assert_eq!(
        parameter_schema("note_get", "lines"),
        json!({
            "description": "Optional line ranges.\nEach element can be an integer (single line) or \
                            a string like \"10:20\"\nfor a range.",
            "type": "array",
            "items": { "type": ["integer", "string"] },
            "default": []
        })
    );
}

/// The advertised schema accepts either a single string or an array of strings.
#[test]
fn note_search_queries_are_a_string_or_strings() {
    assert_eq!(
        parameter_schema("note_search", "queries"),
        json!({
            "description": "Search queries.\nCan be a single string or an array of strings.",
            "type": ["string", "array"],
            "items": { "type": "string" }
        })
    );
}

#[test]
fn note_search_takes_one_query_or_several() {
    let one: NoteSearchRequest = serde_json::from_value(json!({ "queries": "rust" })).unwrap();
    let several: NoteSearchRequest =
        serde_json::from_value(json!({ "queries": ["rust", "jp"] })).unwrap();

    assert_eq!(one.queries.0, ["rust"]);
    assert_eq!(several.queries.0, ["rust", "jp"]);
}
