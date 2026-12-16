use chrono::{TimeZone as _, Timelike as _};
use jp_config::{
    PartialAppConfig, PartialConfigDelta as _,
    conversation::tool::{PartialToolConfig, RunMode, ToolSource, access::FsRuleConfig},
    model::id::{
        MissingModelError, ModelIdConfig, Name, PartialModelIdConfig, PartialModelIdOrAliasConfig,
        ProviderId,
    },
    plugins::command::{CommandPluginConfig, PartialCommandPluginConfig, RunPolicy},
    types::{
        map::MergeableMap,
        vec::{MergeableVec, MergedVec, MergedVecStrategy},
    },
};
use serde_json::{Map, Value};

use super::*;
use crate::{
    Compaction, CompactionRange, RangeBound, ReasoningPolicy, ToolCallPolicy,
    event::{
        ChatResponse, InquiryQuestion, InquiryRequest, InquiryResponse, InquirySource,
        ToolCallRequest,
    },
    resolve_range,
    stream::entry::StoredEvent,
};

#[path = "event_id_repair_tests.rs"]
mod event_id_repair_tests;

#[path = "event_id_tests.rs"]
mod event_id_tests;

#[path = "turn_summary_tests.rs"]
mod turn_summary_tests;

#[path = "test_support.rs"]
mod test_support;

/// Wrap a payload with a fixed ID for serialization assertions.
fn fixed_entry(payload: EventPayload) -> InternalEvent {
    InternalEvent {
        event_id: EventId::fixed("entry01"),
        payload,
    }
}

/// A fixed timestamp for config delta events.
fn delta_timestamp() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()
}

/// A stream whose base config declares one MCP server with `arguments`.
fn stream_with_server(arguments: &[&str]) -> ConversationStream {
    use jp_config::providers::mcp::{McpProviderConfig, StdioConfig};

    let mut config = jp_config::AppConfig::new_test();
    config.providers.mcp.insert(
        "bookworm".to_owned(),
        McpProviderConfig::Stdio(StdioConfig {
            command: "just".into(),
            arguments: arguments.iter().map(|a| (*a).to_owned()).collect(),
            variables: vec![],
            checksum: None,
            optional: false,
            startup_timeout_secs: 60,
        }),
    );

    ConversationStream::new(std::sync::Arc::new(config))
}

/// A partial setting the `bookworm` server's arguments and nothing else.
fn server_arguments_partial(arguments: &[&str]) -> jp_config::PartialAppConfig {
    arguments_partial(
        arguments
            .iter()
            .map(|a| (*a).to_owned())
            .collect::<Vec<_>>(),
    )
}

/// The same, with the list stating `replace` explicitly.
fn replacing_server_arguments_partial(arguments: &[&str]) -> jp_config::PartialAppConfig {
    server_arguments_partial_with(arguments, MergedVecStrategy::Replace)
}

/// The same, with the list asking to extend rather than replace.
fn appending_server_arguments_partial(arguments: &[&str]) -> jp_config::PartialAppConfig {
    server_arguments_partial_with(arguments, MergedVecStrategy::Append)
}

fn server_arguments_partial_with(
    arguments: &[&str],
    strategy: MergedVecStrategy,
) -> jp_config::PartialAppConfig {
    arguments_partial(MergeableVec::Merged(MergedVec {
        value: arguments.iter().map(|a| (*a).to_owned()).collect(),
        strategy: Some(strategy),
        dedup: None,
        discard_when_merged: false,
    }))
}

fn arguments_partial(arguments: impl Into<MergeableVec<String>>) -> jp_config::PartialAppConfig {
    use jp_config::providers::mcp::{PartialMcpProviderConfig, PartialStdioConfig};

    let mut partial = jp_config::PartialAppConfig::empty();
    partial.providers.mcp.insert(
        "bookworm".to_owned(),
        PartialMcpProviderConfig::Stdio(PartialStdioConfig {
            arguments: Some(arguments.into()),
            ..PartialStdioConfig::default()
        }),
    );
    partial
}

/// The resolved `arguments` of the `bookworm` server.
fn resolved_arguments(stream: &ConversationStream) -> Vec<String> {
    use jp_config::providers::mcp::McpProviderConfig;

    let config = stream.config().expect("the stream resolves");
    let McpProviderConfig::Stdio(stdio) = &config.providers.mcp["bookworm"] else {
        panic!("bookworm is a stdio server");
    };
    stdio.arguments.clone()
}

/// Clearing a field lets the delta's value land whole.
///
/// The delta's list asks to append, so without the clear it would be added to
/// the one already there.
#[test]
fn an_unset_clears_a_field_before_the_delta_merges() {
    let mut stream = stream_with_server(&["serve", "--verbose"]);

    stream.add_config_delta(ApplyDelta::with_unsets(
        delta_timestamp(),
        appending_server_arguments_partial(&["serve"]),
        vec!["providers.mcp.bookworm.arguments".to_owned()],
    ));

    assert_eq!(resolved_arguments(&stream), ["serve"]);
}

/// A list that states `replace` needs no clear to reach the same result.
///
/// `arguments` carries its own merge strategy, so a delta can shorten the list
/// on its own.
/// `unsets` remains for what cannot say it: a scalar going away, and a list
/// whose merge strategy is fixed by its field.
#[test]
fn a_replacing_list_needs_no_unset() {
    let mut stream = stream_with_server(&["serve", "--verbose"]);

    stream.add_config_delta(ApplyDelta::new(
        delta_timestamp(),
        replacing_server_arguments_partial(&["serve"]),
    ));

    assert_eq!(resolved_arguments(&stream), ["serve"]);
}

/// Left to append, the same values grow the list rather than shortening it.
///
/// Appended arguments keep duplicates: repetition is meaningful on a command
/// line.
/// A delta naming the one argument to keep therefore lands next to the one it
/// meant to drop, the same result the identical value in a config file
/// produces.
#[test]
fn without_an_unset_an_appending_delta_grows_the_list() {
    let mut stream = stream_with_server(&["serve", "--verbose"]);

    stream.add_config_delta(ApplyDelta::new(
        delta_timestamp(),
        appending_server_arguments_partial(&["serve"]),
    ));

    assert_eq!(resolved_arguments(&stream), ["serve", "--verbose", "serve"]);
    assert_eq!(
        stream.config_deltas().count(),
        1,
        "the delta is recorded rather than silently dropped"
    );
}

/// A plain argument list replaces the stored one, as it does between config
/// files.
#[test]
fn a_plain_argument_list_in_a_delta_replaces_the_list() {
    let mut stream = stream_with_server(&["serve", "--verbose"]);

    stream.add_config_delta(ApplyDelta::new(
        delta_timestamp(),
        server_arguments_partial(&["serve"]),
    ));

    assert_eq!(resolved_arguments(&stream), ["serve"]);
}

/// A delta with no values and no clears changes nothing, so it is not recorded.
#[test]
fn an_apply_that_changes_nothing_is_not_recorded() {
    let mut stream = stream_with_server(&["serve"]);

    stream.add_config_delta(ApplyDelta::new(
        delta_timestamp(),
        jp_config::PartialAppConfig::empty(),
    ));

    assert_eq!(stream.config_deltas().count(), 0);
    assert_eq!(resolved_arguments(&stream), ["serve"]);
}

/// A delta that only clears carries no diff, and is still worth recording.
#[test]
fn a_delta_that_only_clears_is_recorded() {
    let mut stream = stream_with_server(&["serve"]);

    stream.add_config_delta(ApplyDelta::with_unsets(
        delta_timestamp(),
        jp_config::PartialAppConfig::empty(),
        vec!["providers.mcp.bookworm.arguments".to_owned()],
    ));

    assert_eq!(resolved_arguments(&stream), [] as [String; 0]);
}

/// A stream that never cleared anything reports nothing, deltas or not.
#[test]
fn config_unsets_is_empty_without_a_clearing_delta() {
    let mut stream = stream_with_server(&["serve"]);
    stream.add_config_delta(ApplyDelta::new(
        delta_timestamp(),
        server_arguments_partial(&["run"]),
    ));

    assert_eq!(stream.config_unsets().unwrap(), [] as [String; 0]);
}

#[test]
fn config_unsets_keeps_clears_across_unrelated_deltas() {
    let mut stream = stream_with_server(&["serve"]);
    stream.add_config_delta(ApplyDelta::with_unsets(
        delta_timestamp(),
        PartialAppConfig::empty(),
        vec![
            "assistant.name".to_owned(),
            "providers.mcp.bookworm.arguments".to_owned(),
        ],
    ));
    let mut partial = PartialAppConfig::empty();
    partial.user.name = Some("Alice".to_owned());
    stream.add_config_delta(ApplyDelta::new(delta_timestamp(), partial));

    assert_eq!(stream.config_unsets().unwrap(), [
        "assistant.name",
        "providers.mcp.bookworm.arguments",
    ]);
}

#[test]
fn config_unsets_drops_a_path_when_a_later_delta_sets_it() {
    let mut stream = stream_with_server(&["serve"]);
    stream.add_config_delta(ApplyDelta::with_unsets(
        delta_timestamp(),
        PartialAppConfig::empty(),
        vec![
            "assistant.name".to_owned(),
            "providers.mcp.bookworm.arguments".to_owned(),
        ],
    ));
    stream.add_config_delta(ApplyDelta::new(
        delta_timestamp(),
        server_arguments_partial(&["run"]),
    ));

    assert_eq!(stream.config_unsets().unwrap(), ["assistant.name"]);
}

#[test]
fn config_unsets_excludes_a_same_delta_replacement() {
    let mut stream = stream_with_server(&["serve", "--verbose"]);
    stream.add_config_delta(ApplyDelta::with_unsets(
        delta_timestamp(),
        server_arguments_partial(&["serve"]),
        vec![
            "assistant.name".to_owned(),
            "providers.mcp.bookworm.arguments".to_owned(),
        ],
    ));

    assert_eq!(stream.config_unsets().unwrap(), ["assistant.name"]);
}

#[test]
fn config_unsets_discards_clears_before_a_reset() {
    let mut stream = stream_with_server(&["serve"]);
    stream.add_config_delta(ApplyDelta::with_unsets(
        delta_timestamp(),
        PartialAppConfig::empty(),
        vec!["assistant.name".to_owned()],
    ));
    stream.add_config_delta(ResetDelta {
        timestamp: delta_timestamp(),
    });
    stream.add_config_delta(ApplyDelta::with_unsets(
        delta_timestamp(),
        PartialAppConfig::empty(),
        vec!["user.name".to_owned()],
    ));

    assert_eq!(stream.config_unsets().unwrap(), ["user.name"]);
}

#[test]
fn config_unsets_keeps_a_removed_map_entry() {
    let mut stream = stream_with_server(&["serve"]);
    stream.add_config_delta(ApplyDelta::with_unsets(
        delta_timestamp(),
        PartialAppConfig::empty(),
        vec!["providers.mcp.bookworm".to_owned()],
    ));

    assert_eq!(stream.config_unsets().unwrap(), ["providers.mcp.bookworm"]);
}

#[test]
fn config_unsets_deduplicates_paths_and_ignores_unknown_fields() {
    let mut stream = stream_with_server(&["serve"]);
    stream.add_config_delta(ApplyDelta::with_unsets(
        delta_timestamp(),
        PartialAppConfig::empty(),
        vec![
            "assistant.name".to_owned(),
            "assistant.removed_field".to_owned(),
            "assistant.name".to_owned(),
        ],
    ));

    assert_eq!(stream.config_unsets().unwrap(), ["assistant.name"]);
}

/// A config granting the local tool `bash` the named access rules.
///
/// Both rule lists carry their own merge strategy, which is what puts them on
/// the path under test: a list that states `replace` needs no separate report
/// that merging cannot reach its value, so nothing about it lands in `unsets`.
fn config_with_access(fs_paths: &[&str], env_names: &[&str]) -> jp_config::AppConfig {
    use jp_config::conversation::tool::access::{
        PartialAccessConfig, PartialEnvRuleConfig, PartialFsRuleConfig,
    };

    let mut partial = PartialAppConfig::new_test();
    partial
        .conversation
        .tools
        .tools
        .insert("bash".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Local { tool: None }),
            access: Some(PartialAccessConfig {
                fs: fs_paths
                    .iter()
                    .map(|path| PartialFsRuleConfig {
                        path: Some((*path).to_owned()),
                        read: Some(true),
                        ..PartialFsRuleConfig::default()
                    })
                    .collect(),
                env: env_names
                    .iter()
                    .map(|name| PartialEnvRuleConfig {
                        name: Some((*name).to_owned()),
                        read: Some(true),
                    })
                    .collect(),
            }),
            ..PartialToolConfig::default()
        });

    jp_config::util::build(partial).expect("valid config")
}

/// A stream whose base config grants `bash` the named access rules.
fn stream_with_access(fs_paths: &[&str], env_names: &[&str]) -> ConversationStream {
    ConversationStream::new(Arc::new(config_with_access(fs_paths, env_names)))
}

/// The rules `bash` resolves to, as `(fs paths, env names)`.
///
/// A tool with no rules of either type reads as two empty lists, which is what
/// losing a grant looks like from here.
fn resolved_access(stream: &ConversationStream) -> (Vec<String>, Vec<String>) {
    let config = stream.config().expect("the stream resolves");
    let tool = config
        .conversation
        .tools
        .get("bash")
        .expect("the tool is configured");

    tool.access().map_or_else(Default::default, |access| {
        (
            access.fs.iter().map(|rule| rule.path.clone()).collect(),
            access.env.iter().map(|rule| rule.name.clone()).collect(),
        )
    })
}

/// The delta `jp query` computes for an invocation resolving to `target`.
///
/// Mirrors `get_config_delta_from_cli`: diff the stream's current config
/// against the invocation's, recording the paths merging cannot reach.
fn query_shaped_delta(stream: &ConversationStream, target: &jp_config::AppConfig) -> ApplyDelta {
    let current = stream.config().expect("the stream resolves").to_partial();

    let mut unsets = Vec::new();
    let delta = current.delta_with_unsets(target.to_partial(), "", &mut unsets);

    ApplyDelta::with_unsets(delta_timestamp(), delta, unsets)
}

/// Granting a tool one more path keeps the paths it already had.
///
/// The delta for an appended rule carries just that rule, shaped to append.
/// Read a second time as though it were a complete rule set, it says the tool
/// now has exactly the one rule, and the fold drops the rest.
#[test]
fn appending_an_access_rule_keeps_the_rules_already_there() {
    let mut stream = stream_with_access(&["src"], &[]);
    let target = config_with_access(&["src", "docs"], &[]);
    let delta = query_shaped_delta(&stream, &target);

    // An apply carrying a clear is stored as given. This test is about the
    // other path, so the fixture has to reach it.
    assert!(
        delta.unsets.is_empty(),
        "the fixture must exercise the unset-free path"
    );

    stream.add_config_delta(delta);

    assert_eq!(resolved_access(&stream).0, ["src", "docs"]);
}

/// Repeating an invocation records nothing the second time.
///
/// Both sides of the diff are `to_partial()` snapshots, which carry the same
/// shape as each other.
/// The delta already in the stream carries a different one — a bare list where
/// a snapshot has a `replace` envelope — but it never takes part in the
/// comparison: it is folded into the resolved config first, and the diff is
/// taken from there.
#[test]
fn a_repeated_invocation_records_no_second_delta() {
    let mut stream = stream_with_access(&["src"], &[]);
    let target = config_with_access(&["src", "docs"], &[]);

    let first = query_shaped_delta(&stream, &target);
    stream.add_config_delta(first);
    assert_eq!(stream.config_deltas().count(), 1);

    // The same invocation over again, against a stream that now resolves to
    // `target`. This is what the producer sees on the next `jp` run.
    let second = query_shaped_delta(&stream, &target);
    assert!(
        second.delta.is_empty() && second.unsets.is_empty(),
        "an unchanged config diffs to nothing, got {:?} / {:?}",
        second.delta,
        second.unsets
    );

    stream.add_config_delta(second);

    assert_eq!(
        stream.config_deltas().count(),
        1,
        "a repeated invocation must not append a delta that changes nothing"
    );
    assert_eq!(resolved_access(&stream).0, ["src", "docs"]);
}

/// Granting an environment variable leaves the filesystem rules alone.
///
/// An unchanged list has nothing to add, and an append-shaped delta spells that
/// as an empty list — the same value a complete rule set of zero rules has.
/// Resolved the second way, the tool loses every path it was granted and
/// silently regains unrestricted (workspace-confined) reach.
#[test]
fn changing_env_rules_keeps_the_fs_rules() {
    let mut stream = stream_with_access(&["src"], &[]);
    let target = config_with_access(&["src"], &["GITHUB_TOKEN"]);
    let delta = query_shaped_delta(&stream, &target);

    assert!(
        delta.unsets.is_empty(),
        "the fixture must exercise the unset-free path"
    );

    stream.add_config_delta(delta);

    assert_eq!(
        resolved_access(&stream),
        (vec!["src".to_owned()], vec!["GITHUB_TOKEN".to_owned()])
    );
}

/// Rebuilding a stream from its events reproduces each event's config.
///
/// `extend` diffs one event's config against the next, which is already the
/// change to record.
/// Reading that diff a second time resolves the rebuilt stream to a config the
/// source never held — and a summary request is built from exactly such a
/// rebuild.
#[test]
fn extending_a_stream_reproduces_the_config_of_each_event() {
    let mut source = stream_with_access(&["src"], &[]);
    let target = config_with_access(&["src", "docs"], &[]);
    let delta = query_shaped_delta(&source, &target);

    source.add_config_delta(delta);
    source.start_turn(ChatRequest {
        content: "hello".to_owned(),
        schema: None,
        author: None,
    });

    let mut rebuilt = ConversationStream::new(source.base_config());
    rebuilt.extend(
        source
            .iter_with_config()
            .map(ConversationEventWithConfig::from),
    );

    assert_eq!(
        resolved_access(&rebuilt),
        (vec!["src".to_owned(), "docs".to_owned()], vec![])
    );
    assert_eq!(resolved_access(&rebuilt), resolved_access(&source));
}

/// A stored delta holds the change, not a copy of the config.
///
/// Nothing on this path may widen what is written: a snapshot here would grow
/// the conversation file by the whole resolved config, once per turn that
/// changes anything.
#[test]
fn a_stored_delta_holds_only_the_fields_that_changed() {
    let mut stream = stream_with_access(&["src"], &[]);
    let target = config_with_access(&["src", "docs"], &[]);
    let delta = query_shaped_delta(&stream, &target);

    stream.add_config_delta(delta);

    let stored: Vec<_> = stream.config_deltas().collect();
    let [stored] = stored.as_slice() else {
        panic!("exactly one delta is recorded")
    };

    assert_eq!(
        serde_json::to_value(stored).unwrap(),
        serde_json::json!({
            "timestamp": "2020-01-01 00:00:00.0",
            "delta": {
                "conversation": {
                    "tools": {
                        "bash": {
                            "access": {
                                "fs": {
                                    "value": [{ "path": "docs", "read": true }],
                                    "strategy": "append",
                                    "discard_when_merged": false
                                }
                            }
                        }
                    }
                }
            }
        })
    );
}

#[test]
fn a_delta_carries_its_unsets_through_a_round_trip() {
    let delta = ConfigDelta::Apply(ApplyDelta::with_unsets(
        delta_timestamp(),
        jp_config::PartialAppConfig::empty(),
        vec!["editor.envs".to_owned()],
    ));

    let json = serde_json::to_value(&delta).unwrap();
    assert_eq!(json["unsets"], serde_json::json!(["editor.envs"]));

    assert_eq!(config_delta::deserialize(&json).unwrap(), delta);
}

/// A legacy delta carries its config fields beside the envelope keys, so
/// `event_id` sits among them and must not be read back as a config field.
///
/// Reachable two ways — as the base config of a legacy file, and as a stream
/// entry in one — so both are checked here.
#[test]
fn a_legacy_delta_does_not_read_its_entry_id_as_config() {
    let raw = serde_json::json!({
        "event_id": "entry01",
        "type": "config_delta",
        "timestamp": "2025-01-01 00:00:00.0",
        "style": { "code": { "color": false } },
    });

    let subtree = config_delta::subtree(&raw);
    assert!(
        subtree.get("event_id").is_none(),
        "the wrapper's key leaked into the config: {subtree}"
    );
    assert_eq!(subtree["style"]["code"]["color"], false);

    let ConfigDelta::Apply(apply) = config_delta::deserialize(&raw).unwrap() else {
        panic!("expected an apply");
    };
    assert_eq!(apply.delta.style.code.color, Some(false));
}

/// A delta written before clearing existed loads with nothing to clear.
#[test]
fn a_delta_without_unsets_loads_with_none() {
    let json = serde_json::json!({
        "type": "config_delta",
        "timestamp": "2020-01-01 00:00:00.0",
        "delta": { "style": { "code": { "color": false } } },
    });

    let ConfigDelta::Apply(apply) = config_delta::deserialize(&json).unwrap() else {
        panic!("expected an apply");
    };

    assert_eq!(apply.unsets, [] as [String; 0]);
    assert_eq!(apply.delta.style.code.color, Some(false));
}

/// A path naming no field is skipped, and the rest of the delta still applies.
///
/// A field can be renamed or removed between versions, and a stream written by
/// a newer version still has to replay.
#[test]
fn an_unset_naming_no_field_does_not_stop_the_replay() {
    let mut stream = ConversationStream::new_test();

    let mut partial = jp_config::PartialAppConfig::empty();
    partial.style.code.color = Some(false);

    stream.append(EventPayload::ConfigDelta(ConfigDelta::Apply(
        ApplyDelta::with_unsets(delta_timestamp(), partial, vec![
            "style.code.no_such_field".to_owned(),
        ]),
    )));

    assert!(!stream.config().unwrap().style.code.color);
}

/// A stored conversation set a key that was since renamed, then cleared it.
/// Both the value and the clear are read under the key that replaced it, so the
/// replay ends with the key cleared.
#[test]
fn a_cleared_key_that_was_since_renamed_stays_cleared_on_replay() {
    let set = serde_json::json!({
        "timestamp": "2020-01-01 00:00:00.0",
        "delta": { "style": { "inline_code": { "background": 240 } } },
    });
    let cleared = serde_json::json!({
        "timestamp": "2020-01-01 00:00:01.0",
        "delta": {},
        "unsets": ["style.inline_code.background"],
    });

    let mut stream = ConversationStream::new_test();
    stream.append(EventPayload::ConfigDelta(
        config_delta::deserialize(&set).unwrap(),
    ));
    assert_eq!(
        stream
            .config()
            .unwrap()
            .style
            .markdown
            .elements
            .inline_code
            .bg,
        Some(jp_config::types::color::Color::Ansi256(240).into()),
        "the stored value is read under the key that replaced it"
    );

    stream.append(EventPayload::ConfigDelta(
        config_delta::deserialize(&cleared).unwrap(),
    ));
    assert_eq!(
        stream
            .config()
            .unwrap()
            .style
            .markdown
            .elements
            .inline_code
            .bg,
        None
    );
}

#[test]
fn test_sanitize_orphaned_tool_calls_injects_directly_after_request() {
    let mut stream = ConversationStream::new_test();

    stream.push(ChatRequest::from("Hello"));
    stream.push(ToolCallRequest {
        id: "orphan_1".into(),
        name: "some_tool".into(),
        arguments: Map::new(),
    });
    stream.push(ChatResponse::message("trailing"));

    stream.sanitize_orphaned_tool_calls();

    // Verify the response was injected.
    let response = stream.find_tool_call_response("orphan_1");
    assert!(response.is_some(), "Expected synthetic response for orphan");
    assert!(response.unwrap().result.is_err());
    assert!(response.unwrap().content().contains("interrupted"));

    // Verify ordering: request must be immediately followed by its response -
    // no events in between.
    let events: Vec<_> = stream.iter().collect();
    let req_pos = events
        .iter()
        .position(|e| e.as_tool_call_request().is_some_and(|r| r.id == "orphan_1"))
        .unwrap();
    let resp_pos = events
        .iter()
        .position(|e| {
            e.as_tool_call_response()
                .is_some_and(|r| r.id == "orphan_1")
        })
        .unwrap();

    assert_eq!(
        resp_pos,
        req_pos + 1,
        "Response must be directly after request"
    );
}

#[test]
fn test_sanitize_orphaned_tool_calls_leaves_matched_alone() {
    let mut stream = ConversationStream::new_test();

    stream.push(ToolCallRequest {
        id: "matched_1".into(),
        name: "tool".into(),
        arguments: Map::new(),
    });
    stream.push(ToolCallResponse {
        id: "matched_1".into(),
        result: Ok("ok".into()),
    });

    let len_before = stream.len();
    stream.sanitize_orphaned_tool_calls();
    assert_eq!(stream.len(), len_before, "No extra events should be added");
}

#[test]
fn test_sanitize_orphaned_tool_calls_handles_partial_set() {
    let mut stream = ConversationStream::new_test();

    // Two parallel requests, only 'a' has a response.
    stream.push(ToolCallRequest {
        id: "a".into(),
        name: "tool".into(),
        arguments: Map::new(),
    });
    stream.push(ToolCallRequest {
        id: "b".into(),
        name: "tool".into(),
        arguments: Map::new(),
    });
    stream.push(ToolCallResponse {
        id: "a".into(),
        result: Ok("ok".into()),
    });

    stream.sanitize_orphaned_tool_calls();

    // 'b' should get a synthetic response directly after its request.
    let events: Vec<_> = stream.iter().collect();
    let req_b = events
        .iter()
        .position(|e| e.as_tool_call_request().is_some_and(|r| r.id == "b"))
        .unwrap();
    let resp_b = events
        .iter()
        .position(|e| e.as_tool_call_response().is_some_and(|r| r.id == "b"))
        .unwrap();
    assert_eq!(
        resp_b,
        req_b + 1,
        "Synthetic response for 'b' must follow its request"
    );

    // 'a' should still have its original response.
    assert_eq!(stream.find_tool_call_response("a").unwrap().content(), "ok");
}

#[test]
fn test_trim_trailing_empty_turn_removes_lone_turn_start() {
    let mut stream = ConversationStream::new_test();
    stream.push(TurnStart::default());
    assert_eq!(stream.len(), 1);

    stream.trim_trailing_empty_turn();
    assert_eq!(stream.len(), 0);
}

#[test]
fn last_turn_event_skips_trailing_overlays() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("hello");
    stream.add_compaction(Compaction::new(0, 0));

    // The trailing compaction is an overlay; the peek must skip it and find
    // the chat request.
    assert!(
        stream
            .last_turn_event()
            .is_some_and(ConversationEvent::is_chat_request),
        "peek must skip the trailing overlay and find the chat request"
    );
}

#[test]
fn pop_if_preserves_trailing_compaction() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("hello");
    stream.add_compaction(Compaction::new(0, 0));

    // The `-E` continue path pops the last chat request to replay it. The
    // compaction was appended after that request, but it's an overlay over the
    // whole conversation and must survive the pop.
    let popped = stream.pop_if(ConversationEvent::is_chat_request);
    assert!(popped.is_some(), "should pop the chat request");
    assert_eq!(
        stream.compactions().count(),
        1,
        "compaction overlay must survive popping the chat request"
    );
}

#[test]
fn trim_last_turn_preserves_trailing_compaction() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("hello");
    stream.add_compaction(Compaction::new(0, 0));

    let request = stream.trim_last_turn();
    assert_eq!(request.map(|r| r.content), Some("hello".to_owned()));
    assert_eq!(
        stream.compactions().count(),
        1,
        "compaction overlay must survive trim_last_turn"
    );
}

#[test]
fn a_delta_may_introduce_a_model_alias_the_base_config_never_had() {
    // Deltas are merged into a partial, so an alias arriving in one has nothing
    // resolving it unless the stream builds the config properly. An unresolved
    // alias then panics on the first `resolved()` read, far from here.
    let mut partial = PartialAppConfig::empty();
    partial.providers.llm.aliases.insert(
        "fast".to_owned(),
        PartialModelIdOrAliasConfig::Id(PartialModelIdConfig {
            provider: Some(ProviderId::Anthropic),
            name: "claude-haiku-4-5".parse().ok(),
        }),
    );
    partial.assistant.model.id = PartialModelIdOrAliasConfig::Alias("fast".to_owned());

    let mut stream = ConversationStream::new_test();
    stream.add_config_delta(partial);

    assert_eq!(
        stream.config().unwrap().assistant.model.id.resolved(),
        Ok(&ModelIdConfig {
            provider: ProviderId::Anthropic,
            name: "claude-haiku-4-5".parse().unwrap(),
        })
    );
}

#[test]
fn last_carries_the_config_before_it_and_not_after() {
    let mut before = PartialAppConfig::empty();
    before.conversation.tools.defaults.run = Some(RunMode::Allow);
    let mut after = PartialAppConfig::empty();
    after.conversation.tools.defaults.run = Some(RunMode::Skip);

    let mut stream = ConversationStream::new_test();
    stream.start_turn("first");
    stream.add_config_delta(before);
    stream.push(ConversationEvent::now(ChatResponse::message("last")));
    stream.add_config_delta(after);

    let last = stream.last().unwrap();
    assert_eq!(
        last.event.as_chat_response(),
        Some(&ChatResponse::message("last"))
    );
    // A delta applies to the events after it, so the trailing one is excluded.
    assert_eq!(
        last.config.conversation.tools.defaults.run,
        Some(RunMode::Allow)
    );
}

#[test]
fn pop_and_trim_preserve_trailing_config_delta() {
    // The other global event variant: a config delta must survive the same
    // pruning paths as a compaction.
    let mut partial = PartialAppConfig::empty();
    partial.conversation.tools.defaults.run = Some(RunMode::Allow);

    let mut stream = ConversationStream::new_test();
    stream.start_turn("hello");
    stream.add_config_delta(partial);

    let base = ConversationStream::new_test().config().unwrap();
    let with_delta = stream.config().unwrap();
    assert_ne!(with_delta, base, "setup: the delta must change the config");

    let mut trimmed = stream.clone();
    assert!(trimmed.trim_last_turn().is_some());
    assert_eq!(
        trimmed.config().unwrap(),
        with_delta,
        "trim_last_turn must preserve the trailing config delta"
    );

    assert!(stream.pop_if(ConversationEvent::is_chat_request).is_some());
    assert_eq!(
        stream.config().unwrap(),
        with_delta,
        "pop_if must preserve the trailing config delta"
    );
}

#[test]
fn test_trim_trailing_empty_turn_keeps_non_empty_turn() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("Hello");
    assert_eq!(stream.len(), 2);

    stream.trim_trailing_empty_turn();
    assert_eq!(stream.len(), 2, "Turn with events should not be removed");
}

#[test]
fn test_pop_while_removes_only_the_trailing_run() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("hello"); // TurnStart + ChatRequest
    stream.push(ChatResponse::Reasoning {
        reasoning: "thinking".into(),
    });
    stream.push(ChatResponse::Message {
        message: "partial".into(),
    });
    assert_eq!(stream.len(), 4);

    let popped = stream.pop_while(ConversationEvent::is_chat_response);

    assert_eq!(popped.len(), 2, "both trailing responses are popped");
    assert_eq!(stream.len(), 2, "TurnStart + ChatRequest remain");
    assert!(stream.iter().all(|e| !e.is_chat_response()));
    assert!(stream.iter().any(ConversationEvent::is_chat_request));
}

#[test]
fn sanitize_removes_trailing_empty_turn_after_popped_chat_request() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("hello");

    // Simulate interrupted turn: pop the ChatRequest, leaving an orphaned TurnStart.
    let popped = stream.pop_if(ConversationEvent::is_chat_request);
    assert!(popped.is_some());
    assert_eq!(stream.len(), 1, "Only TurnStart should remain");

    // Sanitize should clean up the orphaned TurnStart.
    stream.sanitize();
    assert_eq!(stream.len(), 0, "Orphaned TurnStart should be removed");

    // Re-adding a turn should produce exactly one TurnStart + ChatRequest.
    stream.start_turn("hello again");
    let turn_starts = stream.iter().filter(|e| e.is_turn_start()).count();
    assert_eq!(turn_starts, 1, "Should have exactly one TurnStart");
}

/// Regression test: when earlier turns exist, sanitize still removes an
/// orphaned trailing `TurnStart` left after popping the last `ChatRequest`.
#[test]
fn sanitize_removes_trailing_empty_turn_with_prior_turns() {
    let mut stream = ConversationStream::new_test();

    // First turn: complete (has a response).
    stream.start_turn("first");
    stream
        .current_turn_mut()
        .add_event(ChatResponse::message("reply"))
        .build()
        .unwrap();

    // Second turn: interrupted — only TurnStart + ChatRequest.
    stream.start_turn("second");
    assert_eq!(stream.len(), 5); // TS + CR + Resp + TS + CR

    // Pop the ChatRequest from the interrupted turn.
    let popped = stream.pop_if(ConversationEvent::is_chat_request);
    assert!(popped.is_some());
    assert_eq!(stream.len(), 4); // TS + CR + Resp + TS

    // Sanitize should remove the trailing orphaned TurnStart.
    stream.sanitize();

    let turn_starts = stream.iter().filter(|e| e.is_turn_start()).count();
    assert_eq!(
        turn_starts, 1,
        "Only the first turn's TurnStart should remain"
    );
    assert_eq!(stream.len(), 3); // TS + CR + Resp
}

#[test]
fn test_to_parts_from_parts_roundtrip() {
    let mut stream = ConversationStream::new_test();

    // Empty stream roundtrips.
    let (base_config, events) = stream.to_parts().unwrap();
    assert_eq!(events, [] as [Value; 0]);
    let stream2 = ConversationStream::from_parts(base_config, events, &PartialAppConfig::empty())
        .unwrap()
        .with_created_at(stream.created_at);
    assert_eq!(stream, stream2);

    // Add some events and roundtrip again.
    stream.push_event(ConversationEvent::new(
        ChatRequest::from("foo"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    ));

    stream.push_event(ConversationEvent::new(
        ChatResponse::message("bar"),
        Utc.with_ymd_and_hms(2020, 1, 2, 0, 0, 0).unwrap(),
    ));

    let (base_config, events) = stream.to_parts().unwrap();
    assert_eq!(events.len(), 2);
    let stream3 = ConversationStream::from_parts(base_config, events, &PartialAppConfig::empty())
        .unwrap()
        .with_created_at(stream.created_at);
    assert_eq!(stream, stream3);
}

#[test]
fn test_from_parts_strips_unknown_base_config_fields() {
    let stream = ConversationStream::new_test();
    let (mut base_config, events) = stream.to_parts().unwrap();

    // Inject unknown fields into the base config JSON, simulating a schema
    // change where a field was removed.
    let obj = base_config.as_object_mut().unwrap();
    obj.insert("removed_field".into(), Value::String("stale".into()));

    // from_parts should strip the unknown field and load successfully.
    let result = ConversationStream::from_parts(base_config, events, &PartialAppConfig::empty());
    assert!(
        result.is_ok(),
        "from_parts should tolerate unknown fields in base config"
    );
}

#[test]
fn test_to_parts_base64_encodes_tool_call_fields() {
    let mut stream = ConversationStream::new_test();

    let mut args = Map::new();
    args.insert("path".into(), Value::String("src/main.rs".into()));

    stream.push(ToolCallRequest {
        id: "tc1".into(),
        name: "read_file".into(),
        arguments: args,
    });
    stream.push(ToolCallResponse {
        id: "tc1".into(),
        result: Ok("file contents here".into()),
    });

    // Serialize via to_parts (as storage would).
    let (_config, events) = stream.to_parts().unwrap();
    let json = serde_json::to_string(&events).unwrap();

    // The raw JSON should NOT contain the plain-text values — they
    // should be base64-encoded.
    assert!(
        !json.contains("src/main.rs"),
        "Tool arguments should be base64-encoded on disk"
    );
    assert!(
        !json.contains("file contents here"),
        "Tool response content should be base64-encoded on disk"
    );

    // Roundtrip via from_parts should recover the original values.
    let base_config = serde_json::to_value(stream.base_config().to_partial()).unwrap();
    let stream2 =
        ConversationStream::from_parts(base_config, events, &PartialAppConfig::empty()).unwrap();

    let req = stream2
        .iter()
        .find_map(ConversationEvent::as_tool_call_request)
        .unwrap();
    assert_eq!(req.arguments["path"], "src/main.rs");

    let resp = stream2.find_tool_call_response("tc1").unwrap();
    assert_eq!(resp.content(), "file contents here");
}

#[test]
fn test_sanitize_drops_leading_non_user_events() {
    let mut stream = ConversationStream::new_test();

    // Simulate a fork where --from cut into the middle of a turn:
    // the ChatRequest was removed but the response and subsequent
    // events remain.
    stream.push(ConversationEvent::new(
        ChatResponse::message("orphaned response"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatRequest::from("real question"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatResponse::message("real answer"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 2).unwrap(),
    ));

    stream.sanitize();

    // TurnStart injected + ChatRequest + ChatResponse
    assert_eq!(stream.len(), 3);
    assert!(
        stream.first().unwrap().event.is_turn_start(),
        "Stream should start with TurnStart after sanitize"
    );
}

#[test]
fn test_sanitize_removes_orphaned_tool_call_response() {
    let mut stream = ConversationStream::new_test();

    stream.push(ConversationEvent::new(
        ChatRequest::from("question"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ToolCallResponse {
            id: "orphan".into(),
            result: Ok("data".into()),
        },
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatResponse::message("answer"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 2).unwrap(),
    ));

    stream.sanitize();

    // TurnStart injected + ChatRequest + ChatResponse
    assert_eq!(stream.len(), 3);
    assert!(
        stream.find_tool_call_response("orphan").is_none(),
        "Orphaned ToolCallResponse should be removed"
    );
}

#[test]
fn test_sanitize_removes_orphaned_inquiry_response() {
    let mut stream = ConversationStream::new_test();

    stream.push(ConversationEvent::new(
        ChatRequest::from("question"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        InquiryResponse::boolean("orphan", true),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatResponse::message("answer"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 2).unwrap(),
    ));

    stream.sanitize();

    // TurnStart injected + ChatRequest + ChatResponse
    assert_eq!(stream.len(), 3);
    let has_inquiry_response = stream.iter().any(ConversationEvent::is_inquiry_response);
    assert!(
        !has_inquiry_response,
        "Orphaned InquiryResponse should be removed"
    );
}

#[test]
fn test_sanitize_removes_orphaned_inquiry_request() {
    let mut stream = ConversationStream::new_test();

    stream.push(ConversationEvent::new(
        ChatRequest::from("question"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        InquiryRequest::new(
            "orphan",
            InquirySource::Assistant,
            InquiryQuestion::boolean("proceed?".into()),
        ),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatResponse::message("answer"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 2).unwrap(),
    ));

    stream.sanitize();

    // TurnStart injected + ChatRequest + ChatResponse
    assert_eq!(stream.len(), 3);
    let has_inquiry_request = stream.iter().any(ConversationEvent::is_inquiry_request);
    assert!(
        !has_inquiry_request,
        "Orphaned InquiryRequest should be removed"
    );
}

#[test]
fn test_sanitize_inquiry_orphan_repair_is_turn_scoped() {
    // Turn 1 holds an orphaned request that shares its id with a valid pair in
    // turn 2. The turn-1 orphan must be repaired within its own turn, not
    // cross-satisfied by turn 2's response.
    let mut stream = ConversationStream::new_test();

    stream.start_turn("turn 1");
    stream.push(ConversationEvent::new(
        InquiryRequest::new(
            "call_1.confirm",
            InquirySource::tool("t"),
            InquiryQuestion::boolean("proceed?".into()),
        ),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
    ));

    stream.start_turn("turn 2");
    stream.push(ConversationEvent::new(
        InquiryRequest::new(
            "call_1.confirm",
            InquirySource::tool("t"),
            InquiryQuestion::boolean("proceed?".into()),
        ),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 2).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        InquiryResponse::boolean("call_1.confirm", true),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 3).unwrap(),
    ));

    stream.sanitize();

    let requests = stream.iter().filter(|e| e.is_inquiry_request()).count();
    let responses = stream.iter().filter(|e| e.is_inquiry_response()).count();
    assert_eq!(requests, 1, "turn 1's orphan request should be removed");
    assert_eq!(responses, 1, "turn 2's paired response should survive");
}

#[test]
fn test_sanitize_legacy_duplicate_ids_pair_by_order() {
    // A single turn with two requests sharing a legacy two-segment id and one
    // response: the by-order pair is preserved and the remaining request
    // orphan is removed.
    let mut stream = ConversationStream::new_test();

    stream.start_turn("turn");
    stream.push(ConversationEvent::new(
        InquiryRequest::new(
            "call_1.confirm",
            InquirySource::tool("t"),
            InquiryQuestion::boolean("proceed?".into()),
        ),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        InquiryRequest::new(
            "call_1.confirm",
            InquirySource::tool("t"),
            InquiryQuestion::boolean("proceed?".into()),
        ),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 2).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        InquiryResponse::boolean("call_1.confirm", true),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 3).unwrap(),
    ));

    stream.sanitize();

    let requests = stream.iter().filter(|e| e.is_inquiry_request()).count();
    let responses = stream.iter().filter(|e| e.is_inquiry_response()).count();
    assert_eq!(
        requests, 1,
        "the unpaired duplicate request should be removed"
    );
    assert_eq!(responses, 1);
}

fn question(id: &str, second: u32) -> ConversationEvent {
    ConversationEvent::new(
        InquiryRequest::new(
            id,
            InquirySource::tool("t"),
            InquiryQuestion::boolean("proceed?".into()),
        ),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, second).unwrap(),
    )
}

fn answer(id: &str, second: u32) -> ConversationEvent {
    ConversationEvent::new(
        InquiryResponse::boolean(id, true),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, second).unwrap(),
    )
}

fn pending_seconds(stream: &ConversationStream) -> Vec<u32> {
    stream
        .pending_inquiries()
        .iter()
        .map(|event| event.timestamp.second())
        .collect()
}

#[test]
fn test_pending_inquiries_are_the_last_turns_unanswered_questions() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("turn");
    stream.push(question("call_1.confirm.1", 1));
    stream.push(question("call_1.path.1", 2));
    stream.push(question("call_2.confirm.1", 3));
    stream.push(answer("call_1.path.1", 4));

    assert_eq!(pending_seconds(&stream), [1, 3]);
}

#[test]
fn test_pending_inquiries_leave_out_earlier_turns() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("turn 1");
    stream.push(question("call_1.confirm", 1));
    stream.start_turn("turn 2");
    stream.push(question("call_1.confirm", 2));
    stream.push(answer("call_1.confirm", 3));

    assert_eq!(stream.pending_inquiries(), [] as [&ConversationEvent; 0]);
}

#[test]
fn test_pending_inquiries_pair_a_repeated_id_by_order() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("turn");
    stream.push(question("call_1.confirm", 1));
    stream.push(answer("call_1.confirm", 2));
    stream.push(question("call_1.confirm", 3));

    assert_eq!(pending_seconds(&stream), [3]);
}

#[test]
fn test_sanitize_keeps_matched_pairs_intact() {
    let mut stream = ConversationStream::new_test();

    stream.push(ConversationEvent::new(
        ChatRequest::from("question"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ToolCallRequest {
            id: "tc1".into(),
            name: "read_file".into(),
            arguments: Map::new(),
        },
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ToolCallResponse {
            id: "tc1".into(),
            result: Ok("contents".into()),
        },
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 2).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        InquiryRequest::new(
            "iq1",
            InquirySource::tool("read_file"),
            InquiryQuestion::boolean("proceed?".into()),
        ),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 3).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        InquiryResponse::boolean("iq1", true),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 4).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatResponse::message("done"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 5).unwrap(),
    ));

    stream.sanitize();

    // TurnStart injected + 6 original events
    assert_eq!(
        stream.len(),
        7,
        "All matched events should be preserved (plus injected TurnStart)"
    );
}

#[test]
fn test_sanitize_handles_from_cutting_through_tool_call() {
    let mut stream = ConversationStream::new_test();

    // Simulates --from removing the ToolCallRequest but keeping
    // its response, plus the subsequent turn.
    stream.push(ConversationEvent::new(
        ToolCallResponse {
            id: "cut".into(),
            result: Ok("data".into()),
        },
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatResponse::message("based on that tool..."),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 2).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatRequest::from("next question"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 3).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatResponse::message("next answer"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 4).unwrap(),
    ));

    stream.sanitize();

    // Leading ToolCallResponse and ChatResponse dropped,
    // orphaned ToolCallResponse also removed.
    // TurnStart injected + ChatRequest + ChatResponse
    assert_eq!(stream.len(), 3);
    assert!(stream.first().unwrap().event.is_turn_start());
}

#[test]
fn test_sanitize_deduplicates_leading_turn_starts() {
    let mut stream = ConversationStream::new_test();

    // Simulate --from keeping TurnStarts from multiple filtered turns
    // that all precede the first ChatRequest.
    stream.push(TurnStart::default());
    stream.push(TurnStart::default());
    stream.push(TurnStart::default());
    stream.push(ConversationEvent::new(
        ChatRequest::from("hello"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatResponse::message("hi"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
    ));

    stream.sanitize();

    let turn_count = stream.iter().filter(|e| e.is_turn_start()).count();
    assert_eq!(turn_count, 1, "Should have exactly one TurnStart");
}

#[test]
fn test_sanitize_reindexes_turn_starts() {
    let mut stream = ConversationStream::new_test();

    // Two turns with non-sequential indices (from filtering).
    stream.push(TurnStart::default());
    stream.push(ConversationEvent::new(
        ChatRequest::from("first"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatResponse::message("reply"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
    ));
    stream.push(TurnStart::default());
    stream.push(ConversationEvent::new(
        ChatRequest::from("second"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 2).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatResponse::message("reply2"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 3).unwrap(),
    ));

    stream.sanitize();

    let turn_count = stream.iter().filter(|e| e.is_turn_start()).count();
    assert_eq!(turn_count, 2);
}

#[test]
/// When no `ChatRequest` exists, `sanitize` preserves the events (useful for
/// fork/storage scenarios where a user will add a `ChatRequest` later).
/// Provider-bound code must handle this separately.
fn test_sanitize_preserves_events_when_no_chat_request() {
    let mut stream = ConversationStream::new_test();

    stream.push(ConversationEvent::new(
        ChatResponse::reasoning("Thinking about it..."),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ToolCallRequest {
            id: "tc1".into(),
            name: "git_stage_patch".into(),
            arguments: Map::new(),
        },
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ToolCallResponse {
            id: "tc1".into(),
            result: Ok("Tool paused: confirm?".into()),
        },
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 2).unwrap(),
    ));

    stream.sanitize();

    // Events are preserved (TurnStart injected + 3 original events).
    // sanitize does NOT drop content when there's no ChatRequest — that
    // is the caller's responsibility when sending to a provider.
    assert_eq!(stream.len(), 4);
    assert!(stream.first().unwrap().event.is_turn_start());
}

#[test]
fn test_has_chat_request() {
    let empty = ConversationStream::new_test();
    assert!(!empty.has_chat_request());

    let with_request = ConversationStream::new_test().with_turn("hello");
    assert!(with_request.has_chat_request());

    let mut no_request = ConversationStream::new_test();
    no_request.push(ConversationEvent::new(
        ChatResponse::message("orphaned"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    ));
    assert!(!no_request.has_chat_request());
}

#[test]
fn test_schema_returns_none_when_no_schema() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));

    assert!(stream.schema().is_none());
}

#[test]
fn test_schema_from_initial_chat_request() {
    let schema = Map::from_iter([("type".into(), Value::String("object".into()))]);
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest {
        content: "query".into(),
        schema: Some(schema.clone()),
        author: None,
    });

    assert_eq!(stream.schema(), Some(schema));
}

#[test]
fn test_schema_survives_tool_use_round_trip() {
    let schema = Map::from_iter([("type".into(), Value::String("object".into()))]);
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest {
        content: "query".into(),
        schema: Some(schema.clone()),
        author: None,
    });

    stream
        .current_turn_mut()
        .add_tool_call_request(ToolCallRequest {
            id: "tc1".into(),
            name: "my_tool".into(),
            arguments: Map::new(),
        })
        .add_tool_call_response(ToolCallResponse {
            id: "tc1".into(),
            result: Ok("done".into()),
        })
        .build()
        .unwrap();

    assert_eq!(stream.schema(), Some(schema));
}

#[test]
fn test_schema_not_inherited_from_previous_turn() {
    let schema = Map::from_iter([("type".into(), Value::String("object".into()))]);
    let mut stream = ConversationStream::new_test();

    // First turn has a schema.
    stream.start_turn(ChatRequest {
        content: "structured query".into(),
        schema: Some(schema),
        author: None,
    });
    stream
        .current_turn_mut()
        .add_chat_response(ChatResponse::message("response"))
        .build()
        .unwrap();

    // Second turn has no schema.
    stream.start_turn(ChatRequest::from("plain query"));

    assert!(stream.schema().is_none());
}

#[test]
fn test_schema_ignores_interrupt_reply() {
    let schema = Map::from_iter([("type".into(), Value::String("object".into()))]);
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest {
        content: "query".into(),
        schema: Some(schema.clone()),
        author: None,
    });

    // Simulate an interrupt reply (schema: None).
    stream
        .current_turn_mut()
        .add_chat_response(ChatResponse::message("partial"))
        .add_chat_request(ChatRequest {
            content: "continue".into(),
            schema: None,
            author: None,
        })
        .build()
        .unwrap();

    // Should still find the original schema, not the interrupt's None.
    assert_eq!(stream.schema(), Some(schema));
}

#[test]
fn test_sanitize_noop_on_healthy_stream() {
    let mut stream = ConversationStream::new_test();

    stream.push(TurnStart::default());
    stream.push(ConversationEvent::new(
        ChatRequest::from("hello"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatResponse::message("hi"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
    ));

    let len_before = stream.len();
    stream.sanitize();
    assert_eq!(
        stream.len(),
        len_before,
        "Healthy stream should be unchanged"
    );
}

// --- InternalEvent config delta roundtrip tests ---

/// Serialize a [`ConfigDelta`] as an [`InternalEvent`] and deserialize it back.
fn roundtrip_delta(delta: ConfigDelta) -> ConfigDelta {
    let event = fixed_entry(EventPayload::ConfigDelta(delta));
    let json = serde_json::to_value(&event).unwrap();
    let deserialized = serde_json::from_value::<StoredEvent>(json)
        .unwrap()
        .into_entry();
    match deserialized.payload {
        EventPayload::ConfigDelta(d) => d,
        _ => panic!("expected ConfigDelta"),
    }
}

#[test]
fn test_roundtrip_default_config_preserves_all_fields() {
    let original = ConfigDelta::from(jp_config::AppConfig::new_test().to_partial());
    let result = roundtrip_delta(original.clone());

    let original_json = serde_json::to_value(&original).unwrap();
    let result_json = serde_json::to_value(&result).unwrap();
    assert_eq!(original_json, result_json);
}

#[test]
fn test_roundtrip_empty_delta() {
    let original = ConfigDelta::from(jp_config::PartialAppConfig::empty());
    let result = roundtrip_delta(original.clone());
    assert_eq!(original, result);
}

#[test]
fn test_roundtrip_delta_with_tool_defaults() {
    let mut partial = jp_config::PartialAppConfig::empty();
    partial.conversation.tools.defaults.run = Some(RunMode::Allow);

    let original = ConfigDelta::from(partial);
    let result = roundtrip_delta(original.clone());

    let original_json = serde_json::to_value(&original).unwrap();
    let result_json = serde_json::to_value(&result).unwrap();
    assert_eq!(original_json, result_json);
}

/// Per-tool entries are serialized as flattened keys alongside "*" in the tools
/// object. The schema only knows about "*", so a naive strip would remove all
/// per-tool config.
#[test]
fn test_roundtrip_delta_with_per_tool_overrides() {
    let mut partial = jp_config::PartialAppConfig::empty();
    partial.conversation.tools.defaults.run = Some(RunMode::Ask);

    partial
        .conversation
        .tools
        .tools
        .insert("fs_read_file".into(), PartialToolConfig {
            run: Some(RunMode::Allow),
            ..Default::default()
        });
    partial
        .conversation
        .tools
        .tools
        .insert("cargo_check".into(), PartialToolConfig {
            run: Some(RunMode::Allow),
            ..Default::default()
        });

    let original = ConfigDelta::from(partial);
    let result = roundtrip_delta(original.clone());

    let original_json = serde_json::to_value(&original).unwrap();
    let result_json = serde_json::to_value(&result).unwrap();
    assert_eq!(original_json, result_json);
}

#[test]
fn test_roundtrip_delta_strip_unknown_field_preserves_rest() {
    let mut partial = jp_config::PartialAppConfig::empty();
    partial.style.code.color = Some(false);
    let original = ConfigDelta::from(partial);

    let event = fixed_entry(EventPayload::ConfigDelta(original));
    let mut json = serde_json::to_value(&event).unwrap();
    json["delta"]["style"]["code"]["removed_field"] = serde_json::json!("stale");

    let deserialized = serde_json::from_value::<StoredEvent>(json)
        .unwrap()
        .into_entry();
    let EventPayload::ConfigDelta(ConfigDelta::Apply(result)) = deserialized.payload else {
        panic!("expected Apply config delta");
    };
    assert_eq!(result.delta.style.code.color, Some(false));
}

#[test]
fn test_internal_event_config_delta_reset_roundtrip() {
    let reset = ConfigDelta::Reset(ResetDelta {
        timestamp: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    });

    let event = fixed_entry(EventPayload::ConfigDelta(reset.clone()));
    let json = serde_json::to_value(&event).unwrap();

    assert_eq!(
        json,
        serde_json::json!({
            "event_id": "entry01",
            "type": "config_delta",
            "op": "reset",
            "timestamp": "2020-01-01 00:00:00.0",
        })
    );

    let deserialized = serde_json::from_value::<StoredEvent>(json)
        .unwrap()
        .into_entry();
    assert_eq!(deserialized, fixed_entry(EventPayload::ConfigDelta(reset)));
}

#[test]
fn test_internal_event_config_delta_apply_shape_has_no_op_field() {
    let mut partial = jp_config::PartialAppConfig::empty();
    partial.style.code.color = Some(false);

    let event = fixed_entry(EventPayload::ConfigDelta(ConfigDelta::Apply(
        ApplyDelta::new(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(), partial),
    )));

    let json = serde_json::to_value(&event).unwrap();
    let mut keys: Vec<_> = json.as_object().unwrap().keys().cloned().collect();
    keys.sort();

    assert_eq!(keys, ["delta", "event_id", "timestamp", "type"]);
    assert_eq!(json["type"], "config_delta");
    assert_eq!(json["timestamp"], "2020-01-01 00:00:00.0");
    assert_eq!(json["delta"]["style"]["code"]["color"], false);
}

#[test]
fn test_legacy_config_delta_without_op_decodes_as_apply() {
    // Every config delta written before the reset variant existed lacks an
    // `op` field; those must keep decoding as `Apply`.
    let raw = serde_json::json!({
      "type": "config_delta",
      "timestamp": "2025-01-01 00:00:00.0",
      "delta": {
        "style": {
          "code": {
            "color": false
          }
        }
      }
    });

    let internal = serde_json::from_value::<StoredEvent>(raw)
        .unwrap()
        .into_entry();
    let EventPayload::ConfigDelta(ConfigDelta::Apply(apply)) = internal.payload else {
        panic!("expected Apply config delta");
    };
    assert_eq!(apply.delta.style.code.color, Some(false));
}

#[test]
fn test_config_delta_with_explicit_apply_op_decodes_as_apply() {
    let raw = serde_json::json!({
      "type": "config_delta",
      "op": "apply",
      "timestamp": "2025-01-01 00:00:00.0",
      "delta": {
        "style": {
          "code": {
            "color": false
          }
        }
      }
    });

    let internal = serde_json::from_value::<StoredEvent>(raw)
        .unwrap()
        .into_entry();
    let EventPayload::ConfigDelta(ConfigDelta::Apply(apply)) = internal.payload else {
        panic!("expected Apply config delta");
    };
    assert_eq!(apply.delta.style.code.color, Some(false));
}

#[test]
fn test_config_delta_with_unknown_op_fails_deserialization() {
    // An op added by a newer jp must fail loudly instead of being misread as
    // an apply.
    let raw = serde_json::json!({
        "type": "config_delta",
        "op": "unset",
        "timestamp": "2025-01-01 00:00:00.0",
    });
    assert!(serde_json::from_value::<StoredEvent>(raw).is_err());

    // Non-string values are rejected too.
    let raw = serde_json::json!({
        "type": "config_delta",
        "op": 42,
        "timestamp": "2025-01-01 00:00:00.0",
    });
    assert!(serde_json::from_value::<StoredEvent>(raw).is_err());
}

#[test]
fn test_add_config_delta_reset_always_appends() {
    let mut stream = ConversationStream::new_test();

    // An `Apply` carrying no values and no clears changes nothing.
    stream.add_config_delta(jp_config::PartialAppConfig::empty());
    assert_eq!(stream.config_deltas().count(), 0);

    // A `Reset` always lands: discarding the accumulated state is the change.
    stream.add_config_delta(ResetDelta {
        timestamp: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    });
    assert_eq!(stream.config_deltas().count(), 1);
}

#[test]
fn test_add_config_reset_appends_reset_then_nonempty_layers() {
    let mut stream = ConversationStream::new_test();

    let mut layer = jp_config::PartialAppConfig::empty();
    layer.style.code.color = Some(false);

    stream.add_config_reset(
        ResetDelta {
            timestamp: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
        },
        [
            // Empty layers are skipped: they would resolve to a no-op `Apply`.
            ApplyDelta::new(
                Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
                jp_config::PartialAppConfig::empty(),
            ),
            ApplyDelta::new(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(), layer),
        ],
    );

    // The reset lands first, followed by the single layer that carries a value.
    let deltas: Vec<_> = stream.config_deltas().collect();

    assert_eq!(deltas.len(), 2, "expected [Reset, Apply], got {deltas:?}");
    assert!(matches!(deltas[0], ConfigDelta::Reset(_)));
    let ConfigDelta::Apply(apply) = deltas[1] else {
        panic!("expected Apply config delta");
    };
    assert_eq!(apply.delta.style.code.color, Some(false));
}

#[test]
fn test_config_fold_reset_discards_accumulated_state() {
    use jp_config::model::id::{Name, PartialModelIdConfig, ProviderId};

    let mut stream = ConversationStream::new_test();

    // Diverge from the program default (`style.code.color` defaults to
    // `true`). The test base config also carries
    // `conversation.title.generate.auto = false` (default `true`).
    let mut dev = jp_config::PartialAppConfig::empty();
    dev.style.code.color = Some(false);

    // The post-reset state starts from program defaults, which lack the
    // required model id and tool run mode, so `fresh` must supply both for
    // the stream config to be valid.
    let mut fresh = jp_config::PartialAppConfig::empty();
    fresh.conversation.tools.defaults.run = Some(RunMode::Ask);
    fresh.assistant.model.id = PartialModelIdConfig {
        provider: Some(ProviderId::Anthropic),
        name: Some(Name("fresh".to_owned())),
    }
    .into();

    for delta in [
        ConfigDelta::Apply(ApplyDelta::new(
            Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
            dev,
        )),
        ConfigDelta::Reset(ResetDelta {
            timestamp: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
        }),
        ConfigDelta::Apply(ApplyDelta::new(
            Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 2).unwrap(),
            fresh,
        )),
    ] {
        stream.append(EventPayload::ConfigDelta(delta));
    }

    let config = stream.config().unwrap();

    // dev's change is behind the reset; the program default is restored.
    assert!(config.style.code.color);
    // The base config's contribution is discarded too.
    assert!(config.conversation.title.generate.auto);
    // fresh applies on top of program defaults.
    assert_eq!(
        config.assistant.model.id.resolved().unwrap().name.0,
        "fresh"
    );
}

#[test]
fn test_iter_config_reflects_reset() {
    let mut dev = jp_config::PartialAppConfig::empty();
    dev.style.code.color = Some(false);

    let mut fresh = jp_config::PartialAppConfig::empty();
    fresh.user.name = Some("fresh".to_owned());

    let mut stream = ConversationStream::new_test();
    stream.append(EventPayload::ConfigDelta(ConfigDelta::Apply(
        ApplyDelta::new(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(), dev),
    )));
    stream.push(ConversationEvent::new(
        ChatRequest::from("before reset"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
    ));
    stream.append(EventPayload::ConfigDelta(ConfigDelta::Reset(ResetDelta {
        timestamp: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 2).unwrap(),
    })));
    stream.append(EventPayload::ConfigDelta(ConfigDelta::Apply(
        ApplyDelta::new(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 3).unwrap(), fresh),
    )));
    stream.push(ConversationEvent::new(
        ChatRequest::from("after reset"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 4).unwrap(),
    ));

    let events: Vec<_> = stream.iter_with_config().collect();
    assert_eq!(events.len(), 2);

    // Before the reset: dev's change plus the base config's fields.
    assert_eq!(events[0].config.style.code.color, Some(false));

    // After the reset: only fresh's fields remain; both dev's change and the
    // base config's contribution are gone.
    assert_eq!(events[1].config.style.code.color, None);
    assert_eq!(events[1].config.user.name, Some("fresh".to_owned()));
    assert!(events[1].config.conversation.title.generate.auto.is_none());
}

// --- deserialize_config_delta tests ---

#[test]
fn test_deserialize_config_delta_extracts_timestamp_and_delta() {
    let value = serde_json::json!({
      "timestamp": "2025-01-01 00:00:00.0",
      "delta": {
        "style": {
          "code": {
            "color": false
          }
        }
      }
    });

    let delta = config_delta::deserialize(&value).unwrap();
    assert_eq!(delta.timestamp().to_string(), "2025-01-01 00:00:00 UTC");
    let ConfigDelta::Apply(apply) = delta else {
        panic!("expected Apply config delta");
    };
    assert_eq!(apply.delta.style.code.color, Some(false));
}

#[test]
fn test_deserialize_config_delta_preserves_timestamp_on_bad_delta() {
    let value = serde_json::json!({
      "timestamp": "2024-12-25 18:30:00.0",
      "delta": "not an object at all"
    });

    let delta = config_delta::deserialize(&value).unwrap();
    assert_eq!(delta.timestamp().to_string(), "2024-12-25 18:30:00 UTC");
    let ConfigDelta::Apply(apply) = delta else {
        panic!("expected Apply config delta");
    };
    assert!(apply.delta.is_empty());
}

// --- from_parts / to_parts stream-level compat tests ---

#[test]
fn test_from_parts_tolerates_unknown_fields_in_config_deltas() {
    let mut partial = jp_config::PartialAppConfig::empty();
    partial.conversation.tools.defaults.run = Some(RunMode::Allow);
    partial.style.code.color = Some(false);

    let mut stream = ConversationStream::new_test().with_config_delta(partial);
    stream.start_turn(ChatRequest::from("hello"));

    let (base_config, mut events) = stream.to_parts().unwrap();

    // Inject unknown fields into the config delta events in the stream.
    for event in &mut events {
        if event.get("type").and_then(|v| v.as_str()) == Some("config_delta")
            && let Some(delta) = event.get_mut("delta")
            && let Some(obj) = delta.as_object_mut()
        {
            obj.insert("removed_top_field".into(), serde_json::json!("stale"));
        }
    }

    let result = ConversationStream::from_parts(base_config, events, &PartialAppConfig::empty())
        .unwrap()
        .with_created_at(stream.created_at);

    assert_eq!(result.len(), stream.len());

    let config = result.config().unwrap();
    assert_eq!(config.conversation.tools.defaults.run, RunMode::Allow);
    assert!(!config.style.code.color);
}

/// A conversation stored before `unattended` was renamed to `allow` carries the
/// old spelling in its base config and its config deltas, and still loads.
#[test]
fn test_from_parts_reads_unattended_as_allow() {
    let mut partial = jp_config::PartialAppConfig::empty();
    partial.conversation.tools.defaults.run = Some(RunMode::Allow);

    let mut stream = ConversationStream::new_test().with_config_delta(partial);
    stream.start_turn(ChatRequest::from("hello"));

    let (base_config, events) = stream.to_parts().unwrap();

    // Written the way a stored conversation spells it.
    let base_config: serde_json::Value = serde_json::from_str(
        &serde_json::to_string(&base_config)
            .unwrap()
            .replace("\"allow\"", "\"unattended\""),
    )
    .unwrap();
    let events: Vec<serde_json::Value> = serde_json::from_str(
        &serde_json::to_string(&events)
            .unwrap()
            .replace("\"allow\"", "\"unattended\""),
    )
    .unwrap();
    assert!(
        serde_json::to_string(&events)
            .unwrap()
            .contains("unattended")
    );

    let result = ConversationStream::from_parts(
        serde_json::from_value(base_config).unwrap(),
        events,
        &PartialAppConfig::empty(),
    )
    .unwrap();

    let config = result.config().unwrap();
    assert_eq!(config.conversation.tools.defaults.run, RunMode::Allow);
}

/// `plugins.auto_install` and `plugins.command.<name>.install` were removed.
/// A conversation stored before that still carries them, in its base config and
/// its config deltas.
/// It loads, and the plugin settings stored beside them survive: dropping the
/// whole entry would silently lift a stored `deny`.
#[test]
fn test_from_parts_drops_removed_plugin_install_keys_and_keeps_the_rest() {
    let mut base = jp_config::AppConfig::new_test();
    base.plugins
        .command
        .insert("serve-web".to_owned(), CommandPluginConfig {
            run: Some(RunPolicy::Deny),
            checksum: None,
            shutdown_timeout_secs: None,
            options: MergeableMap::default(),
        });

    let mut delta = PartialAppConfig::empty();
    delta
        .plugins
        .command
        .plugins
        .insert("ticket".to_owned(), PartialCommandPluginConfig {
            run: Some(RunPolicy::Allow),
            ..PartialCommandPluginConfig::default()
        });

    let mut stream = ConversationStream::new_test()
        .with_base_config(base.into())
        .with_config_delta(delta);
    stream.start_turn(ChatRequest::from("hello"));

    let (base_config, events) = stream.to_parts().unwrap();

    // Written the way a conversation stored before the removal spells it.
    let base_config = serde_json::to_string(&base_config)
        .unwrap()
        .replace("\"plugins\":{", "\"plugins\":{\"auto_install\":true,")
        .replace("\"run\":\"deny\"", "\"install\":true,\"run\":\"deny\"");
    let events = serde_json::to_string(&events)
        .unwrap()
        .replace("\"run\":\"allow\"", "\"install\":false,\"run\":\"allow\"");

    assert!(base_config.contains("\"auto_install\":true"));
    assert!(base_config.contains("\"install\":true,\"run\":\"deny\""));
    assert!(events.contains("\"install\":false,\"run\":\"allow\""));

    // The config types refuse unknown keys, so loading goes through recovery.
    assert!(serde_json::from_str::<PartialAppConfig>(&base_config).is_err());

    let result = ConversationStream::from_parts(
        serde_json::from_str(&base_config).unwrap(),
        serde_json::from_str(&events).unwrap(),
        &PartialAppConfig::empty(),
    )
    .unwrap();

    let config = result.config().unwrap();
    assert_eq!(
        config.plugins.command.get("serve-web").unwrap().run,
        Some(RunPolicy::Deny),
        "the stored deny survives the dropped `install` beside it"
    );
    assert_eq!(
        config.plugins.command.get("ticket").unwrap().run,
        Some(RunPolicy::Allow),
        "a config delta's plugin entry survives too"
    );
}

#[test]
fn test_from_parts_tolerates_legacy_compaction_bounds_in_base_config() {
    // A conversation written before `last` was renamed and before `@N` stopped
    // being a config spelling. Both land in `base_config.json`, which is
    // rewritten on every save, so a hard failure here would discard the stored
    // config and then persist the loss.
    let mut partial = jp_config::PartialAppConfig::empty();
    partial.style.code.color = Some(false);

    let mut stream = ConversationStream::new_test().with_config_delta(partial);
    stream.start_turn(ChatRequest::from("hello"));

    let (mut base_config, events) = stream.to_parts().unwrap();

    base_config["style"]["code"]["color"] = serde_json::json!(false);
    // `@7` ended compaction at turn 7. Substituting the default `keep_last`
    // would end it at the second-to-last turn instead, compacting every turn
    // in between.
    base_config["conversation"]["compaction"]["rules"] = serde_json::json!({
      "value": [
        {
          "keep_first": "last",
          "keep_last": "@7"
        }
      ],
      "strategy": "replace"
    });

    let result =
        ConversationStream::from_parts(base_config, events, &PartialAppConfig::empty()).unwrap();

    let config = result.config().unwrap();
    assert!(
        !config.style.code.color,
        "settings beside the stale bound must survive the load"
    );

    assert!(
        config.conversation.compaction.rules.is_empty(),
        "the `@7` rule is dropped whole rather than run over a substituted range"
    );
}

#[test]
fn test_from_parts_survives_a_field_a_newer_jp_added_under_a_tool() {
    // What a user hits after downgrading, or after two machines run different
    // versions against the same workspace: `base_config.json` carries a key
    // under a tool that this binary has no type for. The conversation has to
    // keep loading, with everything the binary can still read.
    let stream = ConversationStream::new_test();
    let (mut base_config, events) = stream.to_parts().unwrap();

    base_config["conversation"]["tools"]["bash"] = serde_json::json!({
      "source": "local",
      "access": {
        "fs": [
          {
            "path": ".",
            "read": true
          }
        ],
        "from_a_newer_jp": [
          {
            "host": "example.com"
          }
        ]
      }
    });

    let config = ConversationStream::from_parts(base_config, events, &PartialAppConfig::empty())
        .unwrap()
        .config()
        .unwrap();

    assert_eq!(
        config.assistant.model.id.resolved().unwrap().to_string(),
        "anthropic/test",
        "the model id comes from the stored config, not a default"
    );

    let tool = config.conversation.tools.get("bash").unwrap();
    assert_eq!(tool.source(), &ToolSource::Local { tool: None });
    assert_eq!(
        tool.access().unwrap().fs,
        vec![FsRuleConfig {
            path: ".".to_owned(),
            external: None,
            read: Some(true),
            write: None,
            create: None,
            update: None,
            delete: None,
            execute: None,
        }],
        "the grants beside the unreadable one must survive"
    );
}

#[test]
fn test_from_parts_defaults_a_dropped_field_when_the_rest_finalizes() {
    // A tool block this binary cannot read costs the whole `conversation.tools`
    // subtree, because `serde`'s `flatten` hides the offending field's path,
    // and `conversation.tools.'*'.run` goes with it. That field has a default,
    // so the config finalizes without it and the workspace is not consulted.
    let stream = ConversationStream::new_test();
    let (mut base_config, events) = stream.to_parts().unwrap();
    base_config["conversation"]["tools"]["bash"] = serde_json::json!({
      "source": "local",
      "summary": {
        "was": "a string"
      }
    });

    let mut fallback = PartialAppConfig::empty();
    fallback.conversation.tools.defaults.run = Some(RunMode::Allow);

    let config = ConversationStream::from_parts(base_config, events, &fallback)
        .unwrap()
        .config()
        .unwrap();

    assert!(
        config.conversation.tools.get("bash").is_none(),
        "recovery drops the unreadable tools subtree"
    );
    assert_eq!(
        config.conversation.tools.defaults.run,
        RunMode::Ask,
        "the dropped field takes its default, not the workspace value"
    );
}

#[test]
fn test_from_parts_drops_an_unreadable_model_id() {
    // A model name this binary rejects costs the stored config its model id.
    // The model is optional, so the conversation loads without one, with
    // everything else it kept, and the workspace is not consulted.
    let stream = ConversationStream::new_test();
    let (mut base_config, events) = stream.to_parts().unwrap();
    base_config["assistant"]["model"]["id"] = serde_json::json!({
        "provider": "anthropic",
        "name": "a name with spaces"
    });

    let mut fallback = PartialAppConfig::empty();
    fallback.assistant.model.id = PartialModelIdConfig {
        provider: Some(ProviderId::Openai),
        name: Some(Name("from-the-workspace".to_owned())),
    }
    .into();

    let config = ConversationStream::from_parts(base_config, events, &fallback)
        .unwrap()
        .config()
        .unwrap();

    assert_eq!(config.assistant.model.id.resolved(), Err(MissingModelError));
    assert!(
        !config.conversation.title.generate.auto,
        "the fields the stored config kept are its own"
    );
}

#[test]
fn test_from_parts_tolerates_config_deltas_with_only_unknown_fields() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));

    let (base_config, mut events) = stream.to_parts().unwrap();

    // Inject config delta events where every field is unknown.
    events.push(serde_json::json!({
      "type": "config_delta",
      "timestamp": "2025-01-01 00:01:00.0",
      "delta": {
        "removed_section": {
          "a": 1
        }
      }
    }));

    let result =
        ConversationStream::from_parts(base_config, events, &PartialAppConfig::empty()).unwrap();
    assert_eq!(result.len(), 2); // TurnStart + ChatRequest
}

// --- from_legacy_events tests ---

// Conversations written before the base config moved into `base_config.json`
// keep it as the first `config_delta` element of `events.json`. Three shapes
// exist across versions: the config nested under a `delta` key, the config
// fields as siblings of `type`/`timestamp`, and the same siblings with no
// `timestamp` at all (the oldest serializer had no timestamp field).
//
// `created_at` is the caller's responsibility, so none of these assert it;
// the storage layer derives it from the conversation ID.
#[test]
fn test_from_legacy_events_reads_base_config_nested_under_delta() {
    let events = vec![
        serde_json::json!({
            "type": "config_delta",
            "timestamp": "2025-12-04 09:28:23.202081",
            "delta": {
                "assistant": {"model": {"id": "anthropic/nested"}},
                "conversation": {"tools": {"*": {"run": "ask"}}},
                "style": {"code": {"color": false}}
            }
        }),
        serde_json::json!({
            "type": "chat_request",
            "timestamp": "2025-12-04 09:28:24.0",
            "content": "hello"
        }),
    ];

    let stream = ConversationStream::from_legacy_events(events, &PartialAppConfig::empty())
        .expect("legacy stream loads")
        .expect("first event is a config delta");

    let config = stream.config().expect("config resolves");
    assert_eq!(
        config.assistant.model.id.resolved().unwrap().to_string(),
        "anthropic/nested"
    );
    assert!(!config.style.code.color);
}

#[test]
fn test_from_legacy_events_reads_base_config_inline_alongside_type() {
    let events = vec![
        serde_json::json!({
            "type": "config_delta",
            "timestamp": "2025-12-04 09:28:23.202081",
            "assistant": {"model": {"id": "anthropic/inline"}},
            "conversation": {"tools": {"*": {"run": "ask"}}},
            "style": {"code": {"color": false}}
        }),
        serde_json::json!({
            "type": "chat_request",
            "timestamp": "2025-12-04 09:28:24.0",
            "content": "hello"
        }),
    ];

    let stream = ConversationStream::from_legacy_events(events, &PartialAppConfig::empty())
        .expect("legacy stream loads")
        .expect("first event is a config delta");

    let config = stream.config().expect("config resolves");
    assert_eq!(
        config.assistant.model.id.resolved().unwrap().to_string(),
        "anthropic/inline"
    );
    assert!(!config.style.code.color);
}

#[test]
fn test_from_legacy_events_reads_base_config_inline_without_timestamp() {
    let events = vec![
        serde_json::json!({
            "type": "config_delta",
            "inherit": true,
            "config_load_paths": [],
            "extends": [],
            "assistant": {"model": {"id": "anthropic/no-timestamp"}},
            "conversation": {"tools": {"*": {"run": "ask"}}},
            "style": {"code": {"color": false}}
        }),
        serde_json::json!({
            "type": "chat_request",
            "timestamp": "2025-12-04 09:28:24.0",
            "content": "hello"
        }),
    ];

    let stream = ConversationStream::from_legacy_events(events, &PartialAppConfig::empty())
        .expect("legacy stream loads")
        .expect("first event is a config delta");

    let config = stream.config().expect("config resolves");
    assert_eq!(
        config.assistant.model.id.resolved().unwrap().to_string(),
        "anthropic/no-timestamp"
    );
    assert!(!config.style.code.color);
}

// --- Compaction event invariant tests ---

fn make_compaction(from: usize, to: usize) -> Compaction {
    Compaction {
        timestamp: Utc.with_ymd_and_hms(2025, 7, 1, 12, 0, 0).unwrap(),
        from_turn: from,
        to_turn: to,
        summary: None,
        reasoning: Some(ReasoningPolicy::Strip.into()),
        tool_calls: Some(
            ToolCallPolicy::Strip {
                request: true,
                response: true,
            }
            .into(),
        ),
    }
}

#[test]
fn test_compaction_not_counted_by_len() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));
    let len_before = stream.len();

    stream.add_compaction(make_compaction(0, 0));

    assert_eq!(stream.len(), len_before);
}

#[test]
fn test_compaction_not_counted_by_is_empty() {
    let mut stream = ConversationStream::new_test();
    assert!(stream.is_empty());

    stream.add_compaction(make_compaction(0, 0));

    assert!(
        stream.is_empty(),
        "Compaction alone should not make stream non-empty"
    );
}

/// The turn ranges of the stream's compaction events, in stream order.
fn compaction_ranges(stream: &ConversationStream) -> Vec<(usize, usize)> {
    stream
        .compactions()
        .map(|c| (c.from_turn, c.to_turn))
        .collect()
}

#[test]
fn test_remove_compactions_where_removes_the_selected_events() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));
    stream.add_compaction(make_compaction(0, 1));
    stream.add_compaction(make_compaction(2, 3));
    stream.add_compaction(make_compaction(4, 5));
    stream.add_compaction(make_compaction(6, 7));
    let len_before = stream.len();

    // Every index is judged against the stream as it was before the call, so
    // removing the first event does not shift the others.
    let removed = stream.remove_compactions_where(|index, _| index == 0 || index == 2);

    let removed: Vec<_> = removed.iter().map(|c| (c.from_turn, c.to_turn)).collect();
    assert_eq!(removed, vec![(0, 1), (4, 5)]);
    assert_eq!(compaction_ranges(&stream), vec![(2, 3), (6, 7)]);
    assert_eq!(
        stream.len(),
        len_before,
        "conversation events are untouched"
    );
}

#[test]
fn test_remove_compactions_where_passes_each_event_to_the_predicate() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));
    stream.add_compaction(make_compaction(0, 1));
    stream.add_compaction(make_compaction(2, 3));
    stream.add_compaction(make_compaction(4, 5));

    let removed = stream.remove_compactions_where(|_, compaction| compaction.from_turn >= 2);

    assert_eq!(removed.len(), 2);
    assert_eq!(compaction_ranges(&stream), vec![(0, 1)]);
}

#[test]
fn test_remove_compactions_where_nothing_is_selected_is_a_no_op() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));
    stream.add_compaction(make_compaction(0, 1));

    assert_eq!(stream.remove_compactions_where(|_, _| false), vec![]);
    assert_eq!(compaction_ranges(&stream), vec![(0, 1)]);
}

#[test]
fn test_remove_compactions_where_everything_is_selected_removes_them_all() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));
    stream.add_compaction(make_compaction(0, 1));
    stream.add_compaction(make_compaction(2, 3));

    assert_eq!(stream.remove_compactions_where(|_, _| true).len(), 2);
    assert_eq!(stream.compactions().count(), 0);
}

#[test]
fn test_retain_removing_events_drops_compactions() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));
    stream.add_compaction(make_compaction(0, 0));

    // Retain nothing — all conversation events removed. A compaction overlay
    // describes events that no longer exist, so it's dropped too.
    stream.retain(|_| false);

    assert_eq!(stream.len(), 0);
    assert_eq!(
        stream.compactions().count(),
        0,
        "retain that removes events must drop compactions"
    );
}

#[test]
fn test_retain_keeping_everything_preserves_compactions() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));
    stream.add_compaction(make_compaction(0, 0));

    // Retain removes nothing, so the overlay stays valid and survives.
    stream.retain(|_| true);

    assert_eq!(
        stream.compactions().count(),
        1,
        "retain that removes nothing must keep compactions"
    );
}

#[test]
fn test_retain_removing_within_turn_event_drops_compactions() {
    // A summary overlay's text is generated from the events in its range, so
    // removing even a single event inside a surviving turn (here, the response,
    // leaving the TurnStart and request so the turn count is unchanged)
    // invalidates it. `retain` must drop on any removal, not only when a turn
    // disappears.
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));
    stream.push(ConversationEvent::new(
        ChatResponse::message("world"),
        Utc.with_ymd_and_hms(2025, 7, 1, 12, 0, 1).unwrap(),
    ));
    stream.add_compaction(make_compaction(0, 0));

    let turns_before = stream.turn_count();
    stream.retain(|e| !e.is_chat_response());

    assert_eq!(
        stream.turn_count(),
        turns_before,
        "the turn survives — only an event within it was removed"
    );
    assert_eq!(
        stream.compactions().count(),
        0,
        "removing an in-range event must still drop the overlay"
    );
}

#[test]
fn test_retain_turns_drops_compactions() {
    let mut stream = ConversationStream::new_test();
    for t in 0..6 {
        stream.start_turn(format!("turn {t}"));
    }
    // A summary over the early turns; `--first 2` keeps turns 0-1 but the
    // summary text covers turns the fork no longer has.
    stream.add_compaction(make_compaction(0, 5));

    stream.retain_turns(|index| index < 2);

    assert_eq!(stream.turn_count(), 2);
    assert_eq!(
        stream.compactions().count(),
        0,
        "dropping trailing turns must drop overlays that summarize them"
    );
}

#[test]
fn test_retain_keeps_compactions_entirely_before_removal() {
    let mut stream = ConversationStream::new_test();
    for t in 0..6 {
        stream.start_turn(format!("turn {t}"));
    }
    // A compaction confined to the first two turns.
    stream.add_compaction(make_compaction(0, 1));

    // `--first 4` drops turns 4-5; turns 0-1 are untouched and not renumbered,
    // so the overlay over them keeps valid anchors and survives.
    stream.retain_turns(|index| index < 4);

    assert_eq!(stream.turn_count(), 4);
    let compactions: Vec<_> = stream.compactions().collect();
    assert_eq!(
        compactions.len(),
        1,
        "an overlay entirely before the removal must not be dropped"
    );
    assert_eq!((compactions[0].from_turn, compactions[0].to_turn), (0, 1));
}

#[test]
fn test_retain_turns_two_windows_keeps_leading_block_compaction() {
    let mut stream = ConversationStream::new_test();
    for t in 0..8 {
        stream.start_turn(format!("turn {t}"));
    }
    // One overlay in the kept leading block, one spanning the dropped middle.
    stream.add_compaction(make_compaction(0, 1));
    stream.add_compaction(make_compaction(3, 6));

    // Keep first 3 and last 2 turns, dropping the middle (turns 3-5).
    stream.retain_turns(|index| !(3..6).contains(&index));

    let compactions: Vec<_> = stream.compactions().collect();
    assert_eq!(
        compactions.len(),
        1,
        "only the overlay reaching into the dropped middle is removed"
    );
    assert_eq!((compactions[0].from_turn, compactions[0].to_turn), (0, 1));
}

#[test]
fn test_retain_last_turns_drops_compactions() {
    let mut stream = ConversationStream::new_test();
    for t in 0..6 {
        stream.start_turn(format!("turn {t}"));
    }
    // A compaction over the early turns; dropping leading turns renumbers the
    // survivors, so this overlay would otherwise point at the wrong turns.
    stream.add_compaction(make_compaction(0, 4));

    stream.retain_last_turns(2);

    assert_eq!(stream.turn_count(), 2);
    assert_eq!(
        stream.compactions().count(),
        0,
        "truncating turns must drop now-misaligned compactions"
    );
}

#[test]
fn test_retain_last_turns_no_truncation_keeps_compactions() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("a");
    stream.start_turn("b");
    stream.add_compaction(make_compaction(0, 1));

    // No turns are dropped (2 <= 5), so the overlay stays valid and survives.
    stream.retain_last_turns(5);

    assert_eq!(stream.compactions().count(), 1);
}

#[test]
fn test_compaction_skipped_by_iter() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));
    stream.add_compaction(make_compaction(0, 0));
    stream.push(ConversationEvent::new(
        ChatResponse::message("world"),
        Utc.with_ymd_and_hms(2025, 7, 1, 12, 0, 1).unwrap(),
    ));

    let events: Vec<_> = stream.iter().collect();
    // TurnStart + ChatRequest + ChatResponse = 3 events, no compaction.
    assert_eq!(events.len(), 3);
    assert!(
        events
            .iter()
            .all(|e| !matches!(&e.kind, EventKind::TurnStart(_)) || e.is_turn_start()),
        "Iterator should only yield ConversationEvents"
    );
}

#[test]
fn test_compaction_skipped_by_into_iter() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));
    stream.add_compaction(make_compaction(0, 0));
    stream.push(ConversationEvent::new(
        ChatResponse::message("world"),
        Utc.with_ymd_and_hms(2025, 7, 1, 12, 0, 1).unwrap(),
    ));

    assert_eq!(stream.into_iter().count(), 3);
}

#[test]
fn test_compaction_preserved_by_sanitize() {
    let mut stream = ConversationStream::new_test();
    stream.push(TurnStart::default());
    stream.push(ConversationEvent::new(
        ChatRequest::from("hello"),
        Utc.with_ymd_and_hms(2025, 7, 1, 12, 0, 0).unwrap(),
    ));
    stream.add_compaction(make_compaction(0, 0));
    stream.push(ConversationEvent::new(
        ChatResponse::message("hi"),
        Utc.with_ymd_and_hms(2025, 7, 1, 12, 0, 1).unwrap(),
    ));

    stream.sanitize();

    assert_eq!(
        stream.compactions().count(),
        1,
        "Compaction should survive sanitize"
    );
    assert_eq!(stream.len(), 3); // TurnStart + ChatRequest + ChatResponse
}

#[test]
fn test_compaction_roundtrip_via_to_parts_from_parts() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));
    stream.add_compaction(make_compaction(0, 0));

    let (base_config, events) = stream.to_parts().unwrap();

    // Verify the compaction event is present in serialized form.
    let compaction_count = events
        .iter()
        .filter(|v| v.get("type").and_then(|t| t.as_str()) == Some("compaction"))
        .count();
    assert_eq!(compaction_count, 1);

    // Roundtrip.
    let restored = ConversationStream::from_parts(base_config, events, &PartialAppConfig::empty())
        .unwrap()
        .with_created_at(stream.created_at);

    assert_eq!(restored.len(), stream.len());
    assert_eq!(restored.compactions().count(), 1);

    let c = restored.compactions().next().unwrap();
    assert_eq!(c.from_turn, 0);
    assert_eq!(c.to_turn, 0);
    assert_eq!(c.reasoning, Some(ReasoningPolicy::Strip.into()));
}

#[test]
fn test_compactions_accessor() {
    let mut stream = ConversationStream::new_test();
    assert_eq!(stream.compactions().count(), 0);

    stream.add_compaction(make_compaction(0, 2));
    stream.add_compaction(make_compaction(3, 5));

    let compactions: Vec<_> = stream.compactions().collect();
    assert_eq!(compactions.len(), 2);
    assert_eq!(compactions[0].from_turn, 0);
    assert_eq!(compactions[0].to_turn, 2);
    assert_eq!(compactions[1].from_turn, 3);
    assert_eq!(compactions[1].to_turn, 5);
}

#[test]
fn test_compaction_does_not_affect_config() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));

    let config_before = stream.config().unwrap().to_partial();
    stream.add_compaction(make_compaction(0, 0));
    let config_after = stream.config().unwrap().to_partial();

    assert_eq!(
        serde_json::to_value(&config_before).unwrap(),
        serde_json::to_value(&config_after).unwrap(),
    );
}

// --- turn_count, turn_index_at_time, resolve_compaction_range ---

#[test]
fn test_turn_count_empty() {
    let stream = ConversationStream::new_test();
    assert_eq!(stream.turn_count(), 0);
}

#[test]
fn test_turn_count_two_turns() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("hello");
    stream.push(ConversationEvent::new(
        ChatResponse::message("hi"),
        Utc.with_ymd_and_hms(2025, 1, 1, 0, 0, 1).unwrap(),
    ));
    stream.start_turn("bye");
    assert_eq!(stream.turn_count(), 2);
}

#[test]
fn test_turn_index_at_time() {
    let mut stream = ConversationStream::new_test();
    stream.push(ConversationEvent::new(
        TurnStart::default(),
        Utc.with_ymd_and_hms(2025, 1, 1, 10, 0, 0).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatRequest::from("q1"),
        Utc.with_ymd_and_hms(2025, 1, 1, 10, 0, 0).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        TurnStart::default(),
        Utc.with_ymd_and_hms(2025, 1, 1, 12, 0, 0).unwrap(),
    ));
    stream.push(ConversationEvent::new(
        ChatRequest::from("q2"),
        Utc.with_ymd_and_hms(2025, 1, 1, 12, 0, 0).unwrap(),
    ));

    let idx = |dt| stream.turn_index_at_time(dt);

    // Before first turn.
    assert_eq!(
        idx(Utc.with_ymd_and_hms(2025, 1, 1, 9, 0, 0).unwrap()),
        None
    );
    // During first turn.
    assert_eq!(
        idx(Utc.with_ymd_and_hms(2025, 1, 1, 11, 0, 0).unwrap()),
        Some(0)
    );
    // Exactly at second turn start.
    assert_eq!(
        idx(Utc.with_ymd_and_hms(2025, 1, 1, 12, 0, 0).unwrap()),
        Some(1)
    );
    // After second turn.
    assert_eq!(
        idx(Utc.with_ymd_and_hms(2025, 1, 1, 15, 0, 0).unwrap()),
        Some(1)
    );
}

#[test]
fn test_resolve_range_defaults() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("a");
    stream.start_turn("b");
    stream.start_turn("c");

    let range = resolve_range(&stream, None, None).unwrap();
    assert_eq!(range, CompactionRange {
        from_turn: 0,
        to_turn: 2
    });
}

#[test]
fn test_resolve_range_absolute() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("a");
    stream.start_turn("b");
    stream.start_turn("c");
    stream.start_turn("d");

    let range = resolve_range(
        &stream,
        Some(RangeBound::Absolute(1)),
        Some(RangeBound::Absolute(2)),
    )
    .unwrap();
    assert_eq!(range, CompactionRange {
        from_turn: 1,
        to_turn: 2
    });
}

#[test]
fn test_resolve_range_from_end() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("a");
    stream.start_turn("b");
    stream.start_turn("c");
    stream.start_turn("d"); // turns 0..3

    // FromEnd(1) on `to` means "1 before last" = turn 2.
    let range = resolve_range(&stream, None, Some(RangeBound::FromEnd(1))).unwrap();
    assert_eq!(range, CompactionRange {
        from_turn: 0,
        to_turn: 2
    });
}

#[test]
fn test_resolve_range_after_last_compaction() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("a");
    stream.start_turn("b");
    stream.start_turn("c");
    stream.start_turn("d");

    // No compactions yet → AfterLastCompaction resolves to 0.
    let range = resolve_range(&stream, Some(RangeBound::AfterLastCompaction), None).unwrap();
    assert_eq!(range.from_turn, 0);

    // Add a compaction covering turns 0..1.
    stream.add_compaction(make_compaction(0, 1));

    // AfterLastCompaction → to_turn + 1 = 2.
    let range = resolve_range(&stream, Some(RangeBound::AfterLastCompaction), None).unwrap();
    assert_eq!(range.from_turn, 2);
    assert_eq!(range.to_turn, 3);
}

#[test]
fn test_resolve_range_after_last_compaction_at_end_is_none() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("a");
    stream.start_turn("b");
    stream.start_turn("c");
    stream.start_turn("d"); // turns 0..=3

    // The latest compaction already reaches the final turn, so incremental
    // `--from last` has nothing left to do and must not recompact turn 3.
    stream.add_compaction(make_compaction(0, 3));

    let range = resolve_range(&stream, Some(RangeBound::AfterLastCompaction), None);
    assert!(range.is_none(), "got {range:?}");
}

#[test]
fn test_resolve_range_keep_first_beyond_end_is_none() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("a");
    stream.start_turn("b");
    stream.start_turn("c");
    stream.start_turn("d"); // turns 0..=3

    // `keep_first = 5` on a 4-turn conversation preserves everything.
    let range = resolve_range(&stream, Some(RangeBound::Absolute(5)), None);
    assert!(range.is_none(), "got {range:?}");
}

#[test]
fn test_resolve_range_keep_last_beyond_end_is_none() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("a");
    stream.start_turn("b");
    stream.start_turn("c");
    stream.start_turn("d"); // turns 0..=3

    // `keep_last = 5` (`..-5`) on a 4-turn conversation preserves everything.
    let range = resolve_range(&stream, None, Some(RangeBound::FromEnd(5)));
    assert!(range.is_none(), "got {range:?}");
}

#[test]
fn test_resolve_range_empty_stream() {
    let stream = ConversationStream::new_test();
    assert!(resolve_range(&stream, None, None).is_none());
}

#[test]
fn test_resolve_range_inverted_returns_none() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("a");
    stream.start_turn("b");

    // from=1, to=0 → empty range.
    let range = resolve_range(
        &stream,
        Some(RangeBound::Absolute(1)),
        Some(RangeBound::Absolute(0)),
    );
    assert!(range.is_none());
}

#[test]
fn test_resolve_range_clamps_beyond_max() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("a");
    stream.start_turn("b"); // turns 0..1

    let range = resolve_range(
        &stream,
        Some(RangeBound::Absolute(0)),
        Some(RangeBound::Absolute(99)),
    )
    .unwrap();
    assert_eq!(range.to_turn, 1);
}

/// Roundtrip a [`Compaction`] through [`InternalEvent`] serialization.
#[test]
fn test_internal_event_compaction_roundtrip() {
    let compaction = make_compaction(0, 5);
    let event = fixed_entry(EventPayload::Compaction(compaction.clone()));
    let json = serde_json::to_value(&event).unwrap();

    assert_eq!(json["type"], "compaction");
    assert_eq!(json["from_turn"], 0);
    assert_eq!(json["to_turn"], 5);
    assert_eq!(json["reasoning"], "strip");

    let deserialized = serde_json::from_value::<StoredEvent>(json)
        .unwrap()
        .into_entry();
    let EventPayload::Compaction(result) = deserialized.payload else {
        panic!("expected Compaction");
    };
    assert_eq!(result, compaction);
}

use crate::{EventOverlay, OverlayAction, OverlayMatcher, OverlayPatch};

/// Roundtrip an [`EventOverlay`] through [`InternalEvent`] serialization.
///
/// A repair recorded in one run has to still apply after the conversation is
/// saved and reloaded.
#[test]
fn test_internal_event_overlay_roundtrip() {
    let overlay = EventOverlay {
        timestamp: Utc::now(),
        patches: vec![OverlayPatch {
            matcher: OverlayMatcher::MetadataValue {
                key: "anthropic_thinking_signature".to_owned(),
                value: "stale".to_owned(),
            },
            action: OverlayAction::RemoveMetadata {
                key: "anthropic_thinking_signature".to_owned(),
            },
        }],
    };

    let event = fixed_entry(EventPayload::Overlay(overlay.clone()));
    let json = serde_json::to_value(&event).unwrap();

    assert_eq!(json["type"], "event_overlay");
    assert_eq!(json["patches"][0]["matcher"]["matcher"], "metadata_value");
    assert_eq!(json["patches"][0]["matcher"]["value"], "stale");
    assert_eq!(json["patches"][0]["action"]["action"], "remove_metadata");

    let deserialized = serde_json::from_value::<StoredEvent>(json)
        .unwrap()
        .into_entry();
    let EventPayload::Overlay(result) = deserialized.payload else {
        panic!("expected Overlay");
    };
    assert_eq!(result, overlay);
}

/// An overlay timestamp reads in the same formats as every other event's.
///
/// Overlays are recorded on conversations a user has hand-edited, so the field
/// has to accept the spelling used by the surrounding events — `time`'s
/// human-readable format — not only the RFC 3339 form it writes.
#[test]
fn test_internal_event_overlay_timestamp_accepts_storage_format() {
    let json = serde_json::json!({
        "type": "event_overlay",
        "timestamp": "2026-08-27 12:00:00.0",
        "patches": [{
            "matcher": {"matcher": "metadata_value", "key": "k", "value": "v"},
            "action": {"action": "remove_metadata", "key": "k"},
        }],
    });

    let deserialized = serde_json::from_value::<StoredEvent>(json)
        .unwrap()
        .into_entry();
    let EventPayload::Overlay(result) = deserialized.payload else {
        panic!("expected Overlay");
    };

    assert_eq!(
        result.timestamp,
        "2026-08-27T12:00:00Z"
            .parse::<chrono::DateTime<Utc>>()
            .unwrap()
    );

    // And what it writes is the same format the siblings write, so a hand-edited
    // conversation round-trips byte-identically.
    let json = serde_json::to_value(fixed_entry(EventPayload::Overlay(result))).unwrap();
    assert_eq!(json["timestamp"], "2026-08-27 12:00:00.0");
}

/// A wholesale copy carries the globals; iterating for events does not.
///
/// `Extend` consumes an iterator over conversation events, so it silently drops
/// overlays and compactions.
/// Forking a repaired conversation that way replays metadata the provider
/// already rejected.
#[test]
fn test_append_stream_preserves_overlays_and_compactions() {
    let mut source = ConversationStream::new_test();
    source.start_turn("hello");
    source.add_compaction(make_compaction(0, 0));
    source.add_overlay(vec![OverlayPatch {
        matcher: OverlayMatcher::MetadataValue {
            key: "anthropic_thinking_signature".to_owned(),
            value: "stale".to_owned(),
        },
        action: OverlayAction::RemoveMetadata {
            key: "anthropic_thinking_signature".to_owned(),
        },
    }]);

    let mut copy = ConversationStream::new(source.base_config());
    copy.append_stream(source.clone());

    assert_eq!(copy.overlays().count(), 1, "overlay survives the copy");
    assert_eq!(
        copy.compactions().count(),
        1,
        "compaction survives the copy"
    );

    // What `Extend` does with the same input, for contrast.
    let mut extended = ConversationStream::new(source.base_config());
    extended.extend(source);
    assert_eq!(extended.overlays().count(), 0);
    assert_eq!(extended.compactions().count(), 0);
}

/// An overlay is global: it applies wherever its matcher hits, so pruning the
/// turn it was recorded in must not discard it.
#[test]
fn test_overlay_survives_turn_pruning() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("first"));
    stream.push(
        ConversationEvent::now(ChatResponse::message("answer"))
            .with_metadata_field("signature", "stale"),
    );
    stream.start_turn(ChatRequest::from("second"));

    stream.add_overlay(vec![OverlayPatch {
        matcher: OverlayMatcher::MetadataValue {
            key: "signature".to_owned(),
            value: "stale".to_owned(),
        },
        action: OverlayAction::RemoveMetadata {
            key: "signature".to_owned(),
        },
    }]);

    drop(stream.pop());

    assert!(
        stream
            .events
            .iter()
            .any(|e| matches!(&e.payload, EventPayload::Overlay(_))),
        "pruning a turn must not drop the overlay"
    );
}

// --- unknown event kind (forward compat) tests ---

#[test]
fn test_internal_event_known_kind_deserializes_as_event() {
    let event = fixed_entry(EventPayload::Event(Box::new(ConversationEvent::now(
        ChatRequest::from("hi"),
    ))));
    let json = serde_json::to_value(&event).unwrap();

    let internal = serde_json::from_value::<StoredEvent>(json)
        .unwrap()
        .into_entry();
    assert!(matches!(&internal.payload, EventPayload::Event(_)));
}

#[test]
fn test_internal_event_preserves_unknown_kind_verbatim() {
    // An event written by a newer jp with a kind this build doesn't know.
    let raw = serde_json::json!({
      "event_id": "future1",
      "type": "unknown_future_kind",
      "timestamp": "2025-01-01 00:00:00.0",
      "summary": "a compacted summary",
      "metadata": {
        "foo": "YmFy"
      }
    });

    let internal = serde_json::from_value::<StoredEvent>(raw.clone())
        .unwrap()
        .into_entry();
    assert!(matches!(&internal.payload, EventPayload::Unknown {
        scope: EventScope::Global,
        ..
    }));

    // The payload round-trips byte-for-byte: no decode/re-encode is applied,
    // so the newer jp reads back exactly what it wrote.
    let serialized = serde_json::to_value(&internal).unwrap();
    assert_eq!(serialized, raw);
}

#[test]
fn test_from_parts_tolerates_unknown_event_kind() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));

    let (base_config, mut events) = stream.to_parts().unwrap();

    // A newer jp appended an event kind this build doesn't understand.
    let unknown = serde_json::json!({
      "event_id": "future1",
      "type": "unknown_future_kind",
      "timestamp": "2025-01-01 00:01:00.0",
      "summary": "a compacted summary"
    });
    events.push(unknown.clone());

    let result =
        ConversationStream::from_parts(base_config, events, &PartialAppConfig::empty()).unwrap();

    // The unknown event is invisible to event iteration ...
    assert_eq!(result.len(), 2); // TurnStart + ChatRequest

    // ... but survives a save so the newer jp doesn't lose it.
    let (_, round_tripped) = result.to_parts().unwrap();
    assert!(
        round_tripped.contains(&unknown),
        "unknown event must round-trip through to_parts"
    );
}

#[test]
fn test_internal_event_preserves_unknown_chat_response_verbatim() {
    // A chat response written by a newer jp, selected by a content key this
    // build doesn't know.
    let raw = serde_json::json!({
      "event_id": "future1",
      "type": "chat_response",
      "timestamp": "2025-01-01 00:00:00.0",
      "commentary": "Found it. Editing the parser next.",
      "metadata": {
        "foo": "YmFy"
      }
    });

    let internal = serde_json::from_value::<StoredEvent>(raw.clone())
        .unwrap()
        .into_entry();
    assert!(matches!(&internal.payload, EventPayload::Unknown {
        scope: EventScope::Turn,
        ..
    }));

    let serialized = serde_json::to_value(&internal).unwrap();
    assert_eq!(serialized, raw);
}

#[test]
fn test_from_parts_tolerates_unknown_chat_response() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("hello"));

    let (base_config, mut events) = stream.to_parts().unwrap();

    let unknown = serde_json::json!({
      "event_id": "future1",
      "type": "chat_response",
      "timestamp": "2025-01-01 00:01:00.0",
      "commentary": "Found it. Editing the parser next."
    });
    events.push(unknown.clone());

    let result =
        ConversationStream::from_parts(base_config, events, &PartialAppConfig::empty()).unwrap();

    // TurnStart + ChatRequest; the unknown chat response is not an event here.
    assert_eq!(result.len(), 2);

    let (_, round_tripped) = result.to_parts().unwrap();
    assert!(
        round_tripped.contains(&unknown),
        "unknown chat response must round-trip through to_parts"
    );
}

#[test]
fn test_malformed_known_chat_response_fails_deserialization() {
    // A known content key with a value of the wrong type is corruption, not a
    // newer format, and keeps failing loudly.
    let raw = serde_json::json!({
      "type": "chat_response",
      "timestamp": "2025-01-01 00:00:00.0",
      "message": 5
    });

    assert!(serde_json::from_value::<StoredEvent>(raw).is_err());
}

fn stream_with_tool_round_trip() -> ConversationStream {
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest::from("read it"));

    let mut args = Map::new();
    args.insert("path".into(), Value::String("src/main.rs".into()));
    stream.push(ToolCallRequest {
        id: "tc1".into(),
        name: "read_file".into(),
        arguments: args,
    });
    stream.push(ToolCallResponse {
        id: "tc1".into(),
        result: Ok("file contents here".into()),
    });
    stream.push(ChatResponse::message("done"));
    stream
}

fn bare_events(stream: &ConversationStream) -> Vec<ConversationEvent> {
    stream
        .iter_events_by_turn()
        .map(|event| event.event.clone())
        .collect()
}

#[test]
fn events_from_parts_reads_the_events_a_stream_holds() {
    let stream = stream_with_tool_round_trip();
    let (_, events) = stream.to_parts().unwrap();

    let read = ConversationStream::events_from_parts(events).unwrap();

    // Tool arguments and results are stored base64-encoded, so equality here
    // also shows they were decoded.
    assert_eq!(read, bare_events(&stream));
}

#[test]
fn events_from_parts_skips_config_deltas_without_parsing_them() {
    let stream = stream_with_tool_round_trip();
    let (base_config, mut events) = stream.to_parts().unwrap();

    events.insert(
        2,
        serde_json::json!({
            "event_id": "delta01",
            "type": "config_delta",
            "timestamp": "2025-01-01 00:00:00.0",
            "op": "from_the_future"
        }),
    );

    // Full stream loading parses `config_delta` entries and rejects the unknown `op`.
    assert!(
        ConversationStream::from_parts(base_config, events.clone(), &PartialAppConfig::empty())
            .is_err()
    );

    let read = ConversationStream::events_from_parts(events).unwrap();
    assert_eq!(read, bare_events(&stream));
}

#[test]
fn events_from_parts_reads_a_legacy_events_array() {
    let stream = stream_with_tool_round_trip();
    let (base_config, events) = stream.to_parts().unwrap();

    let mut first = base_config.as_object().unwrap().clone();
    first.insert("type".into(), Value::String("config_delta".into()));
    let mut legacy = vec![Value::Object(first)];
    legacy.extend(events);

    let read = ConversationStream::events_from_parts(legacy).unwrap();
    assert_eq!(read, bare_events(&stream));
}

#[test]
fn events_from_parts_skips_entries_this_build_cannot_read() {
    let stream = stream_with_tool_round_trip();
    let (_, mut events) = stream.to_parts().unwrap();
    events.push(serde_json::json!({
        "type": "unknown_future_kind",
        "timestamp": "2025-01-01 00:01:00.0"
    }));
    events.push(future_commentary("Editing the parser next."));

    let read = ConversationStream::events_from_parts(events).unwrap();
    assert_eq!(read, bare_events(&stream));
}

#[test]
fn events_from_parts_fails_on_a_corrupt_known_event() {
    let events = vec![serde_json::json!({
        "type": "chat_response",
        "timestamp": "2025-01-01 00:00:00.0",
        "message": 5
    })];

    assert!(ConversationStream::events_from_parts(events).is_err());
}

#[test]
fn events_from_parts_fails_on_an_entry_that_is_not_an_object() {
    let events = vec![Value::String("not an entry".into())];

    assert!(ConversationStream::events_from_parts(events).is_err());
}

/// A `commentary` chat response as a newer jp stores it; this build cannot read
/// it.
fn future_commentary(text: &str) -> Value {
    serde_json::json!({
        "type": "chat_response",
        "timestamp": "2025-01-01 00:00:00.0",
        "commentary": text
    })
}

/// Reload `stream` from storage with a future commentary entry inserted
/// directly before each message named in `before_messages`.
fn reload_with_commentary(
    stream: &ConversationStream,
    before_messages: &[&str],
) -> ConversationStream {
    let (base_config, mut events) = stream.to_parts().unwrap();
    for message in before_messages {
        let pos = events
            .iter()
            .position(|e| e.get("message").and_then(Value::as_str) == Some(message))
            .unwrap();
        events.insert(pos, future_commentary(&format!("before {message}")));
    }
    ConversationStream::from_parts(base_config, events, &PartialAppConfig::empty()).unwrap()
}

/// Two turns, each holding an unreadable commentary entry before its answer.
fn two_turns_with_future_commentary() -> ConversationStream {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("q0");
    stream.push(ConversationEvent::now(ChatResponse::message("a0")));
    stream.start_turn("q1");
    stream.push(ConversationEvent::now(ChatResponse::message("a1")));
    reload_with_commentary(&stream, &["a0", "a1"])
}

/// The stream's entries in order, one short label each.
fn entry_labels(stream: &ConversationStream) -> Vec<String> {
    stream
        .events
        .iter()
        .map(|entry| match &entry.payload {
            EventPayload::Event(event) => match &event.kind {
                EventKind::TurnStart(_) => "turn".to_owned(),
                EventKind::ChatRequest(request) => format!("request {}", request.content),
                EventKind::ChatResponse(ChatResponse::Message { message }) => {
                    format!("message {message}")
                }
                other => other.as_str().to_owned(),
            },
            EventPayload::Unknown { value, .. } => format!(
                "unknown {}",
                value
                    .get("commentary")
                    .and_then(Value::as_str)
                    .unwrap_or("?")
            ),
            EventPayload::ConfigDelta(_) => "config delta".to_owned(),
            EventPayload::Compaction(_) => "compaction".to_owned(),
            EventPayload::Overlay(_) => "overlay".to_owned(),
        })
        .collect()
}

#[test]
fn replaying_a_turn_removes_its_unreadable_chat_response() {
    let mut stream = two_turns_with_future_commentary();

    let request = stream.trim_last_turn().unwrap();
    stream.start_turn(request);

    assert_eq!(entry_labels(&stream), [
        "turn",
        "request q0",
        "unknown before a0",
        "message a0",
        "turn",
        "request q1",
    ]);
}

/// A turn interrupted with a reply holds two requests.
/// Trimming it removes both, and the reply's answer with them, and returns the
/// request that opened the turn.
#[test]
fn trimming_the_last_turn_removes_it_whole_and_returns_its_opening_request() {
    let mut stream = ConversationStream::new_test();
    stream.start_turn("q0");
    stream.push(ConversationEvent::now(ChatResponse::message("a0")));
    stream.start_turn("q1");
    stream.push(ConversationEvent::now(ChatResponse::message("partial a1")));
    stream.push(ConversationEvent::now(ChatRequest::from(
        "reply to the interrupt",
    )));
    stream.push(ConversationEvent::now(ChatResponse::message("a1")));

    let request = stream.trim_last_turn();

    assert_eq!(request.map(|r| r.content), Some("q1".to_owned()));
    assert_eq!(entry_labels(&stream), ["turn", "request q0", "message a0"]);
}

/// The schema lives on the request that opened the turn; an interrupt reply
/// carries none.
#[test]
fn trimming_the_last_turn_returns_the_schema_of_its_opening_request() {
    let schema = Map::from_iter([("type".to_owned(), Value::from("object"))]);
    let mut stream = ConversationStream::new_test();
    stream.start_turn(ChatRequest {
        content: "q0".into(),
        schema: Some(schema.clone()),
        author: None,
    });
    stream.push(ConversationEvent::now(ChatRequest::from(
        "reply to the interrupt",
    )));

    let request = stream.trim_last_turn().unwrap();

    assert_eq!(request.schema, Some(schema));
}

/// Events before the first turn marker form a turn of their own, which starts
/// at the beginning of the stream.
#[test]
fn trimming_the_last_turn_of_a_stream_without_turn_markers_removes_its_events() {
    let mut stream = ConversationStream::new_test();
    stream.push(ConversationEvent::now(ChatRequest::from("q0")));
    stream.push(ConversationEvent::now(ChatResponse::message("a0")));

    let request = stream.trim_last_turn();

    assert_eq!(request.map(|r| r.content), Some("q0".to_owned()));
    assert_eq!(entry_labels(&stream), [] as [String; 0]);
}

#[test]
fn trimming_a_stream_without_requests_changes_nothing() {
    let mut stream = ConversationStream::new_test();
    stream.push(TurnStart::default());
    stream.add_compaction(Compaction::new(0, 0));
    let before = stream.clone();

    assert!(stream.trim_last_turn().is_none());
    assert_eq!(stream, before);
}

#[test]
fn retain_turns_drops_an_unreadable_chat_response_with_its_turn() {
    let mut stream = two_turns_with_future_commentary();

    stream.retain_turns(|turn| turn == 0);

    assert_eq!(entry_labels(&stream), [
        "turn",
        "request q0",
        "unknown before a0",
        "message a0",
    ]);
}

#[test]
fn retain_turns_keeps_an_unreadable_chat_response_in_a_kept_turn() {
    let mut stream = two_turns_with_future_commentary();

    stream.retain_turns(|turn| turn == 1);

    assert_eq!(entry_labels(&stream), [
        "turn",
        "request q1",
        "unknown before a1",
        "message a1",
    ]);
}

#[test]
fn retain_last_turns_drops_an_unreadable_chat_response_from_earlier_turns() {
    let mut stream = two_turns_with_future_commentary();

    stream.retain_last_turns(1);

    assert_eq!(entry_labels(&stream), [
        "turn",
        "request q1",
        "unknown before a1",
        "message a1",
    ]);
}

#[test]
fn popping_a_request_takes_the_unreadable_chat_response_after_it() {
    // An interrupted turn: the request, and commentary a newer jp wrote in
    // response, with no answer yet. Replaying the last request pops it.
    let mut stream = ConversationStream::new_test();
    stream.start_turn("q0");
    stream.push(ConversationEvent::now(ChatResponse::message("a0")));
    stream.start_turn("q1");
    let (base_config, mut events) = stream.to_parts().unwrap();
    events.push(future_commentary("working on q1"));
    let mut stream =
        ConversationStream::from_parts(base_config, events, &PartialAppConfig::empty()).unwrap();

    let popped = stream.pop_if(ConversationEvent::is_chat_request).unwrap();
    stream.trim_trailing_empty_turn();
    stream.start_turn(popped.event.into_chat_request().unwrap());

    assert_eq!(entry_labels(&stream), [
        "turn",
        "request q0",
        "message a0",
        "turn",
        "request q1",
    ]);
}

/// Characterization test: extending an empty stream from a source stream
/// reproduces the source's observed iter sequence and serialized shape.
///
/// Guards the `Extend<ConversationEventWithConfig>` impl — fork uses it to
/// clone a conversation's events into a fresh destination stream.
#[test]
fn extend_into_empty_preserves_observed_iter_and_serialized_shape() {
    let mut partial1 = jp_config::PartialAppConfig::empty();
    partial1.conversation.tools.defaults.run = Some(RunMode::Allow);

    let mut partial2 = jp_config::PartialAppConfig::empty();
    partial2.style.code.color = Some(false);

    // Build a source stream with two turns and a config delta before each.
    let mut source = ConversationStream::new_test();
    source.add_config_delta(ApplyDelta::new(
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
        partial1,
    ));
    source.push(ConversationEvent::new(
        TurnStart::default(),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
    ));
    source.push(ConversationEvent::new(
        ChatRequest::from("Q1"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 1).unwrap(),
    ));
    source.push(ConversationEvent::new(
        ChatResponse::message("A1"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 2).unwrap(),
    ));
    source.add_config_delta(ApplyDelta::new(
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 3).unwrap(),
        partial2,
    ));
    source.push(ConversationEvent::new(
        TurnStart::default(),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 3).unwrap(),
    ));
    source.push(ConversationEvent::new(
        ChatRequest::from("Q2"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 4).unwrap(),
    ));
    source.push(ConversationEvent::new(
        ChatResponse::message("A2"),
        Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 5).unwrap(),
    ));

    // Build a fresh destination with the same base config and created_at,
    // then extend it from the source.
    let mut dest = ConversationStream::new(source.base_config()).with_created_at(source.created_at);
    dest.extend(source.clone());

    // 1. The iter sequence must match between source and dest.
    let source_view: Vec<_> = source
        .iter_with_config()
        .map(|e| (e.event.clone(), e.config))
        .collect();
    let dest_view: Vec<_> = dest
        .iter_with_config()
        .map(|e| (e.event.clone(), e.config))
        .collect();
    assert_eq!(source_view, dest_view);

    // 2. Each conversation event keeps the ID it had in the source: identity
    //    is per-stream, so a destination that has handed out no IDs takes the
    //    source's verbatim.
    let source_ids: Vec<_> = source
        .iter_with_config()
        .map(|e| e.event_id.to_string())
        .collect();
    let dest_ids: Vec<_> = dest
        .iter_with_config()
        .map(|e| e.event_id.to_string())
        .collect();
    assert_eq!(source_ids, dest_ids);

    // 3. The serialized storage shape must match, apart from the config
    //    deltas' IDs. `Extend` recomputes a delta against the destination's
    //    running config state rather than copying the source's, so those
    //    entries are new entries and are assigned new IDs.
    let (source_base, mut source_events) = source.to_parts().unwrap();
    let (dest_base, mut dest_events) = dest.to_parts().unwrap();
    for event in source_events.iter_mut().chain(&mut dest_events) {
        let event = event.as_object_mut().unwrap();
        if event["type"] == "config_delta" {
            event.shift_remove("event_id");
        }
    }
    assert_eq!(source_base, dest_base);
    assert_eq!(source_events, dest_events);
}

#[test]
fn iter_shares_config_between_deltas() {
    let stream = two_configs();

    let events: Vec<_> = stream.iter_with_config().collect();

    assert!(Arc::ptr_eq(&events[0].config, &events[1].config));
    assert!(!Arc::ptr_eq(&events[1].config, &events[2].config));
    assert_eq!(
        events[1].config.conversation.tools.defaults.run,
        Some(RunMode::Ask)
    );
    assert_eq!(
        events[2].config.conversation.tools.defaults.run,
        Some(RunMode::Allow)
    );
}

#[test]
fn into_iter_shares_config_between_deltas() {
    let stream = two_configs();

    let events: Vec<_> = stream.into_iter().collect();

    assert!(Arc::ptr_eq(&events[0].config, &events[1].config));
    assert!(!Arc::ptr_eq(&events[1].config, &events[2].config));
    assert_eq!(
        events[1].config.conversation.tools.defaults.run,
        Some(RunMode::Ask)
    );
    assert_eq!(
        events[2].config.conversation.tools.defaults.run,
        Some(RunMode::Allow)
    );
}

fn two_configs() -> ConversationStream {
    let mut stream = ConversationStream::new_test();
    stream.push(ChatRequest::from("first"));
    stream.push(ChatResponse::message("second"));

    let mut partial = PartialAppConfig::empty();
    partial.conversation.tools.defaults.run = Some(RunMode::Allow);
    stream.add_config_delta(ApplyDelta::new(delta_timestamp(), partial));
    stream.push(ChatRequest::from("third"));
    stream
}

fn layered_configs() -> ConversationStream {
    let mut stream = ConversationStream::new_test();

    let mut colorless = PartialAppConfig::empty();
    colorless.style.code.color = Some(false);
    stream.add_config_delta(ApplyDelta::new(delta_timestamp(), colorless));
    stream.push(ChatRequest::from("one"));
    stream.push(ChatResponse::message("two"));

    let mut allow = PartialAppConfig::empty();
    allow.conversation.tools.defaults.run = Some(RunMode::Allow);
    stream.add_config_delta(ApplyDelta::new(delta_timestamp(), allow));
    stream.push(ChatRequest::from("three"));

    let mut fresh = PartialAppConfig::empty();
    fresh.user.name = Some("fresh".to_owned());
    stream.add_config_reset(
        ResetDelta {
            timestamp: delta_timestamp(),
        },
        [ApplyDelta::new(delta_timestamp(), fresh)],
    );
    stream.push(ChatRequest::from("four"));
    stream.push(ChatResponse::message("five"));

    let mut edit = PartialAppConfig::empty();
    edit.conversation.tools.defaults.run = Some(RunMode::Edit);
    stream.add_config_delta(ApplyDelta::new(delta_timestamp(), edit));

    assert_eq!(stream.config_deltas().count(), 5);
    stream
}

/// Drain `iter` by alternating `next_back` and `next`, returning items in
/// stream order.
fn walk_from_both_ends<I: DoubleEndedIterator>(mut iter: I) -> Vec<I::Item> {
    let mut front = Vec::new();
    let mut back = Vec::new();
    loop {
        let Some(item) = iter.next_back() else { break };
        back.push(item);
        let Some(item) = iter.next() else { break };
        front.push(item);
    }
    front.extend(back.into_iter().rev());
    front
}

#[test]
fn iter_with_config_rev_shares_config_between_deltas() {
    let stream = two_configs();

    let events: Vec<_> = stream.iter_with_config().rev().collect();

    assert!(Arc::ptr_eq(&events[1].config, &events[2].config));
    assert!(!Arc::ptr_eq(&events[0].config, &events[1].config));
    assert_eq!(
        events[0].config.conversation.tools.defaults.run,
        Some(RunMode::Allow)
    );
    assert_eq!(
        events[1].config.conversation.tools.defaults.run,
        Some(RunMode::Ask)
    );
}

#[test]
fn into_iter_rev_shares_config_between_deltas() {
    let stream = two_configs();

    let events: Vec<_> = stream.into_iter().rev().collect();

    assert!(Arc::ptr_eq(&events[1].config, &events[2].config));
    assert!(!Arc::ptr_eq(&events[0].config, &events[1].config));
    assert_eq!(
        events[0].config.conversation.tools.defaults.run,
        Some(RunMode::Allow)
    );
    assert_eq!(
        events[1].config.conversation.tools.defaults.run,
        Some(RunMode::Ask)
    );
}

#[test]
fn iter_with_config_resolves_the_same_configs_in_both_directions() {
    let stream = layered_configs();

    let forward: Vec<_> = stream.iter_with_config().collect();
    let mut backward: Vec<_> = stream.iter_with_config().rev().collect();
    backward.reverse();

    assert_eq!(forward.len(), 5);
    assert_eq!(forward, backward);
}

#[test]
fn into_iter_resolves_the_same_configs_in_both_directions() {
    let stream = layered_configs();

    let forward: Vec<_> = stream.clone().into_iter().collect();
    let mut backward: Vec<_> = stream.into_iter().rev().collect();
    backward.reverse();

    assert_eq!(forward.len(), 5);
    assert_eq!(forward, backward);
}

/// Advancing the front of the iterator past deltas does not affect the configs
/// yielded from the back.
#[test]
fn iter_with_config_resolves_the_same_configs_from_both_ends() {
    let stream = layered_configs();

    let forward: Vec<_> = stream.iter_with_config().collect();
    let mixed = walk_from_both_ends(stream.iter_with_config());

    assert_eq!(forward, mixed);
}

#[test]
fn into_iter_resolves_the_same_configs_from_both_ends() {
    let stream = layered_configs();

    let forward: Vec<_> = stream.clone().into_iter().collect();
    let mixed = walk_from_both_ends(stream.into_iter());

    assert_eq!(forward, mixed);
}

#[test]
fn iter_delta_does_not_change_earlier_events_config() {
    let mut stream = ConversationStream::new_test();
    stream.push(ChatRequest::from("first"));

    let mut partial = PartialAppConfig::empty();
    partial.conversation.tools.defaults.run = Some(RunMode::Allow);
    stream.add_config_delta(ApplyDelta::new(delta_timestamp(), partial));
    stream.push(ChatRequest::from("second"));

    let mut iter = stream.iter_with_config();
    let first = iter.next().unwrap();
    let second = iter.next().unwrap();

    assert_eq!(
        first.config.conversation.tools.defaults.run,
        Some(RunMode::Ask)
    );
    assert_eq!(
        second.config.conversation.tools.defaults.run,
        Some(RunMode::Allow)
    );
}
