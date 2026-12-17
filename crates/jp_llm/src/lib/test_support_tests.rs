use std::fs;

use chrono::{TimeZone as _, Utc};
use jp_config::model::id::ProviderId;
use jp_conversation::{
    ConversationEvent,
    event::{EventKind, ToolCallRequest},
};
use jp_test::{PrivateDirectory, redact_paths};
use jp_tool::{ToolDefinition, ToolDocs};
use serde_json::{Map, json};

use super::test_support::{
    ProviderTestMode, TestEvent, assert_excludes_directories, assert_tool_calls_match_schema,
    upstream_env,
};

fn tool_call(arguments: Map<String, serde_json::Value>) -> TestEvent {
    TestEvent::Flushed(ConversationEvent::new(
        EventKind::ToolCallRequest(ToolCallRequest::new(
            "call_1".to_owned(),
            "run_me".to_owned(),
            arguments,
        )),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    ))
}

fn run_me() -> Vec<ToolDefinition> {
    vec![ToolDefinition {
        name: "run_me".to_owned(),
        docs: ToolDocs::default(),
        parameters: json!({
            "type": "object",
            "properties": { "foo": { "type": "string" } },
            "required": []
        }),
    }]
}

#[test]
fn a_declared_argument_passes() {
    let arguments = json!({
      "foo": "x"
    })
    .as_object()
    .cloned()
    .unwrap();

    assert_tool_calls_match_schema(&run_me(), &[tool_call(arguments)]);
}

/// The shape a provider produces when the schema never reached the model: a
/// well-formed call naming an argument the tool does not have.
#[test]
#[should_panic(expected = "undeclared argument")]
fn an_invented_argument_fails() {
    let arguments = json!({
      "command": "ls"
    })
    .as_object()
    .cloned()
    .unwrap();

    assert_tool_calls_match_schema(&run_me(), &[tool_call(arguments)]);
}

const HOME: &str = "/Users/bartsimpson";
const TEMP: &str = "/var/folders/ab/cdef/T";

/// A fixture directory where `test_case` holds `contents`, beside another case
/// that names the home directory.
fn fixtures_with(contents: &str) -> camino_tempfile::Utf8TempDir {
    let dir = camino_tempfile::tempdir().unwrap();
    fs::write(dir.path().join("test_case.jsonl"), contents).unwrap();
    fs::write(dir.path().join("other_case.jsonl"), HOME).unwrap();
    dir
}

fn private() -> [PrivateDirectory; 2] {
    [
        PrivateDirectory {
            path: HOME.to_owned(),
            placeholder: "~",
        },
        PrivateDirectory {
            path: TEMP.to_owned(),
            placeholder: "[temp]",
        },
    ]
}

fn check(dir: &camino_tempfile::Utf8TempDir) {
    assert_excludes_directories(dir.path().as_std_path(), "test_case", &private());
}

#[test]
#[should_panic(expected = "names /Users/bartsimpson, a directory private")]
fn a_recording_naming_the_home_directory_fails() {
    check(&fixtures_with(
        "I'm running in `/Users/bartsimpson/project`.",
    ));
}

/// macOS resolves its per-user temporary directory under `/private`, which
/// still contains the path the environment reports.
#[test]
#[should_panic(expected = "names /var/folders/ab/cdef/T, a directory private")]
fn a_recording_naming_the_temporary_directory_fails() {
    check(&fixtures_with(
        "I'm running in `/private/var/folders/ab/cdef/T/jp-agent-recording`.",
    ));
}

/// Only the case being recorded is read, so another case's leak is that case's
/// to report.
#[test]
fn a_clean_recording_passes() {
    check(&fixtures_with("I'm running in `/tmp/jp-agent-recording`."));
}

/// The shape a llama.cpp model listing records: the server binary and the model
/// file, under the recorder's own directories.
#[test]
fn a_response_naming_private_directories_is_redacted() {
    let body = r#"{"args":["/Users/bartsimpson/.llama-app/llama"],"model_path":"/var/folders/ab/cdef/T/model.gguf"}"#;

    assert_eq!(
        redact_paths(body, &private()),
        r#"{"args":["~/.llama-app/llama"],"model_path":"[temp]/model.gguf"}"#
    );
}

const WINDOWS_HOME: &str = r"C:\Users\bartsimpson";

fn windows_private() -> [PrivateDirectory; 1] {
    [PrivateDirectory {
        path: WINDOWS_HOME.to_owned(),
        placeholder: "~",
    }]
}

/// A recording holds a Windows path the way JSON writes it, with every
/// backslash escaped, so the path as the environment reports it never appears
/// in the file.
#[test]
#[should_panic(expected = r"names C:\Users\bartsimpson, a directory private")]
fn a_recording_naming_an_escaped_windows_home_fails() {
    let line = serde_json::to_string(&json!({
        "params": { "cwd": r"C:\Users\bartsimpson\project" }
    }))
    .unwrap();
    let dir = camino_tempfile::tempdir().unwrap();
    fs::write(dir.path().join("test_case.jsonl"), line).unwrap();

    assert_excludes_directories(dir.path().as_std_path(), "test_case", &windows_private());
}

/// A model's answer is a JSON string inside a JSON message, so a path it
/// repeats is escaped twice.
#[test]
#[should_panic(expected = r"names C:\Users\bartsimpson, a directory private")]
fn a_recording_naming_a_twice_escaped_windows_home_fails() {
    let inner = serde_json::to_string(&json!({ "text": r"C:\Users\bartsimpson" })).unwrap();
    let line = serde_json::to_string(&json!({ "message": inner })).unwrap();
    let dir = camino_tempfile::tempdir().unwrap();
    fs::write(dir.path().join("test_case.jsonl"), line).unwrap();

    assert_excludes_directories(dir.path().as_std_path(), "test_case", &windows_private());
}

/// The escaped spellings are the ones `serde_json` writes, which is what every
/// recording is serialized with.
#[test]
fn escaped_forms_match_serde_json() {
    let path = "C:\\Users\\bart \"el barto\"\tsimpson\u{1}";
    let escaped = |text: &str| {
        let quoted = serde_json::to_string(text).unwrap();
        quoted[1..quoted.len() - 1].to_owned()
    };
    let once = escaped(path);

    let forms = PrivateDirectory {
        path: path.to_owned(),
        placeholder: "~",
    }
    .forms();

    assert!(forms.contains(&once), "{forms:?}");
    assert!(forms.contains(&escaped(&once)), "{forms:?}");
}

/// A llama.cpp listing recorded on Windows: the response body is JSON text, so
/// the path in it is escaped once.
#[test]
fn an_escaped_windows_path_in_a_response_is_redacted() {
    let body = r#"{"model_path":"C:\\Users\\bartsimpson\\m.gguf"}"#;

    assert_eq!(
        redact_paths(body, &windows_private()),
        r#"{"model_path":"~\\m.gguf"}"#
    );
}

// One variable per route, so pointing one self-hosted provider at a remote
// server leaves every other provider recording against its own endpoint.
#[test]
fn each_route_reads_its_own_upstream_variable() {
    assert_eq!(
        upstream_env(ProviderId::Vllm, ProviderTestMode::Api),
        "JP_TEST_UPSTREAM_VLLM"
    );
    assert_eq!(
        upstream_env(ProviderId::Llamacpp, ProviderTestMode::Api),
        "JP_TEST_UPSTREAM_LLAMACPP"
    );
    assert_eq!(
        upstream_env(ProviderId::Openai, ProviderTestMode::Api),
        "JP_TEST_UPSTREAM_OPENAI"
    );
    assert_eq!(
        upstream_env(ProviderId::Openai, ProviderTestMode::Subscription),
        "JP_TEST_UPSTREAM_OPENAI_SUBSCRIPTION"
    );
}
