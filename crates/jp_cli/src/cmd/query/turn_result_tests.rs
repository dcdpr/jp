use camino::Utf8Path;
use jp_config::AppConfig;
use jp_conversation::event::TurnStart;
use jp_printer::Printer;
use serde_json::json;

use super::*;
use crate::cmd::query::Query;

/// Append a turn whose structured response is `data`.
fn add_structured_turn(stream: &mut ConversationStream, data: Value) {
    stream.start_turn("question");
    stream
        .current_turn_mut()
        .add_chat_response(ChatResponse::structured(data))
        .build()
        .unwrap();
}

/// A stream of one turn whose structured response is `data`.
fn stream_with_structured(data: Value) -> ConversationStream {
    let mut stream = ConversationStream::new_test();
    add_structured_turn(&mut stream, data);
    stream
}

/// A schema whose root `type` is `kind`.
fn schema_of_type(kind: &str) -> Map<String, Value> {
    Map::from_iter([("type".to_owned(), Value::from(kind))])
}

/// A string is what a string schema asks for, so it is an answer and not a sign
/// the response was cut short.
#[test]
fn turn_structured_data_keeps_a_string_a_string_schema_asks_for() {
    let stream = stream_with_structured(Value::from("a summary"));

    assert_eq!(
        turn_structured_data(&stream, None, Some(&schema_of_type("string"))),
        Ok(Value::from("a summary"))
    );
}

/// The answer breaks the schema in two places; both are named, and nothing is
/// returned for the script to read as a valid answer.
#[test]
fn turn_structured_data_refuses_an_answer_that_breaks_the_schema() {
    let stream = stream_with_structured(json!({ "title": 1, "tags": "x" }));
    let schema = json!({
        "type": "object",
        "properties": {
            "title": { "type": "string" },
            "tags": { "type": "array" }
        }
    });

    let error = turn_structured_data(&stream, None, schema.as_object()).unwrap_err();

    assert_eq!(
        error.to_string(),
        "the assistant's structured response does not match the schema:\n- at `/title`: want \
         string, but got number\n- at `/tags`: want array, but got string"
    );
}

#[test]
fn turn_structured_data_refuses_a_string_an_object_schema_rules_out() {
    let stream = stream_with_structured(Value::from(r#"{"summary": "sho"#));

    assert_eq!(
        turn_structured_data(&stream, None, Some(&schema_of_type("object"))),
        Err(StructuredDataError::NotJson)
    );
}

/// `jp query --schema` stopped before its turn started has no answer of its
/// own, whatever the previous turn left behind.
#[test]
fn turn_structured_data_refuses_a_turn_that_did_not_start() {
    let stream = stream_with_structured(serde_json::json!({"turn": 1}));
    let before = last_request_id(&stream);

    assert_eq!(
        turn_structured_data(&stream, before.as_ref(), Some(&schema_of_type("object"))),
        Err(StructuredDataError::NotStarted)
    );
}

/// Sanitizing the stream before the turn drops a trailing `TurnStart` that has
/// nothing after it, which moves the last turn marker back to an earlier turn
/// although this run appended nothing.
#[test]
fn turn_structured_data_refuses_a_turn_that_did_not_start_after_sanitizing() {
    let mut stream = stream_with_structured(serde_json::json!({"turn": 1}));
    stream.push_event(ConversationEvent::now(TurnStart::default()));
    let before = last_request_id(&stream);

    stream.sanitize();

    assert_eq!(
        turn_structured_data(&stream, before.as_ref(), Some(&schema_of_type("object"))),
        Err(StructuredDataError::NotStarted)
    );
}

/// `--replay` swaps the last turn for a new one, so the conversation has as
/// many turns as before, and the new turn's answer is still this run's.
#[test]
fn turn_structured_data_takes_a_replayed_turns_answer() {
    let mut stream = stream_with_structured(serde_json::json!({"turn": 1}));
    let before = last_request_id(&stream);

    let built = Query {
        replay: true,
        ..Default::default()
    }
    .build_conversation(
        "",
        None,
        &stream,
        true,
        &AppConfig::new_test(),
        Utf8Path::new("/tmp"),
        &Printer::sink(),
    )
    .unwrap();
    built.pending_trim.apply(&mut stream);
    assert_eq!(
        stream.turn_count(),
        0,
        "--replay removes the turn it replays"
    );
    add_structured_turn(&mut stream, serde_json::json!({"turn": 2}));

    assert_eq!(
        turn_structured_data(&stream, before.as_ref(), Some(&schema_of_type("object"))),
        Ok(serde_json::json!({"turn": 2}))
    );
}
