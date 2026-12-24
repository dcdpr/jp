use serde_json::{from_str, from_value, json, to_value};

use super::*;

#[test]
fn streaming_chunk_with_unmodeled_reasoning_format_parses() {
    let chunk = r#"{
        "id": "gen-1",
        "object": "chat.completion.chunk",
        "created": 1797607859,
        "model": "openai/gpt-5-mini",
        "provider": "Azure",
        "choices": [{
            "index": 0,
            "delta": {
                "content": "",
                "role": "assistant",
                "reasoning": null,
                "reasoning_details": [{
                    "type": "reasoning.encrypted",
                    "data": "encrypted-blob",
                    "format": "azure-openai-responses-v1",
                    "id": "rs_1",
                    "index": 0
                }]
            },
            "finish_reason": null,
            "native_finish_reason": null
        }]
    }"#;

    let completion: ChatCompletion = from_str(chunk).unwrap();

    assert_eq!(completion.choices, vec![Choice::Streaming(
        StreamingChoice {
            finish_reason: None,
            native_finish_reason: None,
            delta: StreamingDelta {
                role: Some("assistant".to_owned()),
                content: Some(String::new()),
                reasoning: None,
                reasoning_details: vec![ReasoningDetails {
                    id: Some("rs_1".to_owned()),
                    format: Some(ReasoningDetailsFormat::Unknown),
                    index: Some(0),
                    kind: ReasoningDetailsKind::Encrypted {
                        data: "encrypted-blob".to_owned(),
                    },
                }],
                tool_calls: vec![],
            },
            error: None,
        }
    )]);
}

#[test]
fn reasoning_details_format_reads_listed_formats() {
    assert_eq!(
        from_value::<ReasoningDetailsFormat>(json!("openai-responses-v1")).unwrap(),
        ReasoningDetailsFormat::OpenaiResponsesV1
    );
    assert_eq!(
        from_value::<ReasoningDetailsFormat>(json!("xai-responses-v1")).unwrap(),
        ReasoningDetailsFormat::XaiResponsesV1
    );
    assert_eq!(
        from_value::<ReasoningDetailsFormat>(json!("anthropic-claude-v1")).unwrap(),
        ReasoningDetailsFormat::AnthropicClaudeV1
    );
    assert_eq!(
        from_value::<ReasoningDetailsFormat>(json!("google-gemini-v1")).unwrap(),
        ReasoningDetailsFormat::GoogleGeminiV1
    );
    assert_eq!(
        from_value::<ReasoningDetailsFormat>(json!("unknown")).unwrap(),
        ReasoningDetailsFormat::Unknown
    );
}

#[test]
fn reasoning_details_format_writes_wire_strings() {
    assert_eq!(
        to_value(ReasoningDetailsFormat::OpenaiResponsesV1).unwrap(),
        json!("openai-responses-v1")
    );
    assert_eq!(
        to_value(ReasoningDetailsFormat::XaiResponsesV1).unwrap(),
        json!("xai-responses-v1")
    );
    assert_eq!(
        to_value(ReasoningDetailsFormat::AnthropicClaudeV1).unwrap(),
        json!("anthropic-claude-v1")
    );
    assert_eq!(
        to_value(ReasoningDetailsFormat::GoogleGeminiV1).unwrap(),
        json!("google-gemini-v1")
    );
    assert_eq!(
        to_value(ReasoningDetailsFormat::Unknown).unwrap(),
        json!("unknown")
    );
}
