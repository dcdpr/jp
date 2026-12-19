use assert_matches::assert_matches;
use camino::Utf8Path;
use jp_config::{
    PartialAppConfig,
    assignment::{AssignKeyValue as _, KvAssignment},
    conversation::DefaultConversationId,
    meta::UnknownFieldAction,
    providers::mcp::{PartialMcpProviderConfig, PartialStdioConfig},
};

use super::*;
use crate::CfgKeyword;

fn empty_pipeline() -> ConfigPipeline {
    ConfigPipeline {
        base: PartialAppConfig::default(),
        cfg_args: vec![],
        unknown: vec![],
    }
}

/// The accumulated partial of a conversation whose `bash` tool grants the named
/// filesystem paths.
///
/// Mirrors `ConversationStream::config_partial` on a conversation with no
/// deltas: the base config's own partial.
fn partial_with_fs_rules(paths: &[&str]) -> PartialAppConfig {
    config_with_fs_rules(paths).to_partial()
}

/// A config whose `bash` tool grants the named filesystem paths.
fn config_with_fs_rules(paths: &[&str]) -> jp_config::AppConfig {
    use jp_config::conversation::tool::{
        PartialToolConfig, ToolSource,
        access::{PartialAccessConfig, PartialFsRuleConfig},
    };

    let mut partial = PartialAppConfig::new_test();
    partial
        .conversation
        .tools
        .tools
        .insert("bash".to_owned(), PartialToolConfig {
            source: Some(ToolSource::Local { tool: None }),
            access: Some(PartialAccessConfig {
                fs: paths
                    .iter()
                    .map(|path| PartialFsRuleConfig {
                        path: Some((*path).to_owned()),
                        read: Some(true),
                        ..PartialFsRuleConfig::default()
                    })
                    .collect(),
                env: jp_config::types::vec::MergeableVec::default(),
            }),
            ..PartialToolConfig::default()
        });

    jp_config::util::build(partial).expect("valid config")
}

// `override_to_record` names no field and knows no merge strategy: it merges
// two partials and compares them. These tests therefore cover the axes a field
// can vary along — how it merges, whether the override changes its value, and
// whether it changes only the metadata deciding the next merge — rather than
// particular fields. Each picks a field that behaves the way the case needs.

/// The accumulated partial of a conversation with no deltas.
fn base_partial() -> PartialAppConfig {
    jp_config::util::build(PartialAppConfig::new_test())
        .unwrap()
        .to_partial()
}

/// A field that merges by replacement, restated at its current value.
#[test]
fn an_override_matching_the_current_scalar_records_nothing() {
    let current = base_partial();

    let mut overrides = PartialAppConfig::empty();
    overrides.conversation.start_local = current.conversation.start_local;

    assert_eq!(override_to_record(&current, overrides).unwrap(), None);
}

/// `[config]` belongs to each run, so an override is recorded without it, and
/// an override setting only `[config]` records nothing.
/// This is what keeps a query draft's config block from storing it.
#[test]
fn an_override_is_recorded_without_the_config_section() {
    let current = base_partial();

    let mut only_config = PartialAppConfig::empty();
    only_config.config.unknown_fields.default = Some(UnknownFieldAction::Reject);
    assert_eq!(override_to_record(&current, only_config).unwrap(), None);

    let mut both = PartialAppConfig::empty();
    both.config.unknown_fields.default = Some(UnknownFieldAction::Reject);
    both.conversation.start_local = Some(!current.conversation.start_local.unwrap_or(false));
    let (delta, _) = override_to_record(&current, both).unwrap().unwrap();

    assert_eq!(delta.config, PartialAppConfig::empty().config);
    assert!(delta.conversation.start_local.is_some());
}

/// A field that merges by replacement, given a different value.
#[test]
fn an_override_changing_a_scalar_is_recorded() {
    let current = base_partial();

    let mut overrides = PartialAppConfig::empty();
    overrides.conversation.start_local = Some(!current.conversation.start_local.unwrap_or(false));

    assert!(override_to_record(&current, overrides).unwrap().is_some());
}

/// A list carrying its own merge strategy, restated at its current value.
///
/// Such a list is the same shape whether the element it holds is already there
/// or not, so only merging tells the two apart — which is why the comparison
/// is not made against the override itself.
///
/// The override is scoped to the subtree under test rather than being a whole
/// snapshot: a snapshot layered over itself appends every list that merges by
/// appending without deduplicating to itself, which is a real change.
/// See `an_override_repeating_an_appending_list_is_recorded`.
#[test]
fn an_override_restating_an_existing_rule_records_nothing() {
    let current = partial_with_fs_rules(&["src"]);

    let mut overrides = PartialAppConfig::empty();
    overrides.conversation.tools = partial_with_fs_rules(&["src"]).conversation.tools;

    assert_eq!(override_to_record(&current, overrides).unwrap(), None);
}

/// A list that merges by appending, restated at a value it already holds.
///
/// MCP variables preserve repetition.
/// Appending without deduplicating is not idempotent: asking for `FOO` twice
/// leaves the list holding it twice, which is a different config and so a real
/// change to record.
/// A caller that means to set such a list rather than grow it says `replace`.
#[test]
fn an_override_repeating_an_appending_list_is_recorded() {
    let current = base_partial();

    let mut overrides = PartialAppConfig::empty();
    overrides.providers.mcp.insert(
        "bookworm".to_owned(),
        PartialMcpProviderConfig::Stdio(PartialStdioConfig {
            command: Some("just".into()),
            variables: Some(vec!["FOO".to_owned()].into()),
            ..PartialStdioConfig::default()
        }),
    );

    assert!(
        override_to_record(&current, overrides.clone())
            .unwrap()
            .is_some()
    );

    // Again, against a partial that already holds it.
    let mut current = current;
    current.merge(&(), overrides.clone()).unwrap();

    assert!(override_to_record(&current, overrides).unwrap().is_some());
}

/// A dedup policy the conversation already carries governs the comparison.
///
/// Resolution reduces `assistant.system_prompt` to its text, so reading the
/// conversation as a resolved config loses the policy and tests the append
/// under the default `block` mode, where the block counts as already present.
/// Read from the accumulated partial, `off` is in force and the append lands.
#[test]
fn an_override_is_compared_under_the_conversations_dedup_policy() {
    use jp_config::types::string::{PartialMergeableString, PartialMergedString, StringDedup};

    let mut current = base_partial();
    current.assistant.system_prompt = Some(PartialMergeableString::Merged(PartialMergedString {
        value: Some("A".to_owned()),
        dedup: Some(StringDedup::Off),
        ..PartialMergedString::default()
    }));

    let mut overrides = PartialAppConfig::empty();
    overrides.assistant.system_prompt = Some(PartialMergeableString::Merged(PartialMergedString {
        value: Some("A".to_owned()),
        strategy: Some(jp_config::types::string::MergedStringStrategy::Append),
        ..PartialMergedString::default()
    }));

    assert!(
        override_to_record(&current, overrides).unwrap().is_some(),
        "`dedup = off` lets the block land a second time"
    );
}

/// A list carrying its own merge strategy, given an element it lacks.
#[test]
fn an_override_adding_a_rule_is_recorded() {
    let current = partial_with_fs_rules(&["src"]);

    let mut overrides = PartialAppConfig::empty();
    overrides.conversation.tools = partial_with_fs_rules(&["src", "docs"]).conversation.tools;

    assert!(override_to_record(&current, overrides).unwrap().is_some());
}

#[test]
fn without_conversation_returns_base_plus_cfg() {
    let mut pipeline = empty_pipeline();
    pipeline.cfg_args.push(ResolvedCfgArg::KeyValue(
        "conversation.default_id=last"
            .parse::<KvAssignment>()
            .unwrap(),
    ));

    let partial = pipeline.partial_without_conversation().unwrap();
    assert_eq!(
        partial.conversation.default_id,
        Some(DefaultConversationId::LastActivated)
    );
}

#[test]
fn with_conversation_preserves_cfg_over_conversation() {
    let mut pipeline = empty_pipeline();
    pipeline.cfg_args.push(ResolvedCfgArg::KeyValue(
        "conversation.start_local=true"
            .parse::<KvAssignment>()
            .unwrap(),
    ));

    // Conversation layer sets start_local = false
    let mut conv = PartialAppConfig::empty();
    conv.conversation.start_local = Some(false);

    let partial = pipeline.partial_with_conversation(conv, &[]).unwrap();
    // `--cfg` should win over conversation layer
    assert_eq!(partial.conversation.start_local, Some(true));
}

#[test]
fn rejected_cfg_value_reports_the_underlying_reason() {
    let mut pipeline = empty_pipeline();
    pipeline.cfg_args.push(ResolvedCfgArg::KeyValue(
        "providers.llm.anthropic.auth=bogus:x"
            .parse::<KvAssignment>()
            .unwrap(),
    ));

    let error = pipeline.partial_without_conversation().unwrap_err();
    let message = error.to_string();

    // The key plus the bare category the assignment error displays as are
    // not enough to act on; the reason sits in its source chain.
    assert!(
        message.contains("providers.llm.anthropic.auth"),
        "{message}"
    );
    assert!(
        message.contains("unrecognized auth chain entry"),
        "{message}"
    );
}

#[test]
fn conversation_layer_overrides_base() {
    let pipeline = empty_pipeline();

    let mut conv = PartialAppConfig::empty();
    conv.conversation.start_local = Some(true);

    let partial = pipeline.partial_with_conversation(conv, &[]).unwrap();
    assert_eq!(partial.conversation.start_local, Some(true));
}

#[test]
fn conversation_clears_prevent_base_values_from_returning() {
    let mut pipeline = empty_pipeline();
    pipeline.base.assistant.name = Some("Bot".to_owned());
    pipeline.base.user.name = Some("Alice".to_owned());
    pipeline
        .base
        .providers
        .mcp
        .insert("bookworm".to_owned(), mcp_server("serve"));
    pipeline
        .base
        .providers
        .mcp
        .insert("kagi".to_owned(), mcp_server("search"));
    let mut conversation = pipeline.base.clone();
    conversation.assistant.name = None;
    conversation.providers.mcp.shift_remove("kagi");
    conversation
        .unset("providers.mcp.bookworm.arguments")
        .unwrap();

    let partial = pipeline
        .partial_with_conversation(conversation, &[
            "assistant.name".to_owned(),
            "providers.mcp.bookworm.arguments".to_owned(),
            "providers.mcp.kagi".to_owned(),
        ])
        .unwrap();

    assert_eq!(partial.assistant.name, None);
    assert_eq!(partial.user.name.as_deref(), Some("Alice"));
    assert_eq!(mcp_arguments(&partial, "bookworm"), None);
    assert!(!partial.providers.mcp.contains_key("kagi"));
}

/// A server the conversation removed stays removed on the next invocation, with
/// the paths taken from the delta rather than named by hand.
///
/// The two halves have to meet: the delta reports the key it dropped, and the
/// pipeline clears it after filling.
/// Either alone puts the server back, since filling reads a key the
/// conversation does not hold as one it never mentioned.
#[test]
fn a_removed_server_survives_the_next_invocation() {
    use jp_config::PartialConfigDelta as _;

    let mut pipeline = empty_pipeline();
    pipeline
        .base
        .providers
        .mcp
        .insert("bookworm".to_owned(), mcp_server("serve"));
    pipeline
        .base
        .providers
        .mcp
        .insert("kagi".to_owned(), mcp_server("search"));

    // The invocation that removed `kagi`, as the producer sees it: the
    // conversation's state before, against the config the turn ran with.
    let before = pipeline.base.clone();
    let mut after = pipeline.base.clone();
    after.providers.mcp.shift_remove("kagi");

    let mut unsets = Vec::new();
    let delta = before.delta_with_unsets(after.clone(), "", &mut unsets);

    assert!(
        !delta.providers.mcp.contains_key("kagi"),
        "the delta carries the map the user is left with"
    );

    let partial = pipeline.partial_with_conversation(after, &unsets).unwrap();

    assert!(
        !partial.providers.mcp.contains_key("kagi"),
        "the workspace must not restore a server the conversation removed"
    );
    assert!(
        partial.providers.mcp.contains_key("bookworm"),
        "and the servers it kept are still there"
    );
}

/// A server removed through `jp config set --id` stays removed on the next
/// invocation.
///
/// The override is recorded as it stands, so its `replace` is what removes the
/// server from the conversation.
/// That alone does not survive: the layer below fills the conversation from the
/// config files, where a key the conversation does not hold reads as one it
/// never mentioned.
/// The paths recorded beside the override are what says otherwise.
#[test]
fn a_server_removed_by_config_set_survives_the_next_invocation() {
    let mut pipeline = empty_pipeline();
    pipeline
        .base
        .providers
        .mcp
        .insert("bookworm".to_owned(), mcp_server("serve"));
    pipeline
        .base
        .providers
        .mcp
        .insert("kagi".to_owned(), mcp_server("search"));

    // The conversation knows both servers, as `config set` finds it.
    let current = pipeline.base.clone();

    // The value `'providers.mcp:={"value":{"kagi":…},"strategy":"replace"}'`,
    // as `build_partial_from_cfg_args` produces it: applied to nothing, so it
    // carries only what the user typed.
    let mut overrides = PartialAppConfig::empty();
    overrides
        .assign_strict(
            r#"providers.mcp:={"value":{"kagi":{"type":"stdio","command":"just"}},"strategy":"replace"}"#
                .parse::<KvAssignment>()
                .unwrap(),
        )
        .unwrap();

    let (delta, unsets) = override_to_record(&current, overrides)
        .unwrap()
        .expect("removing a server changes the config");

    assert_eq!(
        unsets,
        ["providers.mcp.bookworm"],
        "the override drops a key that merging cannot spell"
    );

    // The conversation, after the event is folded onto it.
    let mut folded = current;
    folded.merge(&(), delta).expect("folding cannot fail");
    assert!(
        !folded.providers.mcp.contains_key("bookworm"),
        "the replacement removes the server from the conversation"
    );

    let partial = pipeline.partial_with_conversation(folded, &unsets).unwrap();

    assert!(
        !partial.providers.mcp.contains_key("bookworm"),
        "and the workspace must not put it back"
    );
    assert!(
        partial.providers.mcp.contains_key("kagi"),
        "the server the user kept is still there"
    );
}

/// A plugin the conversation removed stays removed on the next invocation.
///
/// Mirrors [`a_removed_server_survives_the_next_invocation`] for
/// `plugins.command`, whose entries are filled from the config files the same
/// way.
#[test]
fn a_removed_command_plugin_survives_the_next_invocation() {
    use jp_config::{
        PartialConfigDelta as _,
        plugins::command::{PartialCommandPluginConfig, RunPolicy},
    };

    let plugin = |run: RunPolicy| PartialCommandPluginConfig {
        run: Some(run),
        ..PartialCommandPluginConfig::default()
    };

    let mut pipeline = empty_pipeline();
    pipeline
        .base
        .plugins
        .command
        .plugins
        .insert("serve".to_owned(), plugin(RunPolicy::Allow));
    pipeline
        .base
        .plugins
        .command
        .plugins
        .insert("ticket".to_owned(), plugin(RunPolicy::Deny));

    let before = pipeline.base.clone();
    let mut after = pipeline.base.clone();
    after.plugins.command.plugins.shift_remove("serve");

    let mut unsets = Vec::new();
    let delta = before.delta_with_unsets(after.clone(), "", &mut unsets);

    assert_eq!(unsets, ["plugins.command.serve"]);
    assert!(!delta.plugins.command.plugins.contains_key("serve"));

    let partial = pipeline.partial_with_conversation(after, &unsets).unwrap();

    assert!(
        !partial.plugins.command.plugins.contains_key("serve"),
        "clearing the path has to remove the entry, not empty it: an entry that is there is not a \
         gap for filling to close"
    );
    assert!(
        partial.plugins.command.plugins.contains_key("ticket"),
        "and the plugin it kept is still there"
    );
}

#[test]
fn conversation_clears_allow_explicit_cfg_values() {
    let mut pipeline = empty_pipeline();
    pipeline.base.assistant.name = Some("Bot".to_owned());
    pipeline.cfg_args.push(ResolvedCfgArg::KeyValue(
        "assistant.name=NewBot".parse().unwrap(),
    ));

    let partial = pipeline
        .partial_with_conversation(PartialAppConfig::empty(), &["assistant.name".to_owned()])
        .unwrap();

    assert_eq!(partial.assistant.name.as_deref(), Some("NewBot"));
}

#[test]
fn conversation_clears_allow_cfg_resets() {
    let mut pipeline = empty_pipeline();
    pipeline.base.assistant.name = Some("Bot".to_owned());
    pipeline
        .cfg_args
        .push(ResolvedCfgArg::Reset(ConfigReset::Workspace(Box::new(
            pipeline.base.clone(),
        ))));

    let partial = pipeline
        .partial_with_conversation(PartialAppConfig::empty(), &["assistant.name".to_owned()])
        .unwrap();

    assert_eq!(partial.assistant.name.as_deref(), Some("Bot"));
}

/// A label rule the workspace config gained after a conversation was created
/// reaches that conversation.
///
/// The conversation layer fills from the base, so a rule the conversation does
/// not hold has to arrive from the config files.
/// A map that keeps only its own entries drops it, and the conversation goes on
/// labelling by the rules it was created with.
#[test]
fn a_workspace_label_reaches_an_existing_conversation() {
    use jp_config::conversation::label::PartialLabelConfig;

    let mut pipeline = empty_pipeline();
    pipeline.base.conversation.labels.insert(
        "area".to_owned(),
        PartialLabelConfig::Static("config".to_owned()),
    );
    pipeline.base.conversation.labels.insert(
        "topic".to_owned(),
        PartialLabelConfig::Static("stale".to_owned()),
    );

    // The conversation was created knowing only `topic`, and holds its own
    // value for it.
    let mut conversation = PartialAppConfig::empty();
    conversation.conversation.labels.insert(
        "topic".to_owned(),
        PartialLabelConfig::Static("rust".to_owned()),
    );

    let partial = pipeline
        .partial_with_conversation(conversation, &[])
        .unwrap();
    let labels = &partial.conversation.labels;

    assert!(
        labels.contains_key("area"),
        "a rule only the files declare reaches the conversation: {labels:?}"
    );
    assert_eq!(
        labels.get("topic"),
        Some(&PartialLabelConfig::Static("rust".to_owned())),
        "and the conversation's own value wins for a rule it holds"
    );
}

/// An MCP server entry with a command and one argument.
fn mcp_server(argument: &str) -> PartialMcpProviderConfig {
    PartialMcpProviderConfig::Stdio(PartialStdioConfig {
        command: Some("just".into()),
        arguments: Some(vec![argument.to_owned()].into()),
        ..PartialStdioConfig::default()
    })
}

/// The `arguments` of a server in a resolved partial.
fn mcp_arguments(partial: &PartialAppConfig, server: &str) -> Option<Vec<String>> {
    let PartialMcpProviderConfig::Stdio(config) = partial.providers.mcp.get(server)? else {
        return None;
    };
    config.arguments.as_deref().cloned()
}

/// The per-conversation layer is a resolved snapshot, not a contribution.
///
/// Applying it over the file layer must not re-run a field's combining merge
/// strategy, or every field that merges by appending doubles: the conversation
/// was resolved from the same files, so both layers carry the same list.
#[test]
fn conversation_layer_does_not_duplicate_an_appended_list() {
    let mut base = PartialAppConfig::empty();
    base.providers
        .mcp
        .insert("bookworm".to_owned(), mcp_server("serve-bookworm"));

    // The conversation was created from this same config.
    let conversation = base.clone();

    let pipeline = ConfigPipeline {
        base,
        cfg_args: vec![],
        unknown: vec![],
    };
    let partial = pipeline
        .partial_with_conversation(conversation, &[])
        .unwrap();

    assert_eq!(
        mcp_arguments(&partial, "bookworm"),
        Some(vec!["serve-bookworm".to_owned()])
    );
}

/// A server the conversation never saw still reaches it.
///
/// The conversation layer shadows the file layer field by field, so a map has
/// to keep the entries only the file layer holds — otherwise adding a server
/// to the workspace config would hide it from every existing conversation.
#[test]
fn conversation_layer_keeps_a_server_only_the_file_layer_has() {
    let mut base = PartialAppConfig::empty();
    base.providers
        .mcp
        .insert("bookworm".to_owned(), mcp_server("serve-bookworm"));
    base.providers
        .mcp
        .insert("kagi".to_owned(), mcp_server("serve-kagi"));

    // The conversation predates the `kagi` entry.
    let mut conversation = PartialAppConfig::empty();
    conversation
        .providers
        .mcp
        .insert("bookworm".to_owned(), mcp_server("serve-bookworm"));

    let pipeline = ConfigPipeline {
        base,
        cfg_args: vec![],
        unknown: vec![],
    };
    let partial = pipeline
        .partial_with_conversation(conversation, &[])
        .unwrap();

    assert_eq!(
        mcp_arguments(&partial, "kagi"),
        Some(vec!["serve-kagi".to_owned()])
    );
    assert_eq!(
        mcp_arguments(&partial, "bookworm"),
        Some(vec!["serve-bookworm".to_owned()])
    );
}

/// Write `content` to `name` inside `root` and return the file's path.
fn write_config(root: &Utf8Path, name: &str, content: &str) -> KeyValueOrPath {
    let path = root.join(name);
    std::fs::write(&path, content).unwrap();
    KeyValueOrPath::Path(path)
}

#[test]
fn config_set_with_a_replace_file_replaces_a_conversations_attachments() {
    let tmp = camino_tempfile::tempdir().unwrap();
    let file = write_config(tmp.path(), "fix.toml", indoc::indoc! {r#"
            [conversation.attachments]
            strategy = "replace"
            value = ["cmd://printenv?arg=TERM&env=TERM"]
        "#});

    let mut stored = PartialAppConfig::new_test();
    for url in ["cmd://printenv?arg=TERM", "gh:pull/1/diff"] {
        stored
            .conversation
            .attachments
            .push(url.parse::<url::Url>().unwrap().into());
    }
    let current = jp_config::util::build(stored).unwrap().to_partial();

    let overrides =
        build_partial_from_cfg_args(&[file], &PartialAppConfig::empty(), None, None, &mut vec![])
            .unwrap();
    let (delta, unsets) = override_to_record(&current, overrides)
        .unwrap()
        .expect("replacing the list changes the config");

    let mut folded = current;
    folded.merge(&(), delta).expect("folding cannot fail");
    let partial = empty_pipeline()
        .partial_with_conversation(folded, &unsets)
        .unwrap();

    let urls: Vec<String> = jp_config::util::build(partial)
        .unwrap()
        .conversation
        .attachments
        .iter()
        .map(|attachment| attachment.to_url().unwrap().to_string())
        .collect();
    assert_eq!(urls, ["cmd://printenv?arg=TERM&env=TERM"]);
}

#[test]
fn a_cfg_glob_loads_every_matching_file_in_alphabetical_order() {
    let tmp = camino_tempfile::tempdir().unwrap();
    write_config(tmp.path(), "run.toml", indoc::indoc! {r#"
            assistant.name = "run"
            conversation.title.generate.auto = false
        "#});
    write_config(tmp.path(), "copy.toml", indoc::indoc! {r#"
            assistant.name = "copy"
            conversation.start_local = true
        "#});

    let glob = KeyValueOrPath::Path(tmp.path().join("*.toml"));
    let partial =
        build_partial_from_cfg_args(&[glob], &PartialAppConfig::empty(), None, None, &mut vec![])
            .unwrap();

    // Both files apply, and `run.toml` sorts after `copy.toml`, so its name
    // wins.
    assert_eq!(partial.assistant.name.as_deref(), Some("run"));
    assert_eq!(partial.conversation.start_local, Some(true));
    assert_eq!(partial.conversation.title.generate.auto, Some(false));
}

#[test]
fn cfg_braces_load_each_alternative_in_written_order() {
    let tmp = camino_tempfile::tempdir().unwrap();
    write_config(tmp.path(), "run.toml", indoc::indoc! {r#"
            assistant.name = "run"
            conversation.title.generate.auto = false
        "#});
    write_config(tmp.path(), "copy.toml", indoc::indoc! {r#"
            assistant.name = "copy"
            conversation.start_local = true
        "#});

    let braces = KeyValueOrPath::Path(tmp.path().join("{run,copy}.toml"));
    let partial = build_partial_from_cfg_args(
        &[braces],
        &PartialAppConfig::empty(),
        None,
        None,
        &mut vec![],
    )
    .unwrap();

    assert_eq!(partial.assistant.name.as_deref(), Some("copy"));
    assert_eq!(partial.conversation.start_local, Some(true));
    assert_eq!(partial.conversation.title.generate.auto, Some(false));
}

#[test]
fn cfg_braces_naming_a_missing_file_is_an_error() {
    let tmp = camino_tempfile::tempdir().unwrap();
    write_config(tmp.path(), "run.toml", "assistant.name = \"run\"");

    let braces = KeyValueOrPath::Path(tmp.path().join("{run,copy}.toml"));
    let error = build_partial_from_cfg_args(
        &[braces],
        &PartialAppConfig::empty(),
        None,
        None,
        &mut vec![],
    )
    .unwrap_err();

    assert_matches!(error, Error::MissingConfigFile { path, .. } if path.ends_with("copy.toml"));
}

#[test]
fn a_cfg_glob_matching_nothing_is_a_missing_file() {
    let tmp = camino_tempfile::tempdir().unwrap();
    let glob = KeyValueOrPath::Path(tmp.path().join("*.toml"));

    let error =
        build_partial_from_cfg_args(&[glob], &PartialAppConfig::empty(), None, None, &mut vec![])
            .unwrap_err();

    assert_matches!(error, Error::MissingConfigFile { .. });
}

#[test]
fn entry_loader_reset_discards_accumulated_state() {
    let tmp = camino_tempfile::tempdir().unwrap();
    let entry = write_config(tmp.path(), "committer.toml", indoc::indoc! {r#"
            [loader]
            reset = "none"

            [conversation]
            start_local = true
        "#});

    let mut base = PartialAppConfig::empty();
    base.conversation.title.generate.auto = Some(false);

    let pipeline = ConfigPipeline::new(&[entry], None, None, |_| Ok(base)).unwrap();
    let partial = pipeline.partial_without_conversation().unwrap();

    // The entry's own contribution survives the reset…
    assert_eq!(partial.conversation.start_local, Some(true));
    // …while the accumulated base state is discarded.
    assert_eq!(partial.conversation.title.generate.auto, None);

    // The reset is reported as a reset point to program defaults, so
    // continuing conversations persist `[Reset, Apply(post)]` ([RFD 038]).
    assert_matches!(pipeline.config_reset(), Some(ConfigReset::Defaults));
}

#[test]
fn entry_without_loader_reset_layers_on_top() {
    let tmp = camino_tempfile::tempdir().unwrap();
    let entry = write_config(tmp.path(), "dev.toml", "conversation.start_local = true");

    let mut base = PartialAppConfig::empty();
    base.conversation.title.generate.auto = Some(false);

    let pipeline = ConfigPipeline::new(&[entry], None, None, |_| Ok(base)).unwrap();
    let partial = pipeline.partial_without_conversation().unwrap();

    assert_eq!(partial.conversation.start_local, Some(true));
    assert_eq!(partial.conversation.title.generate.auto, Some(false));
    assert_matches!(pipeline.config_reset(), None);
}

#[test]
fn extends_reached_loader_reset_is_ignored() {
    // `loader.reset` is honored only on the explicit entry itself: a
    // transitive reset would let an included fragment discard its parent
    // entry's accumulated config ([RFD 038]).
    let tmp = camino_tempfile::tempdir().unwrap();
    write_config(tmp.path(), "fragment.toml", indoc::indoc! {r#"
            [loader]
            reset = "none"

            [conversation]
            start_local = true
        "#});
    let entry = write_config(tmp.path(), "entry.toml", "extends = [\"fragment.toml\"]");

    let mut base = PartialAppConfig::empty();
    base.conversation.title.generate.auto = Some(false);

    let pipeline = ConfigPipeline::new(&[entry], None, None, |_| Ok(base)).unwrap();
    let partial = pipeline.partial_without_conversation().unwrap();

    // The fragment's values apply, but its reset directive does not.
    assert_eq!(partial.conversation.start_local, Some(true));
    assert_eq!(partial.conversation.title.generate.auto, Some(false));
    assert_matches!(pipeline.config_reset(), None);

    // The fragment's `[loader]` section does not leak into resolved state.
    assert_eq!(partial.loader.reset, None);
}

#[test]
fn last_reset_point_wins() {
    let tmp = camino_tempfile::tempdir().unwrap();
    let entry = write_config(tmp.path(), "committer.toml", indoc::indoc! {r#"
            [loader]
            reset = "none"
        "#});

    // Entry-local reset followed by `WORKSPACE`: the keyword is effective.
    let pipeline = ConfigPipeline::new(
        &[
            entry.clone(),
            KeyValueOrPath::Keyword(CfgKeyword::Workspace),
        ],
        None,
        None,
        |_| Ok(PartialAppConfig::empty()),
    )
    .unwrap();
    assert_matches!(pipeline.config_reset(), Some(ConfigReset::Workspace(_)));

    // `WORKSPACE` followed by an entry-local reset: the entry is effective.
    let pipeline = ConfigPipeline::new(
        &[KeyValueOrPath::Keyword(CfgKeyword::Workspace), entry],
        None,
        None,
        |_| Ok(PartialAppConfig::empty()),
    )
    .unwrap();
    assert_matches!(pipeline.config_reset(), Some(ConfigReset::Defaults));
}

#[test]
fn later_root_reset_discards_earlier_entries_of_same_argument() {
    // When one `--cfg` argument resolves to multiple entries across search
    // roots, a `loader.reset = "none"` on a later entry resets state at that
    // point, discarding earlier entries from the same argument ([RFD 038]).
    let mut first = PartialAppConfig::empty();
    first.conversation.start_local = Some(true);

    let mut second = PartialAppConfig::empty();
    second.conversation.title.generate.auto = Some(false);

    let mut base = PartialAppConfig::empty();
    base.conversation.default_id = Some(DefaultConversationId::LastActivated);

    let pipeline = ConfigPipeline {
        base,
        cfg_args: vec![ResolvedCfgArg::Partials(vec![
            CfgEntry {
                reset: false,
                partial: first,
            },
            CfgEntry {
                reset: true,
                partial: second,
            },
        ])],
        unknown: vec![],
    };

    let partial = pipeline.partial_without_conversation().unwrap();

    // The resetting entry's own contribution survives…
    assert_eq!(partial.conversation.title.generate.auto, Some(false));
    // …while the earlier entry from the same argument and the base state are
    // discarded.
    assert_eq!(partial.conversation.start_local, None);
    assert_eq!(partial.conversation.default_id, None);

    assert_matches!(pipeline.config_reset(), Some(ConfigReset::Defaults));
}

#[test]
fn scan_detects_keywords_and_rejects_the_combination() {
    let keywords = scan_cfg_keywords(&[KeyValueOrPath::Keyword(CfgKeyword::None)]).unwrap();
    assert!(keywords.none);
    assert!(!keywords.workspace);

    let err = scan_cfg_keywords(&[
        KeyValueOrPath::Keyword(CfgKeyword::None),
        KeyValueOrPath::Keyword(CfgKeyword::Workspace),
    ])
    .unwrap_err();
    assert!(err.to_string().contains("mutually exclusive"), "{err}");
}

#[test]
fn none_keyword_gates_base_loading_inside_the_pipeline() {
    // The pipeline owns the implicit-loading decision ([RFD 038]): under
    // `--cfg=NONE`, the base loader is never invoked, so broken implicit
    // config cannot prevent the pipeline from being built.
    let pipeline = ConfigPipeline::new(
        &[KeyValueOrPath::Keyword(CfgKeyword::None)],
        None,
        None,
        |_| panic!("implicit config loading must be skipped under --cfg=NONE"),
    )
    .unwrap();

    // The reset point is program defaults, and nothing leaks into the state.
    assert_matches!(pipeline.config_reset(), Some(ConfigReset::Defaults));
    let partial = pipeline.partial_without_conversation().unwrap();
    assert!(partial.is_empty());
}

#[test]
fn keyword_mutual_exclusion_is_rejected_before_base_loading() {
    // The `NONE`/`WORKSPACE` combination is rejected by the pre-scan, before
    // the pipeline touches any config source.
    let result = ConfigPipeline::new(
        &[
            KeyValueOrPath::Keyword(CfgKeyword::None),
            KeyValueOrPath::Keyword(CfgKeyword::Workspace),
        ],
        None,
        None,
        |_| panic!("base loading must not run when the keyword scan fails"),
    );
    let err = result
        .err()
        .expect("the keyword combination must be rejected");
    assert!(err.to_string().contains("mutually exclusive"), "{err}");
}

#[test]
fn base_loader_runs_without_the_none_gate() {
    // Without `NONE`, the pipeline invokes the loader and layers `--cfg`
    // directives on top of its result.
    let mut base = PartialAppConfig::empty();
    base.conversation.start_local = Some(true);

    let pipeline = ConfigPipeline::new(&[], None, None, |_| Ok(base)).unwrap();
    let partial = pipeline.partial_without_conversation().unwrap();
    assert_eq!(partial.conversation.start_local, Some(true));
}

#[test]
fn loader_reset_does_not_trigger_the_none_gate() {
    // `loader.reset = "none"` is positional only: the pre-pipeline gate that
    // skips implicit config loading responds to the `NONE` keyword alone, so
    // broken implicit config still requires `NONE` / `--no-cfg` ([RFD 038]).
    // The gate runs before any file is read, so a resetting entry cannot
    // influence it.
    let tmp = camino_tempfile::tempdir().unwrap();
    let entry = write_config(tmp.path(), "committer.toml", indoc::indoc! {r#"
            [loader]
            reset = "none"
        "#});

    let keywords = scan_cfg_keywords(&[entry]).unwrap();
    assert!(!keywords.none);
    assert!(!keywords.workspace);
}

/// The unknown key at the dot-delimited `path`, written in `source`.
fn unknown_field(path: &str, source: Source) -> UnknownField {
    UnknownField {
        path: path.split('.').map(str::to_owned).collect(),
        unsplit_tail: false,
        source,
    }
}

/// `loader` and `extends` are load-time settings of the file that declares
/// them, not application config: only a file's own `[loader]` section and
/// `extends` list are honored, while that file loads ([RFD 038]).
/// A `--cfg` assignment naming one fails instead of leaking the value into the
/// resolved partial, whatever `config.unknown_fields` says about a key JP does
/// not know.
#[test]
fn loader_assignment_is_rejected() {
    for (arg, expected) in [
        (
            "loader.reset=none",
            "CLI Config error: loader.reset: can only be set in a config file",
        ),
        (
            "extends=other.toml",
            "CLI Config error: extends: can only be set in a config file",
        ),
    ] {
        let pipeline = pipeline_with(PartialAppConfig::empty(), &[
            "config.unknown_fields.default=ignore",
            arg,
        ]);

        let error = pipeline.partial_without_conversation().unwrap_err();
        assert_eq!(error.to_string(), expected);
        assert_matches!(pipeline.config_reset(), None);

        let error = pipeline.check_unknown_fields().unwrap_err();
        assert_eq!(error.to_string(), expected);
    }
}

/// A pipeline over `base`, with each of `cfg` parsed as a `--cfg` argument.
fn pipeline_with(base: PartialAppConfig, cfg: &[&str]) -> ConfigPipeline {
    let overrides: Vec<_> = cfg
        .iter()
        .map(|arg| arg.parse::<KeyValueOrPath>().unwrap())
        .collect();

    ConfigPipeline::new(&overrides, None, None, |_| Ok(base)).unwrap()
}

/// The paths of the unknown fields `pipeline` says to notify the user about.
fn notified(pipeline: &ConfigPipeline) -> Vec<String> {
    pipeline
        .check_unknown_fields()
        .unwrap()
        .iter()
        .map(UnknownField::dotted_path)
        .collect()
}

#[test]
fn an_unknown_key_in_a_cfg_assignment_is_skipped_and_reported() {
    let pipeline = pipeline_with(PartialAppConfig::empty(), &[
        "assistant.nmae=typo",
        "assistant.name=kept",
    ]);

    let partial = pipeline.partial_without_conversation().unwrap();
    assert_eq!(partial.assistant.name.as_deref(), Some("kept"));

    assert_eq!(pipeline.check_unknown_fields().unwrap(), [unknown_field(
        "assistant.nmae",
        Source::Cfg
    )]);
}

/// A JSON object loses only the keys no field accepts: its other keys are
/// applied.
#[test]
fn an_unknown_key_inside_a_cfg_json_object_is_skipped_and_the_rest_applied() {
    let pipeline = pipeline_with(PartialAppConfig::empty(), &[
        r#"{"assistant": {"name": "kept", "nmae": "typo"}, "style": {"gone": 1}}"#,
    ]);

    let partial = pipeline.partial_without_conversation().unwrap();
    assert_eq!(partial.assistant.name.as_deref(), Some("kept"));

    assert_eq!(notified(&pipeline), ["assistant.nmae", "style.gone"]);
}

#[test]
fn an_unknown_key_in_a_cfg_file_is_reported_with_the_file() {
    let tmp = camino_tempfile::tempdir().unwrap();
    let entry = write_config(tmp.path(), "persona.toml", indoc::indoc! {r#"
            [assistant]
            name = "kept"
            nmae = "typo"
        "#});
    let KeyValueOrPath::Path(path) = &entry else {
        panic!("expected a path argument");
    };
    let path = path.clone();

    let pipeline =
        ConfigPipeline::new(&[entry], None, None, |_| Ok(PartialAppConfig::empty())).unwrap();

    let partial = pipeline.partial_without_conversation().unwrap();
    assert_eq!(partial.assistant.name.as_deref(), Some("kept"));

    assert_eq!(pipeline.check_unknown_fields().unwrap(), [unknown_field(
        "assistant.nmae",
        Source::File(path.into())
    )]);
}

/// What `load_base` found in the config files and the environment is held to
/// the settings together with what `--cfg` adds.
#[test]
fn unknown_keys_from_the_base_layer_are_checked_with_those_from_cfg() {
    let from_base = unknown_field("style.gone", Source::Env("JP_CFG_STYLE_GONE".to_owned()));
    let reported = from_base.clone();

    let overrides = ["assistant.nmae=typo".parse::<KeyValueOrPath>().unwrap()];
    let pipeline = ConfigPipeline::new(&overrides, None, None, |unknown| {
        unknown.push(reported);
        Ok(PartialAppConfig::empty())
    })
    .unwrap();

    assert_eq!(pipeline.check_unknown_fields().unwrap(), [
        from_base,
        unknown_field("assistant.nmae", Source::Cfg)
    ]);
}

#[test]
fn default_error_rejects_an_unknown_key() {
    let mut base = PartialAppConfig::empty();
    base.config.unknown_fields.default = Some(UnknownFieldAction::Reject);

    let pipeline = pipeline_with(base, &["assistant.nmae=typo"]);

    let error = pipeline.check_unknown_fields().unwrap_err();
    assert_matches!(
        error,
        Error::Config(jp_config::Error::UnknownFields(rejected))
            if rejected.to_string()
                == "unknown configuration fields:\n- `assistant.nmae` in a `--cfg` argument\nFix \
                    or remove them. To load a configuration that needs them, give each one an \
                    entry in `config.unknown_fields.overrides` set to `notify` or `ignore`."
    );
}

#[test]
fn default_ignore_notifies_about_nothing() {
    let pipeline = pipeline_with(PartialAppConfig::empty(), &[
        "config.unknown_fields.default=ignore",
        "assistant.nmae=typo",
    ]);

    assert_eq!(notified(&pipeline), Vec::<String>::new());
}

/// The settings follow normal precedence, so a `--cfg` argument relaxes what a
/// config file made an error, and the reverse.
#[test]
fn a_cfg_argument_overrides_the_default_action_of_the_base_layer() {
    let mut strict = PartialAppConfig::empty();
    strict.config.unknown_fields.default = Some(UnknownFieldAction::Reject);

    let relaxed = pipeline_with(strict, &[
        "assistant.nmae=typo",
        "config.unknown_fields.default=notify",
    ]);
    assert_eq!(notified(&relaxed), ["assistant.nmae"]);

    let tightened = pipeline_with(PartialAppConfig::empty(), &[
        "assistant.nmae=typo",
        "config.unknown_fields.default=error",
    ]);
    assert!(tightened.check_unknown_fields().is_err());
}

/// An override decides for the keys it covers, whatever `default` says: here
/// one key passes unnamed while another fails the load.
#[test]
fn an_override_decides_for_the_keys_it_covers() {
    let ignored = pipeline_with(PartialAppConfig::empty(), &[
        "config.unknown_fields.default=error",
        "config.unknown_fields.overrides.assistant.nmae=ignore",
        "assistant.nmae=typo",
    ]);
    assert_eq!(notified(&ignored), Vec::<String>::new());

    let rejected = pipeline_with(PartialAppConfig::empty(), &[
        "config.unknown_fields.overrides.style=error",
        "assistant.nmae=typo",
        "style.gone=1",
    ]);
    assert_matches!(
        rejected.check_unknown_fields().unwrap_err(),
        Error::Config(jp_config::Error::UnknownFields(rejected))
            if rejected.0 == [unknown_field("style.gone", Source::Cfg)]
    );
}

/// A tool's settings and its access rules take the default action like any
/// other key: the assignment succeeds, and the key is named.
#[test]
fn an_unknown_key_in_a_tool_is_skipped_and_reported() {
    let pipeline = pipeline_with(PartialAppConfig::empty(), &[
        "conversation.tools.bash.rnu=ask",
        "conversation.tools.*.rnu=ask",
        r#"conversation.tools.bash.enable:={"state": true, "alow_toggle": "never"}"#,
        r#"conversation.tools.bash.access.fs:=[{"path": ".", "raed": true}]"#,
    ]);

    pipeline.partial_without_conversation().unwrap();

    assert_eq!(notified(&pipeline), [
        "conversation.tools.bash.rnu",
        "conversation.tools.*.rnu",
        "conversation.tools.bash.enable.alow_toggle",
        "conversation.tools.bash.access.fs.0.raed",
    ]);
}

/// A misspelled `run` or `checksum` on a command plugin or an MCP server runs a
/// binary the configuration meant to refuse or to verify, so those keys fail
/// the load whatever `default` says.
#[test]
fn an_unknown_key_in_a_plugin_or_an_mcp_server_is_rejected_by_default() {
    for arg in [
        "plugins.command.serve.rnu=deny",
        "plugins.command.*.rnu=deny",
        "providers.mcp.kagi.cheksum=abc",
    ] {
        let pipeline = pipeline_with(PartialAppConfig::empty(), &[
            "config.unknown_fields.default=ignore",
            arg,
        ]);

        assert!(pipeline.check_unknown_fields().is_err(), "{arg}");
    }
}

/// An override at least as specific as the plugin's own path relaxes it; a
/// shorter one does not.
#[test]
fn an_override_relaxes_a_plugin_key_only_when_it_is_specific_enough() {
    let relaxed = pipeline_with(PartialAppConfig::empty(), &[
        "config.unknown_fields.overrides.plugins.command.*.rnu=notify",
        "plugins.command.serve.rnu=deny",
    ]);
    assert_eq!(notified(&relaxed), ["plugins.command.serve.rnu"]);

    let too_short = pipeline_with(PartialAppConfig::empty(), &[
        "config.unknown_fields.overrides.plugins=ignore",
        "plugins.command.serve.rnu=deny",
    ]);
    assert!(too_short.check_unknown_fields().is_err());
}

/// Whether a `--cfg` key is known does not depend on the shape a layer gives
/// the value it lands on: a label the conversation pins as a list takes `run`
/// as one the workspace writes as a table does, so the check and the effective
/// configuration agree.
/// The table replaces the list, as it would written in a file.
#[test]
fn a_cfg_key_reads_the_same_on_a_conversation_pinning_another_shape() {
    let base: PartialAppConfig = toml::from_str(indoc::indoc! {r#"
        [config.unknown_fields]
        default = "error"

        [conversation.labels.stage]
        value = "review"
    "#})
    .unwrap();
    let conversation: PartialAppConfig =
        toml::from_str("[conversation.labels]\nstage = [\"ready\"]\n").unwrap();

    let pipeline = pipeline_with(base, &["conversation.labels.stage.run=allow"]);
    assert_eq!(notified(&pipeline), Vec::<String>::new());

    let partial = pipeline
        .partial_with_conversation(conversation, &[])
        .unwrap();
    assert_eq!(
        serde_json::to_value(&partial.conversation.labels).unwrap(),
        serde_json::json!({ "stage": { "run": "allow" } })
    );
}

/// `[config]` describes how one invocation reads its own layers, so the copy a
/// conversation stored is replaced by what the files say now.
#[test]
fn a_conversation_does_not_supply_the_config_section() {
    let mut base = PartialAppConfig::empty();
    base.config.unknown_fields.default = Some(UnknownFieldAction::Notify);

    let mut conversation = PartialAppConfig::empty();
    conversation.config.unknown_fields.default = Some(UnknownFieldAction::Reject);
    conversation.assistant.name = Some("pinned".to_owned());

    let pipeline = pipeline_with(base, &[]);
    let partial = pipeline
        .partial_with_conversation(conversation, &[])
        .unwrap();

    assert_eq!(
        partial.config.unknown_fields.default,
        Some(UnknownFieldAction::Notify)
    );
    assert_eq!(partial.assistant.name.as_deref(), Some("pinned"));
}
