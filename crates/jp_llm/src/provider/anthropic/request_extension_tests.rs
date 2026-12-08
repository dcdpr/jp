//! Tests that each request of a conversation extends the request sent before
//! it, and of the helper that checks it.

use jp_attachment::Attachment;
use jp_conversation::{
    event::{ToolCallRequest, ToolCallResponse},
    thread::Thread,
};
use jp_tool::ToolDocs;
use test_log::test;

use super::test_support::{RequestDifference, assert_extends, extension_difference};
use crate::{provider::anthropic::*, query::Truncation};

fn system(text: &str) -> types::SystemContent {
    types::SystemContent::Text(text.into())
}

fn tool(name: &str) -> types::Tool {
    types::Tool::Custom(types::CustomTool {
        name: name.to_owned(),
        input_schema: types::ToolInputSchema::default(),
        description: None,
        cache_control: None,
        strict: None,
    })
}

fn text(text: &str) -> types::MessageContent {
    types::MessageContent::Text(text.into())
}

fn user(content: Vec<types::MessageContent>) -> types::Message {
    types::Message {
        role: types::MessageRole::User,
        content: types::MessageContentList(content),
    }
}

fn assistant(content: Vec<types::MessageContent>) -> types::Message {
    types::Message {
        role: types::MessageRole::Assistant,
        content: types::MessageContentList(content),
    }
}

fn request(
    system: Vec<types::SystemContent>,
    tools: Vec<types::Tool>,
    messages: Vec<types::Message>,
) -> types::CreateMessagesRequest {
    let mut builder = types::CreateMessagesRequestBuilder::default();
    builder
        .model("claude-test".to_owned())
        .tools(tools)
        .messages(messages);

    if !system.is_empty() {
        builder.system(System::Content(system));
    }

    builder.build().expect("a valid request")
}

#[test]
fn a_request_with_messages_appended_extends_the_previous_one() {
    let earlier = request(vec![system("Be brief.")], vec![tool("read")], vec![user(
        vec![text("What is 2 + 2?")],
    )]);
    let later = request(vec![system("Be brief.")], vec![tool("read")], vec![
        user(vec![text("What is 2 + 2?")]),
        assistant(vec![text("4.")]),
        user(vec![text("And 3 + 3?")]),
    ]);

    assert_eq!(extension_difference(&earlier, &later), None);
}

/// Consecutive events of one role share a message, so a user reply that follows
/// an interrupted response joins the message of the prompt before it.
#[test]
fn a_last_message_that_gains_blocks_extends_the_previous_request() {
    let earlier = request(vec![], vec![], vec![user(vec![text("What is 2 + 2?")])]);
    let later = request(vec![], vec![], vec![user(vec![
        text("What is 2 + 2?"),
        text("In base 3, please."),
    ])]);

    assert_eq!(extension_difference(&earlier, &later), None);
}

#[test]
fn cache_control_markers_are_not_compared() {
    let document = |cache_control| {
        types::MessageContent::Document(types::Document {
            source: types::DocumentSource::Content {
                content: types::DocumentSourceContent::Blocks(vec![
                    types::ContentBlockSourceContent::Text {
                        text: "fn main() {}".to_owned(),
                        cache_control,
                    },
                ]),
            },
            title: Some("main.rs".to_owned()),
            context: None,
            citations: None,
            cache_control,
        })
    };
    let marker = Some(types::CacheControl::default());

    let marked = request(
        vec![types::SystemContent::Text(types::Text {
            text: "Be brief.".to_owned(),
            cache_control: marker,
        })],
        vec![types::Tool::Custom(types::CustomTool {
            name: "read".to_owned(),
            input_schema: types::ToolInputSchema::default(),
            description: None,
            cache_control: marker,
            strict: None,
        })],
        vec![user(vec![
            document(marker),
            types::MessageContent::Text(types::Text {
                text: "What does this print?".to_owned(),
                cache_control: marker,
            }),
        ])],
    );
    let unmarked = request(vec![system("Be brief.")], vec![tool("read")], vec![user(
        vec![document(None), text("What does this print?")],
    )]);

    assert_eq!(extension_difference(&marked, &unmarked), None);
    assert_eq!(extension_difference(&unmarked, &marked), None);
}

/// Only the markers the Messages API defines are ignored.
/// A tool parameter that happens to be named `cache_control` is part of the
/// tool's definition.
#[test]
fn a_tool_parameter_named_cache_control_is_compared() {
    let tool_with_parameter = |kind: &str| {
        let schema = json!({
            "type": "object",
            "properties": { "cache_control": { "type": kind } },
        });

        types::Tool::Custom(types::CustomTool {
            name: "fetch".to_owned(),
            input_schema: schema.as_object().unwrap().clone().into(),
            description: None,
            cache_control: None,
            strict: None,
        })
    };

    let earlier = request(vec![], vec![tool_with_parameter("string")], vec![]);
    let later = request(vec![], vec![tool_with_parameter("boolean")], vec![]);

    assert_eq!(
        extension_difference(&earlier, &later),
        Some(RequestDifference {
            path: "tools[0]".to_owned(),
            earlier: Some(json!({
                "type": "custom",
                "name": "fetch",
                "input_schema": {
                    "type": "object",
                    "properties": { "cache_control": { "type": "string" } },
                },
            })),
            later: Some(json!({
                "type": "custom",
                "name": "fetch",
                "input_schema": {
                    "type": "object",
                    "properties": { "cache_control": { "type": "boolean" } },
                },
            })),
        })
    );
}

/// `tools` precedes every message, so a tool appended at its end changes what
/// every earlier thinking block is checked against.
#[test]
fn a_tool_appended_to_tools_is_a_difference() {
    let messages = || vec![user(vec![text("What is 2 + 2?")])];
    let earlier = request(vec![], vec![tool("read")], messages());
    let later = request(vec![], vec![tool("read"), tool("write")], messages());

    assert_eq!(
        extension_difference(&earlier, &later),
        Some(RequestDifference {
            path: "tools[1]".to_owned(),
            earlier: None,
            later: Some(json!({
                "type": "custom",
                "name": "write",
                "input_schema": { "type": "object" },
            })),
        })
    );
}

/// `system` precedes every message, so a block appended at its end changes what
/// every earlier thinking block is checked against.
#[test]
fn a_block_appended_to_system_is_a_difference() {
    let messages = || vec![user(vec![text("What is 2 + 2?")])];
    let earlier = request(vec![system("Be brief.")], vec![], messages());
    let later = request(
        vec![system("Be brief."), system("Answer in French.")],
        vec![],
        messages(),
    );

    assert_eq!(
        extension_difference(&earlier, &later),
        Some(RequestDifference {
            path: "system[1]".to_owned(),
            earlier: None,
            later: Some(json!({ "type": "text", "text": "Answer in French." })),
        })
    );
}

#[test]
fn two_tools_that_swap_places_are_a_difference() {
    let messages = || vec![user(vec![text("What is 2 + 2?")])];
    let earlier = request(vec![], vec![tool("read"), tool("write")], messages());
    let later = request(vec![], vec![tool("write"), tool("read")], messages());

    assert_eq!(
        extension_difference(&earlier, &later),
        Some(RequestDifference {
            path: "tools[0]".to_owned(),
            earlier: Some(json!({
                "type": "custom",
                "name": "read",
                "input_schema": { "type": "object" },
            })),
            later: Some(json!({
                "type": "custom",
                "name": "write",
                "input_schema": { "type": "object" },
            })),
        })
    );
}

#[test]
fn a_changed_block_of_an_earlier_message_is_a_difference() {
    let earlier = request(vec![], vec![], vec![
        user(vec![text("What is 2 + 2?")]),
        assistant(vec![text("4.")]),
    ]);
    let later = request(vec![], vec![], vec![
        user(vec![text("What is 2 + 3?")]),
        assistant(vec![text("4.")]),
        user(vec![text("Are you sure?")]),
    ]);

    assert_eq!(
        extension_difference(&earlier, &later),
        Some(RequestDifference {
            path: "messages[0].content[0]".to_owned(),
            earlier: Some(json!({ "type": "text", "text": "What is 2 + 2?" })),
            later: Some(json!({ "type": "text", "text": "What is 2 + 3?" })),
        })
    );
}

/// Only the last message may gain blocks.
/// A block appended to any other message precedes the messages after it.
#[test]
fn a_block_appended_to_a_message_before_the_last_is_a_difference() {
    let earlier = request(vec![], vec![], vec![
        user(vec![text("What is 2 + 2?")]),
        assistant(vec![text("4.")]),
    ]);
    let later = request(vec![], vec![], vec![
        user(vec![text("What is 2 + 2?"), text("In base 3, please.")]),
        assistant(vec![text("4.")]),
    ]);

    assert_eq!(
        extension_difference(&earlier, &later),
        Some(RequestDifference {
            path: "messages[0].content[1]".to_owned(),
            earlier: None,
            later: Some(json!({ "type": "text", "text": "In base 3, please." })),
        })
    );
}

#[test]
fn a_last_message_that_loses_a_block_is_a_difference() {
    let earlier = request(vec![], vec![], vec![user(vec![
        text("What is 2 + 2?"),
        text("In base 3, please."),
    ])]);
    let later = request(vec![], vec![], vec![
        user(vec![text("What is 2 + 2?")]),
        assistant(vec![text("11.")]),
    ]);

    assert_eq!(
        extension_difference(&earlier, &later),
        Some(RequestDifference {
            path: "messages[0].content[1]".to_owned(),
            earlier: Some(json!({ "type": "text", "text": "In base 3, please." })),
            later: None,
        })
    );
}

#[test]
fn a_message_that_changes_role_is_a_difference() {
    let earlier = request(vec![], vec![], vec![
        user(vec![text("What is 2 + 2?")]),
        assistant(vec![text("4.")]),
    ]);
    let later = request(vec![], vec![], vec![
        user(vec![text("What is 2 + 2?")]),
        user(vec![text("4.")]),
    ]);

    assert_eq!(
        extension_difference(&earlier, &later),
        Some(RequestDifference {
            path: "messages[1].role".to_owned(),
            earlier: Some(json!("assistant")),
            later: Some(json!("user")),
        })
    );
}

#[test]
fn a_missing_message_is_a_difference() {
    let earlier = request(vec![], vec![], vec![
        user(vec![text("What is 2 + 2?")]),
        assistant(vec![text("4.")]),
    ]);
    let later = request(vec![], vec![], vec![user(vec![text("What is 2 + 2?")])]);

    assert_eq!(
        extension_difference(&earlier, &later),
        Some(RequestDifference {
            path: "messages[1]".to_owned(),
            earlier: Some(json!({
                "role": "assistant",
                "content": [{ "type": "text", "text": "4." }],
            })),
            later: None,
        })
    );
}

#[test]
#[should_panic(
    expected = "the request does not extend the one before it: `system[0]` differs: the earlier \
                request has {\"type\":\"text\",\"text\":\"Be brief.\"}, the later request has \
                nothing"
)]
fn assert_extends_panics_with_the_first_difference() {
    let earlier = request(vec![system("Be brief.")], vec![tool("read")], vec![]);
    let later = request(vec![], vec![], vec![]);

    assert_extends(&earlier, &later);
}

const SYSTEM_PROMPT: &str = "You are a careful assistant. Show your working.";

/// A tool taking one `city` argument.
fn city_tool(name: &str) -> ToolDefinition {
    ToolDefinition {
        name: name.to_owned(),
        docs: ToolDocs::default(),
        parameters: json!({
            "type": "object",
            "properties": { "city": { "type": "string" } },
        }),
    }
}

/// Build the request JP sends to Claude Fable 5.2 for `events`.
fn fable_request(
    system_prompt: &str,
    attachments: Vec<Attachment>,
    tools: Vec<ToolDefinition>,
    events: &ConversationStream,
) -> types::CreateMessagesRequest {
    let model = table_details(&"claude-fable-5-2".parse().unwrap()).unwrap();
    let query = ChatQuery {
        thread: Thread {
            system_prompt: Some(system_prompt.to_owned()),
            sections: vec![],
            attachments,
            events: events.clone(),
        },
        tools,
        tool_choice: ToolChoice::Auto,
        truncation: Truncation::default(),
    };

    let (request, ..) = create_request(&model, query, true, &BetaFeatures(vec![]), false).unwrap();
    request
}

/// Append an answer with signed thinking to `events`.
fn answer(events: &mut ConversationStream, signature: &str, message: &str) {
    events.extend([
        ConversationEvent::now(ChatResponse::reasoning("Working it out."))
            .with_metadata_field(THINKING_SIGNATURE_KEY, signature),
        ConversationEvent::now(ChatResponse::message(message)),
    ]);
}

/// The requests of a turn with a tool call, and the first request of the turn
/// after it, built with the same system prompt, attachment, and tool.
#[test]
fn consecutive_requests_of_an_unchanged_conversation_extend_each_other() {
    let attachments = || vec![Attachment::text("notes.md", "The trip starts in Paris.")];
    let tools = || vec![city_tool("get_weather")];

    let mut events = ConversationStream::new_test().with_turn("What is the weather there?");
    let first = fable_request(SYSTEM_PROMPT, attachments(), tools(), &events);

    events.extend([
        ConversationEvent::now(ChatResponse::reasoning("The trip starts in Paris."))
            .with_metadata_field(THINKING_SIGNATURE_KEY, "sig_1"),
        ConversationEvent::now(ToolCallRequest {
            id: "call_1".to_owned(),
            name: "get_weather".to_owned(),
            arguments: Map::from_iter([("city".to_owned(), json!("Paris"))]),
        }),
        ConversationEvent::now(ToolCallResponse {
            id: "call_1".to_owned(),
            result: Ok("Sunny, 21 degrees.".to_owned()),
        }),
    ]);
    let second = fable_request(SYSTEM_PROMPT, attachments(), tools(), &events);

    answer(&mut events, "sig_2", "It is sunny in Paris.");
    events.start_turn("And tomorrow?");
    let third = fable_request(SYSTEM_PROMPT, attachments(), tools(), &events);

    // user; assistant with the tool call, user with its result; assistant
    // with the answer, user.
    assert_eq!(
        [
            first.messages.len(),
            second.messages.len(),
            third.messages.len()
        ],
        [1, 3, 5]
    );

    // The tool-result request replays the reasoning behind the call, so the
    // prefix checks below cover a native thinking block.
    assert_eq!(
        serde_json::to_value(&second.messages[1]).unwrap(),
        json!({
            "role": "assistant",
            "content": [
                {
                    "type": "thinking",
                    "thinking": "The trip starts in Paris.",
                    "signature": "sig_1",
                },
                {
                    "type": "tool_use",
                    "id": "call_1",
                    "name": "get_weather",
                    "input": { "city": "Paris" },
                },
            ],
        })
    );

    assert_extends(&first, &second);
    assert_extends(&second, &third);
}

/// An attachment is resolved again for every request, and its content is sent
/// in the first user message, so new content rewrites a message the
/// conversation already sent.
///
/// RFD 065 phase 3 removes this exception: it records the resolved resources on
/// the chat request that attached them.
/// The requests then extend each other, and this test asserts that instead.
#[test]
fn a_changed_attachment_is_a_difference() {
    let mut events = ConversationStream::new_test().with_turn("What day is it?");
    let first = fable_request(
        SYSTEM_PROMPT,
        vec![Attachment::text("cmd://date", "Mon Dec  7 2026")],
        vec![],
        &events,
    );

    answer(&mut events, "sig_1", "It is Monday.");
    events.start_turn("And now?");
    let second = fable_request(
        SYSTEM_PROMPT,
        vec![Attachment::text("cmd://date", "Tue Dec  8 2026")],
        vec![],
        &events,
    );

    assert_eq!(
        extension_difference(&first, &second),
        Some(RequestDifference {
            path: "messages[0].content[0]".to_owned(),
            earlier: Some(json!({
                "type": "document",
                "source": {
                    "type": "text",
                    "media_type": "text/plain",
                    "data": "Mon Dec  7 2026",
                },
                "title": "cmd://date",
            })),
            later: Some(json!({
                "type": "document",
                "source": {
                    "type": "text",
                    "media_type": "text/plain",
                    "data": "Tue Dec  8 2026",
                },
                "title": "cmd://date",
            })),
        })
    );
}

/// The system prompt is sent in top-level `system` as it reads when the request
/// is built, so a change to it rewrites what precedes every message.
///
/// RFD D71 phase 3 removes this exception: top-level `system` keeps the text of
/// the first request, and a change is appended as a system message.
/// The requests then extend each other, and this test asserts that instead.
#[test]
fn a_system_prompt_change_is_a_difference() {
    let mut events = ConversationStream::new_test().with_turn("What is 2 + 2?");
    let first = fable_request(SYSTEM_PROMPT, vec![], vec![], &events);

    answer(&mut events, "sig_1", "2 + 2 = 4.");
    events.start_turn("And 3 + 3?");
    let second = fable_request(
        "You are a careful assistant. Show your working, and keep your answers short.",
        vec![],
        vec![],
        &events,
    );

    assert_eq!(
        extension_difference(&first, &second),
        Some(RequestDifference {
            path: "system[0]".to_owned(),
            earlier: Some(json!({
                "type": "text",
                "text": "You are a careful assistant. Show your working.",
            })),
            later: Some(json!({
                "type": "text",
                "text": "You are a careful assistant. Show your working, and keep your answers \
                         short.",
            })),
        })
    );
}

/// `tools` holds the tools enabled when the request is built, so enabling a
/// tool rewrites what precedes every message.
///
/// RFD D71 phase 4 removes this exception: `tools` declares the tool deferred
/// from the first request on, and enabling it is appended as a system message.
/// The requests then extend each other, and this test asserts that instead.
#[test]
fn an_enabled_tool_is_a_difference() {
    let mut events = ConversationStream::new_test().with_turn("What is 2 + 2?");
    let first = fable_request(
        SYSTEM_PROMPT,
        vec![],
        vec![city_tool("get_weather")],
        &events,
    );

    answer(&mut events, "sig_1", "2 + 2 = 4.");
    events.start_turn("And 3 + 3?");
    let second = fable_request(
        SYSTEM_PROMPT,
        vec![],
        vec![city_tool("get_weather"), city_tool("get_population")],
        &events,
    );

    assert_eq!(
        extension_difference(&first, &second),
        Some(RequestDifference {
            path: "tools[1]".to_owned(),
            earlier: None,
            later: Some(json!({
                "type": "custom",
                "name": "get_population",
                "input_schema": {
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                },
            })),
        })
    );
}
