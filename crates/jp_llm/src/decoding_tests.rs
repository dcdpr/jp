use std::collections::{BTreeMap, BTreeSet};

use futures::stream;
use serde_json::{Map, Value, json};

use super::*;
use crate::{StreamError, StreamErrorKind, event::FinishReason, event_builder::EventBuilder};

/// A plan that omits `name` when it is `null`.
fn omitting(name: &str) -> SchemaDecoding {
    SchemaDecoding::new(
        Plan {
            omit_null: vec![name.to_owned()],
            ..Plan::default()
        },
        BTreeMap::new(),
    )
}

#[tokio::test]
async fn plans_follow_tool_names_across_interleaved_calls() {
    let mut decoders = SchemaDecoders::default();
    decoders.insert("search", omitting("kinds"));
    let mut events = decoders.attach(
        stream::iter(vec![
            Ok(Event::tool_call_start(0, "call_1", "search")),
            Ok(Event::tool_call_start(1, "call_2", "other")),
            Ok(Event::tool_call_args(0, r#"{"kinds":"#)),
            Ok(Event::tool_call_args(1, r#"{"kinds":null}"#)),
            Ok(Event::tool_call_start(0, "ignored", "other")),
            Ok(Event::tool_call_args(0, "null}")),
            Ok(Event::flush(1)),
            Ok(Event::flush(0)),
        ])
        .boxed(),
    );
    let mut builder = EventBuilder::new();
    let mut calls = vec![];
    while let Some(event) = events.next().await {
        match event.unwrap() {
            Event::Part {
                index,
                part,
                metadata,
            } => builder.handle_part(index, part, metadata),
            Event::Flush { index, metadata } => {
                let event = builder.handle_flush(index, metadata).unwrap().unwrap();
                assert_eq!(event.metadata, Map::new());
                let call = event.into_tool_call_request().unwrap();
                calls.push(json!({"id": call.id, "name": call.name, "arguments": call.arguments}));
            }
            _ => panic!("unexpected event"),
        }
    }
    assert_eq!(calls, vec![
        json!({"id": "call_2", "name": "other", "arguments": {"kinds": null}}),
        json!({"id": "call_1", "name": "search", "arguments": {}}),
    ]);
}

#[tokio::test]
async fn decoding_does_not_hide_chunks_errors_or_incomplete_calls() {
    let mut decoders = SchemaDecoders::default();
    decoders.insert("search", omitting("kinds"));
    let mut events = decoders.attach(
        stream::iter(vec![
            Ok(Event::tool_call_start(0, "call_1", "search")),
            Ok(Event::tool_call_args(0, r#"{"kinds":n"#)),
            Err(StreamError::timeout("fixture timeout")),
            Ok(Event::Finished(FinishReason::MaxTokens)),
        ])
        .boxed(),
    );
    let mut builder = EventBuilder::new();
    let Event::Part {
        index,
        part,
        metadata,
    } = events.next().await.unwrap().unwrap()
    else {
        panic!("expected start");
    };
    builder.handle_part(index, part, metadata);
    let chunk = events.next().await.unwrap().unwrap();
    assert_eq!(chunk, Event::tool_call_args(0, r#"{"kinds":n"#));
    let Event::Part {
        index,
        part,
        metadata,
    } = chunk
    else {
        panic!("expected chunk");
    };
    builder.handle_part(index, part, metadata);
    let error = events.next().await.unwrap().unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::Timeout);
    assert_eq!(error.message(), "fixture timeout");
    assert_eq!(
        events.next().await.unwrap().unwrap(),
        Event::Finished(FinishReason::MaxTokens)
    );
    assert!(events.next().await.is_none());
    assert_eq!(builder.incomplete_tool_calls(), vec!["search"]);
    assert_eq!(builder.drain(), vec![]);
}

#[test]
fn explicit_values_are_preserved() {
    let mut arguments = json!({"kinds": ["Function"], "nullable": null})
        .as_object()
        .unwrap()
        .clone();
    omitting("kinds").apply_object(&mut arguments);
    assert_eq!(
        Value::Object(arguments),
        json!({"kinds": ["Function"], "nullable": null})
    );
}

/// The structured response is decoded once, whole, when it is flushed; the
/// chunks themselves stream through unchanged.
#[tokio::test]
async fn a_structured_response_is_decoded_on_flush() {
    let mut decoders = SchemaDecoders::default();
    decoders.set_output(omitting("tags"));
    let mut events = decoders.attach(
        stream::iter(vec![
            Ok(Event::structured(0, r#"{"title":"x","#)),
            Ok(Event::structured(0, r#""tags":null}"#)),
            Ok(Event::flush(0)),
        ])
        .boxed(),
    );
    let mut builder = EventBuilder::new();
    let mut data = vec![];
    while let Some(event) = events.next().await {
        match event.unwrap() {
            Event::Part {
                index,
                part,
                metadata,
            } => builder.handle_part(index, part, metadata),
            Event::Flush { index, metadata } => {
                let event = builder.handle_flush(index, metadata).unwrap().unwrap();
                let response = event.into_chat_response().unwrap();
                data.extend(response.into_structured_data());
            }
            _ => panic!("unexpected event"),
        }
    }
    assert_eq!(data, vec![json!({"title": "x"})]);
}

/// A definition that refers to itself without nesting would loop forever; each
/// reference is followed once per position of the value.
#[test]
fn a_self_referencing_definition_is_followed_once() {
    let pointer = vec!["$defs".to_owned(), "Loop".to_owned()];
    let decoding = SchemaDecoding::new(
        Plan {
            reference: Some(pointer.clone()),
            ..Plan::default()
        },
        BTreeMap::from([(pointer.clone(), Plan {
            omit_null: vec!["a".to_owned()],
            reference: Some(pointer),
            ..Plan::default()
        })]),
    );
    let mut value = json!({"a": null, "b": null});
    decoding.apply(&mut value);
    assert_eq!(value, json!({"b": null}));
}

/// Two branches whose objects have the same keys but decode differently leave
/// the value alone: a `null` that stands for an omission in one branch may be a
/// value the other accepts.
#[test]
fn an_ambiguous_branch_decodes_nothing() {
    let keys = BTreeSet::from(["value".to_owned()]);
    let decoding = SchemaDecoding::new(
        Plan {
            branches: vec![
                Branch {
                    shape: Shape::Object(keys.clone()),
                    plan: Plan {
                        omit_null: vec!["value".to_owned()],
                        ..Plan::default()
                    },
                },
                Branch {
                    shape: Shape::Object(keys),
                    plan: Plan::default(),
                },
            ],
            ..Plan::default()
        },
        BTreeMap::new(),
    );
    let mut value = json!({"value": null});
    decoding.apply(&mut value);
    assert_eq!(value, json!({"value": null}));
}
