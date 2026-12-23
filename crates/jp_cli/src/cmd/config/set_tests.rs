use std::{fs, sync::Arc};

use camino_tempfile::tempdir;
use jp_clock::ManualClock;
use jp_config::{
    AppConfig, PartialAppConfig,
    assignment::KvAssignment,
    conversation::DefaultConversationId,
    providers::mcp::{McpProviderConfig, StdioConfig},
};
use jp_conversation::{Conversation, ConversationId};
use jp_printer::{OutputFormat, Printer};
use jp_storage::backend::FsStorageBackend;
use jp_test::env_var::EnvVarGuard;
use jp_workspace::Workspace;
use serde_json::Value;
use serial_test::serial;
use tokio::runtime::Runtime;

use super::*;
use crate::{
    Globals, KeyValueOrPath,
    bootstrap::WorkspaceRequirement,
    cli::tests::test_support::parse_args,
    cmd::{
        config::{Commands, Config},
        conversation_id::FlagIds,
        target::ConversationTarget,
    },
    config_pipeline::{CfgTarget, build_partial_from_cfg_args},
    ctx::Ctx,
    tests::test_support::make_id,
};

fn kv(s: &str) -> KeyValueOrPath {
    KeyValueOrPath::KeyValue(s.parse::<KvAssignment>().unwrap())
}

/// A `jp config set` writing `values` to the workspace's configuration file, or
/// to the conversations it runs with.
fn set(values: Vec<KeyValueOrPath>) -> Set {
    Set {
        file_target: Target::default(),
        conversation: FlagIds::default(),
        values,
    }
}

/// Set up a Ctx with a persisted workspace and optional conversations.
fn setup(conversation_ids: &[ConversationId]) -> (Ctx, camino_tempfile::Utf8TempDir) {
    setup_with_config(conversation_ids, AppConfig::new_test())
}

fn setup_with_config(
    conversation_ids: &[ConversationId],
    config: AppConfig,
) -> (Ctx, camino_tempfile::Utf8TempDir) {
    let tmp = tempdir().unwrap();
    let storage = tmp.path().join(".jp");
    fs::create_dir_all(&storage).unwrap();
    let user = tmp.path().join("user");

    let fs = FsStorageBackend::new(&storage)
        .unwrap()
        .with_user_storage(&user, None, "abc")
        .unwrap();
    let fs = Arc::new(fs);
    let mut workspace = Workspace::in_memory(tmp.path()).with_backend(fs.clone());
    workspace.load_conversation_index();

    for &id in conversation_ids {
        workspace.create_conversation_with_id(id, Conversation::default(), config.clone().into());
    }

    let (printer, _out, _err) = Printer::memory(OutputFormat::TextPretty);
    let fs_backend = Some(fs);
    let ctx = Ctx::new(
        crate::bootstrap::ExecutionContext::for_workspace(&workspace),
        workspace,
        fs_backend,
        Runtime::new().unwrap(),
        Globals::default(),
        config,
        None,
        printer,
        Arc::new(ManualClock::default()),
    );

    (ctx, tmp)
}

#[test]
fn build_partial_applies_key_value() {
    let base = PartialAppConfig::default();
    let args = vec![kv("conversation.start_local=true")];
    let partial =
        build_partial_from_cfg_args(&args, &base, None, None, CfgTarget::File, &mut vec![])
            .unwrap();
    assert_eq!(partial.conversation.start_local, Some(true));
}

#[test]
fn build_partial_applies_multiple_key_values() {
    let base = PartialAppConfig::default();
    let args = vec![
        kv("conversation.start_local=true"),
        kv("conversation.default_id=last"),
    ];
    let partial =
        build_partial_from_cfg_args(&args, &base, None, None, CfgTarget::File, &mut vec![])
            .unwrap();
    assert_eq!(partial.conversation.start_local, Some(true));
    assert_eq!(
        partial.conversation.default_id,
        Some(DefaultConversationId::LastActivated)
    );
}

#[test]
fn build_partial_loads_toml_file() {
    let tmp = tempdir().unwrap();
    let file = tmp.path().join("test.toml");
    fs::write(&file, "[conversation]\nstart_local = true\n").unwrap();

    let base = PartialAppConfig::default();
    let args = vec![KeyValueOrPath::Path(file)];
    let partial =
        build_partial_from_cfg_args(&args, &base, None, None, CfgTarget::File, &mut vec![])
            .unwrap();
    assert_eq!(partial.conversation.start_local, Some(true));
}

#[test]
fn build_partial_merges_file_and_kv() {
    let tmp = tempdir().unwrap();
    let file = tmp.path().join("base.toml");
    fs::write(&file, "[conversation]\nstart_local = true\n").unwrap();

    let base = PartialAppConfig::default();
    let args = vec![
        KeyValueOrPath::Path(file),
        kv("conversation.default_id=last"),
    ];
    let partial =
        build_partial_from_cfg_args(&args, &base, None, None, CfgTarget::File, &mut vec![])
            .unwrap();
    assert_eq!(partial.conversation.start_local, Some(true));
    assert_eq!(
        partial.conversation.default_id,
        Some(DefaultConversationId::LastActivated)
    );
}

#[test]
fn build_partial_errors_on_missing_file() {
    let base = PartialAppConfig::default();
    let args = vec![KeyValueOrPath::Path("/nonexistent/path.toml".into())];
    let result =
        build_partial_from_cfg_args(&args, &base, None, None, CfgTarget::File, &mut vec![]);
    assert!(result.is_err());
}

#[test]
fn set_in_conversation_applies_config_delta() {
    let id = make_id(1000);
    let (mut ctx, _tmp) = setup(&[id]);
    let rt = ctx.handle().clone();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let set = set(vec![kv("conversation.start_local=true")]);
    rt.block_on(set.run(&mut ctx, vec![handle])).unwrap();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let events = ctx.workspace.events(&handle).unwrap();
    let config = events.config().unwrap();
    assert!(config.conversation.start_local);
}

/// A value the conversation already resolves to records nothing.
///
/// `--cfg` supplies values to set rather than a diff, so whether they change
/// anything is decided by resolving the conversation with and without them.
#[test]
fn set_in_conversation_skips_a_value_already_in_effect() {
    let id = make_id(1000);
    // `conversation.start_local` already resolves to `false`.
    let (mut ctx, _tmp) = setup(&[id]);
    let rt = ctx.handle().clone();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let before = ctx
        .workspace
        .events(&handle)
        .unwrap()
        .config_deltas()
        .count();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let set = set(vec![kv("conversation.start_local=false")]);
    rt.block_on(set.run(&mut ctx, vec![handle])).unwrap();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let events = ctx.workspace.events(&handle).unwrap();

    assert!(!events.config().unwrap().conversation.start_local);
    assert_eq!(
        events.config_deltas().count(),
        before,
        "a set that changes no resolved value records nothing"
    );
}

/// `config.*` controls per-run loading behavior and is never read from a
/// conversation, so `jp config set --id` rejects it.
#[test]
fn set_in_conversation_refuses_the_config_section() {
    let id = make_id(1000);
    let (mut ctx, _tmp) = setup(&[id]);
    let rt = ctx.handle().clone();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let before = ctx
        .workspace
        .events(&handle)
        .unwrap()
        .config_deltas()
        .count();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let set = set(vec![kv("config.unknown_fields.default=error")]);
    let error = rt.block_on(set.run(&mut ctx, vec![handle])).unwrap_err();

    assert_eq!(
        error.message.as_deref(),
        Some(
            "\"config.unknown_fields.default\" is a global configuration field and cannot be \
             embedded in a conversation"
        )
    );

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let events = ctx.workspace.events(&handle).unwrap();
    assert_eq!(events.config_deltas().count(), before);
}

/// Repeating the same `jp config set` records the change once.
///
/// The second invocation asks for what the first already achieved, so it has
/// nothing to record.
#[test]
fn set_in_conversation_twice_records_one_delta() {
    let id = make_id(1000);
    let (mut ctx, _tmp) = setup(&[id]);
    let rt = ctx.handle().clone();

    for _ in 0..2 {
        let handle = ctx.workspace.acquire_conversation(&id).unwrap();
        let set = set(vec![kv("conversation.start_local=true")]);
        rt.block_on(set.run(&mut ctx, vec![handle])).unwrap();
    }

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let events = ctx.workspace.events(&handle).unwrap();

    assert!(events.config().unwrap().conversation.start_local);
    assert_eq!(events.config_deltas().count(), 1);
}

/// `+=` appends to the conversation's list even when the field replaces by
/// default.
#[test]
fn set_in_conversation_appends_to_mcp_arguments() {
    let mut config = AppConfig::new_test();
    config.providers.mcp.insert(
        "bookworm".to_owned(),
        McpProviderConfig::Stdio(StdioConfig {
            command: "bookworm".into(),
            arguments: vec!["mcp".to_owned()],
            variables: vec![],
            checksum: None,
            optional: false,
            startup_timeout_secs: 60,
        }),
    );

    let id = make_id(1000);
    let (mut ctx, _tmp) = setup_with_config(&[id], config);
    let rt = ctx.handle().clone();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let set = set(vec![kv("providers.mcp.bookworm.arguments+=--verbose")]);
    rt.block_on(set.run(&mut ctx, vec![handle])).unwrap();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let config = ctx.workspace.events(&handle).unwrap().config().unwrap();
    let McpProviderConfig::Stdio(stdio) = &config.providers.mcp["bookworm"] else {
        panic!("bookworm is a stdio server");
    };
    assert_eq!(stdio.arguments, ["mcp", "--verbose"]);
}

/// Appending an empty list leaves the conversation unchanged, even when the
/// existing list contains duplicate elements that an appending merge would
/// deduplicate.
#[test]
fn set_in_conversation_with_an_empty_append_records_nothing() {
    let mut config = AppConfig::new_test();
    config.editor.envs = vec![
        "VISUAL".to_owned(),
        "EDITOR".to_owned(),
        "VISUAL".to_owned(),
    ];

    let id = make_id(1000);
    let (mut ctx, _tmp) = setup_with_config(&[id], config);
    let rt = ctx.handle().clone();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let before = ctx
        .workspace
        .events(&handle)
        .unwrap()
        .config_deltas()
        .count();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let set = set(vec![kv("editor.envs:+=[]")]);
    rt.block_on(set.run(&mut ctx, vec![handle])).unwrap();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let events = ctx.workspace.events(&handle).unwrap();
    assert_eq!(events.config_deltas().count(), before);
    assert_eq!(events.config().unwrap().editor.envs, [
        "VISUAL", "EDITOR", "VISUAL"
    ]);
}

#[test]
fn set_in_multiple_conversations() {
    let id1 = make_id(1000);
    let id2 = make_id(2000);
    let (mut ctx, _tmp) = setup(&[id1, id2]);
    let rt = ctx.handle().clone();

    let h1 = ctx.workspace.acquire_conversation(&id1).unwrap();
    let h2 = ctx.workspace.acquire_conversation(&id2).unwrap();
    let set = set(vec![kv("conversation.start_local=true")]);
    rt.block_on(set.run(&mut ctx, vec![h1, h2])).unwrap();

    for id in [id1, id2] {
        let handle = ctx.workspace.acquire_conversation(&id).unwrap();
        let events = ctx.workspace.events(&handle).unwrap();
        let config = events.config().unwrap();
        assert!(config.conversation.start_local);
    }
}

#[test]
fn set_in_workspace_file() {
    let (mut ctx, tmp) = setup(&[]);
    let rt = ctx.handle().clone();

    // ConfigLoader expects a file to exist.
    let config_path = tmp.path().join(".jp/config.toml");
    fs::write(&config_path, "").unwrap();

    let set = set(vec![kv("conversation.start_local=true")]);
    rt.block_on(set.run(&mut ctx, vec![])).unwrap();

    let content = fs::read_to_string(config_path).unwrap();
    assert!(
        content.contains("start_local = true"),
        "config file should contain the set value: {content}"
    );
}

#[test]
fn set_multiple_values_in_file() {
    let (mut ctx, tmp) = setup(&[]);
    let rt = ctx.handle().clone();

    let config_path = tmp.path().join(".jp/config.toml");
    fs::write(&config_path, "").unwrap();

    let set = set(vec![
        kv("conversation.start_local=true"),
        kv("conversation.default_id=last"),
    ]);
    rt.block_on(set.run(&mut ctx, vec![])).unwrap();

    let content = fs::read_to_string(config_path).unwrap();
    assert!(content.contains("start_local = true"), "got: {content}");
    assert!(
        content.contains("default_id") && content.contains("last"),
        "got: {content}"
    );
}

#[test]
fn set_from_toml_file_into_conversation() {
    let id = make_id(3000);
    let tmp_cfg = tempdir().unwrap();
    let cfg_file = tmp_cfg.path().join("profile.toml");
    fs::write(&cfg_file, "[conversation]\nstart_local = true\n").unwrap();

    let (mut ctx, _tmp) = setup(&[id]);
    let rt = ctx.handle().clone();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let set = set(vec![KeyValueOrPath::Path(cfg_file)]);
    rt.block_on(set.run(&mut ctx, vec![handle])).unwrap();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let events = ctx.workspace.events(&handle).unwrap();
    let config = events.config().unwrap();
    assert!(config.conversation.start_local);
}

/// A config file can hold the keys only a file can set, so `jp config set`
/// writes them there.
#[test]
fn set_in_file_writes_the_keys_only_a_file_can_set() {
    let (mut ctx, tmp) = setup(&[]);
    let rt = ctx.handle().clone();

    let config_path = tmp.path().join(".jp/config.toml");
    fs::write(&config_path, "").unwrap();

    let set = set(vec![
        kv("inherit=false"),
        kv("config_load_paths=agents"),
        kv("extends=other.toml"),
    ]);
    rt.block_on(set.run(&mut ctx, vec![])).unwrap();

    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        "inherit = false\nconfig_load_paths = [\"agents\"]\nextends = [\"other.toml\"]\n"
    );
}

/// A conversation cannot hold the keys only a file can set.
#[test]
fn set_in_conversation_refuses_the_keys_only_a_file_can_set() {
    let id = make_id(1000);
    let (mut ctx, _tmp) = setup(&[id]);
    let rt = ctx.handle().clone();

    let handle = ctx.workspace.acquire_conversation(&id).unwrap();
    let set = set(vec![kv("inherit=false")]);
    let error = rt.block_on(set.run(&mut ctx, vec![handle])).unwrap_err();

    assert_eq!(error.message.as_deref(), Some("CLI Config error"));
    assert_eq!(error.metadata, vec![(
        "error".to_owned(),
        serde_json::Value::String("inherit: can only be set in a config file".to_owned())
    )]);
}

#[test]
fn set_in_file_preserves_existing_formatting() {
    let (mut ctx, tmp) = setup(&[]);
    let rt = ctx.handle().clone();

    let config_path = tmp.path().join(".jp/config.toml");
    let original = indoc::indoc! {r#"
        extends = [
            "config/personas/default.toml",
            "mcp/tools/**/*.toml",
        ]

        [providers.llm.aliases]
        anthropic = "anthropic/claude-sonnet-4-6"
        haiku = "anthropic/claude-haiku-4-5"

        [style.code]
        copy_link = "osc8"
    "#};
    fs::write(&config_path, original).unwrap();

    let set = set(vec![kv("conversation.default_id=ask")]);
    rt.block_on(set.run(&mut ctx, vec![])).unwrap();

    let content = fs::read_to_string(&config_path).unwrap();

    // The delta should be applied
    assert!(
        content.contains(r#"default_id = "ask""#),
        "delta applied: {content}"
    );

    // Existing content should be preserved exactly
    assert!(
        content.contains(r#"anthropic = "anthropic/claude-sonnet-4-6""#),
        "aliases should remain as compact strings: {content}"
    );
    assert!(
        content.contains("extends = ["),
        "extends array preserved: {content}"
    );
    assert!(
        content.contains(r#"copy_link = "osc8""#),
        "style preserved: {content}"
    );
}

/// The command `jp provider llm auth login` suggests for selecting a
/// subscription writes only the `auth` chain, keeping comments and the rest of
/// the file as they were.
#[test]
fn set_auth_chain_in_file_preserves_the_rest_of_the_file() {
    let (mut ctx, tmp) = setup(&[]);
    let rt = ctx.handle().clone();

    let config_path = tmp.path().join(".jp/config.toml");
    let original = indoc::indoc! {r#"
        # My settings.
        [providers.llm.aliases]
        sonnet = "anthropic/claude-sonnet-4-6" # the usual one

        [providers.llm.anthropic]
        # Keep the key in the keychain.
        api_key_env = "MY_ANTHROPIC_KEY"
    "#};
    fs::write(&config_path, original).unwrap();

    let set = set(vec![kv("providers.llm.anthropic.auth=sub:default")]);
    rt.block_on(set.run(&mut ctx, vec![])).unwrap();

    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        indoc::indoc! {r#"
        # My settings.
        [providers.llm.aliases]
        sonnet = "anthropic/claude-sonnet-4-6" # the usual one

        [providers.llm.anthropic]
        # Keep the key in the keychain.
        api_key_env = "MY_ANTHROPIC_KEY"
        auth = ["subscription:default"]
    "#}
    );
}

fn delta(assignment: &str) -> PartialAppConfig {
    build_partial_from_cfg_args(
        &[kv(assignment)],
        &PartialAppConfig::default(),
        None,
        None,
        CfgTarget::File,
        &mut vec![],
    )
    .unwrap()
}

#[test]
fn write_user_global_creates_the_directory_and_file() {
    let tmp = tempdir().unwrap();
    let directory = tmp.path().join("config/jp");

    let path = write_user_global(
        &directory,
        &delta("providers.llm.anthropic.auth=sub:default,api_key"),
    )
    .unwrap();

    assert_eq!(path, directory.join("config.toml"));
    assert_eq!(fs::read_to_string(&path).unwrap(), indoc::indoc! {r#"
        [providers.llm.anthropic]
        auth = [
            "subscription:default",
            "api_key",
        ]
    "#});
}

#[test]
fn write_user_global_creates_the_file_in_an_existing_directory() {
    let tmp = tempdir().unwrap();

    let path = write_user_global(tmp.path(), &delta("conversation.start_local=true")).unwrap();

    assert_eq!(path, tmp.path().join("config.toml"));
    assert_eq!(fs::read_to_string(&path).unwrap(), indoc::indoc! {"
        [conversation]
        start_local = true
    "});
}

#[test]
fn write_user_global_merges_into_the_existing_file() {
    let tmp = tempdir().unwrap();
    let existing = tmp.path().join("config.toml");
    fs::write(
        &existing,
        "# Mine.\n[conversation]\nstart_local = false # for now\n",
    )
    .unwrap();

    let path = write_user_global(
        tmp.path(),
        &delta("providers.llm.anthropic.auth=sub:default"),
    )
    .unwrap();

    assert_eq!(path, existing);
    assert_eq!(fs::read_to_string(&path).unwrap(), indoc::indoc! {r#"
        # Mine.
        [conversation]
        start_local = false # for now
        [providers.llm.anthropic]
        auth = ["subscription:default"]
    "#});
}

/// A path that exists but is not a directory is reported, not overwritten.
#[test]
fn write_user_global_rejects_a_file_in_place_of_the_directory() {
    let tmp = tempdir().unwrap();
    let directory = tmp.path().join("jp");
    fs::write(&directory, "not a directory").unwrap();

    let error = write_user_global(&directory, &delta("conversation.start_local=true")).unwrap_err();

    assert_eq!(error.message.as_deref(), Some("Config loader error"));
    // The temporary directory's path varies per run, so the expected cause is
    // built from it.
    assert_eq!(error.metadata, vec![(
        String::new(),
        Value::String(format!("{directory} is not a directory"))
    )]);
    assert_eq!(fs::read_to_string(&directory).unwrap(), "not a directory");
}

/// Inside a workspace, `--user-global` writes the user-global file, creating it
/// when missing, and leaves the workspace's own file alone.
#[test]
#[serial(env_vars)]
fn set_user_global_inside_a_workspace_creates_the_file() {
    let (mut ctx, tmp) = setup(&[]);
    let rt = ctx.handle().clone();
    let global = tmp.path().join("global");
    let _global = EnvVarGuard::set("JP_GLOBAL_CONFIG_DIR", global.as_str());
    let workspace_config = tmp.path().join(".jp/config.toml");
    fs::write(&workspace_config, "").unwrap();

    let set = Set {
        file_target: Target {
            user_global: true,
            ..Target::default()
        },
        ..set(vec![kv("providers.llm.anthropic.auth=sub:default")])
    };
    rt.block_on(set.run(&mut ctx, vec![])).unwrap();

    assert_eq!(
        fs::read_to_string(global.join("config.toml")).unwrap(),
        indoc::indoc! {r#"
            [providers.llm.anthropic]
            auth = ["subscription:default"]
        "#}
    );
    assert_eq!(fs::read_to_string(&workspace_config).unwrap(), "");
}

fn config_set(file_target: Target) -> Config {
    Config {
        command: Commands::Set(Set {
            file_target,
            ..set(vec![kv("conversation.start_local=true")])
        }),
    }
}

#[test]
fn only_user_global_set_runs_with_or_without_a_workspace() {
    let user_global = Target {
        user_global: true,
        ..Target::default()
    };
    let user_workspace = Target {
        user_workspace: true,
        ..Target::default()
    };

    assert_eq!(
        config_set(user_global).workspace_requirement(),
        WorkspaceRequirement::Optional
    );
    assert_eq!(
        config_set(Target::default()).workspace_requirement(),
        WorkspaceRequirement::Load
    );
    assert_eq!(
        config_set(user_workspace).workspace_requirement(),
        WorkspaceRequirement::Load
    );
}

/// What the values parsed from `args` set, applied to nothing.
fn values_of(args: &[&str]) -> PartialAppConfig {
    let set = parse_args::<Set>(args).unwrap();
    build_partial_from_cfg_args(
        &set.values,
        &PartialAppConfig::default(),
        None,
        None,
        CfgTarget::File,
        &mut vec![],
    )
    .unwrap()
}

#[test]
fn values_are_the_positional_arguments() {
    let partial = values_of(&[
        "--user-global",
        "providers.llm.anthropic.auth=sub:default,api_key",
        "conversation.start_local=true",
    ]);

    assert_eq!(
        partial.providers.llm.anthropic.auth,
        Some(vec![
            "sub:default".parse().unwrap(),
            "api_key".parse().unwrap()
        ])
    );
    assert_eq!(partial.conversation.start_local, Some(true));
}

/// A value written after a bare `--id` is parsed as a value to write, and
/// `--id` opens the picker rather than treating the value as a filter.
#[test]
fn positional_value_after_bare_id_is_parsed_as_value() {
    let set = parse_args::<Set>(&[
        "--id",
        "conversation.start_local=true",
        "conversation.default_id=last",
    ])
    .unwrap();

    assert_eq!(set.values.len(), 2);
    assert!(set.conversation_load_request().targets.is_some());
}

#[test]
fn missing_value_argument_fails() {
    let error = parse_args::<Set>(&["--user-global"]).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument);
}

#[test]
fn reset_keyword_is_rejected_as_value() {
    let error = parse_args::<Set>(&["NONE"]).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::ValueValidation);
}

#[test]
fn load_request_none_when_no_ids() {
    let set = set(vec![kv("conversation.start_local=true")]);
    let req = set.conversation_load_request();
    assert!(req.targets.is_none());
}

#[test]
fn load_request_explicit_when_ids_present() {
    let set = Set {
        conversation: FlagIds::from_targets(vec![ConversationTarget::Recent]),
        ..set(vec![kv("conversation.start_local=true")])
    };
    let req = set.conversation_load_request();
    assert!(req.targets.is_some());
    assert_eq!(req.targets.unwrap().len(), 1);
}
